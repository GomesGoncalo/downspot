//! downspot — play Spotify tracks into a private virtual audio device and
//! record their output to WAV/MP3/FLAC files named after the Spotify metadata.
//!
//! Pipeline:
//!   1. create a PipeWire/PulseAudio null sink  (the "virtual device"), or in
//!      `--fast` mode decode straight to disk with no audio server
//!   2. librespot logs in (OAuth, cached) and streams each track into the sink
//!   3. `parecord` captures the sink's `.monitor` source into a WAV file
//!   4. (MP3/FLAC) `lame`/`flac` transcodes the WAV and embeds tags + cover art
//!
//! Usage:
//!   downspot [--format wav|mp3|flac] [--fast] [-o <dir>] <input>
//!   where <input> is a spotify: URI, an open.spotify.com URL, or a bare id,
//!   referring to a track, episode, album, playlist, or show.

mod capture;
mod cli;
mod encode;
mod m3u;
mod metadata;
mod naming;
mod preflight;
mod preview;
mod record;
mod resolve;
mod session;
mod ui;

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use clap::{CommandFactory, Parser};
use indicatif::MultiProgress;
use librespot::core::session::Session;
use librespot::metadata::{Album, Metadata, Playlist, Show};
use librespot::playback::{
    audio_backend,
    config::{AudioFormat, PlayerConfig},
    mixer::NoOpVolume,
    player::Player,
};

