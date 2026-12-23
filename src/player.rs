//! Playback state: clock, frame selection, playlist, tracks. No drawing here.
use crate::audio::{AudioOut, AudioParams};
use crate::gpu::Gpu;
use crate::history::History;
use crate::intro::{Marks, Search};
use crate::media::{Cmd, Media, Opening, Prepared, VideoFrame};
use crate::settings::{FrameGen, Settings};
use crate::subs::SubItem;
use crate::subtrack::Subtitles;
use crate::timing::{correction, phase, tick, Clock, Joins};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default, Clone)]
pub struct Stats {
    pub dropped: u64,
    pub fps: f32,
    pub gen_fps: f32,
    pub drift_ms: f32,
}

/// What to restore once a file has opened.
#[derive(Default)]
pub struct Resume {
    time: Option<f64>,
    paused: bool,
    audio: Option<i32>,
    /// Sound track carried over from the previous episode, by name since positions can differ.
    audio_name: Option<String>,
}

/// What would play after the current file.
pub struct Upcoming {
    pub title: String,
    /// Seconds left in the current file.
    pub left: f64,
}

pub struct Player {
    gpu: Arc<Gpu>,
    pub media: Option<Media>,
    pub opening: Option<Opening>,
    resume: Resume,
    pub history: History,
    /// File being played.
    path: Option<String>,
    remember: bool,
    noted: Instant,
    marks: Marks,
    search: Option<Search>,
    /// The opening was skipped or declined once; do not ask again.
    intro_handled: bool,
    /// The user does not want to go on to the next file.
    pub stay: bool,
    /// Nothing is to follow this film, and whether it is over. For the sleep timer.
    pub last_one: bool,
    pub ended: bool,
    /// Share of the volume while the sound goes down.
    pub fade: f32,
    pub audio: Option<AudioOut>,
    audio_retry: Instant,
    clock: Clock,
    /// Joins of recordings that sound or pictures have passed, and how far the sound had gone back when last asked.
    joins: Joins,
    back: f64,
    pub paused: bool,
    /// Waiting for data after opening or seeking.
    pub buffering: bool,
    pub speed: f64,
    pub cur: Option<Arc<VideoFrame>>,
    /// Seconds from now until the picture being made is on the screen, in film time.
    lead: f64,
    seek_no: u64,
    pub playlist: Vec<String>,
    /// Sound devices as last looked up, and when; the name of the one in use.
    pub devices: Vec<String>,
    devices_seen: Option<Instant>,
    devices_task: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    device: Option<String>,
    /// The list was filled with the episodes of the series, not by the user.
    whole_series: bool,
    /// Files in a row that could not be opened, and the way the list was last gone through: a file that cannot be
    /// opened is passed over in that way, until every file of the list has failed.
    failed: usize,
    way: i32,
    /// What was passed over, said under the name of the file that plays instead.
    skipped: Option<String>,
    /// Looks for those episodes.
    listing: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    pub index: usize,
    pub audio_track: Option<i32>,
    pub subs: Subtitles,
    waiting_sub: Option<std::path::PathBuf>,
    /// Embedded subtitle track the reader is decoding.
    live: Option<i32>,
    pub ab: (Option<f64>, Option<f64>),
    pub message: Option<(String, Instant)>,
    pub stats: Stats,
    count: (Instant, u32, u32),
    applied: Option<AudioParams>,
}

impl Player {
    /// Always one while the player can be seen. Without a device it goes nowhere until there is one.
    pub fn open_audio(device: Option<&str>) -> Option<AudioOut> {
        Some(AudioOut::new(None, device).unwrap_or_else(|e| {
            eprintln!("audio: {e}");
            AudioOut::nowhere(None)
        }))
    }

