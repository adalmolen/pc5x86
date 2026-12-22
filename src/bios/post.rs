//! Power-on self test: hardware initialisation, the start-up screen with
//! memory count and system summary, BIOS Setup, and the "no boot device"
//! handling (INT 18h).

use super::*;
use crate::dev::cmos::{OPT_BOOT, OPT_FLAGS};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Stage {
    #[default]
    Init,
    MemCount,
    Detect,
    Summary,
    Setup,
    Boot,
}

#[derive(Default)]
pub struct Post {
    pub cold: bool,
    stage: Stage,
    next_at: u64,
    kb: u32,
    setup_requested: bool,
    setup: SetupState,
    /// waiting for a key after "No boot device available"
    no_boot_wait: bool,
    summary_until: u64,
}

const TOTAL_KB: u32 = 8192;

fn cp437(s: &str) -> Vec<u8> {
    s.chars()
        .map(|ch| match ch {
            '═' => 0xCD,
            '║' => 0xBA,
            '╔' => 0xC9,
            '╗' => 0xBB,
            '╚' => 0xC8,
            '╝' => 0xBC,
            '╠' => 0xCC,
            '╣' => 0xB9,
            '╤' => 0xD1,
            '╧' => 0xCF,
            '│' => 0xB3,
            '─' => 0xC4,
            '╟' => 0xC7,
            '╢' => 0xB6,
            '┼' => 0xC5,
            '█' => 0xDB,
            '▀' => 0xDF,
            '▄' => 0xDC,
            '░' => 0xB0,
            '▒' => 0xB1,
            '►' => 0x10,
            '◄' => 0x11,
            '↑' => 0x18,
            '↓' => 0x19,
            c if (c as u32) < 128 => c as u8,
            _ => b'?',
        })
        .collect()
}

fn text(b: &mut Bios, c: &Cpu, bus: &mut Bus, row: u32, col: u32, s: &str, attr: u8) {
    video::put_text(b, c, bus, row, col, cp437(s), attr);
}

/// Halt in the POST loop until `t` (or the next interrupt) and come back.
fn post_wait(b: &mut Bios, c: &mut Cpu, t: u64) {
    c.eflags |= IF;
    c.halted = true;
    b.wake_at = Some(t);
    set_cf(c, true);
}

fn again(c: &mut Cpu) {
    set_cf(c, true);
}

fn take_key(c: &Cpu, bus: &mut Bus) -> Option<u16> {
    kbd::take(c, bus, true)
}

fn bcd(v: u32) -> u8 {
    (((v / 10) << 4) | (v % 10)) as u8
}
fn unbcd(v: u8) -> u32 {
    ((v >> 4) * 10 + (v & 15)) as u32
}

fn rtc(bus: &mut Bus, r: u8) -> u8 {
    bus.dev.cmos.write_index(r);
    bus.dev.cmos.read_data()
}
fn set_rtc(bus: &mut Bus, r: u8, v: u8) {
    bus.dev.cmos.write_index(r);
    bus.dev.cmos.write_data(v);
}

// ------------------------------------------------------------ hardware init

fn init_hardware(m: &mut Machine) {
    let Machine {
        cpu: c,
        bus,
        bios: b,
        ..
    } = m;
    let d = &mut bus.dev;
    // 8042 fully reset: empty buffers, A20 off, aux port off
    d.kbc.reset();
    d.port92 = 0;
    bus.a20 = false;
    let d = &mut bus.dev;
    d.dma.reset();
    d.fdc.reset();
    for ch in d.ide.iter_mut() {
        ch.reset();
    }
    for u in d.uart.iter_mut() {
        u.reset();
    }
    d.sb.reset();
    d.ne.reset();
    d.vga.reset();
    d.pci.reset();
    let lfb = d.vga.lfb_base;
    d.vga.set_lfb_base(lfb);
    // PIC: vectors 08h and 70h, cascade on IRQ 2
    for (p, v) in [
        (0x20u16, 0x11u8),
        (0x21, 0x08),
        (0x21, 0x04),
        (0x21, 0x01),
        (0xA0, 0x11),
        (0xA1, 0x70),
        (0xA1, 0x02),
        (0xA1, 0x01),
    ] {
        d.pic.io_write(p, v);
    }
    d.pic.io_write(0x21, 0xB8);
    d.pic.io_write(0xA1, 0x8E);
    // PIT channel 0: 18.2 Hz, channel 2 square wave (speaker)
    d.pit.io_write(0x43, 0x36);
    d.pit.io_write(0x40, 0);
    d.pit.io_write(0x40, 0);
    d.pit.io_write(0x43, 0xB6);
    d.pit.io_write(0x42, 0x33);
    d.pit.io_write(0x42, 0x05);
    d.port61 = 0;
    d.int_dirty = true;
    // CMOS
    let cmos = &mut d.cmos;
    let ok = cmos.options_valid();
    if !ok {
        cmos.load_defaults();
    }
    cmos.config_bytes();
    cmos.fix_checksum();
    let flags = cmos.ram[OPT_FLAGS];
    b.mouse.installed = flags & 1 != 0;
    b.mouse.enabled = b.mouse.installed;
    b.quick_boot = flags & 4 != 0;
    if !ok {
        b.messages
            .push("CMOS checksum error - Defaults loaded".into());
    }
    // host folder drive: visible once C: is partitioned (cold boot)
    if b.post.cold {
        let visible = d.hostfs.is_some() && c_partitioned(bus);
        bus.dev.host_visible = visible;
    }
    let _ = c;
}

