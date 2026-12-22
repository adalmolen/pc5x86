//! Built-in x87 floating point unit of the 486 with real 80-bit arithmetic.

use super::exec::Ea;
use super::f80::{self, Big, C1_UP, Class, DE, Env, F80, IE, OE, PE, UE, ZE};
use super::*;

const C0: u16 = 0x0100;
const C1: u16 = 0x0200;
const C2: u16 = 0x0400;
const C3: u16 = 0x4000;
const SF_: u16 = 0x0040;
const ES_: u16 = 0x0080;
const B_: u16 = 0x8000;

pub const BIG_PI: Big = Big {
    sign: false,
    e: 1,
    m: 0xc90fdaa22168c234c4c6628b80dc1cd1,
};
pub const BIG_LN2: Big = Big {
    sign: false,
    e: -1,
    m: 0xb17217f7d1cf79abc9e3b39803f2f6af,
};
pub const BIG_LOG2E: Big = Big {
    sign: false,
    e: 0,
    m: 0xb8aa3b295c17f0bbbe87fed0691d3e88,
};
pub const BIG_LOG2T: Big = Big {
    sign: false,
    e: 1,
    m: 0xd49a784bcd1b8afe492bf6ff4dafdb4c,
};
pub const BIG_LG2: Big = Big {
    sign: false,
    e: -2,
    m: 0x9a209a84fbcff7988f8959ac0b7c9178,
};
pub const BIG_LN10: Big = Big {
    sign: false,
    e: 1,
    m: 0x935d8dddaaa8ac16ea56d62b82d30a28,
};

#[derive(Clone)]
pub struct Fpu {
    pub regs: [F80; 8],
    /// tag word, 2 bits per physical register
    pub tag: u16,
    pub top: u8,
    pub cw: u16,
    /// status word without TOP
    pub sw: u16,
    pub fip: u32,
    pub fcs: u16,
    pub fop: u16,
    pub fdp: u32,
    pub fds: u16,
    /// FERR# asserted (IRQ 13 request for the old-style error reporting)
    pub ferr: bool,
}

impl Default for Fpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Fpu {
    pub fn new() -> Fpu {
        let mut f = Fpu {
            regs: [F80::ZERO; 8],
            tag: 0xFFFF,
            top: 0,
            cw: 0x037F,
            sw: 0,
            fip: 0,
            fcs: 0,
            fop: 0,
            fdp: 0,
            fds: 0,
            ferr: false,
        };
        f.init();
        f
    }
    pub fn init(&mut self) {
        self.cw = 0x037F;
        self.sw = 0;
        self.top = 0;
        self.tag = 0xFFFF;
        self.fip = 0;
        self.fcs = 0;
        self.fop = 0;
        self.fdp = 0;
        self.fds = 0;
        self.ferr = false;
    }
    pub fn status(&self) -> u16 {
        (self.sw & !0x3800) | ((self.top as u16 & 7) << 11)
    }
    fn env(&self) -> Env {
        let prec = match (self.cw >> 8) & 3 {
            0 => 24,
            2 => 53,
            _ => 64,
        };
        Env {
            rc: ((self.cw >> 10) & 3) as u8,
            prec,
        }
    }
    fn rc(&self) -> u8 {
        ((self.cw >> 10) & 3) as u8
    }
    #[inline]
    fn phys(&self, i: u8) -> usize {
        ((self.top + i) & 7) as usize
    }
    fn tag_of(v: F80) -> u16 {
        match v.class() {
            Class::Zero => 1,
            Class::Normal => 0,
            _ => 2,
        }
    }
    fn is_empty(&self, i: u8) -> bool {
        let p = self.phys(i);
        (self.tag >> (2 * p)) & 3 == 3
    }
    fn set_tag(&mut self, p: usize, t: u16) {
        self.tag = (self.tag & !(3 << (2 * p))) | (t << (2 * p));
    }
    pub fn st(&self, i: u8) -> F80 {
        self.regs[self.phys(i)]
    }
    fn set_st(&mut self, i: u8, v: F80) {
        let p = self.phys(i);
        self.regs[p] = v;
        self.set_tag(p, Self::tag_of(v));
    }
    fn free(&mut self, i: u8) {
        let p = self.phys(i);
        self.set_tag(p, 3);
    }
    fn pop(&mut self) {
        let p = self.phys(0);
        self.set_tag(p, 3);
        self.top = (self.top + 1) & 7;
    }
    fn masked(&self, f: u16) -> bool {
        self.cw & f & 0x3F == f & 0x3F
    }
    /// Record exception flags; returns true if an unmasked invalid/zero/
    /// denormal exception occurred (result must not be stored).
    fn signal(&mut self, flags: u16) -> bool {
        let ex = flags & 0x3F;
        if flags & C1_UP != 0 && ex & PE != 0 {
            self.sw |= C1;
        }
        if ex == 0 {
            return false;
        }
        self.sw |= ex | (flags & SF_);
        let unmasked = ex & !self.cw & 0x3F;
        if unmasked != 0 {
            self.sw |= ES_ | B_;
            self.ferr = true;
            if std::env::var_os("PC5X86_TRACE_FPU").is_some() {
                eprintln!(
                    "fpu: unmasked {ex:02X} at {:04X}:{:08X} op {:03X} cw {:04X} sw {:04X} top {} tag {:04X} regs {:?}",
                    self.fcs, self.fip, self.fop, self.cw, self.sw, self.top, self.tag, self.regs
                );
            }
        }
        unmasked & (IE | ZE | DE) != 0
    }
    fn total_tag(&self) -> u16 {
        // full tag word with recomputed non-empty tags
        let mut t = 0u16;
        for p in 0..8 {
            let cur = (self.tag >> (2 * p)) & 3;
            let v = if cur == 3 {
                3
            } else {
                Self::tag_of(self.regs[p])
            };
            t |= v << (2 * p);
        }
        t
    }
}

/// Result of a two-operand arithmetic operation on special values.
fn special2(a: F80, b: F80, flags: &mut u16) -> Option<F80> {
    let ca = a.class();
    let cb = b.class();
    if ca == Class::Unsupported || cb == Class::Unsupported {
        *flags |= IE;
        return Some(F80::INDEFINITE);
    }
    let an = matches!(ca, Class::QNan | Class::SNan);
    let bn = matches!(cb, Class::QNan | Class::SNan);
    if an || bn {
        if ca == Class::SNan || cb == Class::SNan {
            *flags |= IE;
        }
        // larger significand wins when both are NaN
        let r = if an && bn {
            if a.man >= b.man { a } else { b }
        } else if an {
            a
        } else {
            b
        };
        return Some(r.quiet());
    }
    if ca == Class::Denormal || cb == Class::Denormal {
        *flags |= DE;
    }
    None
}

impl Cpu {
    fn fpu_env(&self) -> Env {
        self.fpu.env()
    }

    pub(crate) fn fpu_check_pending(&mut self, bus: &mut Bus) -> R<()> {
        if self.fpu.sw & ES_ != 0 {
            if self.cr0 & CR0_NE != 0 {
                return Err(Fault {
                    vector: 16,
                    error: None,
                });
            }
            // old style: FERR# -> IRQ 13 (raised by the bus)
            bus.fpu_irq();
        }
        Ok(())
    }

    fn fpu_after(&mut self, bus: &mut Bus) {
        if self.fpu.ferr {
            self.fpu.ferr = false;
            if self.cr0 & CR0_NE == 0 {
                bus.fpu_irq();
            }
        }
    }

