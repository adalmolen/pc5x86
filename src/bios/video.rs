//! Video BIOS (INT 10h) for the S3 Trio64-class adapter: VGA modes,
//! text output, fonts, palette, and VESA BIOS Extensions 2.0.
//!
//! Modes are set by programming the registers from parameter tables, the
//! way a real VGA BIOS does; text and graphics output then write video
//! memory directly in the layout the adapter uses.

use super::*;

pub static FONT8: &[u8; 2048] = include_bytes!("../../assets/font8x8.bin");
pub static FONT14: &[u8; 3584] = include_bytes!("../../assets/font8x14.bin");
pub static FONT16: &[u8; 4096] = include_bytes!("../../assets/font8x16.bin");

// video ROM layout (segment C000)
pub const OFF_INT10: u16 = 0x0100;
const OFF_VESA_WIN: u16 = 0x0110;
const OFF_SAVE_PTR: u16 = 0x0200;
/// replays the register writes of a mode set with real OUTs, then IRET
const OFF_REPLAY: u16 = 0x0120;
const OFF_PARAMS: u16 = 0x0300; // 64-byte VGA parameter tables
const OFF_FUNC_TABLE: u16 = 0x0B00;
const OFF_OEM: u16 = 0x0B20;
const OFF_VENDOR: u16 = 0x0B40;
const OFF_PRODUCT: u16 = 0x0B60;
const OFF_REV: u16 = 0x0B80;
const OFF_MODES: u16 = 0x0BA0;
pub const OFF_FONT8: u16 = 0x1000;
const OFF_FONT14: u16 = 0x1800;
const OFF_FONT16: u16 = 0x2800;
pub const OFF_VPT: u16 = 0x3800;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Text,
    Cga2,
    Cga4,
    Planar,
    Chain4,
    Lin8,
    Lin16,
}

struct StdMode {
    mode: u8,
    cols: u8,
    rows: u8,
    ch: u8,
    page: u16,
    seq: [u8; 4],
    misc: u8,
    crtc: [u8; 25],
    attr: [u8; 20],
    gc: [u8; 9],
    kind: Kind,
    w: u16,
    h: u16,
}

const A_TEXT: [u8; 20] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x0C, 0x00, 0x0F, 0x08];
const A_MONO: [u8; 20] = [0x00, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x10, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x0E, 0x00, 0x0F, 0x08];
const A_G16: [u8; 20] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x01, 0x00, 0x0F, 0x00];
const A_EGA: [u8; 20] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x01, 0x00, 0x0F, 0x00];
const G_TEXT: [u8; 9] = [0, 0, 0, 0, 0, 0x10, 0x0E, 0x0F, 0xFF];
const G_PLANAR: [u8; 9] = [0, 0, 0, 0, 0, 0x00, 0x05, 0x0F, 0xFF];
const C_TEXT80: [u8; 25] = [0x5F, 0x4F, 0x50, 0x82, 0x55, 0x81, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x28, 0x1F, 0x96, 0xB9, 0xA3, 0xFF];
const C_TEXT40: [u8; 25] = [0x2D, 0x27, 0x28, 0x90, 0x2B, 0xA0, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x14, 0x1F, 0x96, 0xB9, 0xA3, 0xFF];
const C_TEXT80_350: [u8; 25] = [0x5F, 0x4F, 0x50, 0x82, 0x55, 0x81, 0xBF, 0x1F, 0x00, 0x4D, 0x0B, 0x0C, 0, 0, 0, 0, 0x83, 0x85, 0x5D, 0x28, 0x1F, 0x63, 0xBA, 0xA3, 0xFF];
const C_TEXT40_350: [u8; 25] = [0x2D, 0x27, 0x28, 0x90, 0x2B, 0xA0, 0xBF, 0x1F, 0x00, 0x4D, 0x0B, 0x0C, 0, 0, 0, 0, 0x83, 0x85, 0x5D, 0x14, 0x1F, 0x63, 0xBA, 0xA3, 0xFF];
const C_350G: [u8; 25] = [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x40, 0x00, 0x00, 0, 0, 0, 0, 0x83, 0x85, 0x5D, 0x28, 0x0F, 0x63, 0xBA, 0xE3, 0xFF];
const C_480G: [u8; 25] = [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0x0B, 0x3E, 0x00, 0x40, 0x00, 0x00, 0, 0, 0, 0, 0xEA, 0x8C, 0xDF, 0x28, 0x00, 0xE7, 0x04, 0xE3, 0xFF];

static STD_MODES: [StdMode; 15] = [
    StdMode { mode: 0x00, cols: 40, rows: 25, ch: 16, page: 0x0800, seq: [0x08, 0x03, 0x00, 0x02], misc: 0x67, crtc: C_TEXT40, attr: A_TEXT, gc: G_TEXT, kind: Kind::Text, w: 40, h: 25 },
    StdMode { mode: 0x01, cols: 40, rows: 25, ch: 16, page: 0x0800, seq: [0x08, 0x03, 0x00, 0x02], misc: 0x67, crtc: C_TEXT40, attr: A_TEXT, gc: G_TEXT, kind: Kind::Text, w: 40, h: 25 },
    StdMode { mode: 0x02, cols: 80, rows: 25, ch: 16, page: 0x1000, seq: [0x00, 0x03, 0x00, 0x02], misc: 0x67, crtc: C_TEXT80, attr: A_TEXT, gc: G_TEXT, kind: Kind::Text, w: 80, h: 25 },
    StdMode { mode: 0x03, cols: 80, rows: 25, ch: 16, page: 0x1000, seq: [0x00, 0x03, 0x00, 0x02], misc: 0x67, crtc: C_TEXT80, attr: A_TEXT, gc: G_TEXT, kind: Kind::Text, w: 80, h: 25 },
    StdMode {
        mode: 0x04,
        cols: 40,
        rows: 25,
        ch: 8,
        page: 0x4000,
        seq: [0x09, 0x03, 0x00, 0x02],
        misc: 0x63,
        crtc: [0x2D, 0x27, 0x28, 0x90, 0x2B, 0x80, 0xBF, 0x1F, 0x00, 0xC1, 0x00, 0x00, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x14, 0x00, 0x96, 0xB9, 0xA2, 0xFF],
        attr: [0x00, 0x13, 0x15, 0x17, 0x02, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x01, 0x00, 0x03, 0x00],
        gc: [0, 0, 0, 0, 0, 0x30, 0x0F, 0x0F, 0xFF],
        kind: Kind::Cga4,
        w: 320,
        h: 200,
    },
    StdMode {
        mode: 0x05,
        cols: 40,
        rows: 25,
        ch: 8,
        page: 0x4000,
        seq: [0x09, 0x03, 0x00, 0x02],
        misc: 0x63,
        crtc: [0x2D, 0x27, 0x28, 0x90, 0x2B, 0x80, 0xBF, 0x1F, 0x00, 0xC1, 0x00, 0x00, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x14, 0x00, 0x96, 0xB9, 0xA2, 0xFF],
        attr: [0x00, 0x13, 0x15, 0x17, 0x02, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x01, 0x00, 0x03, 0x00],
        gc: [0, 0, 0, 0, 0, 0x30, 0x0F, 0x0F, 0xFF],
        kind: Kind::Cga4,
        w: 320,
        h: 200,
    },
    StdMode {
        mode: 0x06,
        cols: 80,
        rows: 25,
        ch: 8,
        page: 0x4000,
        seq: [0x01, 0x01, 0x00, 0x06],
        misc: 0x63,
        crtc: [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0xC1, 0x00, 0x00, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x28, 0x00, 0x96, 0xB9, 0xC2, 0xFF],
        attr: [0x00, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x01, 0x00, 0x01, 0x00],
        gc: [0, 0, 0, 0, 0, 0x00, 0x0D, 0x0F, 0xFF],
        kind: Kind::Cga2,
        w: 640,
        h: 200,
    },
    StdMode {
        mode: 0x07,
        cols: 80,
        rows: 25,
        ch: 16,
        page: 0x1000,
        seq: [0x00, 0x03, 0x00, 0x02],
        misc: 0x66,
        crtc: [0x5F, 0x4F, 0x50, 0x82, 0x55, 0x81, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x28, 0x0F, 0x96, 0xB9, 0xA3, 0xFF],
        attr: A_MONO,
        gc: [0, 0, 0, 0, 0, 0x10, 0x0A, 0x0F, 0xFF],
        kind: Kind::Text,
        w: 80,
        h: 25,
    },
    StdMode {
        mode: 0x0D,
        cols: 40,
        rows: 25,
        ch: 8,
        page: 0x2000,
        seq: [0x09, 0x0F, 0x00, 0x06],
        misc: 0x63,
        crtc: [0x2D, 0x27, 0x28, 0x90, 0x2B, 0x80, 0xBF, 0x1F, 0x00, 0xC0, 0x00, 0x00, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x14, 0x00, 0x96, 0xB9, 0xE3, 0xFF],
        attr: A_G16,
        gc: G_PLANAR,
        kind: Kind::Planar,
        w: 320,
        h: 200,
    },
    StdMode {
        mode: 0x0E,
        cols: 80,
        rows: 25,
        ch: 8,
        page: 0x4000,
        seq: [0x01, 0x0F, 0x00, 0x06],
        misc: 0x63,
        crtc: [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0xC0, 0x00, 0x00, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x28, 0x00, 0x96, 0xB9, 0xE3, 0xFF],
        attr: A_G16,
        gc: G_PLANAR,
        kind: Kind::Planar,
        w: 640,
        h: 200,
    },
    StdMode {
        mode: 0x0F,
        cols: 80,
        rows: 25,
        ch: 14,
        page: 0x8000,
        seq: [0x01, 0x0F, 0x00, 0x06],
        misc: 0xA2,
        crtc: C_350G,
        attr: [0x00, 0x08, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x0B, 0x00, 0x05, 0x00],
        gc: G_PLANAR,
        kind: Kind::Planar,
        w: 640,
        h: 350,
    },
    StdMode { mode: 0x10, cols: 80, rows: 25, ch: 14, page: 0x8000, seq: [0x01, 0x0F, 0x00, 0x06], misc: 0xA3, crtc: C_350G, attr: A_EGA, gc: G_PLANAR, kind: Kind::Planar, w: 640, h: 350 },
    StdMode {
        mode: 0x11,
        cols: 80,
        rows: 30,
        ch: 16,
        page: 0xA000,
        seq: [0x01, 0x0F, 0x00, 0x06],
        misc: 0xE3,
        crtc: [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0x0B, 0x3E, 0x00, 0x40, 0x00, 0x00, 0, 0, 0, 0, 0xEA, 0x8C, 0xDF, 0x28, 0x00, 0xE7, 0x04, 0xC3, 0xFF],
        attr: [0x00, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x01, 0x00, 0x0F, 0x00],
        gc: G_PLANAR,
        kind: Kind::Planar,
        w: 640,
        h: 480,
    },
    StdMode { mode: 0x12, cols: 80, rows: 30, ch: 16, page: 0xA000, seq: [0x01, 0x0F, 0x00, 0x06], misc: 0xE3, crtc: C_480G, attr: A_EGA, gc: G_PLANAR, kind: Kind::Planar, w: 640, h: 480 },
    StdMode {
        mode: 0x13,
        cols: 40,
        rows: 25,
        ch: 8,
        page: 0x2000,
        seq: [0x01, 0x0F, 0x00, 0x0E],
        misc: 0x63,
        crtc: [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x41, 0x00, 0x00, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x28, 0x40, 0x96, 0xB9, 0xA3, 0xFF],
        attr: [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x41, 0x00, 0x0F, 0x00],
        gc: [0, 0, 0, 0, 0, 0x40, 0x05, 0x0F, 0xFF],
        kind: Kind::Chain4,
        w: 320,
        h: 200,
    },
];