use capture::{Capture, NullSink, RecordState, SINK_NAME, WavSink};
use cli::{Cli, RunConfig};
use naming::{PathPlan, plan_out_path, stem_or};
use record::Recorder;
use resolve::{SpotifyUriType, Target};
use ui::{print_match, skip};

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // Shell completions: print and exit before logging or any network use.
    if let Some(shell) = cli.completions {
        clap_complete::generate(
            shell,
            &mut Cli::command(),
            "downspot",
            &mut std::io::stdout(),
        );
        return Ok(());
    }

    // Verbosity flags set the default log filter; an explicit RUST_LOG wins.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(cli.log_filter()))
        .init();

    let input = cli.input.as_deref().ok_or_else(|| {
        anyhow!("no input given; pass a track/album/playlist, or --completions <shell>")
    })?;
    let target: Target = input.try_into()?;
    let cfg = RunConfig::from_cli(&cli);

    // A preview records nothing, so it needs no encoder/PulseAudio tools.
    if !cli.dry_run {
        preflight::preflight_tools(cli.fast, cfg.encoded)?;
    }

    // 1. Authenticate librespot (reuse cached credentials when available).
    let session = session::connect_session()
        .await
        .context("connecting to Spotify")?;
    // A clone (Arc-backed) drives metadata fetches; the original goes to Player.
    let meta = session.clone();

    // Dry run: list what would be recorded, then stop before building the player.
    if cli.dry_run {
        preview::preview(
            &meta,
            target,
            &cfg.base_dir,
            cfg.ext(),
            cfg.overwrite,
            cfg.fetch,
        )
        .await?;
        return Ok(());
    }

    // 2. Build the player and its capture strategy, then drive the recording.
    let (player, cap) = build_player(session, cli.fast)?;
    let mp = MultiProgress::new();
    let mut recorder = Recorder::new(&mp, &player, &cfg, cap);

    match target {
        Target::Item(uri) => {
            let item = recorder.fetch_item(&meta, &uri).await?;
            print_match(&mp, uri.item_kind(), &item.name, item.artist.as_deref());

            std::fs::create_dir_all(&cfg.base_dir)
                .with_context(|| format!("creating {}", cfg.base_dir.display()))?;
            let stem = stem_or(&item.name, &uri.id());
            let mut used = std::collections::HashSet::new();
            match plan_out_path(&cfg.base_dir, &stem, cfg.ext(), &mut used, cfg.overwrite) {
                PathPlan::Record(out_path) => {
                    recorder.record_single(&uri, &out_path, &item).await?;
                }
                PathPlan::SkipExisting(_) => {
                    let _ = mp.println(skip(format!("skipped (exists): {}", item.name)));
                }
            }
        }
        Target::Playlist(uri) => {
            let playlist = Playlist::get(&meta, &uri)
                .await
                .map_err(|e| anyhow!("fetching playlist metadata: {e}"))?;
            if playlist.contents.is_truncated {
                log::warn!(
                    "playlist was truncated by Spotify; only the first {} tracks are available",
                    playlist.tracks().len()
                );
            }
            let folder = naming::collection_folder(&cfg.base_dir, playlist.name(), "playlist")?;
            let uris: Vec<_> = playlist
                .tracks()
                .cloned()
                .map(Into::<SpotifyUriType>::into)
                .collect();
            print_match(
                &mp,
                "Playlist",
                playlist.name(),
                Some(&format!("{} tracks → {}", uris.len(), folder.display())),
            );
            if cfg.fetch.cover {
                metadata::save_playlist_cover(&meta, &playlist, &folder).await;
            }
            recorder
                .record_collection(&meta, &uris, &folder, playlist.name())
                .await?;
        }
        Target::Album(uri) => {
            let album = Album::get(&meta, &uri)
                .await
                .map_err(|e| anyhow!("fetching album metadata: {e}"))?;
            let folder = naming::collection_folder(&cfg.base_dir, &album.name, "album")?;
            let uris: Vec<_> = album
                .tracks()
                .cloned()
                .map(Into::<SpotifyUriType>::into)
                .collect();
            print_match(
                &mp,
                "Album",
                &album.name,
                Some(&format!("{} tracks → {}", uris.len(), folder.display())),
            );
            if cfg.fetch.cover {
                recorder.save_album_cover(&meta, &album, &folder).await;
            }
            recorder
                .record_collection(&meta, &uris, &folder, &album.name)
                .await?;
        }
        Target::Show(uri) => {
            let show = Show::get(&meta, &uri)
                .await
                .map_err(|e| anyhow!("fetching show metadata: {e}"))?;
            let folder = naming::collection_folder(&cfg.base_dir, &show.name, "show")?;
            let uris: Vec<_> = show
                .episodes
                .iter()
                .cloned()
                .map(Into::<SpotifyUriType>::into)
                .collect();
            print_match(
                &mp,
                "Show",
                &show.name,
                Some(&format!("{} episodes → {}", uris.len(), folder.display())),
            );
            if cfg.fetch.cover {
                recorder.save_show_cover(&meta, &show, &folder).await;
            }
            recorder
                .record_collection(&meta, &uris, &folder, &show.name)
                .await?;
        }
    }

    // Await background encodes; dropping `recorder` unloads the null sink.
    recorder.finish().await;
    Ok(())
}

/// Build the librespot [`Player`] and the [`Capture`] it feeds. `--fast` installs
/// a [`WavSink`] that decodes straight to disk; the default path plays into a
/// null sink recorded by `parecord`.
fn build_player(session: Session, fast: bool) -> Result<(Arc<Player>, Capture)> {
    if fast {
        let state = Arc::new(Mutex::new(RecordState::default()));
        let sink_state = state.clone();
        let player = Player::new(
            PlayerConfig::default(),
            session,
            Box::new(NoOpVolume),
            move || Box::new(WavSink { state: sink_state }),
        );
        Ok((player, Capture::Fast(state)))
    } else {
        let null = NullSink::create(SINK_NAME).context("creating virtual audio device")?;
        log::info!("virtual sink '{SINK_NAME}' ready (monitor: {SINK_NAME}.monitor)");
        let backend = audio_backend::find(Some("pulseaudio".to_string()))
            .ok_or_else(|| anyhow!("librespot was built without the pulseaudio backend"))?;
        let audio_format = AudioFormat::default();
        let device = SINK_NAME.to_string();
        let player = Player::new(
            PlayerConfig::default(),
            session,
            Box::new(NoOpVolume),
            move || backend(Some(device.clone()), audio_format),
        );
        Ok((player, Capture::Realtime(null)))
    }
}