    // memory helpers -------------------------------------------------
    fn f_rd64(&mut self, bus: &mut Bus, ea: &Ea, o: u32) -> R<u64> {
        let lo = self.rd32(bus, ea.seg, ea.off.wrapping_add(o))? as u64;
        let hi = self.rd32(bus, ea.seg, ea.off.wrapping_add(o + 4))? as u64;
        Ok(lo | hi << 32)
    }
    fn f_wr64(&mut self, bus: &mut Bus, ea: &Ea, v: u64) -> R<()> {
        self.seg_check(ea.seg, ea.off, 8, true)?;
        self.wr32(bus, ea.seg, ea.off, v as u32)?;
        self.wr32(bus, ea.seg, ea.off.wrapping_add(4), (v >> 32) as u32)
    }
    fn f_rd80(&mut self, bus: &mut Bus, seg: usize, off: u32) -> R<F80> {
        let mut b = [0u8; 10];
        for (i, x) in b.iter_mut().enumerate() {
            *x = self.rd8(bus, seg, off.wrapping_add(i as u32))?;
        }
        Ok(F80::from_bytes(&b))
    }
    fn f_wr80(&mut self, bus: &mut Bus, seg: usize, off: u32, v: F80) -> R<()> {
        self.seg_check(seg, off, 10, true)?;
        for (i, x) in v.to_bytes().iter().enumerate() {
            self.wr8(bus, seg, off.wrapping_add(i as u32), *x)?;
        }
        Ok(())
    }

    /// Execute an ESC (D8-DF) instruction.
    pub(crate) fn fpu_exec(&mut self, bus: &mut Bus, op: u8) -> R<()> {
        if self.cr0 & (CR0_EM | CR0_TS) != 0 {
            // still decode the modrm so EIP is right for the handler? no: fault
            return Err(nm());
        }
        let ea = self.modrm(bus)?;
        let modrm = (ea.md << 6) | (ea.reg << 3) | ea.rm;
        let control = match op {
            0xD9 => !ea.is_reg() && ea.reg >= 4,
            0xDB => ea.is_reg() && matches!(modrm, 0xE0..=0xE4),
            0xDD => !ea.is_reg() && (ea.reg == 4 || ea.reg == 6 || ea.reg == 7),
            0xDF => ea.is_reg() && modrm == 0xE0,
            _ => false,
        };
        // FNSTENV/FNSAVE/FNSTCW/FNSTSW/FNINIT/FNCLEX don't check; FLDENV/FRSTOR/FLDCW do
        let no_wait = control
            && !(op == 0xD9 && (ea.reg == 4 || ea.reg == 5))
            && !(op == 0xDD && ea.reg == 4);
        if !no_wait {
            self.fpu_check_pending(bus)?;
        }
        if !control {
            self.fpu.fip = self.eip_start;
            self.fpu.fcs = self.seg[CS].sel;
            self.fpu.fop = (((op & 7) as u16) << 8) | modrm as u16;
            if !ea.is_reg() {
                self.fpu.fdp = ea.off;
                self.fpu.fds = self.seg[ea.seg].sel;
            }
        }
        self.cycles += 8;
        let r = if ea.is_reg() {
            self.fpu_reg(bus, op, &ea)
        } else {
            self.fpu_mem(bus, op, &ea)
        };
        self.fpu_after(bus);
        r
    }

    fn fpu_arith(&mut self, aop: u8, x: F80, y: F80) -> (F80, u16) {
        // aop: 0 add 1 mul 4 x-y 5 y-x 6 x/y 7 y/x
        let mut fl = 0u16;
        if let Some(r) = special2(x, y, &mut fl) {
            return (r, fl);
        }
        let env = self.fpu_env();
        let (a, b, kind) = match aop {
            0 => (x, y, 0),
            1 => (x, y, 1),
            4 => (x, y.neg(), 0),
            5 => (y, x.neg(), 0),
            6 => (x, y, 2),
            _ => (y, x, 2),
        };
        let ca = a.class();
        let cb = b.class();
        let r = match kind {
            0 => {
                if ca == Class::Inf && cb == Class::Inf {
                    if a.sign != b.sign {
                        fl |= IE;
                        F80::INDEFINITE
                    } else {
                        a
                    }
                } else if ca == Class::Inf {
                    a
                } else if cb == Class::Inf {
                    b
                } else {
                    f80::add(a, b, env, &mut fl)
                }
            }
            1 => {
                let sign = a.sign != b.sign;
                if (ca == Class::Inf && cb == Class::Zero)
                    || (cb == Class::Inf && ca == Class::Zero)
                {
                    fl |= IE;
                    F80::INDEFINITE
                } else if ca == Class::Inf || cb == Class::Inf {
                    F80::inf(sign)
                } else {
                    f80::mul(a, b, env, &mut fl)
                }
            }
            _ => {
                let sign = a.sign != b.sign;
                if (ca == Class::Inf && cb == Class::Inf)
                    || (ca == Class::Zero && cb == Class::Zero)
                {
                    fl |= IE;
                    F80::INDEFINITE
                } else if ca == Class::Inf {
                    F80::inf(sign)
                } else if cb == Class::Inf {
                    F80::zero(sign)
                } else if cb == Class::Zero {
                    fl |= ZE;
                    F80::inf(sign)
                } else {
                    f80::div(a, b, env, &mut fl)
                }
            }
        };
        (r, fl)
    }

    /// Stack underflow for reading st(i) when empty.
    fn st_checked(&mut self, i: u8) -> Option<F80> {
        if self.fpu.is_empty(i) {
            None
        } else {
            Some(self.fpu.st(i))
        }
    }

    fn underflow(&mut self) -> bool {
        self.fpu.sw &= !C1;
        self.fpu.signal(IE | SF_)
    }

    fn fpu_push(&mut self, v: F80) {
        self.fpu.top = (self.fpu.top + 7) & 7;
        if !self.fpu.is_empty(0) {
            self.fpu.sw |= C1;
            if self.fpu.signal(IE | SF_) {
                self.fpu.top = (self.fpu.top + 1) & 7;
                return;
            }
            self.fpu.set_st(0, F80::INDEFINITE);
            return;
        }
        self.fpu.set_st(0, v);
    }

    /// dest = dest op src with stack handling; `dst` index, then optional pop.
    fn arith_store(&mut self, aop: u8, dst: u8, x: Option<F80>, y: Option<F80>, pop: bool) {
        self.fpu.sw &= !C1;
        let (Some(x), Some(y)) = (x, y) else {
            if !self.underflow() {
                self.fpu.set_st(dst, F80::INDEFINITE);
                if pop {
                    self.fpu.pop();
                }
            }
            return;
        };
        let (r, fl) = self.fpu_arith(aop, x, y);
        if !self.fpu.signal(fl) {
            self.fpu.set_st(dst, r);
            if pop {
                self.fpu.pop();
            }
        }
    }

    fn fcompare(&mut self, a: Option<F80>, b: Option<F80>, unordered_ok: bool, pops: u8) {
        self.fpu.sw &= !(C0 | C1 | C2 | C3);
        let (Some(a), Some(b)) = (a, b) else {
            self.fpu.sw |= C0 | C2 | C3;
            if !self.underflow() {
                for _ in 0..pops {
                    self.fpu.pop();
                }
            }
            return;
        };
        let mut fl = 0u16;
        let ca = a.class();
        let cb = b.class();
        if matches!(ca, Class::QNan | Class::SNan | Class::Unsupported)
            || matches!(cb, Class::QNan | Class::SNan | Class::Unsupported)
        {
            let snan = matches!(ca, Class::SNan | Class::Unsupported)
                || matches!(cb, Class::SNan | Class::Unsupported);
            if !unordered_ok || snan {
                fl |= IE;
            }
            self.fpu.sw |= C0 | C2 | C3;
        } else {
            if ca == Class::Denormal || cb == Class::Denormal {
                fl |= DE;
            }
            match f80::cmp(a, b) {
                0 => self.fpu.sw |= C3,
                -1 => self.fpu.sw |= C0,
                _ => {}
            }
        }
        if !self.fpu.signal(fl) {
            for _ in 0..pops {
                self.fpu.pop();
            }
        }
    }

