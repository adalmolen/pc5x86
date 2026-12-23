//! 8042 keyboard controller with an AT keyboard (scancode set 1 as seen by
//! software) and a PS/2 mouse on the auxiliary port.
//!
//! The keyboard does its own typematic repeat (host key repeat is ignored):
//! default delay 500 ms and 10.9 characters per second, programmable with
//! command F3h. Bytes are delivered one at a time through the output buffer;
//! bit 5 of the status register tells mouse bytes from keyboard bytes.

use std::collections::VecDeque;

const MS: u64 = 1_000_000;

#[derive(Clone, Copy, PartialEq)]
enum Src {
    Ctrl,
    Kbd,
    Aux,
}

pub struct Mouse {
    pub enabled: bool,
    pub rate: u32,
    pub resolution: u8,
    pub scaling21: bool,
    pub remote: bool,
    pub wrap: bool,
    pending: Option<u8>,
    pub dx: i32,
    pub dy: i32,
    pub buttons: u8,
    sent_buttons: u8,
    /// Button states not yet reported, in order, so that a click shorter
    /// than one report interval still reaches the software as a press and
    /// a release (otherwise double clicks get lost).
    btn_queue: VecDeque<u8>,
    next_report: u64,
}

impl Mouse {
    fn new() -> Mouse {
        Mouse {
            enabled: false,
            rate: 100,
            resolution: 2,
            scaling21: false,
            remote: false,
            wrap: false,
            pending: None,
            dx: 0,
            dy: 0,
            buttons: 0,
            sent_buttons: 0,
            btn_queue: VecDeque::new(),
            next_report: 0,
        }
    }
    fn defaults(&mut self) {
        self.rate = 100;
        self.resolution = 2;
        self.scaling21 = false;
        self.enabled = false;
        self.remote = false;
        self.dx = 0;
        self.dy = 0;
        self.btn_queue.clear();
    }
    /// Build one movement packet from the accumulated motion.
    fn packet(&mut self) -> [u8; 3] {
        if let Some(b) = self.btn_queue.pop_front() {
            self.buttons = b;
        }
        let dx = self.dx.clamp(-255, 255);
        let dy = self.dy.clamp(-255, 255);
        self.dx -= dx;
        self.dy -= dy;
        let mut b0 = 0x08 | (self.buttons & 7);
        if dx < 0 {
            b0 |= 0x10;
        }
        if dy < 0 {
            b0 |= 0x20;
        }
        self.sent_buttons = self.buttons;
        [b0, dx as u8, dy as u8]
    }
}

pub struct Kbc {
    queue: VecDeque<(u8, Src)>,
    kbd_queue: VecDeque<u8>,
    aux_queue: VecDeque<u8>,
    obf: Option<(u8, Src)>,
    pub cmd_byte: u8,
    pending_cmd: Option<u8>,
    kbd_pending: Option<u8>,
    pub a20: bool,
    pub reset_request: bool,
    kbd_enabled: bool,
    last_was_cmd: bool,
    last_data: u8,
    pub leds: u8,
    /// time before the next byte may enter the output buffer
    ready_at: u64,
    /// interrupt requests produced since the last call to `take_irqs`
    irq1: bool,
    irq12: bool,
    pub mouse: Mouse,
    // typematic
    held: Vec<Vec<u8>>,
    repeat_at: u64,
    pub typematic_delay: u64,
    pub typematic_period: u64,
    pub now: u64,
    /// output buffer full since (for the lost-interrupt safety net)
    pub obf_since: u64,
}

impl Default for Kbc {
    fn default() -> Self {
        Self::new()
    }
}

impl Kbc {
    pub fn new() -> Kbc {
        Kbc {
            queue: VecDeque::new(),
            kbd_queue: VecDeque::new(),
            aux_queue: VecDeque::new(),
            obf: None,
            cmd_byte: 0x45,
            pending_cmd: None,
            kbd_pending: None,
            a20: false,
            reset_request: false,
            kbd_enabled: true,
            last_was_cmd: false,
            last_data: 0,
            leds: 0,
            ready_at: 0,
            irq1: false,
            irq12: false,
            mouse: Mouse::new(),
            held: Vec::new(),
            repeat_at: 0,
            typematic_delay: 500 * MS,
            typematic_period: 92 * MS,
            now: 0,
            obf_since: 0,
        }
    }

    /// Full reset at power-on and on every POST.
    pub fn reset(&mut self) {
        let now = self.now;
        *self = Kbc::new();
        self.now = now;
        self.cmd_byte = 0x65 | 0x20; // translate, aux disabled, sys flag, kbd irq
    }

