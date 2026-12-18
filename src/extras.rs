//! What is rarely needed, kept out of the way in the Tools menu: discs, keeping a stream, and films on the television.
use crate::app::UiState;
use crate::cast::{self, Do, Film, Show, Tv};
use crate::clip::Lines;
use crate::disc;
use crate::look::{self, icon};
use crate::player::{clock_text, Player};
use crate::record::Recording;
use crate::settings::Settings;
use egui::{Align, Color32, Layout, RichText, Slider, Ui};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Extras {
    pub recording: Option<Recording>,
    /// The window for the television.
    pub tv_open: bool,
    show: Option<Show>,
    ending: bool,
    found: Vec<Tv>,
    search: Option<(Receiver<Tv>, Arc<AtomicBool>, Instant)>,
    address: String,
    note: Option<String>,
    /// Where the slider of the television is being dragged to.
    drag: Option<f64>,
    drives: Option<(Instant, Vec<String>)>,
    /// Titles of the disc that plays.
    titles: Option<(String, Vec<f64>, usize)>,
}

impl Drop for Extras {
    fn drop(&mut self) {
        self.quiet();
    }
}

impl Extras {
    /// Something goes on that has to be looked after.
    pub fn busy(&self) -> bool {
        self.recording.is_some() || self.show.is_some() || (self.tv_open && self.search.is_some())
    }

    /// Ends a recording and the show on the television, as when the player is closed.
    pub fn end(&mut self) {
        self.quiet();
        (self.recording, self.show, self.ending, self.tv_open) = (None, None, false, false);
    }

    /// No more asking for televisions.
    fn quiet(&mut self) {
        if let Some(s) = self.search.take() {
            s.1.store(true, SeqCst);
        }
    }

    pub fn drives(&mut self) -> Vec<String> {
        if self.drives.as_ref().is_none_or(|d| d.0.elapsed() > Duration::from_secs(4)) {
            self.drives = Some((Instant::now(), disc::drives()));
        }
        self.drives.as_ref().map(|d| d.1.clone()).unwrap_or_default()
    }

    /// Lengths of the titles on the disc that plays, and which one it is.
    pub fn titles(&mut self, p: &Player) -> Option<(String, Vec<f64>, usize)> {
        let now = p.current().filter(|c| p.media.is_some() && !c.contains("://"))?;
        if self.titles.as_ref().is_none_or(|t| t.0 != now) {
            let path = Path::new(now);
            let (all, main) = if disc::is(path) { disc::titles(path) } else { (vec![], 0) };
            self.titles = Some((now.into(), all.iter().map(|t| t.seconds).collect(), disc::file(path).1.map_or(main, |n| n.saturating_sub(1))));
        }
        self.titles.clone().filter(|t| t.1.len() > 1)
    }

    fn look_for_tvs(&mut self) {
        self.quiet();
        self.found.clear();
        let stop = Arc::new(AtomicBool::new(false));
        self.search = Some((cast::find(stop.clone()), stop, Instant::now()));
    }

    pub fn open_tv(&mut self) {
        self.tv_open = true;
        if self.show.is_none() {
            self.note = None;
            self.look_for_tvs();
        }
    }
}

/// Begins or ends keeping the stream that plays.
pub fn record(p: &mut Player, u: &mut UiState) {
    if let Some(r) = &u.extras.recording {
        return r.finish();
    }
    let Some(url) = p.current().filter(|c| c.contains("://")).map(str::to_string) else { return };
    let title = p.media.as_ref().map_or(String::new(), |m| m.info.title.clone());
    // An address makes a poor name.
    let title = if title.contains("://") || title.contains('/') || title.is_empty() { "Stream".to_string() } else { title };
    u.extras.recording = Some(Recording::start(&url, &title, if p.duration() > 0.0 { p.time() } else { 0.0 }, &crate::clip::folder()));
    p.say("Recording. Choose the same again to end it.");
}

