//! PC-5x86 system BIOS and video BIOS (high level emulation).
//!
//! The ROMs contain small x86 stubs; the services themselves are written in
//! Rust and work on the emulated hardware the way a real BIOS would (BIOS
//! data area, keyboard buffer, CMOS, VGA registers, disk images).
//!
//! Trap: a stub executes `OUT 0E7h,AL` followed by `JMP $+3` and a service
//! byte. The CPU recognises the sequence only when it is fetched from ROM.
//! We chose the I/O port trap over an invalid opcode because it behaves the
//! same in real mode, in virtual-8086 mode and in protected mode: a V86
//! monitor (EMM386, Windows) lets the port through its I/O permission bitmap
//! instead of seeing an exception it would have to understand, so a BIOS
//! service never runs "behind the monitor's back" and is never missed or run
//! twice. Waiting services (keyboard input, INT 15h/86h, POST delays) do not
//! execute HLT either: the CPU is put into the halted state by the emulator
//! and re-runs the trap after the next interrupt.

mod disk;
mod kbd;
pub mod mouse;
mod post;
mod video;

use crate::bus::Bus;
use crate::cpu::{CF, CS, Cpu, DS, EAX, EBP, EBX, ECX, EDI, EDX, ES, ESI, ESP, IF, SS, ZF};
use crate::machine::{Machine, cycles_to_ns};

pub use video::FONT16;

pub const ROM_SEG: u16 = 0xF000;
pub const VROM_SEG: u16 = 0xC000;
/// generic service stubs: F000:C000 + n*16
const STUB_BASE: u16 = 0xC000;
const OFF_IRET: u16 = 0xFF53;
const OFF_POST: u16 = 0xE05B;
const OFF_INT08: u16 = 0xFEA5;
const OFF_INT09: u16 = 0xE987;
const OFF_INT74: u16 = 0xD100;
const OFF_INT74_RET_PARAMS: u16 = 0xD116;
const OFF_INT74_RET: u16 = 0xD119;
const OFF_INT75: u16 = 0xD140;
const OFF_EOI_M: u16 = 0xD160;
const OFF_EOI_S: u16 = 0xD170;
const OFF_INT71: u16 = 0xD180;
const OFF_APM16: u16 = 0xD200;
const OFF_APM32: u16 = 0xD210;
const OFF_PCI32: u16 = 0xD220;
const OFF_BIOS32: u16 = 0xD230;
const OFF_BIOS32_DIR: u16 = 0xD240;
const OFF_CFG: u16 = 0xE6F5;
const OFF_FDPT: u16 = 0xEFC7;
const OFF_HDPT0: u16 = 0xE401;
const OFF_HDPT1: u16 = 0xE411;
const OFF_FONT8_LO: u16 = 0xFA6E;
const OFF_FONT8_HI: u16 = 0x9000;
const OFF_ELTORITO_SPEC: u16 = 0xD300;
/// INT 15h C200h tail: unmask IRQ 12 with real port writes (see mouse.rs)
pub const OFF_PS2_UNMASK: u16 = 0xD400;
/// INT 13h: touches the IDE ports before the service trap, so that the
/// Windows 95 IDE driver sees the BIOS use the controller ("ESDI trap")
const OFF_INT13: u16 = 0xD500;
/// INT 13h return path after a hard disk read in V86 mode: writes the
/// sector address and a READ command (EBDA:3F0, 6 bytes) to 1F2-1F7 for
/// the Windows 95 IDE driver's check, then RETF 2
pub const OFF_INT13_SHOW: u16 = 0xD520;
pub const EBDA_INT13_SHOW: u32 = 0x3F0;

pub const SVC_POST: u8 = 0xF0;
pub const SVC_APM: u8 = 0xF3;
pub const SVC_PCI32: u8 = 0xF4;
pub const SVC_BIOS32: u8 = 0xF5;
pub const SVC_EOI: u8 = 0xF6;
pub const SVC_VESA_WIN: u8 = 0xF7;

pub const EBDA_SEG: u16 = 0x9FC0;

pub struct Bios {
    pub int_line: bool,
    /// emulated time at which a waiting service resumes
    pub wake_at: Option<u64>,
    /// a delayed service has completed and only waits for its time
    delayed: Option<(u8, u64)>,
    pub post: post::Post,
    pub kbd: kbd::KbdState,
    pub mouse: mouse::MouseDrv,
    pub vid: video::VideoState,
    pub disk: disk::DiskState,
    pub booted: bool,
    /// CMOS options before Setup changed them (restored on "exit without saving")
    setup_backup: Option<Vec<u8>>,
    pub power_off_request: bool,
    pub apm_idle: bool,
    pub event_wait: Option<(u32, u64)>,
    beep_off_at: Option<u64>,
    pub trace_rom: bool,
    pub trace13: bool,
    pub trace10: bool,
    /// debugging: instructions to trace after the next mode set
    pub trace_after_mode: u32,
    pub trace33: bool,
    pub quick_boot: bool,
    pub boot_override: Option<u8>,
    /// text the frontend should show while the machine is off/booting
    pub messages: Vec<String>,
}

