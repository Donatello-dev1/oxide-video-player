//! "Continue watching" on the empty screen, and the list of a series' episodes.
use crate::app::{Action, UiState};
use crate::arabic::shown;
use crate::episodes::{self, Episode};
use crate::history::{cards, Card};
use crate::player::Player;
use crate::preview::{scenes, Preview};
use crate::settings::Settings;
use crate::look::{self, icon, TEXT};
use crate::ui::{accent, GOOD};
use egui::{Align2, Color32, FontId, Rect, RichText, Sense, TextureHandle, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Work that reads folders, done away from the interface thread.
struct Task<T>(Receiver<T>);
impl<T: Send + 'static> Task<T> {
    fn new(f: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || drop(tx.send(f())));
        Self(rx)
    }

    /// Work that tells what it knows so far, and more later.
    fn telling(f: impl FnOnce(&dyn Fn(T)) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || f(&|x| drop(tx.send(x))));
        Self(rx)
    }
}

#[derive(Default)]
pub struct Home {
    cards: Vec<Card>,
    cards_task: Option<Task<Vec<Card>>>,
    /// What there is to go on with has been looked up, at least on the drives that answer.
    looked: bool,
    /// When it was last seen whether another window has noted something.
    followed: Option<Instant>,
    revision: u64,
    pictures: HashMap<String, Option<TextureHandle>>,
    /// Series whose episodes are listed when nothing is playing.
    chosen: Option<String>,
    list_for: String,
    list: Vec<(PathBuf, Episode)>,
    list_task: Option<Task<Vec<(PathBuf, Episode)>>>,
    /// The card under the mouse, since when, and its scenes once it stayed there a moment.
    hot: Option<(String, Instant)>,
    preview: Option<Preview>,
    /// The mouse rests on the large scene, not on the card of the same film below it.
    on_scene: bool,
    pub shelf: crate::shelf::Shelf,
    /// The large scene of the last film: what it shows, its work, and the picture since when.
    scene: Option<(String, Option<Task<Option<egui::ColorImage>>>, Option<(TextureHandle, Instant)>)>,
    /// Show every card although the library follows below.
    all: bool,
}

impl Home {
    /// Something is still being looked up, so keep drawing.
    pub fn busy(&self) -> bool {
        self.scene.as_ref().is_some_and(|s| s.1.is_some()) || self.cards_task.is_some() || self.list_task.is_some() || self.shelf.busy() || (self.hot.is_some() && self.preview.as_ref().is_none_or(|v| v.moving()))
    }

    /// Ends the moving preview, for when the cards are out of sight.
    pub fn still(&mut self) {
        self.hot = None;
        self.preview = None;
    }

    /// The first screen is out of sight.
    pub fn leave(&mut self) {
        self.still();
        self.shelf.rest();
    }

    /// Keeps track of the card under the mouse and starts its scenes when the mouse rests there.
    fn look_at(&mut self, c: Option<&Card>, previews: bool) {
        if self.hot.as_ref().map(|h| &h.0) != c.map(|c| &c.key) {
            self.still();
            self.hot = c.filter(|_| previews).map(|c| (c.key.clone(), Instant::now()));
        }
        let Some(c) = c.filter(|_| previews) else { return self.still() };
        if self.preview.is_none() && self.hot.as_ref().is_some_and(|h| h.1.elapsed() > Duration::from_millis(350)) {
            self.preview = Some(Preview::start(c.last.clone().into(), scenes(c.seen.0, c.seen.1)));
        }
    }

    /// A picture from a file, for the title whose picture is being chosen.
    pub fn use_picture(&mut self, i: &egui::ColorImage) {
        self.shelf.choose(Some(i));
    }

    pub fn keep_as_picture(&mut self, p: &Player, s: &Settings, film: &str, i: &egui::ColorImage) -> String {
        self.shelf.keep_as_picture(p, s, film, i)
    }

