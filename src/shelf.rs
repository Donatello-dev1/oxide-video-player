//! The library on the start page, and the page of one series.
use crate::app::{Action, UiState};
use crate::arabic::shown;
use crate::history::Seen;
use crate::library::{self, Artist, Entry, Job, Reach, Stock, Title, Watch, EXTRA};
use crate::player::Player;
use crate::settings::Settings;
use crate::look::{self, icon};
use crate::ui::{accent, GOOD};
use egui::{Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, TextureHandle, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DIM: Color32 = look::DIM;
const GAP: f32 = 18.0;

/// What was found in the folders, sorted, and which of them could be reached.
type Look = (Stock, Vec<Title>, Vec<Reach>);

/// How long the drives may take to answer before the first picture is drawn. Those that are awake need far less.
const MOMENT: Duration = Duration::from_millis(60);

#[derive(Default)]
pub struct Shelf {
    /// Shared with whoever draws them, as there may be thousands.
    titles: Rc<Vec<Title>>,
    /// Folders the titles come from, to notice a change.
    folders: Vec<String>,
    looked: Option<Instant>,
    looking: Option<Receiver<Look>>,
    known: Stock,
    /// It differs from what is kept in the file.
    unsaved: bool,
    artist: Option<Artist>,
    pictures: HashMap<String, Option<TextureHandle>>,
    wanted: Vec<Job>,
    seen: HashMap<String, Seen>,
    revision: u64,
    search: String,
    /// The series whose page is open, by its first file, and the season shown.
    page: Option<(String, u32)>,
    /// Bring the episode to watch next into view.
    arrive: bool,
    ask: Option<Ask>,
    /// The controller is in use, and asks for the choices of what has the focus.
    pad: (bool, bool),
    /// The series whose page was left, where the focus should return to.
    left: Option<String>,
    /// Where the picture of the open page was clicked, and when.
    rise: Option<(Rect, Instant)>,
    /// The picture and place of the episode that was clicked.
    flies: Option<(TextureHandle, Rect)>,
    /// Files to be noted as watched or not, in the order of the episodes.
    marks: Vec<(Vec<String>, bool)>,
    /// Taken out of the library a moment ago, which can still be brought back from the bar at the bottom.
    removed: Option<(Title, Instant)>,
    /// How it stood with the folders when they were last looked through, and how it stands now.
    here: Vec<Reach>,
    drives: Watch,
    /// library::SHOWN when the titles were last sorted.
    shown: u64,
}

/// What is being changed about a title.
enum Ask {
    Name(Title, String),
    Picture(Picker),
}

/// Moments of an episode to choose the picture from.
struct Picker {
    title: Title,
    /// Episode the moments are from, and how often others were asked for.
    at: usize,
    turn: usize,
    shots: Vec<Option<(egui::ColorImage, TextureHandle)>>,
    rx: Receiver<(usize, egui::ColorImage)>,
    stop: Arc<AtomicBool>,
    over: bool,
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

const SHOTS: usize = 12;

impl Picker {
    fn start(title: Title, at: usize, turn: usize) -> Self {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, film) = (stop.clone(), PathBuf::from(&title.entries[at].path));
        // Every turn looks between the moments of the ones before.
        let shift = (0.5 + turn as f64 * 0.618).fract();
        let places: Vec<f64> = (0..SHOTS).map(|i| 0.03 + 0.92 * (i as f64 + shift) / SHOTS as f64).collect();
        std::thread::spawn(move || {
            let r = crate::preview::shots(&film, 720, &places, &flag, |n, i| _ = tx.send((n, i)));
            if let Err(e) = r {
                eprintln!("pictures to choose from: {e}");
            }
        });
        Self { title, at, turn, shots: (0..SHOTS).map(|_| None).collect(), rx, stop, over: false }
    }
}

impl Shelf {
    pub fn busy(&self) -> bool {
        self.looking.is_some() || matches!(&self.ask, Some(Ask::Picture(k)) if !k.over) || self.artist.as_ref().is_some_and(|a| a.busy())
    }

    /// Out of sight: nothing more needs to be made.
    pub fn rest(&mut self) {
        if let Some(a) = &self.artist {
            a.want(vec![]);
        }
    }

    pub fn forget_pictures(&mut self) {
        self.pictures.clear();
    }

    /// One step back: what is being asked, then the page.
    pub fn close(&mut self) {
        if self.ask.take().is_none() {
            self.left = self.page.take().map(|p| p.0);
        }
    }

    pub fn asking(&self) -> bool {
        self.ask.is_some()
    }

    /// The bar at the bottom offers to bring something back.
    pub fn taken_out(&self) -> bool {
        self.removed.is_some()
    }

    pub fn open(&self) -> bool {
        self.page.is_some()
    }

    /// How many seasons the open page has.
    pub fn seasons(&self) -> usize {
        let Some((first, _)) = &self.page else { return 0 };
        self.titles.iter().find(|t| t.entries.iter().any(|e| e.path == *first)).map_or(0, |t| t.seasons().len())
    }

    /// Everything that belongs to the start page is put away.
    pub fn close_all(&mut self) {
        (self.ask, self.page) = (None, None);
    }

    /// Names and pictures have changed.
    fn renew(&mut self) {
        self.titles = Rc::new(library::titles(&self.known));
    }

    /// Asks how it stands with the folders. The start page does it by itself, but it is not always there.
    pub fn watch(&mut self, s: &Settings) {
        self.drives.step(&s.library.iter().map(PathBuf::from).collect::<Vec<_>>(), Duration::ZERO);
    }

    /// Whether a folder can be reached, as far as its drive has said; asking here and now could hold up the window.
    /// `None` as long as it has said nothing.
    pub fn connected(&self, folder: &str) -> Option<bool> {
        self.drives.said(Path::new(folder)).map(|r| r == Reach::Here)
    }

    /// Ends choosing a picture; `None` goes back to the one found by itself.
    pub fn choose(&mut self, i: Option<&egui::ColorImage>) {
        if let Some(Ask::Picture(k)) = self.ask.take() {
            library::set_picture(&k.title, i);
            self.renew();
        }
    }

    pub fn keep_as_picture(&mut self, p: &Player, s: &Settings, film: &str, i: &egui::ColorImage) -> String {
        self.refresh(p, s);
        let Some(t) = self.titles.iter().find(|t| t.entries.iter().any(|e| e.path == film)).cloned() else {
            return "This film is not in the library. Add its folder on the start page first.".into();
        };
        library::set_picture(&t, Some(i));
        self.renew();
        format!("This is now the picture of {}", t.name)
    }

    fn poster(&mut self, t: &Title) -> Option<TextureHandle> {
        let first = &t.entries[0].path;
        let copy = format!("away {first}");
        // The picture beside the files is out of reach with them, or not known yet, but there is a copy.
        if t.art.is_none() && (t.away() || !self.known.knows_posters()) {
            return self.picture(copy, first, None, true);
        }
        let key = t.art.as_ref().map_or_else(|| format!("title {first} "), |a| format!("poster {first} {}", a.display()));
        let now = self.picture(key, first, t.art.as_ref(), true);
        now.or_else(|| self.pictures.get(&copy)?.clone()) // until it is there
    }

    /// The picture of the series a file belongs to.
    pub fn any_picture(&mut self, path: &str) -> Option<TextureHandle> {
        let all = self.titles.clone();
        self.poster(all.iter().find(|t| t.entries.iter().any(|e| e.path == path))?)
    }

    fn done(&self, e: &Entry) -> bool {
        self.seen.get(&e.path).is_some_and(|s| s.done())
    }

    /// How much of a file was watched; all of it once it is done.
    fn share(&self, path: &str) -> f32 {
        self.seen.get(path).map_or(0.0, |s| if s.done() { 1.0 } else if s.time >= 30.0 { s.fraction() } else { 0.0 })
    }

    /// The same for every episode of the season a file belongs to.
    pub fn season_of_file(&self, path: &str) -> Option<Vec<f32>> {
        let t = self.titles.iter().find(|t| !t.film && t.entries.iter().any(|e| e.path == path))?;
        let season = t.entries.iter().find(|e| e.path == path)?.season;
        Some(t.entries.iter().filter(|e| e.season == season).map(|e| self.share(&e.path)).collect())
    }

    /// Opens the page of the series a file belongs to, if it is in the library.
    pub fn show(&mut self, path: &str) -> bool {
        let Some(t) = self.titles.iter().find(|t| !t.film && t.entries.iter().any(|e| e.path == path)) else { return false };
        self.page = Some((t.entries[0].path.clone(), season_of(t, &self.seen)));
        self.arrive = true;
        true
    }

    /// The same when the start page has not been seen yet.
    pub fn show_film(&mut self, p: &Player, s: &Settings, path: &str) -> bool {
        self.refresh(p, s);
        self.show(path)
    }

    /// Reads the folders again when they changed, or when that was some time ago.
    fn refresh(&mut self, p: &Player, s: &Settings) {
        let shown = library::SHOWN.load(std::sync::atomic::Ordering::Relaxed);
        if shown != self.shown {
            self.shown = shown;
            self.renew();
        }
        let store = p.history.folder();
        let roots: Vec<PathBuf> = s.library.iter().map(PathBuf::from).collect();
        let first = self.looked.is_none() && !s.library.is_empty();
        if first {
            // Last time's list at once, then the folders themselves.
            self.known = library::remembered(store.as_deref());
        }
        // A drive that comes, goes or wakes up is noticed within seconds.
        self.drives.step(&roots, if first { MOMENT } else { Duration::ZERO });
        if self.drives.take_news() || first {
            let changed = self.drives.mark(&mut self.known);
            self.unsaved |= changed;
            if changed || first {
                self.pictures.retain(|_, p| p.is_some()); // those that could not be made may be possible now
                self.renew();
            }
        }
        let moved = self.folders == s.library && roots.iter().zip(&self.here).any(|(f, r)| self.drives.said(f).is_some_and(|n| n != *r));
        let old = moved || self.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(120));
        let picked = if self.looking.is_none() { library::take_picked() } else { vec![] };
        if self.looking.is_none() && (old || self.folders != s.library || !picked.is_empty()) {
            // A folder added now is asked for again: whatever in it was taken out of the library comes back. Not on
            // the first look after starting, when every folder is new to this page.
            let mut added: Vec<PathBuf> = if self.looked.is_none() { vec![] } else { s.library.iter().filter(|f| !self.folders.contains(f)).map(PathBuf::from).collect() };
            added.extend(picked);
            (self.looked, self.folders) = (Some(Instant::now()), s.library.clone());
            let (tx, rx) = channel();
            let known = self.known.clone();
            std::thread::spawn(move || {
                let (found, here) = library::look(&roots, &known);
                library::show_in(&added, &found);
                let titles = library::titles(&found);
                let _ = tx.send((found, titles, here));
            });
            self.looking = Some(rx);
        }
        if let Some((found, titles, here)) = self.looking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.looking = None;
            if found != self.known || self.unsaved {
                library::remember(store.as_deref(), &found);
                (self.known, self.unsaved) = (found, false);
            }
            // Newer than what the drives said meanwhile.
            self.folders.iter().zip(&here).for_each(|(f, r)| self.drives.set(Path::new(f), *r));
            if std::mem::replace(&mut self.here, here) != self.here {
                self.pictures.retain(|_, p| p.is_some());
            }
            self.titles = Rc::new(titles);
        }
        if self.revision != p.history.revision {
            self.revision = p.history.revision;
            self.seen = p.history.seen().into_iter().map(|x| (x.path.clone(), x)).collect();
        }
        if self.artist.is_none() && !self.titles.is_empty() {
            self.artist = Some(Artist::new(store));
        }
    }

    fn picture(&mut self, key: String, film: &str, art: Option<&PathBuf>, large: bool) -> Option<TextureHandle> {
        if let Some(t) = self.pictures.get(&key) {
            return t.clone();
        }
        self.wanted.push(Job { key, film: film.into(), art: art.cloned(), large });
        None
    }

    /// Hands over what this frame was missing, and takes in what is ready.
    fn exchange(&mut self, ctx: &egui::Context) {
        let Some(a) = &self.artist else { return };
        a.want(std::mem::take(&mut self.wanted));
        while let Some((key, image)) = a.take() {
            let t = image.map(|i| ctx.load_texture(&key, i, egui::TextureOptions::LINEAR));
            self.pictures.insert(key, t);
            ctx.request_repaint();
        }
    }
}