impl Default for Bios {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------ CPU helpers

pub fn ax(c: &Cpu) -> u16 {
    c.r[EAX] as u16
}
pub fn ah(c: &Cpu) -> u8 {
    (c.r[EAX] >> 8) as u8
}
pub fn al(c: &Cpu) -> u8 {
    c.r[EAX] as u8
}
pub fn bx(c: &Cpu) -> u16 {
    c.r[EBX] as u16
}
pub fn bh(c: &Cpu) -> u8 {
    (c.r[EBX] >> 8) as u8
}
pub fn bl(c: &Cpu) -> u8 {
    c.r[EBX] as u8
}
pub fn cx(c: &Cpu) -> u16 {
    c.r[ECX] as u16
}
pub fn ch(c: &Cpu) -> u8 {
    (c.r[ECX] >> 8) as u8
}
pub fn cl(c: &Cpu) -> u8 {
    c.r[ECX] as u8
}
pub fn dx(c: &Cpu) -> u16 {
    c.r[EDX] as u16
}
pub fn dh(c: &Cpu) -> u8 {
    (c.r[EDX] >> 8) as u8
}
pub fn dl(c: &Cpu) -> u8 {
    c.r[EDX] as u8
}
pub fn set16(c: &mut Cpu, r: usize, v: u16) {
    c.r[r] = (c.r[r] & 0xFFFF_0000) | v as u32;
}
pub fn set_hi(c: &mut Cpu, r: usize, v: u8) {
    c.r[r] = (c.r[r] & 0xFFFF_00FF) | (v as u32) << 8;
}
pub fn set_lo(c: &mut Cpu, r: usize, v: u8) {
    c.r[r] = (c.r[r] & 0xFFFF_FF00) | v as u32;
}
pub fn set_cf(c: &mut Cpu, v: bool) {
    c.set_flag(CF, v);
}

/// Linear address of seg:off for the current CPU mode.
pub fn seg_lin(c: &Cpu, s: usize, off: u32) -> u32 {
    c.seg[s].base.wrapping_add(off)
}

/// Read guest memory at a linear address (through the page tables).
pub fn rd8(c: &Cpu, b: &mut Bus, lin: u32) -> u8 {
    match c.peek_translate(b, lin) {
        Some(p) => b.read_phys8(p),
        None => 0xFF,
    }
}
pub fn wr8(c: &Cpu, b: &mut Bus, lin: u32, v: u8) {
    if let Some(p) = c.peek_translate_write(b, lin) {
        b.write_phys8(p, v);
    }
}
pub fn rd16(c: &Cpu, b: &mut Bus, lin: u32) -> u16 {
    rd8(c, b, lin) as u16 | (rd8(c, b, lin.wrapping_add(1)) as u16) << 8
}
pub fn wr16(c: &Cpu, b: &mut Bus, lin: u32, v: u16) {
    wr8(c, b, lin, v as u8);
    wr8(c, b, lin.wrapping_add(1), (v >> 8) as u8);
}
pub fn rd32(c: &Cpu, b: &mut Bus, lin: u32) -> u32 {
    rd16(c, b, lin) as u32 | (rd16(c, b, lin.wrapping_add(2)) as u32) << 16
}
pub fn wr32(c: &Cpu, b: &mut Bus, lin: u32, v: u32) {
    wr16(c, b, lin, v as u16);
    wr16(c, b, lin.wrapping_add(2), (v >> 16) as u16);
}
pub fn rd_block(c: &Cpu, b: &mut Bus, lin: u32, buf: &mut [u8]) {
    for (i, x) in buf.iter_mut().enumerate() {
        *x = rd8(c, b, lin.wrapping_add(i as u32));
    }
}
pub fn wr_block(c: &Cpu, b: &mut Bus, lin: u32, buf: &[u8]) {
    // fast path: whole pages
    let mut i = 0usize;
    while i < buf.len() {
        let l = lin.wrapping_add(i as u32);
        let n = (0x1000 - (l & 0xFFF) as usize).min(buf.len() - i);
        match c.peek_translate_write(b, l) {
            Some(p) if b.is_ram_page(p) && (p as usize + n) <= b.ram.len() => {
                b.ram[p as usize..p as usize + n].copy_from_slice(&buf[i..i + n]);
            }
            Some(p) => {
                for k in 0..n {
                    b.write_phys8(p + k as u32, buf[i + k]);
                }
            }
            None => {}
        }
        i += n;
    }
}

/// BIOS data area access (segment 40h, through the page tables).
pub fn bda8(c: &Cpu, b: &mut Bus, off: u32) -> u8 {
    rd8(c, b, 0x400 + off)
}
pub fn set_bda8(c: &Cpu, b: &mut Bus, off: u32, v: u8) {
    wr8(c, b, 0x400 + off, v)
}
pub fn bda16(c: &Cpu, b: &mut Bus, off: u32) -> u16 {
    rd16(c, b, 0x400 + off)
}
pub fn set_bda16(c: &Cpu, b: &mut Bus, off: u32, v: u16) {
    wr16(c, b, 0x400 + off, v)
}

pub fn get_vec(c: &Cpu, b: &mut Bus, v: u8) -> (u16, u16) {
    let o = rd16(c, b, v as u32 * 4);
    let s = rd16(c, b, v as u32 * 4 + 2);
    (s, o)
}
pub fn set_vec(c: &Cpu, b: &mut Bus, v: u8, seg: u16, off: u16) {
    wr16(c, b, v as u32 * 4, off);
    wr16(c, b, v as u32 * 4 + 2, seg);
}

pub fn stub_off(n: u8) -> u16 {
    STUB_BASE + n as u16 * 16
}

fn put(rom: &mut [u8], off: u16, bytes: &[u8]) {
    let o = off as usize;
    rom[o..o + bytes.len()].copy_from_slice(bytes);
}

/// Generic service stub: STI; OUT E7,AL; JMP $+3; db n; RETF 2
fn gen_stub(n: u8, sti: bool) -> [u8; 9] {
    [if sti { 0xFB } else { 0x90 }, 0xE6, 0xE7, 0xEB, 0x01, n, 0xCA, 0x02, 0x00]
}

impl Bios {
    pub fn new() -> Bios {
        Bios {
            int_line: false,
            wake_at: None,
            delayed: None,
            post: post::Post::default(),
            kbd: kbd::KbdState::default(),
            mouse: mouse::MouseDrv::new(),
            vid: video::VideoState::default(),
            disk: disk::DiskState::default(),
            booted: false,
            setup_backup: None,
            power_off_request: false,
            apm_idle: false,
            event_wait: None,
            beep_off_at: None,
            trace_rom: std::env::var_os("PC5X86_TRACE_ROM").is_some(),
            trace13: std::env::var_os("PC5X86_TRACE_INT13").is_some(),
            trace10: std::env::var_os("PC5X86_TRACE_INT10").is_some(),
            trace_after_mode: 0,
            trace33: std::env::var_os("PC5X86_TRACE_INT33").is_some(),
            quick_boot: false,
            boot_override: None,
            messages: Vec::new(),
        }
    }

