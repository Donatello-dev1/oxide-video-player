//! Short silent scenes for the cards of the first screen and single pictures for the time bar, decoded on the side without touching the player.
use crate::media::av_error;
use anyhow::{bail, Result};
use egui::{ColorImage, TextureHandle};
use ffmpeg_sys_next as ff;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Seconds of each scene.
const SCENE: f64 = 5.0;
const WIDTH: i32 = 480;

struct Pic {
    /// Seconds into the preview.
    at: f64,
    /// First of a scene. Finding it takes a moment, so the clock waits for it.
    cut: bool,
    image: ColorImage,
}

/// Where to look in a film watched up to `seen`: first where it was left, then earlier. Never anything not seen yet.
pub fn scenes(seen: f64, duration: f64) -> Vec<f64> {
    // Leave out the closing credits of finished films.
    let end = seen.min(duration * 0.9) - SCENE;
    if end < 60.0 {
        return vec![(end * 0.5).max(0.0)];
    }
    vec![end - 2.0, end * 0.25, end * 0.5, end * 0.75]
}

pub struct Preview {
    rx: Receiver<Pic>,
    stop: Arc<AtomicBool>,
    next: Option<Pic>,
    clock: Option<Instant>,
    shown: Option<(TextureHandle, Instant)>,
    over: bool,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

impl Preview {
    pub fn start(path: PathBuf, scenes: Vec<f64>) -> Self {
        let (tx, rx) = sync_channel(6);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            if let Err(e) = Film::open(&path, &flag).and_then(|mut f| f.run(&scenes, &flag, &tx)) {
                eprintln!("preview: {e}");
            }
        });
        Self { rx, stop, next: None, clock: None, shown: None, over: false }
    }

    /// The picture for now, and how far it has faded in.
    pub fn picture(&mut self, ctx: &egui::Context) -> Option<(TextureHandle, f32)> {
        loop {
            if self.next.is_none() {
                match self.rx.try_recv() {
                    Ok(p) => self.next = Some(p),
                    Err(e) => {
                        self.over |= e == TryRecvError::Disconnected;
                        break;
                    }
                }
            }
            let p = self.next.as_ref().unwrap();
            let now = Instant::now();
            if p.cut || self.clock.is_none() {
                self.clock = now.checked_sub(std::time::Duration::from_secs_f64(p.at)).or(Some(now));
            }
            if self.clock.is_some_and(|c| (now - c).as_secs_f64() < p.at) {
                break;
            }
            let p = self.next.take().unwrap();
            match &mut self.shown {
                Some((t, _)) => t.set(p.image, egui::TextureOptions::LINEAR),
                None => self.shown = Some((ctx.load_texture("preview", p.image, egui::TextureOptions::LINEAR), now)),
            }
        }
        let (t, since) = self.shown.as_ref()?;
        Some((t.clone(), (since.elapsed().as_secs_f32() / 0.3).min(1.0)))
    }

    /// Still needs drawing again and again.
    pub fn moving(&self) -> bool {
        !self.over
    }
}

/// What the time bar wants to see: a place in the film, or the end of the work.
#[derive(Default)]
struct Wish {
    place: Option<(i64, f64)>,
    quit: bool,
}

/// Pictures of any moment of the playing film, for the time bar.
pub struct Thumbs {
    pub path: String,
    wish: Arc<(Mutex<Wish>, Condvar)>,
    stop: Arc<AtomicBool>,
    rx: Receiver<(i64, bool, ColorImage)>,
    /// Newest last. The flag says whether it is the exact picture.
    kept: Vec<(i64, bool, TextureHandle)>,
    asked: Option<(i64, Instant)>,
    over: bool,
    /// Milliseconds until something was shown, and until the exact picture. For tests.
    pub took: [Vec<f32>; 2],
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        self.wish.0.lock().unwrap().quit = true;
        self.wish.1.notify_all();
    }
}

