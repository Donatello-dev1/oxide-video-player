//! Finds the opening and closing music of a series: the stretch of sound that two episodes have in common.
use crate::episodes;
use anyhow::{bail, Result};
use ffmpeg_sys_next as ff;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// Times in seconds within one episode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Marks {
    pub intro: Option<(f64, f64)>,
    pub credits: Option<f64>,
    /// Size of the file this was measured on, to notice a replaced one.
    pub size: u64,
}

const RATE: usize = 8000;
const WINDOW: usize = 2048;
const HOP: usize = 512;
const SECONDS: f64 = HOP as f64 / RATE as f64;
/// Openings are looked for in the first minutes, closing credits in the last.
const HEAD: f64 = 600.0;
const TAIL: f64 = 300.0;
const SHORTEST: f64 = 14.0;
const LONGEST: f64 = 160.0;

/// Sound reduced to 32 bits per step, each telling whether a pitch band grew against its neighbour. Survives
/// different encoders and volumes. `None` where it is too quiet to tell anything.
#[derive(Clone, Default)]
struct Print {
    start: f64,
    steps: Vec<Option<u32>>,
}

fn fft(re: &mut [f32], im: &mut [f32], turn: &[(f32, f32)]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        for s in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (c, d) = turn[k * (n / len)];
                let (a, b) = (s + k, s + k + len / 2);
                let (x, y) = (re[b] * c - im[b] * d, re[b] * d + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        len *= 2;
    }
}

fn fingerprint(sound: &[f32], start: f64) -> Print {
    let turn: Vec<_> = (0..WINDOW / 2).map(|k| (-std::f32::consts::TAU * k as f32 / WINDOW as f32).sin_cos()).map(|(s, c)| (c, s)).collect();
    let hann: Vec<f32> = (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()).collect();
    // 33 bands from 300 to 2000 Hz, evenly spaced to the ear.
    let edge: Vec<usize> = (0..=33).map(|b| (300.0 * (2000.0f32 / 300.0).powf(b as f32 / 33.0) * WINDOW as f32 / RATE as f32) as usize).collect();
    let mut before = [0f32; 33];
    let mut steps = vec![];
    for w in sound.windows(WINDOW).step_by(HOP) {
        let mut re: Vec<f32> = w.iter().zip(&hann).map(|(a, b)| a * b).collect();
        let mut im = vec![0.0; WINDOW];
        fft(&mut re, &mut im, &turn);
        let mut band = [0f32; 33];
        for (b, e) in band.iter_mut().enumerate() {
            *e = (edge[b]..edge[b + 1].max(edge[b] + 1)).map(|i| re[i] * re[i] + im[i] * im[i]).sum();
        }
        let loud = band.iter().sum::<f32>() > 1.0;
        let word = (0..32).fold(0u32, |x, b| x << 1 | (band[b] - band[b + 1] > before[b] - before[b + 1]) as u32);
        steps.push(loud.then_some(word));
        before = band;
    }
    Print { start, steps }
}

/// The best stretch both share: where it starts in each, and its length, in steps.
fn shared(a: &[Option<u32>], b: &[Option<u32>]) -> Option<(usize, usize, usize)> {
    let mut best = (0i64, 0, 0, 0);
    for d in 1 - a.len() as i64..b.len() as i64 {
        let (mut i, mut j) = ((-d).max(0) as usize, d.max(0) as usize);
        let (mut sum, mut from) = (0i64, i);
        while i < a.len() && j < b.len() {
            // Unrelated sound differs in 16 of 32 bits on average, the same music in well under 10.
            sum += match (a[i], b[j]) {
                (Some(x), Some(y)) => 12 - (x ^ y).count_ones() as i64,
                _ => -1,
            };
            if sum <= 0 {
                (sum, from) = (0, i + 1);
            } else if sum > best.0 {
                best = (sum, from, (from as i64 + d) as usize, i + 1 - from);
            }
            i += 1;
            j += 1;
        }
    }
    let (sum, i, j, n) = best;
    let seconds = n as f64 * SECONDS;
    // A faint likeness over a long time is chance; a very long one is two copies of the same episode.
    (seconds >= SHORTEST && seconds <= LONGEST && sum as f64 / n as f64 >= 2.5).then_some((i, j, n))
}

/// Same, as times in each file.
fn shared_times(a: &Print, b: &Print) -> Option<((f64, f64), (f64, f64))> {
    let (i, j, n) = shared(&a.steps, &b.steps)?;
    let at = |p: &Print, i: usize| (p.start + i as f64 * SECONDS, p.start + (i + n) as f64 * SECONDS + (WINDOW - HOP) as f64 / RATE as f64 / 2.0);
    Some((at(a, i), at(b, j)))
}

