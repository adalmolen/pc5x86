//! The start window: choose one of the existing PCs, or make a new one by
//! giving it a name and memory. Its folder (`~/<name>`) is then created.

use crate::config::Config;
use crate::profile;
use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const W: usize = 960;
const H: usize = 600;
const MEMORY: [u32; 6] = [2, 4, 8, 16, 32, 64];

const BG: u32 = 0x00_1C_2A_5C;
const FG: u32 = 0x00_E8_E8_E8;
const DIM: u32 = 0x00_9A_A4_C0;
const HI: u32 = 0x00_FF_E0_60;
const FIELD: u32 = 0x00_0C_12_30;
const ERR: u32 = 0x00_FF_80_70;

static FONT16: &[u8; 4096] = include_bytes!("../assets/font8x16.bin");

/// How the page for a new PC ended.
enum Made {
    /// switch this PC on
    Start(PathBuf),
    /// the PC was made but stays off, or the user went back
    Back,
    /// the window was closed
    Closed,
}

/// Typed characters and pressed keys, collected by the window callback so
/// that a quick tap between two frames is not lost.
#[derive(Default)]
struct Input {
    chars: Vec<char>,
    keys: Vec<Key>,
}

struct Chars(Arc<Mutex<Input>>);

impl minifb::InputCallback for Chars {
    fn add_char(&mut self, c: u32) {
        if let Some(c) = char::from_u32(c)
            && !c.is_control()
        {
            self.0.lock().unwrap().chars.push(c);
        }
    }

    fn set_key_state(&mut self, key: Key, down: bool) {
        if down {
            self.0.lock().unwrap().keys.push(key);
        }
    }
}

struct Screen {
    px: Vec<u32>,
}

impl Screen {
    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, c: u32) {
        for yy in y..(y + h).min(H) {
            for xx in x..(x + w).min(W) {
                self.px[yy * W + xx] = c;
            }
        }
    }

    /// Text in the 8x16 font at double size (16x32 per character).
    fn text(&mut self, col: usize, row: usize, s: &str, c: u32) {
        let (x0, y0) = (col * 16, row * 32);
        for (i, ch) in s.chars().enumerate() {
            let g = cp437(ch) as usize * 16;
            for r in 0..16 {
                let bits = FONT16[g + r];
                for b in 0..8 {
                    if bits & (0x80 >> b) != 0 {
                        self.fill(x0 + (i * 8 + b) * 2, y0 + r * 2, 2, 2, c);
                    }
                }
            }
        }
    }
}

fn cp437(c: char) -> u8 {
    match c {
        ' '..='~' => c as u8,
        '◄' => 0x11,
        '►' => 0x10,
        '▲' => 0x1E,
        '▼' => 0x1F,
        '·' => 0xFA,
        '█' => 0xDB,
        'é' => 0x82,
        'ë' => 0x89,
        'ü' => 0x81,
        'ö' => 0x94,
        _ => b'?',
    }
}

/// Shorten a path for display, keeping its end.
fn short_path(p: &std::path::Path, n: usize) -> String {
    let s = p.display().to_string();
    let len = s.chars().count();
    if len <= n { s } else { format!("...{}", s.chars().skip(len + 3 - n).collect::<String>()) }
}

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    Name,
    Memory,
    Create,
}

/// The window and its input, shared by the pages.
struct Dialog {
    win: Window,
    typed: Arc<Mutex<Input>>,
    was_down: bool,
}

impl Dialog {
    fn open() -> Option<Dialog> {
        let mut win = match Window::new("PC-5x86", W, H, WindowOptions::default()) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("pc5x86: cannot open window: {e}");
                return None;
            }
        };
        win.set_target_fps(30);
        let typed = Arc::new(Mutex::new(Input::default()));
        win.set_input_callback(Box::new(Chars(typed.clone())));
        Some(Dialog { win, typed, was_down: false })
    }

    fn input(&mut self) -> Input {
        std::mem::take(&mut *self.typed.lock().unwrap())
    }

    /// Character cell (column, row) of a new mouse click.
    fn click(&mut self) -> Option<(usize, usize)> {
        let down = self.win.get_mouse_down(MouseButton::Left);
        let new = down && !self.was_down;
        self.was_down = down;
        if new { self.win.get_mouse_pos(MouseMode::Discard).map(|(x, y)| (x as usize / 16, y as usize / 32)) } else { None }
    }
}

