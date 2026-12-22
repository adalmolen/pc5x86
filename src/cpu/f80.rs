//! 80-bit extended precision floating point arithmetic (IEEE 754 binary
//! "double extended" as used by the x87), written from scratch with
//! integer operations only. Supports all rounding modes and precision
//! control and reports the x87 exception flags.

/// x87 status word exception bits.
pub const IE: u16 = 0x01;
pub const DE: u16 = 0x02;
pub const ZE: u16 = 0x04;
pub const OE: u16 = 0x08;
pub const UE: u16 = 0x10;
pub const PE: u16 = 0x20;
/// C1: result was rounded up (reported together with PE)
pub const C1_UP: u16 = 0x200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct F80 {
    pub sign: bool,
    /// biased exponent (15 bits)
    pub exp: u16,
    /// significand with explicit integer bit
    pub man: u64,
}

pub const BIAS: i32 = 16383;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Zero,
    Denormal,
    Normal,
    Inf,
    QNan,
    SNan,
    /// unnormals, pseudo-NaN, pseudo-infinity: invalid operands on the 486
    Unsupported,
}

/// Rounding environment.
#[derive(Clone, Copy, Debug)]
pub struct Env {
    /// 0 nearest, 1 down, 2 up, 3 chop
    pub rc: u8,
    /// precision in bits: 24, 53 or 64
    pub prec: u32,
}

impl Env {
    pub const EXT: Env = Env { rc: 0, prec: 64 };
}

/// Unpacked finite non-zero value: man * 2^(exp - 63), man normalised.
#[derive(Clone, Copy, Debug)]
pub struct Unp {
    pub sign: bool,
    pub exp: i32,
    pub man: u64,
}

impl F80 {
    pub const ZERO: F80 = F80 {
        sign: false,
        exp: 0,
        man: 0,
    };
    pub const ONE: F80 = F80 {
        sign: false,
        exp: 0x3FFF,
        man: 0x8000_0000_0000_0000,
    };
    pub const INDEFINITE: F80 = F80 {
        sign: true,
        exp: 0x7FFF,
        man: 0xC000_0000_0000_0000,
    };
    pub const INF: F80 = F80 {
        sign: false,
        exp: 0x7FFF,
        man: 0x8000_0000_0000_0000,
    };

    pub fn from_bytes(b: &[u8]) -> F80 {
        let mut m = [0u8; 8];
        m.copy_from_slice(&b[0..8]);
        let se = u16::from_le_bytes([b[8], b[9]]);
        F80 {
            sign: se & 0x8000 != 0,
            exp: se & 0x7FFF,
            man: u64::from_le_bytes(m),
        }
    }
    pub fn to_bytes(self) -> [u8; 10] {
        let mut b = [0u8; 10];
        b[0..8].copy_from_slice(&self.man.to_le_bytes());
        let se = self.exp | if self.sign { 0x8000 } else { 0 };
        b[8..10].copy_from_slice(&se.to_le_bytes());
        b
    }

    pub fn class(self) -> Class {
        let int = self.man >> 63 != 0;
        match self.exp {
            0 => {
                if self.man == 0 {
                    Class::Zero
                } else {
                    Class::Denormal
                }
            }
            0x7FFF => {
                if !int {
                    Class::Unsupported
                } else if self.man << 1 == 0 {
                    Class::Inf
                } else if self.man & 0x4000_0000_0000_0000 != 0 {
                    Class::QNan
                } else {
                    Class::SNan
                }
            }
            _ => {
                if int {
                    Class::Normal
                } else {
                    Class::Unsupported
                }
            }
        }
    }
    pub fn is_nan(self) -> bool {
        matches!(self.class(), Class::QNan | Class::SNan)
    }
    pub fn is_zero(self) -> bool {
        self.exp == 0 && self.man == 0
    }
    pub fn neg(self) -> F80 {
        F80 {
            sign: !self.sign,
            ..self
        }
    }
    pub fn abs(self) -> F80 {
        F80 {
            sign: false,
            ..self
        }
    }
    pub fn zero(sign: bool) -> F80 {
        F80 {
            sign,
            exp: 0,
            man: 0,
        }
    }
    pub fn inf(sign: bool) -> F80 {
        F80 { sign, ..F80::INF }
    }
    pub fn quiet(self) -> F80 {
        F80 {
            man: self.man | 0x4000_0000_0000_0000,
            ..self
        }
    }

