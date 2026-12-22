//! Protected mode: segment loading, far transfers, interrupts, IRET,
//! task switching and I/O permission checks.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskSrc {
    Jmp,
    Call,
    Int,
    Iret,
}

/// A stack being built for an interrupt / call frame before it is committed.
struct NewStack {
    seg: Seg,
    sp: u32,
    user: bool,
}

impl Cpu {
    // ------------------------------------------------------------ descriptors
    pub(crate) fn read_desc(&mut self, bus: &mut Bus, sel: u16) -> R<(u32, u32)> {
        let (base, limit) = if sel & 4 != 0 {
            if self.ldtr.null || self.ldtr.sel & !3 == 0 {
                return Err(gp((sel & 0xFFFC) as u32));
            }
            (self.ldtr.base, self.ldtr.limit)
        } else {
            (self.gdtr_base, self.gdtr_limit)
        };
        let idx = (sel & !7) as u32;
        if idx + 7 > limit {
            return Err(gp((sel & 0xFFFC) as u32));
        }
        let lo = self.lin_read32(bus, base.wrapping_add(idx), false)?;
        let hi = self.lin_read32(bus, base.wrapping_add(idx + 4), false)?;
        Ok((lo, hi))
    }

    fn desc_addr(&self, sel: u16) -> u32 {
        let base = if sel & 4 != 0 {
            self.ldtr.base
        } else {
            self.gdtr_base
        };
        base.wrapping_add((sel & !7) as u32)
    }

    fn set_accessed(&mut self, bus: &mut Bus, sel: u16, hi: u32) -> R<()> {
        if hi & 0x100 == 0 {
            let a = self.desc_addr(sel).wrapping_add(4);
            self.lin_write32(bus, a, hi | 0x100, false)?;
        }
        Ok(())
    }

    fn set_busy(&mut self, bus: &mut Bus, sel: u16, busy: bool) -> R<()> {
        let a = self.desc_addr(sel).wrapping_add(4);
        let hi = self.lin_read32(bus, a, false)?;
        let n = if busy { hi | 0x200 } else { hi & !0x200 };
        self.lin_write32(bus, a, n, false)
    }

    // ------------------------------------------------------------ segment loads
    pub fn load_seg(&mut self, bus: &mut Bus, s: usize, sel: u16) -> R<()> {
        if !self.pmode() || self.v86() {
            self.set_sreg_real(s, sel);
            if s == CS {
                self.cpl = if self.v86() { 3 } else { 0 };
            }
            return Ok(());
        }
        let err = (sel & 0xFFFC) as u32;
        if s == SS {
            if sel & !3 == 0 {
                return Err(gp(0));
            }
            if (sel & 3) as u8 != self.cpl {
                return Err(gp(err));
            }
            let (lo, hi) = self.read_desc(bus, sel)?;
            let sg = desc_to_seg(sel, lo, hi);
            if sg.ar & 0x1A != 0x12 || sg.dpl() != self.cpl {
                return Err(gp(err));
            }
            if !sg.present() {
                return Err(ss_fault(err));
            }
            self.set_accessed(bus, sel, hi)?;
            self.seg[SS] = sg;
            return Ok(());
        }
        if sel & !3 == 0 {
            self.seg[s] = Seg {
                sel,
                null: true,
                rd: false,
                wr: false,
                ..Seg::default()
            };
            return Ok(());
        }
        let (lo, hi) = self.read_desc(bus, sel)?;
        let sg = desc_to_seg(sel, lo, hi);
        if sg.ar & 0x10 == 0 || (sg.ar & 0x0A == 0x08) {
            return Err(gp(err));
        }
        let conforming_code = sg.ar & 0x0C == 0x0C;
        if !conforming_code {
            let rpl = (sel & 3) as u8;
            if sg.dpl() < self.cpl.max(rpl) {
                return Err(gp(err));
            }
        }
        if !sg.present() {
            return Err(np(err));
        }
        self.set_accessed(bus, sel, hi)?;
        self.seg[s] = sg;
        Ok(())
    }

    /// Load CS from a checked descriptor with the given privilege.
    fn set_cs(&mut self, sel: u16, lo: u32, hi: u32, cpl: u8) {
        let mut sg = desc_to_seg((sel & !3) | cpl as u16, lo, hi);
        sg.wr = false;
        self.seg[CS] = sg;
        self.cpl = cpl;
        self.fetch_page = u32::MAX;
    }

    /// Validate a code segment for a direct JMP/CALL.
    fn check_code_direct(&mut self, sel: u16, hi: u32) -> R<()> {
        let err = (sel & 0xFFFC) as u32;
        let ar = (hi >> 8) & 0xFF;
        if ar & 0x18 != 0x18 {
            return Err(gp(err));
        }
        let dpl = ((ar >> 5) & 3) as u8;
        let rpl = (sel & 3) as u8;
        if ar & 4 != 0 {
            if dpl > self.cpl {
                return Err(gp(err));
            }
        } else if rpl > self.cpl || dpl != self.cpl {
            return Err(gp(err));
        }
        if ar & 0x80 == 0 {
            return Err(np(err));
        }
        Ok(())
    }

    fn seg_limit_of(lo: u32, hi: u32) -> u32 {
        desc_to_seg(0, lo, hi).limit
    }

