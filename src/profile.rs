//! Which PC to start: every PC has its own folder (`~/<name>`) holding its
//! settings, hard disk, CMOS and the floppies, cdroms and HOST folders. A
//! small file in the platform's settings folder remembers the last one.
//! A PC that is switched on holds a lock on a file in its folder, so that a
//! second copy of the program can see that it is in use.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

/// Settings file name inside a PC folder.
pub const SETTINGS: &str = "pc5x86.toml";
/// File inside a PC folder that is locked while the PC is open.
const LOCK: &str = "pc5x86.lock";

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

/// The folder of the PC used last, if there is one.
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

/// Remember `dir` as the PC used last.
pub fn set_current(dir: &Path) -> std::io::Result<()> {
    let r = registry_path();
    if let Some(p) = r.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(r, format!("{}\n", dir.display()))
}

/// A PC that can be opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Pc {
    pub name: String,
    pub dir: PathBuf,
    pub memory_mb: u32,
    pub open: bool,
}

/// All PCs: the folders with a settings file directly in the home folder,
/// and the one used last wherever it is. Sorted by name.
pub fn list() -> Vec<Pc> {
    list_in(&home(), current())
}

fn list_in(home: &Path, last: Option<PathBuf>) -> Vec<Pc> {
    // looking into these makes macOS ask for permission, and PCs are not
    // created there
    const SKIP: [&str; 9] = ["Applications", "Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public"];
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            !n.starts_with('.') && !SKIP.contains(&n.as_str())
        })
        .map(|e| e.path())
        .collect();
    if let Some(d) = last
        && !dirs.iter().any(|x| same_folder(x, &d))
    {
        dirs.push(d);
    }
    let mut pcs: Vec<Pc> = dirs
        .into_iter()
        .filter_map(|dir| {
            let text = std::fs::read_to_string(dir.join(SETTINGS)).ok()?;
            let cfg = crate::config::Config::parse(&text).0;
            let folder = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let name = if cfg.name.trim().is_empty() { folder } else { cfg.name };
            Some(Pc { name, memory_mb: cfg.memory_mb, open: is_open(&dir), dir })
        })
        .collect();
    pcs.sort_by_key(|p| (p.name.to_lowercase(), p.dir.clone()));
    pcs
}

pub fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Is this PC switched on in some copy of the program?
pub fn is_open(dir: &Path) -> bool {
    // A shared lock: looking at the same moment as another copy of the
    // program does not make the PC seem open.
    match File::open(dir.join(LOCK)) {
        Ok(f) => matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)),
        Err(_) => false,
    }
}

/// Keeps a PC reserved for this process. The operating system releases it
/// when the process ends, also after a crash.
pub struct PcLock(#[allow(dead_code)] Option<File>);

/// Reserve the PC in `dir`. None when it is already open.
pub fn lock(dir: &Path) -> Option<PcLock> {
    let Ok(f) = File::options().read(true).write(true).create(true).truncate(false).open(dir.join(LOCK)) else {
        return Some(PcLock(None)); // read-only folder: nothing to protect
    };
    for _ in 0..10 {
        match f.try_lock() {
            Ok(()) => return Some(PcLock(Some(f))),
            // another copy may just be looking whether the PC is open
            Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(20)),
            // a file system without locks
            Err(TryLockError::Error(_)) => return Some(PcLock(None)),
        }
    }
    None
}

/// The folder meant by `--pc`: a folder, or the name of a PC.
pub fn find(what: &str) -> Option<PathBuf> {
    let p = std::path::absolute(what).ok()?;
    if p.join(SETTINGS).is_file() {
        return Some(p);
    }
    list().into_iter().find(|pc| pc.name.eq_ignore_ascii_case(what)).map(|pc| pc.dir)
}

/// The program that shows the start window. On macOS a PC runs in an app
/// inside that app: `PC-5x86.app/Contents/Helpers/PC-5x86 Machine.app`.
pub fn program() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let outer = exe.ancestors().nth(4).filter(|p| p.ends_with("Contents/Helpers")).and_then(|p| p.parent()).map(|p| p.join("MacOS/pc5x86"));
    Ok(outer.filter(|p| p.is_file()).unwrap_or(exe))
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
        return Some("there already is a PC with that name");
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

    #[test]
    fn list_shows_all_pcs_and_which_are_open() {
        let home = std::env::temp_dir().join(format!("pc5x86-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let make = |folder: &str, name: &str| {
            let cfg = crate::config::Config { name: name.into(), ..Default::default() };
            create(&home.join(folder), &cfg).unwrap();
        };
        make("Work", "Work");
        make("Games", "games");
        make("Copy", "");
        make("elsewhere/Far", "Far");
        std::fs::create_dir_all(home.join("Not a PC")).unwrap();
        let far = home.join("elsewhere/Far");
        let names = |last: Option<PathBuf>| list_in(&home, last).iter().map(|p| (p.name.clone(), p.open)).collect::<Vec<_>>();
        let pc = |n: &str, open: bool| (n.to_string(), open);
        assert_eq!(names(Some(home.join("Work"))), [pc("Copy", false), pc("games", false), pc("Work", false)]);

        let held = lock(&home.join("Games")).expect("free");
        assert!(lock(&home.join("Games")).is_none(), "opened twice");
        assert_eq!(names(Some(far)), [pc("Copy", false), pc("Far", false), pc("games", true), pc("Work", false)]);
        drop(held);
        assert!(lock(&home.join("Games")).is_some());
        assert!(folder_problem(&home.join("Work")).is_some());
        assert!(folder_problem(&home.join("New")).is_none());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