    /// Build the system ROM (F000/E000) and the video ROM (C000).
    pub fn install_roms(&self, bus: &mut Bus) {
        let mut rom = vec![0xFFu8; 0x20000];
        // the F000 segment is the upper 64 KB
        let f = &mut rom[0x10000..];
        // generic stubs for every service number
        for n in 0..=255u8 {
            put(f, stub_off(n), &gen_stub(n, true));
        }
        // push ax; push dx; mov dx,1F6h; in al,dx; out dx,al; inc dx;
        // in al,dx; pop dx; pop ax; then the usual stub
        let mut i13 = vec![0x50, 0x52, 0xBA, 0xF6, 0x01, 0xEC, 0xEE, 0x42, 0xEC, 0x5A, 0x58];
        i13.extend_from_slice(&gen_stub(0x13, true));
        put(f, OFF_INT13, &i13);
        let rel = OFF_INT13.wrapping_sub(stub_off(0x13) + 3);
        put(f, stub_off(0x13), &[0xE9, rel as u8, (rel >> 8) as u8]);
        put(
            f,
            OFF_INT13_SHOW,
            &[
                0x9C, 0x1E, 0x50, 0x52, 0x56, 0x51, 0xB8, 0x40, 0x00, 0x8E, 0xD8, 0x8E, 0x1E, 0x0E, 0x00, 0xBE, 0xF0, 0x03, 0xFC, 0xBA, 0xF2, 0x01, 0xB9,
                0x06, 0x00, 0xAC, 0xEE, 0x42, 0xE2, 0xFB, 0x59, 0x5E, 0x5A, 0x58, 0x1F, 0x9D, 0xCA, 0x02, 0x00,
            ],
        );
        // reset vector and identification
        put(f, 0xFFF0, &[0xEA, 0x5B, 0xE0, 0x00, 0xF0]);
        put(f, 0xFFF5, b"12/15/95");
        f[0xFFFE] = 0xFC;
        f[0xFFFF] = 0x00;
        put(f, OFF_IRET, &[0xCF]);
        // pushf; push ax; in al,A1; and al,EF; out A1,al; in al,21; and al,FB; out 21,al; pop ax; popf; retf 2
        put(f, OFF_PS2_UNMASK, &[0x9C, 0x50, 0xE4, 0xA1, 0x24, 0xEF, 0xE6, 0xA1, 0xE4, 0x21, 0x24, 0xFB, 0xE6, 0x21, 0x58, 0x9D, 0xCA, 0x02, 0x00]);
        // POST loop
        put(
            f,
            OFF_POST,
            &[
                0xFA, // cli
                0xE6, 0xE7, 0xEB, 0x01, SVC_POST, // svc POST (CF=1: call again)
                0x73, 0x03, // jnc boot
                0xFB, // sti (the emulator halts the CPU while waiting)
                0xEB, 0xF5, // jmp E05C
                0xFB, // boot: sti
                0xCD, 0x19, // int 19h
                0xF4, 0xEB, 0xFD, // hlt; jmp $-1
            ],
        );
        // INT 08: tick, INT 1Ch, EOI
        put(f, OFF_INT08, &[0xE6, 0xE7, 0xEB, 0x01, 0x08, 0xCD, 0x1C, 0x50, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF]);
        // INT 09: keyboard with the INT 15h/4Fh intercept
        put(
            f,
            OFF_INT09,
            &[
                0x50, // push ax
                0xE4, 0x60, // in al,60h
                0xB4, 0x4F, // mov ah,4Fh
                0xF9, // stc
                0xCD, 0x15, // int 15h
                0x73, 0x13, // jnc done
                0xE6, 0xE7, 0xEB, 0x01, 0x09, // svc 09 (AH = action)
                0x80, 0xFC, 0x01, 0x75, 0x02, 0xCD, 0x1B, // cmp ah,1; jne; int 1Bh
                0x80, 0xFC, 0x02, 0x75, 0x02, 0xCD, 0x05, // cmp ah,2; jne; int 05h
                // done:
                0xFA, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF,
            ],
        );
        // INT 74h: PS/2 mouse IRQ 12 and the built-in INT 33h event handler
        put(
            f,
            OFF_INT74,
            &[
                0x60, 0x1E, 0x06, // pusha; push ds; push es
                // read the byte with real port I/O (Windows virtualises 60h/64h)
                0xE4, 0x64, // in al,64h
                0x8A, 0xE0, // mov ah,al
                0x24, 0x21, // and al,21h
                0x3C, 0x21, // cmp al,21h
                0x75, 0x02, // jne no_data
                0xE4, 0x60, // in al,60h
                0xE6, 0xE7, 0xEB, 0x01, 0x74, // svc 74: AH=status, AL=data (may far-call a handler)
                0xEB, 0x03, // jmp exit
                0x83, 0xC4, 0x08, // D116: add sp,8 (return from the PS/2 callback)
                0xFA, 0xB0, 0x20, 0xE6, 0xA0, 0xE6, 0x20, // D119: cli; EOI slave+master
                0x07, 0x1F, 0x61, 0xCF, // pop es; pop ds; popa; iret
            ],
        );
        // INT 75h: FPU error -> NMI handler
        put(f, OFF_INT75, &[0x50, 0x30, 0xC0, 0xE6, 0xF0, 0xB0, 0x20, 0xE6, 0xA0, 0xE6, 0x20, 0x58, 0xCD, 0x02, 0xCF]);
        // default IRQ handlers: EOI only
        put(f, OFF_EOI_M, &[0x50, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF]);
        put(f, OFF_EOI_S, &[0x50, 0xB0, 0x20, 0xE6, 0xA0, 0xE6, 0x20, 0x58, 0xCF]);
        // INT 71h (IRQ 9) -> INT 0Ah
        put(f, OFF_INT71, &[0x50, 0xB0, 0x20, 0xE6, 0xA0, 0x58, 0xCD, 0x0A, 0xCF]);
        // protected mode entries (16- and 32-bit RETF use the segment's size)
        put(f, OFF_APM16, &[0xE6, 0xE7, 0xEB, 0x01, SVC_APM, 0xCB]);
        put(f, OFF_APM32, &[0xE6, 0xE7, 0xEB, 0x01, SVC_APM, 0xCB]);
        put(f, OFF_PCI32, &[0xE6, 0xE7, 0xEB, 0x01, SVC_PCI32, 0xCB]);
        put(f, OFF_BIOS32, &[0xE6, 0xE7, 0xEB, 0x01, SVC_BIOS32, 0xCB]);
        // BIOS32 service directory "_32_"
        let mut dir = [0u8; 16];
        dir[0..4].copy_from_slice(b"_32_");
        dir[4..8].copy_from_slice(&(0xF0000u32 + OFF_BIOS32 as u32).to_le_bytes());
        dir[8] = 0;
        dir[9] = 1;
        let sum: u8 = dir.iter().fold(0u8, |a, &b| a.wrapping_add(b));
        dir[10] = 0u8.wrapping_sub(sum);
        put(f, OFF_BIOS32_DIR, &dir);
        // configuration table (INT 15h C0h)
        put(f, OFF_CFG, &[0x08, 0x00, 0xFC, 0x01, 0x00, 0x74, 0x40, 0x00, 0x00, 0x00]);
        // diskette parameter table (1.44 MB)
        put(f, OFF_FDPT, &[0xAF, 0x02, 0x25, 0x02, 0x12, 0x1B, 0xFF, 0x6C, 0xF6, 0x0F, 0x08]);
        // fonts
        let f8 = video::FONT8;
        put(f, OFF_FONT8_LO, &f8[..1024]);
        put(f, OFF_FONT8_HI, &f8[1024..]);
        let _ = OFF_ELTORITO_SPEC;
        // copy the upper 64 KB also to the lower half (E000) for scanners
        let (lo, hi) = rom.split_at_mut(0x10000);
        lo.fill(0xFF);
        let _ = hi;
        bus.sysrom.copy_from_slice(&rom);
        // video ROM
        let mut v = vec![0u8; 0x8000];
        v[0] = 0x55;
        v[1] = 0xAA;
        v[2] = 0x40; // 32 KB
        v[3] = 0xCB; // init entry: retf (initialised by the system BIOS)
        put(&mut v, 0x1E, b"IBM");
        put(&mut v, 0x40, b"PC-5x86 SVGA BIOS v1.07 (C) 1995\0");
        video::install_rom(&mut v);
        // checksum
        let sum: u8 = v.iter().fold(0u8, |a, &b| a.wrapping_add(b));
        v[0x7FFF] = 0u8.wrapping_sub(sum);
        bus.vgarom.copy_from_slice(&v);
    }

