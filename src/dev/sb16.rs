//! Creative Sound Blaster 16 (CT2230 behaviour): DSP 4.05 with 8- and
//! 16-bit, mono and stereo, single-cycle and auto-init DMA (8-bit on DMA 1,
//! 16-bit on DMA 5), CT1745 mixer, OPL3 FM and an MPU-401 UART at 330h.
//! Resources: A220 I5 D1 H5 P330 T6.

use super::opl::Opl3;
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    None,
    Pcm8,
    Pcm16,
    Adpcm4,
    Adpcm3,
    Adpcm2,
    Silence,
}

pub struct Sb16 {
    pub opl: Opl3,
    out: VecDeque<u8>,
    cmd: Option<u8>,
    params: Vec<u8>,
    need: usize,
    reset_latch: bool,
    /// registers of the (absent) Advanced Signal Processor, which drivers
    /// probe with DSP commands 04/05/08/0E/0F
    asp_regs: [u8; 256],
    asp_init: bool,
    pub rate: u32,
    block8: u32,
    pub mode: Mode,
    auto_init: bool,
    remaining: u32,
    pub active: bool,
    paused: bool,
    speaker: bool,
    signed: bool,
    stereo: bool,
    /// 8-bit transfer uses channel 1, 16-bit channel 5
    pub dma16: bool,
    pub irq8: bool,
    pub irq16: bool,
    pub irq_mpu: bool,
    pub irq_raise: bool,
    acc_ns: u64,
    pub out_l: i32,
    pub out_r: i32,
    adpcm_ref: u8,
    adpcm_scale: i32,
    adpcm_first: bool,
    adpcm_buf: VecDeque<u8>,
    test_reg: u8,
    mixer_idx: u8,
    pub mixer: [u8; 256],
    silence_left: u32,
    exit_autoinit: bool,
    // MPU-401
    mpu_out: VecDeque<u8>,
    mpu_uart: bool,
    /// legacy SB Pro stereo bit (mixer 0Eh)
    pro_stereo_toggle: bool,
    sample_hold: Vec<u8>,
}

impl Default for Sb16 {
    fn default() -> Self {
        Self::new()
    }
}

fn param_count(c: u8) -> usize {
    match c {
        0x04 | 0x08 | 0x0F | 0x10 | 0x38 | 0x40 | 0xE0 | 0xE4 | 0xE2 => 1,
        0x05 | 0x0E | 0x14 | 0x16 | 0x17 | 0x24 | 0x48 | 0x74 | 0x75 | 0x76 | 0x77 | 0x80 | 0x91 | 0x99 | 0x41 | 0x42 => 2,
        0xB0..=0xCF => 3,
        _ => 0,
    }
}

impl Sb16 {
    pub fn new() -> Sb16 {
        let mut sb = Sb16 {
            opl: Opl3::new(),
            out: VecDeque::new(),
            cmd: None,
            params: Vec::new(),
            need: 0,
            reset_latch: false,
            asp_regs: {
                let mut r = [0u8; 256];
                r[5] = 0x01;
                r[9] = 0xF8;
                r
            },
            asp_init: false,
            rate: 11025,
            block8: 0x7FF,
            mode: Mode::None,
            auto_init: false,
            remaining: 0,
            active: false,
            paused: false,
            speaker: false,
            signed: false,
            stereo: false,
            dma16: false,
            irq8: false,
            irq16: false,
            irq_mpu: false,
            irq_raise: false,
            acc_ns: 0,
            out_l: 0,
            out_r: 0,
            adpcm_ref: 0x80,
            adpcm_scale: 0,
            adpcm_first: false,
            adpcm_buf: VecDeque::new(),
            test_reg: 0,
            mixer_idx: 0,
            mixer: [0; 256],
            silence_left: 0,
            exit_autoinit: false,
            mpu_out: VecDeque::new(),
            mpu_uart: false,
            pro_stereo_toggle: false,
            sample_hold: Vec::new(),
        };
        sb.mixer_reset();
        sb
    }

    /// Full reset (power-on, POST).
    pub fn reset(&mut self) {
        let opl_rate = self.opl.opl2_only;
        *self = Sb16::new();
        self.opl.opl2_only = opl_rate;
    }

