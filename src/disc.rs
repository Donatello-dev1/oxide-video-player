//! DVDs and Blu-rays: in a drive, as a folder, or as an ISO file. Without the menus of the disc.
//!
//! FFmpeg knows no DVDs by itself here. A title of a DVD is a list of stretches ("cells") in the files VTS_xx_n.VOB,
//! and the clock in them may start anew with every cell. They are read as one long file whose clock is set right on the
//! way, so that the rest of the player has an ordinary film before it. Discs with copy protection are not opened.
use crate::media::av_error;
use anyhow::{bail, Result};
use ffmpeg_sys_next as ff;
use std::ffi::{c_int, c_void, CString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

const SECTOR: u64 = 2048;
const CLOCK: f64 = 90000.0;
/// No time may fall below zero, as sound can begin a little before the picture.
const LEAD: i64 = 90000;
/// Shorter titles are logos, warnings and menus.
const SHORT: f64 = 60.0;

/// A title is asked for behind the path: "E:\film.iso?title=2". Windows allows no such name for a file.
pub fn file(path: &Path) -> (PathBuf, Option<usize>) {
    let t = path.to_string_lossy();
    match t.rsplit_once("?title=") {
        Some((p, n)) => (p.into(), n.parse().ok()),
        None => (path.into(), None),
    }
}

pub fn with_title(path: &Path, n: usize) -> String {
    format!("{}?title={n}", file(path).0.display())
}

fn folder(p: &Path, name: &str) -> Option<PathBuf> {
    if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
        return Some(p.into());
    }
    Some(p.join(name)).filter(|d| d.is_dir())
}

/// Whether this is a disc, from its names alone.
pub fn is(path: &Path) -> bool {
    let p = file(path).0;
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("iso")) {
        return true;
    }
    p.is_dir() && (folder(&p, "VIDEO_TS").is_some() || folder(&p, "BDMV").is_some())
}

/// What the disc is called.
pub fn name(path: &Path) -> String {
    let p = file(path).0;
    let own = p.file_name().filter(|n| !n.eq_ignore_ascii_case("VIDEO_TS") && !n.eq_ignore_ascii_case("BDMV")).or_else(|| p.parent()?.file_name());
    match own {
        Some(n) if p.is_dir() => n.to_string_lossy().into_owned(),
        Some(n) => Path::new(n).file_stem().unwrap_or(n).to_string_lossy().into_owned(),
        None => "Disc".into(),
    }
}

/// Not to be read in several places at once, nor remembered by its path: the network, or a drive whose disc changes.
pub fn stream(path: &str) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_CDROM: u32 = 5;
    let drive = path.as_bytes().get(1) == Some(&b':') && path.is_char_boundary(2);
    path.contains("://") || drive && unsafe { GetDriveTypeW(&windows::core::HSTRING::from(format!("{}\\", &path[..2]))) } == DRIVE_CDROM
}

/// Drives for discs with a film in them.
pub fn drives() -> Vec<String> {
    (b'A'..=b'Z').map(|c| format!("{}:\\", c as char)).filter(|d| stream(d) && is(Path::new(d))).collect()
}

// ------------------------------------------------------------------------------------------------- files on the disc

/// A file of the disc: where it lies in a file of Windows.
#[derive(Clone)]
struct Part {
    file: PathBuf,
    from: u64,
    size: u64,
}

impl Part {
    fn read(&self) -> Result<Vec<u8>> {
        let mut f = File::open(&self.file)?;
        f.seek(SeekFrom::Start(self.from))?;
        let mut v = vec![];
        f.take(self.size.min(16 << 20)).read_to_end(&mut v)?;
        Ok(v)
    }
}

/// The files in VIDEO_TS by name.
type Files = std::collections::BTreeMap<String, Part>;

fn u16b(b: &[u8], i: usize) -> usize {
    b.get(i..i + 2).map_or(0, |x| u16::from_be_bytes([x[0], x[1]]) as usize)
}
fn u32b(b: &[u8], i: usize) -> usize {
    b.get(i..i + 4).map_or(0, |x| u32::from_be_bytes(x.try_into().unwrap()) as usize)
}
fn u32l(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 4).map_or(0, |x| u32::from_le_bytes(x.try_into().unwrap()) as u64)
}

/// Names and places in one folder of an ISO 9660 image.
fn entries(iso: &Path, from: u64, size: u64) -> Result<Vec<(String, bool, u64, u64)>> {
    let b = Part { file: iso.into(), from: from * SECTOR, size: size.min(1 << 20) }.read()?;
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let n = b[i] as usize;
        if n < 34 || i + n > b.len() {
            i = (i / SECTOR as usize + 1) * SECTOR as usize; // entries do not cross sectors
            continue;
        }
        let r = &b[i..i + n];
        let name = r.get(33..33 + r[32] as usize).unwrap_or(&[]);
        let name = String::from_utf8_lossy(name).split(';').next().unwrap_or("").trim_end_matches('.').to_uppercase();
        out.push((name, r[25] & 2 != 0, u32l(r, 2), u32l(r, 10)));
        i += n;
    }
    Ok(out)
}

