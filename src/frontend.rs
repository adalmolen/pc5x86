//! The window: a 15" SVGA monitor with its CRT picture beside a beige
//! midi-tower with its displays, LEDs, buttons, CD-ROM and diskette
//! drives, mechanical sounds and the F12 control panel.

use crate::config::Config;
use crate::dev::vga::Frame;
use crate::machine::{AUDIO_RATE, Machine};
use crate::sfx::Sfx;
use minifb::{
    CursorStyle, Key, KeyRepeat, MouseButton, MouseMode, Scale, ScaleMode, Window, WindowOptions,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const W: usize = 1504;
const H: usize = 1090;

// monitor case and the picture area on the glass (4:3, 1024x768 is 1:1)
const MX: usize = 24;
const MY: usize = 60;
const GW: usize = 1024;
const GH: usize = 768;
const MW: usize = GW + 80;
const MH: usize = GH + 140;
const GX: usize = MX + 40;
const GY: usize = MY + 42;

// tower
const TX: usize = MX + MW + 40;
const TY: usize = DESK_Y - TH;
const TW: usize = 304;
const TH: usize = 650;
const DESK_Y: usize = 1046;

static FONT16: &[u8; 4096] = include_bytes!("../assets/font8x16.bin");
static FONT8: &[u8; 2048] = include_bytes!("../assets/font8x8.bin");

#[derive(Clone, Copy)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    const fn new(x: usize, y: usize, w: usize, h: usize) -> Rect {
        Rect { x, y, w, h }
    }
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x as f32
            && py >= self.y as f32
            && px < (self.x + self.w) as f32
            && py < (self.y + self.h) as f32
    }
}

// clickable parts
const BAY_CD: Rect = Rect::new(TX + 22, TY + 40, 260, 52);
const CD_SLOT: Rect = Rect::new(TX + 40, TY + 62, 172, 10);
const CD_LED: Rect = Rect::new(TX + 222, TY + 78, 10, 4);
const CD_EJECT: Rect = Rect::new(TX + 242, TY + 74, 28, 10);
const BAY_FD: Rect = Rect::new(TX + 22, TY + 222, 260, 42);
const FD_FACE: Rect = Rect::new(TX + 60, TY + 226, 184, 34);
const FD_SLOT: Rect = Rect::new(TX + 78, TY + 234, 130, 7);
const FD_LED: Rect = Rect::new(TX + 84, TY + 250, 10, 3);
const FD_EJECT: Rect = Rect::new(TX + 212, TY + 247, 22, 8);
const SEG_BOX: Rect = Rect::new(TX + 34, TY + 292, 96, 46);
const LED_POWER: Rect = Rect::new(TX + 168, TY + 296, 10, 5);
const LED_TURBO: Rect = Rect::new(TX + 168, TY + 312, 10, 5);
const LED_HDD: Rect = Rect::new(TX + 168, TY + 328, 10, 5);
const BTN_TURBO: Rect = Rect::new(TX + 150, TY + 356, 54, 18);
const BTN_RESET: Rect = Rect::new(TX + 214, TY + 356, 54, 18);
const BTN_POWER: Rect = Rect::new(TX + 108, TY + 404, 88, 44);
const MON_BTN: Rect = Rect::new(MX + MW - 92, MY + MH - 66, 34, 20);
const MON_LED: Rect = Rect::new(MX + MW - 44, MY + MH - 60, 8, 8);

// ------------------------------------------------------------------ drawing
fn rgb(r: u32, g: u32, b: u32) -> u32 {
    (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |s: u32| {
        let x = ((a >> s) & 0xFF) as f32;
        let y = ((b >> s) & 0xFF) as f32;
        (x + (y - x) * t) as u32
    };
    rgb(ch(16), ch(8), ch(0))
}

fn shade(c: u32, f: f32) -> u32 {
    let ch = |s: u32| ((((c >> s) & 0xFF) as f32) * f) as u32;
    rgb(ch(16), ch(8), ch(0))
}

struct Canvas<'a> {
    px: &'a mut [u32],
}

impl Canvas<'_> {
    fn fill(&mut self, r: Rect, c: u32) {
        for y in r.y..(r.y + r.h).min(H) {
            let row = &mut self.px[y * W..y * W + W];
            for p in row[r.x.min(W)..(r.x + r.w).min(W)].iter_mut() {
                *p = c;
            }
        }
    }

    fn blend(&mut self, r: Rect, c: u32, t: f32) {
        for y in r.y..(r.y + r.h).min(H) {
            for x in r.x..(r.x + r.w).min(W) {
                let i = y * W + x;
                self.px[i] = mix(self.px[i], c, t);
            }
        }
    }

    /// Rounded rectangle with a vertical gradient.
    fn rounded(&mut self, r: Rect, rad: usize, top: u32, bottom: u32) {
        let rad = rad as f32;
        for y in r.y..(r.y + r.h).min(H) {
            let c = mix(top, bottom, (y - r.y) as f32 / r.h.max(1) as f32);
            for x in r.x..(r.x + r.w).min(W) {
                let fx = x as f32 + 0.5;
                let fy = y as f32 + 0.5;
                let cx = fx.clamp(r.x as f32 + rad, (r.x + r.w) as f32 - rad);
                let cy = fy.clamp(r.y as f32 + rad, (r.y + r.h) as f32 - rad);
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                if d <= rad - 0.5 {
                    self.px[y * W + x] = c;
                } else if d < rad + 0.5 {
                    let i = y * W + x;
                    self.px[i] = mix(c, self.px[i], d - (rad - 0.5));
                }
            }
        }
    }

    fn hline(&mut self, x: usize, y: usize, w: usize, c: u32) {
        self.fill(Rect::new(x, y, w, 1), c);
    }

    fn vline(&mut self, x: usize, y: usize, h: usize, c: u32) {
        self.fill(Rect::new(x, y, 1, h), c);
    }

    /// Bevelled frame: light top/left, dark bottom/right.
    fn bevel(&mut self, r: Rect, light: u32, dark: u32) {
        self.hline(r.x, r.y, r.w, light);
        self.vline(r.x, r.y, r.h, light);
        self.hline(r.x, r.y + r.h - 1, r.w, dark);
        self.vline(r.x + r.w - 1, r.y, r.h, dark);
    }

    fn text(&mut self, x: usize, y: usize, s: &str, c: u32, scale: usize) {
        draw_text(self.px, x, y, s, c, scale);
    }

    fn text8(&mut self, x: usize, y: usize, s: &str, c: u32) {
        draw_text8(self.px, x, y, s, c);
    }

    fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: u32) {
        let x0 = (cx - rx - 1.0).max(0.0) as usize;
        let y0 = (cy - ry - 1.0).max(0.0) as usize;
        for y in y0..((cy + ry + 2.0) as usize).min(H) {
            for x in x0..((cx + rx + 2.0) as usize).min(W) {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let dy = (y as f32 + 0.5 - cy) / ry;
                let d = (dx * dx + dy * dy).sqrt();
                if d <= 1.0 {
                    let i = y * W + x;
                    let edge = ((1.0 - d) * rx.min(ry)).clamp(0.0, 1.0);
                    self.px[i] = mix(self.px[i], c, edge);
                }
            }
        }
    }
}

/// Map a character to its code page 437 glyph.
fn cp437(c: char) -> u8 {
    match c {
        ' '..='~' => c as u8,
        '½' => 0xAB,
        '═' => 0xCD,
        '║' => 0xBA,
        '╔' => 0xC9,
        '╗' => 0xBB,
        '╚' => 0xC8,
        '╝' => 0xBC,
        '─' => 0xC4,
        '►' => 0x10,
        '◄' => 0x11,
        '█' => 0xDB,
        '·' => 0xFA,
        '•' => 0x07,
        _ => b'?',
    }
}

