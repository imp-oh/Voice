//! Own code: cpal input device enumeration and capture stream creation.

use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample, StreamConfig};

use crate::bus::{AudioMsg, RawChunk, UiEvent};

/// Input-device inventory plus the OS default input endpoint at one point in time.
pub struct InputSnapshot {
    pub devices: Vec<String>,
    pub default: Option<String>,
}

/// Enumerate input devices and the current system default from the same cpal host.
pub fn input_snapshot() -> Result<InputSnapshot, String> {
    let host = cpal::default_host();
    let default = host
        .default_input_device()
        .and_then(|d| d.description().ok().map(|desc| desc.name().to_string()));
    let devices = host.input_devices().map_err(|e| format!("枚举输入设备失败：{e}"))?;
    let mut names: Vec<String> = Vec::new();
    for d in devices {
        let Ok(desc) = d.description() else { continue };
        let name = desc.name().to_string();
        if !names.iter().any(|n| n == &name) {
            names.push(name);
        }
    }
    Ok(InputSnapshot { devices: names, default })
}

/// Names of input-capable devices on the default host, deduplicated, in host order.
pub fn list_input_devices() -> Result<Vec<String>, String> {
    input_snapshot().map(|s| s.devices)
}

/// Name of the host's default input device, if any.
pub fn default_input_device_name() -> Option<String> {
    let host = cpal::default_host();
    host.default_input_device()
        .and_then(|d| d.description().ok().map(|desc| desc.name().to_string()))
}

/// Background poller for Bluetooth/headset plug and unplug events. cpal/WASAPI does not
/// surface endpoint-change notifications, so poll the default host ~1s and notify the UI
/// whenever the device list or the system default input changes.
pub fn spawn_device_watcher(ui_tx: Sender<UiEvent>) {
    let _ = thread::Builder::new().name("device-watch".into()).spawn(move || {
        let mut last: Option<(Vec<String>, Option<String>)> = None;
        let mut empty_streak: u32 = 0;
        loop {
            if let Ok(mut snap) = input_snapshot() {
                // Endpoint enumeration can transiently come back empty right after a stream
                // starts or while a Bluetooth endpoint reconnects; debounce empty snapshots.
                if snap.devices.is_empty() {
                    empty_streak += 1;
                    if empty_streak < 3 {
                        thread::sleep(Duration::from_millis(850));
                        continue;
                    }
                    snap.default = None;
                } else {
                    empty_streak = 0;
                    // If default lookup flickers to None while the previous default endpoint
                    // is still present, keep it rather than emitting a false change.
                    if snap.default.is_none() {
                        if let Some((_, Some(prev_default))) = &last {
                            if snap.devices.iter().any(|n| n == prev_default) {
                                snap.default = Some(prev_default.clone());
                            }
                        }
                    }
                }
                let cur = (snap.devices, snap.default);
                if last.as_ref() != Some(&cur) {
                    last = Some(cur.clone());
                    if ui_tx
                        .send(UiEvent::DevicesChanged { devices: cur.0, default: cur.1 })
                        .is_err()
                    {
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(850));
        }
    });
}

fn build_capture<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    sample_rate: u32,
    tx: Sender<AudioMsg>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = channels.max(1);
    let err_tx = tx.clone();
    // WASAPI can report a transient overrun every buffer; surface only the first per stream.
    let err_logged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let err_flag = err_logged.clone();
    let stream = device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                if data.is_empty() {
                    return;
                }
                let mut samples = Vec::with_capacity(data.len() / channels + 1);
                for frame in data.chunks(channels) {
                    let mut acc = 0f32;
                    for &s in frame {
                        acc += <f32 as FromSample<T>>::from_sample_(s);
                    }
                    samples.push(acc / frame.len() as f32);
                }
                let _ = tx.send(AudioMsg::Chunk(RawChunk { samples, sample_rate }));
            },
            move |err: cpal::Error| {
                if !err_flag.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let _ = err_tx.send(AudioMsg::Error(format!("音频流错误：{err}")));
                }
            },
            None,
        )
        .map_err(|e| format!("打开麦克风失败：{e}"))?;
    stream.play().map_err(|e| format!("启动采集失败：{e}"))?;
    Ok(stream)
}

/// Open and start a capture stream on the named input device. The returned stream must be
/// kept alive for as long as capture should continue; dropping it stops capture.
pub fn start_capture(device_name: &str, tx: Sender<AudioMsg>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let devices = host.input_devices().map_err(|e| format!("枚举输入设备失败：{e}"))?;
    let mut chosen: Option<cpal::Device> = None;
    for d in devices {
        if let Ok(desc) = d.description() {
            if desc.name() == device_name {
                chosen = Some(d);
                break;
            }
        }
    }
    let device = chosen.ok_or_else(|| format!("找不到输入设备：{device_name}"))?;
    let supported = device.default_input_config().map_err(|e| format!("读取设备配置失败：{e}"))?;
    let sample_format = supported.sample_format();
    let cfg: StreamConfig = supported.config();
    let channels = cfg.channels as usize;
    let sample_rate = cfg.sample_rate;
    match sample_format {
        cpal::SampleFormat::F32 => build_capture::<f32>(&device, cfg, channels, sample_rate, tx),
        cpal::SampleFormat::I16 => build_capture::<i16>(&device, cfg, channels, sample_rate, tx),
        cpal::SampleFormat::I32 => build_capture::<i32>(&device, cfg, channels, sample_rate, tx),
        cpal::SampleFormat::F64 => build_capture::<f64>(&device, cfg, channels, sample_rate, tx),
        cpal::SampleFormat::U16 => build_capture::<u16>(&device, cfg, channels, sample_rate, tx),
        cpal::SampleFormat::I8 => build_capture::<i8>(&device, cfg, channels, sample_rate, tx),
        cpal::SampleFormat::U8 => build_capture::<u8>(&device, cfg, channels, sample_rate, tx),
        other => Err(format!("不支持的采样格式：{other}")),
    }
}