    /// Unpack a finite non-zero value (normal or denormal).
    pub fn unpack(self) -> Unp {
        if self.exp == 0 {
            // denormal (or pseudo-denormal): value = man * 2^(1-BIAS-63)
            let lz = self.man.leading_zeros() as i32;
            Unp {
                sign: self.sign,
                exp: 1 - BIAS - lz,
                man: self.man << lz,
            }
        } else {
            Unp {
                sign: self.sign,
                exp: self.exp as i32 - BIAS,
                man: self.man,
            }
        }
    }

    /// Exact conversion of an i64.
    pub fn from_i64(v: i64) -> F80 {
        if v == 0 {
            return F80::ZERO;
        }
        let sign = v < 0;
        let m = v.unsigned_abs();
        let lz = m.leading_zeros();
        F80 {
            sign,
            exp: (BIAS + 63 - lz as i32) as u16,
            man: m << lz,
        }
    }

    pub fn from_f64_bits(b: u64, flags: &mut u16) -> F80 {
        let sign = b >> 63 != 0;
        let e = ((b >> 52) & 0x7FF) as i32;
        let f = b & 0x000F_FFFF_FFFF_FFFF;
        if e == 0x7FF {
            if f == 0 {
                return F80::inf(sign);
            }
            if f & (1 << 51) == 0 {
                *flags |= IE;
            }
            return F80 {
                sign,
                exp: 0x7FFF,
                man: 0xC000_0000_0000_0000 | (f << 11),
            };
        }
        if e == 0 {
            if f == 0 {
                return F80::zero(sign);
            }
            *flags |= DE;
            let lz = f.leading_zeros() as i32; // >= 12
            let man = f << lz;
            let exp = -1022 - (lz - 11) + BIAS;
            return F80 {
                sign,
                exp: exp as u16,
                man,
            };
        }
        F80 {
            sign,
            exp: (e - 1023 + BIAS) as u16,
            man: (1 << 63) | (f << 11),
        }
    }

    pub fn from_f32_bits(b: u32, flags: &mut u16) -> F80 {
        let sign = b >> 31 != 0;
        let e = ((b >> 23) & 0xFF) as i32;
        let f = (b & 0x7F_FFFF) as u64;
        if e == 0xFF {
            if f == 0 {
                return F80::inf(sign);
            }
            if f & (1 << 22) == 0 {
                *flags |= IE;
            }
            return F80 {
                sign,
                exp: 0x7FFF,
                man: 0xC000_0000_0000_0000 | (f << 40),
            };
        }
        if e == 0 {
            if f == 0 {
                return F80::zero(sign);
            }
            *flags |= DE;
            let lz = f.leading_zeros() as i32; // >= 41
            let man = f << lz;
            let exp = -126 - (lz - 40) + BIAS;
            return F80 {
                sign,
                exp: exp as u16,
                man,
            };
        }
        F80 {
            sign,
            exp: (e - 127 + BIAS) as u16,
            man: (1 << 63) | (f << 40),
        }
    }

    /// Approximate value as f64 (diagnostics only).
    pub fn to_f64_approx(self) -> f64 {
        match self.class() {
            Class::Zero => {
                if self.sign {
                    -0.0
                } else {
                    0.0
                }
            }
            Class::Inf => {
                if self.sign {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }
            }
            Class::QNan | Class::SNan | Class::Unsupported => f64::NAN,
            _ => {
                let u = self.unpack();
                let v = u.man as f64 * 2f64.powi(u.exp - 63);
                if u.sign { -v } else { v }
            }
        }
    }
}

/// Round a value sig * 2^(exp - 127) (sig != 0, any normalisation) with
/// `sticky` lower bits to an F80 using the given environment.
pub fn round_pack(sign: bool, exp: i32, sig: u128, sticky: bool, env: Env, flags: &mut u16) -> F80 {
    round_to(
        sign,
        exp,
        sig,
        sticky,
        env.rc,
        env.prec,
        -BIAS + 1,
        BIAS,
        flags,
    )
    .0
}

