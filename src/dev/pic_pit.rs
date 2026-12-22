//! AT chipset timers and interrupt controllers: the 8259A master/slave PIC
//! pair and the 8254 PIT.

// ===================================================================== PIC
#[derive(Default, Clone)]
pub struct Pic8259 {
    pub irr: u8,
    pub isr: u8,
    pub imr: u8,
    pub base: u8,
    init_step: u8,
    need_icw4: bool,
    single: bool,
    pub auto_eoi: bool,
    read_isr: bool,
    poll: bool,
}

impl Pic8259 {
    fn write(&mut self, a0: bool, v: u8) {
        if !a0 {
            if v & 0x10 != 0 {
                // ICW1
                self.init_step = 1;
                self.need_icw4 = v & 1 != 0;
                self.single = v & 2 != 0;
                self.imr = 0;
                self.isr = 0;
                self.irr = 0;
                self.auto_eoi = false;
                self.read_isr = false;
            } else if v & 0x08 == 0 {
                // OCW2
                let cmd = v >> 5;
                match cmd {
                    1 | 5 => {
                        // non specific EOI (rotation is not modelled)
                        if self.isr != 0 {
                            let b = self.isr.trailing_zeros();
                            self.isr &= !(1 << b);
                        }
                    }
                    3 | 7 => self.isr &= !(1 << (v & 7)),
                    _ => {}
                }
            } else {
                // OCW3
                if v & 2 != 0 {
                    self.read_isr = v & 1 != 0;
                }
                self.poll = v & 4 != 0;
            }
        } else {
            match self.init_step {
                1 => {
                    self.base = v & 0xF8;
                    self.init_step = if self.single {
                        if self.need_icw4 { 3 } else { 0 }
                    } else {
                        2
                    };
                }
                2 => self.init_step = if self.need_icw4 { 3 } else { 0 },
                3 => {
                    self.auto_eoi = v & 2 != 0;
                    self.init_step = 0;
                }
                _ => self.imr = v,
            }
        }
    }
    fn read(&self, a0: bool) -> u8 {
        if a0 {
            self.imr
        } else if self.read_isr {
            self.isr
        } else {
            self.irr
        }
    }
    /// Highest priority pending request that is not masked or blocked.
    fn pending(&self) -> Option<u8> {
        let req = self.irr & !self.imr;
        if req == 0 {
            return None;
        }
        let irq = req.trailing_zeros() as u8;
        // blocked by an in-service interrupt of equal or higher priority?
        if self.isr != 0 && self.isr.trailing_zeros() as u8 <= irq {
            return None;
        }
        Some(irq)
    }
}

#[derive(Default, Clone)]
pub struct Pic {
    pub m: Pic8259,
    pub s: Pic8259,
}

impl Pic {
    pub fn new() -> Pic {
        let mut p = Pic::default();
        p.m.base = 0x08;
        p.s.base = 0x70;
        p
    }
    pub fn raise(&mut self, irq: u8) {
        if irq < 8 {
            self.m.irr |= 1 << irq;
        } else {
            self.s.irr |= 1 << (irq - 8);
        }
    }
    pub fn lower(&mut self, irq: u8) {
        if irq < 8 {
            self.m.irr &= !(1 << irq);
        } else {
            self.s.irr &= !(1 << (irq - 8));
        }
    }
    fn cascade(&mut self) {
        if self.s.pending().is_some() {
            self.m.irr |= 4;
        } else {
            self.m.irr &= !4;
        }
    }
    pub fn has_pending(&mut self) -> bool {
        self.cascade();
        self.m.pending().is_some()
    }
    /// Interrupt acknowledge: returns the vector number.
    pub fn ack(&mut self) -> Option<u8> {
        self.cascade();
        let irq = self.m.pending()?;
        if irq == 2 {
            let sirq = self.s.pending()?;
            self.s.irr &= !(1 << sirq);
            if !self.s.auto_eoi {
                self.s.isr |= 1 << sirq;
            }
            if !self.m.auto_eoi {
                self.m.isr |= 4;
            }
            self.cascade();
            return Some(self.s.base + sirq);
        }
        self.m.irr &= !(1 << irq);
        if !self.m.auto_eoi {
            self.m.isr |= 1 << irq;
        }
        Some(self.m.base + irq)
    }
    pub fn io_read(&mut self, port: u16) -> u8 {
        self.cascade();
        // poll command: acknowledge the highest pending request
        if port & 1 == 0 {
            let master = port == 0x20;
            let poll = if master { self.m.poll } else { self.s.poll };
            if poll {
                if master {
                    self.m.poll = false
                } else {
                    self.s.poll = false
                }
                let p = if master {
                    self.m.pending()
                } else {
                    self.s.pending()
                };
                return match p {
                    Some(irq) => {
                        let c = if master { &mut self.m } else { &mut self.s };
                        c.irr &= !(1 << irq);
                        c.isr |= 1 << irq;
                        0x80 | irq
                    }
                    None => 0,
                };
            }
        }
        match port {
            0x20 => self.m.read(false),
            0x21 => self.m.read(true),
            0xA0 => self.s.read(false),
            _ => self.s.read(true),
        }
    }
    pub fn io_write(&mut self, port: u16, v: u8) {
        match port {
            0x20 => self.m.write(false, v),
            0x21 => self.m.write(true, v),
            0xA0 => self.s.write(false, v),
            _ => self.s.write(true, v),
        }
    }
}