    /// Names have changed.
    pub fn read_again(&mut self) {
        self.revision = 0;
    }

    /// Textures belong to one interface context; drop them when it is rebuilt.
    pub fn forget_pictures(&mut self) {
        self.pictures.clear();
    }

    /// The same for everything, when the interface is built again.
    pub fn forget_all_pictures(&mut self) {
        self.pictures.clear();
        self.scene = None;
        self.shelf.forget_pictures();
    }

    /// The moment at which the last film was left, in full size, and how far it has faded in. Nothing from later on.
    fn scene(&mut self, ctx: &egui::Context, c: &Card) -> Option<(TextureHandle, f32)> {
        let key = format!("{} {:.0}", c.last, c.seen.0);
        if self.scene.as_ref().is_none_or(|s| s.0 != key) {
            let (film, at) = (PathBuf::from(&c.last), c.seen.0 / c.seen.1.max(1.0));
            // Finished ones would show their credits.
            let at = at.min(0.85);
            let work = move || crate::preview::telling_picture(&film, 1600, &[at, at * 0.97, at * 0.92, at * 0.85, at * 0.75]).ok();
            self.scene = Some((key, (c.seen.1 > 0.0).then(|| Task::new(work)), None));
        }
        let s = self.scene.as_mut()?;
        match s.1.as_ref().map(|t| t.0.try_recv()) {
            Some(Ok(i)) => (s.1, s.2) = (None, i.map(|i| (ctx.load_texture("scene", i, egui::TextureOptions::LINEAR), Instant::now()))),
            Some(Err(TryRecvError::Disconnected)) => s.1 = None,
            _ => {}
        }
        s.2.as_ref().map(|(t, since)| (t.clone(), (since.elapsed().as_secs_f32() / 0.35).min(1.0)))
    }