/// The season in which watching goes on.
fn season_of(t: &Title, seen: &HashMap<String, Seen>) -> u32 {
    t.entries[library::next_up(t, seen).0].season
}

fn season_name(s: u32, only: bool) -> String {
    match s {
        EXTRA => "Films and extras".into(),
        0 if only => "Episodes".into(),
        0 => "Other episodes".into(),
        s => format!("Season {s}"),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What a title consists of, such as "5 seasons, 64 episodes".
fn contents(t: &Title) -> String {
    let seasons = t.seasons().iter().filter(|s| **s != EXTRA && **s != 0).count();
    let extras = t.entries.len() - t.episodes();
    let mut v = vec![];
    if seasons > 1 {
        v.push(count(seasons, "season"));
    }
    if t.episodes() > 0 {
        v.push(count(t.episodes(), "episode"));
    }
    if extras > 0 {
        v.push(count(extras, "extra"));
    }
    v.join(", ")
}

/// Fills `r` with the picture, trimming whichever side is too long.
pub fn cover(draw: &egui::Painter, t: &TextureHandle, r: Rect, round: f32, tint: Color32) {
    let (a, b) = (t.size_vec2().x / t.size_vec2().y, r.width() / r.height());
    let cut = if a > b { egui::vec2((1.0 - b / a) / 2.0, 0.0) } else { egui::vec2(0.0, (1.0 - a / b) / 2.0) };
    // Faces are in the upper part, so less is taken off there.
    let top = cut.y * 0.5;
    let uv = Rect::from_min_max(egui::pos2(cut.x, top), egui::pos2(1.0 - cut.x, 1.0 - 2.0 * cut.y + top));
    draw.add(egui::epaint::RectShape::filled(r, round, tint).with_texture(t.id(), uv));
}

#[allow(clippy::too_many_arguments)]
fn line(ui: &Ui, draw: &egui::Painter, text: &str, font: FontId, color: Color32, at: egui::Pos2, width: f32, rows: usize) -> f32 {
    let mut job = egui::text::LayoutJob::simple(shown(text).into_owned(), font, color, width);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = rows == 1;
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let h = g.size().y;
    draw.galley(at, g, Color32::WHITE);
    h
}

fn orange(text: &str, size: f32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(size).color(Color32::BLACK)).fill(accent())
}

/// Folders to look in, with a way to add and remove them.
fn folders(ui: &mut Ui, s: &mut Settings, u: &mut UiState) {
    ui.set_min_width(380.0);
    look::unfold(ui);
    let mut gone = None;
    for (i, f) in s.library.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.button(look::ic(icon::CLOSE, 12.0)).on_hover_text("Take this folder out of the library. The files stay where they are.").clicked() {
                gone = Some(i);
            }
            ui.label(crate::lang::literal(f));
            if u.home.shelf.connected(f) == Some(false) {
                ui.weak("(not connected)");
            }
        });
    }
    if let Some(i) = gone {
        s.library.remove(i);
    }
    if !s.library.is_empty() {
        ui.separator();
    }
    if ui.button("Add folders...").clicked() {
        u.actions.push(Action::AddFolders);
        ui.close();
    }
    if ui.button("Look for new files now").clicked() {
        u.home.shelf.looked = u.home.shelf.looked.and(Instant::now().checked_sub(Duration::from_secs(9999))).or(u.home.shelf.looked);
        ui.close();
    }
    if ui.button("Switch the library off").on_hover_text("Back on again in the View menu.").clicked() {
        s.show_library = false;
        ui.close();
    }
}

