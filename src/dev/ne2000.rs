//! NE2000-compatible ISA network card: National DP8390 core with 16 KB of
//! buffer memory (pages 40h-7Fh), remote DMA through the data port and a
//! station-address PROM. Fixed resources: I/O 300h-31Fh, IRQ 10.
//!
//! Frames the guest transmits are queued in `tx`; frames for the guest are
//! offered with `receive`. Whether a cable is connected (network on) is
//! decided by the owner: with the network off frames are simply not passed on.

pub const IO_BASE: u16 = 0x300;
pub const IRQ: u8 = 10;

const MEM_START: usize = 0x4000;
const MEM_END: usize = 0x8000;

// interrupt status bits
const ISR_PRX: u8 = 0x01;
const ISR_PTX: u8 = 0x02;
const ISR_OVW: u8 = 0x10;
const ISR_RDC: u8 = 0x40;
const ISR_RST: u8 = 0x80;

// command register bits
const CR_STP: u8 = 0x01;
const CR_STA: u8 = 0x02;
const CR_TXP: u8 = 0x04;

pub struct Ne2000 {
    pub mac: [u8; 6],
    prom: [u8; 32],
    mem: Vec<u8>,
    cr: u8,
    pstart: u8,
    pstop: u8,
    bnry: u8,
    tpsr: u8,
    tbcr: u16,
    isr: u8,
    imr: u8,
    rsar: u16,
    rbcr: u16,
    rcr: u8,
    tcr: u8,
    dcr: u8,
    tsr: u8,
    rsr: u8,
    par: [u8; 6],
    curr: u8,
    mar: [u8; 8],
    cntr: [u8; 3],
    /// frames sent by the guest, waiting to be taken by the network
    pub tx: Vec<Vec<u8>>,
    /// state of the interrupt line after the last access
    irq_line: bool,
    /// an edge on the interrupt line must be passed to the PIC
    pub irq_raise: bool,
    /// carrier present (network switched on)
    pub link: bool,
}

impl Ne2000 {
    pub fn new(mac: [u8; 6]) -> Ne2000 {
        let mut n = Ne2000 {
            mac,
            prom: [0; 32],
            mem: vec![0; MEM_END],
            cr: CR_STP | 0x20,
            pstart: 0x46,
            pstop: 0x80,
            bnry: 0x46,
            tpsr: 0x40,
            tbcr: 0,
            isr: ISR_RST,
            imr: 0,
            rsar: 0,
            rbcr: 0,
            rcr: 0,
            tcr: 0,
            dcr: 0x48,
            tsr: 0,
            rsr: 0,
            par: [0; 6],
            curr: 0x47,
            mar: [0; 8],
            cntr: [0; 3],
            tx: Vec::new(),
            irq_line: false,
            irq_raise: false,
            link: false,
        };
        n.set_mac(mac);
        n
    }

    pub fn set_mac(&mut self, mac: [u8; 6]) {
        self.mac = mac;
        // PROM as read in word mode: every byte doubled; 'WW' marks an NE2000
        let mut p = [0u8; 16];
        p[..6].copy_from_slice(&mac);
        p[14] = 0x57;
        p[15] = 0x57;
        for i in 0..16 {
            self.prom[2 * i] = p[i];
            self.prom[2 * i + 1] = p[i];
        }
    }

    /// Hardware reset (POST, reset port).
    pub fn reset(&mut self) {
        let mac = self.mac;
        let link = self.link;
        *self = Ne2000::new(mac);
        self.link = link;
    }

    fn update_irq(&mut self) {
        let line = self.isr & self.imr & 0x7F != 0;
        if line && !self.irq_line {
            self.irq_raise = true;
        }
        self.irq_line = line;
    }

    fn page(&self) -> u8 {
        self.cr >> 6
    }

    fn word_mode(&self) -> bool {
        self.dcr & 1 != 0
    }

    fn mem_read(&self, a: u16) -> u8 {
        let a = a as usize;
        if a < 0x20 {
            self.prom[a]
        } else if (MEM_START..MEM_END).contains(&a) {
            self.mem[a]
        } else {
            0xFF
        }
    }

    fn mem_write(&mut self, a: u16, v: u8) {
        let a = a as usize;
        if (MEM_START..MEM_END).contains(&a) {
            self.mem[a] = v;
        }
    }

