//! Writing an extended-M3U playlist sidecar for a recorded collection.

use std::path::PathBuf;

use crate::cli::Sidecar;
use crate::metadata::ItemMeta;
use crate::naming::stem_or;

/// One line of an extended-M3U playlist: a track present in the folder.
pub struct M3uEntry {
    /// File name relative to the playlist (same folder).
    pub file: String,
    pub secs: u64,
    pub artist: Option<String>,
    pub title: String,
}

impl From<(&PathBuf, &ItemMeta)> for M3uEntry {
    fn from((out_path, item): (&PathBuf, &ItemMeta)) -> Self {
        M3uEntry {
            file: out_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            secs: item.duration_ms / 1000,
            artist: item.artist.clone(),
            title: item.name.clone(),
        }
    }
}

impl From<&M3uEntry> for String {
    fn from(e: &M3uEntry) -> String {
        let label = match &e.artist {
            Some(a) => format!("{a} - {}", e.title),
            None => e.title.clone(),
        };
        format!("#EXTINF:{},{label}\n{}\n", e.secs, e.file)
    }
}

pub struct M3uWriter {
    folder: PathBuf,
    name: String,
}

pub struct M3uFile<'a> {
    entries: &'a [M3uEntry],
}

impl<'a> From<M3uFile<'a>> for String {
    fn from(val: M3uFile<'a>) -> Self {
        let mut out = String::from("#EXTM3U\n");
        for e in val.entries {
            let entry: String = e.into();
            out.push_str(&entry);
        }
        out
    }
}

impl M3uFile<'_> {
    pub fn new(entries: &[M3uEntry]) -> M3uFile<'_> {
        M3uFile { entries }
    }
}

impl M3uWriter {
    pub fn new(folder: PathBuf, name: String) -> Self {
        Self { folder, name }
    }

    /// Render entries as extended-M3U text (`#EXTM3U` + `#EXTINF` per track).
    pub fn write(self, entries: M3uFile) -> Result<(), std::io::Error> {
        let path = self.folder.join(format!(
            "{}.{}",
            stem_or(&self.name, "playlist"),
            Sidecar::M3u
        ));

        let entries: String = entries.into();
        std::fs::write(&path, entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3u_format_has_extinf_and_relative_names() {
        let entries = vec![
            M3uEntry {
                file: "01 - A - One.mp3".to_string(),
                secs: 180,
                artist: Some("A".to_string()),
                title: "One".to_string(),
            },
            M3uEntry {
                file: "02 - Two.mp3".to_string(),
                secs: 95,
                artist: None,
                title: "Two".to_string(),
            },
        ];
        let text: String = M3uFile::new(&entries).into();
        assert_eq!(
            text,
            "#EXTM3U\n\
             #EXTINF:180,A - One\n\
             01 - A - One.mp3\n\
             #EXTINF:95,Two\n\
             02 - Two.mp3\n"
        );
    }
}