/// All titles as large pictures. Draws into the scrolling page below "Continue watching".
pub fn library(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    u.home.shelf.refresh(p, s);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Library").font(look::title(24.0)).color(look::TEXT));
        if u.home.shelf.looking.is_some() && u.home.shelf.titles.is_empty() && !s.library.is_empty() {
            ui.spinner();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().button_padding = egui::vec2(12.0, 7.0);
            ui.menu_button((look::ic(icon::OPEN, 15.0), RichText::new("Folders").size(14.5)), |ui| folders(ui, s, u));
            if u.home.shelf.titles.len() > 1 {
                crate::arabic::field(ui, &mut u.home.shelf.search, "Search", 220.0, 14.0);
            }
        });
    });
    if s.library.is_empty() {
        ui.label(RichText::new("Pick the folders that hold your series and films, once. All of them then appear here with pictures, seasons and episodes.").size(15.0).color(DIM));
        if look::primary(ui, icon::OPEN, "Add folders", 42.0).clicked() {
            u.actions.push(Action::AddFolders);
        }
        return;
    }
    let shelf = &mut u.home.shelf;
    shelf.pad = (u.pad.on, u.pad.options);
    let find = crate::subs::for_search(shelf.search.trim());
    let all = shelf.titles.clone();
    let titles: Vec<&Title> = all.iter().filter(|t| find.is_empty() || crate::subs::for_search(&format!("{}\n{}", t.name, t.original)).contains(&find)).collect();
    if titles.is_empty() && shelf.looking.is_none() {
        let text = if !find.is_empty() {
            "Nothing with that name."
        } else if library::hidden() > 0 {
            "Everything here was taken out of the library. Preferences > Files > Bring back all, or pick the folder again with Folders > Add folders."
        } else {
            "No series or films were found in these folders."
        };
        ui.label(RichText::new(text).size(15.0).color(DIM));
    }
    let width = ui.available_width();
    // A handful of titles may be larger, so that they fill the row.
    let most = (((width + GAP) / (300.0 + GAP)) as usize).max(1);
    let least = ((width / 560.0).ceil() as usize).max(1);
    let columns = shelf.titles.len().clamp(least.min(most), most);
    let w = (width - GAP * (columns - 1) as f32) / columns as f32;
    let size = egui::vec2(w, w * 9.0 / 16.0 + 70.0);
    let mut open = None;
    ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
    for row in titles.chunks(columns) {
        ui.horizontal(|ui| {
            for &t in row {
                let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                if shelf.left.as_ref() == Some(&t.entries[0].path) {
                    u.pad.prefer = Some(resp.id);
                }
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let press = look::Press::begin(ui);
                let clicked = tile(ui, t, r, &resp, shelf);
                press.end(ui, &resp, 0.015);
                if clicked {
                    let pic = r.with_max_y(r.min.y + r.width() * 9.0 / 16.0);
                    if t.film && !t.away() {
                        u.flight = shelf.poster(t).and_then(|x| crate::ui::Flight::start(ui.ctx(), &x, pic));
                    } else if !t.film {
                        shelf.rise = look::by_mouse(ui.ctx()).then(|| (pic, Instant::now()));
                    }
                    open = Some(t);
                }
            }
        });
    }
    shelf.exchange(ui.ctx());
    if let Some(t) = open {
        if t.film {
            start(p, s, &t.entries[0]);
        } else {
            shelf.show(&t.entries[0].path);
        }
    }
    changes(ui.ctx(), p, u);
}

