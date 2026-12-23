//! S3 Trio64 (86C764) PCI graphics adapter with 4 MB of video memory.
//!
//! Full VGA (sequencer, graphics controller with latches and all write and
//! read modes, CRTC, attribute controller, 256-colour DAC) plus the S3
//! extensions: chip identification, extended CRTC/sequencer registers, bank
//! switching, the linear frame buffer, the hardware cursor and the 2D
//! graphics engine (in `s3accel.rs`).
//!
//! Video memory layout: byte `planar_address * 4 + plane`. In the S3
//! enhanced modes the CPU addresses video memory linearly, which gives the
//! same bytes as the planar layout seen four planes at a time.

use super::s3accel::Engine;

pub const VRAM_SIZE: usize = 4 * 1024 * 1024;
const VRAM_MASK: usize = VRAM_SIZE - 1;

pub struct VgaState {
    vram: Vec<u8>,
    misc: u8,
    seq: [u8; 256],
    gc: [u8; 256],
    crtc: [u8; 256],
    attr: [u8; 32],
    attr_idx: u8,
    attr_ff: bool,
    dac_mask: u8,
    pal: [[u8; 3]; 256],
    soft_cursor: Option<(i32, i32)>,
}

pub struct Vga {
    pub vram: Vec<u8>,
    latch: [u8; 4],
    pub misc: u8,
    pub seq_idx: u8,
    pub seq: [u8; 256],
    pub gc_idx: u8,
    pub gc: [u8; 256],
    pub crtc_idx: u8,
    pub crtc: [u8; 256],
    pub attr_idx: u8,
    attr_ff: bool,
    pub attr: [u8; 32],
    pub dac_mask: u8,
    dac_read: u8,
    dac_write: u8,
    dac_comp: u8,
    dac_state: u8,
    pub pal: [[u8; 3]; 256],
    pal_rgb: [u32; 256],
    feature: u8,
    pub engine: Engine,
    /// linear frame buffer address as programmed in the PCI BAR / CR59-5A
    pub lfb_base: u32,
    pub now: u64,
    frame_start: u64,
    pub frame_ns: u64,
    line_ns: u64,
    vtotal: u32,
    vrs: u32,
    vde: u32,
    pub frames: u64,
    /// count of mode changes seen by the renderer (resolution switch effect)
    pub mode_serial: u64,
    last_geom: (u32, u32, u32),
    mmio_lo: [u8; 4],
    pub hw_cursor_fg: [u8; 4],
    pub hw_cursor_bg: [u8; 4],
    cursor_fg_idx: usize,
    cursor_bg_idx: usize,
    pub trace: bool,
    pub trace_s3: bool,
    /// written by the BIOS: built-in mouse cursor drawn by the frontend
    pub soft_cursor: Option<(i32, i32)>,
}

/// What the screen shows.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
    /// display disabled (blanked, DPMS) or no signal
    pub blank: bool,
    pub standby: bool,
    pub text: bool,
}

impl Default for Vga {
    fn default() -> Self {
        Self::new()
    }
}

impl Vga {
    pub fn new() -> Vga {
        let mut v = Vga {
            vram: vec![0; VRAM_SIZE + 16],
            latch: [0; 4],
            misc: 0x67,
            seq_idx: 0,
            seq: [0; 256],
            gc_idx: 0,
            gc: [0; 256],
            crtc_idx: 0,
            crtc: [0; 256],
            attr_idx: 0,
            attr_ff: false,
            attr: [0; 32],
            dac_mask: 0xFF,
            dac_read: 0,
            dac_write: 0,
            dac_comp: 0,
            dac_state: 0,
            pal: [[0; 3]; 256],
            pal_rgb: [0; 256],
            feature: 0,
            engine: Engine::new(),
            lfb_base: 0xE000_0000,
            now: 0,
            frame_start: 0,
            frame_ns: 14_268_000,
            line_ns: 31_778,
            vtotal: 449,
            vrs: 412,
            vde: 400,
            frames: 0,
            mode_serial: 0,
            last_geom: (0, 0, 0),
            mmio_lo: [0; 4],
            hw_cursor_fg: [0xFF; 4],
            hw_cursor_bg: [0; 4],
            cursor_fg_idx: 0,
            cursor_bg_idx: 0,
            trace: std::env::var_os("PC5X86_TRACE_VGA").is_some(),
            trace_s3: std::env::var_os("PC5X86_TRACE_S3").is_some(),
            soft_cursor: None,
        };
        v.reset();
        v
    }

    /// Power-on/POST reset of the registers (memory is kept).
    pub fn reset(&mut self) {
        self.seq = [0; 256];
        self.gc = [0; 256];
        self.crtc = [0; 256];
        self.attr = [0; 32];
        self.misc = 0x67;
        self.seq[0] = 3;
        self.seq[4] = 2;
        self.seq[8] = 0;
        self.seq[0x0D] = 0;
        self.seq[0x10] = 0x42;
        self.seq[0x11] = 0x2B;
        self.seq[0x12] = 0x47;
        self.seq[0x13] = 0x28;
        self.gc[5] = 0x10;
        self.gc[6] = 0x0E;
        self.gc[8] = 0xFF;
        self.dac_mask = 0xFF;
        // S3 identification and configuration
        self.crtc[0x2D] = 0x88;
        self.crtc[0x2E] = 0x11;
        self.crtc[0x2F] = 0x00;
        self.crtc[0x30] = 0xE1;
        self.crtc[0x32] = 0x00;
        self.crtc[0x36] = 0x02 | 0x0C; // 4 MB, PCI, fast page mode
        self.crtc[0x37] = 0xFF;
        self.crtc[0x59] = (self.lfb_base >> 24) as u8;
        self.crtc[0x5A] = (self.lfb_base >> 16) as u8;
        self.crtc[0x6A] = 0;
        self.engine = Engine::new();
        self.attr_ff = false;
    }