pub fn show_on(p: &mut Player, s: &Settings, u: &mut UiState, tv: Tv) {
    let Some(path) = p.current().map(str::to_string) else { return };
    if path.contains("://") || p.duration() < 10.0 || !p.media.as_ref().is_some_and(|m| m.info.video.as_ref().is_some_and(|v| !v.still)) {
        u.extras.note = Some("Only films on this computer can be shown on the TV".into());
        return;
    }
    let live = p.media.as_ref().map(|m| m.shared.subs.lock().unwrap().clone()).unwrap_or_default();
    let lines = Lines {
        items: [0, 1].map(|i| p.subs.lines(i).unwrap_or_else(|| Arc::new(if i == 0 && p.subs.live_track().is_some() { live.clone() } else { vec![] }))),
        timing: [0, 1].map(|i| p.subs.timing_of(i)),
        style: p.subs.style(),
        effects: s.sub_effects,
    };
    let title = if disc::is(Path::new(&path)) { disc::name(Path::new(&path)) } else { crate::history::group(Path::new(&path)).1 };
    let film = Film { path: PathBuf::from(&path), title, from: p.time().min(p.duration() - 5.0).max(0.0), long: p.duration(), audio: p.audio_track, lines: Some(lines).filter(|l| l.items.iter().any(|i| !i.is_empty())) };
    p.paused = true;
    u.extras.quiet();
    (u.extras.show, u.extras.ending, u.extras.note) = (Some(Show::start(tv, film)), false, None);
}

/// Once per frame, whatever is open.
pub fn follow(p: &mut Player, s: &Settings, u: &mut UiState) {
    let x = &mut u.extras;
    if let Some(r) = &x.recording {
        // Another film, or the end of this one, ends it too.
        if !s.record || p.current() != Some(r.url.as_str()) {
            r.finish();
        }
        if let Some(done) = r.result() {
            x.recording = None;
            p.say(match done {
                Ok(f) => format!("Recording saved: {}", crate::lang::literal(&f.file_name().unwrap_or_default().to_string_lossy())),
                Err(e) => format!("The stream could not be recorded: {e}"),
            });
        }
    }
    if let Some((rx, _, since)) = &x.search {
        x.found.extend(rx.try_iter());
        if since.elapsed() > Duration::from_secs(9) {
            x.quiet();
        }
    }
    if let Some(t) = x.show.as_ref().map(|w| w.state()).filter(|t| t.over) {
        let w = x.show.take().unwrap();
        x.ending = false;
        x.drag = None;
        // The player goes on where the television was.
        if t.running && p.media.is_some() && (p.duration() - w.long).abs() < 0.5 {
            p.seek(t.time);
        }
        match t.error {
            Some(e) => x.note = Some(e),
            None => x.tv_open = false,
        }
    }
}

pub fn window(ctx: &egui::Context, p: &mut Player, s: &Settings, u: &mut UiState, escape: bool) {
    if !u.extras.tv_open {
        return;
    }
    let mut go = None;
    let close = look::window(ctx, "Play on the TV", 440.0, |ui| match u.extras.show.is_some() {
        true => remote(ui, &mut u.extras),
        false => go = choose(ui, &mut u.extras, p),
    });
    if let Some(tv) = go {
        show_on(p, s, u, tv);
    }
    if close || escape {
        u.extras.tv_open = false;
        u.extras.quiet();
    }
}

fn say(ui: &mut Ui, t: &str, c: Color32) {
    ui.add(egui::Label::new(RichText::new(t).color(c)).wrap());
}

const WARN: Color32 = Color32::from_rgb(240, 180, 70);