    pub fn read_status(&self) -> u8 {
        let mut s = 0x10 | (self.cmd_byte & 0x04); // keylock open, system flag
        if let Some((_, src)) = self.obf {
            s |= 1;
            if src == Src::Aux {
                s |= 0x20;
            }
        }
        if self.last_was_cmd {
            s |= 8;
        }
        s
    }

    pub fn read_data(&mut self) -> u8 {
        match self.obf.take() {
            Some((v, src)) => {
                if trace_kbc() && matches!(src, Src::Aux) {
                    eprintln!("kbc: read aux {:02X}", v);
                }
                self.last_data = v;
                // a short gap before the next byte, as on real hardware
                self.ready_at = self.now + MS / 2;
                v
            }
            // the port keeps its last value: games read it in their own
            // keyboard handler and then chain to the BIOS which reads again
            None => self.last_data,
        }
    }

    pub fn has_data(&self) -> bool {
        self.obf.is_some()
    }

    pub fn obf_is_aux(&self) -> bool {
        matches!(self.obf, Some((_, Src::Aux)))
    }

    pub fn take_irqs(&mut self) -> (bool, bool) {
        let r = (self.irq1, self.irq12);
        self.irq1 = false;
        self.irq12 = false;
        r
    }

    /// Whether the byte in the output buffer is supposed to interrupt.
    pub fn obf_irq(&self) -> Option<u8> {
        match self.obf {
            Some((_, Src::Kbd)) if self.cmd_byte & 1 != 0 => Some(1),
            Some((_, Src::Aux)) if self.cmd_byte & 2 != 0 => Some(12),
            _ => None,
        }
    }

    pub fn tick(&mut self, now: u64) {
        self.now = now;
        // typematic repeat of the last key held down
        if let Some(k) = self.held.last()
            && now >= self.repeat_at
            && self.repeat_at != 0
        {
            let k = k.clone();
            for b in k {
                self.kbd_byte(b);
            }
            self.repeat_at = now + self.typematic_period;
        }
        // mouse stream reports
        let m = &mut self.mouse;
        if m.enabled && !m.remote && !m.wrap && now >= m.next_report && (m.dx != 0 || m.dy != 0 || m.buttons != m.sent_buttons || !m.btn_queue.is_empty()) && self.aux_queue.len() < 30 {
            m.next_report = now + 1_000_000_000 / m.rate.max(10) as u64;
            let p = m.packet();
            if trace_kbc() {
                eprintln!("kbc: mouse packet {:02X?} cmd byte {:02X} obf {:?}", p, self.cmd_byte, self.obf.map(|o| o.0));
            }
            self.aux_queue.extend(p);
        }
        self.fill();
    }

    fn fill(&mut self) {
        if self.obf.is_some() || self.now < self.ready_at {
            return;
        }
        let next = if let Some(v) = self.queue.pop_front() {
            Some(v)
        } else if self.cmd_byte & 0x20 == 0 && !self.aux_queue.is_empty() {
            self.aux_queue.pop_front().map(|b| (b, Src::Aux))
        } else if self.cmd_byte & 0x10 == 0 && !self.kbd_queue.is_empty() {
            self.kbd_queue.pop_front().map(|b| (b, Src::Kbd))
        } else {
            None
        };
        if let Some((b, src)) = next {
            self.obf = Some((b, src));
            self.obf_since = self.now;
            match src {
                Src::Kbd if self.cmd_byte & 1 != 0 => self.irq1 = true,
                Src::Aux if self.cmd_byte & 2 != 0 => self.irq12 = true,
                _ => {}
            }
        }
    }

    fn kbd_byte(&mut self, b: u8) {
        if self.kbd_enabled && self.kbd_queue.len() < 64 {
            self.kbd_queue.push_back(b);
        }
    }

    /// A key went down: `make` is its set 1 make sequence.
    pub fn key_down(&mut self, make: &[u8]) {
        if make.is_empty() {
            return;
        }
        for &b in make {
            self.kbd_byte(b);
        }
        // Pause has no repeat and no break code
        if make[0] == 0xE1 {
            return;
        }
        self.held.retain(|k| k.as_slice() != make);
        self.held.push(make.to_vec());
        self.repeat_at = self.now + self.typematic_delay;
    }