    // ------------------------------------------------------------ JMP / CALL / RET far
    pub(crate) fn jmp_far(&mut self, bus: &mut Bus, sel: u16, off: u32) -> R<()> {
        let off = if self.o32 { off } else { off & 0xFFFF };
        if !self.pmode() || self.v86() {
            if off > self.seg[CS].limit && !self.v86() || (self.v86() && off > 0xFFFF) {
                return Err(gp(0));
            }
            self.load_seg(bus, CS, sel)?;
            self.eip = off;
            return Ok(());
        }
        if sel & !3 == 0 {
            return Err(gp(0));
        }
        let err = (sel & 0xFFFC) as u32;
        let (lo, hi) = self.read_desc(bus, sel)?;
        let ar = (hi >> 8) & 0xFF;
        if ar & 0x10 != 0 {
            self.check_code_direct(sel, hi)?;
            if off > Self::seg_limit_of(lo, hi) {
                return Err(gp(0));
            }
            self.set_accessed(bus, sel, hi)?;
            let cpl = self.cpl;
            self.set_cs(sel, lo, hi | 0x100, cpl);
            self.eip = off;
            return Ok(());
        }
        let dpl = ((ar >> 5) & 3) as u8;
        let rpl = (sel & 3) as u8;
        match ar & 0x1F {
            0x04 | 0x0C => {
                if dpl < self.cpl || dpl < rpl {
                    return Err(gp(err));
                }
                if ar & 0x80 == 0 {
                    return Err(np(err));
                }
                let tsel = (lo >> 16) as u16;
                let mut toff = lo & 0xFFFF;
                if ar & 0x1F == 0x0C {
                    toff |= hi & 0xFFFF_0000;
                }
                if tsel & !3 == 0 {
                    return Err(gp(0));
                }
                let (tlo, thi) = self.read_desc(bus, tsel)?;
                let terr = (tsel & 0xFFFC) as u32;
                let tar = (thi >> 8) & 0xFF;
                if tar & 0x18 != 0x18 {
                    return Err(gp(terr));
                }
                let tdpl = ((tar >> 5) & 3) as u8;
                if (tar & 4 != 0 && tdpl > self.cpl) || (tar & 4 == 0 && tdpl != self.cpl) {
                    return Err(gp(terr));
                }
                if tar & 0x80 == 0 {
                    return Err(np(terr));
                }
                if toff > Self::seg_limit_of(tlo, thi) {
                    return Err(gp(0));
                }
                self.set_accessed(bus, tsel, thi)?;
                let cpl = self.cpl;
                self.set_cs(tsel, tlo, thi | 0x100, cpl);
                self.eip = toff;
                Ok(())
            }
            0x05 => {
                if dpl < self.cpl || dpl < rpl {
                    return Err(gp(err));
                }
                if ar & 0x80 == 0 {
                    return Err(np(err));
                }
                let tss = (lo >> 16) as u16;
                self.task_gate_target(bus, tss, TaskSrc::Jmp, None)
            }
            0x01 | 0x09 => {
                if dpl < self.cpl || dpl < rpl {
                    return Err(gp(err));
                }
                if ar & 0x80 == 0 {
                    return Err(np(err));
                }
                self.task_switch(bus, sel, lo, hi, TaskSrc::Jmp, None)
            }
            _ => Err(gp(err)),
        }
    }

    pub(crate) fn call_far(&mut self, bus: &mut Bus, sel: u16, off: u32) -> R<()> {
        let o32 = self.o32;
        let off = if o32 { off } else { off & 0xFFFF };
        if !self.pmode() || self.v86() {
            if off > 0xFFFF && !o32 || (self.v86() && off > 0xFFFF) {
                return Err(gp(0));
            }
            if !self.v86() && off > self.seg[CS].limit {
                return Err(gp(0));
            }
            let cs = self.seg[CS].sel as u32;
            let ip = self.eip;
            // check room for both pushes
            let n = if o32 { 8 } else { 4 };
            let sp = self.sp().wrapping_sub(n);
            let sp = if self.stack32() { sp } else { sp & 0xFFFF };
            self.seg_check(SS, sp, n, true)?;
            self.push(bus, cs)?;
            self.push(bus, ip)?;
            self.load_seg(bus, CS, sel)?;
            self.eip = off;
            return Ok(());
        }
        if sel & !3 == 0 {
            return Err(gp(0));
        }
        let err = (sel & 0xFFFC) as u32;
        let (lo, hi) = self.read_desc(bus, sel)?;
        let ar = (hi >> 8) & 0xFF;
        if ar & 0x10 != 0 {
            self.check_code_direct(sel, hi)?;
            let n = if o32 { 8 } else { 4 };
            let sp = self.sp().wrapping_sub(n);
            let sp = if self.stack32() { sp } else { sp & 0xFFFF };
            self.seg_check(SS, sp, n, true)?;
            if off > Self::seg_limit_of(lo, hi) {
                return Err(gp(0));
            }
            let cs = self.seg[CS].sel as u32;
            let ip = self.eip;
            self.push(bus, cs)?;
            self.push(bus, ip)?;
            self.set_accessed(bus, sel, hi)?;
            let cpl = self.cpl;
            self.set_cs(sel, lo, hi | 0x100, cpl);
            self.eip = off;
            return Ok(());
        }
        let dpl = ((ar >> 5) & 3) as u8;
        let rpl = (sel & 3) as u8;
        match ar & 0x1F {
            0x04 | 0x0C => {
                if dpl < self.cpl || dpl < rpl {
                    return Err(gp(err));
                }
                if ar & 0x80 == 0 {
                    return Err(np(err));
                }
                let gate32 = ar & 0x1F == 0x0C;
                let tsel = (lo >> 16) as u16;
                let mut toff = lo & 0xFFFF;
                if gate32 {
                    toff |= hi & 0xFFFF_0000;
                }
                let params = hi & 0x1F;
                if tsel & !3 == 0 {
                    return Err(gp(0));
                }
                let (tlo, thi) = self.read_desc(bus, tsel)?;
                let terr = (tsel & 0xFFFC) as u32;
                let tar = (thi >> 8) & 0xFF;
                let tdpl = ((tar >> 5) & 3) as u8;
                if tar & 0x18 != 0x18 || tdpl > self.cpl {
                    return Err(gp(terr));
                }
                if tar & 0x80 == 0 {
                    return Err(np(terr));
                }
                let tlimit = Self::seg_limit_of(tlo, thi);
                let gsz: u32 = if gate32 { 4 } else { 2 };
                if tar & 4 == 0 && tdpl < self.cpl {
                    // more privileged: switch stacks
                    let (nss, nesp) = self.tss_stack(bus, tdpl)?;
                    let (nseg, shi) = self.check_new_ss(bus, nss, tdpl)?;
                    let mut st = NewStack {
                        seg: nseg,
                        sp: nesp,
                        user: tdpl == 3,
                    };
                    let old_ss = self.seg[SS].sel as u32;
                    let old_sp = self.r[ESP];
                    let old_sp_eff = if self.stack32() {
                        old_sp
                    } else {
                        old_sp & 0xFFFF
                    };
                    // gather parameters from the old stack
                    let mut ps = Vec::with_capacity(params as usize);
                    for i in 0..params {
                        let a = old_sp_eff.wrapping_add(i * gsz);
                        let a = if self.stack32() { a } else { a & 0xFFFF };
                        let v = if gate32 {
                            self.rd32(bus, SS, a)?
                        } else {
                            self.rd16(bus, SS, a)? as u32
                        };
                        ps.push(v);
                    }
                    self.st_push(bus, &mut st, old_ss, gsz)?;
                    self.st_push(bus, &mut st, old_sp, gsz)?;
                    for v in ps.iter().rev() {
                        self.st_push(bus, &mut st, *v, gsz)?;
                    }
                    let cs = self.seg[CS].sel as u32;
                    let ip = self.eip;
                    self.st_push(bus, &mut st, cs, gsz)?;
                    self.st_push(bus, &mut st, ip, gsz)?;
                    if toff > tlimit {
                        return Err(gp(0));
                    }
                    self.set_accessed(bus, nss, shi)?;
                    self.set_accessed(bus, tsel, thi)?;
                    self.seg[SS] = nseg;
                    self.set_cs(tsel, tlo, thi | 0x100, tdpl);
                    self.commit_sp(st.sp);
                    self.eip = toff;
                } else {
                    let n = 2 * gsz;
                    let sp = self.sp().wrapping_sub(n);
                    let sp = if self.stack32() { sp } else { sp & 0xFFFF };
                    self.seg_check(SS, sp, n, true)?;
                    if toff > tlimit {
                        return Err(gp(0));
                    }
                    let cs = self.seg[CS].sel as u32;
                    let ip = self.eip;
                    if gate32 {
                        self.push32(bus, cs)?;
                        self.push32(bus, ip)?;
                    } else {
                        self.push16(bus, cs as u16)?;
                        self.push16(bus, ip as u16)?;
                    }
                    self.set_accessed(bus, tsel, thi)?;
                    let cpl = self.cpl;
                    self.set_cs(tsel, tlo, thi | 0x100, cpl);
                    self.eip = toff;
                }
                Ok(())
            }
            0x05 => {
                if dpl < self.cpl || dpl < rpl {
                    return Err(gp(err));
                }
                if ar & 0x80 == 0 {
                    return Err(np(err));
                }
                let tss = (lo >> 16) as u16;
                self.task_gate_target(bus, tss, TaskSrc::Call, None)
            }
            0x01 | 0x09 => {
                if dpl < self.cpl || dpl < rpl {
                    return Err(gp(err));
                }
                if ar & 0x80 == 0 {
                    return Err(np(err));
                }
                self.task_switch(bus, sel, lo, hi, TaskSrc::Call, None)
            }
            _ => Err(gp(err)),
        }
    }