    /// `device`: what `audio` was opened with.
    pub fn new(gpu: Arc<Gpu>, audio: Option<AudioOut>, device: Option<String>, history: History) -> Self {
        Self {
            gpu,
            media: None,
            opening: None,
            resume: Default::default(),
            path: None,
            remember: true,
            noted: Instant::now(),
            marks: Marks::default(),
            search: None,
            intro_handled: false,
            stay: false,
            last_one: false,
            ended: false,
            fade: 1.0,
            audio,
            audio_retry: Instant::now(),
            clock: Clock::new(),
            joins: Joins::default(),
            back: 0.0,
            paused: false,
            buffering: false,
            speed: 1.0,
            cur: None,
            lead: 0.0,
            seek_no: 0,
            playlist: vec![],
            devices: vec![],
            devices_seen: None,
            devices_task: None,
            device,
            whole_series: false,
            failed: 0,
            way: 1,
            skipped: None,
            listing: None,
            index: 0,
            audio_track: None,
            subs: {
                let mut s = Subtitles::new(history.folder());
                s.places = crate::subfind::usual_places();
                s.unpacked = history.folder().map(|f| f.join("unpacked"));
                s
            },
            live: None,
            waiting_sub: None,
            ab: (None, None),
            message: None,
            stats: Default::default(),
            count: (Instant::now(), 0, 0),
            applied: None,
            history,
        }
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), Instant::now()));
    }

    pub fn time(&self) -> f64 {
        let d = self.duration();
        let t = self.clock.now().max(0.0);
        if d > 0.0 { t.min(d) } else { t }
    }
    pub fn duration(&self) -> f64 {
        self.media.as_ref().map_or(0.0, |m| m.info.duration)
    }
    pub fn playing(&self) -> bool {
        self.media.is_some() && !self.paused
    }
    /// Width of the picture by its height, as it is to be seen now.
    pub fn aspect(&self) -> Option<f64> {
        let v = self.media.as_ref()?.info.video.as_ref()?;
        Some(self.cur.as_ref().map_or(v.aspect, |f| if v.rotation % 2 == 1 { 1.0 / f.aspect } else { f.aspect }))
    }
    fn has_moving_video(&self) -> bool {
        self.media.as_ref().and_then(|m| m.info.video.as_ref()).is_some_and(|v| !v.still)
    }

    pub fn open_files(&mut self, files: Vec<String>, s: &Settings) {
        let (mut list, mut subs) = (vec![], vec![]);
        let files: Vec<(String, bool)> = files
            .into_iter()
            .map(|f| crate::lists::local(&f).unwrap_or(f))
            .flat_map(|f| {
                let p = std::path::Path::new(&f);
                let read = if crate::lists::is_list(p) { crate::lists::read(p) } else { None };
                read.map_or_else(|| vec![(f, false)], |v| v.into_iter().map(|x| (x, true)).collect())
            })
            .collect();
        for (f, listed) in files {
            let p = std::path::Path::new(&f);
            if listed && is_media(p) {
                list.push(f); // in a list the name says enough, and its drive may take long to answer
            } else if crate::disc::is(p) {
                list.push(f);
            } else if p.is_dir() {
                let mut v: Vec<String> = std::fs::read_dir(p)
                    .map(|d| d.flatten().map(|e| e.path()).filter(|p| is_media(p)).map(|p| p.to_string_lossy().into_owned()).collect())
                    .unwrap_or_default();
                v.sort_by_key(|s| s.to_lowercase());
                list.extend(v);
            } else if is_subtitle(p) {
                subs.push(p.to_path_buf());
            } else {
                list.push(f);
            }
        }
        if list.is_empty() && self.opening.is_none() {
            subs.iter().for_each(|f| self.subs.add(f));
            return;
        }
        self.open_list(list, s);
        // They belong to the film that comes with them.
        if let Some(f) = subs.into_iter().next() {
            self.waiting_sub = Some(f);
        }
    }

    /// Opens what is known to be a film, without asking its drive, which may have to wake up first: that is left to the
    /// thread that opens it.
    pub fn open_film(&mut self, file: &str, s: &Settings) {
        self.open_list(vec![file.to_string()], s);
    }

    fn open_list(&mut self, list: Vec<String>, s: &Settings) {
        // Another episode of the list that is already there.
        if let ([one], true) = (list.as_slice(), self.whole_series) {
            if let Some(i) = self.playlist.iter().position(|f| f == one) {
                return self.play(i, s);
            }
        }
        if !list.is_empty() {
            (self.whole_series, self.listing) = (false, None);
            if let [one] = list.as_slice() {
                if !one.contains("://") {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let f = std::path::PathBuf::from(one);
                    std::thread::spawn(move || {
                        let extra = f.file_stem().is_some_and(|s| crate::episodes::is_extra(&s.to_string_lossy()));
                        let all = if extra || crate::disc::is(&f) { vec![] } else { crate::episodes::all(&f) };
                        let _ = tx.send(all.into_iter().map(|(p, _)| p.to_string_lossy().into_owned()).collect());
                    });
                    self.listing = Some(rx);
                }
            }
            self.playlist = list;
            self.play(0, s);
        }
    }

    /// One file was opened: the list becomes its whole series, with that file where it belongs.
    fn list_series(&mut self) {
        let Some(all) = self.listing.as_ref().and_then(|l| l.try_recv().ok()) else { return };
        self.listing = None;
        let Some(now) = self.playlist.get(self.index) else { return };
        if let Some(i) = all.iter().position(|f| f == now).filter(|_| all.len() > 1) {
            (self.playlist, self.index, self.whole_series) = (all, i, true);
        }
    }

    /// Starts opening a playlist entry. Playback begins when `update` sees that it is ready.
    pub fn play(&mut self, i: usize, s: &Settings) {
        let Some(url) = self.playlist.get(i) else { return };
        let o = Opening::start(url, &self.gpu, s.hw_decode, self.audio.is_some());
        self.stop();
        self.way = 1;
        self.index = i;
        self.opening = Some(o);
    }

    fn opened(&mut self, url: &str, p: Prepared, s: &Settings) -> anyhow::Result<()> {
        let r = std::mem::take(&mut self.resume);
        crate::mem::note("film: ready");
        let m = p.start(self.audio.as_ref().map(|a| a.shared.clone()))?;
        self.audio_track = m.info.first_audio;
        self.live = m.info.first_sub;
        self.subs.set_sound(m.info.first_audio);
        self.subs.fps = m.info.video.as_ref().map_or(0.0, |v| v.fps);
        crate::mem::note("film: running");
        self.subs.open(url, &m.info.subs, m.info.first_sub);
        if let Some(f) = self.waiting_sub.take() {
            self.subs.add(&f);
        }
        self.stats.dropped = 0;
        (self.joins, self.back) = (Joins::default(), 0.0);
        self.seek_no = 0;
        self.stay = false;
        let named = |l: &[crate::media::Track], n: &Option<String>| l.iter().find(|t| Some(&t.label) == n.as_ref()).map(|t| t.index);
        let audio = r.audio.or_else(|| self.subs.remembered_audio(&m.info.audio)).or(named(&m.info.audio, &r.audio_name));
        self.paused = r.paused;
        self.buffering = true;
        self.clock.set(0.0);
        self.say(m.info.title.clone());
        self.media = Some(m);
        self.path = Some(url.to_string());
        self.noted = Instant::now();
        self.intro_handled = false;
        if let Some(m) = &self.media {
            self.marks = Marks { intro: m.info.intro(), credits: m.info.credits(), ..Default::default() };
        }
        let wanted = s.skip_intro && self.marks.intro.is_none() && self.has_moving_video() && self.duration() >= 180.0;
        if wanted && !crate::disc::stream(url) && !crate::disc::is(std::path::Path::new(url)) && crate::episodes::of(std::path::Path::new(url)).is_some() {
            self.search = Some(Search::start(url, self.history.folder()));
        }
        if let Some(a) = &self.audio {
            a.shared.set_speed(self.speed);
        }
        if audio.is_some() && audio != self.audio_track {
            self.select_audio(audio);
        }
        crate::mem::note("film: subtitles and intro asked");
        self.history.follow(); // it may have been watched in another window
        if let Some(t) = r.time {
            self.seek(t);
        } else if let Some(t) = self.history.resume_at(url).filter(|_| s.remember && self.worth_noting()) {
            self.seek(t);
            self.say(format!("Continuing from {} (Home key: start over)", clock_text(t)));
        }
        if let Some(k) = self.skipped.take() {
            let now = self.message.take().map(|m| m.0).unwrap_or_default();
            self.say(format!("{now}\n{k}"));
        }
        Ok(())
    }

    /// Reopens the current file at the same place, for example after changing how it is decoded.
    pub fn reopen(&mut self, s: &Settings) {
        let r = self.suspend();
        self.restore(r, s);
    }

    /// Closes the file and everything that uses the graphics device, remembering where it was.
    pub fn suspend(&mut self) -> Option<Resume> {
        if self.media.is_none() && self.opening.is_none() {
            return None;
        }
        let mut r = std::mem::take(&mut self.resume);
        if self.media.is_some() {
            r = Resume {
                time: Some(self.time()),
                paused: self.paused,
                audio: self.audio_track,
                ..Default::default()
            };
        }
        self.stop();
        Some(r)
    }

    pub fn restore(&mut self, r: Option<Resume>, s: &Settings) {
        if let Some(r) = r {
            self.play(self.index, s);
            self.resume = r;
        }
    }

    /// Lets go of the sound device while the player is hidden.
    pub fn close_audio(&mut self) {
        self.audio = None;
        self.applied = None;
    }

    pub fn reopen_audio(&mut self, device: Option<&str>) {
        self.audio = Self::open_audio(device);
        self.device = device.map(str::to_string);
    }

    pub fn set_gpu(&mut self, gpu: Arc<Gpu>) {
        self.gpu = gpu;
    }

    /// Tells the statistics that a new in-between picture was made.
    pub fn count_generated(&mut self, n: u32) {
        self.count.2 += n;
    }

    /// Films and episodes from this computer; not music, clips or streams.
    fn worth_noting(&self) -> bool {
        self.remember && self.has_moving_video() && self.duration() >= 180.0 && self.path.as_ref().is_some_and(|p| !crate::disc::stream(p))
    }

    fn note(&mut self) {
        if self.worth_noting() {
            let (t, d) = (self.time(), self.duration());
            if let Some(p) = &self.path {
                self.history.note(p, t, d);
            }
        }
        self.noted = Instant::now();
    }

    pub fn current(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn stop(&mut self) {
        if self.media.is_some() {
            self.note();
        }
        self.path = None;
        self.search = None;
        self.marks = Marks::default();
        if let Some(a) = &self.audio {
            a.shared.playing.store(false, SeqCst);
        }
        self.opening = None;
        self.resume = Default::default();
        self.media = None;
        if let Some(a) = &self.audio {
            a.shared.reset(0.0, self.speed);
        }
        self.cur = None;
        self.subs.close();
        self.ab = (None, None);
        self.clock.run(false);
        self.clock.set(0.0);
    }

    pub fn seek(&mut self, t: f64) {
        let Some(m) = &self.media else {
            if self.opening.is_some() {
                self.resume.time = Some(t);
            }
            return;
        };
        if !m.info.seekable {
            return;
        }
        let t = t.clamp(0.0, (m.info.duration - 0.05).max(0.0));
        self.stay = false;
        (self.joins, self.back) = (Joins::default(), 0.0);
        self.seek_no += 1;
        m.send(Cmd::Seek(t, self.seek_no));
        self.clock.run(false);
        self.clock.set(t);
        self.buffering = true;
        if let Some(a) = &self.audio {
            a.shared.playing.store(false, SeqCst);
        }
    }

    pub fn jump(&mut self, d: f64) {
        if self.media.is_none() {
            return; // one that is opening goes on where it stopped
        }
        let t = self.time() + d;
        self.seek(t);
        // Nobody can jump in what has no length, such as a live stream.
        let there = if self.seekable() { t.max(0.0) } else { self.time() };
        self.say(self.place(there));
    }

    pub fn seekable(&self) -> bool {
        self.media.as_ref().is_some_and(|m| m.info.seekable)
    }

    /// A time of the film and how long it is, as far as that is known.
    pub fn place(&self, t: f64) -> String {
        if self.duration() > 0.0 { format!("{} / {}", clock_text(t), clock_text(self.duration())) } else { clock_text(t) }
    }

    pub fn toggle_pause(&mut self, s: &Settings) {
        if self.opening.is_some() {
            self.resume.paused = !self.resume.paused;
            return;
        }
        if self.media.is_none() {
            if !self.playlist.is_empty() {
                self.play(self.index, s);
            }
            return;
        }
        self.paused = !self.paused;
    }

    pub fn set_speed(&mut self, v: f64) {
        self.speed = (v.clamp(0.25, 4.0) * 100.0).round() / 100.0;
        let t = self.clock.now();
        self.clock.set(t);
        self.clock.speed = self.speed;
        if let Some(a) = &self.audio {
            a.shared.set_speed(self.speed);
        }
        self.say(format!("Speed {:.2}x", self.speed));
        if self.media.is_some() {
            self.seek(t);
        }
    }

    pub fn step_frame(&mut self) {
        self.paused = true;
        self.clock.run(false);
        let next = self.media.as_ref().and_then(|m| m.shared.frames.lock().unwrap().front().map(|f| f.pts));
        if let Some(t) = next {
            let last = self.cur.as_ref().map(|c| (c.pts, c.dur));
            self.clock.set(self.joins.after(last, t).on_clock(t) + 1e-4);
        }
    }

    /// The file to offer next, once the end (or the closing credits) is near.
    pub fn upcoming(&self, s: &Settings) -> Option<Upcoming> {
        let m = self.media.as_ref()?;
        // Not for music, short clips or files that repeat.
        if !s.suggest_next || self.stay || self.last_one || s.loop_mode == 1 || self.ab.1.is_some() || !self.has_moving_video() || m.info.duration < 180.0 {
            return None;
        }
        let left = m.info.duration - self.time();
        let begin = self.marks.credits.unwrap_or(m.info.duration - s.next_lead as f64);
        if self.time() < begin {
            return None;
        }
        let title = match self.playlist.get(self.index + 1) {
            Some(f) => match crate::episodes::of(std::path::Path::new(f)) {
                Some(e) => e.label(),
                None => std::path::Path::new(f).file_name()?.to_string_lossy().into_owned(),
            },
            None => m.info.next_episode.as_ref()?.1.clone(),
        };
        Some(Upcoming { title, left })
    }

    /// Seconds left of the opening, while it plays and has not been dealt with.
    pub fn intro_left(&self, s: &Settings) -> Option<f64> {
        let (from, to) = self.marks.intro?;
        let t = self.time();
        (s.skip_intro && !self.intro_handled && t >= from && t < to - 3.0).then_some(to - t)
    }

    pub fn skip_intro(&mut self) {
        if let Some((_, to)) = self.marks.intro {
            self.intro_handled = true;
            self.seek(to - 0.2);
        }
    }

    /// Moves to the next file or episode, keeping the chosen audio and subtitle languages.
    pub fn advance(&mut self, s: &Settings) {
        let mut r = Resume::default();
        if let Some(m) = &self.media {
            let name = |l: &[crate::media::Track], i: Option<i32>| l.iter().find(|t| Some(t.index) == i).map(|t| t.label.clone());
            r.audio_name = name(&m.info.audio, self.audio_track);
        }
        self.next(1, s);
        self.resume = r;
    }

    pub fn next(&mut self, d: i32, s: &Settings) {
        // At either end of the list, carry on with the series.
        let info = self.media.as_ref().map(|m| &m.info);
        if d > 0 && self.index + 1 >= self.playlist.len() {
            if let Some((f, _)) = info.and_then(|i| i.next_episode.clone()) {
                self.playlist.push(f);
            }
        } else if d < 0 && self.index == 0 {
            if let Some(f) = info.and_then(|i| i.previous_episode.clone()) {
                self.playlist.insert(0, f);
                self.index = 1;
            }
        }
        let n = self.playlist.len() as i32;
        // A list the user made goes round, a series has an end.
        if self.whole_series && !(0..n).contains(&(self.index as i32 + d)) {
            return self.say(if d > 0 { "This is the last episode" } else { "This is the first episode" });
        }
        if n > 0 {
            self.play((self.index as i32 + d).rem_euclid(n) as usize, s);
            self.way = if d < 0 { -1 } else { 1 };
        }
    }

    pub fn select_audio(&mut self, i: Option<i32>) {
        self.audio_track = i;
        self.subs.set_sound(i);
        if let Some(m) = &self.media {
            m.send(Cmd::Audio(i));
            let t = self.time();
            self.seek(t);
        }
    }

    /// The user's choice of a sound track, kept for the series.
    pub fn choose_audio(&mut self, i: i32) {
        let Some(tracks) = self.media.as_ref().map(|m| m.info.audio.clone()) else { return };
        let Some(t) = tracks.iter().find(|t| t.index == i) else { return };
        self.select_audio(Some(i));
        self.subs.remember_audio(&tracks, i);
        let kept = if self.subs.series && tracks.len() > 1 { format!("\nRemembered for {}", self.subs.title) } else { String::new() };
        self.say(format!("Audio: {}{kept}", t.label));
    }

    /// Advances playback. Returns the frame after the current one and the blend position for frame generation.
    pub fn update(&mut self, s: &Settings, hz: f64, waiting: u32) -> Option<(Arc<VideoFrame>, f32)> {
        self.lead = 0.0;
        self.service_audio(s);
        self.subs.update();
        self.list_series();
        let said = self.subs.message.take().or_else(|| self.subs.announce(self.clock.now()));
        if let Some(m) = said {
            // Opening a film says where it continues; that should stay readable.
            let earlier = self.message.take().filter(|x| x.1.elapsed().as_secs_f32() < 2.0);
            self.say(earlier.map_or(m.clone(), |x| format!("{}\n{m}", x.0.lines().next().unwrap_or(""))));
        }
        if self.live != self.subs.live_track() && !self.subs.busy() {
            self.live = self.subs.live_track();
            if let Some(m) = &self.media {
                m.send(Cmd::Subtitle(self.live));
            }
        }
        self.remember = s.remember;
        // In case the computer goes down while playing.
        if self.playing() && !self.buffering && self.noted.elapsed() > Duration::from_secs(20) {
            self.note();
        }
        if self.count.0.elapsed() > Duration::from_secs(1) {
            let e = self.count.0.elapsed().as_secs_f32();
            self.stats.fps = self.count.1 as f32 / e;
            self.stats.gen_fps = self.count.2 as f32 / e;
            self.count = (Instant::now(), 0, 0);
        }
        if let Some(r) = self.opening.as_ref().and_then(|o| o.poll()) {
            let o = self.opening.take().unwrap();
            match r.and_then(|p| self.opened(&o.url, p, s)) {
                Ok(()) => self.failed = 0,
                Err(e) => {
                    self.stop();
                    self.failed += 1;
                    // Beyond the end of a series there is nothing to go on with.
                    let more = !self.whole_series || (0..self.playlist.len() as i32).contains(&(self.index as i32 + self.way));
                    if more && self.playlist.len() > 1 && self.failed < self.playlist.len() {
                        self.skipped = Some(e.to_string());
                        self.say(format!("{e}\nGoing on with the next file"));
                        self.next(self.way, s);
                    } else {
                        (self.failed, self.skipped) = (0, None);
                        self.say(e.to_string());
                    }
                }
            }
            // Media now owns the cancel flag, so `o` must not set it when it goes away.
            o.finish();
        }
        let error = self.media.as_ref().and_then(|m| m.shared.error.lock().unwrap().take());
        if let Some(e) = error {
            self.say(e);
        }
        let moving = self.has_moving_video();
        let shared = self.media.as_ref()?.shared.clone();
        let audio = self.audio.as_ref().map(|a| a.shared.clone());
        if let Some(a) = &audio {
            a.set_now(self.clock.now() - s.audio_delay as f64);
        }

        if self.buffering {
            if shared.seek_done.load(SeqCst) < self.seek_no {
                return None; // the queues still hold pictures from the old position
            }
            let frame = shared.frames.lock().unwrap().front().cloned();
            let video_ok = !moving || frame.is_some() || shared.video_eof.load(SeqCst);
            let audio_ok = audio.as_ref().is_none_or(|a| a.buffered() > 0.08) || shared.audio_eof.load(SeqCst) || shared.sound_far.load(SeqCst);
            if let Some(f) = frame {
                self.cur = Some(f); // show the target picture at once while sound catches up
            }
            if !(video_ok && audio_ok) {
                return None;
            }
            self.buffering = false;
        }

        let run = !self.paused;
        self.clock.speed = self.speed;
        self.clock.run(run);
        if let Some(a) = &audio {
            a.playing.store(run, SeqCst);
            if let Some((t, back)) = a.time().filter(|_| run) {
                if back > self.back {
                    self.joins.heard(back - self.back);
                } else if back < self.back {
                    self.joins = Joins::default(); // it was started anew
                }
                self.back = back;
                let now = self.clock.now();
                let d = t + s.audio_delay as f64 - now;
                self.stats.drift_ms = d as f32 * 1000.0;
                self.clock.set(now + correction(d));
            }
        }

        if let (Some(a), Some(b), true) = (self.ab.0, self.ab.1, self.seekable()) {
            if b > a && self.clock.now() >= b {
                self.seek(a);
                return None;
            }
        }

        if let Some(m) = self.search.as_ref().and_then(|x| x.poll()) {
            self.marks = Marks { credits: self.marks.credits.or(m.credits), ..m };
            self.search = None;
        }
        if s.auto_skip && self.intro_left(s).is_some() {
            self.skip_intro();
            self.say("Intro skipped");
            return None;
        }

        // Aim for the moment this picture reaches the screen.
        self.lead = if run { waiting as f64 * self.speed / hz } else { 0.0 };
        let exact = self.clock.now() + self.lead;
        // Only while it runs: in a pause every picture can be reached one by one.
        let fps = self.media.as_ref().and_then(|m| m.info.video.as_ref()).map_or(0.0, |v| v.fps) * self.speed;
        let generating = s.framegen != FrameGen::Off && moving && !s.fg_rate.reached(fps);
        let target = match s.fg_rate.fixed() {
            Some(r) if run && generating => tick(exact, r, self.speed),
            _ => exact,
        };
        let mut q = shared.frames.lock().unwrap();
        // The picture shown while buffering is still at the head of the queue.
        if q.front().is_some_and(|f| self.cur.as_ref().is_some_and(|c| c.id == f.id)) {
            q.pop_front();
        }
        let last = self.cur.as_ref().map(|c| (c.pts, c.dur));
        let n = self.joins.due(last, q.iter().map(|f| (f.pts, f.dur)), target);
        if let Some(f) = q.drain(..n).last() {
            self.stats.dropped += n as u64 - 1;
            self.cur = Some(f);
        }
        let next = q.front().cloned();
        let empty = q.is_empty();
        drop(q);
        shared.frames_taken();

        let v_done = shared.video_eof.load(SeqCst) && empty;
        let a_done = shared.audio_eof.load(SeqCst) && audio.as_ref().is_none_or(|a| a.buffered() < 0.02);
        let tail = self.cur.as_ref().filter(|_| moving).map_or(0.0, |c| self.joins.on_clock(c.pts + c.dur));
        if run && (v_done || !moving) && a_done && exact >= tail {
            self.finished(s);
            return None;
        }

        self.count.1 += 1;
        let cur = self.cur.as_ref()?;
        let next = next.filter(|_| generating)?;
        let t = phase(self.joins.in_film(target), cur.pts, next.pts, self.speed, hz, s.fg_rate)?;
        Some((next, t))
    }

    fn finished(&mut self, s: &Settings) {
        match s.loop_mode {
            _ if self.last_one => {
                self.ended = true;
                self.stop();
            }
            1 if self.seekable() => self.seek(0.0),
            1 => self.play(self.index, s),
            _ if self.stay => self.stop(),
            2 if !self.playlist.is_empty() => self.play((self.index + 1) % self.playlist.len(), s),
            _ if !self.whole_series && self.index + 1 < self.playlist.len() => self.advance(s),
            _ if s.suggest_next && s.auto_next && self.has_moving_video() && self.media.as_ref().is_some_and(|m| m.info.next_episode.is_some()) => self.advance(s),
            _ => self.stop(),
        }
    }

    /// Looks up the sound devices on the side, when that was not done for `age`.
    pub fn look_for_devices(&mut self, age: Duration) {
        if self.devices_task.is_some() || self.devices_seen.is_some_and(|t| t.elapsed() < age) {
            return;
        }
        self.devices_seen = Some(Instant::now());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || drop(tx.send(crate::audio::devices())));
        self.devices_task = Some(rx);
    }

    fn service_audio(&mut self, s: &Settings) {
        let want = AudioParams { volume: if s.muted { 0.0 } else { s.volume * s.volume * self.fade * self.fade }, eq: s.eq_on.then_some((s.eq_preamp, s.eq)) };
        let lost = self.audio.as_ref().is_some_and(|a| a.shared.lost.load(SeqCst));
        if let Some(d) = self.devices_task.as_ref().and_then(|t| t.try_recv().ok()) {
            (self.devices, self.devices_task) = (d, None);
        }
        let other = self.audio.is_some() && self.device != s.audio_device;
        // The picked headphones may come back.
        let away = self.audio.as_ref().is_some_and(|a| !a.on_wanted);
        let nowhere = self.audio.as_ref().is_some_and(|a| a.is_nowhere());
        if away || nowhere {
            self.look_for_devices(Duration::from_secs(4));
        }
        let back = away && s.audio_device.as_ref().is_some_and(|d| self.devices.contains(d)) || nowhere && !self.devices.is_empty();
        // Another device was chosen in Windows. One picked here stays.
        let moved = (away || nowhere || self.device.is_none()) && self.audio.is_some() && crate::audio::moved();
        if other || (lost || back || moved) && self.audio_retry.elapsed() > Duration::from_secs(1) {
            // Headphones unplugged, default device changed...
            self.audio_retry = Instant::now();
            self.device = s.audio_device.clone();
            let old = self.audio.as_ref().unwrap().shared.clone();
            match AudioOut::new(Some(old.clone()), self.device.as_deref()) {
                Ok(a) => {
                    self.audio = Some(a);
                    // A film that is still opening goes on where it stopped, not at the beginning.
                    if self.media.is_some() {
                        let t = self.time();
                        self.seek(t);
                    }
                }
                // The film plays on without sound until a device is back.
                Err(_) if lost => self.audio = Some(AudioOut::nowhere(Some(old))),
                Err(_) => {}
            }
        }
        let Some(a) = &self.audio else { return };
        if self.applied.as_ref() != Some(&want) {
            *a.shared.params.lock().unwrap() = want.clone();
            self.applied = Some(want);
        }
        let other = a.set_surround(s.surround);
        if (a.shared.normalize.swap(s.normalize, SeqCst) != s.normalize || other) && self.media.is_some() {
            let t = self.time();
            self.seek(t);
        }
    }

    pub fn sub_time(&self) -> f64 {
        self.clock.now() + self.lead
    }

    /// Subtitles due now: the main ones and the second ones.
    pub fn subtitles(&self) -> [Vec<SubItem>; 2] {
        let t = self.sub_time();
        let live = self.media.as_ref().map(|m| m.shared.subs.lock().unwrap());
        let live = live.as_ref().map_or(&[][..], |l| &l[..]);
        [self.subs.showing(0, t, live), self.subs.showing(1, t, live)]
    }
}


pub fn clock_text(t: f64) -> String {
    let t = t.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{:02}:{:02}", t / 60, t % 60) }
}

pub const MEDIA_EXT: &[&str] = &[
    "mkv", "mp4", "avi", "mov", "webm", "m4v", "ts", "m2ts", "mts", "mpg", "mpeg", "wmv", "flv", "ogv", "vob", "3gp", "y4m", "mp3",
    "flac", "m4a", "aac", "ogg", "opus", "wav", "wma", "mka",
];
fn has_ext(p: &std::path::Path, l: &[&str]) -> bool {
    p.extension().is_some_and(|e| l.contains(&e.to_string_lossy().to_lowercase().as_str()))
}
pub fn is_media(p: &std::path::Path) -> bool {
    has_ext(p, MEDIA_EXT)
}
pub fn is_subtitle(p: &std::path::Path) -> bool {
    has_ext(p, crate::subtrack::EXTENSIONS) || has_ext(p, &crate::subtrack::ARCHIVES)
}