// ===================================================================== PIT
#[derive(Clone, Default)]
pub struct PitChannel {
    pub mode: u8,
    access: u8,
    pub reload: u32,
    count: u32,
    latch: Option<u16>,
    latch_hi_next: bool,
    write_hi_next: bool,
    write_lo: u8,
    pub out: bool,
    pub counting: bool,
    pub gate: bool,
    status_latch: Option<u8>,
    null_count: bool,
    // for square wave: phase in ticks within the period
    phase: u32,
}

impl PitChannel {
    fn period(&self) -> u32 {
        if self.reload == 0 {
            0x10000
        } else {
            self.reload
        }
    }
    fn load(&mut self) {
        self.null_count = false;
        match self.mode {
            0 => {
                self.count = self.period();
                self.out = false;
                self.counting = true;
            }
            1 | 5 => {
                self.out = true;
                self.counting = false;
            }
            2 | 3 => {
                if !self.counting {
                    self.count = self.period();
                    self.phase = 0;
                    self.out = true;
                    self.counting = true;
                }
            }
            4 => {
                self.count = self.period();
                self.out = true;
                self.counting = true;
            }
            _ => {}
        }
    }
    /// Advance by n ticks; returns number of rising edges of OUT.
    fn advance(&mut self, n: u32) -> u32 {
        if !self.counting || n == 0 {
            return 0;
        }
        let gated = !self.gate && matches!(self.mode, 0 | 2 | 3 | 4);
        if gated {
            return 0;
        }
        let p = self.period();
        match self.mode {
            0 | 1 | 4 | 5 => {
                if self.count > n {
                    self.count -= n;
                    0
                } else {
                    let was = self.out;
                    let rem = n - self.count;
                    self.count = (0x10000 - (rem % 0x10000)) & 0xFFFF;
                    match self.mode {
                        0 | 1 => {
                            self.out = true;
                            self.counting = self.mode == 0;
                            if !was { 1 } else { 0 }
                        }
                        _ => {
                            // strobe: a short low pulse; counts as an edge
                            self.out = true;
                            self.counting = false;
                            1
                        }
                    }
                }
            }
            2 => {
                let total = self.phase + n;
                let edges = total / p;
                self.phase = total % p;
                self.count = p - self.phase;
                self.out = true;
                edges
            }
            _ => {
                let total = self.phase + n;
                let edges = total / p;
                self.phase = total % p;
                let half = p.div_ceil(2);
                self.out = self.phase < half;
                self.count = if self.out {
                    p - 2 * self.phase
                } else {
                    p - 2 * (self.phase - half)
                } & 0xFFFF;
                edges
            }
        }
    }
    fn read_count(&self) -> u16 {
        match self.mode {
            2 => (self.period() - self.phase) as u16,
            3 => {
                let p = self.period();
                let half = p.div_ceil(2);
                let v = if self.phase < half {
                    p - 2 * self.phase
                } else {
                    p - 2 * (self.phase - half)
                };
                (v & 0xFFFE) as u16
            }
            _ => self.count as u16,
        }
    }
}