    /// A key was released: `make` is its make sequence; the break code is
    /// derived from it.
    pub fn key_up(&mut self, make: &[u8]) {
        if make.is_empty() || make[0] == 0xE1 {
            return;
        }
        let was_held = self.held.iter().any(|k| k.as_slice() == make);
        self.held.retain(|k| k.as_slice() != make);
        if !was_held {
            return;
        }
        let n = make.len();
        for (i, &b) in make.iter().enumerate() {
            // E0 prefixes stay, the last byte gets bit 7
            self.kbd_byte(if i == n - 1 { b | 0x80 } else { b });
        }
        if let Some(_k) = self.held.last() {
            // the previous key does not resume repeating on a real keyboard
            self.repeat_at = 0;
        }
    }

    /// Release all keys (focus loss).
    pub fn release_all(&mut self) {
        let held = std::mem::take(&mut self.held);
        for k in held {
            self.held.push(k.clone());
            self.key_up(&k);
        }
    }

    pub fn keys_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// Host mouse motion in mouse counts (x right, y up) and buttons.
    pub fn mouse_motion(&mut self, dx: i32, dy: i32, buttons: u8) {
        if trace_kbc() {
            eprintln!("kbc: motion {dx},{dy} enabled={} remote={} wrap={} rate={}", self.mouse.enabled, self.mouse.remote, self.mouse.wrap, self.mouse.rate);
        }
        let m = &mut self.mouse;
        m.dx = (m.dx + dx).clamp(-2000, 2000);
        m.dy = (m.dy + dy).clamp(-2000, 2000);
        let last = m.btn_queue.back().copied().unwrap_or(m.buttons);
        if buttons != last && m.btn_queue.len() < 16 {
            m.btn_queue.push_back(buttons);
        }
    }

    fn ctrl_reply(&mut self, v: u8, src: Src) {
        self.queue.push_back((v, src));
        self.fill();
    }

    pub fn write_cmd(&mut self, v: u8) {
        if trace_kbc() {
            eprintln!("kbc: cmd {:02X} (cmd byte {:02X})", v, self.cmd_byte);
        }
        self.last_was_cmd = true;
        match v {
            0x20..=0x3F => {
                let b = if v == 0x20 { self.cmd_byte } else { 0 };
                self.ctrl_reply(b, Src::Ctrl)
            }
            0x60..=0x7F | 0xD1 | 0xD2 | 0xD3 | 0xD4 => self.pending_cmd = Some(v),
            0xA7 => self.cmd_byte |= 0x20,
            0xA8 => self.cmd_byte &= !0x20,
            0xA9 => self.ctrl_reply(0x00, Src::Ctrl),
            0xAA => {
                self.cmd_byte |= 0x04;
                self.ctrl_reply(0x55, Src::Ctrl)
            }
            0xAB => self.ctrl_reply(0x00, Src::Ctrl),
            0xAD => self.cmd_byte |= 0x10,
            0xAE => self.cmd_byte &= !0x10,
            0xC0 => self.ctrl_reply(0xBF, Src::Ctrl), // keylock open, colour
            0xD0 => {
                let mut o = 0x01 | (self.a20 as u8) << 1;
                if matches!(self.obf, Some((_, Src::Kbd))) {
                    o |= 0x10;
                }
                if matches!(self.obf, Some((_, Src::Aux))) {
                    o |= 0x20;
                }
                o |= 0xC0;
                self.ctrl_reply(o, Src::Ctrl)
            }
            0xDD => self.a20 = false,
            0xDF => self.a20 = true,
            0xE0 => self.ctrl_reply(0x00, Src::Ctrl),
            0xF0..=0xFF => {
                if v & 1 == 0 {
                    self.reset_request = true;
                }
            }
            _ => {}
        }
    }

    pub fn write_data(&mut self, v: u8) {
        if trace_kbc() {
            eprintln!("kbc: data {:02X} after {:02X?}", v, self.pending_cmd);
        }
        self.last_was_cmd = false;
        if let Some(c) = self.pending_cmd.take() {
            match c {
                0x60 => self.cmd_byte = v,
                0x61..=0x7F => {}
                0xD1 => {
                    self.a20 = v & 2 != 0;
                    if v & 1 == 0 {
                        self.reset_request = true;
                    }
                }
                0xD2 => self.ctrl_reply(v, Src::Kbd),
                0xD3 => self.ctrl_reply(v, Src::Aux),
                0xD4 => self.aux_write(v),
                _ => {}
            }
            return;
        }
        self.kbd_write(v);
    }

    fn kbd_reply(&mut self, v: u8) {
        self.queue.push_back((v, Src::Kbd));
        self.fill();
    }

