//! Mouse support in the BIOS:
//!
//! * the PS/2 pointing device interface (INT 15h AH=C2h) with the IRQ 12
//!   handler that collects packets and calls the registered far handler,
//! * a built-in INT 33h mouse driver (Setup option, on by default) so DOS
//!   programs find a mouse without loading a driver. Its pointer follows
//!   the host pointer; the frontend draws the cursor.

use super::*;

pub const BTN_LEFT: u8 = 1;
pub const BTN_RIGHT: u8 = 2;
pub const BTN_MIDDLE: u8 = 4;

#[derive(Clone, Copy, Default)]
pub struct ButtonLog {
    pub count: u16,
    pub x: i32,
    pub y: i32,
}

pub struct MouseDrv {
    /// built-in INT 33h driver installed (Setup) and not disabled (fn 1Fh)
    pub enabled: bool,
    pub installed: bool,
    pub x: f64,
    pub y: f64,
    pub buttons: u8,
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub visible: i32,
    pub ratio_x: f64,
    pub ratio_y: f64,
    pub mickey_x: f64,
    pub mickey_y: f64,
    pub press: [ButtonLog; 3],
    pub release: [ButtonLog; 3],
    pub handler_mask: u16,
    pub handler: (u16, u16),
    pub events: u16,
    pub hot_x: i32,
    pub hot_y: i32,
    /// a program has called INT 33h
    pub used: bool,
    /// virtual screen size for the host pointer mapping
    pub virt_w: i32,
    pub virt_h: i32,
    /// earliest time of the next user handler call
    next_event: u64,
    // PS/2 BIOS interface
    ps2_handler: Option<(u16, u16)>,
    ps2_enabled: bool,
    ps2_packet: [u8; 3],
    ps2_n: usize,
}

impl Default for MouseDrv {
    fn default() -> Self {
        Self::new()
    }
}

impl MouseDrv {
    pub fn new() -> MouseDrv {
        MouseDrv {
            enabled: true,
            installed: true,
            x: 320.0,
            y: 100.0,
            buttons: 0,
            min_x: 0,
            max_x: 639,
            min_y: 0,
            max_y: 199,
            visible: -1,
            ratio_x: 8.0,
            ratio_y: 16.0,
            mickey_x: 0.0,
            mickey_y: 0.0,
            press: [ButtonLog::default(); 3],
            release: [ButtonLog::default(); 3],
            handler_mask: 0,
            handler: (0, 0),
            events: 0,
            hot_x: 0,
            hot_y: 0,
            used: false,
            virt_w: 640,
            virt_h: 200,
            next_event: 0,
            ps2_handler: None,
            ps2_enabled: false,
            ps2_packet: [0; 3],
            ps2_n: 0,
        }
    }

    /// Machine reset.
    pub fn reset_all(&mut self) {
        let installed = self.installed;
        *self = MouseDrv::new();
        self.installed = installed;
        self.enabled = installed;
    }

    /// INT 33h function 0: reset for the given virtual screen size.
    fn reset(&mut self, w: i32, h: i32) {
        let keep = (
            self.used,
            self.buttons,
            self.installed,
            self.ps2_handler,
            self.ps2_enabled,
        );
        *self = MouseDrv::new();
        (
            self.used,
            self.buttons,
            self.installed,
            self.ps2_handler,
            self.ps2_enabled,
        ) = keep;
        self.max_x = w - 1;
        self.max_y = h - 1;
        self.x = (w / 2) as f64;
        self.y = (h / 2) as f64;
    }

    pub fn ix(&self) -> i32 {
        (self.x as i32).clamp(self.min_x, self.max_x)
    }

    pub fn iy(&self) -> i32 {
        (self.y as i32).clamp(self.min_y, self.max_y)
    }