#[derive(Clone)]
pub struct Pit {
    pub ch: [PitChannel; 3],
}

impl Default for Pit {
    fn default() -> Self {
        Self::new()
    }
}

impl Pit {
    pub fn new() -> Pit {
        let mut p = Pit {
            ch: Default::default(),
        };
        p.ch[0].gate = true;
        p.ch[1].gate = true;
        p.ch[2].gate = false;
        p
    }
    /// Advance all channels. Returns true if channel 0 produced an IRQ0 edge.
    pub fn advance(&mut self, ticks: u32) -> u32 {
        let e = self.ch[0].advance(ticks);
        self.ch[1].advance(ticks);
        self.ch[2].advance(ticks);
        e
    }
    pub fn io_write(&mut self, port: u16, v: u8) {
        let i = (port & 3) as usize;
        if i == 3 {
            let c = (v >> 6) as usize;
            if c == 3 {
                // read-back command (8254)
                for k in 0..3 {
                    if v & (2 << k) != 0 {
                        if v & 0x20 == 0 {
                            self.ch[k].latch = Some(self.ch[k].read_count());
                            self.ch[k].latch_hi_next = false;
                        }
                        if v & 0x10 == 0 {
                            let ch = &self.ch[k];
                            let st = (ch.out as u8) << 7
                                | (ch.null_count as u8) << 6
                                | ch.access << 4
                                | ch.mode << 1;
                            self.ch[k].status_latch = Some(st);
                        }
                    }
                }
                return;
            }
            let acc = (v >> 4) & 3;
            if acc == 0 {
                let val = self.ch[c].read_count();
                self.ch[c].latch = Some(val);
                self.ch[c].latch_hi_next = false;
                return;
            }
            let ch = &mut self.ch[c];
            ch.access = acc;
            let mut m = (v >> 1) & 7;
            if m > 5 {
                m -= 4;
            }
            ch.mode = m;
            ch.write_hi_next = false;
            ch.latch_hi_next = false;
            ch.counting = false;
            ch.null_count = true;
            ch.out = m != 0;
            return;
        }
        let ch = &mut self.ch[i];
        match ch.access {
            1 => {
                ch.reload = v as u32;
                ch.counting = false;
                ch.load();
            }
            2 => {
                ch.reload = (v as u32) << 8;
                ch.counting = false;
                ch.load();
            }
            _ => {
                if !ch.write_hi_next {
                    ch.write_lo = v;
                    ch.write_hi_next = true;
                    if ch.mode == 0 {
                        ch.counting = false;
                    }
                } else {
                    ch.write_hi_next = false;
                    ch.reload = ch.write_lo as u32 | (v as u32) << 8;
                    if ch.mode == 0 || ch.mode == 4 {
                        ch.counting = false;
                    }
                    ch.load();
                }
            }
        }
    }
    pub fn io_read(&mut self, port: u16) -> u8 {
        let i = (port & 3) as usize;
        if i == 3 {
            return 0xFF;
        }
        let ch = &mut self.ch[i];
        if let Some(s) = ch.status_latch.take() {
            return s;
        }
        let val = match ch.latch {
            Some(l) => l,
            None => ch.read_count(),
        };
        match ch.access {
            1 => {
                ch.latch = None;
                val as u8
            }
            2 => {
                ch.latch = None;
                (val >> 8) as u8
            }
            _ => {
                if !ch.latch_hi_next {
                    ch.latch_hi_next = true;
                    if ch.latch.is_none() {
                        ch.latch = Some(val);
                    }
                    val as u8
                } else {
                    ch.latch_hi_next = false;
                    ch.latch = None;
                    (val >> 8) as u8
                }
            }
        }
    }
    pub fn set_gate2(&mut self, g: bool) {
        let ch = &mut self.ch[2];
        if g && !ch.gate {
            // rising edge on the gate retriggers modes 1, 2, 3, 5
            match ch.mode {
                1 | 5 => {
                    ch.count = ch.period();
                    ch.out = ch.mode == 5;
                    if ch.mode == 1 {
                        ch.out = false;
                    }
                    ch.counting = true;
                }
                2 | 3 => {
                    ch.phase = 0;
                    ch.count = ch.period();
                    ch.out = true;
                }
                _ => {}
            }
        }
        ch.gate = g;
    }
}
