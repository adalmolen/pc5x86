//! Disk part of the BIOS: INT 13h for the diskette drive, the IDE hard
//! disks (with the "large" CHS translation and the INT 13h extensions)
//! and El Torito CD-ROM boot (no-emulation and diskette emulation),
//! plus the bootstrap loader (INT 19h).

use super::*;
use crate::dev::ide::AtaDisk;

/// CD-ROM drive number for no-emulation boot.
pub const CD_DRIVE: u8 = 0xE0;

#[derive(Clone, Copy)]
pub struct CdEmul {
    /// media type (1 = 1.2 MB, 2 = 1.44 MB, 3 = 2.88 MB, 0 = no emulation)
    pub media: u8,
    /// emulated BIOS drive (00h) or the CD drive number (no emulation)
    pub drive: u8,
    /// start of the boot image in 2048-byte CD sectors
    pub rba: u32,
    pub load_seg: u16,
    pub count: u16,
}

#[derive(Default)]
pub struct DiskState {
    last_cyl: [u32; 4],
    pub cd_emul: Option<CdEmul>,
    pub boot_drive: Option<u8>,
}

impl DiskState {
    pub fn on_reset(&mut self) {
        *self = DiskState::default();
    }
}

fn emul_geometry(media: u8) -> (u32, u32, u32) {
    match media {
        1 => (80, 2, 15),
        3 => (80, 2, 36),
        _ => (80, 2, 18),
    }
}

/// Translated (BIOS) geometry of an IDE disk: cylinders, heads, sectors.
pub fn bios_geometry(a: &AtaDisk) -> (u32, u32, u32) {
    let total = a.cyls * a.heads * a.spt;
    let spt = a.spt.max(1);
    let heads = if a.heads == 16 {
        crate::hostfs::bios_heads(total)
    } else {
        a.heads
    };
    let cyls = (total / (heads * spt)).clamp(1, 1024);
    (cyls, heads, spt)
}

fn hdd(bus: &mut Bus, unit: usize) -> Option<&mut AtaDisk> {
    if unit == 1 && !bus.dev.host_visible {
        return None;
    }
    bus.dev.ide[0].drives.get_mut(unit)?.as_mut()?.ata()
}

pub fn hdd_count(bus: &mut Bus) -> u8 {
    (0..2).filter(|&u| hdd(bus, u).is_some()).count() as u8
}

/// Fill the fixed disk parameter tables (INT 41h/46h) in the system ROM.
pub fn write_hdpt(bus: &mut Bus) {
    for (u, off) in hdpt_offsets().iter().enumerate() {
        let mut t = [0u8; 16];
        if let Some(a) = hdd(bus, u) {
            let (c, h, s) = bios_geometry(a);
            t[0..2].copy_from_slice(&(c as u16).to_le_bytes());
            t[2] = h as u8;
            t[5..7].copy_from_slice(&0xFFFFu16.to_le_bytes());
            t[8] = if h > 8 { 0x08 } else { 0 };
            t[12..14].copy_from_slice(&(c as u16).to_le_bytes());
            t[14] = s as u8;
        }
        let o = 0x10000 + *off as usize;
        bus.sysrom[o..o + 16].copy_from_slice(&t);
    }
}

fn set_status(c: &Cpu, bus: &mut Bus, drive: u8, st: u8) {
    if drive & 0x80 != 0 {
        set_bda8(c, bus, 0x74, st);
    } else {
        set_bda8(c, bus, 0x41, st);
    }
}

fn finish(c: &mut Cpu, bus: &mut Bus, drive: u8, st: u8, trace: bool) {
    if trace && st != 0 {
        eprintln!("int13   -> status {st:02X}");
    }
    set_hi(c, EAX, st);
    set_cf(c, st != 0);
    set_status(c, bus, drive, st);
}

enum Pace {
    /// still waiting for the operation's time
    Wait,
    /// the operation's time has passed: do it now
    Done,
    /// no operation pending: compute its time
    Fresh,
}

