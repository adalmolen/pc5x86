//! Which PC to start: every PC has its own folder (`~/<name>`) holding its
//! settings, hard disk, CMOS and the floppies, cdroms and HOST folders. A
//! small file in the platform's settings folder remembers the last one.

use std::path::{Path, PathBuf};

/// Settings file name inside a PC folder.
pub const SETTINGS: &str = "pc5x86.toml";

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into()))
}

/// The file that remembers the current PC folder.
pub fn registry_path() -> PathBuf {
    if let Ok(d) = std::env::var("PC5X86_REGISTRY") {
        return PathBuf::from(d);
    }
    let dir = if cfg!(target_os = "macos") {
        home().join("Library/Application Support/PC-5x86")
    } else if cfg!(windows) {
        std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| home()).join("PC-5x86")
    } else {
        std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".config")).join("pc5x86")
    };
    dir.join("current-pc.txt")
}

/// The folder of the PC to start, if one has been set up.
pub fn current() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("PC5X86_HOME") {
        return Some(PathBuf::from(d));
    }
    if let Ok(s) = std::fs::read_to_string(registry_path()) {
        let p = PathBuf::from(s.trim());
        if p.join(SETTINGS).is_file() {
            return Some(p);
        }
    }
    // the folder used before PCs had names
    let legacy = home().join("PC5x86");
    legacy.join(SETTINGS).is_file().then_some(legacy)
}

/// Remember `dir` as the PC to start next time.
pub fn set_current(dir: &Path) -> std::io::Result<()> {
    let r = registry_path();
    if let Some(p) = r.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(r, format!("{}\n", dir.display()))
}

/// Clean up a PC name typed by the user: letters, digits, spaces, `-`, `_`
/// and `.`, at most 24 characters, no leading or trailing spaces or dots.
pub fn clean_name(s: &str) -> String {
    let t: String = s.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')).take(24).collect();
    t.trim_matches(|c: char| c == ' ' || c == '.').to_string()
}

/// The folder a new PC called `name` gets: `~/<name>`.
pub fn folder_for(name: &str) -> PathBuf {
    home().join(clean_name(name))
}

/// Why a folder cannot hold a new PC, if it cannot.
pub fn folder_problem(dir: &Path) -> Option<&'static str> {
    if dir.join(SETTINGS).is_file() {
        return None; // an existing PC: it is opened as it is
    }
    match std::fs::read_dir(dir) {
        Ok(mut it) => it.next().is_some().then_some("that folder already exists and is not empty"),
        Err(_) => None,
    }
}

/// Create the folder of a new PC with its settings and subfolders.
pub fn create(dir: &Path, cfg: &crate::config::Config) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for d in [&cfg.host_dir, &cfg.floppy_dir, &cfg.cdrom_dir] {
        if !d.is_empty() {
            std::fs::create_dir_all(dir.join(d))?;
        }
    }
    if !dir.join(SETTINGS).is_file() {
        std::fs::write(dir.join(SETTINGS), cfg.to_toml())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(clean_name("  My 486/DX..  "), "My 486DX");
        assert_eq!(clean_name("Retro-PC_1"), "Retro-PC_1");
        assert_eq!(clean_name("abcdefghijklmnopqrstuvwxyz"), "abcdefghijklmnopqrstuvwx");
        assert_eq!(clean_name("../.."), "");
    }
}