/// General rounding to a format with `prec` significand bits and normal
/// exponent range [emin, emax] (unbiased). Returns the F80 encoding of the
/// rounded value (with the extended exponent) and whether it is tiny.
#[allow(clippy::too_many_arguments)]
pub fn round_to(
    sign: bool,
    exp: i32,
    sig: u128,
    sticky: bool,
    rc: u8,
    prec: u32,
    emin: i32,
    emax: i32,
    flags: &mut u16,
) -> (F80, bool) {
    if sig == 0 {
        if sticky {
            // only sticky bits: tiny non-zero value
            *flags |= PE | UE;
            let up = match rc {
                1 => sign,
                2 => !sign,
                _ => false,
            };
            if up {
                // smallest denormal of the target format
                let e = emin - (prec as i32 - 1);
                let r = from_unbiased(sign, e, 1 << 63);
                return (r, true);
            }
            return (F80::zero(sign), true);
        }
        return (F80::zero(sign), false);
    }
    let lz = sig.leading_zeros() as i32;
    let mut sig = sig << lz;
    let mut exp = exp - lz;
    let mut sticky = sticky;
    // denormalise below the minimum exponent
    let mut tiny = false;
    let mut p = prec as i32;
    if exp < emin {
        tiny = true;
        let sh = emin - exp;
        // reduce precision by the shift amount
        p -= sh;
        if p < 0 {
            // completely below half the smallest denormal: only sticky
            sticky = true;
            p = 0;
            sig = 0;
        }
        exp = emin;
    }
    // keep p bits of sig (top bits), round the rest
    let keep = p as u32;
    let (mut hi, guard, rest) = if keep == 0 {
        (0u128, sig >> 127 != 0, (sig << 1) != 0 || sticky)
    } else {
        let hi = sig >> (128 - keep);
        let lowbits = sig << keep;
        (hi, lowbits >> 127 != 0, (lowbits << 1) != 0 || sticky)
    };
    let inexact = guard || rest;
    let round_up = match rc {
        0 => guard && (rest || hi & 1 != 0),
        1 => inexact && sign,
        2 => inexact && !sign,
        _ => false,
    };
    if inexact {
        *flags |= PE;
        if tiny {
            *flags |= UE;
        }
    }
    if round_up {
        hi += 1;
        *flags |= C1_UP;
    }
    // hi now holds up to keep+1 bits; build the significand
    let man: u64;
    if tiny {
        // value = hi * 2^(emin - (prec-1)) ; may have become normal
        let e = emin - (prec as i32 - 1);
        if hi == 0 {
            return (F80::zero(sign), true);
        }
        let l = 127 - hi.leading_zeros() as i32;
        let m = (hi << (127 - l)) >> 64;
        let r = from_unbiased(sign, e + l, m as u64);
        return (r, tiny && inexact);
    }
    if hi >> keep != 0 {
        // carry out
        hi >>= 1;
        exp += 1;
    }
    man = (hi << (64 - keep)) as u64;
    if exp > emax {
        *flags |= OE | PE;
        let to_inf = match rc {
            0 => true,
            1 => sign,
            2 => !sign,
            _ => false,
        };
        if to_inf {
            return (F80::inf(sign), false);
        }
        // largest finite value of the target format
        let m = if prec >= 64 {
            u64::MAX
        } else {
            !((1u64 << (64 - prec)) - 1)
        };
        return (from_unbiased(sign, emax, m), false);
    }
    (from_unbiased(sign, exp, man), false)
}

/// Build an F80 from an unbiased exponent and normalised man, producing an
/// extended denormal when needed (exact, no rounding).
fn from_unbiased(sign: bool, exp: i32, man: u64) -> F80 {
    let e = exp + BIAS;
    if e >= 1 {
        if e >= 0x7FFF {
            return F80::inf(sign);
        }
        F80 {
            sign,
            exp: e as u16,
            man,
        }
    } else {
        let sh = 1 - e;
        if sh >= 64 {
            return F80::zero(sign);
        }
        F80 {
            sign,
            exp: 0,
            man: man >> sh,
        }
    }
}

pub fn add(a: F80, b: F80, env: Env, flags: &mut u16) -> F80 {
    // operands must be finite non-special here (handled by caller) except zeros
    if a.is_zero() && b.is_zero() {
        let s = if a.sign == b.sign {
            a.sign
        } else {
            env.rc == 1
        };
        return F80::zero(s);
    }
    if a.is_zero() {
        return renorm(b, env, flags);
    }
    if b.is_zero() {
        return renorm(a, env, flags);
    }
    let x = a.unpack();
    let y = b.unpack();
    let (x, y) = if x.exp > y.exp || (x.exp == y.exp && x.man >= y.man) {
        (x, y)
    } else {
        (y, x)
    };
    // 128-bit significands with the value in the top 64 bits
    let xs = (x.man as u128) << 62;
    let d = (x.exp - y.exp) as u32;
    let (ys, sticky) = if d >= 126 {
        (0u128, true)
    } else {
        let v = (y.man as u128) << 62;
        let s = v >> d;
        (s, (s << d) != v)
    };
    if x.sign == y.sign {
        let s = xs + ys;
        // value = s * 2^(x.exp - 125)
        round_pack(x.sign, x.exp + 2, s, sticky, env, flags)
    } else {
        let mut s = xs - ys;
        if sticky {
            s -= 1; // borrow from sticky
        }
        if s == 0 && !sticky {
            return F80::zero(env.rc == 1);
        }
        round_pack(x.sign, x.exp + 2, s, sticky, env, flags)
    }
}

