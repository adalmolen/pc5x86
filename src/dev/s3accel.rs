//! The S3 Trio64 2D graphics engine (8514/A compatible register set):
//! rectangle fill, BitBLT, pattern fill, Bresenham and radial lines, short
//! stroke vectors, mono and colour pixel transfers through PIX_TRANS (E2E8h)
//! in both directions, all 16 raster operations, write/read masks, colour
//! compare and scissors. The engine finishes every command at once, so
//! GP_STAT always reports "not busy, FIFO empty", as the Windows drivers
//! expect after their checks.

use super::vga::VRAM_SIZE;

const MASK: usize = VRAM_SIZE - 1;

#[derive(Clone, Copy, PartialEq)]
enum Op {
    None,
    Rect,
    Blit,
    Pattern,
    Line,
}

pub struct Engine {
    pub cur_x: u16,
    pub cur_y: u16,
    pub desty: u16,
    pub destx: u16,
    pub err: u16,
    pub maj: u16,
    pub cmd: u16,
    pub short_stroke: u16,
    pub bkgd: u32,
    pub frgd: u32,
    pub wrt_mask: u32,
    pub rd_mask: u32,
    pub color_cmp: u32,
    pub bkgd_mix: u16,
    pub frgd_mix: u16,
    pub multi: [u16; 16],
    pub subsys: u16,
    pub advfunc: u16,
    shadow: [u16; 64],
    // command in progress waiting for CPU data
    op: Op,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    sx: i32,
    sy: i32,
    stage: Vec<u8>,
    /// colour image transfer in progress: CPU pixels replace a fixed
    /// foreground colour source (the Windows 95 driver uploads bitmaps
    /// with FRGD_MIX 27h and relies on this)
    cpu_colour: bool,
    read_fifo: std::collections::VecDeque<u8>,
    // line state for CPU-data lines
    line_left: i32,
    line_err: i32,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn rop(m: u16, s: u32, d: u32) -> u32 {
    match m & 0x0F {
        0x0 => !d,
        0x1 => 0,
        0x2 => !0,
        0x3 => d,
        0x4 => !s,
        0x5 => s ^ d,
        0x6 => !(s ^ d),
        0x7 => s,
        0x8 => !s | !d,
        0x9 => d | !s,
        0xA => s | !d,
        0xB => s | d,
        0xC => s & d,
        0xD => s & !d,
        0xE => !s & d,
        _ => !s & !d,
    }
}

fn sext14(v: u16) -> i32 {
    ((v as i32) << 18) >> 18
}

impl Engine {
    pub fn new() -> Engine {
        let mut e = Engine {
            cur_x: 0,
            cur_y: 0,
            desty: 0,
            destx: 0,
            err: 0,
            maj: 0,
            cmd: 0,
            short_stroke: 0,
            bkgd: 0,
            frgd: 0,
            wrt_mask: 0xFFFF_FFFF,
            rd_mask: 0xFFFF_FFFF,
            color_cmp: 0,
            bkgd_mix: 0,
            frgd_mix: 0,
            multi: [0; 16],
            subsys: 0,
            advfunc: 0,
            shadow: [0; 64],
            op: Op::None,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            sx: 0,
            sy: 0,
            stage: Vec::new(),
            cpu_colour: false,
            read_fifo: std::collections::VecDeque::new(),
            line_left: 0,
            line_err: 0,
        };
        e.multi[3] = 0x3FF;
        e.multi[4] = 0x3FF;
        e
    }

    fn bpp(crtc: &[u8; 256]) -> usize {
        match (crtc[0x50] >> 4) & 3 {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => 4,
        }
    }

    fn width(crtc: &[u8; 256]) -> usize {
        match (crtc[0x50] >> 6) & 3 | (crtc[0x50] & 1) << 2 {
            0 => 1024,
            1 => 640,
            2 => 800,
            3 => 1280,
            4 => 1152,
            5 => 1600,
            _ => 1024,
        }
    }

    pub fn shadow(&self, port: u16) -> u16 {
        self.shadow[(port >> 10) as usize & 63]
    }

    // ------------------------------------------------------------ ports
    pub fn read(&mut self, port: u16, _vram: &mut [u8], _crtc: &[u8; 256]) -> u16 {
        match port {
            0x9AE8 => {
                // not busy, all FIFO slots empty, read data available bit 8
                let mut s = 0x0400;
                if !self.read_fifo.is_empty() {
                    s |= 0x0100;
                }
                s
            }
            0x42E8 => 0x0000,
            0x82E8 => self.cur_y,
            0x86E8 => self.cur_x,
            0x96E8 => self.maj,
            0xBEE8 => {
                let sel = (self.multi[0xF] & 7) as usize;
                let idx = [0, 1, 2, 3, 4, 0xA, 0xE, 0xD][sel];
                self.multi[idx]
            }
            _ => self.shadow(port),
        }
    }