    fn fpu_mem(&mut self, bus: &mut Bus, op: u8, ea: &Ea) -> R<()> {
        let reg = ea.reg;
        match op {
            0xD8 | 0xDA | 0xDC | 0xDE => {
                let mut fl = 0u16;
                let v = match op {
                    0xD8 => F80::from_f32_bits(self.rd32(bus, ea.seg, ea.off)?, &mut fl),
                    0xDC => F80::from_f64_bits(self.f_rd64(bus, ea, 0)?, &mut fl),
                    0xDA => F80::from_i64(self.rd32(bus, ea.seg, ea.off)? as i32 as i64),
                    _ => F80::from_i64(self.rd16(bus, ea.seg, ea.off)? as i16 as i64),
                };
                if fl & IE != 0 && self.fpu.signal(IE) {
                    return Ok(());
                }
                let st0 = self.st_checked(0);
                match reg {
                    2 | 3 => self.fcompare(st0, Some(v), false, (reg == 3) as u8),
                    _ => {
                        if fl & DE != 0 && self.fpu.signal(DE) {
                            return Ok(());
                        }
                        self.arith_store(reg, 0, st0, Some(v), false)
                    }
                }
                if reg == 1 || reg >= 6 {
                    self.cycles += if reg >= 6 { 70 } else { 12 };
                }
            }
            0xD9 => match reg {
                0 => {
                    let mut fl = 0;
                    let v = F80::from_f32_bits(self.rd32(bus, ea.seg, ea.off)?, &mut fl);
                    if self.fpu.signal(fl) {
                        return Ok(());
                    }
                    self.fpu_push(v);
                }
                2 | 3 => {
                    let Some(v) = self.st_checked(0) else {
                        if !self.underflow() {
                            self.wr32(bus, ea.seg, ea.off, 0xFFC0_0000)?;
                            if reg == 3 {
                                self.fpu.pop();
                            }
                        }
                        return Ok(());
                    };
                    let mut fl = 0;
                    self.fpu.sw &= !C1;
                    let b = f80::to_float_bits(v, self.fpu.rc(), false, &mut fl) as u32;
                    if !self.fpu.signal(fl) {
                        self.wr32(bus, ea.seg, ea.off, b)?;
                        if reg == 3 {
                            self.fpu.pop();
                        }
                    }
                }
                4 => {
                    self.fldenv(bus, ea)?;
                }
                5 => {
                    self.fpu.cw = self.rd16(bus, ea.seg, ea.off)? | 0x40;
                    self.fpu_recheck();
                }
                6 => {
                    self.fstenv(bus, ea)?;
                    self.fpu.cw |= 0x3F;
                }
                7 => {
                    let v = self.fpu.cw;
                    self.wr16(bus, ea.seg, ea.off, v)?;
                }
                _ => return Err(ud()),
            },
            0xDB => match reg {
                0 => {
                    let v = F80::from_i64(self.rd32(bus, ea.seg, ea.off)? as i32 as i64);
                    self.fpu_push(v);
                }
                2 | 3 => self.fist(bus, ea, 4, reg == 3)?,
                5 => {
                    let v = self.f_rd80(bus, ea.seg, ea.off)?;
                    self.fpu_push(v);
                }
                7 => {
                    let Some(v) = self.st_checked(0) else {
                        if !self.underflow() {
                            self.f_wr80(bus, ea.seg, ea.off, F80::INDEFINITE)?;
                            self.fpu.pop();
                        }
                        return Ok(());
                    };
                    self.f_wr80(bus, ea.seg, ea.off, v)?;
                    self.fpu.pop();
                }
                _ => return Err(ud()),
            },
            0xDD => match reg {
                0 => {
                    let mut fl = 0;
                    let v = F80::from_f64_bits(self.f_rd64(bus, ea, 0)?, &mut fl);
                    if self.fpu.signal(fl) {
                        return Ok(());
                    }
                    self.fpu_push(v);
                }
                2 | 3 => {
                    let Some(v) = self.st_checked(0) else {
                        if !self.underflow() {
                            self.f_wr64(bus, ea, 0xFFF8_0000_0000_0000)?;
                            if reg == 3 {
                                self.fpu.pop();
                            }
                        }
                        return Ok(());
                    };
                    let mut fl = 0;
                    self.fpu.sw &= !C1;
                    let b = f80::to_float_bits(v, self.fpu.rc(), true, &mut fl);
                    if !self.fpu.signal(fl) {
                        self.f_wr64(bus, ea, b)?;
                        if reg == 3 {
                            self.fpu.pop();
                        }
                    }
                }
                4 => {
                    let n = self.fldenv(bus, ea)?;
                    for i in 0..8u8 {
                        let v = self.f_rd80(bus, ea.seg, ea.off.wrapping_add(n + 10 * i as u32))?;
                        let p = self.fpu.phys(i);
                        self.fpu.regs[p] = v;
                    }
                    self.fpu_recheck();
                }
                6 => {
                    let n = self.fstenv(bus, ea)?;
                    for i in 0..8u8 {
                        let v = self.fpu.st(i);
                        self.f_wr80(bus, ea.seg, ea.off.wrapping_add(n + 10 * i as u32), v)?;
                    }
                    self.fpu.init();
                }
                7 => {
                    let v = self.fpu.status();
                    self.wr16(bus, ea.seg, ea.off, v)?;
                }
                _ => return Err(ud()),
            },
            0xDF => match reg {
                0 => {
                    let v = F80::from_i64(self.rd16(bus, ea.seg, ea.off)? as i16 as i64);
                    self.fpu_push(v);
                }
                2 | 3 => self.fist(bus, ea, 2, reg == 3)?,
                4 => {
                    let mut b = [0u8; 10];
                    for (i, x) in b.iter_mut().enumerate() {
                        *x = self.rd8(bus, ea.seg, ea.off.wrapping_add(i as u32))?;
                    }
                    let mut v: i64 = 0;
                    for i in (0..9).rev() {
                        v = v * 100 + ((b[i] >> 4) as i64) * 10 + (b[i] & 0xF) as i64;
                    }
                    let mut f = F80::from_i64(v);
                    if b[9] & 0x80 != 0 {
                        f.sign = true;
                    }
                    self.fpu_push(f);
                }
                5 => {
                    let v = F80::from_i64(self.f_rd64(bus, ea, 0)? as i64);
                    self.fpu_push(v);
                }
                6 => {
                    let Some(v) = self.st_checked(0) else {
                        if !self.underflow() {
                            let mut b = [0u8; 10];
                            b[7] = 0xC0;
                            b[8] = 0xFF;
                            b[9] = 0xFF;
                            for (i, x) in b.iter().enumerate() {
                                self.wr8(bus, ea.seg, ea.off.wrapping_add(i as u32), *x)?;
                            }
                            self.fpu.pop();
                        }
                        return Ok(());
                    };
                    let mut fl = 0;
                    let n = if v.is_nan() || v.exp == 0x7FFF {
                        None
                    } else {
                        Some(f80::to_int128(v, self.fpu.rc(), &mut fl))
                    };
                    let mut b = [0u8; 10];
                    match n {
                        Some(n) if n.unsigned_abs() <= 999_999_999_999_999_999 => {
                            let mut m = n.unsigned_abs();
                            for x in b.iter_mut().take(9) {
                                let lo = (m % 10) as u8;
                                m /= 10;
                                let hi = (m % 10) as u8;
                                m /= 10;
                                *x = hi << 4 | lo;
                            }
                            if v.sign {
                                b[9] = 0x80;
                            }
                        }
                        _ => {
                            fl = IE;
                            b[7] = 0xC0;
                            b[8] = 0xFF;
                            b[9] = 0xFF;
                        }
                    }
                    if !self.fpu.signal(fl) {
                        for (i, x) in b.iter().enumerate() {
                            self.wr8(bus, ea.seg, ea.off.wrapping_add(i as u32), *x)?;
                        }
                        self.fpu.pop();
                    }
                }
                7 => self.fist(bus, ea, 8, true)?,
                _ => return Err(ud()),
            },
            _ => return Err(ud()),
        }
        Ok(())
    }

