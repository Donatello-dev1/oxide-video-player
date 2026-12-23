//! Signs and effects of anime subtitles: text that moves, turns, fades, or is drawn with lines. They are drawn by libass,
//! which comes with FFmpeg, on a thread of its own and a few pictures ahead. Ordinary dialogue stays with draw.rs, where
//! size, font and place are the user's.
use crate::media::av_error;
use crate::subs::SubItem;
use anyhow::{bail, Result};
use ffmpeg_sys_next as ff;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

/// One line as the file has it.
#[derive(Debug, PartialEq)]
pub struct Sign {
    /// Everything in the file before its lines.
    pub header: Arc<str>,
    /// Layer, then everything from the style on.
    pub layer: i32,
    pub rest: String,
    /// Looks different from one moment to the next.
    moving: bool,
    /// Needs libass even if most of the file is like it.
    must: bool,
}

/// Looks at the codes in a line. `None` for ordinary dialogue.
pub fn sign(header: &Arc<str>, layer: i32, rest: &str, text: &str) -> Option<Arc<Sign>> {
    let (mut placed, mut moving, mut must) = (false, false, false);
    let mut t = text;
    while let Some((_, r)) = t.split_once('{') {
        let Some((codes, after)) = r.split_once('}') else { break };
        for c in codes.split('\\').skip(1) {
            let drawn = c.strip_prefix('p').is_some_and(|d| d.starts_with(|c: char| ('1'..='9').contains(&c)));
            let sung = c.trim_start_matches(['k', 'K', 'f', 'o']).starts_with(|c: char| c.is_ascii_digit()) && c.starts_with(['k', 'K']);
            moving |= c.starts_with("t(") || c.starts_with("move(") || sung;
            must |= drawn || ["fr", "clip", "iclip", "org", "fax", "fay"].iter().any(|p| c.starts_with(p));
            placed |= c.starts_with("pos(") || c.starts_with("fsc");
        }
        t = after;
    }
    let fades = text.contains("\\fad");
    (placed || moving || must).then(|| Arc::new(Sign { header: header.clone(), layer, rest: rest.to_string(), moving: moving || fades, must: must || moving }))
}

/// In some files every line has a place of its own, the dialogue too. There only real effects count as signs.
pub fn sort_out(items: &mut [SubItem]) {
    let n = items.iter().filter(|i| i.sign.is_some()).count();
    if n * 2 > items.len() {
        items.iter_mut().filter(|i| i.sign.as_ref().is_some_and(|s| !s.must)).for_each(|i| i.sign = None);
    }
}

fn script(items: &[SubItem]) -> Option<String> {
    let first = items.iter().find_map(|i| i.sign.as_ref())?;
    let stamp = |t: f64| {
        let c = (t.max(0.0) * 100.0).round() as u64;
        format!("{}:{:02}:{:02}.{:02}", c / 360_000, c / 6000 % 60, c / 100 % 60, c % 100)
    };
    // Colours are drawn as they are written. Without this line they are bent as if for the old kind of video.
    let head: Vec<&str> = first.header.lines().filter(|l| !l.trim_start().to_lowercase().starts_with("ycbcr matrix")).collect();
    let at = head.iter().position(|l| l.trim().eq_ignore_ascii_case("[Script Info]")).map_or(0, |i| i + 1);
    let head = format!("{}\nYCbCr Matrix: None\n{}", head[..at].join("\n"), head[at..].join("\n"));
    let mut s = format!("{}\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n", head.trim_end());
    for (i, x) in items.iter().filter_map(|i| Some((i, i.sign.as_ref()?))) {
        s += &format!("Dialogue: {},{},{},{}\n", x.layer, stamp(i.start), stamp(i.end), x.rest);
    }
    Some(s)
}