    fn refresh(&mut self, p: &mut Player) {
        if self.followed.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.followed = Some(Instant::now());
            p.history.follow();
        }
        if self.revision != p.history.revision {
            self.revision = p.history.revision;
            let seen = p.history.seen();
            self.cards_task = Some(Task::telling(move |tell| cards(seen, 24, tell)));
        }
        while let Some(r) = self.cards_task.as_ref().map(|t| t.0.try_recv()) {
            match r {
                Ok(c) => {
                    self.looked = true;
                    if self.cards != c {
                        self.cards = c;
                        self.pictures.clear();
                    }
                }
                Err(TryRecvError::Disconnected) => self.cards_task = None,
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    fn picture(&mut self, ctx: &egui::Context, p: &Player, path: &str) -> Option<TextureHandle> {
        let load = || {
            let img = crate::library::load(&p.history.picture(path)?)?;
            Some(ctx.load_texture(path, img, egui::TextureOptions::LINEAR))
        };
        self.pictures.entry(path.into()).or_insert_with(load).clone()
    }
}

const CARD: egui::Vec2 = egui::vec2(264.0, 206.0);
const GAP: f32 = 18.0;
/// Room at both sides of the page.
pub const SIDE: f32 = 44.0;
/// How much a card grows under the mouse.
const GROW: f32 = 1.12;

/// The very first screen: what to do to have something here.
pub fn welcome(ui: &mut Ui, area: Rect, s: &Settings, u: &mut UiState) {
    let folders = s.show_library;
    let (title, text) = if folders { ("Add your series and films", "Pick their folders. Everything in them appears here, with pictures, seasons and episodes.") } else { ("Drop a video here", "Or open one from a folder.") };
    let c = area.center();
    let draw = ui.painter();
    let wide = (area.width() - 60.0).min(680.0);
    draw.text(c - egui::vec2(0.0, 84.0), Align2::CENTER_CENTER, title, look::title(36.0f32.min(area.width() / 18.0)), TEXT);
    let mut job = egui::text::LayoutJob::simple(text.into(), FontId::proportional(16.0), look::DIM, wide);
    job.halign = egui::Align::Center;
    draw.galley(c - egui::vec2(0.0, 50.0), ui.fonts_mut(|f| f.layout_job(job)), look::DIM);
    let size = egui::vec2(if folders { 310.0 } else { 150.0 }, 46.0);
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("welcome").max_rect(Rect::from_center_size(c + egui::vec2(0.0, 40.0), size)).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.spacing_mut().item_spacing.x = 10.0;
    if folders {
        if look::primary(&mut row, icon::OPEN, "Add folders", 46.0).clicked() {
            u.actions.push(Action::AddFolders);
        }
        if look::quiet(&mut row, "", "Open one file", 46.0).clicked() {
            u.actions.push(Action::OpenFile);
        }
        ui.painter().text(c + egui::vec2(0.0, 92.0), Align2::CENTER_CENTER, "You can also drop a video anywhere in this window.", FontId::proportional(13.5), look::DIM);
    } else if look::primary(&mut row, icon::OPEN, "Open file", 46.0).clicked() {
        u.actions.push(Action::OpenFile);
    }
}

/// What was just taken off the page can come back.
fn undo(ui: &Ui, area: Rect, p: &mut Player) {
    let Some((name, since, left)) = p.history.forgotten() else { return };
    // Up from the edge and back to it, quicker when it goes.
    let calm = look::calm();
    let seen = if calm { 1.0 } else { (1.0 - (-9.0 * since / 0.35).exp2()).min((left / 0.16).clamp(0.0, 1.0)) };
    let low = 60.0 * (1.0 - seen);
    let shown = egui::Area::new("undo".into()).order(egui::Order::Foreground).fade_in(false).constrain(false).pivot(Align2::CENTER_BOTTOM).fixed_pos(area.center_bottom() - egui::vec2(0.0, 28.0 - low)).show(ui.ctx(), |ui| {
        ui.multiply_opacity(seen);
        egui::Frame::new().fill(look::RAISED).corner_radius(12.0).inner_margin(egui::Margin { left: 18, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(egui::vec2(60.0, 36.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{} was removed", shown(&name))).size(15.0).color(TEXT));
                ui.add_space(6.0);
                if look::quiet(ui, "", "Bring it back", 36.0).clicked() {
                    p.history.bring_back();
                }
            });
        });
    });
    if shown.response.contains_pointer() && since > 0.35 {
        p.history.wait(ui.input(|i| i.stable_dt).min(0.1));
    }
    if since < 0.4 || left < 0.4 {
        ui.ctx().request_repaint();
    } else {
        ui.ctx().request_repaint_after(Duration::from_millis(60));
    }
}

/// Fills the empty screen. Returns false when there is nothing to continue.
pub fn first_screen(ui: &mut Ui, area: Rect, p: &mut Player, s: &mut Settings, u: &mut UiState) -> bool {
    u.home.refresh(p);
    if u.pad.go_on && !u.home.shelf.open() {
        if let Some(c) = u.home.cards.first() {
            p.open_film(&c.play, s);
            return true;
        }
    }
    if crate::shelf::page(ui, area, p, s, u) {
        u.home.still();
        return true;
    }
    undo(ui, area, p);
    if u.home.cards.is_empty() && u.home.looked && (!s.show_library || s.library.is_empty()) {
        return false;
    }
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    let ui = &mut ui;
    let all = u.home.cards.clone();
    // The film of the large scene is in the row too, where one looks for it.
    let first = all.first().filter(|_| s.hero).cloned();
    let inner = area.width() - 2.0 * SIDE;
    let columns = (((inner + GAP) / (CARD.x + GAP)) as usize).max(1);
    let mut list = all.clone();
    let many = s.show_library && list.len() > columns;
    if many && !u.home.all {
        list.truncate(columns);
    }
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(GAP, 0.0);
        let mut on_scene = false;
        match &first {
            Some(c) => on_scene = hero(ui, area, c, p, s, u),
            None => {
                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 66.0), Sense::hover());
                corner(ui, r, p, s, u);
            }
        }
        egui::Frame::new().inner_margin(egui::Margin { left: SIDE as i8, right: SIDE as i8, top: 0, bottom: 30 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
            let mut places = vec![];
            if !list.is_empty() {
                if first.is_none() {
                    ui.add_space(-52.0); // beside the buttons in the corner
                }
                ui.label(RichText::new("Continue watching").font(look::title(24.0)).color(TEXT));
                for row in list.chunks(columns) {
                    ui.horizontal(|ui| places.extend(row.iter().map(|_| ui.allocate_exact_size(CARD, Sense::hover()).0)));
                }
            }
            let grown = |r: &Rect, k: f32| Rect::from_center_size(r.center(), r.size() * k);
            // A grown card covers the edges of its neighbours and keeps the mouse until it leaves.
            let same = |i: &usize| u.home.hot.as_ref().is_some_and(|h| h.0 == list[*i].key) && ui.rect_contains_pointer(grown(&places[*i], GROW));
            let focused = |i: &usize| u.pad.on && ui.memory(|m| m.has_focus(egui::Id::new(("card", &list[*i].key))));
            let hot = (0..list.len()).find(focused).or_else(|| (0..list.len()).find(same).filter(|_| !u.pad.on)).or_else(|| (0..list.len()).find(|i| !u.pad.on && ui.rect_contains_pointer(places[*i])));
            u.home.on_scene = hot.is_none() && on_scene;
            u.home.look_at(hot.map(|i| &list[i]).or(first.as_ref().filter(|_| on_scene)), s.previews);
            for i in (0..list.len()).filter(|i| Some(*i) != hot).chain(hot) {
                let on = Some(i) == hot;
                let k = if s.previews { 1.0 + (GROW - 1.0) * ui.ctx().animate_bool_with_time(egui::Id::new(("grow", &list[i].key)), on, if u.pad.by_keys() { 0.0 } else { 0.14 }) } else { 1.0 };
                let r = grown(&places[i], k);
                let mut over = ui.new_child(egui::UiBuilder::new().max_rect(r));
                if on {
                    over.set_clip_rect(ui.clip_rect().expand(22.0).intersect(area));
                }
                let press = look::Press::begin(&over);
                let resp = card(&mut over, &list[i], r, k, on, p, s, u);
                press.end(&over, &resp, 0.02);
            }
            if many && look::quiet(ui, "", &if u.home.all { "Show fewer".to_string() } else { format!("Show all {}", all.len()) }, 34.0).clicked() {
                u.home.all = !u.home.all;
            }
            if s.show_library {
                ui.add_space(8.0);
                crate::shelf::library(ui, p, s, u);
            }
        });
        crate::couch::follow(ui, u);
    });
    true
}