fn std_mode(m: u8) -> Option<&'static StdMode> {
    STD_MODES.iter().find(|s| s.mode == m)
}

// ------------------------------------------------------------ VESA modes

#[derive(Clone, Copy)]
struct VMode {
    num: u16,
    w: u16,
    h: u16,
    bpp: u8,
}

const VESA_MODES: [VMode; 15] = [
    VMode { num: 0x100, w: 640, h: 400, bpp: 8 },
    VMode { num: 0x101, w: 640, h: 480, bpp: 8 },
    VMode { num: 0x102, w: 800, h: 600, bpp: 4 },
    VMode { num: 0x103, w: 800, h: 600, bpp: 8 },
    VMode { num: 0x104, w: 1024, h: 768, bpp: 4 },
    VMode { num: 0x105, w: 1024, h: 768, bpp: 8 },
    VMode { num: 0x110, w: 640, h: 480, bpp: 15 },
    VMode { num: 0x111, w: 640, h: 480, bpp: 16 },
    VMode { num: 0x113, w: 800, h: 600, bpp: 15 },
    VMode { num: 0x114, w: 800, h: 600, bpp: 16 },
    VMode { num: 0x112, w: 640, h: 480, bpp: 32 },
    VMode { num: 0x115, w: 800, h: 600, bpp: 32 },
    VMode { num: 0x116, w: 1024, h: 768, bpp: 15 },
    VMode { num: 0x117, w: 1024, h: 768, bpp: 16 },
    VMode { num: 0x118, w: 1024, h: 768, bpp: 32 },
];

fn vesa_mode(n: u16) -> Option<VMode> {
    let n = n & 0x1FF;
    if n == 0x6A {
        return Some(VESA_MODES[2]);
    }
    VESA_MODES.iter().copied().find(|m| m.num == n)
}

impl VMode {
    fn bytes_pp(&self) -> u32 {
        match self.bpp {
            4 => 1,
            8 => 1,
            32 => 4,
            _ => 2,
        }
    }
    fn pitch(&self) -> u32 {
        if self.bpp == 4 { self.w as u32 / 8 } else { self.w as u32 * self.bytes_pp() }
    }
    fn kind(&self) -> Kind {
        match self.bpp {
            4 => Kind::Planar,
            8 => Kind::Lin8,
            _ => Kind::Lin16,
        }
    }
}

/// CRTC timings (misc, crtc) for the SVGA resolutions.
fn svga_timing(w: u16, h: u16) -> (u8, [u8; 25], [u8; 2]) {
    match (w, h) {
        (640, 400) => (0x63, [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x40, 0, 0, 0, 0, 0, 0, 0x9C, 0x8E, 0x8F, 0x50, 0x00, 0x96, 0xB9, 0xE3, 0xFF], [0, 0]),
        (640, 480) => (0xE3, [0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0x0B, 0x3E, 0x00, 0x40, 0, 0, 0, 0, 0, 0, 0xEA, 0x8C, 0xDF, 0x50, 0x00, 0xE7, 0x04, 0xE3, 0xFF], [0, 0]),
        // 40 MHz: SR12 = 2A, SR13 = 41
        (800, 600) => (0x2F, [0x7F, 0x63, 0x64, 0x83, 0x69, 0x19, 0x72, 0xF0, 0x00, 0x60, 0, 0, 0, 0, 0, 0, 0x59, 0x0D, 0x57, 0x64, 0x00, 0x58, 0x73, 0xE3, 0xFF], [0x2A, 0x41]),
        // 65 MHz: SR12 = 29, SR13 = 62
        _ => (0xEF, [0xA3, 0x7F, 0x80, 0x87, 0x83, 0x94, 0x24, 0xFD, 0x00, 0x60, 0, 0, 0, 0, 0, 0, 0x03, 0x09, 0xFF, 0x80, 0x00, 0x00, 0x25, 0xE3, 0xFF], [0x29, 0x62]),
    }
}

// ------------------------------------------------------------ register replay

/// push ax / push dx / push bx
/// l: mov dx,0E6h / in ax,dx / test ax,ax / jz e / mov bx,ax / in al,dx
///    mov dx,bx / test dh,80h / jz o / and dh,7Fh / in al,dx / jmp l
/// o: out dx,al / jmp l
/// e: pop bx / pop dx / pop ax / iret
// push ax,dx,bx,cx,di,es / cld
// l: mov dx,0E6h / in ax,dx / test ax,ax / jz e
//    mov bx,ax / in al,dx / cmp bh,40h / jne p
//    cmp bl,1 / jne m2 / stosb / jmp l            ; 4001: store AL
// m2: in ax,dx / cmp bl,2 / jne m3
//    mov bx,ax / in ax,dx / mov cx,ax / mov ax,bx
//    rep stosw / jmp l                            ; 4002: fill words
// m3: mov es,ax / xor di,di / jmp l               ; 4003: ES:DI = seg:0
// p: mov dx,bx / test dh,80h / jz o / and dh,7Fh / in al,dx / jmp l
// o: out dx,al / jmp l
// e: pop es,di,cx,bx,dx,ax / iret
const REPLAY_CODE: [u8; 77] = [
    0x50, 0x52, 0x53, 0x51, 0x57, 0x06, 0xFC, 0xBA, 0xE6, 0x00, 0xED, 0x85, 0xC0, 0x74, 0x37, 0x8B, 0xD8, 0xEC, 0x80, 0xFF, 0x40, 0x75, 0x1F, 0x80, 0xFB, 0x01, 0x75, 0x03, 0xAA, 0xEB, 0xE8, 0xED, 0x80, 0xFB, 0x02, 0x75, 0x0B, 0x8B, 0xD8, 0xED, 0x8B, 0xC8, 0x8B, 0xC3, 0xF3, 0xAB, 0xEB, 0xD7, 0x8E, 0xC0, 0x33, 0xFF, 0xEB, 0xD1, 0x8B, 0xD3, 0xF6, 0xC6, 0x80, 0x74, 0x06, 0x80, 0xE6, 0x7F, 0xEC, 0xEB, 0xC4, 0xEE, 0xEB, 0xC1, 0x07, 0x5F, 0x59, 0x5B, 0x5A, 0x58, 0xCF,
];
/// pseudo ports in the replay list (see [`REPLAY_CODE`])
const REPLAY_STORE: u16 = 0x4001;
const REPLAY_FILL: u16 = 0x4002;
const REPLAY_SEG: u16 = 0x4003;

