//! Filename sanitizing and output-path planning (skip-existing / de-dup policy).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::cli::Ext;
use crate::resolve::SpotifyUriType;

/// A filesystem-safe filename component. Produced only by the `sanitize`-family
/// functions in this module, so any `Stem` value is already stripped of path
/// separators and illegal characters and length-capped. Path-planning takes a
/// `&Stem`, so a raw, unsanitized name can't reach filename construction.
#[derive(Debug, Clone)]
pub struct Stem(String);

impl Stem {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Display for Stem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl AsRef<Path> for Stem {
    fn as_ref(&self) -> &Path {
        Path::new(&self.0)
    }
}

/// Make a string safe to use as a filename component: strip path separators and
/// characters illegal on common filesystems, collapse whitespace, and cap length.
pub fn sanitize(name: &str) -> Stem {
    let mut out = String::with_capacity(name.len());
    let mut prev_space = false;
    for c in name.chars() {
        let mapped = match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => Some('-'),
            c if c.is_control() => None,
            c if c.is_whitespace() => Some(' '),
            c => Some(c),
        };
        if let Some(m) = mapped {
            if m == ' ' {
                if prev_space {
                    continue;
                }
                prev_space = true;
            } else {
                prev_space = false;
            }
            out.push(m);
        }
    }
    // Cap to a reasonable length (bytes), then trim junk from the edges.
    if out.len() > 150 {
        out.truncate(150);
        // Avoid slicing a char boundary mid-truncate.
        while !out.is_empty() && !out.is_char_boundary(out.len()) {
            out.pop();
        }
    }
    Stem(out.trim_matches([' ', '.']).to_string())
}

/// Sanitize `name` for use as a folder/file stem, falling back to `fallback`
/// when it sanitizes to empty. `fallback` is assumed already safe (a literal or
/// a base-62 id).
pub fn stem_or(name: &str, fallback: &str) -> Stem {
    let s = sanitize(name);
    if s.is_empty() {
        Stem(fallback.to_string())
    } else {
        s
    }
}

/// Playlist filename stem: `NN - Artist - Title` (Artist omitted if unknown),
/// sanitized. Falls back to the track id if the sanitized name is empty.
pub fn playlist_stem(n: usize, artist: Option<&str>, title: &str, uri: &SpotifyUriType) -> Stem {
    let named = match artist {
        Some(a) => format!("{a} - {title}"),
        None => title.to_string(),
    };
    let named = sanitize(&named);
    let named = if named.is_empty() { uri.id() } else { named.0 };
    Stem(format!("{n:02} - {named}"))
}

/// Create a collection's output folder (`<base>/<sanitized name>`, or `fallback`
/// if the name sanitizes to empty), ensuring it exists.
pub fn collection_folder(base: &Path, name: &str, fallback: &str) -> Result<PathBuf> {
    let folder = base.join(stem_or(name, fallback));
    std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    Ok(folder)
}

/// The outcome of choosing an output path: either record into it, or skip it
/// because the file already exists (both carry the resolved path).
#[derive(Debug, PartialEq, Eq)]
pub enum PathPlan {
    Record(PathBuf),
    SkipExisting(PathBuf),
}

/// Choose the output path `<dir>/<stem>.<ext>`, de-duping names claimed *this
/// run* (appending ` (2)`, ` (3)`, …) and honoring the skip-existing / overwrite
/// policy. `SkipExisting` means the file is already on disk (skip unless overwrite).
///
/// Numbering advances only against names in `used`, so two distinct same-stem
/// items in one run still get separate files; disk existence is what triggers a
/// skip. The claimed name is recorded in `used` even when skipping, so a later
/// duplicate advances past it correctly.
pub fn plan_out_path(
    dir: &Path,
    stem: &Stem,
    ext: Ext,
    used: &mut HashSet<String>,
    overwrite: bool,
) -> PathPlan {
    let mut candidate = stem.to_string();
    let mut n = 2;
    while used.contains(&candidate) {
        candidate = format!("{stem} ({n})");
        n += 1;
    }
    used.insert(candidate.clone());
    let path = dir.join(format!("{candidate}.{ext}"));
    if path.exists() && !overwrite {
        PathPlan::SkipExisting(path)
    } else {
        PathPlan::Record(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique temp directory for a test, removed on drop.
    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "downspot-test-{tag}-{}-{}",
                std::process::id(),
                std::time::Instant::now().elapsed().as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TmpDir(dir)
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn touch(path: &Path) {
        std::fs::write(path, b"").unwrap();
    }

    #[test]
    fn within_run_numbering_for_distinct_same_stem_items() {
        let dir = TmpDir::new("dedup");
        let song = sanitize("Song");
        let mut used = HashSet::new();
        let a = plan_out_path(&dir.0, &song, Ext::Wav, &mut used, false);
        let b = plan_out_path(&dir.0, &song, Ext::Wav, &mut used, false);
        assert_eq!(a, PathPlan::Record(dir.0.join("Song.wav")));
        assert_eq!(b, PathPlan::Record(dir.0.join("Song (2).wav")));
    }

    #[test]
    fn skips_when_final_file_already_on_disk() {
        let dir = TmpDir::new("skip");
        let song = sanitize("Song");
        touch(&dir.0.join("Song.wav"));
        let mut used = HashSet::new();
        // Default policy: existing file -> skip (carrying the path).
        assert_eq!(
            plan_out_path(&dir.0, &song, Ext::Wav, &mut used, false),
            PathPlan::SkipExisting(dir.0.join("Song.wav"))
        );
        // The slot is still claimed, so a genuine duplicate advances past it.
        assert_eq!(
            plan_out_path(&dir.0, &song, Ext::Wav, &mut used, false),
            PathPlan::Record(dir.0.join("Song (2).wav"))
        );
    }

    #[test]
    fn overwrite_reuses_existing_path() {
        let dir = TmpDir::new("overwrite");
        touch(&dir.0.join("Song.wav"));
        let mut used = HashSet::new();
        assert_eq!(
            plan_out_path(&dir.0, &sanitize("Song"), Ext::Wav, &mut used, true),
            PathPlan::Record(dir.0.join("Song.wav"))
        );
    }

    #[test]
    fn skip_checks_the_final_ext_not_the_temp_wav() {
        // Resume for MP3/FLAC keys off the finished file, not the sibling .wav.
        let dir = TmpDir::new("ext");
        touch(&dir.0.join("Song.mp3"));
        let mut used = HashSet::new();
        assert_eq!(
            plan_out_path(&dir.0, &sanitize("Song"), Ext::Mp3, &mut used, false),
            PathPlan::SkipExisting(dir.0.join("Song.mp3"))
        );
    }
}