    /// A 16-bit write through memory-mapped I/O (A8000h + offset): the
    /// classic register offsets (8xE8..BxE8) and the packed registers at
    /// 8100h-814Fh that the Trio64 also decodes.
    pub fn write_mmio(&mut self, off: u16, v: u16, vram: &mut [u8], crtc: &[u8; 256]) {
        let multi = |idx: u16| (0xBEE8u16, idx << 12 | (v & 0xFFF));
        let (port, v) = match off {
            0x8100 => (0x82E8, v),
            0x8102 => (0x86E8, v),
            0x8108 => (0x8AE8, v),
            0x810A => (0x8EE8, v),
            0x8110 => (0x92E8, v),
            0x8118 => (0x9AE8, v),
            0x811C => (0x9EE8, v),
            0x8120 => {
                self.bkgd = (self.bkgd & 0xFFFF_0000) | v as u32;
                return;
            }
            0x8122 | 0xA2EA => {
                self.bkgd = (self.bkgd & 0xFFFF) | (v as u32) << 16;
                return;
            }
            0x8124 => {
                self.frgd = (self.frgd & 0xFFFF_0000) | v as u32;
                return;
            }
            0x8126 | 0xA6EA => {
                self.frgd = (self.frgd & 0xFFFF) | (v as u32) << 16;
                return;
            }
            0x8128 => (0xAAE8, v),
            0x812C => (0xAEE8, v),
            0x8130 => (0xB2E8, v),
            0x8134 => (0xB6E8, v),
            0x8136 => (0xBAE8, v),
            0x8138 => multi(1),
            0x813A => multi(2),
            0x813C => multi(3),
            0x813E => multi(4),
            0x8140 => multi(0xA),
            0x8142 => multi(0xD),
            0x8144 => multi(0xE),
            0x8146 => multi(0xF),
            0x8148 => multi(0),
            0x814A => (0x96E8, v),
            0x8504 => (0x42E8, v),
            0x850C => (0x4AE8, v),
            _ => (off, v),
        };
        self.write(port, v, vram, crtc);
    }

    /// A 16-bit read through memory-mapped I/O.
    pub fn read_mmio(&mut self, off: u16, vram: &mut [u8], crtc: &[u8; 256]) -> u16 {
        let port = match off {
            0x8100 => 0x82E8,
            0x8102 => 0x86E8,
            0x8118 => 0x9AE8,
            0x814A => 0x96E8,
            0x8504 => 0x42E8,
            _ => off,
        };
        self.read(port, vram, crtc)
    }

    pub fn write(&mut self, port: u16, v: u16, vram: &mut [u8], crtc: &[u8; 256]) {
        if trace_s3() {
            eprintln!("s3: {port:04X} <- {v:04X}");
        }
        self.shadow[(port >> 10) as usize & 63] = v;
        match port {
            0x42E8 => {
                if v & 0xC000 == 0x8000 {
                    // engine reset
                    self.op = Op::None;
                    self.stage.clear();
                    self.read_fifo.clear();
                }
                self.subsys = v;
            }
            0x4AE8 => self.advfunc = v,
            0x82E8 => self.cur_y = v & 0xFFF,
            0x86E8 => self.cur_x = v & 0xFFF,
            0x8AE8 => self.desty = v,
            0x8EE8 => self.destx = v,
            0x92E8 => self.err = v,
            0x96E8 => self.maj = v & 0xFFF,
            0x9AE8 => {
                self.cmd = v;
                self.start(vram, crtc);
            }
            0x9EE8 => {
                self.short_stroke = v;
                self.stroke((v >> 8) as u8, vram, crtc);
                self.stroke(v as u8, vram, crtc);
            }
            0xA2E8 => self.bkgd = self.color32(self.bkgd, v, crtc),
            0xA6E8 => self.frgd = self.color32(self.frgd, v, crtc),
            0xAAE8 => {
                self.wrt_mask = if Self::bpp(crtc) == 4 { self.color32(self.wrt_mask, v, crtc) } else { v as u32 | 0xFFFF_0000 }
            }
            0xAEE8 => self.rd_mask = self.color32(self.rd_mask, v, crtc),
            0xB2E8 => self.color_cmp = self.color32(self.color_cmp, v, crtc),
            0xB6E8 => self.bkgd_mix = v,
            0xBAE8 => self.frgd_mix = v,
            0xBEE8 => {
                let idx = (v >> 12) as usize;
                self.multi[idx] = v & 0xFFF;
            }
            _ => {}
        }
    }

