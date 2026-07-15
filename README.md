# downspot

Play a Spotify track, episode, album or playlist and record it to WAV, MP3, or FLAC files, named and tagged after the Spotify metadata.

`downspot` embeds [librespot](https://github.com/librespot-org/librespot) (an open-source Spotify client) and either decodes the stream straight to disk (`--fast`) or captures it in real time through a throwaway PipeWire/PulseAudio null sink — no desktop Spotify app required. MP3/FLAC output carries full tags (title, artist, album, track/disc number, year) with embedded cover art, and synced lyrics are saved as `.lrc` sidecars when available.

## How it works

```
 ┌───────────┐   streams into   ┌──────────────────┐   .monitor    ┌───────────┐
 │ librespot │ ───────────────▶ │ null sink        │ ────────────▶ │ parecord  │ ──▶ out.wav
 │ (in-proc) │  pulseaudio bknd │ "downspot"       │   capture     │           │
 └───────────┘                  └──────────────────┘               └───────────┘
```

1. Create a `module-null-sink` named `downspot` (the "virtual device").
2. librespot logs in (OAuth) and plays each track into that sink.
3. The audio is written to a WAV file (named from the Spotify metadata) — either
   decoded directly (`--fast`) or captured from `downspot.monitor` by `parecord`.
4. With `--format mp3`/`flac`, `lame`/`flac` encodes the WAV in the background
   (concurrently with the next track), then full tags + embedded cover art are
   written. Synced lyrics are saved next to the file as `.lrc` when available.
5. On finish (or Ctrl-C) the recorder is flushed and the sink is unloaded. For an
   album or playlist, tracks are recorded one after another into a folder named
   after it, and the cover art is saved as `cover.jpg`. Unplayable items are
   skipped rather than stalling the run.

## Requirements

- **Spotify Premium** — librespot refuses to stream audio on free accounts.
- **PipeWire or PulseAudio** with the `pactl` / `parecord` CLI tools (`pipewire-pulse` on most distros).
- **Rust** (2024 edition) and the `libpulse-simple` development headers (for the librespot pulseaudio backend).

  On Arch: `pacman -S libpulse` &nbsp;·&nbsp; Debian/Ubuntu: `apt install libpulse-dev`
- **`lame`** — only needed for `--format mp3` (`pacman -S lame` / `apt install lame`).
- **`flac`** — only needed for `--format flac` (`pacman -S flac` / `apt install flac`).

> `--fast` needs none of the PulseAudio tools (`pactl`/`parecord`/`libpulse`);
> it decodes in-process. They are only required for the default real-time mode.

## Build

```bash
cargo build --release
```

The binary is `target/release/downspot`.

## Usage

```bash
downspot [--format wav|mp3|flac] [--fast] [--overwrite] [--dry-run] [-o <dir>] <input>
```

`<input>` may be a **track**, a podcast/audiobook **episode**, an **album**, or a
**playlist** (playlists may mix tracks and episodes), in any of these forms:

| Form          | Example                                                     |
| ------------- | ---------------------------------------------------------- |
| Spotify URI   | `spotify:album:4cOdK2wGLETKBW3PvgPWqT`                      |
| Share URL     | `https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M` |
| Bare id       | `4cOdK2wGLETKBW3PvgPWqT` (treated as a track)              |

Options:

| Flag              | Default   | Meaning                                              |
| ----------------- | --------- | ---------------------------------------------------- |
| `--format`        | `wav`     | Output format: `wav`, `mp3`, or `flac`.              |
| `--bitrate`       | `320`     | MP3 CBR bitrate in kbps (ignored for wav/flac/`--vbr`). |
| `--vbr`           | off       | Encode MP3 as VBR at quality `0`–`9` (0 = best), overriding `--bitrate`. |
| `-o`, `--output`  | `.` (CWD) | Directory to write into.                             |
| `--fast`          | off       | Decode straight to disk, faster than real time (see below). |
| `--overwrite`     | off       | Re-record files that already exist (default skips them — see below). |
| `--dry-run`       | off       | Print what would be recorded (and which files already exist) without recording. |
| `--completions`   | —         | Print a shell completion script (`bash`/`zsh`/`fish`/…) and exit. |
| `-q`, `--quiet`   | off       | Log warnings/errors only. |
| `-v`, `--verbose` | off       | Log verbose debug output. |
| `--no-lyrics`     | off       | Don't fetch or write `.lrc` lyric sidecars. |
| `--no-cover`      | off       | Don't fetch cover art (no embedded art, no `cover.jpg`). |

Files are named from the Spotify metadata:

- **Single track/episode** → `<Title>.<ext>` in the output directory.
- **Album / playlist** → a `<Name>/` folder containing `NN - Artist - Title.<ext>`, one per track in order, plus the `cover.jpg` when one is available.

```bash
# record a track to "<Title>.wav" in the current directory
downspot spotify:track:4cOdK2wGLETKBW3PvgPWqT

# record a track as a tagged MP3 into ~/Music
downspot --format mp3 -o ~/Music https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT

# record a whole album as FLAC into ~/Music/<Album name>/
downspot --fast --format flac -o ~/Music https://open.spotify.com/album/...
```

Press **Ctrl-C** to stop early. Mid-collection, the current track is finalized (its
file is kept) and remaining tracks are skipped.

Every run renders **progress bars** — a per-track recording bar, a concurrent
`→mp3`/`→flac` bar per background encode, and an overall `N/total` bar (with
elapsed/ETA) for albums/playlists. Status lines are color-coded (green ✓ saved,
dim · skipped, red ✗ failed) on a terminal, and plain when redirected or under
`NO_COLOR`.

### Previewing a run (`--dry-run`)

`--dry-run` resolves the input and prints the match line and every planned output
path — flagging files that already exist (and would be skipped) — without
recording anything. Useful to confirm you targeted the right album/playlist, or
to see what a resumed run would still fetch.

```bash
downspot --dry-run https://open.spotify.com/album/4cOdK2wGLETKBW3PvgPWqT
```

### Metadata, cover art & lyrics

MP3 and FLAC outputs are tagged with title, artist, album, album-artist,
track/disc number, and year, and the album cover is embedded in each file. WAV
output is left untagged (WAV has no standard tag container). When a track has
line-synced lyrics, they're written next to the audio as a `.lrc` sidecar. Pass
`--no-cover` / `--no-lyrics` to skip those fetches entirely.

For an album or playlist, a `<name>.m3u` playlist file is written into the folder
listing the tracks in order, so media players load the collection as intended.

### Shell completions

Print a completion script for your shell (no login required) and source it:

```bash
downspot --completions zsh  > ~/.zfunc/_downspot     # or bash / fish / …
```

### Fast mode (`--fast`)

By default recording is done in **real time** by capturing a PulseAudio device.
With `--fast`, `downspot` skips the virtual device entirely and writes librespot's
decoded PCM straight to the WAV file as fast as the track downloads and decodes —
typically **several times faster than real time** (the exact speedup depends on
your network and CPU). Because the samples are the same natively-decoded
44.1 kHz / 16-bit stereo, **pitch and audio quality are identical** to a real-time
recording — nothing is sped up and resampled, so there is no quality loss.

Fast mode needs **no PulseAudio, `parecord`, or `pactl`** at all (it is pure
in-process decoding), so it also works on machines without an audio server.

```bash
# record a track as fast as it downloads
downspot --fast spotify:track:4cOdK2wGLETKBW3PvgPWqT

# a whole playlist to tagged MP3s, quickly
downspot --fast --format mp3 -o ~/Music https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M
```

### First run: login

On the first run `downspot` opens your browser for a Spotify OAuth login
(loopback redirect on `http://127.0.0.1:5588/login`). Reusable credentials are
cached under `~/.cache/downspot`, so subsequent runs are non-interactive.

### Logging

Use `-q`/`--quiet` (warnings and errors only) or `-v`/`--verbose` (debug output)
for quick verbosity control. For finer-grained control, set `RUST_LOG` (which
overrides the flags):

```bash
RUST_LOG=downspot=info,librespot=info downspot <track>
```

## Notes & limitations

- By default recording happens in **real time** — capturing a 3-minute track takes
  3 minutes, and a playlist takes as long as it plays end to end. Use `--fast` to
  decode straight to disk faster than real time (see [Fast mode](#fast-mode---fast)).
- In the default (real-time) mode the null sink is `SUSPENDED` while idle and
  activates once playback starts, so the very start of the file may contain a brief
  moment of silence. Trim if needed. `--fast` does not have this artifact.
- WAV output is CD-quality PCM: `s16le`, 2 channels, 44.1 kHz. MP3 defaults to
  320 kbps CBR (configurable via `--bitrate`/`--vbr`); FLAC is lossless. All decode
  from the same 44.1 kHz/16-bit source, so quality is identical across formats.
- Tracks whose output file already exists are **skipped**, so re-running a command
  resumes an interrupted album/playlist instead of duplicating files. Pass
  `--overwrite` to re-record them in place. A collection prints a summary when it
  finishes: how many tracks were recorded, skipped, or unavailable, and how long it took.
- Required external tools are **checked up front**: `downspot` aborts immediately
  with an install hint if `lame`/`flac` (for the chosen format) or `pactl`/`parecord`
  (real-time mode) are missing, rather than failing partway through a recording.
- Items Spotify reports as **unavailable** (region-locked, not in your library,
  pulled content) are skipped with a note; the run continues.
- Very large playlists may be **truncated** by Spotify; only the returned tracks are
  recorded, and a warning is logged.
- The virtual sink named `downspot` is created on start and unloaded on exit
  (including on error / Ctrl-C).

## Legal

Recording streamed audio may violate the Spotify Terms of Service and, depending
on your use, copyright law. Use this only with content and in ways you are
authorized to.

## Implementation

The program is split into focused modules under [`src/`](src/), wired together by
[`src/main.rs`](src/main.rs):

- `cli` — argument parsing and the resolved `RunConfig`
- `resolve` — parse a URI/URL/id into a `Target`
- `metadata` — fetch item metadata, tags, cover art, and synced lyrics
- `naming` — filename sanitizing and output-path planning (skip/overwrite policy)
- `capture` — real-time (null sink + `parecord`) and `--fast` (in-process) capture
- `encode` — transcode to MP3/FLAC and write tags
- `record` — the `Recorder` pipeline (per-track capture, background encodes, progress)
- `preview` — `--dry-run` listing · `m3u` — playlist sidecar · `ui` — status/styling
- `session` — librespot OAuth login · `preflight` — external-tool checks

Key dependencies:

- `librespot` (`pulseaudio-backend`, `rustls-tls-native-roots`) — Spotify client
- `librespot-oauth` — OAuth authorization-code (PKCE) login
- `tokio` — async runtime
- `anyhow` — error handling
- `clap` / `clap_complete` — CLI parsing and shell completions
- `indicatif` / `console` — progress bars and colored output

> The `vergen` build dependency is pinned to `9.0.6` in `Cargo.lock`; newer
> releases break librespot 0.8.0's build script.