/// Opening and settings, at the top right of the start page, where no bar is below.
fn corner(ui: &mut Ui, r: Rect, p: &Player, s: &Settings, u: &mut UiState) {
    let at = Rect::from_min_max(egui::pos2(r.min.x + SIDE, r.min.y + 20.0), egui::pos2(r.max.x - SIDE, r.min.y + 58.0));
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("corner").max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)));
    ui.spacing_mut().item_spacing.x = 8.0;
    if look::quiet(&mut ui, icon::SETTINGS, "", 38.0).on_hover_text(crate::hotkeys::tip(s, "Preferences", crate::hotkeys::Cmd::Preferences)).clicked() {
        u.prefs.show(None, p, s);
    }
    if s.box_button && look::quiet(&mut ui, crate::features::SIGN, "Features", 38.0).on_hover_text(crate::hotkeys::tip(s, "Every switch on one page", crate::hotkeys::Cmd::Features)).clicked() {
        u.prefs.features = true;
    }
    if look::quiet(&mut ui, icon::OPEN, "Open file", 38.0).on_hover_text(crate::hotkeys::tip(s, "Or drop it anywhere on the window", crate::hotkeys::Cmd::OpenFiles)).clicked() {
        u.actions.push(Action::OpenFile);
    }
}

/// Hardly begun, there is nothing but black, titles and white so far; the picture of the series says more.
fn begun(c: &Card) -> bool {
    c.seen.0 >= 150.0
}