    // ------------------------------------------------------------ helpers
    fn color_io(&self) -> bool {
        self.misc & 1 != 0
    }

    pub fn graphics(&self) -> bool {
        self.gc[6] & 1 != 0
    }

    /// S3 linear (enhanced) CPU addressing of video memory.
    fn enhanced(&self) -> bool {
        self.crtc[0x31] & 0x08 != 0
    }

    fn bank(&self) -> usize {
        let b = if self.crtc[0x6A] != 0 {
            (self.crtc[0x6A] & 0x3F) as usize
        } else {
            (self.crtc[0x35] & 0x0F) as usize | ((self.crtc[0x51] as usize >> 2) & 3) << 4
        };
        if self.crtc[0x31] & 1 != 0 || self.crtc[0x6A] != 0 || self.enhanced() { b } else { 0 }
    }

    /// Linear frame buffer window, if enabled.
    pub fn lfb_window(&self) -> Option<(u32, u32)> {
        if self.crtc[0x58] & 0x10 == 0 {
            return None;
        }
        let base = (self.crtc[0x59] as u32) << 24 | (self.crtc[0x5A] as u32) << 16;
        let size = match self.crtc[0x58] & 3 {
            0 => 0x1_0000,
            1 => 0x10_0000,
            2 => 0x20_0000,
            _ => 0x40_0000,
        };
        Some((base & !(size - 1), size))
    }

    pub fn set_lfb_base(&mut self, base: u32) {
        self.lfb_base = base;
        self.crtc[0x59] = (base >> 24) as u8;
        self.crtc[0x5A] = (base >> 16) as u8;
    }

    fn mmio(&self) -> bool {
        self.crtc[0x53] & 0x10 != 0
    }

    pub fn dpms_standby(&self) -> bool {
        self.seq[0x0D] & 0xF0 != 0
    }

    fn update_pal(&mut self, i: usize) {
        let c = self.pal[i];
        let e = |v: u8| ((v & 0x3F) as u32 * 255 + 31) / 63;
        self.pal_rgb[i] = e(c[0]) << 16 | e(c[1]) << 8 | e(c[2]);
    }

    // ------------------------------------------------------------ memory
    /// Map a CPU address in A0000-BFFFF to an offset in the window.
    fn window(&self, a: u32) -> Option<u32> {
        let a = a - 0xA_0000;
        match (self.gc[6] >> 2) & 3 {
            0 => Some(a),
            1 => (a < 0x1_0000).then_some(a),
            2 => (0x1_0000..0x1_8000).contains(&a).then(|| a - 0x1_0000),
            _ => (0x1_8000..0x2_0000).contains(&a).then(|| a - 0x1_8000),
        }
    }

    pub fn mem_read(&mut self, a: u32) -> u8 {
        if self.mmio() && (0xA_0000..0xB_0000).contains(&a) {
            return self.mmio_read(a);
        }
        let Some(off) = self.window(a) else { return 0xFF };
        if self.enhanced() {
            let i = (off as usize + (self.bank() << 16)) & VRAM_MASK;
            if self.trace_s3 {
                eprintln!("vmem r {i:06X} {:02X}", self.vram[i]);
            }
            return self.vram[i];
        }
        let off = off as usize + (self.bank() << 16);
        let (plane_addr, plane) = if self.seq[4] & 8 != 0 {
            (off & !3, off & 3)
        } else if self.gc[5] & 0x10 != 0 {
            (off & !1, (off & 1) | (self.gc[4] as usize & 2))
        } else {
            (off, self.gc[4] as usize & 3)
        };
        let base = (plane_addr << 2) & VRAM_MASK;
        self.latch.copy_from_slice(&self.vram[base..base + 4]);
        if self.gc[5] & 0x08 == 0 {
            return self.latch[plane];
        }
        // read mode 1: colour compare
        let cmp = self.gc[2] & 0x0F;
        let dc = self.gc[7] & 0x0F;
        let mut r = 0u8;
        for bit in 0..8 {
            let mut m = true;
            for p in 0..4 {
                if dc & (1 << p) != 0 {
                    let b = (self.latch[p] >> bit) & 1;
                    if b != (cmp >> p) & 1 {
                        m = false;
                    }
                }
            }
            if m {
                r |= 1 << bit;
            }
        }
        r
    }