/// Re-round a value to the current precision (used for results that are
/// copies of an operand).
pub fn renorm(a: F80, env: Env, flags: &mut u16) -> F80 {
    if a.is_zero() || a.exp == 0x7FFF {
        return a;
    }
    let u = a.unpack();
    round_pack(u.sign, u.exp, (u.man as u128) << 64, false, env, flags)
}

pub fn mul(a: F80, b: F80, env: Env, flags: &mut u16) -> F80 {
    let sign = a.sign != b.sign;
    if a.is_zero() || b.is_zero() {
        return F80::zero(sign);
    }
    let x = a.unpack();
    let y = b.unpack();
    let p = (x.man as u128) * (y.man as u128);
    // value = p * 2^(x.exp + y.exp - 126)
    round_pack(sign, x.exp + y.exp + 1, p, false, env, flags)
}

pub fn div(a: F80, b: F80, env: Env, flags: &mut u16) -> F80 {
    let sign = a.sign != b.sign;
    if a.is_zero() {
        return F80::zero(sign);
    }
    let x = a.unpack();
    let y = b.unpack();
    // q = (x.man << 64) / y.man  -> 64 or 65 bits
    let n = (x.man as u128) << 64;
    let q = n / y.man as u128;
    let r = n % y.man as u128;
    // need more quotient bits for rounding: extend by 62 bits
    let r2 = r << 62;
    let q2 = r2 / y.man as u128;
    let r3 = r2 % y.man as u128;
    let sig = (q << 62) | q2;
    // value = sig * 2^(x.exp - y.exp - 62 - 64 + 63 ... )
    // x.man/y.man = q * 2^-64 ; sig = q * 2^62 ; value = sig * 2^(x.exp - y.exp - 126)
    round_pack(sign, x.exp - y.exp + 1, sig, r3 != 0, env, flags)
}

fn isqrt128(n: u128) -> u128 {
    if n == 0 {
        return 0;
    }
    let mut x: u128 = 1u128 << ((128 - n.leading_zeros()).div_ceil(2));
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            break;
        }
        x = y;
    }
    while x * x > n {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= n {
        x += 1;
    }
    x
}

pub fn sqrt(a: F80, env: Env, flags: &mut u16) -> F80 {
    if a.is_zero() {
        return a;
    }
    let x = a.unpack();
    // a = man * 2^(E-63) = n * 2^k with k even
    let (n, k) = if x.exp & 1 != 0 {
        ((x.man as u128) << 64, x.exp - 127)
    } else {
        ((x.man as u128) << 63, x.exp - 126)
    };
    let r = isqrt128(n);
    let rem = n - r * r;
    let guard = rem > r;
    let sticky = guard || rem != 0;
    let sig = (r << 64) | if guard { 1u128 << 63 } else { 0 };
    round_pack(false, k / 2 + 63, sig, sticky, env, flags)
}

/// Compare two non-NaN values: -1, 0, 1.
pub fn cmp(a: F80, b: F80) -> i32 {
    let az = a.is_zero();
    let bz = b.is_zero();
    if az && bz {
        return 0;
    }
    let key = |v: F80| -> (bool, i128) {
        if v.is_zero() {
            return (false, 0);
        }
        if v.exp == 0x7FFF {
            return (v.sign, i128::MAX);
        }
        let u = v.unpack();
        let k = ((u.exp as i128 + 100000) << 64) | u.man as i128;
        (v.sign, k)
    };
    let (sa, ka) = key(a);
    let (sb, kb) = key(b);
    let va = if sa { -ka } else { ka };
    let vb = if sb { -kb } else { kb };
    va.cmp(&vb) as i32
}