unsafe extern "C" fn stopped(flag: *mut std::ffi::c_void) -> i32 {
    (*(flag as *const AtomicBool)).load(SeqCst) as i32
}

struct Episode {
    duration: f64,
    head: Print,
    tail: Print,
}

/// Everything FFmpeg needs to read one sound track, released together.
pub struct Reader {
    fmt: *mut ff::AVFormatContext,
    dec: *mut ff::AVCodecContext,
    swr: *mut ff::SwrContext,
    /// What `swr` was made for.
    kind: Option<crate::audio::Kind>,
    pkt: *mut ff::AVPacket,
    frame: *mut ff::AVFrame,
    stream: i32,
    base: f64,
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            ff::av_frame_free(&mut self.frame);
            ff::av_packet_free(&mut self.pkt);
            ff::swr_free(&mut self.swr);
            ff::avcodec_free_context(&mut self.dec);
            crate::disc::close(&mut self.fmt);
        }
    }
}

impl Reader {
    /// `track` is the number of a sound track; without one the main track is read.
    pub fn open(path: &Path, track: Option<i32>, stop: &Arc<AtomicBool>) -> Result<Self> {
        unsafe {
            let mut fmt = ff::avformat_alloc_context();
            (*fmt).interrupt_callback = ff::AVIOInterruptCB { callback: Some(stopped), opaque: Arc::as_ptr(stop) as *mut _ };
            crate::disc::open(&mut fmt, &path.to_string_lossy(), null_mut())?;
            let mut r = Self { fmt, dec: null_mut(), swr: null_mut(), kind: None, pkt: ff::av_packet_alloc(), frame: ff::av_frame_alloc(), stream: -1, base: 0.0 };
            if crate::disc::streams(fmt) < 0 {
                bail!("no streams");
            }
            r.stream = ff::av_find_best_stream(fmt, ff::AVMediaType::AVMEDIA_TYPE_AUDIO, track.unwrap_or(-1), -1, null_mut(), 0);
            if r.stream < 0 {
                bail!("no sound");
            }
            for i in 0..(*fmt).nb_streams as i32 {
                if i != r.stream {
                    (**(*fmt).streams.add(i as usize)).discard = ff::AVDiscard::AVDISCARD_ALL;
                }
            }
            if (*fmt).start_time != ff::AV_NOPTS_VALUE {
                r.base = (*fmt).start_time as f64 / 1e6;
            }
            let par = (**(*fmt).streams.add(r.stream as usize)).codecpar;
            let codec = ff::avcodec_find_decoder((*par).codec_id);
            if codec.is_null() {
                bail!("unknown sound format");
            }
            r.dec = ff::avcodec_alloc_context3(codec);
            ff::avcodec_parameters_to_context(r.dec, par);
            if ff::avcodec_open2(r.dec, codec, null_mut()) < 0 {
                bail!("cannot decode the sound");
            }
            Ok(r)
        }
    }

    /// Mono sound at RATE between two times, and the time it really starts at.
    fn read(&mut self, from: f64, to: f64, stop: &AtomicBool) -> Result<(Vec<f32>, f64)> {
        let (mut sound, mut start) = (vec![], from);
        self.hear(from, to, stop, |x, t| {
            sound.extend_from_slice(x);
            start = t;
        })?;
        Ok((sound, start))
    }

