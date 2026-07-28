//! The recording pipeline: [`Recorder`] drives per-track capture, background
//! encoding, and the progress display for both single items and collections.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use indicatif::{HumanDuration, MultiProgress, ProgressBar};
use librespot::core::{SpotifyUri, session::Session};
use librespot::metadata::{Album, Show};
use librespot::playback::player::{Player, PlayerEvent, PlayerEventChannel};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::capture::Capture;
use crate::cli::{Encoded, Ext, Mp3Rate, RunConfig, Sidecar};
use crate::encode::encode_and_tag;
use crate::m3u::M3uFile;
use crate::m3u::{M3uEntry, M3uWriter};
use crate::metadata::{ArtCache, ItemMeta, Tags, fetch_item, save_album_cover, save_show_cover};
use crate::naming::{PathPlan, plan_out_path, playlist_stem};
use crate::resolve::SpotifyUriType;
use crate::ui::{
    encode_bar_style, encode_spinner_style, fail, ok, overall_style, skip, track_style,
};

/// Outcome of recording a single track.
pub enum Outcome {
    Finished,
    Interrupted,
    /// Spotify reported the item as unplayable (region-locked, not owned, …).
    Unavailable,
}

/// A captured WAV queued for background encoding into `out` per the [`Encoded`]
/// plan, carrying the tags to embed and the duration used to size the bar.
struct EncodeJob {
    enc: Encoded,
    wav: PathBuf,
    out: PathBuf,
    tags: Tags,
    prefix: String,
    duration_ms: u64,
}

/// Drives the recording pipeline: owns the progress display handle, the active
/// capture strategy, a shared cover-art cache, and the background-encode pool.
/// Borrows the librespot player, the run config, and the `MultiProgress`.
pub struct Recorder<'a> {
    mp: &'a MultiProgress,
    player: &'a Player,
    cfg: &'a RunConfig,
    cap: Capture,
    art_cache: ArtCache,
    /// Bounds concurrent background encodes to the CPU count.
    encode_sem: Arc<Semaphore>,
    transcodes: Vec<JoinHandle<()>>,
}