    fn mixer_reset(&mut self) {
        let m = &mut self.mixer;
        *m = [0; 256];
        for r in [0x30, 0x31, 0x32, 0x33, 0x34, 0x35] {
            m[r] = 0xC0; // -12 dB... (24 of 31) << 3
        }
        m[0x36] = 0xC0;
        m[0x37] = 0xC0;
        m[0x38] = 0;
        m[0x39] = 0;
        m[0x3A] = 0;
        m[0x3B] = 0x80;
        m[0x3C] = 0x1F;
        m[0x3D] = 0x15;
        m[0x3E] = 0x0B;
        m[0x44] = 0x80;
        m[0x45] = 0x80;
        m[0x46] = 0x80;
        m[0x47] = 0x80;
        m[0x80] = 0x02; // IRQ 5
        m[0x81] = 0x22; // DMA 1 and 5
        self.sync_legacy();
    }

    /// SB Pro compatible registers mirror the CT1745 ones.
    fn sync_legacy(&mut self) {
        let m = &mut self.mixer;
        let pair = |l: u8, r: u8| (l & 0xF0) | (r >> 4);
        m[0x22] = pair(m[0x30], m[0x31]);
        m[0x04] = pair(m[0x32], m[0x33]);
        m[0x26] = pair(m[0x34], m[0x35]);
        m[0x28] = pair(m[0x36], m[0x37]);
        m[0x2E] = pair(m[0x38], m[0x39]);
        m[0x0A] = m[0x3A] >> 5;
    }

    fn mixer_write(&mut self, i: u8, v: u8) {
        let m = &mut self.mixer;
        let split = |v: u8| ((v & 0xF0) | 0x08, (v << 4) | 0x08);
        match i {
            0x00 => return self.mixer_reset(),
            0x04 => (m[0x32], m[0x33]) = split(v),
            0x22 => (m[0x30], m[0x31]) = split(v),
            0x26 => (m[0x34], m[0x35]) = split(v),
            0x28 => (m[0x36], m[0x37]) = split(v),
            0x2E => (m[0x38], m[0x39]) = split(v),
            0x0A => m[0x3A] = (v & 7) << 5,
            0x0E => m[0x0E] = v,
            0x30..=0x47 => m[i as usize] = v,
            0x80 | 0x81 => {} // resources are fixed (jumperless but set at the factory)
            0x82 => {}
            _ => m[i as usize] = v,
        }
        self.sync_legacy();
    }

    fn mixer_read(&self, i: u8) -> u8 {
        match i {
            0x82 => (self.irq8 as u8) | (self.irq16 as u8) << 1 | (self.irq_mpu as u8) << 2 | 0x20,
            _ => self.mixer[i as usize],
        }
    }

    fn dsp_reset(&mut self) {
        self.out.clear();
        self.out.push_back(0xAA);
        self.cmd = None;
        self.params.clear();
        self.active = false;
        self.mode = Mode::None;
        self.paused = false;
        self.speaker = false;
        self.irq8 = false;
        self.irq16 = false;
        self.out_l = 0;
        self.out_r = 0;
        self.sample_hold.clear();
    }

    pub fn io_read(&mut self, port: u16) -> Option<u8> {
        if trace_opl() && (0x388..=0x38B).contains(&port) {
            eprintln!("opl: in {port:03X} = {:02X}", self.opl.read_status());
        }
        match port {
            0x388 | 0x38A => return Some(self.opl.read_status()),
            0x389 | 0x38B => return Some(0xFF),
            0x330 => return Some(self.mpu_out.pop_front().unwrap_or(0xFF)),
            0x331 => return Some(if self.mpu_out.is_empty() { 0x80 } else { 0x00 }),
            _ => {}
        }
        if !(0x220..0x230).contains(&port) {
            return None;
        }
        let r = self.io_read_dsp(port);
        if trace_sb() && port != 0x22E && port != 0x22C {
            eprintln!("sb: in {port:03X} = {r:02X}");
        }
        Some(r)
    }

