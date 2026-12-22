//! IDE (ATA) controller with hard disks and an ATAPI CD-ROM drive.
//!
//! The primary channel (1F0h-1F7h, 3F6h, IRQ 14) holds the hard disk C: as
//! master and the host folder drive as slave. The secondary channel
//! (170h-177h, 376h, IRQ 15) holds the ATAPI CD-ROM as master. Transfers are
//! PIO only, as on an ISA controller of the time. Timing (seek, transfer,
//! spin-up) runs on emulated time; "authentic speed" uses period-correct
//! figures, otherwise operations finish after a few microseconds.

use super::cdimage::{CdImage, TrackKind};
use crate::disk::Disk;

pub const ST_ERR: u8 = 0x01;
pub const ST_DRQ: u8 = 0x08;
pub const ST_DSC: u8 = 0x10;
pub const ST_DRDY: u8 = 0x40;
pub const ST_BSY: u8 = 0x80;

const US: u64 = 1000;
const MS: u64 = 1_000_000;

fn put_string(id: &mut [u16], word: usize, len_words: usize, s: &str) {
    let mut b = s.as_bytes().to_vec();
    b.resize(len_words * 2, b' ');
    for i in 0..len_words {
        id[word + i] = (b[i * 2] as u16) << 8 | b[i * 2 + 1] as u16;
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn lba_to_msf(lba: u32) -> (u8, u8, u8) {
    let a = lba + 150;
    ((a / 4500) as u8, (a / 75 % 60) as u8, (a % 75) as u8)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Idle,
    /// busy, then deliver the next block of a sector read
    AtaRead,
    /// waiting for the host to fill the buffer
    AtaWriteData,
    /// busy writing the buffer to disk
    AtaWriteBusy,
    /// data of an IDENTIFY or other one-block command ready after busy
    PioIn,
    /// waiting for the 12-byte packet
    Packet,
    /// busy executing a packet command
    PacketBusy,
    /// packet data in transfer
    PacketData,
    /// packet command parameter data from the host (MODE SELECT)
    PacketOut,
    /// busy, then complete with status only
    Complete,
}

#[derive(Default)]
pub struct Sense {
    key: u8,
    asc: u8,
    ascq: u8,
}

pub struct AtaDisk {
    pub disk: Disk,
    pub cyls: u32,
    pub heads: u32,
    pub spt: u32,
    // current translation set by INITIALIZE DEVICE PARAMETERS
    cur_heads: u32,
    cur_spt: u32,
    multiple: u32,
    pub model: String,
    last_lba: u32,
}

pub struct Atapi {
    pub image: Option<CdImage>,
    pub tray_open: bool,
    locked: bool,
    sense: Sense,
    unit_attention: bool,
    media_event: u8,
    spinning: bool,
    last_lba: u32,
    // audio playback
    pub audio_status: u8,
    play_pos: u32,
    play_end: u32,
    frame: Vec<u8>,
    frame_pos: usize,
    pub volume: [u8; 2],
    /// eject button pressed on the front panel (for the frontend)
    pub tray_changed: bool,
}

pub enum DevKind {
    Ata(Box<AtaDisk>),
    Atapi(Box<Atapi>),
}

pub struct Drive {
    pub kind: DevKind,
    status: u8,
    error: u8,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    /// bytes left in the current ATAPI DRQ block
    drq_left: usize,
    phase: Phase,
    busy_until: u64,
    // sector transfer state
    lba: u32,
    remaining: u32,
    block: u32,
    // packet command state
    packet: [u8; 12],
    byte_limit: usize,
    read_sector_size: usize,
    read_flags: u8,
    /// set while the drive is doing something (HDD/CD LED)
    pub activity: bool,
    pub seeks: u32,
}

impl Drive {
    pub fn new_ata(disk: Disk, model: &str) -> Drive {
        let (cyls, heads, spt) = (disk.cyls, disk.heads, disk.spt);
        let ata = AtaDisk {
            disk,
            cyls,
            heads,
            spt,
            cur_heads: heads,
            cur_spt: spt,
            multiple: 0,
            model: model.to_string(),
            last_lba: 0,
        };
        Drive::with(DevKind::Ata(Box::new(ata)))
    }

    pub fn new_atapi() -> Drive {
        let a = Atapi {
            image: None,
            tray_open: false,
            locked: false,
            sense: Sense::default(),
            unit_attention: false,
            media_event: 0,
            spinning: false,
            last_lba: 0,
            audio_status: 0x15,
            play_pos: 0,
            play_end: 0,
            frame: vec![0; 2352],
            frame_pos: 2352,
            volume: [0xFF, 0xFF],
            tray_changed: false,
        };
        Drive::with(DevKind::Atapi(Box::new(a)))
    }

    fn with(kind: DevKind) -> Drive {
        let mut d = Drive {
            kind,
            status: ST_DRDY | ST_DSC,
            error: 1,
            buf: vec![0; 65536 + 4096],
            pos: 0,
            end: 0,
            drq_left: 0,
            phase: Phase::Idle,
            busy_until: 0,
            lba: 0,
            remaining: 0,
            block: 1,
            packet: [0; 12],
            byte_limit: 0,
            read_sector_size: 2048,
            read_flags: 0,
            activity: false,
            seeks: 0,
        };
        if matches!(d.kind, DevKind::Atapi(_)) {
            d.status = 0;
        }
        d
    }

    pub fn is_atapi(&self) -> bool {
        matches!(self.kind, DevKind::Atapi(_))
    }

    pub fn ata(&mut self) -> Option<&mut AtaDisk> {
        match &mut self.kind {
            DevKind::Ata(a) => Some(a),
            _ => None,
        }
    }

    pub fn atapi(&mut self) -> Option<&mut Atapi> {
        match &mut self.kind {
            DevKind::Atapi(a) => Some(a),
            _ => None,
        }
    }
}

impl Atapi {
    pub fn insert(&mut self, img: CdImage) {
        self.image = Some(img);
        self.tray_open = false;
        self.unit_attention = true;
        self.media_event = 2;
        self.spinning = false;
        self.audio_status = 0x15;
    }

    pub fn eject(&mut self) {
        self.image = None;
        self.tray_open = true;
        self.unit_attention = true;
        self.media_event = 3;
        self.audio_status = 0x15;
        self.tray_changed = true;
    }

    pub fn close_tray(&mut self) {
        self.tray_open = false;
        self.tray_changed = true;
    }

    /// Next stereo sample of CD audio at 44.1 kHz.
    pub fn audio_sample(&mut self) -> (i16, i16) {
        if self.audio_status != 0x11 {
            return (0, 0);
        }
        if self.frame_pos >= 2352 {
            if self.play_pos >= self.play_end {
                self.audio_status = 0x13;
                return (0, 0);
            }
            let ok = match self.image.as_mut() {
                Some(img) => {
                    img.track_at(self.play_pos)
                        .is_some_and(|t| t.kind == TrackKind::Audio)
                        && img.read_raw(self.play_pos, &mut self.frame)
                }
                None => false,
            };
            if !ok {
                self.frame.fill(0);
            }
            self.play_pos += 1;
            self.frame_pos = 0;
        }
        let f = &self.frame[self.frame_pos..self.frame_pos + 4];
        self.frame_pos += 4;
        let l = i16::from_le_bytes([f[0], f[1]]) as i32 * self.volume[0] as i32 / 255;
        let r = i16::from_le_bytes([f[2], f[3]]) as i32 * self.volume[1] as i32 / 255;
        (l as i16, r as i16)
    }

    fn set_sense(&mut self, key: u8, asc: u8, ascq: u8) {
        self.sense = Sense { key, asc, ascq };
    }
}

pub struct Channel {
    pub drives: [Option<Drive>; 2],
    sel: usize,
    feature: u8,
    count: u8,
    sector: u8,
    cyl: u16,
    head: u8,
    hob: [u8; 4],
    devctl: u8,
    pub irq: bool,
    pub now: u64,
    pub authentic: bool,
    pub trace: bool,
    /// a sector of the hard disk was written (host drive write-back)
    pub disk_written: bool,
}

impl Channel {
    pub fn new() -> Channel {
        Channel {
            drives: [None, None],
            sel: 0,
            feature: 0,
            count: 1,
            sector: 1,
            cyl: 0,
            head: 0,
            hob: [0; 4],
            devctl: 0,
            irq: false,
            now: 0,
            authentic: false,
            trace: std::env::var_os("PC5X86_TRACE_ATAPI").is_some(),
            disk_written: false,
        }
    }

    pub fn reset(&mut self) {
        self.devctl = 0;
        self.sel = 0;
        self.irq = false;
        for i in 0..2 {
            self.reset_drive(i);
        }
    }

    fn reset_drive(&mut self, i: usize) {
        let atapi = self.drives[i].as_ref().is_some_and(|d| d.is_atapi());
        if let Some(d) = self.drives[i].as_mut() {
            d.phase = Phase::Idle;
            d.error = 1;
            d.pos = 0;
            d.end = 0;
            d.status = if atapi { 0 } else { ST_DRDY | ST_DSC };
            if let Some(a) = d.ata() {
                a.cur_heads = a.heads;
                a.cur_spt = a.spt;
            }
        }
        self.signature(atapi);
    }

    fn signature(&mut self, atapi: bool) {
        self.count = 1;
        self.sector = 1;
        self.cyl = if atapi { 0xEB14 } else { 0 };
        self.head = 0;
    }

    fn cur(&mut self) -> Option<&mut Drive> {
        self.drives[self.sel].as_mut()
    }

    fn delay(&self, authentic_ns: u64) -> u64 {
        if self.authentic { authentic_ns } else { 5 * US }
    }

    fn raise(&mut self) {
        if self.devctl & 2 == 0 {
            self.irq = true;
        }
    }

    // ------------------------------------------------------------ registers
    pub fn read(&mut self, reg: u16) -> u8 {
        match reg {
            0 => self.data_read() as u8,
            1 => self.cur().map(|d| d.error).unwrap_or(0),
            2 => self.count,
            3 => self.sector,
            4 => self.cyl as u8,
            5 => (self.cyl >> 8) as u8,
            6 => self.head | 0xA0,
            7 => self.status(),
            _ => 0xFF,
        }
    }

    pub fn status(&mut self) -> u8 {
        let now = self.now;
        let other = self.drives[self.sel ^ 1].is_some();
        match self.cur() {
            Some(d) => {
                if d.busy_until > now && d.status & ST_BSY != 0 {
                    return ST_BSY;
                }
                d.status
            }
            None => {
                if other {
                    0
                } else {
                    0xFF
                }
            }
        }
    }

    pub fn alt_status(&mut self) -> u8 {
        self.status()
    }

    pub fn write(&mut self, reg: u16, v: u8) {
        match reg {
            0 => self.data_write(v as u16),
            1 => self.feature = v,
            2 => {
                self.hob[0] = self.count;
                self.count = v
            }
            3 => {
                self.hob[1] = self.sector;
                self.sector = v
            }
            4 => self.cyl = (self.cyl & 0xFF00) | v as u16,
            5 => self.cyl = (self.cyl & 0x00FF) | (v as u16) << 8,
            6 => {
                self.head = v & 0x5F;
                self.sel = ((v >> 4) & 1) as usize;
            }
            7 => self.command(v),
            _ => {}
        }
    }

    pub fn write_devctl(&mut self, v: u8) {
        let old = self.devctl;
        self.devctl = v;
        if old & 4 != 0 && v & 4 == 0 {
            // end of software reset
            for i in 0..2 {
                self.reset_drive(i);
            }
            let atapi0 = self.drives[0].as_ref().is_some_and(|d| d.is_atapi());
            self.signature(atapi0);
            self.sel = 0;
        } else if v & 4 != 0
            && let Some(d) = self.drives[0].as_mut()
        {
            d.status = ST_BSY;
            d.busy_until = 0;
        }
    }

    pub fn data_read(&mut self) -> u16 {
        let Some(d) = self.drives[self.sel].as_mut() else {
            return 0xFFFF;
        };
        if d.status & ST_DRQ == 0 || d.pos >= d.end {
            return 0xFFFF;
        }
        let v = u16::from_le_bytes([d.buf[d.pos], d.buf[d.pos + 1]]);
        d.pos += 2;
        if d.drq_left > 0 {
            d.drq_left = d.drq_left.saturating_sub(2);
        }
        let done_block = d.pos >= d.end || (d.phase == Phase::PacketData && d.drq_left == 0);
        if done_block {
            self.read_block_done();
        }
        v
    }

    pub fn data_write(&mut self, v: u16) {
        let Some(d) = self.drives[self.sel].as_mut() else {
            return;
        };
        if d.status & ST_DRQ == 0 || d.pos >= d.end {
            return;
        }
        d.buf[d.pos..d.pos + 2].copy_from_slice(&v.to_le_bytes());
        d.pos += 2;
        if d.pos >= d.end {
            self.write_block_done();
        }
    }

    /// Fast path for REP INSW/OUTSW: number of words left in the block.
    pub fn words_ready(&self) -> usize {
        match &self.drives[self.sel] {
            Some(d) if d.status & ST_DRQ != 0 => {
                let n = (d.end - d.pos) / 2;
                if d.phase == Phase::PacketData {
                    n.min(d.drq_left / 2)
                } else {
                    n
                }
            }
            _ => 0,
        }
    }

    // ------------------------------------------------------------ commands
    fn chs_lba(&mut self) -> Option<u32> {
        let (count, sector, cyl, head) = (self.count, self.sector, self.cyl, self.head);
        let d = self.drives[self.sel].as_mut()?;
        let a = d.ata()?;
        if head & 0x40 != 0 {
            return Some((head as u32 & 0x0F) << 24 | (cyl as u32) << 8 | sector as u32);
        }
        let _ = count;
        if sector == 0 || sector as u32 > a.cur_spt || (head & 15) as u32 >= a.cur_heads {
            return None;
        }
        Some((cyl as u32 * a.cur_heads + (head & 15) as u32) * a.cur_spt + sector as u32 - 1)
    }

    fn set_address(&mut self, lba: u32) {
        let sel = self.sel;
        let lba_mode = self.head & 0x40 != 0;
        let Some(a) = self.drives[sel].as_mut().and_then(|d| d.ata()) else {
            return;
        };
        if lba_mode {
            self.sector = lba as u8;
            self.cyl = (lba >> 8) as u16;
            self.head = (self.head & 0xF0) | ((lba >> 24) as u8 & 15);
        } else {
            let (h, s) = (a.cur_heads.max(1), a.cur_spt.max(1));
            let c = lba / (h * s);
            let r = lba % (h * s);
            self.cyl = c as u16;
            self.head = (self.head & 0xF0) | (r / s) as u8;
            self.sector = (r % s + 1) as u8;
        }
    }

    fn abort(&mut self) {
        if let Some(d) = self.cur() {
            d.status = ST_DRDY | ST_DSC | ST_ERR;
            d.error = 0x04;
            d.phase = Phase::Idle;
        }
        self.raise();
    }

    fn command(&mut self, cmd: u8) {
        if self.drives[self.sel].is_none() {
            return;
        }
        if self.trace {
            eprintln!("ide: drive {} command {cmd:02X}", self.sel);
        }
        let atapi = self.drives[self.sel].as_ref().is_some_and(|d| d.is_atapi());
        if atapi {
            return self.atapi_command(cmd);
        }
        let now = self.now;
        match cmd {
            0xEC => {
                let id = self.identify_ata();
                let d = self.cur().unwrap();
                for (i, w) in id.iter().enumerate() {
                    d.buf[i * 2..i * 2 + 2].copy_from_slice(&w.to_le_bytes());
                }
                d.pos = 0;
                d.end = 512;
                d.phase = Phase::PioIn;
                d.status = ST_BSY;
                d.busy_until = now + 20 * US;
            }
            0x20 | 0x21 | 0x24 | 0xC4 | 0x29 | 0x30 | 0x31 | 0x34 | 0xC5 | 0x39 | 0x40 | 0x41
            | 0x42 => {
                let ext = matches!(cmd, 0x24 | 0x29 | 0x34 | 0x39 | 0x42);
                let lba = if ext {
                    (self.hob[1] as u32) << 24 | (self.cyl as u32) << 8 | self.sector as u32
                } else {
                    match self.chs_lba() {
                        Some(l) => l,
                        None => return self.id_not_found(),
                    }
                };
                let count = if ext {
                    let c = (self.hob[0] as u32) << 8 | self.count as u32;
                    if c == 0 { 65536 } else { c }
                } else if self.count == 0 {
                    256
                } else {
                    self.count as u32
                };
                let delay_auth;
                {
                    let d = self.drives[self.sel].as_mut().unwrap();
                    let a = d.ata().unwrap();
                    let total = a.disk.sectors();
                    if lba >= total || lba + count > total {
                        return self.id_not_found();
                    }
                    let mult = a.multiple.max(1);
                    let dist = (lba as i64 - a.last_lba as i64).unsigned_abs();
                    delay_auth = if dist < 64 {
                        200 * US
                    } else {
                        2 * MS + dist * 18 * MS / total.max(1) as u64
                    };
                    a.last_lba = lba + count;
                    d.block = if matches!(cmd, 0xC4 | 0x29 | 0xC5 | 0x39) {
                        mult
                    } else {
                        1
                    };
                    d.lba = lba;
                    d.remaining = count;
                    d.activity = true;
                    d.seeks += (dist >= 64) as u32;
                }
                let dl = self.delay(delay_auth);
                let d = self.drives[self.sel].as_mut().unwrap();
                match cmd {
                    0x30 | 0x31 | 0x34 | 0xC5 | 0x39 => {
                        let n = d.block.min(d.remaining) as usize;
                        d.pos = 0;
                        d.end = n * 512;
                        d.phase = Phase::AtaWriteData;
                        d.status = ST_DRDY | ST_DSC | ST_DRQ;
                    }
                    0x40 | 0x41 | 0x42 => {
                        d.phase = Phase::Complete;
                        d.status = ST_BSY;
                        d.busy_until = now + dl;
                    }
                    _ => {
                        d.phase = Phase::AtaRead;
                        d.status = ST_BSY;
                        d.busy_until = now + dl;
                    }
                }
            }
            0xC6 => {
                let n = self.count as u32;
                let d = self.cur().unwrap();
                if n == 0 || n > 16 || !n.is_power_of_two() {
                    return self.abort();
                }
                d.ata().unwrap().multiple = n;
                self.complete_now();
            }
            0x91 => {
                let (h, s) = ((self.head & 15) as u32 + 1, self.count as u32);
                if let Some(a) = self.cur().and_then(|d| d.ata()) {
                    a.cur_heads = h;
                    a.cur_spt = s.max(1);
                }
                self.complete_now();
            }
            0x10..=0x1F | 0x70..=0x7F => {
                let dl = self.delay(10 * MS);
                let d = self.cur().unwrap();
                d.phase = Phase::Complete;
                d.status = ST_BSY;
                d.busy_until = now + dl;
            }
            0x90 => {
                // execute device diagnostic
                self.sel = 0;
                for i in 0..2 {
                    if let Some(d) = self.drives[i].as_mut() {
                        d.error = 1;
                    }
                }
                let atapi0 = self.drives[0].as_ref().is_some_and(|d| d.is_atapi());
                self.signature(atapi0);
                self.complete_now();
            }
            0xEF
            | 0xE0..=0xE3
            | 0xE5
            | 0xE6
            | 0xE7
            | 0xEA
            | 0x94..=0x99
            | 0x08
            | 0xDA
            | 0xDE
            | 0xDF => {
                if cmd == 0xE5 || cmd == 0x98 {
                    self.count = 0xFF;
                }
                self.complete_now();
            }
            0xF8 => {
                // read native max address
                let n = self
                    .cur()
                    .and_then(|d| d.ata())
                    .map(|a| a.disk.sectors())
                    .unwrap_or(1)
                    - 1;
                self.head = (self.head & 0xF0) | ((n >> 24) as u8 & 15);
                self.cyl = (n >> 8) as u16;
                self.sector = n as u8;
                self.complete_now();
            }
            _ => self.abort(),
        }
    }

    fn id_not_found(&mut self) {
        if let Some(d) = self.cur() {
            d.status = ST_DRDY | ST_DSC | ST_ERR;
            d.error = 0x10;
            d.phase = Phase::Idle;
        }
        self.raise();
    }

    fn complete_now(&mut self) {
        if let Some(d) = self.cur() {
            d.status = ST_DRDY | ST_DSC;
            d.error = 0;
            d.phase = Phase::Idle;
        }
        self.raise();
    }

    fn identify_ata(&mut self) -> [u16; 256] {
        let mut id = [0u16; 256];
        let a = self.cur().unwrap().ata().unwrap();
        let total = a.disk.sectors();
        id[0] = 0x0040;
        id[1] = a.cyls.min(16383) as u16;
        id[3] = a.heads as u16;
        id[4] = (512 * a.spt) as u16;
        id[5] = 512;
        id[6] = a.spt as u16;
        put_string(&mut id, 10, 10, "PC5X86-0001");
        id[20] = 3;
        id[21] = 256;
        put_string(&mut id, 23, 4, "1.07");
        put_string(&mut id, 27, 20, &a.model);
        id[47] = 0x8010;
        id[49] = 0x0200;
        id[51] = 0x0200;
        id[53] = 0x0003;
        let cur_c = (total / (a.cur_heads * a.cur_spt).max(1)).min(65535);
        id[54] = cur_c as u16;
        id[55] = a.cur_heads as u16;
        id[56] = a.cur_spt as u16;
        let cap = cur_c * a.cur_heads * a.cur_spt;
        id[57] = cap as u16;
        id[58] = (cap >> 16) as u16;
        id[59] = if a.multiple > 0 {
            0x100 | a.multiple as u16
        } else {
            0
        };
        id[60] = total as u16;
        id[61] = (total >> 16) as u16;
        id[64] = 0x0003;
        id[65] = 120;
        id[66] = 120;
        id[67] = 120;
        id[68] = 120;
        id[80] = 0x001E;
        id
    }

    // ------------------------------------------------------------ data flow
    fn read_block_done(&mut self) {
        let now = self.now;
        let auth = self.authentic;
        let d = self.drives[self.sel].as_mut().unwrap();
        match d.phase {
            Phase::AtaRead => {
                let n = d.block.min(d.remaining);
                d.remaining -= n;
                d.lba += n;
                let last = d.lba - 1;
                if d.remaining > 0 {
                    d.status = ST_BSY;
                    d.busy_until = now
                        + if auth {
                            170 * US * d.block as u64
                        } else {
                            2 * US
                        };
                } else {
                    d.status = ST_DRDY | ST_DSC;
                    d.phase = Phase::Idle;
                    d.activity = false;
                }
                self.set_address(last);
            }
            Phase::PacketData => {
                if d.pos < d.end {
                    // next DRQ block from the buffer
                    let n = (d.end - d.pos).min(d.byte_limit);
                    d.drq_left = n;
                    self.cyl = n as u16;
                    self.count = 2;
                    self.raise();
                } else if d.remaining > 0 {
                    d.status = ST_BSY;
                    d.phase = Phase::PacketBusy;
                    // 4x: 600 KB/s
                    d.busy_until = now
                        + if auth {
                            3400 * US * d.block as u64
                        } else {
                            5 * US
                        };
                    d.packet[0] = 0xFE; // continue read
                } else {
                    d.status = ST_DRDY;
                    d.phase = Phase::Idle;
                    d.activity = false;
                    self.count = 3;
                    self.raise();
                }
            }
            _ => {
                d.status = ST_DRDY | ST_DSC;
                d.phase = Phase::Idle;
                if d.is_atapi() {
                    d.status = ST_DRDY;
                }
            }
        }
    }

    fn write_block_done(&mut self) {
        let now = self.now;
        let auth = self.authentic;
        let sel = self.sel;
        let d = self.drives[sel].as_mut().unwrap();
        match d.phase {
            Phase::AtaWriteData => {
                let n = d.block.min(d.remaining);
                let lba = d.lba;
                let data = d.buf[..n as usize * 512].to_vec();
                let ok = d.ata().map(|a| a.disk.write(lba, &data)).unwrap_or(false);
                self.disk_written = true;
                let d = self.drives[sel].as_mut().unwrap();
                if !ok {
                    d.status = ST_DRDY | ST_ERR;
                    d.error = 0x10;
                    d.phase = Phase::Idle;
                    self.raise();
                    return;
                }
                d.phase = Phase::AtaWriteBusy;
                d.status = ST_BSY;
                d.busy_until = now + if auth { 170 * US * n as u64 } else { 2 * US };
            }
            Phase::Packet => {
                d.packet.copy_from_slice(&d.buf[..12]);
                d.phase = Phase::PacketBusy;
                d.status = ST_BSY;
                d.busy_until = now + 10 * US;
            }
            Phase::PacketOut => {
                // MODE SELECT parameter list
                let data = d.buf[..d.end].to_vec();
                if let Some(a) = d.atapi() {
                    let hdr = if data.len() >= 8 { 8 } else { data.len() };
                    let mut i = hdr;
                    while i + 2 <= data.len() {
                        let page = data[i] & 0x3F;
                        let len = data[i + 1] as usize;
                        if page == 0x0E && i + 16 <= data.len() {
                            a.volume = [data[i + 9], data[i + 11]];
                        }
                        i += 2 + len;
                    }
                }
                let d = self.drives[sel].as_mut().unwrap();
                d.status = ST_DRDY;
                d.phase = Phase::Idle;
                self.count = 3;
                self.raise();
            }
            _ => {}
        }
    }

    /// Advance timers; completes busy operations.
    pub fn tick(&mut self, now: u64) {
        self.now = now;
        for i in 0..2 {
            let ready = match &self.drives[i] {
                Some(d) => d.status & ST_BSY != 0 && d.busy_until <= now && d.phase != Phase::Idle,
                None => false,
            };
            if !ready {
                continue;
            }
            let save = self.sel;
            self.sel = i;
            self.finish_busy();
            self.sel = save;
        }
    }

    pub fn next_event(&self) -> u64 {
        self.drives
            .iter()
            .flatten()
            .filter(|d| d.status & ST_BSY != 0 && d.phase != Phase::Idle)
            .map(|d| d.busy_until)
            .min()
            .unwrap_or(u64::MAX)
    }

    fn finish_busy(&mut self) {
        let sel = self.sel;
        let d = self.drives[sel].as_mut().unwrap();
        match d.phase {
            Phase::AtaRead => {
                let n = d.block.min(d.remaining) as usize;
                let lba = d.lba;
                let mut tmp = std::mem::take(&mut d.buf);
                let ok = d
                    .ata()
                    .map(|a| a.disk.read(lba, &mut tmp[..n * 512]))
                    .unwrap_or(false);
                d.buf = tmp;
                if !ok {
                    d.status = ST_DRDY | ST_ERR;
                    d.error = 0x40;
                    d.phase = Phase::Idle;
                } else {
                    d.pos = 0;
                    d.end = n * 512;
                    d.status = ST_DRDY | ST_DSC | ST_DRQ;
                }
                self.raise();
            }
            Phase::AtaWriteBusy => {
                let n = d.block.min(d.remaining);
                d.remaining -= n;
                d.lba += n;
                let last = d.lba - 1;
                if d.remaining > 0 {
                    let m = d.block.min(d.remaining) as usize;
                    d.pos = 0;
                    d.end = m * 512;
                    d.phase = Phase::AtaWriteData;
                    d.status = ST_DRDY | ST_DSC | ST_DRQ;
                } else {
                    d.status = ST_DRDY | ST_DSC;
                    d.phase = Phase::Idle;
                    d.activity = false;
                }
                self.set_address(last);
                self.raise();
            }
            Phase::PioIn => {
                d.status = if d.is_atapi() {
                    ST_DRDY | ST_DRQ
                } else {
                    ST_DRDY | ST_DSC | ST_DRQ
                };
                self.raise();
            }
            Phase::Complete => {
                d.status = ST_DRDY | ST_DSC;
                d.phase = Phase::Idle;
                d.activity = false;
                self.raise();
            }
            Phase::PacketBusy => self.packet_exec(),
            _ => {}
        }
    }

    // ------------------------------------------------------------ ATAPI
    fn atapi_command(&mut self, cmd: u8) {
        let now = self.now;
        match cmd {
            0xA0 => {
                let limit = self.cyl as usize;
                let d = self.cur().unwrap();
                d.byte_limit = if limit == 0 || limit == 0xFFFF {
                    0xFFFE
                } else {
                    limit & !1
                };
                if d.byte_limit == 0 {
                    d.byte_limit = 2;
                }
                d.pos = 0;
                d.end = 12;
                d.phase = Phase::Packet;
                d.status = ST_DRDY | ST_DRQ;
                d.error = 0;
                self.count = 1; // CoD
            }
            0xA1 => {
                let id = Self::identify_atapi();
                let d = self.cur().unwrap();
                for (i, w) in id.iter().enumerate() {
                    d.buf[i * 2..i * 2 + 2].copy_from_slice(&w.to_le_bytes());
                }
                d.pos = 0;
                d.end = 512;
                d.phase = Phase::PioIn;
                d.status = ST_BSY;
                d.busy_until = now + 20 * US;
            }
            0x08 => {
                // device reset
                let sel = self.sel;
                self.reset_drive(sel);
                if let Some(d) = self.cur() {
                    d.status = 0;
                }
            }
            0x90 => {
                self.sel = 0;
                self.signature(true);
                if let Some(d) = self.cur() {
                    d.error = 1;
                    d.status = 0;
                }
                self.raise();
            }
            0xEF | 0xE5 | 0xE0..=0xE3 | 0x94..=0x99 | 0xE6 | 0xE7 => {
                if let Some(d) = self.cur() {
                    d.status = ST_DRDY;
                    d.phase = Phase::Idle;
                }
                self.raise();
            }
            _ => {
                // ATA commands abort with the ATAPI signature
                self.signature(true);
                if let Some(d) = self.cur() {
                    d.status = ST_DRDY | ST_ERR;
                    d.error = 0x04;
                    d.phase = Phase::Idle;
                }
                self.raise();
            }
        }
    }

    fn identify_atapi() -> [u16; 256] {
        let mut id = [0u16; 256];
        id[0] = 0x85C0;
        put_string(&mut id, 10, 10, "PC5X86-CD01");
        put_string(&mut id, 23, 4, "1.07");
        put_string(&mut id, 27, 20, "PC-5x86 CD-ROM 4X");
        id[49] = 0x0200;
        id[51] = 0x0200;
        id[53] = 0x0002;
        id[64] = 0x0003;
        id[65] = 120;
        id[66] = 120;
        id[67] = 120;
        id[68] = 120;
        id[71] = 30;
        id[72] = 30;
        id[80] = 0x001E;
        id
    }

    /// Finish a packet command with an error (CHECK CONDITION).
    fn packet_error(&mut self, key: u8, asc: u8, ascq: u8) {
        if self.trace {
            eprintln!("atapi: error {key:X}/{asc:02X}/{ascq:02X}");
        }
        let d = self.cur().unwrap();
        if let Some(a) = d.atapi() {
            a.set_sense(key, asc, ascq);
        }
        d.status = ST_DRDY | ST_ERR;
        d.error = key << 4 | 0x04;
        d.phase = Phase::Idle;
        d.activity = false;
        self.count = 3;
        self.raise();
    }

    fn packet_ok(&mut self) {
        let d = self.cur().unwrap();
        if let Some(a) = d.atapi() {
            a.set_sense(0, 0, 0);
        }
        d.status = ST_DRDY;
        d.error = 0;
        d.phase = Phase::Idle;
        self.count = 3;
        self.raise();
    }

    /// Start a data-in transfer of `data` (cut to the allocation length).
    fn packet_data(&mut self, data: &[u8], alloc: usize) {
        let n = data.len().min(alloc);
        if n == 0 {
            return self.packet_ok();
        }
        let d = self.cur().unwrap();
        if let Some(a) = d.atapi() {
            a.set_sense(0, 0, 0);
        }
        d.buf[..n].copy_from_slice(&data[..n]);
        d.pos = 0;
        d.end = n + (n & 1);
        d.remaining = 0;
        self.start_drq();
    }

    fn start_drq(&mut self) {
        let d = self.cur().unwrap();
        let n = (d.end - d.pos).min(d.byte_limit);
        d.drq_left = n;
        d.phase = Phase::PacketData;
        d.status = ST_DRDY | ST_DRQ;
        self.cyl = n as u16;
        self.count = 2;
        self.raise();
    }

    fn packet_exec(&mut self) {
        let now = self.now;
        let auth = self.authentic;
        let p = self.cur().unwrap().packet;
        if self.trace {
            eprintln!("atapi: packet {:02X?}", p);
        }
        // continuation of a multi-block read
        if p[0] == 0xFE {
            return self.read_sectors_fill();
        }
        // unit attention and not-ready checks
        let (present, ua) = {
            let a = self.cur().unwrap().atapi().unwrap();
            (a.image.is_some(), a.unit_attention)
        };
        let needs_media = !matches!(
            p[0],
            0x03 | 0x12 | 0x4A | 0x1B | 0x1E | 0x5A | 0x1A | 0x46 | 0xBD | 0x55 | 0x15
        );
        if ua && !matches!(p[0], 0x03 | 0x12 | 0x4A) {
            self.cur().unwrap().atapi().unwrap().unit_attention = false;
            return self.packet_error(6, 0x28, 0);
        }
        if needs_media && !present {
            let open = self.cur().unwrap().atapi().unwrap().tray_open;
            return self.packet_error(2, 0x3A, if open { 2 } else { 1 });
        }
        match p[0] {
            0x00 => self.packet_ok(),
            0x03 => {
                let a = self.cur().unwrap().atapi().unwrap();
                let mut r = [0u8; 18];
                r[0] = 0x70;
                r[2] = a.sense.key;
                r[7] = 10;
                r[12] = a.sense.asc;
                r[13] = a.sense.ascq;
                if a.sense.key == 0 && a.unit_attention {
                    r[2] = 6;
                    r[12] = 0x28;
                    a.unit_attention = false;
                }
                a.set_sense(0, 0, 0);
                self.packet_data(&r, p[4] as usize);
            }
            0x12 => {
                let mut r = [0u8; 36];
                r[0] = 0x05;
                r[1] = 0x80;
                r[2] = 0x00;
                r[3] = 0x21;
                r[4] = 31;
                r[8..16].copy_from_slice(b"PC5X86  ");
                r[16..32].copy_from_slice(b"CD-ROM 4X       ");
                r[32..36].copy_from_slice(b"1.07");
                self.packet_data(&r, p[4] as usize);
            }
            0x1A | 0x5A => {
                let ten = p[0] == 0x5A;
                let page = p[2] & 0x3F;
                let alloc = if ten {
                    be16(&p[7..9]) as usize
                } else {
                    p[4] as usize
                };
                let a = self.cur().unwrap().atapi().unwrap();
                let mut pages = Vec::new();
                if page == 0x01 || page == 0x3F {
                    pages.extend_from_slice(&[0x01, 0x06, 0x00, 0x05, 0, 0, 0, 0]);
                }
                if page == 0x0D || page == 0x3F {
                    pages.extend_from_slice(&[0x0D, 0x06, 0x00, 0x02, 0x00, 0x3C, 0x00, 0x4B]);
                }
                if page == 0x0E || page == 0x3F {
                    pages.extend_from_slice(&[
                        0x0E,
                        0x0E,
                        0x04,
                        0,
                        0,
                        0,
                        0,
                        0x4B,
                        0x01,
                        a.volume[0],
                        0x02,
                        a.volume[1],
                        0,
                        0,
                        0,
                        0,
                    ]);
                }
                if page == 0x2A || page == 0x3F {
                    // capabilities: reads CD-R/RW media, plays audio, no writing
                    pages.extend_from_slice(&[
                        0x2A,
                        0x12,
                        0x03,
                        0x00,
                        0x71,
                        0x03,
                        0x29 | if a.locked { 2 } else { 0 },
                        0x03,
                        0x02,
                        0xC4,
                        0x01,
                        0x00,
                        0x00,
                        0x40,
                        0x02,
                        0xC4,
                        0,
                        0,
                        0,
                        0,
                    ]);
                }
                if pages.is_empty() {
                    return self.packet_error(5, 0x24, 0);
                }
                let medium = if a.image.is_some() {
                    0x01
                } else if a.tray_open {
                    0x71
                } else {
                    0x70
                };
                let mut r = Vec::new();
                if ten {
                    let len = (pages.len() + 6) as u16;
                    r.extend_from_slice(&len.to_be_bytes());
                    r.extend_from_slice(&[medium, 0, 0, 0, 0, 0]);
                } else {
                    r.extend_from_slice(&[(pages.len() + 3) as u8, medium, 0, 0]);
                }
                r.extend_from_slice(&pages);
                self.packet_data(&r, alloc);
            }
            0x15 | 0x55 => {
                let len = if p[0] == 0x55 {
                    be16(&p[7..9]) as usize
                } else {
                    p[4] as usize
                };
                if len == 0 {
                    return self.packet_ok();
                }
                let d = self.cur().unwrap();
                d.pos = 0;
                d.end = len.min(d.buf.len()) + (len & 1);
                d.drq_left = d.end;
                d.phase = Phase::PacketOut;
                d.status = ST_DRDY | ST_DRQ;
                self.cyl = d.end as u16;
                self.count = 0;
                self.raise();
            }
            0x1B => {
                let (loej, start) = (p[4] & 2 != 0, p[4] & 1 != 0);
                let a = self.cur().unwrap().atapi().unwrap();
                if loej {
                    if !start {
                        if a.locked {
                            return self.packet_error(5, 0x53, 2);
                        }
                        a.eject();
                    } else if a.tray_open {
                        a.close_tray();
                    }
                }
                if !loej {
                    a.spinning = start;
                }
                self.packet_ok();
            }
            0x1E => {
                self.cur().unwrap().atapi().unwrap().locked = p[4] & 1 != 0;
                self.packet_ok();
            }
            0x25 => {
                let a = self.cur().unwrap().atapi().unwrap();
                let last = a
                    .image
                    .as_ref()
                    .map(|i| i.total.saturating_sub(1))
                    .unwrap_or(0);
                let mut r = [0u8; 8];
                r[0..4].copy_from_slice(&last.to_be_bytes());
                r[4..8].copy_from_slice(&2048u32.to_be_bytes());
                self.packet_data(&r, 8);
            }
            0x28 | 0xA8 | 0xBE | 0xB9 => {
                let (lba, count, ss, flags) = match p[0] {
                    0x28 => (be32(&p[2..6]), be16(&p[7..9]) as u32, 2048usize, 0x10u8),
                    0xA8 => (be32(&p[2..6]), be32(&p[6..10]), 2048, 0x10),
                    0xBE => {
                        let cnt = (p[6] as u32) << 16 | (p[7] as u32) << 8 | p[8] as u32;
                        let fl = p[9];
                        (be32(&p[2..6]), cnt, Self::read_cd_size(fl), fl)
                    }
                    _ => {
                        let s = ((p[3] as u32 * 60 + p[4] as u32) * 75 + p[5] as u32)
                            .saturating_sub(150);
                        let e = ((p[6] as u32 * 60 + p[7] as u32) * 75 + p[8] as u32)
                            .saturating_sub(150);
                        let fl = p[9];
                        (s, e.saturating_sub(s), Self::read_cd_size(fl), fl)
                    }
                };
                if count == 0 {
                    return self.packet_ok();
                }
                let a = self.cur().unwrap().atapi().unwrap();
                let img = a.image.as_ref().unwrap();
                if lba >= img.total || lba + count > img.total {
                    return self.packet_error(5, 0x21, 0);
                }
                if ss == 2048 && flags == 0x10 && !img.is_data(lba) {
                    return self.packet_error(5, 0x64, 0);
                }
                if ss == 0 {
                    return self.packet_ok();
                }
                let dist = (lba as i64 - a.last_lba as i64).unsigned_abs();
                let total = img.total.max(1) as u64;
                let mut delay = if dist < 16 {
                    0
                } else {
                    50 * MS + dist * 200 * MS / total
                };
                if !a.spinning {
                    delay += 1000 * MS;
                    a.spinning = true;
                }
                a.audio_status = if a.audio_status == 0x11 || a.audio_status == 0x12 {
                    0x13
                } else {
                    a.audio_status
                };
                a.last_lba = lba + count;
                let d = self.cur().unwrap();
                d.lba = lba;
                d.remaining = count;
                d.read_sector_size = ss;
                d.read_flags = flags;
                d.activity = true;
                d.phase = Phase::PacketBusy;
                d.status = ST_BSY;
                d.packet[0] = 0xFE;
                d.busy_until = now + if auth { delay + 3400 * US } else { 5 * US };
                d.seeks += (dist >= 16) as u32;
            }
            0x2B => self.packet_ok(),
            0x42 => {
                let msf = p[1] & 2 != 0;
                let subq = p[2] & 0x40 != 0;
                let fmt = p[3];
                let alloc = be16(&p[7..9]) as usize;
                let a = self.cur().unwrap().atapi().unwrap();
                let mut r = vec![0u8, a.audio_status, 0, 0];
                if a.audio_status == 0x13 || a.audio_status == 0x14 {
                    a.audio_status = 0x15;
                }
                if subq && (fmt == 1 || fmt == 0) {
                    let pos = if r[1] == 0x11 || r[1] == 0x12 {
                        a.play_pos
                    } else {
                        a.last_lba
                    };
                    let img = a.image.as_ref().unwrap();
                    let (tn, ctrl, start) = img
                        .track_at(pos)
                        .map(|t| {
                            (
                                t.number,
                                if t.kind == TrackKind::Audio {
                                    0x10
                                } else {
                                    0x14
                                },
                                t.start,
                            )
                        })
                        .unwrap_or((1, 0x14, 0));
                    let mut q = vec![0x01, ctrl, tn, 1];
                    let enc = |v: u32, rel: bool| -> [u8; 4] {
                        if msf {
                            let (m, s, f) = if rel {
                                ((v / 4500) as u8, (v / 75 % 60) as u8, (v % 75) as u8)
                            } else {
                                lba_to_msf(v)
                            };
                            [0, m, s, f]
                        } else {
                            v.to_be_bytes()
                        }
                    };
                    q.extend_from_slice(&enc(pos, false));
                    q.extend_from_slice(&enc(pos.saturating_sub(start), true));
                    r.extend_from_slice(&q);
                } else if subq && fmt == 2 {
                    r.extend_from_slice(&[0x02, 0, 0, 0]);
                    r.extend_from_slice(&[0u8; 16]);
                } else if subq && fmt == 3 {
                    r.extend_from_slice(&[0x03, 0x10, p[6], 0]);
                    r.extend_from_slice(&[0u8; 16]);
                }
                let len = (r.len() - 4) as u16;
                r[2..4].copy_from_slice(&len.to_be_bytes());
                self.packet_data(&r, alloc);
            }
            0x43 => {
                let msf = p[1] & 2 != 0;
                let mut fmt = p[2] & 0x0F;
                if fmt == 0 {
                    fmt = p[9] >> 6;
                }
                let start_track = p[6];
                let alloc = be16(&p[7..9]) as usize;
                let a = self.cur().unwrap().atapi().unwrap();
                let img = a.image.as_ref().unwrap();
                let addr = |lba: u32| -> [u8; 4] {
                    if msf {
                        let (m, s, f) = lba_to_msf(lba);
                        [0, m, s, f]
                    } else {
                        lba.to_be_bytes()
                    }
                };
                let mut r = vec![0u8, 0, img.first_track(), img.last_track()];
                match fmt {
                    0 => {
                        if start_track > img.last_track() && start_track != 0xAA {
                            return self.packet_error(5, 0x24, 0);
                        }
                        for t in &img.tracks {
                            if t.number >= start_track || start_track == 0 {
                                r.extend_from_slice(&[
                                    0,
                                    if t.kind == TrackKind::Audio {
                                        0x10
                                    } else {
                                        0x14
                                    },
                                    t.number,
                                    0,
                                ]);
                                r.extend_from_slice(&addr(t.start));
                            }
                        }
                        r.extend_from_slice(&[0, 0x14, 0xAA, 0]);
                        r.extend_from_slice(&addr(img.total));
                    }
                    1 => {
                        r[2] = 1;
                        r[3] = 1;
                        let t = &img.tracks[0];
                        r.extend_from_slice(&[
                            0,
                            if t.kind == TrackKind::Audio {
                                0x10
                            } else {
                                0x14
                            },
                            t.number,
                            0,
                        ]);
                        r.extend_from_slice(&addr(t.start));
                    }
                    _ => {
                        r[2] = 1;
                        r[3] = 1;
                        let first = &img.tracks[0];
                        let fctl = if first.kind == TrackKind::Audio {
                            0x10
                        } else {
                            0x14
                        };
                        let last = img.tracks.last().unwrap();
                        let lctl = if last.kind == TrackKind::Audio {
                            0x10
                        } else {
                            0x14
                        };
                        let (lm, ls, lf) = lba_to_msf(img.total);
                        r.extend_from_slice(&[
                            1,
                            fctl,
                            0,
                            0xA0,
                            0,
                            0,
                            0,
                            0,
                            img.first_track(),
                            0x00,
                            0,
                        ]);
                        r.extend_from_slice(&[
                            1,
                            lctl,
                            0,
                            0xA1,
                            0,
                            0,
                            0,
                            0,
                            img.last_track(),
                            0,
                            0,
                        ]);
                        r.extend_from_slice(&[1, 0x14, 0, 0xA2, 0, 0, 0, 0, lm, ls, lf]);
                        for t in &img.tracks {
                            let (m, s, f) = lba_to_msf(t.start);
                            r.extend_from_slice(&[
                                1,
                                if t.kind == TrackKind::Audio {
                                    0x10
                                } else {
                                    0x14
                                },
                                0,
                                t.number,
                                0,
                                0,
                                0,
                                0,
                                m,
                                s,
                                f,
                            ]);
                        }
                    }
                }
                let len = (r.len() - 2) as u16;
                r[0..2].copy_from_slice(&len.to_be_bytes());
                self.packet_data(&r, alloc);
            }
            0x44 => {
                let lba = be32(&p[2..6]);
                let mut r = [0u8; 8];
                r[0] = 1;
                r[4..8].copy_from_slice(&lba.to_be_bytes());
                self.packet_data(&r, be16(&p[7..9]) as usize);
            }
            0x45 | 0x47 | 0xA5 => {
                let (s, e) = match p[0] {
                    0x45 => {
                        let s = be32(&p[2..6]);
                        (s, s + be16(&p[7..9]) as u32)
                    }
                    0xA5 => {
                        let s = be32(&p[2..6]);
                        (s, s + be32(&p[6..10]))
                    }
                    _ => {
                        let s = ((p[3] as u32 * 60 + p[4] as u32) * 75 + p[5] as u32)
                            .saturating_sub(150);
                        let e = ((p[6] as u32 * 60 + p[7] as u32) * 75 + p[8] as u32)
                            .saturating_sub(150);
                        (s, e)
                    }
                };
                let a = self.cur().unwrap().atapi().unwrap();
                let total = a.image.as_ref().unwrap().total;
                if p[0] == 0x47 && p[3] == 0xFF && p[4] == 0xFF && p[5] == 0xFF {
                    // resume from the current position
                    a.play_end = e.min(total);
                    a.audio_status = 0x11;
                    return self.packet_ok();
                }
                if s > total {
                    return self.packet_error(5, 0x21, 0);
                }
                if e > s {
                    if !a
                        .image
                        .as_ref()
                        .unwrap()
                        .track_at(s)
                        .is_some_and(|t| t.kind == TrackKind::Audio)
                    {
                        return self.packet_error(5, 0x64, 0);
                    }
                    a.play_pos = s;
                    a.play_end = e.min(total);
                    a.frame_pos = 2352;
                    a.audio_status = 0x11;
                    a.spinning = true;
                    a.last_lba = s;
                }
                self.packet_ok();
            }
            0x4B => {
                let a = self.cur().unwrap().atapi().unwrap();
                if p[8] & 1 != 0 {
                    if a.audio_status == 0x12 {
                        a.audio_status = 0x11;
                    }
                } else if a.audio_status == 0x11 {
                    a.audio_status = 0x12;
                }
                self.packet_ok();
            }
            0x4E => {
                let a = self.cur().unwrap().atapi().unwrap();
                a.audio_status = 0x15;
                a.last_lba = a.play_pos;
                self.packet_ok();
            }
            0x46 => {
                let a = self.cur().unwrap().atapi().unwrap();
                let profile: u16 = if a.image.is_some() { 0x0008 } else { 0 };
                let mut r = vec![0u8, 0, 0, 0, 0, 0, 0, 0];
                r[6..8].copy_from_slice(&profile.to_be_bytes());
                r.extend_from_slice(&[0, 0, 0x03, 0x04, 0, 0x08, 0x01, 0]);
                let len = (r.len() - 4) as u32;
                r[0..4].copy_from_slice(&len.to_be_bytes());
                self.packet_data(&r, be16(&p[7..9]) as usize);
            }
            0x4A => {
                let alloc = be16(&p[7..9]) as usize;
                let a = self.cur().unwrap().atapi().unwrap();
                if p[1] & 1 == 0 {
                    return self.packet_error(5, 0x24, 0);
                }
                if p[4] & 0x10 == 0 {
                    let r = [0u8, 2, 0x80, 0x10];
                    return self.packet_data(&r, alloc);
                }
                let ev = a.media_event;
                a.media_event = 0;
                let st = (a.image.is_some() as u8) << 1 | a.tray_open as u8;
                let r = [0u8, 6, 0x04, 0x10, ev, st, 0, 0];
                self.packet_data(&r, alloc);
            }
            0x51 => {
                let a = self.cur().unwrap().atapi().unwrap();
                let img = a.image.as_ref().unwrap();
                let mut r = [0u8; 34];
                r[1] = 32;
                r[2] = 0x0E; // complete disc, last session complete
                r[3] = 1;
                r[4] = 1;
                r[5] = img.first_track();
                r[6] = img.last_track();
                r[7] = 0x20;
                self.packet_data(&r, be16(&p[7..9]) as usize);
            }
            0xBD => {
                let a = self.cur().unwrap().atapi().unwrap();
                let mut r = [0u8; 8];
                r[1] = if a.audio_status == 0x11 { 0x20 } else { 0 }
                    | if a.tray_open { 0x10 } else { 0 };
                self.packet_data(&r, be16(&p[8..10]) as usize);
            }
            0x35 | 0x2F | 0x01 => self.packet_ok(),
            _ => self.packet_error(5, 0x20, 0),
        }
    }

    fn read_cd_size(flags: u8) -> usize {
        let mut n = 0;
        if flags & 0x80 != 0 {
            n += 12;
        }
        if flags & 0x20 != 0 {
            n += 4;
        }
        if flags & 0x40 != 0 {
            n += 8;
        }
        if flags & 0x10 != 0 {
            n += 2048;
        }
        if flags & 0x08 != 0 {
            n += 288;
        }
        if flags & 0xF8 == 0xF8 {
            n = 2352;
        }
        n
    }

    /// Read the next batch of sectors of a READ command into the buffer and
    /// start the transfer.
    fn read_sectors_fill(&mut self) {
        let d = self.cur().unwrap();
        let ss = d.read_sector_size;
        let flags = d.read_flags;
        let per = (d.byte_limit / ss).clamp(1, 32_768 / ss.max(1)).max(1) as u32;
        let n = per.min(d.remaining);
        d.block = n;
        let mut buf = std::mem::take(&mut d.buf);
        let lba0 = d.lba;
        let mut ok = true;
        let mut raw = vec![0u8; 2352];
        if let DevKind::Atapi(a) = &mut d.kind {
            let img = a.image.as_mut().unwrap();
            for i in 0..n {
                let o = i as usize * ss;
                if ss == 2048 && flags == 0x10 {
                    ok &= img.read_data(lba0 + i, &mut buf[o..o + 2048]);
                } else {
                    ok &= img.read_raw(lba0 + i, &mut raw);
                    let audio = !img.is_data(lba0 + i);
                    if ss == 2352 || audio {
                        let m = ss.min(2352);
                        buf[o..o + m].copy_from_slice(&raw[..m]);
                    } else {
                        let mut k = o;
                        let mut part = |from: usize, len: usize, k: &mut usize| {
                            buf[*k..*k + len].copy_from_slice(&raw[from..from + len]);
                            *k += len;
                        };
                        if flags & 0x80 != 0 {
                            part(0, 12, &mut k);
                        }
                        if flags & 0x20 != 0 {
                            part(12, 4, &mut k);
                        }
                        if flags & 0x40 != 0 {
                            part(16, 8, &mut k);
                        }
                        if flags & 0x10 != 0 {
                            part(16, 2048, &mut k);
                        }
                        if flags & 0x08 != 0 {
                            part(2064, 288, &mut k);
                        }
                    }
                }
            }
        }
        d.buf = buf;
        if !ok {
            return self.packet_error(3, 0x11, 0);
        }
        let d = self.cur().unwrap();
        d.lba += n;
        d.remaining -= n;
        d.pos = 0;
        d.end = n as usize * ss;
        self.start_drq();
    }

    pub fn cdrom(&mut self) -> Option<&mut Atapi> {
        self.drives.iter_mut().flatten().find_map(|d| d.atapi())
    }

    pub fn activity(&self) -> bool {
        self.drives
            .iter()
            .flatten()
            .any(|d| d.activity || (d.status & ST_BSY != 0 && d.phase != Phase::Idle))
    }
}

impl Default for Channel {
    fn default() -> Self {
        Self::new()
    }
}
