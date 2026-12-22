//! Keyboard part of the BIOS: INT 09h scan code translation into the
//! keyboard buffer, shift states and LEDs, and the INT 16h buffer access.

use super::*;

#[derive(Default)]
pub struct KbdState {
    e0: bool,
    e1: u8,
    alt_num: u16,
    /// consecutive INT 16h polls without a key (idle detection)
    pub poll_count: u64,
    pub last_poll: u64,
}

// scan code -> (normal, shift, ctrl, alt)
fn key_table(sc: u8) -> Option<[u16; 4]> {
    const ROW1: &[u8] = b"qwertyuiop";
    const ROW2: &[u8] = b"asdfghjkl";
    const ROW3: &[u8] = b"zxcvbnm";
    let s = (sc as u16) << 8;
    let letter = |c: u8| -> [u16; 4] {
        let up = c.to_ascii_uppercase();
        [s | c as u16, s | up as u16, s | (up - 0x40) as u16, s]
    };
    Some(match sc {
        0x01 => [0x011B, 0x011B, 0x011B, 0x0100],
        0x02..=0x0D => {
            let n = b"1234567890-="[(sc - 2) as usize];
            let sh = b"!@#$%^&*()_+"[(sc - 2) as usize];
            let ctrl = match sc {
                0x03 => 0x0300,
                0x07 => 0x071E,
                0x0C => 0x0C1F,
                _ => 0,
            };
            [s | n as u16, s | sh as u16, ctrl, ((sc as u16) + 0x76) << 8]
        }
        0x0E => [0x0E08, 0x0E08, 0x0E7F, 0x0E00],
        0x0F => [0x0F09, 0x0F00, 0x9400, 0xA500],
        0x10..=0x19 => letter(ROW1[(sc - 0x10) as usize]),
        0x1A => [0x1A5B, 0x1A7B, 0x1A1B, 0x1A00],
        0x1B => [0x1B5D, 0x1B7D, 0x1B1D, 0x1B00],
        0x1C => [0x1C0D, 0x1C0D, 0x1C0A, 0x1C00],
        0x1E..=0x26 => letter(ROW2[(sc - 0x1E) as usize]),
        0x27 => [0x273B, 0x273A, 0, 0x2700],
        0x28 => [0x2827, 0x2822, 0, 0x2800],
        0x29 => [0x2960, 0x297E, 0, 0x2900],
        0x2B => [0x2B5C, 0x2B7C, 0x2B1C, 0x2B00],
        0x2C..=0x32 => letter(ROW3[(sc - 0x2C) as usize]),
        0x33 => [0x332C, 0x333C, 0, 0x3300],
        0x34 => [0x342E, 0x343E, 0, 0x3400],
        0x35 => [0x352F, 0x353F, 0, 0x3500],
        0x37 => [0x372A, 0x372A, 0x9600, 0x3700],
        0x39 => [0x3920, 0x3920, 0x3920, 0x3920],
        0x3B..=0x44 => {
            let i = (sc - 0x3B) as u16;
            [s, (0x54 + i) << 8, (0x5E + i) << 8, (0x68 + i) << 8]
        }
        0x56 => [0x565C, 0x567C, 0, 0],
        0x57 => [0x8500, 0x8700, 0x8900, 0x8B00],
        0x58 => [0x8600, 0x8800, 0x8A00, 0x8C00],
        0x4A => [0x4A2D, 0x4A2D, 0x8E00, 0x4A00],
        0x4E => [0x4E2B, 0x4E2B, 0x9000, 0x4E00],
        _ => return None,
    })
}

// keypad: (navigation code, digit, ctrl code)
fn keypad(sc: u8) -> Option<(u16, u8, u16)> {
    Some(match sc {
        0x47 => (0x4700, b'7', 0x7700),
        0x48 => (0x4800, b'8', 0x8D00),
        0x49 => (0x4900, b'9', 0x8400),
        0x4B => (0x4B00, b'4', 0x7300),
        0x4C => (0x4C00, b'5', 0x8F00),
        0x4D => (0x4D00, b'6', 0x7400),
        0x4F => (0x4F00, b'1', 0x7500),
        0x50 => (0x5000, b'2', 0x9100),
        0x51 => (0x5100, b'3', 0x7600),
        0x52 => (0x5200, b'0', 0x9200),
        0x53 => (0x5300, b'.', 0x9300),
        _ => return None,
    })
}

/// Put a key code into the BIOS keyboard buffer.
pub fn put(c: &Cpu, bus: &mut Bus, code: u16) -> bool {
    let head = bda16(c, bus, 0x1A);
    let tail = bda16(c, bus, 0x1C);
    let start = bda16(c, bus, 0x80);
    let end = bda16(c, bus, 0x82);
    let mut nt = tail + 2;
    if nt >= end {
        nt = start;
    }
    if nt == head {
        return false;
    }
    set_bda16(c, bus, tail as u32, code);
    set_bda16(c, bus, 0x1C, nt);
    true
}