/// What a mode set made from a DOS box (virtual-8086 mode) adds to the
/// replayed register writes: everything the BIOS would otherwise have
/// written to the adapter directly.
struct ReplayExtra {
    font: Option<(&'static [u8], usize)>,
    /// segment, words, value
    clear: Option<(u16, u16, u16)>,
}

/// Queue the complete standard VGA register state for [`REPLAY_CODE`].
fn queue_replay(bus: &mut Bus, extra: Option<ReplayExtra>) {
    let v = &bus.dev.vga;
    let mut q: Vec<(u16, u8)> = Vec::with_capacity(900);
    let mut args: Vec<(usize, u16)> = Vec::new();
    let crt: u16 = if v.misc & 1 != 0 { 0x3D4 } else { 0x3B4 };
    if extra.is_some() {
        // S3 extensions back to VGA compatibility (see `program`)
        q.extend([(crt, 0x38), (crt + 1, 0x48), (crt, 0x39), (crt + 1, 0xA5)]);
        for r in [0x31u8, 0x35, 0x3A, 0x43, 0x45, 0x50, 0x51, 0x53, 0x58, 0x5D, 0x5E, 0x67, 0x69, 0x6A] {
            q.extend([(crt, r), (crt + 1, v.crtc[r as usize])]);
        }
        q.extend([(crt, 0x38), (crt + 1, v.crtc[0x38]), (crt, 0x39), (crt + 1, v.crtc[0x39])]);
        q.extend([(0x3C4, 0x08), (0x3C5, 0x06)]);
        for r in [0x0Du8, 0x12, 0x13] {
            q.extend([(0x3C4, r), (0x3C5, v.seq[r as usize])]);
        }
        q.extend([(0x3C4, 0x08), (0x3C5, v.seq[8])]);
    }
    q.push((0x3C2, v.misc));
    for i in 0..5u8 {
        q.push((0x3C4, i));
        q.push((0x3C5, v.seq[i as usize]));
    }
    q.push((crt, 0x11));
    q.push((crt + 1, v.crtc[0x11] & 0x7F));
    for i in 0..0x19u8 {
        q.push((crt, i));
        q.push((crt + 1, v.crtc[i as usize]));
    }
    for i in 0..9u8 {
        q.push((0x3CE, i));
        q.push((0x3CF, v.gc[i as usize]));
    }
    q.push((0x8000 | (crt + 6), 0));
    for i in 0..0x15u8 {
        q.push((0x3C0, i));
        q.push((0x3C0, v.attr[i as usize]));
    }
    q.push((0x3C0, 0x20));
    q.push((0x3C6, v.dac_mask));
    q.push((0x3C8, 0));
    for p in v.pal.iter() {
        for &c in p {
            q.push((0x3C9, c));
        }
    }
    let (font, clear) = match extra {
        Some(e) => (e.font, e.clear),
        None => (None, None),
    };
    if let Some((sg, n, val)) = clear {
        q.push((REPLAY_SEG, 0));
        args.push((q.len() - 1, sg));
        q.push((REPLAY_FILL, 0));
        args.push((q.len() - 1, val));
        args.push((q.len() - 1, n));
    }
    if let Some((f, h)) = font {
        q.push((REPLAY_SEG, 0));
        args.push((q.len() - 1, 0xA000));
        // load the text font into plane 2 with ordinary port and memory
        // writes, so a host that virtualises the adapter keeps it too
        let (s2, s4, g5, g6) = (v.seq[2], v.seq[4], v.gc[5], v.gc[6]);
        q.extend([(0x3C4, 2), (0x3C5, 4), (0x3C4, 4), (0x3C5, 7), (0x3CE, 5), (0x3CF, 0), (0x3CE, 6), (0x3CF, 4)]);
        for ch in 0..256 {
            for r in 0..32 {
                q.push((REPLAY_STORE, if r < h { f[ch * h + r] } else { 0 }));
            }
        }
        q.extend([(0x3C4, 2), (0x3C5, s2), (0x3C4, 4), (0x3C5, s4), (0x3CE, 5), (0x3CF, g5), (0x3CE, 6), (0x3CF, g6)]);
    }
    let r = &mut bus.dev.vga_replay;
    r.clear();
    let mut ai = 0;
    for (k, (port, val)) in q.into_iter().enumerate() {
        r.extend(port.to_le_bytes());
        r.push_back(val);
        while ai < args.len() && args[ai].0 == k {
            r.extend(args[ai].1.to_le_bytes());
            ai += 1;
        }
    }
    r.extend([0, 0]);
}

// ------------------------------------------------------------ state

pub struct VideoState {
    /// current VESA mode (0 = a standard VGA mode)
    pub vesa: u16,
    /// scan lines for the next text mode set (0 = 200, 1 = 350, 2 = 400)
    scanlines: u8,
    /// AH=12h BL=31h: load the default palette on mode set
    pal_load: bool,
    /// AH=12h BL=33h: grey summing
    grey: bool,
    cursor_emul: bool,
    /// number of INT 10h calls (statistics)
    pub calls: u64,
}

impl Default for VideoState {
    fn default() -> Self {
        VideoState { vesa: 0, scanlines: 2, pal_load: true, grey: false, cursor_emul: true, calls: 0 }
    }
}

// ------------------------------------------------------------ ROM

fn put(rom: &mut [u8], off: u16, b: &[u8]) {
    rom[off as usize..off as usize + b.len()].copy_from_slice(b);
}

/// The 64-byte parameter table entry of a standard mode.
fn param_entry(m: &StdMode) -> [u8; 64] {
    let mut e = [0u8; 64];
    e[0] = m.cols;
    e[1] = m.rows - 1;
    e[2] = m.ch;
    e[3..5].copy_from_slice(&m.page.to_le_bytes());
    e[5..9].copy_from_slice(&m.seq);
    e[9] = m.misc;
    e[10..35].copy_from_slice(&m.crtc);
    e[35..55].copy_from_slice(&m.attr);
    e[55..64].copy_from_slice(&m.gc);
    e
}

pub fn install_rom(v: &mut [u8]) {
    // INT 10h entry and VESA window function (far call)
    put(v, OFF_INT10, &[0xFB, 0xE6, 0xE7, 0xEB, 0x01, 0x10, 0xCF]);
    put(v, OFF_VESA_WIN, &[0xE6, 0xE7, 0xEB, 0x01, SVC_VESA_WIN, 0xCB]);
    put(v, OFF_REPLAY, &REPLAY_CODE);
    // parameter tables in the IBM VGA order: 00-07 modes 0-7, 08-0C unused,
    // 0D-0E modes D-E, 0F-10 modes F/10 (64 KB), 11-12 modes F/10 (256 KB),
    // 13-14 text 350 lines, 15-17 text 400 lines (0/1, 2/3, 7),
    // 18-1A modes 11-13. Windows' 386 display driver reads these.
    let order: [u8; 29] = [0, 1, 2, 3, 4, 5, 6, 7, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x0D, 0x0E, 0x0F, 0x10, 0x0F, 0x10, 1, 3, 1, 3, 7, 0x11, 0x12, 0x13, 0xFF, 0xFF];
    for (i, &m) in order.iter().enumerate() {
        if let Some(sm) = std_mode(m) {
            put(v, OFF_PARAMS + i as u16 * 64, &param_entry(sm));
        }
    }
    // save pointer table: parameter table, rest null
    let mut sp = [0u8; 28];
    sp[0..2].copy_from_slice(&OFF_PARAMS.to_le_bytes());
    sp[2..4].copy_from_slice(&VROM_SEG.to_le_bytes());
    put(v, OFF_SAVE_PTR, &sp);
    // functionality table (INT 10h AH=1Bh)
    put(v, OFF_FUNC_TABLE, &[0xFF, 0xE0, 0x0F, 0, 0, 0, 0, 0x07, 0x02, 0x08, 0xE7, 0x0C, 0, 0, 0, 0]);
    put(v, OFF_OEM, b"PC-5x86 Trio SVGA\0");
    put(v, OFF_VENDOR, b"PC-5x86 Project\0");
    put(v, OFF_PRODUCT, b"Trio 64 compatible\0");
    put(v, OFF_REV, b"1.07\0");
    let mut o = OFF_MODES;
    for m in VESA_MODES.iter() {
        put(v, o, &m.num.to_le_bytes());
        o += 2;
    }
    put(v, o, &0xFFFFu16.to_le_bytes());
    put(v, OFF_FONT8, FONT8);
    put(v, OFF_FONT14, FONT14);
    put(v, OFF_FONT16, FONT16);
    // CGA video parameter table (INT 1Dh)
    let vpt: [u8; 16] = [0x38, 0x28, 0x2D, 0x0A, 0x1F, 0x06, 0x19, 0x1C, 0x02, 0x07, 0x06, 0x07, 0, 0, 0, 0];
    put(v, OFF_VPT, &vpt);
}

// ------------------------------------------------------------ palettes

fn ega_color(i: u8) -> [u8; 3] {
    let c = |lo: u8, hi: u8| (if i & lo != 0 { 0x2A } else { 0 }) + (if i & hi != 0 { 0x15 } else { 0 });
    [c(4, 0x20), c(2, 0x10), c(1, 0x08)]
}

/// The 200-line graphics modes use 16 colours the CGA way: bit 4 is the
/// intensity and colour 6 is brown.
fn cga_color(i: u8) -> [u8; 3] {
    ega_color(match i & 0x17 {
        6 => 0x14,
        c if c & 0x10 != 0 => 0x38 | (c & 7),
        c => c,
    })
}

fn mono_color(i: u8) -> [u8; 3] {
    let v = (if i & 0x08 != 0 { 0x2A } else { 0 }) + (if i & 0x10 != 0 { 0x15 } else { 0 });
    [v, v, v]
}

pub fn default_256() -> [[u8; 3]; 256] {
    let mut p = [[0u8; 3]; 256];
    let cga = [0u8, 1, 2, 3, 4, 5, 0x14, 7, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F];
    for (i, &c) in cga.iter().enumerate() {
        p[i] = ega_color(c);
    }
    let greys = [0u8, 5, 8, 11, 14, 17, 20, 24, 28, 32, 36, 40, 45, 50, 56, 63];
    for (i, &g) in greys.iter().enumerate() {
        p[16 + i] = [g, g, g];
    }
    let sets: [[u8; 5]; 9] = [
        [0, 16, 31, 47, 63],
        [31, 39, 47, 55, 63],
        [45, 49, 54, 58, 63],
        [0, 7, 14, 21, 28],
        [14, 17, 21, 24, 28],
        [20, 22, 24, 26, 28],
        [0, 4, 8, 12, 16],
        [8, 10, 12, 14, 16],
        [11, 12, 13, 15, 16],
    ];
    let mut n = 32;
    for s in sets.iter() {
        let (lo, hi) = (s[0], s[4]);
        for ph in 0..6 {
            for i in 0..4 {
                p[n] = match ph {
                    0 => [s[i], lo, hi],
                    1 => [hi, lo, s[4 - i]],
                    2 => [hi, s[i], lo],
                    3 => [s[4 - i], hi, lo],
                    4 => [lo, hi, s[i]],
                    _ => [lo, s[4 - i], hi],
                };
                n += 1;
            }
        }
    }
    p
}

fn load_dac(bus: &mut Bus, mode: u8, grey: bool) {
    let v = &mut bus.dev.vga;
    let set = |v: &mut crate::dev::vga::Vga, i: usize, c: [u8; 3]| {
        let c = if grey {
            let g = ((c[0] as u32 * 30 + c[1] as u32 * 59 + c[2] as u32 * 11 + 50) / 100) as u8;
            [g, g, g]
        } else {
            c
        };
        v.set_pal(i, c[0], c[1], c[2]);
    };
    match mode {
        0x07 | 0x0F => {
            for i in 0..256 {
                set(v, i, mono_color(i as u8 & 0x3F));
            }
        }
        0x04..=0x06 | 0x0D | 0x0E => {
            for i in 0..256 {
                set(v, i, cga_color(i as u8));
            }
        }
        0x13 | 0xFF => {
            let p = default_256();
            for (i, c) in p.iter().enumerate() {
                set(v, i, *c);
            }
        }
        _ => {
            for i in 0..256 {
                set(v, i, ega_color(i as u8 & 0x3F));
            }
        }
    }
}

// ------------------------------------------------------------ register programming

fn program(bus: &mut Bus, misc: u8, seq: &[u8; 4], crtc: &[u8; 25], attr: &[u8; 20], gc: &[u8; 9]) {
    let v = &mut bus.dev.vga;
    v.seq[0] = 0x01; // synchronous reset
    v.misc = misc;
    v.seq[1] = seq[0] | 0x20; // screen off while programming
    v.seq[2] = seq[1];
    v.seq[3] = seq[2];
    v.seq[4] = seq[3];
    v.seq[0] = 0x03;
    v.crtc[0x11] &= 0x7F;
    v.crtc[..25].copy_from_slice(crtc);
    v.attr[..20].copy_from_slice(attr);
    v.gc[..9].copy_from_slice(gc);
    v.attr_ff_reset();
    v.attr_idx = 0x20;
    v.seq[1] &= !0x20;
    v.dac_mask = 0xFF;
    // S3 extensions back to VGA compatibility
    for r in [0x31usize, 0x35, 0x3A, 0x43, 0x50, 0x51, 0x5D, 0x5E, 0x67, 0x69, 0x6A] {
        v.crtc[r] = 0;
    }
    v.crtc[0x31] = 0x05 & 0; // no enhanced mapping
    v.crtc[0x58] &= !0x13;
    v.crtc[0x45] &= !1; // hardware cursor off
    v.crtc[0x53] = 0;
    v.seq[0x12] = 0x47;
    v.seq[0x13] = 0x28;
    v.seq[0x0D] = 0;
    v.soft_cursor = None;
    v.mode_serial += 1;
    v.recalc_timing();
}

// ------------------------------------------------------------ current mode

#[derive(Clone, Copy)]
struct Cur {
    kind: Kind,
    w: u32,
    h: u32,
    pitch: u32,
    bpp: u8,
}

fn cur_mode(b: &Bios, c: &Cpu, bus: &mut Bus) -> Cur {
    if b.vid.vesa != 0
        && let Some(m) = vesa_mode(b.vid.vesa)
    {
        return Cur { kind: m.kind(), w: m.w as u32, h: m.h as u32, pitch: m.pitch(), bpp: m.bpp };
    }
    let mode = bda8(c, bus, 0x49) & 0x7F;
    match std_mode(mode) {
        Some(s) if s.kind == Kind::Text => {
            let cols = bda16(c, bus, 0x4A).max(1) as u32;
            Cur { kind: Kind::Text, w: cols, h: bda8(c, bus, 0x84) as u32 + 1, pitch: cols * 2, bpp: 4 }
        }
        Some(s) => {
            let pitch = match s.kind {
                Kind::Cga2 | Kind::Cga4 => 80,
                Kind::Chain4 => 320,
                _ => s.w as u32 / 8,
            };
            Cur { kind: s.kind, w: s.w as u32, h: s.h as u32, pitch, bpp: 4 }
        }
        None => Cur { kind: Kind::Text, w: 80, h: 25, pitch: 160, bpp: 4 },
    }
}

fn is_text(b: &Bios, c: &Cpu, bus: &mut Bus) -> bool {
    cur_mode(b, c, bus).kind == Kind::Text
}

/// Offset of the text window inside video memory (B8000 or B0000).
fn text_mem_index(o: u32) -> usize {
    (o as usize) << 2
}

/// Text-mode cell access. In virtual-8086 mode the call comes from a DOS
/// box under a protected-mode host (Windows 386 enhanced / Windows 95):
/// its video memory is virtualised by the host, so the write must go
/// through the page tables like a real BIOS store to B800:xxxx would.
fn text_rd(c: &Cpu, bus: &mut Bus, o: u32) -> u8 {
    if c.v86() {
        let a = text_seg(c, bus) + o;
        let p = c.peek_translate(bus, a).unwrap_or(a);
        return bus.read_phys8(p);
    }
    bus.dev.vga.vram[text_mem_index(o & !1) + (o & 1) as usize]
}
fn text_wr(c: &Cpu, bus: &mut Bus, o: u32, v: u8) {
    if c.v86() {
        let a = text_seg(c, bus) + o;
        let p = c.peek_translate_write(bus, a).unwrap_or(a);
        bus.write_phys8(p, v);
        return;
    }
    bus.dev.vga.vram[text_mem_index(o & !1) + (o & 1) as usize] = v;
}
fn text_seg(c: &Cpu, bus: &mut Bus) -> u32 {
    if bda16(c, bus, 0x63) == 0x3B4 { 0xB_0000 } else { 0xB_8000 }
}

// ------------------------------------------------------------ mode set

pub fn set_mode(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, al: u8) {
    let mode = al & 0x7F;
    let no_clear = al & 0x80 != 0;
    let Some(sm) = std_mode(mode) else {
        return;
    };
    b.vid.vesa = 0;
    let mut crtc = sm.crtc;
    let mut misc = sm.misc;
    let mut ch = sm.ch;
    if sm.kind == Kind::Text && b.vid.scanlines == 1 {
        crtc = if sm.cols == 40 { C_TEXT40_350 } else { C_TEXT80_350 };
        misc = (misc & 0x3F) | 0x80;
        ch = 14;
    }
    program(bus, misc, &sm.seq, &crtc, &sm.attr, &sm.gc);
    if b.vid.pal_load {
        let grey = b.vid.grey || mode == 0 || mode == 2;
        load_dac(bus, mode, grey && b.vid.grey);
    }
    // BIOS data area
    set_bda8(c, bus, 0x49, mode);
    set_bda16(c, bus, 0x4A, sm.cols as u16);
    set_bda16(c, bus, 0x4C, sm.page);
    set_bda16(c, bus, 0x4E, 0);
    for i in 0..8 {
        set_bda16(c, bus, 0x50 + i * 2, 0);
    }
    set_bda8(c, bus, 0x62, 0);
    set_bda16(c, bus, 0x63, if mode == 7 { 0x3B4 } else { 0x3D4 });
    let msr = match mode {
        0 => 0x2C,
        1 => 0x28,
        2 => 0x2D,
        3 => 0x29,
        4 => 0x2A,
        5 => 0x2E,
        6 => 0x1E,
        7 => 0x29,
        _ => 0x29,
    };
    set_bda8(c, bus, 0x65, msr);
    set_bda8(c, bus, 0x66, if mode == 6 { 0x3F } else { 0x30 });
    let rows = if sm.kind == Kind::Text { 25 } else { sm.rows };
    set_bda8(c, bus, 0x84, rows - 1);
    set_bda8(c, bus, 0x85, ch);
    set_bda8(c, bus, 0x87, if no_clear { 0xE0 } else { 0x60 });
    set_bda8(c, bus, 0x88, 0xF9);
    let f89 = (bda8(c, bus, 0x89) & 0x6F) | if b.vid.scanlines == 2 { 0x10 } else { 0 } | 0x01;
    set_bda8(c, bus, 0x89, f89);
    set_bda8(c, bus, 0x8A, 0x08);
    let eq = bda16(c, bus, 0x10) & !0x30;
    set_bda16(c, bus, 0x10, eq | if mode == 7 { 0x30 } else { 0x20 });
    // cursor
    set_bda16(c, bus, 0x60, 0x0607);
    if sm.kind == Kind::Text {
        set_cursor_shape(b, c, bus, 0x06, 0x07);
    }
    // fonts
    match sm.kind {
        Kind::Text => {
            let font: &[u8] = if ch == 14 { FONT14 } else { FONT16 };
            load_font(bus, font, ch as usize, 0, 256, 0);
            set_vec(c, bus, 0x43, VROM_SEG, if ch == 14 { OFF_FONT14 } else { OFF_FONT16 });
        }
        _ => {
            let (o, _) = match sm.ch {
                14 => (OFF_FONT14, 14),
                16 => (OFF_FONT16, 16),
                _ => (OFF_FONT8, 8),
            };
            set_vec(c, bus, 0x43, VROM_SEG, o);
        }
    }
    set_vec(c, bus, 0x1F, VROM_SEG, OFF_FONT8 + 1024);
    // clear memory
    if !no_clear {
        let v = &mut bus.dev.vga;
        match sm.kind {
            Kind::Text => {
                for i in 0..0x4000usize {
                    v.vram[i * 8] = 0x20;
                    v.vram[i * 8 + 1] = 0x07;
                    v.vram[i * 8 + 4] = 0x20;
                    v.vram[i * 8 + 5] = 0x07;
                }
            }
            _ => {
                v.vram[..0x40000].fill(0);
            }
        }
    }
    if b.trace10 {
        eprintln!("int10: mode {mode:02X} set v86={} b8000={:X?} t={:.3}", c.v86(), c.peek_translate(bus, 0xB_8000), bus.dev.now as f64 / 1e9);

    }
}

fn set_vesa_mode(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, req: u16) -> bool {
    let Some(m) = vesa_mode(req) else { return false };
    let lfb = req & 0x4000 != 0;
    let no_clear = req & 0x8000 != 0;
    if lfb && m.bpp == 4 {
        return false;
    }
    let (misc, mut crtc, pll) = svga_timing(m.w, m.h);
    let planar = m.bpp == 4;
    let off = if planar { m.w as u32 / 16 } else { m.pitch() / 8 };
    crtc[0x13] = off as u8;
    let (seq, attr, gc) = if planar {
        ([0x01u8, 0x0F, 0x00, 0x06], A_EGA, G_PLANAR)
    } else {
        let mut a = [0u8; 20];
        for (i, x) in a.iter_mut().enumerate().take(16) {
            *x = i as u8;
        }
        a[16] = 0x41;
        a[18] = 0x0F;
        ([0x01u8, 0x0F, 0x00, 0x0E], a, [0u8, 0, 0, 0, 0, 0x40, 0x05, 0x0F, 0xFF])
    };
    program(bus, misc, &seq, &crtc, &attr, &gc);
    let v = &mut bus.dev.vga;
    if pll != [0, 0] {
        v.seq[0x12] = pll[0];
        v.seq[0x13] = pll[1];
    }
    if off > 0xFF {
        v.crtc[0x51] = ((off >> 8) as u8 & 3) << 4;
    }
    if !planar {
        v.crtc[0x31] = 0x09;
        v.crtc[0x3A] = 0x15;
        v.crtc[0x67] = match m.bpp {
            15 => 0x30,
            16 => 0x50,
            32 => 0xD0,
            _ => 0x00,
        };
        let wbits = match m.w {
            640 => 0x40,
            800 => 0x80,
            _ => 0x00,
        };
        v.crtc[0x50] = wbits
            | match m.bpp {
                8 => 0x00,
                32 => 0x30,
                _ => 0x10,
            };
        if lfb {
            v.crtc[0x58] = (v.crtc[0x58] & !0x13) | 0x11;
        }
    } else {
        v.crtc[0x31] = 0x01;
    }
    v.recalc_timing();
    if b.vid.pal_load && m.bpp == 8 {
        load_dac(bus, 0xFF, b.vid.grey);
    } else if planar {
        load_dac(bus, 0x12, b.vid.grey);
    }
    if !no_clear {
        let n = (m.pitch() * m.h as u32) as usize;
        let v = &mut bus.dev.vga;
        if planar {
            v.vram[..(n * 4).min(crate::dev::vga::VRAM_SIZE)].fill(0);
        } else {
            v.vram[..n.min(crate::dev::vga::VRAM_SIZE)].fill(0);
        }
    }
    b.vid.vesa = req & 0x1FF;
    let mode_byte = if planar { 0x6A } else { 0x62 };
    set_bda8(c, bus, 0x49, mode_byte);
    set_bda16(c, bus, 0x4A, m.w / 8);
    set_bda8(c, bus, 0x84, (m.h / 16 - 1) as u8);
    set_bda8(c, bus, 0x85, 16);
    set_bda16(c, bus, 0x4E, 0);
    set_bda8(c, bus, 0x62, 0);
    for i in 0..8 {
        set_bda16(c, bus, 0x50 + i * 2, 0);
    }
    set_bda8(c, bus, 0x87, if no_clear { 0xE0 } else { 0x60 });
    set_vec(c, bus, 0x43, VROM_SEG, OFF_FONT16);
    true
}

// ------------------------------------------------------------ cursor

fn set_cursor_shape(b: &mut Bios, c: &Cpu, bus: &mut Bus, start: u8, end: u8) {
    let h = bda8(c, bus, 0x85).max(1);
    let (mut s, mut e) = (start, end);
    if b.vid.cursor_emul && h > 8 && s & 0x20 == 0 && s < 8 && e < 8 {
        let map = |v: u8| if v < 4 { v } else { h - 9 + v };
        if e >= s {
            s = map(s);
            e = map(e);
        } else {
            s = map(s);
            e = h - 1;
        }
    }
    let v = &mut bus.dev.vga;
    v.crtc[0x0A] = (v.crtc[0x0A] & 0xC0) | (s & 0x3F);
    v.crtc[0x0B] = (v.crtc[0x0B] & 0xE0) | (e & 0x1F);
}

fn cursor(c: &Cpu, bus: &mut Bus, page: u8) -> (u32, u32) {
    let v = bda16(c, bus, 0x50 + (page as u32 & 7) * 2);
    ((v >> 8) as u32, (v & 0xFF) as u32)
}

pub fn set_cursor(c: &Cpu, bus: &mut Bus, page: u8, row: u32, col: u32) {
    set_bda16(c, bus, 0x50 + (page as u32 & 7) * 2, ((row as u16) << 8) | (col as u16 & 0xFF));
    if page == bda8(c, bus, 0x62) {
        let cols = bda16(c, bus, 0x4A) as u32;
        let start = bda16(c, bus, 0x4E) as u32 / 2;
        let pos = start + row * cols + col;
        let v = &mut bus.dev.vga;
        v.crtc[0x0E] = (pos >> 8) as u8;
        v.crtc[0x0F] = pos as u8;
    }
}

// ------------------------------------------------------------ fonts

fn font_block_base(block: u8) -> usize {
    let b = block as usize & 7;
    (b & 3) * 0x4000 + if b & 4 != 0 { 0x2000 } else { 0 }
}

fn load_font(bus: &mut Bus, src: &[u8], height: usize, first: usize, count: usize, block: u8) {
    let base = font_block_base(block);
    let v = &mut bus.dev.vga;
    for i in 0..count {
        let ch = first + i;
        if ch > 255 {
            break;
        }
        for r in 0..32 {
            let byte = if r < height { src.get(i * height + r).copied().unwrap_or(0) } else { 0 };
            v.vram[((base + ch * 32 + r) << 2) | 2] = byte;
        }
    }
}

fn recalc_text_rows(c: &Cpu, bus: &mut Bus, h: u8) {
    let h = h.clamp(1, 32);
    let lines = {
        let v = &bus.dev.vga;
        (v.crtc[0x12] as u32 | (v.crtc[7] as u32 & 2) << 7 | (v.crtc[7] as u32 & 0x40) << 3) + 1
    };
    {
        let v = &mut bus.dev.vga;
        v.crtc[9] = (v.crtc[9] & 0xE0) | (h - 1);
        if h > 2 {
            v.crtc[0x0A] = h - 2;
            v.crtc[0x0B] = h - 1;
        }
        v.crtc[0x14] = h - 1;
    }
    let rows = (lines / h as u32).max(1);
    let cols = bda16(c, bus, 0x4A) as u32;
    set_bda8(c, bus, 0x84, (rows - 1) as u8);
    set_bda8(c, bus, 0x85, h);
    let size = (rows * cols * 2 + 0xFF) & !0xFF;
    set_bda16(c, bus, 0x4C, size as u16);
    set_bda16(c, bus, 0x60, ((h as u16 - 2) << 8) | (h as u16 - 1));
}

// ------------------------------------------------------------ pixels

fn pix_set(cur: &Cur, bus: &mut Bus, page_base: u32, x: u32, y: u32, color: u8) {
    if x >= cur.w || y >= cur.h {
        return;
    }
    let xor = color & 0x80 != 0;
    match cur.kind {
        Kind::Text => {}
        Kind::Cga4 | Kind::Cga2 => {
            let (a, shift, mask, val) = if cur.kind == Kind::Cga4 {
                let s = 6 - 2 * (x & 3);
                ((y & 1) * 0x2000 + (y >> 1) * 80 + x / 4, s, 3u8 << s, (color & 3) << s)
            } else {
                let s = 7 - (x & 7);
                ((y & 1) * 0x2000 + (y >> 1) * 80 + x / 8, s, 1u8 << s, (color & 1) << s)
            };
            let _ = shift;
            let addr = 0xB8000 + a;
            let old = bus.read_phys8(addr);
            let new = if xor { old ^ val } else { (old & !mask) | val };
            bus.write_phys8(addr, new);
        }
        Kind::Planar => {
            let a = (page_base + y * cur.pitch + x / 8) as usize;
            let bit = 0x80u8 >> (x & 7);
            let v = &mut bus.dev.vga;
            for p in 0..4 {
                let i = ((a << 2) | p) & (crate::dev::vga::VRAM_SIZE - 1);
                let on = color & (1 << p) != 0;
                if xor {
                    if on {
                        v.vram[i] ^= bit;
                    }
                } else if on {
                    v.vram[i] |= bit;
                } else {
                    v.vram[i] &= !bit;
                }
            }
        }
        Kind::Chain4 => {
            let a = (y * 320 + x) as usize;
            let i = ((a & !3) << 2) | (a & 3);
            let v = &mut bus.dev.vga;
            v.vram[i] = if xor { v.vram[i] ^ (color & 0x7F) } else { color };
        }
        Kind::Lin8 => {
            let i = (page_base + y * cur.pitch + x) as usize & (crate::dev::vga::VRAM_SIZE - 1);
            let v = &mut bus.dev.vga;
            v.vram[i] = if xor { v.vram[i] ^ (color & 0x7F) } else { color };
        }
        Kind::Lin16 => {
            let i = (page_base + y * cur.pitch + x * 2) as usize & (crate::dev::vga::VRAM_SIZE - 2);
            let v = &mut bus.dev.vga;
            let c16: u16 = if color & 0x7F == 0 {
                0
            } else {
                let p = v.pal[color as usize & 0x7F];
                let (r, g, bb) = (p[0] as u16 >> 1, p[1] as u16, p[2] as u16 >> 1);
                if cur.bpp == 15 { r << 10 | (g >> 1) << 5 | bb } else { r << 11 | g << 5 | bb }
            };
            let old = u16::from_le_bytes([v.vram[i], v.vram[i + 1]]);
            let n = if xor { old ^ c16 } else { c16 };
            v.vram[i..i + 2].copy_from_slice(&n.to_le_bytes());
        }
    }
}

fn pix_get(cur: &Cur, bus: &mut Bus, page_base: u32, x: u32, y: u32) -> u8 {
    if x >= cur.w || y >= cur.h {
        return 0;
    }
    match cur.kind {
        Kind::Text | Kind::Lin16 => 0,
        Kind::Cga4 => {
            let a = 0xB8000 + (y & 1) * 0x2000 + (y >> 1) * 80 + x / 4;
            (bus.read_phys8(a) >> (6 - 2 * (x & 3))) & 3
        }
        Kind::Cga2 => {
            let a = 0xB8000 + (y & 1) * 0x2000 + (y >> 1) * 80 + x / 8;
            (bus.read_phys8(a) >> (7 - (x & 7))) & 1
        }
        Kind::Planar => {
            let a = (page_base + y * cur.pitch + x / 8) as usize;
            let bit = 0x80u8 >> (x & 7);
            let v = &bus.dev.vga;
            let mut r = 0;
            for p in 0..4 {
                if v.vram[((a << 2) | p) & (crate::dev::vga::VRAM_SIZE - 1)] & bit != 0 {
                    r |= 1 << p;
                }
            }
            r
        }
        Kind::Chain4 => {
            let a = (y * 320 + x) as usize;
            bus.dev.vga.vram[((a & !3) << 2) | (a & 3)]
        }
        Kind::Lin8 => bus.dev.vga.vram[(page_base + y * cur.pitch + x) as usize & (crate::dev::vga::VRAM_SIZE - 1)],
    }
}

fn page_base(cur: &Cur, c: &Cpu, bus: &mut Bus) -> u32 {
    match cur.kind {
        Kind::Planar | Kind::Lin8 | Kind::Lin16 => bda16(c, bus, 0x4E) as u32,
        _ => 0,
    }
}

// ------------------------------------------------------------ characters

fn text_addr(c: &Cpu, bus: &mut Bus, page: u8, row: u32, col: u32) -> u32 {
    let cols = bda16(c, bus, 0x4A) as u32;
    let psize = bda16(c, bus, 0x4C) as u32;
    page as u32 * psize + (row * cols + col) * 2
}

fn glyph_row(c: &Cpu, bus: &mut Bus, ch: u8, r: u32, h: u32, cga: bool) -> u8 {
    // characters 128-255 come from INT 1Fh only in the CGA modes 4-6;
    // EGA/VGA modes take all 256 characters from INT 43h
    if cga && ch >= 128 {
        let (s, o) = get_vec(c, bus, 0x1F);
        return rd8(c, bus, ((s as u32) << 4) + o as u32 + (ch as u32 - 128) * 8 + r);
    }
    let (s, o) = get_vec(c, bus, 0x43);
    rd8(c, bus, ((s as u32) << 4) + o as u32 + ch as u32 * h + r)
}

fn write_char(b: &mut Bios, c: &Cpu, bus: &mut Bus, page: u8, row: u32, col: u32, ch: u8, attr: Option<u8>) {
    let cur = cur_mode(b, c, bus);
    if cur.kind == Kind::Text {
        let o = text_addr(c, bus, page, row, col);
        text_wr(c, bus, o, ch);
        if let Some(a) = attr {
            text_wr(c, bus, o + 1, a);
        }
        return;
    }
    let h = bda8(c, bus, 0x85).max(1) as u32;
    let color = attr.unwrap_or(0x0F);
    let base = page_base(&cur, c, bus);
    let (x0, y0) = (col * 8, row * h);
    // background for 256-colour modes is colour 0; planar modes use the
    // attribute as foreground over a cleared cell unless XOR is requested
    let bg = if cur.kind == Kind::Chain4 || cur.kind == Kind::Lin8 || cur.kind == Kind::Lin16 { 0 } else { 0 };
    for r in 0..h {
        let bits = glyph_row(c, bus, ch, r, h, matches!(cur.kind, Kind::Cga2 | Kind::Cga4));
        for x in 0..8 {
            let on = bits & (0x80 >> x) != 0;
            if color & 0x80 != 0 && cur.kind != Kind::Chain4 && cur.kind != Kind::Lin8 {
                if on {
                    pix_set(&cur, bus, base, x0 + x, y0 + r, color);
                }
            } else {
                pix_set(&cur, bus, base, x0 + x, y0 + r, if on { color & if cur.kind == Kind::Chain4 || cur.kind == Kind::Lin8 { 0xFF } else { 0x7F } } else { bg });
            }
        }
    }
}

fn read_char(b: &Bios, c: &Cpu, bus: &mut Bus, page: u8, row: u32, col: u32) -> u16 {
    let cur = cur_mode(b, c, bus);
    if cur.kind == Kind::Text {
        let o = text_addr(c, bus, page, row, col);
        return (text_rd(c, bus, o + 1) as u16) << 8 | text_rd(c, bus, o) as u16;
    }
    // graphics: match the cell against the font
    let h = bda8(c, bus, 0x85).max(1) as u32;
    let base = page_base(&cur, c, bus);
    let mut cell = [0u8; 32];
    for r in 0..h.min(32) {
        let mut bits = 0u8;
        for x in 0..8 {
            if pix_get(&cur, bus, base, col * 8 + x, row * h + r) != 0 {
                bits |= 0x80 >> x;
            }
        }
        cell[r as usize] = bits;
    }
    for ch in 0..=255u8 {
        let cga = matches!(cur.kind, Kind::Cga2 | Kind::Cga4);
        if (0..h).all(|r| glyph_row(c, bus, ch, r, h, cga) == cell[r as usize]) {
            return ch as u16;
        }
    }
    0
}

fn scroll(b: &mut Bios, c: &Cpu, bus: &mut Bus, up: bool, lines: u32, attr: u8, r1: u32, c1: u32, r2: u32, c2: u32) {
    let cur = cur_mode(b, c, bus);
    let rows = bda8(c, bus, 0x84) as u32 + 1;
    let cols = bda16(c, bus, 0x4A) as u32;
    let r2 = r2.min(rows - 1);
    let c2 = c2.min(cols.saturating_sub(1));
    if r1 > r2 || c1 > c2 {
        return;
    }
    let height = r2 - r1 + 1;
    let n = if lines == 0 || lines > height { height } else { lines };
    if cur.kind == Kind::Text {
        let page = bda8(c, bus, 0x62);
        let addr = |c: &Cpu, bus: &mut Bus, r: u32, col: u32| text_addr(c, bus, page, r, col);
        let rows_iter: Vec<u32> = if up { (r1..=r2).collect() } else { (r1..=r2).rev().collect() };
        for &r in rows_iter.iter() {
            let src = if up { r + n } else { r.wrapping_sub(n) };
            let inside = if up { src <= r2 } else { r >= r1 + n };
            for col in c1..=c2 {
                let d = addr(c, bus, r, col);
                if inside {
                    let s = addr(c, bus, src, col);
                    let (ch, at) = (text_rd(c, bus, s), text_rd(c, bus, s + 1));
                    text_wr(c, bus, d, ch);
                    text_wr(c, bus, d + 1, at);
                } else {
                    text_wr(c, bus, d, 0x20);
                    text_wr(c, bus, d + 1, attr);
                }
            }
        }
        return;
    }
    // graphics: move pixel rows of character cells
    let h = bda8(c, bus, 0x85).max(1) as u32;
    let base = page_base(&cur, c, bus);
    let (x0, x1) = (c1 * 8, ((c2 + 1) * 8).min(cur.w));
    let (y0, y1) = (r1 * h, ((r2 + 1) * h).min(cur.h));
    let fill = if matches!(cur.kind, Kind::Chain4 | Kind::Lin8 | Kind::Lin16) { attr } else { attr & 0x7F };
    let dy = n * h;
    let ys: Vec<u32> = if up { (y0..y1).collect() } else { (y0..y1).rev().collect() };
    // fast path for planar/linear full-width rows
    for &y in ys.iter() {
        let src = if up { y + dy } else { y.wrapping_sub(dy) };
        let inside = if up { src < y1 } else { y >= y0 + dy };
        match cur.kind {
            Kind::Planar if x0 % 8 == 0 => {
                let (bx0, bx1) = (x0 / 8, x1.div_ceil(8));
                for bx in bx0..bx1 {
                    let d = (base + y * cur.pitch + bx) as usize;
                    let v = &mut bus.dev.vga;
                    for p in 0..4 {
                        let di = ((d << 2) | p) & (crate::dev::vga::VRAM_SIZE - 1);
                        v.vram[di] = if inside {
                            let s = (base + src * cur.pitch + bx) as usize;
                            v.vram[((s << 2) | p) & (crate::dev::vga::VRAM_SIZE - 1)]
                        } else if fill & (1 << p) != 0 {
                            0xFF
                        } else {
                            0
                        };
                    }
                }
            }
            _ => {
                for x in x0..x1 {
                    let px = if inside { pix_get(&cur, bus, base, x, src) } else { fill };
                    pix_set(&cur, bus, base, x, y, px & if cur.kind == Kind::Chain4 || cur.kind == Kind::Lin8 { 0xFF } else { 0x7F });
                }
            }
        }
    }
}

/// Teletype output (INT 10h AH=0Eh).
pub fn teletype(b: &mut Bios, c: &Cpu, bus: &mut Bus, ch: u8, attr: Option<u8>, now: u64) {
    let page = bda8(c, bus, 0x62);
    let (mut row, mut col) = cursor(c, bus, page);
    let cols = bda16(c, bus, 0x4A) as u32;
    let rows = bda8(c, bus, 0x84) as u32 + 1;
    match ch {
        7 => b.beep(bus, now, 120),
        8 => col = col.saturating_sub(1),
        10 => row += 1,
        13 => col = 0,
        _ => {
            let text = is_text(b, c, bus);
            let a = if text { attr } else { Some(attr.unwrap_or(0x0F)) };
            write_char(b, c, bus, page, row, col, ch, a);
            col += 1;
            if col >= cols {
                col = 0;
                row += 1;
            }
        }
    }
    if row >= rows {
        // scroll with the attribute of the character at the cursor
        let fill = if is_text(b, c, bus) {
            let o = text_addr(c, bus, page, rows - 1, col.min(cols - 1));
            text_rd(c, bus, o + 1)
        } else {
            0
        };
        scroll(b, c, bus, true, 1, fill, 0, 0, rows - 1, cols - 1);
        row = rows - 1;
    }
    set_cursor(c, bus, page, row, col);
}

/// Print a string on the active page with an attribute (POST, messages).
pub fn print(b: &mut Bios, c: &Cpu, bus: &mut Bus, s: &str, attr: u8) {
    for ch in s.bytes() {
        let a = if ch >= 32 { Some(attr) } else { None };
        teletype(b, c, bus, ch, a, 0);
    }
}

/// Write a string at a position without moving the cursor.
pub fn put_text(b: &mut Bios, c: &Cpu, bus: &mut Bus, row: u32, col: u32, s: impl AsRef<[u8]>, attr: u8) {
    let cols = bda16(c, bus, 0x4A) as u32;
    for (i, &ch) in s.as_ref().iter().enumerate() {
        let x = col + i as u32;
        if x >= cols {
            break;
        }
        write_char(b, c, bus, 0, row, x, ch, Some(attr));
    }
}

pub fn fill_rect(b: &mut Bios, c: &Cpu, bus: &mut Bus, r1: u32, c1: u32, r2: u32, c2: u32, attr: u8) {
    scroll(b, c, bus, true, 0, attr, r1, c1, r2, c2);
}

pub fn goto(c: &Cpu, bus: &mut Bus, row: u32, col: u32) {
    set_cursor(c, bus, 0, row, col);
}

pub fn hide_cursor(bus: &mut Bus) {
    bus.dev.vga.crtc[0x0A] |= 0x20;
}

// ------------------------------------------------------------ INT 10h

pub fn int10(b: &mut Bios, c: &mut Cpu, bus: &mut Bus, now: u64) {
    let f = ah(c);
    b.vid.calls += 1;
    if b.trace10 && (f != 0x0E || std::env::var_os("PC5X86_TRACE_INT10_ALL").is_some()) {
        eprintln!("int10: AX={:04X} BX={:04X} CX={:04X} DX={:04X} ES={:04X} BP={:04X}", ax(c), bx(c), cx(c), dx(c), c.seg[ES].sel, c.r[EBP] as u16);
        // debugging aid: PC5X86_TRACE_AFTER=AX:BX:steps traces the CPU after that call
        if let Ok(spec) = std::env::var("PC5X86_TRACE_AFTER") {
            let p: Vec<&str> = spec.split(':').collect();
            if p.len() == 3
                && u16::from_str_radix(p[0], 16).ok() == Some(ax(c))
                && u16::from_str_radix(p[1], 16).ok() == Some(bx(c))
            {
                b.trace_after_mode = p[2].parse().unwrap_or(0);
            }
        }
    }
    match f {
        0x00 => {
            // A mode set from a DOS box (virtual-8086 mode, entered through
            // the ROM stub): the host (Windows, EMM386) decides what reaches
            // the adapter, so the real hardware is only changed by the ports
            // and memory writes of the replay routine. Program the
            // registers to build the replay list, then put the adapter back.
            let via_rom = c.seg[CS].sel == VROM_SEG && c.eip == OFF_INT10 as u32 + 6;
            let m = al(c) & 0x7F;
            let saved = (via_rom && m <= 0x13 && c.v86()).then(|| bus.dev.vga.save_state());
            if m == 0x6A {
                // 800x600 in 16 colours, the "Super VGA" mode number many
                // drivers (Windows 3.1 SUPERVGA.DRV) set through AH=00
                set_vesa_mode(b, c, bus, 0x6A | if al(c) & 0x80 != 0 { 0x8000 } else { 0 });
            } else {
                set_mode(b, c, bus, al(c));
            }
            // Let a driver that traps the VGA ports (Windows 386 enhanced
            // mode) see the new register values: return through the replay
            // routine instead of the IRET.
            if via_rom {
                let extra = saved.is_some().then(|| {
                    let text = m <= 3 || m == 7;
                    let font = text.then(|| if bda8(c, bus, 0x85) == 14 { (&FONT14[..], 14) } else { (&FONT16[..], 16) });
                    let clear = (al(c) & 0x80 == 0).then(|| match m {
                        7 => (0xB000, 0x4000, 0x0720),
                        0..=3 => (0xB800, 0x4000, 0x0720),
                        4..=6 => (0xB800, 0x4000, 0),
                        _ => (0xA000, 0x8000, 0),
                    });
                    ReplayExtra { font, clear }
                });
                queue_replay(bus, extra);
                c.eip = OFF_REPLAY as u32;
            }
            if let Some(st) = saved {
                bus.dev.vga.restore_state(st);
            }
            let m = al(c) & 0x7F;
            set_lo(c, EAX, if m <= 7 && m != 6 { 0x30 } else if m == 6 { 0x3F } else { 0x20 });
        }
        0x01 => {
            let (s, e) = (ch(c), cl(c));
            set_bda16(c, bus, 0x60, (s as u16) << 8 | e as u16);
            set_cursor_shape(b, c, bus, s, e);
        }
        0x02 => set_cursor(c, bus, bh(c) & 7, dh(c) as u32, dl(c) as u32),
        0x03 => {
            let (r, col) = cursor(c, bus, bh(c) & 7);
            set16(c, EDX, (r as u16) << 8 | col as u16);
            let shape = bda16(c, bus, 0x60);
            set16(c, ECX, shape);
            set16(c, EAX, 0);
        }
        0x04 => set_hi(c, EAX, 0),
        0x05 => {
            let page = al(c) & 7;
            let psize = bda16(c, bus, 0x4C) as u32;
            let start = page as u32 * psize;
            set_bda8(c, bus, 0x62, page);
            set_bda16(c, bus, 0x4E, start as u16);
            let crtc_start = if is_text(b, c, bus) { start / 2 } else { start };
            bus.dev.vga.crtc[0x0C] = (crtc_start >> 8) as u8;
            bus.dev.vga.crtc[0x0D] = crtc_start as u8;
            let (r, col) = cursor(c, bus, page);
            set_cursor(c, bus, page, r, col);
        }
        0x06 | 0x07 => {
            let (r1, c1, r2, c2) = (ch(c) as u32, cl(c) as u32, dh(c) as u32, dl(c) as u32);
            scroll(b, c, bus, f == 6, al(c) as u32, bh(c), r1, c1, r2, c2);
        }
        0x08 => {
            let page = bh(c) & 7;
            let (r, col) = cursor(c, bus, page);
            let v = read_char(b, c, bus, page, r, col);
            set16(c, EAX, v);
        }
        0x09 | 0x0A => {
            let page = bh(c) & 7;
            let (mut r, mut col) = cursor(c, bus, page);
            let cols = bda16(c, bus, 0x4A) as u32;
            let rows = bda8(c, bus, 0x84) as u32 + 1;
            let text = is_text(b, c, bus);
            let attr = if f == 9 || !text { Some(bl(c)) } else { None };
            let ch_ = al(c);
            for _ in 0..cx(c) {
                write_char(b, c, bus, page, r, col, ch_, attr);
                col += 1;
                if col >= cols {
                    col = 0;
                    r += 1;
                    if r >= rows {
                        break;
                    }
                }
            }
        }
        0x0B => {
            let v = &mut bus.dev.vga;
            if bh(c) == 0 {
                let x = bl(c);
                let c6 = (x & 7) | if x & 8 != 0 { 0x10 } else { 0 };
                v.attr[0x11] = c6;
                let mode = bda8(c, bus, 0x49);
                if mode >= 4 && mode != 7 {
                    bus.dev.vga.attr[0] = c6;
                }
                if matches!(mode, 4 | 5) {
                    let pal = bda8(c, bus, 0x66) & 0x20;
                    let inten = if x & 0x10 != 0 { 0x10 } else { 0 };
                    let base = if pal != 0 { [3u8, 5, 7] } else { [2, 4, 6] };
                    for i in 0..3 {
                        bus.dev.vga.attr[i + 1] = base[i] | inten;
                    }
                }
                let p = (bda8(c, bus, 0x66) & 0xE0) | (x & 0x1F);
                set_bda8(c, bus, 0x66, p);
            } else {
                let pal = bl(c) & 1;
                let inten = bda8(c, bus, 0x66) & 0x10;
                let base = if pal != 0 { [3u8, 5, 7] } else { [2, 4, 6] };
                for i in 0..3 {
                    bus.dev.vga.attr[i + 1] = base[i] | inten;
                }
                let p = (bda8(c, bus, 0x66) & !0x20) | (pal << 5);
                set_bda8(c, bus, 0x66, p);
            }
        }
        0x0C => {
            let cur = cur_mode(b, c, bus);
            let base = if matches!(cur.kind, Kind::Planar) { bh(c) as u32 * bda16(c, bus, 0x4C) as u32 } else { 0 };
            pix_set(&cur, bus, base, cx(c) as u32, dx(c) as u32, al(c));
        }
        0x0D => {
            let cur = cur_mode(b, c, bus);
            let base = if matches!(cur.kind, Kind::Planar) { bh(c) as u32 * bda16(c, bus, 0x4C) as u32 } else { 0 };
            let v = pix_get(&cur, bus, base, cx(c) as u32, dx(c) as u32);
            set_lo(c, EAX, v);
        }
        0x0E => {
            let a = if is_text(b, c, bus) { None } else { Some(bl(c)) };
            teletype(b, c, bus, al(c), a, now);
        }
        0x0F => {
            let mode = bda8(c, bus, 0x49) | (bda8(c, bus, 0x87) & 0x80);
            set_lo(c, EAX, mode);
            let cols = bda16(c, bus, 0x4A) as u8;
            set_hi(c, EAX, cols);
            let page = bda8(c, bus, 0x62);
            set_hi(c, EBX, page);
        }
        0x10 => int10_palette(b, c, bus),
        0x11 => int10_font(b, c, bus),
        0x12 => int10_alt(b, c, bus),
        0x13 => {
            let page = bh(c) & 7;
            let mode = al(c);
            let (sr, sc) = cursor(c, bus, page);
            let (mut r, mut col) = (dh(c) as u32, dl(c) as u32);
            let mut a = seg_lin(c, ES, c.r[EBP] & 0xFFFF);
            let mut attr = bl(c);
            let cols = bda16(c, bus, 0x4A) as u32;
            let rows = bda8(c, bus, 0x84) as u32 + 1;
            for _ in 0..cx(c) {
                let chr = rd8(c, bus, a);
                a += 1;
                if mode & 2 != 0 {
                    attr = rd8(c, bus, a);
                    a += 1;
                }
                match chr {
                    7 | 8 | 10 | 13 => {
                        set_cursor(c, bus, page, r, col);
                        teletype(b, c, bus, chr, None, now);
                        let p = cursor(c, bus, page);
                        r = p.0;
                        col = p.1;
                    }
                    _ => {
                        write_char(b, c, bus, page, r, col, chr, Some(attr));
                        col += 1;
                        if col >= cols {
                            col = 0;
                            r += 1;
                            if r >= rows {
                                scroll(b, c, bus, true, 1, 0x07, 0, 0, rows - 1, cols - 1);
                                r = rows - 1;
                            }
                        }
                    }
                }
            }
            if mode & 1 != 0 {
                set_cursor(c, bus, page, r, col);
            } else {
                set_cursor(c, bus, page, sr, sc);
            }
        }
        0x1A => {
            if al(c) == 0 {
                set16(c, EBX, 0x0008);
            }
            set_lo(c, EAX, 0x1A);
        }
        0x1B => {
            if bx(c) == 0 {
                let a = seg_lin(c, ES, c.r[EDI] & 0xFFFF);
                let mut buf = [0u8; 64];
                buf[0..2].copy_from_slice(&OFF_FUNC_TABLE.to_le_bytes());
                buf[2..4].copy_from_slice(&VROM_SEG.to_le_bytes());
                for i in 0..30 {
                    buf[4 + i] = bda8(c, bus, 0x49 + i as u32);
                }
                buf[0x22] = bda8(c, bus, 0x84) + 1;
                buf[0x23..0x25].copy_from_slice(&(bda8(c, bus, 0x85) as u16).to_le_bytes());
                buf[0x25] = 0x08;
                buf[0x26] = 0x00;
                let mode = bda8(c, bus, 0x49);
                buf[0x27..0x29].copy_from_slice(
                    &(match mode {
                        4 | 5 => 4u16,
                        6 | 0x11 => 2,
                        7 | 0x0F => 0,
                        0x13 => 256,
                        _ => 16,
                    })
                    .to_le_bytes(),
                );
                buf[0x29] = 8;
                buf[0x2A] = b.vid.scanlines;
                buf[0x2D] = 0x10 | if b.vid.grey { 2 } else { 0 };
                buf[0x31] = 3; // 256 KB
                wr_block(c, bus, a, &buf);
                set_lo(c, EAX, 0x1B);
            }
        }
        0x1C => set_lo(c, EAX, 0),
        0x4F => vbe(b, c, bus),
        _ => {}
    }
}

fn int10_palette(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    let _ = b;
    match al(c) {
        0x00 => {
            let i = bl(c) as usize;
            if i < 0x14 {
                bus.dev.vga.attr[i] = bh(c);
            }
        }
        0x01 => bus.dev.vga.attr[0x11] = bh(c),
        0x02 => {
            let a = seg_lin(c, ES, dx(c) as u32);
            for i in 0..16 {
                let v = rd8(c, bus, a + i);
                bus.dev.vga.attr[i as usize] = v;
            }
            let v = rd8(c, bus, a + 16);
            bus.dev.vga.attr[0x11] = v;
        }
        0x03 => {
            if bl(c) == 0 {
                bus.dev.vga.attr[0x10] &= !0x08;
                let v = bda8(c, bus, 0x65) & !0x20;
                set_bda8(c, bus, 0x65, v);
            } else {
                bus.dev.vga.attr[0x10] |= 0x08;
                let v = bda8(c, bus, 0x65) | 0x20;
                set_bda8(c, bus, 0x65, v);
            }
        }
        0x07 => {
            let v = bus.dev.vga.attr[bl(c) as usize & 0x1F];
            set_hi(c, EBX, v);
        }
        0x08 => {
            let v = bus.dev.vga.attr[0x11];
            set_hi(c, EBX, v);
        }
        0x09 => {
            let a = seg_lin(c, ES, dx(c) as u32);
            for i in 0..16 {
                let v = bus.dev.vga.attr[i as usize];
                wr8(c, bus, a + i, v);
            }
            let v = bus.dev.vga.attr[0x11];
            wr8(c, bus, a + 16, v);
        }
        0x10 => {
            let i = bl(c) as usize;
            bus.dev.vga.set_pal(i, dh(c), ch(c), cl(c));
        }
        0x12 => {
            let a = seg_lin(c, ES, dx(c) as u32);
            let start = bx(c) as usize;
            for k in 0..cx(c) as usize {
                let i = start + k;
                if i > 255 {
                    break;
                }
                let o = a + k as u32 * 3;
                let (r, g, bb) = (rd8(c, bus, o), rd8(c, bus, o + 1), rd8(c, bus, o + 2));
                bus.dev.vga.set_pal(i, r, g, bb);
            }
        }
        0x13 => {
            if bl(c) == 0 {
                bus.dev.vga.attr[0x10] = (bus.dev.vga.attr[0x10] & !0x80) | (bh(c) & 1) << 7;
            } else {
                bus.dev.vga.attr[0x14] = bh(c) & 0x0F;
            }
        }
        0x15 => {
            let p = bus.dev.vga.pal[bl(c) as usize];
            set_hi(c, EDX, p[0]);
            set_hi(c, ECX, p[1]);
            set_lo(c, ECX, p[2]);
        }
        0x17 => {
            let a = seg_lin(c, ES, dx(c) as u32);
            let start = bx(c) as usize;
            for k in 0..cx(c) as usize {
                let i = start + k;
                if i > 255 {
                    break;
                }
                let p = bus.dev.vga.pal[i];
                let o = a + k as u32 * 3;
                wr8(c, bus, o, p[0]);
                wr8(c, bus, o + 1, p[1]);
                wr8(c, bus, o + 2, p[2]);
            }
        }
        0x18 => bus.dev.vga.dac_mask = bl(c),
        0x19 => {
            let m = bus.dev.vga.dac_mask;
            set_lo(c, EBX, m);
        }
        0x1A => {
            let a = bus.dev.vga.attr[0x10] >> 7;
            let p = bus.dev.vga.attr[0x14] & 0x0F;
            set_lo(c, EBX, a);
            set_hi(c, EBX, p);
        }
        0x1B => {
            let start = bx(c) as usize;
            for k in 0..cx(c) as usize {
                let i = start + k;
                if i > 255 {
                    break;
                }
                let p = bus.dev.vga.pal[i];
                let g = ((p[0] as u32 * 30 + p[1] as u32 * 59 + p[2] as u32 * 11 + 50) / 100) as u8;
                bus.dev.vga.set_pal(i, g, g, g);
            }
        }
        _ => {}
    }
}

fn int10_font(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    let sub = al(c);
    match sub {
        0x00 | 0x10 => {
            let h = bh(c) as usize;
            let count = cx(c) as usize;
            let a = seg_lin(c, ES, c.r[EBP] & 0xFFFF);
            let mut buf = vec![0u8; h * count];
            rd_block(c, bus, a, &mut buf);
            load_font(bus, &buf, h, dx(c) as usize, count, bl(c));
            if sub == 0x10 && h > 0 {
                recalc_text_rows(c, bus, h as u8);
            }
        }
        0x01 | 0x11 => {
            load_font(bus, FONT14, 14, 0, 256, bl(c));
            if sub == 0x11 {
                recalc_text_rows(c, bus, 14);
            }
        }
        0x02 | 0x12 => {
            load_font(bus, FONT8, 8, 0, 256, bl(c));
            if sub == 0x12 {
                recalc_text_rows(c, bus, 8);
            }
        }
        0x04 | 0x14 => {
            load_font(bus, FONT16, 16, 0, 256, bl(c));
            if sub == 0x14 {
                recalc_text_rows(c, bus, 16);
            }
        }
        0x03 => bus.dev.vga.seq[3] = bl(c),
        0x20 => {
            let (s, o) = (c.seg[ES].sel, c.r[EBP] as u16);
            set_vec(c, bus, 0x1F, s, o);
        }
        0x21..=0x24 => {
            let (seg, off, h) = match sub {
                0x21 => (c.seg[ES].sel, c.r[EBP] as u16, cx(c) as u8),
                0x22 => (VROM_SEG, OFF_FONT14, 14),
                0x23 => (VROM_SEG, OFF_FONT8, 8),
                _ => (VROM_SEG, OFF_FONT16, 16),
            };
            set_vec(c, bus, 0x43, seg, off);
            set_bda8(c, bus, 0x85, h);
            let rows = match bl(c) {
                0 => dl(c),
                1 => 14,
                3 => 43,
                _ => 25,
            };
            let rows = if bl(c) == 2 && h > 0 { (cur_mode(b, c, bus).h / h as u32) as u8 } else { rows };
            set_bda8(c, bus, 0x84, rows.saturating_sub(1));
        }
        0x30 => {
            let (seg, off) = match bh(c) {
                0 => get_vec(c, bus, 0x1F),
                1 => get_vec(c, bus, 0x43),
                2 => (VROM_SEG, OFF_FONT14),
                3 => (VROM_SEG, OFF_FONT8),
                4 => (VROM_SEG, OFF_FONT8 + 1024),
                5 => (VROM_SEG, OFF_FONT14),
                6 => (VROM_SEG, OFF_FONT16),
                _ => (VROM_SEG, OFF_FONT16),
            };
            c.set_sreg_real(ES, seg);
            set16(c, EBP, off);
            let h = bda8(c, bus, 0x85) as u16;
            set16(c, ECX, h);
            let rows = bda8(c, bus, 0x84);
            set_lo(c, EDX, rows);
        }
        _ => {}
    }
}

fn int10_alt(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    match bl(c) {
        0x10 => {
            set16(c, EBX, 0x0003);
            set16(c, ECX, 0x0009);
        }
        0x20 => {}
        0x30 => {
            if al(c) <= 2 {
                b.vid.scanlines = al(c);
                set_lo(c, EAX, 0x12);
            } else {
                set_lo(c, EAX, 0);
            }
        }
        0x31 => {
            b.vid.pal_load = al(c) == 0;
            set_lo(c, EAX, 0x12);
        }
        0x32 => set_lo(c, EAX, 0x12),
        0x33 => {
            b.vid.grey = al(c) == 0;
            set_lo(c, EAX, 0x12);
        }
        0x34 => {
            b.vid.cursor_emul = al(c) == 0;
            set_lo(c, EAX, 0x12);
        }
        0x35 => set_lo(c, EAX, 0),
        0x36 => {
            if al(c) == 0 {
                bus.dev.vga.seq[1] &= !0x20;
            } else {
                bus.dev.vga.seq[1] |= 0x20;
            }
            set_lo(c, EAX, 0x12);
        }
        _ => {}
    }
}

// ------------------------------------------------------------ VBE 2.0

fn vbe_ok(c: &mut Cpu) {
    set16(c, EAX, 0x004F);
}
fn vbe_fail(c: &mut Cpu) {
    set16(c, EAX, 0x014F);
}

fn vbe(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    let f = al(c);
    if b.trace10 {
        eprintln!("vbe: 4F{f:02X} BX={:04X} CX={:04X} DX={:04X}", bx(c), cx(c), dx(c));
    }
    match f {
        0x00 => {
            let a = seg_lin(c, ES, c.r[EDI] & 0xFFFF);
            let sig = rd32(c, bus, a);
            let v2 = sig == u32::from_le_bytes(*b"VBE2");
            let mut blk = vec![0u8; if v2 { 512 } else { 256 }];
            blk[0..4].copy_from_slice(b"VESA");
            blk[4..6].copy_from_slice(&0x0200u16.to_le_bytes());
            let fp = |off: u16| ((VROM_SEG as u32) << 16 | off as u32).to_le_bytes();
            blk[6..10].copy_from_slice(&fp(OFF_OEM));
            blk[10..14].copy_from_slice(&0u32.to_le_bytes());
            blk[14..18].copy_from_slice(&fp(OFF_MODES));
            blk[18..20].copy_from_slice(&((crate::dev::vga::VRAM_SIZE >> 16) as u16).to_le_bytes());
            if v2 {
                blk[20..22].copy_from_slice(&0x0107u16.to_le_bytes());
                blk[22..26].copy_from_slice(&fp(OFF_VENDOR));
                blk[26..30].copy_from_slice(&fp(OFF_PRODUCT));
                blk[30..34].copy_from_slice(&fp(OFF_REV));
            }
            wr_block(c, bus, a, &blk);
            vbe_ok(c);
        }
        0x01 => {
            let Some(m) = vesa_mode(cx(c)) else { return vbe_fail(c) };
            let a = seg_lin(c, ES, c.r[EDI] & 0xFFFF);
            let mut blk = [0u8; 256];
            let lfb = m.bpp != 4;
            blk[0..2].copy_from_slice(&(0x1Fu16 | if lfb { 0x80 } else { 0 }).to_le_bytes());
            blk[2] = 0x07;
            blk[3] = 0;
            blk[4..6].copy_from_slice(&64u16.to_le_bytes());
            blk[6..8].copy_from_slice(&64u16.to_le_bytes());
            blk[8..10].copy_from_slice(&0xA000u16.to_le_bytes());
            blk[12..14].copy_from_slice(&OFF_VESA_WIN.to_le_bytes());
            blk[14..16].copy_from_slice(&VROM_SEG.to_le_bytes());
            blk[16..18].copy_from_slice(&(m.pitch() as u16).to_le_bytes());
            blk[18..20].copy_from_slice(&m.w.to_le_bytes());
            blk[20..22].copy_from_slice(&m.h.to_le_bytes());
            blk[22] = 8;
            blk[23] = 16;
            blk[24] = if m.bpp == 4 { 4 } else { 1 };
            blk[25] = m.bpp;
            blk[26] = 1;
            blk[27] = match m.bpp {
                4 => 3,
                8 => 4,
                _ => 6,
            };
            blk[28] = 0;
            let size = if m.bpp == 4 { m.pitch() * m.h as u32 * 4 } else { m.pitch() * m.h as u32 };
            blk[29] = ((crate::dev::vga::VRAM_SIZE as u32 / size.max(1)).clamp(1, 256) - 1) as u8;
            blk[30] = 1;
            match m.bpp {
                15 => blk[31..39].copy_from_slice(&[5, 10, 5, 5, 5, 0, 1, 15]),
                16 => blk[31..39].copy_from_slice(&[5, 11, 6, 5, 5, 0, 0, 0]),
                32 => blk[31..39].copy_from_slice(&[8, 16, 8, 8, 8, 0, 8, 24]),
                _ => {}
            }
            if lfb {
                let base = bus.dev.vga.lfb_base;
                blk[40..44].copy_from_slice(&base.to_le_bytes());
            }
            wr_block(c, bus, a, &blk);
            vbe_ok(c);
        }
        0x02 => {
            let req = bx(c);
            let mode = req & 0x1FF;
            if mode < 0x100 && mode != 0x6A {
                set_mode(b, c, bus, (mode as u8) | if req & 0x8000 != 0 { 0x80 } else { 0 });
                vbe_ok(c);
            } else if set_vesa_mode(b, c, bus, req) {
                vbe_ok(c);
                if c.seg[CS].sel == VROM_SEG && c.eip == OFF_INT10 as u32 + 6 {
                    queue_replay(bus, None);
                    c.eip = OFF_REPLAY as u32;
                }
            } else {
                vbe_fail(c);
            }
        }
        0x03 => {
            let m = if b.vid.vesa != 0 { b.vid.vesa } else { bda8(c, bus, 0x49) as u16 };
            set16(c, EBX, m);
            vbe_ok(c);
        }
        0x04 => match dl(c) {
            0 => {
                set16(c, EBX, 1);
                vbe_ok(c);
            }
            1 | 2 => vbe_ok(c),
            _ => vbe_fail(c),
        },
        0x05 => {
            vesa_window(b, c, bus);
        }
        0x06 => {
            let Some(m) = vesa_mode(b.vid.vesa) else { return vbe_fail(c) };
            let bpp_bytes = if m.bpp == 4 { 1 } else { m.bytes_pp() };
            match bl(c) {
                0 | 2 => {
                    let mut pitch = if bl(c) == 0 { cx(c) as u32 * bpp_bytes } else { cx(c) as u32 };
                    if m.bpp == 4 && bl(c) == 0 {
                        pitch = cx(c) as u32 / 8;
                    }
                    let off = if m.bpp == 4 { pitch / 2 } else { pitch / 8 };
                    let v = &mut bus.dev.vga;
                    v.crtc[0x13] = off as u8;
                    v.crtc[0x51] = (v.crtc[0x51] & !0x30) | (((off >> 8) & 3) << 4) as u8;
                }
                _ => {}
            }
            let v = &bus.dev.vga;
            let off = v.crtc[0x13] as u32 | ((v.crtc[0x51] as u32 >> 4) & 3) << 8;
            let pitch = if m.bpp == 4 { off * 2 } else { off * 8 };
            set16(c, EBX, pitch as u16);
            let px = if m.bpp == 4 { pitch * 8 } else { pitch / bpp_bytes };
            set16(c, ECX, px as u16);
            let lines = if m.bpp == 4 { crate::dev::vga::VRAM_SIZE as u32 / 4 / pitch.max(1) } else { crate::dev::vga::VRAM_SIZE as u32 / pitch.max(1) };
            set16(c, EDX, lines.min(0xFFFF) as u16);
            vbe_ok(c);
        }
        0x07 => {
            let Some(m) = vesa_mode(b.vid.vesa) else { return vbe_fail(c) };
            let v = &mut bus.dev.vga;
            let off = v.crtc[0x13] as u32 | ((v.crtc[0x51] as u32 >> 4) & 3) << 8;
            let pitch = if m.bpp == 4 { off * 2 } else { off * 8 };
            match bl(c) & 0x7F {
                0 => {
                    let (x, y) = (cx(c) as u32, dx(c) as u32);
                    let byte = if m.bpp == 4 { y * pitch + x / 8 } else { y * pitch + x * m.bytes_pp() };
                    let start = if m.bpp == 4 { byte } else { byte / 4 };
                    v.crtc[0x0C] = (start >> 8) as u8;
                    v.crtc[0x0D] = start as u8;
                    v.crtc[0x69] = ((start >> 16) & 0x1F) as u8;
                    if m.bpp == 4 {
                        v.attr[0x13] = (x & 7) as u8;
                    }
                    vbe_ok(c);
                }
                1 => {
                    let start = (v.crtc[0x0C] as u32) << 8 | v.crtc[0x0D] as u32 | (v.crtc[0x69] as u32 & 0x1F) << 16;
                    let byte = if m.bpp == 4 { start } else { start * 4 };
                    let y = byte / pitch.max(1);
                    let x = (byte % pitch.max(1)) / if m.bpp == 4 { 1 } else { m.bytes_pp() } * if m.bpp == 4 { 8 } else { 1 };
                    set16(c, EBX, 0);
                    set16(c, ECX, x as u16);
                    set16(c, EDX, y as u16);
                    vbe_ok(c);
                }
                _ => vbe_fail(c),
            }
        }
        0x08 => {
            if bl(c) == 1 {
                set_hi(c, EBX, 6);
                vbe_ok(c);
            } else {
                set_hi(c, EBX, 6);
                set16(c, EAX, 0x034F);
            }
        }
        0x09 => {
            let a = seg_lin(c, ES, c.r[EDI] & 0xFFFF);
            let start = dx(c) as usize;
            match bl(c) & 0x7F {
                0 => {
                    for k in 0..cx(c) as usize {
                        let i = start + k;
                        if i > 255 {
                            break;
                        }
                        let o = a + k as u32 * 4;
                        let (bb, g, r) = (rd8(c, bus, o), rd8(c, bus, o + 1), rd8(c, bus, o + 2));
                        bus.dev.vga.set_pal(i, r, g, bb);
                    }
                    vbe_ok(c);
                }
                1 => {
                    for k in 0..cx(c) as usize {
                        let i = start + k;
                        if i > 255 {
                            break;
                        }
                        let p = bus.dev.vga.pal[i];
                        let o = a + k as u32 * 4;
                        wr8(c, bus, o, p[2]);
                        wr8(c, bus, o + 1, p[1]);
                        wr8(c, bus, o + 2, p[0]);
                        wr8(c, bus, o + 3, 0);
                    }
                    vbe_ok(c);
                }
                _ => vbe_fail(c),
            }
        }
        0x10 => match bl(c) {
            0 => {
                set_hi(c, EBX, 0x70);
                set_lo(c, EBX, 0x10);
                vbe_ok(c);
            }
            1 => {
                let st = bh(c);
                bus.dev.vga.seq[0x0D] = match st {
                    0 => 0,
                    1 => 0x10,
                    2 => 0x40,
                    _ => 0x50,
                };
                vbe_ok(c);
            }
            2 => {
                let st = match bus.dev.vga.seq[0x0D] & 0xF0 {
                    0 => 0,
                    0x10 => 1,
                    0x40 => 2,
                    _ => 4,
                };
                set_hi(c, EBX, st);
                vbe_ok(c);
            }
            _ => vbe_fail(c),
        },
        _ => vbe_fail(c),
    }
}

fn vesa_window(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    let _ = b;
    if bl(c) & 0x7F != 0 {
        return vbe_fail(c);
    }
    let v = &mut bus.dev.vga;
    if bh(c) == 0 {
        let bank = dx(c) as u8 & 0x3F;
        v.crtc[0x6A] = bank;
        v.crtc[0x35] = (v.crtc[0x35] & 0xF0) | (bank & 0x0F);
        v.crtc[0x51] = (v.crtc[0x51] & !0x0C) | ((bank >> 4) & 3) << 2;
        if v.crtc[0x31] & 1 == 0 {
            v.crtc[0x31] |= 1;
        }
    } else {
        let bank = if v.crtc[0x6A] != 0 { v.crtc[0x6A] & 0x3F } else { (v.crtc[0x35] & 0x0F) | ((v.crtc[0x51] >> 2) & 3) << 4 };
        set16(c, EDX, bank as u16);
    }
    vbe_ok(c);
}

/// Far-call entry of the VESA window function (mode info WinFuncPtr).
pub fn vesa_window_call(b: &mut Bios, c: &mut Cpu, bus: &mut Bus) {
    vesa_window(b, c, bus);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 16 colours are the same in every 16-colour mode, whatever
    /// palette numbers the mode uses for them.
    #[test]
    fn sixteen_colours_look_the_same_in_every_mode() {
        let want: Vec<[u8; 3]> = default_256()[..16].to_vec();
        let mut m = crate::machine::Machine::new();
        for mode in [0x03, 0x0D, 0x0E, 0x10, 0x12] {
            let sm = STD_MODES.iter().find(|s| s.mode == mode).unwrap();
            load_dac(&mut m.bus, mode, false);
            let got: Vec<[u8; 3]> = sm.attr[..16].iter().map(|&a| m.bus.dev.vga.pal[a as usize]).collect();
            assert_eq!(got, want, "mode {mode:02X}");
        }
        // CGA: cyan, magenta, white; and white on black
        for (mode, colours) in [(0x04, vec![11, 13, 15]), (0x06, vec![15])] {
            let sm = STD_MODES.iter().find(|s| s.mode == mode).unwrap();
            load_dac(&mut m.bus, mode, false);
            for (i, c) in colours.into_iter().enumerate() {
                assert_eq!(m.bus.dev.vga.pal[sm.attr[i + 1] as usize], want[c], "mode {mode:02X}");
            }
        }
    }
}
