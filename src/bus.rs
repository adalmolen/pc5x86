//! System bus of the PC-5x86: physical memory map and I/O port decoding.
//!
//! Memory map:
//! - 000000-09FFFF conventional RAM
//! - 0A0000-0BFFFF VGA window
//! - 0C0000-0C7FFF video BIOS ROM
//! - 0C8000-0DFFFF free upper memory (open bus, used by EMM386 for UMBs)
//! - 0E0000-0FFFFF system BIOS ROM (128 KB)
//! - 100000-7FFFFF extended RAM
//! - E0000000-E03FFFFF S3 linear frame buffer
//! - FFFE0000-FFFFFFFF system BIOS ROM alias (reset vector)

use crate::machine::Devices;

pub const RAM_SIZE: usize = 8 * 1024 * 1024;
/// Memory sizes the settings accept (MB).
pub const RAM_MB_MIN: u32 = 2;
pub const RAM_MB_MAX: u32 = 64;
pub const LFB_BASE: u32 = 0xE000_0000;

pub struct Bus {
    pub ram: Vec<u8>,
    pub sysrom: Vec<u8>,
    pub vgarom: Vec<u8>,
    pub a20: bool,
    /// flat RAM without devices (CPU test harness)
    pub flat: bool,
    pub dev: Box<Devices>,
    /// pages that hold decoded code (self-modifying code detection)
    pub post_code: u8,
    /// port writes recorded in flat (test) mode
    pub flat_io: Vec<(u16, u32)>,
    /// CPU cycle counter at the time of the current I/O access
    pub cycles: u64,
}

impl Bus {
    /// Extended memory above 1 MB in KB.
    pub fn ext_kb(&self) -> u32 {
        (self.ram.len() as u32 / 1024).saturating_sub(1024)
    }

    pub fn new(ram_size: usize) -> Bus {
        Bus {
            ram: vec![0; ram_size],
            sysrom: vec![0xFF; 0x20000],
            vgarom: vec![0xFF; 0x8000],
            a20: false,
            flat: false,
            dev: Box::new(Devices::new()),
            post_code: 0,
            flat_io: Vec::new(),
            cycles: 0,
        }
    }

    /// Flat 16 MB memory for the CPU test harness.
    pub fn new_flat() -> Bus {
        let mut b = Bus::new(16 * 1024 * 1024);
        b.flat = true;
        b.a20 = true;
        b
    }

    #[inline]
    pub fn is_ram_page(&self, p: u32) -> bool {
        if self.flat {
            return (p as usize) < self.ram.len();
        }
        (p as usize) < self.ram.len() && !(0xA_0000..0x10_0000).contains(&p)
    }

    #[inline]
    pub fn is_rom(&self, p: u32) -> bool {
        (0xE_0000..0x10_0000).contains(&p) || (0xC_0000..0xC_8000).contains(&p) || p >= 0xFFFE_0000
    }

    // ------------------------------------------------------------- memory
    #[inline]
    pub fn read_phys8(&mut self, a: u32) -> u8 {
        let i = a as usize;
        if self.flat {
            return if i < self.ram.len() {
                self.ram[i]
            } else if a >= 0xFFFE_0000 {
                self.sysrom[(a - 0xFFFE_0000) as usize]
            } else {
                0xFF
            };
        }
        if i < 0xA_0000 || (0x10_0000..self.ram.len()).contains(&i) {
            return self.ram[i];
        }
        self.read_slow(a)
    }

    #[cold]
    fn read_slow(&mut self, a: u32) -> u8 {
        match a {
            0xA_0000..=0xB_FFFF => self.dev.vga.mem_read(a),
            0xC_0000..=0xC_7FFF => self.vgarom[(a - 0xC_0000) as usize],
            0xE_0000..=0xF_FFFF => self.sysrom[(a - 0xE_0000) as usize],
            0xFFFE_0000..=0xFFFF_FFFF => self.sysrom[(a - 0xFFFE_0000) as usize],
            _ if (LFB_BASE..LFB_BASE + 0x40_0000).contains(&a) => self.dev.vga.lfb_read(a - LFB_BASE),
            _ => 0xFF,
        }
    }