    fn color32(&mut self, old: u32, v: u16, crtc: &[u8; 256]) -> u32 {
        // In 32-bit modes the 16-bit colour registers take two writes.
        // MULTIFUNC index E bit 4 selects the half that the next write
        // goes to and flips after each write, unless bit 9 is set (which
        // also pins writes to the low half).
        if Self::bpp(crtc) != 4 {
            return v as u32;
        }
        let e = self.multi[0xE];
        let high = e & 0x10 != 0 && e & 0x200 == 0;
        if e & 0x200 == 0 {
            self.multi[0xE] ^= 0x10;
        }
        if high { (old & 0xFFFF) | (v as u32) << 16 } else { (old & 0xFFFF_0000) | v as u32 }
    }

    // ------------------------------------------------------------ pixels
    fn get(vram: &[u8], a: usize, bpp: usize) -> u32 {
        match bpp {
            1 => vram[a & MASK] as u32,
            2 => u16::from_le_bytes([vram[a & MASK], vram[(a + 1) & MASK]]) as u32,
            3 => (vram[a & MASK] as u32) | (vram[(a + 1) & MASK] as u32) << 8 | (vram[(a + 2) & MASK] as u32) << 16,
            _ => u32::from_le_bytes([vram[a & MASK], vram[(a + 1) & MASK], vram[(a + 2) & MASK], vram[(a + 3) & MASK]]),
        }
    }

    fn put(vram: &mut [u8], a: usize, bpp: usize, v: u32) {
        for i in 0..bpp {
            vram[(a + i) & MASK] = (v >> (i * 8)) as u8;
        }
    }

    fn clipped(&self, x: i32, y: i32) -> bool {
        let t = (self.multi[1] & 0xFFF) as i32;
        let l = (self.multi[2] & 0xFFF) as i32;
        let b = (self.multi[3] & 0xFFF) as i32;
        let r = (self.multi[4] & 0xFFF) as i32;
        x < l || x > r || y < t || y > b
    }

    /// Draw one pixel at (x, y). `fg` selects the foreground mix (for mono
    /// sources); `cpu` is CPU pixel data and `src` the source bitmap pixel.
    #[allow(clippy::too_many_arguments)]
    fn plot(&mut self, vram: &mut [u8], crtc: &[u8; 256], x: i32, y: i32, fg: bool, cpu: u32, src: u32) {
        if x < 0 || y < 0 || self.clipped(x, y) {
            return;
        }
        let bpp = Self::bpp(crtc);
        let pitch = Self::width(crtc) * bpp;
        let a = y as usize * pitch + x as usize * bpp;
        if a + bpp > VRAM_SIZE {
            return;
        }
        let mix = if fg { self.frgd_mix } else { self.bkgd_mix };
        // In 32-bit modes only the low 24 bits of the colour registers
        // are colour; the Windows 95 driver leaves flag bits in the top
        // byte that must not reach the frame buffer (its DIB engine
        // compares whole pixels when it builds icon masks).
        let reg_mask = if bpp == 4 { 0x00FF_FFFF } else { u32::MAX };
        let s = match (mix >> 5) & 3 {
            0 => self.bkgd & reg_mask,
            1 if self.cpu_colour => cpu,
            1 => self.frgd & reg_mask,
            2 => cpu,
            _ => src,
        };
        let d = Self::get(vram, a, bpp);
        // colour compare: skip pixels whose destination equals COLOR_CMP
        if self.multi[0xE] & 0x100 != 0 {
            let eq = d == self.color_cmp & Self::full(bpp);
            let skip_on_eq = self.multi[0xE] & 0x80 == 0;
            if eq == skip_on_eq {
                return;
            }
        }
        let r = rop(mix, s, d);
        let wm = self.wrt_mask & Self::full(bpp);
        let out = (d & !wm) | (r & wm);
        Self::put(vram, a, bpp, out);
    }

    fn full(bpp: usize) -> u32 {
        match bpp {
            1 => 0xFF,
            2 => 0xFFFF,
            3 => 0xFF_FFFF,
            _ => 0xFFFF_FFFF,
        }
    }