fn c_partitioned(bus: &mut Bus) -> bool {
    let Some(a) = bus.dev.ide[0].drives[0].as_mut().and_then(|d| d.ata()) else {
        return false;
    };
    let mut s = [0u8; 512];
    if !a.disk.read(0, &mut s) || s[510] != 0x55 || s[511] != 0xAA {
        return false;
    }
    (0..4).any(|i| s[0x1BE + i * 16 + 4] != 0)
}

// ------------------------------------------------------------ screens

const ATTR: u8 = 0x07;
const HI: u8 = 0x0F;

fn header(b: &mut Bios, c: &Cpu, bus: &mut Bus) {
    // logo badge at the top right
    let logo = [
        "▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄",
        "█  ▄▀▀▄ ▄▀▀  ▄▀▀▄ █",
        "█  █▀▀  █    ▀▄▄▀ █",
        "█  ▀     ▀▀  5x86 █",
        "▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀",
    ];
    for (i, l) in logo.iter().enumerate() {
        text(b, c, bus, i as u32, 60, l, 0x0B);
    }
    text(b, c, bus, 0, 1, "PC-5x86 BIOS v1.07 (C) 1995", HI);
    text(
        b,
        c,
        bus,
        1,
        1,
        "PC-5x86 Project. All rights reserved.",
        ATTR,
    );
    text(b, c, bus, 3, 1, "PC-5x86 486 PCI/ISA System BIOS", ATTR);
    text(b, c, bus, 5, 1, "AMD-X5-133 CPU at 133 MHz", ATTR);
    text(b, c, bus, 24, 0, "Press DEL to enter SETUP", ATTR);
    text(b, c, bus, 24, 52, "12/15/95-486PCI-PC5x86-107", ATTR);
}

fn mem_line(b: &mut Bios, c: &Cpu, bus: &mut Bus, kb: u32, ok: bool) {
    let s = format!("Memory Test : {kb:6}K{}", if ok { " OK" } else { "" });
    text(b, c, bus, 6, 1, &s, ATTR);
}

fn drive_desc(bus: &mut Bus, ch: usize, unit: usize) -> String {
    let host = ch == 0 && unit == 1;
    match bus.dev.ide[ch].drives[unit].as_mut() {
        None => "None".into(),
        Some(d) => {
            if d.is_atapi() {
                "CD-ROM, ATAPI 4X".into()
            } else if host && !bus.dev.host_visible {
                "None".into()
            } else {
                let a = d.ata().unwrap();
                let mb = a.disk.size / (1024 * 1024);
                let (cy, h, s) = disk::bios_geometry(a);
                let _ = (cy, h, s);
                if host {
                    format!("Host drive, {mb}MB")
                } else {
                    format!("LBA, {mb}MB")
                }
            }
        }
    }
}