fn choose(ui: &mut Ui, x: &mut Extras, p: &Player) -> Option<Tv> {
    let mut go = None;
    say(ui, "For televisions with Chromecast or Google TV in the same network. The film is sent as you see it, with its subtitles.", look::DIM);
    if p.media.is_none() {
        say(ui, "Play a film first.", WARN);
    }
    ui.add_space(6.0);
    for tv in &x.found {
        if ui.add_enabled(p.media.is_some(), egui::Button::new(RichText::new(format!("\u{2060}{}", tv.name)).size(15.0)).min_size(egui::vec2(ui.available_width(), 40.0))).clicked() {
            go = Some(tv.clone());
        }
    }
    ui.horizontal(|ui| {
        if x.search.is_some() {
            ui.spinner();
            ui.label("Looking for televisions...");
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else {
            if x.found.is_empty() {
                ui.label("No television was found.");
            }
            if ui.button("Look again").clicked() {
                x.look_for_tvs();
            }
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        crate::arabic::field(ui, &mut x.address, "Or its address, such as 192.168.1.20", ui.available_width() - 120.0, 14.0);
        let tv = cast::by_address(&x.address);
        if ui.add_enabled(tv.is_some() && p.media.is_some(), egui::Button::new("Connect").min_size(egui::vec2(80.0, 31.0))).clicked() {
            go = tv;
        }
    });
    if let Some(n) = &x.note {
        ui.add_space(4.0);
        say(ui, n, WARN);
    }
    ui.add_space(4.0);
    say(ui, "Windows may ask once whether Oxide Video Player may use the network. The TV needs that to fetch the film.", look::DIM);
    go
}

fn remote(ui: &mut Ui, x: &mut Extras) {
    let Some(w) = &x.show else { return };
    let t = w.state();
    ui.label(RichText::new(crate::lang::literal(&w.title)).font(look::semi(16.0)).color(look::TEXT));
    ui.label(RichText::new(crate::lang::literal(&w.tv.name)).color(look::DIM));
    ui.add_space(6.0);
    if !t.running {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(if x.ending { "Ending..." } else { t.step });
        });
    }
    let now = x.drag.unwrap_or(t.time);
    let r = ui.horizontal(|ui| {
        ui.label(RichText::new(clock_text(now)).font(look::title(14.0)));
        let mut v = now;
        ui.spacing_mut().slider_width = ui.available_width() - 70.0;
        let r = ui.add_enabled(t.running, Slider::new(&mut v, 0.0..=w.long).show_value(false));
        ui.label(RichText::new(clock_text(w.long)).font(look::title(14.0)).color(look::DIM));
        (r, v)
    });
    let (r, v) = r.inner;
    if r.dragged() || r.changed() {
        x.drag = Some(v);
    }
    if r.drag_stopped() || (r.changed() && !r.dragged()) {
        w.tell(Do::Seek(v));
        x.drag = None;
    }
    ui.horizontal(|ui| {
        ui.add_enabled_ui(t.running && !x.ending, |ui| {
            if look::quiet(ui, "\u{e892}", "", 38.0).on_hover_text("Back 10 seconds").clicked() {
                w.tell(Do::Seek(t.time - 10.0));
            }
            if look::primary(ui, if t.playing { "\u{e769}" } else { "\u{e768}" }, if t.playing { "Pause" } else { "Play" }, 38.0).clicked() {
                w.tell(if t.playing { Do::Pause } else { Do::Play });
            }
            if look::quiet(ui, "\u{e893}", "", 38.0).on_hover_text("Forward 10 seconds").clicked() {
                w.tell(Do::Seek(t.time + 10.0));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled_ui(!x.ending, |ui| look::quiet(ui, icon::CLOSE, "End", 38.0)).inner.clicked() {
                w.end();
                x.ending = true;
            }
        });
    });
    ui.add_space(4.0);
    say(ui, "Closing this window leaves the film on the TV. Tools > Extras brings it back.", look::DIM);
}

/// For tests.
pub fn try_tv(p: &mut Player, s: &Settings, u: &mut UiState, how: &str) {
    match (how, &u.extras.show) {
        ("pause", Some(w)) => w.tell(Do::Pause),
        ("play", Some(w)) => w.tell(Do::Play),
        ("end", Some(w)) => w.end(),
        (t, Some(w)) if t.starts_with('@') => w.tell(Do::Seek(t[1..].parse().unwrap_or(0.0))),
        ("state", w) => println!("tv: {:?}, note {:?}, found {:?}", w.as_ref().map(|w| w.state()), u.extras.note, u.extras.found),
        ("find", _) => u.extras.open_tv(),
        (at, None) => {
            if let Some(tv) = cast::by_address(&at.replace('|', ":")) {
                u.extras.tv_open = true;
                show_on(p, s, u, tv);
            }
        }
        _ => {}
    }
}