    /// Relative motion in mickeys (captured host mouse).
    pub fn motion(&mut self, mx: f64, my: f64) {
        if !self.enabled || (mx == 0.0 && my == 0.0) {
            return;
        }
        self.mickey_x += mx;
        self.mickey_y += my;
        self.x =
            (self.x + mx * 8.0 / self.ratio_x).clamp(self.min_x as f64, self.max_x as f64 + 0.999);
        self.y =
            (self.y + my * 8.0 / self.ratio_y).clamp(self.min_y as f64, self.max_y as f64 + 0.999);
        self.events |= 1;
    }

    /// The host pointer is at (fx, fy) as a fraction of the screen and moved
    /// (dx, dy) screen fractions since the last call.
    pub fn move_to_fraction(&mut self, fx: f64, fy: f64, dx: f64, dy: f64) {
        if !self.enabled {
            return;
        }
        let (w, h) = (
            (self.max_x - self.min_x + 1) as f64,
            (self.max_y - self.min_y + 1) as f64,
        );
        let (vw, vh) = (self.virt_w as f64, self.virt_h as f64);
        let vx = fx * vw;
        let vy = fy * vh;
        let _ = (w, h);
        let nx = vx.clamp(self.min_x as f64, self.max_x as f64 + 0.999);
        let ny = vy.clamp(self.min_y as f64, self.max_y as f64 + 0.999);
        let moved = nx as i32 != self.x as i32 || ny as i32 != self.y as i32;
        self.x = nx;
        self.y = ny;
        let (pdx, pdy) = (dx * vw, dy * vh);
        if pdx != 0.0 || pdy != 0.0 {
            self.mickey_x += pdx * self.ratio_x / 8.0;
            self.mickey_y += pdy * self.ratio_y / 8.0;
            self.events |= 1;
        } else if moved {
            self.events |= 1;
        }
    }

    pub fn set_buttons(&mut self, b: u8) {
        if !self.enabled {
            return;
        }
        let (x, y) = (self.ix(), self.iy());
        for i in 0..3 {
            let bit = 1u8 << i;
            let ev_bit = [1u16, 3, 5][i];
            if b & bit != 0 && self.buttons & bit == 0 {
                self.press[i].count = self.press[i].count.saturating_add(1);
                self.press[i].x = x;
                self.press[i].y = y;
                self.events |= 1 << ev_bit;
            } else if b & bit == 0 && self.buttons & bit != 0 {
                self.release[i].count = self.release[i].count.saturating_add(1);
                self.release[i].x = x;
                self.release[i].y = y;
                self.events |= 1 << (ev_bit + 1);
            }
        }
        self.buttons = b;
    }

    fn handler_due(&self) -> bool {
        self.enabled && self.handler_mask & self.events != 0 && self.handler != (0, 0)
    }

    /// The user event handler should be called (the BIOS raises IRQ 12).
    pub fn event_due(&mut self, now: u64) -> bool {
        if self.handler_due() && now >= self.next_event {
            self.next_event = now + 5_000_000;
            return true;
        }
        false
    }

    /// The PS/2 interface is in use by a program (packets go to hardware).
    pub fn ps2_active(&self) -> bool {
        self.ps2_enabled
    }

    /// MS-DOS and FreeDOS point INT 33h at an IRET while they start; the
    /// built-in driver is put back whenever INT 33h points at a bare IRET or
    /// at nothing. A driver loaded later is left alone.
    pub fn keep_vector(&self, c: &Cpu, bus: &mut Bus) {
        if !self.installed {
            return;
        }
        let (seg, off) = get_vec(c, bus, 0x33);
        if seg == ROM_SEG && off == stub_off(0x33) {
            return;
        }
        let target = ((seg as u32) << 4) + off as u32;
        if (seg == 0 && off == 0) || (target < 0xA0000 && rd8(c, bus, target) == 0xCF) {
            set_vec(c, bus, 0x33, ROM_SEG, stub_off(0x33));
        }
    }
}