fn draw_text(px: &mut [u32], x: usize, y: usize, s: &str, c: u32, scale: usize) {
    for (i, ch) in s.chars().enumerate() {
        let g = cp437(ch) as usize * 16;
        for row in 0..16 {
            let bits = FONT16[g + row];
            for col in 0..8 {
                if bits & (0x80 >> col) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let xx = x + (i * 8 + col) * scale + sx;
                            let yy = y + row * scale + sy;
                            if xx < W && yy < H {
                                px[yy * W + xx] = c;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Small 8x8 lettering (labels).
fn draw_text8(px: &mut [u32], x: usize, y: usize, s: &str, c: u32) {
    for (i, ch) in s.chars().enumerate() {
        let g = cp437(ch) as usize * 8;
        for row in 0..8 {
            let bits = FONT8[g + row];
            for col in 0..8 {
                let (xx, yy) = (x + i * 8 + col, y + row);
                if bits & (0x80 >> col) != 0 && xx < W && yy < H {
                    px[yy * W + xx] = c;
                }
            }
        }
    }
}

/// One digit of a seven-segment display (12x22 pixels).
fn seg7(cv: &mut Canvas, x: usize, y: usize, d: Option<u8>, on: u32, off: u32) {
    const SEGS: [u8; 10] = [0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F];
    let bits = d.map(|d| SEGS[d as usize % 10]).unwrap_or(0);
    let c = |b: u8| if bits & (1 << b) != 0 { on } else { off };
    let (w, h) = (16usize, 15usize);
    // a top, b upper right, c lower right, d bottom, e lower left, f upper left, g middle
    let segs = [
        (0, Rect::new(x + 3, y, w - 6, 3)),
        (1, Rect::new(x + w - 3, y + 2, 3, h - 2)),
        (2, Rect::new(x + w - 3, y + h + 2, 3, h - 2)),
        (3, Rect::new(x + 3, y + 2 * h + 1, w - 6, 3)),
        (4, Rect::new(x, y + h + 2, 3, h - 2)),
        (5, Rect::new(x, y + 2, 3, h - 2)),
        (6, Rect::new(x + 3, y + h, w - 6, 3)),
    ];
    for (b, r) in segs {
        cv.fill(r, c(b));
    }
}

/// The static parts of the scene, drawn once.
fn draw_scene(bg: &mut [u32]) {
    let mut cv = Canvas { px: bg };
    // wall with a soft light from the upper left, and the desk
    for y in 0..H {
        for x in 0..W {
            let c = if y < DESK_Y {
                let l = 1.0
                    - (((x as f32 - 300.0) / 1400.0).powi(2)
                        + ((y as f32 - 100.0) / 1200.0).powi(2))
                    .sqrt()
                        * 0.5;
                shade(rgb(0x4A, 0x46, 0x40), l.clamp(0.4, 1.0))
            } else {
                mix(
                    rgb(0x6A, 0x4E, 0x38),
                    rgb(0x3E, 0x2D, 0x20),
                    (y - DESK_Y) as f32 / (H - DESK_Y) as f32,
                )
            };
            cv.px[y * W + x] = c;
        }
    }
    cv.hline(0, DESK_Y, W, rgb(0x8A, 0x6C, 0x52));
    for k in 0..5 {
        let y = DESK_Y + 6 + k * 8;
        for x in 0..W {
            let wob = ((x as f32 * 0.011 + k as f32 * 1.7).sin() * 2.0) as isize;
            let yy = (y as isize + wob) as usize;
            if yy < H {
                let i = yy * W + x;
                cv.px[i] = shade(cv.px[i], 0.92);
            }
        }
    }
    // shadows on the wall and desk
    cv.blend(Rect::new(MX + 14, MY + 14, MW, MH), 0, 0.25);
    cv.blend(Rect::new(TX + 12, TY + 10, TW, TH - 10), 0, 0.25);

    // ------------------------------------------------------------ monitor
    let case_top = rgb(0xE4, 0xE0, 0xD2);
    let case_bot = rgb(0xC9, 0xC4, 0xB4);
    // stand
    cv.rounded(
        Rect::new(MX + MW / 2 - 74, MY + MH - 10, 148, 60),
        8,
        rgb(0xC2, 0xBD, 0xAD),
        rgb(0xA6, 0xA1, 0x92),
    );
    cv.rounded(
        Rect::new(MX + MW / 2 - 174, DESK_Y - 30, 348, 30),
        12,
        rgb(0xD0, 0xCB, 0xBB),
        rgb(0xAE, 0xA9, 0x9A),
    );
    cv.rounded(Rect::new(MX, MY, MW, MH), 26, case_top, case_bot);
    cv.rounded(
        Rect::new(MX + 3, MY + 3, MW - 6, 8),
        4,
        rgb(0xF2, 0xEF, 0xE4),
        case_top,
    );
    // recess around the tube
    cv.rounded(
        Rect::new(GX - 26, GY - 24, GW + 52, GH + 48),
        18,
        rgb(0x9C, 0x97, 0x88),
        rgb(0xBE, 0xB9, 0xA9),
    );
    cv.rounded(
        Rect::new(GX - 16, GY - 14, GW + 32, GH + 28),
        16,
        rgb(0x26, 0x26, 0x24),
        rgb(0x36, 0x35, 0x31),
    );
    cv.rounded(
        Rect::new(GX - 9, GY - 8, GW + 18, GH + 16),
        20,
        rgb(0x0E, 0x10, 0x0F),
        rgb(0x0B, 0x0C, 0x0C),
    );
    // badge and controls below the picture
    let by = MY + MH - 64;
    cv.text(MX + 54, by, "PC-5x86", rgb(0x4A, 0x55, 0x72), 2);
    cv.text(MX + 186, by + 14, "SVGA 1024", rgb(0x6E, 0x6A, 0x60), 1);
    for i in 0..6 {
        let kx = MX + MW - 384 + 36 * i;
        let r = Rect::new(kx - 12, by + 6, 24, 12);
        cv.rounded(r, 4, rgb(0xB8, 0xB3, 0xA4), rgb(0x9C, 0x97, 0x88));
        cv.bevel(r, rgb(0xF0, 0xEC, 0xE2), rgb(0x84, 0x80, 0x74));
        let sym = ["◄", "►", "-", "+", "•", "·"][i];
        cv.text8(kx - 4, by + 24, sym, rgb(0x7A, 0x76, 0x6C));
    }
    cv.text8(
        MON_BTN.x - 2,
        MON_BTN.y + 24,
        "POWER",
        rgb(0x7A, 0x76, 0x6C),
    );
    cv.fill(
        Rect::new(MON_LED.x - 1, MON_LED.y - 1, MON_LED.w + 2, MON_LED.h + 2),
        rgb(0x40, 0x3E, 0x3A),
    );
    // vent slots on the monitor top
    for k in 0..18 {
        cv.fill(
            Rect::new(MX + MW / 2 - 158 + k * 18, MY + 16, 10, 3),
            rgb(0xB0, 0xAB, 0x9C),
        );
    }

    // ------------------------------------------------------- midi-tower
    let tower = Rect::new(TX, TY, TW, TH);
    cv.rounded(tower, 10, rgb(0xE8, 0xE3, 0xD4), rgb(0xCD, 0xC7, 0xB6));
    cv.rounded(
        Rect::new(TX + 4, TY + 3, TW - 8, 8),
        4,
        rgb(0xF4, 0xF1, 0xE6),
        rgb(0xE8, 0xE3, 0xD4),
    );
    cv.fill(
        Rect::new(TX + 10, TY + TH - 6, TW - 20, 3),
        rgb(0xA8, 0xA2, 0x92),
    );
    for fx in [TX + 18, TX + TW - 58] {
        cv.rounded(
            Rect::new(fx, DESK_Y - 4, 40, 6),
            2,
            rgb(0x2A, 0x28, 0x26),
            rgb(0x1A, 0x19, 0x18),
        );
    }
    // drive bays
    for r in [
        BAY_CD,
        Rect::new(TX + 22, TY + 100, 260, 52),
        Rect::new(TX + 22, TY + 160, 260, 52),
        BAY_FD,
    ] {
        cv.fill(
            Rect::new(r.x - 2, r.y - 2, r.w + 4, r.h + 4),
            rgb(0xB4, 0xAE, 0x9E),
        );
        cv.rounded(r, 2, rgb(0xE2, 0xDC, 0xCC), rgb(0xD0, 0xCA, 0xBA));
        cv.bevel(r, rgb(0xF6, 0xF2, 0xE8), rgb(0x9E, 0x98, 0x8A));
    }
    // blank 5.25" covers: a few grooves
    for by in [TY + 100, TY + 160] {
        for k in 0..3 {
            cv.hline(TX + 40, by + 16 + k * 10, 224, rgb(0xC0, 0xBA, 0xAA));
            cv.hline(TX + 40, by + 17 + k * 10, 224, rgb(0xF2, 0xEE, 0xE4));
        }
    }
    cv.text8(
        BAY_CD.x + 18,
        BAY_CD.y + 6,
        "4X CD-ROM",
        rgb(0x7A, 0x76, 0x6C),
    );
    cv.text8(
        BAY_CD.x + 150,
        BAY_CD.y + 6,
        "COMPACT DISC",
        rgb(0x9A, 0x96, 0x8C),
    );
    // 3.5" drive face
    cv.rounded(FD_FACE, 2, rgb(0x3C, 0x3B, 0x39), rgb(0x2C, 0x2B, 0x29));
    cv.bevel(FD_FACE, rgb(0x55, 0x54, 0x52), rgb(0x1E, 0x1D, 0x1C));
    cv.text8(
        FD_FACE.x + 44,
        FD_FACE.y + 24,
        "1.44MB",
        rgb(0x88, 0x86, 0x80),
    );
    // front panel
    cv.rounded(
        Rect::new(SEG_BOX.x - 4, SEG_BOX.y - 4, SEG_BOX.w + 8, SEG_BOX.h + 8),
        4,
        rgb(0xB0, 0xAA, 0x9A),
        rgb(0xC8, 0xC2, 0xB2),
    );
    cv.fill(SEG_BOX, rgb(0x1A, 0x06, 0x06));
    cv.text8(
        SEG_BOX.x + 24,
        SEG_BOX.y + SEG_BOX.h + 8,
        "MHz",
        rgb(0x6A, 0x66, 0x5C),
    );
    for (r, label) in [(LED_POWER, "POWER"), (LED_TURBO, "TURBO"), (LED_HDD, "HDD")] {
        cv.fill(
            Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2),
            rgb(0x40, 0x3E, 0x3A),
        );
        cv.text8(r.x + 18, r.y - 2, label, rgb(0x6A, 0x66, 0x5C));
    }
    // key lock
    cv.ellipse(
        (TX + 262) as f32,
        (TY + 314) as f32,
        11.0,
        11.0,
        rgb(0x9A, 0x96, 0x8C),
    );
    cv.ellipse(
        (TX + 262) as f32,
        (TY + 314) as f32,
        8.0,
        8.0,
        rgb(0xC8, 0xC4, 0xBA),
    );
    cv.fill(Rect::new(TX + 261, TY + 308, 2, 12), rgb(0x50, 0x4E, 0x4A));
    cv.text8(TX + 248, TY + 330, "LOCK", rgb(0x6A, 0x66, 0x5C));
    // badge and louvres
    cv.text(TX + 96, TY + 482, "PC-5x86", rgb(0x4A, 0x55, 0x72), 2);
    cv.text8(TX + 98, TY + 518, "AMD 5x86-133", rgb(0x6A, 0x66, 0x5C));
    for k in 0..11 {
        let y = TY + 540 + k * 9;
        cv.fill(Rect::new(TX + 40, y, 224, 4), rgb(0x9A, 0x95, 0x86));
        cv.fill(Rect::new(TX + 40, y + 4, 224, 1), rgb(0xF2, 0xEE, 0xE4));
    }
    let help = "F12 = menu   Ctrl+F12 = release mouse   click a drive to insert or eject a disk";
    cv.text(
        (W - help.len() * 8) / 2,
        DESK_Y + 20,
        help,
        rgb(0xD8, 0xC4, 0xA8),
        1,
    );
}

struct Lamps {
    power: bool,
    turbo: bool,
    hdd: bool,
    fd: bool,
    fd_disk: bool,
    cd: bool,
    /// 0 = tray closed, 1 = fully open
    tray: f32,
    cd_disc: bool,
    monitor: u8, // 0 off, 1 on, 2 standby
    mhz: u32,
}

/// Parts of the scene that change while running.
fn draw_dynamic(px: &mut [u32], st: &Lamps) {
    let mut cv = Canvas { px };
    let led = |on: bool, c: u32| if on { c } else { shade(c, 0.2) };
    let green = rgb(0x50, 0xFF, 0x60);
    let amber = rgb(0xFF, 0xB0, 0x20);
    let red = rgb(0xFF, 0x40, 0x30);
    let lit = [
        (LED_POWER, st.power, green),
        (LED_TURBO, st.turbo && st.power, amber),
        (LED_HDD, st.hdd, red),
        (FD_LED, st.fd, green),
        (CD_LED, st.cd, amber),
    ];
    for (r, on, c) in lit {
        cv.fill(r, led(on, c));
        if on {
            cv.blend(
                Rect::new(
                    r.x.saturating_sub(3),
                    r.y.saturating_sub(3),
                    r.w + 6,
                    r.h + 6,
                ),
                c,
                0.18,
            );
            cv.fill(r, c);
        }
    }
    // monitor LED: green on, orange in stand-by
    let ml = match st.monitor {
        1 => green,
        2 => amber,
        _ => shade(green, 0.2),
    };
    cv.ellipse(MON_LED.x as f32 + 4.0, MON_LED.y as f32 + 4.0, 4.0, 4.0, ml);
    // seven-segment MHz display
    let on = rgb(0xFF, 0x30, 0x20);
    let off = rgb(0x30, 0x0A, 0x08);
    let digits: [Option<u8>; 3] = if !st.power {
        [None, None, None]
    } else if st.mhz >= 100 {
        [
            Some((st.mhz / 100 % 10) as u8),
            Some((st.mhz / 10 % 10) as u8),
            Some((st.mhz % 10) as u8),
        ]
    } else {
        [
            None,
            Some((st.mhz / 10 % 10) as u8),
            Some((st.mhz % 10) as u8),
        ]
    };
    for (i, d) in digits.iter().enumerate() {
        seg7(
            &mut cv,
            SEG_BOX.x + 14 + i * 24,
            SEG_BOX.y + 7,
            *d,
            if st.power { on } else { off },
            off,
        );
    }

    // buttons
    let btn = |cv: &mut Canvas, r: Rect, pressed: bool, top: u32, bot: u32| {
        let (t, b) = if pressed { (bot, top) } else { (top, bot) };
        cv.rounded(r, 3, t, b);
        cv.bevel(
            r,
            if pressed {
                shade(bot, 0.8)
            } else {
                mix(top, 0xFFFFFF, 0.4)
            },
            shade(bot, 0.6),
        );
    };
    let grey_t = rgb(0xCC, 0xC6, 0xB6);
    let grey_b = rgb(0xAA, 0xA4, 0x94);
    btn(&mut cv, BTN_TURBO, st.turbo, grey_t, grey_b);
    btn(&mut cv, BTN_RESET, false, grey_t, grey_b);
    for (r, label, pressed) in [(BTN_TURBO, "TURBO", st.turbo), (BTN_RESET, "RESET", false)] {
        let x = r.x + (r.w - label.len() * 8) / 2;
        let y = r.y + (r.h - 8) / 2 + pressed as usize;
        cv.text8(x, y, label, rgb(0x4A, 0x46, 0x3E));
    }
    btn(
        &mut cv,
        BTN_POWER,
        st.power,
        rgb(0xDE, 0xD8, 0xC8),
        rgb(0xB6, 0xB0, 0xA0),
    );
    let mark = if st.power {
        rgb(0x40, 0x40, 0x40)
    } else {
        rgb(0x8A, 0x84, 0x76)
    };
    cv.ellipse(
        (BTN_POWER.x + BTN_POWER.w / 2) as f32,
        (BTN_POWER.y + 22 + st.power as usize) as f32,
        9.0,
        9.0,
        mark,
    );
    cv.ellipse(
        (BTN_POWER.x + BTN_POWER.w / 2) as f32,
        (BTN_POWER.y + 22 + st.power as usize) as f32,
        6.0,
        6.0,
        mix(rgb(0xDE, 0xD8, 0xC8), rgb(0xB6, 0xB0, 0xA0), 0.5),
    );
    cv.fill(
        Rect::new(
            BTN_POWER.x + BTN_POWER.w / 2 - 1,
            BTN_POWER.y + 10 + st.power as usize,
            3,
            12,
        ),
        mark,
    );
    btn(&mut cv, MON_BTN, st.monitor != 0, grey_t, grey_b);

    // CD-ROM: slot, tray, eject button
    cv.fill(CD_SLOT, rgb(0x1E, 0x1E, 0x1E));
    cv.bevel(CD_SLOT, rgb(0x50, 0x50, 0x50), rgb(0xF2, 0xEE, 0xE4));
    if st.tray > 0.01 {
        // the tray comes out towards the viewer: drawn as a widening drawer below the slot
        let depth = (st.tray * 34.0) as usize;
        let r = Rect::new(CD_SLOT.x - 6, CD_SLOT.y + 4, CD_SLOT.w + 12, 6 + depth);
        cv.rounded(r, 2, rgb(0x2E, 0x2E, 0x30), rgb(0x46, 0x46, 0x48));
        cv.hline(r.x, r.y + r.h - 1, r.w, rgb(0x16, 0x16, 0x16));
        if st.cd_disc && depth > 14 {
            cv.ellipse(
                (r.x + r.w / 2) as f32,
                (r.y + r.h / 2) as f32,
                70.0,
                depth as f32 * 0.3,
                rgb(0xC8, 0xCC, 0xD8),
            );
            cv.ellipse(
                (r.x + r.w / 2) as f32,
                (r.y + r.h / 2) as f32,
                12.0,
                depth as f32 * 0.07 + 1.0,
                rgb(0x60, 0x60, 0x66),
            );
        }
    }
    btn(&mut cv, CD_EJECT, false, grey_t, grey_b);
    // diskette: slot with flap, disk edge visible when inserted
    cv.fill(FD_SLOT, rgb(0x10, 0x10, 0x10));
    if st.fd_disk {
        cv.fill(
            Rect::new(FD_SLOT.x + 3, FD_SLOT.y + 2, FD_SLOT.w - 6, 3),
            rgb(0x28, 0x40, 0x78),
        );
    } else {
        cv.fill(
            Rect::new(FD_SLOT.x + 2, FD_SLOT.y + 1, FD_SLOT.w - 4, 5),
            rgb(0x26, 0x26, 0x26),
        );
    }
    let ej = if st.fd_disk {
        FD_EJECT
    } else {
        Rect::new(FD_EJECT.x, FD_EJECT.y + 1, FD_EJECT.w, FD_EJECT.h - 1)
    };
    cv.rounded(ej, 2, rgb(0x5A, 0x59, 0x56), rgb(0x40, 0x3F, 0x3D));
}

// ----------------------------------------------------------------- CRT
/// Precomputed per-pixel tables for the picture tube.
struct Crt {
    /// brightness (0..256) per glass pixel: rounded corners and vignette
    vign: Vec<u16>,
    /// additive reflection per glass pixel
    glare: Vec<u8>,
    xmap: Vec<(usize, usize, u32)>,
    xmap_key: (usize, bool),
}

impl Crt {
    fn new() -> Crt {
        let mut vign = vec![0u16; GW * GH];
        let mut glare = vec![0u8; GW * GH];
        let rad = 16.0f32;
        for y in 0..GH {
            for x in 0..GW {
                let fx = x as f32 + 0.5;
                let fy = y as f32 + 0.5;
                let cx = fx.clamp(rad, GW as f32 - rad);
                let cy = fy.clamp(rad, GH as f32 - rad);
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                let corner = (rad + 0.5 - d).clamp(0.0, 1.0);
                let nx = (fx / GW as f32) * 2.0 - 1.0;
                let ny = (fy / GH as f32) * 2.0 - 1.0;
                let v = 1.0
                    - 0.10 * (nx * nx * nx * nx)
                    - 0.12 * (ny * ny * ny * ny)
                    - 0.04 * (nx * nx + ny * ny);
                vign[y * GW + x] = (v * corner * 256.0) as u16;
                let gx = (fx / GW as f32 - 0.24) / 0.30;
                let gy = (fy / GH as f32 - 0.16) / 0.17;
                let g = (1.0 - (gx * gx + gy * gy)).max(0.0);
                glare[y * GW + x] = (g * g * 8.0 * corner) as u8 + (corner * 2.0) as u8;
            }
        }
        Crt {
            vign,
            glare,
            xmap: Vec::new(),
            xmap_key: (0, false),
        }
    }

    /// Draw the emulated picture (sw x sh) onto the glass. `shift` moves the
    /// picture sideways (mode switch), `collapse` is the power-off animation.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        out: &mut [u32],
        src: &[u32],
        sw: usize,
        sh: usize,
        effect: bool,
        brightness: f32,
        shift: i32,
        collapse: Option<f32>,
    ) {
        let glass = rgb(0x0E, 0x10, 0x0F);
        let sw = sw.max(1);
        let sh = sh.max(1);
        if self.xmap_key != (sw, effect) {
            self.xmap.clear();
            for x in 0..GW {
                let f = ((x as f32 + 0.5) * sw as f32 / GW as f32 - 0.5).max(0.0);
                let i = (f as usize).min(sw - 1);
                let t = if sw == GW {
                    0
                } else if effect {
                    ((f - i as f32) * 256.0) as u32
                } else if f - i as f32 >= 0.5 {
                    256
                } else {
                    0
                };
                self.xmap.push((i, (i + 1).min(sw - 1), t.min(256)));
            }
            self.xmap_key = (sw, effect);
        }
        // the monitor scans 200-line modes twice
        let lines = if sh <= 300 { sh * 2 } else { sh };
        let scan_depth = if lines <= 480 {
            0.30
        } else if lines <= 600 {
            0.16
        } else {
            0.0
        };
        let bright = (brightness.clamp(0.0, 1.0) * 256.0) as u32;
        for y in 0..GH {
            let pos = (y as f32 + 0.5) * sh as f32 / GH as f32;
            let sy = (pos as usize).min(sh - 1);
            let lpos = (y as f32 + 0.5) * lines as f32 / GH as f32;
            let t = lpos - lpos.floor();
            let mut row_b = if effect && scan_depth > 0.0 {
                let d = (t - 0.5).abs() * 2.0;
                ((1.0 - scan_depth * d * d) * 256.0) as u32
            } else {
                256
            };
            let mut keep_x = (0usize, GW);
            if let Some(c) = collapse {
                let hh = (GH as f32 * (1.0 - c * 4.0).max(0.004)) as usize;
                let cy = GH / 2;
                if y + hh / 2 < cy || y > cy + hh / 2 {
                    row_b = 0;
                } else {
                    row_b = 256 + (c * 900.0) as u32;
                }
                let hw = (GW as f32 * (1.0 - (c - 0.25).max(0.0) * 1.3).max(0.0)) as usize / 2;
                keep_x = (GW / 2 - hw.min(GW / 2), GW / 2 + hw.min(GW / 2));
            }
            let row = &src[sy * sw..sy * sw + sw];
            let o = (GY + y) * W + GX;
            for x in 0..GW {
                let vi = y * GW + x;
                let v = self.vign[vi] as u32;
                if v == 0 {
                    out[o + x] = glass;
                    continue;
                }
                let sx = x as i32 - shift;
                let (pa, pb, f) = if collapse.is_some() {
                    let c = if x >= keep_x.0 && x < keep_x.1 {
                        0xFFFFFF
                    } else {
                        0
                    };
                    (c, c, 0)
                } else if sx < 0 || sx >= GW as i32 {
                    (0, 0, 0)
                } else {
                    let (a, b, f) = self.xmap[sx as usize];
                    (row[a], row[b], f)
                };
                let k = ((row_b * bright) >> 8) * v >> 8;
                let g = if effect { self.glare[vi] as u32 } else { 0 };
                let lift = if effect { 10 * v / 256 } else { 0 };
                let ch = |s: u32| {
                    let ca = (pa >> s) & 0xFF;
                    let cb = (pb >> s) & 0xFF;
                    let c = (ca * (256 - f) + cb * f) >> 8;
                    ((c * k >> 8) + g + lift).min(255)
                };
                let mut r = ch(16);
                let mut gg = ch(8);
                let mut bb = ch(0);
                if effect {
                    // shadow mask: faint RGB triads
                    match (GX + x) % 3 {
                        0 => {
                            gg = gg * 236 >> 8;
                            bb = bb * 236 >> 8;
                        }
                        1 => {
                            r = r * 236 >> 8;
                            bb = bb * 236 >> 8;
                        }
                        _ => {
                            r = r * 236 >> 8;
                            gg = gg * 236 >> 8;
                        }
                    }
                }
                out[o + x] = rgb(r, gg, bb);
            }
        }
    }
}

// ---------------------------------------------------------- keyboard map
/// Set 1 scan code for a host key; bool = extended (E0 prefix).
fn scancode(k: Key) -> Option<(u8, bool)> {
    use Key::*;
    Some(match k {
        Escape => (0x01, false),
        Key1 => (0x02, false),
        Key2 => (0x03, false),
        Key3 => (0x04, false),
        Key4 => (0x05, false),
        Key5 => (0x06, false),
        Key6 => (0x07, false),
        Key7 => (0x08, false),
        Key8 => (0x09, false),
        Key9 => (0x0A, false),
        Key0 => (0x0B, false),
        Minus => (0x0C, false),
        Equal => (0x0D, false),
        Backspace => (0x0E, false),
        Tab => (0x0F, false),
        Q => (0x10, false),
        W => (0x11, false),
        E => (0x12, false),
        R => (0x13, false),
        T => (0x14, false),
        Y => (0x15, false),
        U => (0x16, false),
        I => (0x17, false),
        O => (0x18, false),
        P => (0x19, false),
        LeftBracket => (0x1A, false),
        RightBracket => (0x1B, false),
        Enter => (0x1C, false),
        LeftCtrl => (0x1D, false),
        A => (0x1E, false),
        S => (0x1F, false),
        D => (0x20, false),
        F => (0x21, false),
        G => (0x22, false),
        H => (0x23, false),
        J => (0x24, false),
        K => (0x25, false),
        L => (0x26, false),
        Semicolon => (0x27, false),
        Apostrophe => (0x28, false),
        Backquote => (0x29, false),
        LeftShift => (0x2A, false),
        Backslash => (0x2B, false),
        Z => (0x2C, false),
        X => (0x2D, false),
        C => (0x2E, false),
        V => (0x2F, false),
        B => (0x30, false),
        N => (0x31, false),
        M => (0x32, false),
        Comma => (0x33, false),
        Period => (0x34, false),
        Slash => (0x35, false),
        RightShift => (0x36, false),
        NumPadAsterisk => (0x37, false),
        LeftAlt => (0x38, false),
        Space => (0x39, false),
        CapsLock => (0x3A, false),
        F1 => (0x3B, false),
        F2 => (0x3C, false),
        F3 => (0x3D, false),
        F4 => (0x3E, false),
        F5 => (0x3F, false),
        F6 => (0x40, false),
        F7 => (0x41, false),
        F8 => (0x42, false),
        F9 => (0x43, false),
        F10 => (0x44, false),
        NumLock => (0x45, false),
        ScrollLock => (0x46, false),
        NumPad7 => (0x47, false),
        NumPad8 => (0x48, false),
        NumPad9 => (0x49, false),
        NumPadMinus => (0x4A, false),
        NumPad4 => (0x4B, false),
        NumPad5 => (0x4C, false),
        NumPad6 => (0x4D, false),
        NumPadPlus => (0x4E, false),
        NumPad1 => (0x4F, false),
        NumPad2 => (0x50, false),
        NumPad3 => (0x51, false),
        NumPad0 => (0x52, false),
        NumPadDot => (0x53, false),
        F11 => (0x57, false),
        NumPadEnter => (0x1C, true),
        RightCtrl => (0x1D, true),
        NumPadSlash => (0x35, true),
        RightAlt => (0x38, true),
        Home => (0x47, true),
        Up => (0x48, true),
        PageUp => (0x49, true),
        Left => (0x4B, true),
        Right => (0x4D, true),
        End => (0x4F, true),
        Down => (0x50, true),
        PageDown => (0x51, true),
        Insert => (0x52, true),
        Delete => (0x53, true),
        LeftSuper => (0x5B, true),
        RightSuper => (0x5C, true),
        Menu => (0x5D, true),
        _ => return None,
    })
}

fn is_modifier(k: Key) -> bool {
    matches!(
        k,
        Key::LeftShift
            | Key::RightShift
            | Key::LeftCtrl
            | Key::RightCtrl
            | Key::LeftAlt
            | Key::RightAlt
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock
            | Key::LeftSuper
            | Key::RightSuper
    )
}

fn send_key(m: &mut Machine, k: Key, make: bool) {
    if k == Key::Pause {
        if make {
            m.key_codes(&[0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5]);
        }
        return;
    }
    if let Some((sc, ext)) = scancode(k) {
        let code = if make { sc } else { sc | 0x80 };
        if ext {
            m.key_codes(&[0xE0, code]);
        } else {
            m.key_codes(&[code]);
        }
    }
}

// ----------------------------------------------------------------- menu
#[derive(Clone, Copy, PartialEq)]
enum Action {
    FloppyInsert,
    FloppyEject,
    NewDisk,
    CdInsert,
    CdEject,
    Network,
    SyncHost,
    Turbo,
    Unlimited,
    Crt,
    Sounds,
    Volume,
    Capture,
    CtrlAltDel,
    Reset,
    Power,
    Quit,
}

const MENU: [Action; 17] = [
    Action::FloppyInsert,
    Action::FloppyEject,
    Action::NewDisk,
    Action::CdInsert,
    Action::CdEject,
    Action::Network,
    Action::SyncHost,
    Action::Turbo,
    Action::Unlimited,
    Action::Crt,
    Action::Sounds,
    Action::Volume,
    Action::Capture,
    Action::CtrlAltDel,
    Action::Reset,
    Action::Power,
    Action::Quit,
];

fn on_off(b: bool) -> &'static str {
    if b { "On" } else { "Off" }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}~", s.chars().take(n - 1).collect::<String>())
    }
}

