//! CD-ROM images: `.iso` (2048-byte sectors) and `.cue` sheets with `.bin`
//! (raw 2352-byte sectors, data and audio tracks) or `.wav` audio tracks.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TrackKind {
    Mode1_2048,
    Mode1_2352,
    Mode2_2352,
    Audio,
}

pub struct Track {
    pub number: u8,
    pub kind: TrackKind,
    /// absolute start (INDEX 01) on the disc, in frames
    pub start: u32,
    pub length: u32,
    file: usize,
    /// byte offset of the track's first frame in its file
    offset: u64,
    sector_size: u32,
}

pub struct CdImage {
    pub path: PathBuf,
    files: Vec<File>,
    pub tracks: Vec<Track>,
    pub total: u32,
}

fn msf_to_frames(s: &str) -> Option<u32> {
    let p: Vec<u32> = s.split(':').filter_map(|x| x.trim().parse().ok()).collect();
    if p.len() != 3 {
        return None;
    }
    Some((p[0] * 60 + p[1]) * 75 + p[2])
}

/// Position of the sample data in a RIFF/WAVE file.
fn wav_data_offset(f: &mut File) -> u64 {
    let mut h = [0u8; 12];
    if f.seek(SeekFrom::Start(0)).is_err() || f.read_exact(&mut h).is_err() || &h[0..4] != b"RIFF" {
        return 0;
    }
    let mut pos = 12u64;
    loop {
        let mut c = [0u8; 8];
        if f.seek(SeekFrom::Start(pos)).is_err() || f.read_exact(&mut c).is_err() {
            return 44;
        }
        let len = u32::from_le_bytes([c[4], c[5], c[6], c[7]]) as u64;
        if &c[0..4] == b"data" {
            return pos + 8;
        }
        pos += 8 + len + (len & 1);
    }
}

