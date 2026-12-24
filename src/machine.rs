//! The PC-5x86 machine: device set, I/O port decoding, emulated time and the
//! main execution loop.
//!
//! Emulated time is derived from the CPU cycle counter: one cycle of the
//! 133 MHz core is 7.5 ns. All timers (PIT, RTC, DSP sample rate, CD audio,
//! disk timing, video retrace) run on that clock, so Turbo, pause and
//! headless `--fast` runs behave the same.

use crate::bios::Bios;
use crate::bus::Bus;
use crate::cpu::{Cpu, Step};
use crate::dev::cmos::Cmos;
use crate::dev::dma::Dma;
use crate::dev::fdc::Fdc;
use crate::dev::ide::{Channel, Drive};
use crate::dev::kbc::Kbc;
use crate::dev::pci::Pci;
use crate::dev::pic_pit::{Pic, Pit};
use crate::dev::sb16::Sb16;
use crate::dev::uart::Uart;
use crate::dev::vga::Vga;
use crate::disk::Disk;
use crate::hostfs::HostFs;

pub const AUDIO_RATE: u32 = 44100;
/// Device tick granularity in ns.
const TICK_NS: u64 = 10_000;

#[inline]
pub fn cycles_to_ns(c: u64) -> u64 {
    c * 15 / 2
}

#[inline]
pub fn ns_to_cycles(ns: u64) -> u64 {
    (ns * 2).div_ceil(15)
}

/// Events for the frontend (drive sounds, LEDs).
#[derive(Default)]
pub struct Fx {
    pub floppy_motor: bool,
    pub floppy_steps: u32,
    pub floppy_reads: u32,
    pub floppy_led: u64,
    pub hdd_led: u64,
    pub hdd_seeks: u32,
    pub cd_led: u64,
    pub cd_seeks: u32,
}

pub struct Devices {
    pub now: u64,
    pub pic: Pic,
    pub pit: Pit,
    pub dma: Dma,
    pub kbc: Kbc,
    pub cmos: Cmos,
    pub pci: Pci,
    pub vga: Vga,
    pub ide: [Channel; 2],
    pub fdc: Fdc,
    pub floppy: [Option<Disk>; 2],
    pub sb: Sb16,
    pub uart: [Uart; 2],
    pub port61: u8,
    pub port92: u8,
    pub post_code: u8,
    /// Register writes the video BIOS replays with real OUT instructions
    /// (read back through port E6h by the ROM), so that a display driver
    /// that tracks the VGA through trapped I/O sees a mode set.
    pub vga_replay: std::collections::VecDeque<u8>,
    pub fx: Fx,
    pub trace_fdc: bool,
    pub reset_request: bool,
    /// debugging: start a step trace of this many instructions
    pub trace_req: u32,
    pub hostfs: Option<HostFs>,
    /// host drive (primary slave) visible to software
    pub host_visible: bool,
    pub host_dirty_at: u64,
    // timing
    last_tick: u64,
    pit_acc: u64,
    audio_acc: u64,
    pub audio: Vec<f32>,
    pub audio_enabled: bool,
    pub volume: f32,
    spk_sum: u32,
    spk_n: u32,
    dc_prev: f32,
    dc_l: f32,
    kbc_stuck: [u64; 2],
    uart_irq: [bool; 2],
    pub int_dirty: bool,
    pub fpu_busy: bool,
    /// extra sample sources mixed into the output (drive sounds)
    pub sfx: Option<Box<dyn FnMut() -> f32 + Send>>,
    pub network_on: bool,
    pub ne: crate::dev::ne2000::Ne2000,
    pub nat: Option<crate::net::Nat>,
    pub port_forward: Vec<String>,
    net_poll_at: u64,
    trace_net: bool,
}

impl Devices {
    pub fn new() -> Devices {
        Devices {
            now: 0,
            pic: Pic::new(),
            pit: Pit::new(),
            dma: Dma::new(),
            kbc: Kbc::new(),
            cmos: Cmos::new(None),
            pci: Pci::new(),
            vga: Vga::new(),
            ide: [Channel::new(), Channel::new()],
            fdc: Fdc::new(),
            floppy: [None, None],
            sb: Sb16::new(),
            uart: [Uart::new(0x3F8, 4), Uart::new(0x2F8, 3)],
            port61: 0,
            port92: 0,
            post_code: 0,
            vga_replay: std::collections::VecDeque::new(),
            fx: Fx::default(),
            trace_fdc: std::env::var_os("PC5X86_TRACE_FDC").is_some(),
            reset_request: false,
            trace_req: 0,
            hostfs: None,
            host_visible: false,
            host_dirty_at: 0,
            last_tick: 0,
            pit_acc: 0,
            audio_acc: 0,
            audio: Vec::new(),
            audio_enabled: true,
            volume: 0.8,
            spk_sum: 0,
            spk_n: 0,
            dc_prev: 0.0,
            dc_l: 0.0,
            kbc_stuck: [0; 2],
            uart_irq: [false; 2],
            int_dirty: true,
            fpu_busy: false,
            sfx: None,
            network_on: false,
            ne: crate::dev::ne2000::Ne2000::new([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]),
            nat: None,
            port_forward: Vec::new(),
            net_poll_at: 0,
            trace_net: std::env::var_os("PC5X86_TRACE_NET").is_some(),
        }
    }

