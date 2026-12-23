//! Audio output, equaliser and the master clock source.
use crate::media::{AudioIn, AudioMsg};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ffmpeg_sys_next as ff;
use std::collections::VecDeque;
use std::ffi::CString;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The ten bands of a classic graphic equaliser.
pub const BANDS: [f32; 10] = [60.0, 170.0, 310.0, 600.0, 1000.0, 3000.0, 6000.0, 12000.0, 14000.0, 16000.0];

#[derive(Clone, PartialEq)]
pub struct AudioParams {
    pub volume: f32,
    pub eq: Option<(f32, [f32; 10])>,
}

struct Ring {
    buf: VecDeque<f32>,
    /// Samples at a time: one for each speaker.
    width: usize,
    /// Media time just after the last queued sample.
    end: f64,
    speed: f64,
    /// How far the times of the sound went back since it was started, as they do where recordings were joined.
    back: f64,
    /// When this happened, the sample at this media time left the speakers; and `back` for it.
    mark: Option<(Instant, f64, f64)>,
}

pub struct AudioShared {
    ring: Mutex<Ring>,
    pub params: Mutex<AudioParams>,
    pub playing: AtomicBool,
    /// Where the film is, in the time of the sound; what comes late waits for it.
    now: AtomicU64,
    pub lost: AtomicBool,
    pub normalize: AtomicBool,
    speed: AtomicU32,
    rate: AtomicU32,
    /// Speakers the sound is made for, or HEAD.
    spread: AtomicU32,
    /// Channels of the sound track.
    pub source: AtomicU32,
}

/// Two speakers with more around them made for the ears, for headphones.
const HEAD: u32 = 100;

/// `mode` is the setting: 0 two speakers, 1 what the device has, 2 headphones.
fn spread(mode: u8, channels: usize, headphones: bool) -> u32 {
    match (mode, channels) {
        (0, _) => 2,
        (2, _) => HEAD,
        (_, 8..) => 8,
        (_, 6..) => 6,
        (_, 4..) => 4,
        _ if headphones => HEAD,
        _ => 2,
    }
}

