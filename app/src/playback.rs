//! Own code: cpal output stream that plays streamed TTS PCM chunks back-to-back.
//!
//! The sidecar streams 24 kHz mono f32 chunks; this thread owns the default output device,
//! resamples streaming chunks (linear interpolation) to the device rate, queues them and
//! notifies the UI (`SpeakFinished`) once a marked utterance has drained completely.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use crate::bus::UiEvent;

pub enum PlayCmd {
    Play { id: u64, sample_rate: u32, samples: Vec<f32> },
    End { id: u64 },
    Stop,
    /// Change the live playback rate (0.5..1.5) without touching queued audio or position.
    SetSpeed(f32),
    /// Freeze output (hold the queue intact); the sidecar pauses synthesis too.
    Pause,
    /// Resume after a Pause from the exact queued sample.
    Resume,
}

pub struct PlaybackHandle {
    tx: Sender<PlayCmd>,
    #[allow(dead_code)]
    stream: cpal::Stream,
}

impl PlaybackHandle {
    pub fn play(&self, id: u64, sample_rate: u32, samples: Vec<f32>) {
        let _ = self.tx.send(PlayCmd::Play { id, sample_rate, samples });
    }

    pub fn end(&self, id: u64) {
        let _ = self.tx.send(PlayCmd::End { id });
    }

    pub fn stop(&self) {
        let _ = self.tx.send(PlayCmd::Stop);
    }

    pub fn set_speed(&self, speed: f32) {
        let _ = self.tx.send(PlayCmd::SetSpeed(speed.clamp(0.5, 1.5)));
    }

    pub fn pause(&self) {
        let _ = self.tx.send(PlayCmd::Pause);
    }

    pub fn resume(&self) {
        let _ = self.tx.send(PlayCmd::Resume);
    }
}

/// Streaming linear-interpolation resampler with a live playback-rate multiplier.
/// `base_step` converts source rate to device rate; `speed` multiplies how many source
/// samples are consumed per output sample, so changing speed takes effect on the very next
/// output sample while keeping the current fractional position and queued audio intact.
struct LinearResampler {
    base_step: f64,
    speed: f64,
    pos: f64,
    prev: f32,
    started: bool,
}

impl LinearResampler {
    fn new(src: u32, dst: u32) -> Self {
        let base_step = if src == 0 || dst == 0 { 1.0 } else { src as f64 / dst as f64 };
        Self { base_step, speed: 1.0, pos: 0.0, prev: 0.0, started: false }
    }

    fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.5, 2.0) as f64;
    }

    fn push(&mut self, src: &[f32], out: &mut VecDeque<f32>) {
        let step = self.base_step * self.speed;
        for &x in src {
            if !self.started {
                self.prev = x;
                self.started = true;
                self.pos = step;
                out.push_back(x);
                continue;
            }
            while self.pos < 1.0 {
                let v = self.prev + (x - self.prev) * self.pos as f32;
                out.push_back(v);
                self.pos += step;
            }
            self.pos -= 1.0;
            self.prev = x;
        }
    }
}

/// Start playback only after this much audio is buffered, like a streaming video.
const PREBUFFER_SECS: f64 = 1.5;
/// Pause (hold queued audio and emit silence) if the buffer drops below this while streaming.
const LOW_WATER_SECS: f64 = 0.35;
/// Resume from a rebuffer once this much audio has accumulated again.
const RESUME_SECS: f64 = 1.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BufferPhase {
    /// Waiting for the initial prebuffer (or end-of-utterance) before first sound.
    Initial,
    /// Playing buffered audio.
    Playing,
    /// Ran low on audio mid-stream; paused until `RESUME_SECS` accumulates.
    Rebuffering,
}

struct BufferGate {
    phase: BufferPhase,
}

impl BufferGate {
    fn new() -> Self {
        Self { phase: BufferPhase::Initial }
    }

    fn reset(&mut self) {
        self.phase = BufferPhase::Initial;
    }