fn files(path: &Path) -> Result<Files> {
    let mut out = Files::new();
    if let Some(d) = folder(path, "VIDEO_TS").filter(|_| path.is_dir()) {
        for e in std::fs::read_dir(d)?.flatten() {
            let size = e.metadata().map_or(0, |m| m.len());
            out.insert(e.file_name().to_string_lossy().to_uppercase(), Part { file: e.path(), from: 0, size });
        }
        return Ok(out);
    }
    let head = Part { file: path.into(), from: 16 * SECTOR, size: SECTOR }.read()?;
    if head.get(..6) != Some(b"\x01CD001") {
        return Ok(out);
    }
    let Some(dir) = entries(path, u32l(&head, 158), u32l(&head, 166))?.into_iter().find(|e| e.1 && e.0 == "VIDEO_TS") else { return Ok(out) };
    for (name, is_dir, at, size) in entries(path, dir.2, dir.3)? {
        if !is_dir {
            out.insert(name, Part { file: path.into(), from: at * SECTOR, size });
        }
    }
    Ok(out)
}

// -------------------------------------------------------------------------------------------------------------- DVD

#[derive(Clone, Debug, PartialEq)]
struct Cell {
    /// First and last sector, and where its last group of pictures begins.
    from: u64,
    to: u64,
    last: u64,
    seconds: f64,
}

#[derive(Clone, Debug)]
pub struct Title {
    set: usize,
    cells: Vec<Cell>,
    pub seconds: f64,
    /// Cells at which chapters begin.
    programs: Vec<usize>,
    /// FFmpeg's number of the stream, and its language.
    audio: Vec<(i32, String)>,
    subs: Vec<(i32, String)>,
    palette: [u32; 16],
    /// Lines of the picture, on which subtitles have their place.
    high: u32,
    /// Number of the playlist, for a Blu-ray.
    list: Option<u32>,
}

/// Hours, minutes, seconds and pictures, each in two decimal digits.
fn time(b: &[u8], i: usize) -> f64 {
    let Some(t) = b.get(i..i + 4) else { return 0.0 };
    let two = |v: u8| ((v >> 4) * 10 + (v & 15)) as f64;
    let rate = if t[3] >> 6 == 1 { 25.0 } else { 30000.0 / 1001.0 };
    two(t[0]) * 3600.0 + two(t[1]) * 60.0 + two(t[2]) + two(t[3] & 0x3f) / rate
}

fn language(b: &[u8], i: usize) -> String {
    b.get(i..i + 2).filter(|x| x.iter().all(|c| c.is_ascii_lowercase())).map(|x| String::from_utf8_lossy(x).into_owned()).unwrap_or_default()
}

/// The titles in one VTS_xx_0.IFO.
fn titles_of(b: &[u8], set: usize) -> Vec<Title> {
    if b.get(..12) != Some(b"DVDVIDEO-VTS") {
        return vec![];
    }
    let wide = b.get(0x200).is_some_and(|v| v >> 2 & 3 == 3);
    let high = if b.get(0x200).is_some_and(|v| v >> 4 & 3 == 1) { 576 } else { 480 };
    let table = u32b(b, 0xcc) * SECTOR as usize;
    let mut out: Vec<Title> = vec![];
    for n in 0..u16b(b, table).min(999) {
        let p = table + u32b(b, table + 8 + n * 8 + 4);
        let Some(g) = b.get(p..).filter(|g| g.len() >= 0xec) else { continue };
        let (programs, cells) = (g[2] as usize, g[3] as usize);
        let at = u16b(g, 0xe8);
        let mut list = vec![];
        let mut place = vec![];
        for c in 0..cells {
            let Some(x) = g.get(at + c * 24..at + c * 24 + 24).filter(|_| at > 0) else { break };
            place.push(list.len());
            // Of several camera angles, the first.
            if x[0] >> 4 & 3 == 1 && x[0] >> 6 != 1 {
                continue;
            }
            let (from, last, to) = (u32b(x, 8) as u64, u32b(x, 16) as u64, u32b(x, 20) as u64);
            if to >= from {
                list.push(Cell { from, to, last: last.clamp(from, to), seconds: time(x, 4) });
            }
        }
        let map = u16b(g, 0xe6);
        let chapters: Vec<usize> = (0..programs).filter_map(|i| place.get((*g.get(map + i)? as usize).checked_sub(1)?).copied()).filter(|c| map > 0 && *c < list.len()).collect();
        let mut audio = vec![];
        for i in 0..u16b(b, 0x202).min(8) {
            let (a, c) = (0x204 + i * 8, g[0xc + i * 2]);
            let n = (c & 7) as i32;
            let Some(kind) = b.get(a).map(|v| v >> 5) else { break };
            let id = match kind {
                0 => 0x80 + n,
                2 | 3 => 0x1c0 + n,
                4 => 0xa0 + n,
                6 => 0x88 + n,
                _ => continue,
            };
            if c & 0x80 != 0 {
                audio.push((id, language(b, a + 2)));
            }
        }
        let mut subs: Vec<(i32, String)> = vec![];
        for i in 0..u16b(b, 0x254).min(32) {
            let c = &g[0x1c + i * 4..0x20 + i * 4];
            let id = 0x20 + (c[wide as usize] & 31) as i32;
            if c[0] & 0x80 != 0 && !subs.iter().any(|s| s.0 == id) {
                subs.push((id, language(b, 0x256 + i * 6 + 2)));
            }
        }
        let palette = std::array::from_fn(|i| {
            let c = &g[0xa4 + i * 4..0xa8 + i * 4];
            let (y, r, b) = (1.164 * (c[1] as f32 - 16.0), c[2] as f32 - 128.0, c[3] as f32 - 128.0);
            let v = |x: f32| x.round().clamp(0.0, 255.0) as u32;
            v(y + 1.596 * r) << 16 | v(y - 0.813 * r - 0.391 * b) << 8 | v(y + 2.018 * b)
        });
        let seconds = list.iter().map(|c| c.seconds).sum::<f64>();
        if seconds >= SHORT && !out.iter().any(|t| t.cells == list) {
            out.push(Title { set, cells: list, seconds, programs: chapters, audio, subs, palette, high, list: None });
        }
    }
    out
}

