//! Integer arithmetic with 486 flag semantics.

use super::*;

#[inline]
pub fn mask(sz: u8) -> u32 {
    match sz {
        1 => 0xFF,
        2 => 0xFFFF,
        _ => 0xFFFF_FFFF,
    }
}
#[inline]
pub fn sign(sz: u8) -> u32 {
    match sz {
        1 => 0x80,
        2 => 0x8000,
        _ => 0x8000_0000,
    }
}
#[inline]
pub fn bits(sz: u8) -> u32 {
    sz as u32 * 8
}
/// Sign extend a value of the given size to 32 bits.
#[inline]
pub fn sext(v: u32, sz: u8) -> u32 {
    match sz {
        1 => v as u8 as i8 as i32 as u32,
        2 => v as u16 as i16 as i32 as u32,
        _ => v,
    }
}

impl Cpu {
    #[inline]
    pub(crate) fn set_szp(&mut self, r: u32, sz: u8) {
        let r = r & mask(sz);
        let mut f = self.eflags & !(SF | ZF | PF);
        if r == 0 {
            f |= ZF;
        }
        if r & sign(sz) != 0 {
            f |= SF;
        }
        if parity(r) {
            f |= PF;
        }
        self.eflags = f;
    }

    #[inline]
    pub(crate) fn flags_logic(&mut self, r: u32, sz: u8) {
        self.eflags &= !(CF | OF | AF);
        self.set_szp(r, sz);
    }

    #[inline]
    pub(crate) fn flags_add(&mut self, a: u32, b: u32, c: u32, sz: u8) -> u32 {
        let m = mask(sz);
        let full = (a as u64) + (b as u64) + (c as u64);
        let r = (full as u32) & m;
        let mut f = self.eflags & !(CF | OF | AF);
        if full >> bits(sz) & 1 != 0 {
            f |= CF;
        }
        if (a ^ r) & (b ^ r) & sign(sz) != 0 {
            f |= OF;
        }
        if (a ^ b ^ r) & 0x10 != 0 {
            f |= AF;
        }
        self.eflags = f;
        self.set_szp(r, sz);
        r
    }

    #[inline]
    pub(crate) fn flags_sub(&mut self, a: u32, b: u32, c: u32, sz: u8) -> u32 {
        let m = mask(sz);
        let r = a.wrapping_sub(b).wrapping_sub(c) & m;
        let mut f = self.eflags & !(CF | OF | AF);
        if (a as u64) < (b as u64) + (c as u64) {
            f |= CF;
        }
        if (a ^ b) & (a ^ r) & sign(sz) != 0 {
            f |= OF;
        }
        if (a ^ b ^ r) & 0x10 != 0 {
            f |= AF;
        }
        self.eflags = f;
        self.set_szp(r, sz);
        r
    }

    /// The eight classic ALU operations (ADD OR ADC SBB AND SUB XOR CMP).
    #[inline]
    pub(crate) fn alu(&mut self, op: u8, a: u32, b: u32, sz: u8) -> u32 {
        let m = mask(sz);
        let (a, b) = (a & m, b & m);
        match op {
            0 => self.flags_add(a, b, 0, sz),
            1 => {
                let r = a | b;
                self.flags_logic(r, sz);
                r
            }
            2 => {
                let c = self.eflags & CF;
                self.flags_add(a, b, c, sz)
            }
            3 => {
                let c = self.eflags & CF;
                self.flags_sub(a, b, c, sz)
            }
            4 => {
                let r = a & b;
                self.flags_logic(r, sz);
                r
            }
            5 | 7 => self.flags_sub(a, b, 0, sz),
            _ => {
                let r = a ^ b;
                self.flags_logic(r, sz);
                r
            }
        }
    }

    pub(crate) fn inc(&mut self, a: u32, sz: u8) -> u32 {
        let c = self.eflags & CF;
        let r = self.flags_add(a & mask(sz), 1, 0, sz);
        self.eflags = (self.eflags & !CF) | c;
        r
    }
    pub(crate) fn dec(&mut self, a: u32, sz: u8) -> u32 {
        let c = self.eflags & CF;
        let r = self.flags_sub(a & mask(sz), 1, 0, sz);
        self.eflags = (self.eflags & !CF) | c;
        r
    }
    pub(crate) fn neg(&mut self, a: u32, sz: u8) -> u32 {
        self.flags_sub(0, a & mask(sz), 0, sz)
    }