impl AudioShared {
    pub fn reset(&self, pts: f64, speed: f64) {
        let mut r = self.ring.lock().unwrap();
        r.buf.clear();
        r.end = pts;
        r.speed = speed;
        r.back = 0.0;
        r.mark = None;
        self.set_now(pts);
        self.speed.store((speed as f32).to_bits(), SeqCst);
    }
    pub fn set_speed(&self, s: f64) {
        self.speed.store((s as f32).to_bits(), SeqCst);
    }
    pub fn set_now(&self, t: f64) {
        self.now.store(t.to_bits(), SeqCst);
    }
    fn speed(&self) -> f64 {
        f32::from_bits(self.speed.load(SeqCst)) as f64
    }
    /// Media time being heard right now, and how far it went back in all since the sound was started.
    pub fn time(&self) -> Option<(f64, f64)> {
        let r = self.ring.lock().unwrap();
        let (t, p, back) = r.mark?;
        let dt = if t > Instant::now() { -(t - Instant::now()).as_secs_f64() } else { t.elapsed().as_secs_f64() };
        (dt < 0.5).then_some((p + dt * r.speed, back))
    }
    pub fn buffered(&self) -> f64 {
        let r = self.ring.lock().unwrap();
        r.buf.len() as f64 / r.width as f64 / self.rate.load(SeqCst).max(1) as f64
    }
    /// What becomes of sound with more than two channels: nothing to tell, speakers, or headphones.
    pub fn around(&self) -> Option<Around> {
        match (self.source.load(SeqCst), self.spread.load(SeqCst)) {
            (0..=2, _) => None,
            (_, HEAD) => Some(Around::Head),
            (_, 2) => Some(Around::Mixed),
            (_, n) => Some(Around::Speakers(n)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Around {
    Mixed,
    Speakers(u32),
    Head,
}

pub struct AudioOut {
    pub shared: Arc<AudioShared>,
    /// False while another device stands in for the one the user picked.
    pub on_wanted: bool,
    /// Speakers of the device as Windows has it, and whether it is worn on the head.
    pub channels: usize,
    pub headphones: bool,
    way: Way,
}

/// Where the sound goes.
enum Way {
    Device { _stream: cpal::Stream },
    /// Nowhere, at the pace of a device, so that films play on while there is none.
    Nowhere(Arc<AtomicBool>),
}

impl Drop for Way {
    fn drop(&mut self) {
        if let Way::Nowhere(stop) = self {
            stop.store(true, SeqCst);
        }
    }
}

/// Windows has another device for the sound of all programs than when the last one was opened.
static MOVED: AtomicBool = AtomicBool::new(false);

pub fn moved() -> bool {
    MOVED.load(SeqCst)
}

#[windows::core::implement(windows::Win32::Media::Audio::IMMNotificationClient)]
struct Watch;

#[allow(non_snake_case)]
impl windows::Win32::Media::Audio::IMMNotificationClient_Impl for Watch_Impl {
    fn OnDefaultDeviceChanged(&self, flow: windows::Win32::Media::Audio::EDataFlow, role: windows::Win32::Media::Audio::ERole, _: &windows::core::PCWSTR) -> windows::core::Result<()> {
        use windows::Win32::Media::Audio::{eConsole, eRender};
        if flow == eRender && role == eConsole {
            MOVED.store(true, SeqCst);
        }
        Ok(())
    }
    fn OnDeviceStateChanged(&self, _: &windows::core::PCWSTR, _: windows::Win32::Media::Audio::DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &windows::core::PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &windows::core::PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &windows::core::PCWSTR, _: &windows::Win32::Foundation::PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Lets Windows tell when its choice of device changes, for as long as the player runs.
fn watch() {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let begin = || -> windows::core::Result<()> {
            unsafe {
                let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let w: IMMNotificationClient = Watch.into();
                all.RegisterEndpointNotificationCallback(&w)?;
                std::mem::forget((all, w));
            }
            Ok(())
        };
        if let Err(e) = begin() {
            eprintln!("audio: changes of the device are not told: {e}");
        }
    });
}

impl AudioShared {
    fn new(rate: u32) -> Arc<Self> {
        Arc::new(Self {
            ring: Mutex::new(Ring { buf: VecDeque::new(), width: 2, end: 0.0, speed: 1.0, back: 0.0, mark: None }),
            params: Mutex::new(AudioParams { volume: 1.0, eq: None }),
            playing: AtomicBool::new(false),
            now: AtomicU64::new(0),
            lost: AtomicBool::new(false),
            normalize: AtomicBool::new(false),
            speed: AtomicU32::new(1f32.to_bits()),
            rate: AtomicU32::new(rate),
            spread: AtomicU32::new(2),
            source: AtomicU32::new(0),
        })
    }

    /// Takes what a device would have played since `last` and keeps the clock going. `owed` is less than one sample.
    fn pass(&self, last: Instant, now: Instant, owed: &mut f64) {
        let rate = self.rate.load(SeqCst).max(1) as f64;
        let mut r = self.ring.lock().unwrap();
        if !self.playing.load(SeqCst) || r.buf.is_empty() {
            (r.mark, *owed) = (None, 0.0);
            return;
        }
        *owed += (now - last).as_secs_f64() * rate;
        let n = (*owed as usize).min(r.buf.len() / r.width);
        *owed = (*owed - n as f64).min(1.0);
        let samples = n * r.width;
        r.buf.drain(..samples);
        let pts = r.end - (r.buf.len() as f64 / r.width as f64 - *owed) / rate * r.speed;
        r.mark = Some((now, pts, r.back));
    }
}

impl AudioOut {
    /// `name` is the device the user picked. When it is not there, Windows' choice is used.
    pub fn new(old: Option<Arc<AudioShared>>, name: Option<&str>) -> Result<Self> {
        let host = cpal::default_host();
        // Whatever changes from here on is news.
        MOVED.store(false, SeqCst);
        let picked = name.and_then(|n| host.output_devices().ok()?.find(|d| d.name().is_ok_and(|x| x == n)));
        let on_wanted = name.is_none() || picked.is_some();
        let dev = picked.or_else(|| host.default_output_device());
        watch();
        let dev = dev.ok_or_else(|| anyhow!("no audio output device"))?;
        let def = dev.default_output_config()?;
        let (rate, ch) = (def.sample_rate().0, def.channels() as usize);
        let shared = old.unwrap_or_else(|| AudioShared::new(rate));
        shared.rate.store(rate, SeqCst);
        shared.lost.store(false, SeqCst);
        let (s, e) = (shared.clone(), shared.clone());
        let mut eq = Equalizer::new(rate as f32);
        let mut vol = 0.0f32;
        let cfg = cpal::StreamConfig { channels: def.channels(), sample_rate: def.sample_rate(), buffer_size: cpal::BufferSize::Default };
        let stream = dev.build_output_stream(
            &cfg,
            move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                let frames = out.len() / ch;
                let ts = info.timestamp();
                let latency = ts.playback.duration_since(&ts.callback).unwrap_or_default();
                let p = s.params.lock().unwrap().clone();
                let mut r = s.ring.lock().unwrap();
                let on = s.playing.load(SeqCst) && !r.buf.is_empty();
                if on {
                    let pts = r.end - r.buf.len() as f64 / r.width as f64 / rate as f64 * r.speed;
                    r.mark = Some((Instant::now() + latency, pts, r.back));
                } else {
                    r.mark = None;
                }
                eq.set(p.eq);
                let width = r.width;
                for f in 0..frames {
                    let mut x = [0.0f32; 8];
                    if on && r.buf.len() >= width {
                        x[..width].fill_with(|| r.buf.pop_front().unwrap());
                    }
                    eq.run(&mut x[..width]);
                    vol += (p.volume - vol) * 0.002; // click-free volume changes
                    x[..width].iter_mut().for_each(|v| *v = soft(*v * vol));
                    let o = &mut out[f * ch..(f + 1) * ch];
                    o.fill(0.0);
                    if ch == 1 {
                        o[0] = 0.5 * (x[0] + x[1]);
                    } else {
                        o.iter_mut().zip(&x[..width]).for_each(|(o, v)| *o = *v);
                    }
                }
            },
            move |_| e.lost.store(true, SeqCst),
            None,
        )?;
        stream.play()?;
        let headphones = on_the_head(name.filter(|_| on_wanted));
        Ok(Self { shared, on_wanted, channels: ch, headphones, way: Way::Device { _stream: stream } })
    }

    /// Stands in while there is no device at all.
    pub fn nowhere(old: Option<Arc<AudioShared>>) -> Self {
        let shared = old.unwrap_or_else(|| AudioShared::new(48000));
        shared.lost.store(false, SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let (s, end) = (shared.clone(), stop.clone());
        std::thread::spawn(move || {
            let (mut last, mut owed) = (Instant::now(), 0.0);
            while !end.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(if s.playing.load(SeqCst) { 10 } else { 40 }));
                if end.load(SeqCst) {
                    break; // a device has taken over
                }
                let now = Instant::now();
                s.pass(last, now, &mut owed);
                last = now;
            }
        });
        Self { shared, on_wanted: true, channels: 2, headphones: false, way: Way::Nowhere(stop) }
    }

    pub fn is_nowhere(&self) -> bool {
        matches!(self.way, Way::Nowhere(_))
    }

    /// Follows the setting. Returns whether the sound must be made anew.
    pub fn set_surround(&self, mode: u8) -> bool {
        let want = spread(mode, self.channels, self.headphones);
        self.shared.spread.swap(want, SeqCst) != want
    }
}

/// Windows knows the kind of every sound device: whether this one, or its own choice, is worn on the head.
fn on_the_head(name: Option<&str>) -> bool {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};
    let look = || -> windows::core::Result<bool> {
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let kind = |d: &IMMDevice| -> windows::core::Result<bool> {
                let k = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_AudioEndpoint_FormFactor)?;
                let k = u32::try_from(&k)? as i32;
                Ok(k == Headphones.0 || k == Headset.0)
            };
            let Some(name) = name else { return kind(&all.GetDefaultAudioEndpoint(eRender, eConsole)?) };
            let list = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..list.GetCount()? {
                let d = list.Item(i)?;
                if d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string() == name {
                    return kind(&d);
                }
            }
            Ok(false)
        }
    };
    look().unwrap_or(false)
}