struct Ui {
    cfg: Config,
    cfg_path: PathBuf,
    base: PathBuf,
    powered: bool,
    power_changed: Instant,
    monitor_on: bool,
    menu_open: bool,
    menu_sel: usize,
    osd: Option<(String, Instant)>,
    held: Vec<Key>,
    repeat_key: Option<Key>,
    repeat_at: Instant,
    mouse_was_down: bool,
    cursor_hidden: bool,
    captured: bool,
    last_mouse: Option<(f32, f32)>,
    quit: bool,
    sfx: Sfx,
    /// emulated time the machine should have reached (ns)
    emu_target: u64,
    tray: f32,
    tray_open: bool,
    last_geom: (usize, usize, bool),
    geom_changed: Instant,
}

impl Ui {
    fn label(&self, m: &mut Machine, a: Action) -> String {
        let fname = m.bus.dev.floppy[0]
            .as_ref()
            .map(|d| d.name())
            .unwrap_or_else(|| "empty".into());
        let cdname = m.bus.dev.ide[1]
            .cdrom()
            .and_then(|a| a.image.as_ref().map(|i| i.name()))
            .unwrap_or_else(|| "empty".into());
        match a {
            Action::FloppyInsert => {
                format!("Diskette A: insert...           [{}]", short(&fname, 14))
            }
            Action::FloppyEject => "Diskette A: eject".into(),
            Action::NewDisk => "New blank diskette in A: (1.44 MB)...".into(),
            Action::CdInsert => format!("CD-ROM: insert...               [{}]", short(&cdname, 14)),
            Action::CdEject => "CD-ROM: eject".into(),
            Action::Network => format!(
                "Network (NAT)                   {}",
                on_off(m.bus.dev.network_on)
            ),
            Action::SyncHost => "Write host folder (D:) now".into(),
            Action::Turbo => format!("Turbo (133 MHz / 25 MHz)        {}", on_off(m.turbo)),
            Action::Unlimited => format!(
                "Unlimited speed                 {}",
                on_off(self.cfg.unlimited_speed)
            ),
            Action::Crt => format!(
                "CRT look                        {}",
                on_off(self.cfg.crt_effect)
            ),
            Action::Sounds => format!(
                "Drive and fan sounds            {}",
                on_off(self.sfx.enabled)
            ),
            Action::Volume => format!(
                "Volume                     ◄ {:3}% ►",
                (self.cfg.volume * 100.0).round() as i32
            ),
            Action::Capture => format!("Mouse capture                   {}", on_off(self.captured)),
            Action::CtrlAltDel => "Ctrl+Alt+Del (warm boot)".into(),
            Action::Reset => "Reset button (cold boot)".into(),
            Action::Power => format!("Power button                    {}", on_off(self.powered)),
            Action::Quit => "Quit".into(),
        }
    }

