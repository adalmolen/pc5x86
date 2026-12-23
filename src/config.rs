//! Settings file (`pc5x86.toml` in the PC5x86 folder).
//!
//! A small reader and writer for the flat `key = value` subset of TOML the
//! settings need (strings, booleans, numbers and arrays of strings), so no
//! extra crates are required.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    /// Name of this PC (window title).
    pub name: String,
    /// Hard disk image for drive C: (512 MB). Created empty when missing.
    pub hdd: String,
    /// Diskette image in drive A: at power on.
    pub floppy_a: String,
    /// CD-ROM image (.iso or .cue) in the drive at power on.
    pub cdrom: String,
    /// Host folder offered to DOS as hard disk D:. Empty = off.
    pub host_dir: String,
    /// Write changes made on D: back to the host folder.
    pub host_write_back: bool,
    /// Network (NAT) on at power on.
    pub network: bool,
    /// Port forwards from the host to the guest, "tcp:8080:80".
    pub port_forward: Vec<String>,
    /// MAC address of the network card.
    pub mac_address: String,
    /// Diskette, hard disk and CD-ROM at the speed of the real drives.
    pub authentic_disk_speed: bool,
    /// Installed memory in MB (2 - 64).
    pub memory_mb: u32,
    /// 133 MHz (on) or about 25 MHz 486 speed (off).
    pub turbo: bool,
    /// Run the CPU as fast as the host can.
    pub unlimited_speed: bool,
    /// Drive motor, head and fan noises.
    pub drive_sounds: bool,
    /// Master volume 0.0 - 1.0.
    pub volume: f32,
    /// CRT look (scanlines, glow).
    pub crt_effect: bool,
    /// Window scale factor.
    pub window_scale: f32,
    /// Folders where the file dialogs start.
    pub floppy_dir: String,
    pub cdrom_dir: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            name: "PC-5x86".into(),
            hdd: "hdd-c.img".into(),
            floppy_a: String::new(),
            cdrom: String::new(),
            host_dir: "HOST".into(),
            host_write_back: true,
            network: false,
            port_forward: Vec::new(),
            mac_address: "52:54:00:12:34:56".into(),
            authentic_disk_speed: true,
            memory_mb: 8,
            turbo: true,
            unlimited_speed: false,
            drive_sounds: true,
            volume: 0.8,
            crt_effect: true,
            window_scale: 1.0,
            floppy_dir: "floppies".into(),
            cdrom_dir: "cdroms".into(),
        }
    }
}

/// The PC5x86 folder (`~/PC5x86`, or `PC5X86_HOME`).
pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("PC5X86_HOME") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("PC5x86")
}

#[derive(Debug, PartialEq)]
enum Value {
    Str(String),
    Bool(bool),
    Num(f64),
    List(Vec<String>),
}

fn parse_string(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start();
    let quote = s.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut it = s[1..].char_indices();
    while let Some((i, c)) = it.next() {
        if c == quote {
            return Some((out, &s[1 + i + 1..]));
        }
        if c == '\\' && quote == '"' {
            match it.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                o => {
                    out.push('\\');
                    out.push(o)
                }
            }
        } else {
            out.push(c);
        }
    }
    None
}

fn parse_value(s: &str) -> Option<Value> {
    let t = s.trim();
    if t.starts_with('"') || t.starts_with('\'') {
        return parse_string(t).map(|(v, _)| Value::Str(v));
    }
    if let Some(mut rest) = t.strip_prefix('[') {
        let mut items = Vec::new();
        loop {
            rest = rest.trim_start().trim_start_matches(',').trim_start();
            if rest.starts_with(']') || rest.is_empty() {
                break;
            }
            let (v, r) = parse_string(rest)?;
            items.push(v);
            rest = r;
        }
        return Some(Value::List(items));
    }
    let word = t.split('#').next().unwrap_or("").trim();
    match word {
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        _ => word.parse::<f64>().ok().map(Value::Num),
    }
}