impl Thumbs {
    pub fn start(path: &str) -> Self {
        let (tx, rx) = sync_channel(4);
        let stop = Arc::new(AtomicBool::new(false));
        let wish: Arc<(Mutex<Wish>, Condvar)> = Default::default();
        let (flag, wanted, file) = (stop.clone(), wish.clone(), PathBuf::from(path));
        std::thread::spawn(move || {
            let mut film = match Film::open(&file, &flag) {
                Ok(f) => f,
                Err(e) => return eprintln!("time bar pictures: {e}"),
            };
            film.width = 320;
            loop {
                let (key, t) = {
                    let mut w = wanted.1.wait_while(wanted.0.lock().unwrap(), |w| w.place.is_none() && !w.quit).unwrap();
                    if w.quit {
                        return;
                    }
                    w.place.take().unwrap()
                };
                let newer = || {
                    let w = wanted.0.lock().unwrap();
                    w.quit || w.place.is_some()
                };
                if let Err(e) = film.still(t, newer, |exact, i| _ = tx.send((key, exact, i))) {
                    return eprintln!("time bar pictures: {e}");
                }
            }
        });
        Self { path: path.into(), wish, stop, rx, kept: vec![], asked: None, over: false, took: Default::default() }
    }

    /// The picture for moment `t`, and whether it really belongs there or is only the last one while that is found.
    pub fn picture(&mut self, ctx: &egui::Context, t: f64, duration: f64) -> Option<(TextureHandle, bool)> {
        let step = (duration / 600.0).clamp(1.0, 5.0);
        let key = (t / step).round() as i64;
        loop {
            match self.rx.try_recv() {
                Ok((k, exact, image)) => {
                    if let Some((_, since)) = self.asked.filter(|a| a.0 == k) {
                        self.took[exact as usize].push(since.elapsed().as_secs_f32() * 1000.0);
                    }
                    self.kept.retain(|x| x.0 != k);
                    self.kept.push((k, exact, ctx.load_texture("time", image, egui::TextureOptions::LINEAR)));
                    if self.kept.len() > 48 {
                        drop(self.kept.remove(0));
                    }
                }
                Err(e) => {
                    self.over |= e == TryRecvError::Disconnected;
                    break;
                }
            }
        }
        let here = self.kept.iter().find(|x| x.0 == key);
        if !here.is_some_and(|x| x.1) && self.asked.map(|a| a.0) != Some(key) {
            self.asked = Some((key, Instant::now()));
            self.wish.0.lock().unwrap().place = Some((key, (key as f64 * step).min(duration - 0.5).max(0.0)));
            self.wish.1.notify_all();
        }
        if !self.over && !here.is_some_and(|x| x.1) {
            ctx.request_repaint();
        }
        here.map(|x| (x.2.clone(), true)).or_else(|| self.kept.last().map(|x| (x.2.clone(), false)))
    }
}

/// Everything FFmpeg needs to read the pictures of one file, released together.
struct Film {
    fmt: *mut ff::AVFormatContext,
    dec: *mut ff::AVCodecContext,
    sws: *mut ff::SwsContext,
    pkt: *mut ff::AVPacket,
    frame: *mut ff::AVFrame,
    small: *mut ff::AVFrame,
    stream: i32,
    base: f64,
    width: i32,
    /// Just opened, and nothing read yet.
    fresh: bool,
    /// See `media::go_to`.
    whole: bool,
}

impl Drop for Film {
    fn drop(&mut self) {
        unsafe {
            ff::av_frame_free(&mut self.small);
            ff::av_frame_free(&mut self.frame);
            ff::av_packet_free(&mut self.pkt);
            ff::sws_freeContext(self.sws);
            ff::avcodec_free_context(&mut self.dec);
            crate::disc::close(&mut self.fmt);
        }
    }
}

unsafe extern "C" fn stopped(flag: *mut std::ffi::c_void) -> i32 {
    (*(flag as *const AtomicBool)).load(SeqCst) as i32
}