    fn is_waiting(&self) -> bool {
        self.phase != BufferPhase::Playing
    }

    /// Advance the gate using the queued audio duration and end-of-stream flag.
    /// Returns true when samples should be emitted, false to hold silence with queue intact.
    fn should_play(&mut self, queued_frames: usize, out_sr: u32, ending: bool) -> bool {
        let buffered_s = queued_frames as f64 / out_sr.max(1) as f64;
        if ending {
            self.phase = BufferPhase::Playing;
            return true;
        }
        match self.phase {
            BufferPhase::Initial => {
                if buffered_s >= PREBUFFER_SECS {
                    self.phase = BufferPhase::Playing;
                }
            }
            BufferPhase::Playing => {
                if buffered_s < LOW_WATER_SECS {
                    self.phase = BufferPhase::Rebuffering;
                }
            }
            BufferPhase::Rebuffering => {
                if buffered_s >= RESUME_SECS {
                    self.phase = BufferPhase::Playing;
                }
            }
        }
        self.phase == BufferPhase::Playing
    }
}

fn build_output<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    out_sr: u32,
    rx: Receiver<PlayCmd>,
    ui_tx: Sender<UiEvent>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let mut queue: VecDeque<f32> = VecDeque::new();
    let mut cur_id: u64 = 0;
    let mut end_id: Option<u64> = None;
    let mut cur_src_sr = out_sr;
    let mut speed: f32 = 1.0;
    let mut rs = LinearResampler::new(out_sr, out_sr);
    let mut gate = BufferGate::new();
    let mut reported: Option<(u64, bool)> = None;
    let mut paused = false;
    let stream = device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        PlayCmd::Play { id, sample_rate, samples } => {
                            if id != cur_id {
                                if cur_id != 0 {
                                    end_id = None;
                                    queue.clear();
                                }
                                gate.reset();
                                reported = None;
                                cur_id = id;
                                cur_src_sr = sample_rate;
                                rs = LinearResampler::new(sample_rate, out_sr);
                                rs.set_speed(speed);
                            } else if sample_rate != cur_src_sr {
                                cur_src_sr = sample_rate;
                                rs = LinearResampler::new(sample_rate, out_sr);
                                rs.set_speed(speed);
                            }
                            rs.push(&samples, &mut queue);
                        }
                        PlayCmd::End { id } => {
                            if id == cur_id {
                                end_id = Some(id);
                            }
                        }
                        PlayCmd::Stop => {
                            cur_id = 0;
                            end_id = None;
                            queue.clear();
                            gate.reset();
                            reported = None;
                            paused = false;
                        }
                        PlayCmd::SetSpeed(s) => {
                            speed = s.clamp(0.5, 1.5);
                            rs.set_speed(speed);
                        }
                        PlayCmd::Pause => {
                            paused = true;
                        }
                        PlayCmd::Resume => {
                            paused = false;
                        }
                    }
                }
                let ending = cur_id != 0 && end_id == Some(cur_id);
                let playing = if paused || cur_id == 0 {
                    false
                } else {
                    gate.should_play(queue.len(), out_sr, ending)
                };
                if cur_id != 0 && !paused {
                    let waiting = gate.is_waiting();
                    if reported != Some((cur_id, waiting)) {
                        reported = Some((cur_id, waiting));
                        let buffered_ms =
                            (queue.len() as u64 * 1000 / out_sr.max(1) as u64) as u32;
                        let _ = ui_tx.send(UiEvent::PlaybackBuffering {
                            id: cur_id,
                            buffering: waiting,
                            buffered_ms,
                        });
                    }
                }
                let ch = channels.max(1);
                for frame in data.chunks_mut(ch) {
                    let s = if playing { queue.pop_front().unwrap_or(0.0) } else { 0.0 }
                        .clamp(-1.0, 1.0);
                    for slot in frame.iter_mut() {
                        *slot = <T as FromSample<f32>>::from_sample_(s);
                    }
                }
                if !paused && cur_id != 0 && end_id == Some(cur_id) && queue.is_empty() {
                    let finished_id = cur_id;
                    end_id = None;
                    cur_id = 0;
                    gate.reset();
                    reported = None;
                    let _ = ui_tx.send(UiEvent::SpeakFinished { id: finished_id });
                }
            },
            move |err| eprintln!("[playback] output stream error: {err}"),
            None,
        )
        .map_err(|e| format!("打开音频输出失败：{e}"))?;
    stream.play().map_err(|e| format!("启动音频输出失败：{e}"))?;
    Ok(stream)
}

