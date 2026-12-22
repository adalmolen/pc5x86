//! MC146818 real time clock with 128 bytes of CMOS RAM.
//!
//! The clock runs on emulated time: it starts at the host's local time when
//! the machine is switched on and then advances with the emulation, so pause,
//! Turbo and `--fast` stay consistent. The guest may set it; the difference
//! is kept as an offset.

use crate::hosttime;

/// Setup options kept in the CMOS (bytes 38h-3Fh, own checksum at 3Fh).
pub const OPT_BOOT: usize = 0x38; // boot order: 0 = A,C,CD  1 = C,A,CD  2 = CD,C,A  3 = C only
pub const OPT_FLAGS: usize = 0x39; // bit0 built-in mouse driver, bit1 turbo at power-on, bit2 quick boot
pub const OPT_SUM: usize = 0x3F;

pub struct Cmos {
    pub ram: [u8; 128],
    pub index: u8,
    pub nmi_disabled: bool,
    /// local time (seconds since 1970) at emulated time 0, plus guest offset
    base: i64,
    pub now: u64,
    next_periodic: u64,
    last_second: i64,
}

fn bcd(v: i64) -> u8 {
    (((v / 10) << 4) | (v % 10)) as u8
}

impl Cmos {
    /// Create a CMOS from the saved image (if any) and fill in the hardware
    /// configuration bytes.
    pub fn new(saved: Option<&[u8]>) -> Cmos {
        let mut ram = [0u8; 128];
        let valid = saved.is_some_and(|s| s.len() == 128);
        if let Some(s) = saved.filter(|_| valid) {
            ram.copy_from_slice(s);
        }
        let mut c = Cmos {
            ram,
            index: 0,
            nmi_disabled: false,
            base: hosttime::local_now(),
            now: 0,
            next_periodic: 0,
            last_second: 0,
        };
        if !valid || !c.options_valid() {
            c.load_defaults();
        }
        c.ram[0x0A] = 0x26;
        c.ram[0x0B] = 0x02; // 24 hour, BCD
        c.ram[0x0C] = 0;
        c.ram[0x0D] = 0x80; // battery good
        c.ram[0x0E] = 0;
        c.ram[0x0F] = 0;
        c.config_bytes();
        c
    }

    pub fn load_defaults(&mut self) {
        self.ram[0x10] = 0x40; // A: 1.44 MB, no B:
        self.ram[OPT_BOOT] = 0;
        self.ram[OPT_FLAGS] = 0x03; // mouse driver on, turbo on
        self.fix_options_sum();
    }

    pub fn options_valid(&self) -> bool {
        self.ram[OPT_SUM] == self.options_sum()
    }

    fn options_sum(&self) -> u8 {
        self.ram[OPT_BOOT..OPT_SUM]
            .iter()
            .fold(0x5Au8, |a, &b| a.wrapping_add(b))
    }

    pub fn fix_options_sum(&mut self) {
        self.ram[OPT_SUM] = self.options_sum();
    }

    /// Hardware description bytes and the standard checksum.
    pub fn config_bytes(&mut self) {
        let base_kb = 640u16;
        let ext_kb = 7168u16;
        self.ram[0x12] = 0xF0; // drive C: extended type, no second (D: is reported by the BIOS itself)
        self.ram[0x19] = 47;
        self.ram[0x1A] = 0;
        self.ram[0x14] = 0x02 | if self.ram[0x10] & 0xF0 != 0 { 0x01 } else { 0 }; // FPU, floppy present, VGA (00)
        self.ram[0x15] = base_kb as u8;
        self.ram[0x16] = (base_kb >> 8) as u8;
        self.ram[0x17] = ext_kb as u8;
        self.ram[0x18] = (ext_kb >> 8) as u8;
        self.ram[0x30] = ext_kb as u8;
        self.ram[0x31] = (ext_kb >> 8) as u8;
        self.fix_checksum();
    }

    pub fn fix_checksum(&mut self) {
        let sum: u16 = self.ram[0x10..=0x2D].iter().map(|&b| b as u16).sum();
        self.ram[0x2E] = (sum >> 8) as u8;
        self.ram[0x2F] = sum as u8;
        self.fix_options_sum();
    }

    /// Re-read the host clock (cold boot).
    pub fn resync(&mut self) {
        self.base = hosttime::local_now() - (self.now / 1_000_000_000) as i64;
    }

    fn time(&self) -> i64 {
        self.base + (self.now / 1_000_000_000) as i64
    }

    pub fn write_index(&mut self, v: u8) {
        self.index = v & 0x7F;
        self.nmi_disabled = v & 0x80 != 0;
    }

    fn enc(&self, v: i64) -> u8 {
        if self.ram[0x0B] & 0x04 != 0 {
            v as u8
        } else {
            bcd(v)
        }
    }