    fn pixel_at(vram: &[u8], crtc: &[u8; 256], x: i32, y: i32) -> u32 {
        let bpp = Self::bpp(crtc);
        let pitch = Self::width(crtc) * bpp;
        if x < 0 || y < 0 {
            return 0;
        }
        Self::get(vram, y as usize * pitch + x as usize * bpp, bpp)
    }

    /// Mono source decision for pixels that do not come from the CPU.
    fn mono_from_src(&self, src: u32) -> bool {
        match (self.multi[0xA] >> 6) & 3 {
            3 => src & self.rd_mask != 0,
            _ => true,
        }
    }

    // ------------------------------------------------------------ commands
    fn start(&mut self, vram: &mut [u8], crtc: &[u8; 256]) {
        let kind = self.cmd >> 13;
        if trace_cmd() {
            eprintln!(
                "s3cmd {:04X} cur {},{} dest {},{} size {}x{} fg {:06X}/{:04X} bg {:06X}/{:04X} pixcntl {:04X} wm {:X} 50={:02X}",
                self.cmd, self.cur_x, self.cur_y, self.destx, self.desty, self.maj as i32 + 1, (self.multi[0] & 0xFFF) + 1, self.frgd, self.frgd_mix, self.bkgd, self.bkgd_mix, self.multi[0xA], self.wrt_mask, crtc[0x50]
            );
        }
        self.stage.clear();
        self.read_fifo.clear();
        self.op = Op::None;
        let pcdata = self.cmd & 0x100 != 0;
        let xp = self.cmd & 0x20 != 0;
        let yp = self.cmd & 0x80 != 0;
        self.sx = if xp { 1 } else { -1 };
        self.sy = if yp { 1 } else { -1 };
        self.x = 0;
        self.y = 0;
        self.w = self.maj as i32 + 1;
        self.h = (self.multi[0] & 0xFFF) as i32 + 1;
        match kind {
            0 => {}
            1 => {
                self.line_left = self.maj as i32 + 1;
                self.line_err = sext14(self.err);
                self.op = Op::Line;
                if !pcdata {
                    self.run_line(vram, crtc, None);
                }
            }
            2 | 3 => {
                self.op = Op::Rect;
                if pcdata {
                    if self.cmd & 1 == 0 {
                        self.image_read(vram, crtc);
                    }
                } else {
                    self.run_rect(vram, crtc);
                }
            }
            6 => {
                self.op = Op::Blit;
                self.run_blit(vram, crtc);
            }
            7 => {
                self.op = Op::Pattern;
                self.run_pattern(vram, crtc);
            }
            _ => {}
        }
    }

    fn pos(&self) -> (i32, i32) {
        (self.cur_x as i32 + self.x * self.sx, self.cur_y as i32 + self.y * self.sy)
    }

    fn run_rect(&mut self, vram: &mut [u8], crtc: &[u8; 256]) {
        let draw = self.cmd & 0x10 != 0;
        for y in 0..self.h {
            for x in 0..self.w {
                let px = self.cur_x as i32 + x * self.sx;
                let py = self.cur_y as i32 + y * self.sy;
                if draw {
                    let src = if (self.multi[0xA] >> 6) & 3 == 3 { Self::pixel_at(vram, crtc, px, py) } else { 0 };
                    let fg = self.mono_from_src(src);
                    self.plot(vram, crtc, px, py, fg, 0, src);
                }
            }
        }
        self.cur_y = (self.cur_y as i32 + self.h * self.sy) as u16 & 0xFFF;
        self.op = Op::None;
    }

    fn run_blit(&mut self, vram: &mut [u8], crtc: &[u8; 256]) {
        let (w, h) = (self.w, self.h);
        let (sx0, sy0) = (self.cur_x as i32, self.cur_y as i32);
        let (dx0, dy0) = (self.destx as i32 & 0xFFF, self.desty as i32 & 0xFFF);
        for y in 0..h {
            for x in 0..w {
                let sxp = sx0 + x * self.sx;
                let syp = sy0 + y * self.sy;
                let dxp = dx0 + x * self.sx;
                let dyp = dy0 + y * self.sy;
                let src = Self::pixel_at(vram, crtc, sxp, syp);
                let fg = self.mono_from_src(src);
                self.plot(vram, crtc, dxp, dyp, fg, 0, src);
            }
        }
        self.cur_y = (sy0 + h * self.sy) as u16 & 0xFFF;
        self.desty = (dy0 + h * self.sy) as u16 & 0xFFF;
        self.op = Op::None;
    }

