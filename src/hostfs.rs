//! Host folder exposed to DOS as a second hard disk (drive D:).
//!
//! At power on a FAT16 hard disk image is built in memory from the contents
//! of a folder on the host. DOS sees an ordinary partitioned hard disk. When
//! DOS writes to it, the changes are written back to the host folder: new and
//! changed files are written, files deleted in DOS are deleted on the host
//! (only files that were unchanged on the host since they were read).

use crate::disk::{Disk, DiskKind, Sparse};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const PART_LBA: u32 = 63;
/// Physical (IDE) geometry
const HEADS: u32 = 16;
const SPT: u32 = 63;
/// At most 2 GB (the FAT16 limit with 32 KB clusters).
const MAX_SECTORS: u32 = 4_190_000;

#[derive(Clone)]
struct Known {
    host: PathBuf,
    hash: u64,
    size: u32,
    host_mtime: Option<SystemTime>,
    host_size: u64,
}

pub struct HostFs {
    pub root: PathBuf,
    spc: u32,
    reserved: u32,
    fat_sectors: u32,
    root_entries: u32,
    total: u32,
    files: HashMap<String, Known>,
    dirs: HashMap<String, PathBuf>,
    pub writeback: bool,
    pub skipped: Vec<String>,
    pub log: Vec<String>,
    bios_heads: std::cell::Cell<u32>,
}

struct Entry {
    name83: [u8; 11],
    host: PathBuf,
    is_dir: bool,
    size: u32,
    mtime: SystemTime,
    children: Vec<Entry>,
    cluster: u32,
}

fn dos_time(t: SystemTime) -> (u16, u16) {
    let unix = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, h, mi, s, _) = crate::hosttime::split(unix + crate::hosttime::utc_offset(unix));
    let y = (y - 1980).clamp(0, 127) as u16;
    let date = (y << 9) | ((mo as u16) << 5) | d as u16;
    let time = ((h as u16) << 11) | ((mi as u16) << 5) | (s as u16 / 2);
    (time, date)
}

/// BIOS (translated) head count used in the partition table, matching the
/// LBA-assist translation of the BIOS.
pub fn bios_heads(total_sectors: u32) -> u32 {
    let cyl16 = total_sectors / (16 * 63);
    if cyl16 <= 1024 {
        16
    } else if cyl16 <= 2048 {
        32
    } else if cyl16 <= 4096 {
        64
    } else {
        128
    }
}

fn clean_part(s: &str, max: usize) -> String {
    let mut o = String::new();
    for c in s.chars() {
        let c = c.to_ascii_uppercase();
        if c.is_ascii_alphanumeric() || "!#$%&'()-@^_`{}~".contains(c) {
            o.push(c);
        }
        if o.len() >= max {
            break;
        }
    }
    o
}

/// Convert a host file name to a unique DOS 8.3 name.
fn make_83(name: &str, used: &mut HashSet<[u8; 11]>) -> [u8; 11] {
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    };
    let b = clean_part(base, 8);
    let e = clean_part(ext, 3);
    let exact = name.len() <= 12
        && b.len() == base.len()
        && e.len() == ext.len()
        && b.eq_ignore_ascii_case(base);
    let fmt = |b: &str, e: &str| {
        let mut n = [b' '; 11];
        for (i, c) in b.bytes().take(8).enumerate() {
            n[i] = c;
        }
        for (i, c) in e.bytes().take(3).enumerate() {
            n[8 + i] = c;
        }
        n
    };
    let b = if b.is_empty() { "_".to_string() } else { b };
    if exact {
        let n = fmt(&b, &e);
        if used.insert(n) {
            return n;
        }
    }
    for i in 1..100000 {
        let suffix = format!("~{}", i);
        let keep = 8usize.saturating_sub(suffix.len()).min(b.len());
        let n = fmt(&format!("{}{}", &b[..keep], suffix), &e);
        if used.insert(n) {
            return n;
        }
    }
    fmt("_", "")
}

