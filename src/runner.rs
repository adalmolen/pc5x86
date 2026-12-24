//! Runs the machine on its own thread, so that sound does not wait for the
//! window. The window thread locks the machine for a moment per frame to
//! pass on input and to fetch the picture.

use crate::machine::{AUDIO_RATE, Machine};
use crate::sfx::Sfx;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

/// Largest part of the host's time the emulated CPU may take.
const MAX_LOAD: f32 = 0.88;
/// Emulated time per step; the lock can be handed over between steps.
const STEP_NS: u64 = 500_000;

/// Keeps emulated time equal to real time on a host that is too slow for a
/// busy 133 MHz CPU: the CPU gets a little slower instead, so that timers,
/// music and digital sound go on without gaps.
#[derive(Default)]
pub struct Governor {
    extra: f32,
}

impl Governor {
    /// `load` is host time per emulated time of the last period. Returns
    /// the extra clock cycles per instruction, on average.
    pub fn update(&mut self, load: f32) -> f32 {
        // an instruction takes about 1.5 cycles; host time goes with the
        // number of instructions
        let want = (self.extra + 1.5) * load / MAX_LOAD - 1.5;
        let rate = if want > self.extra { 0.5 } else { 0.05 };
        self.extra = (self.extra + (want - self.extra) * rate).clamp(0.0, 8.0);
        self.extra
    }
}

struct Shared {
    machine: Mutex<Machine>,
    sfx: Arc<Mutex<Sfx>>,
    /// the window thread wants the machine
    wanted: AtomicBool,
    unlimited: AtomicBool,
    quit: AtomicBool,
    volume: AtomicU32,
}

pub struct Runner {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Runner {
    /// `play` receives interleaved stereo samples.
    pub fn start(machine: Machine, sfx: Arc<Mutex<Sfx>>, play: impl Fn(&[f32]) + Send + 'static) -> Runner {
        let shared = Arc::new(Shared {
            machine: Mutex::new(machine),
            sfx,
            wanted: AtomicBool::new(false),
            unlimited: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            volume: AtomicU32::new(1f32.to_bits()),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("machine".into()).spawn(move || run(&s, play)).ok();
        Runner { shared, thread }
    }

    pub fn machine(&self) -> MutexGuard<'_, Machine> {
        self.shared.wanted.store(true, Relaxed);
        let g = self.shared.machine.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.wanted.store(false, Relaxed);
        g
    }

    pub fn set_options(&self, unlimited: bool, volume: f32) {
        self.shared.unlimited.store(unlimited, Relaxed);
        self.shared.volume.store(volume.to_bits(), Relaxed);
    }

    /// False when the machine thread ended by itself (a bug).
    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn stop(&mut self) {
        self.shared.quit.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(s: &Shared, play: impl Fn(&[f32])) {
    let mut last = Instant::now();
    // real time not yet emulated
    let mut debt = 0u64;
    let mut governor = Governor::default();
    let (mut spent, mut done) = (Duration::ZERO, 0u64);
    let mut off_samples = 0f64;
    let mut sound: Vec<f32> = Vec::new();
    while !s.quit.load(Relaxed) {
        // let the window thread go first
        while s.wanted.load(Relaxed) {
            sleep(Duration::from_micros(50));
        }
        let mut m = s.machine.lock().unwrap_or_else(|e| e.into_inner());
        let unlimited = s.unlimited.load(Relaxed);
        let now = Instant::now();
        let dt = now - last;
        last = now;
        // a longer pause (file dialog, sleeping computer) is not made up for
        debt = (debt + dt.as_nanos() as u64).min(60_000_000);
        if m.powered {
            if unlimited {
                debt = STEP_NS * 8;
                m.set_stretch(0.0);
            }
            while debt >= STEP_NS && !s.wanted.load(Relaxed) {
                let from = m.now();
                let begun = Instant::now();
                m.run_until(from + STEP_NS);
                spent += begun.elapsed();
                let ran = m.now() - from;
                done += ran;
                debt = debt.saturating_sub(ran);
                if done >= 20_000_000 {
                    if !unlimited {
                        let extra = governor.update(spent.as_nanos() as f32 / done as f32);
                        m.set_stretch(extra);
                    }
                    (spent, done) = (Duration::ZERO, 0);
                }
                if m.bus.dev.audio.len() >= AUDIO_RATE as usize / 100 {
                    break;
                }
            }
            std::mem::swap(&mut sound, &mut m.bus.dev.audio);
        } else {
            debt = 0;
            // degauss and spin-down stay audible while off
            off_samples += dt.as_secs_f64().min(0.1) * AUDIO_RATE as f64;
            sound.resize(off_samples as usize * 2, 0.0);
            off_samples = off_samples.fract();
        }
        drop(m);
        if !sound.is_empty() {
            let volume = f32::from_bits(s.volume.load(Relaxed));
            let mut fx = s.sfx.lock().unwrap_or_else(|e| e.into_inner());
            for fr in sound.chunks_mut(2) {
                let v = fx.sample(AUDIO_RATE as f32) * volume;
                fr.iter_mut().for_each(|x| *x += v);
            }
            drop(fx);
            play(&sound);
            sound.clear();
        }
        if debt < STEP_NS {
            sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn governor_settles_below_real_time() {
        let mut g = Governor::default();
        // a busy guest on a host that needs 1.1 s per emulated second
        let mut load = 1.1;
        for _ in 0..100 {
            let extra = g.update(load);
            load = 1.1 * 1.5 / (1.5 + extra);
        }
        assert!((0.86..0.90).contains(&load), "{load}");
        // an idle guest gets its full speed back
        for _ in 0..200 {
            g.update(0.1);
        }
        assert!(g.extra < 0.01);
    }

    #[test]
    fn the_window_gets_the_machine_quickly_and_time_goes_on() {
        let samples = Arc::new(AtomicU32::new(0));
        let n = samples.clone();
        let mut m = Machine::new();
        m.power_on();
        let r = Runner::start(m, Arc::new(Mutex::new(Sfx::new())), move |s| {
            n.fetch_add(s.len() as u32 / 2, Relaxed);
        });
        let begun = Instant::now();
        let mut worst = Duration::ZERO;
        while begun.elapsed() < Duration::from_millis(600) {
            let t = Instant::now();
            let m = r.machine();
            worst = worst.max(t.elapsed());
            drop(m);
            sleep(Duration::from_millis(16));
        }
        let secs = begun.elapsed().as_secs_f64();
        let got = samples.load(Relaxed) as f64 / AUDIO_RATE as f64;
        assert!(r.alive());
        assert!((got / secs - 1.0).abs() < 0.2, "{got} s of sound in {secs} s");
        assert!(worst < Duration::from_millis(100), "{worst:?}");
    }
}