    pub fn on_reset(&mut self, cold: bool) {
        self.wake_at = None;
        self.delayed = None;
        self.booted = false;
        self.post = post::Post::default();
        self.post.cold = cold;
        self.kbd = kbd::KbdState::default();
        self.mouse.reset_all();
        self.disk.on_reset();
        self.event_wait = None;
    }

    /// Housekeeping on every device tick.
    pub fn periodic(&mut self, cpu: &mut Cpu, bus: &mut Bus, now: u64) {
        if let Some(t) = self.beep_off_at
            && now >= t
        {
            bus.dev.port61 &= !3;
            self.beep_off_at = None;
        }
        if let Some((addr, t)) = self.event_wait
            && now >= t
        {
            let v = rd8(cpu, bus, addr);
            wr8(cpu, bus, addr, v | 0x80);
            self.event_wait = None;
        }
        // the built-in mouse driver signals events through IRQ 12
        if self.mouse.event_due(now) && self.booted_rom_int33(cpu, bus) {
            bus.dev.pic.raise(12);
            bus.dev.int_dirty = true;
        }
    }

    fn booted_rom_int33(&self, cpu: &Cpu, bus: &mut Bus) -> bool {
        let (s, _) = get_vec(cpu, bus, 0x33);
        s == ROM_SEG && self.mouse.enabled
    }

    /// Make the current service wait: the stub re-runs the trap after the
    /// next interrupt or at `until`.
    fn wait(&mut self, cpu: &mut Cpu, n: u8, until: Option<u64>) {
        let s = stub_off(n);
        let _ = s;
        // the trap was at offset +1 of the stub; go back to the STI before it
        cpu.eip = cpu.eip.wrapping_sub(6);
        if cpu.eflags & IF != 0 || until.is_some() {
            cpu.halted = true;
        }
        if let Some(t) = until {
            self.wake_at = Some(match self.wake_at {
                Some(w) if w > cycles_to_ns(cpu.cycles) => w.min(t),
                _ => t,
            });
        }
    }

    /// Complete a service after `ns` of emulated time (authentic speeds).
    /// Returns true when the caller should finish now.
    fn delay_done(&mut self, cpu: &mut Cpu, n: u8, now: u64) -> bool {
        match self.delayed {
            Some((s, t)) if s == n => {
                if now >= t {
                    self.delayed = None;
                    true
                } else {
                    self.wait(cpu, n, Some(t));
                    false
                }
            }
            _ => false,
        }
    }

    fn delay(&mut self, cpu: &mut Cpu, n: u8, now: u64, ns: u64) {
        if ns == 0 {
            return;
        }
        let t = now + ns;
        self.delayed = Some((n, t));
        self.wait(cpu, n, Some(t));
    }

    pub fn beep(&mut self, bus: &mut Bus, now: u64, ms: u64) {
        bus.dev.pit.io_write(0x43, 0xB6);
        bus.dev.pit.io_write(0x42, 0x33);
        bus.dev.pit.io_write(0x42, 0x05);
        bus.dev.port61 |= 3;
        bus.dev.pit.set_gate2(true);
        self.beep_off_at = Some(now + ms * 1_000_000);
    }
}

/// Entry from the CPU loop: service `n` was trapped.
pub fn service(m: &mut Machine, n: u8) {
    if n == SVC_POST {
        m.bus.dev.now = m.now();
        return post::service(m);
    }
    let now = m.now();
    let Machine { cpu, bus, bios, .. } = m;
    bus.dev.now = now;
    if bios.trace_rom {
        eprintln!("rom: svc {n:02X} AX={:04X} BX={:04X} CX={:04X} DX={:04X} at {:04X}:{:04X}", ax(cpu), bx(cpu), cx(cpu), dx(cpu), cpu.seg[CS].sel, cpu.eip);
    }
    match n {
        0x05 => {}
        0x08 => bios.int08(cpu, bus, now),
        0x09 => bios.int09(cpu, bus, now),
        0x0E => {
            let v = bda8(cpu, bus, 0x3E);
            set_bda8(cpu, bus, 0x3E, v | 0x80);
            bus.dev.pic.io_write(0x20, 0x20);
            bus.dev.int_dirty = true;
        }
        0x10 => video::int10(bios, cpu, bus, now),
        0x11 => {
            let e = bda16(cpu, bus, 0x10);
            set16(cpu, EAX, e);
        }
        0x12 => {
            let m = bda16(cpu, bus, 0x13);
            set16(cpu, EAX, m);
        }
        0x13 | 0x40 => disk::int13(bios, cpu, bus, now, n),
        0x14 => bios.int14(cpu, bus),
        0x15 => bios.int15(cpu, bus, now),
        0x16 => bios.int16(cpu, bus, now),
        0x17 => {
            set_hi(cpu, EAX, 0x30);
        }
        0x18 => post::int18(bios, cpu, bus, now),
        0x19 => disk::int19(bios, cpu, bus, now),
        0x1A => bios.int1a(cpu, bus, now),
        0x33 => mouse::int33(bios, cpu, bus, now),
        0x70 => bios.int70(cpu, bus, now),
        0x74 => mouse::int74(bios, cpu, bus, now),
        0x76 | 0x77 => {
            set_bda8(cpu, bus, 0x8E, 0xFF);
            bus.dev.pic.io_write(0xA0, 0x20);
            bus.dev.pic.io_write(0x20, 0x20);
            bus.dev.int_dirty = true;
        }
        SVC_APM => bios.apm(cpu, bus, now, true),
        SVC_PCI32 => bios.pci_bios(cpu, bus),
        SVC_BIOS32 => {
            // BIOS32 service directory: EAX = service id
            if cpu.r[EAX] == u32::from_le_bytes(*b"$PCI") {
                set_lo(cpu, EAX, 0);
                cpu.r[EBX] = 0xF0000;
                cpu.r[ECX] = 0x10000;
                cpu.r[EDX] = OFF_PCI32 as u32;
            } else {
                set_lo(cpu, EAX, 0x80);
            }
        }
        SVC_VESA_WIN => video::vesa_window_call(bios, cpu, bus),
        _ => {
            if bios.trace_rom {
                eprintln!("rom: unhandled service {n:02X}");
            }
        }
    }
}

impl Bios {
    // ------------------------------------------------------------ INT 08
    fn int08(&mut self, cpu: &mut Cpu, bus: &mut Bus, _now: u64) {
        let mut t = bda16(cpu, bus, 0x6C) as u32 | (bda16(cpu, bus, 0x6E) as u32) << 16;
        t += 1;
        if t >= 0x1800B0 {
            t = 0;
            set_bda8(cpu, bus, 0x70, 1);
        }
        set_bda16(cpu, bus, 0x6C, t as u16);
        set_bda16(cpu, bus, 0x6E, (t >> 16) as u16);
        let mc = bda8(cpu, bus, 0x40);
        if mc > 0 {
            set_bda8(cpu, bus, 0x40, mc - 1);
            if mc == 1 {
                let m = bda8(cpu, bus, 0x3F);
                set_bda8(cpu, bus, 0x3F, m & 0xF0);
                bus.dev.fdc.dor &= 0x0F;
                bus.dev.fx.floppy_motor = false;
            }
        }
        // INT 33h compatibility: DOS sets the vector to an IRET at boot
        self.mouse.keep_vector(cpu, bus);
    }