    /// The same in pieces, each handed to `take` with the time at which the first one starts, so that a long film
    /// need not be kept whole.
    pub fn hear(&mut self, from: f64, to: f64, stop: &AtomicBool, mut take: impl FnMut(&[f32], f64)) -> Result<()> {
        unsafe {
            if from > 0.0 {
                ff::av_seek_frame(self.fmt, -1, ((from + self.base) * 1e6) as i64, ff::AVSEEK_FLAG_BACKWARD as i32);
                ff::avcodec_flush_buffers(self.dec);
            }
            let tb = (**(*self.fmt).streams.add(self.stream as usize)).time_base;
            let (mut piece, mut heard): (Vec<f32>, usize) = (vec![], 0);
            let mut first = None;
            loop {
                if stop.load(SeqCst) {
                    bail!("cancelled");
                }
                let end = ff::av_read_frame(self.fmt, self.pkt) < 0;
                let mine = !end && (*self.pkt).stream_index == self.stream;
                if mine || end {
                    ff::avcodec_send_packet(self.dec, if end { null() } else { self.pkt });
                }
                ff::av_packet_unref(self.pkt);
                while (mine || end) && ff::avcodec_receive_frame(self.dec, self.frame) >= 0 {
                    let f = self.frame;
                    let t = (*f).best_effort_timestamp as f64 * tb.num as f64 / tb.den as f64 - self.base;
                    if t < from {
                        continue;
                    }
                    if t >= to {
                        return Ok(());
                    }
                    let start = *first.get_or_insert(t);
                    // Recordings go from surround to stereo in the middle.
                    let kind = crate::audio::kind(f);
                    if self.kind != Some(kind) {
                        self.kind = None;
                        ff::swr_free(&mut self.swr);
                        let mut mono: ff::AVChannelLayout = std::mem::zeroed();
                        ff::av_channel_layout_default(&mut mono, 1);
                        let fmt = std::mem::transmute::<i32, ff::AVSampleFormat>((*f).format);
                        ff::swr_alloc_set_opts2(&mut self.swr, &mono, ff::AVSampleFormat::AV_SAMPLE_FMT_FLT, RATE as i32, &(*f).ch_layout, fmt, (*f).sample_rate, 0, null_mut());
                        if self.swr.is_null() || ff::swr_init(self.swr) < 0 {
                            bail!("cannot convert the sound");
                        }
                        self.kind = Some(kind);
                    }
                    // Gaps in the track would shift everything after them.
                    let due = ((t - start) * RATE as f64) as usize;
                    piece.clear();
                    if due > heard + RATE / 2 && due < heard + RATE * 60 {
                        piece.resize(due - heard, 0.0);
                    }
                    let room = ff::swr_get_out_samples(self.swr, (*f).nb_samples).max(0) as usize;
                    let at = piece.len();
                    piece.resize(at + room, 0.0);
                    let mut out = piece.as_mut_ptr().add(at) as *mut u8;
                    let n = ff::swr_convert(self.swr, &mut out, room as i32, (*f).extended_data as *mut *const u8 as _, (*f).nb_samples);
                    piece.truncate(at + n.max(0) as usize);
                    heard += piece.len();
                    take(&piece, start);
                }
                if end {
                    return Ok(());
                }
            }
        }
    }
}

fn listen(path: &Path, stop: &Arc<AtomicBool>) -> Result<Episode> {
    let mut r = Reader::open(path, None, stop)?;
    let duration = unsafe { (*r.fmt).duration as f64 / 1e6 };
    if duration < 180.0 {
        bail!("too short");
    }
    let head = r.read(0.0, HEAD.min(duration * 0.5), stop)?;
    let tail = r.read((duration - TAIL).max(duration * 0.6), duration, stop)?;
    Ok(Episode { duration, head: fingerprint(&head.0, head.1), tail: fingerprint(&tail.0, tail.1) })
}

fn size(p: &Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| m.len())
}

type Known = HashMap<String, Marks>;