    /// Reset of all devices at power-on / POST (memory and media stay).
    pub fn reset_all(&mut self) {
        self.pic = Pic::new();
        self.pit = Pit::new();
        self.dma.reset();
        self.kbc.reset();
        self.vga.reset();
        for c in self.ide.iter_mut() {
            c.reset();
        }
        self.fdc.reset();
        self.sb.reset();
        for u in self.uart.iter_mut() {
            u.reset();
        }
        self.pci.reset();
        self.ne.reset();
        self.port61 = 0;
        self.port92 = 0;
        self.int_dirty = true;
    }

    fn speaker_on(&self) -> bool {
        self.port61 & 2 != 0 && (self.pit.ch[2].out || !self.pit.ch[2].gate)
    }

    /// Advance all devices to `now`.
    pub fn tick(&mut self, bus_ram: &mut [u8], now: u64) {
        if now <= self.last_tick {
            return;
        }
        let dt = now - self.last_tick;
        self.last_tick = now;
        self.now = now;
        // PIT at 1.193182 MHz
        self.pit_acc += dt * 1_193_182;
        let ticks = self.pit_acc / 1_000_000_000;
        self.pit_acc %= 1_000_000_000;
        if ticks > 0 && self.pit.advance(ticks as u32) > 0 {
            self.pic.raise(0);
            self.int_dirty = true;
        }
        // RTC and OPL timers
        if self.cmos.tick(now) {
            self.pic.raise(8);
            self.int_dirty = true;
        }
        self.sb.opl.tick_timers(dt as f64 / 1000.0);
        // keyboard controller
        self.kbc.tick(now);
        let (i1, i12) = self.kbc.take_irqs();
        if i1 {
            self.pic.raise(1);
            self.int_dirty = true;
        }
        if i12 {
            if crate::dev::kbc::trace_kbc() {
                eprintln!("irq12 raised: slave imr {:02X} master imr {:02X}", self.pic.s.imr, self.pic.m.imr);
            }
            self.pic.raise(12);
            self.int_dirty = true;
        }
        // Safety net: a byte in the output buffer whose interrupt got lost
        // (PIC re-initialised in between) is signalled again after 50 ms.
        if let Some(irq) = self.kbc.obf_irq() {
            let k = if irq == 1 { 0 } else { 1 };
            let (imr, irr, isr, bit) = if irq == 1 { (self.pic.m.imr, self.pic.m.irr, self.pic.m.isr, 2u8) } else { (self.pic.s.imr, self.pic.s.irr, self.pic.s.isr, 0x10u8) };
            if imr & bit == 0 && (irr | isr) & bit == 0 && now - self.kbc.obf_since > 50_000_000 {
                if self.kbc_stuck[k] == 0 || now - self.kbc_stuck[k] > 50_000_000 {
                    self.kbc_stuck[k] = now;
                    self.pic.raise(irq);
                    self.int_dirty = true;
                }
            }
        }
        // floppy controller (programs that drive it directly, such as the
        // Windows 95 floppy driver, wait for IRQ 6)
        if let Some(t) = self.fdc.irq_at
            && now >= t
        {
            self.fdc.irq_at = None;
            if self.fdc.dor & 0x08 != 0 {
                self.pic.raise(6);
                self.int_dirty = true;
            }
        }
        // IDE
        for (i, c) in self.ide.iter_mut().enumerate() {
            c.tick(now);
            if c.irq {
                c.irq = false;
                self.pic.raise(if i == 0 { 14 } else { 15 });
                self.int_dirty = true;
            }
            if c.activity() {
                if i == 0 {
                    self.fx.hdd_led = now + 60_000_000;
                } else {
                    self.fx.cd_led = now + 100_000_000;
                }
            }
            for d in c.drives.iter_mut().flatten() {
                if d.seeks > 0 {
                    if i == 0 {
                        self.fx.hdd_seeks += d.seeks;
                    } else {
                        self.fx.cd_seeks += d.seeks;
                    }
                    d.seeks = 0;
                }
            }
            if c.disk_written {
                c.disk_written = false;
                self.host_dirty_at = now;
            }
        }
        // serial ports
        for i in 0..2 {
            let l = self.uart[i].irq_line;
            if l && !self.uart_irq[i] {
                self.pic.raise(self.uart[i].irq);
                self.int_dirty = true;
            }
            self.uart_irq[i] = l;
        }
        // Sound Blaster DMA
        let (n, ch) = self.sb.units_due(dt);
        for _ in 0..n {
            if self.sb.silence_mode() {
                self.sb.dma_unit(None);
                continue;
            }
            match self.dma.next_addr(ch) {
                Some((a, _tc)) => {
                    let a = a as usize;
                    let v = if ch >= 4 {
                        if a + 1 < bus_ram.len() { u16::from_le_bytes([bus_ram[a], bus_ram[a + 1]]) } else { 0 }
                    } else if a < bus_ram.len() {
                        bus_ram[a] as u16
                    } else {
                        0x80
                    };
                    self.sb.dma_unit(Some(v));
                }
                None => {
                    self.sb.dma_unit(None);
                    break;
                }
            }
        }
        if self.sb.irq_raise {
            self.sb.irq_raise = false;
            self.pic.raise(5);
            self.int_dirty = true;
        }
        // network
        if now >= self.net_poll_at {
            self.net_poll_at = now + 1_000_000;
            self.net_service();
        }
        // video frame clock
        self.vga.tick(now);
        // speaker integration and audio
        self.spk_n += 2;
        let c2 = &self.pit.ch[2];
        if self.port61 & 3 == 3 && c2.counting && c2.mode & 3 == 3 && c2.reload != 0 && c2.reload < 1_193_182 / 14_000 {
            // A square wave above hearing: the cone just sits at its average
            // position (sampling it at the tick rate would alias it into an
            // audible whistle).
            self.spk_sum += 1;
        } else if self.speaker_on() {
            self.spk_sum += 2;
        }
        self.audio_acc += dt * AUDIO_RATE as u64;
        while self.audio_acc >= 1_000_000_000 {
            self.audio_acc -= 1_000_000_000;
            self.gen_sample();
        }
    }