/// Round to an integer value (in F80 format) using rounding mode rc.
pub fn round_int(a: F80, rc: u8, flags: &mut u16) -> F80 {
    if a.is_zero() || a.exp == 0x7FFF {
        return a;
    }
    let u = a.unpack();
    if u.exp >= 63 {
        return a;
    }
    let r = to_int128(a, rc, flags);
    if r == 0 {
        return F80::zero(u.sign);
    }
    let mut f = F80::from_i64(r.unsigned_abs() as i64);
    f.sign = u.sign;
    f
}

/// Convert to a 128-bit integer with rounding (saturating far outside the range).
pub fn to_int128(a: F80, rc: u8, flags: &mut u16) -> i128 {
    if a.is_zero() {
        return 0;
    }
    let u = a.unpack();
    let neg = u.sign;
    let mag: u128;
    if u.exp >= 63 {
        let sh = (u.exp - 63) as u32;
        if sh >= 63 {
            return if neg { i128::MIN } else { i128::MAX };
        }
        mag = (u.man as u128) << sh;
    } else {
        let (ip, frac, lost): (u128, u128, bool) = if u.exp >= 0 {
            let ip = (u.man >> (63 - u.exp)) as u128;
            let f = (u.man << (u.exp + 1)) as u128;
            (ip, f << 64, false)
        } else {
            let sh = (-u.exp - 1) as u32;
            let v = (u.man as u128) << 64;
            if sh >= 128 {
                (0, 0, true)
            } else {
                let f = v >> sh;
                (0, f, (f << sh) != v)
            }
        };
        let guard = frac >> 127 != 0;
        let rest = (frac << 1) != 0 || lost;
        let inexact = guard || rest;
        let up = match rc {
            0 => guard && (rest || ip & 1 != 0),
            1 => inexact && neg,
            2 => inexact && !neg,
            _ => false,
        };
        if inexact {
            *flags |= PE;
        }
        if up {
            *flags |= C1_UP;
        }
        mag = ip + up as u128;
    }
    if neg { -(mag as i128) } else { mag as i128 }
}

/// Convert to f64/f32 bit patterns with rounding.
pub fn to_float_bits(a: F80, rc: u8, double: bool, flags: &mut u16) -> u64 {
    let (prec, emin, emax, ebias, fbits) = if double {
        (53u32, -1022, 1023, 1023i32, 52u32)
    } else {
        (24, -126, 127, 127, 23)
    };
    let signbit = if double { 1u64 << 63 } else { 1u64 << 31 };
    let s = if a.sign { signbit } else { 0 };
    let expmask: u64 = if double { 0x7FF } else { 0xFF };
    match a.class() {
        Class::Zero => return s,
        Class::Inf => return s | (expmask << fbits),
        Class::QNan | Class::SNan => {
            if a.class() == Class::SNan {
                *flags |= IE;
            }
            let f = (a.man << 1) >> (64 - fbits);
            return s | (expmask << fbits) | f | (1 << (fbits - 1));
        }
        Class::Unsupported => {
            *flags |= IE;
            return signbit | (expmask << fbits) | (1 << (fbits - 1));
        }
        _ => {}
    }
    if a.class() == Class::Denormal {
        *flags |= DE;
    }
    let u = a.unpack();
    let (r, _tiny) = round_to(
        u.sign,
        u.exp,
        (u.man as u128) << 64,
        false,
        rc,
        prec,
        emin,
        emax,
        flags,
    );
    match r.class() {
        Class::Zero => s,
        Class::Inf => s | (expmask << fbits),
        _ => {
            let ru = r.unpack();
            if ru.exp < emin {
                // denormal in target
                let sh = (emin - ru.exp) as u32;
                let f = (ru.man >> (63 - fbits)) >> sh;
                s | f
            } else {
                let e = (ru.exp + ebias) as u64;
                let f = (ru.man << 1) >> (64 - fbits);
                s | (e << fbits) | f
            }
        }
    }
}

// ---------------------------------------------------------------------------
// High precision helper used by the transcendental functions: 128-bit
// significand, truncating arithmetic. value = m * 2^(e - 127), m normalised.

#[derive(Clone, Copy, Debug)]
pub struct Big {
    pub sign: bool,
    pub e: i32,
    pub m: u128,
}