fn name83_to_string(n: &[u8]) -> String {
    let base = String::from_utf8_lossy(&n[0..8]).trim_end().to_string();
    let ext = String::from_utf8_lossy(&n[8..11]).trim_end().to_string();
    if ext.is_empty() {
        base
    } else {
        format!("{}.{}", base, ext)
    }
}

impl HostFs {
    /// Build the disk image. Returns the disk and the bookkeeping object.
    pub fn build(root: &Path, writeback: bool) -> std::io::Result<(Disk, HostFs)> {
        std::fs::create_dir_all(root)?;
        let mut skipped = Vec::new();
        let mut tree = Self::scan(root, &mut skipped, 0)?;
        // size the volume: content + 64 MB free, at least 32 MB, at most 2 GB
        let content = Self::content_bytes(&tree);
        let want = (content + 64 * 1024 * 1024).max(32 * 1024 * 1024);
        let mut total = ((want / 512).min(u32::MAX as u64) as u32).min(MAX_SECTORS - PART_LBA);
        // round to whole cylinders of the translated geometry
        let bh = bios_heads(total + PART_LBA);
        let cyl_secs = bh * SPT;
        let cyls = ((total + PART_LBA).div_ceil(cyl_secs)).min(1024);
        total = (cyls * cyl_secs - PART_LBA).min(MAX_SECTORS - PART_LBA);
        let mut spc = 1u32;
        while total / spc > 65_000 && spc < 64 {
            spc *= 2;
        }
        if spc < 4 {
            spc = 4;
        }
        let root_entries = 512u32;
        let reserved = 1u32;
        let clusters_est = total / spc + 2;
        let fat_sectors = (clusters_est.min(65524) * 2).div_ceil(512);
        let mut fs = HostFs {
            root: root.to_path_buf(),
            spc,
            reserved,
            fat_sectors,
            root_entries,
            total,
            files: HashMap::new(),
            dirs: HashMap::new(),
            writeback,
            skipped,
            log: Vec::new(),
            bios_heads: std::cell::Cell::new(16),
        };
        let disk_bytes = (cyls * cyl_secs) as u64 * 512;
        let mut img = Sparse::new(disk_bytes);
        fs.write_mbr(&mut img, cyls, bh);
        fs.write_boot(&mut img);
        // allocate clusters and lay out data
        let mut next_cluster = 2u32;
        let max_cluster = fs.cluster_count() + 1;
        Self::allocate(
            &mut tree,
            &mut next_cluster,
            max_cluster,
            fs.spc,
            &mut fs.skipped,
        );
        let mut fat = vec![0u16; (max_cluster + 1) as usize];
        fat[0] = 0xFFF8;
        fat[1] = 0xFFFF;
        fs.write_tree(&mut img, &mut fat, &tree, 0, "", root.to_path_buf());
        // write FATs
        let mut raw = vec![0u8; (fs.fat_sectors * 512) as usize];
        for (i, v) in fat.iter().enumerate() {
            if i * 2 + 1 < raw.len() {
                raw[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            }
        }
        for copy in 0..2 {
            let base = ((PART_LBA + fs.reserved + copy * fs.fat_sectors) as u64) * 512;
            img.write(base, &raw);
        }
        let phys_cyls = (disk_bytes / 512 / (HEADS * SPT) as u64).min(16383) as u32;
        let mut disk = Disk::from_memory(img, phys_cyls, HEADS, SPT, DiskKind::Hard);
        disk.track_writes = true;
        Ok((disk, fs))
    }

    fn content_bytes(list: &[Entry]) -> u64 {
        list.iter()
            .map(|e| {
                if e.is_dir {
                    8192 + Self::content_bytes(&e.children)
                } else {
                    e.size as u64 + 4096
                }
            })
            .sum()
    }

    fn scan(dir: &Path, skipped: &mut Vec<String>, depth: u32) -> std::io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        if depth > 16 {
            return Ok(out);
        }
        let mut items: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
        items.sort_by_key(|e| e.file_name());
        let mut used = HashSet::new();
        for it in items {
            let name = it.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(md) = it.metadata() else { continue };
            let host = it.path();
            if md.is_dir() {
                let children = Self::scan(&host, skipped, depth + 1)?;
                out.push(Entry {
                    name83: make_83(&name, &mut used),
                    host,
                    is_dir: true,
                    size: 0,
                    mtime: md.modified().unwrap_or(SystemTime::now()),
                    children,
                    cluster: 0,
                });
            } else if md.is_file() {
                if md.len() > u32::MAX as u64 / 2 {
                    skipped.push(name);
                    continue;
                }
                out.push(Entry {
                    name83: make_83(&name, &mut used),
                    host,
                    is_dir: false,
                    size: md.len() as u32,
                    mtime: md.modified().unwrap_or(SystemTime::now()),
                    children: Vec::new(),
                    cluster: 0,
                });
            }
        }
        Ok(out)
    }

