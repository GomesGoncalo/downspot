//! Command-line interface and the per-run configuration derived from it.

use std::ffi::OsStr;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

/// The file extension / container of a produced audio file. The single source of
/// truth for the format→extension mapping: the literal strings live only here,
/// and it is `AsRef<OsStr>` so it can be handed straight to `Path::with_extension`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Ext {
    Wav,
    Mp3,
    Flac,
}

impl Ext {
    pub fn as_str(self) -> &'static str {
        match self {
            Ext::Wav => "wav",
            Ext::Mp3 => "mp3",
            Ext::Flac => "flac",
        }
    }
}

impl std::fmt::Display for Ext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<OsStr> for Ext {
    fn as_ref(&self) -> &OsStr {
        OsStr::new(self.as_str())
    }
}

/// A companion file written next to the audio output, identified by its
/// extension. Like [`Ext`], the literals live only here and it is `AsRef<OsStr>`
/// / `Display` so it plugs into `Path::with_extension` and `format!` directly —
/// but it's a distinct type, so a sidecar extension can't be used as an audio
/// output extension or vice-versa.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Sidecar {
    /// Line-synced lyrics (`.lrc`), written next to a track.
    Lrc,
    /// Extended-M3U playlist (`.m3u`), written next to a collection.
    M3u,
}

impl Sidecar {
    pub fn as_str(self) -> &'static str {
        match self {
            Sidecar::Lrc => "lrc",
            Sidecar::M3u => "m3u",
        }
    }
}

impl std::fmt::Display for Sidecar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<OsStr> for Sidecar {
    fn as_ref(&self) -> &OsStr {
        OsStr::new(self.as_str())
    }
}

/// Output audio format as selected on the command line. This is an *edge* type:
/// it is lowered to a precise [`Encoded`] plan via [`Format::lower`] before any
/// recording logic runs, so the internal pipeline never re-checks the variant.
#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Wav,
    Mp3,
    Flac,
}

impl Format {
    /// Lower the CLI format to its encode plan: `None` for WAV (written directly),
    /// otherwise the encoder that will run. The single point where the open
    /// `Format` becomes a total, always-encodable [`Encoded`].
    fn lower(self, rate: Mp3Rate) -> Option<Encoded> {
        match self {
            Format::Wav => None,
            Format::Mp3 => Some(Encoded::Mp3(rate)),
            Format::Flac => Some(Encoded::Flac),
        }
    }
}

/// A validated MP3 CBR bitrate in kbps (8–320, the MPEG Layer III range).
/// The bound lives in the type: [`FromStr`] is the only public constructor, so a
/// `Kbps` value is in range everywhere, and clap parses `--bitrate` into one —
/// an out-of-range bitrate is rejected at parse time and never representable.
///
/// [`FromStr`]: std::str::FromStr
#[derive(Copy, Clone, Debug)]
pub struct Kbps(u32);

impl Kbps {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl std::str::FromStr for Kbps {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.parse::<u32>() {
            Ok(n) if (8..=320).contains(&n) => Ok(Kbps(n)),
            Ok(n) => Err(format!("bitrate must be between 8 and 320 kbps, got {n}")),
            Err(_) => Err(format!("`{s}` is not a whole number of kbps")),
        }
    }
}

impl std::fmt::Display for Kbps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A validated VBR quality level (0–9, 0 = best). Like [`Kbps`], the bound is a
/// property of the type, enforced once when clap parses `--vbr`.
#[derive(Copy, Clone, Debug)]
pub struct VbrQuality(u8);

impl VbrQuality {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl std::str::FromStr for VbrQuality {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.parse::<u8>() {
            Ok(q) if q <= 9 => Ok(VbrQuality(q)),
            Ok(q) => Err(format!("vbr quality must be between 0 and 9, got {q}")),
            Err(_) => Err(format!("`{s}` is not a vbr quality (0–9)")),
        }
    }
}

/// MP3 bitrate control: constant bitrate, or variable-bitrate quality. Replaces
/// a `bitrate + Option<vbr>` pair whose "vbr overrides bitrate" rule would
/// otherwise be enforced at encode time.
#[derive(Copy, Clone)]
pub enum Mp3Rate {
    Cbr(Kbps),
    Vbr(VbrQuality),
}

