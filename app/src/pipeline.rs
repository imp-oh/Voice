//! Own code: audio -> resample 16 kHz -> VAD -> ASR job scheduling thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::bus::*;
use crate::resample::Resampler;
use crate::vad::{Vad, VadEvent, SAMPLE_RATE};

const PARTIAL_MIN_S: f32 = 0.45;
const PARTIAL_INTERVAL: Duration = Duration::from_millis(750);

/// Spawn the long-lived pipeline thread. It keeps running across call sessions.
pub fn spawn_pipeline(audio_rx: Receiver<AudioMsg>, ui_tx: Sender<UiEvent>, slot: SharedSlot) {
    thread::Builder::new()
        .name("asr-pipeline".into())
        .spawn(move || {
            let mut resampler: Option<(u32, Resampler)> = None;
            let mut vad = Vad::new();
            let mut resampled: Vec<f32> = Vec::new();
            let mut events: Vec<VadEvent> = Vec::new();
            let mut last_partial_at: Option<Instant> = None;

            while let Ok(msg) = audio_rx.recv() {
                match msg {
                    AudioMsg::Chunk(chunk) => {
                        let need_new = match &resampler {
                            Some((sr, _)) => *sr != chunk.sample_rate,
                            None => true,
                        };
                        if need_new {
                            resampler = Some((chunk.sample_rate, Resampler::new(chunk.sample_rate, SAMPLE_RATE)));
                        }
                        resampled.clear();
                        if let Some((_, r)) = resampler.as_mut() {
                            r.process(&chunk.samples, &mut resampled);
                        }
                        events.clear();
                        vad.feed(&resampled, &mut events);
                        handle_vad_events(&events, &vad, &ui_tx, &slot, &mut last_partial_at);
                    }
                    AudioMsg::Flush => {
                        events.clear();
                        vad.flush(&mut events);
                        handle_vad_events(&events, &vad, &ui_tx, &slot, &mut last_partial_at);
                        last_partial_at = None;
                        let _ = ui_tx.send(UiEvent::CaptureFlushed);
                    }
                    AudioMsg::Error(e) => {
                        let _ = ui_tx.send(UiEvent::Error(e));
                    }
                }
            }
        })
        .expect("spawn pipeline thread");
}

fn handle_vad_events(
    events: &[VadEvent],
    vad: &Vad,
    ui_tx: &Sender<UiEvent>,
    slot: &SharedSlot,
    last_partial_at: &mut Option<Instant>,
) {
    let (lock, cv) = &**slot;
    for ev in events {
        match ev {
            VadEvent::Level(level) => {
                let _ = ui_tx.send(UiEvent::Level(*level));
            }
            VadEvent::Started { id } => {
                *last_partial_at = None;
                if let Ok(mut s) = lock.lock() {
                    s.partial = None;
                }
                let _ = ui_tx.send(UiEvent::SpeechStart { utt: *id });
            }
            VadEvent::Progress { id } => {
                let audio = vad.utterance();
                let dur_s = audio.len() as f32 / SAMPLE_RATE as f32;
                if dur_s < PARTIAL_MIN_S {
                    continue;
                }
                let due = match *last_partial_at {
                    None => true,
                    Some(t) => t.elapsed() >= PARTIAL_INTERVAL,
                };
                if !due {
                    continue;
                }
                let job = Job { utt: *id, mode: Mode::Partial, audio: audio.to_vec() };
                if let Ok(mut s) = lock.lock() {
                    s.partial = Some(job);
                    cv.notify_one();
                }
                *last_partial_at = Some(Instant::now());
            }
            VadEvent::Ended { id, audio, duration_s, forced } => {
                *last_partial_at = None;
                if let Ok(mut s) = lock.lock() {
                    s.partial = None;
                    s.finals.push_back(Job { utt: *id, mode: Mode::Final, audio: audio.clone() });
                    cv.notify_one();
                }
                let _ = ui_tx.send(UiEvent::SpeechEnd { utt: *id, duration_s: *duration_s, forced: *forced });
            }
            VadEvent::Discarded { id } => {
                *last_partial_at = None;
                if let Ok(mut s) = lock.lock() {
                    s.partial = None;
                }
                let _ = ui_tx.send(UiEvent::Discard { utt: *id });
            }
        }
    }
}

/// Feed a WAV file (at its native sample rate) through the pipeline in real time, followed by
/// ~1.1 s of silence so the VAD closes the last utterance. Used when no microphone is present.
pub fn spawn_wav_feeder(
    path: PathBuf,
    audio_tx: Sender<AudioMsg>,
    ui_tx: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
) {
    let _ = thread::Builder::new().name("wav-feeder".into()).spawn(move || {
        let wav = match crate::wav::load_wav(&path) {
            Ok(w) => w,
            Err(e) => {
                let _ = ui_tx.send(UiEvent::Error(format!("读取 wav 失败：{e}")));
                let _ = ui_tx.send(UiEvent::WavReplayDone);
                let _ = audio_tx.send(AudioMsg::Flush);
                return;
            }
        };
        let sr = wav.sample_rate.max(1);
        let chunk_len = (sr as usize / 50).max(80); // 20 ms
        let t0 = Instant::now();
        let mut sent_ms: u64 = 0;

        let mut send_paced = |samples: Vec<f32>| -> bool {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            if audio_tx.send(AudioMsg::Chunk(RawChunk { samples, sample_rate: sr })).is_err() {
                return false;
            }
            sent_ms += 20;
            let target = Duration::from_millis(sent_ms);
            let now = t0.elapsed();
            if target > now {
                thread::sleep(target - now);
            }
            true
        };

        let mut idx = 0usize;
        while idx < wav.samples.len() {
            let end = (idx + chunk_len).min(wav.samples.len());
            if !send_paced(wav.samples[idx..end].to_vec()) {
                break;
            }
            idx = end;
        }
        // trailing silence so the hangover ends the utterance naturally
        let silence = vec![0f32; chunk_len];
        for _ in 0..55 {
            if !send_paced(silence.clone()) {
                break;
            }
        }
        let finished_naturally = !stop.load(Ordering::Relaxed);
        if finished_naturally {
            let _ = ui_tx.send(UiEvent::WavReplayDone);
        }
        let _ = audio_tx.send(AudioMsg::Flush);
    });
}