/// Virtual screen size for the current video mode.
fn mode_size(b: &Bios, c: &Cpu, bus: &mut Bus) -> (i32, i32) {
    if b.vid.vesa != 0 {
        let cols = bda16(c, bus, 0x4A) as i32;
        let rows = bda8(c, bus, 0x84) as i32 + 1;
        return (cols * 8, rows * 16);
    }
    match bda8(c, bus, 0x49) & 0x7F {
        0x0F | 0x10 => (640, 350),
        0x11 | 0x12 => (640, 480),
        0x00..=0x03 | 0x07 => (640, (bda8(c, bus, 0x84) as i32 + 1).max(25) * 8),
        _ => (640, 200),
    }
}

/// Position of the cursor on the rendered frame for the frontend overlay.
pub fn update_soft_cursor(b: &Bios, c: &Cpu, bus: &mut Bus) {
    let m = &b.mouse;
    if !m.enabled || m.visible < 0 || !m.used {
        bus.dev.vga.soft_cursor = None;
        return;
    }
    let (x, y) = (m.ix(), m.iy());
    let mode = bda8(c, bus, 0x49) & 0x7F;
    let pos = if b.vid.vesa != 0 {
        (x - m.hot_x, y - m.hot_y)
    } else {
        match mode {
            0x00..=0x03 | 0x07 => {
                // text: the cell under the pointer (frame pixels)
                let cols = bda16(c, bus, 0x4A).max(1) as i32;
                let ch = bda8(c, bus, 0x85).max(1) as i32;
                let cw = if bus.dev.vga.seq[1] & 1 != 0 { 8 } else { 9 };
                let col = x * cols / 640;
                (col * cw, (y / 8) * ch)
            }
            0x04 | 0x05 | 0x0D | 0x13 => (x / 2 - m.hot_x, y - m.hot_y),
            _ => (x - m.hot_x, y - m.hot_y),
        }
    };
    bus.dev.vga.soft_cursor = Some(pos);
}

// ------------------------------------------------------------ INT 33h