    fn fpu_recheck(&mut self) {
        // after loading a control word: pending unmasked exceptions
        let unmasked = self.fpu.sw & !self.fpu.cw & 0x3F;
        if unmasked != 0 {
            self.fpu.sw |= ES_ | B_;
            self.fpu.ferr = true;
        } else {
            self.fpu.sw &= !(ES_ | B_);
        }
    }

    fn fist(&mut self, bus: &mut Bus, ea: &Ea, sz: u8, pop: bool) -> R<()> {
        let indef: u64 = match sz {
            2 => 0x8000,
            4 => 0x8000_0000,
            _ => 0x8000_0000_0000_0000,
        };
        let write = |cpu: &mut Cpu, bus: &mut Bus, v: u64| -> R<()> {
            match sz {
                2 => cpu.wr16(bus, ea.seg, ea.off, v as u16),
                4 => cpu.wr32(bus, ea.seg, ea.off, v as u32),
                _ => cpu.f_wr64(bus, ea, v),
            }
        };
        self.fpu.sw &= !C1;
        let Some(v) = self.st_checked(0) else {
            if !self.underflow() {
                write(self, bus, indef)?;
                if pop {
                    self.fpu.pop();
                }
            }
            return Ok(());
        };
        let mut fl = 0;
        let res: u64 = match v.class() {
            Class::QNan | Class::SNan | Class::Inf | Class::Unsupported => {
                fl |= IE;
                indef
            }
            _ => {
                if v.class() == Class::Denormal {
                    fl |= DE;
                }
                let n = f80::to_int128(v, self.fpu.rc(), &mut fl);
                let (lo, hi): (i128, i128) = match sz {
                    2 => (i16::MIN as i128, i16::MAX as i128),
                    4 => (i32::MIN as i128, i32::MAX as i128),
                    _ => (i64::MIN as i128, i64::MAX as i128),
                };
                if n < lo || n > hi {
                    fl = (fl & !(PE | C1_UP)) | IE;
                    indef
                } else {
                    n as i64 as u64
                }
            }
        };
        if !self.fpu.signal(fl) {
            write(self, bus, res)?;
            if pop {
                self.fpu.pop();
            }
        }
        Ok(())
    }

    /// FSTENV: returns the size of the environment image.
    fn fstenv(&mut self, bus: &mut Bus, ea: &Ea) -> R<u32> {
        let f = &self.fpu;
        let (cw, sw, tw) = (f.cw as u32, f.status() as u32, f.total_tag() as u32);
        let (fip, fcs, fop, fdp, fds) = (
            f.fip,
            f.fcs as u32,
            f.fop as u32 & 0x7FF,
            f.fdp,
            f.fds as u32,
        );
        let pm = self.pmode() && !self.v86();
        let vals: Vec<u32>;
        let n: u32;
        if self.o32 {
            n = 28;
            vals = if pm {
                vec![
                    cw | 0xFFFF_0000,
                    sw | 0xFFFF_0000,
                    tw | 0xFFFF_0000,
                    fip,
                    fcs | fop << 16,
                    fdp,
                    fds | 0xFFFF_0000,
                ]
            } else {
                let lip = fip.wrapping_add(fcs << 4);
                let ldp = fdp.wrapping_add(fds << 4);
                vec![
                    cw | 0xFFFF_0000,
                    sw | 0xFFFF_0000,
                    tw | 0xFFFF_0000,
                    (lip & 0xFFFF) | 0xFFFF_0000,
                    ((lip >> 16) << 12) | fop,
                    (ldp & 0xFFFF) | 0xFFFF_0000,
                    (ldp >> 16) << 12,
                ]
            };
            for (i, v) in vals.iter().enumerate() {
                self.wr32(bus, ea.seg, ea.off.wrapping_add(4 * i as u32), *v)?;
            }
        } else {
            n = 14;
            vals = if pm {
                vec![cw, sw, tw, fip & 0xFFFF, fcs, fdp & 0xFFFF, fds]
            } else {
                let lip = fip.wrapping_add(fcs << 4);
                let ldp = fdp.wrapping_add(fds << 4);
                vec![
                    cw,
                    sw,
                    tw,
                    lip & 0xFFFF,
                    ((lip >> 16) & 0xF) << 12 | fop,
                    ldp & 0xFFFF,
                    ((ldp >> 16) & 0xF) << 12,
                ]
            };
            for (i, v) in vals.iter().enumerate() {
                self.wr16(bus, ea.seg, ea.off.wrapping_add(2 * i as u32), *v as u16)?;
            }
        }
        Ok(n)
    }

    fn fldenv(&mut self, bus: &mut Bus, ea: &Ea) -> R<u32> {
        let pm = self.pmode() && !self.v86();
        let (n, v): (u32, Vec<u32>) = if self.o32 {
            let mut v = Vec::new();
            for i in 0..7 {
                v.push(self.rd32(bus, ea.seg, ea.off.wrapping_add(4 * i))?);
            }
            (28, v)
        } else {
            let mut v = Vec::new();
            for i in 0..7 {
                v.push(self.rd16(bus, ea.seg, ea.off.wrapping_add(2 * i))? as u32);
            }
            (14, v)
        };
        let f = &mut self.fpu;
        f.cw = v[0] as u16;
        f.sw = v[1] as u16 & !0x3800;
        f.top = ((v[1] >> 11) & 7) as u8;
        f.tag = v[2] as u16;
        if pm {
            f.fip = v[3];
            f.fcs = v[4] as u16;
            f.fop = ((v[4] >> 16) & 0x7FF) as u16;
            f.fdp = v[5];
            f.fds = v[6] as u16;
        } else if self.o32 {
            f.fip = (v[3] & 0xFFFF) | ((v[4] >> 12) << 16);
            f.fop = (v[4] & 0x7FF) as u16;
            f.fdp = (v[5] & 0xFFFF) | ((v[6] >> 12) << 16);
            f.fcs = 0;
            f.fds = 0;
        } else {
            f.fip = (v[3] & 0xFFFF) | ((v[4] >> 12) << 16);
            f.fop = (v[4] & 0x7FF) as u16;
            f.fdp = (v[5] & 0xFFFF) | ((v[6] >> 12) << 16);
            f.fcs = 0;
            f.fds = 0;
        }
        self.fpu_recheck();
        Ok(n)
    }

