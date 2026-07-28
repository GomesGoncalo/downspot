//! Fetching item metadata, tags, cover art, and synced lyrics from Spotify.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use librespot::{
    core::{FileId, SpotifyUri, session::Session, spotify_id::SpotifyId},
    metadata::{Album, Episode, Lyrics, Metadata, Playlist, Show, Track, lyrics::SyncType},
};

use crate::cli::FetchOpts;

/// Metadata embedded into the encoded MP3/FLAC file.
#[derive(Clone, Default)]
pub struct Tags {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub year: Option<i32>,
    /// JPEG cover art bytes (shared/cached across items on the same album).
    pub art: Option<Arc<Vec<u8>>>,
}

/// The recording-relevant metadata of a playable item (track or episode),
/// normalized so both are handled the same way.
pub struct ItemMeta {
    pub name: String,
    /// Artist (for tracks) or show name (for episodes), if known.
    pub artist: Option<String>,
    pub duration_ms: u64,
    /// Tags to embed in the encoded output.
    pub tags: Tags,
    /// Line-synced lyrics as `.lrc` text, when available.
    pub lrc: Option<String>,
}

/// A cache of fetched cover-art bytes, keyed by image [`FileId`], so an album's
/// tracks (which share one cover) fetch it only once. `None` marks a failed
/// fetch we won't retry.
pub type ArtCache = HashMap<FileId, Option<Arc<Vec<u8>>>>;

/// Fetch the metadata of a single playable item, dispatching on its URI type.
/// Tracks and podcast/audiobook episodes live at different metadata endpoints;
/// `Track::get`/`Episode::get` reject the wrong URI kind with `invalid_argument`.
/// Also gathers embed tags, cover art (cached), and synced lyrics for tracks.
pub async fn fetch_item(
    session: &Session,
    uri: &SpotifyUri,
    art: &mut ArtCache,
    opts: FetchOpts,
) -> Result<ItemMeta> {
    match uri {
        SpotifyUri::Track { id } => {
            let t = Track::get(session, uri)
                .await
                .map_err(|e| anyhow!("fetching track metadata: {e}"))?;
            let artist = primary_artist(&t);
            let cover = if opts.cover {
                fetch_cover(session, &t.album.covers, art).await
            } else {
                None
            };
            let lrc = if opts.lyrics && t.has_lyrics {
                fetch_lrc(session, id).await
            } else {
                None
            };
            let tags = Tags {
                title: t.name.clone(),
                artist: artist.clone(),
                album: (!t.album.name.is_empty()).then(|| t.album.name.clone()),
                album_artist: t.album.artists.0.first().map(|a| a.name.clone()),
                track_no: (t.number > 0).then_some(t.number as u32),
                disc_no: (t.disc_number > 0).then_some(t.disc_number as u32),
                year: album_year(&t.album),
                art: cover,
            };
            Ok(ItemMeta {
                artist,
                name: t.name,
                duration_ms: t.duration.max(0) as u64,
                tags,
                lrc,
            })
        }
        SpotifyUri::Episode { .. } => {
            let e = Episode::get(session, uri)
                .await
                .map_err(|e| anyhow!("fetching episode metadata: {e}"))?;
            let show = (!e.show_name.is_empty()).then(|| e.show_name.clone());
            let cover = if opts.cover {
                fetch_cover(session, &e.covers, art).await
            } else {
                None
            };
            let tags = Tags {
                title: e.name.clone(),
                artist: show.clone(),
                album: show.clone(),
                art: cover,
                ..Tags::default()
            };
            Ok(ItemMeta {
                artist: show,
                name: e.name,
                duration_ms: e.duration.max(0) as u64,
                tags,
                lrc: None,
            })
        }
        _ => bail!("unsupported playlist item type (expected a track or episode)"),
    }
}

/// The release year of an album, from its `date`, if it carries one.
/// `as_utc()` returns a `time::OffsetDateTime`; `.year()` is an inherent method,
/// so no direct dependency on `time` is needed.
fn album_year(album: &Album) -> Option<i32> {
    (album.date.as_timestamp_ms() != 0).then(|| album.date.as_utc().year())
}

/// The primary artist's name, if any.
fn primary_artist(track: &Track) -> Option<String> {
    track.artists.0.first().map(|a| a.name.clone())
}

