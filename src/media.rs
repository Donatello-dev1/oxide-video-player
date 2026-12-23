//! Demuxing and decoding with FFmpeg. One thread each for reading, video and audio.
use crate::audio::AudioShared;
use crate::gpu::Gpu;
use crate::subs::{self, SubItem};
use anyhow::{anyhow, bail, Result};
use ffmpeg_sys_next as ff;
use std::collections::VecDeque;
use std::ffi::{c_int, CStr, CString};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use windows::core::{Interface, GUID};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

#[derive(Clone, Copy, Default, Debug)]
pub struct ColorInfo {
    pub bt601: bool,
    pub bt2020: bool,
    pub full_range: bool,
    /// 0 SDR, 1 PQ, 2 HLG
    pub transfer: u32,
    pub ten_bit: bool,
}

pub struct VideoFrame {
    pub id: u64,
    pub tex: ID3D11Texture2D,
    pub y: ID3D11ShaderResourceView,
    pub c: ID3D11ShaderResourceView,
    pub w: u32,
    pub h: u32,
    pub tex_w: u32,
    pub tex_h: u32,
    pub pts: f64,
    pub dur: f64,
    pub color: ColorInfo,
    pub interlaced: bool,
    /// Width by height as it is to be seen, before any turning. Recordings change it in the middle.
    pub aspect: f64,
    pool: Arc<Mutex<Vec<PoolTex>>>,
}
// D3D11 resources are free-threaded; the context is multithread-protected in Gpu::new.
unsafe impl Send for VideoFrame {}
unsafe impl Sync for VideoFrame {}

struct PoolTex {
    tex: ID3D11Texture2D,
    y: ID3D11ShaderResourceView,
    c: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
    ten: bool,
}
unsafe impl Send for PoolTex {}

impl Drop for VideoFrame {
    fn drop(&mut self) {
        let mut p = self.pool.lock().unwrap();
        if p.len() < FRAME_QUEUE + 1 {
            p.push(PoolTex {
                tex: self.tex.clone(),
                y: self.y.clone(),
                c: self.c.clone(),
                w: self.tex_w,
                h: self.tex_h,
                ten: self.color.ten_bit,
            });
        }
    }
}

pub struct Packet(pub *mut ff::AVPacket);
unsafe impl Send for Packet {}
impl Drop for Packet {
    fn drop(&mut self) {
        unsafe { ff::av_packet_free(&mut self.0) }
    }
}

struct Params(*mut ff::AVCodecParameters);
unsafe impl Send for Params {}
impl Drop for Params {
    fn drop(&mut self) {
        unsafe { ff::avcodec_parameters_free(&mut self.0) }
    }
}

enum Msg {
    Packet(Packet),
    Open(Params, f64),
    Flush(u64, f64),
    Eof,
}

#[derive(Default)]
struct Queue {
    q: Mutex<(VecDeque<Msg>, usize)>,
    cv: Condvar,
}
impl Queue {
    fn push(&self, m: Msg) {
        let mut g = self.q.lock().unwrap();
        if let Msg::Packet(p) = &m {
            g.1 += unsafe { (*p.0).size as usize };
        }
        g.0.push_back(m);
        self.cv.notify_one();
    }
    fn pop(&self, quit: &AtomicBool) -> Option<Msg> {
        let mut g = self.q.lock().unwrap();
        loop {
            if quit.load(SeqCst) {
                return None;
            }
            if let Some(m) = g.0.pop_front() {
                if let Msg::Packet(p) = &m {
                    g.1 -= unsafe { (*p.0).size as usize };
                }
                return Some(m);
            }
            g = self.cv.wait_timeout(g, Duration::from_millis(50)).unwrap().0;
        }
    }
    fn drop_packets(&self) {
        let mut g = self.q.lock().unwrap();
        g.0.retain(|m| !matches!(m, Msg::Packet(_) | Msg::Eof));
        g.1 = 0;
    }
    fn level(&self) -> (usize, usize) {
        let g = self.q.lock().unwrap();
        (g.0.len(), g.1)
    }
}

pub enum Cmd {
    /// Target time and request number.
    Seek(f64, u64),
    Audio(Option<i32>),
    Subtitle(Option<i32>),
}

#[derive(Clone, Default)]
pub struct Track {
    pub index: i32,
    pub label: String,
    /// As the file gives them, often empty.
    pub language: String,
    pub name: String,
}

#[derive(Clone, Default)]
pub struct MediaInfo {
    pub title: String,
    pub format: String,
    pub duration: f64,
    pub video: Option<VideoInfo>,
    pub audio: Vec<Track>,
    pub subs: Vec<Track>,
    pub chapters: Vec<(f64, String)>,
    pub details: Vec<(String, String)>,
    pub seekable: bool,
    /// Tracks chosen when the file was opened.
    pub first_audio: Option<i32>,
    pub first_sub: Option<i32>,
    /// Neighbouring episodes of the same series found on disk, with a description.
    pub next_episode: Option<(String, String)>,
    pub previous_episode: Option<String>,
}

impl MediaInfo {
    /// The opening, if the file has a chapter for it.
    pub fn intro(&self) -> Option<(f64, f64)> {
        let i = self.chapters.iter().position(|(t, n)| *t < self.duration * 0.5 && is_intro(n))?;
        let (from, to) = (self.chapters[i].0, self.chapters.get(i + 1)?.0);
        (8.0..240.0).contains(&(to - from)).then_some((from, to))
    }

    /// Where the closing credits begin, if the file has chapters that say so.
    pub fn credits(&self) -> Option<f64> {
        self.chapters.iter().find(|(t, n)| *t > self.duration * 0.6 && is_credits(n)).map(|c| c.0)
    }
}

fn is_intro(name: &str) -> bool {
    let n = name.to_lowercase();
    ["intro", "opening", "title sequence", "المقدمة", "شارة البداية", "تتر البداية"].iter().any(|w| n.contains(w)) || n.trim() == "op"
}

fn is_credits(name: &str) -> bool {
    let n = name.to_lowercase();
    ["credit", "ending", "outro", "تتر النهاية", "شارة النهاية"].iter().any(|w| n.contains(w)) || n.trim() == "ed"
}

#[derive(Clone, Default)]
pub struct VideoInfo {
    pub w: u32,
    pub h: u32,
    pub fps: f64,
    /// Display aspect ratio after pixel aspect and rotation.
    pub aspect: f64,
    pub rotation: u32,
    pub codec: String,
    pub still: bool,
}