    fn dec(&self, v: u8) -> i64 {
        if self.ram[0x0B] & 0x04 != 0 {
            v as i64
        } else {
            ((v >> 4) * 10 + (v & 15)) as i64
        }
    }

    pub fn read_data(&mut self) -> u8 {
        let (y, mo, d, h, mi, s, wd) = hosttime::split(self.time());
        let i = self.index as usize;
        match i {
            0x00 => self.enc(s),
            0x02 => self.enc(mi),
            0x04 => {
                if self.ram[0x0B] & 0x02 != 0 {
                    self.enc(h)
                } else {
                    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
                    self.enc(h12) | if h >= 12 { 0x80 } else { 0 }
                }
            }
            0x06 => self.enc(wd + 1),
            0x07 => self.enc(d),
            0x08 => self.enc(mo),
            0x09 => self.enc(y % 100),
            0x32 => self.enc(y / 100),
            0x0A => {
                // update in progress during the last 244 us of each second
                let frac = self.now % 1_000_000_000;
                let uip = if frac >= 1_000_000_000 - 244_000 {
                    0x80
                } else {
                    0
                };
                (self.ram[0x0A] & 0x7F) | uip
            }
            0x0C => {
                let v = self.ram[0x0C];
                self.ram[0x0C] = 0;
                v
            }
            _ => self.ram[i],
        }
    }

    pub fn write_data(&mut self, v: u8) {
        let i = self.index as usize;
        match i {
            0x00 | 0x02 | 0x04 | 0x07 | 0x08 | 0x09 | 0x32 => {
                let (y, mo, d, h, mi, s, _) = hosttime::split(self.time());
                let mut f = [y, mo, d, h, mi, s];
                let val = self.dec(
                    v & if i == 4 && self.ram[0x0B] & 2 == 0 {
                        0x7F
                    } else {
                        0xFF
                    },
                );
                match i {
                    0x00 => f[5] = val.min(59),
                    0x02 => f[4] = val.min(59),
                    0x04 => {
                        f[3] = if self.ram[0x0B] & 2 != 0 {
                            val.min(23)
                        } else {
                            (val % 12) + if v & 0x80 != 0 { 12 } else { 0 }
                        }
                    }
                    0x07 => f[2] = val.clamp(1, 31),
                    0x08 => f[1] = val.clamp(1, 12),
                    0x09 => f[0] = (y / 100) * 100 + val,
                    _ => f[0] = val * 100 + y % 100,
                }
                let t = hosttime::days_from_civil(f[0], f[1], f[2]) * 86400
                    + f[3] * 3600
                    + f[4] * 60
                    + f[5];
                self.base += t - self.time();
            }
            0x0A => self.ram[0x0A] = v & 0x7F,
            0x0C | 0x0D => {}
            _ => self.ram[i] = v,
        }
    }

    /// Advance to `now` (ns). Returns true when IRQ 8 should be raised.
    pub fn tick(&mut self, now: u64) -> bool {
        self.now = now;
        let b = self.ram[0x0B];
        let mut irq = false;
        if b & 0x40 != 0 {
            let rate = self.ram[0x0A] & 0x0F;
            if rate != 0 {
                let rate = if rate < 3 { rate + 7 } else { rate };
                let period = (1_000_000_000u64 << (rate - 1)) / 32768;
                if self.next_periodic == 0 || self.next_periodic > now + period {
                    self.next_periodic = now + period;
                }
                if now >= self.next_periodic {
                    self.next_periodic += period * ((now - self.next_periodic) / period + 1);
                    self.ram[0x0C] |= 0x40;
                    irq = true;
                }
            }
        } else {
            self.next_periodic = 0;
        }
        let sec = self.time();
        if sec != self.last_second {
            self.last_second = sec;
            self.ram[0x0C] |= 0x10;
            if b & 0x10 != 0 {
                irq = true;
            }
            let (_, _, _, h, mi, s, _) = hosttime::split(sec);
            let m =
                |reg: usize, v: i64| self.ram[reg] & 0xC0 == 0xC0 || self.ram[reg] == self.enc(v);
            if m(0x01, s) && m(0x03, mi) && m(0x05, h) {
                self.ram[0x0C] |= 0x20;
                if b & 0x20 != 0 {
                    irq = true;
                }
            }
        }
        if irq {
            self.ram[0x0C] |= 0x80;
        }
        irq
    }

    /// Next emulated time at which `tick` may raise an interrupt.
    pub fn next_event(&self) -> u64 {
        if self.ram[0x0B] & 0x70 == 0 {
            return u64::MAX;
        }
        let next_sec = (self.now / 1_000_000_000 + 1) * 1_000_000_000;
        if self.ram[0x0B] & 0x40 != 0 && self.next_periodic != 0 {
            self.next_periodic.min(next_sec)
        } else {
            next_sec
        }
    }
}
