//! Own code: energy VAD on 16 kHz mono audio.
//!
//! Frames are 20 ms. Speech starts when frame RMS exceeds an adaptive threshold
//! (noise floor * 3, min 0.008); it ends after 700 ms of silence, or is forced to
//! end at 30 s. A 300 ms pre-roll is prepended so the first syllable is not clipped.

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_LEN: usize = 320; // 20 ms @ 16 kHz
const FRAME_S: f32 = 0.02;
const PREROLL_SAMPLES: usize = 4_800; // 300 ms
const HANGOVER_FRAMES: u32 = 35; // 700 ms
const MIN_VOICED_FRAMES: u32 = 13; // 260 ms of loud frames
const MIN_UTTERANCE_S: f32 = 0.40;
const MAX_UTTERANCE_S: f32 = 30.0;
const MIN_THRESHOLD: f32 = 0.008;
const LEVEL_FULL_SCALE_RMS: f32 = 0.05;
const TRAILING_SILENCE_KEEP_FRAMES: u32 = 12; // keep 240 ms of tail

#[derive(Debug, Clone)]
pub enum VadEvent {
    /// Normalized VU level in 0..=1 for the UI meter (one per frame).
    Level(f32),
    /// A new utterance began. `id` is unique and increasing.
    Started { id: u64 },
    /// The active utterance grew by one frame; snapshot via [`Vad::utterance`].
    Progress { id: u64 },
    /// Utterance finished and removed from the VAD; `audio` is the full 16 kHz mono clip.
    Ended { id: u64, audio: Vec<f32>, duration_s: f32, forced: bool },
    /// Too short to be speech; dropped.
    Discarded { id: u64 },
}

pub struct Vad {
    noise_floor: f32,
    in_speech: bool,
    silence_frames: u32,
    voiced_frames: u32,
    next_id: u64,
    active_id: u64,
    buffer: Vec<f32>,
    preroll: Vec<f32>,
    pending: Vec<f32>,
}

impl Default for Vad {
    fn default() -> Self {
        Self::new()
    }
}