    fn gen_sample(&mut self) {
        let spk = if self.spk_n > 0 { self.spk_sum as f32 / self.spk_n as f32 } else { 0.0 };
        self.spk_sum = 0;
        self.spk_n = 0;
        let x = spk * 0.2;
        let y = x - self.dc_prev + 0.995 * self.dc_l;
        self.dc_prev = x;
        self.dc_l = y;
        let cd = self.ide[1].cdrom().map(|a| a.audio_sample()).unwrap_or((0, 0));
        let (sl, sr) = self.sb.sample(AUDIO_RATE as f64, cd);
        let fx = match self.sfx.as_mut() {
            Some(f) => f(),
            None => 0.0,
        };
        let gain = 2.5 / 32768.0;
        let l = (y + sl * gain + fx) * self.volume;
        let r = (y + sr * gain + fx) * self.volume;
        let soft = |v: f32| if v.abs() < 0.8 { v } else { v.signum() * (0.8 + (v.abs() - 0.8).min(1.0) * 0.2) };
        if self.audio_enabled && self.audio.len() < AUDIO_RATE as usize * 2 {
            self.audio.push(soft(l));
            self.audio.push(soft(r));
        }
    }

    /// Switch the network (NAT) on or off. Off means no cable: nothing is
    /// sent or received, but the card stays present.
    pub fn set_network(&mut self, on: bool) {
        self.network_on = on;
        self.ne.link = on;
        if on {
            if self.nat.is_none() {
                let nat = crate::net::Nat::new(self.ne.mac, &self.port_forward);
                for w in &nat.warnings {
                    eprintln!("network: {w}");
                }
                self.nat = Some(nat);
            }
        } else {
            self.nat = None;
            self.ne.tx.clear();
        }
    }

    fn net_service(&mut self) {
        if let Some(nat) = self.nat.as_mut() {
            for f in self.ne.tx.drain(..) {
                if self.trace_net {
                    eprintln!("net {:>8} ms guest> {}", self.now / 1_000_000, crate::net::describe(&f));
                }
                nat.input(&f);
            }
            nat.poll();
            while let Some(f) = nat.out.front() {
                if !self.ne.can_receive(f.len()) {
                    break;
                }
                let f = nat.out.pop_front().unwrap();
                if self.trace_net {
                    eprintln!("net {:>8} ms <guest {}", self.now / 1_000_000, crate::net::describe(&f));
                }
                self.ne.receive(&f);
            }
        } else {
            self.ne.tx.clear();
        }
        self.ne_irq();
    }

    pub fn ne_irq(&mut self) {
        if self.ne.irq_raise {
            self.ne.irq_raise = false;
            self.pic.raise(crate::dev::ne2000::IRQ);
            self.int_dirty = true;
        }
    }

    /// Update the A20 gate from the 8042 and port 92h.
    pub fn a20(&self) -> bool {
        self.kbc.a20 || self.port92 & 2 != 0
    }
}

impl Default for Devices {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------ I/O decoding

fn is_ide_data(p: u16) -> bool {
    p == 0x1F0 || p == 0x170
}

fn is_ne_data(p: u16) -> bool {
    (0x310..=0x317).contains(&p)
}

fn is_s3_engine(p: u16) -> bool {
    // byte accesses to the high half (9AE9 and the like) included
    p >= 0x4000 && (p & 0x03FE == 0x02E8 || p & 0x03FE == 0x02EA) && p & !1 != 0x42EA
}

/// PC5X86_TRACE_IO=seconds: print port I/O from that emulated time on.
fn trace_io_from() -> Option<u64> {
    static T: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var("PC5X86_TRACE_IO").ok().and_then(|s| s.parse::<f64>().ok()).map(|s| (s * 1e9) as u64))
}

fn trace_io_port(port: u16) -> bool {
    !matches!(port, 0x3DA | 0x3BA | 0x1F0 | 0x170 | 0x80 | 0xE7)
}