    fn fpu_reg(&mut self, bus: &mut Bus, op: u8, ea: &Ea) -> R<()> {
        let i = ea.rm;
        let reg = ea.reg;
        let _ = bus;
        match op {
            0xD8 => {
                let a = self.st_checked(0);
                let b = self.st_checked(i);
                match reg {
                    2 | 3 => self.fcompare(a, b, false, (reg == 3) as u8),
                    _ => self.arith_store(reg, 0, a, b, false),
                }
            }
            0xDC => {
                let a = self.st_checked(i);
                let b = self.st_checked(0);
                match reg {
                    2 | 3 => self.fcompare(b, a, false, (reg == 3) as u8),
                    _ => {
                        let r = if reg >= 4 { reg ^ 1 } else { reg };
                        self.arith_store(r, i, a, b, false)
                    }
                }
            }
            0xDE => {
                let a = self.st_checked(i);
                let b = self.st_checked(0);
                match reg {
                    2 => self.fcompare(b, a, false, 1),
                    3 => {
                        if i != 1 {
                            return Err(ud());
                        }
                        self.fcompare(b, a, false, 2)
                    }
                    _ => {
                        let r = if reg >= 4 { reg ^ 1 } else { reg };
                        self.arith_store(r, i, a, b, true)
                    }
                }
            }
            0xD9 => match reg {
                0 => {
                    let v = self.st_checked(i);
                    match v {
                        Some(v) => self.fpu_push(v),
                        None => {
                            if !self.underflow() {
                                self.fpu_push(F80::INDEFINITE);
                            }
                        }
                    }
                }
                1 => {
                    // FXCH
                    let a = self.st_checked(0);
                    let b = self.st_checked(i);
                    self.fpu.sw &= !C1;
                    if a.is_none() || b.is_none() {
                        if self.underflow() {
                            return Ok(());
                        }
                    }
                    let a = a.unwrap_or(F80::INDEFINITE);
                    let b = b.unwrap_or(F80::INDEFINITE);
                    self.fpu.set_st(0, b);
                    self.fpu.set_st(i, a);
                }
                2 => {
                    if i != 0 {
                        return Err(ud());
                    }
                }
                3 => {
                    // FSTP1 (undocumented alias of FSTP st(i))
                    self.fst_reg(i, true);
                }
                4 => self.fpu_d9_e(i)?,
                5 => self.fpu_d9_e8(i)?,
                6 => self.fpu_d9_f0(i),
                _ => self.fpu_d9_f8(i),
            },
            0xDA => {
                if reg == 5 && i == 1 {
                    let a = self.st_checked(0);
                    let b = self.st_checked(1);
                    self.fcompare(a, b, true, 2);
                } else {
                    return Err(ud());
                }
            }
            0xDB => match ea.reg {
                4 => match i {
                    0 | 1 | 4 => {}
                    2 => {
                        self.fpu.sw &= !(0x3F | SF_ | ES_ | B_);
                    }
                    3 => self.fpu.init(),
                    _ => return Err(ud()),
                },
                _ => return Err(ud()),
            },
            0xDD => match reg {
                0 => self.fpu.free(i),
                1 => {
                    let a = self.fpu.st(0);
                    let b = self.fpu.st(i);
                    self.fpu.set_st(0, b);
                    self.fpu.set_st(i, a);
                }
                2 | 3 => self.fst_reg(i, reg == 3),
                4 | 5 => {
                    let a = self.st_checked(0);
                    let b = self.st_checked(i);
                    self.fcompare(a, b, true, (reg == 5) as u8);
                }
                _ => return Err(ud()),
            },
            0xDF => match reg {
                0 => {
                    // FFREEP
                    self.fpu.free(i);
                    self.fpu.pop();
                }
                1 => {
                    let a = self.fpu.st(0);
                    let b = self.fpu.st(i);
                    self.fpu.set_st(0, b);
                    self.fpu.set_st(i, a);
                }
                2 | 3 => self.fst_reg(i, true),
                4 => {
                    if i != 0 {
                        return Err(ud());
                    }
                    let v = self.fpu.status();
                    self.set_reg16(EAX, v);
                }
                _ => return Err(ud()),
            },
            _ => return Err(ud()),
        }
        Ok(())
    }

    fn fst_reg(&mut self, i: u8, pop: bool) {
        self.fpu.sw &= !C1;
        match self.st_checked(0) {
            Some(v) => self.fpu.set_st(i, v),
            None => {
                if self.underflow() {
                    return;
                }
                self.fpu.set_st(i, F80::INDEFINITE);
            }
        }
        if pop {
            self.fpu.pop();
        }
    }

    /// D9 E0-E7: FCHS FABS FTST FXAM
    fn fpu_d9_e(&mut self, i: u8) -> R<()> {
        match i {
            0 | 1 => {
                self.fpu.sw &= !C1;
                match self.st_checked(0) {
                    Some(v) => {
                        let r = if i == 0 { v.neg() } else { v.abs() };
                        self.fpu.set_st(0, r);
                    }
                    None => {
                        if !self.underflow() {
                            self.fpu.set_st(0, F80::INDEFINITE);
                        }
                    }
                }
            }
            4 => {
                let a = self.st_checked(0);
                self.fcompare(a, Some(F80::ZERO), false, 0);
            }
            5 => {
                self.fpu.sw &= !(C0 | C1 | C2 | C3);
                let v = self.fpu.st(0);
                if v.sign {
                    self.fpu.sw |= C1;
                }
                let bits = if self.fpu.is_empty(0) {
                    C3 | C0
                } else {
                    match v.class() {
                        Class::Unsupported => 0,
                        Class::QNan | Class::SNan => C0,
                        Class::Normal => C2,
                        Class::Inf => C2 | C0,
                        Class::Zero => C3,
                        Class::Denormal => C3 | C2,
                    }
                };
                self.fpu.sw |= bits;
            }
            _ => return Err(ud()),
        }
        Ok(())
    }

    /// D9 E8-EF: constants
    fn fpu_d9_e8(&mut self, i: u8) -> R<()> {
        let env = Env {
            rc: self.fpu.rc(),
            prec: 64,
        };
        let mut fl = 0;
        let v = match i {
            0 => F80::ONE,
            1 => BIG_LOG2T.to_f80(env, &mut fl),
            2 => BIG_LOG2E.to_f80(env, &mut fl),
            3 => BIG_PI.to_f80(env, &mut fl),
            4 => BIG_LG2.to_f80(env, &mut fl),
            5 => BIG_LN2.to_f80(env, &mut fl),
            6 => F80::ZERO,
            _ => return Err(ud()),
        };
        self.fpu.sw &= !C1;
        self.fpu_push(v);
        Ok(())
    }