    // ------------------------------------------------------------ INT 09 / 16
    fn int09(&mut self, cpu: &mut Cpu, bus: &mut Bus, now: u64) {
        let sc = al(cpu);
        let action = kbd::process(self, cpu, bus, sc, now);
        set_hi(cpu, EAX, action);
    }

    fn int16(&mut self, cpu: &mut Cpu, bus: &mut Bus, now: u64) {
        let f = ah(cpu);
        match f {
            0x00 | 0x10 => match kbd::take(cpu, bus, f == 0x10) {
                Some(code) => set16(cpu, EAX, code),
                None => self.wait(cpu, 0x16, Some(now + 50_000_000)),
            },
            0x01 | 0x11 => match kbd::peek(cpu, bus, f == 0x11) {
                Some(code) => {
                    set16(cpu, EAX, code);
                    cpu.set_flag(ZF, false);
                }
                None => {
                    cpu.set_flag(ZF, true);
                    // a program busy-waiting on INT 16h (the DOS prompt):
                    // sleep until the next interrupt, like an idle real
                    // machine would after HLT
                    if now.saturating_sub(self.kbd.last_poll) < 300_000 {
                        self.kbd.poll_count += 1;
                    } else {
                        self.kbd.poll_count = 0;
                    }
                    self.kbd.last_poll = now;
                    if self.kbd.poll_count > 16 && cpu.eflags & IF != 0 {
                        cpu.halted = true;
                    }
                }
            },
            0x02 => {
                let v = bda8(cpu, bus, 0x17);
                set_lo(cpu, EAX, v);
            }
            0x12 => {
                let f1 = bda8(cpu, bus, 0x17);
                let f2 = bda8(cpu, bus, 0x18);
                let f3 = bda8(cpu, bus, 0x96);
                let hi = (f2 & 0x73) | (f3 & 0x0C) | if f2 & 0x04 != 0 { 0x80 } else { 0 } | if f1 & 0x04 != 0 { 0 } else { 0 };
                set16(cpu, EAX, (hi as u16) << 8 | f1 as u16);
            }
            0x03 => {
                if al(cpu) == 5 {
                    let delay = (bh(cpu) & 3) as u64;
                    let rate = bl(cpu) & 0x1F;
                    bus.dev.kbc.typematic_delay = (250 + 250 * delay) * 1_000_000;
                    let a = (rate & 7) as u64;
                    let b = ((rate >> 3) & 3) as u64;
                    bus.dev.kbc.typematic_period = (8 + a) * (1 << b) * 4_170_000;
                }
            }
            0x05 => {
                let ok = kbd::put(cpu, bus, cx(cpu));
                set_lo(cpu, EAX, if ok { 0 } else { 1 });
            }
            0x09 => set_lo(cpu, EAX, 0x30),
            0x0A => set16(cpu, EBX, 0xAB41),
            _ => {}
        }
    }

    // ------------------------------------------------------------ INT 14 / 1A
    fn int14(&mut self, cpu: &mut Cpu, bus: &mut Bus) {
        let port = dx(cpu);
        if port > 1 {
            set_hi(cpu, EAX, 0x80);
            return;
        }
        match ah(cpu) {
            0x00 | 0x03 => {
                set16(cpu, EAX, 0x6000);
            }
            0x01 => {
                let base = if port == 0 { 0x3F8 } else { 0x2F8 };
                bus.dev.uart[port as usize].write(base, al(cpu));
                set_hi(cpu, EAX, 0x60);
            }
            0x02 => set_hi(cpu, EAX, 0x80),
            _ => {}
        }
    }