    fn cluster_count(&self) -> u32 {
        let data_start = self.reserved + 2 * self.fat_sectors + self.root_entries * 32 / 512;
        (self.total - data_start) / self.spc
    }

    fn data_lba(&self) -> u32 {
        PART_LBA + self.reserved + 2 * self.fat_sectors + self.root_entries * 32 / 512
    }

    fn cluster_lba(&self, c: u32) -> u32 {
        self.data_lba() + (c - 2) * self.spc
    }

    fn allocate(
        list: &mut Vec<Entry>,
        next: &mut u32,
        max: u32,
        spc: u32,
        skipped: &mut Vec<String>,
    ) {
        let csize = spc * 512;
        let mut i = 0;
        while i < list.len() {
            let e = &mut list[i];
            let need = if e.is_dir {
                ((e.children.len() as u32 + 2) * 32).div_ceil(csize).max(1)
            } else {
                e.size.div_ceil(csize)
            };
            if *next + need > max + 1 {
                skipped.push(e.host.to_string_lossy().to_string());
                list.remove(i);
                continue;
            }
            if need > 0 {
                e.cluster = *next;
                *next += need;
            }
            if e.is_dir {
                Self::allocate(&mut e.children, next, max, spc, skipped);
            }
            i += 1;
        }
    }

    fn write_mbr(&self, img: &mut Sparse, cyls: u32, bh: u32) {
        let mut mb = [0u8; 512];
        let m = &mut mb[..];
        // tiny MBR code: this disk is not bootable
        let msg = b"Host drive - not bootable\0";
        m[0] = 0xFA;
        m[1] = 0xEB;
        m[2] = 0xFE;
        m[3..3 + msg.len()].copy_from_slice(msg);
        let p = &mut m[446..462];
        p[0] = 0x00;
        p[1] = 1; // head
        p[2] = 1; // sector
        p[3] = 0; // cylinder
        p[4] = if self.total >= 65536 { 0x06 } else { 0x04 };
        let last_c = cyls - 1;
        p[5] = (bh - 1) as u8;
        p[6] = (SPT as u8) | (((last_c >> 8) as u8 & 3) << 6);
        p[7] = last_c as u8;
        p[8..12].copy_from_slice(&PART_LBA.to_le_bytes());
        p[12..16].copy_from_slice(&self.total.to_le_bytes());
        m[510] = 0x55;
        m[511] = 0xAA;
        img.write(0, &mb);
        self.bios_heads.set(bh);
    }