/// Authentic-speed pacing of a disk service.
fn pace(b: &mut Bios, c: &mut Cpu, n: u8, now: u64) -> Pace {
    match b.delayed {
        Some((s, t)) if s == n => {
            if now >= t {
                b.delayed = None;
                Pace::Done
            } else {
                b.wait(c, n, Some(t));
                Pace::Wait
            }
        }
        _ => Pace::Fresh,
    }
}

#[allow(clippy::too_many_arguments)]
fn floppy_time(
    b: &mut Bios,
    c: &Cpu,
    bus: &mut Bus,
    unit: usize,
    cyl: u32,
    sector: u32,
    count: u32,
    write: bool,
) -> u64 {
    let dist = (cyl as i64 - b.disk.last_cyl[unit] as i64).unsigned_abs() as u32;
    b.disk.last_cyl[unit] = cyl;
    let spt = bus.dev.floppy[unit]
        .as_ref()
        .map(|d| d.spt)
        .unwrap_or(18)
        .max(1);
    let motor_on = bda8(c, bus, 0x3F) & (1 << unit) != 0;
    let mo = (bda8(c, bus, 0x3F) & 0xF0) | (1 << unit) | if write { 0x80 } else { 0 };
    set_bda8(c, bus, 0x3F, mo);
    set_bda8(c, bus, 0x40, 37);
    bus.dev.fdc.dor = (bus.dev.fdc.dor & 0x0C) | (0x10 << unit) | unit as u8;
    let fx = &mut bus.dev.fx;
    fx.floppy_motor = true;
    fx.floppy_steps += dist;
    fx.floppy_reads += 1;
    fx.floppy_led = bus.dev.now + 300_000_000;
    if !bus.dev.fdc.authentic {
        return 0;
    }
    // 300 rpm: the requested sector passes the head at a time given by
    // the disk's rotation, so consecutive sectors read without waiting
    let rev: u64 = 200_000_000;
    let st = rev / spt as u64;
    let mut t = 0u64;
    if !motor_on {
        t += 500_000_000;
    }
    if dist > 0 {
        t += dist as u64 * 3_000_000 + 15_000_000;
    }
    let at = bus.dev.now + t;
    let under = ((at % rev) / st) as u32;
    let want = (sector.max(1) - 1) % spt;
    let wait = (want + spt - under) % spt;
    t += wait as u64 * st + count as u64 * st;
    if write {
        t += rev / 2;
    }
    t
}

fn hdd_time(b: &mut Bios, bus: &mut Bus, unit: usize, lba: u32, count: u32) -> u64 {
    let cyl = lba / (16 * 63);
    let dist = (cyl as i64 - b.disk.last_cyl[2 + unit] as i64).unsigned_abs() as u32;
    b.disk.last_cyl[2 + unit] = cyl;
    let now = bus.dev.now;
    let fx = &mut bus.dev.fx;
    fx.hdd_led = now + 60_000_000;
    if dist > 0 {
        fx.hdd_seeks += 1;
    }
    if unit == 1 || !bus.dev.ide[0].authentic {
        return 0;
    }
    let mut ms = 0.0;
    if dist > 0 {
        ms += 3.0 + 9.0 * ((dist as f64) / 520.0).sqrt() * 1.6;
    }
    // 5400 rpm: half a revolution, 3 MB/s
    ms += 5.5 + count as f64 * 0.17;
    (ms * 1_000_000.0) as u64
}

// ------------------------------------------------------------ CD access

fn cd_read(bus: &mut Bus, sector: u32, buf: &mut [u8]) -> bool {
    let Some(cd) = bus.dev.ide[1].cdrom() else {
        return false;
    };
    let Some(img) = cd.image.as_mut() else {
        return false;
    };
    let mut s = [0u8; 2048];
    for (i, chunk) in buf.chunks_mut(2048).enumerate() {
        if !img.read_data(sector + i as u32, &mut s) {
            return false;
        }
        chunk.copy_from_slice(&s[..chunk.len()]);
    }
    bus.dev.fx.cd_led = bus.dev.now + 100_000_000;
    true
}