fn summary(b: &mut Bios, c: &Cpu, bus: &mut Bus) {
    video::fill_rect(b, c, bus, 0, 0, 24, 79, ATTR);
    let fl = match bus.dev.cmos.ram[0x10] >> 4 {
        4 => "1.44M, 3.5 in.",
        3 => "720K, 3.5 in.",
        _ => "None",
    };
    let pm = drive_desc(bus, 0, 0);
    let ps = drive_desc(bus, 0, 1);
    let sm = drive_desc(bus, 1, 0);
    let ss = drive_desc(bus, 1, 1);
    let lines = [
        "╔═════════════════════════════════════════════════════════════════════════════╗"
            .to_string(),
        "║                   PC-5x86 System Configuration  (C) 1995                    ║"
            .to_string(),
        "╠══════════════════════════════════════╤══════════════════════════════════════╣"
            .to_string(),
        format!(
            "║ CPU Type        : {:<19}│ Base Memory      : {:<18}║",
            "AMD-X5-133", "640K"
        ),
        format!(
            "║ Co-Processor    : {:<19}│ Extended Memory  : {:<18}║",
            "Installed", "7168K"
        ),
        format!(
            "║ CPU Clock       : {:<19}│ Cache Memory     : {:<18}║",
            "133MHz", "16K WB internal"
        ),
        "╟──────────────────────────────────────┼──────────────────────────────────────╢"
            .to_string(),
        format!(
            "║ Diskette A:     : {:<19}│ Display Type     : {:<18}║",
            fl, "PCI SVGA, 4MB"
        ),
        format!(
            "║ Pri. Master Disk: {:<19}│ Serial Port(s)   : {:<18}║",
            pm, "3F8 2F8"
        ),
        format!(
            "║ Pri. Slave  Disk: {:<19}│ Parallel Port(s) : {:<18}║",
            ps, "378"
        ),
        format!(
            "║ Sec. Master Disk: {:<19}│ Sound            : {:<18}║",
            sm, "SB16 A220 I5 D1"
        ),
        format!(
            "║ Sec. Slave  Disk: {:<19}│ Network          : {:<18}║",
            ss, "NE2000 300 I10"
        ),
        "╚══════════════════════════════════════╧══════════════════════════════════════╝"
            .to_string(),
    ];
    for (i, l) in lines.iter().enumerate() {
        text(
            b,
            c,
            bus,
            i as u32 + 1,
            0,
            l,
            if i == 1 { HI } else { ATTR },
        );
    }
    text(b, c, bus, 15, 0, "PCI device listing.....", ATTR);
    text(
        b,
        c,
        bus,
        16,
        0,
        "Bus No. Device No. Func No. Vendor ID Device ID Device Class            IRQ",
        ATTR,
    );
    text(
        b,
        c,
        bus,
        17,
        0,
        "-----------------------------------------------------------------------------",
        ATTR,
    );
    let devs = bus.dev.pci.devices();
    for (i, (dev, ven, did, class)) in devs.iter().enumerate() {
        let name = match class >> 8 {
            0x0600 => "Host Bridge",
            0x0300 => "VGA Display Controller",
            0x0200 => "Network Controller",
            _ => "Other Device",
        };
        let l = format!(
            "   0       {:>2}         0       {ven:04X}      {did:04X}    {name:<24} NA",
            dev
        );
        text(b, c, bus, 18 + i as u32, 0, &l, ATTR);
    }
    let row = 18 + devs.len() as u32;
    let mut r = row + 1;
    for msg in std::mem::take(&mut b.messages) {
        text(b, c, bus, r, 0, &msg, 0x0E);
        r += 1;
    }
    video::goto(c, bus, r + 1, 0);
}

// ------------------------------------------------------------ setup

#[derive(Default)]
struct SetupState {
    sel: usize,
    sub: usize,
    shown: bool,
}

const ITEMS: [&str; 11] = [
    "Date (mm:dd:yy)",
    "Time (hh:mm:ss)",
    "Diskette A:",
    "IDE Primary Master",
    "Boot Sequence",
    "Built-in mouse driver (INT 33h)",
    "Turbo at power-on",
    "Quick Power On Self Test",
    "Load Defaults",
    "Save & Exit Setup",
    "Exit Without Saving",
];