/// Fetch the widest cover image from `covers` (cached by file id). Best-effort:
/// returns `None` on any failure.
pub async fn fetch_cover(
    session: &Session,
    covers: &librespot::metadata::image::Images,
    cache: &mut ArtCache,
) -> Option<Arc<Vec<u8>>> {
    let img = covers.0.iter().max_by_key(|i| i.width)?;
    if let Some(hit) = cache.get(&img.id) {
        return hit.clone();
    }
    let fetched = match session.spclient().get_image(&img.id).await {
        Ok(bytes) => Some(Arc::new(bytes.to_vec())),
        Err(e) => {
            log::warn!("cover art fetch failed: {e}");
            None
        }
    };
    cache.insert(img.id, fetched.clone());
    fetched
}

/// Fetch line-synced lyrics for a track and format them as `.lrc` text.
/// Best-effort: returns `None` if unavailable or not line-synced.
async fn fetch_lrc(session: &Session, id: &SpotifyId) -> Option<String> {
    let lyrics = Lyrics::get(session, id).await.ok()?;
    if lyrics.lyrics.sync_type != SyncType::LineSynced {
        return None;
    }
    let mut out = String::new();
    for line in &lyrics.lyrics.lines {
        let ms: i64 = line.start_time_ms.parse().unwrap_or(0);
        let cs = ms / 10; // centiseconds
        let (m, s, c) = (cs / 6000, (cs / 100) % 60, cs % 100);
        out.push_str(&format!("[{m:02}:{s:02}.{c:02}]{}\n", line.words));
    }
    (!out.is_empty()).then_some(out)
}

/// Download the playlist's cover image (if any) into `<folder>/cover.jpg`.
/// Best-effort: logs and returns on any failure rather than aborting the run.
///
/// User-uploaded covers come as a `picture` file id (fetched via the image CDN);
/// Spotify-generated covers come as `picture_sizes` mosaic URLs.
pub async fn save_playlist_cover(session: &Session, playlist: &Playlist, folder: &Path) {
    let attrs = &playlist.attributes;
    let path = folder.join("cover.jpg");

    // Preferred: a real cover image file id (custom / user-uploaded covers).
    if !attrs.picture.is_empty() {
        let file_id = FileId::from_raw(&attrs.picture);
        match session.spclient().get_image(&file_id).await {
            Ok(bytes) => return write_cover(&path, &bytes),
            Err(e) => log::warn!("cover image fetch failed ({e}); trying mosaic url"),
        }
    }

    // Fallback: Spotify-generated mosaic, given as direct CDN URLs. Pick the
    // largest available size (by the numeric prefix of its target name).
    let largest = attrs
        .picture_sizes
        .0
        .iter()
        .max_by_key(|p| target_size(&p.target_name));
    if let Some(pic) = largest {
        match session.spclient().request_url(&pic.url).await {
            Ok(bytes) => write_cover(&path, &bytes),
            Err(e) => log::warn!("could not fetch playlist mosaic cover: {e}"),
        }
        return;
    }

    log::info!("playlist has no cover image; skipping artwork");
}

/// Save an album's largest cover into `<folder>/cover.jpg` (best-effort). Reuses
/// [`fetch_cover`] so the same bytes are cached for per-track art embedding.
pub async fn save_album_cover(
    session: &Session,
    album: &Album,
    folder: &Path,
    cache: &mut ArtCache,
) {
    match fetch_cover(session, &album.covers, cache).await {
        Some(bytes) => write_cover(&folder.join("cover.jpg"), &bytes),
        None => log::info!("album has no cover image; skipping artwork"),
    }
}

/// Save a show's largest cover into `<folder>/cover.jpg` (best-effort). Reuses
/// [`fetch_cover`] so the same bytes are cached for per-episode art embedding.
pub async fn save_show_cover(session: &Session, show: &Show, folder: &Path, cache: &mut ArtCache) {
    match fetch_cover(session, &show.covers, cache).await {
        Some(bytes) => write_cover(&folder.join("cover.jpg"), &bytes),
        None => log::info!("show has no cover image; skipping artwork"),
    }
}

/// Largest pixel dimension encoded in a mosaic size's target name (e.g. "640"
/// in "640x640"), or 0 if it carries no digits — used to pick the biggest cover.
fn target_size(target_name: &str) -> u32 {
    target_name
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
}

fn write_cover(path: &Path, bytes: &[u8]) {
    match std::fs::write(path, bytes) {
        Ok(()) => log::info!("saved cover art -> {}", path.display()),
        Err(e) => log::warn!("could not write cover art: {e}"),
    }
}
