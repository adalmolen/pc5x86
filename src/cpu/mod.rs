//! AMD Am5x86 (80486 class) CPU core.
//!
//! An interpreter for the complete 486 instruction set: real mode,
//! 16 and 32-bit protected mode, paging with a TLB, virtual-8086 mode,
//! task switching, the I/O permission bitmap, debug registers and the
//! built-in x87 FPU (see [`fpu`]).
//!
//! The BIOS calls into the emulator with an `OUT` to a private port
//! (see [`TRAP_PORT`]); this works identically in real mode, in
//! virtual-8086 mode under a V86 monitor and in protected mode, because
//! the monitor simply lets the port through its I/O permission bitmap.

pub mod alu;
pub mod exec;
pub mod f80;
pub mod fpu;
pub mod system;

use crate::bus::Bus;
pub use fpu::Fpu;

pub const CF: u32 = 1 << 0;
pub const PF: u32 = 1 << 2;
pub const AF: u32 = 1 << 4;
pub const ZF: u32 = 1 << 6;
pub const SF: u32 = 1 << 7;
pub const TF: u32 = 1 << 8;
pub const IF: u32 = 1 << 9;
pub const DF: u32 = 1 << 10;
pub const OF: u32 = 1 << 11;
pub const IOPL: u32 = 3 << 12;
pub const NT: u32 = 1 << 14;
pub const RF: u32 = 1 << 16;
pub const VM: u32 = 1 << 17;
pub const AC: u32 = 1 << 18;
pub const ID: u32 = 1 << 21;
/// Arithmetic flags.
pub const ARITH: u32 = CF | PF | AF | ZF | SF | OF;

pub const EAX: usize = 0;
pub const ECX: usize = 1;
pub const EDX: usize = 2;
pub const EBX: usize = 3;
pub const ESP: usize = 4;
pub const EBP: usize = 5;
pub const ESI: usize = 6;
pub const EDI: usize = 7;

pub const ES: usize = 0;
pub const CS: usize = 1;
pub const SS: usize = 2;
pub const DS: usize = 3;
pub const FS: usize = 4;
pub const GS: usize = 5;

pub const CR0_PE: u32 = 1;
pub const CR0_MP: u32 = 2;
pub const CR0_EM: u32 = 4;
pub const CR0_TS: u32 = 8;
pub const CR0_ET: u32 = 0x10;
pub const CR0_NE: u32 = 0x20;
pub const CR0_WP: u32 = 1 << 16;
pub const CR0_AM: u32 = 1 << 18;
pub const CR0_NW: u32 = 1 << 29;
pub const CR0_CD: u32 = 1 << 30;
pub const CR0_PG: u32 = 1 << 31;

/// Private I/O port used by the BIOS ROM to call high level services:
/// `OUT 0E7h,AL` followed by `JMP $+3` and the service number.
pub const TRAP_PORT: u8 = 0xE7;

/// A cached segment descriptor.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seg {
    pub sel: u16,
    pub base: u32,
    /// limit in bytes (granularity already applied)
    pub limit: u32,
    /// access byte in bits 0-7, the AVL/D/G nibble in bits 12-15
    /// (bit 14 = D/B "big")
    pub ar: u16,
    /// readable / writable through this register (precomputed)
    pub rd: bool,
    pub wr: bool,
    /// a null selector was loaded in protected mode
    pub null: bool,
}

impl Seg {
    pub fn real(sel: u16) -> Seg {
        Seg {
            sel,
            base: (sel as u32) << 4,
            limit: 0xFFFF,
            ar: 0x93,
            rd: true,
            wr: true,
            null: false,
        }
    }
    #[inline]
    pub fn big(&self) -> bool {
        self.ar & 0x4000 != 0
    }
    #[inline]
    pub fn dpl(&self) -> u8 {
        ((self.ar >> 5) & 3) as u8
    }
    #[inline]
    pub fn present(&self) -> bool {
        self.ar & 0x80 != 0
    }
    /// Data segment that expands down.
    #[inline]
    pub fn expand_down(&self) -> bool {
        self.ar & 0x1C == 0x14
    }
}

/// Decode a descriptor (low and high dwords) into a segment cache entry.
pub fn desc_to_seg(sel: u16, lo: u32, hi: u32) -> Seg {
    let base = (lo >> 16) | ((hi & 0xFF) << 16) | (hi & 0xFF00_0000);
    let mut limit = (lo & 0xFFFF) | (hi & 0x000F_0000);
    if hi & 0x0080_0000 != 0 {
        limit = (limit << 12) | 0xFFF;
    }
    let ar = ((hi >> 8) & 0xFF) as u16 | ((hi >> 8) & 0xF000) as u16;
    let code = ar & 0x18 == 0x18;
    let data = ar & 0x18 == 0x10;
    Seg {
        sel,
        base,
        limit,
        ar,
        rd: data || (code && ar & 2 != 0),
        wr: data && ar & 2 != 0,
        null: false,
    }
}

/// A processor exception: vector number and optional error code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub vector: u8,
    pub error: Option<u32>,
}

pub type R<T> = Result<T, Fault>;

