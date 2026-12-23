//! First start: give the PC a name, choose its memory and create its folder
//! (`~/<name>`), then ask whether to switch it on.

use crate::config::Config;
use crate::profile;
use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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

/// What the user chose.
pub struct Outcome {
    pub dir: PathBuf,
    pub start: bool,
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

/// Run the set-up window. `existing` is a PC folder from before PCs had
/// names: then the dialog names that PC (renaming its folder) instead of
/// creating a new one. Returns None when the user closes the window.
pub fn run(existing: Option<PathBuf>) -> Option<Outcome> {
    let mut win = match Window::new("PC-5x86 · Set up your PC", W, H, WindowOptions::default()) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("pc5x86: cannot open window: {e}");
            return None;
        }
    };
    win.set_target_fps(30);
    let typed = Arc::new(Mutex::new(Input::default()));
    win.set_input_callback(Box::new(Chars(typed.clone())));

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
    let mut was_down = false;
    let mut blink = 0u32;

    while win.is_open() {
        blink = blink.wrapping_add(1);
        let Input { chars, keys } = std::mem::take(&mut *typed.lock().unwrap());
        let click = {
            let down = win.get_mouse_down(MouseButton::Left);
            let c = down && !was_down;
            was_down = down;
            if c { win.get_mouse_pos(MouseMode::Discard).map(|(x, y)| (x as usize / 16, y as usize / 32)) } else { None }
        };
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
                return Some(Outcome { dir: dir.clone(), start: s });
            }
        } else {
            let mut submit = false;
            for k in &keys {
                match k {
                    Key::Escape => return None,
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
        sc.text(2, 0, if existing.is_some() { "PC-5x86 · Name your PC" } else { "PC-5x86 · Set up your PC" }, HI);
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
            sc.text(2, 2, if existing.is_some() { "Give this PC a name. Its folder gets that name." } else { "Welcome! Give your new PC a name and memory." }, FG);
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
            sc.text(2, 17, "Tab = next field   ◄ ► = memory   Enter = OK   Esc = quit", DIM);
        }
        if win.update_with_buffer(&sc.px, W, H).is_err() {
            return None;
        }
    }
    None
}

fn short_name(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Rename an existing PC folder to its new name and fix the paths in its
/// settings that pointed inside the old folder.
fn rename_pc(old: &std::path::Path, new: &std::path::Path, cfg: &mut Config) -> Result<(), String> {
    let same = old.canonicalize().ok() == new.canonicalize().ok() && new.exists();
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