pub fn int33(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, _now: u64) {
    let f = ax(c);
    let (bxv, cxv, dxv) = (bx(c), cx(c), dx(c));
    b.mouse.used = true;
    if b.trace33 {
        eprintln!(
            "int33 ax={f:04X} bx={bxv:04X} cx={cxv:04X} dx={dxv:04X} pos={},{} btn={}",
            b.mouse.ix(),
            b.mouse.iy(),
            b.mouse.buttons
        );
    }
    if !b.mouse.installed {
        return;
    }
    match f {
        0x00 | 0x21 => {
            let (w, h) = mode_size(b, c, bus);
            b.mouse.reset(w, h);
            b.mouse.virt_w = w;
            b.mouse.virt_h = h;
            b.mouse.used = true;
            set16(c, EAX, 0xFFFF);
            set16(c, EBX, 3);
        }
        0x01 => b.mouse.visible = (b.mouse.visible + 1).min(0),
        0x02 => b.mouse.visible -= 1,
        0x03 => {
            let (bt, x, y) = (
                b.mouse.buttons as u16,
                b.mouse.ix() as u16,
                b.mouse.iy() as u16,
            );
            set16(c, EBX, bt);
            set16(c, ECX, x);
            set16(c, EDX, y);
        }
        0x04 => {
            let ms = &mut b.mouse;
            ms.x = (cxv as i16 as i32).clamp(ms.min_x, ms.max_x) as f64;
            ms.y = (dxv as i16 as i32).clamp(ms.min_y, ms.max_y) as f64;
        }
        0x05 | 0x06 => {
            let i = (bxv as usize).min(2);
            let ms = &mut b.mouse;
            let log = if f == 5 {
                &mut ms.press[i]
            } else {
                &mut ms.release[i]
            };
            let (n, x, y) = (log.count, log.x as u16, log.y as u16);
            log.count = 0;
            let bt = ms.buttons as u16;
            set16(c, EBX, n);
            set16(c, ECX, x);
            set16(c, EDX, y);
            set16(c, EAX, bt);
        }
        0x07 | 0x08 => {
            let (a, bb) = (cxv as i16 as i32, dxv as i16 as i32);
            let (lo, hi) = (a.min(bb), a.max(bb));
            let ms = &mut b.mouse;
            if f == 7 {
                ms.min_x = lo;
                ms.max_x = hi;
                ms.x = ms.x.clamp(lo as f64, hi as f64);
                ms.virt_w = ms.virt_w.max(hi + 1);
            } else {
                ms.min_y = lo;
                ms.max_y = hi;
                ms.y = ms.y.clamp(lo as f64, hi as f64);
                ms.virt_h = ms.virt_h.max(hi + 1);
            }
        }
        0x09 => {
            b.mouse.hot_x = bxv as i16 as i32;
            b.mouse.hot_y = cxv as i16 as i32;
        }
        0x0A => {}
        0x0B => {
            let ms = &mut b.mouse;
            let (mx, my) = (ms.mickey_x as i32 as u16, ms.mickey_y as i32 as u16);
            ms.mickey_x = ms.mickey_x.fract();
            ms.mickey_y = ms.mickey_y.fract();
            set16(c, ECX, mx);
            set16(c, EDX, my);
        }
        0x0C => {
            b.mouse.events = 0;
            b.mouse.handler_mask = cxv;
            b.mouse.handler = (c.seg[ES].sel, dxv);
        }
        0x0F => {
            if cxv != 0 {
                b.mouse.ratio_x = cxv as f64;
            }
            if dxv != 0 {
                b.mouse.ratio_y = dxv as f64;
            }
        }
        0x10 => {}
        0x13 => {}
        0x14 => {
            let (oseg, ooff) = b.mouse.handler;
            let omask = b.mouse.handler_mask;
            b.mouse.handler_mask = cxv;
            b.mouse.handler = (c.seg[ES].sel, dxv);
            set16(c, ECX, omask);
            set16(c, EDX, ooff);
            c.set_sreg_real(ES, oseg);
        }
        0x15 => set16(c, EBX, 0x0200),
        0x16 | 0x17 => {
            // save / restore driver state: positions and handler
            let a = seg_lin(c, ES, dxv as u32);
            let ms = &mut b.mouse;
            if f == 0x16 {
                let mut buf = [0u8; 16];
                buf[0..2].copy_from_slice(&(ms.ix() as u16).to_le_bytes());
                buf[2..4].copy_from_slice(&(ms.iy() as u16).to_le_bytes());
                buf[4..6].copy_from_slice(&ms.handler_mask.to_le_bytes());
                buf[6..8].copy_from_slice(&ms.handler.1.to_le_bytes());
                buf[8..10].copy_from_slice(&ms.handler.0.to_le_bytes());
                buf[10..12].copy_from_slice(&(ms.visible as i16).to_le_bytes());
                wr_block(c, bus, a, &buf);
            } else {
                let mut buf = [0u8; 16];
                rd_block(c, bus, a, &mut buf);
                let w = |i: usize| u16::from_le_bytes([buf[i], buf[i + 1]]);
                ms.x = w(0) as f64;
                ms.y = w(2) as f64;
                ms.handler_mask = w(4);
                ms.handler = (w(8), w(6));
                ms.visible = (w(10) as i16 as i32).min(0);
            }
        }
        0x1A => {
            b.mouse.ratio_x = (bxv.max(1)) as f64;
            b.mouse.ratio_y = (cxv.max(1)) as f64;
        }
        0x1B => {
            set16(c, EBX, 50);
            set16(c, ECX, 50);
            set16(c, EDX, 50);
        }
        0x1D => {}
        0x1E => set16(c, EBX, 0),
        0x1F => {
            b.mouse.enabled = false;
            set16(c, EAX, 0x001F);
            let (s, o) = (ROM_SEG, OFF_IRET);
            set16(c, EBX, o);
            c.set_sreg_real(ES, s);
        }
        0x20 => {
            b.mouse.enabled = true;
            set16(c, EAX, 0x0020);
        }
        0x22 | 0x23 => set16(c, EBX, 0),
        0x24 => {
            set16(c, EBX, 0x0726);
            set16(c, ECX, 0x0400);
        }
        0x26 => {
            set16(c, EBX, 0);
            let (mx, my) = (b.mouse.max_x as u16, b.mouse.max_y as u16);
            set16(c, ECX, mx);
            set16(c, EDX, my);
        }
        0x2A => {
            let (v, hx, hy) = (
                b.mouse.visible as i16 as u16,
                b.mouse.hot_x as u16,
                b.mouse.hot_y as u16,
            );
            set16(c, EAX, v);
            set16(c, EBX, hx);
            set16(c, ECX, hy);
            set16(c, EDX, 4);
        }
        0x4D => {
            // copyright string
            c.set_sreg_real(ES, VROM_SEG);
            set16(c, EDI, 0x40);
        }
        0x6D => {
            set16(c, EBX, 0x0726);
        }
        _ => {}
    }
    update_soft_cursor(b, c, bus);
}