/// Read 512-byte sectors of the emulated diskette from the CD.
fn emul_read(bus: &mut Bus, e: &CdEmul, lba: u32, buf: &mut [u8]) -> bool {
    let start = e.rba as u64 * 2048 + lba as u64 * 512;
    let first = (start / 2048) as u32;
    let skip = (start % 2048) as usize;
    let n = (skip + buf.len()).div_ceil(2048);
    let mut tmp = vec![0u8; n * 2048];
    if !cd_read(bus, first, &mut tmp) {
        return false;
    }
    buf.copy_from_slice(&tmp[skip..skip + buf.len()]);
    true
}

fn spec_packet(e: &CdEmul) -> [u8; 0x13] {
    let mut p = [0u8; 0x13];
    p[0] = 0x13;
    p[1] = e.media;
    p[2] = e.drive;
    p[3] = 0; // controller index
    p[4..8].copy_from_slice(&e.rba.to_le_bytes());
    p[8..10].copy_from_slice(&0u16.to_le_bytes()); // device: master
    p[0x0C..0x0E].copy_from_slice(&e.load_seg.to_le_bytes());
    p[0x0E..0x10].copy_from_slice(&e.count.to_le_bytes());
    let (cy, _h, s) = emul_geometry(e.media);
    p[0x10] = (cy - 1) as u8;
    p[0x11] = s as u8 | (((cy - 1) >> 2) & 0xC0) as u8;
    p[0x12] = 1;
    p
}

// ------------------------------------------------------------ INT 13h

pub fn int13(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, now: u64, n: u8) {
    let f = ah(c);
    let drive = dl(c);
    let trace = b.trace13;
    if trace {
        eprintln!(
            "int13 AX={:04X} BX={:04X} CX={:04X} DX={:04X} ES={:04X}",
            ax(c),
            bx(c),
            cx(c),
            dx(c),
            c.seg[ES].sel
        );
    }
    // El Torito services work for any drive number
    if f == 0x4B {
        match (al(c), b.disk.cd_emul) {
            (0 | 1, Some(e)) => {
                let a = seg_lin(c, DS, c.r[ESI] & 0xFFFF);
                wr_block(c, bus, a, &spec_packet(&e));
                if al(c) == 0 && e.media != 0 {
                    b.disk.cd_emul = None;
                }
                set_hi(c, EAX, 0);
                set_cf(c, false);
            }
            _ => {
                set_hi(c, EAX, 0x01);
                set_cf(c, true);
            }
        }
        return;
    }
    let emul = b.disk.cd_emul.filter(|e| e.media != 0);
    if drive & 0x80 == 0 {
        // diskette (drive 0 may be the emulated diskette of a boot CD)
        if let Some(e) = emul {
            if drive == 0 {
                return emul_floppy(b, c, bus, &e, trace);
            }
            if drive == 1 {
                set_lo(c, EDX, 0);
                return floppy(b, c, bus, now, n, 0, trace, 1);
            }
        }
        if drive > 1 {
            return finish(c, bus, drive, 0x01, trace);
        }
        return floppy(b, c, bus, now, n, drive as usize, trace, drive);
    }
    if drive == CD_DRIVE
        || b.disk
            .cd_emul
            .map(|e| e.media == 0 && e.drive == drive)
            .unwrap_or(false)
    {
        return cdrom(b, c, bus, trace);
    }
    hard_disk(b, c, bus, now, n, trace);
}