/// A format that requires an encode step — everything except WAV. Constructed
/// only via [`Format::lower`], so an "encode a WAV" state cannot be represented
/// and [`crate::encode::encode_and_tag`] needs no unreachable fallback.
#[derive(Copy, Clone)]
pub enum Encoded {
    Mp3(Mp3Rate),
    Flac,
}

impl Encoded {
    pub fn ext(self) -> Ext {
        match self {
            Encoded::Mp3(_) => Ext::Mp3,
            Encoded::Flac => Ext::Flac,
        }
    }
}

/// Which optional extras to fetch for each item. Skipping a fetch avoids the
/// network request entirely, not just the write.
#[derive(Copy, Clone)]
pub struct FetchOpts {
    pub cover: bool,
    pub lyrics: bool,
}

/// Record Spotify tracks or playlists into a private virtual device.
#[derive(Parser)]
#[command(name = "downspot", version, about)]
pub struct Cli {
    /// A spotify: URI, open.spotify.com URL, or bare id (track or playlist).
    /// Optional only when using `--completions`.
    pub input: Option<String>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Wav)]
    pub format: Format,

    /// MP3 CBR bitrate in kbps (8–320; ignored for wav/flac or when --vbr is set).
    #[arg(long, default_value_t = Kbps(320))]
    pub bitrate: Kbps,

    /// Encode MP3 as VBR at this quality (0 = best … 9), overriding --bitrate.
    #[arg(long)]
    pub vbr: Option<VbrQuality>,

    /// Directory to write into (default: current directory). For a playlist,
    /// a subfolder named after the playlist is created inside it.
    #[arg(short, long)]
    pub output: Option<PathBuf>,

    /// Decode as fast as the stream allows, writing PCM straight to disk
    /// instead of capturing a real-time PulseAudio device. Pitch and audio
    /// quality are unchanged; no PulseAudio/`parecord` is needed in this mode.
    #[arg(long)]
    pub fast: bool,

    /// Re-record and overwrite files that already exist. By default a track
    /// whose output file is already present is skipped (so re-running resumes).
    #[arg(long)]
    pub overwrite: bool,

    /// Resolve the input and print what would be recorded (track list, output
    /// paths, and which files already exist) without recording anything.
    #[arg(long)]
    pub dry_run: bool,

    /// Print a shell completion script to stdout and exit (no login needed).
    #[arg(long, value_enum, value_name = "SHELL")]
    pub completions: Option<clap_complete::Shell>,

    /// Log warnings and errors only (overrides the default info level).
    #[arg(short, long, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Log verbose debug output (overrides the default info level).
    #[arg(short, long)]
    pub verbose: bool,

    /// Don't fetch or write synced lyrics (`.lrc`) sidecars.
    #[arg(long)]
    pub no_lyrics: bool,

    /// Don't fetch cover art: no embedded art and no `cover.jpg`.
    #[arg(long)]
    pub no_cover: bool,
}

impl Cli {
    /// The `env_logger` default filter implied by `--quiet` / `--verbose`
    /// (an explicit `RUST_LOG` still overrides it).
    pub fn log_filter(&self) -> &'static str {
        if self.quiet {
            "downspot=warn,librespot=warn"
        } else if self.verbose {
            "downspot=debug,librespot=info"
        } else {
            "downspot=info,librespot=warn"
        }
    }
}

/// Per-run configuration, resolved once from [`Cli`] and shared (by reference)
/// across the recording pipeline.
pub struct RunConfig {
    /// The encode plan: `None` writes WAV directly, `Some` runs an encoder.
    pub encoded: Option<Encoded>,
    pub overwrite: bool,
    pub fetch: FetchOpts,
    pub base_dir: PathBuf,
}

impl RunConfig {
    pub fn from_cli(cli: &Cli) -> Self {
        // `Kbps` / `VbrQuality` already carry their validated bounds.
        let rate = match cli.vbr {
            Some(q) => Mp3Rate::Vbr(q),
            None => Mp3Rate::Cbr(cli.bitrate),
        };
        RunConfig {
            encoded: cli.format.lower(rate),
            overwrite: cli.overwrite,
            fetch: FetchOpts {
                cover: !cli.no_cover,
                lyrics: !cli.no_lyrics,
            },
            base_dir: cli.output.clone().unwrap_or_else(|| PathBuf::from(".")),
        }
    }

    /// The output file extension for this run (`wav` when nothing is encoded).
    pub fn ext(&self) -> Ext {
        self.encoded.map_or(Ext::Wav, Encoded::ext)
    }
}