    fn int1a(&mut self, cpu: &mut Cpu, bus: &mut Bus, _now: u64) {
        let rtc = |bus: &mut Bus, r: u8| -> u8 {
            bus.dev.cmos.write_index(r);
            bus.dev.cmos.read_data()
        };
        let wrtc = |bus: &mut Bus, r: u8, v: u8| {
            bus.dev.cmos.write_index(r);
            bus.dev.cmos.write_data(v);
        };
        match ah(cpu) {
            0x00 => {
                set16(cpu, ECX, bda16(cpu, bus, 0x6E));
                set16(cpu, EDX, bda16(cpu, bus, 0x6C));
                let m = bda8(cpu, bus, 0x70);
                set_lo(cpu, EAX, m);
                set_bda8(cpu, bus, 0x70, 0);
            }
            0x01 => {
                set_bda16(cpu, bus, 0x6E, cx(cpu));
                set_bda16(cpu, bus, 0x6C, dx(cpu));
                set_bda8(cpu, bus, 0x70, 0);
            }
            0x02 => {
                let (h, m, s) = (rtc(bus, 4), rtc(bus, 2), rtc(bus, 0));
                set_hi(cpu, ECX, h);
                set_lo(cpu, ECX, m);
                set_hi(cpu, EDX, s);
                set_lo(cpu, EDX, 0);
                set_cf(cpu, false);
            }
            0x03 => {
                wrtc(bus, 4, ch(cpu));
                wrtc(bus, 2, cl(cpu));
                wrtc(bus, 0, dh(cpu));
                set_cf(cpu, false);
            }
            0x04 => {
                let (c, y, mo, d) = (rtc(bus, 0x32), rtc(bus, 9), rtc(bus, 8), rtc(bus, 7));
                set_hi(cpu, ECX, c);
                set_lo(cpu, ECX, y);
                set_hi(cpu, EDX, mo);
                set_lo(cpu, EDX, d);
                set_cf(cpu, false);
            }
            0x05 => {
                wrtc(bus, 0x32, ch(cpu));
                wrtc(bus, 9, cl(cpu));
                wrtc(bus, 8, dh(cpu));
                wrtc(bus, 7, dl(cpu));
                set_cf(cpu, false);
            }
            0x06 => {
                wrtc(bus, 5, ch(cpu));
                wrtc(bus, 3, cl(cpu));
                wrtc(bus, 1, dh(cpu));
                let b = rtc(bus, 0x0B);
                wrtc(bus, 0x0B, b | 0x20);
                bus.dev.pic.s.imr &= !1;
                set_cf(cpu, false);
            }
            0x07 => {
                let b = rtc(bus, 0x0B);
                wrtc(bus, 0x0B, b & !0x20);
                set_cf(cpu, false);
            }
            0xB1 => self.pci_bios(cpu, bus),
            _ => set_cf(cpu, true),
        }
    }

    // ------------------------------------------------------------ INT 70 (RTC)
    fn int70(&mut self, cpu: &mut Cpu, bus: &mut Bus, _now: u64) {
        bus.dev.cmos.write_index(0x0C);
        let c = bus.dev.cmos.read_data();
        let _ = c;
        bus.dev.pic.io_write(0xA0, 0x20);
        bus.dev.pic.io_write(0x20, 0x20);
        bus.dev.int_dirty = true;
        let _ = cpu;
    }

    // ------------------------------------------------------------ INT 15
    fn int15(&mut self, cpu: &mut Cpu, bus: &mut Bus, now: u64) {
        let f = ah(cpu);
        match f {
            // keyboard intercept: the default handler lets the key through
            // (CF=1); hooks in front of us may have changed the flags
            0x4F => set_cf(cpu, true),
            0x24 => {
                match al(cpu) {
                    0 => {
                        bus.dev.port92 &= !2;
                        bus.dev.kbc.a20 = false;
                        bus.a20 = bus.dev.a20();
                    }
                    1 => {
                        bus.dev.port92 |= 2;
                        bus.a20 = true;
                    }
                    2 => set_lo(cpu, EAX, bus.a20 as u8),
                    _ => set16(cpu, EBX, 3),
                }
                cpu.flush_tlb();
                set_hi(cpu, EAX, 0);
                set_cf(cpu, false);
            }
            0x41 => set_cf(cpu, true),
            0x53 => self.apm(cpu, bus, now, false),
            0x83 => {
                if al(cpu) == 0 {
                    let us = (cx(cpu) as u64) << 16 | dx(cpu) as u64;
                    let addr = seg_lin(cpu, ES, bx(cpu) as u32);
                    self.event_wait = Some((addr, now + us * 1000));
                } else {
                    self.event_wait = None;
                }
                set_cf(cpu, false);
            }
            0x84 => {
                // joystick: none attached
                set_cf(cpu, true);
            }
            0x85 => {
                set_hi(cpu, EAX, 0);
                set_cf(cpu, false);
            }
            0x86 => {
                if self.delay_done(cpu, 0x15, now) {
                    set_cf(cpu, false);
                    set_hi(cpu, EAX, 0);
                    return;
                }
                let us = (cx(cpu) as u64) << 16 | dx(cpu) as u64;
                set_cf(cpu, false);
                set_hi(cpu, EAX, 0);
                self.delay(cpu, 0x15, now, us * 1000);
            }
            0x87 => {
                // block move: GDT at ES:SI, CX words
                let gdt = seg_lin(cpu, ES, cpu.r[ESI] & 0xFFFF);
                let desc_base = |cpu: &Cpu, bus: &mut Bus, a: u32| -> u32 { rd16(cpu, bus, a + 2) as u32 | (rd8(cpu, bus, a + 4) as u32) << 16 | (rd8(cpu, bus, a + 7) as u32) << 24 };
                let src = desc_base(cpu, bus, gdt + 0x10);
                let dst = desc_base(cpu, bus, gdt + 0x18);
                let n = cx(cpu) as u32 * 2;
                for i in 0..n {
                    let v = bus.read_phys8(src + i);
                    bus.write_phys8(dst + i, v);
                }
                set_hi(cpu, EAX, 0);
                set_cf(cpu, false);
                cpu.set_flag(ZF, true);
            }
            0x88 => {
                set16(cpu, EAX, bus.ext_kb().min(0xFFFF) as u16);
                set_cf(cpu, false);
            }
            0x89 => {
                set_hi(cpu, EAX, 0xFF);
                set_cf(cpu, true);
            }
            0x90 | 0x91 => {
                set_hi(cpu, EAX, 0);
                set_cf(cpu, false);
            }
            0xC0 => {
                cpu.set_sreg_real(ES, ROM_SEG);
                set16(cpu, EBX, OFF_CFG);
                set_hi(cpu, EAX, 0);
                set_cf(cpu, false);
            }
            0xC1 => {
                // EMM386 may move the EBDA (and update 40:0E), so report
                // where it is now rather than where POST put it.
                let seg = bda16(cpu, bus, 0x0E);
                if seg == 0 {
                    set_hi(cpu, EAX, 0x86);
                    set_cf(cpu, true);
                } else {
                    cpu.set_sreg_real(ES, seg);
                    set_cf(cpu, false);
                }
            }
            0xC2 => mouse::int15_c2(self, cpu, bus),
            0xC3 | 0xC4 => {
                set_hi(cpu, EAX, 0x86);
                set_cf(cpu, true);
            }
            0xE8 => match al(cpu) {
                0x01 => {
                    let (lo, hi) = e801(bus);
                    set16(cpu, EAX, lo);
                    set16(cpu, EBX, hi);
                    set16(cpu, ECX, lo);
                    set16(cpu, EDX, hi);
                    set_cf(cpu, false);
                }
                0x20 if cpu.r[EDX] == 0x534D_4150 => {
                    let map: [(u64, u64, u32); 5] = [
                        (0, 0x9FC00, 1),
                        (0x9FC00, 0x400, 2),
                        (0xE0000, 0x20000, 2),
                        (0x10_0000, bus.ram.len() as u64 - 0x10_0000, 1),
                        (0xFFFE_0000, 0x2_0000, 2),
                    ];
                    let i = cpu.r[EBX] as usize;
                    if i >= map.len() {
                        set_cf(cpu, true);
                        return;
                    }
                    let (base, len, ty) = map[i];
                    let a = seg_lin(cpu, ES, cpu.r[EDI] & 0xFFFF);
                    wr32(cpu, bus, a, base as u32);
                    wr32(cpu, bus, a + 4, (base >> 32) as u32);
                    wr32(cpu, bus, a + 8, len as u32);
                    wr32(cpu, bus, a + 12, (len >> 32) as u32);
                    wr32(cpu, bus, a + 16, ty);
                    cpu.r[EAX] = 0x534D_4150;
                    cpu.r[ECX] = 20;
                    cpu.r[EBX] = if i + 1 < map.len() { i as u32 + 1 } else { 0 };
                    set_cf(cpu, false);
                }
                0x81 => {
                    let (lo, hi) = e801(bus);
                    cpu.r[EAX] = lo as u32;
                    cpu.r[EBX] = hi as u32;
                    cpu.r[ECX] = lo as u32;
                    cpu.r[EDX] = hi as u32;
                    set_cf(cpu, false);
                }
                _ => {
                    set_hi(cpu, EAX, 0x86);
                    set_cf(cpu, true);
                }
            },
            _ => {
                set_hi(cpu, EAX, 0x86);
                set_cf(cpu, true);
            }
        }
    }