    fn message(&mut self, s: impl Into<String>) {
        self.osd = Some((s.into(), Instant::now()));
    }

    fn dir(&self, which: &str) -> PathBuf {
        Config::resolve(&self.base, which).unwrap_or_else(|| self.base.clone())
    }

    fn do_action(&mut self, m: &mut Machine, win: &mut Window, a: Action) {
        match a {
            Action::FloppyInsert => {
                let pick = rfd::FileDialog::new()
                    .set_title("Diskette for drive A: (3½\" 1.44 MB)")
                    .set_directory(self.dir(&self.cfg.floppy_dir.clone()))
                    .add_filter(
                        "Diskette images",
                        &[
                            "img", "ima", "vfd", "flp", "dsk", "IMG", "IMA", "VFD", "FLP", "DSK",
                        ],
                    )
                    .add_filter("All files", &["*"])
                    .pick_file();
                if let Some(p) = pick {
                    self.insert_floppy(m, &p);
                }
            }
            Action::FloppyEject => {
                if m.bus.dev.floppy[0].is_some() {
                    m.eject_floppy();
                    self.cfg.floppy_a.clear();
                    self.message("A: ejected");
                }
            }
            Action::NewDisk => {
                let dir = self.dir(&self.cfg.floppy_dir.clone());
                let _ = std::fs::create_dir_all(&dir);
                let p = rfd::FileDialog::new()
                    .set_title("Save new diskette as")
                    .set_directory(dir)
                    .set_file_name("NEW.IMG")
                    .save_file();
                if let Some(p) = p {
                    match crate::disk::create_formatted_floppy(&p, 1_474_560) {
                        Ok(()) => self.insert_floppy(m, &p),
                        Err(e) => self.message(format!("Error: {e}")),
                    }
                }
            }
            Action::CdInsert => self.pick_cd(m),
            Action::CdEject => {
                m.eject_cd();
                self.cfg.cdrom.clear();
                self.message("CD-ROM: tray open");
            }
            Action::Network => {
                let on = !m.bus.dev.network_on;
                m.bus.dev.set_network(on);
                self.cfg.network = on;
                self.message(if on {
                    "Network (NAT) on: 10.0.2.15, gateway 10.0.2.2"
                } else {
                    "Network off (cable unplugged)"
                });
            }
            Action::SyncHost => {
                m.sync_host();
                self.message("Host folder D: written");
            }
            Action::Turbo => {
                let on = !m.turbo;
                m.set_turbo(on);
                self.cfg.turbo = on;
                self.message(if on {
                    "Turbo on: 133 MHz"
                } else {
                    "Turbo off: about 25 MHz"
                });
            }
            Action::Unlimited => {
                self.cfg.unlimited_speed = !self.cfg.unlimited_speed;
                self.emu_target = m.now();
                self.message(format!(
                    "Unlimited speed {}",
                    on_off(self.cfg.unlimited_speed).to_lowercase()
                ));
            }
            Action::Crt => self.cfg.crt_effect = !self.cfg.crt_effect,
            Action::Sounds => {
                self.sfx.enabled = !self.sfx.enabled;
                self.cfg.drive_sounds = self.sfx.enabled;
            }
            Action::Volume => {}
            Action::Capture => {
                let c = !self.captured;
                self.set_capture(win, c);
            }
            Action::CtrlAltDel => {
                if self.powered {
                    m.key_codes(&[0x1D, 0x38, 0xE0, 0x53, 0xE0, 0xD3, 0xB8, 0x9D]);
                }
            }
            Action::Reset => {
                if self.powered {
                    m.sync_host();
                    m.reset(true);
                    self.message("Reset");
                }
            }
            Action::Power => self.toggle_power(m),
            Action::Quit => self.quit = true,
        }
    }

