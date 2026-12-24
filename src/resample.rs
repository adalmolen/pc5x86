//! Sample rate conversion and the playback queue between the emulator and
//! the host sound device. No dependency on the sound library, so all of it
//! runs in the headless tests.

use std::collections::VecDeque;

const TAPS: usize = 32;
const PHASES: usize = 256;

/// Band-limited stereo resampler (Blackman windowed sinc). Linear
/// interpolation would mirror bright FM sounds back into the audible range
/// as inharmonic tones only some 20 dB down, which is heard as a rasp.
pub struct Resampler {
    /// PHASES + 1 rows of TAPS coefficients
    table: Vec<[f32; TAPS]>,
    /// every sample is stored twice, so the last TAPS are always contiguous
    hist: [[f32; 2]; TAPS * 2],
    at: usize,
    pos: f64,
    /// source samples per output sample
    pub step: f64,
}

impl Resampler {
    pub fn new(src_rate: f64, dst_rate: f64) -> Resampler {
        let step = src_rate / dst_rate;
        let cutoff = 0.92 * (1.0 / step).min(1.0);
        let half = TAPS as f64 / 2.0;
        let mut table = vec![[0f32; TAPS]; PHASES + 1];
        for (p, row) in table.iter_mut().enumerate() {
            let frac = p as f64 / PHASES as f64;
            let mut c = [0f64; TAPS];
            for (k, v) in c.iter_mut().enumerate() {
                // distance from the output position to source sample k
                let x = k as f64 - (half - 1.0) - frac;
                let a = std::f64::consts::PI * x;
                let sinc = if x.abs() < 1e-9 { cutoff } else { (a * cutoff).sin() / a };
                let w = a / half;
                let window = if x.abs() >= half { 0.0 } else { 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos() };
                *v = sinc * window;
            }
            let sum: f64 = c.iter().sum();
            for (d, s) in row.iter_mut().zip(c) {
                *d = (s / sum) as f32;
            }
        }
        Resampler { table, hist: [[0.0; 2]; TAPS * 2], at: 0, pos: 0.0, step }
    }

    fn feed(&mut self, s: [f32; 2]) {
        self.hist[self.at] = s;
        self.hist[self.at + TAPS] = s;
        self.at = (self.at + 1) % TAPS;
    }

    /// Next output frame; `source` is called for every source frame needed.
    pub fn next(&mut self, mut source: impl FnMut() -> [f32; 2]) -> [f32; 2] {
        self.pos += self.step;
        while self.pos >= 1.0 {
            self.pos -= 1.0;
            self.feed(source());
        }
        let p = self.pos * PHASES as f64;
        let i = (p as usize).min(PHASES - 1);
        let t = (p - i as f64) as f32;
        let (a, b) = (&self.table[i], &self.table[i + 1]);
        let mut out = [0f32; 2];
        for (k, s) in self.hist[self.at..self.at + TAPS].iter().enumerate() {
            let c = a[k] + (b[k] - a[k]) * t;
            out[0] += s[0] * c;
            out[1] += s[1] * c;
        }
        out
    }
}

/// Playback queue. The emulator delivers sound per video frame and the host
/// takes it in blocks on its own clock. Small differences are absorbed by
/// playing up to 0.5% faster or slower; a real gap fades out and in, and an
/// overfull queue is shortened with a cross-fade, so neither clicks.
pub struct Player {
    queue: VecDeque<[f32; 2]>,
    rs: Resampler,
    base_step: f64,
    rate: f64,
    /// queue length aimed for, in source frames
    target: f64,
    level: f64,
    buffering: bool,
    gain: f32,
    /// frame the output fades away from after the queue ran dry
    last: [f32; 2],
    /// times the queue ran dry
    pub gaps: u32,
}

const FADE_S: f64 = 0.005;

impl Player {
    pub fn new(src_rate: f64, dst_rate: f64) -> Player {
        let rs = Resampler::new(src_rate, dst_rate);
        let base_step = rs.step;
        let target = src_rate * 0.06;
        Player { queue: VecDeque::with_capacity(src_rate as usize), rs, base_step, rate: src_rate, target, level: target, buffering: true, gain: 0.0, last: [0.0; 2], gaps: 0 }
    }