#[allow(clippy::too_many_arguments)]
fn floppy(
    b: &mut Bios,
    c: &mut Cpu,
    bus: &mut Bus,
    now: u64,
    n: u8,
    unit: usize,
    trace: bool,
    bios_drive: u8,
) {
    let f = ah(c);
    let drive = bios_drive;
    let present = bus.dev.floppy[unit].is_some();
    match f {
        0x00 => {
            b.disk.last_cyl[unit] = 0;
            bus.dev.fdc.pcn[unit] = 0;
            finish(c, bus, drive, 0, trace);
        }
        0x01 => {
            let st = bda8(c, bus, 0x41);
            set_hi(c, EAX, st);
            set_lo(c, EAX, st);
            set_cf(c, st != 0);
        }
        0x02..=0x05 => {
            if !present {
                if f != 0x05 {
                    set_lo(c, EAX, 0);
                }
                return finish(c, bus, drive, 0x80, trace);
            }
            if bus.dev.fdc.changed[unit] {
                bus.dev.fdc.changed[unit] = false;
                set_lo(c, EAX, 0);
                return finish(c, bus, drive, 0x06, trace);
            }
            let count = if f == 0x05 {
                bus.dev.floppy[unit].as_ref().map(|d| d.spt).unwrap_or(18)
            } else {
                al(c) as u32
            };
            let cyl = ch(c) as u32 | ((cl(c) as u32 & 0xC0) << 2);
            let sec = (cl(c) & 0x3F) as u32;
            let head = dh(c) as u32;
            let write = f == 0x03 || f == 0x05;
            match pace(b, c, n, now) {
                Pace::Wait => return,
                Pace::Done => {}
                Pace::Fresh => {
                    let t = floppy_time(b, c, bus, unit, cyl, sec, count, write);
                    if t > 0 {
                        b.delay(c, n, now, t);
                        return;
                    }
                }
            }
            bus.dev.fdc.pcn[unit] = cyl as u8;
            let d = bus.dev.floppy[unit].as_mut().unwrap();
            if f == 0x05 {
                if d.readonly {
                    return finish(c, bus, drive, 0x03, trace);
                }
                let spt = d.spt;
                if let Some(lba) = d.chs_to_lba(cyl, head, 1) {
                    let buf = vec![0xF6u8; spt as usize * 512];
                    d.write(lba, &buf);
                }
                return finish(c, bus, drive, 0, trace);
            }
            if count == 0 {
                return finish(c, bus, drive, 0x01, trace);
            }
            let Some(lba) = d.chs_to_lba(cyl, head, sec) else {
                set_lo(c, EAX, 0);
                return finish(c, bus, drive, 0x04, trace);
            };
            let total = d.sectors();
            let n_ok = count.min(total - lba);
            let ptr = seg_lin(c, ES, bx(c) as u32);
            let mut buf = vec![0u8; n_ok as usize * 512];
            let mut st = 0u8;
            match f {
                0x02 => {
                    if d.read(lba, &mut buf) {
                        wr_block(c, bus, ptr, &buf);
                    } else {
                        st = 0x04;
                    }
                }
                0x03 => {
                    if d.readonly {
                        st = 0x03;
                    } else {
                        rd_block(c, bus, ptr, &mut buf);
                        let d = bus.dev.floppy[unit].as_mut().unwrap();
                        if !d.write(lba, &buf) {
                            st = 0x04;
                        }
                    }
                }
                _ => {}
            }
            if st == 0 && n_ok < count {
                st = 0x04;
            }
            set_lo(
                c,
                EAX,
                if st == 0 || n_ok < count {
                    n_ok as u8
                } else {
                    0
                },
            );
            finish(c, bus, drive, st, trace);
        }
        0x08 => {
            let (cy, h, s) = match bus.dev.floppy[unit].as_ref() {
                Some(d) if d.spt == 9 => (80u16, 2u16, 9u16),
                _ => (80, 2, 18),
            };
            let t = if bus.dev.floppy[unit]
                .as_ref()
                .map(|d| d.spt == 9)
                .unwrap_or(false)
            {
                3
            } else {
                4
            };
            set_lo(c, EBX, t);
            set16(c, ECX, ((cy - 1) << 8) | s);
            set16(c, EDX, ((h - 1) << 8) | 1);
            c.set_sreg_real(ES, ROM_SEG);
            set16(c, EDI, OFF_FDPT);
            set16(c, EAX, 0);
            set_cf(c, false);
        }
        0x15 => {
            set_hi(c, EAX, 0x02);
            set_cf(c, false);
        }
        0x16 => {
            if bus.dev.fdc.changed[unit] || !present {
                if present {
                    bus.dev.fdc.changed[unit] = false;
                }
                set_hi(c, EAX, 0x06);
                set_cf(c, true);
            } else {
                set_hi(c, EAX, 0);
                set_cf(c, false);
            }
        }
        0x17 => finish(c, bus, drive, 0, trace),
        0x18 => {
            c.set_sreg_real(ES, ROM_SEG);
            set16(c, EDI, OFF_FDPT);
            if present {
                finish(c, bus, drive, 0, trace)
            } else {
                finish(c, bus, drive, 0x80, trace)
            }
        }
        _ => finish(c, bus, drive, 0x01, trace),
    }
}