    fn commit_sp(&mut self, sp: u32) {
        if self.seg[SS].big() {
            self.r[ESP] = sp;
        } else {
            self.r[ESP] = (self.r[ESP] & 0xFFFF_0000) | (sp & 0xFFFF);
        }
    }

    fn st_push(&mut self, bus: &mut Bus, st: &mut NewStack, v: u32, sz: u32) -> R<()> {
        let sp = st.sp.wrapping_sub(sz);
        let sp = if st.seg.big() { sp } else { sp & 0xFFFF };
        // limit check (expand-down aware)
        let last = sp.wrapping_add(sz - 1);
        let bad = if st.seg.expand_down() {
            let upper = if st.seg.big() { 0xFFFF_FFFF } else { 0xFFFF };
            sp <= st.seg.limit || last > upper
        } else {
            last > st.seg.limit || last < sp
        };
        if bad {
            return Err(ss_fault(0));
        }
        let lin = st.seg.base.wrapping_add(sp);
        if sz == 4 {
            self.lin_write32(bus, lin, v, st.user)?;
        } else {
            self.lin_write16(bus, lin, v as u16, st.user)?;
        }
        st.sp = sp;
        Ok(())
    }

    /// Fetch SS:ESP for privilege level `dpl` from the current TSS.
    fn tss_stack(&mut self, bus: &mut Bus, dpl: u8) -> R<(u16, u32)> {
        let t32 = self.tr.ar & 0x08 != 0;
        let base = self.tr.base;
        if t32 {
            let o = 4 + 8 * dpl as u32;
            if o + 5 > self.tr.limit {
                return Err(ts_fault((self.tr.sel & 0xFFFC) as u32));
            }
            let esp = self.lin_read32(bus, base + o, false)?;
            let ss = self.lin_read16(bus, base + o + 4, false)?;
            Ok((ss, esp))
        } else {
            let o = 2 + 4 * dpl as u32;
            if o + 3 > self.tr.limit {
                return Err(ts_fault((self.tr.sel & 0xFFFC) as u32));
            }
            let sp = self.lin_read16(bus, base + o, false)? as u32;
            let ss = self.lin_read16(bus, base + o + 2, false)?;
            Ok((ss, sp))
        }
    }

    /// Validate a new stack segment for a privilege change (errors are #TS).
    fn check_new_ss(&mut self, bus: &mut Bus, sel: u16, dpl: u8) -> R<(Seg, u32)> {
        let err = (sel & 0xFFFC) as u32;
        if sel & !3 == 0 {
            return Err(ts_fault(err));
        }
        let (lo, hi) = self.read_desc(bus, sel).map_err(|_| ts_fault(err))?;
        let sg = desc_to_seg(sel, lo, hi | 0x100);
        if (sel & 3) as u8 != dpl || sg.dpl() != dpl || sg.ar & 0x1A != 0x12 {
            if self.log_faults {
                eprintln!("bad new SS {sel:04X} for dpl {dpl}: {lo:08X} {hi:08X}");
            }
            return Err(ts_fault(err));
        }
        if !sg.present() {
            return Err(ss_fault(err));
        }
        Ok((sg, hi))
    }

