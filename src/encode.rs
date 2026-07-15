//! Encoding a captured WAV into MP3/FLAC and writing tags + cover art.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::cli::{Encoded, Mp3Rate};
use crate::metadata::Tags;

/// Encode `wav` into `out` per the [`Encoded`] plan, then embed `tags`. Runs the
/// `lame`/`flac` CLI, then writes tags in-process (id3 / metaflac). Blocking.
///
/// Takes [`Encoded`] rather than the CLI `Format`, so the match is total — WAV
/// (which is never encoded) is simply not representable here.
pub fn encode_and_tag(enc: Encoded, wav: &Path, out: &Path, tags: &Tags) -> Result<()> {
    match enc {
        Encoded::Mp3(rate) => {
            encode_mp3(wav, out, rate)?;
            tag_mp3(out, tags).with_context(|| format!("tagging {}", out.display()))?;
        }
        Encoded::Flac => {
            encode_flac(wav, out)?;
            tag_flac(out, tags).with_context(|| format!("tagging {}", out.display()))?;
        }
    }
    Ok(())
}

/// Encode a WAV to MP3 with `lame` at the given [`Mp3Rate`]. Tags are written
/// afterward by [`tag_mp3`].
fn encode_mp3(wav: &Path, mp3: &Path, rate: Mp3Rate) -> Result<()> {
    let mut cmd = Command::new("lame");
    cmd.arg("--silent");
    match rate {
        Mp3Rate::Vbr(q) => {
            cmd.args(["-V", &q.get().to_string()]);
        }
        Mp3Rate::Cbr(kbps) => {
            cmd.args(["--cbr", "-b", &kbps.get().to_string()]);
        }
    }
    cmd.arg(wav).arg(mp3);
    let out = cmd.output().context("running `lame` (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "lame failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Encode a WAV to FLAC with the `flac` CLI. Tags are written by [`tag_flac`].
fn encode_flac(wav: &Path, flac: &Path) -> Result<()> {
    let out = Command::new("flac")
        .arg("--silent")
        .arg("-f") // overwrite if it exists
        .arg("-o")
        .arg(flac)
        .arg(wav)
        .output()
        .context("running `flac` (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "flac failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Write ID3v2 tags (and embedded cover art) into an MP3.
fn tag_mp3(path: &Path, tags: &Tags) -> Result<()> {
    use id3::frame::{Picture, PictureType};
    use id3::{TagLike, Version};

    let mut tag = id3::Tag::read_from_path(path).unwrap_or_default();
    tag.set_title(&tags.title);
    if let Some(a) = &tags.artist {
        tag.set_artist(a);
    }
    if let Some(a) = &tags.album {
        tag.set_album(a);
    }
    if let Some(a) = &tags.album_artist {
        tag.set_album_artist(a);
    }
    if let Some(n) = tags.track_no {
        tag.set_track(n);
    }
    if let Some(d) = tags.disc_no {
        tag.set_disc(d);
    }
    if let Some(y) = tags.year {
        tag.set_year(y);
    }
    if let Some(art) = &tags.art {
        tag.add_frame(Picture {
            mime_type: "image/jpeg".to_string(),
            picture_type: PictureType::CoverFront,
            description: String::new(),
            data: art.as_ref().clone(),
        });
    }
    tag.write_to_path(path, Version::Id3v24)?;
    Ok(())
}

/// Write Vorbis comments (and an embedded cover picture) into a FLAC.
fn tag_flac(path: &Path, tags: &Tags) -> Result<()> {
    use metaflac::block::PictureType;

    let mut tag = metaflac::Tag::read_from_path(path)?;
    {
        let vc = tag.vorbis_comments_mut();
        vc.set_title(vec![tags.title.clone()]);
        if let Some(a) = &tags.artist {
            vc.set_artist(vec![a.clone()]);
        }
        if let Some(a) = &tags.album {
            vc.set_album(vec![a.clone()]);
        }
        if let Some(a) = &tags.album_artist {
            vc.set_album_artist(vec![a.clone()]);
        }
        if let Some(n) = tags.track_no {
            vc.set_track(n);
        }
        if let Some(d) = tags.disc_no {
            vc.set("DISCNUMBER", vec![d.to_string()]);
        }
        if let Some(y) = tags.year {
            vc.set("DATE", vec![y.to_string()]);
        }
    }
    if let Some(art) = &tags.art {
        tag.add_picture("image/jpeg", PictureType::CoverFront, art.as_ref().clone());
    }
    tag.save()?;
    Ok(())
}