fn emul_floppy(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, e: &CdEmul, trace: bool) {
    let _ = b;
    let f = ah(c);
    let (cyls, heads, spt) = emul_geometry(e.media);
    match f {
        0x00 => finish(c, bus, 0, 0, trace),
        0x01 => {
            let st = bda8(c, bus, 0x41);
            set_hi(c, EAX, st);
            set_cf(c, st != 0);
        }
        0x02 | 0x04 => {
            let count = al(c) as u32;
            let cyl = ch(c) as u32 | ((cl(c) as u32 & 0xC0) << 2);
            let sec = (cl(c) & 0x3F) as u32;
            let head = dh(c) as u32;
            if sec == 0 || sec > spt || head >= heads || cyl >= cyls {
                set_lo(c, EAX, 0);
                return finish(c, bus, 0, 0x04, trace);
            }
            let lba = (cyl * heads + head) * spt + sec - 1;
            if f == 0x02 {
                let mut buf = vec![0u8; count as usize * 512];
                if !emul_read(bus, e, lba, &mut buf) {
                    set_lo(c, EAX, 0);
                    return finish(c, bus, 0, 0x04, trace);
                }
                let ptr = seg_lin(c, ES, bx(c) as u32);
                wr_block(c, bus, ptr, &buf);
            }
            set_lo(c, EAX, count as u8);
            finish(c, bus, 0, 0, trace);
        }
        0x03 | 0x05 => finish(c, bus, 0, 0x03, trace),
        0x08 => {
            set_lo(c, EBX, e.media.max(1) + if e.media == 3 { 2 } else { 2 });
            set16(c, ECX, (((cyls - 1) as u16) << 8) | spt as u16);
            set16(c, EDX, (((heads - 1) as u16) << 8) | 1);
            c.set_sreg_real(ES, ROM_SEG);
            set16(c, EDI, OFF_FDPT);
            set16(c, EAX, 0);
            set_cf(c, false);
        }
        0x15 => {
            set_hi(c, EAX, 0x02);
            set_cf(c, false);
        }
        0x16 => {
            set_hi(c, EAX, 0);
            set_cf(c, false);
        }
        _ => finish(c, bus, 0, 0, trace),
    }
}

fn cdrom(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, trace: bool) {
    let _ = b;
    let drive = dl(c);
    match ah(c) {
        0x00 | 0x0D | 0x10 => finish(c, bus, drive, 0, trace),
        0x01 => {
            let st = bda8(c, bus, 0x74);
            set_hi(c, EAX, st);
            set_cf(c, st != 0);
        }
        0x41 => {
            if bx(c) == 0x55AA {
                set16(c, EBX, 0xAA55);
                set_hi(c, EAX, 0x21);
                set16(c, ECX, 0x0001);
                set_cf(c, false);
            } else {
                finish(c, bus, drive, 0x01, trace);
            }
        }
        0x42 => {
            let pk = seg_lin(c, DS, c.r[ESI] & 0xFFFF);
            let count = rd16(c, bus, pk + 2) as u32;
            let off = rd16(c, bus, pk + 4) as u32;
            let seg = rd16(c, bus, pk + 6) as u32;
            let lba = rd32(c, bus, pk + 8);
            let mut buf = vec![0u8; count as usize * 2048];
            if !cd_read(bus, lba, &mut buf) {
                wr16(c, bus, pk + 2, 0);
                return finish(c, bus, drive, 0x0C, trace);
            }
            wr_block(c, bus, (seg << 4) + off, &buf);
            finish(c, bus, drive, 0, trace);
        }
        0x43 => finish(c, bus, drive, 0x03, trace),
        0x44 | 0x47 => finish(c, bus, drive, 0, trace),
        0x48 => {
            let a = seg_lin(c, DS, c.r[ESI] & 0xFFFF);
            let mut p = [0u8; 0x1A];
            p[0] = 0x1A;
            p[2..4].copy_from_slice(&0x0074u16.to_le_bytes());
            p[0x10..0x18].copy_from_slice(&u64::MAX.to_le_bytes());
            p[0x18..0x1A].copy_from_slice(&2048u16.to_le_bytes());
            wr_block(c, bus, a, &p);
            finish(c, bus, drive, 0, trace);
        }
        0x08 => finish(c, bus, drive, 0x01, trace),
        0x15 => {
            set_hi(c, EAX, 0x02);
            set_cf(c, false);
        }
        _ => finish(c, bus, drive, 0x01, trace),
    }
}

