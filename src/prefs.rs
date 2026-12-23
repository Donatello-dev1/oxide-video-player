//! The preferences: every setting in one window, in sections, with a search over all of them.
use crate::app::{Action, UiState};
use crate::arabic::shown;
use crate::hotkeys::{self, Cmd, Combo};
use crate::look;
use crate::pipeline::Pipeline;
use crate::player::Player;
use crate::settings::Settings;
use crate::ui::{accent, tech_tab, GOOD};
use egui::{Align, Align2, Color32, FontId, Frame, Key, Layout, Margin, Rect, RichText, Sense, Slider, Stroke, Ui};
use std::time::Duration;

const PAGES: [(&str, &str, &str); 8] = [
    ("\u{e7f8}", "Interface", "How the player looks and what it shows"),
    ("\u{e768}", "Playback", "Going on, skipping and jumping"),
    ("\u{e995}", "Audio", "Where the sound goes and how it is balanced"),
    ("\u{e8b2}", "Video", "Upscaling, frame generation, restoration and colour"),
    ("\u{e7f0}", "Subtitles", "Finding, timing and the usual look"),
    ("\u{e765}", "Hotkeys", "What every key does"),
    ("\u{e7fc}", "Controller", "Xbox controller"),
    ("\u{e838}", "Files", "Library, double click and what is kept"),
];
pub const AUDIO: usize = 2;
pub const HOTKEYS: usize = 5;
pub const FILES: usize = 7;

const DIM: Color32 = look::DIM;

#[derive(Default)]
pub struct Prefs {
    pub open: bool,
    /// The box with the switches of all features.
    pub features: bool,
    page: usize,
    find: String,
    /// Everything as it was when the window opened, for Cancel.
    before: Option<(Settings, crate::subtrack::General)>,
    /// Waiting for a key for this command.
    catching: Option<Cmd>,
    /// What happened to the last key given.
    note: Option<String>,
    sure: bool,
    /// Clearing the history was pressed once.
    sure_clear: bool,
    /// A key was just taken in, so its press must not also push the button.
    caught: bool,
    fonts: Vec<String>,
}

impl Prefs {
    pub fn show(&mut self, page: Option<usize>, p: &Player, s: &Settings) {
        self.before = Some((s.clone(), p.subs.general()));
        (self.open, self.catching, self.note, self.sure, self.sure_clear) = (true, None, None, false, false);
        self.find.clear();
        self.page = page.unwrap_or(self.page);
    }

    /// One of the two covers everything else.
    pub fn up(&self) -> bool {
        self.open || self.features
    }

    /// The section before or after, for the controller.
    pub fn turn(&mut self, d: i32) {
        if d == 0 {
            return;
        }
        self.page = (self.page as i32 + d).rem_euclid(PAGES.len() as i32) as usize;
        self.find.clear();
    }

    /// Keeps what was changed.
    pub fn close(&mut self) {
        if self.catching.take().is_none() {
            self.open = false;
            self.before = None;
        }
    }
}

/// Lays out settings one below the other and leaves out what the search does not match.
struct Rows<'a> {
    find: &'a str,
    /// The section a found setting belongs to.
    section: &'a str,
    /// A heading that waits for its first setting.
    head: Option<String>,
    any: bool,
}

impl Rows<'_> {
    fn head(&mut self, t: &str) {
        self.head = Some(if self.find.is_empty() || t == self.section { t.to_string() } else { format!("{}  \u{203a}  {t}", self.section) });
    }

    fn wanted(&self, texts: &[&str]) -> bool {
        self.find.is_empty() || texts.iter().any(|t| t.to_lowercase().contains(self.find) || crate::lang::on() && crate::subs::for_search(&crate::lang::raw(t)).contains(&crate::subs::for_search(self.find)))
    }

    fn begin(&mut self, ui: &mut Ui) {
        self.any = true;
        if let Some(h) = self.head.take() {
            ui.add_space(8.0);
            ui.label(RichText::new(h).font(look::semi(15.0)).color(look::TEXT));
        }
    }

    /// One setting: its name and what it does on the left, the control on the right.
    fn row(&mut self, ui: &mut Ui, name: &str, about: &str, control: impl FnOnce(&mut Ui)) {
        if !self.wanted(&[name, about]) {
            return;
        }
        self.begin(ui);
        Frame::new().fill(Color32::from_gray(34)).corner_radius(8.0).inner_margin(Margin::symmetric(14, 9)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            line(ui, name, about, 290.0, control);
        });
    }

    fn switch(&mut self, ui: &mut Ui, name: &str, about: &str, v: &mut bool) {
        self.row(ui, name, about, |ui| _ = switch(ui, v));
    }

    /// A larger part with controls of its own.
    fn block(&mut self, ui: &mut Ui, name: &str, words: &str, open: bool, content: impl FnOnce(&mut Ui)) {
        if !self.wanted(&[name, words]) {
            return;
        }
        self.begin(ui);
        Frame::new().fill(Color32::from_gray(34)).corner_radius(8.0).inner_margin(Margin::symmetric(14, 9)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::CollapsingHeader::new(RichText::new(name).size(14.5).color(Color32::from_gray(238))).default_open(open).show_unindented(ui, |ui| {
                ui.spacing_mut().slider_width = 220.0;
                content(ui);
            });
        });
    }
}