impl Vad {
    pub fn new() -> Self {
        Self {
            noise_floor: 0.005,
            in_speech: false,
            silence_frames: 0,
            voiced_frames: 0,
            next_id: 0,
            active_id: 0,
            buffer: Vec::new(),
            preroll: Vec::new(),
            pending: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    pub fn utterance(&self) -> &[f32] {
        &self.buffer
    }

    fn threshold(&self) -> f32 {
        (self.noise_floor * 3.0).max(MIN_THRESHOLD)
    }

    pub fn feed(&mut self, samples: &[f32], events: &mut Vec<VadEvent>) {
        if samples.is_empty() {
            return;
        }
        self.pending.extend_from_slice(samples);
        let mut consumed = 0usize;
        let mut frame = [0f32; FRAME_LEN];
        while self.pending.len() - consumed >= FRAME_LEN {
            frame.copy_from_slice(&self.pending[consumed..consumed + FRAME_LEN]);
            consumed += FRAME_LEN;
            let rms = (frame.iter().map(|s| s * s).sum::<f32>() / FRAME_LEN as f32).sqrt();
            self.process_frame(&frame, rms, events);
        }
        if consumed > 0 {
            self.pending.drain(..consumed);
        }
    }

    fn process_frame(&mut self, frame: &[f32], rms: f32, events: &mut Vec<VadEvent>) {
        events.push(VadEvent::Level((rms / LEVEL_FULL_SCALE_RMS).min(1.0)));

        if !self.in_speech {
            self.noise_floor = (self.noise_floor * 0.95 + rms * 0.05).clamp(0.0005, 0.06);
            if rms > self.threshold() {
                self.next_id += 1;
                self.active_id = self.next_id;
                self.in_speech = true;
                self.silence_frames = 0;
                self.voiced_frames = 1;
                self.buffer.clear();
                self.buffer.extend_from_slice(&self.preroll);
                self.buffer.extend_from_slice(frame);
                self.preroll.clear();
                events.push(VadEvent::Started { id: self.active_id });
                events.push(VadEvent::Progress { id: self.active_id });
            } else {
                self.preroll.extend_from_slice(frame);
                if self.preroll.len() > PREROLL_SAMPLES {
                    let drop = self.preroll.len() - PREROLL_SAMPLES;
                    self.preroll.drain(..drop);
                }
            }
            return;
        }

        self.buffer.extend_from_slice(frame);
        if rms > self.threshold() {
            self.silence_frames = 0;
            self.voiced_frames += 1;
        } else {
            self.silence_frames += 1;
        }
        let duration_s = self.buffer.len() as f32 / SAMPLE_RATE as f32;
        let voiced_s = self.voiced_frames as f32 * FRAME_S;

        if self.silence_frames >= HANGOVER_FRAMES {
            if voiced_s >= MIN_VOICED_FRAMES as f32 * FRAME_S && duration_s >= MIN_UTTERANCE_S {
                let (audio, duration_s) = self.take_utterance(false);
                events.push(VadEvent::Ended { id: self.active_id, audio, duration_s, forced: false });
            } else {
                let id = self.active_id;
                self.buffer.clear();
                self.in_speech = false;
                self.silence_frames = 0;
                self.voiced_frames = 0;
                events.push(VadEvent::Discarded { id });
            }
        } else if duration_s >= MAX_UTTERANCE_S {
            let (audio, duration_s) = self.take_utterance(true);
            events.push(VadEvent::Ended { id: self.active_id, audio, duration_s, forced: true });
        } else {
            events.push(VadEvent::Progress { id: self.active_id });
        }
    }

    fn take_utterance(&mut self, forced: bool) -> (Vec<f32>, f32) {
        if !forced {
            let extra = self.silence_frames.saturating_sub(TRAILING_SILENCE_KEEP_FRAMES) as usize * FRAME_LEN;
            if self.buffer.len() > extra {
                self.buffer.truncate(self.buffer.len() - extra);
            }
        }
        let audio = std::mem::take(&mut self.buffer);
        let duration_s = audio.len() as f32 / SAMPLE_RATE as f32;
        self.in_speech = false;
        self.silence_frames = 0;
        self.voiced_frames = 0;
        self.preroll.clear();
        (audio, duration_s)
    }

    /// End any in-flight utterance immediately (e.g. the user hung up) and drop buffered audio.
    pub fn flush(&mut self, events: &mut Vec<VadEvent>) {
        self.pending.clear();
        if self.in_speech {
            let voiced_s = self.voiced_frames as f32 * FRAME_S;
            let duration_s = self.buffer.len() as f32 / SAMPLE_RATE as f32;
            if voiced_s >= MIN_VOICED_FRAMES as f32 * FRAME_S && duration_s >= MIN_UTTERANCE_S {
                let (audio, duration_s) = self.take_utterance(true);
                events.push(VadEvent::Ended { id: self.active_id, audio, duration_s, forced: true });
            } else {
                let id = self.active_id;
                self.buffer.clear();
                self.in_speech = false;
                self.silence_frames = 0;
                self.voiced_frames = 0;
                events.push(VadEvent::Discarded { id });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amp: f32, secs: f32) -> Vec<f32> {
        (0..(SAMPLE_RATE as f32 * secs) as usize)
            .map(|i| amp * (i as f32 * 0.1).sin())
            .collect()
    }

    #[test]
    fn detects_speech_and_ends_after_hangover() {
        let mut vad = Vad::new();
        let mut ev = Vec::new();
        vad.feed(&vec![0.0; SAMPLE_RATE as usize], &mut ev); // 1 s silence
        assert!(!ev.iter().any(|e| matches!(e, VadEvent::Started { .. })));

        ev.clear();
        vad.feed(&sine(0.1, 1.0), &mut ev);
        assert!(ev.iter().any(|e| matches!(e, VadEvent::Started { .. })));
        assert!(ev.iter().any(|e| matches!(e, VadEvent::Progress { .. })));
        assert!(!ev.iter().any(|e| matches!(e, VadEvent::Ended { .. })));

        ev.clear();
        vad.feed(&vec![0.0; (SAMPLE_RATE as f32 * 0.8) as usize], &mut ev);
        let ended: Vec<_> = ev.iter().filter_map(|e| match e {
            VadEvent::Ended { id, audio, duration_s, forced } => Some((*id, audio.len(), *duration_s, *forced)),
            _ => None,
        }).collect();
        assert_eq!(ended.len(), 1, "expected one Ended, events: {ev:?}");
        let (_, len, dur, forced) = ended[0];
        assert!(!forced);
        // 300 ms pre-roll + 1.0 s of speech + 240 ms kept tail = ~1.54 s
        assert!(dur >= 1.40 && dur < 1.65, "dur {dur}");
        assert!((len as f32 / SAMPLE_RATE as f32 - dur).abs() < 1e-3);
        assert!(!vad.in_speech());
    }

    #[test]
    fn discards_short_blips() {
        let mut vad = Vad::new();
        let mut ev = Vec::new();
        vad.feed(&sine(0.1, 0.06), &mut ev);
        ev.clear();
        vad.feed(&vec![0.0; (SAMPLE_RATE as f32 * 1.0) as usize], &mut ev);
        assert!(ev.iter().any(|e| matches!(e, VadEvent::Discarded { .. })), "{ev:?}");
        assert!(!ev.iter().any(|e| matches!(e, VadEvent::Ended { .. })));
    }

    #[test]
    fn flush_forces_end() {
        let mut vad = Vad::new();
        let mut ev = Vec::new();
        vad.feed(&sine(0.1, 1.0), &mut ev);
        ev.clear();
        vad.flush(&mut ev);
        assert!(ev.iter().any(|e| matches!(e, VadEvent::Ended { forced: true, .. })));
    }
}