    /// Queue interleaved stereo samples.
    pub fn push(&mut self, samples: &[f32]) {
        self.queue.extend(samples.chunks_exact(2).map(|c| [c[0], c[1]]));
        let max = (self.target + self.rate * 0.12) as usize;
        if self.queue.len() > max {
            let fade = (self.rate * FADE_S) as usize;
            let drop = self.queue.len() - self.target as usize;
            // blend the start of the queue into what follows the cut
            for i in 0..fade.min(self.queue.len() - drop) {
                let t = i as f32 / fade as f32;
                let old = self.queue[i];
                let new = &mut self.queue[drop + i];
                new[0] = old[0] + (new[0] - old[0]) * t;
                new[1] = old[1] + (new[1] - old[1]) * t;
            }
            self.queue.drain(..drop);
            self.level = self.target;
        }
    }

    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// Call once per host block: adjusts the speed to the queue length.
    pub fn begin_block(&mut self) {
        if self.buffering {
            if self.queue.len() as f64 >= self.target {
                self.buffering = false;
                self.level = self.queue.len() as f64;
            }
            return;
        }
        self.level += (self.queue.len() as f64 - self.level) * 0.05;
        let err = ((self.level - self.target) / self.target).clamp(-1.0, 1.0);
        self.rs.step = self.base_step * (1.0 + err * 0.005);
    }

    /// Next frame at the host rate.
    pub fn next_frame(&mut self) -> [f32; 2] {
        let ramp = (1.0 / (self.rate * FADE_S)) as f32;
        let (queue, last, buffering, gain) = (&mut self.queue, &mut self.last, &mut self.buffering, &mut self.gain);
        let (target, rate, gaps) = (&mut self.target, self.rate, &mut self.gaps);
        self.rs.next(|| {
            if !*buffering {
                if let Some(s) = queue.pop_front() {
                    *gain = (*gain + ramp).min(1.0);
                    // what is left of an earlier fade-out blends into the new sound
                    let g = *gain;
                    if g >= 1.0 {
                        *last = s;
                        return s;
                    }
                    last[0] *= 0.98;
                    last[1] *= 0.98;
                    return [s[0] * g + last[0] * (1.0 - g), s[1] * g + last[1] * (1.0 - g)];
                }
                // ran dry: keep a little more in stock from now on
                *buffering = true;
                *gaps += 1;
                *gain = 0.0;
                *target = (*target + rate * 0.02).min(rate * 0.14);
            }
            last[0] *= 0.98;
            last[1] *= 0.98;
            *last
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// amplitude of one frequency in a signal
    fn tone(s: &[f32], f: f64, rate: f64) -> f64 {
        let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
        for (i, v) in s.iter().enumerate() {
            let a = std::f64::consts::TAU * f * i as f64 / rate;
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / s.len() as f64).cos();
            re += *v as f64 * w * a.cos();
            im += *v as f64 * w * a.sin();
            wsum += w;
        }
        2.0 * (re * re + im * im).sqrt() / wsum
    }

    #[test]
    fn resampler_keeps_the_tone_and_adds_no_mirror() {
        let (src, dst, f) = (49716.0, 44100.0, 10_000.0);
        let mut rs = Resampler::new(src, dst);
        let mut n = 0u32;
        let out: Vec<f32> = (0..20_000)
            .map(|_| {
                rs.next(|| {
                    n += 1;
                    let v = (std::f64::consts::TAU * f * n as f64 / src).sin() as f32;
                    [v, v]
                })[0]
            })
            .collect();
        let out = &out[100..];
        assert!((tone(out, f, dst) - 1.0).abs() < 0.02);
        // src - f folds down to this frequency
        assert!(tone(out, dst - (src - f), dst) < 0.001);
    }

    fn largest_step(out: &[f32]) -> f32 {
        out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    /// 220 Hz at level 0.5: steps between samples stay near 0.015
    fn play(frames: impl Fn(usize) -> usize) -> (Vec<f32>, usize) {
        let mut p = Player::new(44_100.0, 48_000.0);
        let mut n = 0usize;
        let mut out = Vec::new();
        let mut dry = 0;
        for i in 0..1200 {
            let s: Vec<f32> = (0..frames(i))
                .flat_map(|_| {
                    n += 1;
                    let v = 0.5 * (std::f32::consts::TAU * ((n * 220) % 44_100) as f32 / 44_100.0).sin();
                    [v, v]
                })
                .collect();
            p.push(&s);
            let was = p.buffering;
            p.begin_block();
            for _ in 0..800 {
                out.push(p.next_frame()[0]);
            }
            if p.buffering && !was {
                dry += 1;
            }
        }
        (out, dry)
    }

    #[test]
    fn clock_drift_is_absorbed() {
        // the emulator is 0.3% fast or slow compared to the sound device
        for n in [733usize, 737] {
            let (out, dry) = play(|_| n);
            assert_eq!(dry, 0, "{n}");
            assert!(largest_step(&out) < 0.02, "{n}: {}", largest_step(&out));
        }
    }

    #[test]
    fn gaps_and_bursts_do_not_click() {
        // every 100 blocks: ten blocks without data, then far too much
        let (out, dry) = play(|i| match i % 100 {
            50..60 => 0,
            70 => 20_000,
            _ => 735,
        });
        assert!(dry > 0);
        assert!(largest_step(&out) < 0.035, "{}", largest_step(&out));
    }
}
