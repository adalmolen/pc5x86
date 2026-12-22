//! The two 8237A DMA controllers of the AT: channels 0-3 transfer bytes,
//! channels 4-7 (second controller at C0h-DFh) transfer 16-bit words, with
//! 128 KB pages and word addresses. Channel 4 is the cascade.

#[derive(Clone, Default)]
pub struct DmaChannel {
    pub base_addr: u16,
    pub base_count: u16,
    pub addr: u16,
    pub count: u16,
    pub mode: u8,
    pub page: u8,
    pub masked: bool,
    pub request: bool,
}

#[derive(Clone)]
pub struct Dma {
    pub ch: [DmaChannel; 8],
    flipflop: [bool; 2],
    status: [u8; 2],
    page_extra: [u8; 16],
    temp: [u8; 2],
}

impl Default for Dma {
    fn default() -> Self {
        Self::new()
    }
}

/// Page register port for each channel.
const PAGE_PORT: [u16; 8] = [0x87, 0x83, 0x81, 0x82, 0x8F, 0x8B, 0x89, 0x8A];

impl Dma {
    pub fn new() -> Dma {
        let mut d = Dma {
            ch: Default::default(),
            flipflop: [false; 2],
            status: [0; 2],
            page_extra: [0; 16],
            temp: [0; 2],
        };
        for c in d.ch.iter_mut() {
            c.masked = true;
        }
        d.ch[4].masked = false;
        d
    }

    pub fn reset(&mut self) {
        *self = Dma::new();
    }

    fn ctrl_write(&mut self, ctl: usize, reg: u16, v: u8) {
        let b = ctl * 4;
        match reg {
            0..=7 => {
                let c = b + (reg >> 1) as usize;
                let ff = self.flipflop[ctl];
                let ch = &mut self.ch[c];
                let is_count = reg & 1 != 0;
                let target = if is_count {
                    &mut ch.base_count
                } else {
                    &mut ch.base_addr
                };
                if !ff {
                    *target = (*target & 0xFF00) | v as u16;
                } else {
                    *target = (*target & 0x00FF) | (v as u16) << 8;
                }
                if is_count {
                    ch.count = ch.base_count;
                } else {
                    ch.addr = ch.base_addr;
                }
                self.flipflop[ctl] = !ff;
            }
            8 => {} // command register
            9 => self.ch[b + (v & 3) as usize].request = v & 4 != 0,
            10 => self.ch[b + (v & 3) as usize].masked = v & 4 != 0,
            11 => self.ch[b + (v & 3) as usize].mode = v,
            12 => self.flipflop[ctl] = false,
            13 => {
                self.flipflop[ctl] = false;
                self.status[ctl] = 0;
                for c in &mut self.ch[b..b + 4] {
                    c.masked = true;
                }
                if ctl == 1 {
                    self.ch[4].masked = false;
                }
            }
            14 => {
                for c in &mut self.ch[b..b + 4] {
                    c.masked = false;
                }
            }
            _ => {
                for (i, c) in self.ch[b..b + 4].iter_mut().enumerate() {
                    c.masked = v & (1 << i) != 0;
                }
            }
        }
    }

    fn ctrl_read(&mut self, ctl: usize, reg: u16) -> u8 {
        let b = ctl * 4;
        match reg {
            0..=7 => {
                let ch = &self.ch[b + (reg >> 1) as usize];
                let v = if reg & 1 != 0 { ch.count } else { ch.addr };
                let ff = self.flipflop[ctl];
                self.flipflop[ctl] = !ff;
                if !ff { v as u8 } else { (v >> 8) as u8 }
            }
            8 => {
                let mut s = self.status[ctl];
                for i in 0..4 {
                    if self.ch[b + i].request {
                        s |= 0x10 << i;
                    }
                }
                self.status[ctl] &= 0xF0;
                s
            }
            13 => self.temp[ctl],
            15 => {
                let mut m = 0xF0;
                for i in 0..4 {
                    if self.ch[b + i].masked {
                        m |= 1 << i;
                    }
                }
                m
            }
            _ => 0xFF,
        }
    }

    pub fn io_write(&mut self, port: u16, v: u8) {
        match port {
            0x00..=0x0F => self.ctrl_write(0, port, v),
            0xC0..=0xDF => self.ctrl_write(1, (port - 0xC0) >> 1, v),
            0x80..=0x8F => {
                if let Some(c) = PAGE_PORT.iter().position(|&p| p == port) {
                    self.ch[c].page = v;
                } else {
                    self.page_extra[(port & 15) as usize] = v;
                }
            }
            _ => {}
        }
    }

    pub fn io_read(&mut self, port: u16) -> u8 {
        match port {
            0x00..=0x0F => self.ctrl_read(0, port),
            0xC0..=0xDF => self.ctrl_read(1, (port - 0xC0) >> 1),
            0x80..=0x8F => match PAGE_PORT.iter().position(|&p| p == port) {
                Some(c) => self.ch[c].page,
                None => self.page_extra[(port & 15) as usize],
            },
            _ => 0xFF,
        }
    }

    pub fn active(&self, c: usize) -> bool {
        !self.ch[c].masked
    }

    /// Direction of the channel's transfers: true = memory to device (read).
    pub fn is_read(&self, c: usize) -> bool {
        self.ch[c].mode & 0x0C == 0x08
    }

    /// Advance a channel by one transfer unit (a byte on 0-3, a word on 5-7).
    /// Returns the physical address and whether terminal count was reached.
    pub fn next_addr(&mut self, c: usize) -> Option<(u32, bool)> {
        let ch = &mut self.ch[c];
        if ch.masked {
            return None;
        }
        let a = if c < 4 {
            (ch.page as u32) << 16 | ch.addr as u32
        } else {
            ((ch.page as u32 & 0xFE) << 16) | (ch.addr as u32) << 1
        };
        if ch.mode & 0x20 != 0 {
            ch.addr = ch.addr.wrapping_sub(1);
        } else {
            ch.addr = ch.addr.wrapping_add(1);
        }
        let (n, tc) = ch.count.overflowing_sub(1);
        ch.count = n;
        if tc {
            self.status[c / 4] |= 1 << (c & 3);
            if ch.mode & 0x10 != 0 {
                ch.addr = ch.base_addr;
                ch.count = ch.base_count;
            } else {
                ch.masked = true;
            }
        }
        Some((a, tc))
    }

    /// Number of units left before terminal count (count + 1).
    pub fn remaining(&self, c: usize) -> u32 {
        self.ch[c].count as u32 + 1
    }
}