/// What was watched last, as a large scene with the button that goes on. Returns whether the mouse rests on the scene.
fn hero(ui: &mut Ui, area: Rect, c: &Card, p: &mut Player, s: &mut Settings, u: &mut UiState) -> bool {
    let high = (area.height() * 0.52).clamp(300.0, 680.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), high), Sense::hover());
    let begun = begun(c);
    let poster = |u: &mut UiState| if s.show_library { u.home.shelf.any_picture(&c.last) } else { None };
    let small = if begun { u.home.picture(ui.ctx(), p, &c.last) } else { poster(u) };
    let small = small.or_else(|| poster(u)).or_else(|| u.home.picture(ui.ctx(), p, &c.last));
    let large = if begun { u.home.scene(ui.ctx(), c) } else { None };
    let moving = if u.home.on_scene && u.home.hot.as_ref().is_some_and(|h| h.0 == c.key) { u.home.preview.as_mut().and_then(|v| v.picture(ui.ctx())) } else { None };
    let mut pictures = vec![];
    pictures.extend(small.as_ref().map(|t| (t, 1.0)));
    pictures.extend(large.as_ref().map(|t| (&t.0, t.1)));
    pictures.extend(moving.as_ref().map(|t| (&t.0, t.1)));
    if large.as_ref().is_some_and(|t| t.1 < 1.0) {
        ui.ctx().request_repaint();
    }
    look::scene(ui.painter(), look::scene_place(r), &pictures, 1.0);

    let wide = (r.width() * 0.46).max(300.0).min(r.width() - 2.0 * SIDE);
    let big = (high * 0.105).clamp(30.0, 62.0);
    let lay = |t: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(shown(t).into_owned(), font, color, wide);
        job.wrap.max_rows = 2;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let (title, detail) = (lay(&c.title, look::title(big), Color32::WHITE), lay(&c.detail, FontId::proportional(17.0), Color32::from_gray(205)));
    let button = 46.0;
    let block = title.size().y + 8.0 + detail.size().y + 18.0 + 5.0 + 24.0 + button;
    // Low in the scene, as the title of a film.
    let mut y = r.max.y - block - (high * 0.1).min(56.0);
    let x = r.min.x + SIDE;
    let (a, b) = (title.size().y, detail.size().y);
    ui.painter().galley(egui::pos2(x, y), title, Color32::WHITE);
    y += a + 8.0;
    ui.painter().galley(egui::pos2(x, y), detail, Color32::WHITE);
    y += b + 18.0;
    // Every episode of the season, or the film alone.
    let parts = u.home.shelf.season_of_file(&c.last).unwrap_or_else(|| vec![c.progress]);
    look::strip(ui.painter(), Rect::from_min_size(egui::pos2(x, y), egui::vec2(wide.min(720.0), 5.0)), &parts);
    y += 5.0 + 24.0;

    let row = Rect::from_min_size(egui::pos2(x, y), egui::vec2(wide, button));
    let mut ui2 = ui.new_child(egui::UiBuilder::new().id_salt("hero").max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
    ui2.spacing_mut().item_spacing.x = 10.0;
    let go = look::primary(&mut ui2, "", if c.play != c.last { "Next episode" } else { "Continue" }, button);
    if u.pad.prefer.is_none() {
        u.pad.prefer = Some(go.id);
    }
    if go.clicked() {
        // The picture is of the moment where the film goes on.
        u.flight = pictures.last().filter(|_| c.play == c.last).and_then(|x| crate::ui::Flight::start(ui.ctx(), x.0, look::scene_place(r)));
        p.open_film(&c.play, s);
    }
    let asked = u.pad.options && go.has_focus();
    if c.series && (look::quiet(&mut ui2, icon::EPISODES, "Episodes", button).clicked() || asked) && !(s.show_library && u.home.shelf.show(&c.last)) {
        u.home.chosen = Some(c.last.clone());
        u.episodes_open = true;
    }
    if look::quiet(&mut ui2, icon::CLOSE, "", button).on_hover_text("Remove from this page").clicked() {
        p.history.forget(&c.key);
    }
    corner(ui, r, p, s, u);
    !u.pad.on && ui.rect_contains_pointer(look::scene_place(r).with_max_y(y - 10.0)) && !egui::Popup::is_any_open(ui.ctx())
}