    pub fn mem_write(&mut self, a: u32, v: u8) {
        if self.trace && (0xB_8000..0xB_8400).contains(&a) {
            eprintln!("vga: w {a:05X} {v:02X} gc6 {:02X} seq4 {:02X} cr31 {:02X} cr53 {:02X} map {:02X}", self.gc[6], self.seq[4], self.crtc[0x31], self.crtc[0x53], self.seq[2]);
        }
        if self.mmio() && (0xA_0000..0xB_0000).contains(&a) {
            return self.mmio_write(a, v);
        }
        let Some(off) = self.window(a) else { return };
        if self.enhanced() {
            let i = (off as usize + (self.bank() << 16)) & VRAM_MASK;
            if self.trace_s3 {
                eprintln!("vmem w {i:06X} {v:02X}");
            }
            self.vram[i] = v;
            return;
        }
        let off = off as usize + (self.bank() << 16);
        let mut mask = self.seq[2] & 0x0F;
        let plane_addr = if self.seq[4] & 8 != 0 {
            mask &= 1 << (off & 3);
            off & !3
        } else if self.seq[4] & 4 == 0 {
            // odd/even
            mask &= if off & 1 != 0 { 0x0A } else { 0x05 };
            off & !1
        } else {
            off
        };
        let base = (plane_addr << 2) & VRAM_MASK;
        let mode = self.gc[5] & 3;
        let rot = self.gc[3] & 7;
        let func = (self.gc[3] >> 3) & 3;
        let bitmask = self.gc[8];
        let sr = self.gc[0];
        let esr = self.gc[1];
        for p in 0..4 {
            if mask & (1 << p) == 0 {
                continue;
            }
            let latch = self.latch[p];
            let out = match mode {
                0 => {
                    let d = v.rotate_right(rot as u32);
                    let d = if esr & (1 << p) != 0 { if sr & (1 << p) != 0 { 0xFF } else { 0 } } else { d };
                    let d = alu(func, d, latch);
                    (d & bitmask) | (latch & !bitmask)
                }
                1 => latch,
                2 => {
                    let d = if v & (1 << p) != 0 { 0xFF } else { 0 };
                    let d = alu(func, d, latch);
                    (d & bitmask) | (latch & !bitmask)
                }
                _ => {
                    let m = v.rotate_right(rot as u32) & bitmask;
                    let d = if sr & (1 << p) != 0 { 0xFF } else { 0 };
                    let d = alu(func, d, latch);
                    (d & m) | (latch & !m)
                }
            };
            self.vram[base + p] = out;
        }
    }

    pub fn lfb_read(&mut self, off: u32) -> u8 {
        self.vram[off as usize & VRAM_MASK]
    }

    pub fn lfb_write(&mut self, off: u32, v: u8) {
        if (off as usize) < VRAM_SIZE {
            self.vram[off as usize] = v;
        }
    }

    fn mmio_read(&mut self, a: u32) -> u8 {
        let off = a - 0xA_0000;
        if off >= 0x8000 && off & 0xFFFC != 0xE2E8 {
            let port = off as u16 & !1;
            let v = self.engine.read_mmio(port, &mut self.vram, &self.crtc);
            return if off & 1 != 0 { (v >> 8) as u8 } else { v as u8 };
        }
        // pixel transfer read
        self.engine.pix_read_byte(&mut self.vram, &self.crtc)
    }

    fn mmio_write(&mut self, a: u32, v: u8) {
        let off = a - 0xA_0000;
        if off >= 0x8000 && off & 0xFFFC != 0xE2E8 {
            if off & 1 == 0 {
                self.mmio_lo[0] = v;
            } else {
                let w = (v as u16) << 8 | self.mmio_lo[0] as u16;
                let port = off as u16 & !1;
                self.engine.write_mmio(port, w, &mut self.vram, &self.crtc);
            }
            return;
        }
        if self.trace_s3 {
            eprintln!("pixw {off:04X} {v:02X}");
        }
        self.engine.pix_write_bytes(&[v], &mut self.vram, &self.crtc);
    }

    // ------------------------------------------------------------ ports
    pub fn io_read(&mut self, port: u16) -> u8 {
        let v = self.io_read_inner(port);
        if self.trace && port != 0x3DA && port != 0x3BA {
            eprintln!("vga: in  {port:03X} -> {v:02X}");
        }
        v
    }

    fn io_read_inner(&mut self, port: u16) -> u8 {
        let mono = !self.color_io();
        match port {
            0x3B4 | 0x3B5 | 0x3BA if !mono => 0xFF,
            0x3D4 | 0x3D5 | 0x3DA if mono => 0xFF,
            0x3C0 => self.attr_idx,
            0x3C1 => self.attr[(self.attr_idx & 0x1F) as usize],
            0x3C2 => 0x10, // switch sense: colour monitor
            0x3C3 => 1,
            0x3C4 => self.seq_idx,
            0x3C5 => self.seq_read(),
            0x3C6 => self.dac_mask,
            0x3C7 => self.dac_state,
            0x3C8 => self.dac_write,
            0x3C9 => {
                let i = self.dac_read as usize;
                let v = self.pal[i][self.dac_comp as usize];
                self.dac_comp += 1;
                if self.dac_comp == 3 {
                    self.dac_comp = 0;
                    self.dac_read = self.dac_read.wrapping_add(1);
                }
                v
            }
            0x3CA => self.feature,
            0x3CC => self.misc,
            0x3CE => self.gc_idx,
            0x3CF => self.gc[self.gc_idx as usize],
            0x3B4 | 0x3D4 => self.crtc_idx,
            0x3B5 | 0x3D5 => self.crtc_read(),
            0x3BA | 0x3DA => {
                self.attr_ff = false;
                self.input_status1()
            }
            _ => 0xFF,
        }
    }

