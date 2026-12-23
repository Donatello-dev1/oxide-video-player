//! The strip for cutting out clips: the part on a magnified time bar, its ends, and the work on the file.
use crate::app::UiState;
use crate::clip::{self, Job, Lines, Order};
use crate::look::{self, icon};
use crate::player::{clock_text, Player};
use crate::settings::Settings;
use crate::ui::{accent, GOOD};
use egui::{Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, Ui};
use std::path::PathBuf;
use std::sync::Arc;

/// The sign on the buttons that open it.
pub const SIGN: &str = "\u{e8c6}";
const SHORTEST: f64 = 0.5;

pub struct Clip {
    film: String,
    pub from: f64,
    pub to: f64,
    /// The part of the film that the strip shows.
    view: (f64, f64),
    /// Which end is being dragged.
    held: Option<bool>,
    playing: bool,
    pub saved: Option<PathBuf>,
}

/// What just happened is usually what one wants to keep.
const BEFORE: f64 = 10.0;

pub fn toggle(p: &mut Player, u: &mut UiState) {
    if u.clip.is_some() {
        return close(p, u);
    }
    let Some(film) = p.current().map(str::to_string).filter(|_| p.media.as_ref().is_some_and(|m| m.info.video.as_ref().is_some_and(|v| !v.still))) else { return };
    if film.contains("://") || p.duration() < 1.0 {
        return p.say("Clips can only be cut from files on this computer");
    }
    let to = p.time().clamp(1.0, p.duration());
    let mut c = Clip { film, from: (to - BEFORE).max(0.0), to, view: (0.0, 1.0), held: None, playing: false, saved: None };
    c.look(p.duration());
    u.clip = Some(c);
}

pub fn close(p: &mut Player, u: &mut UiState) {
    if u.clip.take().is_some_and(|c| c.playing) {
        p.ab = (None, None);
    }
}

impl Clip {
    /// Shows the part with some of the film at both sides.
    fn look(&mut self, duration: f64) {
        let wide = ((self.to - self.from) * 2.0).max(40.0).min(duration);
        let from = ((self.from + self.to - wide) / 2.0).clamp(0.0, (duration - wide).max(0.0));
        self.view = (from, from + wide);
    }
}

/// Follows the work, also while the strip is closed.
pub fn follow(p: &mut Player, s: &Settings, u: &mut UiState) {
    if u.clip.as_ref().is_some_and(|c| !s.clips || p.current() != Some(c.film.as_str())) {
        close(p, u);
    }
    let Some(r) = u.clip_job.as_ref().and_then(|j| j.result()) else { return };
    u.clip_job = None;
    match r {
        Ok(f) => {
            p.say(format!("Clip saved: {}", crate::lang::literal(&f.file_name().unwrap_or_default().to_string_lossy())));
            if let Some(c) = &mut u.clip {
                c.saved = Some(f);
            }
        }
        Err(e) if e.to_string() == "stopped" => {}
        Err(e) => p.say(format!("The clip could not be made: {e}")),
    }
}

pub fn save(p: &Player, s: &Settings, u: &mut UiState) {
    let Some(c) = u.clip.as_mut().filter(|_| u.clip_job.is_none()) else { return };
    c.saved = None;
    let film = PathBuf::from(&c.film);
    let lines = s.clip_subs.then(|| {
        let live = p.media.as_ref().map(|m| m.shared.subs.lock().unwrap().clone()).unwrap_or_default();
        Lines {
            items: [0, 1].map(|i| p.subs.lines(i).unwrap_or_else(|| Arc::new(if i == 0 && p.subs.live_track().is_some() { live.clone() } else { vec![] }))),
            timing: [0, 1].map(|i| p.subs.timing_of(i)),
            style: p.subs.style(),
            effects: s.sub_effects,
        }
    });
    let out = clip::name(&clip::folder(), &film, c.from);
    u.clip_job = Some(Job::start(Order { film, from: c.from, to: c.to, audio: p.audio_track, lines: lines.filter(|l| l.items.iter().any(|i| !i.is_empty())), out, tv: None }));
}