/// A drawn part of the film's area; colours are multiplied by their opacity.
pub struct Picture {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// What is to be seen from one frame to another. `None` when there is nothing.
pub struct Shot {
    job: u64,
    size: (u32, u32),
    from: i64,
    to: i64,
    pub picture: Option<Arc<Picture>>,
}

#[derive(Default)]
struct Want {
    items: Option<(u64, Arc<Vec<SubItem>>, Option<PathBuf>)>,
    size: (u32, u32),
    frame: i64,
    step: f64,
    quit: bool,
}

pub struct Signs {
    want: Arc<(Mutex<Want>, Condvar)>,
    got: Receiver<Result<Shot>>,
    shots: Vec<Shot>,
    job: u64,
    /// The subtitles at work. Held weakly, so that others cannot come to lie at their place in memory and pass for them.
    items: Weak<Vec<SubItem>>,
    any: bool,
    /// libass could not be used; the simple way has to do.
    pub failed: bool,
    last: Option<Arc<Picture>>,
}

impl Drop for Signs {
    fn drop(&mut self) {
        self.want.0.lock().unwrap().quit = true;
        self.want.1.notify_all();
        let _ = std::fs::remove_file(script_file());
    }
}

impl Signs {
    pub fn new() -> Self {
        let want: Arc<(Mutex<Want>, Condvar)> = Default::default();
        let (tx, got) = channel();
        let w = want.clone();
        std::thread::spawn(move || work(&w, |s| tx.send(s).is_ok()));
        Self { want, got, shots: vec![], job: 0, items: Weak::new(), any: false, failed: false, last: None }
    }

    /// The signs of these subtitles at film time `t`, for a film shown at `size`. `film` is where their fonts may be.
    pub fn picture(&mut self, items: &Arc<Vec<SubItem>>, film: Option<&str>, t: f64, fps: f64, size: (u32, u32)) -> Option<Arc<Picture>> {
        let step = 1.0 / if (10.0..=70.0).contains(&fps) { fps } else { 30.0 };
        let frame = (t / step).floor() as i64;
        if self.items.as_ptr() != Arc::as_ptr(items) {
            self.items = Arc::downgrade(items);
            self.job += 1;
            (self.failed, self.last) = (false, None);
            self.shots.clear();
            self.any = items.iter().any(|i| i.sign.is_some());
            if self.any {
                self.want.0.lock().unwrap().items = Some((self.job, items.clone(), film.map(PathBuf::from)));
            }
        }
        if !self.any || self.failed || size.0 < 16 || size.1 < 16 {
            return None;
        }
        while let Ok(s) = self.got.try_recv() {
            match s {
                Ok(s) if s.job == self.job => self.shots.push(s),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("signs: {e}");
                    self.failed = true;
                    return None;
                }
            }
        }
        self.shots.retain(|s| s.size == size && s.to > frame - 2 && s.from < frame + 600);
        {
            let mut w = self.want.0.lock().unwrap();
            if (w.frame, w.size, w.step) != (frame, size, step) {
                (w.frame, w.size, w.step) = (frame, size, step);
                self.want.1.notify_all();
            }
        }
        if let Some(s) = self.shots.iter().rev().find(|s| s.from <= frame && frame < s.to) {
            self.last = s.picture.clone();
        }
        self.last.clone()
    }
}