    // ------------------------------------------------------------ APM 1.2
    fn apm(&mut self, cpu: &mut Cpu, bus: &mut Bus, _now: u64, pm: bool) {
        let f = al(cpu);
        let ok = |cpu: &mut Cpu| {
            set_hi(cpu, EAX, 0);
            set_cf(cpu, false);
        };
        let err = |cpu: &mut Cpu, code: u8| {
            set_hi(cpu, EAX, code);
            set_cf(cpu, true);
        };
        let _ = bus;
        match f {
            0x00 => {
                if bx(cpu) != 0 {
                    return err(cpu, 0x09);
                }
                set16(cpu, EAX, 0x0102);
                set16(cpu, EBX, 0x504D);
                set16(cpu, ECX, 0x0003);
                set_cf(cpu, false);
            }
            0x01 => ok(cpu),
            0x02 => {
                set16(cpu, EAX, ROM_SEG);
                set16(cpu, EBX, OFF_APM16);
                set16(cpu, ECX, 0x0040);
                set16(cpu, ESI, 0xFFFF);
                set16(cpu, EDI, 0x0100);
                set_cf(cpu, false);
            }
            0x03 => {
                set16(cpu, EAX, ROM_SEG);
                cpu.r[EBX] = OFF_APM32 as u32;
                set16(cpu, ECX, ROM_SEG);
                set16(cpu, EDX, 0x0040);
                cpu.r[ESI] = 0xFFFF_FFFF;
                set16(cpu, EDI, 0x0100);
                set_cf(cpu, false);
            }
            0x04 | 0x06 | 0x08 | 0x0D | 0x0F | 0x0E => {
                if f == 0x0E {
                    set16(cpu, EAX, 0x0102);
                    set_cf(cpu, false);
                } else {
                    ok(cpu);
                }
            }
            0x05 => {
                // CPU idle: halt until the next interrupt
                ok(cpu);
                if cpu.eflags & IF != 0 {
                    cpu.halted = true;
                }
                self.apm_idle = true;
            }
            0x07 => {
                let state = cx(cpu);
                if state == 3 && (bx(cpu) == 1 || bx(cpu) == 0x01FF) {
                    self.power_off_request = true;
                }
                ok(cpu);
            }
            0x0A => {
                set16(cpu, EBX, 0x01FF);
                set16(cpu, ECX, 0x80FF);
                set16(cpu, EDX, 0xFFFF);
                set_cf(cpu, false);
            }
            0x0B => err(cpu, 0x80),
            0x0C => {
                set16(cpu, ECX, 0);
                set_cf(cpu, false);
            }
            _ => err(cpu, 0x86),
        }
        let _ = pm;
    }