    fn io_read_dsp(&mut self, port: u16) -> u8 {
        match port - 0x220 {
            0x0 | 0x8 | 0x2 => self.opl.read_status(),
            0x1 | 0x3 | 0x9 => 0xFF,
            0x4 => self.mixer_idx,
            0x5 => self.mixer_read(self.mixer_idx),
            0xA => self.out.pop_front().unwrap_or(0xFF),
            0xC => 0x7F,
            0xE => {
                self.irq8 = false;
                if self.out.is_empty() { 0x7F } else { 0xFF }
            }
            0xF => {
                self.irq16 = false;
                0xFF
            }
            _ => 0xFF,
        }
    }

    /// Returns false when the port does not belong to the card.
    pub fn io_write(&mut self, port: u16, v: u8) -> bool {
        if trace_opl() && (0x388..=0x38B).contains(&port) {
            eprintln!("opl: out {port:03X} {v:02X}");
        }
        match port {
            0x388 => {
                self.opl.addr[0] = v;
                return true;
            }
            0x389 => {
                self.opl.write(0, v);
                return true;
            }
            0x38A => {
                self.opl.addr[1] = v;
                return true;
            }
            0x38B => {
                self.opl.write(1, v);
                return true;
            }
            0x330 => return true, // MIDI data: no synth attached
            0x331 => {
                match v {
                    0xFF => {
                        self.mpu_uart = false;
                        self.mpu_out.clear();
                        self.mpu_out.push_back(0xFE);
                    }
                    0x3F => {
                        self.mpu_uart = true;
                        self.mpu_out.push_back(0xFE);
                    }
                    _ => {
                        if !self.mpu_uart {
                            self.mpu_out.push_back(0xFE);
                        }
                    }
                }
                return true;
            }
            _ => {}
        }
        if !(0x220..0x230).contains(&port) {
            return false;
        }
        if trace_sb() {
            eprintln!("sb: out {port:03X} {v:02X}");
        }
        match port - 0x220 {
            0x0 | 0x8 => self.opl.addr[0] = v,
            0x1 | 0x9 => self.opl.write(0, v),
            0x2 => self.opl.addr[1] = v,
            0x3 => self.opl.write(1, v),
            0x4 => self.mixer_idx = v,
            0x5 => self.mixer_write(self.mixer_idx, v),
            0x6 => {
                if v & 1 != 0 {
                    self.reset_latch = true;
                } else if self.reset_latch {
                    self.reset_latch = false;
                    self.dsp_reset();
                }
            }
            0xC => self.dsp_write(v),
            _ => {}
        }
        true
    }

    fn dsp_write(&mut self, v: u8) {
        match self.cmd {
            None => {
                self.cmd = Some(v);
                self.params.clear();
                self.need = param_count(v);
            }
            Some(_) => self.params.push(v),
        }
        if self.params.len() >= self.need {
            let c = self.cmd.take().unwrap();
            let p = std::mem::take(&mut self.params);
            self.execute(c, &p);
        }
    }

    fn start(&mut self, mode: Mode, auto: bool, units: u32) {
        self.mode = mode;
        self.auto_init = auto;
        self.remaining = units;
        self.block8 = units.saturating_sub(1);
        self.active = true;
        self.paused = false;
        self.exit_autoinit = false;
        self.pro_stereo_toggle = false;
        self.dma16 = mode == Mode::Pcm16;
        self.sample_hold.clear();
    }