/// Keeps a few frames ahead of what is shown.
fn work(want: &(Mutex<Want>, Condvar), send: impl Fn(Result<Shot>) -> bool) {
    let mut engine: Option<(u64, (u32, u32), Engine)> = None;
    let mut prepared: Option<(u64, PathBuf, Option<Fonts>, Vec<(f64, f64, bool)>)> = None;
    let mut done: Vec<(i64, i64)> = vec![];
    let mut state = (0u64, (0, 0), 0.0f64);
    loop {
        let (job, items, film, size, step, frame) = {
            let mut g = want.0.lock().unwrap();
            loop {
                if g.quit {
                    return;
                }
                if let Some((job, items, film)) = &g.items {
                    if g.step > 0.0 {
                        if state != (*job, g.size, g.step) {
                            state = (*job, g.size, g.step);
                            done.clear();
                        }
                        let next = (g.frame..g.frame + 5).find(|f| !done.iter().any(|d| d.0 <= *f && *f < d.1));
                        if let Some(f) = next {
                            break (*job, items.clone(), film.clone(), g.size, g.step, f);
                        }
                    }
                }
                g = want.1.wait(g).unwrap();
            }
        };
        if prepared.as_ref().is_none_or(|p| p.0 != job) {
            engine = None;
            match prepare(&items, film.as_deref(), script_file()) {
                Ok((file, fonts)) => {
                    let times = items.iter().filter_map(|i| Some((i.start, i.end, i.sign.as_ref()?.moving))).collect();
                    prepared = Some((job, file, fonts, times));
                }
                Err(e) => {
                    want.0.lock().unwrap().items = None;
                    if !send(Err(e)) {
                        return;
                    }
                    continue;
                }
            }
        }
        let (_, file, fonts, times) = prepared.as_ref().unwrap();
        let t = (frame as f64 + 0.5) * step;
        let now: Vec<_> = times.iter().filter(|x| x.0 <= t && t < x.1).collect();
        // Nothing changes before the next line comes or goes, unless one of these moves.
        let until = if now.iter().any(|x| x.2) {
            frame + 1
        } else {
            let next = times.iter().flat_map(|x| [x.0, x.1]).filter(|x| *x > t).fold(f64::MAX, f64::min);
            if next == f64::MAX { i64::MAX / 2 } else { ((next / step - 0.5).ceil() as i64).max(frame + 1) }
        };
        let picture = if now.is_empty() {
            Ok(None)
        } else {
            if engine.as_ref().is_none_or(|e| (e.0, e.1) != (job, size)) {
                engine = None;
                match Engine::new(file, fonts.as_ref().map(|f| f.dir.as_path()), size) {
                    Ok(e) => engine = Some((job, size, e)),
                    Err(e) => {
                        want.0.lock().unwrap().items = None;
                        if !send(Err(e)) {
                            return;
                        }
                        continue;
                    }
                }
            }
            engine.as_mut().unwrap().2.draw(t)
        };
        done.push((frame, until));
        if done.len() > 64 {
            done.remove(0);
        }
        if !send(picture.map(|p| Shot { job, size, from: frame, to: until, picture: p.map(Arc::new) })) {
            return;
        }
    }
}

fn folder() -> PathBuf {
    std::env::temp_dir().join(crate::name::FOLDER)
}

/// Fonts of films seen this long ago go, and the oldest ones beyond this many bytes.
const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);
const ROOM: u64 = 300 << 20;

/// Clears out what the player itself left in the folder for passing files, on a thread of its own.
pub fn tidy() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20)); // starting comes first
        unsafe {
            use windows::Win32::System::Threading::*;
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
        tidy_in(&folder(), std::time::SystemTime::now());
    });
}

fn tidy_in(folder: &Path, now: std::time::SystemTime) {
    let age = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().map(|t| now.duration_since(t).unwrap_or_default());
    let day = Duration::from_secs(24 * 3600);
    let mut fonts = vec![];
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && name.starts_with("fonts-") {
            let Some(a) = age(&p.join("done")).or_else(|| age(&p)) else { continue };
            let size: u64 = std::fs::read_dir(&p).into_iter().flatten().flatten().filter_map(|f| Some(f.metadata().ok()?.len())).sum();
            fonts.push((a, size, p));
        } else if kind.is_dir() && name.starts_with("tv-") && age(&p).is_some_and(|a| a > day) && !owner_runs(&name) {
            let _ = std::fs::remove_dir_all(&p);
        } else if kind.is_file() && name.ends_with(".ass") && (name.starts_with("signs-") || name.starts_with("clip-")) && age(&p).is_some_and(|a| a > day) && !owner_runs(&name) {
            let _ = std::fs::remove_file(&p);
        }
    }
    fonts.sort();
    let mut all = 0;
    for (a, size, p) in fonts {
        all += size;
        // What was used within the hour may be in use now.
        if a > KEEP || all > ROOM && a > Duration::from_secs(3600) {
            // Without this mark a folder that is only half gone is filled again. It cannot go while a film uses it.
            let _ = std::fs::remove_file(p.join("done"));
            if !p.join("done").exists() {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
}

/// Whether the player that made this file, such as "signs-1234.ass" or "tv-1234-1", still runs.
fn owner_runs(name: &str) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    let Some(id) = name.split(['-', '.']).nth(1).and_then(|n| n.parse().ok()) else { return false };
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) else { return false };
        let runs = WaitForSingleObject(p, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(p);
        runs
    }
}