/// Draws a card into `r`, which is `k` times its normal size.
#[allow(clippy::too_many_arguments)]
fn card(ui: &mut Ui, c: &Card, r: Rect, k: f32, hot: bool, p: &mut Player, s: &Settings, u: &mut UiState) -> egui::Response {
    let resp = ui.interact(r, egui::Id::new(("card", &c.key)), Sense::click());
    if k > 1.0 {
        let seen = (k - 1.0) / (GROW - 1.0);
        ui.painter().rect_filled(r.expand(8.0 * seen), 12.0, look::SURFACE.gamma_multiply(seen));
    }
    let draw = ui.painter().with_clip_rect(r.expand(1.0).intersect(ui.clip_rect()));
    let pic = Rect::from_min_size(r.min, egui::vec2(r.width(), r.width() * 9.0 / 16.0));
    // Cover the frame, trimming whichever side is too long.
    let cover = |t: &TextureHandle, tint: Color32| {
        crate::shelf::cover(&draw, t, pic, 8.0, tint);
    };
    // What was only marked as watched has no picture of its own.
    let poster = |u: &mut UiState| if s.show_library { u.home.shelf.any_picture(&c.last) } else { None };
    let own = if begun(c) { None } else { poster(u) };
    let pic_of = own.or_else(|| u.home.picture(ui.ctx(), p, &c.last)).or_else(|| poster(u));
    let flies = pic_of.clone().filter(|_| c.play == c.last);
    let has_picture = pic_of.is_some();
    match pic_of {
        Some(t) => cover(&t, Color32::from_gray(if hot { 255 } else { 225 })),
        None => _ = draw.rect_filled(pic, 8.0, look::SURFACE),
    }
    let moving = if hot { u.home.preview.as_mut().and_then(|v| v.picture(ui.ctx())) } else { None };
    if let Some((t, seen)) = &moving {
        cover(t, Color32::WHITE.gamma_multiply(*seen));
    }
    // The sign would sit in the middle of the scenes.
    if (hot && moving.is_none()) || !has_picture && moving.is_none() {
        draw.circle_filled(pic.center(), 24.0, Color32::from_black_alpha(180));
        look::play_sign(&draw, pic.center(), 18.0, false, accent());
    }
    if c.progress > 0.0 {
        look::strip(&draw, Rect::from_min_size(egui::pos2(r.min.x, pic.max.y + 7.0 * k), egui::vec2(r.width(), 4.0)), &[c.progress]);
    }
    let line = |text: &str, font: FontId, color: Color32, y: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(shown(text).into_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 4.0 * k);
        draw.galley(egui::pos2(r.min.x + 1.0, pic.max.y + y * k), ui.fonts_mut(|f| f.layout_job(job)), Color32::WHITE);
    };
    line(&c.title, look::semi(15.5 * k), TEXT, 15.0);
    line(&c.detail, FontId::proportional(12.5 * k), look::DIM, 37.0);
    let mut open = resp.clicked();
    let asked = u.pad.options && resp.has_focus();
    if c.series && (hot || asked) {
        let b = Rect::from_min_size(pic.min + egui::vec2(8.0, 8.0), egui::vec2(110.0, 32.0));
        // A child of its own, so that it does not move where the next card goes.
        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(b));
        if look::quiet_for(&mut over, icon::EPISODES, "Episodes", 32.0, Sense::CLICK).clicked() || asked {
            if !(s.show_library && u.home.shelf.show(&c.last)) {
                u.home.chosen = Some(c.last.clone());
                u.episodes_open = true;
            }
            open = false;
        }
    }
    resp.context_menu(|ui| {
        if ui.button("Remove from this list").clicked() {
            p.history.forget(&c.key);
            ui.close();
        }
    });
    if open {
        u.flight = flies.and_then(|t| crate::ui::Flight::start(ui.ctx(), &t, pic));
        p.open_film(&c.play, s);
    }
    resp
}