pub struct Shared {
    /// Its number among all films opened since the player began, from 1.
    pub no: u64,
    pub frames: Mutex<VecDeque<Arc<VideoFrame>>>,
    frames_cv: Condvar,
    pub serial: AtomicU64,
    /// Also aborts blocking FFmpeg reads, so closing a stalled network stream is immediate.
    pub quit: Arc<AtomicBool>,
    pub video_eof: AtomicBool,
    pub audio_eof: AtomicBool,
    /// As much was read ahead as is allowed, and nothing in it is for the sound: it need not be waited for.
    pub sound_far: AtomicBool,
    pub hw_active: AtomicBool,
    pub subs: Mutex<Vec<SubItem>>,
    pub error: Mutex<Option<String>>,
    /// Number of the last seek that has taken effect.
    pub seek_done: AtomicU64,
    cmds: Mutex<VecDeque<Cmd>>,
    vq: Queue,
    aq: Queue,
}

/// Decoded frames kept ready. Frame generation needs at least the next one.
const FRAME_QUEUE: usize = 5;

pub struct Media {
    pub shared: Arc<Shared>,
    pub info: MediaInfo,
    threads: Vec<std::thread::JoinHandle<()>>,
}

/// A file that has been read and is ready to play, but has no running threads yet.
pub struct Prepared {
    info: MediaInfo,
    shared: Arc<Shared>,
    demux: Demux,
    video: Option<VideoDecoder>,
}

/// Loads the FFmpeg libraries ahead of time; they are delay-loaded to keep startup short.
pub fn preload() {
    std::thread::spawn(|| unsafe {
        ff::avformat_version();
        ff::avcodec_version();
        ff::avfilter_version();
        ff::swscale_version();
        ff::swresample_version();
    });
}

/// A file being opened in the background. Dropping it cancels the work.
pub struct Opening {
    pub url: String,
    pub since: std::time::Instant,
    result: std::sync::mpsc::Receiver<Result<Prepared>>,
    cancel: Arc<AtomicBool>,
    done: bool,
}

impl Opening {
    /// The result has been taken over; dropping no longer cancels it.
    pub fn finish(mut self) {
        self.done = true;
    }

    pub fn start(url: &str, gpu: &Arc<Gpu>, hw: bool, audio: bool) -> Self {
        let (tx, result) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (u, c, g) = (url.to_string(), cancel.clone(), GpuRef(gpu.clone()));
        std::thread::spawn(move || {
            let g = g; // move the Send wrapper as a whole, not just its contents
            let _ = tx.send(Prepared::new(&u, &g.0, hw, audio, c));
        });
        Self { url: url.into(), since: std::time::Instant::now(), result, cancel, done: false }
    }

    /// `None` while still working.
    pub fn poll(&self) -> Option<Result<Prepared>> {
        use std::sync::mpsc::TryRecvError::*;
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(Empty) => None,
            Err(Disconnected) => Some(Err(anyhow!("Opening the file failed unexpectedly"))),
        }
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        if !self.done {
            self.cancel.store(true, SeqCst);
        }
    }
}

unsafe extern "C" fn interrupted(quit: *mut std::ffi::c_void) -> c_int {
    (*(quit as *const AtomicBool)).load(SeqCst) as c_int
}

struct Demux {
    fmt: *mut ff::AVFormatContext,
    video: i32,
    audio: i32,
    sub: i32,
    sub_ctx: *mut ff::AVCodecContext,
    sub_styles: Option<subs::Styles>,
    start: f64,
    /// See `go_to`.
    whole: bool,
    /// Keeps the flag that FFmpeg's interrupt callback points at alive.
    _quit: Arc<AtomicBool>,
}
unsafe impl Send for Demux {}
impl Drop for Demux {
    fn drop(&mut self) {
        unsafe {
            ff::avcodec_free_context(&mut self.sub_ctx);
            crate::disc::close(&mut self.fmt);
        }
    }
}

struct SendPtr<T>(*mut T);
unsafe impl<T> Send for SendPtr<T> {}

/// How many packets and bytes are read in search of a whole picture.
const SEARCH: (usize, usize) = (4000, 48 << 20);