/// Plays a film or episode, or says why not.
fn start(p: &mut Player, s: &Settings, e: &Entry) {
    // The drive may have come back this very moment. One on the network that is off would take long to say no.
    let file = PathBuf::from(&e.path);
    if e.away && library::within(Duration::from_millis(200), move || file.is_file()) != Some(true) {
        p.say("This is on a drive that is not connected");
    } else {
        p.open_film(&e.path, s);
    }
}

/// What can be changed about a title.
fn options(ui: &mut Ui, t: &Title, shelf: &mut Shelf) {
    look::unfold(ui);
    if ui.button("Rename...").clicked() {
        shelf.ask = Some(Ask::Name(t.clone(), t.name.clone()));
        ui.close();
    }
    if ui.button("Choose picture...").clicked() {
        shelf.ask = Some(Ask::Picture(Picker::start(t.clone(), 0, 0)));
        ui.close();
    }
    let all = t.entries.iter().all(|e| shelf.done(e));
    let what = if t.film { "" } else { "everything " };
    if ui.button(format!("Mark {what}as {}watched", if all { "not " } else { "" })).clicked() {
        shelf.marks.push((t.entries.iter().map(|e| e.path.clone()).collect(), !all));
        ui.close();
    }
    ui.separator();
    if ui.button("Remove from library").on_hover_text("The files stay where they are").clicked() {
        library::hide(t, true);
        shelf.removed = Some((t.clone(), Instant::now()));
        if shelf.page.as_ref().is_some_and(|p| t.entries.iter().any(|e| e.path == p.0)) {
            shelf.page = None;
        }
        shelf.renew();
        ui.close();
    }
}

/// How long a title taken out of the library can be brought back from the bar.
const UNDO: Duration = Duration::from_secs(10);

/// The bar at the bottom after a title was taken out of the library.
fn undo(ctx: &egui::Context, shelf: &mut Shelf) {
    let Some((t, since)) = &shelf.removed else { return };
    let left = UNDO.saturating_sub(since.elapsed()).as_secs_f32();
    if left <= 0.0 {
        shelf.removed = None;
        return;
    }
    let at = ctx.content_rect().center_bottom() - egui::vec2(0.0, 28.0);
    let mut back = false;
    let shown = egui::Area::new("library undo".into()).order(egui::Order::Foreground).pivot(Align2::CENTER_BOTTOM).fixed_pos(at).show(ctx, |ui| {
        ui.multiply_opacity((left / 0.3).min(1.0));
        egui::Frame::new().fill(look::RAISED).corner_radius(12.0).inner_margin(egui::Margin { left: 18, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} was taken out of the library. Its files stay.", shown(&t.name))).size(15.0).color(look::TEXT));
                ui.add_space(6.0);
                back = look::quiet(ui, "", "Bring it back", 36.0).clicked();
            });
        });
    });
    if back {
        library::hide(t, false);
        shelf.removed = None;
        shelf.renew();
    } else if shown.response.contains_pointer() {
        // Time stands still while the mouse is on it.
        if let Some(r) = &mut shelf.removed {
            r.1 += Duration::from_secs_f32(ctx.input(|i| i.stable_dt).min(0.1));
        }
    }
    ctx.request_repaint_after(Duration::from_millis(100));
}

