//! Cuts a part out of a film and writes it as an MP4 that every phone and website can play: H.264, AAC, ordinary
//! colours, at most 1080 lines. Subtitles are drawn into it the way the player shows them.
use crate::draw::{Canvas, Painter, SubtitleText};
use crate::gpu::Gpu;
use crate::media::{av_error, pixel};
use crate::subs::SubItem;
use crate::subtrack::{Style, Timing};
use anyhow::{bail, Result};
use ffmpeg_sys_next as ff;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// What is to be seen of the subtitles.
pub struct Lines {
    pub items: [Arc<Vec<SubItem>>; 2],
    pub timing: [Timing; 2],
    pub style: Style,
    pub effects: bool,
}

pub struct Order {
    pub film: PathBuf,
    pub from: f64,
    pub to: f64,
    /// Stream of the sound that is being heard.
    pub audio: Option<i32>,
    pub lines: Option<Lines>,
    pub out: PathBuf,
    /// For a television: in pieces with a list, not further ahead than needed of the milliseconds it has seen.
    pub tv: Option<Arc<AtomicU64>>,
}

/// Seconds in one piece, and how far the work runs ahead.
pub const PIECE: f64 = 4.0;
const AHEAD: f64 = 90.0;
/// Seconds by which the sound of a moment may lie behind its pictures in the file.
const LATE: f64 = 30.0;

/// Work on a clip, on a thread of its own.
pub struct Job {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicU32>,
    rx: Receiver<Result<PathBuf>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

impl Job {
    pub fn start(o: Order) -> Self {
        let (stop, done): (Arc<AtomicBool>, Arc<AtomicU32>) = Default::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let (s, d) = (stop.clone(), done.clone());
        std::thread::spawn(move || _ = tx.send(write(&o, &s, &d)));
        Self { stop, done, rx }
    }

    /// Ends the work and waits until its unfinished file is gone, for when the player quits.
    pub fn abandon(self) {
        self.stop.store(true, SeqCst);
        let _ = self.rx.recv_timeout(std::time::Duration::from_secs(3));
    }

    /// From 0 to 1.
    pub fn progress(&self) -> f32 {
        self.done.load(SeqCst) as f32 / 1000.0
    }

    pub fn result(&self) -> Option<Result<PathBuf>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!("the work ended early"))),
        }
    }
}

/// Windows' folder for videos.
pub fn folder() -> PathBuf {
    crate::name::videos()
}

/// A name that is still free, such as "Moonfield S01E01 12.05.mp4".
pub fn name(dir: &Path, film: &Path, from: f64) -> PathBuf {
    let title = crate::history::group(film).1;
    let title = match crate::episodes::of(film) {
        Some(e) if e.season > 0 => format!("{title} S{:02}E{:02}", e.season, e.number),
        Some(e) => format!("{title} E{:02}", e.number),
        None => title,
    };
    let title: String = title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).take(120).collect();
    let base = format!("{} {}", title.split_whitespace().collect::<Vec<_>>().join(" "), crate::player::clock_text(from).replace(':', "."));
    (1..).map(|n| dir.join(if n == 1 { format!("{base}.mp4") } else { format!("{base} ({n}).mp4") })).find(|p| !p.exists()).unwrap()
}

fn check(e: i32, what: &str) -> Result<()> {
    if e < 0 { bail!("{what}: {}", av_error(e)) } else { Ok(()) }
}

/// A chain of FFmpeg's filters with one way in and one way out.
struct Chain {
    g: *mut ff::AVFilterGraph,
    src: *mut ff::AVFilterContext,
    sink: *mut ff::AVFilterContext,
}

impl Drop for Chain {
    fn drop(&mut self) {
        unsafe { ff::avfilter_graph_free(&mut self.g) }
    }
}

impl Chain {
    /// `text`: the filters, with "in" and "out" as the names of both ends.
    unsafe fn new(text: &str) -> Result<Self> {
        let mut c = Self { g: ff::avfilter_graph_alloc(), src: null_mut(), sink: null_mut() };
        let (mut i, mut o) = (null_mut(), null_mut());
        let t = CString::new(text)?;
        check(ff::avfilter_graph_parse2(c.g, t.as_ptr(), &mut i, &mut o), "filters")?;
        check(ff::avfilter_graph_config(c.g, null_mut()), "filters")?;
        let find = |g, kind: &str| CString::new(format!("{kind}@{}", if kind.ends_with("sink") { "out" } else { "in" })).map(|n| ff::avfilter_graph_get_filter(g, n.as_ptr()));
        let sound = text.starts_with('a');
        c.src = find(c.g, if sound { "abuffer" } else { "buffer" })?;
        c.sink = find(c.g, if sound { "abuffersink" } else { "buffersink" })?;
        if c.src.is_null() || c.sink.is_null() {
            bail!("filters without ends");
        }
        Ok(c)
    }