#[inline]
pub fn gp(e: u32) -> Fault {
    Fault {
        vector: 13,
        error: Some(e),
    }
}
#[inline]
pub fn ss_fault(e: u32) -> Fault {
    Fault {
        vector: 12,
        error: Some(e),
    }
}
#[inline]
pub fn np(e: u32) -> Fault {
    Fault {
        vector: 11,
        error: Some(e),
    }
}
#[inline]
pub fn ts_fault(e: u32) -> Fault {
    Fault {
        vector: 10,
        error: Some(e),
    }
}
#[inline]
pub fn ud() -> Fault {
    Fault {
        vector: 6,
        error: None,
    }
}
#[inline]
pub fn de() -> Fault {
    Fault {
        vector: 0,
        error: None,
    }
}
#[inline]
pub fn nm() -> Fault {
    Fault {
        vector: 7,
        error: None,
    }
}

/// What happened during a call to [`Cpu::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Ok,
    Halted,
    /// BIOS high level emulation trap with the given service number.
    Trap(u8),
    /// The processor entered shutdown (triple fault).
    Shutdown,
}

const TLB_SIZE: usize = 2048;

#[derive(Clone, Copy)]
struct TlbEntry {
    /// linear page number + 1 (0 = empty)
    tag: u32,
    /// physical page address
    phys: u32,
    /// allowed accesses: 1 = supervisor read, 2 = supervisor write,
    /// 4 = user read, 8 = user write; 16 = page is plain RAM
    perm: u8,
}

const EMPTY_TLB: TlbEntry = TlbEntry {
    tag: 0,
    phys: 0,
    perm: 0,
};

pub struct Cpu {
    pub r: [u32; 8],
    pub eip: u32,
    pub eflags: u32,
    pub seg: [Seg; 6],
    pub cr0: u32,
    pub cr2: u32,
    pub cr3: u32,
    pub dr: [u32; 8],
    pub tr_regs: [u32; 8],
    pub gdtr_base: u32,
    pub gdtr_limit: u32,
    pub idtr_base: u32,
    pub idtr_limit: u32,
    pub ldtr: Seg,
    pub tr: Seg,
    pub cpl: u8,
    pub halted: bool,
    pub cycles: u64,
    /// extra cycles per instruction (Turbo off)
    pub slow: u32,
    pub fpu: Fpu,
    /// physical RAM size (pages above are slow path)
    tlb: Box<[TlbEntry; TLB_SIZE]>,
    /// paging enabled (cached cr0.PG)
    paging: bool,
    // per instruction decode state
    pub(crate) o32: bool,
    pub(crate) a32: bool,
    pub(crate) seg_ovr: Option<usize>,
    pub(crate) rep: u8,
    pub(crate) lock: bool,
    pub eip_start: u32,
    esp_start: u32,
    pub(crate) inhibit: bool,
    pub(crate) trap_pending: Option<u8>,
    in_fault: u8,
    cur_fault: Option<u8>,
    pub(crate) df_pending: bool,
    /// set when a #DB single step trap must be taken after this instruction
    pub(crate) tf_trap: bool,
    /// number of instructions executed
    pub icount: u64,
    /// debugging: last executed instruction addresses
    pub trace: bool,
    /// debugging: print every exception
    pub log_faults: bool,
    /// a20 generation seen by the TLB
    a20_seen: bool,
    pub(crate) fetch_page: u32,
    pub(crate) fetch_base: usize,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

static PARITY: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = if (i as u8).count_ones() % 2 == 0 {
            1
        } else {
            0
        };
        i += 1;
    }
    t
};

#[inline]
pub fn parity(v: u32) -> bool {
    PARITY[(v & 0xFF) as usize] != 0
}

impl Cpu {
    pub fn new() -> Cpu {
        let mut c = Cpu {
            r: [0; 8],
            eip: 0,
            eflags: 2,
            seg: [Seg::real(0); 6],
            cr0: 0,
            cr2: 0,
            cr3: 0,
            dr: [0; 8],
            tr_regs: [0; 8],
            gdtr_base: 0,
            gdtr_limit: 0xFFFF,
            idtr_base: 0,
            idtr_limit: 0x3FF,
            ldtr: Seg::default(),
            tr: Seg::default(),
            cpl: 0,
            halted: false,
            cycles: 0,
            slow: 0,
            fpu: Fpu::new(),
            tlb: Box::new([EMPTY_TLB; TLB_SIZE]),
            paging: false,
            o32: false,
            a32: false,
            seg_ovr: None,
            rep: 0,
            lock: false,
            eip_start: 0,
            esp_start: 0,
            inhibit: false,
            trap_pending: None,
            in_fault: 0,
            cur_fault: None,
            df_pending: false,
            tf_trap: false,
            icount: 0,
            trace: false,
            log_faults: false,
            a20_seen: false,
            fetch_page: u32::MAX,
            fetch_base: 0,
        };
        c.reset();
        c
    }