    fn pick_cd(&mut self, m: &mut Machine) {
        m.eject_cd();
        self.sfx.cd_tray();
        let pick = rfd::FileDialog::new()
            .set_title("CD-ROM image")
            .set_directory(self.dir(&self.cfg.cdrom_dir.clone()))
            .add_filter("CD images", &["iso", "cue", "ISO", "CUE"])
            .add_filter("All files", &["*"])
            .pick_file();
        match pick {
            Some(p) => match m.insert_cd(&p) {
                Ok(()) => {
                    self.cfg.cdrom = p.to_string_lossy().to_string();
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    self.message(format!("CD-ROM: {name}"));
                }
                Err(e) => self.message(format!("CD-ROM: cannot open {}: {e}", p.display())),
            },
            None => {
                if let Some(a) = m.bus.dev.ide[1].cdrom() {
                    a.close_tray();
                }
            }
        }
    }

    fn insert_floppy(&mut self, m: &mut Machine, p: &Path) {
        if m.bus.dev.floppy[0].is_some() {
            m.eject_floppy();
        }
        match m.insert_floppy(p) {
            Ok(()) => {
                self.cfg.floppy_a = p.to_string_lossy().to_string();
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.message(format!("A: {name}"));
            }
            Err(e) => self.message(format!("A: cannot open {}: {e}", p.display())),
        }
    }