    pub fn io_write(&mut self, port: u16, v: u8) {
        let mono = !self.color_io();
        if self.trace {
            eprintln!("vga: out {port:03X},{v:02X}");
        }
        match port {
            0x3B4 | 0x3B5 | 0x3BA if !mono => {}
            0x3D4 | 0x3D5 | 0x3DA if mono => {}
            0x3C0 | 0x3C1 => {
                if !self.attr_ff {
                    self.attr_idx = v & 0x3F;
                } else {
                    let i = (self.attr_idx & 0x1F) as usize;
                    // palette registers are writable only while PAS = 0
                    if i >= 0x10 || self.attr_idx & 0x20 == 0 {
                        self.attr[i] = v;
                    }
                }
                self.attr_ff = !self.attr_ff;
            }
            0x3C2 => self.misc = v,
            0x3C3 => {}
            0x3C4 => self.seq_idx = v,
            0x3C5 => self.seq_write(v),
            0x3C6 => self.dac_mask = v,
            0x3C7 => {
                self.dac_read = v;
                self.dac_comp = 0;
                self.dac_state = 0;
            }
            0x3C8 => {
                self.dac_write = v;
                self.dac_comp = 0;
                self.dac_state = 3;
            }
            0x3C9 => {
                let i = self.dac_write as usize;
                self.pal[i][self.dac_comp as usize] = v & 0x3F;
                self.dac_comp += 1;
                if self.dac_comp == 3 {
                    self.dac_comp = 0;
                    self.update_pal(i);
                    self.dac_write = self.dac_write.wrapping_add(1);
                }
            }
            0x3CE => self.gc_idx = v,
            0x3CF => self.gc[self.gc_idx as usize] = v,
            0x3B4 | 0x3D4 => self.crtc_idx = v,
            0x3B5 | 0x3D5 => self.crtc_write(v),
            0x3BA | 0x3DA => self.feature = v,
            _ => {}
        }
    }

    fn seq_read(&self) -> u8 {
        let i = self.seq_idx as usize;
        match i {
            0x08 => self.seq[8],
            _ if i >= 0x09 && self.seq[8] & 0x0F != 0x06 => 0xFF,
            _ => self.seq[i],
        }
    }

    fn seq_write(&mut self, v: u8) {
        let i = self.seq_idx as usize;
        if i >= 0x09 && i != 0x08 && self.seq[8] & 0x0F != 0x06 {
            return;
        }
        self.seq[i] = v;
    }

    fn crtc_read(&mut self) -> u8 {
        let i = self.crtc_idx as usize;
        match i {
            0x4A => {
                let r = self.hw_cursor_fg[self.cursor_fg_idx & 3];
                self.cursor_fg_idx += 1;
                r
            }
            0x4B => {
                let r = self.hw_cursor_bg[self.cursor_bg_idx & 3];
                self.cursor_bg_idx += 1;
                r
            }
            0x45 => {
                self.cursor_fg_idx = 0;
                self.cursor_bg_idx = 0;
                self.crtc[0x45]
            }
            _ => self.crtc[i],
        }
    }

    fn crtc_write(&mut self, v: u8) {
        let i = self.crtc_idx as usize;
        if i <= 7 && self.crtc[0x11] & 0x80 != 0 {
            if i == 7 {
                self.crtc[7] = (self.crtc[7] & !0x10) | (v & 0x10);
            }
            return;
        }
        match i {
            0x2D | 0x2E | 0x2F | 0x30 | 0x36 => {} // read-only identification
            0x4A => {
                self.hw_cursor_fg[self.cursor_fg_idx & 3] = v;
                self.cursor_fg_idx += 1;
            }
            0x4B => {
                self.hw_cursor_bg[self.cursor_bg_idx & 3] = v;
                self.cursor_bg_idx += 1;
            }
            _ => {
                if self.trace_s3 && i >= 0x30 {
                    eprintln!("s3: CR{i:02X} = {v:02X}");
                }
                self.crtc[i] = v;
            }
        }
        if i == 0x45 {
            self.cursor_fg_idx = 0;
            self.cursor_bg_idx = 0;
        }
    }

    // ------------------------------------------------------------ timing
    fn htotal_chars(&self) -> u32 {
        self.crtc[0] as u32 + 5 + ((self.crtc[0x5D] as u32 & 1) << 8)
    }

    fn vtotal_lines(&self) -> u32 {
        let c = &self.crtc;
        let v = c[6] as u32 | (c[7] as u32 & 1) << 8 | (c[7] as u32 & 0x20) << 4 | (c[0x5E] as u32 & 1) << 10;
        v + 2
    }

    fn vde_lines(&self) -> u32 {
        let c = &self.crtc;
        let v = c[0x12] as u32 | (c[7] as u32 & 2) << 7 | (c[7] as u32 & 0x40) << 3 | (c[0x5E] as u32 & 2) << 9;
        v + 1
    }

    fn vrs_line(&self) -> u32 {
        let c = &self.crtc;
        c[0x10] as u32 | (c[7] as u32 & 4) << 6 | (c[7] as u32 & 0x80) << 2 | (c[0x5E] as u32 & 0x10) << 6
    }

    fn dot_clock(&self) -> f64 {
        match (self.misc >> 2) & 3 {
            0 => 25_175_000.0,
            1 => 28_322_000.0,
            _ => {
                // S3 PLL: SR12 (N, R), SR13 (M)
                let n = (self.seq[0x12] & 0x1F) as f64 + 2.0;
                let r = ((self.seq[0x12] >> 5) & 3) as i32;
                let m = (self.seq[0x13] & 0x7F) as f64 + 2.0;
                let f = 14_318_180.0 * m / (n * (1 << r) as f64);
                if (10e6..200e6).contains(&f) { f } else { 40_000_000.0 }
            }
        }
    }