/// Carries out what was asked for on this frame, and shows the windows for names and pictures.
fn changes(ctx: &egui::Context, p: &mut Player, u: &mut UiState) {
    undo(ctx, &mut u.home.shelf);
    for (files, watched) in std::mem::take(&mut u.home.shelf.marks) {
        p.history.mark(&files, watched);
        let n = if files.len() == 1 { "Marked".to_string() } else { format!("{} marked", files.len()) };
        p.say(format!("{n} as {}watched", if watched { "" } else { "not " }));
    }
    let shelf = &mut u.home.shelf;
    match &mut shelf.ask {
        None => {}
        Some(Ask::Name(t, text)) => {
            let (mut close, mut save) = (false, false);
            let m = egui::Modal::new(egui::Id::new("rename")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label(RichText::new(if t.film { "Name of the film" } else { "Name of the series" }).size(18.0).strong());
                ui.add_space(6.0);
                let f = crate::arabic::field(ui, text, "Empty: the name from the files", 420.0, 17.0);
                // The press that opened this window is not meant for it.
                save = f.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if !save && !ui.memory(|m| m.focused().is_some()) {
                    f.request_focus();
                }
                ui.label(RichText::new("Only the name shown in the player changes. The files keep theirs.").size(13.0).color(DIM));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = egui::vec2(14.0, 7.0);
                    save |= ui.add(orange("Save", 15.0)).clicked();
                    close = ui.button(RichText::new("Cancel").size(15.0)).clicked();
                    if ui.button(RichText::new("Name from the files").size(15.0)).clicked() {
                        text.clear();
                        save = true;
                    }
                });
            });
            if save {
                library::rename(t, text);
                shelf.ask = None;
                shelf.renew();
                u.home.read_again();
                u.names.clear();
            } else if close || m.should_close() {
                shelf.ask = None;
            }
        }
        Some(Ask::Picture(k)) => {
            loop {
                match k.rx.try_recv() {
                    Ok((n, i)) => k.shots[n] = Some((i.clone(), ctx.load_texture("shot", i, egui::TextureOptions::LINEAR))),
                    Err(e) => {
                        k.over |= e == TryRecvError::Disconnected;
                        break;
                    }
                }
            }
            let (mut picked, mut close, mut again, mut file, mut own) = (None, false, None, false, false);
            let room = ctx.content_rect().size() * 0.86;
            let m = egui::Modal::new(egui::Id::new("picture")).show(ctx, |ui| {
                // As large as four by three pictures fit.
                let w = ((room.x - 3.0 * 10.0) / 4.0).min((room.y - 130.0 - 2.0 * 10.0) / 3.0 * 16.0 / 9.0).clamp(120.0, 420.0);
                ui.set_width(w * 4.0 + 30.0);
                ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(format!("Picture for {}", shown(&k.title.name))).size(18.0).strong()).truncate());
                });
                ui.horizontal(|ui| {
                    if k.title.entries.len() > 1 {
                        if ui.add_enabled(k.at > 0, egui::Button::new(look::ic("\u{e76b}", 12.0))).on_hover_text("Episode before").clicked() {
                            again = Some((k.at - 1, 0));
                        }
                        let e = &k.title.entries[k.at];
                        let text = if e.season > 0 && e.season != EXTRA { format!("Season {}, {}", e.season, e.main.to_lowercase()) } else { e.main.clone() };
                        ui.label(RichText::new(shown(&text)).size(15.0));
                        if ui.add_enabled(k.at + 1 < k.title.entries.len(), egui::Button::new(look::ic("\u{e76c}", 12.0))).on_hover_text("Next episode").clicked() {
                            again = Some((k.at + 1, 0));
                        }
                        ui.add_space(10.0);
                    }
                    if ui.button("Other moments").clicked() {
                        again = Some((k.at, k.turn + 1));
                    }
                    file = ui.button("From a file...").clicked();
                    own = ui.button("Automatic").on_hover_text("Back to the picture the player picks by itself.").clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| close = ui.button(look::ic(icon::CLOSE, 12.0)).clicked());
                });
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                for row in 0..SHOTS / 4 {
                    ui.horizontal(|ui| {
                        for n in row * 4..row * 4 + 4 {
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(w, w * 9.0 / 16.0), Sense::click());
                            match &k.shots[n] {
                                Some((i, t)) => {
                                    cover(ui.painter(), t, r, 6.0, Color32::from_gray(if resp.hovered() { 255 } else { 225 }));
                                    if resp.hovered() {
                                        ui.painter().rect_stroke(r, 6.0, Stroke::new(3.0_f32, accent()), egui::StrokeKind::Inside);
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if resp.clicked() {
                                        picked = Some(i.clone());
                                    }
                                }
                                None => {
                                    ui.painter().rect_filled(r, 6.0, Color32::from_gray(38));
                                    if !k.over {
                                        ui.put(Rect::from_center_size(r.center(), egui::vec2(22.0, 22.0)), egui::Spinner::new().size(20.0));
                                    }
                                }
                            }
                        }
                    });
                }
            });
            if let Some((at, turn)) = again {
                let t = k.title.clone();
                shelf.ask = Some(Ask::Picture(Picker::start(t, at, turn)));
            } else if file {
                u.actions.push(Action::PickPicture);
            } else if picked.is_some() || own {
                shelf.choose(picked.as_ref());
            } else if close || m.should_close() {
                shelf.ask = None;
            }
        }
    }
}