fn esc(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Config {
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut errors = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with('[') {
                continue;
            }
            let Some((k, v)) = l.split_once('=') else {
                errors.push(format!("line {}: expected key = value", n + 1));
                continue;
            };
            let k = k.trim();
            let Some(v) = parse_value(v) else {
                errors.push(format!("line {}: bad value for {k}", n + 1));
                continue;
            };
            let ok = match (k, v) {
                ("name", Value::Str(s)) => (c.name = s, true).1,
                ("hdd", Value::Str(s)) => (c.hdd = s, true).1,
                ("floppy_a", Value::Str(s)) => (c.floppy_a = s, true).1,
                ("cdrom", Value::Str(s)) => (c.cdrom = s, true).1,
                ("host_dir", Value::Str(s)) => (c.host_dir = s, true).1,
                ("host_write_back", Value::Bool(b)) => (c.host_write_back = b, true).1,
                ("network", Value::Bool(b)) => (c.network = b, true).1,
                ("port_forward", Value::List(l)) => (c.port_forward = l, true).1,
                ("mac_address", Value::Str(s)) => (c.mac_address = s, true).1,
                ("authentic_disk_speed", Value::Bool(b)) => (c.authentic_disk_speed = b, true).1,
                ("memory_mb", Value::Num(x)) => (c.memory_mb = (x as u32).clamp(crate::bus::RAM_MB_MIN, crate::bus::RAM_MB_MAX), true).1,
                ("turbo", Value::Bool(b)) => (c.turbo = b, true).1,
                ("unlimited_speed", Value::Bool(b)) => (c.unlimited_speed = b, true).1,
                ("drive_sounds", Value::Bool(b)) => (c.drive_sounds = b, true).1,
                ("volume", Value::Num(x)) => (c.volume = (x as f32).clamp(0.0, 1.0), true).1,
                ("crt_effect", Value::Bool(b)) => (c.crt_effect = b, true).1,
                ("window_scale", Value::Num(x)) => (c.window_scale = (x as f32).clamp(0.5, 4.0), true).1,
                ("floppy_dir", Value::Str(s)) => (c.floppy_dir = s, true).1,
                ("cdrom_dir", Value::Str(s)) => (c.cdrom_dir = s, true).1,
                _ => false,
            };
            if !ok {
                errors.push(format!("line {}: unknown setting or wrong type: {k}", n + 1));
            }
        }
        (c, errors)
    }

    pub fn to_toml(&self) -> String {
        let mut s = String::from("# PC-5x86 emulator settings\n# Paths are relative to this folder unless absolute.\n\n");
        let b = |v: bool| if v { "true" } else { "false" };
        let list: Vec<String> = self.port_forward.iter().map(|x| esc(x)).collect();
        s += &format!("name = {}\n", esc(&self.name));
        s += &format!("hdd = {}\n", esc(&self.hdd));
        s += &format!("floppy_a = {}\n", esc(&self.floppy_a));
        s += &format!("cdrom = {}\n", esc(&self.cdrom));
        s += &format!("host_dir = {}\n", esc(&self.host_dir));
        s += &format!("host_write_back = {}\n", b(self.host_write_back));
        s += &format!("network = {}\n", b(self.network));
        s += &format!("port_forward = [{}]\n", list.join(", "));
        s += &format!("mac_address = {}\n", esc(&self.mac_address));
        s += &format!("authentic_disk_speed = {}\n", b(self.authentic_disk_speed));
        s += &format!("memory_mb = {}\n", self.memory_mb);
        s += &format!("turbo = {}\n", b(self.turbo));
        s += &format!("unlimited_speed = {}\n", b(self.unlimited_speed));
        s += &format!("drive_sounds = {}\n", b(self.drive_sounds));
        s += &format!("volume = {}\n", self.volume);
        s += &format!("crt_effect = {}\n", b(self.crt_effect));
        s += &format!("window_scale = {}\n", self.window_scale);
        s += &format!("floppy_dir = {}\n", esc(&self.floppy_dir));
        s += &format!("cdrom_dir = {}\n", esc(&self.cdrom_dir));
        s
    }

    pub fn load_or_create(path: &Path) -> Config {
        if let Ok(s) = std::fs::read_to_string(path) {
            let (c, errors) = Config::parse(&s);
            for e in errors {
                eprintln!("pc5x86: {}: {}", path.display(), e);
            }
            return c;
        }
        let c = Config::default();
        c.save(path);
        c
    }

    pub fn save(&self, path: &Path) {
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::write(path, self.to_toml());
    }

    pub fn resolve(base: &Path, p: &str) -> Option<PathBuf> {
        if p.trim().is_empty() {
            return None;
        }
        let pb = PathBuf::from(p);
        Some(if pb.is_absolute() { pb } else { base.join(pb) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut c = Config::default();
        c.port_forward = vec!["tcp:8080:80".into(), "udp:5000:5000".into()];
        c.host_dir = "C:\\Users\\x \"y\"".into();
        c.volume = 0.5;
        let (d, e) = Config::parse(&c.to_toml());
        assert!(e.is_empty(), "{e:?}");
        assert_eq!(d.port_forward, c.port_forward);
        assert_eq!(d.host_dir, c.host_dir);
        assert_eq!(d.volume, 0.5);
    }
}