    pub(crate) fn ret_far(&mut self, bus: &mut Bus, imm: u32) -> R<()> {
        let o32 = self.o32;
        let sz: u32 = if o32 { 4 } else { 2 };
        let s32 = self.stack32();
        let wrap = |v: u32| if s32 { v } else { v & 0xFFFF };
        let sp = self.sp();
        if !self.pmode() || self.v86() {
            let ip = self.rd(bus, SS, sp, sz as u8)?;
            let cs = self.rd16(bus, SS, wrap(sp.wrapping_add(sz)))?;
            if ip > self.seg[CS].limit.max(0xFFFF) || (self.v86() && ip > 0xFFFF) {
                return Err(gp(0));
            }
            self.load_seg(bus, CS, cs)?;
            self.eip = ip;
            self.set_sp(wrap(sp.wrapping_add(2 * sz).wrapping_add(imm)));
            return Ok(());
        }
        let ip = self.rd(bus, SS, sp, sz as u8)?;
        let cs = self.rd16(bus, SS, wrap(sp.wrapping_add(sz)))?;
        let rpl = (cs & 3) as u8;
        if cs & !3 == 0 {
            return Err(gp(0));
        }
        let err = (cs & 0xFFFC) as u32;
        if rpl < self.cpl {
            return Err(gp(err));
        }
        let (lo, hi) = self.read_desc(bus, cs)?;
        let ar = (hi >> 8) & 0xFF;
        let dpl = ((ar >> 5) & 3) as u8;
        if ar & 0x18 != 0x18 {
            return Err(gp(err));
        }
        if ar & 4 != 0 {
            if dpl > rpl {
                return Err(gp(err));
            }
        } else if dpl != rpl {
            return Err(gp(err));
        }
        if ar & 0x80 == 0 {
            return Err(np(err));
        }
        if rpl == self.cpl {
            if ip > Self::seg_limit_of(lo, hi) {
                return Err(gp(0));
            }
            self.set_accessed(bus, cs, hi)?;
            self.set_cs(cs, lo, hi | 0x100, rpl);
            self.eip = ip;
            self.set_sp(wrap(sp.wrapping_add(2 * sz).wrapping_add(imm)));
            return Ok(());
        }
        // return to an outer privilege level
        let p = wrap(sp.wrapping_add(2 * sz).wrapping_add(imm));
        let nesp = self.rd(bus, SS, p, sz as u8)?;
        let nss = self.rd16(bus, SS, wrap(p.wrapping_add(sz)))?;
        let serr = (nss & 0xFFFC) as u32;
        if nss & !3 == 0 {
            return Err(gp(0));
        }
        let (slo, shi) = self.read_desc(bus, nss)?;
        let ssg = desc_to_seg(nss, slo, shi | 0x100);
        if (nss & 3) as u8 != rpl || ssg.dpl() != rpl || ssg.ar & 0x1A != 0x12 {
            return Err(gp(serr));
        }
        if !ssg.present() {
            return Err(ss_fault(serr));
        }
        if ip > Self::seg_limit_of(lo, hi) {
            return Err(gp(0));
        }
        self.set_accessed(bus, cs, hi)?;
        self.set_accessed(bus, nss, shi)?;
        self.set_cs(cs, lo, hi | 0x100, rpl);
        self.seg[SS] = ssg;
        self.eip = ip;
        let nesp = nesp.wrapping_add(imm);
        if ssg.big() {
            self.r[ESP] = nesp;
        } else {
            self.r[ESP] = (self.r[ESP] & 0xFFFF_0000) | (nesp & 0xFFFF);
        }
        self.null_outer_segs();
        Ok(())
    }

    fn null_outer_segs(&mut self) {
        for s in [ES, DS, FS, GS] {
            let sg = self.seg[s];
            if sg.null {
                continue;
            }
            let conforming_code = sg.ar & 0x0C == 0x0C && sg.ar & 0x10 != 0;
            if !conforming_code && sg.dpl() < self.cpl {
                self.seg[s] = Seg {
                    sel: 0,
                    null: true,
                    rd: false,
                    wr: false,
                    ..Seg::default()
                };
            }
        }
    }