    /// Processor reset: CS:EIP = F000:FFF0 with CS base FFFF0000.
    pub fn reset(&mut self) {
        self.r = [0; 8];
        self.r[EDX] = 0x0000_0045; // family 4, model 0 (Am5x86 reset signature 0x4F4 in later steppings)
        self.r[EDX] = 0x0000_04F4;
        for s in self.seg.iter_mut() {
            *s = Seg::real(0);
        }
        self.seg[CS] = Seg {
            sel: 0xF000,
            base: 0xFFFF_0000,
            limit: 0xFFFF,
            ar: 0x9B,
            rd: true,
            wr: true,
            null: false,
        };
        self.eip = 0xFFF0;
        self.eflags = 2;
        self.cr0 = CR0_ET | CR0_CD | CR0_NW;
        self.cr2 = 0;
        self.cr3 = 0;
        self.dr = [0; 8];
        self.dr[6] = 0xFFFF_0FF0;
        self.dr[7] = 0x400;
        self.idtr_base = 0;
        self.idtr_limit = 0x3FF;
        self.gdtr_base = 0;
        self.gdtr_limit = 0xFFFF;
        self.ldtr = Seg {
            ar: 0x82,
            ..Seg::default()
        };
        self.ldtr.limit = 0xFFFF;
        self.tr = Seg {
            ar: 0x8B,
            limit: 0xFFFF,
            ..Seg::default()
        };
        self.cpl = 0;
        self.halted = false;
        self.inhibit = false;
        self.in_fault = 0;
        self.trap_pending = None;
        self.tf_trap = false;
        self.paging = false;
        self.fpu = Fpu::new();
        self.flush_tlb();
    }

    // ------------------------------------------------------------ mode
    #[inline]
    pub fn pmode(&self) -> bool {
        self.cr0 & CR0_PE != 0
    }
    #[inline]
    pub fn v86(&self) -> bool {
        self.eflags & VM != 0
    }
    #[inline]
    pub fn iopl(&self) -> u8 {
        ((self.eflags >> 12) & 3) as u8
    }
    #[inline]
    pub fn cf(&self) -> bool {
        self.eflags & CF != 0
    }
    #[inline]
    pub fn set_flag(&mut self, f: u32, v: bool) {
        if v {
            self.eflags |= f
        } else {
            self.eflags &= !f
        }
    }
    #[inline]
    pub fn ax(&self) -> u16 {
        self.r[EAX] as u16
    }
    #[inline]
    pub fn set_reg16(&mut self, i: usize, v: u16) {
        self.r[i] = (self.r[i] & 0xFFFF_0000) | v as u32;
    }
    #[inline]
    pub fn reg16(&self, i: usize) -> u16 {
        self.r[i] as u16
    }
    #[inline]
    pub fn reg8(&self, i: usize) -> u8 {
        if i < 4 {
            self.r[i] as u8
        } else {
            (self.r[i - 4] >> 8) as u8
        }
    }
    #[inline]
    pub fn set_reg8(&mut self, i: usize, v: u8) {
        if i < 4 {
            self.r[i] = (self.r[i] & !0xFF) | v as u32;
        } else {
            self.r[i - 4] = (self.r[i - 4] & !0xFF00) | (v as u32) << 8;
        }
    }
    /// Read a register of the given size (1, 2 or 4 bytes).
    #[inline]
    pub fn get_reg(&self, i: usize, sz: u8) -> u32 {
        match sz {
            1 => self.reg8(i) as u32,
            2 => self.r[i] & 0xFFFF,
            _ => self.r[i],
        }
    }
    #[inline]
    pub fn set_reg(&mut self, i: usize, sz: u8, v: u32) {
        match sz {
            1 => self.set_reg8(i, v as u8),
            2 => self.r[i] = (self.r[i] & 0xFFFF_0000) | (v & 0xFFFF),
            _ => self.r[i] = v,
        }
    }

    /// Value of EFLAGS as seen by PUSHF (RF and VM are never pushed).
    pub fn get_flags(&self) -> u32 {
        (self.eflags & 0x0024_7FD5) | 2
    }

    /// Load FLAGS/EFLAGS from a POPF/IRET-like source with the usual
    /// privilege rules. `mask` selects the bits that may change.
    pub fn set_flags_masked(&mut self, v: u32, mask: u32) {
        let mask = mask & 0x0024_7FD5;
        self.eflags = (self.eflags & !mask) | (v & mask) | 2;
    }

    pub fn set_sreg_real(&mut self, s: usize, sel: u16) {
        let sg = &mut self.seg[s];
        sg.sel = sel;
        sg.base = (sel as u32) << 4;
        if self.eflags & VM != 0 {
            sg.limit = 0xFFFF;
            sg.ar = if s == CS { 0xFB } else { 0xF3 };
            sg.rd = true;
            sg.wr = true;
            sg.null = false;
        } else {
            // real mode keeps limit and attributes ("unreal mode")
            sg.rd = true;
            sg.wr = true;
            sg.null = false;
            if s == CS {
                sg.ar = (sg.ar & 0xFF00) | 0x9B;
            }
        }
    }

    // ------------------------------------------------------------ TLB
    pub fn flush_tlb(&mut self) {
        for e in self.tlb.iter_mut() {
            e.tag = 0;
        }
        self.fetch_page = u32::MAX;
    }

