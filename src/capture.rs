//! Audio capture strategies: real-time via a PulseAudio null sink + `parecord`,
//! or fast in-process decoding straight to a WAV file.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use librespot::playback::{
    audio_backend::{Sink, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
};

/// Audio sample rate librespot decodes to (fixed at CD quality).
pub const SAMPLE_RATE: u32 = 44100;
/// Interleaved stereo.
pub const CHANNELS: u16 = 2;
/// Name of the null sink we create. Its monitor is `<SINK_NAME>.monitor`.
pub const SINK_NAME: &str = "downspot";
/// How long to let the sink drain buffered frames into the recorder after stop.
const DRAIN: Duration = Duration::from_millis(700);

/// Shared between the `--fast` [`WavSink`] (running on the player thread) and
/// `main`: the WAV file currently being written and a running frame count used
/// to drive the per-track progress bar.
#[derive(Default)]
pub struct RecordState {
    writer: Option<hound::WavWriter<BufWriter<File>>>,
    /// Interleaved-stereo frames written so far for the current track.
    frames: u64,
}

/// A librespot audio backend that writes decoded PCM straight to a WAV file as
/// fast as the stream decodes (no real-time device, so no 1x throttle). Samples
/// are native 44.1 kHz s16 — same decode/convert path as the real-time backend,
/// so pitch and quality are unchanged.
pub struct WavSink {
    pub state: Arc<Mutex<RecordState>>,
}

impl Sink for WavSink {
    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        if let AudioPacket::Samples(samples) = packet {
            let pcm = converter.f64_to_s16(&samples);
            let mut st = self.state.lock().unwrap();
            if let Some(writer) = st.writer.as_mut() {
                for v in &pcm {
                    let _ = writer.write_sample(*v);
                }
                st.frames += (pcm.len() / CHANNELS as usize) as u64;
            }
        }
        Ok(())
    }
}

/// Where a per-track progress bar reads its position from.
pub enum ProgressSource {
    /// `--fast`: interleaved frames decoded so far (converted to elapsed ms).
    Frames(Arc<Mutex<RecordState>>),
    /// Real-time capture: wall-clock elapsed (≈ playback position).
    Elapsed(Instant),
}

impl ProgressSource {
    /// The current capture position in milliseconds.
    pub fn position_ms(&self) -> u64 {
        match self {
            ProgressSource::Frames(state) => {
                state.lock().unwrap().frames.saturating_mul(1000) / SAMPLE_RATE as u64
            }
            ProgressSource::Elapsed(start) => start.elapsed().as_millis() as u64,
        }
    }
}

/// The two capture strategies. `Realtime` records the null sink's monitor with
/// `parecord` in wall-clock time; `Fast` writes decoded PCM directly via the
/// [`WavSink`] installed in the player, bounded only by download + decode speed.
pub enum Capture {
    Realtime(NullSink),
    Fast(Arc<Mutex<RecordState>>),
}

impl Capture {
    /// Begin capturing the current track into `wav`.
    pub fn start(&mut self, wav: &Path) -> Result<()> {
        match self {
            Capture::Realtime(sink) => sink
                .start_recording(wav)
                .with_context(|| format!("starting recorder into {}", wav.display())),
            Capture::Fast(state) => {
                let spec = hound::WavSpec {
                    channels: CHANNELS,
                    sample_rate: SAMPLE_RATE,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                let writer = hound::WavWriter::create(wav, spec)
                    .with_context(|| format!("creating {}", wav.display()))?;
                let mut st = state.lock().unwrap();
                st.writer = Some(writer);
                st.frames = 0;
                Ok(())
            }
        }
    }

    /// A progress source reading this capture's live position.
    pub fn progress_source(&self) -> ProgressSource {
        match self {
            Capture::Fast(state) => ProgressSource::Frames(state.clone()),
            Capture::Realtime(_) => ProgressSource::Elapsed(Instant::now()),
        }
    }

    /// Finish the current capture and flush `wav` to a valid file.
    pub async fn finalize(&mut self, wav: &Path) -> Result<()> {
        match self {
            Capture::Realtime(sink) => {
                // Let the sink drain the last buffered frames into the recorder,
                // then SIGINT the recorder so it flushes/patches the WAV header.
                tokio::time::sleep(DRAIN).await;
                sink.stop_recorder_gracefully();
                Ok(())
            }
            Capture::Fast(state) => {
                // By the time end-of-track fires, all packets have been written
                // synchronously — just patch the WAV header. No drain needed.
                let writer = state.lock().unwrap().writer.take();
                if let Some(writer) = writer {
                    writer
                        .finalize()
                        .with_context(|| format!("finalizing {}", wav.display()))?;
                }
                Ok(())
            }
        }
    }
}

/// A PulseAudio/PipeWire `module-null-sink` plus an optional `parecord` child
/// capturing its monitor. Drops clean up both, even on error.
pub struct NullSink {
    module_id: String,
    monitor: String,
    recorder: Option<Child>,
}

impl NullSink {
    pub fn create(name: &str) -> Result<Self> {
        let out = Command::new("pactl")
            .args([
                "load-module",
                "module-null-sink",
                &format!("sink_name={name}"),
                &format!("sink_properties=device.description={name}"),
                "rate=44100",
                "channels=2",
                "format=s16le",
            ])
            .output()
            .context("running `pactl load-module` (is PulseAudio/PipeWire running?)")?;
        if !out.status.success() {
            bail!(
                "pactl load-module failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let module_id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if module_id.is_empty() {
            bail!("pactl did not return a module id");
        }
        Ok(Self {
            module_id,
            monitor: format!("{name}.monitor"),
            recorder: None,
        })
    }

    fn start_recording(&mut self, out_path: &Path) -> Result<()> {
        let child = Command::new("parecord")
            .arg(format!("--device={}", self.monitor))
            .arg("--file-format=wav")
            .arg(out_path)
            .stdin(Stdio::null())
            .spawn()
            .context("spawning `parecord`")?;
        self.recorder = Some(child);
        Ok(())
    }

    /// Gracefully stop the recorder (SIGINT lets parecord flush the WAV header).
    /// The null sink itself is unloaded when the `NullSink` is dropped.
    fn stop_recorder_gracefully(&mut self) {
        if let Some(mut child) = self.recorder.take() {
            // SIGINT so parecord flushes and patches the WAV length header.
            let _ = Command::new("kill")
                .args(["-INT", &child.id().to_string()])
                .status();
            let _ = child.wait();
        }
    }

    fn unload(&self) {
        let _ = Command::new("pactl")
            .args(["unload-module", &self.module_id])
            .status();
    }
}

impl Drop for NullSink {
    fn drop(&mut self) {
        // Error-path cleanup: if the recorder wasn't stopped, kill it + unload.
        if let Some(mut child) = self.recorder.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.unload();
    }
}