    fn toggle_power(&mut self, m: &mut Machine) {
        self.powered = !self.powered;
        self.power_changed = Instant::now();
        if self.powered {
            m.power_on();
            self.sfx.power_on();
            self.emu_target = m.now();
        } else {
            m.power_off();
            self.sfx.power_off();
            m.bus.dev.audio.clear();
        }
    }

    fn set_capture(&mut self, win: &mut Window, on: bool) {
        if on == self.captured {
            return;
        }
        self.captured = on;
        win.set_mouse_capture(on);
        win.set_cursor_visibility(!on);
        self.cursor_hidden = on;
        let _ = win.take_mouse_delta();
        self.message(if on {
            "Mouse captured - Ctrl+F12 releases it"
        } else {
            "Mouse released"
        });
    }

    fn release_all(&mut self, m: &mut Machine) {
        for k in std::mem::take(&mut self.held) {
            send_key(m, k, false);
        }
        self.repeat_key = None;
    }

    fn menu_key(&mut self, m: &mut Machine, win: &mut Window, k: Key) {
        match k {
            Key::Escape | Key::F12 => self.menu_open = false,
            Key::Up => self.menu_sel = (self.menu_sel + MENU.len() - 1) % MENU.len(),
            Key::Down => self.menu_sel = (self.menu_sel + 1) % MENU.len(),
            Key::Left | Key::Right if MENU[self.menu_sel] == Action::Volume => {
                let d = if k == Key::Left { -0.1 } else { 0.1 };
                self.cfg.volume = ((self.cfg.volume + d) * 10.0).round().clamp(0.0, 10.0) / 10.0;
                m.bus.dev.volume = self.cfg.volume;
            }
            Key::Enter | Key::NumPadEnter | Key::Space => {
                let a = MENU[self.menu_sel];
                if !matches!(
                    a,
                    Action::Volume
                        | Action::Crt
                        | Action::Sounds
                        | Action::Turbo
                        | Action::Unlimited
                        | Action::Network
                ) {
                    self.menu_open = false;
                }
                self.do_action(m, win, a);
            }
            _ => {}
        }
    }

    /// Menu geometry in scene pixels: (x, y, w, first item y, row height).
    fn menu_box() -> (usize, usize, usize, usize, usize) {
        let w = 56 * 8;
        let x = GX + (GW - w) / 2;
        let h = (MENU.len() + 6) * 16;
        let y = GY + (GH - h) / 2;
        (x, y, w, y + 3 * 16, 16)
    }

    fn draw_menu(&self, m: &mut Machine, px: &mut [u32]) {
        let (x, y, w, iy, rh) = Self::menu_box();
        let blue = rgb(0x00, 0x00, 0xAA);
        let grey = rgb(0xAA, 0xAA, 0xAA);
        let white = rgb(0xFF, 0xFF, 0xFF);
        let yellow = rgb(0xFF, 0xFF, 0x55);
        let cyan = rgb(0x00, 0xAA, 0xAA);
        let rows = MENU.len() + 6;
        let labels: Vec<String> = MENU.iter().map(|a| self.label(m, *a)).collect();
        let mut cv = Canvas { px };
        cv.fill(
            Rect::new(x + 16, y + 16, w, rows * 16),
            rgb(0x08, 0x08, 0x08),
        );
        cv.fill(Rect::new(x, y, w, rows * 16), blue);
        let cols = w / 8;
        let line =
            |l: char, mid: char, r: char| format!("{}{}{}", l, mid.to_string().repeat(cols - 2), r);
        cv.text(x, y, &line('╔', '═', '╗'), grey, 1);
        for r in 1..rows - 1 {
            cv.text(x, y + r * 16, "║", grey, 1);
            cv.text(x + w - 8, y + r * 16, "║", grey, 1);
        }
        cv.text(x, y + (rows - 1) * 16, &line('╚', '═', '╝'), grey, 1);
        let title = " PC-5x86 - Control panel ";
        cv.text(x + (w - title.len() * 8) / 2, y, title, yellow, 1);
        for (i, s) in labels.iter().enumerate() {
            let yy = iy + i * rh;
            if i == self.menu_sel {
                cv.fill(Rect::new(x + 16, yy, w - 32, rh), cyan);
                cv.text(x + 24, yy, s, 0, 1);
            } else {
                cv.text(x + 24, yy, s, white, 1);
            }
        }
        cv.text(
            x + 24,
            y + (rows - 2) * 16,
            "Arrows = select   Enter = run   Esc = back",
            grey,
            1,
        );
    }

    fn menu_hit(&self, px: f32, py: f32) -> Option<usize> {
        let (x, _, w, iy, rh) = Self::menu_box();
        if px < (x + 16) as f32 || px >= (x + w - 16) as f32 || py < iy as f32 {
            return None;
        }
        let i = ((py - iy as f32) / rh as f32) as usize;
        (i < MENU.len()).then_some(i)
    }
}

/// Map a window mouse position to scene coordinates (the scene keeps its
/// aspect ratio inside the window).
fn to_scene(win: &Window, mx: f32, my: f32) -> (f32, f32) {
    let (ww, wh) = win.get_size();
    if ww == 0 || wh == 0 {
        return (mx, my);
    }
    let s = (ww as f32 / W as f32).min(wh as f32 / H as f32);
    let ox = (ww as f32 - W as f32 * s) / 2.0;
    let oy = (wh as f32 - H as f32 * s) / 2.0;
    ((mx - ox) / s, (my - oy) / s)
}

/// The built-in mouse driver's cursor, drawn over the PC's picture.
fn draw_soft_cursor(m: &Machine, f: &mut Frame) {
    let Some((x, y)) = m.bus.dev.vga.soft_cursor else {
        return;
    };
    let (sw, sh) = (f.width as usize, f.height as usize);
    if sw == 0 || sh == 0 {
        return;
    }
    if f.text {
        let cols = (m.bus.ram[0x44A] as usize).max(1);
        let rows = (m.bus.ram[0x484] as usize + 1).max(1);
        let (cw, ch) = ((sw / cols).max(1), (sh / rows).max(1));
        for yy in (y.max(0) as usize)..((y.max(0) as usize) + ch).min(sh) {
            for xx in (x.max(0) as usize)..((x.max(0) as usize) + cw).min(sw) {
                f.pixels[yy * sw + xx] ^= 0x00FF_FFFF;
            }
        }
        return;
    }
    const ARROW: [&str; 16] = [
        ".",
        "..",
        ".#.",
        ".##.",
        ".###.",
        ".####.",
        ".#####.",
        ".######.",
        ".#######.",
        ".########.",
        ".#####....",
        ".##.##.",
        ".#..##.",
        "....##.",
        "    .##.",
        "    ....",
    ];
    for (ry, row) in ARROW.iter().enumerate() {
        for (rx, c) in row.chars().enumerate() {
            let col = match c {
                '#' => 0x00FF_FFFF,
                '.' => 0,
                _ => continue,
            };
            let (px, py) = (x as i64 + rx as i64, y as i64 + ry as i64);
            if px >= 0 && py >= 0 && (px as usize) < sw && (py as usize) < sh {
                f.pixels[py as usize * sw + px as usize] = col;
            }
        }
    }
}