fn dvd(files: &Files) -> Result<Vec<Title>> {
    let mut out = vec![];
    for n in 1..100 {
        // The copy of the table helps when the first one cannot be read.
        for e in ["IFO", "BUP"] {
            if let Some(b) = files.get(&format!("VTS_{n:02}_0.{e}")).and_then(|f| f.read().ok()) {
                let t = titles_of(&b, n);
                if !t.is_empty() {
                    out.extend(t);
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// A moment of 33 bits with a one after every part.
fn clock(b: &[u8]) -> i64 {
    (b[0] as i64 >> 1 & 7) << 30 | (b[1] as i64) << 22 | (b[2] as i64 >> 1) << 15 | (b[3] as i64) << 7 | b[4] as i64 >> 1
}
fn set_clock(b: &mut [u8], t: i64) {
    let t = t & ((1 << 33) - 1);
    b[0] = b[0] & 0xf0 | (t >> 29) as u8 & 0xe | 1;
    b[1] = (t >> 22) as u8;
    b[2] = (t >> 14) as u8 & 0xfe | 1;
    b[3] = (t >> 7) as u8;
    b[4] = (t << 1) as u8 | 1;
}

/// Moves all times in one sector by `by`.
fn shift(s: &mut [u8], by: i64) {
    if s.len() < 14 || s[..4] != [0, 0, 1, 0xba] || by == 0 {
        return;
    }
    let t = ((s[4] as i64 >> 3 & 7) << 30 | (s[4] as i64 & 3) << 28 | (s[5] as i64) << 20 | (s[6] as i64 >> 3) << 15 | (s[6] as i64 & 3) << 13 | (s[7] as i64) << 5 | s[8] as i64 >> 3) + by & ((1 << 33) - 1);
    s[4] = 0x44 | (t >> 27) as u8 & 0x38 | (t >> 28) as u8 & 3;
    s[5] = (t >> 20) as u8;
    s[6] = (t >> 12) as u8 & 0xf8 | 4 | (t >> 13) as u8 & 3;
    s[7] = (t >> 5) as u8;
    s[8] = (t << 3) as u8 & 0xf8 | s[8] & 7 | 4;
    let mut i = 14 + (s[13] & 7) as usize;
    while i + 14 < s.len() && s[i..i + 3] == [0, 0, 1] {
        let (id, n) = (s[i + 3], u16b(s, i + 4));
        if matches!(id, 0xbd | 0xc0..=0xef) && s[i + 6] >> 6 == 2 {
            let f = s[i + 7] >> 6;
            if f & 2 != 0 {
                let t = clock(&s[i + 9..]) + by;
                set_clock(&mut s[i + 9..i + 14], t);
            }
            if f == 3 && i + 19 <= s.len() {
                let t = clock(&s[i + 14..]) + by;
                set_clock(&mut s[i + 14..i + 19], t);
            }
        }
        i += 6 + n;
    }
}

/// First and last moment of a group of pictures, which the sector in front of it tells.
fn span(s: &[u8]) -> Option<(i64, i64)> {
    let nav = s.len() >= 0x41 && s[..4] == [0, 0, 1, 0xba] && s[0x26..0x2a] == [0, 0, 1, 0xbf];
    nav.then(|| (u32b(s, 0x39) as i64, u32b(s, 0x3d) as i64)).filter(|t| t.1 > t.0)
}

struct Stretch {
    /// Sector within the title's files, how many, and where they come in the whole.
    from: u64,
    count: u64,
    at: u64,
    by: i64,
}

/// A title as one file.
struct Reader {
    parts: Vec<Part>,
    open: Vec<Option<File>>,
    stretches: Vec<Stretch>,
    sectors: u64,
    pos: u64,
    /// The sectors read last, and the first one's number.
    have: (u64, Vec<u8>),
    chapters: Vec<f64>,
    seconds: f64,
}

impl Reader {
    fn new(files: &Files, t: &Title) -> Result<Self> {
        let parts: Vec<Part> = (1..10).map_while(|n| files.get(&format!("VTS_{:02}_{n}.VOB", t.set)).cloned()).collect();
        if parts.is_empty() {
            bail!("The film is missing on this disc");
        }
        let mut r = Self { open: parts.iter().map(|_| None).collect(), parts, stretches: vec![], sectors: 0, pos: 0, have: (0, vec![]), chapters: vec![], seconds: 0.0 };
        let (mut now, mut before) = (0i64, None::<(i64, i64)>);
        let mut starts = vec![];
        for c in &t.cells {
            let one = |r: &mut Self, at: u64| -> Result<Option<(i64, i64)>> {
                let mut b = vec![0; SECTOR as usize];
                r.raw(at, &mut b)?;
                Ok(span(&b))
            };
            let (first, last) = (one(&mut r, c.from)?, one(&mut r, c.last)?);
            let guess = (c.seconds * CLOCK) as i64;
            let (from, to) = match (first, last) {
                (Some(a), Some(b)) if b.1 > a.0 && (b.1 - a.0 - guess).abs() < guess / 2 + 5 * LEAD => (a.0, b.1),
                (Some(a), _) => (a.0, a.0 + guess),
                _ => before.map_or((0, guess), |b| (b.1, b.1 + guess)),
            };
            // The clock often simply runs on from one cell to the next.
            let by = match (before, r.stretches.last()) {
                (Some(b), Some(s)) if b.1 == from => s.by,
                _ => LEAD + now - from,
            };
            starts.push(now as f64 / CLOCK);
            let count = c.to - c.from + 1;
            r.stretches.push(Stretch { from: c.from, count, at: r.sectors, by });
            r.sectors += count;
            now += to - from;
            before = Some((from, to));
        }
        r.chapters = t.programs.iter().filter_map(|c| starts.get(*c).copied()).collect();
        r.seconds = now as f64 / CLOCK;
        r.protected()?;
        Ok(r)
    }

    fn raw(&mut self, sector: u64, b: &mut [u8]) -> Result<()> {
        let (mut at, mut done) = (sector * SECTOR, 0);
        for (i, p) in self.parts.iter().enumerate() {
            if at >= p.size {
                at -= p.size;
                continue;
            }
            let n = (b.len() - done).min((p.size - at) as usize);
            if self.open[i].is_none() {
                self.open[i] = Some(File::open(&p.file)?);
            }
            let f = self.open[i].as_mut().unwrap();
            f.seek(SeekFrom::Start(p.from + at))?;
            f.read_exact(&mut b[done..done + n])?;
            done += n;
            at = 0;
            if done == b.len() {
                return Ok(());
            }
        }
        bail!("The disc ends too early")
    }

    /// Looks whether pictures and sound are scrambled.
    fn protected(&mut self) -> Result<()> {
        let mut b = vec![0; 256 * SECTOR as usize];
        for k in [0, 1, 2] {
            let s = &self.stretches[k * (self.stretches.len() - 1) / 2];
            let (from, n) = (s.from, s.count.min(256) as usize * SECTOR as usize);
            self.raw(from, &mut b[..n])?;
            let locked = |s: &&[u8]| s[..4] == [0, 0, 1, 0xba] && matches!(s[17], 0xbd | 0xc0..=0xef) && s[20] >> 6 == 2 && s[20] & 0x30 != 0;
            if b[..n].chunks_exact(SECTOR as usize).filter(locked).count() > 3 {
                bail!("This disc is copy protected, so it cannot be played here");
            }
        }
        Ok(())
    }

    fn read(&mut self, to: &mut [u8]) -> Result<usize> {
        const MANY: u64 = 32;
        let sector = self.pos / SECTOR;
        if sector >= self.sectors {
            return Ok(0);
        }
        if sector < self.have.0 || sector >= self.have.0 + self.have.1.len() as u64 / SECTOR {
            let i = self.stretches.partition_point(|s| s.at <= sector) - 1;
            let s = &self.stretches[i];
            let (from, by, n) = (s.from + sector - s.at, s.by, (s.at + s.count - sector).min(MANY));
            let mut b = std::mem::take(&mut self.have.1);
            b.resize((n * SECTOR) as usize, 0);
            self.raw(from, &mut b)?;
            b.chunks_exact_mut(SECTOR as usize).for_each(|s| shift(s, by));
            self.have = (sector, b);
        }
        let from = (self.pos - self.have.0 * SECTOR) as usize;
        let n = to.len().min(self.have.1.len() - from);
        to[..n].copy_from_slice(&self.have.1[from..from + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

unsafe extern "C" fn read(r: *mut c_void, b: *mut u8, n: c_int) -> c_int {
    let (r, b) = (&mut *(r as *mut Reader), std::slice::from_raw_parts_mut(b, n.max(0) as usize));
    match r.read(b) {
        Ok(0) => ff::AVERROR_EOF,
        Ok(n) => n as c_int,
        Err(_) => ff::AVERROR(ff::EIO),
    }
}

unsafe extern "C" fn seek(r: *mut c_void, to: i64, how: c_int) -> i64 {
    let r = &mut *(r as *mut Reader);
    let size = (r.sectors * SECTOR) as i64;
    let to = match how & !(ff::AVSEEK_FORCE as c_int) {
        h if h == ff::AVSEEK_SIZE as c_int => return size,
        0 => to,
        1 => r.pos as i64 + to,
        2 => size + to,
        _ => return -1,
    };
    if to < 0 {
        return -1;
    }
    r.pos = to as u64;
    to
}

// ---------------------------------------------------------------------------------------------------------- Blu-ray

/// Playlists of a Blu-ray in a folder, the longest first, with the file of their first part.
fn bluray(dir: &Path) -> Vec<(u32, f64, PathBuf)> {
    let mut out: Vec<(u32, f64, PathBuf, Vec<u8>)> = vec![];
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir.join("PLAYLIST")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    for f in all {
        let (Ok(b), Some(n)) = (std::fs::read(&f), f.file_stem().and_then(|s| s.to_string_lossy().parse().ok())) else { continue };
        if b.get(..4) != Some(b"MPLS") {
            continue;
        }
        let at = u32b(&b, 8);
        let (mut i, mut seconds, mut clips) = (at + 10, 0.0, vec![]);
        for _ in 0..u16b(&b, at + 6) {
            let Some(name) = b.get(i + 2..i + 7) else { break };
            clips.extend_from_slice(name);
            seconds += u32b(&b, i + 18).saturating_sub(u32b(&b, i + 14)) as f64 / 45000.0;
            i += 2 + u16b(&b, i);
        }
        if seconds >= SHORT && !clips.is_empty() && !out.iter().any(|o| o.3 == clips) {
            let m = dir.join("STREAM").join(format!("{}.m2ts", String::from_utf8_lossy(&clips[..5])));
            out.push((n, seconds, m, clips));
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.into_iter().map(|o| (o.0, o.1, o.2)).collect()
}

/// The films on a disc in its own order, and which is the main one.
pub fn titles(path: &Path) -> (Vec<Title>, usize) {
    let p = file(path).0;
    let mut t = files(&p).and_then(|f| dvd(&f)).unwrap_or_default();
    if t.is_empty() {
        let all = folder(&p, "BDMV").map(|d| bluray(&d)).unwrap_or_default();
        t = all.into_iter().map(|(n, seconds, _)| Title { set: 0, cells: vec![], seconds, programs: vec![], audio: vec![], subs: vec![], palette: [0; 16], high: 0, list: Some(n) }).collect();
    }
    let main = t.iter().enumerate().max_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds).then(b.0.cmp(&a.0))).map_or(0, |x| x.0);
    (t, main)
}

// ------------------------------------------------------------------------------------------------------------ FFmpeg

/// Like `avformat_open_input`, also for discs. `fmt` may hold a context that was prepared before; it is gone after an
/// error. What was opened here is closed with [`close`].
pub unsafe fn open(fmt: &mut *mut ff::AVFormatContext, path: &str, options: *mut *mut ff::AVDictionary) -> Result<()> {
    let plain = |fmt: &mut *mut ff::AVFormatContext, url: &str, options| -> Result<()> {
        let r = ff::avformat_open_input(fmt, CString::new(url)?.as_ptr(), null(), options);
        if r < 0 { bail!("{}", av_error(r)) } else { Ok(()) }
    };
    if path.contains("://") || !is(Path::new(path)) {
        return plain(fmt, path, options);
    }
    let give_up = |fmt: &mut *mut ff::AVFormatContext, e: anyhow::Error| {
        ff::avformat_free_context(*fmt);
        *fmt = null_mut();
        Err(e)
    };
    let (p, n) = file(Path::new(path));
    let (all, main) = titles(&p);
    let t = all.get(n.map_or(main, |n| n.saturating_sub(1)));
    let Some(t) = t.filter(|t| t.list.is_none()) else {
        let quit = if (*fmt).is_null() { None } else { Some((**fmt).interrupt_callback) };
        let list = t.and_then(|t| t.list);
        let mut o = null_mut();
        if let Some(n) = list {
            ff::av_dict_set_int(&mut o, c"playlist".as_ptr(), n as i64, 0);
        }
        // The library for Blu-rays wants the folder that holds BDMV.
        let root = if p.file_name().is_some_and(|f| f.eq_ignore_ascii_case("BDMV")) { p.parent().unwrap_or(&p) } else { &p };
        let r = plain(fmt, &format!("bluray:{}", root.display()), &mut o);
        ff::av_dict_free(&mut o);
        if r.is_ok() {
            return r;
        }
        if root.join("AACS").is_dir() {
            bail!("This disc is copy protected, so it cannot be played here");
        }
        // Its files can also be read without the library, as far as one file goes.
        let direct = folder(&p, "BDMV").map(|d| bluray(&d)).unwrap_or_default().into_iter().find(|x| list == Some(x.0) && x.2.is_file());
        if let Some(d) = direct {
            *fmt = ff::avformat_alloc_context();
            if let Some(q) = quit {
                (**fmt).interrupt_callback = q;
            }
            return plain(fmt, &d.2.to_string_lossy(), null_mut());
        }
        bail!("No DVD or Blu-ray film that can be played was found here. Copy protected discs do not work.");
    };
    let reader = match files(&p).and_then(|f| Reader::new(&f, t)) {
        Ok(r) => r,
        Err(e) => return give_up(fmt, e),
    };
    if (*fmt).is_null() {
        *fmt = ff::avformat_alloc_context();
    }
    const BUFFER: usize = 64 << 10;
    let (chapters, seconds) = (reader.chapters.clone(), reader.seconds);
    let r = Box::into_raw(Box::new(reader));
    let mut pb = ff::avio_alloc_context(ff::av_malloc(BUFFER) as *mut u8, BUFFER as c_int, 0, r as _, Some(read), None, Some(seek));
    (**fmt).pb = pb;
    let e = ff::avformat_open_input(fmt, c"disc.vob".as_ptr(), ff::av_find_input_format(c"mpeg".as_ptr()), null_mut());
    if e < 0 {
        free(&mut pb);
        bail!("{}", av_error(e));
    }
    // Subtitles come late in the film, so they are announced here. Otherwise they would only be found by chance.
    let colours = t.palette.iter().map(|c| format!("{c:06x}")).collect::<Vec<_>>().join(", ");
    let colours = format!("size: 720x{}\npalette: {colours}\n", t.high);
    for (id, _) in &t.subs {
        let st = ff::avformat_new_stream(*fmt, null());
        (*st).id = *id;
        let c = (*st).codecpar;
        ((*c).codec_type, (*c).codec_id) = (ff::AVMediaType::AVMEDIA_TYPE_SUBTITLE, ff::AVCodecID::AV_CODEC_ID_DVD_SUBTITLE);
        (*c).extradata = ff::av_mallocz(colours.len() + ff::AV_INPUT_BUFFER_PADDING_SIZE as usize) as *mut u8;
        std::ptr::copy_nonoverlapping(colours.as_ptr(), (*c).extradata, colours.len());
        (*c).extradata_size = colours.len() as c_int;
        (*st).time_base = ff::AVRational { num: 1, den: 90000 };
        (*st).pts_wrap_bits = 33;
    }
    (*(*fmt)).probesize = 12 << 20;
    let r = ff::avformat_find_stream_info(*fmt, null_mut());
    if r < 0 {
        close(fmt);
        bail!("{}", av_error(r));
    }
    for i in 0..(**fmt).nb_streams as usize {
        let st = *(**fmt).streams.add(i);
        if let Some((_, l)) = t.audio.iter().chain(&t.subs).find(|x| x.0 == (*st).id && !x.1.is_empty()) {
            let l = CString::new(three(l)).unwrap_or_default();
            ff::av_dict_set(&mut (*st).metadata, c"language".as_ptr(), l.as_ptr(), 0);
        }
    }
    // The table knows the length better than the last sectors do.
    (**fmt).duration = (seconds * 1e6) as i64;
    CHAPTERS.with_borrow_mut(|c| *c = chapters);
    Ok(())
}

thread_local! {
    /// Where the chapters of the DVD begin that this thread opened last.
    static CHAPTERS: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(vec![]) };
}

pub fn chapters() -> Vec<(f64, String)> {
    let v = CHAPTERS.take();
    if v.len() < 2 { vec![] } else { v.into_iter().enumerate().map(|(i, t)| (t, format!("Chapter {}", i + 1))).collect() }
}

/// DVDs write languages with two letters, films with three.
fn three(l: &str) -> &str {
    match l {
        "ar" => "ara",
        "en" => "eng",
        "ja" => "jpn",
        "fr" => "fre",
        "es" => "spa",
        "de" => "ger",
        "it" => "ita",
        "tr" => "tur",
        "pt" => "por",
        "ru" => "rus",
        "ko" => "kor",
        "zh" => "chi",
        _ => l,
    }
}

unsafe fn free(pb: &mut *mut ff::AVIOContext) {
    if !pb.is_null() {
        drop(Box::from_raw((**pb).opaque as *mut Reader));
        ff::av_freep(std::ptr::addr_of_mut!((**pb).buffer) as *mut c_void);
        ff::avio_context_free(pb);
    }
}

/// Like `avformat_find_stream_info`, which [`open`] has done already for a DVD.
pub unsafe fn streams(fmt: *mut ff::AVFormatContext) -> c_int {
    if (*fmt).flags & ff::AVFMT_FLAG_CUSTOM_IO as c_int != 0 { 0 } else { ff::avformat_find_stream_info(fmt, null_mut()) }
}

/// Like `avformat_close_input`, also for discs.
pub unsafe fn close(fmt: &mut *mut ff::AVFormatContext) {
    if fmt.is_null() {
        return;
    }
    let own = (**fmt).flags & ff::AVFMT_FLAG_CUSTOM_IO as c_int != 0;
    let mut pb = if own { (**fmt).pb } else { null_mut() };
    ff::avformat_close_input(fmt);
    free(&mut pb);
}

/// `rust-video-player --disc PATH` lists what is on a disc.
pub fn report(path: &str) -> Result<()> {
    let (all, main) = titles(Path::new(path));
    println!("{}: {} titles", name(Path::new(path)), all.len());
    for (i, t) in all.iter().enumerate() {
        println!("{}{} {:.1} s, {} cells, {} chapters, sound {:?}, subtitles {:?}, playlist {:?}", if i == main { "*" } else { " " }, i + 1, t.seconds, t.cells.len(), t.programs.len(), t.audio, t.subs, t.list);
    }
    let mut fmt = null_mut();
    unsafe {
        open(&mut fmt, path, null_mut())?;
        println!("opened: {} streams, {:.2} s, chapters {:?}", (*fmt).nb_streams, (*fmt).duration as f64 / 1e6, chapters().iter().map(|c| c.0).collect::<Vec<_>>());
        close(&mut fmt);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_are_moved_and_nothing_else() {
        let mut b = [0x21, 0, 1, 0, 1];
        for t in [0, 1, 90000, 0x1_2345_6789, (1 << 33) - 1] {
            set_clock(&mut b, t);
            assert_eq!(clock(&b), t);
            assert_eq!((b[0] & 0xf1, b[2] & 1, b[4] & 1), (0x21, 1, 1));
        }
        // A sector as DVDs have it: pack, then a packet of pictures with both times.
        let mut s = vec![0xaa; 2048];
        s[..14].copy_from_slice(&[0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xc3, 0xf8]);
        s[14..24].copy_from_slice(&[0, 0, 1, 0xe0, 7, 0xec, 0x80, 0xc0, 10, 0x31]);
        set_clock(&mut s[23..28], 1000);
        s[28] = 0x11;
        set_clock(&mut s[28..33], 400);
        let before = s.clone();
        shift(&mut s, 90000);
        assert_eq!((clock(&s[23..]), clock(&s[28..])), (91000, 90400));
        assert_eq!(s[33..], before[33..]);
        shift(&mut s, -90000);
        assert!(s == before);
    }

    #[test]
    fn a_title_stands_behind_the_path() {
        assert_eq!(file(Path::new(r"E:\a.iso")), (r"E:\a.iso".into(), None));
        let p = with_title(Path::new(r"E:\a.iso?title=2"), 3);
        assert_eq!(file(Path::new(&p)), (r"E:\a.iso".into(), Some(3)));
        assert!(is(Path::new(&p)) && !is(Path::new(r"E:\a.mkv")));
        assert_eq!(name(Path::new(&p)), "a");
        assert!(!stream(r"C:\a.mkv") && stream("http://x/y"));
    }

    fn put(b: &mut Vec<u8>, at: usize, v: &[u8]) {
        if b.len() < at + v.len() {
            b.resize(at + v.len(), 0);
        }
        b[at..at + v.len()].copy_from_slice(v);
    }

    /// The table of a DVD with one title of two minutes in two cells.
    fn table() -> Vec<u8> {
        let mut b = b"DVDVIDEO-VTS".to_vec();
        put(&mut b, 0xcc, &1u32.to_be_bytes());
        put(&mut b, 0x200, &[0x40]);
        put(&mut b, 0x202, &1u16.to_be_bytes());
        put(&mut b, 0x204, &[0, 0, b'e', b'n']);
        put(&mut b, 0x254, &1u16.to_be_bytes());
        put(&mut b, 0x258, b"ar");
        put(&mut b, 2048, &1u16.to_be_bytes());
        put(&mut b, 2048 + 12, &16u32.to_be_bytes());
        let g = 2048 + 16;
        put(&mut b, g + 2, &[2, 2]);
        put(&mut b, g + 0xc, &[0x80]);
        put(&mut b, g + 0x1c, &[0x80, 0, 0, 0]);
        put(&mut b, g + 0xe6, &0xecu16.to_be_bytes());
        put(&mut b, g + 0xe8, &0xf0u16.to_be_bytes());
        put(&mut b, g + 0xec, &[1, 2, 0, 0]);
        for (i, (from, to)) in [(0u32, 3u32), (4, 7)].iter().enumerate() {
            let c = g + 0xf0 + i * 24;
            put(&mut b, c + 4, &[0, 1, 0, 0x40]);
            put(&mut b, c + 8, &from.to_be_bytes());
            put(&mut b, c + 16, &from.to_be_bytes());
            put(&mut b, c + 20, &to.to_be_bytes());
        }
        put(&mut b, 4095, &[0]);
        b
    }

    fn sectors() -> Vec<u8> {
        let mut v = vec![];
        for k in 0..8u32 {
            let mut s = vec![0xff; 2048];
            s[..14].copy_from_slice(&[0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xc3, 0xf8]);
            s[14..24].copy_from_slice(&[0, 0, 1, 0xe0, 7, 0xec, 0x80, 0xc0, 10, 0x31]);
            set_clock(&mut s[23..28], k as i64 * 9000);
            s[28] = 0x11;
            set_clock(&mut s[28..33], k as i64 * 9000);
            s[33..45].copy_from_slice(&[0, 0, 1, 0xb3, 0x2d, 0x02, 0x40, 0x23, 0xff, 0xff, 0xe0, 0x18]);
            v.extend(s);
        }
        v
    }

    fn entry(name: &[u8], dir: bool, at: u32, size: u32) -> Vec<u8> {
        let mut r = vec![0; 33 + name.len() + (name.len() + 1) % 2];
        r[0] = r.len() as u8;
        r[2..6].copy_from_slice(&at.to_le_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[25] = if dir { 2 } else { 0 };
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r
    }

    fn image() -> Vec<u8> {
        let mut b = vec![0; 16 * 2048];
        put(&mut b, 16 * 2048, b"\x01CD001");
        put(&mut b, 16 * 2048 + 156, &entry(&[0], true, 17, 2048));
        put(&mut b, 17 * 2048, &entry(b"VIDEO_TS", true, 18, 2048));
        put(&mut b, 18 * 2048, &[entry(b"VTS_01_0.IFO;1", false, 19, 4096), entry(b"VTS_01_1.VOB;1", false, 21, 8 * 2048)].concat());
        put(&mut b, 19 * 2048, &table());
        put(&mut b, 21 * 2048, &sectors());
        b
    }

    fn read_all(p: &Path) -> bool {
        let (mut fmt, mut any) = (null_mut(), false);
        unsafe {
            if open(&mut fmt, &p.to_string_lossy(), null_mut()).is_ok() {
                any = true;
                let mut pkt = ff::av_packet_alloc();
                for to in [-1, 60_000_000, 0, i64::MAX / 2] {
                    if to >= 0 {
                        ff::av_seek_frame(fmt, -1, to, ff::AVSEEK_FLAG_BACKWARD as c_int);
                    }
                    for _ in 0..30 {
                        if ff::av_read_frame(fmt, pkt) < 0 {
                            break;
                        }
                        ff::av_packet_unref(pkt);
                    }
                }
                ff::av_packet_free(&mut pkt);
                close(&mut fmt);
            }
        }
        let _ = chapters();
        any
    }

    #[test]
    fn damaged_dvds() {
        crate::torture::run("dvd tables", &[table()], &[], 60_000, |b| drop(titles_of(b, 1)));
        crate::torture::run("dvd sectors", &[sectors()[..2048].to_vec()], &[], 60_000, |b| {
            shift(&mut b.to_vec(), 12345);
            shift(&mut b.to_vec(), -(1 << 40));
            span(b);
        });
        let p = std::env::temp_dir().join(format!("rust-video-player-torture-{}.iso", std::process::id()));
        std::fs::write(&p, image()).unwrap();
        assert_eq!((titles(&p).0.len(), read_all(&p)), (1, true), "the undamaged one plays");
        // Damage to the empty beginning would change nothing.
        let (head, rest) = (vec![0; 16 * 2048], image()[16 * 2048..].to_vec());
        let mut opened = 0;
        crate::torture::run("dvd images", &[rest], &["VIDEO_TS", "VTS_01_1.VOB"], 300, |b| {
            std::fs::write(&p, [&head[..], b].concat()).unwrap();
            opened += read_all(&p) as u32;
        });
        println!("dvd images: {opened} opened");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn damaged_blurays() {
        let mut b = b"MPLS0200".to_vec();
        put(&mut b, 8, &40u32.to_be_bytes());
        put(&mut b, 46, &2u16.to_be_bytes());
        for i in 0..2 {
            let at = 50 + i * 22;
            put(&mut b, at, &20u16.to_be_bytes());
            put(&mut b, at + 2, b"00001");
            put(&mut b, at + 14, &0u32.to_be_bytes());
            put(&mut b, at + 18, &(45000u32 * 100).to_be_bytes());
        }
        let d = std::env::temp_dir().join(format!("rust-video-player-torture-bd-{}", std::process::id()));
        for x in ["PLAYLIST", "STREAM"] {
            std::fs::create_dir_all(d.join("BDMV").join(x)).unwrap();
        }
        std::fs::write(d.join("BDMV/STREAM/00001.m2ts"), sectors()).unwrap();
        std::fs::write(d.join("BDMV/PLAYLIST/00001.mpls"), &b).unwrap();
        assert_eq!(bluray(&d.join("BDMV")).len(), 1);
        crate::torture::run("bluray", &[b], &[], 1500, |b| {
            std::fs::write(d.join("BDMV/PLAYLIST/00001.mpls"), b).unwrap();
            drop(titles(&d));
        });
        let _ = std::fs::remove_dir_all(d);
    }
}