/// Names of the sound devices that are there now. Takes a moment.
pub fn devices() -> Vec<String> {
    cpal::default_host().output_devices().map(|d| d.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

/// Transparent below 0.9, rounds off above it so boosted volume does not crackle.
fn soft(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 { x } else { x.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh()) }
}

struct Equalizer {
    rate: f32,
    cur: Option<(f32, [f32; 10])>,
    gain: f32,
    co: [[f32; 5]; 10],
    st: [[[f32; 2]; 10]; 8],
}
impl Equalizer {
    fn new(rate: f32) -> Self {
        Self { rate, cur: None, gain: 1.0, co: [[0.0; 5]; 10], st: [[[0.0; 2]; 10]; 8] }
    }
    fn set(&mut self, p: Option<(f32, [f32; 10])>) {
        if p == self.cur {
            return;
        }
        self.cur = p;
        let Some((pre, g)) = p else { return };
        self.gain = 10f32.powf(pre / 20.0);
        for (i, f) in BANDS.iter().enumerate() {
            // Standard peaking biquad.
            let a = 10f32.powf(g[i] / 40.0);
            let w = std::f32::consts::TAU * (f / self.rate).min(0.45);
            let alpha = w.sin() / (2.0 * 1.2);
            let a0 = 1.0 + alpha / a;
            self.co[i] = [(1.0 + alpha * a) / a0, -2.0 * w.cos() / a0, (1.0 - alpha * a) / a0, -2.0 * w.cos() / a0, (1.0 - alpha / a) / a0];
        }
    }
    /// One sample of every speaker.
    fn run(&mut self, o: &mut [f32]) {
        if self.cur.is_none() {
            return;
        }
        for (x, st) in o.iter_mut().zip(&mut self.st) {
            *x *= self.gain;
            for (k, z) in self.co.iter().zip(st) {
                let y = k[0] * *x + z[0];
                z[0] = k[1] * *x - k[3] * y + z[1];
                z[1] = k[2] * *x - k[4] * y;
                *x = y;
            }
        }
    }
}

/// Resampling, pitch-preserving speed change and optional loudness normalisation, via libavfilter.
struct Graph {
    g: *mut ff::AVFilterGraph,
    src: *mut ff::AVFilterContext,
    sink: *mut ff::AVFilterContext,
    key: Key,
    /// Samples at a time that come out, and the room that makes two of them.
    width: usize,
    room: Option<crate::surround::Room>,
    first: f64,
    out_frames: u64,
    speed: f64,
}
impl Drop for Graph {
    fn drop(&mut self) {
        unsafe { ff::avfilter_graph_free(&mut self.g) }
    }
}

/// Rate, format, how many channels and which.
pub type Kind = (i32, i32, i32, u64);
type Key = (Kind, f64, bool, u32, u32);

/// What has to be set up anew when it changes, as from surround to stereo in the middle of a recording. Channels that
/// the file does not name get their usual places.
pub unsafe fn kind(f: *mut ff::AVFrame) -> Kind {
    use ff::AVChannelOrder::*;
    let n = (*f).ch_layout.nb_channels;
    if (*f).ch_layout.order == AV_CHANNEL_ORDER_UNSPEC {
        ff::av_channel_layout_default(&mut (*f).ch_layout, n);
    }
    let which = if (*f).ch_layout.order == AV_CHANNEL_ORDER_NATIVE { (*f).ch_layout.u.mask } else { 0 };
    ((*f).sample_rate, (*f).format, n, which)
}

unsafe fn graph_key(f: *mut ff::AVFrame, s: &AudioShared) -> Key {
    (kind(f), s.speed(), s.normalize.load(SeqCst), s.rate.load(SeqCst), s.spread.load(SeqCst))
}

impl Graph {
    unsafe fn new(f: *mut ff::AVFrame, pts: f64, s: &AudioShared) -> Result<Self> {
        let key = graph_key(f, s);
        let (from, tempo, level, rate, spread) = key;
        let mut name = [0 as std::ffi::c_char; 128];
        ff::av_channel_layout_describe(&(*f).ch_layout, name.as_mut_ptr(), name.len());
        let layout = std::ffi::CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
        let mut d = format!("abuffer@in=sample_rate={}:sample_fmt={}:channel_layout={layout}:time_base=1/{}", from.0, from.1, from.0);
        let mut sp = tempo;
        while sp < 0.5 {
            d += ",atempo=0.5";
            sp *= 2.0;
        }
        if (sp - 1.0).abs() > 1e-3 {
            d += &format!(",atempo={sp:.4}");
        }
        if level {
            d += ",dynaudnorm=f=150:g=7:m=6";
        }
        s.source.store(from.2.max(0) as u32, SeqCst);
        let (out, width) = match spread {
            HEAD if from.2 > 6 => ("7.1", 8),
            HEAD if from.2 > 2 => ("5.1(side)", 6),
            4 => ("quad", 4),
            6 => ("5.1", 6),
            8 => ("7.1", 8),
            _ => ("stereo", 2),
        };
        let room = (spread == HEAD && width > 2).then(|| crate::surround::Room::new(rate as f32, width));
        d += &format!(",aresample={},aformat=sample_fmts=flt:channel_layouts={out},abuffersink@out", rate);
        let mut s = Self { g: ff::avfilter_graph_alloc(), src: null_mut(), sink: null_mut(), key, width, room, first: pts, out_frames: 0, speed: tempo };
        let (mut i, mut o) = (null_mut(), null_mut());
        let c = CString::new(d.clone())?;
        let r = ff::avfilter_graph_parse2(s.g, c.as_ptr(), &mut i, &mut o);
        if r < 0 || ff::avfilter_graph_config(s.g, null_mut()) < 0 {
            return Err(anyhow!("audio filter setup failed: {d}"));
        }
        s.src = ff::avfilter_graph_get_filter(s.g, c"abuffer@in".as_ptr());
        s.sink = ff::avfilter_graph_get_filter(s.g, c"abuffersink@out".as_ptr());
        if s.src.is_null() || s.sink.is_null() {
            return Err(anyhow!("audio filter endpoints missing"));
        }
        Ok(s)
    }
}

/// Samples that are no numbers or beyond all measure, as damaged files have them, become silence. In the memory of the
/// filters, the equaliser and the room for headphones they would stay for the rest of the film.
unsafe fn tame(f: *mut ff::AVFrame) {
    use ff::AVSampleFormat::*;
    unsafe fn all<T: Copy + Default + PartialOrd>(f: *mut ff::AVFrame, planar: bool, low: T, high: T) {
        let channels = (*f).ch_layout.nb_channels.max(0) as usize;
        let (planes, n) = if planar { (channels, 1) } else { (1, channels) };
        let of = |f: *mut ff::AVFrame, i: usize| std::slice::from_raw_parts_mut(*(*f).extended_data.add(i) as *mut T, (*f).nb_samples.max(0) as usize * n);
        let wild = |x: &T| !(*x > low && *x < high);
        if (0..planes).any(|i| of(f, i).iter().any(wild)) && ff::av_frame_make_writable(f) >= 0 {
            (0..planes).for_each(|i| of(f, i).iter_mut().filter(|x| wild(x)).for_each(|x| *x = T::default()));
        }
    }
    match (*f).format {
        k if k == AV_SAMPLE_FMT_FLT as i32 => all(f, false, -1e5f32, 1e5),
        k if k == AV_SAMPLE_FMT_FLTP as i32 => all(f, true, -1e5f32, 1e5),
        k if k == AV_SAMPLE_FMT_DBL as i32 => all(f, false, -1e5f64, 1e5),
        k if k == AV_SAMPLE_FMT_DBLP as i32 => all(f, true, -1e5f64, 1e5),
        _ => {}
    }
}

/// Fills the time from one moment of the film to another, bit by bit as it is played.
fn silence(out: &AudioShared, mut from: f64, to: f64, over: impl Fn() -> bool) {
    let speed = out.speed().max(0.01);
    while from < to && !over() {
        if out.buffered() >= 0.35 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let step = (to - from).min(0.05 * speed);
        let n = (step / speed * out.rate.load(SeqCst) as f64).round() as usize;
        from += step;
        let mut r = out.ring.lock().unwrap();
        let width = r.width;
        r.buf.extend(std::iter::repeat_n(0.0, n * width));
        (r.end, r.speed) = (from, speed);
    }
}

pub fn decode_thread(input: AudioIn, out: Arc<AudioShared>) {
    let mut graph: Option<Graph> = None;
    // Where the sound handed on so far ends, and how far the times of what comes next went back.
    let (mut fed, mut back) = (0.0, 0.0);
    unsafe {
        let mut tmp = ff::av_frame_alloc();
        let mut ears: Vec<f32> = vec![];
        // Hands on what has come through.
        let mut drain = |g: &mut Graph, i: &AudioIn, serial: u64, back: &mut f64| {
            while ff::av_buffersink_get_frame(g.sink, tmp) >= 0 {
                let n = (*tmp).nb_samples as usize;
                let data = std::slice::from_raw_parts((*tmp).data[0] as *const f32, n * g.width);
                let (data, width) = match &mut g.room {
                    Some(r) => {
                        ears.clear();
                        r.run(data, &mut ears);
                        (&ears[..], 2)
                    }
                    None => (data, g.width),
                };
                g.out_frames += n as u64;
                let end = g.first + g.out_frames as f64 / g.key.3 as f64 * g.speed;
                loop {
                    if i.quitting() || i.serial_now() != serial {
                        break;
                    }
                    if out.buffered() < 0.35 {
                        let mut r = out.ring.lock().unwrap();
                        if r.width != width {
                            r.buf.clear();
                            r.width = width;
                        }
                        r.buf.extend(data);
                        r.end = end;
                        r.speed = g.speed;
                        r.back += std::mem::take(back);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                ff::av_frame_unref(tmp);
            }
        };
        input.run(|i, serial, m| {
            let frame = match m {
                AudioMsg::Reset(t) => {
                    (graph, fed, back) = (None, t, 0.0);
                    if serial == i.serial_now() {
                        out.reset(t, out.speed());
                    }
                    return;
                }
                AudioMsg::Frame(f, pts) => Some((f, pts)),
                AudioMsg::End => None,
            };
            if let Some((f, pts)) = frame {
                let pts = if pts.is_nan() { fed } else { pts };
                let stale = graph.as_ref().is_none_or(|g| g.key != graph_key(f, &out)) || (fed - pts).abs() > 0.1;
                if stale {
                    if let Some(mut g) = graph.take() {
                        // What is still in the old one comes first.
                        ff::av_buffersrc_add_frame_flags(g.src, null_mut(), 0);
                        drain(&mut g, i, serial, &mut back);
                        if pts < fed - 1.0 {
                            back += fed - pts;
                        }
                    }
                    if pts > fed + 0.1 {
                        // It begins later than the picture, or has a hole. The film may have gone on into that already.
                        let from = fed.max(f64::from_bits(out.now.load(SeqCst)));
                        silence(&out, from, pts, || i.quitting() || i.serial_now() != serial);
                    }
                    graph = Graph::new(f, pts, &out).map_err(|e| eprintln!("{e}")).ok();
                }
                fed = pts + (*f).nb_samples as f64 / (*f).sample_rate.max(1) as f64;
                let Some(g) = graph.as_mut() else { return };
                (*f).pts = ff::AV_NOPTS_VALUE;
                tame(f);
                ff::av_buffersrc_add_frame_flags(g.src, f, ff::AV_BUFFERSRC_FLAG_KEEP_REF as i32);
            } else if let Some(g) = graph.as_mut() {
                ff::av_buffersrc_add_frame_flags(g.src, null_mut(), 0);
            }
            if let Some(g) = graph.as_mut() {
                drain(g, i, serial, &mut back);
            }
        });
        ff::av_frame_free(&mut tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_device_the_clock_goes_on() {
        let s = AudioShared::new(1000);
        s.playing.store(true, SeqCst);
        s.ring.lock().unwrap().buf.extend(vec![0.0; 2 * 300]);
        s.ring.lock().unwrap().end = 10.3;
        let (mut t, mut owed) = (Instant::now(), 0.0);
        let mark = |s: &AudioShared| s.ring.lock().unwrap().mark.map(|m| m.1);
        for i in 1..=100 {
            let now = t + Duration::from_micros(2500);
            s.pass(t, now, &mut owed);
            t = now;
            assert!((mark(&s).unwrap() - (10.0 + i as f64 * 0.0025)).abs() < 1e-6);
        }
        assert!((s.buffered() - 0.05).abs() < 1e-6);
        s.pass(t, t + Duration::from_secs(1), &mut owed);
        assert_eq!((s.buffered(), owed <= 1.0), (0.0, true));
        s.pass(t, t, &mut owed);
        assert_eq!(mark(&s), None, "nothing left to hear");
    }

    #[test]
    fn surround_goes_where_it_can_be_heard() {
        assert_eq!((spread(1, 2, false), spread(1, 2, true), spread(1, 6, true), spread(1, 8, false)), (2, HEAD, 6, 8));
        assert_eq!((spread(0, 8, true), spread(2, 2, false)), (2, HEAD));
    }

    /// Half a second of 5.1 through the whole chain. `play` gives each speaker's sample.
    fn through(spread: u32, play: impl Fn(usize, usize) -> f32) -> (usize, Vec<f32>) {
        let s = AudioShared {
            ring: Mutex::new(Ring { buf: VecDeque::new(), width: 2, end: 0.0, speed: 1.0, back: 0.0, mark: None }),
            params: Mutex::new(AudioParams { volume: 1.0, eq: None }),
            playing: AtomicBool::new(false),
            now: AtomicU64::new(0),
            lost: AtomicBool::new(false),
            normalize: AtomicBool::new(false),
            speed: AtomicU32::new(1f32.to_bits()),
            rate: AtomicU32::new(48000),
            spread: AtomicU32::new(spread),
            source: AtomicU32::new(0),
        };
        let mut out = vec![];
        unsafe {
            let mut f = ff::av_frame_alloc();
            ((*f).nb_samples, (*f).sample_rate, (*f).format) = (24000, 48000, ff::AVSampleFormat::AV_SAMPLE_FMT_FLT as i32);
            ff::av_channel_layout_default(&mut (*f).ch_layout, 6);
            assert!(ff::av_frame_get_buffer(f, 0) >= 0);
            let d = std::slice::from_raw_parts_mut((*f).data[0] as *mut f32, 24000 * 6);
            d.iter_mut().enumerate().for_each(|(i, x)| *x = play(i / 6, i % 6));
            let mut g = Graph::new(f, 0.0, &s).unwrap();
            assert!(ff::av_buffersrc_add_frame_flags(g.src, f, ff::AV_BUFFERSRC_FLAG_KEEP_REF as i32) >= 0);
            ff::av_buffersrc_add_frame_flags(g.src, null_mut(), 0);
            let mut t = ff::av_frame_alloc();
            let mut width = g.width;
            while ff::av_buffersink_get_frame(g.sink, t) >= 0 {
                let data = std::slice::from_raw_parts((*t).data[0] as *const f32, (*t).nb_samples as usize * g.width);
                match &mut g.room {
                    Some(r) => {
                        r.run(data, &mut out);
                        width = 2;
                    }
                    None => out.extend(data),
                }
                ff::av_frame_unref(t);
            }
            ff::av_frame_free(&mut t);
            ff::av_frame_free(&mut f);
            assert_eq!(s.source.load(SeqCst), 6);
            (width, out)
        }
    }

    #[test]
    fn a_change_of_channels_is_noticed() {
        unsafe {
            let mut f = ff::av_frame_alloc();
            ((*f).nb_samples, (*f).sample_rate, (*f).format) = (1000, 48000, ff::AVSampleFormat::AV_SAMPLE_FMT_FLT as i32);
            // Three speakers in front, then two and one behind: the same number, but others.
            let kinds = [c"3.0", c"3.0(back)", c"5.1", c"5.1(side)"].map(|n| {
                assert!(ff::av_channel_layout_from_string(&mut (*f).ch_layout, n.as_ptr()) >= 0);
                kind(f)
            });
            for (i, a) in kinds.iter().enumerate() {
                assert!(kinds[i + 1..].iter().all(|b| a != b), "{kinds:?}");
            }
            // A file that only says how many there are: every frame gets the same places, so all of them are taken.
            ff::av_channel_layout_uninit(&mut (*f).ch_layout);
            for _ in 0..2 {
                ((*f).ch_layout.order, (*f).ch_layout.nb_channels, (*f).ch_layout.u.mask) = (ff::AVChannelOrder::AV_CHANNEL_ORDER_UNSPEC, 6, 0);
                assert_eq!(kind(f), kinds[2]);
            }
            ff::av_frame_free(&mut f);
        }
    }

    #[test]
    fn a_hole_is_filled_with_silence() {
        let s = AudioShared::new(1000);
        // Twice as fast: two seconds of the film are one of sound, of which the ring takes a third at a time.
        s.set_speed(2.0);
        s.ring.lock().unwrap().width = 6;
        let (heard, over) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        silence(&s, 10.0, 12.0, || {
            over.set(over.get() + 1);
            if s.buffered() >= 0.35 {
                let waiting = s.buffered();
                let end = s.ring.lock().unwrap().end;
                assert!((end - 10.0 - (heard.get() as f64 / 1000.0 + waiting) * 2.0).abs() < 1e-6);
                heard.set(heard.get() + 200);
                s.ring.lock().unwrap().buf.drain(..200 * 6);
            }
            over.get() > 1000
        });
        heard.set(heard.get() + (s.buffered() * 1000.0).round() as usize);
        assert_eq!((heard.get(), s.ring.lock().unwrap().end), (1000, 12.0));
        silence(&s, 5.0, 4.0, || false);
        silence(&s, 5.0, 9.0, || true);
        assert_eq!(s.ring.lock().unwrap().end, 12.0, "nothing to fill, and stopped");
    }

    fn power(width: usize, d: &[f32]) -> Vec<f32> {
        (0..width).map(|c| (d.chunks_exact(width).map(|f| f[c] * f[c]).sum::<f32>() / (d.len() / width) as f32).sqrt()).collect()
    }

    #[test]
    fn every_speaker_of_a_film_arrives() {
        let tone = |n: usize| (n as f32 * 0.3).sin() * 0.5;
        for c in 0..6 {
            let (w, d) = through(6, |n, k| if k == c { tone(n) } else { 0.0 });
            let p = power(w, &d);
            assert!(w == 6 && (0..6).all(|k| if k == c { p[k] > 0.3 } else { p[k] < 0.001 }), "speaker {c}: {p:?}");
        }
        for (c, left) in [(0, true), (1, false), (4, true), (5, false)] {
            let (w, d) = through(HEAD, |n, k| if k == c { tone(n) } else { 0.0 });
            let p = power(w, &d);
            assert!(w == 2 && (p[0] > 1.4 * p[1]) == left && (p[1] > 1.4 * p[0]) != left, "speaker {c}: {p:?}");
        }
    }

    #[test]
    fn headphones_are_about_as_loud_as_two_speakers() {
        let noise = |n: usize, k: usize| {
            let mut h = (n * 8 + k) as u32;
            h = (h ^ (h >> 15)).wrapping_mul(0x2c1b3c6d);
            h = (h ^ (h >> 12)).wrapping_mul(0x297a2d39);
            if k == 3 { 0.0 } else { ((h ^ (h >> 15)) as f32 / u32::MAX as f32 - 0.5) * 0.4 }
        };
        let (a, b) = (power(2, &through(2, noise).1), power(2, &through(HEAD, noise).1));
        let db = 20.0 * (b[0] / a[0]).log10();
        println!("headphones against two speakers: {db:.1} dB");
        assert!(db.abs() < 2.5, "{db:.1} dB");
    }

    #[test]
    fn damaged_samples_do_not_stay() {
        unsafe {
            for (format, planar) in [(ff::AVSampleFormat::AV_SAMPLE_FMT_FLTP, true), (ff::AVSampleFormat::AV_SAMPLE_FMT_FLT, false)] {
                let mut f = ff::av_frame_alloc();
                ((*f).format, (*f).nb_samples, (*f).sample_rate) = (format as i32, 64, 48000);
                ff::av_channel_layout_default(&mut (*f).ch_layout, 10); // more than a frame has places of its own for
                assert!(ff::av_frame_get_buffer(f, 0) >= 0);
                let mut other = ff::av_frame_clone(f);
                let (planes, n) = if planar { (10, 64) } else { (1, 640) };
                let of = |f: *mut ff::AVFrame, i: usize| std::slice::from_raw_parts_mut(*(*f).extended_data.add(i) as *mut f32, n);
                (0..planes).for_each(|i| of(f, i).fill(0.25));
                let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 3e30];
                bad.iter().enumerate().for_each(|(k, x)| of(f, planes - 1)[k * 7] = *x);
                tame(f);
                let v = of(f, planes - 1);
                assert!((0..n).all(|k| v[k] == if k < 28 && k % 7 == 0 { 0.0 } else { 0.25 }));
                assert!(of(other, planes - 1)[0].is_nan(), "what the decoder still needs is not touched");
                ff::av_frame_free(&mut f);
                ff::av_frame_free(&mut other);
            }
        }
    }

    #[test]
    fn equaliser_boosts_only_its_band() {
        let level = |hz: f32| {
            let mut e = Equalizer::new(48000.0);
            let mut g = [0.0; 10];
            g[4] = 12.0; // 1 kHz
            e.set(Some((0.0, g)));
            let mut peak = 0.0f32;
            for i in 0..48000 {
                let mut x = [(std::f32::consts::TAU * hz * i as f32 / 48000.0).sin()];
                e.run(&mut x);
                let y = x[0];
                if i > 24000 {
                    peak = peak.max(y.abs());
                }
            }
            20.0 * peak.log10()
        };
        assert!((level(1000.0) - 12.0).abs() < 0.2);
        assert!(level(60.0).abs() < 0.3);
    }
}