    /// Recompute frame timing from the CRTC registers.
    pub fn recalc_timing(&mut self) {
        let dots = if self.seq[1] & 1 != 0 { 8 } else { 9 };
        let mut clock = self.dot_clock();
        if self.seq[1] & 8 != 0 {
            clock /= 2.0;
        }
        let ht = self.htotal_chars().max(20) as f64 * dots as f64;
        let mut line = ht / clock * 1e9;
        // keep a sane horizontal frequency (S3 drivers program various clocks)
        if !(10_000.0..=80_000.0).contains(&line) {
            line = 31_778.0;
        }
        let vt = self.vtotal_lines().max(100);
        let mut frame = line * vt as f64;
        if !(8_000_000.0..=25_000_000.0).contains(&frame) {
            frame = 14_268_000.0;
            line = frame / vt as f64;
        }
        self.line_ns = line as u64;
        self.frame_ns = frame as u64;
        self.vtotal = vt;
        self.vrs = self.vrs_line().min(vt - 1);
        self.vde = self.vde_lines().min(vt);
    }

    /// Advance the frame clock. Returns true when a new frame started
    /// (vertical retrace began).
    pub fn tick(&mut self, now: u64) -> bool {
        self.now = now;
        if now >= self.frame_start + self.frame_ns {
            let n = (now - self.frame_start) / self.frame_ns.max(1);
            self.frame_start += n * self.frame_ns;
            self.frames += n;
            self.recalc_timing();
            return true;
        }
        false
    }

    pub fn next_frame_at(&self) -> u64 {
        self.frame_start + self.frame_ns
    }

    fn input_status1(&mut self) -> u8 {
        let t = self.now.saturating_sub(self.frame_start);
        let line = (t / self.line_ns.max(1)) as u32;
        let in_line = t % self.line_ns.max(1);
        let mut s = 0u8;
        let vblank = line >= self.vde;
        let hblank = in_line > self.line_ns * 4 / 5;
        if vblank || hblank {
            s |= 1;
        }
        if line >= self.vrs && line < self.vrs + 2 {
            s |= 8;
        }
        s | 0x04
    }

    /// True while in vertical retrace (for the BIOS and frontend).
    pub fn in_vretrace(&self) -> bool {
        let t = self.now.saturating_sub(self.frame_start);
        let line = (t / self.line_ns.max(1)) as u32;
        line >= self.vrs && line < self.vrs + 2
    }

    // ------------------------------------------------------------ S3 engine ports
    pub fn engine_read(&mut self, port: u16, size: u8) -> u32 {
        if port == 0xE2E8 || port == 0xE2EA {
            let mut v = 0u32;
            for i in 0..size {
                v |= (self.engine.pix_read_byte(&mut self.vram, &self.crtc) as u32) << (i * 8);
            }
            return v;
        }
        let w = self.engine.read(port & !1, &mut self.vram, &self.crtc) as u32;
        if port & 1 != 0 { w >> 8 } else { w }
    }

    pub fn engine_write(&mut self, port: u16, size: u8, v: u32) {
        if self.trace_s3 {
            eprintln!("s3: out {port:04X},{v:0w$X}", w = size as usize * 2);
        }
        if port == 0xE2E8 || port == 0xE2EA {
            let b = v.to_le_bytes();
            self.engine.pix_write_sized(&b[..size as usize], &mut self.vram, &self.crtc);
            return;
        }
        if size == 1 {
            // byte access to a 16-bit register
            let cur = self.engine.shadow(port & !1);
            let w = if port & 1 != 0 { (cur & 0x00FF) | (v as u16) << 8 } else { (cur & 0xFF00) | v as u16 };
            self.engine.write(port & !1, w, &mut self.vram, &self.crtc);
        } else {
            self.engine.write(port, v as u16, &mut self.vram, &self.crtc);
            if size == 4 {
                self.engine.write(port + 2, (v >> 16) as u16, &mut self.vram, &self.crtc);
            }
        }
    }

    // ------------------------------------------------------------ rendering
    fn start_address(&self) -> u32 {
        let c = &self.crtc;
        let mut s = (c[0x0C] as u32) << 8 | c[0x0D] as u32;
        if c[0x69] != 0 {
            s |= (c[0x69] as u32 & 0x1F) << 16;
        } else {
            s |= ((c[0x31] as u32 >> 4) & 3) << 16 | (c[0x51] as u32 & 3) << 18;
        }
        s
    }

    fn offset(&self) -> u32 {
        let c = &self.crtc;
        let mut o = c[0x13] as u32;
        if c[0x51] & 0x30 != 0 {
            o |= ((c[0x51] as u32 >> 4) & 3) << 8;
        } else if c[0x43] & 4 != 0 {
            o |= 0x100;
        }
        o
    }

    /// Bits per pixel of an S3 enhanced (linear) display mode, or None for
    /// standard VGA scanning.
    fn linear_bpp(&self) -> Option<u32> {
        match self.crtc[0x67] >> 4 {
            0x1 => return Some(8),
            0x3 => return Some(15),
            0x5 => return Some(16),
            0x7 => return Some(24),
            0xD => return Some(32),
            _ => {}
        }
        if self.attr[0x10] & 0x40 != 0 && (self.crtc[0x3A] & 0x10 != 0 || self.enhanced()) {
            return Some(8);
        }
        None
    }

    pub fn render(&mut self, f: &mut Frame) {
        f.standby = self.dpms_standby();
        f.blank = self.seq[1] & 0x20 != 0 || f.standby || self.attr_idx & 0x20 == 0 && self.graphics() && false;
        f.text = !self.graphics();
        if let Some(bpp) = self.linear_bpp() {
            self.render_linear(f, bpp);
        } else if !self.graphics() {
            self.render_text(f);
        } else {
            self.render_planar(f);
        }
        let g = (f.width, f.height, self.graphics() as u32);
        if g != self.last_geom {
            self.last_geom = g;
            self.mode_serial += 1;
        }
        if self.crtc[0x45] & 1 != 0 && self.linear_bpp().is_some() {
            self.draw_hw_cursor(f);
        }
    }