/// All episodes of the series that is playing, or of the one picked on the empty screen.
pub fn episode_list(ui: &mut Ui, p: &mut Player, s: &Settings, u: &mut UiState) {
    let current = p.current().map(str::to_string);
    let Some(anchor) = current.clone().or_else(|| u.home.chosen.clone()) else {
        ui.weak("Play an episode to see the rest of its series here.");
        return;
    };
    let target = u.pad.target();
    let h = &mut u.home;
    if h.list_for != anchor {
        let known = h.list.iter().any(|(f, _)| f.as_os_str() == anchor.as_str());
        h.list_for = anchor.clone();
        if !known {
            h.list.clear();
            let a = anchor.clone();
            h.list_task = Some(Task::new(move || episodes::all(Path::new(&a))));
        }
    }
    if let Some(l) = h.list_task.as_ref().and_then(|t| t.0.try_recv().ok()) {
        h.list = l;
        h.list_task = None;
    }
    let title = episodes::show(Path::new(&anchor)).map_or("Episodes".to_string(), |x| x.1);
    ui.add(egui::Label::new(RichText::new(shown(&title)).font(look::title(19.0)).color(TEXT)).truncate());
    if h.list_task.is_some() {
        ui.spinner();
        return;
    }
    if h.list.is_empty() {
        ui.weak("No numbered episodes were found next to this file.");
        return;
    }
    let mut open = None;
    let mut season = u32::MAX;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for (f, e) in &h.list {
            if e.season != season {
                season = e.season;
                if season > 0 {
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("Season {season}")).color(Color32::from_gray(160)));
                }
            }
            let path = f.to_string_lossy();
            let here = current.as_deref() == Some(&*path);
            let seen = p.history.get(&path);
            let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click());
            let fill = if here { look::current() } else if resp.hovered() { look::RAISED } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(r, 6.0, fill);
            let color = if here { accent() } else { Color32::from_gray(225) };
            ui.painter().text(r.left_center() + egui::vec2(12.0, 0.0), Align2::LEFT_CENTER, format!("Episode {}", e.number), FontId::proportional(14.5), color);
            let right = r.right_center() - egui::vec2(12.0, 0.0);
            match seen {
                Some(x) if x.done() => {
                    ui.painter().text(right, Align2::RIGHT_CENTER, "watched", FontId::proportional(12.5), GOOD);
                }
                Some(x) if x.time >= 30.0 => {
                    let bar = Rect::from_min_size(egui::pos2(right.x - 60.0, right.y - 2.0), egui::vec2(60.0, 4.0));
                    ui.painter().rect_filled(bar, 2.0, Color32::from_gray(70));
                    ui.painter().rect_filled(Rect::from_min_size(bar.min, egui::vec2(60.0 * x.fraction(), 4.0)), 2.0, accent());
                }
                _ => {}
            }
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if resp.on_hover_text(crate::lang::literal(&name)).clicked() && !here {
                open = Some(path.into_owned());
            }
        }
        crate::couch::follow_at(ui, target);
    });
    if let Some(f) = open {
        p.open_film(&f, s);
    }
}