fn tile(ui: &Ui, t: &Title, r: Rect, resp: &egui::Response, shelf: &mut Shelf) -> bool {
    let hot = if shelf.pad.0 { resp.has_focus() } else { ui.rect_contains_pointer(r) } && shelf.ask.is_none();
    let draw = ui.painter();
    let pic = Rect::from_min_size(r.min, egui::vec2(r.width(), r.width() * 9.0 / 16.0));
    let first = &t.entries[0].path;
    match shelf.poster(t) {
        Some(i) => cover(draw, &i, pic, 10.0, Color32::from_gray(if t.away() { 95 } else if hot { 255 } else { 228 })),
        None => _ = draw.rect_filled(pic, 10.0, look::SURFACE),
    }
    if t.film && hot && !t.away() {
        draw.circle_filled(pic.center(), 26.0, Color32::from_black_alpha(190));
        look::play_sign(draw, pic.center(), 19.0, false, accent());
    }
    let parts: Vec<f32> = t.entries.iter().map(|e| shelf.share(&e.path)).collect();
    let done = t.entries.iter().filter(|e| shelf.done(e)).count();
    let y = pic.max.y + 19.0;
    // Only what was begun has a strip, so that it can be told from the rest at a glance.
    if parts.iter().any(|x| *x > 0.0) {
        look::strip(draw, Rect::from_min_size(egui::pos2(r.min.x, pic.max.y + 8.0), egui::vec2(r.width(), 4.0)), &parts);
    }
    line(ui, draw, &t.name, look::title(19.0), look::TEXT, egui::pos2(r.min.x + 1.0, y), r.width() - 4.0, 1);
    let below = if t.film {
        match shelf.seen.get(first) {
            Some(s) if s.done() => "Film, watched".into(),
            _ => "Film".into(),
        }
    } else if done > 0 {
        format!("{}, {done} watched", contents(t))
    } else {
        contents(t)
    };
    let below = if t.away() { format!("{below}, not connected") } else { below };
    line(ui, draw, &below, FontId::proportional(13.5), DIM, egui::pos2(r.min.x + 1.0, y + 26.0), r.width() - 4.0, 1);
    if hot && !shelf.pad.0 {
        draw.rect_stroke(pic, 10.0, Stroke::new(2.0_f32, Color32::WHITE), egui::StrokeKind::Inside);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // The same choices behind a button that can be seen and behind the right mouse button.
    let b = Rect::from_min_size(pic.right_top() + egui::vec2(-46.0, 10.0), egui::vec2(36.0, 32.0));
    let more = ui.interact(b, resp.id.with("more"), Sense::CLICK);
    if shelf.pad.1 && resp.has_focus() {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&more));
    }
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&more));
    if hot || open {
        let lit = more.hovered() || open;
        draw.rect_filled(b, 8.0, if lit { Color32::WHITE } else { Color32::from_black_alpha(200) });
        draw.text(b.center(), Align2::CENTER_CENTER, icon::MORE, look::icons(16.0), if lit { Color32::BLACK } else { Color32::WHITE });
    }
    egui::Popup::menu(&more).show(|ui| options(ui, t, shelf));
    resp.context_menu(|ui| options(ui, t, shelf));
    resp.clicked()
}