/// Text on the left and a control on the right, both in the middle of their height.
fn line(ui: &mut Ui, name: &str, about: &str, right: f32, control: impl FnOnce(&mut Ui)) {
    let room = (ui.available_width() - right).max(140.0);
    let lay = |t: &str, size: f32, c: Color32| ui.painter().layout(t.to_string(), FontId::proportional(size), c, room);
    let big = lay(name, 14.5, Color32::from_gray(238));
    let small = (!about.is_empty()).then(|| lay(about, 12.5, DIM));
    let high = big.size().y + small.as_ref().map_or(0.0, |g| g.size().y + 1.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), high.max(27.0)), Sense::hover());
    let at = egui::pos2(r.min.x, r.center().y - high / 2.0);
    let below = at + egui::vec2(0.0, big.size().y + 1.0);
    ui.painter().galley(at, big, Color32::WHITE);
    if let Some(g) = small {
        ui.painter().galley(below, g, DIM);
    }
    let free = Rect::from_min_max(egui::pos2(r.min.x + room, r.min.y), r.max);
    let mut side = ui.new_child(egui::UiBuilder::new().id_salt(name).max_rect(free).layout(Layout::right_to_left(Align::Center)));
    control(&mut side);
}

/// On or off, as a switch that slides.
pub fn switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let (r, mut resp) = ui.allocate_exact_size(egui::vec2(42.0, 23.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    paint_switch(ui, r, resp.id, *on, resp.hovered());
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn paint_switch(ui: &Ui, r: Rect, id: egui::Id, on: bool, lit: bool) {
    let k = ui.ctx().animate_bool_with_time(id, on, 0.12);
    let off = if ui.is_enabled() { 85 } else { 55 };
    let fill = Color32::from_gray(off).lerp_to_gamma(if ui.is_enabled() { accent() } else { look::deep(0.47) }, k);
    ui.painter().rect_filled(r, 11.5, fill);
    if lit {
        ui.painter().rect_stroke(r, 11.5, Stroke::new(1.5_f32, Color32::from_gray(210)), egui::StrokeKind::Outside);
    }
    ui.painter().circle_filled(egui::pos2(egui::lerp(r.min.x + 11.5..=r.max.x - 11.5, k), r.center().y), 8.5, Color32::WHITE);
}

fn pick<T: PartialEq + Clone>(ui: &mut Ui, id: &str, v: &mut T, all: &[(T, &str)]) {
    let now = all.iter().find(|x| x.0 == *v).map_or("", |x| x.1);
    egui::ComboBox::from_id_salt(id).width(230.0).selected_text(now).show_ui(ui, |ui| {
        for (x, t) in all {
            ui.selectable_value(v, x.clone(), *t);
        }
    });
}

pub fn window(ctx: &egui::Context, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) {
    if !u.prefs.open {
        return;
    }
    if u.prefs.before.is_none() {
        u.prefs.before = Some((s.clone(), p.subs.general()));
    }
    catch(ctx, s, u);
    let screen = ctx.content_rect().size();
    // In a small window the sections are their signs alone, so that the settings have room.
    let slim = screen.x < 800.0;
    let size = egui::vec2(if slim { screen.x - 16.0 } else { (screen.x * 0.92).min(1000.0) }, (screen.y * 0.9).min(740.0));
    let (mut save, mut cancel) = (false, false);
    let m = egui::Modal::new(egui::Id::new("preferences")).frame(Frame::new().fill(look::SURFACE).corner_radius(14.0).stroke(Stroke::new(1.0_f32, Color32::from_gray(62)))).show(ctx, |ui| {
        let (full, _) = ui.allocate_exact_size(size, Sense::hover());
        let left = Rect::from_min_size(full.min, egui::vec2(if slim { 66.0 } else { 206.0 }, full.height()));
        ui.painter().rect_filled(left, egui::CornerRadius { nw: 14, sw: 14, ne: 0, se: 0 }, Color32::from_rgb(13, 13, 14));
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(left.shrink2(egui::vec2(12.0, 16.0))));
        sections(&mut side, u, slim);
        let right = Rect::from_min_max(egui::pos2(left.max.x, full.min.y), full.max).shrink2(egui::vec2(22.0, 16.0));
        let foot = 46.0;
        let mut main = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(right.min, right.max - egui::vec2(0.0, foot))));
        if slim {
            crate::arabic::field(&mut main, &mut u.prefs.find, "Search settings", right.width() - 20.0, 14.0);
            main.add_space(4.0);
        }
        content(&mut main, p, s, u, pipe, hz);
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(egui::pos2(right.min.x, right.max.y - 34.0), right.max)).layout(Layout::right_to_left(Align::Center)));
        bar.spacing_mut().button_padding = egui::vec2(16.0, 7.0);
        save = bar.add(egui::Button::new(RichText::new("Save").size(15.0).color(Color32::BLACK)).fill(accent())).clicked();
        cancel = bar.button(RichText::new("Cancel").size(15.0)).on_hover_text("Undoes everything changed since this window was opened").clicked();
        bar.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let page = u.prefs.page;
            let t = if u.prefs.sure { "Really reset everything?" } else { "Reset all" };
            let this = format!("Reset {}", PAGES[page].1.to_lowercase());
            let wide = |t: &str| look::width(ui, t, FontId::proportional(13.5)) + 40.0;
            let named = wide(&this) + wide(t) < ui.available_width();
            if u.prefs.find.is_empty() {
                let b = if named { ui.button(RichText::new(&this).size(13.5)) } else { ui.button(look::ic(look::icon::UNDO, 13.5)).on_hover_text(&this) };
                if b.clicked() {
                    reset(page, p, s);
                }
            }
            let b = ui.button(RichText::new(t).size(13.5).color(if u.prefs.sure { accent() } else { Color32::from_gray(200) })).on_hover_text("Your library, names, pictures and watch history stay.");
            if b.clicked() {
                if std::mem::replace(&mut u.prefs.sure, true) {
                    (0..PAGES.len()).for_each(|i| reset(i, p, s));
                    u.prefs.sure = false;
                }
            } else if u.prefs.sure && ui.input(|i| i.pointer.any_click()) {
                u.prefs.sure = false;
            }
        });
    });
    u.sub_effects = s.sub_effects;
    if cancel {
        if let Some((mut old, subs)) = u.prefs.before.take() {
            old.keep_notes(s);
            let decode = old.hw_decode != s.hw_decode;
            *s = old;
            // Another film may have begun since then, and these were not for it.
            s.look_up(u.picture_of.as_deref());
            u.sub_effects = s.sub_effects;
            p.subs.set_general(subs);
            if decode && p.media.is_some() {
                p.reopen(s);
            }
        }
        (u.prefs.open, u.prefs.catching) = (false, None);
    } else if save || (m.should_close() && u.prefs.catching.is_none()) {
        (u.prefs.open, u.prefs.before) = (false, None);
    }
}