fn hard_disk(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, now: u64, n: u8, trace: bool) {
    let f = ah(c);
    let drive = dl(c);
    let unit = (drive & 0x7F) as usize;
    let present = unit < 2 && hdd(bus, unit).is_some();
    if !present {
        if f == 0x15 {
            set_hi(c, EAX, 0);
            set_cf(c, false);
            return;
        }
        if f == 0x08 {
            set16(c, EDX, hdd_count(bus) as u16);
        }
        return finish(c, bus, drive, if f == 0x41 { 0x01 } else { 0x01 }, trace);
    }
    let (cyls, heads, spt) = bios_geometry(hdd(bus, unit).unwrap());
    let total = {
        let a = hdd(bus, unit).unwrap();
        a.disk.sectors()
    };
    match f {
        0x00 | 0x0D | 0x09 | 0x10 | 0x11 | 0x14 | 0x0C | 0x47 => finish(c, bus, drive, 0, trace),
        0x01 => {
            let st = bda8(c, bus, 0x74);
            set_hi(c, EAX, st);
            set_lo(c, EAX, st);
            set_cf(c, st != 0);
        }
        0x02 | 0x03 | 0x04 | 0x42 | 0x43 | 0x44 => {
            // decode the request
            let (lba, count, ptr, ext) = if f >= 0x42 {
                let pk = seg_lin(c, DS, c.r[ESI] & 0xFFFF);
                let size = rd8(c, bus, pk);
                let count = rd16(c, bus, pk + 2) as u32;
                let off = rd16(c, bus, pk + 4) as u32;
                let seg = rd16(c, bus, pk + 6) as u32;
                let mut ptr = (seg << 4) + off;
                if size >= 0x18 && off == 0xFFFF && seg == 0xFFFF {
                    ptr = rd32(c, bus, pk + 0x10);
                }
                let lba = rd32(c, bus, pk + 8);
                let hi = rd32(c, bus, pk + 12);
                let lba = if hi != 0 { u32::MAX } else { lba };
                // V86: the buffer address is a real-mode address
                (lba, count, ptr, Some(pk))
            } else {
                let count = al(c) as u32;
                let cyl = ch(c) as u32 | ((cl(c) as u32 & 0xC0) << 2);
                let sec = (cl(c) & 0x3F) as u32;
                let head = dh(c) as u32;
                if sec == 0 || sec > spt || head >= heads || cyl >= cyls {
                    set_lo(c, EAX, 0);
                    return finish(c, bus, drive, 0x04, trace);
                }
                (
                    (cyl * heads + head) * spt + sec - 1,
                    count,
                    seg_lin(c, ES, bx(c) as u32),
                    None,
                )
            };
            if count == 0 && ext.is_none() {
                return finish(c, bus, drive, 0x01, trace);
            }
            if lba >= total {
                if let Some(pk) = ext {
                    wr16(c, bus, pk + 2, 0);
                } else {
                    set_lo(c, EAX, 0);
                }
                return finish(c, bus, drive, 0x04, trace);
            }
            let n_ok = count.min(total - lba);
            match pace(b, c, n, now) {
                Pace::Wait => return,
                Pace::Done => {}
                Pace::Fresh => {
                    let t = hdd_time(b, bus, unit, lba, n_ok);
                    if t > 0 {
                        b.delay(c, n, now, t);
                        return;
                    }
                }
            }
            let mut st = 0u8;
            let mut buf = vec![0u8; n_ok as usize * 512];
            match f {
                0x02 | 0x42 => {
                    let a = hdd(bus, unit).unwrap();
                    if a.disk.read(lba, &mut buf) {
                        wr_block(c, bus, ptr, &buf);
                    } else {
                        st = 0x04;
                    }
                }
                0x03 | 0x43 => {
                    rd_block(c, bus, ptr, &mut buf);
                    let a = hdd(bus, unit).unwrap();
                    if a.disk.readonly {
                        st = 0x03;
                    } else if !a.disk.write(lba, &buf) {
                        st = 0x04;
                    } else if unit == 1 || a.disk.track_writes {
                        bus.dev.ide[0].disk_written = true;
                    }
                }
                _ => {}
            }
            if st == 0 && n_ok < count {
                st = 0x04;
            }
            match ext {
                Some(pk) => wr16(c, bus, pk + 2, if st == 0 { n_ok as u16 } else { 0 }),
                None => set_lo(
                    c,
                    EAX,
                    if st == 0 || n_ok < count {
                        n_ok as u8
                    } else {
                        0
                    },
                ),
            }
            finish(c, bus, drive, st, trace);
        }
        0x05 => finish(c, bus, drive, 0, trace),
        0x08 => {
            let maxc = (cyls - 1).min(1023);
            let cnt = hdd_count(bus) as u16;
            set16(
                c,
                ECX,
                (((maxc & 0xFF) as u16) << 8) | (((maxc >> 2) & 0xC0) as u16) | (spt as u16 & 0x3F),
            );
            set16(c, EDX, (((heads - 1) as u16) << 8) | cnt);
            set_lo(c, EAX, 0);
            finish(c, bus, drive, 0, trace);
        }
        0x0A | 0x0B => finish(c, bus, drive, 0x01, trace),
        0x15 => {
            let s = cyls * heads * spt;
            set16(c, ECX, (s >> 16) as u16);
            set16(c, EDX, s as u16);
            set_hi(c, EAX, 3);
            set_cf(c, false);
        }
        0x41 => {
            if bx(c) == 0x55AA {
                set16(c, EBX, 0xAA55);
                set_hi(c, EAX, 0x21);
                set16(c, ECX, 0x0001);
                set_cf(c, false);
            } else {
                finish(c, bus, drive, 0x01, trace);
            }
        }
        0x48 => {
            let a = seg_lin(c, DS, c.r[ESI] & 0xFFFF);
            let size = rd16(c, bus, a);
            let mut p = [0u8; 0x1E];
            let len = if size >= 0x1E { 0x1E } else { 0x1A };
            p[0..2].copy_from_slice(&(len as u16).to_le_bytes());
            p[2..4].copy_from_slice(&0x0002u16.to_le_bytes()); // CHS info valid
            p[4..8].copy_from_slice(&cyls.to_le_bytes());
            p[8..12].copy_from_slice(&heads.to_le_bytes());
            p[12..16].copy_from_slice(&spt.to_le_bytes());
            p[16..24].copy_from_slice(&(total as u64).to_le_bytes());
            p[24..26].copy_from_slice(&512u16.to_le_bytes());
            if len == 0x1E {
                p[26..30].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
            }
            wr_block(c, bus, a, &p[..len]);
            finish(c, bus, drive, 0, trace);
        }
        _ => finish(c, bus, drive, 0x01, trace),
    }
}

