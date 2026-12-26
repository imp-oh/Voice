//! Own code: stateful downsampler from the device rate (e.g. 48 kHz) to 16 kHz mono f32.
//!
//! A one-pole low-pass at ~7 kHz runs first (anti-alias), then samples are picked by
//! linear interpolation at the 16 kHz rate. State carries across chunks so the stream
//! stays continuous for any input buffer size.

const PI: f64 = std::f64::consts::PI;

pub struct Resampler {
    step: f64,
    next_pos: f64,
    lp_state: f32,
    alpha: f32,
    bypass: bool,
    scratch: Vec<f32>,
}

impl Resampler {
    pub fn new(sr_in: u32, sr_out: u32) -> Self {
        if sr_in == sr_out || sr_in == 0 || sr_out == 0 {
            return Self {
                step: 1.0,
                next_pos: 0.0,
                lp_state: 0.0,
                alpha: 1.0,
                bypass: true,
                scratch: Vec::new(),
            };
        }
        let sr_in_f = sr_in as f64;
        let sr_out_f = sr_out as f64;
        let fc = 7000.0_f64.min(sr_out_f * 0.45);
        let rc = 1.0 / (2.0 * PI * fc);
        let dt = 1.0 / sr_in_f;
        let alpha = (dt / (rc + dt)) as f32;
        Self {
            step: sr_in_f / sr_out_f,
            next_pos: 0.0,
            lp_state: 0.0,
            alpha,
            bypass: false,
            scratch: Vec::new(),
        }
    }

    /// Push `input` (mono, sr_in) and append resampled samples (sr_out) to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if self.bypass {
            out.extend_from_slice(input);
            return;
        }
        self.scratch.clear();
        let mut lp = self.lp_state;
        let alpha = self.alpha;
        for &x in input {
            lp += alpha * (x - lp);
            self.scratch.push(lp);
        }
        self.lp_state = lp;
        let f = &self.scratch[..];
        let n = f.len() as f64;
        while self.next_pos < n {
            let i = self.next_pos.floor() as usize;
            let frac = (self.next_pos - i as f64) as f32;
            let s0 = f[i];
            let s1 = if i + 1 < f.len() { f[i + 1] } else { s0 };
            out.push(s0 + (s1 - s0) * frac);
            self.next_pos += self.step;
        }
        self.next_pos -= n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_is_close_to_rate_ratio() {
        let mut r = Resampler::new(48_000, 16_000);
        let mut out = Vec::new();
        let input = vec![0.1f32; 4800];
        for chunk in input.chunks(480) {
            r.process(chunk, &mut out);
        }
        assert!((out.len() as i32 - 1600).abs() <= 1, "got {}", out.len());
    }

    #[test]
    fn bypass_when_rates_match() {
        let mut r = Resampler::new(16_000, 16_000);
        let mut out = Vec::new();
        r.process(&[0.1, 0.2, 0.3], &mut out);
        assert_eq!(out, vec![0.1, 0.2, 0.3]);
    }

    #[test]
    fn boundary_continuity_44k() {
        let mut r = Resampler::new(44_100, 16_000);
        let mut out = Vec::new();
        let input: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.01).sin()).collect();
        for chunk in input.chunks(441) {
            r.process(chunk, &mut out);
        }
        assert!((out.len() as i32 - 1600).abs() <= 2, "got {}", out.len());
    }
}
