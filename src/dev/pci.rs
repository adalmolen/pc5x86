//! PCI configuration mechanism #1 (CF8h/CFCh) with a host bridge and the
//! S3 Trio64 on bus 0.

pub const VGA_DEV: u8 = 0x0A;

pub struct Pci {
    pub addr: u32,
    host: [u8; 256],
    vga: [u8; 256],
}

impl Default for Pci {
    fn default() -> Self {
        Self::new()
    }
}

impl Pci {
    pub fn new() -> Pci {
        let mut p = Pci {
            addr: 0,
            host: [0; 256],
            vga: [0; 256],
        };
        p.reset();
        p
    }

    pub fn reset(&mut self) {
        let h = &mut self.host;
        *h = [0; 256];
        // host bridge (486 PCI chipset)
        h[0..4].copy_from_slice(&[0x39, 0x10, 0x96, 0x04]);
        h[4] = 0x07;
        h[6] = 0x00;
        h[7] = 0x02;
        h[8] = 0x31; // revision
        h[0x0A] = 0x00;
        h[0x0B] = 0x06; // bridge / host
        h[0x0D] = 0x20;
        let v = &mut self.vga;
        *v = [0; 256];
        v[0..4].copy_from_slice(&[0x33, 0x53, 0x11, 0x88]);
        v[4] = 0x03; // I/O and memory decoding
        v[6] = 0x00;
        v[7] = 0x02;
        v[8] = 0x00;
        v[0x0A] = 0x00;
        v[0x0B] = 0x03; // display / VGA
        v[0x10..0x14].copy_from_slice(&0xE000_0000u32.to_le_bytes());
        v[0x2C..0x30].copy_from_slice(&[0x33, 0x53, 0x11, 0x88]);
        v[0x3C] = 0xFF;
        v[0x3D] = 0x01;
    }

    fn space(&mut self) -> Option<&mut [u8; 256]> {
        if self.addr & 0x8000_0000 == 0 {
            return None;
        }
        let bus = (self.addr >> 16) & 0xFF;
        let dev = ((self.addr >> 11) & 0x1F) as u8;
        let func = (self.addr >> 8) & 7;
        if bus != 0 || func != 0 {
            return None;
        }
        match dev {
            0 => Some(&mut self.host),
            VGA_DEV => Some(&mut self.vga),
            _ => None,
        }
    }

    pub fn read(&mut self, port: u16, size: u8) -> u32 {
        if (0xCF8..0xCFC).contains(&port) {
            let v = self.addr >> ((port - 0xCF8) * 8);
            return v;
        }
        let off = ((self.addr & 0xFC) as usize) + (port - 0xCFC) as usize;
        let Some(s) = self.space() else {
            return 0xFFFF_FFFF;
        };
        let mut v = 0u32;
        for i in 0..size as usize {
            v |= (s[(off + i) & 0xFF] as u32) << (i * 8);
        }
        v
    }

    /// Returns the new linear frame buffer base if the VGA BAR changed.
    pub fn write(&mut self, port: u16, size: u8, v: u32) -> Option<u32> {
        if (0xCF8..0xCFC).contains(&port) {
            if port == 0xCF8 && size == 4 {
                self.addr = v;
            } else {
                let sh = (port - 0xCF8) * 8;
                let mask = if size == 4 {
                    u32::MAX
                } else {
                    ((1u64 << (size * 8)) - 1) as u32
                };
                self.addr = (self.addr & !(mask << sh)) | (v & mask) << sh;
            }
            return None;
        }
        let off = ((self.addr & 0xFC) as usize) + (port - 0xCFC) as usize;
        let is_vga = (self.addr >> 11) & 0x1F == VGA_DEV as u32;
        let Some(s) = self.space() else { return None };
        for i in 0..size as usize {
            let r = (off + i) & 0xFF;
            let b = (v >> (i * 8)) as u8;
            match r {
                0x00..=0x03 | 0x06 | 0x08..=0x0B | 0x0E | 0x2C..=0x2F | 0x3D => {}
                // BAR0: 64 MB memory region
                0x10 | 0x11 | 0x12 => s[r] = 0,
                0x13 => s[r] = b & 0xFC,
                0x30..=0x33 => s[r] = 0,
                _ => s[r] = b,
            }
        }
        if is_vga && (0x10..0x14).contains(&(off & 0xFC)) {
            return Some(u32::from_le_bytes([s[0x10], s[0x11], s[0x12], s[0x13]]));
        }
        None
    }

    pub fn vga_bar(&self) -> u32 {
        u32::from_le_bytes([
            self.vga[0x10],
            self.vga[0x11],
            self.vga[0x12],
            self.vga[0x13],
        ])
    }

    /// (bus/dev/fn, vendor, device, class) for the POST device list.
    pub fn devices(&self) -> Vec<(u8, u16, u16, u32)> {
        let id = |s: &[u8; 256]| {
            (
                u16::from_le_bytes([s[0], s[1]]),
                u16::from_le_bytes([s[2], s[3]]),
                (s[0x0B] as u32) << 16 | (s[0x0A] as u32) << 8 | s[9] as u32,
            )
        };
        let (hv, hd, hc) = id(&self.host);
        let (vv, vd, vc) = id(&self.vga);
        vec![(0, hv, hd, hc), (VGA_DEV, vv, vd, vc)]
    }
}