impl Film {
    fn open(path: &Path, stop: &Arc<AtomicBool>) -> Result<Self> {
        unsafe {
            let mut fmt = ff::avformat_alloc_context();
            (*fmt).interrupt_callback = ff::AVIOInterruptCB { callback: Some(stopped), opaque: Arc::as_ptr(stop) as *mut _ };
            crate::disc::open(&mut fmt, &path.to_string_lossy(), null_mut())?;
            let mut f = Self { fmt, dec: null_mut(), sws: ff::sws_alloc_context(), pkt: ff::av_packet_alloc(), frame: ff::av_frame_alloc(), small: ff::av_frame_alloc(), stream: -1, base: 0.0, width: WIDTH, fresh: true, whole: true };
            if crate::disc::streams(fmt) < 0 {
                bail!("no streams");
            }
            f.stream = ff::av_find_best_stream(fmt, ff::AVMediaType::AVMEDIA_TYPE_VIDEO, -1, -1, null_mut(), 0);
            if f.stream < 0 {
                bail!("no picture");
            }
            for i in 0..(*fmt).nb_streams as i32 {
                if i != f.stream {
                    (**(*fmt).streams.add(i as usize)).discard = ff::AVDiscard::AVDISCARD_ALL;
                }
            }
            if (*fmt).start_time != ff::AV_NOPTS_VALUE {
                f.base = (*fmt).start_time as f64 / 1e6;
            }
            let par = (**(*fmt).streams.add(f.stream as usize)).codecpar;
            let turned = ff::av_packet_side_data_get((*par).coded_side_data, (*par).nb_coded_side_data, ff::AVPacketSideDataType::AV_PKT_DATA_DISPLAYMATRIX);
            if !turned.is_null() && ff::av_display_rotation_get((*turned).data as *const i32).abs() > 1.0 {
                bail!("filmed sideways"); // the still picture is the right way up
            }
            let codec = ff::avcodec_find_decoder((*par).codec_id);
            if codec.is_null() {
                bail!("unknown picture format");
            }
            f.dec = ff::avcodec_alloc_context3(codec);
            ff::avcodec_parameters_to_context(f.dec, par);
            // A small picture hides the shortcut, and the rest of the computer stays free.
            (*f.dec).skip_loop_filter = ff::AVDiscard::AVDISCARD_NONREF;
            (*f.dec).thread_count = 4;
            if ff::avcodec_open2(f.dec, codec, null_mut()) < 0 {
                bail!("cannot decode the picture");
            }
            Ok(f)
        }
    }

    /// Plays the scenes round and round until nobody looks any more.
    fn run(&mut self, scenes: &[f64], stop: &AtomicBool, tx: &SyncSender<Pic>) -> Result<()> {
        let mut at = 0.0;
        loop {
            let before = at;
            for s in scenes {
                if !self.scene(*s, &mut at, stop, tx)? {
                    return Ok(());
                }
            }
            if at == before {
                bail!("no pictures found");
            }
        }
    }

    /// Returns false when the preview was closed.
    fn scene(&mut self, from: f64, at: &mut f64, stop: &AtomicBool, tx: &SyncSender<Pic>) -> Result<bool> {
        unsafe {
            ff::av_seek_frame(self.fmt, -1, ((from + self.base) * 1e6) as i64, ff::AVSEEK_FLAG_BACKWARD as i32);
            ff::avcodec_flush_buffers(self.dec);
            let tb = (**(*self.fmt).streams.add(self.stream as usize)).time_base;
            let begin = *at;
            let mut first = None;
            let mut last = f64::MIN;
            loop {
                if stop.load(SeqCst) {
                    return Ok(false);
                }
                let end = ff::av_read_frame(self.fmt, self.pkt) < 0;
                let mine = !end && (*self.pkt).stream_index == self.stream;
                if mine || end {
                    ff::avcodec_send_packet(self.dec, if end { null() } else { self.pkt });
                }
                ff::av_packet_unref(self.pkt);
                while (mine || end) && ff::avcodec_receive_frame(self.dec, self.frame) >= 0 {
                    let t = (*self.frame).best_effort_timestamp as f64 * tb.num as f64 / tb.den as f64;
                    let t0 = *first.get_or_insert(t);
                    if t - t0 >= SCENE {
                        *at = begin + SCENE;
                        return Ok(true);
                    }
                    if t - last < 1.0 / 31.0 {
                        continue; // thirty a second are enough
                    }
                    let cut = last == f64::MIN;
                    last = t;
                    *at = begin + (t - t0).max(0.0);
                    if tx.send(Pic { at: *at, cut, image: self.image()? }).is_err() {
                        return Ok(false);
                    }
                }
                if end {
                    return Ok(true);
                }
            }
        }
    }