// ----------------------------------------------------------------- main loop
pub fn run(mut m: Machine, cfg: Config, cfg_path: PathBuf, base: PathBuf) {
    let scale = if cfg.window_scale >= 1.9 {
        Scale::X2
    } else {
        Scale::X1
    };
    let mut win = match Window::new(
        "PC-5x86  -  AMD 5x86-133, 8 MB, S3 Trio64, Sound Blaster 16  ·  F12 = menu",
        W,
        H,
        WindowOptions {
            resize: true,
            scale,
            scale_mode: ScaleMode::AspectRatioStretch,
            ..WindowOptions::default()
        },
    ) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("pc5x86: cannot open window: {e}");
            m.power_off();
            return;
        }
    };
    win.set_target_fps(60);
    win.set_background_color(0x2A, 0x28, 0x24);

    #[cfg(feature = "audio")]
    let audio = crate::audio::Audio::open();
    #[cfg(feature = "audio")]
    if audio.is_none() {
        eprintln!("pc5x86: no sound device, running without sound");
    }

    let mut bg = vec![0u32; W * H];
    draw_scene(&mut bg);
    let mut out = vec![0u32; W * H];
    let mut frame = Frame {
        width: 0,
        height: 0,
        pixels: Vec::new(),
        blank: false,
        standby: false,
        text: true,
    };
    let mut crt = Crt::new();
    let mut sfx = Sfx::new();
    sfx.enabled = cfg.drive_sounds;
    sfx.power_on();
    let mut ui = Ui {
        cfg,
        cfg_path,
        base,
        powered: true,
        power_changed: Instant::now(),
        monitor_on: true,
        menu_open: false,
        menu_sel: 0,
        osd: None,
        held: Vec::new(),
        repeat_key: None,
        repeat_at: Instant::now(),
        mouse_was_down: false,
        cursor_hidden: false,
        captured: false,
        last_mouse: None,
        quit: false,
        sfx,
        emu_target: m.now(),
        tray: 0.0,
        tray_open: false,
        last_geom: (0, 0, true),
        geom_changed: Instant::now(),
    };
    let mut last = Instant::now();
    let mut lamps = Lamps {
        power: true,
        turbo: m.turbo,
        hdd: false,
        fd: false,
        fd_disk: false,
        cd: false,
        tray: 0.0,
        cd_disc: false,
        monitor: 1,
        mhz: 133,
    };
    let mut last_fx_hdd = 0u32;
    let mut last_fx_cd = 0u32;

    while win.is_open() && !ui.quit {
        // ------------------------------------------------------- input
        if !win.is_active() {
            if !ui.held.is_empty() {
                ui.release_all(&mut m);
            }
            if ui.captured {
                ui.set_capture(&mut win, false);
            }
        }
        let gone: Vec<Key> = ui
            .held
            .iter()
            .copied()
            .filter(|k| !win.is_key_down(*k))
            .collect();
        for k in gone {
            ui.held.retain(|h| *h != k);
            send_key(&mut m, k, false);
            if ui.repeat_key == Some(k) {
                ui.repeat_key = None;
            }
        }
        let ctrl = win.is_key_down(Key::LeftCtrl) || win.is_key_down(Key::RightCtrl);
        for k in win.get_keys_pressed(KeyRepeat::No) {
            if k == Key::F12 {
                if ctrl {
                    ui.set_capture(&mut win, false);
                } else {
                    ui.release_all(&mut m);
                    ui.menu_open = !ui.menu_open;
                    if ui.menu_open {
                        ui.set_capture(&mut win, false);
                    }
                }
                continue;
            }
            if ui.menu_open {
                ui.menu_key(&mut m, &mut win, k);
                continue;
            }
            if !ui.powered {
                continue;
            }
            // macOS reports Caps Lock as held while the lock is on: each
            // change of the lock is one press of the key
            if cfg!(target_os = "macos") && k == Key::CapsLock {
                send_key(&mut m, k, true);
                send_key(&mut m, k, false);
                continue;
            }
            send_key(&mut m, k, true);
            if !ui.held.contains(&k) {
                ui.held.push(k);
            }
            if !is_modifier(k) {
                ui.repeat_key = Some(k);
                ui.repeat_at = Instant::now() + Duration::from_millis(500);
            }
        }
        if ui.menu_open {
            for k in win.get_keys_pressed(KeyRepeat::Yes) {
                if matches!(k, Key::Up | Key::Down)
                    && win.is_key_down(k)
                    && !win.is_key_pressed(k, KeyRepeat::No)
                {
                    ui.menu_key(&mut m, &mut win, k);
                }
            }
        }
        for k in win.get_keys_released() {
            if cfg!(target_os = "macos") && k == Key::CapsLock {
                if ui.powered && !ui.menu_open {
                    send_key(&mut m, k, true);
                    send_key(&mut m, k, false);
                }
                continue;
            }
            if let Some(i) = ui.held.iter().position(|h| *h == k) {
                ui.held.remove(i);
                send_key(&mut m, k, false);
            }
            if ui.repeat_key == Some(k) {
                ui.repeat_key = None;
            }
        }
        if let Some(k) = ui.repeat_key
            && Instant::now() >= ui.repeat_at
        {
            // typematic: 10.9 characters per second after 500 ms
            send_key(&mut m, k, true);
            ui.repeat_at += Duration::from_micros(91_700);
            if ui.repeat_at < Instant::now() {
                ui.repeat_at = Instant::now() + Duration::from_micros(91_700);
            }
        }

        // ------------------------------------------------------- mouse
        let presses = win.take_mouse_presses();
        let held_b = (win.get_mouse_down(MouseButton::Left) as u8)
            | ((win.get_mouse_down(MouseButton::Right) as u8) << 1)
            | ((win.get_mouse_down(MouseButton::Middle) as u8) << 2);
        let buttons = held_b | presses;
        let down = buttons & 1 != 0;
        let pos = win
            .get_unscaled_mouse_pos(MouseMode::Discard)
            .map(|(x, y)| to_scene(&win, x, y));
        let glass = Rect::new(GX, GY, GW, GH);
        let on_glass = pos.map(|(x, y)| glass.contains(x, y)).unwrap_or(false);
        let hover_ok = !m.ps2_mouse_in_use()
            && m.bios.mouse.used
            && m.bios.mouse.enabled
            && m.bios.mouse.installed;
        if ui.captured {
            let (dx, dy) = win.take_mouse_delta();
            let (ww, _) = win.get_size();
            let s = (W as f32 / ww.max(1) as f32).max(0.25);
            if ui.powered {
                m.mouse_relative((dx * s) as f64, (dy * s) as f64, buttons);
            }
        } else {
            let clickable = [
                BAY_CD, CD_EJECT, BAY_FD, BTN_POWER, BTN_TURBO, BTN_RESET, MON_BTN,
            ];
            let over_ui = pos
                .map(|(x, y)| clickable.iter().any(|r| r.contains(x, y)))
                .unwrap_or(false);
            win.set_cursor_style(if over_ui && !ui.menu_open {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Arrow
            });
            let hover = ui.powered && !ui.menu_open && on_glass && hover_ok;
            if ui.cursor_hidden != hover {
                win.set_cursor_visibility(!hover);
                ui.cursor_hidden = hover;
            }
            if hover {
                let (x, y) = pos.unwrap();
                let fx = ((x - GX as f32) / GW as f32) as f64;
                let fy = ((y - GY as f32) / GH as f32) as f64;
                let (dfx, dfy) = match ui.last_mouse {
                    Some((lx, ly)) => {
                        (((x - lx) / GW as f32) as f64, ((y - ly) / GH as f32) as f64)
                    }
                    None => (0.0, 0.0),
                };
                m.mouse_absolute(fx, fy, dfx, dfy, buttons);
                ui.last_mouse = Some((x, y));
            } else if ui.last_mouse.take().is_some() {
                m.mouse_absolute(-1.0, -1.0, 0.0, 0.0, 0);
            }
            if down
                && !ui.mouse_was_down
                && let Some((x, y)) = pos
            {
                if ui.menu_open {
                    if let Some(i) = ui.menu_hit(x, y) {
                        ui.menu_sel = i;
                        ui.menu_key(&mut m, &mut win, Key::Enter);
                    } else if !glass.contains(x, y) {
                        ui.menu_open = false;
                    }
                } else if CD_EJECT.contains(x, y) {
                    let open = m.bus.dev.ide[1]
                        .cdrom()
                        .map(|a| a.tray_open)
                        .unwrap_or(false);
                    if open {
                        if let Some(a) = m.bus.dev.ide[1].cdrom() {
                            a.close_tray();
                        }
                    } else {
                        m.eject_cd();
                        ui.cfg.cdrom.clear();
                    }
                } else if BAY_CD.contains(x, y) {
                    let has = m.bus.dev.ide[1]
                        .cdrom()
                        .map(|a| a.image.is_some())
                        .unwrap_or(false);
                    if has {
                        m.eject_cd();
                        ui.cfg.cdrom.clear();
                        ui.message("CD-ROM: tray open");
                    } else {
                        ui.pick_cd(&mut m);
                    }
                } else if BAY_FD.contains(x, y) {
                    let a = if m.bus.dev.floppy[0].is_some() {
                        Action::FloppyEject
                    } else {
                        Action::FloppyInsert
                    };
                    ui.do_action(&mut m, &mut win, a);
                } else if BTN_POWER.contains(x, y) {
                    ui.do_action(&mut m, &mut win, Action::Power);
                } else if BTN_TURBO.contains(x, y) {
                    ui.do_action(&mut m, &mut win, Action::Turbo);
                } else if BTN_RESET.contains(x, y) {
                    ui.do_action(&mut m, &mut win, Action::Reset);
                } else if MON_BTN.contains(x, y) {
                    ui.monitor_on = !ui.monitor_on;
                    if ui.monitor_on {
                        ui.sfx.power_on();
                        ui.sfx.power = ui.powered;
                        ui.power_changed = Instant::now();
                    }
                } else if on_glass && ui.powered && !hover_ok {
                    ui.set_capture(&mut win, true);
                }
            }
        }
        ui.mouse_was_down = down;

        // ------------------------------------------------------- emulate
        let now = Instant::now();
        let dt = (now - last).as_secs_f64().min(0.1);
        last = now;
        if ui.powered {
            if ui.cfg.unlimited_speed {
                let budget = Instant::now() + Duration::from_millis(14);
                while Instant::now() < budget {
                    let t = m.now() + 2_000_000;
                    m.run_until(t);
                }
                ui.emu_target = m.now();
            } else {
                ui.emu_target += (dt * 1e9) as u64;
                // never fall more than 100 ms behind (slow host)
                ui.emu_target = ui.emu_target.max(m.now()).min(m.now() + 100_000_000);
                let budget = Instant::now() + Duration::from_millis(40);
                while m.now() < ui.emu_target && Instant::now() < budget {
                    let t = (m.now() + 4_000_000).min(ui.emu_target);
                    m.run_until(t);
                }
                if m.now() < ui.emu_target {
                    ui.emu_target = m.now();
                }
            }
            m.periodic_host();
            if m.bios.power_off_request {
                m.bios.power_off_request = false;
                ui.toggle_power(&mut m);
                ui.message("It is now safe to turn off your computer");
            }
        }
        // mechanical sounds follow the drives
        let fx = &mut m.bus.dev.fx;
        ui.sfx.floppy_motor = fx.floppy_motor;
        if fx.floppy_steps > 0 {
            ui.sfx.floppy_seek(fx.floppy_steps);
            fx.floppy_steps = 0;
        }
        if fx.floppy_reads > 0 {
            ui.sfx.floppy_read();
            fx.floppy_reads = 0;
        }
        if fx.hdd_seeks != last_fx_hdd {
            ui.sfx.hdd_seek(fx.hdd_seeks.wrapping_sub(last_fx_hdd));
            last_fx_hdd = fx.hdd_seeks;
        }
        if fx.cd_seeks != last_fx_cd {
            ui.sfx.cd_seek(fx.cd_seeks.wrapping_sub(last_fx_cd));
            last_fx_cd = fx.cd_seeks;
        }
        let emu_now = m.now();
        let cd_active = emu_now < m.bus.dev.fx.cd_led;
        if !cd_active && emu_now > m.bus.dev.fx.cd_led + 20_000_000_000 {
            ui.sfx.cd_spin = false;
        }
        // the tray follows the drive (eject by the guest or the button)
        let tray_open = m.bus.dev.ide[1]
            .cdrom()
            .map(|a| a.tray_open)
            .unwrap_or(false);
        if tray_open != ui.tray_open {
            ui.tray_open = tray_open;
            ui.sfx.cd_tray();
        }
        let tray_target = if tray_open { 1.0 } else { 0.0 };
        ui.tray += (tray_target - ui.tray).clamp(-(dt as f32) * 1.6, dt as f32 * 1.6);

        // sound: emulator output plus the mechanical noises
        {
            let vol = ui.cfg.volume;
            let a = &mut m.bus.dev.audio;
            for fr in a.chunks_mut(2) {
                let s = ui.sfx.sample(AUDIO_RATE as f32) * vol;
                for v in fr.iter_mut() {
                    *v += s;
                }
            }
            if a.is_empty() && !ui.powered {
                // keep the degauss and spin-down audible while off
                let n = (dt * AUDIO_RATE as f64) as usize;
                for _ in 0..n.min(8192) {
                    let s = ui.sfx.sample(AUDIO_RATE as f32) * vol;
                    a.push(s);
                    a.push(s);
                }
            }
        }
        #[cfg(feature = "audio")]
        if let Some(au) = &audio
            && !m.bus.dev.audio.is_empty()
        {
            au.push(&m.bus.dev.audio);
        }
        m.bus.dev.audio.clear();

        // ------------------------------------------------------- draw
        out.copy_from_slice(&bg);
        let since = ui.power_changed.elapsed().as_secs_f32();
        let monitor_state;
        if ui.powered && ui.monitor_on {
            m.bus.dev.vga.render(&mut frame);
            let (sw, sh) = (frame.width as usize, frame.height as usize);
            if frame.standby {
                monitor_state = 2;
            } else {
                monitor_state = 1;
            }
            let geom = (sw, sh, frame.text);
            if geom != ui.last_geom {
                ui.last_geom = geom;
                ui.geom_changed = Instant::now();
            }
            let sw_t = ui.geom_changed.elapsed().as_secs_f32();
            let warm = (since / 1.6).clamp(0.0, 1.0).powf(0.6);
            if frame.blank || frame.standby || sw == 0 || sh == 0 || sw_t < 0.12 {
                // no picture (blanked, stand-by, or the monitor resynchronising)
                crt.draw(&mut out, &[0], 1, 1, ui.cfg.crt_effect, warm, 0, None);
            } else {
                draw_soft_cursor(&m, &mut frame);
                let shift = if sw_t < 0.35 {
                    ((0.35 - sw_t) / 0.23 * 6.0) as i32
                } else {
                    0
                };
                crt.draw(
                    &mut out,
                    &frame.pixels,
                    sw,
                    sh,
                    ui.cfg.crt_effect,
                    warm,
                    shift,
                    None,
                );
            }
        } else if since < 0.45
            && (ui.powered || !ui.monitor_on || since < 0.45)
            && lamps.monitor != 0
        {
            crt.draw(
                &mut out,
                &[0],
                1,
                1,
                ui.cfg.crt_effect,
                1.0,
                0,
                Some(since / 0.45),
            );
            monitor_state = lamps.monitor;
        } else {
            crt.draw(&mut out, &[0], 1, 1, ui.cfg.crt_effect, 0.0, 0, None);
            monitor_state = if ui.monitor_on && !ui.powered { 2 } else { 0 };
        }
        let fx = &m.bus.dev.fx;
        lamps.power = ui.powered;
        lamps.turbo = m.turbo;
        lamps.mhz = if m.turbo { 133 } else { 25 };
        lamps.hdd = ui.powered && emu_now < fx.hdd_led;
        lamps.fd = ui.powered && (fx.floppy_motor || emu_now < fx.floppy_led);
        lamps.fd_disk = m.bus.dev.floppy[0].is_some();
        lamps.cd = ui.powered && cd_active;
        lamps.tray = ui.tray;
        lamps.cd_disc = m.bus.dev.ide[1]
            .cdrom()
            .map(|a| a.image.is_some())
            .unwrap_or(false);
        lamps.monitor = if ui.monitor_on {
            monitor_state.max(if ui.powered { 1 } else { 2 })
        } else {
            0
        };
        draw_dynamic(&mut out, &lamps);

        if let Some((s, t)) = &ui.osd {
            if t.elapsed() < Duration::from_millis(2500) && ui.monitor_on {
                let s = s.clone();
                draw_text(&mut out, GX + 26, GY + 22, &s, 0, 1);
                draw_text(&mut out, GX + 24, GY + 20, &s, rgb(0x60, 0xFF, 0x70), 1);
            } else {
                ui.osd = None;
            }
        }
        if ui.menu_open {
            ui.draw_menu(&mut m, &mut out);
        }
        if win.update_with_buffer(&out, W, H).is_err() {
            break;
        }
    }

    if ui.captured {
        win.set_mouse_capture(false);
    }
    m.power_off();
    let mut cfg = ui.cfg.clone();
    cfg.turbo = m.turbo;
    cfg.network = m.bus.dev.network_on;
    cfg.save(&ui.cfg_path);
    let _ = std::fs::write(ui.base.join("cmos.bin"), m.bus.dev.cmos.ram);
}