fn sections(ui: &mut Ui, u: &mut UiState, slim: bool) {
    if !slim {
        ui.label(RichText::new("Preferences").font(look::title(23.0)).color(look::TEXT));
        ui.add_space(8.0);
        crate::arabic::field(ui, &mut u.prefs.find, "Search settings", ui.available_width(), 14.0);
        ui.add_space(8.0);
    }
    ui.spacing_mut().item_spacing.y = 4.0;
    for (i, (icon, name, _)) in PAGES.iter().enumerate() {
        let here = i == u.prefs.page && u.prefs.find.is_empty();
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), Sense::click());
        let draw = ui.painter();
        if here || resp.hovered() {
            draw.rect_filled(r, 8.0, if here { look::current() } else { look::RAISED });
        }
        let color = if here { accent() } else { Color32::from_gray(205) };
        draw.text(egui::pos2(if slim { r.center().x } else { r.min.x + 25.0 }, r.center().y), Align2::CENTER_CENTER, icon, look::icons(17.0), color);
        if !slim {
            draw.text(egui::pos2(r.min.x + 48.0, r.center().y), Align2::LEFT_CENTER, name, FontId::proportional(15.0), if here { Color32::WHITE } else { Color32::from_gray(215) });
        }
        let resp = if slim { resp.on_hover_text(*name) } else { resp };
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            u.prefs.page = i;
            (u.prefs.catching, u.prefs.note) = (None, None);
            u.prefs.find.clear();
        }
    }
}