    fn execute(&mut self, c: u8, p: &[u8]) {
        let w = |p: &[u8]| p[0] as u32 | (p[1] as u32) << 8;
        match c {
            // ASP/CSP commands, answered like a card without a working ASP
            // chip; the Windows 95 driver waits for the 0F replies
            0x04 => self.asp_init = p[0] & 0xF1 == 0xF1,
            0x05 => {}
            0x08 => {
                if p[0] == 0x03 {
                    self.out.push_back(0x18);
                }
            }
            0x0E => self.asp_regs[p[0] as usize] = p[1],
            0x0F => {
                if self.asp_init && p[0] == 0x83 {
                    self.asp_regs[0x83] = !self.asp_regs[0x83];
                }
                self.out.push_back(self.asp_regs[p[0] as usize]);
            }
            0x10 => {
                let s = (p[0] as i32 - 128) * 256;
                self.out_l = s;
                self.out_r = s;
            }
            0x14 | 0x91 => {
                self.signed = false;
                self.stereo = self.mixer[0x0E] & 2 != 0;
                self.start(Mode::Pcm8, false, w(p) + 1)
            }
            0x1C | 0x90 => {
                self.signed = false;
                self.stereo = self.mixer[0x0E] & 2 != 0;
                let n = self.block8 + 1;
                self.start(Mode::Pcm8, true, n)
            }
            0x74 | 0x75 => {
                self.adpcm_first = c == 0x75;
                self.start(Mode::Adpcm4, false, w(p) + 1)
            }
            0x76 | 0x77 => {
                self.adpcm_first = c == 0x77;
                self.start(Mode::Adpcm3, false, w(p) + 1)
            }
            0x16 | 0x17 => {
                self.adpcm_first = c == 0x17;
                self.start(Mode::Adpcm2, false, w(p) + 1)
            }
            0x7D | 0x7F | 0x1F => {
                self.adpcm_first = true;
                let m = match c {
                    0x7D => Mode::Adpcm4,
                    0x7F => Mode::Adpcm3,
                    _ => Mode::Adpcm2,
                };
                let n = self.block8 + 1;
                self.start(m, true, n)
            }
            0x80 => {
                self.silence_left = w(p) + 1;
                self.mode = Mode::Silence;
                self.active = true;
                self.auto_init = false;
            }
            0x24 | 0x2C | 0x98 | 0x99 => {
                // recording: no input, deliver silence
                let n = if p.len() >= 2 { w(p) + 1 } else { self.block8 + 1 };
                self.start(Mode::Pcm8, c == 0x2C || c == 0x98, n);
            }
            0x40 => self.rate = 1_000_000 / (256 - p[0] as u32).max(1),
            0x41 | 0x42 => self.rate = ((p[0] as u32) << 8 | p[1] as u32).clamp(4000, 48000),
            0x48 => self.block8 = w(p),
            0xB0..=0xCF => {
                let sixteen = c & 0xF0 == 0xB0;
                let auto = c & 0x04 != 0;
                self.signed = p[0] & 0x10 != 0;
                self.stereo = p[0] & 0x20 != 0;
                let units = (p[1] as u32 | (p[2] as u32) << 8) + 1;
                self.start(if sixteen { Mode::Pcm16 } else { Mode::Pcm8 }, auto, units);
                self.block8 = units - 1;
            }
            0xD0 | 0xD5 => self.paused = true,
            0xD4 | 0xD6 => self.paused = false,
            0x45 | 0x47 => self.paused = false,
            0xD1 => self.speaker = true,
            0xD3 => self.speaker = false,
            0xD8 => self.out.push_back(if self.speaker { 0xFF } else { 0x00 }),
            0xD9 | 0xDA => self.exit_autoinit = true,
            0xE0 => self.out.push_back(!p[0]),
            0xE1 => {
                self.out.push_back(4);
                self.out.push_back(5);
            }
            0xE3 => {
                for b in b"COPYRIGHT (C) CREATIVE TECHNOLOGY LTD, 1992.\0" {
                    self.out.push_back(*b);
                }
            }
            0xE4 => self.test_reg = p[0],
            0xE8 => self.out.push_back(self.test_reg),
            0xF2 => {
                self.irq8 = true;
                self.irq_raise = true;
            }
            0xF3 => {
                self.irq16 = true;
                self.irq_raise = true;
            }
            0xF8 => self.out.push_back(0),
            0x20 => self.out.push_back(0x80),
            _ => {}
        }
    }

    /// Transfer units (bytes or words) needed for the next `dt` ns, and the
    /// DMA channel to fetch them from.
    pub fn units_due(&mut self, dt: u64) -> (u32, usize) {
        let ch = if self.dma16 { 5 } else { 1 };
        if !self.active || self.paused {
            self.acc_ns = 0;
            return (0, ch);
        }
        let per_frame: u64 = match self.mode {
            Mode::Pcm8 | Mode::Pcm16 if self.stereo => 2,
            _ => 1,
        };
        let samples_per_unit: u64 = match self.mode {
            Mode::Adpcm4 => 2,
            Mode::Adpcm3 => 3,
            Mode::Adpcm2 => 4,
            _ => 1,
        };
        // SB Pro stereo doubles the transfer rate
        let rate = self.rate.max(1000) as u64;
        self.acc_ns += dt * rate * per_frame;
        let n = self.acc_ns / (1_000_000_000 * samples_per_unit);
        self.acc_ns -= n * 1_000_000_000 * samples_per_unit;
        // ADPCM leftovers
        while let Some(s) = self.adpcm_buf.pop_front() {
            self.set_mono((s as i32 - 128) * 256);
        }
        (n.min(8192) as u32, ch)
    }