// ------------------------------------------------------------ IRQ 12

fn far_call(c: &mut Cpu, bus: &mut Bus, target: (u16, u16), ret: u16) -> bool {
    if c.cr0 & 1 != 0 && !c.v86() {
        return false;
    }
    if c.push16(bus, ROM_SEG).is_err() || c.push16(bus, ret).is_err() {
        return false;
    }
    c.set_sreg_real(CS, target.0);
    c.eip = target.1 as u32;
    true
}

/// INT 74h (IRQ 12) service. Collects PS/2 packets for the INT 15h C2h
/// handler, or calls the INT 33h user handler of the built-in driver.
pub fn int74(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, _now: u64) {
    // the ROM handler read status (AH) and, for aux data, the byte (AL)
    if ah(c) & 0x21 == 0x21 {
        let v = al(c);
        if b.trace33 {
            eprintln!(
                "int74: byte {:02X} n={} enabled={} handler={:X?} pm={} v86={}",
                v,
                b.mouse.ps2_n,
                b.mouse.ps2_enabled,
                b.mouse.ps2_handler,
                c.cr0 & 1,
                c.v86()
            );
        }
        let m = &mut b.mouse;
        if m.ps2_n == 0 && v & 0x08 == 0 {
            return; // out of sync
        }
        m.ps2_packet[m.ps2_n] = v;
        m.ps2_n += 1;
        if m.ps2_n < 3 {
            return;
        }
        m.ps2_n = 0;
        if let (true, Some(h)) = (m.ps2_enabled, m.ps2_handler) {
            let p = m.ps2_packet;
            if c.cr0 & 1 != 0 && !c.v86() {
                return;
            }
            for w in [p[0] as u16, p[1] as u16, p[2] as u16, 0u16] {
                if c.push16(bus, w).is_err() {
                    return;
                }
            }
            far_call(c, bus, h, int74_return(true));
        }
        return;
    }
    // built-in INT 33h driver: user event handler
    let m = &mut b.mouse;
    if !m.handler_due() {
        return;
    }
    let ev = m.events & m.handler_mask;
    m.events = 0;
    let h = m.handler;
    let regs = (
        ev,
        m.buttons as u16,
        m.ix() as u16,
        m.iy() as u16,
        m.mickey_x as i32 as u16,
        m.mickey_y as i32 as u16,
    );
    if b.trace33 {
        eprintln!(
            "int33 handler {:04X}:{:04X} ev={:04X} pos={},{} btn={}",
            h.0, h.1, regs.0, regs.2, regs.3, regs.1
        );
    }
    set16(c, EAX, regs.0);
    set16(c, EBX, regs.1);
    set16(c, ECX, regs.2);
    set16(c, EDX, regs.3);
    set16(c, ESI, regs.4);
    set16(c, EDI, regs.5);
    // DS is the driver's data segment for the handler (Microsoft driver
    // leaves it undefined); keep the caller's
    far_call(c, bus, h, int74_return(false));
}

// ------------------------------------------------------------ INT 15h C2h