fn load(file: &Option<PathBuf>) -> Known {
    file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Marks for one episode, from memory or by comparing it with its neighbours.
fn find(path: &Path, file: &Option<PathBuf>, stop: &Arc<AtomicBool>) -> Result<Marks> {
    let key = |p: &Path| p.to_string_lossy().into_owned();
    if let Some(m) = load(file).get(&key(path)).filter(|m| m.size == size(path)) {
        return Ok(*m);
    }
    let list = episodes::all(path);
    let Some(me) = list.iter().position(|(p, _)| p == path) else { bail!("not an episode") };
    let season = list[me].1.season;
    // Nearest first, later ones before earlier so that the next episode is measured along the way.
    let mut near: Vec<usize> = (0..list.len()).filter(|i| *i != me && list[*i].1.season == season).collect();
    near.sort_by_key(|i| (i.abs_diff(me), *i < me));
    if near.is_empty() {
        bail!("no other episode of this season to compare with");
    }
    let mine = listen(path, stop)?;
    let mut marks = Marks { size: size(path), ..Default::default() };
    let mut found: Vec<(String, Marks)> = vec![];
    for i in near.into_iter().take(3) {
        let other = &list[i].0;
        let Ok(o) = listen(other, stop) else {
            if stop.load(SeqCst) {
                bail!("cancelled");
            }
            continue;
        };
        let mut theirs = Marks { size: size(other), ..Default::default() };
        if let Some((a, b)) = shared_times(&mine.head, &o.head) {
            marks.intro = marks.intro.or(Some(a));
            theirs.intro = Some(b);
        }
        // Music that runs to within a minute of the end is the closing credits.
        if let Some((a, b)) = shared_times(&mine.tail, &o.tail) {
            if mine.duration - a.1 < 60.0 && o.duration - b.1 < 60.0 {
                marks.credits = marks.credits.or(Some(a.0));
                theirs.credits = Some(b.0);
            }
        }
        found.push((key(other), theirs));
        if marks.intro.is_some() {
            break;
        }
    }
    if marks.intro.is_some() {
        if let Some(f) = file {
            let mut known = load(file);
            known.extend(found.into_iter().filter(|(_, m)| m.intro.is_some()));
            known.insert(key(path), marks);
            let temp = f.with_extension("tmp");
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            if serde_json::to_vec(&known).is_ok_and(|b| std::fs::write(&temp, b).is_ok()) {
                let _ = std::fs::rename(&temp, f);
            }
        }
    }
    Ok(marks)
}

/// A search running in the background. Dropping it stops the work.
pub struct Search {
    result: Receiver<Result<Marks>>,
    stop: Arc<AtomicBool>,
}

impl Search {
    /// Results are kept in `folder`, so every episode is only listened to once.
    pub fn start(path: &str, folder: Option<PathBuf>) -> Self {
        let (tx, result) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (p, s) = (PathBuf::from(path), stop.clone());
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let _ = tx.send(find(&p, &folder.map(|f| f.join("intros.json")), &s));
        });
        Self { result, stop }
    }

    pub fn poll(&self) -> Option<Marks> {
        self.result.try_recv().ok().and_then(|r| r.ok())
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

/// `--intros FILE`: what is found for every episode beside this one. Nothing is stored.
pub fn report(path: &str) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let list = episodes::all(Path::new(path));
    println!("{} episodes", list.len());
    for (p, e) in list.iter().take(8) {
        let t = std::time::Instant::now();
        let r = find(p, &None, &stop);
        println!("{}: {:?} in {:.1}s", e.label(), r.map(|m| (m.intro, m.credits)), t.elapsed().as_secs_f32());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Notes that change every quarter of a second, different for every seed.
    fn music(seed: u32, seconds: f64) -> Vec<f32> {
        let mut r = seed.wrapping_mul(2654435761).max(1);
        let mut next = move || {
            r ^= r << 13;
            r ^= r >> 17;
            r ^= r << 5;
            r as f32 / u32::MAX as f32
        };
        let mut out = vec![];
        while out.len() < (seconds * RATE as f64) as usize {
            let notes = [0; 4].map(|_| 300.0 + 1600.0 * next());
            let n = out.len();
            out.extend((0..RATE / 4).map(|i| notes.iter().map(|f| (std::f32::consts::TAU * f * (n + i) as f32 / RATE as f32).sin()).sum::<f32>() * 0.1));
        }
        out
    }

    fn episode(seed: u32, before: f64, intro: &[f32], volume: f32) -> Vec<f32> {
        let mut s = music(seed, before);
        s.truncate((before * RATE as f64) as usize);
        let noise = music(seed + 1000, intro.len() as f64 / RATE as f64);
        s.extend(intro.iter().zip(noise).map(|(a, n)| a * volume + n * 0.05));
        s.extend(music(seed + 2000, 90.0));
        s
    }

    #[test]
    fn finds_the_same_music_at_different_places() {
        let intro = music(7, 40.0);
        let (a, b) = (fingerprint(&episode(1, 12.3, &intro, 1.0), 0.0), fingerprint(&episode(2, 71.9, &intro, 0.5), 0.0));
        let (x, y) = shared_times(&a, &b).expect("the opening is shared");
        for (got, want) in [(x.0, 12.3), (x.1, 52.3), (y.0, 71.9), (y.1, 111.9)] {
            assert!((got - want).abs() < 0.8, "found {got:.2}, expected {want}");
        }
    }

    #[test]
    fn unrelated_silent_or_identical_sound_is_not_an_intro() {
        let (a, b) = (fingerprint(&music(1, 200.0), 0.0), fingerprint(&music(2, 200.0), 0.0));
        assert!(shared_times(&a, &b).is_none());
        let quiet = fingerprint(&vec![0.0; RATE * 60], 0.0);
        assert!(shared_times(&quiet, &quiet).is_none());
        assert!(shared_times(&a, &a).is_none(), "two copies of one episode");
        let short = music(9, 8.0);
        let (a, b) = (fingerprint(&episode(3, 20.0, &short, 1.0), 0.0), fingerprint(&episode(4, 40.0, &short, 1.0), 0.0));
        assert!(shared_times(&a, &b).is_none(), "a jingle is not an opening");
    }
}