    /// D9 F0-F7: F2XM1 FYL2X FPTAN FPATAN FXTRACT FPREM1 FDECSTP FINCSTP
    fn fpu_d9_f0(&mut self, i: u8) {
        self.fpu.sw &= !C1;
        match i {
            6 => {
                self.fpu.top = (self.fpu.top + 7) & 7;
                return;
            }
            7 => {
                self.fpu.top = (self.fpu.top + 1) & 7;
                return;
            }
            _ => {}
        }
        self.cycles += 150;
        let env = self.fpu_env();
        match i {
            0 => {
                let Some(x) = self.st_checked(0) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                    }
                    return;
                };
                let mut fl = 0;
                let r = match x.class() {
                    Class::Zero => x,
                    Class::QNan | Class::SNan | Class::Unsupported => {
                        let mut f2 = 0;
                        special2(x, x, &mut f2)
                            .map(|v| {
                                fl |= f2;
                                v
                            })
                            .unwrap_or(F80::INDEFINITE)
                    }
                    Class::Inf => {
                        if x.sign {
                            F80 {
                                sign: true,
                                ..F80::ONE
                            }
                        } else {
                            x
                        }
                    }
                    _ => {
                        if x.class() == Class::Denormal {
                            fl |= DE;
                        }
                        if x.exp >= 0x3FFF {
                            // |x| >= 1: outside the defined range, compute anyway
                        }
                        let y = Big::from_f80(x).mul(BIG_LN2);
                        expm1(y).to_f80(env, &mut fl)
                    }
                };
                if !self.fpu.signal(fl) {
                    self.fpu.set_st(0, r);
                }
            }
            1 | 3 | 5 => self.fpu_binary_trans(i),
            2 => {
                // FPTAN
                let Some(x) = self.st_checked(0) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                        self.fpu_push(F80::INDEFINITE);
                    }
                    return;
                };
                self.fpu.sw &= !C2;
                let mut fl = 0;
                match x.class() {
                    Class::QNan | Class::SNan | Class::Unsupported | Class::Inf => {
                        let r = if x.class() == Class::QNan {
                            x
                        } else {
                            fl |= IE;
                            if x.class() == Class::SNan {
                                x.quiet()
                            } else {
                                F80::INDEFINITE
                            }
                        };
                        if !self.fpu.signal(fl) {
                            self.fpu.set_st(0, r);
                            if x.class() == Class::QNan || x.class() == Class::SNan {
                                self.fpu_push(r);
                            }
                        }
                    }
                    Class::Zero => {
                        self.fpu.set_st(0, x);
                        self.fpu_push(F80::ONE);
                    }
                    _ => {
                        if x.exp >= 0x3FFF + 63 {
                            self.fpu.sw |= C2;
                            return;
                        }
                        if x.class() == Class::Denormal {
                            fl |= DE;
                        }
                        let (s, c) = sincos(Big::from_f80(x));
                        let t = s.div(c).to_f80(env, &mut fl);
                        if !self.fpu.signal(fl) {
                            self.fpu.set_st(0, t);
                            self.fpu_push(F80::ONE);
                        }
                    }
                }
            }
            4 => {
                // FXTRACT
                let Some(x) = self.st_checked(0) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                        self.fpu_push(F80::INDEFINITE);
                    }
                    return;
                };
                let mut fl = 0;
                match x.class() {
                    Class::Zero => {
                        fl |= ZE;
                        if !self.fpu.signal(fl) {
                            self.fpu.set_st(0, F80::inf(true));
                            self.fpu_push(x);
                        }
                    }
                    Class::Inf => {
                        self.fpu.set_st(0, F80::INF);
                        self.fpu_push(x);
                    }
                    Class::QNan | Class::SNan | Class::Unsupported => {
                        if x.class() != Class::QNan {
                            fl |= IE;
                        }
                        let r = if x.class() == Class::Unsupported {
                            F80::INDEFINITE
                        } else {
                            x.quiet()
                        };
                        if !self.fpu.signal(fl) {
                            self.fpu.set_st(0, r);
                            self.fpu_push(r);
                        }
                    }
                    _ => {
                        if x.class() == Class::Denormal {
                            fl |= DE;
                        }
                        let u = x.unpack();
                        let e = F80::from_i64(u.exp as i64);
                        let m = F80 {
                            sign: u.sign,
                            exp: 0x3FFF,
                            man: u.man,
                        };
                        if !self.fpu.signal(fl) {
                            self.fpu.set_st(0, e);
                            self.fpu_push(m);
                        }
                    }
                }
            }
            _ => self.fprem(true),
        }
    }

    /// FYL2X (1), FPATAN (3), FYL2XP1 (9 -> called with 5 for D9 F5? no)
    fn fpu_binary_trans(&mut self, i: u8) {
        if i == 5 {
            self.fprem(true);
            return;
        }
        let env = self.fpu_env();
        let (Some(x), Some(y)) = (self.st_checked(0), self.st_checked(1)) else {
            if !self.underflow() {
                self.fpu.set_st(1, F80::INDEFINITE);
                self.fpu.pop();
            }
            return;
        };
        let mut fl = 0;
        if let Some(r) = special2(x, y, &mut fl) {
            if !self.fpu.signal(fl) {
                self.fpu.set_st(1, r);
                self.fpu.pop();
            }
            return;
        }
        let r = if i == 1 {
            fyl2x(x, y, false, env, &mut fl)
        } else {
            fpatan(y, x, env, &mut fl)
        };
        if !self.fpu.signal(fl) {
            self.fpu.set_st(1, r);
            self.fpu.pop();
        }
    }

    /// D9 F8-FF: FPREM FYL2XP1 FSQRT FSINCOS FRNDINT FSCALE FSIN FCOS
    fn fpu_d9_f8(&mut self, i: u8) {
        self.fpu.sw &= !C1;
        let env = self.fpu_env();
        match i {
            0 => self.fprem(false),
            1 => {
                let (Some(x), Some(y)) = (self.st_checked(0), self.st_checked(1)) else {
                    if !self.underflow() {
                        self.fpu.set_st(1, F80::INDEFINITE);
                        self.fpu.pop();
                    }
                    return;
                };
                let mut fl = 0;
                let r = match special2(x, y, &mut fl) {
                    Some(r) => r,
                    None => fyl2x(x, y, true, env, &mut fl),
                };
                if !self.fpu.signal(fl) {
                    self.fpu.set_st(1, r);
                    self.fpu.pop();
                }
                self.cycles += 300;
            }
            2 => {
                let Some(x) = self.st_checked(0) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                    }
                    return;
                };
                let mut fl = 0;
                let r = match x.class() {
                    Class::QNan | Class::SNan | Class::Unsupported => {
                        special2(x, x, &mut fl).unwrap_or(F80::INDEFINITE)
                    }
                    Class::Zero => x,
                    Class::Inf => {
                        if x.sign {
                            fl |= IE;
                            F80::INDEFINITE
                        } else {
                            x
                        }
                    }
                    _ => {
                        if x.sign {
                            fl |= IE;
                            F80::INDEFINITE
                        } else {
                            if x.class() == Class::Denormal {
                                fl |= DE;
                            }
                            f80::sqrt(x, env, &mut fl)
                        }
                    }
                };
                if !self.fpu.signal(fl) {
                    self.fpu.set_st(0, r);
                }
                self.cycles += 80;
            }
            3 | 6 | 7 => {
                let Some(x) = self.st_checked(0) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                        if i == 3 {
                            self.fpu_push(F80::INDEFINITE);
                        }
                    }
                    return;
                };
                self.fpu.sw &= !C2;
                let mut fl = 0;
                match x.class() {
                    Class::QNan | Class::SNan | Class::Unsupported | Class::Inf => {
                        let r = match x.class() {
                            Class::QNan => x,
                            Class::SNan => {
                                fl |= IE;
                                x.quiet()
                            }
                            _ => {
                                fl |= IE;
                                F80::INDEFINITE
                            }
                        };
                        if !self.fpu.signal(fl) {
                            self.fpu.set_st(0, r);
                            if i == 3 {
                                self.fpu_push(r);
                            }
                        }
                    }
                    _ => {
                        if x.class() != Class::Zero && x.exp >= 0x3FFF + 63 {
                            self.fpu.sw |= C2;
                            return;
                        }
                        if x.class() == Class::Denormal {
                            fl |= DE;
                        }
                        let (s, c) = if x.is_zero() {
                            (
                                Big {
                                    sign: x.sign,
                                    ..Big::ZERO
                                },
                                Big::from_u64(1),
                            )
                        } else {
                            sincos(Big::from_f80(x))
                        };
                        match i {
                            6 => {
                                let r = if x.is_zero() {
                                    x
                                } else {
                                    s.to_f80(env, &mut fl)
                                };
                                if !self.fpu.signal(fl) {
                                    self.fpu.set_st(0, r);
                                }
                            }
                            7 => {
                                let r = c.to_f80(env, &mut fl);
                                if !self.fpu.signal(fl) {
                                    self.fpu.set_st(0, r);
                                }
                            }
                            _ => {
                                let rs = if x.is_zero() {
                                    x
                                } else {
                                    s.to_f80(env, &mut fl)
                                };
                                let rc = c.to_f80(env, &mut fl);
                                if !self.fpu.signal(fl) {
                                    self.fpu.set_st(0, rs);
                                    self.fpu_push(rc);
                                }
                            }
                        }
                        self.cycles += 250;
                    }
                }
            }
            4 => {
                let Some(x) = self.st_checked(0) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                    }
                    return;
                };
                let mut fl = 0;
                let r = match x.class() {
                    Class::QNan | Class::SNan | Class::Unsupported => {
                        special2(x, x, &mut fl).unwrap_or(F80::INDEFINITE)
                    }
                    Class::Zero | Class::Inf => x,
                    _ => {
                        if x.class() == Class::Denormal {
                            fl |= DE;
                        }
                        f80::round_int(x, self.fpu.rc(), &mut fl)
                    }
                };
                if !self.fpu.signal(fl) {
                    self.fpu.set_st(0, r);
                }
            }
            _ => {
                // FSCALE
                let (Some(x), Some(y)) = (self.st_checked(0), self.st_checked(1)) else {
                    if !self.underflow() {
                        self.fpu.set_st(0, F80::INDEFINITE);
                    }
                    return;
                };
                let mut fl = 0;
                let r = match special2(x, y, &mut fl) {
                    Some(r) => r,
                    None => fscale(x, y, env, &mut fl),
                };
                if !self.fpu.signal(fl) {
                    self.fpu.set_st(0, r);
                }
            }
        }
    }

    fn fprem(&mut self, ieee: bool) {
        let (Some(x), Some(y)) = (self.st_checked(0), self.st_checked(1)) else {
            if !self.underflow() {
                self.fpu.set_st(0, F80::INDEFINITE);
            }
            return;
        };
        self.fpu.sw &= !(C0 | C1 | C2 | C3);
        let mut fl = 0;
        if let Some(r) = special2(x, y, &mut fl) {
            if !self.fpu.signal(fl) {
                self.fpu.set_st(0, r);
            }
            return;
        }
        if x.class() == Class::Inf || y.is_zero() {
            fl |= IE;
            if !self.fpu.signal(fl) {
                self.fpu.set_st(0, F80::INDEFINITE);
            }
            return;
        }
        if x.is_zero() || y.class() == Class::Inf {
            self.fpu.signal(fl);
            return;
        }
        let a = x.unpack();
        let b = y.unpack();
        let d = a.exp - b.exp;
        if d < 0 {
            // |x| < |y|
            if ieee && d == -1 {
                // may round to quotient 1
                let ax = x.abs();
                let half = F80 {
                    exp: y.exp.wrapping_sub(1),
                    ..y.abs()
                };
                if y.exp > 1 && f80::cmp(ax, half) > 0 {
                    let mut f2 = 0;
                    let r = f80::add(ax, y.abs().neg(), Env::EXT, &mut f2);
                    let r = if x.sign { r.neg() } else { r };
                    self.fpu.set_st(0, r);
                    self.fpu.sw |= C1; // q = 1
                    return;
                }
            }
            self.fpu.signal(fl);
            return;
        }
        if d >= 64 {
            // partial reduction
            let n = 32 + (d - 32) % 32; // chunk of exponent to remove
            let e = d - n;
            // r = x - trunc(x / (y * 2^e)) * y * 2^e
            let (r, _q) = rem_core(a.man, b.man, n as u32, false);
            let r = match r {
                RemOut::Pos(m) | RemOut::Neg(m) => m,
            };
            let mut res = rem_to_f80(x.sign, r, b.exp + e);
            if res.is_zero() {
                res.sign = x.sign;
            }
            self.fpu.set_st(0, res);
            self.fpu.sw |= C2;
            return;
        }
        let (r, q) = rem_core(a.man, b.man, d as u32, ieee);
        let mut res = match r {
            RemOut::Pos(m) => rem_to_f80(x.sign, m, b.exp),
            RemOut::Neg(m) => rem_to_f80(!x.sign, m, b.exp),
        };
        if res.is_zero() {
            res.sign = x.sign;
        }
        self.fpu.set_st(0, res);
        if q & 1 != 0 {
            self.fpu.sw |= C1;
        }
        if q & 2 != 0 {
            self.fpu.sw |= C3;
        }
        if q & 4 != 0 {
            self.fpu.sw |= C0;
        }
        self.cycles += 70;
    }
}

