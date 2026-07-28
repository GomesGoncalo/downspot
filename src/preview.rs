//! `--dry-run`: resolve a target and print what a real run would record, without
//! recording anything or touching output files.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Result, anyhow};
use indicatif::MultiProgress;
use librespot::core::session::Session;
use librespot::metadata::{Album, Metadata, Playlist, Show};

use crate::cli::{Ext, FetchOpts};
use crate::metadata::{ArtCache, fetch_item};
use crate::naming::{PathPlan, plan_out_path, playlist_stem, stem_or};
use crate::resolve::{SpotifyUriType, Target};
use crate::ui::{dim_tag, print_match};

/// Resolve the target and print the match line plus each item's planned output
/// path, flagging files already on disk. Records nothing.
pub async fn preview(
    session: &Session,
    target: Target,
    base_dir: &Path,
    ext: Ext,
    overwrite: bool,
    opts: FetchOpts,
) -> Result<()> {
    let mp = MultiProgress::new();
    match target {
        Target::Item(uri) => {
            let item = fetch_item(session, &uri, &mut ArtCache::new(), opts).await?;
            print_match(&mp, uri.item_kind(), &item.name, item.artist.as_deref());
            let stem = stem_or(&item.name, &uri.id());
            let mut used = HashSet::new();
            print_line(
                1,
                &plan_out_path(base_dir, &stem, ext, &mut used, overwrite),
            );
            println!("1 track · {ext}");
        }
        Target::Playlist(uri) => {
            let playlist = Playlist::get(session, &uri)
                .await
                .map_err(|e| anyhow!("fetching playlist metadata: {e}"))?;
            let folder = base_dir.join(stem_or(playlist.name(), "playlist"));
            let uris: Vec<SpotifyUriType> = playlist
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
            preview_collection(session, &uris, &folder, ext, overwrite, opts).await;
        }
        Target::Album(uri) => {
            let album = Album::get(session, &uri)
                .await
                .map_err(|e| anyhow!("fetching album metadata: {e}"))?;
            let folder = base_dir.join(stem_or(&album.name, "album"));
            let uris: Vec<SpotifyUriType> = album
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
            preview_collection(session, &uris, &folder, ext, overwrite, opts).await;
        }
        Target::Show(uri) => {
            let show = Show::get(session, &uri)
                .await
                .map_err(|e| anyhow!("fetching show metadata: {e}"))?;
            let folder = base_dir.join(stem_or(&show.name, "show"));
            let uris: Vec<SpotifyUriType> = show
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
            preview_collection(session, &uris, &folder, ext, overwrite, opts).await;
        }
    }
    Ok(())
}

/// Fetch each item's metadata and print its planned output path (matching a real
/// run's naming/skip decisions), then a count summary.
async fn preview_collection(
    session: &Session,
    uris: &[SpotifyUriType],
    folder: &Path,
    ext: Ext,
    overwrite: bool,
    opts: FetchOpts,
) {
    let total = uris.len();
    let mut used = HashSet::new();
    let mut art = ArtCache::new();
    let mut present = 0usize;
    for (i, uri) in uris.iter().enumerate() {
        let n = i + 1;
        let item = match fetch_item(session, uri, &mut art, opts).await {
            Ok(t) => t,
            Err(e) => {
                println!("{n:02}  (metadata unavailable: {e})");
                continue;
            }
        };
        let stem = playlist_stem(n, item.artist.as_deref(), &item.name, uri);
        let plan = plan_out_path(folder, &stem, ext, &mut used, overwrite);
        if matches!(plan, PathPlan::SkipExisting(_)) {
            present += 1;
        }
        print_line(n, &plan);
    }
    let mut summary = format!("{total} tracks · {ext}");
    if present > 0 {
        summary.push_str(&format!(" · {present} already present (will skip)"));
    }
    println!("{summary}");
}

/// Print a single dry-run line: `NN  <path>` plus a skip tag when it exists.
fn print_line(n: usize, plan: &PathPlan) {
    match plan {
        PathPlan::Record(p) => println!("{n:02}  {}", p.display()),
        PathPlan::SkipExisting(p) => {
            println!(
                "{n:02}  {}  {}",
                p.display(),
                dim_tag("[exists — will skip]")
            )
        }
    }
}