pub fn io_read(b: &mut Bus, port: u16, sz: u8) -> u32 {
    let v = io_read_inner(b, port, sz);
    if trace_io_from().is_some_and(|t| b.dev.now >= t) && trace_io_port(port) {
        eprintln!("io {:.3} in  {port:04X} -> {v:0w$X}", b.dev.now as f64 / 1e9, w = sz as usize * 2);
    }
    v
}

fn io_read_inner(b: &mut Bus, port: u16, sz: u8) -> u32 {
    let now = cycles_to_ns(b.cycles);
    b.dev.now = now;
    if is_ide_data(port) && sz > 1 {
        let ch = &mut b.dev.ide[(port == 0x170) as usize];
        ch.now = now;
        let lo = ch.data_read() as u32;
        return if sz == 4 { lo | (ch.data_read() as u32) << 16 } else { lo };
    }
    if is_ne_data(port) && sz > 1 {
        let v = b.dev.ne.data_read(sz);
        b.dev.ne_irq();
        return v;
    }
    if port == 0xE6 {
        let mut v = 0u32;
        for i in 0..sz {
            v |= (b.dev.vga_replay.pop_front().unwrap_or(0) as u32) << (i * 8);
        }
        return v;
    }
    if is_s3_engine(port) {
        return b.dev.vga.engine_read(port, sz);
    }
    if (0xCF8..=0xCFF).contains(&port) && (port >= 0xCFC || sz == 4) {
        return b.dev.pci.read(port, sz);
    }
    let mut v = 0u32;
    for i in 0..sz as u16 {
        v |= (io_read8(b, port.wrapping_add(i)) as u32) << (i * 8);
    }
    v
}

pub fn io_write(b: &mut Bus, port: u16, sz: u8, v: u32) {
    let now = cycles_to_ns(b.cycles);
    b.dev.now = now;
    if trace_io_from().is_some_and(|t| now >= t) && trace_io_port(port) {
        eprintln!("io {:.3} out {port:04X} <- {v:0w$X}", now as f64 / 1e9, w = sz as usize * 2);
    }
    if is_ide_data(port) && sz > 1 {
        let ch = &mut b.dev.ide[(port == 0x170) as usize];
        ch.now = now;
        ch.data_write(v as u16);
        if sz == 4 {
            ch.data_write((v >> 16) as u16);
        }
        return;
    }
    if is_ne_data(port) && sz > 1 {
        b.dev.ne.data_write(v as u16, 2);
        if sz == 4 {
            b.dev.ne.data_write((v >> 16) as u16, 2);
        }
        b.dev.ne_irq();
        return;
    }
    if is_s3_engine(port) {
        b.dev.vga.engine_write(port, sz, v);
        return;
    }
    if (0xCF8..=0xCFF).contains(&port) && (port >= 0xCFC || sz == 4) {
        if let Some(bar) = b.dev.pci.write(port, sz, v) {
            b.dev.vga.set_lfb_base(bar);
        }
        return;
    }
    for i in 0..sz as u16 {
        io_write8(b, port.wrapping_add(i), (v >> (i * 8)) as u8);
    }
}

fn sync(b: &mut Bus) {
    let now = b.dev.now;
    let Bus { ram, dev, .. } = b;
    dev.tick(ram, now);
}

pub fn io_read8(b: &mut Bus, port: u16) -> u8 {
    match port {
        0x00..=0x0F | 0x80..=0x8F | 0xC0..=0xDF => {
            if port == 0x80 {
                return b.dev.post_code;
            }
            b.dev.dma.io_read(port)
        }
        0x20 | 0x21 | 0xA0 | 0xA1 => b.dev.pic.io_read(port),
        0x40..=0x43 => {
            sync(b);
            b.dev.pit.io_read(port)
        }
        0x60 => {
            sync(b);
            let v = b.dev.kbc.read_data();
            b.dev.int_dirty = true;
            v
        }
        0x61 => {
            sync(b);
            // bit 4 toggles with DRAM refresh (every 15 us), bit 5 = PIT ch 2 out
            let refresh = ((b.dev.now / 15_000) & 1) as u8;
            (b.dev.port61 & 0x0F) | refresh << 4 | (b.dev.pit.ch[2].out as u8) << 5
        }
        0x64 => {
            sync(b);
            b.dev.kbc.read_status()
        }
        0x70 => 0xFF,
        0x71 => {
            sync(b);
            b.dev.cmos.read_data()
        }
        0x92 => b.dev.port92,
        0xF0..=0xFF => 0xFF,
        0x1F0..=0x1F7 => {
            sync(b);
            b.dev.ide[0].read(port - 0x1F0)
        }
        0x3F6 => {
            sync(b);
            b.dev.ide[0].alt_status()
        }
        0x170..=0x177 => {
            sync(b);
            b.dev.ide[1].read(port - 0x170)
        }
        0x376 => {
            sync(b);
            b.dev.ide[1].alt_status()
        }
        0x3F0..=0x3F5 | 0x3F7 => {
            sync(b);
            b.fdc_read(port)
        }
        0x201 => 0xFF,
        0x220..=0x22F | 0x388..=0x38B | 0x330 | 0x331 => {
            sync(b);
            if std::env::var_os("PC5X86_TRACE_OPL").is_some() {
                eprintln!("opl: t={}", b.dev.now);
            }
            b.dev.sb.io_read(port).unwrap_or(0xFF)
        }
        0x3F8..=0x3FF => b.dev.uart[0].read(port),
        0x2F8..=0x2FF => b.dev.uart[1].read(port),
        0x378 => 0xFF,
        0x379 => 0xDF, // busy=0 (inverted: not busy)... selected, no paper error: printer offline
        0x37A => 0xE0,
        0x3B0..=0x3DF => {
            if port == 0x3DA || port == 0x3BA {
                sync(b);
            }
            b.dev.vga.io_read(port)
        }
        0x300..=0x31F => {
            let v = b.dev.ne.read(port);
            b.dev.ne_irq();
            v
        }
        0xCF9 => 0,
        _ => 0xFF,
    }
}