    fn write_boot(&self, img: &mut Sparse) {
        let mut bb = [0u8; 512];
        let b = &mut bb[..];
        b[0] = 0xEB;
        b[1] = 0x3C;
        b[2] = 0x90;
        b[3..11].copy_from_slice(b"PC5X86HD");
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = self.spc as u8;
        b[14..16].copy_from_slice(&(self.reserved as u16).to_le_bytes());
        b[16] = 2;
        b[17..19].copy_from_slice(&(self.root_entries as u16).to_le_bytes());
        if self.total < 65536 {
            b[19..21].copy_from_slice(&(self.total as u16).to_le_bytes());
        } else {
            b[32..36].copy_from_slice(&self.total.to_le_bytes());
        }
        b[21] = 0xF8;
        b[22..24].copy_from_slice(&(self.fat_sectors as u16).to_le_bytes());
        b[24..26].copy_from_slice(&(SPT as u16).to_le_bytes());
        b[26..28].copy_from_slice(&(self.bios_heads.get() as u16).to_le_bytes());
        b[28..32].copy_from_slice(&PART_LBA.to_le_bytes());
        b[36] = 0x81;
        b[38] = 0x29;
        b[39..43].copy_from_slice(&0x5C86_1995u32.to_le_bytes());
        b[43..54].copy_from_slice(b"HOST       ");
        b[54..62].copy_from_slice(b"FAT16   ");
        // boot code: print the message and wait for a key, then INT 18h
        let code: [u8; 20] = [
            0xFA, 0x31, 0xC0, 0x8E, 0xD8, 0xBE, 0x00, 0x00, 0xFB, 0xAC, 0x08, 0xC0, 0x74, 0x06,
            0xB4, 0x0E, 0xCD, 0x10, 0xEB, 0xF5,
        ];
        b[62..82].copy_from_slice(&code);
        let tail: [u8; 6] = [0x31, 0xC0, 0xCD, 0x16, 0xCD, 0x18];
        b[82..88].copy_from_slice(&tail);
        let msg = b"\r\nHost drive - not bootable\r\n\0";
        b[88..88 + msg.len()].copy_from_slice(msg);
        b[68..70].copy_from_slice(&(0x7C00u16 + 88).to_le_bytes());
        b[510] = 0x55;
        b[511] = 0xAA;
        img.write(PART_LBA as u64 * 512, &bb);
    }