fn setup_value(bus: &mut Bus, i: usize) -> String {
    let cm = &bus.dev.cmos.ram;
    match i {
        0 => {
            let (mo, d, y) = (rtc(bus, 8), rtc(bus, 7), rtc(bus, 9));
            let cent = rtc(bus, 0x32);
            format!(
                "{:02}/{:02}/{:02}{:02}",
                unbcd(mo),
                unbcd(d),
                unbcd(cent),
                unbcd(y)
            )
        }
        1 => {
            let (h, mi, s) = (rtc(bus, 4), rtc(bus, 2), rtc(bus, 0));
            format!("{:02}:{:02}:{:02}", unbcd(h), unbcd(mi), unbcd(s))
        }
        2 => match cm[0x10] >> 4 {
            4 => "1.44M, 3.5 in.".into(),
            3 => "720K, 3.5 in.".into(),
            _ => "None".into(),
        },
        3 => match bus.dev.ide[0].drives[0].as_mut().and_then(|d| d.ata()) {
            Some(a) => {
                let (cy, h, s) = disk::bios_geometry(a);
                format!("Auto: {cy} cyl, {h} hd, {s} sec, {}MB", a.disk.size >> 20)
            }
            None => "Auto: not installed".into(),
        },
        4 => match cm[OPT_BOOT] {
            1 => "C:, A:, CD-ROM".into(),
            2 => "CD-ROM, C:, A:".into(),
            3 => "C: only".into(),
            _ => "A:, C:, CD-ROM".into(),
        },
        5 => if cm[OPT_FLAGS] & 1 != 0 {
            "Enabled"
        } else {
            "Disabled"
        }
        .into(),
        6 => if cm[OPT_FLAGS] & 2 != 0 {
            "Enabled"
        } else {
            "Disabled"
        }
        .into(),
        7 => if cm[OPT_FLAGS] & 4 != 0 {
            "Enabled"
        } else {
            "Disabled"
        }
        .into(),
        _ => String::new(),
    }
}

fn draw_setup(b: &mut Bios, c: &Cpu, bus: &mut Bus) {
    let bg = 0x17;
    video::fill_rect(b, c, bus, 0, 0, 24, 79, bg);
    text(
        b,
        c,
        bus,
        0,
        0,
        &format!("{:^80}", "PC-5x86 BIOS SETUP UTILITY"),
        0x1F,
    );
    text(
        b,
        c,
        bus,
        1,
        0,
        &format!("{:^80}", "(C) 1995 PC-5x86 Project"),
        bg,
    );
    text(b, c, bus, 2, 0, &"═".repeat(80), bg);
    for i in 0..ITEMS.len() {
        let row = 4 + i as u32 + if i >= 8 { 1 } else { 0 };
        let sel = b.post.setup.sel == i;
        let a = if sel { 0x71 } else { 0x1E };
        let label = format!(" {:<34}", ITEMS[i]);
        text(b, c, bus, row, 4, &label, a);
        let v = setup_value(bus, i);
        if !v.is_empty() {
            let va = if sel { 0x1F } else { 0x17 };
            text(b, c, bus, row, 40, &format!("{v:<36}"), va);
            if sel && i <= 1 {
                // highlight the selected field
                let start = 40 + b.post.setup.sub as u32 * 3;
                let len = if i == 0 && b.post.setup.sub == 2 {
                    4
                } else {
                    2
                };
                let f: String = v.chars().skip(b.post.setup.sub * 3).take(len).collect();
                text(b, c, bus, row, start, &f, 0x70);
            }
        }
    }
    text(b, c, bus, 22, 0, &"═".repeat(80), bg);
    text(
        b,
        c,
        bus,
        23,
        1,
        "↑↓ : Select Item    ◄► : Select Field    PgUp/PgDn/+/- : Modify",
        bg,
    );
    text(
        b,
        c,
        bus,
        24,
        1,
        "Enter : Run Item    F10 : Save & Exit    Esc : Exit Without Saving",
        bg,
    );
    video::hide_cursor(bus);
}

fn change_date_time(bus: &mut Bus, item: usize, sub: usize, delta: i32) {
    if item == 0 {
        let (mut mo, mut d, mut y) = (
            unbcd(rtc(bus, 8)) as i32,
            unbcd(rtc(bus, 7)) as i32,
            unbcd(rtc(bus, 0x32)) as i32 * 100 + unbcd(rtc(bus, 9)) as i32,
        );
        match sub {
            0 => mo = (mo - 1 + delta).rem_euclid(12) + 1,
            1 => d = (d - 1 + delta).rem_euclid(31) + 1,
            _ => y = (y + delta).clamp(1980, 2099),
        }
        set_rtc(bus, 8, bcd(mo as u32));
        set_rtc(bus, 7, bcd(d as u32));
        set_rtc(bus, 9, bcd((y % 100) as u32));
        set_rtc(bus, 0x32, bcd((y / 100) as u32));
    } else {
        let (mut h, mut mi, mut s) = (
            unbcd(rtc(bus, 4)) as i32,
            unbcd(rtc(bus, 2)) as i32,
            unbcd(rtc(bus, 0)) as i32,
        );
        match sub {
            0 => h = (h + delta).rem_euclid(24),
            1 => mi = (mi + delta).rem_euclid(60),
            _ => s = (s + delta).rem_euclid(60),
        }
        set_rtc(bus, 4, bcd(h as u32));
        set_rtc(bus, 2, bcd(mi as u32));
        set_rtc(bus, 0, bcd(s as u32));
    }
}