    fn run_pattern(&mut self, vram: &mut [u8], crtc: &[u8; 256]) {
        let (w, h) = (self.w, self.h);
        let (px0, py0) = (self.cur_x as i32, self.cur_y as i32);
        let (dx0, dy0) = (self.destx as i32 & 0xFFF, self.desty as i32 & 0xFFF);
        for y in 0..h {
            for x in 0..w {
                let dxp = dx0 + x * self.sx;
                let dyp = dy0 + y * self.sy;
                let src = Self::pixel_at(vram, crtc, px0 + (dxp & 7), py0 + (dyp & 7));
                let fg = self.mono_from_src(src);
                self.plot(vram, crtc, dxp, dyp, fg, 0, src);
            }
        }
        self.desty = (dy0 + h * self.sy) as u16 & 0xFFF;
        self.op = Op::None;
    }

    /// Bresenham line (or radial vector). With `cpu`, draws one pixel per
    /// call using the given mono/colour data.
    fn run_line(&mut self, vram: &mut [u8], crtc: &[u8; 256], cpu: Option<(bool, u32)>) {
        let radial = self.cmd & 0x08 != 0;
        let draw = self.cmd & 0x10 != 0;
        let lastpix_off = self.cmd & 0x04 != 0;
        let axstp = sext14(self.desty);
        let diastp = sext14(self.destx);
        let ymajor = self.cmd & 0x40 != 0;
        let (dx, dy) = if radial {
            match (self.cmd >> 5) & 7 {
                0 => (1, 0),
                1 => (1, -1),
                2 => (0, -1),
                3 => (-1, -1),
                4 => (-1, 0),
                5 => (-1, 1),
                6 => (0, 1),
                _ => (1, 1),
            }
        } else {
            (if self.cmd & 0x20 != 0 { 1 } else { -1 }, if self.cmd & 0x80 != 0 { 1 } else { -1 })
        };
        let mut x = self.cur_x as i32;
        let mut y = self.cur_y as i32;
        let once = cpu.is_some();
        while self.line_left > 0 {
            let last = self.line_left == 1;
            if draw && !(last && lastpix_off) {
                let src = Self::pixel_at(vram, crtc, x, y);
                let (fg, c) = match cpu {
                    Some((f, c)) => (f, c),
                    None => (self.mono_from_src(src), 0),
                };
                self.plot(vram, crtc, x, y, fg, c, src);
            }
            self.line_left -= 1;
            if radial {
                x += dx;
                y += dy;
            } else {
                if self.line_err >= 0 {
                    if ymajor { x += dx } else { y += dy }
                    self.line_err += diastp;
                } else {
                    self.line_err += axstp;
                }
                if ymajor { y += dy } else { x += dx }
            }
            if once {
                break;
            }
        }
        self.cur_x = x as u16 & 0xFFF;
        self.cur_y = y as u16 & 0xFFF;
        self.err = self.line_err as u16 & 0x3FFF;
        if self.line_left == 0 {
            self.op = Op::None;
        }
    }

    fn stroke(&mut self, b: u8, vram: &mut [u8], crtc: &[u8; 256]) {
        let len = (b & 0x0F) as i32;
        let (dx, dy) = match b >> 5 {
            0 => (1, 0),
            1 => (1, -1),
            2 => (0, -1),
            3 => (-1, -1),
            4 => (-1, 0),
            5 => (-1, 1),
            6 => (0, 1),
            _ => (1, 1),
        };
        let draw = b & 0x10 != 0;
        let mut x = self.cur_x as i32;
        let mut y = self.cur_y as i32;
        for i in 0..=len {
            let last = i == len;
            if draw && !(last && self.cmd & 4 != 0) {
                let src = Self::pixel_at(vram, crtc, x, y);
                self.plot(vram, crtc, x, y, true, 0, src);
            }
            if !last {
                x += dx;
                y += dy;
            }
        }
        self.cur_x = (x + dx) as u16 & 0xFFF;
        self.cur_y = (y + dy) as u16 & 0xFFF;
    }

    // ------------------------------------------------------------ pixel transfer
    fn bus_bytes(&self) -> usize {
        match (self.cmd >> 9) & 3 {
            0 => 1,
            1 => 2,
            _ => 4,
        }
    }

    /// Data written to PIX_TRANS by an I/O instruction of the given size.
    pub fn pix_write_sized(&mut self, data: &[u8], vram: &mut [u8], crtc: &[u8; 256]) {
        self.pix_write_bytes(data, vram, crtc);
    }