    /// A null frame tells that nothing more comes.
    unsafe fn put(&self, f: *mut ff::AVFrame) -> Result<()> {
        check(ff::av_buffersrc_add_frame_flags(self.src, f, ff::AV_BUFFERSRC_FLAG_KEEP_REF as i32), "filter")
    }

    unsafe fn get(&self, f: *mut ff::AVFrame) -> bool {
        ff::av_frame_unref(f);
        ff::av_buffersink_get_frame(self.sink, f) >= 0
    }
}

/// Everything of FFmpeg's that must be released, whatever happens.
struct Work {
    input: *mut ff::AVFormatContext,
    out: *mut ff::AVFormatContext,
    codecs: Vec<*mut ff::AVCodecContext>,
    frames: Vec<*mut ff::AVFrame>,
    packets: Vec<*mut ff::AVPacket>,
}

impl Drop for Work {
    fn drop(&mut self) {
        unsafe {
            self.frames.iter_mut().for_each(|f| ff::av_frame_free(f));
            self.packets.iter_mut().for_each(|p| ff::av_packet_free(p));
            self.codecs.iter_mut().for_each(|c| ff::avcodec_free_context(c));
            crate::disc::close(&mut self.input);
            if !self.out.is_null() {
                if !(*self.out).pb.is_null() {
                    ff::avio_closep(&mut (*self.out).pb);
                }
                ff::avformat_free_context(self.out);
            }
        }
    }
}

impl Work {
    unsafe fn frame(&mut self) -> *mut ff::AVFrame {
        let f = ff::av_frame_alloc();
        self.frames.push(f);
        f
    }

    unsafe fn packet(&mut self) -> *mut ff::AVPacket {
        let p = ff::av_packet_alloc();
        self.packets.push(p);
        p
    }

    unsafe fn decoder(&mut self, st: *mut ff::AVStream) -> Result<*mut ff::AVCodecContext> {
        let codec = ff::avcodec_find_decoder((*(*st).codecpar).codec_id);
        if codec.is_null() {
            bail!("unknown format");
        }
        let c = ff::avcodec_alloc_context3(codec);
        self.codecs.push(c);
        ff::avcodec_parameters_to_context(c, (*st).codecpar);
        (*c).pkt_timebase = (*st).time_base;
        if (*c).codec_type == ff::AVMediaType::AVMEDIA_TYPE_VIDEO {
            (*c).thread_count = std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32;
        }
        check(ff::avcodec_open2(c, codec, null_mut()), "decoder")?;
        Ok(c)
    }

    /// Hands over what the encoder has made, for stream `n` of the file.
    unsafe fn store(&self, enc: *mut ff::AVCodecContext, p: *mut ff::AVPacket, n: i32) -> Result<()> {
        while ff::avcodec_receive_packet(enc, p) >= 0 {
            let st = *(*self.out).streams.add(n as usize);
            ff::av_packet_rescale_ts(p, (*enc).time_base, (*st).time_base);
            (*p).stream_index = n;
            check(ff::av_interleaved_write_frame(self.out, p), "writing")?;
        }
        Ok(())
    }
}

const Q90: ff::AVRational = ff::AVRational { num: 1, den: 90000 };
const RATE: i32 = 48000;

/// The graphics card's encoder if there is one, else the processor's.
unsafe fn encoder(w: &mut Work, size: (i32, i32), rate: ff::AVRational, header: bool, pieces: bool) -> Result<(*mut ff::AVCodecContext, bool)> {
    let bits = (size.0 as i64 * size.1 as i64 * 5).clamp(2_000_000, 12_000_000);
    let ways: [(&std::ffi::CStr, &[(&std::ffi::CStr, &std::ffi::CStr)], bool); 5] = [
        (c"h264_nvenc", &[(c"preset", c"p5"), (c"rc", c"vbr"), (c"cq", c"20"), (c"spatial-aq", c"1"), (c"profile", c"high")], true),
        (c"h264_amf", &[(c"quality", c"quality")], false),
        (c"h264_qsv", &[], false),
        (c"h264_mf", &[], false),
        (c"libopenh264", &[], false),
    ];
    for (name, options, free) in ways {
        let codec = ff::avcodec_find_encoder_by_name(name.as_ptr());
        if codec.is_null() {
            continue;
        }
        let planar = name == c"libopenh264";
        let mut c = ff::avcodec_alloc_context3(codec);
        ((*c).width, (*c).height, (*c).time_base, (*c).framerate) = (size.0, size.1, Q90, rate);
        (*c).pix_fmt = if planar { ff::AVPixelFormat::AV_PIX_FMT_YUV420P } else { ff::AVPixelFormat::AV_PIX_FMT_NV12 };
        (*c).sample_aspect_ratio = ff::AVRational { num: 1, den: 1 };
        (*c).color_range = ff::AVColorRange::AVCOL_RANGE_MPEG;
        (*c).colorspace = ff::AVColorSpace::AVCOL_SPC_BT709;
        (*c).color_primaries = ff::AVColorPrimaries::AVCOL_PRI_BT709;
        (*c).color_trc = ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        (*c).gop_size = (rate.num / rate.den.max(1)).clamp(10, 120) * 2;
        if pieces {
            // Every piece begins with a whole picture.
            (*c).gop_size = (PIECE * rate.num as f64 / rate.den.max(1) as f64).ceil() as i32;
        }
        (*c).bit_rate = if free { 0 } else { bits };
        (*c).rc_max_rate = if free { bits * 3 } else { 0 };
        (*c).rc_buffer_size = if free { (bits * 6) as i32 } else { 0 };
        if header {
            (*c).flags |= ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        }
        for (k, v) in options {
            ff::av_opt_set((*c).priv_data, k.as_ptr(), v.as_ptr(), 0);
        }
        if ff::avcodec_open2(c, codec, null_mut()) >= 0 {
            w.codecs.push(c);
            return Ok((c, planar));
        }
        ff::avcodec_free_context(&mut c);
    }
    bail!("no H.264 encoder works on this computer")
}

