//! NEC uPD765 / Intel 82077 compatible floppy disk controller at 3F0h,
//! IRQ 6, DMA channel 2. Used by software that programs the controller
//! directly instead of going through the BIOS (Windows, OS/2, copy tools).

use crate::bus::Bus;
use std::collections::VecDeque;

pub struct Fdc {
    pub dor: u8,
    cmd: Vec<u8>,
    need: usize,
    result: VecDeque<u8>,
    pub pcn: [u8; 4],
    head: [u8; 4],
    int_pending: VecDeque<(u8, u8)>,
    pub irq_at: Option<u64>,
    pub changed: [bool; 2],
    busy_until: u64,
    pub authentic: bool,
    pub ccr: u8,
    config: [u8; 3],
    locked: bool,
}

impl Default for Fdc {
    fn default() -> Self {
        Self::new()
    }
}

fn cmd_len(c: u8) -> usize {
    match c & 0x1F {
        0x02 | 0x05 | 0x06 | 0x09 | 0x0C | 0x11 | 0x19 | 0x1D => 9,
        0x03 => 3,
        0x04 => 2,
        0x07 => 2,
        0x08 => 1,
        0x0A => 2,
        0x0D => 6,
        0x0F => 3,
        0x10 | 0x14 | 0x0E | 0x18 => 1,
        0x12 => 2,
        0x13 => 4,
        _ => 1,
    }
}

impl Fdc {
    pub fn new() -> Fdc {
        Fdc {
            dor: 0x0C,
            cmd: Vec::new(),
            need: 0,
            result: VecDeque::new(),
            pcn: [0; 4],
            head: [0; 4],
            int_pending: VecDeque::new(),
            irq_at: None,
            changed: [true, true],
            busy_until: 0,
            authentic: false,
            ccr: 0,
            config: [0, 0x20, 0],
            locked: false,
        }
    }

    pub fn reset(&mut self) {
        let changed = self.changed;
        let authentic = self.authentic;
        *self = Fdc::new();
        self.changed = changed;
        self.authentic = authentic;
    }

    fn msr(&self, now: u64) -> u8 {
        if now < self.busy_until {
            return 0x10;
        }
        if !self.result.is_empty() {
            0xD0
        } else if !self.cmd.is_empty() {
            0x90
        } else {
            0x80
        }
    }
}

impl Bus {
    fn fdc_irq(&mut self, delay_ms: f64) {
        let now = self.dev.now;
        let fdc = &mut self.dev.fdc;
        let d = if fdc.authentic {
            (delay_ms * 1_000_000.0) as u64
        } else {
            20_000
        };
        fdc.irq_at = Some(now + d);
        fdc.busy_until = now + d.min(20_000);
    }

    pub fn fdc_read(&mut self, port: u16) -> u8 {
        match port {
            0x3F0 => 0xFF,
            0x3F1 => 0xFF,
            0x3F2 => self.dev.fdc.dor,
            0x3F4 => self.dev.fdc.msr(self.dev.now),
            0x3F5 => {
                if self.dev.now < self.dev.fdc.busy_until {
                    return 0;
                }
                self.dev.fdc.result.pop_front().unwrap_or(0)
            }
            0x3F7 => {
                let d = (self.dev.fdc.dor & 3) as usize;
                let ch = if d < 2 && (self.dev.fdc.changed[d] || self.dev.floppy[d].is_none()) {
                    0x80
                } else {
                    0x00
                };
                ch | 0x78 | (self.dev.fdc.ccr & 3) << 1 | 1
            }
            _ => 0xFF,
        }
    }

    pub fn fdc_write(&mut self, port: u16, v: u8) {
        match port {
            0x3F2 => {
                let old = self.dev.fdc.dor;
                self.dev.fdc.dor = v;
                if old & 0x04 == 0 && v & 0x04 != 0 {
                    // leaving reset: interrupt with polling status for all drives
                    self.dev.fdc.cmd.clear();
                    self.dev.fdc.result.clear();
                    self.dev.fdc.int_pending.clear();
                    for d in 0..4 {
                        self.dev.fdc.int_pending.push_back((0xC0 | d, 0));
                    }
                    self.fdc_irq(0.1);
                }
                if old & 0x04 != 0 && v & 0x04 == 0 {
                    self.dev.fdc.cmd.clear();
                    self.dev.fdc.result.clear();
                }
                self.dev.fx.floppy_motor = v & 0x10 != 0;
            }
            0x3F4 => {
                // data rate select; bit 7 = software reset
                self.dev.fdc.ccr = v & 3;
                if v & 0x80 != 0 {
                    self.dev.fdc.cmd.clear();
                    self.dev.fdc.result.clear();
                    self.dev.fdc.int_pending.clear();
                    for d in 0..4 {
                        self.dev.fdc.int_pending.push_back((0xC0 | d, 0));
                    }
                    self.fdc_irq(0.1);
                }
            }
            0x3F7 => self.dev.fdc.ccr = v & 3,
            0x3F5 => {
                if self.dev.fdc.cmd.is_empty() {
                    self.dev.fdc.result.clear();
                    self.dev.fdc.need = cmd_len(v);
                }
                self.dev.fdc.cmd.push(v);
                if self.dev.fdc.cmd.len() >= self.dev.fdc.need {
                    let c = std::mem::take(&mut self.dev.fdc.cmd);
                    self.fdc_exec(&c);
                }
            }
            _ => {}
        }
    }

