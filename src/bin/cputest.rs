//! Runs the SingleStepTests 80386 (and 80286) real mode test suites in the
//! MOO format (decompressed) against the CPU core.
//! usage: cputest [--verbose] [--max N] [--revoked FILE] FILE_OR_DIR...

use pc5x86::bus::Bus;
use pc5x86::cpu::*;
use std::collections::HashSet;

#[derive(Clone, Default)]
struct Regs {
    mask: u32,
    v: [u32; 20],
}

struct Test {
    name: String,
    init: (Regs, Vec<(u32, u8)>),
    fina: (Regs, Vec<(u32, u8)>),
    rmsk: Option<Regs>,
    hash: String,
    excp: Option<(u8, u32)>,
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn chunks(b: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut v = Vec::new();
    let mut o = 0;
    while o + 8 <= b.len() {
        let id = &b[o..o + 4];
        let len = u32le(b, o + 4) as usize;
        let end = (o + 8 + len).min(b.len());
        v.push((id, &b[o + 8..end]));
        o = end;
    }
    v
}

/// 16-bit REGS order: ax bx cx dx cs ss ds es sp bp si di ip flags
/// mapped onto the RG32 order: cr0 cr3 eax ebx ecx edx esi edi ebp esp cs ds es fs gs ss eip eflags dr6 dr7
const R16_TO_32: [usize; 14] = [2, 3, 4, 5, 10, 15, 11, 12, 9, 8, 6, 7, 16, 17];

fn parse_regs16(b: &[u8]) -> Regs {
    let mask = u16::from_le_bytes([b[0], b[1]]) as u32;
    let mut r = Regs::default();
    let mut o = 2;
    for i in 0..14 {
        if mask & (1 << i) != 0 {
            let j = R16_TO_32[i];
            r.v[j] = u16::from_le_bytes([b[o], b[o + 1]]) as u32;
            r.mask |= 1 << j;
            o += 2;
        }
    }
    r
}

fn parse_regs32(b: &[u8]) -> Regs {
    let mask = u32le(b, 0);
    let mut r = Regs {
        mask,
        ..Default::default()
    };
    let mut o = 4;
    for i in 0..20 {
        if mask & (1 << i) != 0 {
            r.v[i] = u32le(b, o);
            o += 4;
        }
    }
    r
}

fn parse_state(b: &[u8]) -> (Regs, Vec<(u32, u8)>, Option<Regs>) {
    let mut regs = Regs::default();
    let mut ram = Vec::new();
    let mut rmsk = None;
    for (id, d) in chunks(b) {
        match id {
            b"REGS" => regs = parse_regs16(d),
            b"RG32" => regs = parse_regs32(d),
            b"RMSK" => rmsk = Some(parse_regs16(d)),
            b"RM32" => rmsk = Some(parse_regs32(d)),
            b"RAM " => {
                let n = u32le(d, 0) as usize;
                for i in 0..n {
                    let o = 4 + i * 5;
                    ram.push((u32le(d, o), d[o + 4]));
                }
            }
            _ => {}
        }
    }
    (regs, ram, rmsk)
}

fn parse_file(data: &[u8]) -> (Vec<Test>, Option<Regs>, bool) {
    let mut tests = Vec::new();
    let mut top_mask = None;
    let mut is386 = false;
    for (id, d) in chunks(data) {
        match id {
            b"MOO " => {
                if d.len() >= 12 && &d[8..12] == b"386E" {
                    is386 = true;
                }
            }
            b"RMSK" => top_mask = Some(parse_regs16(d)),
            b"RM32" => top_mask = Some(parse_regs32(d)),
            b"TEST" => {
                let mut t = Test {
                    name: String::new(),
                    init: (Regs::default(), vec![]),
                    fina: (Regs::default(), vec![]),
                    rmsk: None,
                    hash: String::new(),
                    excp: None,
                };
                for (sid, sd) in chunks(&d[4..]) {
                    match sid {
                        b"NAME" => {
                            let n = u32le(sd, 0) as usize;
                            t.name = String::from_utf8_lossy(&sd[4..4 + n]).into();
                        }
                        b"INIT" => {
                            let (r, m, _) = parse_state(sd);
                            t.init = (r, m);
                        }
                        b"FINA" => {
                            let (r, m, k) = parse_state(sd);
                            t.fina = (r, m);
                            t.rmsk = k;
                        }
                        b"HASH" => t.hash = sd.iter().map(|b| format!("{b:02x}")).collect(),
                        b"EXCP" => t.excp = Some((sd[0], u32le(sd, 1))),
                        _ => {}
                    }
                }
                tests.push(t);
            }
            _ => {}
        }
    }
    (tests, top_mask, is386)
}

const NAMES: [&str; 20] = [
    "cr0", "cr3", "eax", "ebx", "ecx", "edx", "esi", "edi", "ebp", "esp", "cs", "ds", "es", "fs",
    "gs", "ss", "eip", "eflags", "dr6", "dr7",
];

fn get(cpu: &Cpu, i: usize) -> u32 {
    match i {
        0 => cpu.cr0,
        1 => cpu.cr3,
        2 => cpu.r[EAX],
        3 => cpu.r[EBX],
        4 => cpu.r[ECX],
        5 => cpu.r[EDX],
        6 => cpu.r[ESI],
        7 => cpu.r[EDI],
        8 => cpu.r[EBP],
        9 => cpu.r[ESP],
        10 => cpu.seg[CS].sel as u32,
        11 => cpu.seg[DS].sel as u32,
        12 => cpu.seg[ES].sel as u32,
        13 => cpu.seg[FS].sel as u32,
        14 => cpu.seg[GS].sel as u32,
        15 => cpu.seg[SS].sel as u32,
        16 => cpu.eip,
        17 => cpu.eflags,
        18 => cpu.dr[6],
        _ => cpu.dr[7],
    }
}

/// Flags that Intel documents as undefined for the instruction tested in a
/// file (these differ between the 386 and the 486 and are not compared).
fn undefined_flags(fname: &str) -> u32 {
    let mut n = fname.trim_end_matches(".MOO");
    loop {
        if let Some(r) = n.strip_prefix("66").or_else(|| n.strip_prefix("67")) {
            n = r;
        } else {
            break;
        }
    }
    const O: u32 = 0x800;
    const S: u32 = 0x80;
    const Z: u32 = 0x40;
    const A: u32 = 0x10;
    const P: u32 = 0x4;
    const C: u32 = 0x1;
    match n {
        "0FBC" | "0FBD" => C | O | S | A | P,
        "0FA3" | "0FAB" | "0FB3" | "0FBB" | "0FBA.4" | "0FBA.5" | "0FBA.6" | "0FBA.7" => {
            O | S | A | P
        }
        "0FAF" | "69" | "6B" | "F6.4" | "F6.5" | "F7.4" | "F7.5" => S | Z | A | P,
        "F6.6" | "F6.7" | "F7.6" | "F7.7" => O | S | Z | A | P | C,
        "0FA4" | "0FA5" | "0FAC" | "0FAD" => O | A,
        "37" | "3F" => O | S | Z | P,
        "27" | "2F" => O,
        "D4" | "D5" => O | A | C,
        _ if n.starts_with("C0.")
            || n.starts_with("C1.")
            || n.starts_with("D2.")
            || n.starts_with("D3.") =>
        {
            O | A
        }
        _ if n.starts_with("D0.") || n.starts_with("D1.") => A,
        _ => 0,
    }
}

fn big_shift(fname: &str, name: &str, r: &Regs) -> bool {
    let n = fname.trim_start_matches("67").trim_start_matches("66");
    if !(n.starts_with("C0.")
        || n.starts_with("C1.")
        || n.starts_with("D2.")
        || n.starts_with("D3."))
    {
        return false;
    }
    let sub: u32 = n[3..4].parse().unwrap_or(0);
    if sub < 4 {
        return false;
    }
    let bits = if n.starts_with("C0") || n.starts_with("D2") {
        8
    } else if fname.contains("66") {
        32
    } else {
        16
    };
    let c = if name.ends_with(",cl") {
        r.v[4] & 0x1F
    } else {
        u32::from_str_radix(
            name.rsplit(',').next().unwrap_or("0").trim_end_matches('h'),
            16,
        )
        .unwrap_or(0)
            & 0x1F
    };
    c >= bits
}

/// Tests whose result is architecturally undefined (skipped).
fn undefined_result(fname: &str, name: &str) -> bool {
    // SHLD/SHRD with a 16-bit operand and a count above 16
    let n = fname.trim_end_matches(".MOO");
    let shxd16 = matches!(
        n,
        "0FA4" | "0FA5" | "0FAC" | "0FAD" | "670FA4" | "670FA5" | "670FAC" | "670FAD"
    );
    shxd16 && (name.contains(",cl") || name.split(',').next_back().is_some())
}

fn main() {
    let mut verbose = false;
    let mut max_fail_print = 5usize;
    let mut revoked: HashSet<String> = HashSet::new();
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--verbose" | "-v" => verbose = true,
            "--max" => max_fail_print = args.next().and_then(|v| v.parse().ok()).unwrap_or(5),
            "--revoked" => {
                if let Some(p) = args.next()
                    && let Ok(s) = std::fs::read_to_string(p)
                {
                    for l in s.lines() {
                        let l = l.trim();
                        if !l.is_empty() && !l.starts_with('#') {
                            revoked.insert(l.to_lowercase());
                        }
                    }
                }
            }
            _ => {
                let p = std::path::Path::new(&a);
                if p.is_dir() {
                    let mut v: Vec<_> = std::fs::read_dir(p)
                        .unwrap()
                        .flatten()
                        .map(|e| e.path())
                        .collect();
                    v.sort();
                    files.extend(v);
                } else {
                    files.push(p.to_path_buf());
                }
            }
        }
    }
    let mut bus = Bus::new_flat();
    let mut total = 0usize;
    let mut passed = 0usize;
    let mut per_file = Vec::new();
    for f in &files {
        let Ok(data) = std::fs::read(f) else { continue };
        let (tests, top, is386) = parse_file(&data);
        let fname = f.file_name().unwrap().to_string_lossy().to_string();
        let mut fpass = 0;
        let mut fn_ = 0;
        let mut printed = 0;
        let undef = undefined_flags(&fname);
        for t in &tests {
            if revoked.contains(&t.hash) {
                continue;
            }
            // 286 behaviour that differs on a 486 by design: LOCK on any
            // instruction, no FPU (ESC), no FS/GS
            if !is386
                && (t.name.starts_with("lock")
                    || fname.starts_with('D')
                        && matches!(
                            &fname[..2],
                            "D8" | "D9" | "DA" | "DB" | "DC" | "DD" | "DE" | "DF"
                        )
                    || t.name.contains("fs")
                    || t.name.contains("gs"))
            {
                continue;
            }
            fn_ += 1;
            let mut cpu = Cpu::new();
            let r = &t.init.0;
            cpu.cr0 = if is386 { r.v[0] } else { 0x7FFF_FFF0 & !0x10 };
            cpu.cr0 &= !CR0_PG;
            cpu.cr0_changed();
            cpu.cr3 = r.v[1];
            cpu.r = [
                r.v[2], r.v[4], r.v[5], r.v[3], r.v[9], r.v[8], r.v[6], r.v[7],
            ];
            for (s, j) in [(CS, 10), (DS, 11), (ES, 12), (FS, 13), (GS, 14), (SS, 15)] {
                cpu.seg[s] = Seg::real(r.v[j] as u16);
            }
            cpu.eip = r.v[16];
            cpu.eflags = r.v[17] | 2;
            if !is386 {
                cpu.eflags &= 0xFFFF;
            }
            cpu.dr[6] = r.v[18];
            cpu.dr[7] = r.v[19];
            for &(a, v) in &t.init.1 {
                bus.ram[a as usize & 0xFF_FFFF] = v;
            }
            cpu.flush_tlb();
            for _ in 0..4 {
                let s = cpu.step(&mut bus);
                if cpu.halted || s == Step::Shutdown {
                    break;
                }
            }
            // compare
            let mut ok = true;
            let shx_cnt = if undefined_result(&fname, &t.name) {
                // count is the last operand (imm8) or CL
                let c = if t.name.ends_with(",cl") {
                    r.v[4] & 0x1F
                } else {
                    u32::from_str_radix(
                        t.name
                            .rsplit(',')
                            .next()
                            .unwrap_or("0")
                            .trim_end_matches('h'),
                        16,
                    )
                    .unwrap_or(0)
                        & 0x1F
                };
                c
            } else {
                0
            };
            if shx_cnt > 16 {
                for &(a, _) in t.init.1.iter().chain(t.fina.1.iter()) {
                    bus.ram[a as usize & 0xFF_FFFF] = 0;
                }
                fn_ -= 1;
                continue;
            }
            let mut msg = String::new();
            let fr = &t.fina.0;
            for i in 0..20 {
                let expected = if fr.mask & (1 << i) != 0 {
                    fr.v[i]
                } else if r.mask & (1 << i) != 0 {
                    r.v[i]
                } else {
                    continue;
                };
                let mut m = 0xFFFF_FFFFu32;
                if let Some(k) = &top
                    && k.mask & (1 << i) != 0
                {
                    m &= k.v[i];
                }
                if let Some(k) = &t.rmsk
                    && k.mask & (1 << i) != 0
                {
                    m &= k.v[i];
                }
                let mut got = get(&cpu, i);
                if !is386 {
                    got &= 0xFFFF;
                }
                let exp = if i == 17 && !is386 {
                    expected & 0xFFFF
                } else {
                    expected
                };
                if i == 17 {
                    // RF, AC and the bits the 386 does not have
                    m &= 0x0000_FFFF & !undef;
                    if !is386 {
                        // the 286 forces IOPL/NT to 0 in real mode
                        m &= 0x0FFF;
                    }
                    // shift counts beyond the operand size leave CF undefined
                    if big_shift(&fname, &t.name, r) {
                        m &= !1;
                    }
                }
                if (got ^ exp) & m != 0 {
                    ok = false;
                    msg += &format!(" {}={:08X} want {:08X}", NAMES[i], got, exp);
                }
            }
            for &(a, v) in &t.fina.1 {
                let g = bus.ram[a as usize & 0xFF_FFFF];
                if g != v && !(fname.ends_with("669C.MOO") && (g ^ v) & !0x24 == 0) {
                    // flags image on the stack after an exception may hold undefined bits
                    if let Some((_, fa)) = t.excp
                        && (a == fa || a == fa + 1)
                    {
                        continue;
                    }
                    ok = false;
                    msg += &format!(" [{a:06X}]={g:02X} want {v:02X}");
                }
            }
            // clean RAM for the next test
            for &(a, _) in t.init.1.iter().chain(t.fina.1.iter()) {
                bus.ram[a as usize & 0xFF_FFFF] = 0;
            }
            if ok {
                fpass += 1;
            } else if verbose && printed < max_fail_print {
                printed += 1;
                let exc = t.excp.map(|e| format!(" exc {}", e.0)).unwrap_or_default();
                println!(
                    "FAIL {} {} ({}){}:{}",
                    fname,
                    t.name,
                    &t.hash[..8],
                    exc,
                    msg
                );
                if std::env::var_os("DUMP").is_some() {
                    let mut l = String::from("   init:");
                    for i in 0..20 {
                        l += &format!(" {}={:X}", NAMES[i], r.v[i]);
                    }
                    println!("{l}");
                    let mut ram: Vec<_> = t.init.1.clone();
                    ram.sort();
                    println!(
                        "   ram: {}",
                        ram.iter()
                            .map(|(a, v)| format!("{a:X}:{v:02X}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                }
            }
        }
        total += fn_;
        passed += fpass;
        per_file.push((fname, fpass, fn_));
    }
    for (f, p, n) in &per_file {
        if p != n {
            println!("{f}: {p}/{n}");
        }
    }
    println!(
        "total {passed}/{total} = {:.3}%",
        100.0 * passed as f64 / total.max(1) as f64
    );
}
