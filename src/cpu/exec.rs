//! Instruction decoder and executor.

use super::alu::{mask, sext, sign};
use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ea {
    pub md: u8,
    pub reg: u8,
    pub rm: u8,
    pub seg: usize,
    pub off: u32,
}

impl Ea {
    #[inline]
    pub fn is_reg(&self) -> bool {
        self.md == 3
    }
}

impl Cpu {
    #[inline]
    fn seg_or(&self, def: usize) -> usize {
        self.seg_ovr.unwrap_or(def)
    }

    pub(crate) fn modrm(&mut self, bus: &mut Bus) -> R<Ea> {
        let b = self.fetch8(bus)?;
        let md = b >> 6;
        let reg = (b >> 3) & 7;
        let rm = b & 7;
        if md == 3 {
            return Ok(Ea {
                md,
                reg,
                rm,
                seg: DS,
                off: 0,
            });
        }
        if !self.a32 {
            let r = &self.r;
            let (base, def) = match rm {
                0 => (r[EBX].wrapping_add(r[ESI]), DS),
                1 => (r[EBX].wrapping_add(r[EDI]), DS),
                2 => (r[EBP].wrapping_add(r[ESI]), SS),
                3 => (r[EBP].wrapping_add(r[EDI]), SS),
                4 => (r[ESI], DS),
                5 => (r[EDI], DS),
                6 => {
                    if md == 0 {
                        (0, DS)
                    } else {
                        (r[EBP], SS)
                    }
                }
                _ => (r[EBX], DS),
            };
            let disp = match md {
                0 => {
                    if rm == 6 {
                        self.fetch16(bus)? as u32
                    } else {
                        0
                    }
                }
                1 => self.fetch8(bus)? as i8 as i32 as u32,
                _ => self.fetch16(bus)? as u32,
            };
            let off = base.wrapping_add(disp) & 0xFFFF;
            return Ok(Ea {
                md,
                reg,
                rm,
                seg: self.seg_or(def),
                off,
            });
        }
        // 32-bit addressing
        let mut def = DS;
        let base: u32;
        if rm == 4 {
            let sib = self.fetch8(bus)?;
            let ss = sib >> 6;
            let idx = ((sib >> 3) & 7) as usize;
            let bs = (sib & 7) as usize;
            let b = if bs == 5 && md == 0 {
                self.fetch32(bus)?
            } else {
                if bs == ESP || bs == EBP {
                    def = SS;
                }
                self.r[bs]
            };
            if idx == 4 {
                // no index: the scale factor applies to the base register
                base = if bs == 5 && md == 0 { b } else { b << ss };
            } else {
                base = b.wrapping_add(self.r[idx] << ss);
            }
        } else if rm == 5 && md == 0 {
            base = self.fetch32(bus)?;
        } else {
            if rm == 5 {
                def = SS;
            }
            base = self.r[rm as usize];
        }
        let disp = match md {
            0 => 0,
            1 => self.fetch8(bus)? as i8 as i32 as u32,
            _ => self.fetch32(bus)?,
        };
        Ok(Ea {
            md,
            reg,
            rm,
            seg: self.seg_or(def),
            off: base.wrapping_add(disp),
        })
    }

    #[inline]
    pub(crate) fn rm_read(&mut self, bus: &mut Bus, ea: &Ea, sz: u8) -> R<u32> {
        if ea.md == 3 {
            Ok(self.get_reg(ea.rm as usize, sz))
        } else {
            self.cycles += 1;
            self.rd(bus, ea.seg, ea.off, sz)
        }
    }
    /// Read a memory operand that is going to be written back (checks
    /// write access first like the CPU does for read-modify-write).
    #[inline]
    pub(crate) fn rm_read_rmw(&mut self, bus: &mut Bus, ea: &Ea, sz: u8) -> R<u32> {
        if ea.md == 3 {
            return Ok(self.get_reg(ea.rm as usize, sz));
        }
        let lin = self.seg_check(ea.seg, ea.off, sz as u32, true)?;
        self.cycles += 2;
        if !self.ac_risk(lin, sz as u32)
            && let Some(i) = self.tlb_ram(lin, sz as u32, true)
        {
            let m = &bus.ram;
            return Ok(match sz {
                1 => m[i] as u32,
                2 => u16::from_le_bytes([m[i], m[i + 1]]) as u32,
                _ => u32::from_le_bytes([m[i], m[i + 1], m[i + 2], m[i + 3]]),
            });
        }
        let u = self.cpl == 3;
        // probe write access on every page touched
        self.translate(bus, lin, true, u)?;
        if (lin & 0xFFF) + sz as u32 > 0x1000 {
            self.translate(bus, lin.wrapping_add(sz as u32 - 1), true, u)?;
        }
        self.rd(bus, ea.seg, ea.off, sz)
    }
    #[inline]
    pub(crate) fn rm_write(&mut self, bus: &mut Bus, ea: &Ea, sz: u8, v: u32) -> R<()> {
        if ea.md == 3 {
            self.set_reg(ea.rm as usize, sz, v);
            Ok(())
        } else {
            self.wr(bus, ea.seg, ea.off, sz, v)
        }
    }

    #[inline]
    fn osz(&self) -> u8 {
        if self.o32 { 4 } else { 2 }
    }

    /// Jump to a new EIP within the current code segment.
    #[inline]
    pub(crate) fn jump_near(&mut self, target: u32) -> R<()> {
        let t = if self.o32 { target } else { target & 0xFFFF };
        if t > self.seg[CS].limit {
            return Err(gp(0));
        }
        self.eip = t;
        Ok(())
    }

    #[inline]
    fn counter(&self) -> u32 {
        if self.a32 {
            self.r[ECX]
        } else {
            self.r[ECX] & 0xFFFF
        }
    }
    #[inline]
    fn set_counter(&mut self, v: u32) {
        if self.a32 {
            self.r[ECX] = v
        } else {
            self.set_reg16(ECX, v as u16)
        }
    }

    fn peek8(&mut self, bus: &mut Bus) -> u8 {
        let lin = self.seg[CS].base.wrapping_add(self.eip);
        match self.peek_translate(bus, lin) {
            Some(p) => bus.read_phys8(p),
            None => 0,
        }
    }

    /// Check whether a LOCK prefix is legal for this instruction.
    fn lock_check(&mut self, bus: &mut Bus, op: u8) -> R<()> {
        let m = self.peek8(bus);
        let mem = m >> 6 != 3;
        let reg = (m >> 3) & 7;
        let ok = match op {
            0x00 | 0x01 | 0x08 | 0x09 | 0x10 | 0x11 | 0x18 | 0x19 | 0x20 | 0x21 | 0x28 | 0x29
            | 0x30 | 0x31 => mem,
            0x80..=0x83 => mem && reg != 7,
            0x86 | 0x87 => mem,
            0xF6 | 0xF7 => mem && (reg == 2 || reg == 3),
            0xFE | 0xFF => mem && reg < 2,
            _ => false,
        };
        if ok { Ok(()) } else { Err(ud()) }
    }

    fn lock_check_0f(&mut self, bus: &mut Bus, op: u8) -> R<()> {
        let m = self.peek8(bus);
        let mem = m >> 6 != 3;
        let reg = (m >> 3) & 7;
        let ok = match op {
            0xAB | 0xB3 | 0xBB | 0xB0 | 0xB1 | 0xC0 | 0xC1 => mem,
            0xBA => mem && reg >= 5,
            _ => false,
        };
        if ok { Ok(()) } else { Err(ud()) }
    }