    pub fn invlpg(&mut self, lin: u32) {
        let i = ((lin >> 12) as usize) & (TLB_SIZE - 1);
        self.tlb[i].tag = 0;
        self.fetch_page = u32::MAX;
    }

    /// Called whenever CR0 changes (PG/WP/PE).
    pub fn cr0_changed(&mut self) {
        self.paging = self.cr0 & CR0_PG != 0 && self.cr0 & CR0_PE != 0;
        self.flush_tlb();
    }

    #[inline]
    fn user_access(&self) -> bool {
        self.cpl == 3
    }

    /// Translate a linear address. `acc`: 0 = read, 1 = write;
    /// `user` = CPL 3 access. Returns the physical address.
    #[inline]
    pub fn translate(&mut self, bus: &mut Bus, lin: u32, write: bool, user: bool) -> R<u32> {
        let need: u8 = match (write, user) {
            (false, false) => 1,
            (true, false) => 2,
            (false, true) => 4,
            (true, true) => 8,
        };
        let page = lin >> 12;
        let i = (page as usize) & (TLB_SIZE - 1);
        let e = self.tlb[i];
        if e.tag == page.wrapping_add(1) && e.perm & need != 0 {
            return Ok(e.phys | (lin & 0xFFF));
        }
        self.tlb_fill(bus, lin, write, user)
    }

    #[cold]
    fn tlb_fill(&mut self, bus: &mut Bus, lin: u32, write: bool, user: bool) -> R<u32> {
        if bus.a20 != self.a20_seen {
            self.a20_seen = bus.a20;
            self.flush_tlb();
        }
        let page = lin >> 12;
        let i = (page as usize) & (TLB_SIZE - 1);
        let a20mask = if bus.a20 { 0xFFFF_FFFF } else { 0xFFEF_FFFF };
        if !self.paging {
            let phys = (lin & 0xFFFF_F000) & a20mask;
            let ram = if bus.is_ram_page(phys) { 16 } else { 0 };
            self.tlb[i] = TlbEntry {
                tag: page.wrapping_add(1),
                phys,
                perm: 15 | ram,
            };
            return Ok(phys | (lin & 0xFFF));
        }
        // two level page walk
        let pde_addr = (self.cr3 & 0xFFFF_F000) | ((lin >> 20) & 0xFFC);
        let pde = bus.read_phys32(pde_addr & a20mask);
        let errbase = (write as u32) << 1 | (user as u32) << 2;
        if pde & 1 == 0 {
            self.cr2 = lin;
            return Err(Fault {
                vector: 14,
                error: Some(errbase),
            });
        }
        let pte_addr = (pde & 0xFFFF_F000) | ((lin >> 10) & 0xFFC);
        let pte = bus.read_phys32(pte_addr & a20mask);
        if pte & 1 == 0 {
            self.cr2 = lin;
            return Err(Fault {
                vector: 14,
                error: Some(errbase),
            });
        }
        let u = pde & pte & 4 != 0;
        let w = pde & pte & 2 != 0;
        let wp = self.cr0 & CR0_WP != 0;
        // permission check for this access
        let ok = if user {
            u && (!write || w)
        } else {
            !write || w || !wp
        };
        if !ok {
            self.cr2 = lin;
            return Err(Fault {
                vector: 14,
                error: Some(errbase | 1),
            });
        }
        // accessed / dirty bits
        if pde & 0x20 == 0 {
            bus.write_phys32(pde_addr & a20mask, pde | 0x20);
        }
        let mut npte = pte | 0x20;
        if write {
            npte |= 0x40;
        }
        if npte != pte {
            bus.write_phys32(pte_addr & a20mask, npte);
        }
        let dirty = npte & 0x40 != 0;
        let mut perm = 1u8;
        if dirty && (w || !wp) {
            perm |= 2;
        }
        if u {
            perm |= 4;
            if w && dirty {
                perm |= 8;
            }
        }
        let phys = (pte & 0xFFFF_F000) & a20mask;
        if bus.is_ram_page(phys) {
            perm |= 16;
        }
        self.tlb[i] = TlbEntry {
            tag: page.wrapping_add(1),
            phys,
            perm,
        };
        Ok(phys | (lin & 0xFFF))
    }

    /// Translate without side effects or faults (debugger / BIOS use).
    /// Debug: raw PTE for a linear address (0xFFFFFFFF if the PDE is not present).
    pub fn peek_pte(&self, bus: &mut Bus, lin: u32) -> u32 {
        if !self.paging {
            return 0;
        }
        let pde = bus.read_phys32((self.cr3 & 0xFFFF_F000) | ((lin >> 20) & 0xFFC));
        if pde & 1 == 0 {
            return 0xFFFF_FFFF;
        }
        bus.read_phys32((pde & 0xFFFF_F000) | ((lin >> 10) & 0xFFC))
    }