fn content(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) {
    let find = u.prefs.find.trim().to_lowercase();
    let page = u.prefs.page;
    let (title, about) = if find.is_empty() { (PAGES[page].1.to_string(), PAGES[page].2.to_string()) } else { ("Search".into(), format!("Settings with \"{}\"", shown(u.prefs.find.trim()))) };
    ui.label(RichText::new(title).font(look::title(26.0)).color(look::TEXT));
    ui.label(RichText::new(about).size(13.5).color(DIM));
    ui.add_space(6.0);
    let target = u.pad.target();
    egui::ScrollArea::vertical().id_salt(("settings", page, find.is_empty())).auto_shrink(false).show(ui, |ui| {
        ui.set_width(ui.available_width() - 12.0); // beside the scroll bar
        ui.spacing_mut().item_spacing.y = 6.0;
        let mut r = Rows { find: &find, section: "", head: None, any: false };
        let pages: Vec<usize> = if find.is_empty() { vec![page] } else { (0..PAGES.len()).collect() };
        for i in pages {
            if !find.is_empty() {
                r.section = PAGES[i].1;
                r.head(PAGES[i].1);
            }
            match i {
                0 => interface(ui, &mut r, s),
                1 => playback(ui, &mut r, s),
                2 => audio(ui, &mut r, p, s, u, pipe, hz),
                3 => video(ui, &mut r, p, s, u, pipe, hz),
                4 => subtitles(ui, &mut r, p, s, u),
                5 => keys(ui, &mut r, s, u),
                6 => controller(ui, &mut r, s, u),
                _ => files(ui, &mut r, p, s, u),
            }
        }
        if !r.any {
            ui.add_space(20.0);
            ui.label(RichText::new("Nothing is called that. Try another word.").size(15.0).color(DIM));
        }
        ui.add_space(8.0);
        crate::couch::follow_at(ui, target);
    });
}

/// Of the interface, each in itself.
pub fn languages() -> Vec<(&'static str, String)> {
    // Chinese, Japanese and Korean letters are drawn only while that language is chosen (see look.rs).
    let own = crate::lang::LANGUAGES.iter().map(|l| {
        let far = ["zh", "ja", "ko"].contains(&l.0) && crate::lang::code() != l.0;
        (l.0, if l.0 == "ar" { shown(l.1).into_owned() } else { crate::lang::literal(if far { l.2 } else { l.1 }) })
    });
    std::iter::once(("", "Automatic".to_string())).chain(own).collect()
}

fn interface(ui: &mut Ui, r: &mut Rows, s: &mut Settings) {
    r.head("Look");
    // Each language in the list is written in itself, so it is found without understanding the rest.
    r.row(ui, "Language", "Menus, texts and the direction they are read in", |ui| {
        let all = languages();
        let all: Vec<(String, &str)> = all.iter().map(|x| (x.0.to_string(), x.1.as_str())).collect();
        pick(ui, "language of the menus", &mut s.language, &all);
    });
    r.row(ui, "Size of menus and text", "Larger is easier to read from the couch", |ui| pick(ui, "scale", &mut s.ui_scale, &[(1.0, "100%"), (1.1, "110%"), (1.25, "125%"), (1.5, "150%"), (1.75, "175%")]));
    r.row(ui, "Interface colour", "Of buttons, progress and what is chosen. Orange is the player's own.", |ui| _ = look::swatches(ui, &mut s.accent));
    r.switch(ui, "Pictures above the time bar", "Shows a moment before you go there", &mut s.thumbnails);
    r.switch(ui, "Chapter marks on the time bar", "Small lines where chapters begin", &mut s.chapter_marks);
    r.switch(ui, "Show the title when paused", "Series, episode and time left after a few seconds", &mut s.pause_title);
    r.switch(ui, "Statistics over the picture", "Frame rate, decoding and skipped frames", &mut s.show_stats);
    r.switch(ui, "One button for episodes and the playlist", "During a series it shows its episodes; otherwise the files you opened.", &mut s.one_list);
    r.head("Start page");
    r.switch(ui, "Large scene of the last film", "Where you stopped, with the button to go on", &mut s.hero);
    r.switch(ui, "Library", "All series and films of your folders", &mut s.show_library);
    r.switch(ui, "Moving previews", "Cards grow and play scenes you have already seen", &mut s.previews);
    r.switch(ui, "Button for the box of features", "Also in the bar below the film. Without it the box is in the Tools menu.", &mut s.box_button);
    r.head("Window");
    r.switch(ui, "Start films in full screen", "", &mut s.start_full);
    r.switch(ui, "Pause when minimised", "Goes on when the window is back", &mut s.pause_minimized);
    r.switch(ui, "Open everything in this window", "Files opened from a folder go to the player that is already open", &mut s.one_window);
    r.switch(ui, "Stay ready after closing", "The closed window opens again at once. Quit always ends the player.", &mut s.keep_ready);
    r.switch(ui, "Tell me about new versions", "Asks GitHub once a day for the newest version. Nothing is downloaded by itself.", &mut s.updates);
}