fn mul_hi(a: u128, b: u128) -> (u128, u128) {
    let (a1, a0) = (a >> 64, a & 0xFFFF_FFFF_FFFF_FFFF);
    let (b1, b0) = (b >> 64, b & 0xFFFF_FFFF_FFFF_FFFF);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 64) + (p01 & 0xFFFF_FFFF_FFFF_FFFF) + (p10 & 0xFFFF_FFFF_FFFF_FFFF);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    let lo = (mid << 64) | (p00 & 0xFFFF_FFFF_FFFF_FFFF);
    (hi, lo)
}

impl Big {
    pub const ZERO: Big = Big {
        sign: false,
        e: 0,
        m: 0,
    };

    pub fn from_f80(a: F80) -> Big {
        if a.is_zero() {
            return Big {
                sign: a.sign,
                e: 0,
                m: 0,
            };
        }
        let u = a.unpack();
        Big {
            sign: u.sign,
            e: u.exp,
            m: (u.man as u128) << 64,
        }
    }
    pub fn from_u64(v: u64) -> Big {
        if v == 0 {
            return Big::ZERO;
        }
        let lz = v.leading_zeros();
        Big {
            sign: false,
            e: 63 - lz as i32,
            m: ((v << lz) as u128) << 64,
        }
    }
    pub fn from_raw(m: u128, e: i32) -> Big {
        Big { sign: false, e, m }.norm()
    }
    fn norm(mut self) -> Big {
        if self.m == 0 {
            return Big {
                sign: self.sign,
                e: 0,
                m: 0,
            };
        }
        let lz = self.m.leading_zeros();
        self.m <<= lz;
        self.e -= lz as i32;
        self
    }
    pub fn is_zero(&self) -> bool {
        self.m == 0
    }
    pub fn neg(self) -> Big {
        Big {
            sign: !self.sign,
            ..self
        }
    }
    pub fn mul(self, o: Big) -> Big {
        if self.m == 0 || o.m == 0 {
            return Big::ZERO;
        }
        let (hi, _) = mul_hi(self.m, o.m);
        // value = hi * 2^(e1 + e2 - 127 - 127 + 128) ; hi has 127 or 128 bits
        Big {
            sign: self.sign != o.sign,
            e: self.e + o.e + 1,
            m: hi,
        }
        .norm()
    }
    pub fn add(self, o: Big) -> Big {
        if self.m == 0 {
            return o;
        }
        if o.m == 0 {
            return self;
        }
        let (a, b) = if (self.e, self.m) >= (o.e, o.m) {
            (self, o)
        } else {
            (o, self)
        };
        let d = (a.e - b.e) as u32;
        let bm = if d >= 128 { 0 } else { b.m >> d };
        if a.sign == b.sign {
            let (s, c) = (a.m >> 1).overflowing_add(bm >> 1);
            let _ = c;
            Big {
                sign: a.sign,
                e: a.e + 1,
                m: s,
            }
            .norm()
        } else {
            Big {
                sign: a.sign,
                e: a.e,
                m: a.m - bm,
            }
            .norm()
        }
    }
    pub fn sub(self, o: Big) -> Big {
        self.add(o.neg())
    }
    pub fn div(self, o: Big) -> Big {
        if self.m == 0 {
            return Big::ZERO;
        }
        let d = o.m;
        let mut r = self.m;
        let mut q: u128;
        let mut e = self.e - o.e;
        if r >= d {
            q = 1;
            r -= d;
        } else {
            e -= 1;
            let c = r >> 127;
            r <<= 1;
            q = 0;
            if c != 0 || r >= d {
                r = r.wrapping_sub(d);
                q = 1;
            }
        }
        for _ in 0..127 {
            let c = r >> 127;
            r <<= 1;
            q <<= 1;
            if c != 0 || r >= d {
                r = r.wrapping_sub(d);
                q |= 1;
            }
        }
        Big {
            sign: self.sign != o.sign,
            e,
            m: q,
        }
        .norm()
    }
    pub fn to_f80(self, env: Env, flags: &mut u16) -> F80 {
        if self.m == 0 {
            return F80::zero(self.sign);
        }
        round_pack(self.sign, self.e + 1 - 1, self.m, true, env, flags)
    }
    /// Multiply by a power of two.
    pub fn ldexp(self, k: i32) -> Big {
        if self.m == 0 {
            return self;
        }
        Big {
            e: self.e + k,
            ..self
        }
    }
    pub fn cmp_abs(&self, o: &Big) -> std::cmp::Ordering {
        if self.m == 0 || o.m == 0 {
            return self.m.cmp(&o.m);
        }
        (self.e, self.m).cmp(&(o.e, o.m))
    }
}