    pub fn pix_write_bytes(&mut self, data: &[u8], vram: &mut [u8], crtc: &[u8; 256]) {
        if self.op == Op::None || self.cmd & 0x100 == 0 {
            if trace_cmd() {
                eprintln!("s3: stray pixel data ({} bytes)", data.len());
            }
            return;
        }
        let unit = self.bus_bytes();
        for &b in data {
            self.stage.push(b);
            if self.stage.len() >= unit {
                let u: Vec<u8> = self.stage.drain(..unit).collect();
                self.consume_unit(&u, vram, crtc);
                if self.op == Op::None {
                    self.stage.clear();
                    return;
                }
            }
        }
    }

    fn consume_unit(&mut self, u: &[u8], vram: &mut [u8], crtc: &[u8; 256]) {
        let swap = self.cmd & 0x1000 != 0;
        // 16-bit halves in order, optionally byte swapped
        let mut halves: Vec<u16> = Vec::with_capacity(2);
        if u.len() == 1 {
            halves.push(u[0] as u16);
        } else {
            for c in u.chunks(2) {
                let v = u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)]);
                halves.push(if swap { v.swap_bytes() } else { v });
            }
        }
        let mono = (self.multi[0xA] >> 6) & 3 == 2;
        let bpp = Self::bpp(crtc);
        // tokens: (fg, colour)
        let mut tokens: Vec<(bool, u32)> = Vec::with_capacity(32);
        if mono {
            for &h in &halves {
                let nbits = if u.len() == 1 { 8 } else { 16 };
                for i in (0..nbits).rev() {
                    tokens.push(((h >> i) & 1 != 0, 0));
                }
            }
        } else {
            // BYTE SWAP set means "low byte first", which for colour data
            // is plain memory order; clear means each 16-bit half is
            // sent high byte first
            let mut bytes = Vec::with_capacity(4);
            for &h in &halves {
                if u.len() == 1 {
                    bytes.push(h as u8);
                } else {
                    bytes.extend_from_slice(&h.to_be_bytes());
                }
            }
            for c in bytes.chunks(bpp.min(4)) {
                let mut v = 0u32;
                for (i, &b) in c.iter().enumerate() {
                    v |= (b as u32) << (i * 8);
                }
                tokens.push((true, v));
            }
        }
        if self.op == Op::Line {
            for (fg, c) in tokens {
                if self.op != Op::Line {
                    break;
                }
                self.run_line(vram, crtc, Some((fg, c)));
            }
            return;
        }
        let draw = self.cmd & 0x10 != 0;
        let cpu_colour = !mono && self.multi[0xA] & 0xC0 == 0;
        for (fg, c) in tokens {
            if self.op == Op::None {
                return;
            }
            let (px, py) = self.pos();
            if draw {
                self.cpu_colour = cpu_colour;
                self.plot(vram, crtc, px, py, fg, c, 0);
                self.cpu_colour = false;
            }
            self.x += 1;
            if self.x >= self.w {
                self.x = 0;
                self.y += 1;
                if self.y >= self.h {
                    self.cur_y = (self.cur_y as i32 + self.h * self.sy) as u16 & 0xFFF;
                    self.op = Op::None;
                }
                // the rest of this transfer unit is discarded at a row end
                return;
            }
        }
    }

    /// Screen to CPU transfer (WRTDATA = 0).
    fn image_read(&mut self, vram: &mut [u8], crtc: &[u8; 256]) {
        let bpp = Self::bpp(crtc);
        let unit = self.bus_bytes();
        for y in 0..self.h {
            let mut row = Vec::new();
            for x in 0..self.w {
                let px = self.cur_x as i32 + x * self.sx;
                let py = self.cur_y as i32 + y * self.sy;
                let v = Self::pixel_at(vram, crtc, px, py);
                for i in 0..bpp {
                    row.push((v >> (i * 8)) as u8);
                }
            }
            while row.len() % unit != 0 {
                row.push(0);
            }
            self.read_fifo.extend(row);
        }
        self.op = Op::None;
    }

    pub fn pix_read_byte(&mut self, _vram: &mut [u8], _crtc: &[u8; 256]) -> u8 {
        self.read_fifo.pop_front().unwrap_or(0xFF)
    }
}

fn trace_s3() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("PC5X86_TRACE_S3").is_some())
}

fn trace_cmd() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("PC5X86_TRACE_S3CMD").is_some())
}