    // ------------------------------------------------------------ IRET
    pub(crate) fn iret(&mut self, bus: &mut Bus) -> R<()> {
        let o32 = self.o32;
        let sz: u32 = if o32 { 4 } else { 2 };
        let s32 = self.stack32();
        let wrap = |v: u32| if s32 { v } else { v & 0xFFFF };
        let sp = self.sp();
        if !self.pmode() {
            let ip = self.rd(bus, SS, sp, sz as u8)?;
            let cs = self.rd16(bus, SS, wrap(sp.wrapping_add(sz)))?;
            let fl = self.rd(bus, SS, wrap(sp.wrapping_add(2 * sz)), sz as u8)?;
            if ip > self.seg[CS].limit {
                return Err(gp(0));
            }
            self.load_seg(bus, CS, cs)?;
            self.eip = ip;
            self.set_sp(wrap(sp.wrapping_add(3 * sz)));
            let m = if o32 { 0x0025_7FD5 } else { 0x7FD5 };
            self.set_flags_masked(fl, m);
            return Ok(());
        }
        if self.v86() {
            if self.iopl() < 3 {
                return Err(gp(0));
            }
            let ip = self.rd(bus, SS, sp, sz as u8)?;
            let cs = self.rd16(bus, SS, wrap(sp.wrapping_add(sz)))?;
            let fl = self.rd(bus, SS, wrap(sp.wrapping_add(2 * sz)), sz as u8)?;
            if ip > 0xFFFF {
                return Err(gp(0));
            }
            self.load_seg(bus, CS, cs)?;
            self.eip = ip;
            self.set_sp(wrap(sp.wrapping_add(3 * sz)));
            let m = if o32 {
                0x0024_4FD5 | 0x200
            } else {
                0x4FD5 | 0x200
            };
            self.set_flags_masked(fl, m & !IOPL);
            return Ok(());
        }
        if self.eflags & NT != 0 {
            // return from a nested task
            let back = self.lin_read16(bus, self.tr.base, false)?;
            if back & 4 != 0 {
                return Err(ts_fault((back & 0xFFFC) as u32));
            }
            let (lo, hi) = self
                .read_desc(bus, back)
                .map_err(|_| ts_fault((back & 0xFFFC) as u32))?;
            let t = (hi >> 8) & 0x1F;
            if t != 0x03 && t != 0x0B {
                return Err(ts_fault((back & 0xFFFC) as u32));
            }
            if hi & 0x8000 == 0 {
                return Err(np((back & 0xFFFC) as u32));
            }
            return self.task_switch(bus, back, lo, hi, TaskSrc::Iret, None);
        }
        let ip = self.rd(bus, SS, sp, sz as u8)?;
        let cs = self.rd16(bus, SS, wrap(sp.wrapping_add(sz)))?;
        let fl = self.rd(bus, SS, wrap(sp.wrapping_add(2 * sz)), sz as u8)?;
        if o32 && fl & VM != 0 && self.cpl == 0 {
            // return to virtual-8086 mode
            let mut v = [0u32; 6];
            for (i, slot) in v.iter_mut().enumerate() {
                *slot = self.rd32(bus, SS, wrap(sp.wrapping_add(12 + 4 * i as u32)))?;
            }
            self.eflags = (fl & 0x0025_7FD5) | 2 | VM;
            let new_esp = v[0];
            let segs = [(SS, v[1]), (ES, v[2]), (DS, v[3]), (FS, v[4]), (GS, v[5])];
            self.cpl = 3;
            self.set_sreg_real(CS, cs);
            for (s, val) in segs {
                self.set_sreg_real(s, val as u16);
            }
            self.r[ESP] = new_esp;
            self.eip = ip & 0xFFFF;
            self.fetch_page = u32::MAX;
            return Ok(());
        }
        let rpl = (cs & 3) as u8;
        if cs & !3 == 0 {
            return Err(gp(0));
        }
        let err = (cs & 0xFFFC) as u32;
        if rpl < self.cpl {
            return Err(gp(err));
        }
        let (lo, hi) = self.read_desc(bus, cs)?;
        let ar = (hi >> 8) & 0xFF;
        let dpl = ((ar >> 5) & 3) as u8;
        if ar & 0x18 != 0x18 {
            return Err(gp(err));
        }
        if ar & 4 != 0 {
            if dpl > rpl {
                return Err(gp(err));
            }
        } else if dpl != rpl {
            return Err(gp(err));
        }
        if ar & 0x80 == 0 {
            return Err(np(err));
        }
        let old_cpl = self.cpl;
        let iopl = self.iopl();
        let mut m: u32 = CF | PF | AF | ZF | SF | TF | DF | OF | NT;
        if o32 {
            m |= AC | ID | RF;
        }
        if old_cpl == 0 {
            m |= IOPL;
        }
        if old_cpl <= iopl {
            m |= IF;
        }
        if rpl == self.cpl {
            if ip > Self::seg_limit_of(lo, hi) {
                return Err(gp(0));
            }
            self.set_accessed(bus, cs, hi)?;
            self.set_cs(cs, lo, hi | 0x100, rpl);
            self.eip = ip;
            self.set_sp(wrap(sp.wrapping_add(3 * sz)));
            self.set_flags_masked(fl, m);
            return Ok(());
        }
        let nesp = self.rd(bus, SS, wrap(sp.wrapping_add(3 * sz)), sz as u8)?;
        let nss = self.rd16(bus, SS, wrap(sp.wrapping_add(4 * sz)))?;
        let serr = (nss & 0xFFFC) as u32;
        if nss & !3 == 0 {
            return Err(gp(0));
        }
        let (slo, shi) = self.read_desc(bus, nss)?;
        let ssg = desc_to_seg(nss, slo, shi | 0x100);
        if (nss & 3) as u8 != rpl || ssg.dpl() != rpl || ssg.ar & 0x1A != 0x12 {
            return Err(gp(serr));
        }
        if !ssg.present() {
            return Err(ss_fault(serr));
        }
        if ip > Self::seg_limit_of(lo, hi) {
            return Err(gp(0));
        }
        self.set_accessed(bus, cs, hi)?;
        self.set_accessed(bus, nss, shi)?;
        self.set_cs(cs, lo, hi | 0x100, rpl);
        self.seg[SS] = ssg;
        self.eip = ip;
        if ssg.big() {
            self.r[ESP] = nesp;
        } else {
            self.r[ESP] = (self.r[ESP] & 0xFFFF_0000) | (nesp & 0xFFFF);
        }
        self.set_flags_masked(fl, m);
        self.null_outer_segs();
        Ok(())
    }

    // ------------------------------------------------------------ interrupts
    /// INT n / INT3 / INTO from software.
    pub(crate) fn soft_int(&mut self, bus: &mut Bus, n: u8, _int3: bool) -> R<()> {
        if self.v86() && self.iopl() < 3 {
            return Err(gp(0));
        }
        self.raise_int(bus, n, None, true)?;
        self.cycles += 20;
        Ok(())
    }

    /// Hardware interrupt from the PIC.
    pub fn hw_interrupt(&mut self, bus: &mut Bus, v: u8) -> Step {
        self.halted = false;
        self.eip_start = self.eip;
        self.esp_start = self.r[ESP];
        match self.raise_int(bus, v, None, false) {
            Ok(()) => Step::Ok,
            Err(f) => {
                self.eip = self.eip_start;
                self.r[ESP] = self.esp_start;
                if self.exception(bus, f) {
                    Step::Ok
                } else {
                    Step::Shutdown
                }
            }
        }
    }

    /// Exception delivery entry (vector + error code).
    pub(crate) fn raise(&mut self, bus: &mut Bus, vec: u8, err: Option<u32>, soft: bool) -> R<()> {
        self.raise_int(bus, vec, err, soft)
    }