    fn rows_geometry(&self) -> (u32, u32, bool) {
        let max_scan = (self.crtc[9] & 0x1F) as u32 + 1;
        let dbl = self.crtc[9] & 0x80 != 0;
        (max_scan, self.vde_lines(), dbl)
    }

    fn render_text(&mut self, f: &mut Frame) {
        let dots = if self.seq[1] & 1 != 0 { 8 } else { 9 };
        let cols = (self.crtc[1] as u32 + 1).clamp(1, 200);
        let (ch_h, lines, dbl) = self.rows_geometry();
        let lines = if dbl { lines / 2 } else { lines }.clamp(1, 1024);
        let ch_h = ch_h.max(1);
        let width = cols * dots;
        let height = lines;
        f.width = width;
        f.height = height;
        f.pixels.resize((width * height) as usize, 0);
        let start = self.start_address();
        let offset = self.offset() * 2;
        let blink_on = (self.frames / 16) & 1 != 0;
        let cur_on = (self.frames / 8) & 1 != 0;
        let cur_pos = ((self.crtc[0x0E] as u32) << 8 | self.crtc[0x0F] as u32) + ((self.crtc[0x0B] as u32 >> 5) & 3);
        let cur_start = (self.crtc[0x0A] & 0x1F) as u32;
        let cur_end = (self.crtc[0x0B] & 0x1F) as u32;
        let cur_off = self.crtc[0x0A] & 0x20 != 0;
        let ac10 = self.attr[0x10];
        let blink_mode = ac10 & 0x08 != 0;
        let line_gfx = ac10 & 0x04 != 0;
        let mono = ac10 & 0x02 != 0;
        let ul_line = (self.crtc[0x14] & 0x1F) as u32;
        let sr3 = self.seq[3];
        let map_a = (((sr3 >> 5) & 1) | ((sr3 >> 1) & 6)) as usize;
        let map_b = (((sr3 >> 4) & 1) << 2 | (sr3 & 3)) as usize;
        let map_off = |m: usize| -> usize { (m & 3) * 0x4000 + if m & 4 != 0 { 0x2000 } else { 0 } };
        let (fa, fb) = (map_off(map_a), map_off(map_b));
        let word_mode = self.crtc[0x17] & 0x40 == 0;
        let dword = self.crtc[0x14] & 0x40 != 0;
        let line_cmp = self.line_compare();
        let mut row_addr = start;
        let mut y = 0u32;
        let mut row_line = (self.crtc[8] & 0x1F) as u32;
        while y < height {
            if y == line_cmp {
                row_addr = 0;
                row_line = 0;
            }
            for cx in 0..cols {
                let counter = row_addr + cx;
                let ma = if dword {
                    counter << 2
                } else if word_mode {
                    counter << 1
                } else {
                    counter
                } as usize;
                let base = (ma << 2) & VRAM_MASK;
                let ch = self.vram[base] as usize;
                let at = self.vram[base + 1];
                let fmap = if at & 8 != 0 { fa } else { fb };
                let glyph = self.vram[((fmap + ch * 32 + row_line as usize) << 2 | 2) & VRAM_MASK];
                let mut fg = at & 0x0F;
                let mut bg = at >> 4;
                if blink_mode {
                    bg &= 7;
                    if at & 0x80 != 0 && blink_on {
                        fg = bg;
                    }
                }
                let mut bits = glyph as u32;
                if mono && row_line == ul_line && at & 7 == 1 {
                    bits = 0xFF;
                }
                if !cur_off && counter == cur_pos && row_line >= cur_start && row_line <= cur_end && cur_on {
                    bits = 0xFF;
                }
                let fgc = self.attr_color(fg);
                let bgc = self.attr_color(bg);
                let o = (y * width + cx * dots) as usize;
                for i in 0..8 {
                    f.pixels[o + i] = if bits & (0x80 >> i) != 0 { fgc } else { bgc };
                }
                if dots == 9 {
                    let ninth = line_gfx && (0xC0..=0xDF).contains(&ch) && bits & 1 != 0;
                    f.pixels[o + 8] = if ninth { fgc } else { bgc };
                }
            }
            y += 1;
            row_line += 1;
            if row_line >= ch_h {
                row_line = 0;
                row_addr += offset;
            }
        }
    }

    fn line_compare(&self) -> u32 {
        let c = &self.crtc;
        let v = c[0x18] as u32 | (c[7] as u32 & 0x10) << 4 | (c[9] as u32 & 0x40) << 3 | (c[0x5E] as u32 & 0x40) << 4;
        let dbl = c[9] & 0x80 != 0;
        if dbl { v / 2 } else { v }
    }

    /// Attribute controller palette -> RGB through the DAC.
    #[inline]
    fn attr_color(&self, idx: u8) -> u32 {
        let ac10 = self.attr[0x10];
        let mut v = self.attr[(idx & 0x0F) as usize] & 0x3F;
        let c14 = self.attr[0x14];
        if ac10 & 0x80 != 0 {
            v = (v & 0x0F) | (c14 & 3) << 4;
        }
        let v = v | (c14 & 0x0C) << 4;
        self.pal_rgb[(v & self.dac_mask) as usize]
    }