    fn dir_entry(
        buf: &mut [u8],
        name: &[u8; 11],
        attr: u8,
        cluster: u32,
        size: u32,
        mtime: SystemTime,
    ) {
        buf[0..11].copy_from_slice(name);
        buf[11] = attr;
        let (t, d) = dos_time(mtime);
        buf[22..24].copy_from_slice(&t.to_le_bytes());
        buf[24..26].copy_from_slice(&d.to_le_bytes());
        buf[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        buf[28..32].copy_from_slice(&size.to_le_bytes());
    }

    fn write_tree(
        &mut self,
        img: &mut Sparse,
        fat: &mut [u16],
        list: &[Entry],
        dir_cluster: u32,
        dos_dir: &str,
        host_dir: PathBuf,
    ) {
        let csize = (self.spc * 512) as usize;
        // directory area for this directory
        let (dir_off, mut slot) = if dir_cluster == 0 {
            (
                ((PART_LBA + self.reserved + 2 * self.fat_sectors) as u64 * 512) as usize,
                0usize,
            )
        } else {
            (self.cluster_lba(dir_cluster) as usize * 512, 2usize)
        };
        let put = |img: &mut Sparse,
                   off: usize,
                   name: &[u8; 11],
                   attr: u8,
                   cl: u32,
                   size: u32,
                   t: SystemTime| {
            let mut e = [0u8; 32];
            Self::dir_entry(&mut e, name, attr, cl, size, t);
            img.write(off as u64, &e);
        };
        if dir_cluster == 0 {
            // volume label
            put(img, dir_off, b"HOST       ", 0x08, 0, 0, SystemTime::now());
            slot = 1;
        }
        self.dirs.insert(dos_dir.to_string(), host_dir);
        for e in list {
            if dir_cluster == 0 && slot >= self.root_entries as usize {
                self.skipped.push(e.host.to_string_lossy().to_string());
                continue;
            }
            let eo = dir_off + slot * 32;
            let name = name83_to_string(&e.name83);
            let dos_path = if dos_dir.is_empty() {
                name.clone()
            } else {
                format!("{}\\{}", dos_dir, name)
            };
            if e.is_dir {
                put(img, eo, &e.name83, 0x10, e.cluster, 0, e.mtime);
                let n = ((e.children.len() as u32 + 2) * 32)
                    .div_ceil(csize as u32)
                    .max(1);
                Self::chain(fat, e.cluster, n);
                // dot entries
                let d = self.cluster_lba(e.cluster) as usize * 512;
                put(img, d, b".          ", 0x10, e.cluster, 0, e.mtime);
                put(img, d + 32, b"..         ", 0x10, dir_cluster, 0, e.mtime);
                self.write_tree(img, fat, &e.children, e.cluster, &dos_path, e.host.clone());
            } else {
                let data = std::fs::read(&e.host).unwrap_or_default();
                let size = data.len().min(e.size as usize) as u32;
                let cl = if size == 0 { 0 } else { e.cluster };
                put(img, eo, &e.name83, 0x20, cl, size, e.mtime);
                if size > 0 {
                    let n = size.div_ceil(csize as u32);
                    Self::chain(fat, e.cluster, n);
                    let d = self.cluster_lba(e.cluster) as usize * 512;
                    img.write(d as u64, &data[..size as usize]);
                }
                let md = std::fs::metadata(&e.host).ok();
                self.files.insert(
                    dos_path,
                    Known {
                        host: e.host.clone(),
                        hash: hash_bytes(&data[..size as usize]),
                        size,
                        host_mtime: md.as_ref().and_then(|m| m.modified().ok()),
                        host_size: md.map(|m| m.len()).unwrap_or(0),
                    },
                );
            }
            slot += 1;
        }
    }

    fn chain(fat: &mut [u16], start: u32, n: u32) {
        for i in 0..n {
            let c = (start + i) as usize;
            if c >= fat.len() {
                return;
            }
            fat[c] = if i + 1 == n { 0xFFFF } else { (c + 1) as u16 };
        }
    }

    // ------------------------------------------------------------ write back
    fn read_fat(&self, disk: &mut Disk) -> Vec<u16> {
        let mut raw = vec![0u8; (self.fat_sectors * 512) as usize];
        disk.read(PART_LBA + self.reserved, &mut raw);
        raw.chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    fn read_chain(
        &self,
        disk: &mut Disk,
        fat: &[u16],
        start: u32,
        limit_bytes: Option<u32>,
    ) -> Vec<u8> {
        let csize = (self.spc * 512) as usize;
        let mut out = Vec::new();
        let mut c = start;
        let mut guard = 0;
        while (2..0xFFF0).contains(&c) && guard < 70000 {
            let mut buf = vec![0u8; csize];
            disk.read(self.cluster_lba(c), &mut buf);
            out.extend_from_slice(&buf);
            if let Some(l) = limit_bytes
                && out.len() >= l as usize
            {
                break;
            }
            c = *fat.get(c as usize).unwrap_or(&0xFFFF) as u32;
            guard += 1;
        }
        if let Some(l) = limit_bytes {
            out.truncate(l as usize);
        }
        out
    }

    fn walk(
        &self,
        disk: &mut Disk,
        fat: &[u16],
        dir_cluster: u32,
        prefix: &str,
        files: &mut Vec<(String, u32, u32)>,
        dirs: &mut Vec<String>,
        depth: u32,
    ) {
        if depth > 32 {
            return;
        }
        let raw = if dir_cluster == 0 {
            let mut b = vec![0u8; (self.root_entries * 32) as usize];
            disk.read(PART_LBA + self.reserved + 2 * self.fat_sectors, &mut b);
            b
        } else {
            self.read_chain(disk, fat, dir_cluster, None)
        };
        for e in raw.chunks(32) {
            if e[0] == 0 {
                break;
            }
            if e[0] == 0xE5 || e[0] == b'.' || e[11] & 0x08 != 0 || e[11] == 0x0F {
                continue;
            }
            let mut n = [0u8; 11];
            n.copy_from_slice(&e[0..11]);
            if n[0] == 0x05 {
                n[0] = 0xE5;
            }
            let name = name83_to_string(&n);
            if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || name == ".." {
                continue;
            }
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{}\\{}", prefix, name)
            };
            let cl = u16::from_le_bytes([e[26], e[27]]) as u32;
            let size = u32::from_le_bytes([e[28], e[29], e[30], e[31]]);
            if e[11] & 0x10 != 0 {
                dirs.push(path.clone());
                if cl >= 2 {
                    self.walk(disk, fat, cl, &path, files, dirs, depth + 1);
                }
            } else {
                files.push((path, cl, size));
            }
        }
    }

    fn host_path_for(&self, dos: &str) -> PathBuf {
        // parent directory mapping keeps the original host names
        let (parent, name) = match dos.rfind('\\') {
            Some(i) => (&dos[..i], &dos[i + 1..]),
            None => ("", dos),
        };
        let base = self.dirs.get(parent).cloned().unwrap_or_else(|| {
            let mut p = self.root.clone();
            for part in parent.split('\\').filter(|s| !s.is_empty()) {
                p.push(part);
            }
            p
        });
        base.join(name)
    }

    /// Write changes made by DOS back to the host folder.
    pub fn sync(&mut self, disk: &mut Disk) {
        if !self.writeback {
            disk.written.clear();
            return;
        }
        if disk.written.is_empty() {
            return;
        }
        disk.written.clear();
        let fat = self.read_fat(disk);
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        self.walk(disk, &fat, 0, "", &mut files, &mut dirs, 0);
        // directories first (in order, parents before children)
        for d in &dirs {
            if !self.dirs.contains_key(d) {
                let hp = self.host_path_for(d);
                if std::fs::create_dir_all(&hp).is_ok() {
                    self.log.push(format!("mkdir {}", hp.display()));
                    self.dirs.insert(d.clone(), hp);
                }
            }
        }
        let mut present = HashSet::new();
        for (path, cl, size) in &files {
            present.insert(path.clone());
            let data = if *size == 0 {
                Vec::new()
            } else {
                self.read_chain(disk, &fat, *cl, Some(*size))
            };
            if data.len() != *size as usize {
                continue; // chain still being written
            }
            let h = hash_bytes(&data);
            let known = self.files.get(path).cloned();
            match known {
                Some(k) if k.hash == h && k.size == *size => {}
                _ => {
                    let host = known
                        .map(|k| k.host)
                        .unwrap_or_else(|| self.host_path_for(path));
                    if std::fs::write(&host, &data).is_ok() {
                        self.log.push(format!("write {}", host.display()));
                        let md = std::fs::metadata(&host).ok();
                        self.files.insert(
                            path.clone(),
                            Known {
                                host,
                                hash: h,
                                size: *size,
                                host_mtime: md.as_ref().and_then(|m| m.modified().ok()),
                                host_size: md.map(|m| m.len()).unwrap_or(0),
                            },
                        );
                    }
                }
            }
        }
        // deletions
        let gone: Vec<String> = self
            .files
            .keys()
            .filter(|k| !present.contains(*k))
            .cloned()
            .collect();
        for g in gone {
            if let Some(k) = self.files.remove(&g) {
                let md = std::fs::metadata(&k.host).ok();
                let unchanged = md
                    .as_ref()
                    .map(|m| m.len() == k.host_size && m.modified().ok() == k.host_mtime)
                    .unwrap_or(false);
                if unchanged && std::fs::remove_file(&k.host).is_ok() {
                    self.log.push(format!("delete {}", k.host.display()));
                }
            }
        }
        let dir_set: HashSet<String> = dirs.into_iter().collect();
        let mut gone_dirs: Vec<String> = self
            .dirs
            .keys()
            .filter(|d| !d.is_empty() && !dir_set.contains(*d))
            .cloned()
            .collect();
        gone_dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
        for d in gone_dirs {
            if let Some(hp) = self.dirs.remove(&d)
                && std::fs::remove_dir(&hp).is_ok()
            {
                self.log.push(format!("rmdir {}", hp.display()));
            }
        }
        if self.log.len() > 200 {
            let n = self.log.len() - 200;
            self.log.drain(0..n);
        }
    }
}

fn hash_bytes(d: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}