fn playback(ui: &mut Ui, r: &mut Rows, s: &mut Settings) {
    r.head("Series");
    r.switch(ui, "Suggest the next episode", "Near the end of an episode", &mut s.suggest_next);
    let on = s.suggest_next;
    r.row(ui, "Start it by itself", "When this one ends, unless you say no", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut s.auto_next)));
    r.row(ui, "Suggest it before the end", "Where the closing credits are not marked", |ui| _ = ui.add_enabled(on, Slider::new(&mut s.next_lead, 10.0..=180.0).step_by(5.0).fixed_decimals(0).suffix(" s")));
    r.switch(ui, "Offer to skip the intro", "Found by comparing the sound of two episodes", &mut s.skip_intro);
    let on = s.skip_intro;
    r.row(ui, "Skip it without asking", "", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut s.auto_skip)));
    r.head("Jumps");
    r.row(ui, "Jump", "Left and Right, and the cross of the controller", |ui| _ = ui.add(Slider::new(&mut s.jump, 5.0..=60.0).step_by(5.0).fixed_decimals(0).suffix(" s")));
    r.row(ui, "Short jump", "With Shift", |ui| _ = ui.add(Slider::new(&mut s.jump_short, 1.0..=15.0).step_by(1.0).fixed_decimals(0).suffix(" s")));
    r.row(ui, "Long jump", "With Ctrl", |ui| _ = ui.add(Slider::new(&mut s.jump_long, 30.0..=600.0).step_by(30.0).fixed_decimals(0).suffix(" s")));
    r.head("When a film ends");
    r.row(ui, "Repeat", "", |ui| pick(ui, "loop", &mut s.loop_mode, &[(0, "No"), (1, "This file"), (2, "The whole list")]));
    r.head("Sleep timer");
    r.switch(ui, "Sleep timer", "The film pauses by itself after a while, or ends with the episode", &mut s.sleep_timer);
    let on = s.sleep_timer;
    r.row(ui, "Then let the computer sleep", "After half a minute in which you can say no", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut s.sleep_pc)));
    r.head("Memory");
    r.switch(ui, "Remember what I watch", "To go on where you stopped. Kept only on this computer.", &mut s.remember);
}

fn audio(ui: &mut Ui, r: &mut Rows, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) {
    p.look_for_devices(Duration::from_secs(3));
    r.head("Output");
    r.row(ui, "Device", "When it is unplugged, Windows' choice stands in", |ui| {
        let now = s.audio_device.clone().unwrap_or("What Windows uses".into());
        egui::ComboBox::from_id_salt("device").width(260.0).truncate().selected_text(shown(&now)).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.audio_device, None, "What Windows uses");
            for d in &p.devices {
                ui.selectable_value(&mut s.audio_device, Some(d.clone()), crate::lang::literal(d));
            }
        });
    });
    r.row(ui, "Volume", "Above 100% makes quiet films louder", |ui| {
        let mut v = s.volume * 100.0;
        if ui.add(Slider::new(&mut v, 0.0..=150.0).suffix("%").fixed_decimals(0)).changed() {
            (s.volume, s.muted) = (v / 100.0, false);
        }
    });
    r.head("Balance");
    r.switch(ui, "Volume levelling", "Balances quiet dialogue and loud scenes", &mut s.normalize);
    r.row(ui, "Delay", "When sound and picture do not fit", |ui| _ = ui.add(Slider::new(&mut s.audio_delay, -2.0..=2.0).step_by(0.01).suffix(" s")));
    r.row(ui, "Surround sound", "Films with 5.1 or 7.1. Automatic uses your speakers, or places the sound around your head in headphones.", |ui| pick(ui, "surround", &mut s.surround, &crate::ui::SURROUND));
    if r.wanted(&["Surround sound"]) {
        crate::ui::surround_note(ui, p, s);
    }
    r.switch(ui, "Equaliser", "Ten bands, with presets", &mut s.eq_on);
    if s.eq_on || !r.find.is_empty() {
        r.block(ui, "Bands", "equaliser bass voice rock night preamp", true, |ui| tech_tab(ui, 4, p, s, u, pipe, hz));
    }
}