    pub fn read(&mut self, port: u16) -> u8 {
        let off = port.wrapping_sub(IO_BASE) & 0x1F;
        let v = match off {
            0x10..=0x17 => self.data_read(1) as u8,
            0x18..=0x1F => {
                self.reset();
                0xFF
            }
            0x00 => self.cr,
            r => match self.page() {
                0 => match r {
                    0x01 => self.rsar as u8,
                    0x02 => (self.rsar >> 8) as u8,
                    0x03 => self.bnry,
                    0x04 => self.tsr,
                    0x05 => 0, // collisions
                    0x06 => 0,
                    0x07 => self.isr,
                    0x08 => self.rsar as u8,
                    0x09 => (self.rsar >> 8) as u8,
                    0x0A | 0x0B => 0xFF,
                    0x0C => self.rsr,
                    0x0D..=0x0F => self.cntr[(r - 0x0D) as usize],
                    _ => 0xFF,
                },
                1 => match r {
                    0x01..=0x06 => self.par[(r - 1) as usize],
                    0x07 => self.curr,
                    _ => self.mar[(r - 8) as usize],
                },
                2 => match r {
                    0x01 => self.pstart,
                    0x02 => self.pstop,
                    0x03 => 0,
                    0x04 => self.tpsr,
                    0x05 => 0,
                    0x0C => self.rcr | 0xC0,
                    0x0D => self.tcr | 0xE0,
                    0x0E => self.dcr | 0x80,
                    0x0F => self.imr | 0x80,
                    _ => 0xFF,
                },
                _ => 0xFF,
            },
        };
        v
    }

    pub fn write(&mut self, port: u16, v: u8) {
        let off = port.wrapping_sub(IO_BASE) & 0x1F;
        match off {
            0x10..=0x17 => self.data_write(v as u16, 1),
            0x18..=0x1F => self.reset(),
            0x00 => self.write_cr(v),
            r => match self.page() {
                0 => match r {
                    0x01 => self.pstart = v,
                    0x02 => self.pstop = v,
                    0x03 => self.bnry = v,
                    0x04 => self.tpsr = v,
                    0x05 => self.tbcr = (self.tbcr & 0xFF00) | v as u16,
                    0x06 => self.tbcr = (self.tbcr & 0x00FF) | (v as u16) << 8,
                    0x07 => {
                        self.isr &= !(v & 0x7F);
                        self.update_irq();
                    }
                    0x08 => self.rsar = (self.rsar & 0xFF00) | v as u16,
                    0x09 => self.rsar = (self.rsar & 0x00FF) | (v as u16) << 8,
                    0x0A => self.rbcr = (self.rbcr & 0xFF00) | v as u16,
                    0x0B => self.rbcr = (self.rbcr & 0x00FF) | (v as u16) << 8,
                    0x0C => self.rcr = v & 0x3F,
                    0x0D => self.tcr = v & 0x1F,
                    0x0E => self.dcr = v & 0x7F,
                    0x0F => {
                        self.imr = v & 0x7F;
                        self.update_irq();
                    }
                    _ => {}
                },
                1 => match r {
                    0x01..=0x06 => self.par[(r - 1) as usize] = v,
                    0x07 => self.curr = v,
                    _ => self.mar[(r - 8) as usize] = v,
                },
                2 => match r {
                    0x01 => self.pstart = v,
                    0x02 => self.pstop = v,
                    0x04 => self.tpsr = v,
                    0x0C => self.rcr = v & 0x3F,
                    0x0D => self.tcr = v & 0x1F,
                    0x0E => self.dcr = v & 0x7F,
                    0x0F => {
                        self.imr = v & 0x7F;
                        self.update_irq();
                    }
                    _ => {}
                },
                _ => {}
            },
        }
    }

