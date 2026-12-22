//! Runs the x87 transcendental instructions through the CPU decoder (real
//! mode, flat test bus) and compares the results with reference values that
//! were computed with 90-digit decimal arithmetic (tests/data/trans_vectors.txt).
//! A real 486 is accurate to within one unit in the last place for these
//! instructions; we require the same.

use pc5x86::bus::Bus;
use pc5x86::cpu::Cpu;

fn parse(s: &str) -> [u8; 10] {
    let p: Vec<&str> = s.split(':').collect();
    let sign = p[0] == "1";
    let exp = u16::from_str_radix(p[1], 16).unwrap() | if sign { 0x8000 } else { 0 };
    let man = u64::from_str_radix(p[2], 16).unwrap();
    let mut b = [0u8; 10];
    b[..8].copy_from_slice(&man.to_le_bytes());
    b[8..].copy_from_slice(&exp.to_le_bytes());
    b
}

/// Distance in ulps between two finite extended values of the same sign.
fn ulps(a: [u8; 10], b: [u8; 10]) -> u128 {
    let key = |v: [u8; 10]| -> (bool, i128) {
        let man = u64::from_le_bytes(v[..8].try_into().unwrap()) as i128;
        let se = u16::from_le_bytes([v[8], v[9]]);
        (
            se & 0x8000 != 0,
            ((se & 0x7FFF) as i128) << 63 | (man & 0x7FFF_FFFF_FFFF_FFFF),
        )
    };
    let (sa, ka) = key(a);
    let (sb, kb) = key(b);
    let va = if sa { -ka } else { ka };
    let vb = if sb { -kb } else { kb };
    (va - vb).unsigned_abs()
}

fn run(op: &str, x: [u8; 10], y: Option<[u8; 10]>) -> [u8; 10] {
    let mut bus = Bus::new_flat();
    // reset vector: JMP FAR 0000:1000
    let jmp = [0xEA, 0x00, 0x10, 0x00, 0x00];
    bus.ram[0xFFFF0..0xFFFF5].copy_from_slice(&jmp);
    bus.sysrom[0x1FFF0..0x1FFF5].copy_from_slice(&jmp);
    bus.ram[0x2000..0x200A].copy_from_slice(&x);
    let mut code = vec![0xDB, 0xE3]; // FNINIT
    if let Some(y) = y {
        bus.ram[0x2010..0x201A].copy_from_slice(&y);
        code.extend([0xDB, 0x2E, 0x10, 0x20]); // FLD TBYTE [2010h]
    }
    code.extend([0xDB, 0x2E, 0x00, 0x20]); // FLD TBYTE [2000h]
    code.extend(match op {
        "fsin" => [0xD9, 0xFE],
        "fcos" => [0xD9, 0xFF],
        "fptan" => [0xD9, 0xF2],
        "fpatan" => [0xD9, 0xF3],
        "f2xm1" => [0xD9, 0xF0],
        "fyl2x" => [0xD9, 0xF1],
        "fyl2xp1" => [0xD9, 0xF9],
        "fscale" => [0xD9, 0xFD],
        "fprem" => [0xD9, 0xF8],
        "fadd" => [0xD8, 0xC1],
        _ => panic!("unknown op {op}"),
    });
    if op == "fptan" {
        code.extend([0xDD, 0xD8]); // FSTP ST(0): drop the pushed 1.0
    }
    code.extend([0xDB, 0x3E, 0x20, 0x20, 0xF4]); // FSTP TBYTE [2020h]; HLT
    bus.ram[0x1000..0x1000 + code.len()].copy_from_slice(&code);
    let mut cpu = Cpu::new();
    for _ in 0..100 {
        cpu.step(&mut bus);
        if cpu.halted {
            break;
        }
    }
    assert!(cpu.halted, "{op}: did not reach HLT");
    bus.ram[0x2020..0x202A].try_into().unwrap()
}

#[test]
fn transcendental_vectors() {
    let data = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/trans_vectors.txt"
    ))
    .unwrap();
    let (mut n, mut exact, mut bad) = (0, 0, 0);
    for line in data.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let x = parse(f[1]);
        let y = if f[2] == "-" { None } else { Some(parse(f[2])) };
        let want = parse(f[3]);
        let got = run(f[0], x, y);
        n += 1;
        let d = ulps(got, want);
        if d == 0 {
            exact += 1;
        } else if d > 1 {
            bad += 1;
            if bad <= 400 {
                eprintln!("{line}\n   got {:02X?} ({d} ulp)", got);
            }
        }
    }
    eprintln!("{n} vectors: {exact} exact, {bad} off by more than 1 ulp");
    assert_eq!(bad, 0);
}

fn ext(v: f64) -> [u8; 10] {
    let mut fl = 0;
    let f = pc5x86::cpu::f80::F80::from_f64_bits(v.to_bits(), &mut fl);
    let mut b = [0u8; 10];
    b[..8].copy_from_slice(&f.man.to_le_bytes());
    let se = f.exp | if f.sign { 0x8000 } else { 0 };
    b[8..].copy_from_slice(&se.to_le_bytes());
    b
}

/// Results that copy or rescale an operand (adding zero, FSCALE, FPREM)
/// must keep the right exponent.
#[test]
fn exponent_preserving_ops() {
    for (op, x, y, want) in [
        ("fadd", 3170.0, 0.0, 3170.0),
        ("fadd", 0.0, -2.5, -2.5),
        ("fadd", 327680.0, 0.0, 327680.0),
        ("fscale", 1.5, 3.0, 12.0),
        ("fscale", 3.0, -2.0, 0.75),
        ("fprem", 7.0, 3.0, 1.0),
        ("fprem", 10.5, 4.0, 2.5),
        ("fprem", -100.0, 7.0, -2.0),
    ] {
        assert_eq!(run(op, ext(x), Some(ext(y))), ext(want), "{op} {x} {y}");
    }
}