    fn fdc_exec(&mut self, c: &[u8]) {
        if self.dev.trace_fdc {
            eprintln!("fdc: cmd {:02X?}", c);
        }
        let op = c[0] & 0x1F;
        if op == 0x07 || op == 0x0F {
            self.dev.fdc.int_pending.retain(|e| e.0 & 0xC0 != 0xC0);
        }
        let drive = (c.get(1).copied().unwrap_or(0) & 3) as usize;
        match op {
            0x03 => {}
            0x04 => {
                let h = (c[1] >> 2) & 1;
                let mut st3 = 0x20 | 0x08 | (h << 2) | drive as u8;
                if self.dev.fdc.pcn[drive] == 0 {
                    st3 |= 0x10;
                }
                if drive < 2
                    && self.dev.floppy[drive]
                        .as_ref()
                        .map(|d| d.readonly)
                        .unwrap_or(false)
                {
                    st3 |= 0x40;
                }
                self.dev.fdc.result.push_back(st3);
            }
            0x07 => {
                let dist = self.dev.fdc.pcn[drive] as u32;
                self.dev.fdc.pcn[drive] = 0;
                self.dev.fdc.int_pending.push_back((0x20 | drive as u8, 0));
                if drive < 2 {
                    self.dev.fx.floppy_steps += dist.max(1);
                    if self.dev.floppy[drive].is_some() {
                        self.dev.fdc.changed[drive] = false;
                    }
                }
                self.fdc_irq(3.0 * dist as f64 + 10.0);
            }
            0x08 => match self.dev.fdc.int_pending.pop_front() {
                Some((st0, pcn)) => {
                    self.dev.fdc.result.push_back(st0);
                    self.dev.fdc.result.push_back(if st0 & 0xC0 == 0xC0 {
                        0
                    } else {
                        pcn.max(self.dev.fdc.pcn[(st0 & 3) as usize])
                    });
                }
                None => self.dev.fdc.result.push_back(0x80),
            },
            0x0F => {
                let ncn = c[2];
                let dist = (ncn as i32 - self.dev.fdc.pcn[drive] as i32).unsigned_abs();
                self.dev.fdc.pcn[drive] = ncn;
                self.dev.fdc.head[drive] = (c[1] >> 2) & 1;
                self.dev
                    .fdc
                    .int_pending
                    .push_back((0x20 | drive as u8, ncn));
                if drive < 2 {
                    if dist > 0 {
                        self.dev.fx.floppy_steps += dist;
                    }
                    if self.dev.floppy[drive].is_some() {
                        self.dev.fdc.changed[drive] = false;
                    }
                }
                self.fdc_irq(3.0 * dist as f64 + 15.0);
            }
            0x0A => {
                let h = (c[1] >> 2) & 1;
                let st0 = (h << 2) | drive as u8;
                if drive >= 2 || self.dev.floppy[drive].is_none() {
                    self.fdc_result(st0 | 0x40, 0x01, 0, 0, h, 1, 2);
                } else {
                    let cyl = self.dev.fdc.pcn[drive];
                    self.fdc_result(st0, 0, 0, cyl, h, 1, 2);
                }
                self.fdc_irq(20.0);
            }
            0x05 | 0x06 | 0x02 | 0x0C | 0x09 | 0x11 | 0x19 | 0x1D => {
                self.fdc_rw(c, op == 0x05 || op == 0x09)
            }
            0x0D => self.fdc_format(c),
            0x10 => self.dev.fdc.result.push_back(0x90),
            0x13 => self.dev.fdc.config = [c[1], c[2], c[3]],
            0x12 => {}
            0x14 => {
                self.dev.fdc.locked = c[0] & 0x80 != 0;
                self.dev.fdc.result.push_back((c[0] & 0x80) >> 3)
            }
            0x0E => {
                let f = &self.dev.fdc;
                let r = [
                    f.pcn[0],
                    f.pcn[1],
                    f.pcn[2],
                    f.pcn[3],
                    0xAF,
                    0x02,
                    18,
                    (f.locked as u8) << 7,
                    f.config[1],
                    f.config[2],
                ];
                self.dev.fdc.result.extend(r);
            }
            _ => self.dev.fdc.result.push_back(0x80),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fdc_result(&mut self, st0: u8, st1: u8, st2: u8, c: u8, h: u8, r: u8, n: u8) {
        for v in [st0, st1, st2, c, h, r, n] {
            self.dev.fdc.result.push_back(v);
        }
    }

    fn fdc_rw(&mut self, c: &[u8], write: bool) {
        let mt = c[0] & 0x80 != 0;
        let drive = (c[1] & 3) as usize;
        let mut head = ((c[1] >> 2) & 1) as u32;
        let mut cyl = c[2] as u32;
        let mut sec = c[4] as u32;
        let n = c[5];
        let eot = c[6] as u32;
        let st0b = ((head as u8) << 2) | drive as u8;
        if drive >= 2 || self.dev.floppy[drive].is_none() {
            // drive not ready
            self.fdc_result(st0b | 0x48, 0, 0, cyl as u8, head as u8, sec as u8, n);
            self.fdc_irq(200.0);
            return;
        }
        let old_cyl = self.dev.fdc.pcn[drive] as u32;
        let _ = old_cyl;
        let mut sectors = 0u32;
        let mut st0 = st0b;
        let mut st1 = 0u8;
        let mut tc = false;
        let mut buf = [0u8; 512];
        loop {
            let lba = self.dev.floppy[drive]
                .as_ref()
                .and_then(|d| d.chs_to_lba(cyl, head, sec));
            let Some(lba) = lba else {
                st0 |= 0x40;
                st1 |= 0x04; // no data
                break;
            };
            if write {
                if self.dev.floppy[drive]
                    .as_ref()
                    .map(|d| d.readonly)
                    .unwrap_or(true)
                {
                    st0 |= 0x40;
                    st1 |= 0x02;
                    break;
                }
                for b in buf.iter_mut() {
                    match self.dev.dma.next_addr(2) {
                        Some((a, t)) => {
                            *b = self.read_phys8(a);
                            tc |= t;
                        }
                        None => {
                            tc = true;
                        }
                    }
                }
                if let Some(d) = self.dev.floppy[drive].as_mut() {
                    d.write(lba, &buf);
                }
            } else {
                if let Some(d) = self.dev.floppy[drive].as_mut() {
                    d.read(lba, &mut buf);
                }
                for &b in buf.iter() {
                    match self.dev.dma.next_addr(2) {
                        Some((a, t)) => {
                            self.write_phys8(a, b);
                            if t {
                                tc = true;
                                break;
                            }
                        }
                        None => {
                            tc = true;
                            break;
                        }
                    }
                }
            }
            sectors += 1;
            // next sector
            if sec >= eot {
                sec = 1;
                if mt && head == 0 {
                    head = 1;
                } else {
                    if mt {
                        head = 0;
                    }
                    cyl += 1;
                    if !tc {
                        st0 |= 0x40;
                        st1 |= 0x80; // end of cylinder
                    }
                    break;
                }
            } else {
                sec += 1;
            }
            if tc || sectors > 72 {
                break;
            }
        }
        if st0 & 0x40 != 0 && st1 & 0x80 != 0 && tc {
            st0 &= !0x40;
            st1 &= !0x80;
        }
        self.fdc_result(st0, st1, 0, cyl as u8, head as u8, sec as u8, n);
        let spt = self.dev.floppy[drive]
            .as_ref()
            .map(|d| d.spt)
            .unwrap_or(18)
            .max(1) as f64;
        let _ = old_cyl;
        self.dev.fx.floppy_led = self.dev.now + 300_000_000;
        self.dev.fx.floppy_reads += 1;
        self.fdc_irq(100.0 + sectors as f64 * 200.0 / spt);
    }

    fn fdc_format(&mut self, c: &[u8]) {
        let drive = (c[1] & 3) as usize;
        let head = ((c[1] >> 2) & 1) as u32;
        let sc = c[3] as u32;
        let fill = c[5];
        let st0 = ((head as u8) << 2) | drive as u8;
        if drive >= 2 || self.dev.floppy[drive].is_none() {
            self.fdc_result(st0 | 0x48, 0, 0, 0, head as u8, 1, 2);
            self.fdc_irq(100.0);
            return;
        }
        let mut last = (0u8, 0u8, 0u8, 2u8);
        for _ in 0..sc {
            let mut id = [0u8; 4];
            for b in id.iter_mut() {
                if let Some((a, _)) = self.dev.dma.next_addr(2) {
                    *b = self.read_phys8(a);
                }
            }
            last = (id[0], id[1], id[2], id[3]);
            let d = self.dev.floppy[drive].as_mut().unwrap();
            if let Some(lba) = d.chs_to_lba(id[0] as u32, id[1] as u32 & 1, id[2] as u32) {
                d.write(lba, &[fill; 512]);
            }
        }
        self.fdc_result(st0, 0, 0, last.0, last.1, last.2, last.3);
        self.fdc_irq(400.0);
    }

    pub fn fdc_tick(&mut self) {
        if let Some(t) = self.dev.fdc.irq_at
            && self.dev.now >= t
        {
            self.dev.fdc.irq_at = None;
            if self.dev.fdc.dor & 0x08 != 0 {
                self.dev.pic.raise(6);
            }
        }
    }
}