    /// Sends the picture at `to`, and before it the nearest one that can be had at once. Gives up when `stale` says so.
    fn still(&mut self, to: f64, stale: impl Fn() -> bool, mut send: impl FnMut(bool, ColorImage)) -> Result<()> {
        unsafe {
            // A JPEG that was opened is read already, and gives nothing more after going back to its start.
            let mut ahead = vec![].into_iter();
            if !std::mem::take(&mut self.fresh) || to > 0.0 {
                ahead = crate::media::go_to(self.fmt, self.stream, to + self.base, &mut self.whole, &stale).unwrap_or_default().into_iter();
                ff::avcodec_flush_buffers(self.dec);
            }
            let tb = (**(*self.fmt).streams.add(self.stream as usize)).time_base;
            let base = self.base;
            let time = |ts: i64| ts as f64 * tb.num as f64 / tb.den as f64 - base;
            let mut quick = false;
            let mut held = false;
            loop {
                if stale() {
                    return Ok(());
                }
                let end = match ahead.next() {
                    Some(p) => {
                        ff::av_packet_move_ref(self.pkt, p.0);
                        false
                    }
                    None => ff::av_read_frame(self.fmt, self.pkt) < 0,
                };
                let mine = !end && (*self.pkt).stream_index == self.stream;
                if mine || end {
                    // On the way there only pictures that others are built from are needed.
                    let far = mine && (*self.pkt).pts != ff::AV_NOPTS_VALUE && time((*self.pkt).pts) < to - 0.5;
                    (*self.dec).skip_frame = if far { ff::AVDiscard::AVDISCARD_NONREF } else { ff::AVDiscard::AVDISCARD_DEFAULT };
                    ff::avcodec_send_packet(self.dec, if end { null() } else { self.pkt });
                }
                ff::av_packet_unref(self.pkt);
                while (mine || end) && ff::avcodec_receive_frame(self.dec, self.frame) >= 0 {
                    let t = time((*self.frame).best_effort_timestamp);
                    if t >= to - 0.03 {
                        send(true, self.image()?);
                        return Ok(());
                    }
                    if !quick {
                        quick = true;
                        send(false, self.image()?);
                    }
                    held = true;
                }
                if end {
                    // Past the last picture. What was shown for it is the best there is.
                    if held && !(*self.small).data[0].is_null() {
                        send(true, self.copy());
                    }
                    return Ok(());
                }
            }
        }
    }

    unsafe fn image(&mut self) -> Result<ColorImage> {
        let f = self.frame;
        let sar = crate::media::pixel((**(*self.fmt).streams.add(self.stream as usize)).sample_aspect_ratio, (*f).sample_aspect_ratio);
        let aspect = ((*f).width as f64 * sar / (*f).height.max(1) as f64).clamp(0.2, 5.0);
        let high = (self.width as f64 / aspect).round() as i32;
        if (*self.small).data[0].is_null() || (*self.small).height != high {
            ff::av_frame_unref(self.small);
            (*self.small).width = self.width;
            (*self.small).height = high;
            (*self.small).format = ff::AVPixelFormat::AV_PIX_FMT_RGBA as i32;
            if ff::av_frame_get_buffer(self.small, 0) < 0 {
                bail!("no memory for the preview");
            }
        }
        let e = ff::sws_scale_frame(self.sws, self.small, f);
        if e < 0 {
            bail!("{}", av_error(e));
        }
        Ok(self.copy())
    }