/// Open the default output device and return a handle for feeding TTS audio chunks.
pub fn spawn_playback(ui_tx: Sender<UiEvent>) -> Result<PlaybackHandle, String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or_else(|| "未找到音频输出设备".to_string())?;
    let supported = device.default_output_config().map_err(|e| format!("读取输出设备配置失败：{e}"))?;
    let fmt = supported.sample_format();
    let cfg: StreamConfig = supported.config();
    let channels = cfg.channels as usize;
    let out_sr = cfg.sample_rate;
    let (tx, rx) = mpsc::channel();
    let stream = match fmt {
        SampleFormat::F32 => build_output::<f32>(&device, cfg, channels, out_sr, rx, ui_tx)?,
        SampleFormat::I16 => build_output::<i16>(&device, cfg, channels, out_sr, rx, ui_tx)?,
        SampleFormat::U16 => build_output::<u16>(&device, cfg, channels, out_sr, rx, ui_tx)?,
        SampleFormat::I32 => build_output::<i32>(&device, cfg, channels, out_sr, rx, ui_tx)?,
        SampleFormat::F64 => build_output::<f64>(&device, cfg, channels, out_sr, rx, ui_tx)?,
        other => return Err(format!("不支持的输出采样格式：{other}")),
    };
    Ok(PlaybackHandle { tx, stream })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_gate_prebuffers_then_holds_and_resumes() {
        let sr = 1000;
        let mut gate = BufferGate::new();
        assert!(gate.is_waiting());
        assert!(!gate.should_play(1000, sr, false), "1.0s < 1.5s prebuffer");
        assert!(!gate.should_play(1499, sr, false));
        assert!(gate.should_play(1500, sr, false), "prebuffer reached");
        assert!(!gate.is_waiting());
        assert!(gate.should_play(350, sr, false), "just above low water keeps playing");
        assert!(!gate.should_play(349, sr, false), "below low water enters rebuffer");
        assert!(gate.is_waiting());
        assert!(!gate.should_play(999, sr, false), "rebuffer waits for resume target");
        assert!(gate.should_play(1000, sr, false), "resumes at 1.0s");
        gate.reset();
        assert!(!gate.should_play(0, sr, false));
        assert!(gate.should_play(0, sr, true), "end-of-stream releases buffered tail immediately");
    }

    #[test]
    fn set_speed_changes_output_size_in_place() {
        let mut rs = LinearResampler::new(24000, 48000);
        let mut out = VecDeque::new();
        rs.push(&vec![0.25f32; 4800], &mut out);
        let normal = out.len();
        assert!((normal as i64 - 9600).abs() <= 2, "normal={normal}");

        // Live speed 1.5x (no reset): the same 4800 source samples produce ~2/3 as many outputs.
        out.clear();
        rs.set_speed(1.5);
        rs.push(&vec![0.25f32; 4800], &mut out);
        let fast = out.len();
        assert!((fast as i64 - 6400).abs() <= 2, "fast={fast}");

        // Slower 0.75x produces ~4/3 of the 1.0x output count, still without rebuilding state.
        out.clear();
        rs.set_speed(0.75);
        rs.push(&vec![0.25f32; 4800], &mut out);
        let slow = out.len();
        assert!((slow as i64 - 12800).abs() <= 2, "slow={slow}");
        assert!(out.iter().all(|v| (*v - 0.25).abs() < 1e-6));
    }
}