/// Let the user choose a PC to switch on. `new` starts with the page for a
/// new PC, `rename` is a PC folder from before PCs had names, which gets one
/// first, and `note` is a message to show. Returns None when the user quits.
pub fn run(new: bool, rename: Option<PathBuf>, note: Option<String>) -> Option<PathBuf> {
    let mut d = Dialog::open()?;
    let mut note = note;
    if let Some(old) = rename {
        match new_pc(&mut d, Some(old.clone()), true) {
            Made::Start(dir) => return Some(dir),
            Made::Back => {}
            Made::Closed => return None,
        }
        if old.join(profile::SETTINGS).is_file() {
            let _ = profile::set_current(&old); // keeps its name
        }
    }
    let mut new = new;
    loop {
        let have = !profile::list().is_empty();
        if new || !have {
            new = false;
            match new_pc(&mut d, None, have) {
                Made::Start(dir) => return Some(dir),
                Made::Back if have || !profile::list().is_empty() => {}
                _ => return None,
            }
            continue;
        }
        match choose(&mut d, note.take()) {
            Chosen::Open(dir) => return Some(dir),
            Chosen::New => new = true,
            Chosen::Quit => return None,
        }
    }
}

enum Chosen {
    Open(PathBuf),
    New,
    Quit,
}

/// Rows of the list of PCs on the screen.
const LIST_TOP: usize = 4;
const LIST_ROWS: usize = 8;