fn video(ui: &mut Ui, r: &mut Rows, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) {
    r.head("HDR");
    r.switch(ui, "HDR on HDR screens", "HDR films keep their full brightness and colours when the screen shows HDR.", &mut s.hdr_out);
    if r.wanted(&["HDR on HDR screens"]) {
        crate::ui::hdr_note(ui, s, u);
    }
    r.head("Picture quality");
    r.switch(ui, "Picture settings for each series", "Every series, and all films together, keep the settings made while they play.", &mut s.own_picture);
    if r.wanted(&["Picture settings for each series"]) {
        crate::ui::picture_note(ui, p, s);
    }
    r.block(ui, "Upscaling", "rtx super resolution anime4k fsr nis lanczos bilinear sharpness compare", true, |ui| tech_tab(ui, 0, p, s, u, pipe, hz));
    r.block(ui, "Frame generation", "extra pictures smooth motion blend optical flow rate", false, |ui| tech_tab(ui, 1, p, s, u, pipe, hz));
    r.block(ui, "Restoration", "clean-up denoise noise reduction banding sharpen deinterlace noise", false, |ui| tech_tab(ui, 2, p, s, u, pipe, hz));
    r.block(ui, "Colour", "brightness contrast saturation gamma hue hdr peak", false, |ui| tech_tab(ui, 3, p, s, u, pipe, hz));
    r.head("Decoding");
    let mut hw = s.hw_decode;
    r.switch(ui, "Decode on the graphics card", "Off only when a file shows faults", &mut hw);
    if hw != s.hw_decode {
        s.hw_decode = hw;
        if p.media.is_some() {
            p.reopen(s);
        }
    }
    r.head("Small window");
    r.row(ui, "Width", "Of the window above all others", |ui| _ = ui.add(Slider::new(&mut s.mini, 280..=1200).step_by(20.0).suffix(" px")));
    r.head("Clips");
    r.switch(ui, "Cut out clips", "Saves a part of the film as a video to send to others", &mut s.clips);
    let on = s.clips;
    r.row(ui, "Subtitles in clips", "As you see them while watching", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut s.clip_subs)));
    r.row(ui, "Folder of the clips", &crate::lang::literal(&crate::clip::folder().to_string_lossy()), |ui| {
        if ui.add_enabled(crate::clip::folder().is_dir(), egui::Button::new("Open")).clicked() {
            crate::assoc::open_folder(&crate::clip::folder());
        }
    });
    r.head("Snapshots");
    r.row(ui, "Folder", &crate::lang::literal(&crate::app::snapshot_folder(s).to_string_lossy()), |ui| {
        if ui.button("Choose...").clicked() {
            u.actions.push(Action::SnapshotFolder);
        }
        if s.snapshots.is_some() && ui.button("Usual").clicked() {
            s.snapshots = None;
        }
    });
}

fn subtitles(ui: &mut Ui, r: &mut Rows, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let mut g = p.subs.general();
    let old = g.clone();
    r.head("Finding them");
    r.switch(ui, "Automatic subtitles", "From next to the film, inside it, the desktop and the downloads", &mut g.auto);
    let on = g.auto;
    r.row(ui, "First choice", "Others follow when there are none in it", |ui| {
        ui.add_enabled_ui(on, |ui| {
            egui::ComboBox::from_id_salt("language").width(230.0).selected_text(&g.language).show_ui(ui, |ui| {
                for l in crate::subtrack::language_names() {
                    ui.selectable_value(&mut g.language, l.to_string(), l);
                }
            });
        });
    });
    r.row(ui, "Look inside zip files", "Also rar and 7z", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut g.options.archives)));
    r.row(ui, "Films and special episodes", "Not only numbered episodes", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut g.options.extras)));
    r.row(ui, "Time them by the speech", "Every episode on its own", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut g.options.check)));
    r.switch(ui, "Find subtitles online", "A button that searches OpenSubtitles.com. It needs your own free account.", &mut s.online_subs);
    r.head("Usual look");
    if p.subs.own_style() {
        let name = shown(&p.subs.title).into_owned();
        r.row(ui, &format!("{name} has a look of its own"), "What you set here does not show there", |ui| {
            if ui.button("Use the usual look").clicked() {
                p.subs.drop_style();
            }
        });
    }
    if u.prefs.fonts.is_empty() {
        u.prefs.fonts = crate::draw::font_names();
    }
    let st = &mut g.style;
    r.row(ui, "Font", "For everything without a look of its own", |ui| {
        egui::ComboBox::from_id_salt("usual font").width(230.0).selected_text(shown(&st.font)).show_ui(ui, |ui| {
            for f in &u.prefs.fonts {
                ui.selectable_value(&mut st.font, f.clone(), crate::lang::literal(f));
            }
        });
    });
    r.row(ui, "Size", "", |ui| _ = ui.add(Slider::new(&mut st.size, crate::subtrack::SIZES).fixed_decimals(2)));
    r.row(ui, "Height", "0 at the bottom, 1 at the top", |ui| _ = ui.add(Slider::new(&mut st.height, 0.0..=1.0).fixed_decimals(2)));
    r.row(ui, "Outline", "", |ui| _ = ui.add(Slider::new(&mut st.outline, 0.0..=3.0).fixed_decimals(2)));
    r.row(ui, "Shadow", "", |ui| _ = ui.add(Slider::new(&mut st.shadow, 0.0..=3.0).fixed_decimals(2)));
    r.row(ui, "Background", "A dark box behind the text", |ui| _ = ui.add(Slider::new(&mut st.back, 0.0..=1.0).fixed_decimals(2)));
    r.row(ui, "Colours", "Text and outline", |ui| {
        ui.color_edit_button_srgb(&mut st.outline_color);
        ui.color_edit_button_srgb(&mut st.color);
    });
    r.switch(ui, "Bold", "", &mut st.bold);
    r.head("Anime and films for the deaf");
    r.switch(ui, "Use the file's own styling", "Fonts and colours set by the subtitle itself", &mut st.file_style);
    r.switch(ui, "Signs and effects", "Text that moves, turns, fades or is drawn", &mut s.sub_effects);
    r.switch(ui, "Hide [sounds] and speaker names", "", &mut st.hide_sounds);
    if g != old {
        p.subs.set_general(g);
    }
}