/// Goes to a place in a file, in seconds of its own time, so that pictures can be made from there on. Returns what was
/// read on the way, which comes before anything that is read next, or FFmpeg's error.
///
/// Recordings of television and other files without an index are searched by time alone. What is found there begins in
/// the middle of a scene, and the picture would stand still until the next whole one, ten seconds later in many films.
/// So it is looked for a little earlier then. `whole`: cleared when a file turns out to have none anywhere near.
pub unsafe fn go_to(fmt: *mut ff::AVFormatContext, video: i32, t: f64, whole: &mut bool, stop: impl Fn() -> bool) -> std::result::Result<Vec<Packet>, c_int> {
    let go = |t: f64| {
        let ts = (t * 1e6) as i64;
        let r = ff::av_seek_frame(fmt, -1, ts, ff::AVSEEK_FLAG_BACKWARD as c_int);
        if r < 0 { ff::avformat_seek_file(fmt, -1, i64::MIN, ts, i64::MAX, 0) } else { r }
    };
    let r = go(t);
    if r < 0 {
        return Err(r);
    }
    let start = if (*fmt).start_time == ff::AV_NOPTS_VALUE { 0.0 } else { (*fmt).start_time as f64 / 1e6 };
    let st = if video < 0 { null_mut() } else { *(*fmt).streams.add(video as usize) };
    if st.is_null() || !*whole || (*st).disposition & ff::AV_DISPOSITION_ATTACHED_PIC as c_int != 0 {
        return Ok(vec![]);
    }
    for back in [0.0, 2.0, 10.0, 40.0] {
        if back > 0.0 && go((t - back).max(start)) < 0 {
            break;
        }
        let (mut ahead, mut bytes, mut parts, mut found) = (vec![], 0, false, None);
        while ahead.len() < SEARCH.0 && bytes < SEARCH.1 && !stop() {
            let p = Packet(ff::av_packet_alloc());
            let r = ff::av_read_frame(fmt, p.0);
            if r == ff::AVERROR(ff::EAGAIN) {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            if r < 0 {
                break;
            }
            let (mine, key) = ((*p.0).stream_index == video, (*p.0).flags & ff::AV_PKT_FLAG_KEY as c_int != 0);
            let ts = if (*p.0).pts == ff::AV_NOPTS_VALUE { (*p.0).dts } else { (*p.0).pts };
            bytes += (*p.0).size.max(0) as usize;
            ahead.push(p);
            if mine && key {
                found = Some(if ts == ff::AV_NOPTS_VALUE { t } else { ts as f64 * q2d((*st).time_base) });
                break;
            }
            parts |= mine;
        }
        // It begins with a whole picture as it should, has no pictures here, or a whole one in time.
        if !parts || found.is_some_and(|f| f <= t + 0.02) || t - back <= start || stop() {
            return Ok(ahead);
        }
    }
    *whole = false;
    let r = go(t);
    if r < 0 { Err(r) } else { Ok(vec![]) }
}

fn q2d(q: ff::AVRational) -> f64 {
    if q.den == 0 { 0.0 } else { q.num as f64 / q.den as f64 }
}

/// Width of a pixel by its height. What the file says comes before what the pictures in it say, as in other players.
pub fn pixel(file: ff::AVRational, picture: ff::AVRational) -> f64 {
    [file, picture].into_iter().find(|r| r.num > 0 && r.den > 0).map_or(1.0, q2d)
}

pub fn av_error(e: c_int) -> String {
    let mut b = [0 as std::ffi::c_char; 256];
    unsafe {
        ff::av_strerror(e, b.as_mut_ptr(), b.len());
        CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
    }
}

unsafe fn cstr(p: *const std::ffi::c_char) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

unsafe fn tag(d: *mut ff::AVDictionary, key: &str) -> Option<String> {
    let k = CString::new(key).unwrap();
    let e = ff::av_dict_get(d, k.as_ptr(), null(), 0);
    if e.is_null() { None } else { Some(cstr((*e).value)) }
}

/// Why a film could not be opened, in words for the person watching: the file's name rather than its whole path, and
/// none of FFmpeg's own. What FFmpeg said goes to the console.
fn why_not(url: &str) -> String {
    if url.contains("://") {
        let host = url.split("://").nth(1).and_then(|r| r.split(['/', '?', ':']).next()).filter(|h| !h.is_empty()).unwrap_or(url);
        return format!("Could not reach {host}. Check the address and the connection.");
    }
    let p = std::path::Path::new(url);
    let name = p.file_name().map_or_else(|| url.to_string(), |n| n.to_string_lossy().into_owned());
    match std::fs::metadata(p) {
        Err(_) => format!("{name} is no longer there. It may have been moved or deleted."),
        Ok(m) if m.len() == 0 => format!("{name} is empty."),
        Ok(_) => format!("{name} is damaged or is not a video."),
    }
}

impl Prepared {
    /// Opens the file, picks tracks and starts the video decoder. May block on slow disks or networks.
    pub fn new(url: &str, gpu: &Arc<Gpu>, hw: bool, audio: bool, quit: Arc<AtomicBool>) -> Result<Self> {
        unsafe {
            let mut fmt = ff::avformat_alloc_context();
            // Once Prepared or Media owns `quit`, setting it ends every blocking call on this file.
            (*fmt).interrupt_callback = ff::AVIOInterruptCB { callback: Some(interrupted), opaque: Arc::as_ptr(&quit) as *mut _ };
            let mut o = null_mut();
            for (k, v) in [(c"reconnect", c"1"), (c"reconnect_streamed", c"1"), (c"rw_timeout", c"15000000")] {
                if url.starts_with("http") {
                    ff::av_dict_set(&mut o, k.as_ptr(), v.as_ptr(), 0);
                }
            }
            let r = crate::disc::open(&mut fmt, url, &mut o);
            ff::av_dict_free(&mut o);
            let disc = !url.contains("://") && crate::disc::is(std::path::Path::new(url));
            if let Err(e) = r {
                bail!("{}", if disc { format!("{e}") } else { why_not(url) }); // the context is gone
            }
            let mut d = Demux { fmt, video: -1, audio: -1, sub: -1, sub_ctx: null_mut(), sub_styles: None, start: 0.0, whole: true, _quit: quit.clone() };
            crate::mem::note("film: opened");
            let r = crate::disc::streams(fmt);
            if r < 0 {
                bail!("{}", why_not(url));
            }
            crate::mem::note("film: streams read");
            let best = |t| ff::av_find_best_stream(fmt, t, -1, -1, null_mut(), 0);
            d.video = best(ff::AVMediaType::AVMEDIA_TYPE_VIDEO);
            d.audio = if audio { best(ff::AVMediaType::AVMEDIA_TYPE_AUDIO) } else { -1 };
            if d.video < 0 && d.audio < 0 {
                bail!("No playable video or audio was found in this file");
            }
            if (*fmt).start_time != ff::AV_NOPTS_VALUE {
                d.start = (*fmt).start_time as f64 / 1e6;
            }
            let mut info = describe(fmt, d.video);
            if disc {
                info.title = crate::disc::name(std::path::Path::new(url));
                if info.chapters.is_empty() {
                    info.chapters = crate::disc::chapters();
                }
            }
            // Subtitles start on only when the file marks them as default or forced.
            let want = (ff::AV_DISPOSITION_DEFAULT | ff::AV_DISPOSITION_FORCED) as c_int;
            info.first_sub = info.subs.iter().map(|t| t.index).find(|i| (*d.stream(*i)).disposition & want != 0);
            info.first_audio = (d.audio >= 0).then_some(d.audio);
            d.sub = info.first_sub.unwrap_or(-1);
            d.open_sub();
            info.title = info.title.trim().chars().take(300).collect(); // some files hold a whole text there
            if info.title.is_empty() {
                info.title = std::path::Path::new(url).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(url.into());
            }
            if !url.contains("://") && !disc {
                let p = std::path::Path::new(url);
                let text = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
                info.next_episode = crate::episodes::neighbour(p, true).map(|(p, e)| (text(p), e.label()));
                info.previous_episode = crate::episodes::neighbour(p, false).map(|(p, _)| text(p));
            }
            static COUNT: AtomicU64 = AtomicU64::new(0);
            let shared = Arc::new(Shared {
                no: COUNT.fetch_add(1, SeqCst) + 1,
                frames: Default::default(),
                frames_cv: Condvar::new(),
                serial: AtomicU64::new(1),
                quit,
                video_eof: AtomicBool::new(d.video < 0),
                audio_eof: AtomicBool::new(d.audio < 0),
                sound_far: AtomicBool::new(false),
                hw_active: AtomicBool::new(false),
                subs: Default::default(),
                error: Default::default(),
                seek_done: AtomicU64::new(0),
                cmds: Default::default(),
                vq: Default::default(),
                aq: Default::default(),
            });
            let mut video = None;
            if d.video >= 0 {
                let st = d.stream(d.video);
                video = Some(VideoDecoder {
                    ctx: SendPtr(open_video((*st).codecpar, gpu, hw)?),
                    par: {
                        let p = Params(ff::avcodec_parameters_alloc());
                        ff::avcodec_parameters_copy(p.0, (*st).codecpar);
                        p
                    },
                    tb: q2d((*st).time_base),
                    pixel: (*st).sample_aspect_ratio,
                    start: d.start,
                    fps: info.video.as_ref().map(|v| v.fps).unwrap_or(25.0),
                    shared: shared.clone(),
                    gpu: GpuRef(gpu.clone()),
                    pool: Default::default(),
                    sws: SendPtr(null_mut()),
                    next_id: 1,
                    last_pts: 0.0,
                });
            }
            crate::mem::note("film: video decoder");
            Ok(Self { info, shared, demux: d, video })
        }
    }

    /// Starts reading and decoding.
    pub fn start(self, audio: Option<Arc<AudioShared>>) -> Result<Media> {
        let Self { info, shared, demux, video } = self;
        // If a later thread cannot be started, dropping `m` stops the earlier ones.
        let mut m = Media { shared: shared.clone(), info, threads: vec![] };
        let mut spawn = |name: &str, f: Box<dyn FnOnce() + Send>| -> Result<()> {
            m.threads.push(std::thread::Builder::new().name(name.into()).spawn(f)?);
            Ok(())
        };
        if let Some(v) = video {
            spawn("video", Box::new(move || v.run()))?;
        }
        if let Some(out) = audio {
            out.reset(0.0, 1.0);
            if demux.audio >= 0 {
                shared.aq.push(unsafe { open_msg(demux.stream(demux.audio)) });
            }
            let (s, start) = (shared.clone(), demux.start);
            spawn("audio", Box::new(move || crate::audio::decode_thread(AudioIn { s, start }, out)))?;
        }
        spawn("demux", Box::new(move || demux.run(shared)))?;
        Ok(m)
    }
}

impl Media {
    pub fn send(&self, c: Cmd) {
        self.shared.cmds.lock().unwrap().push_back(c);
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.shared.quit.store(true, SeqCst);
        self.shared.frames_cv.notify_all();
        self.shared.vq.cv.notify_all();
        self.shared.aq.cv.notify_all();
        let since = std::time::Instant::now();
        for t in self.threads.drain(..) {
            // A drive or a network folder that went away keeps a read waiting for as long as Windows likes. The thread
            // that reads has all it needs for itself, so it may end when it can; the window goes on.
            while t.thread().name() == Some("demux") && !t.is_finished() {
                if since.elapsed() > Duration::from_millis(400) {
                    self.shared.vq.drop_packets();
                    self.shared.aq.drop_packets();
                    self.shared.frames.lock().unwrap().clear();
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = t.join();
        }
    }
}

impl Shared {
    /// Wakes the decoder after the renderer has taken frames.
    pub fn frames_taken(&self) {
        self.frames_cv.notify_all();
    }
}

unsafe fn open_msg(st: *mut ff::AVStream) -> Msg {
    let p = ff::avcodec_parameters_alloc();
    ff::avcodec_parameters_copy(p, (*st).codecpar);
    Msg::Open(Params(p), q2d((*st).time_base))
}

unsafe fn describe(fmt: *mut ff::AVFormatContext, best_video: i32) -> MediaInfo {
    let mut m = MediaInfo {
        format: cstr((*(*fmt).iformat).long_name),
        duration: if (*fmt).duration > 0 { (*fmt).duration as f64 / 1e6 } else { 0.0 },
        title: tag((*fmt).metadata, "title").unwrap_or_default(),
        ..Default::default()
    };
    m.seekable = m.duration > 0.0;
    for i in 0..(*fmt).nb_streams as i32 {
        let st = *(*fmt).streams.add(i as usize);
        let p = (*st).codecpar;
        let codec = cstr(ff::avcodec_get_name((*p).codec_id));
        let lang = tag((*st).metadata, "language").filter(|l| l != "und").unwrap_or_default();
        let name = tag((*st).metadata, "title").unwrap_or_default();
        let label = |n: usize| {
            let mut s = format!("Track {n}");
            if !name.is_empty() {
                s += &format!(": {name}");
            }
            if !lang.is_empty() {
                s += &format!(" [{lang}]");
            }
            s
        };
        match (*p).codec_type {
            ff::AVMediaType::AVMEDIA_TYPE_VIDEO if i == best_video => {
                let mut fps = q2d((*st).avg_frame_rate);
                if fps <= 0.0 || fps > 1000.0 {
                    fps = q2d((*st).r_frame_rate);
                }
                if fps <= 0.0 || fps > 1000.0 {
                    fps = 25.0;
                }
                let mut rot = 0;
                let sd = ff::av_packet_side_data_get(
                    (*p).coded_side_data,
                    (*p).nb_coded_side_data,
                    ff::AVPacketSideDataType::AV_PKT_DATA_DISPLAYMATRIX,
                );
                if !sd.is_null() {
                    let a = ff::av_display_rotation_get((*sd).data as *const i32);
                    if a.is_finite() {
                        rot = ((-a / 90.0).round() as i32).rem_euclid(4) as u32;
                    }
                }
                let sar = pixel((*st).sample_aspect_ratio, (*p).sample_aspect_ratio);
                let (w, h) = ((*p).width as u32, (*p).height as u32);
                let mut aspect = w as f64 * sar / h.max(1) as f64;
                if rot % 2 == 1 {
                    aspect = 1.0 / aspect;
                }
                let still = (*st).disposition & ff::AV_DISPOSITION_ATTACHED_PIC as c_int != 0;
                m.details.push(("Video".into(), format!("{codec}, {w}x{h}, {fps:.3} fps")));
                m.video = Some(VideoInfo { w, h, fps, aspect, rotation: rot, codec, still });
            }
            ff::AVMediaType::AVMEDIA_TYPE_AUDIO => {
                let n = m.audio.len() + 1;
                m.details.push((format!("Audio {n}"), format!("{codec}, {} Hz, {} ch", (*p).sample_rate, (*p).ch_layout.nb_channels)));
                m.audio.push(Track { index: i, label: label(n), language: lang.clone(), name: name.clone() });
            }
            ff::AVMediaType::AVMEDIA_TYPE_SUBTITLE => {
                let n = m.subs.len() + 1;
                m.details.push((format!("Subtitle {n}"), codec));
                m.subs.push(Track { index: i, label: label(n), language: lang.clone(), name: name.clone() });
            }
            _ => {}
        }
    }
    for i in 0..(*fmt).nb_chapters as usize {
        let c = *(*fmt).chapters.add(i);
        let t = (*c).start as f64 * q2d((*c).time_base);
        m.chapters.push((t, tag((*c).metadata, "title").unwrap_or(format!("Chapter {}", i + 1))));
    }
    for k in ["artist", "album", "date", "encoder"] {
        if let Some(v) = tag((*fmt).metadata, k) {
            m.details.push((k.into(), v));
        }
    }
    m
}

impl Demux {
    fn stream(&self, i: i32) -> *mut ff::AVStream {
        unsafe {
            assert!(i >= 0 && (i as u32) < (*self.fmt).nb_streams);
            *(*self.fmt).streams.add(i as usize)
        }
    }

    fn open_sub(&mut self) {
        unsafe {
            ff::avcodec_free_context(&mut self.sub_ctx);
            if self.sub < 0 {
                return;
            }
            let st = self.stream(self.sub);
            let dec = ff::avcodec_find_decoder((*(*st).codecpar).codec_id);
            if dec.is_null() {
                return;
            }
            let c = ff::avcodec_alloc_context3(dec);
            ff::avcodec_parameters_to_context(c, (*st).codecpar);
            (*c).pkt_timebase = (*st).time_base;
            self.sub_ctx = c;
            if ff::avcodec_open2(c, dec, null_mut()) < 0 {
                ff::avcodec_free_context(&mut self.sub_ctx);
                return;
            }
            self.sub_styles = subs::track_styles(c);
        }
    }

    fn seek(&mut self, s: &Shared, t: f64) {
        unsafe {
            // Another place that was asked for in the meantime makes this one worthless.
            let stop = || s.quit.load(SeqCst) || matches!(s.cmds.lock().unwrap().front(), Some(Cmd::Seek(..)));
            let ahead = go_to(self.fmt, self.video, t + self.start, &mut self.whole, stop).unwrap_or_else(|r| {
                if t > 0.0 {
                    *s.error.lock().unwrap() = Some(format!("Seek failed: {}", av_error(r)));
                }
                vec![]
            });
            let n = s.serial.fetch_add(1, SeqCst) + 1;
            s.vq.drop_packets();
            s.aq.drop_packets();
            s.frames.lock().unwrap().clear();
            s.frames_cv.notify_all();
            s.video_eof.store(self.video < 0, SeqCst);
            s.audio_eof.store(self.audio < 0, SeqCst);
            s.vq.push(Msg::Flush(n, t));
            s.aq.push(Msg::Flush(n, t));
            if !self.sub_ctx.is_null() {
                ff::avcodec_flush_buffers(self.sub_ctx);
            }
            ahead.into_iter().for_each(|p| self.hand_on(s, p));
        }
    }

    /// Gives a packet to whom it belongs.
    unsafe fn hand_on(&mut self, s: &Shared, p: Packet) {
        let i = (*p.0).stream_index;
        if i == self.video {
            s.vq.push(Msg::Packet(p));
        } else if i == self.audio {
            s.aq.push(Msg::Packet(p));
        } else if i == self.sub && !self.sub_ctx.is_null() {
            let tb = q2d((*self.stream(i)).time_base);
            let items = subs::decode(self.sub_ctx, p.0, tb, self.start, self.sub_styles.as_ref(), subs::picture_size(self.fmt, self.video));
            let mut all = s.subs.lock().unwrap();
            subs::insert(&mut all, items);
            // A stream that is never read whole: what is long past goes.
            if all.len() > 3000 {
                all.drain(..1000);
            }
        }
    }

    fn run(mut self, s: Arc<Shared>) {
        let mut eof = false;
        while !s.quit.load(SeqCst) {
            loop {
                let c = s.cmds.lock().unwrap().pop_front();
                match c {
                    Some(Cmd::Seek(mut t, mut no)) => {
                        // Only the newest of several queued seeks matters (dragging the slider).
                        let mut g = s.cmds.lock().unwrap();
                        while let Some(Cmd::Seek(n, m)) = g.front() {
                            (t, no) = (*n, *m);
                            g.pop_front();
                        }
                        drop(g);
                        self.seek(&s, t);
                        s.seek_done.store(no, SeqCst);
                        eof = false;
                    }
                    Some(Cmd::Audio(i)) => {
                        self.audio = i.unwrap_or(-1);
                        s.audio_eof.store(i.is_none(), SeqCst); // before the track is opened, which may say otherwise
                        if let Some(i) = i {
                            unsafe { s.aq.push(open_msg(self.stream(i))) };
                        }
                    }
                    Some(Cmd::Subtitle(i)) => {
                        self.sub = i.unwrap_or(-1);
                        s.subs.lock().unwrap().clear();
                        self.open_sub();
                    }
                    None => break,
                }
            }
            let (v, a) = (s.vq.level(), s.aq.level());
            let full = v.1 + a.1 > 96 << 20
                || ((self.video < 0 || v.0 > 100) && (self.audio < 0 || a.0 > 100))
                || v.0.max(a.0) > 2000;
            s.sound_far.store(full && a.0 == 0, SeqCst);
            if eof || full {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            unsafe {
                let p = Packet(ff::av_packet_alloc());
                let r = ff::av_read_frame(self.fmt, p.0);
                if r == ff::AVERROR(ff::EAGAIN) {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                if r < 0 {
                    if r != ff::AVERROR_EOF && !s.quit.load(SeqCst) {
                        *s.error.lock().unwrap() = Some(format!("Read error: {}", av_error(r)));
                    }
                    s.vq.push(Msg::Eof);
                    s.aq.push(Msg::Eof);
                    eof = true;
                    continue;
                }
                self.hand_on(&s, p);
            }
        }
    }
}

/// What the audio thread needs from this module.
pub struct AudioIn {
    s: Arc<Shared>,
    start: f64,
}
pub enum AudioMsg {
    Frame(*mut ff::AVFrame, f64),
    Reset(f64),
    End,
}
impl AudioIn {
    pub fn serial_now(&self) -> u64 {
        self.s.serial.load(SeqCst)
    }
    pub fn quitting(&self) -> bool {
        self.s.quit.load(SeqCst)
    }
    /// Decodes until told to stop, handing every frame to `f`.
    pub fn run(self, mut f: impl FnMut(&Self, u64, AudioMsg)) {
        unsafe {
            let mut ctx: *mut ff::AVCodecContext = null_mut();
            let mut frame = ff::av_frame_alloc();
            let (mut serial, mut target, mut tb) = (1u64, 0.0f64, 0.0);
            // The place that was asked for has been reached. From there on everything is wanted: in recordings that were
            // put one behind the other the times begin anew. `last`: when what came before it began.
            let (mut there, mut last) = (false, f64::MIN);
            while let Some(m) = self.s.aq.pop(&self.s.quit) {
                let pkt = match m {
                    Msg::Open(p, t) => {
                        ff::avcodec_free_context(&mut ctx);
                        let dec = ff::avcodec_find_decoder((*p.0).codec_id);
                        if !dec.is_null() {
                            ctx = ff::avcodec_alloc_context3(dec);
                            ff::avcodec_parameters_to_context(ctx, p.0);
                            if ff::avcodec_open2(ctx, dec, null_mut()) < 0 {
                                ff::avcodec_free_context(&mut ctx);
                            }
                        }
                        if ctx.is_null() {
                            *self.s.error.lock().unwrap() = Some("This audio format is not supported".into());
                            self.s.audio_eof.store(true, SeqCst);
                        }
                        (tb, there, last) = (t, false, f64::MIN);
                        f(&self, serial, AudioMsg::Reset(target));
                        continue;
                    }
                    Msg::Flush(n, t) => {
                        (serial, target, there, last) = (n, t, false, f64::MIN);
                        if !ctx.is_null() {
                            ff::avcodec_flush_buffers(ctx);
                        } else if n == self.serial_now() {
                            self.s.audio_eof.store(true, SeqCst); // nothing will come here either
                        }
                        f(&self, serial, AudioMsg::Reset(t));
                        continue;
                    }
                    Msg::Packet(p) => Some(p),
                    Msg::Eof => None,
                };
                if ctx.is_null() {
                    continue;
                }
                ff::avcodec_send_packet(ctx, pkt.as_ref().map_or(null(), |p| p.0 as *const _));
                while ff::avcodec_receive_frame(ctx, frame) >= 0 {
                    let pts = (*frame).best_effort_timestamp;
                    let t = if pts == ff::AV_NOPTS_VALUE { f64::NAN } else { pts as f64 * tb - self.start };
                    let dur = (*frame).nb_samples as f64 / (*frame).sample_rate.max(1) as f64;
                    there |= t + dur > target || t < last - crate::timing::ANEW;
                    last = if t.is_nan() { last } else { t };
                    if there || t.is_nan() {
                        f(&self, serial, AudioMsg::Frame(frame, t));
                    }
                    ff::av_frame_unref(frame);
                }
                if pkt.is_none() {
                    f(&self, serial, AudioMsg::End);
                    ff::avcodec_flush_buffers(ctx);
                    if serial == self.serial_now() {
                        self.s.audio_eof.store(true, SeqCst);
                    }
                }
            }
            ff::av_frame_free(&mut frame);
            ff::avcodec_free_context(&mut ctx);
        }
    }
}

struct GpuRef(Arc<Gpu>);
unsafe impl Send for GpuRef {}

struct VideoDecoder {
    ctx: SendPtr<ff::AVCodecContext>,
    par: Params,
    tb: f64,
    /// Shape of a pixel as the file says it.
    pixel: ff::AVRational,
    start: f64,
    fps: f64,
    shared: Arc<Shared>,
    gpu: GpuRef,
    pool: Arc<Mutex<Vec<PoolTex>>>,
    sws: SendPtr<ff::SwsContext>,
    next_id: u64,
    last_pts: f64,
}

/// Put into `opaque` of a decoder when the graphics card turned out not to know this kind of video.
static SOFTWARE: u8 = 0;

unsafe extern "C" fn pick_format(c: *mut ff::AVCodecContext, f: *const ff::AVPixelFormat) -> ff::AVPixelFormat {
    let mut software = ff::AVPixelFormat::AV_PIX_FMT_NONE;
    for i in 0.. {
        let p = *f.add(i);
        if p == ff::AVPixelFormat::AV_PIX_FMT_NONE {
            break;
        }
        if p == ff::AVPixelFormat::AV_PIX_FMT_D3D11 {
            return p;
        }
        if software == ff::AVPixelFormat::AV_PIX_FMT_NONE && !is_hw(p) {
            software = p;
        }
    }
    (*c).opaque = &raw const SOFTWARE as *mut _;
    software
}

unsafe fn is_hw(p: ff::AVPixelFormat) -> bool {
    let d = ff::av_pix_fmt_desc_get(p);
    !d.is_null() && (*d).flags & ff::AV_PIX_FMT_FLAG_HWACCEL as u64 != 0
}

const AV1_PROFILE0: GUID = GUID::from_u128(0xb8be4ccb_cf53_46ba_8d59_d6b8a6da5d2a);

unsafe fn open_video(par: *const ff::AVCodecParameters, gpu: &Gpu, hw: bool) -> Result<*mut ff::AVCodecContext> {
    let mut dec = ff::avcodec_find_decoder((*par).codec_id);
    if dec.is_null() {
        bail!("No decoder for {}", cstr(ff::avcodec_get_name((*par).codec_id)));
    }
    if hw && (*par).codec_id == ff::AVCodecID::AV_CODEC_ID_AV1 {
        // The software AV1 decoder is listed first; the built-in one only works with GPU support.
        let ok = gpu.dev.cast::<ID3D11VideoDevice>().ok().and_then(|v| {
            v.CheckVideoDecoderFormat(&AV1_PROFILE0, DXGI_FORMAT_NV12).ok().map(|b| b.as_bool())
        });
        if ok == Some(true) {
            let n = ff::avcodec_find_decoder_by_name(c"av1".as_ptr());
            if !n.is_null() {
                dec = n;
            }
        }
    }
    let mut has_hw = false;
    if hw {
        for i in 0.. {
            let c = ff::avcodec_get_hw_config(dec, i);
            if c.is_null() {
                break;
            }
            has_hw |= (*c).pix_fmt == ff::AVPixelFormat::AV_PIX_FMT_D3D11
                && (*c).methods & ff::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as c_int != 0;
        }
    }
    let mut ctx = ff::avcodec_alloc_context3(dec);
    ff::avcodec_parameters_to_context(ctx, par);
    // With the graphics card decoding, more threads only hold more pictures.
    (*ctx).thread_count = if has_hw { 1 } else { 0 };
    if has_hw {
        let mut dev = ff::av_hwdevice_ctx_alloc(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA);
        let h = (*dev).data as *mut ff::AVHWDeviceContext;
        // First field of AVD3D11VADeviceContext is the ID3D11Device; FFmpeg releases it.
        *((*h).hwctx as *mut *mut std::ffi::c_void) = gpu.dev.clone().into_raw();
        if ff::av_hwdevice_ctx_init(dev) >= 0 {
            (*ctx).hw_device_ctx = ff::av_buffer_ref(dev);
            (*ctx).get_format = Some(pick_format);
            (*ctx).extra_hw_frames = 2; // every picture is copied out at once
        }
        ff::av_buffer_unref(&mut dev);
    }
    let r = ff::avcodec_open2(ctx, dec, null_mut());
    if r < 0 {
        ff::avcodec_free_context(&mut ctx);
        bail!("Cannot start the video decoder: {}", av_error(r));
    }
    Ok(ctx)
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        unsafe {
            ff::avcodec_free_context(&mut self.ctx.0);
            ff::sws_freeContext(self.sws.0);
        }
    }
}

impl VideoDecoder {
    fn run(mut self) {
        unsafe {
            let mut frame = ff::av_frame_alloc();
            let (mut serial, mut target, mut started) = (1u64, f64::MIN, false);
            // The last picture before the place that was asked for, its time and length.
            let (mut before, mut held) = (ff::av_frame_alloc(), None);
            let shared = self.shared.clone();
            while let Some(m) = shared.vq.pop(&shared.quit) {
                let pkt = match m {
                    Msg::Flush(n, t) => {
                        (serial, target, held) = (n, t, None);
                        ff::av_frame_unref(before);
                        ff::avcodec_flush_buffers(self.ctx.0);
                        continue;
                    }
                    Msg::Packet(p) => Some(p),
                    Msg::Eof => None,
                    Msg::Open(..) => continue,
                };
                let data = pkt.as_ref().map_or(null(), |p| p.0 as *const _);
                ff::avcodec_send_packet(self.ctx.0, data);
                // Prepared for the graphics card, so with one thread. The processor needs all of them.
                if !started && !(*self.ctx.0).opaque.is_null() {
                    if let Ok(c) = open_video(self.par.0, &self.gpu.0, false) {
                        ff::avcodec_free_context(&mut self.ctx.0);
                        self.ctx.0 = c;
                        ff::avcodec_send_packet(c, data);
                    }
                    started = true;
                }
                while ff::avcodec_receive_frame(self.ctx.0, frame) >= 0 {
                    started = true;
                    let ts = (*frame).best_effort_timestamp;
                    let mut dur = (*frame).duration as f64 * self.tb;
                    // Less than a millisecond is no length, but how bare streams say that they do not know it.
                    if dur < 0.001 || dur > 1.0 {
                        dur = 1.0 / self.fps;
                    }
                    let pts = if ts == ff::AV_NOPTS_VALUE { self.last_pts + dur } else { ts as f64 * self.tb - self.start };
                    self.last_pts = pts;
                    if serial != shared.serial.load(SeqCst) {
                        // Of a place that is no longer wanted.
                    } else if pts + dur > target + 1e-4 || held.is_some_and(|h: (f64, f64)| pts < h.0 - crate::timing::ANEW) {
                        // From here on all are wanted: in recordings that were put one behind the other the times begin anew.
                        (target, held) = (f64::MIN, None);
                        ff::av_frame_unref(before);
                        self.hand_over(frame, pts, dur, serial);
                    } else {
                        ff::av_frame_unref(before);
                        ff::av_frame_move_ref(before, frame);
                        held = Some((pts, dur));
                    }
                    ff::av_frame_unref(frame);
                }
                if pkt.is_none() {
                    ff::avcodec_flush_buffers(self.ctx.0);
                    if serial == shared.serial.load(SeqCst) {
                        // The sound goes on longer than the pictures: the last one of them is what is to be seen there.
                        if let Some((pts, dur)) = held.take() {
                            self.hand_over(before, pts, dur, serial);
                            ff::av_frame_unref(before);
                        }
                        shared.video_eof.store(true, SeqCst);
                    }
                }
            }
            ff::av_frame_free(&mut before);
            ff::av_frame_free(&mut frame);
        }
    }

    unsafe fn hand_over(&mut self, f: *mut ff::AVFrame, pts: f64, dur: f64, serial: u64) {
        match self.convert(f, pts, dur) {
            Ok(f) => self.deliver(Arc::new(f), serial),
            Err(e) => *self.shared.error.lock().unwrap() = Some(format!("Video frame: {e}")),
        }
    }

    fn deliver(&self, f: Arc<VideoFrame>, serial: u64) {
        let s = &self.shared;
        let mut g = s.frames.lock().unwrap();
        while g.len() >= FRAME_QUEUE {
            if s.quit.load(SeqCst) || s.serial.load(SeqCst) != serial {
                return;
            }
            g = s.frames_cv.wait_timeout(g, Duration::from_millis(50)).unwrap().0;
        }
        if s.serial.load(SeqCst) == serial {
            g.push_back(f);
        }
    }

    fn texture(&self, w: u32, h: u32, ten: bool) -> Result<PoolTex> {
        {
            let mut p = self.pool.lock().unwrap();
            p.retain(|t| t.w == w && t.h == h && t.ten == ten);
            if let Some(t) = p.pop() {
                return Ok(t);
            }
        }
        let g = &self.gpu.0;
        let (fmt, y, c) = if ten {
            (DXGI_FORMAT_P010, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM)
        } else {
            (DXGI_FORMAT_NV12, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM)
        };
        // The video processor accepts its input only from decoder- or render-target-capable textures.
        let t = g
            .texture(w, h, fmt, D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET)
            .or_else(|_| g.texture(w, h, fmt, D3D11_BIND_SHADER_RESOURCE))?;
        Ok(PoolTex { y: g.plane_view(&t.tex, y)?, c: g.plane_view(&t.tex, c)?, tex: t.tex, w, h, ten })
    }

    unsafe fn convert(&mut self, f: *mut ff::AVFrame, pts: f64, dur: f64) -> Result<VideoFrame> {
        let (w, h) = ((*f).width as u32, (*f).height as u32);
        let (tw, th) = (w.next_multiple_of(2), h.next_multiple_of(2));
        let src = std::mem::transmute::<c_int, ff::AVPixelFormat>((*f).format);
        let mut color = color_info(f, w, h);
        let ctx = &self.gpu.0.ctx;
        let t;
        if src == ff::AVPixelFormat::AV_PIX_FMT_D3D11 {
            self.shared.hw_active.store(true, SeqCst);
            let raw = (*f).data[0] as *mut std::ffi::c_void;
            let tex = ID3D11Texture2D::from_raw_borrowed(&raw).ok_or(anyhow!("missing decoder surface"))?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            color.ten_bit = d.Format == DXGI_FORMAT_P010;
            if !color.ten_bit && d.Format != DXGI_FORMAT_NV12 {
                bail!("unexpected decoder surface format {}", d.Format.0);
            }
            t = self.texture(tw, th, color.ten_bit)?;
            let b = D3D11_BOX { left: 0, top: 0, front: 0, right: tw, bottom: th, back: 1 };
            ctx.CopySubresourceRegion(&t.tex, 0, 0, 0, 0, tex, (*f).data[1] as usize as u32, Some(&b));
        } else {
            let desc = ff::av_pix_fmt_desc_get(src);
            if desc.is_null() {
                bail!("unknown pixel format");
            }
            color.ten_bit = (*desc).comp[0].depth > 8;
            // The colours of a palette are RGB.
            if (*desc).flags & (ff::AV_PIX_FMT_FLAG_RGB | ff::AV_PIX_FMT_FLAG_PAL) as u64 != 0 {
                // swscale turns RGB into limited-range BT.601.
                color = ColorInfo { bt601: true, ten_bit: color.ten_bit, ..Default::default() };
            }
            let name = cstr(ff::av_get_pix_fmt_name(src));
            if name.starts_with("yuvj") {
                color.full_range = false;
            }
            let dst = if color.ten_bit { ff::AVPixelFormat::AV_PIX_FMT_P010LE } else { ff::AVPixelFormat::AV_PIX_FMT_NV12 };
            self.sws.0 = ff::sws_getCachedContext(
                self.sws.0, w as c_int, h as c_int, src, tw as c_int, th as c_int, dst,
                ff::SwsFlags::SWS_BICUBIC as c_int, null_mut(), null_mut(), null(),
            );
            if self.sws.0.is_null() {
                bail!("cannot convert pixel format {name}");
            }
            if name.starts_with("gray") || name.starts_with("ya") {
                // swscale takes grey pictures for full range whatever they say, and would narrow them. Left as they are,
                // `color` is right about them.
                let k = ff::sws_getCoefficients(ff::SWS_CS_DEFAULT as c_int);
                ff::sws_setColorspaceDetails(self.sws.0, k, 0, k, 0, 0, 1 << 16, 1 << 16);
            }
            let bpp = if color.ten_bit { 2 } else { 1 };
            let pitch = (tw as usize * bpp).next_multiple_of(64);
            let mut buf = vec![0u8; pitch * (th as usize * 3 / 2) + 64];
            let planes = [buf.as_mut_ptr(), buf.as_mut_ptr().add(pitch * th as usize), null_mut(), null_mut()];
            let strides = [pitch as c_int, pitch as c_int, 0, 0];
            ff::sws_scale(self.sws.0, (*f).data.as_ptr() as _, (*f).linesize.as_ptr(), 0, h as c_int, planes.as_ptr(), strides.as_ptr());
            t = self.texture(tw, th, color.ten_bit)?;
            ctx.UpdateSubresource(&t.tex, 0, None, buf.as_ptr() as _, pitch as u32, 0);
        }
        let id = self.next_id;
        self.next_id += 1;
        Ok(VideoFrame {
            id,
            tex: t.tex,
            y: t.y,
            c: t.c,
            w,
            h,
            tex_w: tw,
            tex_h: th,
            pts,
            dur,
            color,
            interlaced: (*f).flags & ff::AV_FRAME_FLAG_INTERLACED as c_int != 0,
            aspect: w as f64 * pixel(self.pixel, (*f).sample_aspect_ratio) / h.max(1) as f64,
            pool: self.pool.clone(),
        })
    }
}

unsafe fn color_info(f: *const ff::AVFrame, w: u32, h: u32) -> ColorInfo {
    use ff::AVColorSpace::*;
    use ff::AVColorTransferCharacteristic::*;
    let cs = (*f).colorspace;
    ColorInfo {
        // Untagged video: SD is BT.601, HD is BT.709 (the usual player convention).
        bt601: matches!(cs, AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M | AVCOL_SPC_FCC)
            || (cs == AVCOL_SPC_UNSPECIFIED && w < 1280 && h < 720),
        bt2020: matches!(cs, AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL),
        full_range: (*f).color_range == ff::AVColorRange::AVCOL_RANGE_JPEG,
        transfer: match (*f).color_trc {
            AVCOL_TRC_SMPTE2084 => 1,
            AVCOL_TRC_ARIB_STD_B67 => 2,
            _ => 0,
        },
        ten_bit: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_knows_the_shape_of_a_pixel_best() {
        let r = |num, den| ff::AVRational { num, den };
        let dvd = 64.0 / 45.0;
        assert_eq!([pixel(r(64, 45), r(16, 15)), pixel(r(0, 1), r(64, 45)), pixel(r(64, 45), r(0, 0))], [dvd; 3]);
        assert_eq!([pixel(r(0, 1), r(0, 1)), pixel(r(1, 0), r(-1, 1))], [1.0; 2], "square when nobody says");
    }
}