fn choose(d: &mut Dialog, note: Option<String>) -> Chosen {
    d.win.set_title("PC-5x86 · Choose a PC");
    let mut pcs = profile::list();
    let last = profile::current();
    let is_last = |p: &profile::Pc| last.as_ref().is_some_and(|l| profile::same_folder(l, &p.dir));
    let mut sel = pcs.iter().position(|p| is_last(p) && !p.open).or_else(|| pcs.iter().position(|p| !p.open)).unwrap_or(0);
    let mut top = 0usize;
    let mut note = note;
    let mut looked = Instant::now();
    let mut clicked: Option<(usize, Instant)> = None;
    let mut sc = Screen { px: vec![BG; W * H] };
    while d.win.is_open() {
        // PCs are opened and closed by other copies of the program
        if looked.elapsed() > Duration::from_secs(1) {
            let dir = pcs.get(sel).map(|p| p.dir.clone());
            pcs = profile::list();
            looked = Instant::now();
            sel = pcs.iter().position(|p| Some(&p.dir) == dir.as_ref()).unwrap_or(sel.min(pcs.len().saturating_sub(1)));
        }
        if pcs.is_empty() {
            return Chosen::New;
        }
        let mut open = false;
        let was = sel;
        for k in d.input().keys {
            match k {
                Key::Escape => return Chosen::Quit,
                Key::N => return Chosen::New,
                Key::Up => sel = sel.saturating_sub(1),
                Key::Down => sel = (sel + 1).min(pcs.len() - 1),
                Key::Home => sel = 0,
                Key::End => sel = pcs.len() - 1,
                Key::PageUp => sel = sel.saturating_sub(LIST_ROWS),
                Key::PageDown => sel = (sel + LIST_ROWS).min(pcs.len() - 1),
                Key::Enter | Key::NumPadEnter => open = true,
                _ => {}
            }
        }
        if let Some((_, dy)) = d.win.get_scroll_wheel() {
            sel = if dy > 0.0 { sel.saturating_sub(1) } else if dy < 0.0 { (sel + 1).min(pcs.len() - 1) } else { sel };
        }
        if let Some((c, r)) = d.click() {
            if (LIST_TOP..LIST_TOP + LIST_ROWS).contains(&r) {
                let i = top + r - LIST_TOP;
                if i < pcs.len() {
                    sel = i;
                    open = clicked.is_some_and(|(j, t)| j == i && t.elapsed() < Duration::from_millis(500));
                    clicked = Some((i, Instant::now()));
                }
            } else if r == 15 {
                if (6..22).contains(&c) {
                    open = true;
                } else if (28..44).contains(&c) {
                    return Chosen::New;
                }
            }
        }
        if sel != was {
            note = None;
        }
        top = top.min(sel).max((sel + 1).saturating_sub(LIST_ROWS));
        if open {
            pcs[sel].open = profile::is_open(&pcs[sel].dir);
            if pcs[sel].open {
                note = Some(format!("\"{}\" is already open.", pcs[sel].name));
            } else {
                return Chosen::Open(pcs[sel].dir.clone());
            }
        }

        sc.px.fill(BG);
        sc.fill(0, 0, W, 64, 0x00_10_18_40);
        sc.text(2, 0, "PC-5x86 · Choose a PC", HI);
        sc.text(2, 2, "Open one of your PCs, or make a new one.", FG);
        sc.fill(2 * 16 - 8, LIST_TOP * 32 - 6, 56 * 16 + 16, LIST_ROWS * 32 + 12, FIELD);
        for (row, p) in pcs.iter().enumerate().skip(top).take(LIST_ROWS) {
            let y = LIST_TOP + row - top;
            if row == sel {
                sc.fill(2 * 16 - 8, y * 32, 56 * 16 + 16, 32, 0x00_2A_3A_70);
            }
            let c = if p.open { DIM } else if row == sel { HI } else { FG };
            sc.text(3, y, &short_name(&p.name, 30), c);
            sc.text(35, y, &format!("{:>2} MB", p.memory_mb), DIM);
            if p.open {
                sc.text(43, y, "already open", ERR);
            } else if is_last(p) {
                sc.text(43, y, "used last", DIM);
            }
        }
        if top > 0 {
            sc.text(57, LIST_TOP, "▲", HI);
        }
        if top + LIST_ROWS < pcs.len() {
            sc.text(57, LIST_TOP + LIST_ROWS - 1, "▼", HI);
        }
        match &note {
            Some(n) => sc.text(2, 13, &short_name(n, 56), ERR),
            None => sc.text(2, 13, &short_path(&pcs[sel].dir, 56), DIM),
        }
        let can = !pcs[sel].open;
        sc.fill(6 * 16, 15 * 32 - 4, 16 * 16, 40, if can { 0x00_2E_7D_32 } else { 0x00_30_38_50 });
        sc.text(12, 15, "Open", if can { FG } else { DIM });
        sc.fill(28 * 16, 15 * 32 - 4, 16 * 16, 40, 0x00_2A_3A_70);
        sc.text(33, 15, "New PC", FG);
        sc.text(2, 17, "Up/Down = choose   Enter = open   N = new PC   Esc = quit", DIM);
        if d.win.update_with_buffer(&sc.px, W, H).is_err() {
            return Chosen::Quit;
        }
    }
    Chosen::Quit
}

