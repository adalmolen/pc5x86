//! Mechanical sounds of the machine, all synthesised: power supply and CPU
//! fans, the hard disk (spin-up, whine, seek chatter), the 3.5" diskette
//! drive (motor, head steps), the CD-ROM drive (spin-up, seeks, tray motor)
//! and the monitor's degauss thump when it is switched on.

use std::f32::consts::TAU;

pub struct Sfx {
    seed: u32,
    pub enabled: bool,
    pub power: bool,
    pub floppy_motor: bool,
    motor_phase: f32,
    motor_lp: f32,
    clicks: Vec<(u32, f32, f32)>, // (delay in samples, amplitude, tone)
    voices: Vec<Voice>,
    hdd_level: f32,
    hdd_phase: f32,
    fan_lp: f32,
    fan_lp2: f32,
    hum_phase: f32,
    /// CD spindle speed 0..1 and its target
    cd_level: f32,
    pub cd_spin: bool,
    cd_phase: f32,
    /// seconds of tray motor left
    tray: f32,
    tray_phase: f32,
    /// seconds of degauss left
    degauss: f32,
}

struct Voice {
    t: f32,
    amp: f32,
    tone: f32,
    lp: f32,
    decay: f32,
}

impl Default for Sfx {
    fn default() -> Self {
        Self::new()
    }
}

impl Sfx {
    pub fn new() -> Sfx {
        Sfx {
            seed: 0x1234_5678,
            enabled: true,
            power: false,
            floppy_motor: false,
            motor_phase: 0.0,
            motor_lp: 0.0,
            clicks: Vec::new(),
            voices: Vec::new(),
            hdd_level: 0.0,
            hdd_phase: 0.0,
            fan_lp: 0.0,
            fan_lp2: 0.0,
            hum_phase: 0.0,
            cd_level: 0.0,
            cd_spin: false,
            cd_phase: 0.0,
            tray: 0.0,
            tray_phase: 0.0,
            degauss: 0.0,
        }
    }

    fn noise(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Switched on: the monitor degausses, the disks start to spin.
    pub fn power_on(&mut self) {
        self.power = true;
        self.degauss = 1.1;
    }

    pub fn power_off(&mut self) {
        self.power = false;
        self.floppy_motor = false;
        self.cd_spin = false;
    }

    /// Head steps of the diskette drive (3 ms step rate).
    pub fn floppy_seek(&mut self, tracks: u32) {
        for i in 0..tracks.clamp(1, 80) {
            self.clicks.push((i * 132, 0.22, 0.35));
        }
    }

    /// A sector read from a diskette: a short soft buzz.
    pub fn floppy_read(&mut self) {
        self.clicks.push((0, 0.04, 0.15));
    }

    /// Hard disk head movement (a voice coil actuator: quick ticks).
    pub fn hdd_seek(&mut self, n: u32) {
        for i in 0..n.min(6) {
            self.clicks.push((i * 300, 0.07, 0.55));
        }
    }

    /// CD-ROM sled movement.
    pub fn cd_seek(&mut self, n: u32) {
        for i in 0..n.min(4) {
            self.clicks.push((i * 900, 0.08, 0.25));
        }
        self.cd_spin = true;
    }

    /// The tray opens or closes.
    pub fn cd_tray(&mut self) {
        self.tray = 0.9;
    }

    /// One mono sample at `rate` Hz.
    pub fn sample(&mut self, rate: f32) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let mut out = 0.0;
        let dt = 1.0 / rate;
        // monitor degauss: a thump and a decaying 50 Hz hum
        if self.degauss > 0.0 {
            let t = 1.1 - self.degauss;
            self.hum_phase = (self.hum_phase + 100.0 * dt).fract();
            let n = self.noise();
            let env = (-t * 3.5).exp();
            out += ((self.hum_phase * TAU).sin() * 0.25 + n * 0.04)
                * env
                * if t < 0.02 { t / 0.02 } else { 1.0 };
            self.degauss -= dt;
        }
        if !self.power {
            self.hdd_level = (self.hdd_level - dt * 0.25).max(0.0);
        }
        if self.power {
            // fans: wide band noise with a soft low pass
            let n = self.noise();
            self.fan_lp += (n - self.fan_lp) * 0.03;
            self.fan_lp2 += (self.fan_lp - self.fan_lp2) * 0.2;
            out += self.fan_lp2 * 0.06;
            // hard disk spins up over about 4 seconds (5400 rpm)
            self.hdd_level = (self.hdd_level + dt * 0.25).min(1.0);
        }
        if self.hdd_level > 0.001 {
            self.hdd_phase = (self.hdd_phase + 90.0 * 2.0 * self.hdd_level * dt).fract();
            out += (self.hdd_phase * TAU).sin() * 0.006 * self.hdd_level;
        }
        // diskette motor: rumble modulated by the 300 rpm spindle
        if self.floppy_motor && self.power {
            self.motor_phase = (self.motor_phase + 5.0 * dt).fract();
            let n = self.noise();
            self.motor_lp += (n - self.motor_lp) * 0.05;
            let m = 0.6 + 0.4 * (self.motor_phase * TAU).sin();
            out += self.motor_lp * 0.12 * m;
        }
        // CD spindle: rising whine, spins down when idle
        let target = if self.cd_spin && self.power { 1.0 } else { 0.0 };
        let rate_c = if target > self.cd_level { 0.8 } else { 0.25 };
        self.cd_level += (target - self.cd_level).clamp(-rate_c * dt, rate_c * dt);
        if self.cd_level > 0.001 {
            self.cd_phase = (self.cd_phase + 520.0 * self.cd_level * dt).fract();
            let n = self.noise();
            out += ((self.cd_phase * TAU).sin() * 0.012 + n * 0.01) * self.cd_level;
        }
        // tray motor: a geared buzz
        if self.tray > 0.0 {
            self.tray_phase = (self.tray_phase + 160.0 * dt).fract();
            let saw = self.tray_phase * 2.0 - 1.0;
            let n = self.noise();
            let env = (self.tray / 0.9 * 6.0).min(1.0);
            out += (saw * 0.05 + n * 0.03) * env;
            self.tray -= dt;
        }
        // scheduled clicks
        let mut i = 0;
        while i < self.clicks.len() {
            if self.clicks[i].0 == 0 {
                let (_, amp, tone) = self.clicks.remove(i);
                self.voices.push(Voice {
                    t: 0.0,
                    amp,
                    tone,
                    lp: 0.0,
                    decay: 900.0,
                });
            } else {
                self.clicks[i].0 -= 1;
                i += 1;
            }
        }
        let mut k = 0;
        while k < self.voices.len() {
            let n = self.noise();
            let v = &mut self.voices[k];
            v.lp += (n - v.lp) * v.tone;
            let env = (-v.t * v.decay).exp();
            out += v.lp * v.amp * env * 2.5;
            v.t += dt;
            if env < 0.001 {
                self.voices.swap_remove(k);
            } else {
                k += 1;
            }
        }
        if self.voices.len() > 64 {
            self.voices.drain(0..32);
        }
        out
    }
}