fn translate(code: u16, ext: bool) -> u16 {
    if ext {
        return code;
    }
    let (lo, hi) = (code & 0xFF, code >> 8);
    if lo == 0xE0 && hi != 0 {
        return code & 0xFF00;
    }
    if lo == 0xE0 {
        return (code & 0xFF00) | 0x0D;
    }
    code
}

/// Codes that the standard (non-extended) functions do not return.
fn extended_only(code: u16) -> bool {
    let hi = code >> 8;
    let lo = code & 0xFF;
    (lo == 0 && hi > 0x84) || (lo == 0xF0 && hi != 0)
}

/// INT 16h AH=00h/10h: take a key, skipping codes the caller does not know.
pub fn take(c: &Cpu, bus: &mut Bus, ext: bool) -> Option<u16> {
    loop {
        let head = bda16(c, bus, 0x1A);
        let tail = bda16(c, bus, 0x1C);
        if head == tail {
            return None;
        }
        let code = bda16(c, bus, head as u32);
        let mut nh = head + 2;
        if nh >= bda16(c, bus, 0x82) {
            nh = bda16(c, bus, 0x80);
        }
        set_bda16(c, bus, 0x1A, nh);
        if !ext && extended_only(code) {
            continue;
        }
        return Some(translate(code, ext));
    }
}

/// INT 16h AH=01h/11h: look at the next key.
pub fn peek(c: &Cpu, bus: &mut Bus, ext: bool) -> Option<u16> {
    loop {
        let head = bda16(c, bus, 0x1A);
        let tail = bda16(c, bus, 0x1C);
        if head == tail {
            return None;
        }
        let code = bda16(c, bus, head as u32);
        if !ext && extended_only(code) {
            let mut nh = head + 2;
            if nh >= bda16(c, bus, 0x82) {
                nh = bda16(c, bus, 0x80);
            }
            set_bda16(c, bus, 0x1A, nh);
            continue;
        }
        return Some(translate(code, ext));
    }
}

fn set_leds(c: &Cpu, bus: &mut Bus, f1: u8) {
    let l = (f1 >> 4) & 7;
    let f = (bda8(c, bus, 0x97) & !7) | l;
    set_bda8(c, bus, 0x97, f);
    bus.dev.kbc.leds = l;
}