/// One step of Setup. Returns true when Setup is finished.
fn setup_step(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) -> bool {
    if !b.post.setup.shown {
        b.post.setup = SetupState {
            sel: 0,
            sub: 0,
            shown: true,
        };
        b.post.setup.shown = true;
        // keep the options in a scratch copy: CMOS is written on save only
        b.setup_backup = Some(bus.dev.cmos.ram[0x10..0x40].to_vec());
        draw_setup(b, c, bus);
    }
    let mut redraw = false;
    while let Some(k) = take_key(c, bus) {
        redraw = true;
        let scan = (k >> 8) as u8;
        let ch_ = (k & 0xFF) as u8;
        let sel = b.post.setup.sel;
        let delta = match (scan, ch_) {
            (0x49, _) | (_, b'+') | (0x4E, _) => 1,
            (0x51, _) | (_, b'-') | (0x4A, _) => -1,
            _ => 0,
        };
        match scan {
            0x48 => {
                b.post.setup.sel = (sel + ITEMS.len() - 1) % ITEMS.len();
                b.post.setup.sub = 0;
            }
            0x50 => {
                b.post.setup.sel = (sel + 1) % ITEMS.len();
                b.post.setup.sub = 0;
            }
            0x4B if sel <= 1 => b.post.setup.sub = (b.post.setup.sub + 2) % 3,
            0x4D if sel <= 1 => b.post.setup.sub = (b.post.setup.sub + 1) % 3,
            0x44 => return finish_setup(b, c, bus, true),
            0x01 => return finish_setup(b, c, bus, false),
            _ => {}
        }
        let enter = ch_ == 0x0D;
        let cm = &mut bus.dev.cmos;
        if delta != 0 || enter {
            let d = if delta == 0 { 1 } else { delta };
            match sel {
                0 | 1 if delta != 0 => change_date_time(bus, sel, b.post.setup.sub, delta),
                2 => {
                    let cur = cm.ram[0x10] >> 4;
                    let opts = [4u8, 3, 0];
                    let i = opts.iter().position(|&x| x == cur).unwrap_or(0) as i32;
                    let n = opts[(i + d).rem_euclid(3) as usize];
                    cm.ram[0x10] = (cm.ram[0x10] & 0x0F) | n << 4;
                }
                4 => cm.ram[OPT_BOOT] = ((cm.ram[OPT_BOOT] as i32 + d).rem_euclid(4)) as u8,
                5 => cm.ram[OPT_FLAGS] ^= 1,
                6 => cm.ram[OPT_FLAGS] ^= 2,
                7 => cm.ram[OPT_FLAGS] ^= 4,
                8 if enter => cm.load_defaults(),
                9 if enter => return finish_setup(b, c, bus, true),
                10 if enter => return finish_setup(b, c, bus, false),
                _ => {}
            }
        }
    }
    if redraw {
        draw_setup(b, c, bus);
    }
    false
}

fn finish_setup(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, save: bool) -> bool {
    let cm = &mut bus.dev.cmos;
    if save {
        cm.fix_options_sum();
        cm.config_bytes();
        cm.fix_checksum();
    } else if let Some(old) = b.setup_backup.take() {
        cm.ram[0x10..0x40].copy_from_slice(&old);
    }
    b.setup_backup = None;
    b.post.setup.shown = false;
    // restart the machine like a real BIOS does after Setup
    set_bda16(c, bus, 0x72, 0x1234);
    bus.dev.reset_request = true;
    true
}

// ------------------------------------------------------------ POST service