fn keys(ui: &mut Ui, r: &mut Rows, s: &mut Settings, u: &mut UiState) {
    if let Some(n) = u.prefs.note.as_ref().filter(|_| r.find.is_empty()) {
        ui.label(RichText::new(n).size(13.5).color(GOOD));
    }
    for (g, group) in hotkeys::GROUPS.iter().enumerate() {
        if r.find.is_empty() {
            r.head(group);
        }
        for (c, _, name, _) in hotkeys::ALL.iter().filter(|l| l.1 == g) {
            let now = hotkeys::listed(s, *c);
            if !r.wanted(&[name, &now]) {
                continue;
            }
            r.begin(ui);
            let waiting = u.prefs.catching == Some(*c);
            Frame::new().fill(Color32::from_gray(if waiting { 46 } else { 34 })).corner_radius(7.0).inner_margin(Margin::symmetric(14, 5)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                line(ui, name, "", 290.0, |ui| {
                        if hotkeys::changed(s, *c) {
                            if ui.button(look::ic(look::icon::UNDO, 13.0)).on_hover_text("The key it had from the start").clicked() {
                                hotkeys::reset(s, *c);
                            }
                        } else {
                            ui.add_space(30.0);
                        }
                        let text = if waiting { "Press a key...".to_string() } else if now.is_empty() { "none".into() } else { crate::lang::literal(&now) };
                        let b = egui::Button::new(RichText::new(text).font(look::title(14.0)).color(if waiting { Color32::BLACK } else if now.is_empty() { DIM } else { Color32::WHITE })).fill(if waiting { accent() } else { Color32::from_gray(52) }).min_size(egui::vec2(150.0, 27.0));
                        let b = ui.add(b).on_hover_text("Click, then press the new key. Esc: leave it. Delete: no key.");
                        if b.clicked() && !u.prefs.caught {
                            u.prefs.catching = (!waiting).then_some(*c);
                            u.prefs.note = None;
                        }
                });
            });
        }
    }
}

/// The key the user presses for a command.
fn catch(ctx: &egui::Context, s: &mut Settings, u: &mut UiState) {
    u.prefs.caught = false;
    let Some(c) = u.prefs.catching.filter(|_| !u.pad.typed) else { return };
    // The press that asked for it may still be on its way.
    let pressed = ctx.input_mut(|i| {
        let mut found = None;
        if i.events.iter().any(|e| matches!(e, egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_))) {
            return Some(None);
        }
        i.events.retain(|e| match e {
            egui::Event::Key { key, pressed: true, modifiers, repeat: false, .. } => {
                found = Some(Some((*key, *modifiers)));
                false
            }
            _ => true,
        });
        found
    });
    let Some(pressed) = pressed else { return };
    u.prefs.catching = None;
    u.prefs.caught = true;
    let Some((key, m)) = pressed else {
        u.prefs.note = Some("Ctrl with C, X or V is for copying. Choose another key.".into());
        return;
    };
    let name = |c: Cmd| hotkeys::ALL.iter().find(|l| l.0 == c).map_or("", |l| l.2);
    match key {
        Key::Escape => {}
        Key::Delete => {
            hotkeys::clear(s, c);
            u.prefs.note = Some(format!("\"{}\" has no key now", name(c)));
        }
        _ => {
            let k = Combo::of(key, &m);
            let old = hotkeys::assign(s, c, &k);
            u.prefs.note = Some(match old {
                Some(o) => format!("{k} is now \"{}\". It no longer does \"{}\".", name(c), name(o)),
                None => format!("{k} is now \"{}\"", name(c)),
            });
        }
    }
}

fn controller(ui: &mut Ui, r: &mut Rows, s: &mut Settings, u: &mut UiState) {
    let state = match &u.pad.here {
        Some(i) => format!("{} is connected", i.name),
        None if s.pad => "None is connected. It is found by itself, by cable or wireless.".into(),
        None => "Switched off".into(),
    };
    r.row(ui, "Use a controller", &state, |ui| _ = switch(ui, &mut s.pad));
    let on = s.pad;
    r.row(ui, "Vibration", "Small ticks while moving and at chapters", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut s.pad_rumble)));
    r.row(ui, "Show what the buttons do", "In the bar at the bottom", |ui| _ = ui.add_enabled_ui(on, |ui| switch(ui, &mut s.pad_hints)));
    r.row(ui, "All buttons", "A picture of the controller that lights up with every button", |ui| {
        if ui.button("Show").clicked() {
            u.pad.explain();
        }
    });
}