    fn write_cr(&mut self, v: u8) {
        if v & CR_STP != 0 {
            self.cr = (v & !CR_STA & !CR_TXP) | CR_STP;
            self.isr |= ISR_RST;
        } else {
            if v & CR_STA != 0 && self.cr & CR_STP != 0 {
                self.isr &= !ISR_RST;
            }
            self.cr = v & !CR_STP | (self.cr & CR_TXP);
            if v & CR_STA != 0 {
                self.cr |= CR_STA;
            }
        }
        // remote DMA command
        match (v >> 3) & 7 {
            3 => {
                // send packet: read the next packet at the boundary
                self.rsar = (self.bnry as u16) << 8;
                let a = self.rsar;
                self.rbcr = self.mem_read(a + 2) as u16 | (self.mem_read(a + 3) as u16) << 8;
                self.cr = (self.cr & !0x38) | 0x08;
            }
            4 | 5 | 6 | 7 => {
                // abort / complete
                self.cr |= 0x20;
                if self.rbcr == 0 {
                    self.isr |= ISR_RDC;
                }
            }
            _ => {}
        }
        if v & CR_TXP != 0 && self.cr & CR_STP == 0 {
            self.transmit();
        }
        self.update_irq();
    }

    fn transmit(&mut self) {
        let start = (self.tpsr as usize) << 8;
        let len = (self.tbcr as usize).min(1514);
        if start >= MEM_START && start + len <= MEM_END && len > 0 {
            let frame = self.mem[start..start + len].to_vec();
            if self.tcr & 0x06 != 0 {
                // internal / external loopback: the frame comes back
                let _ = self.receive(&frame);
            } else if self.link {
                self.tx.push(frame);
            }
        }
        self.tsr = if self.link || self.tcr & 0x06 != 0 {
            0x01
        } else {
            0x01 | 0x04
        }; // PTX (and carrier lost)
        self.cr &= !CR_TXP;
        self.isr |= ISR_PTX;
        self.update_irq();
    }

    fn rdma_step(&mut self) {
        self.rsar = self.rsar.wrapping_add(1);
        if self.pstop > self.pstart && self.rsar == (self.pstop as u16) << 8 {
            self.rsar = (self.pstart as u16) << 8;
        }
        self.rbcr = self.rbcr.saturating_sub(1);
        if self.rbcr == 0 {
            self.isr |= ISR_RDC;
            self.cr = (self.cr & !0x38) | 0x20;
            self.update_irq();
        }
    }

    /// Data port read of `size` bytes (1, 2 or 4) by the CPU.
    pub fn data_read(&mut self, size: u8) -> u32 {
        let units = if size == 1 || !self.word_mode() {
            1
        } else {
            size as u32 / 2
        };
        let mut v = 0u32;
        for i in 0..units {
            let w = if self.word_mode() {
                let lo = self.mem_read(self.rsar & !1) as u16;
                let hi = self.mem_read((self.rsar & !1) + 1) as u16;
                self.rdma_step();
                self.rdma_step();
                if size == 1 { lo } else { lo | hi << 8 }
            } else {
                let b = self.mem_read(self.rsar) as u16;
                self.rdma_step();
                b
            };
            v |= (w as u32) << (16 * i);
        }
        v
    }

    /// Data port write of `size` bytes (1, 2 or 4) by the CPU.
    pub fn data_write(&mut self, v: u16, size: u8) {
        if self.word_mode() && size >= 2 {
            let a = self.rsar & !1;
            self.mem_write(a, v as u8);
            self.mem_write(a + 1, (v >> 8) as u8);
            self.rdma_step();
            self.rdma_step();
        } else {
            self.mem_write(self.rsar, v as u8);
            self.rdma_step();
        }
    }

    /// Whether a frame of `len` bytes fits in the receive ring now.
    pub fn can_receive(&self, len: usize) -> bool {
        if self.cr & CR_STP != 0
            || self.pstop <= self.pstart
            || self.tcr & 0x06 != 0 && len == usize::MAX
        {
            return false;
        }
        let ring = (self.pstop - self.pstart) as usize;
        let need = (len.max(60) + 4).div_ceil(256);
        // free pages between CURR and BNRY (one page kept as a gap)
        let free = if self.bnry > self.curr {
            (self.bnry - self.curr) as usize
        } else {
            ring - (self.curr - self.bnry) as usize
        };
        need < free
    }

    fn accepts(&self, frame: &[u8]) -> bool {
        if self.rcr & 0x10 != 0 {
            return true;
        }
        let dst = &frame[0..6];
        if dst == [0xFF; 6] {
            return self.rcr & 0x04 != 0;
        }
        if dst[0] & 1 != 0 {
            if self.rcr & 0x08 == 0 {
                return false;
            }
            // multicast hash: upper 6 bits of the CRC
            let crc = crc32_be(dst);
            let bit = (crc >> 26) as usize;
            return self.mar[bit >> 3] & (1 << (bit & 7)) != 0;
        }
        dst == self.par
    }

