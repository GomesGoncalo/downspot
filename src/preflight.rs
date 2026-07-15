//! Up-front checks that the external tools a run needs are installed.

use std::process::{Command, Stdio};

use anyhow::{Result, bail};

use crate::cli::Encoded;

/// Verify an external CLI is on `PATH`, failing fast with an install hint.
/// Only a `NotFound` error is fatal; a tool that exits non-zero on `--version`
/// still counts as present.
fn ensure_tool(bin: &str, hint: &str) -> Result<()> {
    match Command::new(bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("`{bin}` not found — {hint}")
        }
        Err(e) => bail!("could not run `{bin}`: {e}"),
    }
}

/// Check up front that the external tools the chosen mode and encode plan require
/// are installed, so a long recording never fails at the encode step (or the
/// first track) for a missing binary. `--fast` with no encode needs nothing.
pub fn preflight_tools(fast: bool, encoded: Option<Encoded>) -> Result<()> {
    if !fast {
        let hint =
            "install PipeWire/PulseAudio tools (pipewire-pulse / pulseaudio-utils), or use --fast";
        ensure_tool("pactl", hint)?;
        ensure_tool("parecord", hint)?;
    }
    match encoded {
        Some(Encoded::Mp3(_)) => {
            ensure_tool("lame", "install it (pacman -S lame / apt install lame)")?
        }
        Some(Encoded::Flac) => {
            ensure_tool("flac", "install it (pacman -S flac / apt install flac)")?
        }
        None => {}
    }
    Ok(())
}