enum RemOut {
    Pos(u64),
    Neg(u64),
}

/// Remainder of (a * 2^d) / b for significands a, b; returns remainder
/// (scaled like b) and the quotient's low bits.
fn rem_core(a: u64, b: u64, d: u32, ieee: bool) -> (RemOut, u64) {
    let mut r: u128 = a as u128;
    let bb = b as u128;
    let mut q: u64 = 0;
    // first step at shift d
    for k in (0..=d).rev() {
        let _ = k;
        q <<= 1;
        if r >= bb {
            r -= bb;
            q |= 1;
        }
        if k > 0 {
            r <<= 1;
        }
    }
    if ieee {
        // round quotient to nearest even
        let twice = r << 1;
        if twice > bb || (twice == bb && q & 1 != 0) {
            q = q.wrapping_add(1);
            return (RemOut::Neg((bb - r) as u64), q);
        }
    }
    (RemOut::Pos(r as u64), q)
}

impl std::fmt::Debug for RemOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemOut::Pos(v) => write!(f, "+{v:x}"),
            RemOut::Neg(v) => write!(f, "-{v:x}"),
        }
    }
}

fn rem_to_f80(sign: bool, m: u64, bexp: i32) -> F80 {
    if m == 0 {
        return F80::zero(sign);
    }
    let mut fl = 0;
    // value = m * 2^(bexp - 63)
    f80::round_pack(sign, bexp, (m as u128) << 64, false, Env::EXT, &mut fl)
}

fn fscale(x: F80, y: F80, env: Env, flags: &mut u16) -> F80 {
    let cx = x.class();
    let cy = y.class();
    if cy == Class::Inf {
        if y.sign {
            if cx == Class::Inf {
                *flags |= IE;
                return F80::INDEFINITE;
            }
            return F80::zero(x.sign);
        }
        if cx == Class::Zero {
            *flags |= IE;
            return F80::INDEFINITE;
        }
        return F80::inf(x.sign);
    }
    if cx == Class::Zero || cx == Class::Inf {
        return x;
    }
    let mut f = 0;
    let n = f80::to_int128(y, 3, &mut f).clamp(-100000, 100000) as i32;
    let u = x.unpack();
    f80::round_pack(u.sign, u.exp + n, (u.man as u128) << 64, false, env, flags)
}

/// e^y - 1 with a Taylor series (|y| <= ~0.7).
fn expm1(y: Big) -> Big {
    let mut sum = Big::ZERO;
    let mut term = y;
    let mut k = 1u64;
    for _ in 0..60 {
        sum = sum.add(term);
        k += 1;
        term = term.mul(y).div(Big::from_u64(k));
        if term.is_zero() || term.e < sum.e - 130 {
            break;
        }
    }
    sum
}