    /// Place a frame from the network in the receive ring. Returns false when
    /// the card is stopped or the ring is full (the caller may retry later).
    pub fn receive(&mut self, frame: &[u8]) -> bool {
        if frame.len() < 14 {
            return true;
        }
        if self.cr & CR_STP != 0 {
            return false;
        }
        if !self.accepts(frame) {
            return true;
        }
        if !self.can_receive(frame.len()) {
            self.isr |= ISR_OVW;
            self.update_irq();
            return false;
        }
        let len = frame.len().max(60);
        let total = len + 4;
        let start = self.curr;
        let mut next = start as usize + total.div_ceil(256);
        if next >= self.pstop as usize {
            next = next - self.pstop as usize + self.pstart as usize;
        }
        self.rsr = 0x01 | if frame[0] & 1 != 0 { 0x20 } else { 0 };
        let mut a = (start as usize) << 8;
        let hdr = [self.rsr, next as u8, total as u8, (total >> 8) as u8];
        let ring_lo = (self.pstart as usize) << 8;
        let ring_hi = (self.pstop as usize) << 8;
        for i in 0..total {
            let b = if i < 4 {
                hdr[i]
            } else if i - 4 < frame.len() {
                frame[i - 4]
            } else {
                0
            };
            if (MEM_START..MEM_END).contains(&a) {
                self.mem[a] = b;
            }
            a += 1;
            if a >= ring_hi {
                a = ring_lo;
            }
        }
        self.curr = next as u8;
        self.isr |= ISR_PRX;
        self.update_irq();
        true
    }
}

fn crc32_be(data: &[u8]) -> u32 {
    // Ethernet CRC, as the DP8390 uses for its multicast filter
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let mut x = b;
        for _ in 0..8 {
            let bit = ((crc >> 31) as u8 ^ x) & 1;
            crc <<= 1;
            if bit != 0 {
                crc ^= 0x04C1_1DB7;
            }
            x >>= 1;
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(n: &mut Ne2000, r: u16, v: u8) {
        n.write(IO_BASE + r, v)
    }

    #[test]
    fn prom_and_loop() {
        let mut n = Ne2000::new([2, 0, 0, 1, 2, 3]);
        n.link = true;
        out(&mut n, 0, 0x21);
        out(&mut n, 0x0E, 0x49); // word mode
        out(&mut n, 0x0A, 32);
        out(&mut n, 0x0B, 0);
        out(&mut n, 0x08, 0);
        out(&mut n, 0x09, 0);
        out(&mut n, 0, 0x0A);
        let mut p = vec![];
        for _ in 0..16 {
            p.push(n.data_read(2) as u16);
        }
        assert_eq!(p[0] & 0xFF, 2);
        assert_eq!(p[5] & 0xFF, 3);
        assert_eq!(p[14] & 0xFF, 0x57);
        assert!(n.isr & ISR_RDC != 0);
        // ring setup and receive
        out(&mut n, 0x01, 0x46);
        out(&mut n, 0x02, 0x80);
        out(&mut n, 0x03, 0x46);
        out(&mut n, 0, 0x61);
        for i in 0..6 {
            out(&mut n, 1 + i, [2, 0, 0, 1, 2, 3][i as usize]);
        }
        out(&mut n, 7, 0x47);
        out(&mut n, 0, 0x22);
        out(&mut n, 0x0C, 0x04);
        out(&mut n, 0x0F, 0x3F);
        let mut f = vec![0xFFu8; 6];
        f.extend_from_slice(&[1; 6]);
        f.extend_from_slice(&[8, 6]);
        f.extend(std::iter::repeat_n(0xAB, 100));
        assert!(n.receive(&f));
        assert!(n.irq_raise);
        assert_eq!(n.curr, 0x48);
        assert_eq!(n.mem[0x4700], 0x21);
        assert_eq!(n.mem[0x4701], 0x48);
        assert_eq!(n.mem[0x4704], 0xFF);
        // transmit
        n.mem[0x4000..0x4040].fill(0x11);
        out(&mut n, 4, 0x40);
        out(&mut n, 5, 0x40);
        out(&mut n, 6, 0);
        out(&mut n, 0, 0x26);
        assert_eq!(n.tx.len(), 1);
        assert_eq!(n.tx[0].len(), 64);
    }
}
