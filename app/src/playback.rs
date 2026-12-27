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
    let stream = device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        PlayCmd::Play { id, sample_rate, samples } => {
                            if id != cur_id || sample_rate != cur_src_sr {
                                if id != cur_id {
                                    end_id = None;
                                    queue.clear();
                                }
                                cur_id = id;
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
                        }
                        PlayCmd::SetSpeed(s) => {
                            speed = s.clamp(0.5, 1.5);
                            rs.set_speed(speed);
                        }
                    }
                }
                let ch = channels.max(1);
                for frame in data.chunks_mut(ch) {
                    let s = queue.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0);
                    for slot in frame.iter_mut() {
                        *slot = <T as FromSample<f32>>::from_sample_(s);
                    }
                }
                if cur_id != 0 && end_id == Some(cur_id) && queue.is_empty() {
                    end_id = None;
                    let _ = ui_tx.send(UiEvent::SpeakFinished { id: cur_id });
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