impl<'a> Recorder<'a> {
    pub fn new(
        mp: &'a MultiProgress,
        player: &'a Player,
        cfg: &'a RunConfig,
        cap: Capture,
    ) -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Recorder {
            mp,
            player,
            cfg,
            cap,
            art_cache: ArtCache::new(),
            encode_sem: Arc::new(Semaphore::new(cpus)),
            transcodes: Vec::new(),
        }
    }

    /// Fetch an item's metadata through the shared cover-art cache and fetch opts.
    pub async fn fetch_item(&mut self, session: &Session, uri: &SpotifyUri) -> Result<ItemMeta> {
        fetch_item(session, uri, &mut self.art_cache, self.cfg.fetch).await
    }

    /// Save an album's cover into `folder`, reusing the shared cache so each
    /// track later embeds the same bytes without re-fetching.
    pub async fn save_album_cover(&mut self, session: &Session, album: &Album, folder: &Path) {
        save_album_cover(session, album, folder, &mut self.art_cache).await;
    }

    /// Save a show's cover into `folder`, reusing the shared cache so each
    /// episode later embeds the same bytes without re-fetching.
    pub async fn save_show_cover(&mut self, session: &Session, show: &Show, folder: &Path) {
        save_show_cover(session, show, folder, &mut self.art_cache).await;
    }

    /// Record a single already-fetched item into `out_path`.
    pub async fn record_single(
        &mut self,
        uri: &SpotifyUri,
        out_path: &Path,
        item: &ItemMeta,
    ) -> Result<()> {
        let overall = self.new_overall(1);
        let outcome = self.record_one(&overall, uri, out_path, item, "").await?;
        if let Outcome::Unavailable = outcome {
            let _ = self.mp.println(fail(format!(
                "unavailable — '{}' could not be played",
                item.name
            )));
        }
        overall.inc(1);
        overall.finish_and_clear();
        Ok(())
    }

    /// Record a collection (playlist or album) of `uris` into `folder`, one track
    /// after another. Unavailable items and metadata failures are skipped; Ctrl-C
    /// stops after finalizing the current one. Writes a `<name>.m3u` at the end.
    pub async fn record_collection(
        &mut self,
        session: &Session,
        uris: &[SpotifyUriType],
        folder: &Path,
        name: &str,
    ) -> Result<()> {
        let total = uris.len();
        let mut used = HashSet::new();
        let started = Instant::now();
        let (mut recorded, mut skipped_exists, mut unavailable) = (0usize, 0usize, 0usize);
        // Tracks whose file ends up on disk (recorded or skipped-existing), for .m3u.
        let mut m3u: Vec<M3uEntry> = Vec::new();

        let overall = self.new_overall(total as u64);

        for (i, uri) in uris.iter().enumerate() {
            let n = i + 1;
            let item = match self.fetch_item(session, uri).await {
                Ok(t) => t,
                Err(e) => {
                    let _ = self.mp.println(skip(format!(
                        "skipping {n}/{total}: metadata unavailable ({e})"
                    )));
                    overall.inc(1);
                    continue;
                }
            };
            let stem = playlist_stem(n, item.artist.as_deref(), &item.name, uri);
            let out_path =
                match plan_out_path(folder, &stem, self.cfg.ext(), &mut used, self.cfg.overwrite) {
                    PathPlan::Record(p) => p,
                    PathPlan::SkipExisting(p) => {
                        let _ = self
                            .mp
                            .println(skip(format!("skipped {n}/{total} (exists): {}", item.name)));
                        skipped_exists += 1;
                        m3u.push((&p, &item).into());
                        overall.inc(1);
                        continue;
                    }
                };

            let outcome = self
                .record_one(&overall, uri, &out_path, &item, &format!("{n}/{total}"))
                .await?;
            overall.inc(1);
            match outcome {
                Outcome::Interrupted => {
                    recorded += 1;
                    m3u.push((&out_path, &item).into());
                    let _ = self
                        .mp
                        .println(skip(format!("interrupted — stopping after {n}/{total}")));
                    break;
                }
                Outcome::Unavailable => {
                    unavailable += 1;
                    let _ = self.mp.println(fail(format!(
                        "unavailable — skipped {n}/{total}: {}",
                        item.name
                    )));
                }
                Outcome::Finished => {
                    recorded += 1;
                    m3u.push((&out_path, &item).into());
                }
            }
        }
        overall.finish_and_clear();

        // Write the .m3u playlist referencing every track present on disk, in order.
        let wrote_m3u = !m3u.is_empty()
            && M3uWriter::new(folder.to_path_buf(), name.to_string())
                .write(M3uFile::new(&m3u))
                .is_ok();

        // Summary: build only the non-zero clauses for a clean line.
        let mut parts = vec![format!("{recorded} recorded")];
        if skipped_exists > 0 {
            parts.push(format!("{skipped_exists} skipped (exists)"));
        }
        if unavailable > 0 {
            parts.push(format!("{unavailable} unavailable"));
        }
        let playlist_note = if wrote_m3u { " · wrote .m3u" } else { "" };
        let _ = self.mp.println(ok(format!(
            "done — {} in {}{playlist_note} → {}",
            parts.join(", "),
            HumanDuration(started.elapsed()),
            folder.display()
        )));
        Ok(())
    }

    /// Await any still-running background encodes before teardown. Consumes the
    /// recorder so its `Capture` (which unloads the null sink) drops afterward.
    pub async fn finish(self) {
        if !self.transcodes.is_empty() {
            let _ = self.mp.println(format!(
                "finishing {} background transcode(s)…",
                self.transcodes.len()
            ));
            for h in self.transcodes {
                let _ = h.await;
            }
        }
    }

    /// Add the shared overall (tracks-completed) bar, live-ticking so its
    /// elapsed/ETA refresh while a track records.
    fn new_overall(&self, len: u64) -> ProgressBar {
        let overall = self.mp.add(ProgressBar::new(len));
        overall.set_style(overall_style());
        overall.set_prefix("Overall");
        overall.enable_steady_tick(Duration::from_millis(250));
        overall
    }

    /// Record a single item into `out_path`, showing a per-track progress bar and
    /// advancing the shared `overall` bar. For MP3/FLAC, capture to a temporary
    /// WAV and spawn a background encode+tag task. Returns how it ended.
    async fn record_one(
        &mut self,
        overall: &ProgressBar,
        uri: &SpotifyUri,
        out_path: &Path,
        item: &ItemMeta,
        label: &str,
    ) -> Result<Outcome> {
        let encode = self.cfg.encoded;
        // Capture is always a WAV. `out_path` already carries the output extension,
        // so swapping in `.wav` gives a sibling temp for MP3/FLAC and is a no-op for
        // WAV output (where the capture is the final file itself).
        let capture_wav = out_path.with_extension(Ext::Wav);

        // Per-track progress bar (rendered above the overall bar). Fall back to a
        // 1ms length when the duration is unknown so the bar stays valid.
        let len_ms = item.duration_ms.max(1);
        let pb = self.mp.insert_before(overall, ProgressBar::new(len_ms));
        pb.set_style(track_style());
        pb.set_prefix(label.to_string());
        pb.set_message(item.name.clone());

        // Start capturing just before playback, then read its live position.
        self.cap.start(&capture_wav)?;
        let source = self.cap.progress_source();

        // Subscribe to player events *before* loading so we don't miss end/unavailable.
        let mut events = self.player.get_player_event_channel();
        self.player.load(uri.clone(), true, 0);

        // Poll the capture position and advance the per-track bar until the track ends.
        let updater = {
            let pb = pb.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    pb.set_position(source.position_ms().min(len_ms));
                }
            })
        };

        let outcome = tokio::select! {
            o = wait_for_end(&mut events) => o,
            _ = tokio::signal::ctrl_c() => Outcome::Interrupted,
        };
        self.player.stop();
        updater.abort();

        self.cap.finalize(&capture_wav).await?;
        pb.finish_and_clear();

        // Unplayable item: discard the empty capture, don't encode.
        if let Outcome::Unavailable = outcome {
            let _ = std::fs::remove_file(&capture_wav);
            return Ok(Outcome::Unavailable);
        }

        // Write the synced-lyrics sidecar, if any.
        if let Some(lrc) = &item.lrc {
            let lrc_path = out_path.with_extension(Sidecar::Lrc);
            if let Err(e) = std::fs::write(&lrc_path, lrc) {
                log::warn!("could not write lyrics {}: {e}", lrc_path.display());
            }
        }

        if let Some(enc) = encode {
            self.spawn_encode(
                overall,
                EncodeJob {
                    enc,
                    wav: capture_wav,
                    out: out_path.to_path_buf(),
                    tags: item.tags.clone(),
                    prefix: label.to_string(),
                    duration_ms: item.duration_ms,
                },
            );
        } else {
            let _ = self.mp.println(ok(out_path.display()));
        }

        Ok(outcome)
    }

    /// Spawn a background encode+tag task with its own concurrent progress bar.
    /// CBR MP3 gets a determinate bar (output size ∝ audio); VBR/FLAC get a
    /// spinner since compressed size isn't predictable.
    fn spawn_encode(&mut self, overall: &ProgressBar, job: EncodeJob) {
        let EncodeJob {
            enc,
            wav: capture_wav,
            out: out_path,
            tags,
            prefix,
            duration_ms,
        } = job;
        let sem = self.encode_sem.clone();
        let mp = self.mp.clone();
        let overall = overall.clone();
        let marker = format!("→{}", enc.ext());
        // A determinate bar is possible only for CBR MP3, whose output byte rate
        // is known; VBR/FLAC output size isn't predictable, so they get a spinner.
        let expected = match enc {
            Encoded::Mp3(Mp3Rate::Cbr(kbps)) => Some((kbps.get() as u64 / 8 * duration_ms).max(1)),
            _ => None,
        };

        self.transcodes.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();

            let pb = if let Some(expected) = expected {
                let pb = mp.insert_before(&overall, ProgressBar::new(expected));
                pb.set_style(encode_bar_style(&marker));
                pb
            } else {
                let pb = mp.insert_before(&overall, ProgressBar::new_spinner());
                pb.set_style(encode_spinner_style(&marker));
                pb.enable_steady_tick(Duration::from_millis(120));
                pb
            };
            pb.set_prefix(prefix);
            pb.set_message(tags.title.clone());

            // For a determinate bar, poll the growing output file's size.
            let poller = expected.map(|expected| {
                let pb = pb.clone();
                let out = out_path.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                        pb.set_position(size.min(expected));
                    }
                })
            });

            let done = tokio::task::spawn_blocking(move || {
                let r = encode_and_tag(enc, &capture_wav, &out_path, &tags);
                (r, capture_wav, out_path)
            })
            .await;

            if let Some(p) = poller {
                p.abort();
            }
            pb.finish_and_clear();

            match done {
                Ok((Ok(()), wav, out)) => {
                    let _ = std::fs::remove_file(&wav);
                    let _ = mp.println(ok(out.display()));
                }
                Ok((Err(e), wav, _)) => {
                    let _ = mp.println(fail(format!(
                        "encode failed ({e}); keeping WAV {}",
                        wav.display()
                    )));
                }
                Err(e) => {
                    let _ = mp.println(fail(format!("encode task failed: {e}")));
                }
            }
        }));
    }
}

/// Wait for the current track to finish, watching the player's event channel.
///
/// `Player::await_end_of_track` only wakes on `EndOfTrack`/`Stopped` and would
/// hang forever on an unplayable item; this also returns on `Unavailable`.
async fn wait_for_end(events: &mut PlayerEventChannel) -> Outcome {
    while let Some(event) = events.recv().await {
        match event {
            PlayerEvent::EndOfTrack { .. } | PlayerEvent::Stopped { .. } => {
                return Outcome::Finished;
            }
            PlayerEvent::Unavailable { .. } => return Outcome::Unavailable,
            _ => {}
        }
    }
    Outcome::Finished
}