    fn render_planar(&mut self, f: &mut Frame) {
        let ac10 = self.attr[0x10];
        let mode256 = ac10 & 0x40 != 0;
        let shift = (self.gc[5] >> 5) & 3;
        let chars = (self.crtc[1] as u32 + 1 + ((self.crtc[0x5D] as u32 & 2) << 7)).clamp(1, 400);
        let width = if mode256 { chars * 4 } else { chars * 8 }.clamp(1, 1600);
        let (max_scan, vde, dbl) = self.rows_geometry();
        let lines = if dbl { vde / 2 } else { vde }.max(1);
        let cr17 = self.crtc[0x17];
        let cga = cr17 & 3 != 3;
        let max_scan = max_scan.max(1);
        let (height, rep) = if cga { (lines, 1) } else { ((lines / max_scan).max(1), max_scan) };
        let height = height.clamp(1, 1200);
        f.width = width;
        f.height = height;
        f.pixels.resize((width * height) as usize, 0);
        let start = self.start_address();
        let offset = self.offset() * 2;
        let word_mode = cr17 & 0x40 == 0;
        let dword = self.crtc[0x14] & 0x40 != 0;
        let plane_en = self.attr[0x12] & 0x0F;
        let line_cmp = self.line_compare();
        let pan = (self.attr[0x13] & 7) as usize;
        for y in 0..height {
            let src_line = y * rep;
            let (row_addr, scan) = if src_line >= line_cmp {
                let l = src_line - line_cmp;
                ((l / max_scan) * offset, l % max_scan)
            } else {
                (start + (src_line / max_scan) * offset, src_line % max_scan)
            };
            let o = (y * width) as usize;
            let mut x = 0usize;
            let mut cx = 0u32;
            let mut skip = if mode256 { pan / 2 } else { pan };
            while x < width as usize && cx < 2048 {
                let counter = row_addr + cx;
                let mut ma = if dword {
                    counter << 2
                } else if word_mode {
                    (counter << 1) | if cr17 & 0x20 != 0 { (counter >> 15) & 1 } else { (counter >> 13) & 1 }
                } else {
                    counter
                };
                // CGA/Hercules compatible row scan substitution
                if cr17 & 1 == 0 {
                    ma = (ma & !0x2000) | ((scan & 1) << 13);
                }
                if cr17 & 2 == 0 {
                    ma = (ma & !0x4000) | ((scan & 2) << 13);
                }
                let base = ((ma as usize) << 2) & VRAM_MASK;
                let p = [self.vram[base], self.vram[base + 1], self.vram[base + 2], self.vram[base + 3]];
                if mode256 {
                    for &b in &p {
                        if skip > 0 {
                            skip -= 1;
                            continue;
                        }
                        if x < width as usize {
                            f.pixels[o + x] = self.pal_rgb[(b & self.dac_mask) as usize];
                            x += 1;
                        }
                    }
                } else {
                    for bit in 0..8usize {
                        let v = match shift {
                            0 => {
                                let m = 0x80 >> bit;
                                ((p[0] & m != 0) as u8) | ((p[1] & m != 0) as u8) << 1 | ((p[2] & m != 0) as u8) << 2 | ((p[3] & m != 0) as u8) << 3
                            }
                            1 => {
                                // CGA 4-colour interleave: pixels 0-3 from plane 0, 4-7 from plane 1
                                let src = if bit < 4 { p[0] } else { p[1] };
                                let s = 6 - (bit & 3) * 2;
                                let src2 = if bit < 4 { p[2] } else { p[3] };
                                ((src >> s) & 3) | ((src2 >> s) & 3) << 2
                            }
                            _ => {
                                let src = p[bit / 2];
                                if bit & 1 == 0 { src >> 4 } else { src & 0x0F }
                            }
                        } & plane_en;
                        if skip > 0 {
                            skip -= 1;
                            continue;
                        }
                        if x < width as usize {
                            f.pixels[o + x] = self.attr_color(v);
                            x += 1;
                        }
                    }
                }
                cx += 1;
            }
        }
    }