    /// Like `peek_translate`, for a write done on the guest's behalf (BIOS
    /// services, disk buffers): sets the accessed and dirty bits the way a
    /// CPU store would, so paging code sees the page as modified.
    pub fn peek_translate_write(&self, bus: &mut Bus, lin: u32) -> Option<u32> {
        let a20mask = if bus.a20 { 0xFFFF_FFFF } else { 0xFFEF_FFFF };
        if !self.paging {
            return Some(lin & a20mask);
        }
        let pde_addr = ((self.cr3 & 0xFFFF_F000) | ((lin >> 20) & 0xFFC)) & a20mask;
        let pde = bus.read_phys32(pde_addr);
        if pde & 1 == 0 {
            return None;
        }
        let pte_addr = ((pde & 0xFFFF_F000) | ((lin >> 10) & 0xFFC)) & a20mask;
        let pte = bus.read_phys32(pte_addr);
        if pte & 1 == 0 {
            return None;
        }
        if pde & 0x20 == 0 {
            bus.write_phys32(pde_addr, pde | 0x20);
        }
        if pte & 0x60 != 0x60 {
            bus.write_phys32(pte_addr, pte | 0x60);
        }
        Some(((pte & 0xFFFF_F000) | (lin & 0xFFF)) & a20mask)
    }

    pub fn peek_translate(&self, bus: &mut Bus, lin: u32) -> Option<u32> {
        let a20mask = if bus.a20 { 0xFFFF_FFFF } else { 0xFFEF_FFFF };
        if !self.paging {
            return Some(lin & a20mask);
        }
        let pde = bus.read_phys32(((self.cr3 & 0xFFFF_F000) | ((lin >> 20) & 0xFFC)) & a20mask);
        if pde & 1 == 0 {
            return None;
        }
        let pte = bus.read_phys32(((pde & 0xFFFF_F000) | ((lin >> 10) & 0xFFC)) & a20mask);
        if pte & 1 == 0 {
            return None;
        }
        Some(((pte & 0xFFFF_F000) | (lin & 0xFFF)) & a20mask)
    }