/// The fonts of a film. As long as this is held no player can clear them out.
struct Fonts {
    dir: PathBuf,
    _held: Option<std::fs::File>,
}

impl Fonts {
    fn hold(dir: PathBuf) -> Self {
        use std::os::windows::fs::OpenOptionsExt;
        // Others may read and write the mark, but not delete it.
        let _held = std::fs::OpenOptions::new().read(true).share_mode(1 | 2).open(dir.join("done")).ok();
        Self { dir, _held }
    }
}

/// Several players may run at once.
fn script_file() -> PathBuf {
    folder().join(format!("signs-{}.ass", std::process::id()))
}

/// Writes the signs as a file of their own and gathers the fonts that came with the film.
fn prepare(items: &[SubItem], film: Option<&Path>, file: PathBuf) -> Result<(PathBuf, Option<Fonts>)> {
    let Some(text) = script(items) else { bail!("no signs") };
    std::fs::create_dir_all(folder())?;
    std::fs::write(&file, text)?;
    Ok((file, film.and_then(|f| fonts(f).ok().flatten()).map(Fonts::hold)))
}

/// Fonts attached to a film, written to a folder, as libass reads them only from files.
fn fonts(film: &Path) -> Result<Option<PathBuf>> {
    let name = film.to_string_lossy();
    if name.contains("://") || crate::disc::is(film) {
        return Ok(None);
    }
    let h = name.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let dir = folder().join(format!("fonts-{h:016x}"));
    if dir.join("done").exists() {
        let _ = std::fs::write(dir.join("done"), b""); // used today, see `tidy`
        return Ok(Some(dir));
    }
    unsafe {
        let mut fmt = null_mut();
        crate::disc::open(&mut fmt, &name, null_mut())?;
        let mut n = 0;
        for i in 0..(*fmt).nb_streams as usize {
            let st = *(*fmt).streams.add(i);
            let par = (*st).codecpar;
            if (*par).codec_type != ff::AVMediaType::AVMEDIA_TYPE_ATTACHMENT || (*par).extradata.is_null() {
                continue;
            }
            let tag = ff::av_dict_get((*st).metadata, c"filename".as_ptr(), null(), 0);
            let file = if tag.is_null() { String::new() } else { CStr::from_ptr((*tag).value).to_string_lossy().into_owned() };
            let ext = file.rsplit('.').next().unwrap_or("").to_lowercase();
            if ["ttf", "otf", "ttc"].contains(&ext.as_str()) {
                std::fs::create_dir_all(&dir)?;
                // The name inside the film is not trusted as a path.
                let data = std::slice::from_raw_parts((*par).extradata, (*par).extradata_size.max(0) as usize);
                std::fs::write(dir.join(format!("{n}.{ext}")), data)?;
                n += 1;
            }
        }
        crate::disc::close(&mut fmt);
        if n == 0 {
            return Ok(None);
        }
        std::fs::write(dir.join("done"), b"")?;
    }
    Ok(Some(dir))
}

/// Signs drawn one after another for a file, without looking ahead.
pub struct Direct {
    engine: Engine,
    _fonts: Option<Fonts>,
    file: PathBuf,
    times: Vec<(f64, f64)>,
}

impl Drop for Direct {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

impl Direct {
    /// `None` when there are no signs.
    pub fn new(items: &[SubItem], film: &Path, size: (u32, u32)) -> Result<Option<Self>> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let times: Vec<_> = items.iter().filter(|i| i.sign.is_some()).map(|i| (i.start, i.end)).collect();
        if times.is_empty() {
            return Ok(None);
        }
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (file, fonts) = prepare(items, Some(film), folder().join(format!("clip-{}-{n}.ass", std::process::id())))?;
        Ok(Some(Self { engine: Engine::new(&file, fonts.as_ref().map(|f| f.dir.as_path()), size)?, _fonts: fonts, file, times }))
    }