    fn raise_int(&mut self, bus: &mut Bus, vec: u8, err: Option<u32>, soft: bool) -> R<()> {
        self.halted = false;
        let ext: u32 = if soft { 0 } else { 1 };
        if !self.pmode() {
            let a = vec as u32 * 4;
            if a + 3 > self.idtr_limit {
                return Err(gp(0));
            }
            let ip = self.lin_read16(bus, self.idtr_base.wrapping_add(a), false)?;
            let cs = self.lin_read16(bus, self.idtr_base.wrapping_add(a + 2), false)?;
            let fl = self.get_flags();
            // room for the frame
            let sp = self.sp().wrapping_sub(6);
            let sp = if self.stack32() { sp } else { sp & 0xFFFF };
            self.seg_check(SS, sp, 6, true)?;
            let ocs = self.seg[CS].sel;
            let oip = self.eip as u16;
            self.push16(bus, fl as u16)?;
            self.push16(bus, ocs)?;
            self.push16(bus, oip)?;
            self.eflags &= !(IF | TF | AC | RF);
            self.set_sreg_real(CS, cs);
            self.eip = ip as u32;
            self.fetch_page = u32::MAX;
            return Ok(());
        }
        let gerr = vec as u32 * 8 + 2 + ext;
        let a = vec as u32 * 8;
        if a + 7 > self.idtr_limit {
            return Err(gp(gerr));
        }
        let lo = self.lin_read32(bus, self.idtr_base.wrapping_add(a), false)?;
        let hi = self.lin_read32(bus, self.idtr_base.wrapping_add(a + 4), false)?;
        let ar = (hi >> 8) & 0xFF;
        let gtype = ar & 0x1F;
        if !matches!(gtype, 0x05 | 0x06 | 0x07 | 0x0E | 0x0F) {
            return Err(gp(gerr));
        }
        let gdpl = ((ar >> 5) & 3) as u8;
        if soft && gdpl < self.cpl {
            return Err(gp(gerr));
        }
        if ar & 0x80 == 0 {
            return Err(np(gerr));
        }
        if gtype == 0x05 {
            let tss = (lo >> 16) as u16;
            return self.task_gate_target(bus, tss, TaskSrc::Int, err);
        }
        let gate32 = gtype & 8 != 0;
        let trap = gtype & 1 != 0;
        let tsel = (lo >> 16) as u16;
        let mut toff = lo & 0xFFFF;
        if gate32 {
            toff |= hi & 0xFFFF_0000;
        }
        if tsel & !3 == 0 {
            return Err(gp(ext));
        }
        let terr = (tsel & 0xFFFC) as u32 + ext;
        let (tlo, thi) = self.read_desc(bus, tsel).map_err(|_| gp(terr))?;
        let tar = (thi >> 8) & 0xFF;
        let tdpl = ((tar >> 5) & 3) as u8;
        if tar & 0x18 != 0x18 || tdpl > self.cpl {
            return Err(gp(terr));
        }
        if tar & 0x80 == 0 {
            return Err(np(terr));
        }
        let tlimit = Self::seg_limit_of(tlo, thi);
        let gsz: u32 = if gate32 { 4 } else { 2 };
        let fl = self.get_flags() | (self.eflags & (VM | RF));
        let ocs = self.seg[CS].sel as u32;
        let oip = self.eip;
        let v86 = self.v86();
        if tar & 4 == 0 && tdpl < self.cpl {
            if v86 && tdpl != 0 {
                return Err(gp(terr));
            }
            let (nss, nesp) = self.tss_stack(bus, tdpl)?;
            let (nseg, shi) = self.check_new_ss(bus, nss, tdpl)?;
            let mut st = NewStack {
                seg: nseg,
                sp: nesp,
                user: tdpl == 3,
            };
            if v86 {
                for s in [GS, FS, DS, ES] {
                    let v = self.seg[s].sel as u32;
                    self.st_push(bus, &mut st, v, gsz)?;
                }
            }
            let oss = self.seg[SS].sel as u32;
            let osp = self.r[ESP];
            self.st_push(bus, &mut st, oss, gsz)?;
            self.st_push(bus, &mut st, osp, gsz)?;
            self.st_push(bus, &mut st, fl, gsz)?;
            self.st_push(bus, &mut st, ocs, gsz)?;
            self.st_push(bus, &mut st, oip, gsz)?;
            if let Some(e) = err {
                self.st_push(bus, &mut st, e, gsz)?;
            }
            if toff > tlimit {
                return Err(gp(0));
            }
            self.set_accessed(bus, tsel, thi)?;
            self.set_accessed(bus, nss, shi)?;
            if v86 {
                for s in [GS, FS, DS, ES] {
                    self.seg[s] = Seg {
                        sel: 0,
                        null: true,
                        rd: false,
                        wr: false,
                        ..Seg::default()
                    };
                }
            }
            self.eflags &= !(VM | TF | NT | RF);
            if !trap {
                self.eflags &= !IF;
            }
            self.seg[SS] = nseg;
            self.set_cs(tsel, tlo, thi | 0x100, tdpl);
            self.commit_sp(st.sp);
            self.eip = toff;
        } else {
            if v86 {
                return Err(gp(terr));
            }
            let mut st = NewStack {
                seg: self.seg[SS],
                sp: self.sp(),
                user: self.cpl == 3,
            };
            self.st_push(bus, &mut st, fl, gsz)?;
            self.st_push(bus, &mut st, ocs, gsz)?;
            self.st_push(bus, &mut st, oip, gsz)?;
            if let Some(e) = err {
                self.st_push(bus, &mut st, e, gsz)?;
            }
            if toff > tlimit {
                return Err(gp(0));
            }
            self.set_accessed(bus, tsel, thi)?;
            self.eflags &= !(TF | NT | RF);
            if !trap {
                self.eflags &= !IF;
            }
            let cpl = self.cpl;
            self.set_cs(tsel, tlo, thi | 0x100, cpl);
            self.commit_sp(st.sp);
            self.eip = toff;
        }
        Ok(())
    }

    // ------------------------------------------------------------ tasks
    fn task_gate_target(
        &mut self,
        bus: &mut Bus,
        tss: u16,
        src: TaskSrc,
        err: Option<u32>,
    ) -> R<()> {
        let terr = (tss & 0xFFFC) as u32;
        if tss & 4 != 0 {
            return Err(gp(terr));
        }
        let (lo, hi) = self.read_desc(bus, tss).map_err(|_| gp(terr))?;
        let t = (hi >> 8) & 0x1F;
        if t != 0x01 && t != 0x09 {
            return Err(gp(terr));
        }
        if hi & 0x8000 == 0 {
            return Err(np(terr));
        }
        self.task_switch(bus, tss, lo, hi, src, err)
    }