    // ------------------------------------------------------------ PCI BIOS
    fn pci_bios(&mut self, cpu: &mut Cpu, bus: &mut Bus) {
        let f = al(cpu);
        let ok = |cpu: &mut Cpu| {
            set_hi(cpu, EAX, 0);
            set_cf(cpu, false);
        };
        let cfg_addr = |bx: u16, reg: u16| 0x8000_0000u32 | (bx as u32) << 8 | (reg as u32 & 0xFC);
        match f {
            0x01 => {
                set16(cpu, EAX, 0x0001);
                set16(cpu, EBX, 0x0210);
                set_lo(cpu, ECX, 0);
                cpu.r[EDX] = 0x2049_4350;
                cpu.r[EDI] = 0xF0000 + OFF_PCI32 as u32;
                set_cf(cpu, false);
            }
            0x02 => {
                let (dev, ven, idx) = (cx(cpu), dx(cpu), cpu.r[ESI] as u16);
                if ven == 0xFFFF {
                    set_hi(cpu, EAX, 0x83);
                    set_cf(cpu, true);
                    return;
                }
                let found: Vec<u8> = bus.dev.pci.devices().into_iter().filter(|d| d.1 == ven && d.2 == dev).map(|d| d.0).collect();
                match found.get(idx as usize) {
                    Some(&d) => {
                        set16(cpu, EBX, (d as u16) << 3);
                        ok(cpu);
                    }
                    None => {
                        set_hi(cpu, EAX, 0x86);
                        set_cf(cpu, true);
                    }
                }
            }
            0x03 => {
                let class = cpu.r[ECX] & 0xFF_FFFF;
                let idx = cpu.r[ESI] as u16;
                let found: Vec<u8> = bus.dev.pci.devices().into_iter().filter(|d| d.3 == class).map(|d| d.0).collect();
                match found.get(idx as usize) {
                    Some(&d) => {
                        set16(cpu, EBX, (d as u16) << 3);
                        ok(cpu);
                    }
                    None => {
                        set_hi(cpu, EAX, 0x86);
                        set_cf(cpu, true);
                    }
                }
            }
            0x08..=0x0D => {
                let reg = cpu.r[EDI] as u16;
                let save = bus.dev.pci.addr;
                bus.dev.pci.addr = cfg_addr(bx(cpu), reg);
                let port = 0xCFC + (reg & 3);
                match f {
                    0x08 => {
                        let v = bus.dev.pci.read(port, 1);
                        set_lo(cpu, ECX, v as u8);
                    }
                    0x09 => {
                        let v = bus.dev.pci.read(port, 2);
                        set16(cpu, ECX, v as u16);
                    }
                    0x0A => cpu.r[ECX] = bus.dev.pci.read(port, 4),
                    0x0B => {
                        let r = bus.dev.pci.write(port, 1, cl(cpu) as u32);
                        if let Some(b) = r {
                            bus.dev.vga.set_lfb_base(b);
                        }
                    }
                    0x0C => {
                        let r = bus.dev.pci.write(port, 2, cx(cpu) as u32);
                        if let Some(b) = r {
                            bus.dev.vga.set_lfb_base(b);
                        }
                    }
                    _ => {
                        let r = bus.dev.pci.write(port, 4, cpu.r[ECX]);
                        if let Some(b) = r {
                            bus.dev.vga.set_lfb_base(b);
                        }
                    }
                }
                bus.dev.pci.addr = save;
                ok(cpu);
            }
            0x0E => {
                // IRQ routing options: none to report
                set16(cpu, EBX, 0);
                set_hi(cpu, EAX, 0x89);
                set_cf(cpu, true);
            }
            _ => {
                set_hi(cpu, EAX, 0x81);
                set_cf(cpu, true);
            }
        }
    }
}

/// Initialise the interrupt vector table and the BIOS data area (POST).
pub fn init_ivt_bda(cpu: &mut Cpu, bus: &mut Bus) {
    for v in 0..=0xFFu8 {
        set_vec(cpu, bus, v, ROM_SEG, OFF_IRET);
    }
    for v in 0x08..=0x0Fu8 {
        set_vec(cpu, bus, v, ROM_SEG, OFF_EOI_M);
    }
    for v in 0x70..=0x77u8 {
        set_vec(cpu, bus, v, ROM_SEG, OFF_EOI_S);
    }
    set_vec(cpu, bus, 0x08, ROM_SEG, OFF_INT08);
    set_vec(cpu, bus, 0x09, ROM_SEG, OFF_INT09);
    set_vec(cpu, bus, 0x71, ROM_SEG, OFF_INT71);
    set_vec(cpu, bus, 0x74, ROM_SEG, OFF_INT74);
    set_vec(cpu, bus, 0x75, ROM_SEG, OFF_INT75);
    for v in [0x05u8, 0x0E, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x33, 0x40, 0x70, 0x76, 0x77] {
        set_vec(cpu, bus, v, ROM_SEG, stub_off(v));
    }
    set_vec(cpu, bus, 0x10, VROM_SEG, video::OFF_INT10);
    set_vec(cpu, bus, 0x1D, VROM_SEG, video::OFF_VPT);
    set_vec(cpu, bus, 0x1E, ROM_SEG, OFF_FDPT);
    set_vec(cpu, bus, 0x1F, ROM_SEG, OFF_FONT8_HI);
    set_vec(cpu, bus, 0x43, VROM_SEG, video::OFF_FONT8);
    set_vec(cpu, bus, 0x41, ROM_SEG, OFF_HDPT0);
    set_vec(cpu, bus, 0x46, ROM_SEG, OFF_HDPT1);
    // INT 1Bh, 1Ch, 4Ah: IRET; INT 02 (NMI): IRET
    // BIOS data area
    for off in 0..0x100u32 {
        set_bda8(cpu, bus, off, 0);
    }
    set_bda16(cpu, bus, 0x00, 0x3F8);
    set_bda16(cpu, bus, 0x02, 0x2F8);
    set_bda16(cpu, bus, 0x08, 0x378);
    set_bda16(cpu, bus, 0x0E, EBDA_SEG);
    let floppy = bus.dev.floppy[0].is_some() as u16 | 1; // drive A: is installed
    set_bda16(cpu, bus, 0x10, 0x4406 | floppy);
    set_bda16(cpu, bus, 0x13, 639);
    set_bda16(cpu, bus, 0x1A, 0x1E);
    set_bda16(cpu, bus, 0x1C, 0x1E);
    set_bda16(cpu, bus, 0x80, 0x1E);
    set_bda16(cpu, bus, 0x82, 0x3E);
    set_bda8(cpu, bus, 0x17, 0x20); // NumLock on
    set_bda8(cpu, bus, 0x96, 0x10); // enhanced keyboard
    set_bda8(cpu, bus, 0x97, 0x02);
    set_bda8(cpu, bus, 0x8F, 0x07);
    set_bda8(cpu, bus, 0x90, 0x17); // 1.44 MB established
    set_bda8(cpu, bus, 0x78, 0x14);
    set_bda8(cpu, bus, 0x7C, 0x01);
    // EBDA
    let e = (EBDA_SEG as u32) << 4;
    for i in 0..1024 {
        wr8(cpu, bus, e + i, 0);
    }
    wr8(cpu, bus, e, 1);
    // timer ticks from the RTC
    bus.dev.cmos.write_index(4);
    let h = bus.dev.cmos.read_data();
    bus.dev.cmos.write_index(2);
    let m = bus.dev.cmos.read_data();
    bus.dev.cmos.write_index(0);
    let s = bus.dev.cmos.read_data();
    let b = |v: u8| ((v >> 4) * 10 + (v & 15)) as u64;
    let secs = b(h) * 3600 + b(m) * 60 + b(s);
    let ticks = secs * 1_193_180 / 65536;
    set_bda16(cpu, bus, 0x6C, ticks as u16);
    set_bda16(cpu, bus, 0x6E, (ticks >> 16) as u16);
    let _ = (SS, DS, ESP, EBP);
}

pub(crate) fn hdpt_offsets() -> [u16; 2] {
    [OFF_HDPT0, OFF_HDPT1]
}

pub(crate) fn int74_return(params: bool) -> u16 {
    if params { OFF_INT74_RET_PARAMS } else { OFF_INT74_RET }
}

/// Refresh the built-in mouse driver's cursor overlay after host input.
pub fn mouse_cursor_update(m: &mut Machine) {
    let Machine { cpu, bus, bios, .. } = m;
    mouse::update_soft_cursor(bios, cpu, bus);
}

/// INT 15h E801h: KB between 1 and 16 MB, 64 KB blocks above 16 MB.
fn e801(bus: &Bus) -> (u16, u16) {
    let ext = bus.ext_kb();
    (ext.min(15 * 1024) as u16, (ext.saturating_sub(15 * 1024) / 64) as u16)
}