    pub fn draw(&mut self, t: f64) -> Result<Option<Picture>> {
        if self.times.iter().any(|x| x.0 <= t && t < x.1) { self.engine.draw(t) } else { Ok(None) }
    }
}

/// libass behind FFmpeg's filter, which draws onto empty pictures.
struct Engine {
    graph: *mut ff::AVFilterGraph,
    source: *mut ff::AVFilterContext,
    sink: *mut ff::AVFilterContext,
    size: (u32, u32),
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { ff::avfilter_graph_free(&mut self.graph) };
    }
}

impl Engine {
    fn new(file: &Path, fonts: Option<&Path>, size: (u32, u32)) -> Result<Self> {
        unsafe {
            let check = |e: i32, what: &str| if e < 0 { bail!("{what}: {}", av_error(e)) } else { Ok(()) };
            let mut e = Self { graph: ff::avfilter_graph_alloc(), source: null_mut(), sink: null_mut(), size };
            let find = |n: &CStr| ff::avfilter_get_by_name(n.as_ptr());
            let args = CString::new(format!("video_size={}x{}:pix_fmt=rgba:time_base=1/1000:pixel_aspect=1/1:colorspace=gbr:range=pc", size.0, size.1))?;
            check(ff::avfilter_graph_create_filter(&mut e.source, find(c"buffer"), c"in".as_ptr(), args.as_ptr(), null_mut(), e.graph), "source")?;
            check(ff::avfilter_graph_create_filter(&mut e.sink, find(c"buffersink"), c"out".as_ptr(), null(), null_mut(), e.graph), "sink")?;
            let kind = find(c"ass");
            if kind.is_null() {
                bail!("libass is missing");
            }
            // Set one by one, as paths are full of characters that mean something in a description.
            let ass = ff::avfilter_graph_alloc_filter(e.graph, kind, c"ass".as_ptr());
            let set = |name: &CStr, v: &str| -> Result<()> {
                let v = CString::new(v)?;
                check(ff::av_opt_set(ass as *mut _, name.as_ptr(), v.as_ptr(), ff::AV_OPT_SEARCH_CHILDREN as i32), "option")
            };
            set(c"filename", &file.to_string_lossy())?;
            set(c"alpha", "1")?;
            if let Some(f) = fonts {
                set(c"fontsdir", &f.to_string_lossy())?;
            }
            check(ff::avfilter_init_dict(ass, null_mut()), "libass")?;
            check(ff::avfilter_link(e.source, 0, ass, 0), "link")?;
            check(ff::avfilter_link(ass, 0, e.sink, 0), "link")?;
            check(ff::avfilter_graph_config(e.graph, null_mut()), "setup")?;
            Ok(e)
        }
    }