    pub(crate) fn task_switch(
        &mut self,
        bus: &mut Bus,
        sel: u16,
        lo: u32,
        hi: u32,
        src: TaskSrc,
        err: Option<u32>,
    ) -> R<()> {
        let nt = desc_to_seg(sel, lo, hi);
        let new32 = nt.ar & 0x08 != 0;
        let min = if new32 { 0x67 } else { 0x2B };
        if nt.limit < min {
            return Err(ts_fault((sel & 0xFFFC) as u32));
        }
        // read the new task's state first (may page fault before anything changes)
        let b = nt.base;
        let rd16 =
            |cpu: &mut Cpu, bus: &mut Bus, o: u32| cpu.lin_read16(bus, b.wrapping_add(o), false);
        let rd32 =
            |cpu: &mut Cpu, bus: &mut Bus, o: u32| cpu.lin_read32(bus, b.wrapping_add(o), false);
        let (ncr3, neip, nfl, nregs, nsegs, nldt);
        if new32 {
            ncr3 = rd32(self, bus, 0x1C)?;
            neip = rd32(self, bus, 0x20)?;
            nfl = rd32(self, bus, 0x24)?;
            let mut r = [0u32; 8];
            for (i, v) in r.iter_mut().enumerate() {
                *v = rd32(self, bus, 0x28 + 4 * i as u32)?;
            }
            nregs = r;
            let mut s = [0u16; 6];
            for (i, v) in s.iter_mut().enumerate() {
                *v = rd16(self, bus, 0x48 + 4 * i as u32)?;
            }
            nsegs = s;
            nldt = rd16(self, bus, 0x60)?;
        } else {
            ncr3 = self.cr3;
            neip = rd16(self, bus, 0x0E)? as u32;
            nfl = rd16(self, bus, 0x10)? as u32;
            let mut r = [0u32; 8];
            for (i, v) in r.iter_mut().enumerate() {
                // a 286 TSS sets the upper halves of the registers to FFFFh
                *v = 0xFFFF_0000 | rd16(self, bus, 0x12 + 2 * i as u32)? as u32;
            }
            nregs = r;
            let mut s = [0u16; 6];
            for (i, v) in s.iter_mut().take(4).enumerate() {
                *v = rd16(self, bus, 0x22 + 2 * i as u32)?;
            }
            nsegs = s;
            nldt = rd16(self, bus, 0x2A)?;
        }
        // save the old task
        let ob = self.tr.base;
        let old32 = self.tr.ar & 0x08 != 0;
        let mut ofl = self.get_flags() | (self.eflags & (VM | RF));
        if src == TaskSrc::Iret {
            ofl &= !NT;
        }
        if old32 {
            self.lin_write32(bus, ob + 0x20, self.eip, false)?;
            self.lin_write32(bus, ob + 0x24, ofl, false)?;
            for i in 0..8 {
                let v = self.r[i];
                self.lin_write32(bus, ob + 0x28 + 4 * i as u32, v, false)?;
            }
            for i in 0..6 {
                let v = self.seg[i].sel;
                self.lin_write16(bus, ob + 0x48 + 4 * i as u32, v, false)?;
            }
        } else {
            self.lin_write16(bus, ob + 0x0E, self.eip as u16, false)?;
            self.lin_write16(bus, ob + 0x10, ofl as u16, false)?;
            for i in 0..8 {
                let v = self.r[i] as u16;
                self.lin_write16(bus, ob + 0x12 + 2 * i as u32, v, false)?;
            }
            for i in 0..4 {
                let v = self.seg[i].sel;
                self.lin_write16(bus, ob + 0x22 + 2 * i as u32, v, false)?;
            }
        }
        if matches!(src, TaskSrc::Jmp | TaskSrc::Iret) {
            let os = self.tr.sel;
            self.set_busy(bus, os, false)?;
        }
        let mut nfl = nfl;
        if matches!(src, TaskSrc::Call | TaskSrc::Int) {
            let os = self.tr.sel;
            self.lin_write16(bus, b, os, false)?;
            nfl |= NT;
        }
        if src != TaskSrc::Iret {
            self.set_busy(bus, sel, true)?;
        }
        // switch
        let mut ntr = nt;
        ntr.ar |= 0x02; // busy
        self.tr = ntr;
        self.cr0 |= CR0_TS;
        if new32 && self.paging && ncr3 != self.cr3 {
            self.cr3 = ncr3 & 0xFFFF_F018;
            self.flush_tlb();
        } else if new32 {
            self.cr3 = ncr3 & 0xFFFF_F018;
            self.flush_tlb();
        }
        self.eip = neip;
        self.eflags = (nfl & 0x0027_7FD5) | 2;
        if !new32 {
            self.eflags &= 0xFFFF;
        }
        self.r = nregs;
        // load the selectors without checks first, then validate
        let v86 = self.eflags & VM != 0;
        if v86 {
            self.cpl = 3;
            for (i, s) in nsegs.iter().enumerate() {
                self.set_sreg_real(i, *s);
            }
        } else {
            for (i, s) in nsegs.iter().enumerate() {
                self.seg[i].sel = *s;
            }
        }
        // LDT
        let lerr = (nldt & 0xFFFC) as u32;
        if nldt & !3 == 0 {
            self.ldtr = Seg {
                sel: nldt,
                null: true,
                ..Seg::default()
            };
        } else {
            if nldt & 4 != 0 {
                return Err(ts_fault(lerr));
            }
            let (llo, lhi) = self.read_desc(bus, nldt).map_err(|_| ts_fault(lerr))?;
            let l = desc_to_seg(nldt, llo, lhi);
            if l.ar & 0x1F != 0x02 {
                return Err(ts_fault(lerr));
            }
            if !l.present() {
                return Err(ts_fault(lerr));
            }
            self.ldtr = l;
        }
        if v86 {
            self.fetch_page = u32::MAX;
        } else {
            // CS determines the new CPL
            let cs = nsegs[CS];
            let cerr = (cs & 0xFFFC) as u32;
            if cs & !3 == 0 {
                return Err(ts_fault(cerr));
            }
            let (clo, chi) = self.read_desc(bus, cs).map_err(|_| ts_fault(cerr))?;
            let car = (chi >> 8) & 0xFF;
            let cdpl = ((car >> 5) & 3) as u8;
            let rpl = (cs & 3) as u8;
            if car & 0x18 != 0x18 || (car & 4 == 0 && cdpl != rpl) || (car & 4 != 0 && cdpl > rpl) {
                return Err(ts_fault(cerr));
            }
            if car & 0x80 == 0 {
                return Err(np(cerr));
            }
            self.set_cs(cs, clo, chi | 0x100, rpl);
            // SS
            let ss = nsegs[SS];
            let serr = (ss & 0xFFFC) as u32;
            if ss & !3 == 0 {
                return Err(ts_fault(serr));
            }
            let (slo, shi) = self.read_desc(bus, ss).map_err(|_| ts_fault(serr))?;
            let ssg = desc_to_seg(ss, slo, shi | 0x100);
            if (ss & 3) as u8 != rpl || ssg.dpl() != rpl || ssg.ar & 0x1A != 0x12 {
                return Err(ts_fault(serr));
            }
            if !ssg.present() {
                return Err(ss_fault(serr));
            }
            self.seg[SS] = ssg;
            for s in [ES, DS, FS, GS] {
                let v = nsegs[s];
                if v & !3 == 0 {
                    self.seg[s] = Seg {
                        sel: v,
                        null: true,
                        rd: false,
                        wr: false,
                        ..Seg::default()
                    };
                    continue;
                }
                let e = (v & 0xFFFC) as u32;
                let (dlo, dhi) = self.read_desc(bus, v).map_err(|_| ts_fault(e))?;
                let sg = desc_to_seg(v, dlo, dhi | 0x100);
                if sg.ar & 0x10 == 0 || sg.ar & 0x0A == 0x08 {
                    return Err(ts_fault(e));
                }
                if sg.ar & 0x0C != 0x0C && sg.dpl() < rpl.max((v & 3) as u8) {
                    return Err(ts_fault(e));
                }
                if !sg.present() {
                    return Err(np(e));
                }
                self.seg[s] = sg;
            }
        }
        if let Some(e) = err {
            let big = self.tr.ar & 0x08 != 0;
            if big {
                self.push32(bus, e)?
            } else {
                self.push16(bus, e as u16)?
            }
        }
        if self.eip > self.seg[CS].limit {
            return Err(gp(0));
        }
        self.cycles += 100;
        Ok(())
    }