impl CdImage {
    pub fn open(path: &Path) -> std::io::Result<CdImage> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "cue" {
            Self::open_cue(path)
        } else {
            Self::open_iso(path)
        }
    }

    fn open_iso(path: &Path) -> std::io::Result<CdImage> {
        let f = File::open(path)?;
        let len = f.metadata()?.len();
        let (sector_size, kind) = if len % 2352 == 0 && len % 2048 != 0 {
            (2352, TrackKind::Mode1_2352)
        } else {
            (2048, TrackKind::Mode1_2048)
        };
        let frames = (len / sector_size as u64) as u32;
        let t = Track {
            number: 1,
            kind,
            start: 0,
            length: frames,
            file: 0,
            offset: 0,
            sector_size,
        };
        Ok(CdImage {
            path: path.to_path_buf(),
            files: vec![f],
            tracks: vec![t],
            total: frames,
        })
    }

    fn open_cue(path: &Path) -> std::io::Result<CdImage> {
        let text = std::fs::read_to_string(path)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut files: Vec<File> = Vec::new();
        let mut file_lens: Vec<u64> = Vec::new();
        let mut file_data_off: Vec<u64> = Vec::new();
        // (track number, kind, file index, index01 frame within the file, pregap)
        let mut raw: Vec<(u8, TrackKind, usize, Option<u32>, u32)> = Vec::new();
        for line in text.lines() {
            let l = line.trim();
            let up = l.to_ascii_uppercase();
            if up.starts_with("FILE") {
                let name = if let (Some(a), Some(b)) = (l.find('"'), l.rfind('"')) {
                    if b > a {
                        l[a + 1..b].to_string()
                    } else {
                        String::new()
                    }
                } else {
                    l.split_whitespace().nth(1).unwrap_or("").to_string()
                };
                let mut p = dir.join(&name);
                if !p.exists() {
                    // case-insensitive lookup
                    if let Ok(rd) = std::fs::read_dir(dir) {
                        for e in rd.flatten() {
                            if e.file_name().to_string_lossy().eq_ignore_ascii_case(&name) {
                                p = e.path();
                            }
                        }
                    }
                }
                let mut f = File::open(&p)?;
                let is_wav = up.trim_end().ends_with("WAVE");
                let off = if is_wav { wav_data_offset(&mut f) } else { 0 };
                file_lens.push(f.metadata()?.len().saturating_sub(off));
                file_data_off.push(off);
                files.push(f);
            } else if up.starts_with("TRACK") {
                let mut it = up.split_whitespace().skip(1);
                let n: u8 = it.next().and_then(|v| v.parse().ok()).unwrap_or(1);
                let kind = match it.next().unwrap_or("") {
                    "AUDIO" => TrackKind::Audio,
                    "MODE1/2048" => TrackKind::Mode1_2048,
                    "MODE2/2352" => TrackKind::Mode2_2352,
                    _ => TrackKind::Mode1_2352,
                };
                if files.is_empty() {
                    return Err(std::io::Error::other("TRACK before FILE in cue sheet"));
                }
                raw.push((n, kind, files.len() - 1, None, 0));
            } else if up.starts_with("INDEX") {
                let mut it = up.split_whitespace().skip(1);
                let idx: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(1);
                if let (1, Some(t), Some(f)) =
                    (idx, raw.last_mut(), it.next().and_then(msf_to_frames))
                {
                    t.3 = Some(f);
                }
            } else if up.starts_with("PREGAP")
                && let (Some(t), Some(f)) = (
                    raw.last_mut(),
                    up.split_whitespace().nth(1).and_then(msf_to_frames),
                )
            {
                t.4 = f;
            }
        }
        if raw.is_empty() {
            return Err(std::io::Error::other("no tracks in cue sheet"));
        }
        let mut tracks = Vec::new();
        let mut disc_pos = 0u32; // absolute frame of the start of the current file
        let mut cur_file = usize::MAX;
        let mut pregaps = 0u32;
        for i in 0..raw.len() {
            let (n, kind, fi, idx1, pregap) = raw[i];
            let ss = if kind == TrackKind::Mode1_2048 {
                2048
            } else {
                2352
            };
            if fi != cur_file {
                if cur_file != usize::MAX {
                    // previous file's full length moves the disc position
                    let pss = tracks.last().map(|t: &Track| t.sector_size).unwrap_or(2352);
                    disc_pos += (file_lens[cur_file] / pss as u64) as u32;
                }
                cur_file = fi;
            }
            pregaps += pregap;
            let in_file = idx1.unwrap_or(0);
            let start = disc_pos + in_file + pregaps;
            let offset = file_data_off[fi] + in_file as u64 * ss as u64;
            tracks.push(Track {
                number: n,
                kind,
                start,
                length: 0,
                file: fi,
                offset,
                sector_size: ss,
            });
        }
        // lengths
        for i in 0..tracks.len() {
            let end_in_file = if i + 1 < tracks.len() && tracks[i + 1].file == tracks[i].file {
                tracks[i + 1].offset
            } else {
                file_data_off[tracks[i].file] + file_lens[tracks[i].file]
            };
            tracks[i].length = ((end_in_file.saturating_sub(tracks[i].offset))
                / tracks[i].sector_size as u64) as u32;
        }
        let last = tracks.last().map(|t| t.start + t.length).unwrap_or(0);
        Ok(CdImage {
            path: path.to_path_buf(),
            files,
            tracks,
            total: last,
        })
    }

    pub fn track_at(&self, lba: u32) -> Option<&Track> {
        self.tracks
            .iter()
            .find(|t| lba >= t.start && lba < t.start + t.length)
    }

    pub fn is_data(&self, lba: u32) -> bool {
        self.track_at(lba)
            .is_some_and(|t| t.kind != TrackKind::Audio)
    }

    /// Read the 2048 user bytes of a data sector.
    pub fn read_data(&mut self, lba: u32, buf: &mut [u8]) -> bool {
        let Some(t) = self.track_at(lba) else {
            return false;
        };
        let skip = match t.kind {
            TrackKind::Audio => return false,
            TrackKind::Mode1_2048 => 0,
            TrackKind::Mode1_2352 => 16,
            TrackKind::Mode2_2352 => 24,
        };
        let off = t.offset + (lba - t.start) as u64 * t.sector_size as u64 + skip;
        let file = t.file;
        let f = &mut self.files[file];
        f.seek(SeekFrom::Start(off)).is_ok() && f.read_exact(&mut buf[..2048]).is_ok()
    }

    /// Read a full 2352-byte frame (raw data or audio). 2048-byte images get
    /// a synthesized header.
    pub fn read_raw(&mut self, lba: u32, buf: &mut [u8]) -> bool {
        let Some(t) = self.track_at(lba) else {
            return false;
        };
        if t.sector_size == 2352 {
            let off = t.offset + (lba - t.start) as u64 * 2352;
            let fi = t.file;
            let f = &mut self.files[fi];
            if f.seek(SeekFrom::Start(off)).is_err() {
                return false;
            }
            // .wav tracks may end early; pad with silence
            let n = f.read(&mut buf[..2352]).unwrap_or(0);
            buf[n..2352].fill(0);
            return true;
        }
        buf[..2352].fill(0);
        buf[1..11].fill(0xFF);
        let a = lba + 150;
        let b = |v: u32| (((v / 10) << 4) | (v % 10)) as u8;
        buf[12] = b(a / 4500);
        buf[13] = b(a / 75 % 60);
        buf[14] = b(a % 75);
        buf[15] = 1;
        let mut d = [0u8; 2048];
        let ok = self.read_data(lba, &mut d);
        buf[16..2064].copy_from_slice(&d);
        ok
    }

    pub fn first_track(&self) -> u8 {
        self.tracks.first().map(|t| t.number).unwrap_or(1)
    }

    pub fn last_track(&self) -> u8 {
        self.tracks.last().map(|t| t.number).unwrap_or(1)
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}