/// The POST state machine, called from the ROM loop until it returns
/// CF=0 (then the ROM executes INT 19h).
pub fn service(m: &mut Machine) {
    let now = m.now();
    if m.bios.post.stage == Stage::Init {
        // warm boot (Ctrl-Alt-Del, Setup) skips the memory count
        let warm = m.bus.ram[0x472] == 0x34 && m.bus.ram[0x473] == 0x12;
        init_hardware(m);
        let Machine {
            cpu: c,
            bus,
            bios: b,
            ..
        } = m;
        init_ivt_bda(c, bus);
        if warm {
            set_bda16(c, bus, 0x72, 0x1234);
        }
        disk::write_hdpt(bus);
        let hd = disk::hdd_count(bus);
        set_bda8(c, bus, 0x75, hd);
        video::set_mode(b, c, bus, 0x03);
        video::hide_cursor(bus);
        header(b, c, bus);
        b.post.kb = 0;
        b.post.setup_requested = false;
        if warm || b.quick_boot {
            mem_line(b, c, bus, TOTAL_KB, true);
            b.post.stage = Stage::Detect;
            b.post.next_at = now + if warm { 100_000_000 } else { 300_000_000 };
        } else {
            b.post.stage = Stage::MemCount;
            b.post.next_at = now + 250_000_000;
            // the floppy drive seeks during POST
            bus.dev.fx.floppy_motor = true;
            bus.dev.fx.floppy_steps += 6;
        }
        return post_wait(b, c, b.post.next_at);
    }
    let Machine {
        cpu: c,
        bus,
        bios: b,
        ..
    } = m;
    // DEL during POST requests Setup
    if matches!(
        b.post.stage,
        Stage::MemCount | Stage::Detect | Stage::Summary
    ) {
        while let Some(k) = take_key(c, bus) {
            if k >> 8 == 0x53 {
                b.post.setup_requested = true;
                text(b, c, bus, 24, 0, "Entering SETUP...       ", ATTR);
            }
        }
    }
    if now < b.post.next_at && b.post.stage != Stage::Setup {
        return post_wait(b, c, b.post.next_at);
    }
    match b.post.stage {
        Stage::Init => {}
        Stage::MemCount => {
            b.post.kb = (b.post.kb + 64).min(TOTAL_KB);
            let done = b.post.kb >= TOTAL_KB;
            mem_line(b, c, bus, b.post.kb, done);
            if done {
                bus.dev.fx.floppy_motor = false;
                b.post.stage = Stage::Detect;
                b.post.next_at = now + 400_000_000;
            } else {
                b.post.next_at = now + 14_000_000;
            }
            post_wait(b, c, b.post.next_at)
        }
        Stage::Detect => {
            if b.post.setup_requested {
                b.post.stage = Stage::Setup;
                return again(c);
            }
            summary(b, c, bus);
            b.post.stage = Stage::Summary;
            b.post.next_at = now
                + if b.quick_boot {
                    400_000_000
                } else {
                    1_200_000_000
                };
            post_wait(b, c, b.post.next_at)
        }
        Stage::Summary => {
            if b.post.setup_requested {
                b.post.stage = Stage::Setup;
                return again(c);
            }
            b.post.stage = Stage::Boot;
            again(c)
        }
        Stage::Setup => {
            if !setup_step(b, c, bus) {
                // wait for the next key
                c.eflags |= IF;
                c.halted = true;
                set_cf(c, true);
            }
        }
        Stage::Boot => {
            b.post.stage = Stage::Init;
            set_bda16(c, bus, 0x72, 0);
            let row = bda16(c, bus, 0x50) as u32 >> 8;
            video::set_cursor(c, bus, 0, row, 0);
            bus.dev.vga.crtc[0x0A] &= !0x20;
            set_cf(c, false);
        }
    }
}

// ------------------------------------------------------------ no boot device

/// Called by INT 19h when nothing could be booted.
pub fn no_boot_device(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    if !b.post.no_boot_wait {
        b.post.no_boot_wait = true;
        video::print(
            b,
            c,
            bus,
            "\r\nNo boot device available.\r\nInsert a system diskette and press any key\r\n",
            ATTR,
        );
        let start = bda16(c, bus, 0x80);
        set_bda16(c, bus, 0x1A, start);
        set_bda16(c, bus, 0x1C, start);
    }
    if take_key(c, bus).is_some() {
        b.post.no_boot_wait = false;
        disk::int19(b, c, bus, 0);
        return;
    }
    // wait in the INT 19h stub for a key
    let n = 0x19;
    b.wait(c, n, None);
}

/// INT 18h: boot failure (called by a boot sector that cannot boot).
pub fn int18(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, _now: u64) {
    if !b.post.no_boot_wait {
        b.post.no_boot_wait = true;
        video::print(
            b,
            c,
            bus,
            "\r\nNo boot device available.\r\nInsert a system diskette and press any key\r\n",
            ATTR,
        );
        let start = bda16(c, bus, 0x80);
        set_bda16(c, bus, 0x1A, start);
        set_bda16(c, bus, 0x1C, start);
    }
    if take_key(c, bus).is_some() {
        b.post.no_boot_wait = false;
        disk::int19(b, c, bus, 0);
        return;
    }
    b.wait(c, 0x18, None);
}