pub fn io_write8(b: &mut Bus, port: u16, v: u8) {
    match port {
        0x80 => {
            b.dev.post_code = v;
            b.dev.dma.io_write(port, v)
        }
        0x00..=0x0F | 0x81..=0x8F | 0xC0..=0xDF => b.dev.dma.io_write(port, v),
        0x20 | 0x21 | 0xA0 | 0xA1 => {
            b.dev.pic.io_write(port, v);
            b.dev.int_dirty = true;
        }
        0x40..=0x43 => {
            sync(b);
            b.dev.pit.io_write(port, v)
        }
        0x60 => {
            sync(b);
            b.dev.kbc.write_data(v);
            update_a20(b);
        }
        0x61 => {
            sync(b);
            b.dev.port61 = v;
            b.dev.pit.set_gate2(v & 1 != 0);
        }
        0x64 => {
            sync(b);
            b.dev.kbc.write_cmd(v);
            update_a20(b);
        }
        0x70 => {
            sync(b);
            b.dev.cmos.write_index(v)
        }
        0x71 => {
            sync(b);
            b.dev.cmos.write_data(v)
        }
        0x92 => {
            let old = b.dev.port92;
            b.dev.port92 = v & 0x03;
            if v & 1 != 0 && old & 1 == 0 {
                b.dev.reset_request = true;
            }
            update_a20(b);
        }
        0xF0 => {
            // clear the FPU busy latch
            b.dev.fpu_busy = false;
            b.dev.pic.lower(13);
        }
        0xF1..=0xFF => {}
        0x1F0..=0x1F7 => {
            sync(b);
            b.dev.ide[0].write(port - 0x1F0, v)
        }
        0x3F6 => {
            sync(b);
            b.dev.ide[0].write_devctl(v)
        }
        0x170..=0x177 => {
            sync(b);
            b.dev.ide[1].write(port - 0x170, v)
        }
        0x376 => {
            sync(b);
            b.dev.ide[1].write_devctl(v)
        }
        0x3F0..=0x3F5 | 0x3F7 => {
            sync(b);
            b.fdc_write(port, v)
        }
        0x220..=0x22F | 0x388..=0x38B | 0x330 | 0x331 => {
            sync(b);
            if let Some(n) = std::env::var_os("PC5X86_TRACE_OPL") {
                eprintln!("opl: t={}", b.dev.now);
                if port == 0x389 && (v == 0x21 || std::env::var_os("PC5X86_TRACE_OPL_EARLY").is_some() && v == 0xFF) {
                    b.dev.trace_req = n.to_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                }
            }
            b.dev.sb.io_write(port, v);
        }
        0x3F8..=0x3FF => b.dev.uart[0].write(port, v),
        0x2F8..=0x2FF => b.dev.uart[1].write(port, v),
        0x3B0..=0x3DF => b.dev.vga.io_write(port, v),
        0x300..=0x31F => {
            b.dev.ne.write(port, v);
            b.dev.ne_irq();
        }
        0xCF9 => {
            if v & 4 != 0 {
                b.dev.reset_request = true;
            }
        }
        _ => {}
    }
}

fn update_a20(b: &mut Bus) {
    b.a20 = b.dev.a20();
    if b.dev.kbc.reset_request {
        b.dev.kbc.reset_request = false;
        b.dev.reset_request = true;
    }
}

// ------------------------------------------------------------ machine

pub struct Machine {
    pub cpu: Cpu,
    pub bus: Bus,
    pub bios: Bios,
    pub turbo: bool,
    /// extra cycles per instruction (average) for a host that cannot keep up
    stretch: f32,
    stretch_acc: f32,
    pub powered: bool,
    pub trace: bool,
    next_tick: u64,
    trace_irq: u32,
    trace_steps: u32,
    watch_last: u32,
    /// debug: PC5X86_WATCH_LIN=hex logs PTE changes for that page while tracing
    watch_lin: Option<u32>,
}