/// sin and cos of x (any magnitude up to 2^63) with reduction by pi/2.
pub fn sincos(x: Big) -> (Big, Big) {
    let half_pi = BIG_PI.ldexp(-1);
    // k = round(x / (pi/2))
    let qf = x.div(half_pi);
    let k: i128 = if qf.e < -2 {
        0
    } else if qf.e > 126 {
        0
    } else {
        // round to nearest
        let sh = (127 - qf.e) as u32;
        let ip = qf.m.checked_shr(sh).unwrap_or(0);
        let frac_half = if sh > 0 {
            qf.m.checked_shr(sh - 1).unwrap_or(0) & 1
        } else {
            0
        };
        let v = (ip + frac_half) as i128;
        if qf.sign { -v } else { v }
    };
    let r = if k == 0 {
        x
    } else {
        let kb = Big {
            sign: k < 0,
            ..Big::from_u64(k.unsigned_abs() as u64)
        };
        x.sub(kb.mul(half_pi))
    };
    let r2 = r.mul(r);
    // sin series
    let mut s = Big::ZERO;
    let mut t = r;
    let mut n = 1u64;
    for _ in 0..40 {
        s = s.add(t);
        t = t.mul(r2).div(Big::from_u64((n + 1) * (n + 2))).neg();
        n += 2;
        if t.is_zero() || t.e < s.e - 130 {
            break;
        }
    }
    let mut c = Big::ZERO;
    let mut t = Big::from_u64(1);
    let mut n = 0u64;
    for _ in 0..40 {
        c = c.add(t);
        t = t.mul(r2).div(Big::from_u64((n + 1) * (n + 2))).neg();
        n += 2;
        if t.is_zero() || t.e < c.e - 130 {
            break;
        }
    }
    match k.rem_euclid(4) {
        0 => (s, c),
        1 => (c, s.neg()),
        2 => (s.neg(), c.neg()),
        _ => (c.neg(), s),
    }
}

/// atan(t) for t >= 0.
fn atan_big(t: Big) -> Big {
    let one = Big::from_u64(1);
    // atan(t) = pi/2 - atan(1/t) for t > 1
    if t.cmp_abs(&one) == std::cmp::Ordering::Greater {
        return BIG_PI.ldexp(-1).sub(atan_big(one.div(t)));
    }
    // t in [0,1]; reduce around 1: atan(t) = pi/4 + atan((t-1)/(t+1)) for t > 0.4142
    let tan_pi8 = Big {
        sign: false,
        e: -2,
        m: 0xd413cccfe779921165f626cdd52afa7c,
    };
    if t.cmp_abs(&tan_pi8) == std::cmp::Ordering::Greater {
        let u = t.sub(one).div(t.add(one));
        return BIG_PI.ldexp(-2).add(atan_series(u));
    }
    atan_series(t)
}

fn atan_series(t: Big) -> Big {
    let t2 = t.mul(t);
    let mut s = Big::ZERO;
    let mut p = t;
    let mut n = 1u64;
    for _ in 0..80 {
        let term = p.div(Big::from_u64(n));
        s = s.add(term);
        p = p.mul(t2).neg();
        n += 2;
        if p.is_zero() || p.e < s.e - 130 {
            break;
        }
    }
    s
}

fn fpatan(y: F80, x: F80, env: Env, flags: &mut u16) -> F80 {
    let cy = y.class();
    let cx = x.class();
    let pi = BIG_PI;
    let res: Big = if cy == Class::Zero {
        if !x.sign {
            return F80::zero(y.sign);
        }
        pi
    } else if cx == Class::Zero {
        BIG_PI.ldexp(-1)
    } else if cy == Class::Inf && cx == Class::Inf {
        if x.sign {
            BIG_PI.mul(Big::from_u64(3)).ldexp(-2)
        } else {
            BIG_PI.ldexp(-2)
        }
    } else if cy == Class::Inf {
        BIG_PI.ldexp(-1)
    } else if cx == Class::Inf {
        if x.sign {
            pi
        } else {
            return F80::zero(y.sign);
        }
    } else {
        if cx == Class::Denormal || cy == Class::Denormal {
            *flags |= DE;
        }
        let by = Big::from_f80(y.abs());
        let bx = Big::from_f80(x.abs());
        let a = atan_big(by.div(bx));
        if x.sign { pi.sub(a) } else { a }
    };
    let res = if y.sign { res.neg() } else { res };
    res.to_f80(env, flags)
}

/// ln(m) for m in [1/2, 2] via 2*atanh((m-1)/(m+1)).
fn ln_big(m: Big) -> Big {
    let one = Big::from_u64(1);
    let z = m.sub(one).div(m.add(one));
    atanh2(z)
}

fn atanh2(z: Big) -> Big {
    let z2 = z.mul(z);
    let mut s = Big::ZERO;
    let mut p = z;
    let mut n = 1u64;
    for _ in 0..200 {
        let term = p.div(Big::from_u64(n));
        s = s.add(term);
        p = p.mul(z2);
        n += 2;
        if p.is_zero() || p.e < s.e - 130 {
            break;
        }
    }
    s.ldexp(1)
}

fn fyl2x(x: F80, y: F80, p1: bool, env: Env, flags: &mut u16) -> F80 {
    let cx = x.class();
    let cy = y.class();
    if p1 {
        // y * log2(1 + x)
        if cx == Class::Zero {
            if cy == Class::Inf {
                *flags |= IE;
                return F80::INDEFINITE;
            }
            return F80::zero(x.sign != y.sign);
        }
        if cx == Class::Inf || cy == Class::Inf {
            if cy == Class::Zero {
                *flags |= IE;
                return F80::INDEFINITE;
            }
            let sign = x.sign != y.sign;
            return F80::inf(sign);
        }
        if cy == Class::Zero {
            return F80::zero(x.sign != y.sign);
        }
        if cx == Class::Denormal || cy == Class::Denormal {
            *flags |= DE;
        }
        let bx = Big::from_f80(x);
        // ln(1+x) = 2 atanh(x / (2 + x))
        let z = bx.div(Big::from_u64(2).add(bx));
        let l = atanh2(z).mul(BIG_LOG2E);
        return l.mul(Big::from_f80(y)).to_f80(env, flags);
    }
    if x.sign && cx != Class::Zero {
        *flags |= IE;
        return F80::INDEFINITE;
    }
    match (cx, cy) {
        (Class::Zero, Class::Zero) => {
            *flags |= IE;
            return F80::INDEFINITE;
        }
        (Class::Zero, _) => {
            *flags |= ZE;
            return F80::inf(!y.sign);
        }
        (Class::Inf, Class::Zero) => {
            *flags |= IE;
            return F80::INDEFINITE;
        }
        (Class::Inf, _) => return F80::inf(y.sign),
        _ => {}
    }
    if cx == Class::Denormal || cy == Class::Denormal {
        *flags |= DE;
    }
    let u = x.unpack();
    let mut e = u.exp as i64;
    // m in [1,2)
    let mut m = Big {
        sign: false,
        e: 0,
        m: (u.man as u128) << 64,
    };
    let sqrt2 = Big {
        sign: false,
        e: 0,
        m: 0xb504f333f9de6484597d89b3754abe9f,
    };
    if m.cmp_abs(&sqrt2) == std::cmp::Ordering::Greater {
        m = m.ldexp(-1);
        e += 1;
    }
    let l = ln_big(m).mul(BIG_LOG2E);
    let eb = Big {
        sign: e < 0,
        ..Big::from_u64(e.unsigned_abs())
    };
    let log2x = eb.add(l);
    if cy == Class::Inf {
        if log2x.is_zero() {
            *flags |= IE;
            return F80::INDEFINITE;
        }
        return F80::inf(log2x.sign != y.sign);
    }
    if cy == Class::Zero {
        if cx == Class::Inf {
            *flags |= IE;
            return F80::INDEFINITE;
        }
        return F80::zero(y.sign != log2x.sign);
    }
    if log2x.is_zero() {
        return F80::zero(y.sign);
    }
    log2x.mul(Big::from_f80(y)).to_f80(env, flags)
}

#[allow(dead_code)]
fn unused(_: u16) -> u16 {
    OE | UE | PE
}