    #[inline]
    pub fn write_phys8(&mut self, a: u32, v: u8) {
        let i = a as usize;
        if self.flat {
            if i < self.ram.len() {
                self.ram[i] = v;
            }
            return;
        }
        if i < 0xA_0000 || (0x10_0000..self.ram.len()).contains(&i) {
            self.ram[i] = v;
            return;
        }
        self.write_slow(a, v)
    }

    #[cold]
    fn write_slow(&mut self, a: u32, v: u8) {
        match a {
            0xA_0000..=0xB_FFFF => self.dev.vga.mem_write(a, v),
            _ if (LFB_BASE..LFB_BASE + 0x40_0000).contains(&a) => self.dev.vga.lfb_write(a - LFB_BASE, v),
            _ => {}
        }
    }

    #[inline]
    pub fn read_phys16(&mut self, a: u32) -> u16 {
        let i = a as usize;
        if (a & 0xFFF) <= 0xFFE && (i < 0xA_0000 || (self.flat || i >= 0x10_0000) && i + 1 < self.ram.len()) {
            return u16::from_le_bytes([self.ram[i], self.ram[i + 1]]);
        }
        self.read_phys8(a) as u16 | (self.read_phys8(a.wrapping_add(1)) as u16) << 8
    }
    #[inline]
    pub fn read_phys32(&mut self, a: u32) -> u32 {
        let i = a as usize;
        if (a & 0xFFF) <= 0xFFC && (i + 3 < 0xA_0000 || (self.flat || i >= 0x10_0000) && i + 3 < self.ram.len()) {
            return u32::from_le_bytes([self.ram[i], self.ram[i + 1], self.ram[i + 2], self.ram[i + 3]]);
        }
        self.read_phys16(a) as u32 | (self.read_phys16(a.wrapping_add(2)) as u32) << 16
    }
    #[inline]
    pub fn write_phys16(&mut self, a: u32, v: u16) {
        let i = a as usize;
        if (a & 0xFFF) <= 0xFFE && (i + 1 < 0xA_0000 || (self.flat || i >= 0x10_0000) && i + 1 < self.ram.len()) {
            self.ram[i..i + 2].copy_from_slice(&v.to_le_bytes());
            return;
        }
        self.write_phys8(a, v as u8);
        self.write_phys8(a.wrapping_add(1), (v >> 8) as u8);
    }
    #[inline]
    pub fn write_phys32(&mut self, a: u32, v: u32) {
        let i = a as usize;
        if (a & 0xFFF) <= 0xFFC && (i + 3 < 0xA_0000 || (self.flat || i >= 0x10_0000) && i + 3 < self.ram.len()) {
            self.ram[i..i + 4].copy_from_slice(&v.to_le_bytes());
            return;
        }
        self.write_phys16(a, v as u16);
        self.write_phys16(a.wrapping_add(2), (v >> 16) as u16);
    }

    // ------------------------------------------------------------- I/O
    pub fn io_read(&mut self, port: u16, sz: u8) -> u32 {
        if self.flat {
            return match sz {
                1 => 0xFF,
                2 => 0xFFFF,
                _ => 0xFFFF_FFFF,
            };
        }
        crate::machine::io_read(self, port, sz)
    }

    pub fn io_write(&mut self, port: u16, sz: u8, v: u32) {
        if self.flat {
            if self.flat_io.len() < 1 << 20 {
                self.flat_io.push((port, v));
            }
            return;
        }
        crate::machine::io_write(self, port, sz, v)
    }

    /// FERR# from the FPU: IRQ 13.
    pub fn fpu_irq(&mut self) {
        if !self.flat {
            self.dev.pic.raise(13);
        }
    }
}