    // ------------------------------------------------------------ misc system
    pub(crate) fn lldt(&mut self, bus: &mut Bus, sel: u16) -> R<()> {
        let err = (sel & 0xFFFC) as u32;
        if sel & !3 == 0 {
            self.ldtr = Seg {
                sel,
                null: true,
                ..Seg::default()
            };
            return Ok(());
        }
        if sel & 4 != 0 {
            return Err(gp(err));
        }
        let (lo, hi) = self.read_desc(bus, sel)?;
        let l = desc_to_seg(sel, lo, hi);
        if l.ar & 0x1F != 0x02 {
            return Err(gp(err));
        }
        if !l.present() {
            return Err(np(err));
        }
        self.ldtr = l;
        Ok(())
    }

    pub(crate) fn ltr(&mut self, bus: &mut Bus, sel: u16) -> R<()> {
        let err = (sel & 0xFFFC) as u32;
        if sel & !3 == 0 {
            return Err(gp(0));
        }
        if sel & 4 != 0 {
            return Err(gp(err));
        }
        let (lo, hi) = self.read_desc(bus, sel)?;
        let t = desc_to_seg(sel, lo, hi);
        if !matches!(t.ar & 0x1F, 0x01 | 0x09) {
            return Err(gp(err));
        }
        if !t.present() {
            return Err(np(err));
        }
        self.set_busy(bus, sel, true)?;
        let mut t = t;
        t.ar |= 2;
        self.tr = t;
        Ok(())
    }

    pub(crate) fn verify(&mut self, bus: &mut Bus, sel: u16, write: bool) -> bool {
        if sel & !3 == 0 {
            return false;
        }
        let Ok((lo, hi)) = self.read_desc(bus, sel) else {
            return false;
        };
        let sg = desc_to_seg(sel, lo, hi);
        if sg.ar & 0x10 == 0 {
            return false;
        }
        let conforming = sg.ar & 0x0C == 0x0C;
        if !conforming && sg.dpl() < self.cpl.max((sel & 3) as u8) {
            return false;
        }
        if write { sg.wr } else { sg.rd }
    }

    pub(crate) fn lar_lsl(&mut self, bus: &mut Bus, sel: u16, lsl: bool) -> Option<u32> {
        if sel & !3 == 0 {
            return None;
        }
        let (lo, hi) = self.read_desc(bus, sel).ok()?;
        let sg = desc_to_seg(sel, lo, hi);
        let ar = sg.ar;
        if ar & 0x10 == 0 {
            let ok = if lsl {
                matches!(ar & 0x1F, 0x01 | 0x02 | 0x03 | 0x09 | 0x0B)
            } else {
                matches!(ar & 0x1F, 0x01..=0x05 | 0x09 | 0x0B | 0x0C)
            };
            if !ok {
                return None;
            }
        }
        let conforming = ar & 0x1C == 0x1C;
        if !conforming && sg.dpl() < self.cpl.max((sel & 3) as u8) {
            return None;
        }
        if lsl {
            Some(sg.limit)
        } else {
            Some(hi & 0x00FF_FF00)
        }
    }

    /// I/O permission check for IN/OUT/INS/OUTS.
    pub(crate) fn check_io(&mut self, bus: &mut Bus, port: u16, sz: u8) -> R<()> {
        if !self.pmode() || (!self.v86() && self.cpl <= self.iopl()) {
            return Ok(());
        }
        if self.tr.ar & 0x0F != 0x09 && self.tr.ar & 0x0F != 0x0B {
            return Err(gp(0));
        }
        if self.tr.limit < 0x67 {
            return Err(gp(0));
        }
        let iob = self.lin_read16(bus, self.tr.base + 0x66, false)? as u32;
        let byte = iob + (port as u32 >> 3);
        if byte + 1 > self.tr.limit {
            return Err(gp(0));
        }
        let bits = self.lin_read16(bus, self.tr.base + byte, false)? as u32;
        let m = ((1u32 << sz) - 1) << (port & 7);
        if bits & m != 0 {
            return Err(gp(0));
        }
        Ok(())
    }
}