fn files(ui: &mut Ui, r: &mut Rows, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    r.head("Extras");
    r.switch(ui, "DVD and Blu-ray", "Discs, their folders and ISO files. In the menu Tools > Extras.", &mut s.discs);
    r.switch(ui, "Record streams", "Keeps a stream from the network as a file. In the menu Tools > Extras.", &mut s.record);
    r.switch(ui, "Play on the TV", "For Chromecast and Google TV. In the menu Tools > Extras.", &mut s.tv);
    r.head("Library folders");
    let mut gone = None;
    u.home.shelf.watch(s);
    for (i, f) in s.library.iter().enumerate() {
        let there = u.home.shelf.connected(f);
        if there.is_none() {
            ui.ctx().request_repaint_after(Duration::from_millis(200)); // until its drive has answered
        }
        r.row(ui, &crate::lang::literal(f), if there == Some(false) { "Not connected" } else { "" }, |ui| {
            if ui.button("Remove").on_hover_text("The files stay where they are").clicked() {
                gone = Some(i);
            }
        });
    }
    if let Some(i) = gone {
        s.library.remove(i);
    }
    r.row(ui, "Add folders", "Everything in them appears in the library", |ui| {
        if ui.button("Choose...").clicked() {
            u.actions.push(Action::AddFolders);
        }
    });
    r.row(ui, "Taken out of the library", "Series and films you removed with a right click. Their files were never touched.", |ui| {
        let n = crate::library::hidden();
        if ui.add_enabled(n > 0, egui::Button::new(format!("Bring back all ({n})"))).clicked() {
            crate::library::show_all();
        }
    });
    r.head("Windows");
    let known = crate::assoc::known();
    r.row(ui, "Open videos with a double click", if known { "Known to Windows. Pick Rust Video Player there for every kind of file." } else { "Windows asks you to pick the player yourself, once" }, |ui| {
        if ui.button(if known { "Choose again..." } else { "Set up..." }).clicked() {
            u.actions.push(Action::Register);
        }
        if known && ui.button("Take it back").clicked() {
            crate::assoc::unregister();
        }
    });
    r.head("Kept on this computer");
    let n = p.history.count();
    r.row(ui, "Watch history", &format!("{n} films and episodes"), |ui| {
        let sure = u.prefs.sure_clear;
        let b = egui::Button::new(if sure { RichText::new("Really clear it?").color(accent()) } else { RichText::new("Clear") });
        if ui.add_enabled(n > 0, b).on_hover_text("Forgets where you stopped in every film. Cancel does not bring it back.").clicked() {
            u.prefs.sure_clear = !sure;
            if sure {
                p.history.clear();
            }
        }
    });
    if let Some(d) = p.history.folder() {
        r.row(ui, "Folder of the player", &crate::lang::literal(&d.to_string_lossy()), |ui| {
            if ui.button("Open").clicked() {
                u.actions.push(Action::ShowData);
            }
        });
    }
}

/// One section as it was from the start. What the user made, such as the library, is not a setting and stays.
fn reset(page: usize, p: &mut Player, s: &mut Settings) {
    let d = Settings::default();
    macro_rules! back {
        ($($f:ident),*) => {{ $(s.$f = d.$f.clone();)* }};
    }
    match page {
        0 => back!(language, ui_scale, accent, one_list, thumbnails, chapter_marks, pause_title, show_stats, show_library, hero, box_button, previews, start_full, pause_minimized, one_window, keep_ready, updates),
        1 => back!(suggest_next, auto_next, next_lead, skip_intro, auto_skip, jump, jump_short, jump_long, loop_mode, sleep_timer, sleep_pc, remember),
        2 => back!(audio_device, normalize, surround, audio_delay, eq_on, eq_preamp, eq),
        3 => {
            let old = s.hw_decode;
            back!(own_picture, upscaler, upscaler_kept, upscale_sharpness, anime_size, true_colors, framegen, fg_rate, denoise, deband, sharpen, deinterlace, hdr_peak, hdr_out, brightness, contrast, saturation, hue, gamma, hw_decode, mini, clips, clip_subs, snapshots);
            if old != s.hw_decode && p.media.is_some() {
                p.reopen(s);
            }
        }
        4 => {
            back!(sub_effects, online_subs);
            p.subs.set_general(crate::subtrack::General::default());
        }
        5 => back!(keys),
        6 => back!(pad, pad_rumble, pad_hints),
        _ => {}
    }
}