pub fn int15_c2(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    let ok = |c: &mut Cpu| {
        set_hi(c, EAX, 0);
        set_cf(c, false);
    };
    let err = |c: &mut Cpu, e: u8| {
        set_hi(c, EAX, e);
        set_cf(c, true);
    };
    if b.trace33 {
        eprintln!(
            "int15 C2: AX={:04X} BX={:04X} ES={:04X}",
            ax(c),
            bx(c),
            c.seg[ES].sel
        );
    }
    let kbc = &mut bus.dev.kbc;
    match al(c) {
        0x00 => match bh(c) {
            0 => {
                b.mouse.ps2_enabled = false;
                kbc.mouse.enabled = false;
                ok(c);
            }
            1 => {
                if b.mouse.ps2_handler.is_none() {
                    return err(c, 5);
                }
                b.mouse.ps2_enabled = true;
                b.mouse.ps2_n = 0;
                kbc.mouse.enabled = true;
                kbc.cmd_byte = (kbc.cmd_byte | 0x02) & !0x20;
                ok(c);
                // Unmask IRQ 12 with real OUTs from ROM code, so that an
                // interrupt virtualiser (Windows VPICD) sees the unmask too.
                if b.trace33 {
                    eprintln!("int15 C200 return at {:04X}:{:08X}", c.seg[CS].sel, c.eip);
                }
                if c.seg[CS].sel == ROM_SEG && c.eip == stub_off(0x15) as u32 + 6 {
                    c.eip = OFF_PS2_UNMASK as u32;
                } else {
                    bus.dev.pic.s.imr &= !0x10;
                    bus.dev.pic.m.imr &= !0x04;
                }
            }
            _ => err(c, 1),
        },
        0x01 => {
            b.mouse.ps2_enabled = false;
            b.mouse.ps2_n = 0;
            kbc.mouse.enabled = false;
            kbc.mouse.rate = 100;
            kbc.mouse.resolution = 2;
            kbc.mouse.scaling21 = false;
            set16(c, EBX, 0x00AA);
            ok(c);
        }
        0x02 => {
            let r = [10u32, 20, 40, 60, 80, 100, 200];
            match r.get(bh(c) as usize) {
                Some(&v) => {
                    kbc.mouse.rate = v;
                    ok(c)
                }
                None => err(c, 2),
            }
        }
        0x03 => {
            if bh(c) <= 3 {
                kbc.mouse.resolution = bh(c);
                ok(c)
            } else {
                err(c, 2)
            }
        }
        0x04 => {
            set_hi(c, EBX, 0);
            ok(c);
        }
        0x05 => {
            if bh(c) == 0 || bh(c) > 8 {
                return err(c, 2);
            }
            b.mouse.ps2_enabled = false;
            b.mouse.ps2_n = 0;
            kbc.mouse.enabled = false;
            kbc.mouse.rate = 100;
            kbc.mouse.resolution = 2;
            kbc.mouse.scaling21 = false;
            ok(c);
        }
        0x06 => match bh(c) {
            0 => {
                let st = (kbc.mouse.remote as u8) << 6
                    | (kbc.mouse.enabled as u8) << 5
                    | (kbc.mouse.scaling21 as u8) << 4
                    | (kbc.mouse.buttons & 1) << 2
                    | (kbc.mouse.buttons & 2) >> 1
                    | (kbc.mouse.buttons & 4) >> 1;
                let (res, rate) = (kbc.mouse.resolution, kbc.mouse.rate as u8);
                set_lo(c, EBX, st);
                set_lo(c, ECX, res);
                set_lo(c, EDX, rate);
                ok(c);
            }
            1 => {
                kbc.mouse.scaling21 = false;
                ok(c)
            }
            2 => {
                kbc.mouse.scaling21 = true;
                ok(c)
            }
            _ => err(c, 1),
        },
        0x07 => {
            let (s, o) = (c.seg[ES].sel, bx(c));
            b.mouse.ps2_handler = if s == 0 && o == 0 { None } else { Some((s, o)) };
            if b.mouse.ps2_handler.is_none() {
                b.mouse.ps2_enabled = false;
            }
            ok(c);
        }
        _ => err(c, 1),
    }
}