/// INT 09h: process one scan code. Returns the follow-up action for the
/// ROM stub: 0 none, 1 INT 1Bh (Ctrl-Break), 2 INT 05h (Print Screen).
pub fn process(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, sc: u8, _now: u64) -> u8 {
    let st = &mut b.kbd;
    st.poll_count = 0;
    let mut f1 = bda8(c, bus, 0x17);
    let mut f2 = bda8(c, bus, 0x18);
    let mut f3 = bda8(c, bus, 0x96);
    if sc == 0xE0 {
        st.e0 = true;
        set_bda8(c, bus, 0x96, f3 | 0x02);
        return 0;
    }
    if sc == 0xE1 {
        st.e1 = 2;
        f3 |= 0x01;
        set_bda8(c, bus, 0x96, f3);
        return 0;
    }
    if st.e1 > 0 {
        st.e1 -= 1;
        if st.e1 == 0 {
            set_bda8(c, bus, 0x96, f3 & !0x01);
            if sc == 0x45 {
                set_bda8(c, bus, 0x18, f2 | 0x08);
            }
        }
        return 0;
    }
    if matches!(sc, 0x00 | 0xFA | 0xFE | 0xFF | 0xEE) {
        if sc == 0xFA {
            let v = bda8(c, bus, 0x97) | 0x10;
            set_bda8(c, bus, 0x97, v);
        }
        if sc == 0xFE {
            let v = bda8(c, bus, 0x97) | 0x20;
            set_bda8(c, bus, 0x97, v);
        }
        return 0;
    }
    let e0 = st.e0;
    st.e0 = false;
    f3 &= !0x02;
    set_bda8(c, bus, 0x96, f3);
    let brk = sc & 0x80 != 0;
    let k = sc & 0x7F;
    if e0 && (k == 0x2A || k == 0x36) {
        return 0;
    }
    if f2 & 0x08 != 0 && !brk {
        set_bda8(c, bus, 0x18, f2 & !0x08);
        return 0;
    }
    match k {
        0x2A | 0x36 | 0x1D | 0x38 => {
            let bit = match k {
                0x2A => 0x02,
                0x36 => 0x01,
                0x1D => 0x04,
                _ => 0x08,
            };
            // left/right state bits
            let (side_bit, in_f3) = match (k, e0) {
                (0x1D, false) => (0x01, false),
                (0x38, false) => (0x02, false),
                (0x1D, true) => (0x04, true),
                (0x38, true) => (0x08, true),
                _ => (0, false),
            };
            if side_bit != 0 {
                if in_f3 {
                    if brk { f3 &= !side_bit } else { f3 |= side_bit }
                } else if brk {
                    f2 &= !side_bit
                } else {
                    f2 |= side_bit
                }
            }
            // the combined bit stays while either side is held
            let held = match k {
                0x1D => f2 & 0x01 != 0 || f3 & 0x04 != 0,
                0x38 => f2 & 0x02 != 0 || f3 & 0x08 != 0,
                _ => !brk,
            };
            if held {
                f1 |= bit
            } else {
                f1 &= !bit
            }
            if k == 0x38 {
                if brk && b.kbd.alt_num > 0 {
                    let v = b.kbd.alt_num & 0xFF;
                    put(c, bus, v);
                    b.kbd.alt_num = 0;
                }
                if !brk {
                    b.kbd.alt_num = 0;
                }
            }
            set_bda8(c, bus, 0x17, f1);
            set_bda8(c, bus, 0x18, f2);
            set_bda8(c, bus, 0x96, f3);
            return 0;
        }
        0x46 if e0 => {
            // Ctrl-Break (E0 46)
            if !brk {
                let start = bda16(c, bus, 0x80);
                set_bda16(c, bus, 0x1A, start);
                set_bda16(c, bus, 0x1C, start);
                put(c, bus, 0x0000);
                set_bda8(c, bus, 0x71, 0x80);
                return 1;
            }
            return 0;
        }
        0x3A | 0x45 | 0x46 | 0x52 => {
            let is_insert_key = k == 0x52;
            let insert_as_digit = is_insert_key && !e0 && ((f1 & 0x20 != 0) ^ (f1 & 0x03 != 0));
            if !insert_as_digit {
                if k == 0x46 && f1 & 0x04 != 0 && !brk {
                    let start = bda16(c, bus, 0x80);
                    set_bda16(c, bus, 0x1A, start);
                    set_bda16(c, bus, 0x1C, start);
                    put(c, bus, 0x0000);
                    set_bda8(c, bus, 0x71, 0x80);
                    return 1;
                }
                if k == 0x45 && f1 & 0x04 != 0 && !brk {
                    set_bda8(c, bus, 0x18, f2 | 0x08);
                    return 0;
                }
                let bit = match k {
                    0x3A => 0x40,
                    0x45 => 0x20,
                    0x46 => 0x10,
                    _ => 0x80,
                };
                if is_insert_key && (f1 & 0x0C != 0) && !brk {
                    // Ctrl/Alt-Insert: key code only
                    let code = if f1 & 0x04 != 0 { 0x9200 } else { 0xA200 };
                    put(c, bus, code);
                    return 0;
                }
                if brk {
                    f2 &= !bit;
                } else if f2 & bit == 0 {
                    f2 |= bit;
                    f1 ^= bit;
                    if is_insert_key {
                        put(c, bus, if e0 { 0x52E0 } else { 0x5200 });
                    }
                }
                set_bda8(c, bus, 0x17, f1);
                set_bda8(c, bus, 0x18, f2);
                set_leds(c, bus, f1);
                return 0;
            }
        }
        _ => {}
    }
    if brk {
        return 0;
    }
    let shift = f1 & 0x03 != 0;
    let ctrl = f1 & 0x04 != 0;
    let alt = f1 & 0x08 != 0;
    if ctrl && alt && k == 0x53 {
        set_bda16(c, bus, 0x72, 0x1234);
        bus.dev.reset_request = true;
        return 0;
    }
    if k == 0x37 && e0 && !ctrl {
        return 2;
    }
    if k == 0x54 {
        // SysReq (Alt-PrintScreen): INT 15h AH=85h is not chained
        return 0;
    }
    if !e0 && let Some((nav, digit, ctrlc)) = keypad(k) {
        if alt {
            if digit.is_ascii_digit() {
                b.kbd.alt_num = b
                    .kbd
                    .alt_num
                    .wrapping_mul(10)
                    .wrapping_add((digit - b'0') as u16);
            }
            return 0;
        }
        let num = (f1 & 0x20 != 0) ^ shift;
        let code = if ctrl {
            ctrlc
        } else if num {
            (nav & 0xFF00) | digit as u16
        } else {
            nav
        };
        put(c, bus, code);
        return 0;
    }
    if e0 {
        let code = match k {
            0x1C => {
                if ctrl {
                    0xE00A
                } else if alt {
                    0xA600
                } else {
                    0xE00D
                }
            }
            0x35 => {
                if ctrl {
                    0x9500
                } else if alt {
                    0xA400
                } else {
                    0xE02F
                }
            }
            0x5B..=0x5D => return 0, // Windows keys
            _ => match keypad(k) {
                Some((nav, _, ctrlc)) => {
                    if alt {
                        (nav + 0x5000) & 0xFF00
                    } else if ctrl {
                        ctrlc | 0xE0
                    } else {
                        nav | 0xE0
                    }
                }
                None => return 0,
            },
        };
        put(c, bus, code);
        return 0;
    }
    let Some(t) = key_table(k) else { return 0 };
    let mut code = if alt {
        t[3]
    } else if ctrl {
        t[2]
    } else if shift {
        t[1]
    } else {
        t[0]
    };
    let ch_ = (code & 0xFF) as u8;
    if f1 & 0x40 != 0 && !alt && !ctrl && ch_.is_ascii_alphabetic() {
        code = (code & 0xFF00)
            | if shift {
                ch_.to_ascii_lowercase()
            } else {
                ch_.to_ascii_uppercase()
            } as u16;
    }
    if code != 0 {
        put(c, bus, code);
    }
    0
}