    /// Rotates and shifts (group 2). Count already read from operand.
    pub(crate) fn shift(&mut self, op: u8, v: u32, count: u32, sz: u8) -> u32 {
        let m = mask(sz);
        let nb = bits(sz);
        let sb = sign(sz);
        let v = v & m;
        let cnt = count & 0x1F;
        if cnt == 0 {
            return v;
        }
        let mut f = self.eflags;
        let r: u32;
        match op {
            0 => {
                // ROL
                let c = cnt % nb;
                r = if c == 0 {
                    v
                } else {
                    ((v << c) | (v >> (nb - c))) & m
                };
                let cf = r & 1;
                f = (f & !(CF | OF)) | cf;
                if ((r & sb != 0) as u32) ^ cf != 0 {
                    f |= OF;
                }
            }
            1 => {
                // ROR
                let c = cnt % nb;
                r = if c == 0 {
                    v
                } else {
                    ((v >> c) | (v << (nb - c))) & m
                };
                f &= !(CF | OF);
                if r & sb != 0 {
                    f |= CF;
                }
                if ((r ^ (r << 1)) & sb) != 0 {
                    f |= OF;
                }
            }
            2 => {
                // RCL
                let c = cnt % (nb + 1);
                if c == 0 {
                    r = v;
                } else {
                    let cin = (f & CF) as u64;
                    let wide = (v as u64) | (cin << nb);
                    let tot = nb as u64 + 1;
                    let rot = ((wide << c) | (wide >> (tot - c as u64))) & ((1u64 << tot) - 1);
                    r = (rot as u32) & m;
                    let cf = ((rot >> nb) & 1) as u32;
                    f = (f & !CF) | cf;
                }
                f &= !OF;
                if ((r & sb != 0) as u32) ^ (f & CF) != 0 {
                    f |= OF;
                }
            }
            3 => {
                // RCR
                let c = cnt % (nb + 1);
                if c == 0 {
                    r = v;
                } else {
                    let cin = (f & CF) as u64;
                    let wide = (v as u64) | (cin << nb);
                    let tot = nb as u64 + 1;
                    let rot = ((wide >> c) | (wide << (tot - c as u64))) & ((1u64 << tot) - 1);
                    r = (rot as u32) & m;
                    let cf = ((rot >> nb) & 1) as u32;
                    f = (f & !CF) | cf;
                }
                f &= !OF;
                if (r ^ (r << 1)) & sb != 0 {
                    f |= OF;
                }
            }
            4 | 6 => {
                // SHL/SAL
                let res = if cnt < 32 { (v as u64) << cnt } else { 0 };
                r = (res as u32) & m;
                let cf = if cnt <= nb {
                    ((res >> nb) & 1) as u32
                } else {
                    0
                };
                f = (f & !(CF | OF | AF)) | cf;
                if ((r & sb != 0) as u32) ^ cf != 0 {
                    f |= OF;
                }
                if cnt & 0x1F != 0 {
                    f |= AF;
                }
                self.eflags = f;
                self.set_szp(r, sz);
                return r;
            }
            5 => {
                // SHR
                r = if cnt < 32 { v >> cnt } else { 0 };
                let cf = if cnt <= nb { (v >> (cnt - 1)) & 1 } else { 0 };
                f = (f & !(CF | OF | AF)) | cf;
                if cnt == 1 {
                    if v & sb != 0 {
                        f |= OF;
                    }
                } else if (r ^ (r << 1)) & sb != 0 {
                    f |= OF;
                }
                f |= AF;
                self.eflags = f;
                self.set_szp(r, sz);
                return r;
            }
            _ => {
                // SAR
                let sv = sext(v, sz) as i32;
                let c = cnt.min(31);
                r = ((sv >> c) as u32) & m;
                let cf = ((sv >> (c - 1).min(31)) & 1) as u32;
                let cf = if cnt >= nb { (v >> (nb - 1)) & 1 } else { cf };
                f = (f & !(CF | OF | AF)) | cf;
                f |= AF;
                self.eflags = f;
                self.set_szp(r, sz);
                return r;
            }
        }
        self.eflags = f;
        r
    }

    /// SHLD / SHRD
    pub(crate) fn shxd(&mut self, left: bool, dst: u32, src: u32, count: u32, sz: u8) -> u32 {
        let cnt = count & 0x1F;
        if cnt == 0 {
            return dst & mask(sz);
        }
        let nb = bits(sz);
        let m = mask(sz);
        let (r, cf) = if sz == 2 {
            // 16-bit operands: the 486 behaves as if on a 32-bit d:s pair
            let (d, s) = (dst & 0xFFFF, src & 0xFFFF);
            if left {
                let wide = ((d as u64) << 32) | ((s as u64) << 16) | d as u64;
                let res = wide << cnt;
                (((res >> 32) as u32) & 0xFFFF, ((res >> 48) & 1) as u32)
            } else {
                let wide = ((d as u64) << 32 >> 32) | ((s as u64) << 16) | ((d as u64) << 32);
                let wide = (d as u64) | ((s as u64) << 16) | ((d as u64) << 32);
                let res = wide >> cnt;
                let cf = ((wide >> (cnt - 1)) & 1) as u32;
                ((res as u32) & 0xFFFF, cf)
            }
        } else {
            let (d, s) = (dst as u64, src as u64);
            if left {
                let wide = (d << 32) | s;
                let res = wide << cnt;
                ((res >> 32) as u32, ((wide >> (64 - cnt)) & 1) as u32)
            } else {
                let wide = (s << 32) | d;
                let res = wide >> cnt;
                (res as u32, ((wide >> (cnt - 1)) & 1) as u32)
            }
        };
        let _ = nb;
        let r = r & m;
        let mut f = self.eflags & !(CF | OF | AF);
        f |= cf;
        if (r ^ dst) & sign(sz) != 0 {
            f |= OF;
        }
        self.eflags = f;
        self.set_szp(r, sz);
        r
    }

    pub(crate) fn cond(&self, c: u8) -> bool {
        let f = self.eflags;
        let r = match c >> 1 {
            0 => f & OF != 0,
            1 => f & CF != 0,
            2 => f & ZF != 0,
            3 => f & (CF | ZF) != 0,
            4 => f & SF != 0,
            5 => f & PF != 0,
            6 => (f & SF != 0) != (f & OF != 0),
            _ => f & ZF != 0 || ((f & SF != 0) != (f & OF != 0)),
        };
        r ^ (c & 1 != 0)
    }
}