    fn draw(&mut self, t: f64) -> Result<Option<Picture>> {
        struct Frame(*mut ff::AVFrame);
        impl Drop for Frame {
            fn drop(&mut self) {
                unsafe { ff::av_frame_free(&mut self.0) };
            }
        }
        unsafe {
            let (w, h) = (self.size.0 as usize, self.size.1 as usize);
            let f = Frame(ff::av_frame_alloc());
            ((*f.0).width, (*f.0).height) = (w as i32, h as i32);
            (*f.0).format = ff::AVPixelFormat::AV_PIX_FMT_RGBA as i32;
            // Said outright, or white would come out as light grey.
            (*f.0).color_range = ff::AVColorRange::AVCOL_RANGE_JPEG;
            (*f.0).colorspace = ff::AVColorSpace::AVCOL_SPC_RGB;
            if ff::av_frame_get_buffer(f.0, 0) < 0 {
                bail!("no memory for signs");
            }
            let stride = (*f.0).linesize[0] as usize;
            std::ptr::write_bytes((*f.0).data[0], 0, stride * h);
            (*f.0).pts = (t * 1000.0).round() as i64;
            let e = ff::av_buffersrc_add_frame_flags(self.source, f.0, 0);
            if e < 0 {
                bail!("{}", av_error(e));
            }
            let o = Frame(ff::av_frame_alloc());
            let e = ff::av_buffersink_get_frame(self.sink, o.0);
            if e < 0 {
                bail!("{}", av_error(e));
            }
            let stride = (*o.0).linesize[0] as usize;
            let row = |y: usize| std::slice::from_raw_parts((*o.0).data[0].add(y * stride) as *const u32, w);
            let used = |r: &[u32]| r.chunks(64).any(|c| c.iter().fold(0, |a, b| a | b) != 0);
            let Some(top) = (0..h).find(|y| used(row(*y))) else { return Ok(None) };
            let bottom = (top..h).rev().find(|y| used(row(*y))).unwrap_or(top);
            let (mut left, mut right) = (w, 0);
            for y in top..=bottom {
                let r = row(y);
                left = r[..left].iter().position(|p| *p != 0).unwrap_or(left);
                right = r[right..].iter().rposition(|p| *p != 0).map_or(right, |i| right + i);
            }
            let (pw, ph) = (right + 1 - left, bottom + 1 - top);
            let mut px = Vec::with_capacity(pw * ph * 4);
            for y in top..=bottom {
                px.extend_from_slice(std::slice::from_raw_parts(row(y)[left..].as_ptr() as *const u8, pw * 4));
            }
            Ok(Some(Picture { x: left as u32, y: top as u32, w: pw as u32, h: ph as u32, px }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,30,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1\n";

    fn items(lines: &[(f64, f64, &str)]) -> Vec<SubItem> {
        let mut t = format!("{HEAD}\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
        for (a, b, x) in lines {
            t += &format!("Dialogue: 0,0:00:{a:05.2},0:00:{b:05.2},Default,,0,0,0,,{x}\n");
        }
        crate::subs::parse_ass(&t)
    }

    #[test]
    fn only_old_leftovers_are_cleared_out() {
        let d = std::env::temp_dir().join(format!("rust-video-player-tidy-{}", std::process::id()));
        let now = std::time::SystemTime::now();
        let put = |name: &str, days: f64, size: u64| {
            let f = d.join(name);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            let f = std::fs::File::create(f).unwrap();
            f.set_len(size).unwrap();
            f.set_modified(now - Duration::from_secs_f64(days * 86400.0)).unwrap();
        };
        for (n, days, size) in [("fonts-old", 20.0, 1), ("fonts-new", 1.0, 200 << 20), ("fonts-big", 2.0, 200 << 20), ("fonts-now", 0.01, 1)] {
            put(&format!("{n}/0.ttf"), 30.0, size);
            put(&format!("{n}/done"), days, 0);
        }
        put("fonts-held/done", 40.0, 0);
        let held = Fonts::hold(d.join("fonts-held"));
        let mine = format!("signs-{}.ass", std::process::id());
        put(&mine, 3.0, 5);
        put("signs-1.ass", 2.0, 5);
        put("signs-2.ass", 0.1, 5);
        put("downloaded/x/film.srt", 90.0, 5);
        put("notes.ass", 90.0, 5);
        tidy_in(&d, now);
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert!(left.contains(&mine), "a film that is open keeps its files");
        left.retain(|n| *n != mine);
        assert_eq!(left, ["downloaded", "fonts-held", "fonts-new", "fonts-now", "notes.ass", "signs-2.ass"]);
        drop(held);
        tidy_in(&d, now);
        assert!(!d.join("fonts-held").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn dialogue_is_told_from_signs() {
        let h: Arc<str> = HEAD.into();
        let s = |t: &str| sign(&h, 0, t, t).map(|s| (s.moving, s.must));
        for t in ["Hello", "{\\an8}Up here", "{\\i1}Thought{\\i0}", "{\\fad(200,200)}Softly", "{\\be1\\blur2}Soft", "{\\fs30\\c&HFF&}Red", "{note} kept", "{\\pbo2}x"] {
            assert_eq!(s(t), None, "{t}");
        }
        assert_eq!(s("{\\pos(10,20)}Shop"), Some((false, false)));
        assert_eq!(s("{\\fad(1,2)\\pos(10,20)}Shop"), Some((true, false)));
        assert_eq!(s("{\\move(1,2,3,4)}Shop"), Some((true, true)));
        assert_eq!(s("{\\pos(1,2)\\p1}m 0 0 l 9 9"), Some((false, true)));
        assert_eq!(s("{\\k20}la{\\kf30}la"), Some((true, true)));
        assert_eq!(s("{\\frz20}Turned"), Some((false, true)));
        // All of it has a place: then it is how this file writes its dialogue.
        let mut v = items(&[(1.0, 2.0, "{\\pos(1,2)}a"), (2.0, 3.0, "{\\pos(1,2)}b"), (3.0, 4.0, "{\\move(1,2,3,4)}c")]);
        assert_eq!(v.iter().filter(|i| i.sign.is_some()).count(), 1);
        sort_out(&mut v);
        assert!(v[2].sign.is_some());
    }

    #[test]
    fn libass_draws_turns_and_fades() {
        let v = items(&[(1.0, 2.0, "Plain"), (1.0, 3.0, "Plain too"), (1.0, 3.0, "And this"), (1.0, 3.0, "{\\pos(320,180)\\an5\\fad(500,0)\\p1\\c&H0000FF&\\bord0}m 0 0 l 100 0 100 50 0 50")]);
        let (file, _) = prepare(&v, None, script_file()).unwrap();
        let mut e = Engine::new(&file, None, (640, 360)).unwrap();
        assert!(e.draw(0.5).unwrap().is_none(), "before it begins there is nothing");
        let p = e.draw(2.0).unwrap().unwrap();
        assert!((98..=104).contains(&p.w) && (48..=54).contains(&p.h), "{}x{}", p.w, p.h);
        assert!(p.x.abs_diff(270) < 4 && p.y.abs_diff(155) < 4, "{} {}", p.x, p.y);
        let mid = ((p.h / 2 * p.w + p.w / 2) * 4) as usize;
        assert!(p.px[mid] > 250 && p.px[mid + 2] < 5 && p.px[mid + 3] > 250, "{:?}", &p.px[mid..mid + 4]);
        let half = e.draw(1.25).unwrap().unwrap();
        let mid = ((half.h / 2 * half.w + half.w / 2) * 4) as usize;
        let (r, a) = (half.px[mid], half.px[mid + 3]);
        assert!((100..160).contains(&a) && r.abs_diff(a) < 6, "colour goes with opacity: {r} {a}");
        assert!(e.draw(0.2).unwrap().is_none(), "going back works too");
    }

    #[test]
    fn damaged_signs() {
        let v = ["{\\pos(320,180)\\an5\\fad(500,0)\\p1\\c&H0000FF&\\bord2\\blur3}m 0 0 l 100 0 100 50 b 1 2 3 4 5 6", "{\\move(1,2,300,200)\\t(0,500,\\frx40\\fscx200)\\k20}Song{\\kf30} two", "{\\clip(1,m 0 0 l 9 9)\\org(5,5)\\shad4\\fsp3}\u{645}\u{631}"].map(|s| s.as_bytes().to_vec());
        let words = ["\\fs9999", "\\bord999", "\\blur999", "\\fscx99999", "\\frx", "\\p20", "\\t(", "\\clip(", "\\iclip(", "\\fn", "\\be99", " b 1 1 2 2 3 3", " s 1 1 2 2 3 3 c", "\\pos(1e9,-1e9)"];
        crate::torture::run("signs", &v, &words, 150, |b| {
            let t = String::from_utf8_lossy(b).replace(['\n', '\r'], " ");
            let v = items(&[(1.0, 3.0, &t), (1.0, 3.0, "Plain"), (1.0, 3.0, "Plain too")]);
            if v[0].sign.is_none() {
                return;
            }
            let (file, _) = prepare(&v, None, folder().join(format!("torture-{}.ass", std::process::id()))).unwrap();
            if let Ok(mut e) = Engine::new(&file, None, (640, 360)) {
                let _ = (e.draw(1.2), e.draw(2.0));
            }
            let _ = std::fs::remove_file(file);
        });
    }
}