    #[inline(always)]
    pub(crate) fn exec(&mut self, bus: &mut Bus) -> R<()> {
        let big = self.seg[CS].big();
        self.o32 = big;
        self.a32 = big;
        self.seg_ovr = None;
        self.rep = 0;
        self.lock = false;
        let mut op = self.fetch8(bus)?;
        let mut n = 0;
        while IS_PREFIX[op as usize] {
            match op {
                0x26 => self.seg_ovr = Some(ES),
                0x2E => self.seg_ovr = Some(CS),
                0x36 => self.seg_ovr = Some(SS),
                0x3E => self.seg_ovr = Some(DS),
                0x64 => self.seg_ovr = Some(FS),
                0x65 => self.seg_ovr = Some(GS),
                0x66 => self.o32 = !big,
                0x67 => self.a32 = !big,
                0xF0 => self.lock = true,
                0xF2 | 0xF3 => self.rep = op,
                _ => {}
            }
            n += 1;
            if n >= 15 {
                return Err(gp(0));
            }
            op = self.fetch8(bus)?;
        }
        if self.lock && op != 0x0F {
            self.lock_check(bus, op)?;
        }
        self.cycles += 1 + self.slow as u64;
        let osz = self.osz();
        match op {
            0x00..=0x3F if op & 7 < 6 => {
                let aop = op >> 3;
                match op & 7 {
                    0 | 1 => {
                        let sz = if op & 1 == 0 { 1 } else { osz };
                        let ea = self.modrm(bus)?;
                        let b = self.get_reg(ea.reg as usize, sz);
                        if aop == 7 {
                            let a = self.rm_read(bus, &ea, sz)?;
                            self.alu(7, a, b, sz);
                        } else {
                            let a = self.rm_read_rmw(bus, &ea, sz)?;
                            let r = self.alu(aop, a, b, sz);
                            self.rm_write(bus, &ea, sz, r)?;
                        }
                    }
                    2 | 3 => {
                        let sz = if op & 1 == 0 { 1 } else { osz };
                        let ea = self.modrm(bus)?;
                        let b = self.rm_read(bus, &ea, sz)?;
                        let a = self.get_reg(ea.reg as usize, sz);
                        let r = self.alu(aop, a, b, sz);
                        if aop != 7 {
                            self.set_reg(ea.reg as usize, sz, r);
                        }
                    }
                    4 => {
                        let b = self.fetch8(bus)? as u32;
                        let a = self.r[EAX] & 0xFF;
                        let r = self.alu(aop, a, b, 1);
                        if aop != 7 {
                            self.set_reg8(EAX, r as u8);
                        }
                    }
                    _ => {
                        let b = self.fetch_sz(bus, osz)?;
                        let a = self.get_reg(EAX, osz);
                        let r = self.alu(aop, a, b, osz);
                        if aop != 7 {
                            self.set_reg(EAX, osz, r);
                        }
                    }
                }
            }
            0x0F => return self.exec_0f(bus),
            0x40..=0x47 => {
                let i = (op & 7) as usize;
                let v = self.get_reg(i, osz);
                let r = self.inc(v, osz);
                self.set_reg(i, osz, r);
            }
            0x48..=0x4F => {
                let i = (op & 7) as usize;
                let v = self.get_reg(i, osz);
                let r = self.dec(v, osz);
                self.set_reg(i, osz, r);
            }
            0x50..=0x57 => {
                let v = self.get_reg((op & 7) as usize, osz);
                self.push(bus, v)?;
            }
            0x58..=0x5F => {
                self.cycles += 3;
                let v = self.pop(bus)?;
                self.set_reg((op & 7) as usize, osz, v);
            }
            0x70..=0x7F => {
                let d = self.fetch8(bus)? as i8 as i32 as u32;
                if self.cond(op & 0xF) {
                    self.jump_near(self.eip.wrapping_add(d))?;
                    self.cycles += 2;
                }
            }
            0x80..=0x83 => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let a = if ea.reg == 7 {
                    self.rm_read(bus, &ea, sz)?
                } else {
                    self.rm_read_rmw(bus, &ea, sz)?
                };
                let b = match op {
                    0x80 | 0x82 => self.fetch8(bus)? as u32,
                    0x81 => self.fetch_sz(bus, osz)?,
                    _ => self.fetch8(bus)? as i8 as i32 as u32,
                };
                let r = self.alu(ea.reg, a, b, sz);
                if ea.reg != 7 {
                    self.rm_write(bus, &ea, sz, r)?;
                }
            }
            0x84 | 0x85 => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let a = self.rm_read(bus, &ea, sz)?;
                let b = self.get_reg(ea.reg as usize, sz);
                self.alu(4, a, b, sz);
            }
            0x88..=0x8B => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                if op & 2 == 0 {
                    let v = self.get_reg(ea.reg as usize, sz);
                    self.rm_write(bus, &ea, sz, v)?;
                } else {
                    let v = self.rm_read(bus, &ea, sz)?;
                    self.set_reg(ea.reg as usize, sz, v);
                }
            }
            0x8D => {
                let ea = self.modrm(bus)?;
                if ea.is_reg() {
                    return Err(ud());
                }
                self.set_reg(ea.reg as usize, osz, ea.off);
            }
            0xA0..=0xA3 => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let off = if self.a32 {
                    self.fetch32(bus)?
                } else {
                    self.fetch16(bus)? as u32
                };
                let s = self.seg_or(DS);
                if op & 2 == 0 {
                    let v = self.rd(bus, s, off, sz)?;
                    self.set_reg(EAX, sz, v);
                } else {
                    let v = self.get_reg(EAX, sz);
                    self.wr(bus, s, off, sz, v)?;
                }
            }
            0xA4..=0xA7 | 0xAA..=0xAF => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                self.string_op(bus, op, sz)?;
            }
            0xA8 => {
                let b = self.fetch8(bus)? as u32;
                let a = self.r[EAX] & 0xFF;
                self.alu(4, a, b, 1);
            }
            0xA9 => {
                let b = self.fetch_sz(bus, osz)?;
                let a = self.get_reg(EAX, osz);
                self.alu(4, a, b, osz);
            }
            0xB0..=0xB7 => {
                let v = self.fetch8(bus)?;
                self.set_reg8((op & 7) as usize, v);
            }
            0xB8..=0xBF => {
                let v = self.fetch_sz(bus, osz)?;
                self.set_reg((op & 7) as usize, osz, v);
            }
            0xC0 | 0xC1 | 0xD0..=0xD3 => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let v = self.rm_read_rmw(bus, &ea, sz)?;
                let cnt = match op {
                    0xC0 | 0xC1 => self.fetch8(bus)? as u32,
                    0xD0 | 0xD1 => 1,
                    _ => self.r[ECX] & 0xFF,
                };
                let r = self.shift(ea.reg, v, cnt, sz);
                if cnt & 0x1F != 0 {
                    self.rm_write(bus, &ea, sz, r)?;
                }
                self.cycles += 1;
            }
            0xC2 | 0xC3 => {
                let imm = if op == 0xC2 {
                    self.fetch16(bus)? as u32
                } else {
                    0
                };
                let t = self.pop(bus)?;
                self.jump_near(t)?;
                let sp = self.sp().wrapping_add(imm);
                self.set_sp(sp);
                self.cycles += 4;
            }
            0xC6 | 0xC7 => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let v = self.fetch_sz(bus, sz)?;
                if ea.reg != 0 {
                    return Err(ud());
                }
                self.rm_write(bus, &ea, sz, v)?;
            }
            0xE0..=0xE3 => {
                let d = self.fetch8(bus)? as i8 as i32 as u32;
                let take = if op == 0xE3 {
                    self.counter() == 0
                } else {
                    let c = self.counter().wrapping_sub(1);
                    self.set_counter(c);
                    let c = if self.a32 { c } else { c & 0xFFFF };
                    let z = self.eflags & ZF != 0;
                    c != 0
                        && match op {
                            0xE0 => !z,
                            0xE1 => z,
                            _ => true,
                        }
                };
                if take {
                    self.jump_near(self.eip.wrapping_add(d))?;
                    self.cycles += 2;
                }
            }
            0xE8 => {
                let d = self.fetch_sz(bus, osz)?;
                let ret = self.eip;
                let t = self.eip.wrapping_add(d);
                let t = if self.o32 { t } else { t & 0xFFFF };
                if t > self.seg[CS].limit {
                    return Err(gp(0));
                }
                self.push(bus, ret)?;
                self.eip = t;
                self.cycles += 2;
            }
            0xE9 => {
                let d = self.fetch_sz(bus, osz)?;
                self.jump_near(self.eip.wrapping_add(d))?;
                self.cycles += 2;
            }
            0xEB => {
                let d = self.fetch8(bus)? as i8 as i32 as u32;
                self.jump_near(self.eip.wrapping_add(d))?;
                self.cycles += 2;
            }
            0xF6 | 0xF7 => {
                let sz = if op == 0xF6 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                self.group3(bus, &ea, sz)?;
            }
            0xFE => {
                let ea = self.modrm(bus)?;
                match ea.reg {
                    0 | 1 => {
                        let v = self.rm_read_rmw(bus, &ea, 1)?;
                        let r = if ea.reg == 0 {
                            self.inc(v, 1)
                        } else {
                            self.dec(v, 1)
                        };
                        self.rm_write(bus, &ea, 1, r)?;
                    }
                    _ => return Err(ud()),
                }
            }
            0xFF => {
                let ea = self.modrm(bus)?;
                match ea.reg {
                    0 | 1 => {
                        let v = self.rm_read_rmw(bus, &ea, osz)?;
                        let r = if ea.reg == 0 {
                            self.inc(v, osz)
                        } else {
                            self.dec(v, osz)
                        };
                        self.rm_write(bus, &ea, osz, r)?;
                    }
                    2 => {
                        let t = self.rm_read(bus, &ea, osz)?;
                        let ret = self.eip;
                        let t = if self.o32 { t } else { t & 0xFFFF };
                        if t > self.seg[CS].limit {
                            return Err(gp(0));
                        }
                        self.push(bus, ret)?;
                        self.eip = t;
                        self.cycles += 3;
                    }
                    3 | 5 => {
                        if ea.is_reg() {
                            return Err(ud());
                        }
                        let off = self.rd(bus, ea.seg, ea.off, osz)?;
                        let sel = self.rd16(bus, ea.seg, ea.off.wrapping_add(osz as u32))?;
                        if ea.reg == 3 {
                            self.call_far(bus, sel, off)?;
                        } else {
                            self.jmp_far(bus, sel, off)?;
                        }
                        self.cycles += 15;
                    }
                    4 => {
                        let t = self.rm_read(bus, &ea, osz)?;
                        self.jump_near(t)?;
                        self.cycles += 3;
                    }
                    6 => {
                        let v = self.rm_read(bus, &ea, osz)?;
                        self.push(bus, v)?;
                    }
                    _ => return Err(ud()),
                }
            }
            _ => return self.exec_cold(bus, op),
        }
        Ok(())
    }

    /// Less frequent one-byte opcodes, kept out of [`Cpu::exec`] so that
    /// the hot path stays small.
    #[inline(never)]
    fn exec_cold(&mut self, bus: &mut Bus, op: u8) -> R<()> {
        let osz = self.osz();
        match op {
            0x06 | 0x0E | 0x16 | 0x1E => {
                let s = (op >> 3) as usize;
                let v = self.seg[s].sel;
                self.push_sreg(bus, v)?;
            }
            0x07 | 0x17 | 0x1F => {
                let s = (op >> 3) as usize;
                let sp = self.sp();
                let v = self.rd16(bus, SS, sp)?;
                // the new ESP is computed with the old stack size
                let nsp = if self.stack32() {
                    sp.wrapping_add(osz as u32)
                } else {
                    (self.r[ESP] & 0xFFFF_0000) | (sp.wrapping_add(osz as u32) & 0xFFFF)
                };
                self.load_seg(bus, s, v)?;
                self.r[ESP] = nsp;
                if s == SS {
                    self.inhibit = true;
                }
            }
            0x27 => self.daa(),
            0x2F => self.das(),
            0x37 => self.aaa(),
            0x3F => self.aas(),
            0x60 => {
                // PUSHA: check the whole frame first
                let orig = self.r[ESP];
                for i in 0..8 {
                    let v = if i == ESP { orig } else { self.r[i] };
                    self.push(bus, v)?;
                }
            }
            0x61 => {
                let mut v = [0u32; 8];
                for i in (0..8).rev() {
                    v[i] = self.pop(bus)?;
                }
                for (i, val) in v.iter().enumerate() {
                    if i != ESP {
                        self.set_reg(i, osz, *val);
                    }
                }
                if self.o32 && !self.stack32() {
                    self.r[ESP] = (v[ESP] & 0xFFFF_0000) | (self.r[ESP] & 0xFFFF);
                }
            }
            0x62 => {
                let ea = self.modrm(bus)?;
                if ea.is_reg() {
                    return Err(ud());
                }
                let idx = sext(self.get_reg(ea.reg as usize, osz), osz) as i32;
                let lo = sext(self.rd(bus, ea.seg, ea.off, osz)?, osz) as i32;
                let hi = sext(
                    self.rd(bus, ea.seg, ea.off.wrapping_add(osz as u32), osz)?,
                    osz,
                ) as i32;
                if idx < lo || idx > hi {
                    return Err(Fault {
                        vector: 5,
                        error: None,
                    });
                }
            }
            0x63 => {
                if !self.pmode() || self.v86() {
                    return Err(ud());
                }
                let ea = self.modrm(bus)?;
                // ARPL only writes when the RPL changes
                let d = self.rm_read(bus, &ea, 2)? as u16;
                let s = self.reg16(ea.reg as usize);
                if d & 3 < s & 3 {
                    self.rm_write(bus, &ea, 2, ((d & !3) | (s & 3)) as u32)?;
                    self.eflags |= ZF;
                } else {
                    self.eflags &= !ZF;
                }
            }
            0x68 => {
                let v = self.fetch_sz(bus, osz)?;
                self.push(bus, v)?;
            }
            0x6A => {
                let v = self.fetch8(bus)? as i8 as i32 as u32;
                self.push(bus, v)?;
            }
            0x69 | 0x6B => {
                let ea = self.modrm(bus)?;
                let a = self.rm_read(bus, &ea, osz)?;
                let b = if op == 0x69 {
                    self.fetch_sz(bus, osz)?
                } else {
                    self.fetch8(bus)? as i8 as i32 as u32
                };
                let r = self.imul2(a, b, osz);
                self.set_reg(ea.reg as usize, osz, r);
                self.cycles += 12;
            }
            0x6C..=0x6F => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let port = self.r[EDX] as u16;
                self.check_io(bus, port, sz)?;
                self.string_op(bus, op, sz)?;
            }
            0x86 | 0x87 => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let a = self.rm_read_rmw(bus, &ea, sz)?;
                let b = self.get_reg(ea.reg as usize, sz);
                self.rm_write(bus, &ea, sz, b)?;
                self.set_reg(ea.reg as usize, sz, a);
            }
            0x8C => {
                let ea = self.modrm(bus)?;
                if ea.reg > 5 {
                    return Err(ud());
                }
                let v = self.seg[ea.reg as usize].sel as u32;
                if ea.is_reg() {
                    self.set_reg(ea.rm as usize, osz, v);
                } else {
                    self.wr16(bus, ea.seg, ea.off, v as u16)?;
                }
            }
            0x8E => {
                let ea = self.modrm(bus)?;
                if ea.reg == CS as u8 || ea.reg > 5 {
                    return Err(ud());
                }
                let v = self.rm_read(bus, &ea, 2)? as u16;
                self.load_seg(bus, ea.reg as usize, v)?;
                if ea.reg as usize == SS {
                    self.inhibit = true;
                }
            }
            0x8F => {
                // POP r/m: ESP is incremented before the address is computed
                let v = self.pop(bus)?;
                let ea = self.modrm(bus)?;
                if ea.reg != 0 {
                    return Err(ud());
                }
                self.rm_write(bus, &ea, osz, v)?;
            }
            0x90 => {
                if self.rep == 0xF3 {
                    // PAUSE is not a thing on the 486; plain NOP
                }
            }
            0x91..=0x97 => {
                let i = (op & 7) as usize;
                let a = self.get_reg(EAX, osz);
                let b = self.get_reg(i, osz);
                self.set_reg(EAX, osz, b);
                self.set_reg(i, osz, a);
            }
            0x98 => {
                if self.o32 {
                    self.r[EAX] = self.r[EAX] as u16 as i16 as i32 as u32;
                } else {
                    let v = self.r[EAX] as u8 as i8 as i16 as u16;
                    self.set_reg16(EAX, v);
                }
            }
            0x99 => {
                if self.o32 {
                    self.r[EDX] = if self.r[EAX] & 0x8000_0000 != 0 {
                        0xFFFF_FFFF
                    } else {
                        0
                    };
                } else {
                    let v = if self.r[EAX] & 0x8000 != 0 { 0xFFFF } else { 0 };
                    self.set_reg16(EDX, v);
                }
            }
            0x9A => {
                let off = self.fetch_sz(bus, osz)?;
                let sel = self.fetch16(bus)?;
                self.call_far(bus, sel, off)?;
                self.cycles += 15;
            }
            0x9B => {
                if self.cr0 & (CR0_MP | CR0_TS) == (CR0_MP | CR0_TS) {
                    return Err(nm());
                }
                self.fpu_check_pending(bus)?;
            }
            0x9C => {
                if self.v86() && self.iopl() < 3 {
                    return Err(gp(0));
                }
                let f = self.get_flags() & !(VM | RF);
                self.push(bus, f)?;
            }
            0x9D => {
                if self.v86() && self.iopl() < 3 {
                    return Err(gp(0));
                }
                let v = self.pop(bus)?;
                self.popf_value(v);
            }
            0x9E => {
                let ah = (self.r[EAX] >> 8) & 0xD5;
                self.eflags = (self.eflags & !0xD5) | ah | 2;
            }
            0x9F => {
                let f = (self.eflags & 0xD5) | 2;
                self.set_reg8(4, f as u8);
            }
            0xC4 | 0xC5 => {
                let ea = self.modrm(bus)?;
                if ea.is_reg() {
                    return Err(ud());
                }
                let off = self.rd(bus, ea.seg, ea.off, osz)?;
                let sel = self.rd16(bus, ea.seg, ea.off.wrapping_add(osz as u32))?;
                self.load_seg(bus, if op == 0xC4 { ES } else { DS }, sel)?;
                self.set_reg(ea.reg as usize, osz, off);
                self.cycles += 5;
            }
            0xC8 => {
                let size = self.fetch16(bus)? as u32;
                let level = (self.fetch8(bus)? & 0x1F) as u32;
                self.enter(bus, size, level)?;
            }
            0xC9 => {
                // LEAVE
                let bp = if self.stack32() {
                    self.r[EBP]
                } else {
                    self.r[EBP] & 0xFFFF
                };
                let v = self.rd(bus, SS, bp, osz)?;
                self.set_sp(bp.wrapping_add(osz as u32));
                self.set_reg(EBP, osz, v);
            }
            0xCA | 0xCB => {
                let imm = if op == 0xCA {
                    self.fetch16(bus)? as u32
                } else {
                    0
                };
                self.ret_far(bus, imm)?;
                self.cycles += 15;
            }
            0xCC => {
                self.soft_int(bus, 3, true)?;
            }
            0xCD => {
                let n = self.fetch8(bus)?;
                self.soft_int(bus, n, false)?;
            }
            0xCE => {
                if self.eflags & OF != 0 {
                    self.soft_int(bus, 4, true)?;
                }
            }
            0xCF => {
                self.iret(bus)?;
                self.cycles += 15;
            }
            0xD4 => {
                let b = self.fetch8(bus)?;
                if b == 0 {
                    return Err(de());
                }
                let al = self.r[EAX] as u8;
                let r = al % b;
                self.set_reg16(EAX, ((al / b) as u16) << 8 | r as u16);
                self.eflags &= !(CF | OF | AF);
                self.set_szp(r as u32, 1);
                self.cycles += 14;
            }
            0xD5 => {
                let b = self.fetch8(bus)?;
                let al = self.r[EAX] as u8;
                let ah = (self.r[EAX] >> 8) as u8;
                let prod = ah.wrapping_mul(b);
                let r = self.flags_add(al as u32, prod as u32, 0, 1) as u8;
                self.set_reg16(EAX, r as u16);
                self.cycles += 14;
            }
            0xD6 => {
                let v = if self.cf() { 0xFF } else { 0 };
                self.set_reg8(EAX, v);
            }
            0xD7 => {
                let base = if self.a32 {
                    self.r[EBX]
                } else {
                    self.r[EBX] & 0xFFFF
                };
                let off = base.wrapping_add(self.r[EAX] & 0xFF);
                let off = if self.a32 { off } else { off & 0xFFFF };
                let s = self.seg_or(DS);
                let v = self.rd8(bus, s, off)?;
                self.set_reg8(EAX, v);
            }
            0xD8..=0xDF => {
                self.fpu_exec(bus, op)?;
            }
            0xE4 | 0xE5 | 0xEC | 0xED => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let port = if op < 0xE8 {
                    self.fetch8(bus)? as u16
                } else {
                    self.r[EDX] as u16
                };
                self.check_io(bus, port, sz)?;
                bus.cycles = self.cycles;
                let v = bus.io_read(port, sz);
                self.set_reg(EAX, sz, v);
                self.cycles += 40;
            }
            0xE6 | 0xE7 | 0xEE | 0xEF => {
                let sz = if op & 1 == 0 { 1 } else { osz };
                let port = if op < 0xE8 {
                    self.fetch8(bus)? as u16
                } else {
                    self.r[EDX] as u16
                };
                self.check_io(bus, port, sz)?;
                if op == 0xE6 && port == TRAP_PORT as u16 && self.hle_trap(bus) {
                    return Ok(());
                }
                let v = self.get_reg(EAX, sz);
                bus.cycles = self.cycles;
                bus.io_write(port, sz, v);
                if bus.a20 != self.a20_seen {
                    self.flush_tlb();
                    self.a20_seen = bus.a20;
                }
                self.cycles += 40;
            }
            0xEA => {
                let off = self.fetch_sz(bus, osz)?;
                let sel = self.fetch16(bus)?;
                self.jmp_far(bus, sel, off)?;
                self.cycles += 12;
            }
            0xF1 => {
                // ICEBP: single step trap through IDT vector 1
                self.raise(bus, 1, None, false)?;
            }
            0xF4 => {
                if self.pmode() && self.cpl != 0 {
                    return Err(gp(0));
                }
                self.halted = true;
            }
            0xF5 => self.eflags ^= CF,
            0xF8 => self.eflags &= !CF,
            0xF9 => self.eflags |= CF,
            0xFA | 0xFB => {
                if self.pmode() {
                    let iopl = self.iopl();
                    let ok = if self.v86() {
                        iopl == 3
                    } else {
                        self.cpl <= iopl
                    };
                    if !ok {
                        return Err(gp(0));
                    }
                }
                if op == 0xFA {
                    self.eflags &= !IF;
                } else {
                    if self.eflags & IF == 0 {
                        self.inhibit = true;
                    }
                    self.eflags |= IF;
                }
            }
            0xFC => self.eflags &= !DF,
            0xFD => self.eflags |= DF,
            _ => return Err(ud()),
        }
        Ok(())
    }

    /// Check the bytes after `OUT TRAP_PORT,AL` for the BIOS trap signature.
    fn hle_trap(&mut self, bus: &mut Bus) -> bool {
        let lin = self.seg[CS].base.wrapping_add(self.eip);
        let Some(p) = self.peek_translate(bus, lin) else {
            return false;
        };
        if !bus.is_rom(p) {
            // A memory manager (EMM386) may run a RAM copy of a ROM page;
            // accept it when the copy matches the ROM at that address.
            let rom_here = (0xC0000..0x100000).contains(&lin) && bus.is_rom(lin);
            if !rom_here || (0..3).any(|i| bus.read_phys8(p + i) != bus.read_phys8(lin + i)) {
                return false;
            }
        }
        if bus.read_phys8(p) != 0xEB || bus.read_phys8(p + 1) != 0x01 {
            return false;
        }
        let n = bus.read_phys8(p + 2);
        self.eip = self.eip.wrapping_add(3);
        self.trap_pending = Some(n);
        true
    }

    pub(crate) fn push_sreg(&mut self, bus: &mut Bus, v: u16) -> R<()> {
        if self.o32 {
            // 32-bit push of a segment register writes only the low word
            let sp = self.sp().wrapping_sub(4);
            let sp = if self.stack32() { sp } else { sp & 0xFFFF };
            self.seg_check(SS, sp, 4, true)?;
            self.wr16(bus, SS, sp, v)?;
            self.set_sp(sp);
            Ok(())
        } else {
            self.push16(bus, v)
        }
    }

    pub(crate) fn popf_value(&mut self, v: u32) {
        let mut m: u32 = CF | PF | AF | ZF | SF | TF | DF | OF | NT;
        if self.o32 {
            m |= AC | ID;
        } else {
            m &= 0xFFFF;
        }
        if !self.pmode() || self.cpl == 0 {
            m |= IOPL;
        }
        if !self.pmode() || self.v86() || self.cpl <= self.iopl() {
            m |= IF;
        }
        self.set_flags_masked(v, m);
        if self.o32 {
            self.eflags &= !RF;
        }
    }

    fn enter(&mut self, bus: &mut Bus, size: u32, level: u32) -> R<()> {
        let osz = self.osz() as u32;
        let s32 = self.stack32();
        let wrap = |v: u32| if s32 { v } else { v & 0xFFFF };
        let mut sp = self.sp();
        // push BP
        sp = wrap(sp.wrapping_sub(osz));
        let bp = self.get_reg(EBP, osz as u8);
        self.wr(bus, SS, sp, osz as u8, bp)?;
        // FrameTemp is the whole ESP (its upper half kept with a 16-bit stack)
        let frame = if s32 {
            sp
        } else {
            (self.r[ESP] & 0xFFFF_0000) | sp
        };
        if level > 0 {
            let mut tbp = if s32 {
                self.r[EBP]
            } else {
                self.r[EBP] & 0xFFFF
            };
            for _ in 1..level {
                tbp = wrap(tbp.wrapping_sub(osz));
                let v = self.rd(bus, SS, tbp, osz as u8)?;
                sp = wrap(sp.wrapping_sub(osz));
                self.wr(bus, SS, sp, osz as u8, v)?;
            }
            sp = wrap(sp.wrapping_sub(osz));
            self.wr(bus, SS, sp, osz as u8, frame)?;
        }
        let nsp = wrap(sp.wrapping_sub(size));
        // the new stack top must be accessible
        if size > 0 {
            let lin = self.seg_check(SS, nsp, 1, true)?;
            let u = self.cpl == 3;
            self.translate(bus, lin, true, u)?;
        }
        self.set_reg(EBP, osz as u8, frame);
        self.set_sp(nsp);
        self.cycles += 10 + level as u64 * 4;
        Ok(())
    }

    fn imul2(&mut self, a: u32, b: u32, sz: u8) -> u32 {
        let x = sext(a, sz) as i32 as i64;
        let y = sext(b, sz) as i32 as i64;
        let p = x * y;
        let r = (p as u32) & mask(sz);
        let over = sext(r, sz) as i32 as i64 != p;
        self.set_flag(CF, over);
        self.set_flag(OF, over);
        self.set_szp(r, sz);
        self.eflags &= !AF;
        r
    }

    fn group3(&mut self, bus: &mut Bus, ea: &Ea, sz: u8) -> R<()> {
        match ea.reg {
            0 | 1 => {
                let a = self.rm_read(bus, ea, sz)?;
                let b = self.fetch_sz(bus, sz)?;
                self.alu(4, a, b, sz);
            }
            2 => {
                let a = self.rm_read_rmw(bus, ea, sz)?;
                self.rm_write(bus, ea, sz, !a & mask(sz))?;
            }
            3 => {
                let a = self.rm_read_rmw(bus, ea, sz)?;
                let r = self.neg(a, sz);
                self.rm_write(bus, ea, sz, r)?;
            }
            4 => {
                let b = self.rm_read(bus, ea, sz)? as u64;
                let a = self.get_reg(EAX, sz) as u64;
                let p = a * b;
                let hi = match sz {
                    1 => {
                        self.set_reg16(EAX, p as u16);
                        (p >> 8) as u32
                    }
                    2 => {
                        self.set_reg16(EAX, p as u16);
                        self.set_reg16(EDX, (p >> 16) as u16);
                        (p >> 16) as u32
                    }
                    _ => {
                        self.r[EAX] = p as u32;
                        self.r[EDX] = (p >> 32) as u32;
                        (p >> 32) as u32
                    }
                };
                let over = hi != 0;
                self.set_flag(CF, over);
                self.set_flag(OF, over);
                self.set_szp(p as u32, sz);
                self.eflags &= !AF;
                self.cycles += 12;
            }
            5 => {
                let b = sext(self.rm_read(bus, ea, sz)?, sz) as i32 as i64;
                let a = sext(self.get_reg(EAX, sz), sz) as i32 as i64;
                let p = a * b;
                let over = match sz {
                    1 => {
                        self.set_reg16(EAX, p as u16);
                        p as i8 as i64 != p
                    }
                    2 => {
                        self.set_reg16(EAX, p as u16);
                        self.set_reg16(EDX, (p >> 16) as u16);
                        p as i16 as i64 != p
                    }
                    _ => {
                        self.r[EAX] = p as u32;
                        self.r[EDX] = (p >> 32) as u32;
                        p as i32 as i64 != p
                    }
                };
                self.set_flag(CF, over);
                self.set_flag(OF, over);
                self.set_szp(p as u32, sz);
                self.eflags &= !AF;
                self.cycles += 12;
            }
            6 => {
                let d = self.rm_read(bus, ea, sz)? as u64;
                if d == 0 {
                    return Err(de());
                }
                match sz {
                    1 => {
                        let n = (self.r[EAX] & 0xFFFF) as u64;
                        let q = n / d;
                        if q > 0xFF {
                            return Err(de());
                        }
                        self.set_reg16(EAX, ((n % d) as u16) << 8 | q as u16);
                    }
                    2 => {
                        let n =
                            ((self.r[EDX] & 0xFFFF) as u64) << 16 | (self.r[EAX] & 0xFFFF) as u64;
                        let q = n / d;
                        if q > 0xFFFF {
                            return Err(de());
                        }
                        self.set_reg16(EAX, q as u16);
                        self.set_reg16(EDX, (n % d) as u16);
                    }
                    _ => {
                        let n = (self.r[EDX] as u64) << 32 | self.r[EAX] as u64;
                        let q = n / d;
                        if q > 0xFFFF_FFFF {
                            return Err(de());
                        }
                        self.r[EAX] = q as u32;
                        self.r[EDX] = (n % d) as u32;
                    }
                }
                self.cycles += 20 + 4 * sz as u64;
            }
            _ => {
                let d = sext(self.rm_read(bus, ea, sz)?, sz) as i32 as i64;
                if d == 0 {
                    return Err(de());
                }
                match sz {
                    1 => {
                        let n = self.r[EAX] as u16 as i16 as i64;
                        let q = n / d;
                        if q > 127 || q < -128 {
                            return Err(de());
                        }
                        self.set_reg16(EAX, ((n % d) as u8 as u16) << 8 | q as u8 as u16);
                    }
                    2 => {
                        let n =
                            (((self.r[EDX] & 0xFFFF) << 16) | (self.r[EAX] & 0xFFFF)) as i32 as i64;
                        let q = n / d;
                        if q > 32767 || q < -32768 {
                            return Err(de());
                        }
                        self.set_reg16(EAX, q as u16);
                        self.set_reg16(EDX, (n % d) as u16);
                    }
                    _ => {
                        let n = ((self.r[EDX] as u64) << 32 | self.r[EAX] as u64) as i64 as i128;
                        let q = n / d as i128;
                        if q > i32::MAX as i128 || q < i32::MIN as i128 {
                            return Err(de());
                        }
                        self.r[EAX] = q as u32;
                        self.r[EDX] = (n % d as i128) as u32;
                    }
                }
                self.cycles += 24 + 4 * sz as u64;
            }
        }
        Ok(())
    }

    fn daa(&mut self) {
        let al = self.r[EAX] as u8;
        let old_cf = self.cf();
        let mut a = al;
        let mut cf = false;
        let af = self.eflags & AF != 0;
        if al & 0xF > 9 || af {
            a = a.wrapping_add(6);
            cf = old_cf || al > 0xF9;
            self.eflags |= AF;
        } else {
            self.eflags &= !AF;
        }
        if al > 0x99 || old_cf {
            a = a.wrapping_add(0x60);
            cf = true;
        }
        self.set_flag(CF, cf);
        self.set_reg8(EAX, a);
        self.set_szp(a as u32, 1);
        // OF is undefined; the 486 computes it like an ADD
        let of = (al ^ a) & 0x80 != 0 && a & 0x80 != 0;
        self.set_flag(OF, of);
    }

    fn das(&mut self) {
        let al = self.r[EAX] as u8;
        let old_cf = self.cf();
        let mut a = al;
        let mut cf = false;
        if al & 0xF > 9 || self.eflags & AF != 0 {
            a = a.wrapping_sub(6);
            cf = old_cf || al < 6;
            self.eflags |= AF;
        } else {
            self.eflags &= !AF;
        }
        if al > 0x99 || old_cf {
            a = a.wrapping_sub(0x60);
            cf = true;
        }
        self.set_flag(CF, cf);
        self.set_reg8(EAX, a);
        self.set_szp(a as u32, 1);
        let of = (al ^ a) & 0x80 != 0 && al & 0x80 != 0;
        self.set_flag(OF, of);
    }

    fn aaa(&mut self) {
        let ax = self.r[EAX] as u16;
        if ax & 0xF > 9 || self.eflags & AF != 0 {
            let nax = ax.wrapping_add(0x106);
            self.set_reg16(EAX, nax & 0xFF0F);
            self.eflags |= AF | CF;
        } else {
            self.set_reg16(EAX, ax & 0xFF0F);
            self.eflags &= !(AF | CF);
        }
        let al = self.r[EAX] as u8;
        self.set_szp(al as u32, 1);
        self.eflags &= !OF;
    }

    fn aas(&mut self) {
        let ax = self.r[EAX] as u16;
        if ax & 0xF > 9 || self.eflags & AF != 0 {
            let nax = ax.wrapping_sub(6);
            let ah = ((nax >> 8) as u8).wrapping_sub(1);
            self.set_reg16(EAX, ((ah as u16) << 8) | (nax & 0xF));
            self.eflags |= AF | CF;
        } else {
            self.set_reg16(EAX, ax & 0xFF0F);
            self.eflags &= !(AF | CF);
        }
        let al = self.r[EAX] as u8;
        self.set_szp(al as u32, 1);
        self.eflags &= !OF;
    }

    /// String instructions with optional REP prefix.
    fn string_op(&mut self, bus: &mut Bus, op: u8, sz: u8) -> R<()> {
        let step = if self.eflags & DF != 0 {
            (sz as u32).wrapping_neg()
        } else {
            sz as u32
        };
        let amask = if self.a32 { 0xFFFF_FFFF } else { 0xFFFF };
        let src = self.seg_or(DS);
        let rep = self.rep != 0;
        if rep && self.counter() == 0 {
            return Ok(());
        }
        let mut budget = 4096;
        let fast = rep && step == sz as u32 && matches!(op, 0xA4 | 0xA5 | 0xAA | 0xAB);
        loop {
            if fast {
                let n = self.rep_fast(bus, op, sz, src, amask, budget);
                if n > 0 {
                    self.cycles += n as u64;
                    let c = self.counter().wrapping_sub(n) & amask;
                    self.set_counter(c);
                    if c == 0 {
                        return Ok(());
                    }
                    budget -= n;
                    if budget == 0 {
                        self.eip = self.eip_start;
                        return Ok(());
                    }
                    continue;
                }
            }
            let si = self.r[ESI] & amask;
            let di = self.r[EDI] & amask;
            match op {
                0x6C | 0x6D => {
                    // INS: probe the destination before reading the port
                    self.seg_check(ES, di, sz as u32, true)?;
                    bus.cycles = self.cycles;
                    let v = bus.io_read(self.r[EDX] as u16, sz);
                    self.wr(bus, ES, di, sz, v)?;
                    self.adv(EDI, step, amask);
                }
                0x6E | 0x6F => {
                    let v = self.rd(bus, src, si, sz)?;
                    bus.cycles = self.cycles;
                    bus.io_write(self.r[EDX] as u16, sz, v);
                    self.adv(ESI, step, amask);
                }
                0xA4 | 0xA5 => {
                    let v = self.rd(bus, src, si, sz)?;
                    self.wr(bus, ES, di, sz, v)?;
                    self.adv(ESI, step, amask);
                    self.adv(EDI, step, amask);
                }
                0xA6 | 0xA7 => {
                    let a = self.rd(bus, src, si, sz)?;
                    let b = self.rd(bus, ES, di, sz)?;
                    self.alu(7, a, b, sz);
                    self.adv(ESI, step, amask);
                    self.adv(EDI, step, amask);
                }
                0xAA | 0xAB => {
                    let v = self.get_reg(EAX, sz);
                    self.wr(bus, ES, di, sz, v)?;
                    self.adv(EDI, step, amask);
                }
                0xAC | 0xAD => {
                    let v = self.rd(bus, src, si, sz)?;
                    self.set_reg(EAX, sz, v);
                    self.adv(ESI, step, amask);
                }
                _ => {
                    // SCAS
                    let b = self.rd(bus, ES, di, sz)?;
                    let a = self.get_reg(EAX, sz);
                    self.alu(7, a, b, sz);
                    self.adv(EDI, step, amask);
                }
            }
            self.cycles += if matches!(op, 0x6C..=0x6F) { 30 } else { 1 };
            if !rep {
                return Ok(());
            }
            let c = self.counter().wrapping_sub(1);
            self.set_counter(c);
            let c = c & amask;
            if c == 0 {
                return Ok(());
            }
            if matches!(op, 0xA6 | 0xA7 | 0xAE | 0xAF) {
                let z = self.eflags & ZF != 0;
                if (self.rep == 0xF3 && !z) || (self.rep == 0xF2 && z) {
                    return Ok(());
                }
            }
            budget -= 1;
            if budget == 0 {
                // let interrupts in: restart the instruction later
                self.eip = self.eip_start;
                return Ok(());
            }
        }
    }

    /// Forward REP MOVS/STOS on plain RAM: run as many elements as fit
    /// in the current pages without any fault or wrap. Returns the number
    /// of elements done (0 = use the element-by-element path).
    fn rep_fast(&mut self, bus: &mut Bus, op: u8, sz: u8, src: usize, amask: u32, max: u32) -> u32 {
        let szu = sz as u32;
        let cnt = self.counter() & amask;
        let di = self.r[EDI] & amask;
        let dlin = self.seg[ES].base.wrapping_add(di);
        let mut n = cnt
            .min(max)
            .min((0x1000 - (dlin & 0xFFF)) / szu)
            .min((amask - di) / szu + 1);
        let movs = op & 0xFE == 0xA4;
        let si = self.r[ESI] & amask;
        if movs {
            let slin = self.seg[src].base.wrapping_add(si);
            n = n
                .min((0x1000 - (slin & 0xFFF)) / szu)
                .min((amask - si) / szu + 1);
        }
        if n == 0 || (szu > 1 && self.ac_on()) {
            return 0;
        }
        let len = n * szu;
        let Ok(dl) = self.seg_check(ES, di, len, true) else {
            return 0;
        };
        let Some(d) = self.tlb_ram(dl, len, true) else {
            return 0;
        };
        let len = len as usize;
        if movs {
            let Ok(sl) = self.seg_check(src, si, n * szu, false) else {
                return 0;
            };
            let Some(s) = self.tlb_ram(sl, n * szu, false) else {
                return 0;
            };
            if d <= s || d >= s + len {
                // same result as an element-by-element forward copy
                bus.ram.copy_within(s..s + len, d);
            } else {
                let z = sz as usize;
                for k in (0..len).step_by(z) {
                    for j in 0..z {
                        bus.ram[d + k + j] = bus.ram[s + k + j];
                    }
                }
            }
            self.r[ESI] = (self.r[ESI] & !amask) | (si.wrapping_add(n * szu) & amask);
        } else {
            let v = self.r[EAX].to_le_bytes();
            let z = sz as usize;
            if z == 1 {
                bus.ram[d..d + len].fill(v[0]);
            } else {
                for k in (0..len).step_by(z) {
                    bus.ram[d + k..d + k + z].copy_from_slice(&v[..z]);
                }
            }
        }
        self.r[EDI] = (self.r[EDI] & !amask) | (di.wrapping_add(n * szu) & amask);
        n
    }

    #[inline]
    fn adv(&mut self, r: usize, step: u32, amask: u32) {
        self.r[r] = (self.r[r] & !amask) | (self.r[r].wrapping_add(step) & amask);
    }

    // ------------------------------------------------------------ 0F xx
    fn exec_0f(&mut self, bus: &mut Bus) -> R<()> {
        let op = self.fetch8(bus)?;
        if self.lock {
            self.lock_check_0f(bus, op)?;
        }
        let osz = self.osz();
        let pm = self.pmode() && !self.v86();
        match op {
            0x00 => {
                if !pm {
                    return Err(ud());
                }
                let ea = self.modrm(bus)?;
                match ea.reg {
                    0 | 1 => {
                        let v = if ea.reg == 0 {
                            self.ldtr.sel
                        } else {
                            self.tr.sel
                        } as u32;
                        if ea.is_reg() {
                            self.set_reg(ea.rm as usize, osz, v);
                        } else {
                            self.wr16(bus, ea.seg, ea.off, v as u16)?;
                        }
                    }
                    2 | 3 => {
                        if self.cpl != 0 {
                            return Err(gp(0));
                        }
                        let sel = self.rm_read(bus, &ea, 2)? as u16;
                        if ea.reg == 2 {
                            self.lldt(bus, sel)?;
                        } else {
                            self.ltr(bus, sel)?;
                        }
                    }
                    4 | 5 => {
                        let sel = self.rm_read(bus, &ea, 2)? as u16;
                        let ok = self.verify(bus, sel, ea.reg == 5);
                        self.set_flag(ZF, ok);
                    }
                    _ => return Err(ud()),
                }
            }
            0x01 => {
                let ea = self.modrm(bus)?;
                match ea.reg {
                    0 | 1 => {
                        if ea.is_reg() {
                            return Err(ud());
                        }
                        let (base, limit) = if ea.reg == 0 {
                            (self.gdtr_base, self.gdtr_limit)
                        } else {
                            (self.idtr_base, self.idtr_limit)
                        };
                        let base = if self.o32 { base } else { base & 0x00FF_FFFF };
                        self.seg_check(ea.seg, ea.off, 6, true)?;
                        self.wr16(bus, ea.seg, ea.off, limit as u16)?;
                        self.wr32(bus, ea.seg, ea.off.wrapping_add(2), base)?;
                    }
                    2 | 3 => {
                        if ea.is_reg() {
                            return Err(ud());
                        }
                        if (self.pmode() && self.cpl != 0) || self.v86() {
                            return Err(gp(0));
                        }
                        let limit = self.rd16(bus, ea.seg, ea.off)? as u32;
                        let mut base = self.rd32(bus, ea.seg, ea.off.wrapping_add(2))?;
                        if !self.o32 {
                            base &= 0x00FF_FFFF;
                        }
                        if ea.reg == 2 {
                            self.gdtr_base = base;
                            self.gdtr_limit = limit;
                        } else {
                            self.idtr_base = base;
                            self.idtr_limit = limit;
                        }
                    }
                    4 => {
                        let v = self.cr0;
                        if ea.is_reg() {
                            self.set_reg(ea.rm as usize, osz, v);
                        } else {
                            self.wr16(bus, ea.seg, ea.off, v as u16)?;
                        }
                    }
                    6 => {
                        if (self.pmode() && self.cpl != 0) || self.v86() {
                            return Err(gp(0));
                        }
                        let v = self.rm_read(bus, &ea, 2)?;
                        // LMSW can set PE but never clear it
                        let new = (self.cr0 & !0xE) | (v & 0xF) | (self.cr0 & 1);
                        self.cr0 = new;
                        self.cr0_changed();
                    }
                    7 => {
                        if ea.is_reg() {
                            return Err(ud());
                        }
                        if (self.pmode() && self.cpl != 0) || self.v86() {
                            return Err(gp(0));
                        }
                        let lin = self.seg[ea.seg].base.wrapping_add(ea.off);
                        self.invlpg(lin);
                    }
                    _ => return Err(ud()),
                }
            }
            0x02 | 0x03 => {
                if !pm {
                    return Err(ud());
                }
                let ea = self.modrm(bus)?;
                let sel = self.rm_read(bus, &ea, 2)? as u16;
                match self.lar_lsl(bus, sel, op == 0x03) {
                    Some(v) => {
                        let v = if op == 0x02 && !self.o32 {
                            v & 0xFF00
                        } else {
                            v
                        };
                        self.set_reg(ea.reg as usize, osz, v);
                        self.eflags |= ZF;
                    }
                    None => self.eflags &= !ZF,
                }
            }
            0x06 => {
                if (self.pmode() && self.cpl != 0) || self.v86() {
                    return Err(gp(0));
                }
                self.cr0 &= !CR0_TS;
            }
            0x08 | 0x09 => {
                if (self.pmode() && self.cpl != 0) || self.v86() {
                    return Err(gp(0));
                }
                self.cycles += 4;
            }
            0x20..=0x23 | 0x24 | 0x26 => {
                let m = self.fetch8(bus)?;
                if (self.pmode() && self.cpl != 0) || self.v86() {
                    return Err(gp(0));
                }
                let rm = (m & 7) as usize;
                let reg = ((m >> 3) & 7) as usize;
                match op {
                    0x20 => {
                        let v = match reg {
                            0 => self.cr0,
                            2 => self.cr2,
                            3 => self.cr3,
                            _ => return Err(ud()),
                        };
                        self.r[rm] = v;
                    }
                    0x22 => {
                        let v = self.r[rm];
                        match reg {
                            0 => {
                                if v & CR0_PG != 0 && v & CR0_PE == 0 {
                                    return Err(gp(0));
                                }
                                if v & CR0_NW != 0 && v & CR0_CD == 0 {
                                    return Err(gp(0));
                                }
                                self.cr0 = (v & 0xE005_003F) | CR0_ET;
                                self.cr0_changed();
                            }
                            2 => self.cr2 = v,
                            3 => {
                                self.cr3 = v & 0xFFFF_F018;
                                self.flush_tlb();
                            }
                            _ => return Err(ud()),
                        }
                    }
                    0x21 => {
                        let v = match reg {
                            4 => self.dr[6],
                            5 => self.dr[7],
                            _ => self.dr[reg],
                        };
                        self.r[rm] = v;
                    }
                    0x23 => {
                        let v = self.r[rm];
                        match reg {
                            4 | 6 => self.dr[6] = (v & 0xE00F) | 0xFFFF_0FF0,
                            5 | 7 => self.dr[7] = (v & 0xFFFF_23FF) | 0x400,
                            _ => self.dr[reg] = v,
                        }
                    }
                    0x24 => {
                        if reg < 3 {
                            return Err(ud());
                        }
                        self.r[rm] = self.tr_regs[reg];
                    }
                    _ => {
                        if reg < 3 {
                            return Err(ud());
                        }
                        self.tr_regs[reg] = self.r[rm];
                    }
                }
            }
            0x80..=0x8F => {
                let d = self.fetch_sz(bus, osz)?;
                let d = if osz == 2 {
                    d as u16 as i16 as i32 as u32
                } else {
                    d
                };
                if self.cond(op & 0xF) {
                    self.jump_near(self.eip.wrapping_add(d))?;
                    self.cycles += 2;
                }
            }
            0x90..=0x9F => {
                let ea = self.modrm(bus)?;
                let v = self.cond(op & 0xF) as u32;
                self.rm_write(bus, &ea, 1, v)?;
            }
            0xA0 | 0xA8 => {
                let v = self.seg[if op == 0xA0 { FS } else { GS }].sel;
                self.push_sreg(bus, v)?;
            }
            0xA1 | 0xA9 => {
                let s = if op == 0xA1 { FS } else { GS };
                let sp = self.sp();
                let v = self.rd16(bus, SS, sp)?;
                self.load_seg(bus, s, v)?;
                self.set_sp(sp.wrapping_add(osz as u32));
            }
            0xA2 => self.cpuid(),
            0xA3 | 0xAB | 0xB3 | 0xBB => {
                let ea = self.modrm(bus)?;
                let bit = self.get_reg(ea.reg as usize, osz);
                self.bit_op(bus, &ea, op, bit, true, osz)?;
            }
            0xBA => {
                let ea = self.modrm(bus)?;
                let bit = self.fetch8(bus)? as u32;
                if ea.reg < 4 {
                    return Err(ud());
                }
                let op2 = [0xA3, 0xAB, 0xB3, 0xBB][(ea.reg - 4) as usize];
                self.bit_op(bus, &ea, op2, bit, false, osz)?;
            }
            0xA4 | 0xA5 | 0xAC | 0xAD => {
                let ea = self.modrm(bus)?;
                let d = self.rm_read_rmw(bus, &ea, osz)?;
                let cnt = if op & 1 == 0 {
                    self.fetch8(bus)? as u32
                } else {
                    self.r[ECX] & 0xFF
                };
                let s = self.get_reg(ea.reg as usize, osz);
                if cnt & 0x1F != 0 {
                    let r = self.shxd(op < 0xA8, d, s, cnt, osz);
                    self.rm_write(bus, &ea, osz, r)?;
                }
                self.cycles += 2;
            }
            0xAF => {
                let ea = self.modrm(bus)?;
                let b = self.rm_read(bus, &ea, osz)?;
                let a = self.get_reg(ea.reg as usize, osz);
                let r = self.imul2(a, b, osz);
                self.set_reg(ea.reg as usize, osz, r);
                self.cycles += 12;
            }
            0xB0 | 0xB1 => {
                let sz = if op == 0xB0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let d = self.rm_read_rmw(bus, &ea, sz)?;
                let a = self.get_reg(EAX, sz);
                self.alu(7, a, d, sz);
                if a == d {
                    let s = self.get_reg(ea.reg as usize, sz);
                    self.rm_write(bus, &ea, sz, s)?;
                } else {
                    // the 486 always writes the destination back
                    self.rm_write(bus, &ea, sz, d)?;
                    self.set_reg(EAX, sz, d);
                }
                self.cycles += 5;
            }
            0xB2 | 0xB4 | 0xB5 => {
                let ea = self.modrm(bus)?;
                if ea.is_reg() {
                    return Err(ud());
                }
                let off = self.rd(bus, ea.seg, ea.off, osz)?;
                let sel = self.rd16(bus, ea.seg, ea.off.wrapping_add(osz as u32))?;
                let s = match op {
                    0xB2 => SS,
                    0xB4 => FS,
                    _ => GS,
                };
                self.load_seg(bus, s, sel)?;
                self.set_reg(ea.reg as usize, osz, off);
            }
            0xB6 | 0xB7 | 0xBE | 0xBF => {
                let ssz = if op & 1 == 0 { 1 } else { 2 };
                let ea = self.modrm(bus)?;
                let v = self.rm_read(bus, &ea, ssz)?;
                let v = if op >= 0xBE { sext(v, ssz) } else { v };
                self.set_reg(ea.reg as usize, osz, v);
            }
            0xBC | 0xBD => {
                let ea = self.modrm(bus)?;
                let v = self.rm_read(bus, &ea, osz)? & mask(osz);
                if v == 0 {
                    self.eflags |= ZF;
                } else {
                    self.eflags &= !ZF;
                    let r = if op == 0xBC {
                        v.trailing_zeros()
                    } else {
                        31 - v.leading_zeros()
                    };
                    self.set_reg(ea.reg as usize, osz, r);
                    self.cycles += 6;
                }
            }
            0xC0 | 0xC1 => {
                let sz = if op == 0xC0 { 1 } else { osz };
                let ea = self.modrm(bus)?;
                let d = self.rm_read_rmw(bus, &ea, sz)?;
                let s = self.get_reg(ea.reg as usize, sz);
                let r = self.alu(0, d, s, sz);
                self.set_reg(ea.reg as usize, sz, d);
                self.rm_write(bus, &ea, sz, r)?;
                self.cycles += 2;
            }
            0xC8..=0xCF => {
                let i = (op & 7) as usize;
                if self.o32 {
                    self.r[i] = self.r[i].swap_bytes();
                } else {
                    self.set_reg16(i, 0);
                }
            }
            _ => return Err(ud()),
        }
        Ok(())
    }

    fn bit_op(
        &mut self,
        bus: &mut Bus,
        ea: &Ea,
        op: u8,
        bit: u32,
        reg_src: bool,
        osz: u8,
    ) -> R<()> {
        let nb = osz as u32 * 8;
        let (val, addr_adj) = if ea.is_reg() {
            (self.get_reg(ea.rm as usize, osz), 0u32)
        } else {
            let adj = if reg_src {
                // signed bit offset selects the operand
                let sb = sext(bit, osz) as i32;
                ((sb >> if osz == 2 { 4 } else { 5 }) * osz as i32) as u32
            } else {
                0
            };
            let off = ea.off.wrapping_add(adj);
            let off = if self.a32 { off } else { off & 0xFFFF };
            let v = if op == 0xA3 {
                self.rd(bus, ea.seg, off, osz)?
            } else {
                let e2 = Ea { off, ..*ea };
                self.rm_read_rmw(bus, &e2, osz)?
            };
            (v, adj)
        };
        let b = bit & (nb - 1);
        let cf = (val >> b) & 1 != 0;
        self.set_flag(CF, cf);
        let nv = match op {
            0xAB => val | (1 << b),
            0xB3 => val & !(1 << b),
            0xBB => val ^ (1 << b),
            _ => return Ok(()),
        };
        if ea.is_reg() {
            self.set_reg(ea.rm as usize, osz, nv);
        } else {
            let off = ea.off.wrapping_add(addr_adj);
            let off = if self.a32 { off } else { off & 0xFFFF };
            self.wr(bus, ea.seg, off, osz, nv)?;
        }
        Ok(())
    }

    fn cpuid(&mut self) {
        match self.r[EAX] {
            0 => {
                self.r[EAX] = 1;
                // "AuthenticAMD"
                self.r[EBX] = u32::from_le_bytes(*b"Auth");
                self.r[EDX] = u32::from_le_bytes(*b"enti");
                self.r[ECX] = u32::from_le_bytes(*b"cAMD");
            }
            _ => {
                // family 4, model 0Fh (Am5x86 write-back), stepping 4
                self.r[EAX] = 0x0000_04F4;
                self.r[EBX] = 0;
                self.r[ECX] = 0;
                self.r[EDX] = 0x0000_0001; // FPU on chip
            }
        }
    }

    #[allow(dead_code)]
    fn unused(&self) -> u32 {
        sign(1)
    }
}

static IS_PREFIX: [bool; 256] = {
    let mut t = [false; 256];
    let p = [
        0x26, 0x2E, 0x36, 0x3E, 0x64, 0x65, 0x66, 0x67, 0xF0, 0xF2, 0xF3,
    ];
    let mut i = 0;
    while i < p.len() {
        t[p[i]] = true;
        i += 1;
    }
    t
};