    // ------------------------------------------------------------ linear memory
    #[inline]
    pub fn lin_read8(&mut self, bus: &mut Bus, lin: u32, user: bool) -> R<u8> {
        let p = self.translate(bus, lin, false, user)?;
        Ok(bus.read_phys8(p))
    }
    #[inline]
    pub fn lin_read16(&mut self, bus: &mut Bus, lin: u32, user: bool) -> R<u16> {
        if lin & 0xFFF <= 0xFFE {
            let p = self.translate(bus, lin, false, user)?;
            Ok(bus.read_phys16(p))
        } else {
            let a = self.lin_read8(bus, lin, user)? as u16;
            let b = self.lin_read8(bus, lin.wrapping_add(1), user)? as u16;
            Ok(a | b << 8)
        }
    }
    #[inline]
    pub fn lin_read32(&mut self, bus: &mut Bus, lin: u32, user: bool) -> R<u32> {
        if lin & 0xFFF <= 0xFFC {
            let p = self.translate(bus, lin, false, user)?;
            Ok(bus.read_phys32(p))
        } else {
            let mut v = 0u32;
            for k in 0..4 {
                v |= (self.lin_read8(bus, lin.wrapping_add(k), user)? as u32) << (8 * k);
            }
            Ok(v)
        }
    }
    #[inline]
    pub fn lin_write8(&mut self, bus: &mut Bus, lin: u32, v: u8, user: bool) -> R<()> {
        let p = self.translate(bus, lin, true, user)?;
        bus.write_phys8(p, v);
        Ok(())
    }
    #[inline]
    pub fn lin_write16(&mut self, bus: &mut Bus, lin: u32, v: u16, user: bool) -> R<()> {
        if lin & 0xFFF <= 0xFFE {
            let p = self.translate(bus, lin, true, user)?;
            bus.write_phys16(p, v);
        } else {
            // check both pages before writing anything
            let p0 = self.translate(bus, lin, true, user)?;
            let p1 = self.translate(bus, lin.wrapping_add(1), true, user)?;
            bus.write_phys8(p0, v as u8);
            bus.write_phys8(p1, (v >> 8) as u8);
        }
        Ok(())
    }
    #[inline]
    pub fn lin_write32(&mut self, bus: &mut Bus, lin: u32, v: u32, user: bool) -> R<()> {
        if lin & 0xFFF <= 0xFFC {
            let p = self.translate(bus, lin, true, user)?;
            bus.write_phys32(p, v);
        } else {
            let mut ps = [0u32; 4];
            for (k, p) in ps.iter_mut().enumerate() {
                *p = self.translate(bus, lin.wrapping_add(k as u32), true, user)?;
            }
            for (k, p) in ps.iter().enumerate() {
                bus.write_phys8(*p, (v >> (8 * k)) as u8);
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ segmented memory
    /// Check an access of `len` bytes at `off` in segment `s` and return the
    /// linear address.
    #[inline]
    pub fn seg_check(&self, s: usize, off: u32, len: u32, write: bool) -> R<u32> {
        let sg = &self.seg[s];
        let ok = if write { sg.wr } else { sg.rd };
        if !ok {
            return Err(if s == SS { ss_fault(0) } else { gp(0) });
        }
        let last = off.wrapping_add(len - 1);
        let bad = if sg.ar & 0x1C == 0x14 && self.pmode() && !self.v86() {
            let upper = if sg.big() { 0xFFFF_FFFF } else { 0xFFFF };
            off <= sg.limit || last > upper || last < off
        } else {
            off > sg.limit || last > sg.limit || last < off
        };
        if bad {
            return Err(if s == SS { ss_fault(0) } else { gp(0) });
        }
        Ok(sg.base.wrapping_add(off))
    }

    #[inline]
    fn align_check(&self, lin: u32, len: u32) -> R<()> {
        if self.cpl == 3 && self.eflags & AC != 0 && self.cr0 & CR0_AM != 0 && lin & (len - 1) != 0
        {
            return Err(Fault {
                vector: 17,
                error: Some(0),
            });
        }
        Ok(())
    }

    /// Fast path: host RAM index for an access of `len` bytes at `lin`
    /// that stays inside one page whose TLB entry allows `need` and maps
    /// plain RAM.
    #[inline(always)]
    pub(crate) fn tlb_ram(&self, lin: u32, len: u32, write: bool) -> Option<usize> {
        if (lin & 0xFFF) > 0x1000 - len {
            return None;
        }
        let user = self.cpl == 3;
        let need: u8 = 16
            | match (write, user) {
                (false, false) => 1,
                (true, false) => 2,
                (false, true) => 4,
                (true, true) => 8,
            };
        let page = lin >> 12;
        let e = &self.tlb[(page as usize) & (TLB_SIZE - 1)];
        if e.tag == page.wrapping_add(1) && e.perm & need == need {
            Some((e.phys | (lin & 0xFFF)) as usize)
        } else {
            None
        }
    }
    #[inline(always)]
    pub(crate) fn ac_on(&self) -> bool {
        self.cpl == 3 && self.eflags & AC != 0
    }
    #[inline(always)]
    pub(crate) fn ac_risk(&self, lin: u32, len: u32) -> bool {
        lin & (len - 1) != 0 && self.ac_on()
    }

    #[inline(always)]
    pub fn rd8(&mut self, bus: &mut Bus, s: usize, off: u32) -> R<u8> {
        let lin = self.seg_check(s, off, 1, false)?;
        if let Some(i) = self.tlb_ram(lin, 1, false) {
            return Ok(bus.ram[i]);
        }
        self.rd8_slow(bus, lin)
    }
    #[inline(never)]
    fn rd8_slow(&mut self, bus: &mut Bus, lin: u32) -> R<u8> {
        let u = self.user_access();
        self.lin_read8(bus, lin, u)
    }
    #[inline(always)]
    pub fn rd16(&mut self, bus: &mut Bus, s: usize, off: u32) -> R<u16> {
        let lin = self.seg_check(s, off, 2, false)?;
        if !self.ac_risk(lin, 2)
            && let Some(i) = self.tlb_ram(lin, 2, false)
        {
            return Ok(u16::from_le_bytes([bus.ram[i], bus.ram[i + 1]]));
        }
        self.rd16_slow(bus, lin)
    }
    #[inline(never)]
    fn rd16_slow(&mut self, bus: &mut Bus, lin: u32) -> R<u16> {
        self.align_check(lin, 2)?;
        let u = self.user_access();
        self.lin_read16(bus, lin, u)
    }
    #[inline(always)]
    pub fn rd32(&mut self, bus: &mut Bus, s: usize, off: u32) -> R<u32> {
        let lin = self.seg_check(s, off, 4, false)?;
        if !self.ac_risk(lin, 4)
            && let Some(i) = self.tlb_ram(lin, 4, false)
        {
            return Ok(u32::from_le_bytes([
                bus.ram[i],
                bus.ram[i + 1],
                bus.ram[i + 2],
                bus.ram[i + 3],
            ]));
        }
        self.rd32_slow(bus, lin)
    }
    #[inline(never)]
    fn rd32_slow(&mut self, bus: &mut Bus, lin: u32) -> R<u32> {
        self.align_check(lin, 4)?;
        let u = self.user_access();
        self.lin_read32(bus, lin, u)
    }
    #[inline(always)]
    pub fn wr8(&mut self, bus: &mut Bus, s: usize, off: u32, v: u8) -> R<()> {
        let lin = self.seg_check(s, off, 1, true)?;
        if let Some(i) = self.tlb_ram(lin, 1, true) {
            bus.ram[i] = v;
            return Ok(());
        }
        self.wr8_slow(bus, lin, v)
    }
    #[inline(never)]
    fn wr8_slow(&mut self, bus: &mut Bus, lin: u32, v: u8) -> R<()> {
        let u = self.user_access();
        self.lin_write8(bus, lin, v, u)
    }
    #[inline(always)]
    pub fn wr16(&mut self, bus: &mut Bus, s: usize, off: u32, v: u16) -> R<()> {
        let lin = self.seg_check(s, off, 2, true)?;
        if !self.ac_risk(lin, 2)
            && let Some(i) = self.tlb_ram(lin, 2, true)
        {
            bus.ram[i..i + 2].copy_from_slice(&v.to_le_bytes());
            return Ok(());
        }
        self.wr16_slow(bus, lin, v)
    }
    #[inline(never)]
    fn wr16_slow(&mut self, bus: &mut Bus, lin: u32, v: u16) -> R<()> {
        self.align_check(lin, 2)?;
        let u = self.user_access();
        self.lin_write16(bus, lin, v, u)
    }
    #[inline(always)]
    pub fn wr32(&mut self, bus: &mut Bus, s: usize, off: u32, v: u32) -> R<()> {
        let lin = self.seg_check(s, off, 4, true)?;
        if !self.ac_risk(lin, 4)
            && let Some(i) = self.tlb_ram(lin, 4, true)
        {
            bus.ram[i..i + 4].copy_from_slice(&v.to_le_bytes());
            return Ok(());
        }
        self.wr32_slow(bus, lin, v)
    }
    #[inline(never)]
    fn wr32_slow(&mut self, bus: &mut Bus, lin: u32, v: u32) -> R<()> {
        self.align_check(lin, 4)?;
        let u = self.user_access();
        self.lin_write32(bus, lin, v, u)
    }
    #[inline]
    pub fn rd(&mut self, bus: &mut Bus, s: usize, off: u32, sz: u8) -> R<u32> {
        match sz {
            1 => self.rd8(bus, s, off).map(|v| v as u32),
            2 => self.rd16(bus, s, off).map(|v| v as u32),
            _ => self.rd32(bus, s, off),
        }
    }
    #[inline]
    pub fn wr(&mut self, bus: &mut Bus, s: usize, off: u32, sz: u8, v: u32) -> R<()> {
        match sz {
            1 => self.wr8(bus, s, off, v as u8),
            2 => self.wr16(bus, s, off, v as u16),
            _ => self.wr32(bus, s, off, v),
        }
    }

    // ------------------------------------------------------------ instruction fetch
    #[inline(always)]
    pub(crate) fn fetch8(&mut self, bus: &mut Bus) -> R<u8> {
        let eip = self.eip;
        let cs = &self.seg[CS];
        let lin = cs.base.wrapping_add(eip);
        if eip <= cs.limit && lin >> 12 == self.fetch_page {
            self.eip = eip.wrapping_add(1);
            return Ok(bus.ram[self.fetch_base + (lin & 0xFFF) as usize]);
        }
        self.fetch8_slow(bus)
    }
    #[inline(never)]
    fn fetch8_slow(&mut self, bus: &mut Bus) -> R<u8> {
        let eip = self.eip;
        let cs = &self.seg[CS];
        if eip > cs.limit {
            return Err(gp(0));
        }
        let lin = cs.base.wrapping_add(eip);
        self.eip = eip.wrapping_add(1);
        if lin >> 12 == self.fetch_page {
            return Ok(bus.ram[self.fetch_base + (lin & 0xFFF) as usize]);
        }
        let u = self.user_access();
        let p = self.translate(bus, lin, false, u)?;
        if bus.is_ram_page(p & !0xFFF) && !self.trace {
            self.fetch_page = lin >> 12;
            self.fetch_base = (p & !0xFFF) as usize;
            return Ok(bus.ram[p as usize]);
        }
        Ok(bus.read_phys8(p))
    }
    #[inline(always)]
    pub(crate) fn fetch16(&mut self, bus: &mut Bus) -> R<u16> {
        let eip = self.eip;
        let cs = &self.seg[CS];
        let lin = cs.base.wrapping_add(eip);
        if eip < cs.limit && lin >> 12 == self.fetch_page && lin & 0xFFF != 0xFFF {
            self.eip = eip.wrapping_add(2);
            let i = self.fetch_base + (lin & 0xFFF) as usize;
            return Ok(u16::from_le_bytes([bus.ram[i], bus.ram[i + 1]]));
        }
        let a = self.fetch8(bus)? as u16;
        let b = self.fetch8(bus)? as u16;
        Ok(a | b << 8)
    }
    #[inline(always)]
    pub(crate) fn fetch32(&mut self, bus: &mut Bus) -> R<u32> {
        let eip = self.eip;
        let cs = &self.seg[CS];
        let lin = cs.base.wrapping_add(eip);
        if eip < cs.limit.wrapping_sub(2)
            && cs.limit >= 3
            && lin >> 12 == self.fetch_page
            && lin & 0xFFF <= 0xFFC
        {
            self.eip = eip.wrapping_add(4);
            let i = self.fetch_base + (lin & 0xFFF) as usize;
            return Ok(u32::from_le_bytes([
                bus.ram[i],
                bus.ram[i + 1],
                bus.ram[i + 2],
                bus.ram[i + 3],
            ]));
        }
        let a = self.fetch16(bus)? as u32;
        let b = self.fetch16(bus)? as u32;
        Ok(a | b << 16)
    }
    #[inline(always)]
    pub(crate) fn fetch_sz(&mut self, bus: &mut Bus, sz: u8) -> R<u32> {
        match sz {
            1 => self.fetch8(bus).map(|v| v as u32),
            2 => self.fetch16(bus).map(|v| v as u32),
            _ => self.fetch32(bus),
        }
    }

    // ------------------------------------------------------------ stack
    #[inline]
    pub fn stack32(&self) -> bool {
        self.seg[SS].big()
    }
    #[inline]
    pub fn sp(&self) -> u32 {
        if self.stack32() {
            self.r[ESP]
        } else {
            self.r[ESP] & 0xFFFF
        }
    }
    #[inline]
    pub fn set_sp(&mut self, v: u32) {
        if self.stack32() {
            self.r[ESP] = v
        } else {
            self.r[ESP] = (self.r[ESP] & 0xFFFF_0000) | (v & 0xFFFF)
        }
    }
    pub fn push16(&mut self, bus: &mut Bus, v: u16) -> R<()> {
        let sp = self.sp().wrapping_sub(2);
        let sp = if self.stack32() { sp } else { sp & 0xFFFF };
        self.wr16(bus, SS, sp, v)?;
        self.set_sp(sp);
        Ok(())
    }
    pub fn push32(&mut self, bus: &mut Bus, v: u32) -> R<()> {
        let sp = self.sp().wrapping_sub(4);
        let sp = if self.stack32() { sp } else { sp & 0xFFFF };
        self.wr32(bus, SS, sp, v)?;
        self.set_sp(sp);
        Ok(())
    }
    #[inline]
    pub fn push(&mut self, bus: &mut Bus, v: u32) -> R<()> {
        if self.o32 {
            self.push32(bus, v)
        } else {
            self.push16(bus, v as u16)
        }
    }
    pub fn pop16(&mut self, bus: &mut Bus) -> R<u16> {
        let sp = self.sp();
        let v = self.rd16(bus, SS, sp)?;
        self.set_sp(sp.wrapping_add(2));
        Ok(v)
    }
    pub fn pop32(&mut self, bus: &mut Bus) -> R<u32> {
        let sp = self.sp();
        let v = self.rd32(bus, SS, sp)?;
        self.set_sp(sp.wrapping_add(4));
        Ok(v)
    }
    #[inline]
    pub fn pop(&mut self, bus: &mut Bus) -> R<u32> {
        if self.o32 {
            self.pop32(bus)
        } else {
            self.pop16(bus).map(|v| v as u32)
        }
    }

    // ------------------------------------------------------------ main loop entry
    #[inline]
    pub fn irq_allowed(&self) -> bool {
        self.eflags & IF != 0 && !self.inhibit
    }

    /// Execute instructions until `limit` cycles, an event other than
    /// [`Step::Ok`], or a device asking for attention.
    pub fn run_slice(&mut self, bus: &mut Bus, limit: u64) -> Step {
        loop {
            let s = self.step(bus);
            if s != Step::Ok || self.cycles >= limit || bus.dev.int_dirty || bus.dev.reset_request {
                return s;
            }
        }
    }

    /// Execute one instruction (or a slice of a REP string instruction).
    #[inline(always)]
    pub fn step(&mut self, bus: &mut Bus) -> Step {
        if self.halted {
            return Step::Halted;
        }
        self.eip_start = self.eip;
        self.esp_start = self.r[ESP];
        self.inhibit = false;
        let tf = self.eflags & TF != 0;
        let r = self.exec(bus);
        self.icount += 1;
        match r {
            Ok(()) => {
                self.eflags &= !RF;
                if let Some(n) = self.trap_pending.take() {
                    return Step::Trap(n);
                }
                if tf && !self.inhibit_tf() {
                    self.dr[6] |= 0x4000;
                    if self.raise(bus, 1, None, false).is_err() {
                        return Step::Shutdown;
                    }
                }
                if self.halted { Step::Halted } else { Step::Ok }
            }
            Err(f) => {
                self.trap_pending = None;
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

    fn inhibit_tf(&self) -> bool {
        false
    }

    /// Deliver a processor exception with double/triple fault handling.
    /// Returns false on shutdown.
    pub fn exception(&mut self, bus: &mut Bus, f: Fault) -> bool {
        let contributory = |v: u8| matches!(v, 0 | 10 | 11 | 12 | 13);
        let mut f = f;
        loop {
            if self.in_fault >= 3 {
                self.in_fault = 0;
                return false;
            }
            self.in_fault += 1;
            if self.log_faults {
                eprintln!(
                    "fault {:?} at {:04X}:{:08X} cpl {}",
                    f, self.seg[CS].sel, self.eip_start, self.cpl
                );
            }
            let prev = self.cur_fault;
            self.cur_fault = Some(f.vector);
            let r = self.raise(bus, f.vector, f.error, false);
            match r {
                Ok(()) => {
                    self.in_fault = 0;
                    self.cur_fault = None;
                    let _ = prev;
                    return true;
                }
                Err(f2) => {
                    // fault while delivering f
                    if f.vector == 8 {
                        self.in_fault = 0;
                        self.cur_fault = None;
                        return false;
                    }
                    let df = (contributory(f.vector) && contributory(f2.vector))
                        || (f.vector == 14 && (contributory(f2.vector) || f2.vector == 14));
                    f = if df {
                        Fault {
                            vector: 8,
                            error: Some(0),
                        }
                    } else {
                        f2
                    };
                    self.eip = self.eip_start;
                }
            }
        }
    }
}