/// The page of one series. Returns false when there is none to show.
pub fn page(ui: &mut Ui, area: Rect, p: &mut Player, s: &mut Settings, u: &mut UiState) -> bool {
    if u.home.shelf.page.is_none() || !s.show_library {
        return false;
    }
    u.home.shelf.refresh(p, s);
    let shelf = &mut u.home.shelf;
    let (first, mut season) = shelf.page.clone().unwrap();
    let all = shelf.titles.clone();
    let Some(t) = all.iter().find(|t| t.entries.iter().any(|e| e.path == first)) else {
        shelf.page = None; // deleted or taken out of the library
        return false;
    };
    shelf.pad = (u.pad.on, u.pad.options);
    let seasons = t.seasons();
    if !seasons.contains(&season) {
        season = seasons[0];
    }
    if u.pad.shoulder != 0 && seasons.len() > 1 {
        let i = seasons.iter().position(|x| *x == season).unwrap_or(0) as i32 + u.pad.shoulder;
        season = seasons[i.rem_euclid(seasons.len() as i32) as usize];
        shelf.arrive = true;
        ui.ctx().memory_mut(|m| m.stop_text_input()); // the focus begins anew among the other episodes
    }
    let (next, begun) = library::next_up(&t, &shelf.seen);
    let (mut back, mut play) = (false, u.pad.go_on.then(|| t.entries[next].path.clone()));

    // Heading: the picture of the series running into the page, over it what it is and the button that goes on.
    let high = (area.height() * 0.4).clamp(250.0, 460.0);
    let head = Rect::from_min_size(area.min, egui::vec2(area.width(), high));
    let poster = shelf.poster(&t);
    // The picture that was clicked goes to its place in the heading, and the page appears around it.
    let k = shelf.rise.as_ref().map_or(1.0, |x| look::settle(x.1, 0.28));
    let place = look::scene_place(head);
    let place = shelf.rise.map_or(place, |(from, _)| look::between(from, place, k));
    look::scene(ui.painter(), place, &poster.iter().map(|x| (x, 1.0)).collect::<Vec<_>>(), k);
    if k < 1.0 {
        ui.ctx().request_repaint();
    } else {
        shelf.rise = None;
    }
    let mut page = ui.new_child(egui::UiBuilder::new().id_salt("series page").max_rect(area));
    page.multiply_opacity(k * k);
    let ui = &mut page;
    let side = crate::home::SIDE;
    let top = Rect::from_min_max(head.min + egui::vec2(side, 18.0), egui::pos2(head.max.x - side, head.min.y + 54.0));
    let mut bar = ui.new_child(egui::UiBuilder::new().id_salt("series bar").max_rect(top).layout(Layout::left_to_right(Align::Center)));
    back = look::quiet(&mut bar, icon::BACK, "Library", 36.0).on_hover_text(crate::hotkeys::tip(s, "Back to the library", crate::hotkeys::Cmd::Home)).clicked() || back;
    bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if look::quiet(ui, icon::PICTURE, "Choose picture", 36.0).on_hover_text("Pick a moment of any episode, or a picture file.").clicked() {
            shelf.ask = Some(Ask::Picture(Picker::start(t.clone(), 0, 0)));
        }
        if look::quiet(ui, icon::EDIT, "Rename", 36.0).on_hover_text("Give the series the name you like, also in Arabic.").clicked() {
            shelf.ask = Some(Ask::Name(t.clone(), t.name.clone()));
        }
    });
    let here: Vec<&Entry> = t.entries.iter().filter(|e| e.season == season).collect();
    let done = t.entries.iter().filter(|e| shelf.done(e)).count();
    let e = &t.entries[next];
    let place = if e.season > 0 && e.season != EXTRA && seasons.len() > 1 { format!("season {}, {}", e.season, e.main.to_lowercase()) } else { e.main.to_lowercase() };
    let verb = if begun.is_some() { "Continue" } else if done == t.entries.len() { "Watch again:" } else if done > 0 { "Play next:" } else { "Play" };
    let watched = if done > 0 { format!(", {done} watched") } else { String::new() };
    let wide = (head.width() * 0.46).max(300.0).min(head.width() - 2.0 * side);
    let size = (high * 0.125).clamp(28.0, 54.0);
    let x = head.min.x + side;
    let y = head.max.y - (size * 1.25 + 24.0 + 16.0 + 5.0 + 20.0 + 44.0) - 14.0;
    line(ui, ui.painter(), &t.name, look::title(size), Color32::WHITE, egui::pos2(x, y), wide, 1);
    let y = y + size * 1.25;
    line(ui, ui.painter(), &format!("{}{watched}", contents(&t)), FontId::proportional(15.5), Color32::from_gray(205), egui::pos2(x, y), wide, 1);
    let y = y + 24.0 + 16.0;
    let parts: Vec<f32> = here.iter().map(|e| shelf.share(&e.path)).collect();
    look::strip(ui.painter(), Rect::from_min_size(egui::pos2(x, y), egui::vec2(wide.min(720.0), 5.0)), &parts);
    let y = y + 5.0 + 20.0;
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("series go").max_rect(Rect::from_min_size(egui::pos2(x, y), egui::vec2(wide, 44.0))).layout(Layout::left_to_right(Align::Center)));
    if look::primary(&mut row, "", &format!("{verb} {place}"), 44.0).clicked() {
        let small = shelf.picture(format!("episode {}", e.path), &e.path, None, false);
        shelf.flies = small.map(|x| (x, look::scene_place(head)));
        play = Some(e.path.clone());
    }

    let body = Rect::from_min_max(egui::pos2(x, head.max.y + 6.0), egui::pos2(area.max.x - side + 14.0, area.max.y));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
    let ui = &mut ui;
    ui.horizontal(|ui| {
        ui.set_width(body.width() - 14.0);
        ui.spacing_mut().item_spacing.x = 16.0;
        let all = here.iter().all(|e| shelf.done(e));
        let what = if season == EXTRA { "extras" } else if seasons.len() > 1 { "season" } else { "everything" };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = format!("Mark {what} as {}watched", if all { "not " } else { "" });
            if look::quiet(ui, icon::CHECK, &text, 34.0).on_hover_text("For what you have seen elsewhere. Single episodes have a tick of their own under the mouse.").clicked() {
                shelf.marks.push((here.iter().map(|e| e.path.clone()).collect(), !all));
            }
            ui.with_layout(Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                for x in &seasons {
                    if look::tab(ui, *x == season, &season_name(*x, seasons.len() == 1)).clicked() {
                        season = *x;
                        shelf.arrive = true;
                    }
                }
            });
        });
    });
    ui.add_space(8.0);
    let list: Vec<(usize, &Entry)> = t.entries.iter().enumerate().filter(|e| e.1.season == season).collect();
    let arrive = std::mem::take(&mut shelf.arrive);
    // Room for a second line only where one is needed.
    let below = if list.iter().any(|(_, e)| e.away || !e.title.is_empty() || (0.001..1.0).contains(&shelf.share(&e.path))) { 58.0 } else { 34.0 };
    egui::ScrollArea::vertical().id_salt(("season", &t.name, season)).auto_shrink(false).show(ui, |ui| {
        let width = ui.available_width() - 14.0;
        let columns = (((width + GAP) / (270.0 + GAP)) as usize).clamp(1, 8);
        let w = (width - GAP * (columns - 1) as f32) / columns as f32;
        ui.spacing_mut().item_spacing = egui::vec2(GAP, 14.0);
        for row in list.chunks(columns) {
            ui.horizontal(|ui| {
                for (i, e) in row {
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, w * 9.0 / 16.0 + below), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &e.main));
                    if *i == next || (row[0].0 == list[0].0 && *i == list[0].0 && u.pad.prefer.is_none()) {
                        u.pad.prefer = Some(resp.id);
                    }
                    if arrive && *i == next {
                        ui.scroll_to_rect(r, Some(Align::Center));
                    }
                    resp.context_menu(|ui| {
                        let d = shelf.done(e);
                        if ui.button(if d { "Mark as not watched" } else { "Mark as watched" }).clicked() {
                            shelf.marks.push((vec![e.path.clone()], !d));
                            ui.close();
                        }
                        if ui.button("Mark everything up to here as watched").clicked() {
                            shelf.marks.push((t.entries[..=*i].iter().map(|e| e.path.clone()).collect(), true));
                            ui.close();
                        }
                    });
                    let press = look::Press::begin(ui);
                    let clicked = ui.is_rect_visible(r) && episode(ui, e, *i == next, r, &resp, shelf);
                    press.end(ui, &resp, 0.02);
                    if clicked {
                        let small = shelf.picture(format!("episode {}", e.path), &e.path, None, false);
                        shelf.flies = small.map(|x| (x, r.with_max_y(r.min.y + r.width() * 9.0 / 16.0)));
                        play = Some(e.path.clone());
                    }
                }
            });
        }
        ui.add_space(20.0);
        crate::couch::follow_at(ui, u.pad.target());
    });
    shelf.exchange(ui.ctx());
    u.flight = shelf.flies.take().and_then(|(x, r)| crate::ui::Flight::start(ui.ctx(), &x, r)).or(u.flight.take());
    shelf.page = (!back).then_some((first, season));
    changes(ui.ctx(), p, u);
    if let Some(e) = play.and_then(|f| t.entries.iter().find(|e| e.path == f)) {
        start(p, s, e);
    }
    true
}