// ------------------------------------------------------------ boot

/// Try El Torito boot. Returns the boot sector load (segment, bytes,
/// drive) on success.
fn eltorito(b: &mut Bios, bus: &mut Bus) -> Option<(u16, Vec<u8>, u8)> {
    let mut s = [0u8; 2048];
    if !cd_read(bus, 17, &mut s) {
        return None;
    }
    if s[0] != 0 || &s[1..6] != b"CD001" || &s[7..30] != b"EL TORITO SPECIFICATION" {
        return None;
    }
    let cat = u32::from_le_bytes(s[0x47..0x4B].try_into().unwrap());
    if !cd_read(bus, cat, &mut s) {
        return None;
    }
    if s[0] != 1 || s[30] != 0x55 || s[31] != 0xAA {
        return None;
    }
    let e = &s[32..64];
    if e[0] != 0x88 {
        return None;
    }
    let media = e[1] & 0x0F;
    let mut load_seg = u16::from_le_bytes([e[2], e[3]]);
    if load_seg == 0 {
        load_seg = 0x07C0;
    }
    let count = u16::from_le_bytes([e[6], e[7]]);
    let rba = u32::from_le_bytes(e[8..12].try_into().unwrap());
    match media {
        0 => {
            let bytes = count.max(1) as usize * 512;
            let mut buf = vec![0u8; bytes.div_ceil(2048) * 2048];
            if !cd_read(bus, rba, &mut buf) {
                return None;
            }
            buf.truncate(bytes);
            b.disk.cd_emul = Some(CdEmul {
                media: 0,
                drive: CD_DRIVE,
                rba,
                load_seg,
                count,
            });
            Some((load_seg, buf, CD_DRIVE))
        }
        1..=3 => {
            let em = CdEmul {
                media,
                drive: 0,
                rba,
                load_seg,
                count: 1,
            };
            let mut buf = vec![0u8; 512];
            if !emul_read(bus, &em, 0, &mut buf) {
                return None;
            }
            b.disk.cd_emul = Some(em);
            Some((load_seg, buf, 0))
        }
        _ => None,
    }
}

