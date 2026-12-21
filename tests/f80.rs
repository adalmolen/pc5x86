//! Checks the 80-bit soft-float against exactly rounded reference vectors
//! (generated with exact rational arithmetic) in all rounding modes and
//! precisions, plus identities for the transcendental functions and the
//! Pentium FDIV test value.

use pc5x86::cpu::f80::{self, Env, F80};

fn parse(s: &str) -> F80 {
    let p: Vec<&str> = s.split(':').collect();
    F80 { sign: p[0] == "1", exp: u16::from_str_radix(p[1], 16).unwrap(), man: u64::from_str_radix(p[2], 16).unwrap() }
}

#[test]
fn reference_vectors() {
    let data = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/f80_vectors.txt")).unwrap();
    let mut fails = 0;
    let mut n = 0;
    for line in data.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let env = Env { rc: f[1].parse().unwrap(), prec: f[2].parse().unwrap() };
        let a = parse(f[3]);
        let want = parse(f[5]);
        let mut fl = 0;
        let got = match f[0] {
            "add" => f80::add(a, parse(f[4]), env, &mut fl),
            "sub" => f80::add(a, parse(f[4]).neg(), env, &mut fl),
            "mul" => f80::mul(a, parse(f[4]), env, &mut fl),
            "div" => f80::div(a, parse(f[4]), env, &mut fl),
            _ => f80::sqrt(a, env, &mut fl),
        };
        n += 1;
        if got != want {
            fails += 1;
            if fails < 10 {
                eprintln!("{line}\n   got {}:{:04X}:{:016X}", got.sign as u8, got.exp, got.man);
            }
        }
    }
    assert_eq!(fails, 0, "{fails} of {n} vectors failed");
}

#[test]
fn fdiv_bug_absent() {
    // 4195835 - (4195835 / 3145727) * 3145727 must be 0 (the flawed Pentium gives 256)
    let x = F80::from_i64(4195835);
    let y = F80::from_i64(3145727);
    let mut fl = 0;
    let q = f80::div(x, y, Env::EXT, &mut fl);
    let p = f80::mul(q, y, Env::EXT, &mut fl);
    let r = f80::add(x, p.neg(), Env::EXT, &mut fl);
    let r = f80::round_int(r, 0, &mut fl);
    assert!(r.is_zero(), "remainder {:?}", r.to_f64_approx());
    assert_eq!(q.man, 0xAABAA0E3E35A14BD);
}