fn episode(ui: &Ui, e: &Entry, next: bool, r: Rect, resp: &egui::Response, shelf: &mut Shelf) -> bool {
    let hot = if shelf.pad.0 { resp.has_focus() } else { ui.rect_contains_pointer(r) } && shelf.ask.is_none();
    if shelf.pad.1 && resp.has_focus() {
        shelf.marks.push((vec![e.path.clone()], !shelf.done(e)));
    }
    let draw = ui.painter();
    let d = shelf.done(e);
    let pic = Rect::from_min_size(r.min, egui::vec2(r.width(), r.width() * 9.0 / 16.0));
    // What was watched steps back.
    let light = if e.away { 95 } else if hot { 255 } else if d { 130 } else { 228 };
    match shelf.picture(format!("episode {}", e.path), &e.path, None, false) {
        Some(i) => cover(draw, &i, pic, 8.0, Color32::from_gray(light)),
        None => _ = draw.rect_filled(pic, 8.0, look::SURFACE),
    }
    if hot {
        draw.circle_filled(pic.center(), 23.0, Color32::from_black_alpha(185));
        look::play_sign(draw, pic.center(), 17.0, false, accent());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let begun = shelf.seen.get(&e.path).filter(|s| !s.done() && s.time >= 30.0);
    let mut y = pic.max.y + 8.0;
    if let Some(s) = begun {
        look::strip(draw, Rect::from_min_size(egui::pos2(r.min.x, pic.max.y + 5.0), egui::vec2(r.width(), 4.0)), &[s.fraction()]);
        y += 5.0;
    }
    y += line(ui, draw, &e.main, look::semi(15.0), if next { accent() } else if d && !hot { DIM } else { look::TEXT }, egui::pos2(r.min.x + 1.0, y), r.width() - 4.0, 1) + 1.0;
    let below = match begun {
        Some(s) if e.title.is_empty() => crate::history::left(s),
        Some(s) => format!("{}, {}", crate::history::left(s), e.title),
        None => e.title.clone(),
    };
    let below = if !e.away { below } else if below.is_empty() { "Not connected".into() } else { format!("{below}, not connected") };
    line(ui, draw, &below, FontId::proportional(12.5), DIM, egui::pos2(r.min.x + 1.0, y), r.width() - 4.0, 1);
    if next {
        draw.rect_stroke(pic, 8.0, Stroke::new(2.0_f32, accent()), egui::StrokeKind::Inside);
    }
    // A tick for what was seen elsewhere, and on what was watched.
    let b = Rect::from_center_size(egui::pos2(pic.max.x - 24.0, pic.min.y + 24.0), egui::vec2(36.0, 34.0));
    let tick = ui.interact(b, resp.id.with("tick"), Sense::CLICK);
    if hot || d {
        let lit = tick.hovered();
        draw.circle_filled(b.center(), 14.0, if lit { Color32::WHITE } else { Color32::from_black_alpha(200) });
        draw.text(b.center(), Align2::CENTER_CENTER, icon::CHECK, look::icons(14.0), if lit { Color32::BLACK } else if d { GOOD } else { Color32::WHITE });
        if tick.on_hover_text(if d { "Mark as not watched" } else { "Mark as watched" }).clicked() {
            shelf.marks.push((vec![e.path.clone()], !d));
        }
    }
    resp.clicked()
}