    fn set_mono(&mut self, s: i32) {
        self.out_l = s;
        self.out_r = s;
    }

    fn adpcm(&mut self, sample: u8, bits: u8) -> u8 {
        const S4: [i8; 64] = [
            0, 1, 2, 3, 4, 5, 6, 7, 0, -1, -2, -3, -4, -5, -6, -7, 1, 3, 5, 7, 9, 11, 13, 15, -1, -3, -5, -7, -9, -11, -13, -15, 2, 6, 10, 14, 18, 22, 26, 30, -2, -6, -10, -14, -18, -22, -26, -30, 4, 12, 20, 28, 36, 44, 52, 60, -4, -12, -20, -28, -36, -44, -52, -60,
        ];
        const A4: [u8; 64] = [
            0, 0, 0, 0, 0, 16, 16, 16, 0, 0, 0, 0, 0, 16, 16, 16, 240, 0, 0, 0, 0, 16, 16, 16, 240, 0, 0, 0, 0, 16, 16, 16, 240, 0, 0, 0, 0, 16, 16, 16, 240, 0, 0, 0, 0, 16, 16, 16, 240, 0, 0, 0, 0, 0, 0, 0, 240, 0, 0, 0, 0, 0, 0, 0,
        ];
        const S3: [i8; 40] = [
            0, 1, 2, 3, 0, -1, -2, -3, 1, 3, 5, 7, -1, -3, -5, -7, 2, 6, 10, 14, -2, -6, -10, -14, 4, 12, 20, 28, -4, -12, -20, -28, 5, 15, 25, 35, -5, -15, -25, -35,
        ];
        const A3: [u8; 40] = [
            0, 0, 0, 8, 0, 0, 0, 8, 248, 0, 0, 8, 248, 0, 0, 8, 248, 0, 0, 8, 248, 0, 0, 8, 248, 0, 0, 8, 248, 0, 0, 8, 248, 0, 0, 0, 248, 0, 0, 0,
        ];
        const S2: [i8; 24] = [0, 1, 0, -1, 1, 3, -1, -3, 2, 6, -2, -6, 4, 12, -4, -12, 8, 24, -8, -24, 6, 48, -16, -48];
        const A2: [u8; 24] = [0, 4, 0, 4, 252, 4, 252, 4, 252, 4, 252, 4, 252, 4, 252, 4, 252, 4, 252, 4, 252, 0, 252, 0];
        let (smap, amap): (&[i8], &[u8]) = match bits {
            4 => (&S4, &A4),
            3 => (&S3, &A3),
            _ => (&S2, &A2),
        };
        let idx = (sample as i32 + self.adpcm_scale).clamp(0, smap.len() as i32 - 1) as usize;
        let r = (self.adpcm_ref as i32 + smap[idx] as i32).clamp(0, 255);
        self.adpcm_ref = r as u8;
        self.adpcm_scale = (self.adpcm_scale + amap[idx] as i32) & 0xFF;
        if self.adpcm_scale > smap.len() as i32 {
            self.adpcm_scale = 0;
        }
        self.adpcm_ref
    }