pub fn strip(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let duration = p.duration();
    let now = p.time();
    let Some(mut c) = u.clip.take() else { return };
    let before = (c.from, c.to);
    let (mut shut, mut go) = (false, false);
    ui.spacing_mut().interact_size.y = 30.0;
    let play = if c.playing { ("\u{e71a}", "Stop") } else { ("\u{e8ee}", "Play this part") };
    // In a narrow window there is no room for everything. What is needed least is asked for last.
    let quiet = |icon: &str, text: &str| look::quiet_width(ui, icon, text, 32.0) + 8.0;
    let name = look::width(ui, "Cut out a clip", look::semi(15.5)) + 16.0;
    let label = look::width(ui, "With subtitles", FontId::proportional(14.0)) + 8.0;
    let making = if u.clip_job.is_some() { quiet("", "Cancel") + 180.0 } else { look::primary_width(ui, "Save clip", 34.0) + 70.0 };
    let kept = u.clip_job.is_none() && c.saved.is_some();
    let mut left = ui.available_width() - 25.0 - quiet("", "Begins here") - quiet("", "Ends here") - 60.0 - 40.0 - making - 40.0 - if kept { 80.0 } else { 0.0 };
    let mut fits = |w: f32| {
        left -= w;
        left >= 0.0
    };
    let (name, words, label) = (fits(name), fits(quiet(play.0, play.1) - 40.0), fits(label));
    let told = kept && fits(quiet("\u{e838}", "Show in folder") + quiet("\u{e8c8}", "Copy") - 80.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(look::ic(SIGN, 17.0).color(accent()));
        if name {
            ui.label(RichText::new("Cut out a clip").font(look::semi(15.5)).color(look::TEXT));
            ui.add_space(8.0);
        }
        if look::quiet(ui, "", "Begins here", 32.0).on_hover_text("The clip begins at the picture you see").clicked() {
            c.from = now.min(duration - SHORTEST);
            if c.to < c.from + SHORTEST {
                c.to = (c.from + BEFORE).min(duration);
            }
            c.look(duration);
        }
        if look::quiet(ui, "", "Ends here", 32.0).on_hover_text("The clip ends at the picture you see").clicked() {
            c.to = now.max(SHORTEST);
            if c.from > c.to - SHORTEST {
                c.from = (c.to - BEFORE).max(0.0);
            }
            c.look(duration);
        }
        ui.label(RichText::new(format!("{:.1} s", c.to - c.from)).font(look::title(16.0)).color(look::TEXT));
        let b = look::quiet(ui, play.0, if words { play.1 } else { "" }, 32.0);
        if (if words { b } else { b.on_hover_text(play.1) }).clicked() {
            c.playing = !c.playing;
            p.ab = if c.playing { (Some(c.from), Some(c.to)) } else { (None, None) };
            if c.playing {
                p.seek(c.from);
                p.paused = false;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            shut = look::quiet(ui, icon::CLOSE, "", 32.0).on_hover_text("Close").clicked();
            if let Some(j) = &u.clip_job {
                if look::quiet(ui, "", "Cancel", 32.0).clicked() {
                    u.clip_job = None;
                } else {
                    ui.label(RichText::new(format!("{:.0}%", j.progress() * 100.0)).font(look::title(15.0)).color(look::TEXT));
                    ui.add(egui::ProgressBar::new(j.progress()).desired_width(120.0).desired_height(6.0).fill(accent()));
                }
                ui.ctx().request_repaint();
            } else {
                go = look::primary(ui, "\u{e74e}", "Save clip", 34.0).clicked();
                if let Some(f) = &c.saved {
                    let text = |t: &'static str| if told { t } else { "" };
                    let b = look::quiet(ui, "\u{e838}", text("Show in folder"), 32.0);
                    if (if told { b } else { b.on_hover_text("Show in folder") }).clicked() {
                        crate::assoc::show_file(f);
                    }
                    if look::quiet(ui, "\u{e8c8}", text("Copy"), 32.0).on_hover_text("Then paste it into a chat or a folder").clicked() {
                        p.say(if clip::copy(f) { "The clip is copied. Paste it with Ctrl+V." } else { "Windows did not accept it" });
                    }
                }
                ui.add_space(4.0);
                let b = crate::prefs::switch(ui, &mut s.clip_subs);
                if label {
                    ui.label(RichText::new("With subtitles").size(14.0).color(look::DIM));
                } else {
                    b.on_hover_text("With subtitles");
                }
            }
        });
    });
    ui.add_space(2.0);

    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::CLICK | Sense::DRAG);
    // Time runs from the left in every language.
    let keep = crate::mirror::Keep::begin(ui.ctx(), ui.layer_id(), r);
    let (a, b) = c.view;
    let inner = r.shrink2(egui::vec2(8.0, 0.0));
    let x = |t: f64| inner.min.x + ((t - a) / (b - a)) as f32 * inner.width();
    let at = |x: f32| (a + ((x - inner.min.x) / inner.width()) as f64 * (b - a)).clamp(0.0, duration);
    let draw = ui.painter().with_clip_rect(r);
    let track = Rect::from_min_max(r.min, egui::pos2(r.max.x, r.max.y - 17.0));
    draw.rect_filled(track, 6.0, Color32::from_gray(26));
    let part = Rect::from_min_max(egui::pos2(x(c.from), track.min.y), egui::pos2(x(c.to), track.max.y));
    draw.rect_filled(part, 4.0, accent().gamma_multiply(0.32));
    let every = [1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 300.0, 600.0].into_iter().find(|e| (b - a) / e <= 14.0).unwrap_or(1800.0);
    let mut t = (a / every).ceil() * every;
    while t <= b {
        draw.vline(x(t), track.y_range(), Stroke::new(1.0_f32, Color32::from_gray(48)));
        draw.text(egui::pos2(x(t), r.max.y), Align2::CENTER_BOTTOM, clock_text(t), look::title(12.0), Color32::from_gray(150));
        t += every;
    }
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let ends = (x(c.from), x(c.to));
    let near = |m: egui::Pos2| {
        let (f, l) = ((m.x - ends.0).abs(), (m.x - ends.1).abs());
        (f.min(l) < 14.0).then_some(f <= l)
    };
    let over = c.held.or(pointer.and_then(near));
    for (first, t) in [(true, c.from), (false, c.to)] {
        let lit = over == Some(first);
        let h = Rect::from_center_size(egui::pos2(x(t), track.center().y), egui::vec2(if lit { 9.0 } else { 7.0 }, track.height()));
        draw.rect_filled(h, 3.5, if lit { Color32::WHITE } else { accent() });
    }
    if now >= a && now <= b {
        draw.vline(x(now), track.y_range(), Stroke::new(2.0_f32, GOOD));
    }
    if let Some(m) = pointer {
        if resp.is_pointer_button_down_on() && c.held.is_none() && ui.input(|i| i.pointer.any_pressed()) {
            c.held = near(m);
        }
        if resp.dragged() || resp.clicked() {
            let t = at(m.x);
            match c.held {
                Some(true) if resp.dragged() => c.from = t.min(c.to - SHORTEST).max(0.0),
                Some(false) if resp.dragged() => c.to = t.max(c.from + SHORTEST).min(duration),
                Some(_) => {}
                None => p.seek(t),
            }
        }
        let moved = match c.held {
            Some(true) if before.0 != c.from => Some(c.from),
            Some(false) if before.1 != c.to => Some((c.to - 0.05).max(0.0)),
            _ => None,
        };
        if let Some(t) = moved {
            p.seek(t); // the film shows where the end will be
        }
        let t = match c.held.or(near(m)) {
            Some(true) => c.from,
            Some(false) => c.to,
            None => at(m.x),
        };
        let g = ui.painter().layout_no_wrap(format!("{}.{:01}", clock_text(t), (t * 10.0) as u64 % 10), FontId::new(13.0, look::title(13.0).family), Color32::WHITE);
        let p = egui::pos2(x(t).clamp(r.min.x + g.size().x / 2.0 + 6.0, r.max.x - g.size().x / 2.0 - 6.0), track.center().y);
        let back = Rect::from_center_size(p, g.size() + egui::vec2(12.0, 5.0)).translate(egui::vec2(if p.x + 60.0 < r.max.x { 38.0 } else { -38.0 }, 0.0));
        draw.rect_filled(back, 5.0, Color32::from_black_alpha(215));
        draw.galley(back.center() - g.size() / 2.0, g, Color32::WHITE);
    }
    if !resp.is_pointer_button_down_on() && c.held.take().is_some() {
        c.look(duration);
    }
    if over.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    keep.end(ui.ctx(), r, true);

    if before != (c.from, c.to) {
        c.saved = None;
        if c.playing {
            p.ab = (Some(c.from), Some(c.to));
        }
    }
    u.clip = Some(c);
    if go {
        save(p, s, u);
    }
    if shut {
        close(p, u);
    }
}