impl Machine {
    pub fn new() -> Machine {
        let mut bus = Bus::new(crate::bus::RAM_SIZE);
        let bios = Bios::new();
        bios.install_roms(&mut bus);
        Machine { cpu: Cpu::new(), bus, bios, turbo: true, stretch: 0.0, stretch_acc: 0.0, powered: false, trace: false, next_tick: 0, trace_irq: std::env::var("PC5X86_TRACE_IRQ").ok().and_then(|v| v.parse().ok()).unwrap_or(0), trace_steps: 0, watch_last: 0, watch_lin: std::env::var("PC5X86_WATCH_LIN").ok().and_then(|v| u32::from_str_radix(&v, 16).ok()) }
    }

    /// Change the installed memory (MB, clamped to the supported range).
    /// Takes effect at the next power on.
    pub fn set_memory_mb(&mut self, mb: u32) {
        let mb = mb.clamp(crate::bus::RAM_MB_MIN, crate::bus::RAM_MB_MAX);
        self.bus.ram = vec![0; mb as usize * 1024 * 1024];
        self.bus.dev.cmos.ext_kb = self.bus.ext_kb() as u16;
        self.bus.dev.cmos.config_bytes();
    }

    pub fn now(&self) -> u64 {
        cycles_to_ns(self.cpu.cycles)
    }

    pub fn attach_hdd(&mut self, disk: Disk) {
        self.bus.dev.ide[0].drives[0] = Some(Drive::new_ata(disk, "PC-5x86 HARD DISK 512MB"));
    }

    pub fn attach_host(&mut self, disk: Disk, fs: HostFs) {
        self.bus.dev.ide[0].drives[1] = Some(Drive::new_ata(disk, "PC-5x86 HOST FOLDER DRIVE"));
        self.bus.dev.hostfs = Some(fs);
    }

    pub fn attach_cdrom(&mut self) {
        self.bus.dev.ide[1].drives[0] = Some(Drive::new_atapi());
    }

    /// Cold start: power on.
    pub fn power_on(&mut self) {
        self.powered = true;
        let ram_len = self.bus.ram.len();
        self.bus.ram.clear();
        self.bus.ram.resize(ram_len, 0);
        self.bus.dev.vga.vram.fill(0);
        self.bus.dev.cmos.resync();
        self.bus.dev.cmos.ram[0x0F] = 0;
        self.reset(true);
    }

    pub fn power_off(&mut self) {
        self.powered = false;
        self.sync_host();
        for c in self.bus.dev.ide.iter_mut() {
            for d in c.drives.iter_mut().flatten() {
                if let Some(a) = d.ata() {
                    a.disk.flush();
                }
            }
        }
    }

    /// CPU reset (reset button, 8042 pulse, triple fault). `cold` also
    /// clears the warm-boot flag.
    pub fn reset(&mut self, cold: bool) {
        let cycles = self.cpu.cycles;
        self.cpu = Cpu::new();
        self.cpu.reset();
        self.cpu.cycles = cycles;
        self.cpu.slow = if self.turbo { 0 } else { 4 };
        // A20 is enabled at reset (the BIOS switches it off during POST),
        // so the CPU can fetch the reset vector at FFFFFFF0
        self.bus.dev.port92 = 0;
        self.bus.dev.kbc.a20 = true;
        self.bus.a20 = true;
        self.bus.dev.reset_request = false;
        if cold {
            self.bus.ram[0x472] = 0;
            self.bus.ram[0x473] = 0;
            self.bus.dev.cmos.ram[0x0F] = 0;
        }
        self.bios.on_reset(cold);
    }

    pub fn set_turbo(&mut self, on: bool) {
        self.turbo = on;
        self.cpu.slow = if on { 0 } else { 4 };
    }

    /// Slow the CPU down by `extra` cycles per instruction on average.
    pub fn set_stretch(&mut self, extra: f32) {
        self.stretch = extra;
    }