/// INT 19h: bootstrap loader following the boot order.
pub fn int19(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, _now: u64) {
    let order: &[u8] = match b
        .boot_override
        .unwrap_or(bus.dev.cmos.ram[crate::dev::cmos::OPT_BOOT])
    {
        1 => &[1, 0, 2],
        2 => &[2, 1, 0],
        3 => &[1],
        4 => &[0],
        5 => &[2],
        _ => &[0, 1, 2],
    };
    let mut found: Option<(u16, Vec<u8>, u8)> = None;
    for &dev in order {
        match dev {
            0 => {
                if let Some(d) = bus.dev.floppy[0].as_mut() {
                    let mut s = vec![0u8; 512];
                    if d.read(0, &mut s) {
                        bus.dev.fdc.changed[0] = false;
                        bus.dev.fx.floppy_motor = true;
                        bus.dev.fx.floppy_steps += 1;
                        bus.dev.fx.floppy_led = bus.dev.now + 400_000_000;
                        set_bda8(c, bus, 0x40, 37);
                        set_bda8(c, bus, 0x3F, 1);
                        found = Some((0x07C0, s, 0x00));
                    }
                }
            }
            1 => {
                if let Some(a) = hdd(bus, 0) {
                    let mut s = vec![0u8; 512];
                    if a.disk.read(0, &mut s) && s[510] == 0x55 && s[511] == 0xAA {
                        bus.dev.fx.hdd_led = bus.dev.now + 60_000_000;
                        found = Some((0x07C0, s, 0x80));
                    }
                }
            }
            _ => {
                if let Some(x) = eltorito(b, bus) {
                    found = Some(x);
                }
            }
        }
        if found.is_some() {
            break;
        }
    }
    let Some((seg, data, drive)) = found else {
        post::no_boot_device(b, c, bus);
        return;
    };
    b.disk.boot_drive = Some(drive);
    b.booted = true;
    let base = (seg as u32) << 4;
    wr_block(c, bus, base, &data);
    for r in [EAX, EBX, ECX, ESI, EDI, EBP] {
        c.r[r] = 0;
    }
    c.r[EDX] = drive as u32;
    c.r[ESP] = 0x7C00;
    c.set_sreg_real(SS, 0);
    c.set_sreg_real(DS, 0);
    c.set_sreg_real(ES, 0);
    if drive == CD_DRIVE {
        c.set_sreg_real(CS, seg);
        c.eip = 0;
    } else {
        c.set_sreg_real(CS, 0);
        c.eip = 0x7C00;
    }
    c.eflags |= IF;
    if b.trace13 {
        eprintln!("int19: booting from drive {drive:02X}");
    }
}