    fn kbd_write(&mut self, v: u8) {
        // writing to the keyboard enables its interface again
        self.cmd_byte &= !0x10;
        if let Some(c) = self.kbd_pending.take() {
            match c {
                0xED => self.leds = v & 7,
                0xF3 => {
                    self.typematic_delay = (250 + 250 * ((v >> 5) & 3) as u64) * MS;
                    // period = (8 + A) * 2^B * 4.17 ms
                    let a = (v & 7) as u64;
                    let b = ((v >> 3) & 3) as u64;
                    self.typematic_period = (8 + a) * (1 << b) * 4_170_000;
                }
                _ => {}
            }
            self.kbd_reply(0xFA);
            return;
        }
        match v {
            0xFF => {
                self.kbd_queue.clear();
                self.kbd_reply(0xFA);
                self.kbd_reply(0xAA);
                self.kbd_enabled = true;
                self.typematic_delay = 500 * MS;
                self.typematic_period = 92 * MS;
            }
            0xFE => {}
            0xF6 => {
                self.typematic_delay = 500 * MS;
                self.typematic_period = 92 * MS;
                self.kbd_reply(0xFA)
            }
            0xF5 => {
                self.kbd_enabled = false;
                self.kbd_reply(0xFA);
            }
            0xF4 => {
                self.kbd_enabled = true;
                self.kbd_queue.clear();
                self.kbd_reply(0xFA);
            }
            0xF2 => {
                self.kbd_reply(0xFA);
                self.kbd_reply(0xAB);
                self.kbd_reply(0x41);
            }
            0xEE => self.kbd_reply(0xEE),
            0xED | 0xF3 | 0xF0 => {
                self.kbd_pending = Some(v);
                self.kbd_reply(0xFA);
            }
            _ => self.kbd_reply(0xFA),
        }
    }

    fn aux_reply(&mut self, v: u8) {
        self.queue.push_back((v, Src::Aux));
        self.fill();
    }

    fn aux_write(&mut self, v: u8) {
        // writing to the mouse enables the aux interface
        self.cmd_byte &= !0x20;
        let m = &mut self.mouse;
        if m.wrap && v != 0xEC && v != 0xFF {
            self.aux_reply(v);
            return;
        }
        if let Some(c) = m.pending.take() {
            match c {
                0xF3 => m.rate = (v as u32).clamp(10, 200),
                0xE8 => m.resolution = v & 3,
                _ => {}
            }
            self.aux_reply(0xFA);
            return;
        }
        match v {
            0xFF => {
                m.defaults();
                m.wrap = false;
                self.aux_queue.clear();
                self.aux_reply(0xFA);
                self.aux_reply(0xAA);
                self.aux_reply(0x00);
            }
            0xFE => self.aux_reply(0xFE),
            0xF6 => {
                m.defaults();
                self.aux_reply(0xFA);
            }
            0xF5 => {
                m.enabled = false;
                self.aux_queue.clear();
                self.aux_reply(0xFA);
            }
            0xF4 => {
                m.enabled = true;
                m.dx = 0;
                m.dy = 0;
                self.aux_reply(0xFA);
            }
            0xF3 | 0xE8 => {
                m.pending = Some(v);
                self.aux_reply(0xFA);
            }
            0xF2 => {
                self.aux_reply(0xFA);
                self.aux_reply(0x00);
            }
            0xF0 => {
                m.remote = true;
                self.aux_reply(0xFA);
            }
            0xEE => {
                m.wrap = true;
                self.aux_reply(0xFA);
            }
            0xEC => {
                m.wrap = false;
                self.aux_reply(0xFA);
            }
            0xEB => {
                let p = m.packet();
                self.aux_reply(0xFA);
                for b in p {
                    self.aux_reply(b);
                }
            }
            0xEA => {
                m.remote = false;
                self.aux_reply(0xFA);
            }
            0xE9 => {
                let st = (m.remote as u8) << 6 | (m.enabled as u8) << 5 | (m.scaling21 as u8) << 4 | (m.buttons & 1) << 2 | (m.buttons & 4) >> 1 | (m.buttons & 2) >> 1;
                let (res, rate) = (m.resolution, m.rate as u8);
                self.aux_reply(0xFA);
                self.aux_reply(st);
                self.aux_reply(res);
                self.aux_reply(rate);
            }
            0xE7 => {
                m.scaling21 = true;
                self.aux_reply(0xFA);
            }
            0xE6 => {
                m.scaling21 = false;
                self.aux_reply(0xFA);
            }
            _ => self.aux_reply(0xFE),
        }
    }
}

pub(crate) fn trace_kbc() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("PC5X86_TRACE_KBC").is_some())
}