    /// Run until emulated time reaches `until` (ns).
    pub fn run_until(&mut self, until: u64) {
        if !self.powered {
            self.cpu.cycles = ns_to_cycles(until).max(self.cpu.cycles);
            return;
        }
        let mut spins = 0u64;
        loop {
            let now = cycles_to_ns(self.cpu.cycles);
            if now >= until {
                break;
            }
            spins += 1;
            if self.trace && spins % 10_000_000 == 0 {
                eprintln!("run: now={now} halted={} cs:eip={:04X}:{:08X} int_line={} dirty={} reset={} wake={:?} ticks={:02X?}", self.cpu.halted, self.cpu.seg[crate::cpu::CS].sel, self.cpu.eip, self.bios.int_line, self.bus.dev.int_dirty, self.bus.dev.reset_request, self.bios.wake_at, &self.bus.ram[0x46C..0x46F]);
            }
            if now >= self.next_tick {
                let Bus { ram, dev, .. } = &mut self.bus;
                dev.tick(ram, now);
                self.next_tick = now + TICK_NS;
                // whole cycles only: spread the fraction over the ticks
                self.stretch_acc += self.stretch;
                let whole = self.stretch_acc as u32;
                self.stretch_acc -= whole as f32;
                self.cpu.slow = if self.turbo { 0 } else { 4 } + whole;
                self.bios.periodic(&mut self.cpu, &mut self.bus, now);
            }
            if self.bus.dev.reset_request {
                self.bus.dev.reset_request = false;
                self.reset(false);
                continue;
            }
            // interrupts
            if self.bus.dev.int_dirty {
                self.bus.dev.int_dirty = false;
                self.bios.int_line = self.bus.dev.pic.has_pending();
            }
            if self.bios.int_line && self.cpu.irq_allowed() {
                if let Some(v) = self.bus.dev.pic.ack() {
                    if self.trace_irq > 0 {
                        self.trace_irq -= 1;
                        if self.cpu.eflags & 0x20000 != 0 {
                            self.trace_steps = 400;
                        }
                        eprintln!("irq: vec {:02X} at {:04X}:{:08X} vm={} pe={} idt base {:08X}", v, self.cpu.seg[crate::cpu::CS].sel, self.cpu.eip, self.cpu.eflags >> 17 & 1, self.cpu.cr0 & 1, self.cpu.idtr_base);
                    }
                    self.bios.int_line = self.bus.dev.pic.has_pending();
                    if self.cpu.hw_interrupt(&mut self.bus, v) == Step::Shutdown {
                        self.triple_fault();
                    }
                } else {
                    self.bios.int_line = false;
                }
            }
            if self.cpu.halted {
                // skip to the next device tick (or BIOS wake-up)
                let mut t = self.next_tick.min(until);
                if let Some(w) = self.bios.wake_at
                    && w <= t
                {
                    t = w;
                }
                let c = ns_to_cycles(t).max(self.cpu.cycles + 1);
                self.cpu.cycles = c;
                if let Some(w) = self.bios.wake_at
                    && cycles_to_ns(self.cpu.cycles) >= w
                {
                    self.bios.wake_at = None;
                    self.cpu.halted = false;
                }
                continue;
            }
            // execute until the next device tick
            let limit = ns_to_cycles(self.next_tick.min(until));
            if self.bus.dev.trace_req > 0 {
                self.trace_steps = self.bus.dev.trace_req;
                self.bus.dev.trace_req = 0;
            }
            if self.bios.trace_after_mode > 0 {
                self.trace_steps = self.bios.trace_after_mode;
                self.bios.trace_after_mode = 0;
            }
            let mut n = 0;
            while self.cpu.cycles < limit && n < 256 {
                n += 1;
                let r = if self.trace_steps > 0 {
                    self.trace_steps -= 1;
                    let c = &self.cpu;
                    let lin = c.seg[crate::cpu::CS].base.wrapping_add(c.eip);
                    let mut code = [0u8; 8];
                    for (k, b) in code.iter_mut().enumerate() {
                        if let Some(p) = c.peek_translate(&mut self.bus, lin.wrapping_add(k as u32)) {
                            *b = self.bus.read_phys8(p);
                        }
                    }
                    let ph = c.peek_translate(&mut self.bus, lin).unwrap_or(u32::MAX);
                    eprintln!("  step {:04X}:{:08X} lin={:08X} ph={:08X} vm={} EAX={:08X} EBX={:08X} ECX={:08X} EDX={:08X} ESI={:08X} EDI={:08X} SP={:08X} code {:02X?}", c.seg[crate::cpu::CS].sel, c.eip, lin, ph, c.eflags >> 17 & 1, c.r[0], c.r[3], c.r[1], c.r[2], c.r[6], c.r[7], c.r[4], code);
                    let r = self.cpu.step(&mut self.bus);
                    if let Some(w) = self.watch_lin {
                        let now = self.cpu.peek_pte(&mut self.bus, w);
                        if now != self.watch_last {
                            eprintln!("  watch {:08X}: pte {:08X} -> {:08X}", w, self.watch_last, now);
                            self.watch_last = now;
                        }
                    }
                    r
                } else {
                    self.cpu.run_slice(&mut self.bus, limit)
                };
                match r {
                    Step::Ok => {}
                    Step::Halted => break,
                    Step::Trap(s) => {
                        crate::bios::service(self, s);
                        if self.cpu.halted || self.bus.dev.reset_request {
                            break;
                        }
                    }
                    Step::Shutdown => {
                        self.triple_fault();
                        break;
                    }
                }
                if self.bus.dev.int_dirty || self.bus.dev.reset_request {
                    break;
                }
            }
        }
    }

    fn triple_fault(&mut self) {
        if self.trace {
            eprintln!("triple fault at {:04X}:{:08X}", self.cpu.seg[crate::cpu::CS].sel, self.cpu.eip);
        }
        self.reset(false);
    }

    /// Write changes on the host folder drive back to the host.
    pub fn sync_host(&mut self) {
        let dev = &mut self.bus.dev;
        if let (Some(fs), Some(d)) = (dev.hostfs.as_mut(), dev.ide[0].drives[1].as_mut())
            && let Some(a) = d.ata()
        {
            fs.sync(&mut a.disk);
        }
    }