/// The page for a new PC. `existing` is a PC folder from before PCs had
/// names: then the page names that PC (renaming its folder) instead.
/// `back`: Esc goes back to the list of PCs.
fn new_pc(d: &mut Dialog, existing: Option<PathBuf>, back: bool) -> Made {
    d.win.set_title(if existing.is_some() { "PC-5x86 · Name your PC" } else { "PC-5x86 · Set up a new PC" });
    let mut cfg = match &existing {
        Some(d) => Config::load_or_create(&d.join(profile::SETTINGS)),
        None => Config::default(),
    };
    let mut name = match &existing {
        Some(d) => d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "PC-5x86".into()),
        None => "PC-5x86".to_string(),
    };
    let mut mem = MEMORY.iter().position(|&m| m == cfg.memory_mb).unwrap_or(2);
    let mut focus = Focus::Name;
    let mut error: Option<String> = None;
    let mut done: Option<PathBuf> = None;
    let mut sc = Screen { px: vec![BG; W * H] };
    let mut blink = 0u32;

    while d.win.is_open() {
        blink = blink.wrapping_add(1);
        let Input { chars, keys } = d.input();
        let click = d.click();
        let mut start: Option<bool> = None;

        if let Some(dir) = &done {
            // second page: switch it on?
            for k in &keys {
                match k {
                    Key::Enter | Key::NumPadEnter | Key::S | Key::Y | Key::J => start = Some(true),
                    Key::Escape | Key::Q | Key::N => start = Some(false),
                    _ => {}
                }
            }
            if let Some((c, r)) = click
                && r == 15
            {
                if (6..18).contains(&c) {
                    start = Some(true);
                } else if (22..36).contains(&c) {
                    start = Some(false);
                }
            }
            if let Some(s) = start {
                return if s { Made::Start(dir.clone()) } else { Made::Back };
            }
        } else {
            let mut submit = false;
            for k in &keys {
                match k {
                    Key::Escape => return Made::Back,
                    Key::Tab | Key::Down => {
                        focus = match focus {
                            Focus::Name => Focus::Memory,
                            Focus::Memory => Focus::Create,
                            Focus::Create => Focus::Name,
                        }
                    }
                    Key::Up => {
                        focus = match focus {
                            Focus::Name => Focus::Create,
                            Focus::Memory => Focus::Name,
                            Focus::Create => Focus::Memory,
                        }
                    }
                    Key::Left if focus == Focus::Memory => mem = mem.saturating_sub(1),
                    Key::Right if focus == Focus::Memory => mem = (mem + 1).min(MEMORY.len() - 1),
                    Key::Backspace if focus == Focus::Name => {
                        name.pop();
                    }
                    Key::Enter | Key::NumPadEnter => submit = true,
                    _ => {}
                }
            }
            if focus == Focus::Name {
                for c in chars {
                    if name.chars().count() < 24 {
                        name.push(c);
                    }
                }
            }
            if let Some((c, r)) = click {
                match r {
                    4 => focus = Focus::Name,
                    6 => {
                        focus = Focus::Memory;
                        if (20..22).contains(&c) {
                            mem = mem.saturating_sub(1);
                        } else if (28..31).contains(&c) {
                            mem = (mem + 1).min(MEMORY.len() - 1);
                        }
                    }
                    15 if (20..40).contains(&c) => submit = true,
                    _ => {}
                }
            }
            if submit {
                let clean = profile::clean_name(&name);
                let dir = profile::folder_for(&clean);
                cfg.memory_mb = MEMORY[mem];
                cfg.name = clean.clone();
                let result = if clean.is_empty() {
                    Err("please type a name for the PC".to_string())
                } else if let Some(old) = &existing {
                    rename_pc(old, &dir, &mut cfg)
                } else if let Some(p) = profile::folder_problem(&dir) {
                    Err(p.to_string())
                } else {
                    profile::create(&dir, &cfg).map_err(|e| e.to_string())
                };
                match result.and_then(|_| profile::set_current(&dir).map_err(|e| e.to_string())) {
                    Ok(()) => done = Some(dir),
                    Err(e) => error = Some(e),
                }
            }
        }

        // draw
        sc.px.fill(BG);
        sc.fill(0, 0, W, 64, 0x00_10_18_40);
        sc.text(2, 0, if existing.is_some() { "PC-5x86 · Name your PC" } else { "PC-5x86 · Set up a new PC" }, HI);
        if let Some(dir) = &done {
            let n = cfg.name.clone();
            sc.text(2, 3, &format!("\"{n}\" is ready."), FG);
            sc.text(2, 5, "Its folder:", DIM);
            sc.text(4, 6, &short_path(dir, 54), FG);
            sc.text(2, 8, "Diskette images (.img)  floppies", DIM);
            sc.text(2, 9, "CD images (.iso, .cue)  cdroms", DIM);
            sc.text(2, 10, "Files for drive D:      HOST", DIM);
            sc.text(2, 12, &format!("Switch {} on now?", short_name(&n, 30)), FG);
            sc.fill(6 * 16, 15 * 32 - 4, 12 * 16, 40, 0x00_2E_7D_32);
            sc.text(8, 15, "Start", FG);
            sc.fill(22 * 16, 15 * 32 - 4, 14 * 16, 40, 0x00_60_2A_2A);
            sc.text(24, 15, "Not now", FG);
            sc.text(2, 17, "Enter = start    Esc = not now", DIM);
        } else {
            sc.text(2, 2, if existing.is_some() { "Give this PC a name. Its folder gets that name." } else if back { "Give your new PC a name and memory." } else { "Welcome! Give your new PC a name and memory." }, FG);
            sc.text(2, 4, "Name", if focus == Focus::Name { HI } else { DIM });
            sc.fill(10 * 16, 4 * 32 - 2, 27 * 16, 36, FIELD);
            let cursor = if focus == Focus::Name && blink / 15 % 2 == 0 { "█" } else { "" };
            sc.text(11, 4, &format!("{name}{cursor}"), FG);
            sc.text(2, 6, "Memory", if focus == Focus::Memory { HI } else { DIM });
            sc.text(10, 6, "640 KB +", DIM);
            sc.text(20, 6, &format!("◄ {:>2} MB ►", MEMORY[mem]), if focus == Focus::Memory { HI } else { FG });
            let dir = profile::folder_for(&name);
            sc.text(2, 8, "Folder", DIM);
            sc.text(10, 8, &short_path(&dir, 48), FG);
            sc.text(2, 10, "The folder holds the hard disk C:, the settings", DIM);
            sc.text(2, 11, "and the folders floppies, cdroms and HOST (D:).", DIM);
            if let Some(e) = &error {
                sc.text(2, 13, &short_name(&format!("Cannot do that: {e}"), 56), ERR);
            }
            let label = if existing.is_some() { "Save name" } else { "Create PC" };
            sc.fill(20 * 16, 15 * 32 - 4, 20 * 16, 40, if focus == Focus::Create { 0x00_2E_7D_32 } else { 0x00_2A_3A_70 });
            sc.text(25, 15, label, FG);
            let esc = if back { "back" } else { "quit" };
            sc.text(2, 17, &format!("Tab = next field   ◄ ► = memory   Enter = OK   Esc = {esc}"), DIM);
        }
        if d.win.update_with_buffer(&sc.px, W, H).is_err() {
            return Made::Closed;
        }
    }
    Made::Closed
}

fn short_name(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Rename an existing PC folder to its new name and fix the paths in its
/// settings that pointed inside the old folder.
fn rename_pc(old: &std::path::Path, new: &std::path::Path, cfg: &mut Config) -> Result<(), String> {
    let same = old.canonicalize().ok() == new.canonicalize().ok() && new.exists();
    if profile::is_open(old) {
        return Err("this PC is open".into());
    }
    if !same {
        if new.exists() {
            return Err(format!("{} already exists", new.display()));
        }
        std::fs::rename(old, new).map_err(|e| e.to_string())?;
        let o = old.display().to_string();
        let n = new.display().to_string();
        for p in [&mut cfg.hdd, &mut cfg.floppy_a, &mut cfg.cdrom, &mut cfg.host_dir, &mut cfg.floppy_dir, &mut cfg.cdrom_dir] {
            if let Some(rest) = p.strip_prefix(&o) {
                *p = format!("{n}{rest}");
            }
        }
    }
    cfg.save(&new.join(profile::SETTINGS));
    Ok(())
}