    /// One transfer unit fetched by DMA (None when the channel is masked).
    /// For 16-bit transfers `v` holds the word.
    pub fn dma_unit(&mut self, v: Option<u16>) {
        if self.mode == Mode::Silence {
            self.set_mono(0);
            self.silence_left = self.silence_left.saturating_sub(1);
            if self.silence_left == 0 {
                self.active = false;
                self.mode = Mode::None;
                self.irq8 = true;
                self.irq_raise = true;
            }
            return;
        }
        let Some(v) = v else { return };
        match self.mode {
            Mode::Pcm8 => {
                let b = v as u8;
                let s = if self.signed { (b as i8 as i32) * 256 } else { (b as i32 - 128) * 256 };
                self.push_sample(s);
            }
            Mode::Pcm16 => {
                let s = if self.signed { v as i16 as i32 } else { v as i32 - 32768 };
                self.push_sample(s);
            }
            Mode::Adpcm4 | Mode::Adpcm3 | Mode::Adpcm2 => {
                let b = v as u8;
                if self.adpcm_first {
                    self.adpcm_first = false;
                    self.adpcm_ref = b;
                    self.adpcm_scale = 0;
                    self.set_mono((b as i32 - 128) * 256);
                } else {
                    let samples: Vec<u8> = match self.mode {
                        Mode::Adpcm4 => vec![self.adpcm(b >> 4, 4), self.adpcm(b & 15, 4)],
                        Mode::Adpcm3 => vec![self.adpcm(b >> 5, 3), self.adpcm((b >> 2) & 7, 3), self.adpcm((b & 3) << 1, 3)],
                        _ => vec![self.adpcm(b >> 6, 2), self.adpcm((b >> 4) & 3, 2), self.adpcm((b >> 2) & 3, 2), self.adpcm(b & 3, 2)],
                    };
                    self.set_mono((samples[0] as i32 - 128) * 256);
                    for s in &samples[1..] {
                        self.adpcm_buf.push_back(*s);
                    }
                }
            }
            _ => {}
        }
        self.remaining = self.remaining.saturating_sub(1);
        if self.remaining == 0 {
            if self.mode == Mode::Pcm16 {
                self.irq16 = true;
            } else {
                self.irq8 = true;
            }
            self.irq_raise = true;
            if self.auto_init && !self.exit_autoinit {
                self.remaining = self.block8 + 1;
            } else {
                self.active = false;
                self.mode = Mode::None;
            }
        }
    }

    fn push_sample(&mut self, s: i32) {
        if self.stereo {
            if !self.pro_stereo_toggle {
                self.out_l = s;
            } else {
                self.out_r = s;
            }
            self.pro_stereo_toggle = !self.pro_stereo_toggle;
        } else {
            self.set_mono(s);
        }
    }

    pub fn silence_mode(&self) -> bool {
        self.mode == Mode::Silence
    }

    fn vol5(v: u8) -> f32 {
        // CT1745: 5-bit volume in bits 7-3, 2 dB steps from -62 dB
        static TABLE: std::sync::OnceLock<[f32; 32]> = std::sync::OnceLock::new();
        let t = TABLE.get_or_init(|| {
            let mut t = [0f32; 32];
            for (n, e) in t.iter_mut().enumerate().skip(1) {
                *e = 10f32.powf((n as f32 - 31.0) * 2.0 / 20.0);
            }
            t
        });
        t[(v >> 3) as usize]
    }

    /// Mixed output (about 16-bit range) for one 44.1 kHz frame, including CD audio.
    pub fn sample(&mut self, out_rate: f64, cd: (i16, i16)) -> (f32, f32) {
        let (fl, fr) = self.opl.sample(out_rate);
        if !self.active {
            // The output stage is AC coupled: a level held after playback stops fades out.
            self.out_l -= self.out_l / 256 + self.out_l.signum();
            self.out_r -= self.out_r / 256 + self.out_r.signum();
        }
        let m = &self.mixer;
        let (ml, mr) = (Self::vol5(m[0x30]), Self::vol5(m[0x31]));
        let (vl, vr) = (Self::vol5(m[0x32]), Self::vol5(m[0x33]));
        let (fml, fmr) = (Self::vol5(m[0x34]), Self::vol5(m[0x35]));
        let (cl, cr) = (Self::vol5(m[0x36]), Self::vol5(m[0x37]));
        let sw = m[0x3C];
        // On a DSP 4.x (SB16) the speaker commands D1h/D3h no longer gate
        // the output; the Windows 95 driver never sends D1h.
        let (dl, dr) = (self.out_l as f32, self.out_r as f32);
        let cdl = if sw & 0x04 != 0 { cd.0 as f32 * cl } else { 0.0 };
        let cdr = if sw & 0x02 != 0 { cd.1 as f32 * cr } else { 0.0 };
        let l = (dl * vl + fl as f32 * 2.0 * fml + cdl) * ml;
        let r = (dr * vr + fr as f32 * 2.0 * fmr + cdr) * mr;
        (l, r)
    }
}

fn trace_opl() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("PC5X86_TRACE_OPL").is_some())
}

fn trace_sb() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("PC5X86_TRACE_SB").is_some())
}