    /// Called by the frontend about once per frame.
    pub fn periodic_host(&mut self) {
        let now = self.now();
        let d = self.bus.dev.host_dirty_at;
        if d != 0 && now > d + 1_000_000_000 {
            self.bus.dev.host_dirty_at = 0;
            self.sync_host();
        }
    }
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------ media and input

/// Geometry of the 512 MB hard disk.
pub const HDD_GEOMETRY: (u32, u32, u32) = (1040, 16, 63);

impl Machine {
    /// Open (or create empty) the hard disk image for C:.
    pub fn open_hdd(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        let (c, h, s) = HDD_GEOMETRY;
        let size = c as u64 * h as u64 * s as u64 * 512;
        if !path.exists() {
            Disk::create_blank(path, size)?;
        }
        let disk = Disk::open(path, crate::disk::DiskKind::Hard, Some(HDD_GEOMETRY))?;
        self.attach_hdd(disk);
        Ok(())
    }

    /// Build the host folder drive D: from a folder.
    pub fn open_host_dir(&mut self, dir: &std::path::Path, write_back: bool) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let (disk, fs) = HostFs::build(dir, write_back)?;
        self.attach_host(disk, fs);
        Ok(())
    }

    pub fn insert_floppy(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        let d = Disk::open(path, crate::disk::DiskKind::Floppy, None)?;
        self.bus.dev.floppy[0] = Some(d);
        self.bus.dev.fdc.changed[0] = true;
        Ok(())
    }

    pub fn eject_floppy(&mut self) {
        if let Some(d) = self.bus.dev.floppy[0].as_mut() {
            d.flush();
        }
        self.bus.dev.floppy[0] = None;
        self.bus.dev.fdc.changed[0] = true;
    }

    pub fn insert_cd(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        let img = crate::dev::cdimage::CdImage::open(path)?;
        if self.bus.dev.ide[1].drives[0].is_none() {
            self.attach_cdrom();
        }
        if let Some(d) = self.bus.dev.ide[1].drives[0].as_mut() {
            if let Some(a) = d.atapi() {
                a.insert(img);
            }
        }
        Ok(())
    }

    pub fn eject_cd(&mut self) {
        if let Some(d) = self.bus.dev.ide[1].drives[0].as_mut() {
            if let Some(a) = d.atapi() {
                a.eject();
            }
        }
    }

    /// Feed a set 1 scan code byte sequence (make and break codes).
    pub fn key_codes(&mut self, codes: &[u8]) {
        let mut i = 0;
        while i < codes.len() {
            let (seq, n) = if codes[i] == 0xE0 && i + 1 < codes.len() { (vec![0xE0, codes[i + 1]], 2) } else { (vec![codes[i]], 1) };
            let last = *seq.last().unwrap();
            let mut make = seq.clone();
            *make.last_mut().unwrap() = last & 0x7F;
            if last & 0x80 != 0 {
                self.bus.dev.kbc.key_up(&make);
            } else {
                self.bus.dev.kbc.key_down(&make);
            }
            i += n;
        }
        self.bus.dev.int_dirty = true;
    }

    /// Relative host mouse motion (captured mouse; y grows downwards) and buttons.
    pub fn mouse_relative(&mut self, dx: f64, dy: f64, buttons: u8) {
        if self.bus.dev.kbc.mouse.enabled {
            // PS/2 counts have y growing upwards
            self.bus.dev.kbc.mouse_motion(dx.round() as i32, -dy.round() as i32, buttons);
        } else {
            self.bios.mouse.motion(dx, dy);
            self.bios.mouse.set_buttons(buttons);
            crate::bios::mouse_cursor_update(self);
        }
    }

    /// Absolute host pointer position as a fraction of the screen (hover
    /// mode with the built-in driver).
    pub fn mouse_absolute(&mut self, fx: f64, fy: f64, dfx: f64, dfy: f64, buttons: u8) {
        self.bios.mouse.move_to_fraction(fx, fy, dfx, dfy);
        self.bios.mouse.set_buttons(buttons);
        crate::bios::mouse_cursor_update(self);
    }

    /// The software owns the PS/2 mouse (Windows, a DOS mouse driver).
    pub fn ps2_mouse_in_use(&self) -> bool {
        self.bus.dev.kbc.mouse.enabled
    }

    /// The text on a text-mode screen (for tests).
    pub fn screen_text(&mut self) -> String {
        let v = &self.bus.dev.vga;
        let cols = (v.crtc[1] as usize + 1).clamp(1, 200);
        let rows = (self.bus.ram[0x484] as usize + 1).clamp(1, 100);
        let start = ((v.crtc[0x0C] as usize) << 8) | v.crtc[0x0D] as usize;
        let mut s = String::new();
        for r in 0..rows {
            let mut line = String::new();
            for c in 0..cols {
                let a = ((start + r * cols + c) * 2) << 2;
                let ch = v.vram[a & (crate::dev::vga::VRAM_SIZE - 1)];
                line.push(match ch {
                    32..=126 => ch as char,
                    0 => ' ',
                    0xB3 | 0xBA => '|',
                    0xC4 | 0xCD => '-',
                    0xC9 | 0xBB | 0xC8 | 0xBC | 0xCC | 0xB9 | 0xD1 | 0xCF | 0xC7 | 0xB6 | 0xC5 => '+',
                    _ => '.',
                });
            }
            s.push_str(line.trim_end());
            s.push('\n');
        }
        s
    }
}