    fn render_linear(&mut self, f: &mut Frame, bpp: u32) {
        let bytes = match bpp {
            8 => 1,
            15 | 16 => 2,
            24 => 3,
            _ => 4,
        };
        let pitch = (self.offset() * 8).max(1) as usize;
        let chars = self.crtc[1] as u32 + 1 + ((self.crtc[0x5D] as u32 & 2) << 7);
        let mut width = chars * 8;
        let max_w = (pitch / bytes) as u32;
        while width > max_w && width > 320 {
            width /= 2;
        }
        if bytes == 3 && width > max_w {
            width = max_w;
        }
        let (max_scan, lines, dbl) = self.rows_geometry();
        let mut height = if dbl { lines / 2 } else { lines };
        height = (height / max_scan.max(1)).max(1);
        let width = width.clamp(1, 1600);
        let height = height.clamp(1, 1200);
        f.width = width;
        f.height = height;
        f.pixels.resize((width * height) as usize, 0);
        let start = (self.start_address() as usize) * 4;
        let line_cmp = self.line_compare();
        for y in 0..height as usize {
            let row = if (y as u32) >= line_cmp { y - line_cmp as usize } else { y };
            let base = if (y as u32) >= line_cmp { row * pitch } else { start + y * pitch };
            let o = y * width as usize;
            for x in 0..width as usize {
                let a = (base + x * bytes) & VRAM_MASK;
                let px = match bytes {
                    1 => self.pal_rgb[(self.vram[a] & self.dac_mask) as usize],
                    2 => {
                        let v = u16::from_le_bytes([self.vram[a], self.vram[(a + 1) & VRAM_MASK]]) as u32;
                        if bpp == 15 {
                            let r = (v >> 10) & 31;
                            let g = (v >> 5) & 31;
                            let b = v & 31;
                            (r << 3 | r >> 2) << 16 | (g << 3 | g >> 2) << 8 | (b << 3 | b >> 2)
                        } else {
                            let r = (v >> 11) & 31;
                            let g = (v >> 5) & 63;
                            let b = v & 31;
                            (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | (b << 3 | b >> 2)
                        }
                    }
                    3 => (self.vram[(a + 2) & VRAM_MASK] as u32) << 16 | (self.vram[(a + 1) & VRAM_MASK] as u32) << 8 | self.vram[a] as u32,
                    _ => (self.vram[(a + 2) & VRAM_MASK] as u32) << 16 | (self.vram[(a + 1) & VRAM_MASK] as u32) << 8 | self.vram[a] as u32,
                };
                f.pixels[o + x] = px;
            }
        }
    }

    fn draw_hw_cursor(&self, f: &mut Frame) {
        let c = &self.crtc;
        let x = ((c[0x46] as i32 & 7) << 8 | c[0x47] as i32) - (c[0x4E] as i32 & 63);
        let y = ((c[0x48] as i32 & 7) << 8 | c[0x49] as i32) - (c[0x4F] as i32 & 63);
        let base = (((c[0x4C] as usize & 0x0F) << 8 | c[0x4D] as usize) * 1024) & VRAM_MASK;
        let bpp = self.linear_bpp().unwrap_or(8);
        let color = |stack: &[u8; 4]| -> u32 {
            match bpp {
                8 => self.pal_rgb[stack[0] as usize],
                15 => {
                    let v = u16::from_le_bytes([stack[0], stack[1]]) as u32;
                    ((v >> 10) & 31) << 19 | ((v >> 5) & 31) << 11 | (v & 31) << 3
                }
                16 => {
                    let v = u16::from_le_bytes([stack[0], stack[1]]) as u32;
                    ((v >> 11) & 31) << 19 | ((v >> 5) & 63) << 10 | (v & 31) << 3
                }
                _ => (stack[2] as u32) << 16 | (stack[1] as u32) << 8 | stack[0] as u32,
            }
        };
        let fg = color(&self.hw_cursor_fg);
        let bg = color(&self.hw_cursor_bg);
        for row in 0..64i32 {
            let sy = y + row + (c[0x4F] as i32 & 63);
            let sy = sy - (c[0x4F] as i32 & 63) * 0;
            if sy < 0 || sy >= f.height as i32 {
                continue;
            }
            let line = base + row as usize * 16;
            for grp in 0..4usize {
                let and = u16::from_be_bytes([self.vram[(line + grp * 4) & VRAM_MASK], self.vram[(line + grp * 4 + 1) & VRAM_MASK]]);
                let xor = u16::from_be_bytes([self.vram[(line + grp * 4 + 2) & VRAM_MASK], self.vram[(line + grp * 4 + 3) & VRAM_MASK]]);
                for b in 0..16 {
                    let sx = x + (grp * 16 + b) as i32;
                    if sx < 0 || sx >= f.width as i32 {
                        continue;
                    }
                    let a = (and >> (15 - b)) & 1;
                    let xo = (xor >> (15 - b)) & 1;
                    let o = (sy as u32 * f.width + sx as u32) as usize;
                    match (a, xo) {
                        (0, 0) => f.pixels[o] = bg,
                        (0, 1) => f.pixels[o] = fg,
                        (1, 1) => f.pixels[o] ^= 0xFFFFFF,
                        _ => {}
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ BIOS helpers
    /// Copy of the adapter state a BIOS mode set touches (registers,
    /// palette, memory), so that a mode set made on behalf of a
    /// virtualised DOS box can be undone on the real hardware.
    pub fn save_state(&self) -> VgaState {
        VgaState {
            vram: self.vram.clone(),
            misc: self.misc,
            seq: self.seq,
            gc: self.gc,
            crtc: self.crtc,
            attr: self.attr,
            attr_idx: self.attr_idx,
            attr_ff: self.attr_ff,
            dac_mask: self.dac_mask,
            pal: self.pal,
            soft_cursor: self.soft_cursor,
        }
    }
    pub fn restore_state(&mut self, s: VgaState) {
        self.vram = s.vram;
        self.misc = s.misc;
        self.seq = s.seq;
        self.gc = s.gc;
        self.crtc = s.crtc;
        self.attr = s.attr;
        self.attr_idx = s.attr_idx;
        self.attr_ff = s.attr_ff;
        self.dac_mask = s.dac_mask;
        for (i, c) in s.pal.iter().enumerate() {
            self.set_pal(i, c[0], c[1], c[2]);
        }
        self.soft_cursor = s.soft_cursor;
        self.mode_serial += 1;
        self.recalc_timing();
    }

    pub fn set_pal(&mut self, i: usize, r: u8, g: u8, b: u8) {
        self.pal[i] = [r & 0x3F, g & 0x3F, b & 0x3F];
        self.update_pal(i);
    }

    pub fn attr_ff_reset(&mut self) {
        self.attr_ff = false;
    }

    pub fn screen_on(&self) -> bool {
        self.attr_idx & 0x20 != 0
    }
}

#[inline]
fn alu(func: u8, d: u8, latch: u8) -> u8 {
    match func {
        0 => d,
        1 => d & latch,
        2 => d | latch,
        _ => d ^ latch,
    }
}