    unsafe fn copy(&self) -> ColorImage {
        let (w, h) = ((*self.small).width as usize, (*self.small).height as usize);
        let stride = (*self.small).linesize[0] as usize;
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = std::slice::from_raw_parts((*self.small).data[0].add(y * stride), w * 4);
            px.extend(row.chunks_exact(4).map(|c| egui::Color32::from_rgb(c[0], c[1], c[2])));
        }
        ColorImage::new([w, h], px)
    }
}

/// The best looking of the pictures at `places`, given as shares of the film. Also reads picture files.
pub fn best_picture(path: &Path, width: i32, places: &[f64]) -> Result<ColorImage> {
    let stop = Arc::new(AtomicBool::new(false));
    let mut film = Film::open(path, &stop)?;
    film.width = width;
    let length = unsafe { (*film.fmt).duration.max(0) as f64 / 1e6 };
    let mut best: Option<(f32, ColorImage)> = None;
    for p in places {
        // The nearest picture that can be had at once will do.
        let got = std::cell::Cell::new(false);
        film.still(length * p, || got.get(), |_, i| {
            got.set(true);
            let s = looks(&i);
            if best.as_ref().is_none_or(|b| s > b.0) {
                best = Some((s, i));
            }
        })?;
    }
    best.map(|b| b.1).ok_or_else(|| anyhow::anyhow!("no pictures found"))
}

/// The picture at the first of the places, unless there is little to see in it; then the best of them.
pub fn telling_picture(path: &Path, width: i32, places: &[f64]) -> Result<ColorImage> {
    let first = best_picture(path, width, &places[..1])?;
    if looks(&first) > 42.0 { Ok(first) } else { best_picture(path, width, places) }
}

/// Pictures at `places`, given as shares of the film, one after another until `stop` is set.
pub fn shots(path: &Path, width: i32, places: &[f64], stop: &Arc<AtomicBool>, mut send: impl FnMut(usize, ColorImage)) -> Result<()> {
    let mut film = Film::open(path, stop)?;
    film.width = width;
    let length = unsafe { (*film.fmt).duration.max(0) as f64 / 1e6 };
    for (n, p) in places.iter().enumerate() {
        let got = std::cell::Cell::new(false);
        film.still(length * p, || got.get() || stop.load(SeqCst), |_, i| {
            if !got.replace(true) {
                send(n, i);
            }
        })?;
    }
    Ok(())
}

/// Higher for bright, colourful pictures with something in them than for fades, night and lettering.
fn looks(i: &ColorImage) -> f32 {
    let px: Vec<[f32; 3]> = i.pixels.iter().step_by(37).map(|p| [p.r() as f32, p.g() as f32, p.b() as f32]).collect();
    let n = px.len().max(1) as f32;
    let light = |p: &[f32; 3]| 0.3 * p[0] + 0.59 * p[1] + 0.11 * p[2];
    let mean = px.iter().map(light).sum::<f32>() / n;
    let spread = (px.iter().map(|p| (light(p) - mean).powi(2)).sum::<f32>() / n).sqrt();
    let colour = px.iter().map(|p| p.iter().fold(0.0f32, |a, b| a.max(*b)) - p.iter().fold(255.0f32, |a, b| a.min(*b))).sum::<f32>() / n;
    spread + colour * 0.6 - (70.0 - mean).max(0.0) - (mean - 200.0).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_files_are_read() {
        for f in ["docs/images/upscaling.jpg", "docs/images/library.jpg"] {
            let i = best_picture(&Path::new(env!("CARGO_MANIFEST_DIR")).join(f), 320, &[0.0]).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(i.size[0] == 320 && i.size[1] > 60 && looks(&i) > 1.0, "{f}: {:?}", i.size);
        }
    }

    #[test]
    fn scenes_never_show_what_was_not_seen() {
        for (seen, duration) in [(3000.0, 3000.0), (790.0, 1348.0), (70.0, 1348.0), (31.0, 1348.0), (3.0, 20.0)] {
            let s = scenes(seen, duration);
            assert!(!s.is_empty());
            for t in s {
                assert!(t >= 0.0 && (t + SCENE <= seen || t == 0.0), "{t} of {seen}");
            }
        }
    }
}