/// Draws subtitles onto pictures, with a graphics device of its own.
struct Pen<'a> {
    lines: &'a Lines,
    gpu: Gpu,
    painter: Painter,
    text: SubtitleText,
    canvas: Canvas,
    signs: Option<crate::signs::Direct>,
}

impl<'a> Pen<'a> {
    fn new(lines: &'a Lines, film: &Path, size: (u32, u32)) -> Result<Self> {
        let gpu = Gpu::new()?;
        let painter = Painter::new(&gpu)?;
        let canvas = Canvas::new(&gpu, size)?;
        let signs = if lines.effects { crate::signs::Direct::new(&lines.items[0], film, size).map_err(|e| eprintln!("clip: {e}")).ok().flatten() } else { None };
        Ok(Self { lines, gpu, painter, text: SubtitleText::new()?, canvas, signs })
    }

    /// `px`: rows of BGRA.
    fn draw(&mut self, t: f64, px: &mut [u8], stride: usize) -> Result<()> {
        let at = [0, 1].map(|i| self.lines.timing[i].in_file(t));
        let due = |i: usize| -> Vec<SubItem> {
            let v = &self.lines.items[i];
            let mut v: Vec<SubItem> = v[..v.partition_point(|x| x.start <= at[i])].iter().rev().take(crate::subtrack::BACK).filter(|x| at[i] < x.end).cloned().collect();
            v.reverse();
            v
        };
        let (mut main, second) = (due(0), due(1));
        if main.is_empty() && second.is_empty() {
            return Ok(());
        }
        let sign = match &mut self.signs {
            Some(s) => {
                let p = s.draw(at[0])?;
                main.retain(|i| i.sign.is_none());
                p
            }
            None => None,
        };
        self.canvas.clear(&self.gpu, [0.0; 4]);
        let (w, h) = self.canvas.size;
        let whole = (0.0, 0.0, w as f32, h as f32);
        if let Some(p) = sign {
            let p = Arc::new(p);
            let t = self.text.sign(&self.gpu, &p)?;
            self.painter.quad(&self.gpu, &self.canvas, &t, (p.x as f32, p.y as f32, p.w as f32, p.h as f32))?;
        }
        self.text.lay(&mut self.painter, &self.gpu, &self.canvas, [&main, &second], at, &self.lines.style, whole, whole)?;
        let (_, _, bpp, over) = self.gpu.read_back(self.canvas.picture())?;
        for (row, over) in px.chunks_mut(stride).zip(over.chunks_exact(w as usize * bpp)) {
            for (p, o) in row.chunks_exact_mut(4).zip(over.chunks_exact(4)) {
                if o[3] == 255 {
                    p[..3].copy_from_slice(&o[..3]);
                } else if o[3] > 0 {
                    for c in 0..3 {
                        p[c] = (o[c] as u32 + p[c] as u32 * (255 - o[3] as u32) / 255).min(255) as u8;
                    }
                }
            }
        }
        Ok(())
    }
}

/// HDR pictures for an ordinary screen, as the player shows them there (shaders/light.hlsl).
struct Tone {
    to_light: Vec<f32>,
    to_code: Vec<u8>,
    hlg: bool,
}

impl Tone {
    fn new(hlg: bool) -> Self {
        let pq = |e: f32| {
            let p = e.powf(1.0 / 78.84375);
            ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.159_301_76) * 10000.0
        };
        let scene = |e: f32| if e <= 0.5 { e * e / 3.0 } else { (((e - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0 };
        Self {
            to_light: (0..4096).map(|i| i as f32 / 4095.0).map(|e| if hlg { scene(e) } else { pq(e) / 203.0 }).collect(),
            to_code: (0..4096).map(|i| ((i as f32 / 4095.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8).collect(),
            hlg,
        }
    }

    /// 16-bit RGBA in, BGRA out.
    fn run(&self, from: &[u16], to: &mut [u8]) {
        const KNEE: f32 = 0.6;
        const PEAK: f32 = 1000.0 / 203.0;
        for (p, o) in from.chunks_exact(4).zip(to.chunks_exact_mut(4)) {
            let mut l = [0, 1, 2].map(|c| self.to_light[(p[c] >> 4) as usize]);
            if self.hlg {
                let y = (0.2627 * l[0] + 0.6780 * l[1] + 0.0593 * l[2]).max(1e-6);
                l = l.map(|v| v * 1000.0 / 203.0 * y.powf(0.2));
            }
            let c = [
                1.6605 * l[0] - 0.5876 * l[1] - 0.0728 * l[2],
                -0.1246 * l[0] + 1.1329 * l[1] - 0.0083 * l[2],
                -0.0182 * l[0] - 0.1006 * l[1] + 1.1187 * l[2],
            ]
            .map(|v| v.max(0.0));
            let m = c[0].max(c[1]).max(c[2]).max(1e-6);
            let over = (m - KNEE).max(0.0) / (1.0 - KNEE);
            let top = (PEAK - KNEE) / (1.0 - KNEE);
            let k = (m.min(KNEE) + (1.0 - KNEE) * over * (1.0 + over / (top * top)) / (1.0 + over)) / m;
            let code = |v: f32| self.to_code[((v * k).clamp(0.0, 1.0) * 4095.0) as usize];
            o.copy_from_slice(&[code(c[2]), code(c[1]), code(c[0]), 255]);
        }
    }
}

fn even(v: f64) -> i32 {
    ((v / 2.0).round() as i32 * 2).max(16)
}

fn write(o: &Order, stop: &AtomicBool, done: &AtomicU32) -> Result<PathBuf> {
    if let Some(d) = o.out.parent() {
        std::fs::create_dir_all(d)?;
    }
    if o.tv.is_some() {
        unsafe { cut(o, &o.out, stop, done) }?;
        return Ok(o.out.clone());
    }
    let part = o.out.with_extension("part");
    let r = unsafe { cut(o, &part, stop, done) };
    if let Err(e) = r {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &o.out)?;
    done.store(1000, SeqCst);
    Ok(o.out.clone())
}

unsafe fn cut(o: &Order, part: &Path, stop: &AtomicBool, done: &AtomicU32) -> Result<()> {
    use ff::AVMediaType::*;
    let mut w = Work { input: null_mut(), out: null_mut(), codecs: vec![], frames: vec![], packets: vec![] };
    crate::disc::open(&mut w.input, &o.film.to_string_lossy(), null_mut())?;
    check(crate::disc::streams(w.input), "reading the film")?;
    let base = if (*w.input).start_time != ff::AV_NOPTS_VALUE { (*w.input).start_time as f64 / 1e6 } else { 0.0 };
    let (from, to, long) = (o.from, o.to, o.to - o.from);
    let vi = ff::av_find_best_stream(w.input, AVMEDIA_TYPE_VIDEO, -1, -1, null_mut(), 0);
    if vi < 0 {
        bail!("there is no picture in this file");
    }
    let ai = o.audio.filter(|i| *i >= 0 && *i < (*w.input).nb_streams as i32).unwrap_or(-1);
    for i in 0..(*w.input).nb_streams as i32 {
        if i != vi && i != ai {
            (**(*w.input).streams.add(i as usize)).discard = ff::AVDiscard::AVDISCARD_ALL;
        }
    }
    let vs = *(*w.input).streams.add(vi as usize);
    let vdec = w.decoder(vs)?;
    let adec = if ai >= 0 { w.decoder(*(*w.input).streams.add(ai as usize)).ok() } else { None };

    // Size: square pixels, upright, at most 1920 by 1080 or the other way round.
    let par = (*vs).codecpar;
    let sd = ff::av_packet_side_data_get((*par).coded_side_data, (*par).nb_coded_side_data, ff::AVPacketSideDataType::AV_PKT_DATA_DISPLAYMATRIX);
    let turn = if sd.is_null() { 0.0 } else { ff::av_display_rotation_get((*sd).data as *const i32) };
    let turn = if turn.is_finite() { ((-turn / 90.0).round() as i32).rem_euclid(4) } else { 0 };
    let (mut wide, mut high) = ((*par).width as f64 * pixel((*vs).sample_aspect_ratio, (*par).sample_aspect_ratio), (*par).height as f64);
    if turn % 2 == 1 {
        (wide, high) = (high, wide);
    }
    let k = (1920.0 / wide.max(high)).min(1080.0 / wide.min(high)).min(1.0);
    let size = (even(wide * k), even(high * k));
    let mut rate = (*vs).avg_frame_rate;
    if rate.num <= 0 || rate.den <= 0 {
        rate = ff::AVRational { num: 25, den: 1 };
    }

    // The file.
    let name = CString::new(part.to_string_lossy().as_bytes())?;
    check(ff::avformat_alloc_output_context2(&mut w.out, null(), if o.tv.is_some() { c"hls" } else { c"mp4" }.as_ptr(), name.as_ptr()), "the new file")?;
    let header = (*(*w.out).oformat).flags & ff::AVFMT_GLOBALHEADER as i32 != 0;
    let (venc, planar) = encoder(&mut w, size, rate, header, o.tv.is_some())?;
    let aenc = match adec {
        Some(_) => {
            let codec = ff::avcodec_find_encoder(ff::AVCodecID::AV_CODEC_ID_AAC);
            let c = ff::avcodec_alloc_context3(codec);
            w.codecs.push(c);
            ((*c).sample_rate, (*c).bit_rate, (*c).time_base) = (RATE, 192_000, ff::AVRational { num: 1, den: RATE });
            (*c).sample_fmt = ff::AVSampleFormat::AV_SAMPLE_FMT_FLTP;
            ff::av_channel_layout_default(&mut (*c).ch_layout, 2);
            if header {
                (*c).flags |= ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            }
            check(ff::avcodec_open2(c, codec, null_mut()), "sound encoder")?;
            Some(c)
        }
        None => None,
    };
    for e in [Some(venc), aenc].into_iter().flatten() {
        let st = ff::avformat_new_stream(w.out, null());
        (*st).time_base = (*e).time_base;
        check(ff::avcodec_parameters_from_context((*st).codecpar, e), "stream")?;
    }
    (*(**(*w.out).streams).codecpar).codec_tag = 0;
    let mut options = null_mut();
    if o.tv.is_some() {
        let pieces = CString::new(part.with_file_name("s%05d.ts").to_string_lossy().as_bytes())?;
        for (k, v) in [(c"hls_time", c"4"), (c"hls_list_size", c"0"), (c"hls_playlist_type", c"event"), (c"hls_flags", c"independent_segments+temp_file"), (c"hls_segment_filename", &*pieces)] {
            ff::av_dict_set(&mut options, k.as_ptr(), v.as_ptr(), 0);
        }
    } else {
        check(ff::avio_open(&mut (*w.out).pb, name.as_ptr(), ff::AVIO_FLAG_WRITE as i32), "creating the file")?;
        ff::av_dict_set(&mut options, c"movflags".as_ptr(), c"+faststart".as_ptr(), 0);
    }
    let e = ff::avformat_write_header(w.out, &mut options);
    ff::av_dict_free(&mut options);
    check(e, "beginning the file")?;

    let (raw, pic, yuv, snd) = (w.frame(), w.frame(), w.frame(), w.frame());
    let (pkt, made) = (w.packet(), w.packet());
    let mut pen = match &o.lines {
        Some(l) => Some(Pen::new(l, &o.film, (size.0 as u32, size.1 as u32))?),
        None => None,
    };
    // Recordings change the size and shape of the picture and the channels of the sound in the middle: then what they
    // go through first is made anew.
    let mut vin = None;
    let mut combed = false;
    let mut tone: Option<Tone> = None;
    let vout = Chain::new(&format!(
        "buffer@in=video_size={}x{}:pix_fmt=bgra:time_base=1/90000:pixel_aspect=1/1:colorspace=gbr:range=pc,scale=out_color_matrix=bt709:out_range=limited:flags=accurate_rnd+full_chroma_int,format={},buffersink@out",
        size.0, size.1, if planar { "yuv420p" } else { "nv12" }
    ))?;
    let mut ain = None;
    let mut aout: Option<Chain> = None;
    let mut last = -1i64;

    let mut ahead = crate::media::go_to(w.input, vi, from + base, &mut true, || stop.load(SeqCst)).unwrap_or_default().into_iter();
    let seconds = |ts: i64, tb: ff::AVRational| ts as f64 * tb.num as f64 / tb.den as f64 - base;
    let (mut v_over, mut a_over) = (false, adec.is_none());
    while !(v_over && a_over) {
        if stop.load(SeqCst) {
            bail!("stopped");
        }
        if o.tv.as_ref().is_some_and(|at| last as f64 / 90000.0 > at.load(SeqCst) as f64 / 1000.0 + AHEAD) {
            std::thread::sleep(std::time::Duration::from_millis(40));
            continue;
        }
        let end = match ahead.next() {
            Some(p) => {
                ff::av_packet_move_ref(pkt, p.0);
                false
            }
            None => ff::av_read_frame(w.input, pkt) < 0,
        };
        let of = if end { -1 } else { (*pkt).stream_index };
        // Where the sound of a film ends earlier than the clip, there is no need to look for more of it in all the rest.
        let end = end || v_over && of == vi && seconds((*pkt).dts, (*vs).time_base) > to + LATE;

        if !v_over && (end || of == vi) {
            ff::avcodec_send_packet(vdec, if end { null() } else { pkt });
            while !v_over && ff::avcodec_receive_frame(vdec, raw) >= 0 {
                let t = seconds((*raw).best_effort_timestamp, (*vs).time_base);
                if t >= to - 0.001 {
                    v_over = true;
                    break;
                }
                if t < from - 0.5 / (rate.num as f64 / rate.den as f64) {
                    continue;
                }
                combed |= (*raw).flags & ff::AV_FRAME_FLAG_INTERLACED as i32 != 0;
                let trc = (*raw).color_trc;
                let shape = (*raw).width as f64 * pixel((*vs).sample_aspect_ratio, (*raw).sample_aspect_ratio) / (*raw).height.max(1) as f64;
                let kind = ((*raw).width, (*raw).height, (*raw).format, combed, trc as i32, shape);
                (*raw).pts = (*raw).best_effort_timestamp;
                (*raw).chroma_location = ff::AVChromaLocation::AVCHROMA_LOC_UNSPECIFIED; // said by some pictures only
                let mut chains = vec![];
                if vin.as_ref().is_none_or(|v: &(_, Chain)| v.0 != kind) {
                    if let Some((_, old)) = vin.take() {
                        old.put(null_mut())?; // what is still in there comes first
                        chains.push((old, tone.take()));
                    }
                    let hlg = trc == ff::AVColorTransferCharacteristic::AVCOL_TRC_ARIB_STD_B67;
                    if hlg || trc == ff::AVColorTransferCharacteristic::AVCOL_TRC_SMPTE2084 {
                        tone = Some(Tone::new(hlg));
                    }
                    vin = Some((kind, Chain::new(&incoming(raw, (*vs).time_base, turn, size, shape, combed, tone.is_some()))?));
                }
                let now = &vin.as_ref().unwrap().1;
                now.put(raw)?;
                for (chain, tone) in chains.iter().map(|c| (&c.0, &c.1)).chain([(now, &tone)]) {
                    while chain.get(pic) {
                        let t = seconds((*pic).pts, ff::av_buffersink_get_time_base(chain.sink));
                        finish_picture(pic, t, from, size, tone, &mut pen, &vout, &mut last)?;
                        encode(&w, &vout, venc, yuv, made)?;
                        done.store((((t - from) / long).clamp(0.0, 1.0) * 990.0) as u32, SeqCst);
                    }
                }
            }
            v_over |= end;
            if v_over {
                ff::avcodec_send_frame(venc, null());
                w.store(venc, made, 0)?;
            }
        }
        if let (Some(dec), Some(enc), false) = (adec, aenc, a_over) {
            if end || of == ai {
                let tb = (**(*w.input).streams.add(ai as usize)).time_base;
                ff::avcodec_send_packet(dec, if end { null() } else { pkt });
                while !a_over && ff::avcodec_receive_frame(dec, raw) >= 0 {
                    let t = if (*raw).best_effort_timestamp == ff::AV_NOPTS_VALUE { f64::NAN } else { seconds((*raw).best_effort_timestamp, tb) };
                    if t >= to {
                        a_over = true;
                        break;
                    }
                    if aout.is_none() {
                        if t.is_nan() || t + (*raw).nb_samples as f64 / ((*raw).sample_rate.max(1)) as f64 <= from {
                            continue;
                        }
                        let c = Chain::new(&outgoing_sound(from, to))?;
                        ff::av_buffersink_set_frame_size(c.sink, (*enc).frame_size as u32);
                        aout = Some(c);
                    }
                    let out = aout.as_ref().unwrap();
                    let kind = crate::audio::kind(raw);
                    if ain.as_ref().is_none_or(|a: &(_, Chain)| a.0 != kind) {
                        if let Some((_, old)) = ain.take() {
                            old.put(null_mut())?;
                            pass(&old, out, snd)?;
                        }
                        ain = Some((kind, Chain::new(&incoming_sound(raw))?));
                    }
                    (*raw).pts = if t.is_nan() { ff::AV_NOPTS_VALUE } else { (t * (*raw).sample_rate as f64).round() as i64 };
                    let now = &ain.as_ref().unwrap().1;
                    now.put(raw)?;
                    pass(now, out, snd)?;
                    sound(&w, out, enc, snd, made)?;
                }
                a_over |= end;
                if a_over {
                    if let (Some((_, c)), Some(out)) = (&ain, &aout) {
                        c.put(null_mut())?;
                        pass(c, out, snd)?;
                        out.put(null_mut())?;
                        sound(&w, out, enc, snd, made)?;
                    }
                    ff::avcodec_send_frame(enc, null());
                    w.store(enc, made, 1)?;
                }
            }
        }
        ff::av_packet_unref(pkt);
    }
    if last < 0 {
        bail!("there are no pictures in this part");
    }
    check(ff::av_write_trailer(w.out), "finishing the file")
}

/// From the film's pictures to upright ones of the right size in plain colours. `shape`: their width by their height
/// before they are turned. A part of another shape than the clip stands between black bars.
unsafe fn incoming(f: *const ff::AVFrame, tb: ff::AVRational, turn: i32, size: (i32, i32), shape: f64, combed: bool, hdr: bool) -> String {
    use ff::AVColorSpace::*;
    let sar = (*f).sample_aspect_ratio;
    let cs = (*f).colorspace;
    // The player's guess for files that do not say.
    let matrix = match cs {
        AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL => "bt2020",
        AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M | AVCOL_SPC_FCC => "bt601",
        AVCOL_SPC_UNSPECIFIED if (*f).width < 1280 && (*f).height < 720 => "bt601",
        _ => "bt709",
    };
    let full = (*f).color_range == ff::AVColorRange::AVCOL_RANGE_JPEG;
    let mut d = format!(
        "buffer@in=video_size={}x{}:pix_fmt={}:time_base={}/{}:pixel_aspect={}/{}:colorspace={}:range={}",
        (*f).width, (*f).height, (*f).format, tb.num, tb.den, sar.num.max(0), sar.den.max(1), cs as i32, (*f).color_range as i32
    );
    if combed {
        d += ",bwdif=mode=send_frame:deint=interlaced";
    }
    d += ["", ",transpose=clock", ",hflip,vflip", ",transpose=cclock"][turn as usize];
    let shape = if turn % 2 == 1 { 1.0 / shape } else { shape } / (size.0 as f64 / size.1 as f64);
    let inner = if (shape - 1.0).abs() < 0.03 { size } else { (even(size.0 as f64 * shape.min(1.0)).min(size.0), even(size.1 as f64 / shape.max(1.0)).min(size.1)) };
    d += &format!(",scale={}:{}:flags=lanczos+accurate_rnd+full_chroma_int:in_color_matrix={matrix}:in_range={}:out_range=full", inner.0, inner.1, if full { "full" } else { "limited" });
    if inner != size {
        d += &format!(",pad={}:{}:(ow-iw)/2:(oh-ih)/2", size.0, size.1);
    }
    d += if hdr { ",format=rgba64le,buffersink@out" } else { ",format=bgra,buffersink@out" };
    d
}

/// From the film's sound to two channels.
unsafe fn incoming_sound(f: *const ff::AVFrame) -> String {
    let mut name = [0 as std::ffi::c_char; 128];
    ff::av_channel_layout_describe(&(*f).ch_layout, name.as_mut_ptr(), name.len());
    let layout = std::ffi::CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
    let r = (*f).sample_rate;
    format!(
        "abuffer@in=sample_rate={r}:sample_fmt={}:channel_layout={layout}:time_base=1/{r},aresample={RATE},aformat=sample_fmts=fltp:sample_rates={RATE}:channel_layouts=stereo,abuffersink@out",
        (*f).format
    )
}

/// The part that is wanted, without gaps and from the very beginning.
fn outgoing_sound(from: f64, to: f64) -> String {
    format!(
        "abuffer@in=sample_rate={RATE}:sample_fmt=fltp:channel_layout=stereo:time_base=1/{RATE},atrim=start={from:.6}:end={to:.6},asetpts=PTS-{from:.6}/TB,aresample={RATE}:async=1:first_pts=0,aformat=sample_fmts=fltp:sample_rates={RATE}:channel_layouts=stereo,abuffersink@out"
    )
}

/// Moves what has come through one chain on to the next.
unsafe fn pass(from: &Chain, to: &Chain, f: *mut ff::AVFrame) -> Result<()> {
    while from.get(f) {
        to.put(f)?;
    }
    Ok(())
}

/// Colours and subtitles, then on to the encoder's kind of picture.
#[allow(clippy::too_many_arguments)]
unsafe fn finish_picture(pic: *mut ff::AVFrame, t: f64, from: f64, size: (i32, i32), tone: &Option<Tone>, pen: &mut Option<Pen>, vout: &Chain, last: &mut i64) -> Result<()> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let mut f = ff::av_frame_alloc();
    ((*f).width, (*f).height, (*f).format) = (size.0, size.1, ff::AVPixelFormat::AV_PIX_FMT_BGRA as i32);
    ((*f).color_range, (*f).colorspace) = (ff::AVColorRange::AVCOL_RANGE_JPEG, ff::AVColorSpace::AVCOL_SPC_RGB);
    (*f).sample_aspect_ratio = ff::AVRational { num: 1, den: 1 };
    let r = (|| {
        check(ff::av_frame_get_buffer(f, 0), "memory")?;
        let stride = (*f).linesize[0] as usize;
        let to = std::slice::from_raw_parts_mut((*f).data[0], stride * h);
        if ((*pic).width, (*pic).height) != size || (*pic).linesize[0] < size.0 * if tone.is_some() { 8 } else { 4 } {
            bail!("a picture of the wrong size");
        }
        let wide = (*pic).linesize[0] as usize;
        match tone {
            Some(k) => {
                let from = std::slice::from_raw_parts((*pic).data[0] as *const u16, wide / 2 * h);
                let rows: Vec<_> = from.chunks(wide / 2).zip(to.chunks_mut(stride)).collect();
                let many = rows.len().div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
                let mut rows = rows.into_iter();
                std::thread::scope(|s| loop {
                    let some: Vec<_> = rows.by_ref().take(many).collect();
                    if some.is_empty() {
                        break;
                    }
                    s.spawn(move || some.into_iter().for_each(|(a, b)| k.run(&a[..w * 4], &mut b[..w * 4])));
                });
            }
            None => {
                let from = std::slice::from_raw_parts((*pic).data[0], wide * h);
                for (a, b) in from.chunks(wide).zip(to.chunks_mut(stride)) {
                    b[..w * 4].copy_from_slice(&a[..w * 4]);
                }
            }
        }
        if let Some(p) = pen {
            p.draw(t, to, stride)?;
        }
        (*f).pts = (((t - from).max(0.0) * 90000.0).round() as i64).max(*last + 1);
        *last = (*f).pts;
        vout.put(f)
    })();
    ff::av_frame_free(&mut f);
    r
}

unsafe fn encode(w: &Work, vout: &Chain, enc: *mut ff::AVCodecContext, yuv: *mut ff::AVFrame, made: *mut ff::AVPacket) -> Result<()> {
    while vout.get(yuv) {
        (*yuv).pict_type = ff::AVPictureType::AV_PICTURE_TYPE_NONE;
        check(ff::avcodec_send_frame(enc, yuv), "encoding")?;
        w.store(enc, made, 0)?;
    }
    Ok(())
}

unsafe fn sound(w: &Work, c: &Chain, enc: *mut ff::AVCodecContext, snd: *mut ff::AVFrame, made: *mut ff::AVPacket) -> Result<()> {
    while c.get(snd) {
        check(ff::avcodec_send_frame(enc, snd), "encoding sound")?;
        w.store(enc, made, 1)?;
    }
    Ok(())
}

/// Puts the file on the clipboard, to be pasted into a chat or a folder.
pub fn copy(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::{DataExchange::*, Memory::*};
    const CF_HDROP: u32 = 15;
    // DROPFILES: where the names begin, a point, whether it lies outside, and that the names are wide.
    let mut data: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|v| v.to_le_bytes()).collect();
    data.extend(path.as_os_str().encode_wide().chain([0, 0]).flat_map(|c| c.to_le_bytes()));
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let put = || -> windows::core::Result<()> {
            EmptyClipboard()?;
            let m = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
            let p = GlobalLock(m) as *mut u8;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            let _ = GlobalUnlock(m);
            SetClipboardData(CF_HDROP, Some(HANDLE(m.0)))?;
            Ok(())
        };
        let ok = put().is_ok();
        let _ = CloseClipboard();
        ok
    }
}

/// `rust-video-player --clip FILM FROM TO OUT [AUDIO]`, for tests.
pub fn report(a: &[String]) -> Result<()> {
    let [film, from, to, out, rest @ ..] = a else { bail!("--clip FILM FROM TO OUT [AUDIO STREAM]") };
    let t = std::time::Instant::now();
    let o = Order { film: film.into(), from: from.parse()?, to: to.parse()?, audio: rest.first().and_then(|x| x.parse().ok()), lines: None, out: out.into(), tv: None };
    let p = write(&o, &AtomicBool::new(false), &AtomicU32::new(0))?;
    println!("{} in {:.1} s", p.display(), t.elapsed().as_secs_f32());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_free_and_allowed() {
        let d = std::env::temp_dir().join(format!("rust-video-player-clip-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let a = name(&d, Path::new(r"E:\x\River.Of.Glass.S01E03.1080p.BluRay.mp4"), 754.2);
        assert_eq!(a.file_name().unwrap().to_string_lossy(), "River Of Glass S01E03 12.34.mp4");
        std::fs::write(&a, b"").unwrap();
        assert!(name(&d, Path::new(r"E:\x\River.Of.Glass.S01E03.1080p.BluRay.mp4"), 754.2).to_string_lossy().ends_with("12.34 (2).mp4"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn hdr_becomes_what_the_player_shows() {
        let t = Tone::new(false);
        let mut out = [0u8; 12];
        // Black, 100 nits and 1000 nits, as codes of 16 bits.
        let code = |v: f32| (v * 65535.0) as u16;
        let p = [0.0, 0.508, 0.7518].map(code);
        t.run(&[p[0], p[0], p[0], 0, p[1], p[1], p[1], 0, p[2], p[2], p[2], 0], &mut out);
        assert!(out[0] == 0 && (180..190).contains(&out[4]) && out[8] >= 253, "{out:?}");
    }
}
