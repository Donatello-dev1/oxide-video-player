//! Using the player from the couch: what the controller's buttons do, the frame that glides from card to card, winding
//! with the triggers, the quick menu and the button guide.
use crate::app::{volume, Action, UiState};
use crate::arabic::shown;
use crate::pad::{Axes, Btn, Buzz, Event, Info, Link};
use crate::player::{clock_text, Player};
use crate::settings::{FrameGen, Settings, Upscaler};
use crate::subtrack::Source;
use crate::ui::{accent, GOOD};
use egui::{Align2, Color32, FontId, Id, Key, Order, Painter, Pos2, Rect, Stroke, Vec2};
use std::time::{Duration, Instant};

const TICK: &[Buzz] = &[Buzz(0.0, 0.16, 16)];
const PUSH: &[Buzz] = &[Buzz(0.0, 0.32, 26)];
const WALL: &[Buzz] = &[Buzz(0.35, 0.0, 45)];
const MARK: &[Buzz] = &[Buzz(0.25, 0.3, 30)];
/// Two beats: here I am.
const HELLO: &[Buzz] = &[Buzz(0.35, 0.2, 70), Buzz(0.0, 0.0, 90), Buzz(0.6, 0.45, 130)];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// Winding through the film: the picture waits until a place is chosen.
#[derive(Clone, Debug)]
struct Glide {
    film: Option<String>,
    at: f64,
    playing: bool,
    /// Nothing was pushed since; after a moment the film goes there.
    still: Instant,
}

#[derive(Clone, PartialEq, Debug)]
enum Card {
    Here(Info),
    Gone,
    Low,
}

pub struct Couch {
    link: Option<Link>,
    pub here: Option<Info>,
    /// The controller was used last, not the mouse.
    pub on: bool,
    /// By the arrows of the keyboard, not a controller.
    by_keys: bool,
    /// Pressed in this frame.
    pressed: Vec<Btn>,
    axes: Axes,
    /// Direction being held, since when, and when it last counted.
    held: Option<(Dir, Instant, Instant)>,
    /// X was pressed: the card with the focus shows its choices.
    pub options: bool,
    /// Steps between seasons or pages asked for with the shoulder buttons.
    pub shoulder: i32,
    /// Y was pressed: go on with what was being watched.
    pub go_on: bool,
    /// Keys made up for the interface in this frame, which are no shortcuts.
    pub typed: bool,
    /// Where the focus should begin on this page.
    pub prefer: Option<Id>,
    /// The same of the frame before.
    begin: Option<Id>,
    /// The widget the focus went to, to be brought into view, and for how many frames.
    target: Option<(Id, u8)>,
    /// What had the focus before a menu or window opened over it.
    under: Option<Id>,
    /// A side panel was open in the frame before.
    panel: bool,
    ring: Option<Rect>,
    card: Option<(Card, Instant)>,
    menu: Option<usize>,
    menu_seen: f32,
    menu_ring: f32,
    guide: bool,
    glide: Option<Glide>,
    /// A choice was made while still pushing; nothing more happens until that is let go.
    settled: bool,
    last_sub: Option<Source>,
    /// The pointer moved by the right stick, and when it last moved.
    pointer: Option<(Pos2, Instant)>,
    before: Instant,
    /// Pushed in by tests.
    fake: Option<Axes>,
    fake_events: Vec<Event>,
}

impl Default for Couch {
    fn default() -> Self {
        Self {
            link: None,
            here: None,
            on: false,
            by_keys: false,
            pressed: vec![],
            axes: Axes::default(),
            held: None,
            options: false,
            shoulder: 0,
            go_on: false,
            typed: false,
            prefer: None,
            begin: None,
            target: None,
            under: None,
            panel: false,
            ring: None,
            card: None,
            menu: None,
            menu_seen: 0.0,
            menu_ring: 0.0,
            guide: false,
            glide: None,
            settled: false,
            last_sub: None,
            pointer: None,
            before: Instant::now(),
            fake: None,
            fake_events: vec![],
        }
    }
}

impl Couch {
    pub fn connect(&mut self, link: Link) {
        self.link = Some(link);
    }

    pub fn disconnect(&mut self) {
        *self = Self::default();
    }

    pub fn by_keys(&self) -> bool {
        self.by_keys
    }

    /// Shows the guide.
    pub fn explain(&mut self) {
        self.guide = true;
    }

    /// Whoever opened the guide without a controller closes it with any click or key, which does nothing else.
    pub fn close_guide(&mut self, events: &mut Vec<egui::Event>) {
        let pressed = |e: &egui::Event| matches!(e, egui::Event::PointerButton { pressed: true, .. } | egui::Event::Key { pressed: true, .. } | egui::Event::Text(_));
        if self.guide && events.iter().any(pressed) {
            self.guide = false;
            events.retain(|e| !pressed(e));
        }
    }

    pub fn linked(&self) -> bool {
        self.link.is_some()
    }

    pub fn set_front(&self, on: bool) {
        if let Some(l) = &self.link {
            l.set_front(on);
        }
    }

    /// Something is in motion, so keep drawing.
    pub fn busy(&self) -> bool {
        !self.fake_events.is_empty() || self.axes.moving() || self.glide.is_some() || self.card.is_some() || self.target.is_some() || (self.menu.is_some() && self.menu_seen < 1.0) || self.pointer.is_some_and(|p| p.1.elapsed() < Duration::from_secs(3))
    }

    /// Mouse or keyboard took over.
    pub fn yield_to_keys(&mut self) {
        if !self.by_keys {
            self.yield_to_mouse();
        }
    }

    /// Arrows without other keys move the focus, instead of what else they do.
    pub fn arrows(&mut self, events: &mut Vec<egui::Event>) {
        let way = |k: &Key| match k {
            Key::ArrowLeft => Some(Btn::Left),
            Key::ArrowRight => Some(Btn::Right),
            Key::ArrowUp => Some(Btn::Up),
            Key::ArrowDown => Some(Btn::Down),
            _ => None,
        };
        events.retain(|e| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            let Some(b) = way(key).filter(|_| modifiers.is_none()) else { return true };
            self.fake_events.push(Event::Pressed(b));
            self.by_keys = true;
            false
        });
    }

    pub fn yield_to_mouse(&mut self) {
        self.on = false;
        self.by_keys = false;
        self.pointer = None;
    }

    /// The place being chosen while winding.
    pub fn glide_at(&self) -> Option<f64> {
        self.glide.as_ref().map(|g| g.at)
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some() || self.guide
    }

    fn buzz(&self, s: &Settings, b: &[Buzz]) {
        if let Some(l) = self.link.as_ref().filter(|_| s.pad_rumble) {
            l.buzz(b);
        }
    }

    /// For tests: "on", "off", "low", a button such as "A" or "Lb", or an axis such as "rt/0.6".
    pub fn pretend(&mut self, what: &str) {
        let info = Info { name: "Xbox Series controller".into(), battery: Some(3) };
        match what {
            "on" => self.fake_events.push(Event::Connected(info)),
            "off" => self.fake_events.push(Event::Gone),
            "low" => self.fake_events.push(Event::Low),
            _ => {
                if let Some((axis, v)) = what.split_once('/') {
                    let v: f32 = v.parse().unwrap_or(0.0);
                    let a = self.fake.get_or_insert_default();
                    match axis {
                        "lt" => a.lt = v,
                        "rt" => a.rt = v,
                        "lx" => a.left.0 = v,
                        "ly" => a.left.1 = v,
                        "rx" => a.right.0 = v,
                        "ry" => a.right.1 = v,
                        // Held down until set to 0.
                        _ => {
                            let bit = crate::pad::ALL.iter().find(|b| format!("{:?}", b.0) == axis).map_or(0, |b| b.1);
                            a.buttons = if v > 0.0 { a.buttons | bit } else { a.buttons & !bit };
                        }
                    }
                } else if let Some(b) = crate::pad::ALL.iter().find(|b| format!("{:?}", b.0) == what) {
                    self.fake_events.push(Event::Pressed(b.0));
                }
            }
        }
    }

    /// Where the frame is, for tests.
    pub fn ring(&self) -> Option<Rect> {
        self.ring.map(|r| Rect::from_min_max(r.min.round(), r.max.round()))
    }

    pub fn target(&self) -> Option<Id> {
        self.target.map(|t| t.0)
    }

    fn hit(&self, b: Btn) -> bool {
        self.pressed.contains(&b)
    }

    /// The direction that counts in this frame: at once, then again and again, faster the longer it is held.
    fn step(&mut self, now: Instant) -> Option<Dir> {
        let tapped = [(Btn::Up, Dir::Up), (Btn::Down, Dir::Down), (Btn::Left, Dir::Left), (Btn::Right, Dir::Right)];
        let a = &self.axes;
        // Tilted far enough to mean it; once counted, it may come back a little.
        let need = if self.held.is_some() { 0.35 } else { 0.55 };
        let (x, y) = a.left;
        let tilt = if x.abs().max(y.abs()) < need {
            None
        } else if x.abs() > y.abs() {
            Some(if x > 0.0 { Dir::Right } else { Dir::Left })
        } else {
            Some(if y > 0.0 { Dir::Up } else { Dir::Down })
        };
        let down = tapped.iter().find(|t| a.held(t.0)).map(|t| t.1).or(tilt);
        if let Some(t) = tapped.iter().find(|t| self.pressed.contains(&t.0)) {
            self.held = Some((t.1, now, now));
            return Some(t.1);
        }
        match (down, &mut self.held) {
            (None, h) => {
                *h = None;
                None
            }
            (Some(d), Some((was, since, last))) if d == *was => {
                let time = now - *since;
                let pause = Duration::from_millis(if time > Duration::from_millis(1500) { 60 } else { 115 });
                (time > Duration::from_millis(360) && now - *last >= pause).then(|| {
                    *last = now;
                    d
                })
            }
            (Some(d), h) => {
                *h = Some((d, now, now));
                Some(d)
            }
        }
    }
}

/// Where the controller is working.
#[derive(PartialEq, Debug)]
enum Place {
    /// Nothing but the film.
    Film,
    /// Cards, buttons and lists.
    Pages,
}

fn place(ctx: &egui::Context, p: &Player, u: &UiState) -> Place {
    let panels = u.subs.open || u.tech_open || u.playlist_open || u.episodes_open || u.info_open || u.about_open || u.online.open || u.extras.tv_open || u.prefs.up();
    if (p.media.is_some() || p.opening.is_some()) && !panels && !egui::Popup::is_any_open(ctx) { Place::Film } else { Place::Pages }
}

/// Takes in the controller and acts on it. Returns what the interface should receive as if typed or clicked.
pub fn act(ctx: &egui::Context, p: &mut Player, s: &mut Settings, u: &mut UiState) -> Vec<egui::Event> {
    let now = Instant::now();
    let c = &mut u.pad;
    let dt = (now - c.before).as_secs_f32().min(0.05);
    c.before = now;
    c.begin = c.prefer;
    (c.options, c.go_on, c.typed, c.shoulder, c.prefer) = (false, false, false, 0, None);
    c.pressed.clear();
    c.axes = c.fake.or_else(|| c.link.as_ref().map(|l| l.axes())).unwrap_or_default();
    let mut news = std::mem::take(&mut c.fake_events);
    while let Some(e) = c.link.as_ref().and_then(|l| l.take()) {
        news.push(e);
    }
    for e in news {
        match e {
            Event::Connected(i) => {
                c.card = Some((Card::Here(i.clone()), now));
                (c.here, c.on) = (Some(i), true);
                c.buzz(s, HELLO);
                // The very first time, show what everything does.
                if !std::mem::replace(&mut s.pad_known, true) {
                    c.guide = true;
                }
            }
            Event::Gone => {
                c.card = Some((Card::Gone, now));
                // Whoever was watching with it wants to miss nothing while looking for a battery.
                if c.on && p.playing() {
                    p.paused = true;
                }
                (c.here, c.menu, c.guide, c.held, c.on, c.pointer) = (None, None, false, None, false, None);
                if let Some(g) = c.glide.take() {
                    p.seek(g.at);
                }
            }
            Event::Low => c.card = Some((Card::Low, now)),
            Event::Pressed(b) => c.pressed.push(b),
        }
    }
    if !c.pressed.is_empty() || c.axes.moving() {
        c.on = true;
        u.last_move = now;
        u.touched = now;
    }
    // The mouse was taken up, or another film, before this one had gone where it was wound to.
    let on = c.on;
    if let Some(g) = c.glide.take_if(|g| !on || g.film.as_deref() != p.current()) {
        if g.film.as_deref() == p.current() {
            p.seek(g.at);
            p.paused = !g.playing;
        }
    }
    if !on {
        return vec![];
    }
    let step = c.step(now);
    let mut out = vec![];
    if pointer(ctx, dt, u, &mut out) {
        return out;
    }
    if u.pad.guide {
        if u.pad.pressed.iter().any(|b| matches!(b, Btn::A | Btn::B | Btn::Menu)) {
            u.pad.guide = false;
            u.pad.buzz(s, PUSH);
        }
        return out;
    }
    if u.pad.hit(Btn::View) {
        u.actions.push(Action::Fullscreen);
        u.pad.buzz(s, PUSH);
    }
    if u.pad.hit(Btn::Menu) {
        u.pad.menu = if u.pad.menu.is_some() { None } else { Some(0) };
        (u.pad.menu_seen, u.pad.menu_ring) = (0.0, 0.0);
        egui::Popup::close_all(ctx);
        u.pad.buzz(s, PUSH);
        return out;
    }
    // To the side one sees, also when the page is turned over. The film itself never is.
    let turned = crate::mirror::on() && (u.pad.menu.is_some() || place(ctx, p, u) == Place::Pages);
    let step = step.map(|d| match d {
        Dir::Left if turned => Dir::Right,
        Dir::Right if turned => Dir::Left,
        d => d,
    });
    if u.pad.menu.is_some() {
        quick(step, p, s, u);
        return out;
    }
    match place(ctx, p, u) {
        Place::Film => film(step, dt, p, s, u),
        Place::Pages => pages(ctx, step, p, s, u, &mut out),
    }
    out
}

/// The right stick moves a pointer, so that everything can be reached. Returns whether it was clicked.
fn pointer(ctx: &egui::Context, dt: f32, u: &mut UiState, out: &mut Vec<egui::Event>) -> bool {
    let (x, y) = u.pad.axes.right;
    if u.split > 0.0 && u.pad.pointer.is_none() && x != 0.0 {
        // While comparing, it moves the line instead.
        u.split = (u.split + x * x.abs() * dt * 0.9).clamp(0.01, 0.99);
        return false;
    }
    let screen = ctx.viewport_rect();
    if x != 0.0 || y != 0.0 {
        let from = u.pad.pointer.map_or(screen.center(), |p| p.0);
        let speed = screen.width() * 0.75 * dt;
        let to = screen.clamp(from + egui::vec2(x * x.abs(), -y * y.abs()) * speed);
        u.pad.pointer = Some((to, Instant::now()));
        out.push(egui::Event::PointerMoved(to));
    }
    let Some((at, since)) = u.pad.pointer else { return false };
    if since.elapsed() > Duration::from_secs(3) {
        u.pad.pointer = None;
        out.push(egui::Event::PointerGone);
        return false;
    }
    if u.pad.hit(Btn::Rs) {
        u.pad.pointer = Some((at, Instant::now()));
        for pressed in [true, false] {
            out.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        }
        return true;
    }
    false
}

/// Seconds per second when winding: gentle at first, and in long films further than in short ones.
fn wind(trigger: f32, stick: f32, duration: f64) -> f64 {
    let far = (duration / 14.0).clamp(30.0, 400.0);
    let t = trigger as f64;
    t.signum() * (t.abs() * 6.0 + t.abs().powi(3) * far) + (stick as f64).powi(3) * 25.0
}

fn film(step: Option<Dir>, dt: f32, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let c = &mut u.pad;
    if c.hit(Btn::B) {
        if let Some(g) = c.glide.take() {
            // Back to where it was.
            p.paused = !g.playing;
            c.settled = true;
            c.buzz(s, PUSH);
            return;
        }
        c.buzz(s, PUSH);
        leave(p, s, u);
        return;
    }
    if p.media.is_none() {
        return; // still opening
    }
    let duration = p.duration();
    let a = c.axes;
    // Winding: the triggers go far, the stick goes fine, the cross goes in steps of ten seconds that add up.
    let sideways = a.left.0.abs() > a.left.1.abs();
    let speed = wind(a.rt - a.lt, if sideways { a.left.0 } else { 0.0 }, duration);
    let jump = match step {
        Some(Dir::Left) if a.left.0 == 0.0 => -s.jump,
        Some(Dir::Right) if a.left.0 == 0.0 => s.jump,
        _ => 0.0,
    };
    c.settled &= a.moving();
    if c.settled {
        return;
    }
    if duration > 0.0 && (speed != 0.0 || jump != 0.0) {
        let (t, playing) = (p.time(), p.playing());
        let g = c.glide.get_or_insert_with(|| Glide { film: p.current().map(str::to_string), at: t, playing, still: Instant::now() });
        let old = g.at;
        g.at = (g.at + speed * dt as f64 + jump).clamp(0.0, (duration - 1.0).max(0.0));
        g.still = Instant::now();
        let new = g.at;
        p.paused = true;
        let between = |t: f64| t > old.min(new) && t <= old.max(new);
        let chapter = p.media.as_ref().is_some_and(|m| m.info.chapters.iter().any(|x| x.0 > 1.0 && between(x.0)));
        if chapter {
            c.buzz(s, MARK);
        } else if jump != 0.0 || ((old / 60.0).floor() != (new / 60.0).floor() && speed.abs() < 240.0) {
            c.buzz(s, TICK);
        }
    }
    if let Some(g) = &c.glide {
        // Let go: after a breath the film is there. The cross waits a little longer for the next press.
        let breath = Duration::from_millis(if a.moving() { 0 } else { 280 });
        if c.hit(Btn::A) || (speed == 0.0 && !a.moving() && g.still.elapsed() > breath) {
            let g = c.glide.take().unwrap();
            p.seek(g.at);
            p.paused = !g.playing;
            c.settled = true;
            c.buzz(s, PUSH);
        }
        return;
    }
    match step {
        Some(d @ (Dir::Up | Dir::Down)) if a.left == (0.0, 0.0) || !sideways => {
            volume(p, s, if d == Dir::Up { 0.05 } else { -0.05 });
            c.buzz(s, if s.volume <= 0.0 || s.volume >= 1.5 { WALL } else { TICK });
        }
        _ => {}
    }
    for b in c.pressed.clone() {
        match b {
            Btn::A => {
                p.toggle_pause(s);
                u.toggled = Some(Instant::now());
                u.pad.buzz(s, PUSH);
            }
            Btn::X => {
                subtitles(p, u);
                u.pad.buzz(s, PUSH);
            }
            Btn::Y => {
                if p.upcoming(s).is_some() {
                    p.advance(s);
                } else if p.intro_left(s).is_some() {
                    p.skip_intro();
                } else {
                    p.say(now_playing(p));
                }
                u.pad.buzz(s, PUSH);
            }
            // As with every music player: first back to the beginning, then to the one before.
            Btn::Lb if p.time() > 15.0 => {
                p.seek(0.0);
                p.say("From the beginning");
                u.pad.buzz(s, PUSH);
            }
            Btn::Lb | Btn::Rb => {
                p.next(if b == Btn::Lb { -1 } else { 1 }, s);
                u.pad.buzz(s, PUSH);
            }
            Btn::Ls => {
                s.muted = !s.muted;
                p.say(if s.muted { "Muted" } else { "Sound on" });
                u.pad.buzz(s, PUSH);
            }
            Btn::Rs => {
                u.split = if u.split > 0.0 { 0.0 } else { 0.5 };
                p.say(if u.split > 0.0 { "Original on the left, enhanced on the right. The right stick moves the line." } else { "Comparison off" });
                u.pad.buzz(s, PUSH);
            }
            _ => {}
        }
    }
}

/// From the film to the page of its series, or to the start page.
fn leave(p: &mut Player, s: &Settings, u: &mut UiState) {
    let film = p.current().map(str::to_string);
    p.stop();
    if let Some(f) = film.filter(|_| s.show_library) {
        u.home.shelf.show_film(p, s, &f);
    }
}

fn subtitles(p: &mut Player, u: &mut UiState) {
    let said = if let Some(l) = p.subs.on[0].as_ref() {
        u.pad.last_sub = Some(l.source.clone());
        p.subs.choose(0, None);
        "Subtitles off".to_string()
    } else {
        let all = tracks(p);
        let again = all.iter().find(|t| Some(&t.0) == u.pad.last_sub.as_ref()).or(all.first()).cloned();
        match again {
            Some((source, label)) => {
                p.subs.choose(0, Some(source));
                format!("Subtitles: {label}")
            }
            None => "No subtitles found".into(),
        }
    };
    p.say(said);
}

fn tracks(p: &Player) -> Vec<(Source, String)> {
    let inside = p.subs.inside.iter().map(|t| (Source::Inside(t.index), t.label.clone()));
    inside.chain(p.subs.files.iter().map(|f| (Source::File(f.path.clone()), f.label.clone()))).collect()
}

/// "Moonfield, season 1, episode 1. 16:43 of 24:25, ends at 21:40".
fn now_playing(p: &Player) -> String {
    let path = std::path::Path::new(p.current().unwrap_or(""));
    let title = crate::history::group(path).1;
    let episode = crate::episodes::of(path).map_or(String::new(), |e| format!(", {}", e.label().to_lowercase()));
    let left = (p.duration() - p.time()).max(0.0) / p.speed.max(0.1);
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let end = (t.wHour as u64 * 3600 + t.wMinute as u64 * 60 + t.wSecond as u64 + left as u64) / 60 % 1440;
    if p.duration() <= 0.0 {
        return format!("{title}{episode}\n{}", clock_text(p.time())); // a live stream
    }
    format!("{title}{episode}\n{} of {}, ends at {:02}:{:02}", clock_text(p.time()), clock_text(p.duration()), end / 60, end % 60)
}

/// Everything the focus can go to: in the topmost window if there is one, else on the page.
fn spots(ctx: &egui::Context, u: &UiState) -> Vec<(Id, Rect)> {
    let popup = egui::Popup::is_any_open(ctx) || u.home.shelf.asking();
    let window = u.info_open || u.about_open || u.online.open || u.extras.tv_open;
    let screen = ctx.viewport_rect().size();
    let all: Vec<(Id, Rect)> = ctx.viewport(|v| {
        let w = &v.prev_pass.widgets;
        let prefs = egui::LayerId::new(Order::Foreground, Id::new(if u.prefs.features { "features" } else { "preferences" }));
        let layers = w.layers().filter(|(l, _)| match l.order {
            _ if u.prefs.up() => l.order == Order::Foreground && (**l == prefs) != popup,
            Order::Foreground => popup || !window,
            Order::Middle => window && !popup,
            Order::Background => !popup && !window,
            _ => false,
        });
        let usable = |r: &egui::WidgetRect| {
            let z = r.rect.size();
            // Sliders are only dragged; so are scroll bars and the edges of panels, but those are tall.
            let slider = r.sense.senses_drag() && !r.sense.senses_click() && z.y < 36.0 && z.x > 60.0;
            r.enabled && r.sense.is_focusable() && (r.sense.senses_click() || slider) && z.x > 8.0 && z.y > 8.0 && (z.x < screen.x * 0.9 || z.y < screen.y * 0.7)
        };
        layers.flat_map(|(_, r)| r.iter().filter(|r| usable(r)).map(|r| (r.id, r.rect))).collect()
    });
    // What only holds other spots, such as a whole menu, is none itself.
    let holds = |a: &(Id, Rect)| all.iter().any(|b| b.0 != a.0 && a.1.contains_rect(b.1) && a.1.area() > b.1.area() * 1.5);
    all.iter().filter(|a| !holds(a)).copied().collect()
}

/// The nearest spot in a direction. What lies straight ahead is preferred, but nothing is out of reach.
fn toward(from: Rect, d: Dir, all: &[(Id, Rect)], me: Id) -> Option<Id> {
    let score = |r: &Rect| {
        // Turned so that the way is always along x.
        let (ahead, gap, a, b) = match d {
            Dir::Right => (r.center().x - from.center().x, r.min.x - from.max.x, from.y_range(), r.y_range()),
            Dir::Left => (from.center().x - r.center().x, from.min.x - r.max.x, from.y_range(), r.y_range()),
            Dir::Down => (r.center().y - from.center().y, r.min.y - from.max.y, from.x_range(), r.x_range()),
            Dir::Up => (from.center().y - r.center().y, from.min.y - r.max.y, from.x_range(), r.x_range()),
        };
        let thick = if matches!(d, Dir::Left | Dir::Right) { from.width().min(r.width()) } else { from.height().min(r.height()) };
        if ahead <= 1.0 || gap < -0.5 * thick {
            return None;
        }
        let aside = (b.min - a.max).max(a.min - b.max).max(0.0);
        // Sideways one stays in the row; up and down may go far to the side.
        let sideways = matches!(d, Dir::Left | Dir::Right);
        if sideways && aside > 4.0 {
            return None;
        }
        Some(gap.max(0.0) + aside * 0.6 + (a.center() - b.center()).abs() * 0.08)
    };
    all.iter().filter(|x| x.0 != me).filter_map(|x| Some((x.0, score(&x.1)?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}

fn key(k: Key) -> egui::Event {
    egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

fn pages(ctx: &egui::Context, step: Option<Dir>, p: &mut Player, s: &mut Settings, u: &mut UiState, out: &mut Vec<egui::Event>) {
    let all = spots(ctx, u);
    let focus = ctx.memory(|m| m.focused()).and_then(|f| all.iter().find(|x| x.0 == f).copied());
    let go = |ctx: &egui::Context, u: &mut UiState, id: Id| {
        ctx.memory_mut(|m| m.request_focus(id));
        u.pad.target = Some((id, 3));
    };
    // The triggers leaf through long lists, and stop at their end.
    let cards: Vec<(Id, Rect)> = all.iter().filter(|x| x.1.height() > 60.0).copied().collect();
    let leafing = step.is_none();
    let leaf = if u.pad.axes.rt > 0.2 { Some(Dir::Down) } else if u.pad.axes.lt > 0.2 { Some(Dir::Up) } else { None };
    let step = step.or_else(|| {
        let d = leaf?;
        let now = Instant::now();
        let due = u.pad.held.is_none_or(|h| h.0 != d || now - h.2 > Duration::from_millis(90));
        due.then(|| {
            u.pad.held = Some((d, now, now));
            d
        })
    });
    if let Some(d) = step {
        match focus {
            None => {
                if let Some(id) = u.pad.begin.filter(|b| all.iter().any(|x| x.0 == *b)).or_else(|| first(&all)) {
                    go(ctx, u, id);
                }
            }
            Some((id, r)) => {
                let slider = ctx.viewport(|v| v.prev_pass.widgets.get(id).is_some_and(|w| w.sense.senses_drag() && !w.sense.senses_click()));
                if slider && matches!(d, Dir::Left | Dir::Right) {
                    u.pad.typed = true;
                    out.push(key(if d == Dir::Left { Key::ArrowLeft } else { Key::ArrowRight }));
                    u.pad.buzz(s, TICK);
                } else if let Some(n) = toward(r, d, if leafing && r.height() > 60.0 { &cards } else { &all }, id) {
                    go(ctx, u, n);
                    u.pad.buzz(s, TICK);
                } else if u.pad.pressed.iter().any(|b| matches!(b, Btn::Up | Btn::Down | Btn::Left | Btn::Right)) {
                    u.pad.buzz(s, WALL);
                }
            }
        }
    }
    for b in u.pad.pressed.clone() {
        match b {
            Btn::A => {
                if focus.is_some() {
                    u.pad.typed = true;
                    out.push(key(Key::Enter));
                } else if let Some(id) = first(&all) {
                    go(ctx, u, id);
                }
                u.pad.buzz(s, PUSH);
            }
            Btn::B => {
                let back = back(ctx, p, u);
                u.pad.buzz(s, if back { PUSH } else { WALL });
            }
            Btn::X => u.pad.options = !u.prefs.up(),
            Btn::Y => u.pad.go_on = p.media.is_none() && !u.prefs.up(),
            Btn::Lb => u.pad.shoulder = -1,
            Btn::Rb => u.pad.shoulder = 1,
            _ => {}
        }
        if matches!(b, Btn::X | Btn::Y | Btn::Lb | Btn::Rb) {
            u.pad.buzz(s, PUSH);
        }
    }
    if u.prefs.open {
        u.prefs.turn(std::mem::take(&mut u.pad.shoulder));
    } else if u.tech_open && u.pad.shoulder != 0 {
        u.tab = (u.tab as i32 + u.pad.shoulder).rem_euclid(crate::ui::TABS.len() as i32) as usize;
        u.pad.shoulder = 0;
    } else if u.subs.open && u.pad.shoulder != 0 {
        u.subs.turn(u.pad.shoulder);
        u.pad.shoulder = 0;
    }
}

/// Cards are more interesting than the menus above them.
fn first(all: &[(Id, Rect)]) -> Option<Id> {
    let order = |r: &Rect| (r.width() * r.height() < 9000.0, r.min.y as i32, r.min.x as i32);
    all.iter().filter(|x| x.1.min.y >= 0.0).min_by_key(|x| order(&x.1)).map(|x| x.0)
}

/// In a menu or window one begins at the top.
fn top_left(all: &[(Id, Rect)]) -> Option<Id> {
    all.iter().min_by_key(|x| (x.1.min.y as i32, x.1.min.x as i32)).map(|x| x.0)
}

/// One step back. Returns false when there is nothing to leave.
fn back(ctx: &egui::Context, p: &Player, u: &mut UiState) -> bool {
    if egui::Popup::is_any_open(ctx) {
        egui::Popup::close_all(ctx);
        return true;
    }
    if std::mem::take(&mut u.prefs.features) {
        return true;
    }
    if u.prefs.open {
        u.prefs.close();
        return true;
    }
    for open in [&mut u.extras.tv_open, &mut u.online.open, &mut u.info_open, &mut u.about_open, &mut u.tech_open, &mut u.episodes_open, &mut u.playlist_open] {
        if std::mem::take(open) {
            return true;
        }
    }
    if std::mem::take(&mut u.subs.open) {
        u.subs.timing = false;
        return true;
    }
    if p.media.is_none() && (u.home.shelf.asking() || u.home.shelf.open()) {
        u.home.shelf.close();
        return true;
    }
    false
}

/// Keeps the focus in view inside a scrolling page. Call at the end of its contents.
pub fn follow(ui: &egui::Ui, u: &UiState) {
    follow_at(ui, u.pad.target());
}

pub fn follow_at(ui: &egui::Ui, target: Option<Id>) {
    let Some(id) = target else { return };
    if let Some(r) = ui.ctx().read_response(id).map(|r| r.rect).filter(|r| ui.min_rect().expand(2.0).contains(r.center())) {
        let tall = r.height() > ui.clip_rect().height() * 0.6;
        ui.scroll_to_rect(r.expand(if tall { 0.0 } else { 14.0 }), None);
    }
}

// ---------------------------------------------------------------------------------------------- the quick menu

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Subtitles,
    Size,
    Timing,
    Sound,
    Speed,
    Upscaler,
    Motion,
    Compare,
    Shape,
    Intro,
    Next,
    Sleep,
    Fullscreen,
    SubtitlePanel,
    Technology,
    Episodes,
    Library,
    Rumble,
    Hints,
    Guide,
    Features,
    Preferences,
    Home,
    Quit,
}

fn items(p: &Player, u: &UiState, timer: bool) -> Vec<Item> {
    use Item::*;
    let mut v = vec![];
    if p.media.is_some() {
        v.extend([Subtitles, Size, Timing]);
        if p.media.as_ref().is_some_and(|m| m.info.audio.len() > 1) {
            v.push(Sound);
        }
        v.extend([Speed, Upscaler, Motion, Compare, Shape, Intro, Next, Sleep, Fullscreen, Episodes, SubtitlePanel, Technology, Rumble, Hints, Guide, Features, Preferences, Home]);
    } else {
        v.extend([Fullscreen, Library, Upscaler, Motion, Intro, Next, Sleep, Rumble, Hints, Guide, Features, Preferences, Quit]);
    }
    v.retain(|i| *i != Sleep || timer);
    let _ = u;
    v
}

pub const UPSCALERS: [(Upscaler, &str); 7] = [(Upscaler::Off, "Off"), (Upscaler::DriverAi, "RTX Super Resolution"), (Upscaler::Anime4k, "Anime4K"), (Upscaler::Fsr, "AMD FSR 1"), (Upscaler::Nis, "NVIDIA Image Scaling"), (Upscaler::Lanczos, "Lanczos"), (Upscaler::Bilinear, "Bilinear")];
pub const MOTIONS: [(FrameGen, &str); 4] = [(FrameGen::Off, "Off"), (FrameGen::Blend, "Frame Blending"), (FrameGen::Motion, "Motion Interpolation"), (FrameGen::NvFlow, "NVIDIA Optical Flow")];
const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

fn yes(b: bool) -> String {
    if b { "On" } else { "Off" }.into()
}

/// Name, value, and whether left and right change it.
fn text(i: Item, p: &Player, s: &Settings, u: &UiState) -> (&'static str, String, bool) {
    use Item::*;
    let pick = |n: &str| n.to_string();
    match i {
        Subtitles => ("Subtitles", p.subs.on[0].as_ref().map_or("Off".into(), |l| l.label.clone()), true),
        Size => ("Subtitle size", format!("{:.0}%", p.subs.style().size * 100.0), true),
        Timing => ("Subtitle timing", if p.subs.keep() == crate::subtrack::Keep::Speech { format!("Automatic ({:+.2} s)", p.subs.timing().offset) } else { format!("{:+.2} s", p.subs.timing().offset) }, true),
        Sound => ("Sound", p.media.as_ref().and_then(|m| m.info.audio.iter().find(|t| Some(t.index) == p.audio_track)).map_or(String::new(), |t| t.label.clone()), true),
        Speed => ("Speed", format!("{:.2}x", p.speed), true),
        Item::Upscaler => ("Upscaling", UPSCALERS.iter().find(|x| x.0 == s.upscaler).map_or(String::new(), |x| pick(x.1)), true),
        Motion => ("Frame generation", MOTIONS.iter().find(|x| x.0 == s.framegen).map_or(String::new(), |x| pick(x.1)), true),
        Compare => ("Compare with the original", yes(u.split > 0.0), true),
        Shape => ("Picture size", p.subs.shape().name(), true),
        Intro => ("Skip intros by itself", yes(s.auto_skip), true),
        Next => ("Go on to the next episode", yes(s.auto_next), true),
        Sleep => ("Sleep timer", u.sleep.short(), true),
        Fullscreen => ("Full screen", yes(u.fullscreen), true),
        SubtitlePanel => ("More about subtitles", String::new(), false),
        Technology => ("More about the picture", String::new(), false),
        Episodes => ("All episodes", String::new(), false),
        Library => ("Library on the start page", yes(s.show_library), true),
        Rumble => ("Vibration", yes(s.pad_rumble), true),
        Hints => ("Button hints", yes(s.pad_hints), true),
        Guide => ("What the buttons do", String::new(), false),
        Features => ("Features", String::new(), false),
        Preferences => ("All preferences", String::new(), false),
        Home => ("Leave the film", String::new(), false),
        Quit => ("Quit the player", String::new(), false),
    }
}

/// The neighbour of the current choice, round and round.
fn turn<T: PartialEq + Copy>(all: &[T], now: T, d: i32) -> T {
    let i = all.iter().position(|x| *x == now).unwrap_or(0) as i32;
    all[(i + d).rem_euclid(all.len() as i32) as usize]
}

fn change(i: Item, d: i32, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    use Item::*;
    let on = d > 0;
    match i {
        Subtitles => {
            let all = tracks(p);
            let now = p.subs.on[0].as_ref().and_then(|l| all.iter().position(|t| t.0 == l.source)).map_or(0, |i| i as i32 + 1);
            let n = (now + d).rem_euclid(all.len() as i32 + 1);
            p.subs.choose(0, all.get((n - 1).max(0) as usize).filter(|_| n > 0).map(|t| t.0.clone()));
        }
        Size => _ = p.subs.resize(Some(d as f32)),
        Timing => {
            let t = p.time();
            p.subs.drag(t, d as f64 * 0.05);
        }
        Sound => {
            let all: Vec<i32> = p.media.as_ref().map(|m| m.info.audio.iter().map(|t| t.index).collect()).unwrap_or_default();
            if let Some(now) = p.audio_track {
                p.choose_audio(turn(&all, now, d));
            }
        }
        Speed => {
            let next = if on { SPEEDS.iter().find(|v| **v > p.speed + 0.01) } else { SPEEDS.iter().rev().find(|v| **v < p.speed - 0.01) };
            if let Some(v) = next {
                p.set_speed(*v);
            }
        }
        Item::Upscaler => s.upscaler = turn(&UPSCALERS.map(|x| x.0), s.upscaler, d),
        Motion => s.framegen = turn(&MOTIONS.map(|x| x.0), s.framegen, d),
        Compare => u.split = if u.split > 0.0 { 0.0 } else { 0.5 },
        Shape => {
            use crate::shape::Shape as S;
            let d0 = S::default();
            let all = [d0, S { fill: true, ..d0 }, S { aspect: Some((16, 9)), ..d0 }, S { stretch: true, ..d0 }, S { zoom: 1.2, ..d0 }, S { zoom: 1.5, ..d0 }];
            p.subs.set_shape(turn(&all, p.subs.shape(), d));
        }
        Intro => s.auto_skip = !s.auto_skip,
        Next => s.auto_next = !s.auto_next,
        Sleep => u.sleep.turn(d, p),
        Fullscreen => u.actions.push(Action::Fullscreen),
        Library => s.show_library = !s.show_library,
        Rumble => s.pad_rumble = !s.pad_rumble,
        Hints => s.pad_hints = !s.pad_hints,
        _ => {}
    }
}

fn quick(step: Option<Dir>, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let list = items(p, u, s.sleep_timer);
    let mut row = u.pad.menu.unwrap_or(0).min(list.len() - 1);
    if u.pad.hit(Btn::B) {
        u.pad.menu = None;
        u.pad.buzz(s, PUSH);
        return;
    }
    match step {
        Some(Dir::Up) => row = if row == 0 { list.len() - 1 } else { row - 1 },
        Some(Dir::Down) => row = (row + 1) % list.len(),
        Some(d) if text(list[row], p, s, u).2 => change(list[row], if d == Dir::Right { 1 } else { -1 }, p, s, u),
        _ => {}
    }
    if step.is_some() {
        u.pad.buzz(s, TICK);
    }
    u.pad.menu = Some(row);
    if u.pad.hit(Btn::A) {
        u.pad.buzz(s, PUSH);
        let i = list[row];
        if text(i, p, s, u).2 {
            change(i, 1, p, s, u);
            return;
        }
        u.pad.menu = None;
        match i {
            Item::SubtitlePanel => u.subs.open = true,
            Item::Technology => u.tech_open = true,
            Item::Episodes => u.episodes_open = true,
            Item::Guide => u.pad.guide = true,
            Item::Features => u.prefs.features = true,
            Item::Preferences => u.prefs.show(None, p, s),
            Item::Home => leave(p, s, u),
            Item::Quit => u.actions.push(Action::Quit),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------- drawing

fn label(b: Btn) -> (&'static str, Option<Color32>) {
    match b {
        Btn::A => ("A", Some(Color32::from_rgb(96, 190, 84))),
        Btn::B => ("B", Some(Color32::from_rgb(226, 74, 66))),
        Btn::X => ("X", Some(Color32::from_rgb(66, 140, 236))),
        Btn::Y => ("Y", Some(Color32::from_rgb(240, 190, 50))),
        Btn::Lb => ("LB", None),
        Btn::Rb => ("RB", None),
        Btn::Ls => ("L", None),
        Btn::Rs => ("R", None),
        _ => ("", None),
    }
}

/// A button as it looks on the controller, `h` high, with its left middle at `at`. Returns its width.
fn glyph(draw: &Painter, b: Btn, at: Pos2, h: f32, seen: f32) -> f32 {
    let (t, color) = label(b);
    let ink = |c: Color32| c.gamma_multiply(seen);
    let edge = Stroke::new(1.4_f32, ink(Color32::from_gray(190)));
    let c = at + egui::vec2(h / 2.0, 0.0);
    match b {
        Btn::Lb | Btn::Rb => {
            let r = Rect::from_min_size(at - egui::vec2(0.0, h * 0.4), egui::vec2(h * 1.35, h * 0.8));
            draw.rect(r, h * 0.28, ink(Color32::from_gray(52)), edge, egui::StrokeKind::Inside);
            draw.text(r.center(), Align2::CENTER_CENTER, t, FontId::proportional(h * 0.5), ink(Color32::WHITE));
            h * 1.35
        }
        Btn::Menu | Btn::View => {
            draw.circle(c, h / 2.0, ink(Color32::from_gray(52)), edge);
            let w = Stroke::new((h * 0.07).max(1.2), ink(Color32::WHITE));
            if b == Btn::Menu {
                for y in [-0.16, 0.0, 0.16] {
                    draw.hline(c.x - h * 0.2..=c.x + h * 0.2, c.y + y * h, w);
                }
            } else {
                let q = Rect::from_center_size(c, Vec2::splat(h * 0.28));
                draw.rect_stroke(q.translate(Vec2::splat(-h * 0.07)), 1.0, w, egui::StrokeKind::Middle);
                draw.rect(q.translate(Vec2::splat(h * 0.07)), 1.0, ink(Color32::from_gray(52)), w, egui::StrokeKind::Middle);
            }
            h
        }
        Btn::Up | Btn::Down | Btn::Left | Btn::Right => {
            let arm = h * 0.3;
            for z in [egui::vec2(h * 0.92, arm), egui::vec2(arm, h * 0.92)] {
                draw.rect_filled(Rect::from_center_size(c, z), 2.0, ink(Color32::from_gray(125)));
            }
            h
        }
        _ => {
            match color {
                Some(k) => draw.circle_filled(c, h / 2.0, ink(k)),
                None => draw.circle(c, h / 2.0, ink(Color32::from_gray(52)), edge),
            };
            draw.text(c, Align2::CENTER_CENTER, t, FontId::proportional(h * 0.62), ink(if color.is_some() { Color32::from_gray(15) } else { Color32::WHITE }));
            h
        }
    }
}

/// A trigger or a stick, which are no buttons.
fn word(draw: &Painter, t: &str, at: Pos2, h: f32, seen: f32) -> f32 {
    let g = draw.layout_no_wrap(t.into(), FontId::proportional(h * 0.5), Color32::WHITE.gamma_multiply(seen));
    let r = Rect::from_min_size(at - egui::vec2(0.0, h * 0.4), egui::vec2((g.size().x + h * 0.6).max(h), h * 0.8));
    draw.rect(r, h * 0.28, Color32::from_gray(52).gamma_multiply(seen), Stroke::new(1.4_f32, Color32::from_gray(190).gamma_multiply(seen)), egui::StrokeKind::Inside);
    draw.galley(r.center() - g.size() / 2.0, g, Color32::WHITE);
    r.width()
}

/// A small picture of the controller. What is pushed on the real one lights up.
fn portrait(draw: &Painter, r: Rect, a: &Axes, seen: f32) {
    let keep = crate::mirror::Keep::begin(draw.ctx(), draw.layer_id(), r);
    portrait_kept(draw, r, a, seen);
    keep.end(draw.ctx(), r, false);
}

fn portrait_kept(draw: &Painter, r: Rect, a: &Axes, seen: f32) {
    let k = r.width() / 100.0;
    let at = |x: f32, y: f32| r.min + egui::vec2(x * k, y * k);
    let ink = |c: Color32| c.gamma_multiply(seen);
    let body = ink(Color32::from_gray(205));
    let dark = ink(Color32::from_gray(45));
    // Triggers and shoulders behind the body.
    for (x, push, b) in [(16.0, a.lt, Btn::Lb), (64.0, a.rt, Btn::Rb)] {
        let hot = |on: f32| ink(Color32::from_gray(110).lerp_to_gamma(accent(), on));
        draw.rect_filled(Rect::from_min_size(at(x + 3.0, 0.0 + push * 3.0), egui::vec2(14.0, 10.0) * k), 4.0 * k, hot(push));
        draw.rect_filled(Rect::from_min_size(at(x, 7.0), egui::vec2(20.0, 7.0) * k), 3.0 * k, hot(a.held(b) as u8 as f32));
    }
    // One outline for body and grips: half of it, and the other half mirrored.
    let half = [(50.0, 11.0), (66.0, 11.0), (74.0, 9.5), (82.0, 12.0), (87.5, 19.0), (92.0, 32.0), (95.5, 46.0), (95.5, 55.0), (92.0, 60.5), (86.5, 61.5), (81.0, 58.0), (75.5, 51.0), (71.0, 47.5), (64.0, 46.5), (50.0, 46.5)];
    let fill = |d: f32| {
        // Triangles from the middle of each half; the outline alone is not convex.
        let mut m = egui::Mesh::default();
        for x in [1.0f32, -1.0] {
            let p = |q: (f32, f32)| at(50.0 + (q.0 - 50.0) * x + d, q.1 + d);
            let first = m.vertices.len() as u32;
            m.colored_vertex(p((66.0, 29.0)), if d == 0.0 { body } else { ink(Color32::from_gray(150)) });
            half.iter().for_each(|q| m.colored_vertex(p(*q), if d == 0.0 { body } else { ink(Color32::from_gray(150)) }));
            (1..half.len() as u32).for_each(|i| m.add_triangle(first, first + i, first + i + 1));
            m.add_triangle(first, first + half.len() as u32, first + 1);
        }
        m
    };
    draw.add(egui::Shape::mesh(fill(0.0)));
    for x in [1.0f32, -1.0] {
        // Smooths the edge, which a mesh leaves jagged.
        let line: Vec<Pos2> = half.iter().map(|q| at(50.0 + (q.0 - 50.0) * x, q.1)).collect();
        draw.add(egui::Shape::line(line, Stroke::new(2.4 * k, body)));
    }
    for (x, y, tilt, b) in [(28.0, 24.0, a.left, Btn::Ls), (61.0, 38.0, a.right, Btn::Rs)] {
        draw.circle_filled(at(x, y), 7.6 * k, dark);
        draw.circle_filled(at(x + tilt.0 * 2.6, y - tilt.1 * 2.6), 5.2 * k, if a.held(b) || tilt != (0.0, 0.0) { ink(accent()) } else { ink(Color32::from_gray(90)) });
    }
    let cross = at(39.0, 38.0);
    for z in [egui::vec2(14.0, 4.6), egui::vec2(4.6, 14.0)] {
        draw.rect_filled(Rect::from_center_size(cross, z * k), 1.4 * k, dark);
    }
    for (b, d) in [(Btn::Up, egui::vec2(0.0, -4.7)), (Btn::Down, egui::vec2(0.0, 4.7)), (Btn::Left, egui::vec2(-4.7, 0.0)), (Btn::Right, egui::vec2(4.7, 0.0))] {
        if a.held(b) {
            draw.rect_filled(Rect::from_center_size(cross + d * k, Vec2::splat(4.6 * k)), 1.4 * k, ink(accent()));
        }
    }
    for (b, x, y) in [(Btn::Y, 72.0, 16.8), (Btn::X, 64.8, 24.0), (Btn::B, 79.2, 24.0), (Btn::A, 72.0, 31.2)] {
        let on = a.held(b);
        let c = label(b).1.unwrap();
        draw.circle_filled(at(x, y), if on { 4.4 } else { 3.7 } * k, if on { ink(c) } else { dark });
        draw.text(at(x, y), Align2::CENTER_CENTER, label(b).0, FontId::proportional(4.6 * k), if on { ink(Color32::BLACK) } else { ink(c) });
    }
    for (b, x) in [(Btn::View, 45.0), (Btn::Menu, 55.0)] {
        draw.circle_filled(at(x, 22.0), 2.0 * k, if a.held(b) { ink(accent()) } else { dark });
    }
    draw.circle_filled(at(50.0, 15.0), 3.0 * k, ink(Color32::WHITE));
}

fn ease(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

/// Everything the controller adds to the screen. Call last.
pub fn draw(ctx: &egui::Context, area: Rect, controls: bool, p: &Player, s: &Settings, u: &mut UiState) {
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let top = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("couch")));
    if u.pad.on && place(ctx, p, u) == Place::Pages && !u.pad.menu_open() {
        // Something always has the focus, so that the first push already goes somewhere.
        let all = spots(ctx, u);
        let over = egui::Popup::is_any_open(ctx) || u.home.shelf.asking();
        let old = ctx.memory(|m| m.focused());
        let mut now = old.filter(|f| all.iter().any(|x| x.0 == *f));
        // A panel that has just opened takes the focus, at its first line below the heading.
        let side = |r: &Rect| (r.min.x >= area.max.x - 1.0 || r.max.x <= area.min.x + 1.0) && r.min.y > area.min.y + 40.0 && r.max.y < area.max.y + 1.0;
        let open = !over && (u.subs.open || u.tech_open || u.playlist_open || u.episodes_open);
        let inside: Vec<(Id, Rect)> = if open { all.iter().filter(|x| side(&x.1)).copied().collect() } else { vec![] };
        if open && !u.pad.panel && !inside.is_empty() {
            now = None;
        }
        if !open || !inside.is_empty() {
            u.pad.panel = open;
        }
        if over && now.is_none() {
            u.pad.under = u.pad.under.or(old);
        }
        if now.is_none() {
            ctx.request_repaint();
            let back = if over { None } else { u.pad.under.take().filter(|f| all.iter().any(|x| x.0 == *f)) };
            let begin = if over { top_left(&all) } else if !inside.is_empty() { top_left(&inside) } else { back.or(u.pad.prefer).or_else(|| first(&all)) };
            if let Some(id) = begin {
                ctx.memory_mut(|m| m.request_focus(id));
                u.pad.target = Some((id, 4));
                ctx.request_repaint();
            }
        }
        ring(ctx, dt, &top, now, u);
        if s.pad_hints && u.pad.here.is_some() {
            hints(&top, area, controls.then_some(u.free), page_hints(p, u));
        }
    } else {
        u.pad.ring = None;
        if u.pad.on && s.pad_hints && u.pad.here.is_some() && controls && p.media.is_some() && !u.pad.menu_open() {
            let wind = u.pad.glide.is_some();
            let y = if p.upcoming(s).is_some() { "Play now" } else if p.intro_left(s).is_some() { "Skip intro" } else { "What is this" };
            let list: &[(Btn, &str)] = if wind { &[(Btn::A, "Go there"), (Btn::B, "Never mind")] } else { &[(Btn::A, if p.paused { "Play" } else { "Pause" }), (Btn::B, "Leave"), (Btn::X, "Subtitles"), (Btn::Y, y), (Btn::Menu, "Menu")] };
            let mut list = list.to_vec();
            if !wind && y != "What is this" {
                list.swap(1, 3); // what is on offer now must not be left out
            }
            hints(&top, area, controls.then_some(u.free), list.iter().map(|x| (x.0, x.1.to_string())).collect());
        }
    }
    if let Some((id, n)) = u.pad.target {
        u.pad.target = (n > 0).then(|| (id, n - 1));
        ctx.request_repaint();
    }
    if let Some((at, since)) = u.pad.pointer {
        let at = crate::mirror::pos(at);
        let seen = (3.0 - since.elapsed().as_secs_f32()).clamp(0.0, 0.4) / 0.4;
        top.circle(at, 9.0, accent().gamma_multiply(0.35 * seen), Stroke::new(2.5_f32, accent().gamma_multiply(seen)));
        top.circle_filled(at, 2.5, Color32::WHITE.gamma_multiply(seen));
    }
    menu(ctx, dt, area, p, s, u);
    if u.pad.guide {
        guide(ctx, u);
    }
    card(ctx, area, u);
}

/// The frame around what has the focus, gliding after it.
fn ring(ctx: &egui::Context, dt: f32, draw: &Painter, now: Option<Id>, u: &mut UiState) {
    let Some(r) = now.and_then(|f| ctx.read_response(f)).map(|r| r.rect).filter(|r| r.is_finite() && r.is_positive()) else { return };
    let to = crate::mirror::around(r).expand(4.0);
    let from = u.pad.ring.filter(|_| !u.pad.by_keys).unwrap_or(to);
    let k = 1.0 - (-dt * 24.0).exp();
    let mix = |a: f32, b: f32| if (a - b).abs() < 0.4 { b } else { a + (b - a) * k };
    let at = Rect::from_min_max(egui::pos2(mix(from.min.x, to.min.x), mix(from.min.y, to.min.y)), egui::pos2(mix(from.max.x, to.max.x), mix(from.max.y, to.max.y)));
    if at != to {
        ctx.request_repaint();
    }
    u.pad.ring = Some(at);
    let round = if at.height() > 60.0 { 12.0 } else { 8.0 };
    for (grow, light) in [(7.0, 0.10), (4.0, 0.18), (2.0, 0.28)] {
        draw.rect_stroke(at.expand(grow), round + grow, Stroke::new(3.0_f32, accent().gamma_multiply(light)), egui::StrokeKind::Middle);
    }
    draw.rect_stroke(at, round, Stroke::new(3.0_f32, accent()), egui::StrokeKind::Middle);
}

fn page_hints(p: &Player, u: &UiState) -> Vec<(Btn, String)> {
    let film = p.media.is_some();
    let mut v = vec![(Btn::A, "Choose".to_string())];
    if film || u.home.shelf.open() || u.home.shelf.asking() || u.prefs.up() || u.tech_open || u.subs.open || u.playlist_open || u.episodes_open {
        v.push((Btn::B, "Back".into()));
    }
    if !film && !u.home.shelf.asking() {
        v.push((Btn::X, if u.home.shelf.open() { "Watched" } else { "Options" }.into()));
        v.push((Btn::Y, "Continue".into()));
    }
    if u.prefs.open || u.tech_open || u.subs.open || u.home.shelf.seasons() > 1 {
        v.push((Btn::Rb, if u.home.shelf.seasons() > 1 && !film { "Season" } else { "Page" }.into()));
    }
    v.push((Btn::Menu, "Menu".into()));
    v
}

/// What the buttons do here: in the free part of the bar, or at the bottom right when the bar is away.
fn hints(draw: &Painter, area: Rect, bar: Option<Rect>, mut list: Vec<(Btn, String)>) {
    let h = 24.0;
    let long = |l: &[(Btn, String)]| l.iter().map(|x| 52.0 + x.1.chars().count() as f32 * 8.0).sum::<f32>();
    while bar.is_some_and(|f| list.len() > 2 && long(&list) > f.width()) {
        list.remove(list.len() - 2);
    }
    let words: Vec<_> = list.iter().map(|(_, t)| draw.layout_no_wrap(t.clone(), FontId::proportional(15.0), Color32::from_gray(235))).collect();
    let each = |b: Btn| if matches!(b, Btn::Lb | Btn::Rb) { h * 1.35 } else { h };
    let width: f32 = list.iter().zip(&words).map(|(x, g)| each(x.0) + 8.0 + g.size().x + 20.0).sum::<f32>() - 20.0;
    let at = match bar {
        // That room is in the bar, which is not turned over.
        Some(f) => egui::pos2(crate::mirror::pos(f.center()).x - width / 2.0 - 14.0, f.center().y - 20.0),
        None => egui::pos2(area.max.x - width - 44.0, area.max.y - 52.0),
    };
    let r = Rect::from_min_size(at, egui::vec2(width + 28.0, 40.0));
    if bar.is_none() {
        draw.rect_filled(r, 20.0, Color32::from_black_alpha(205));
    }
    let mut x = r.min.x + 14.0;
    for ((b, _), g) in list.iter().zip(words) {
        x += glyph(draw, *b, egui::pos2(x, r.center().y), h, 1.0) + 8.0;
        let w = g.size();
        draw.galley(egui::pos2(x, r.center().y - w.y / 2.0), g, Color32::WHITE);
        x += w.x + 20.0;
    }
}

fn menu(ctx: &egui::Context, dt: f32, area: Rect, p: &Player, s: &Settings, u: &mut UiState) {
    let Some(row) = u.pad.menu else { return };
    u.pad.menu_seen = (u.pad.menu_seen + dt / 0.16).min(1.0);
    let seen = ease(u.pad.menu_seen);
    let draw = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("quick menu")));
    draw.rect_filled(ctx.viewport_rect(), 0.0, Color32::from_black_alpha((110.0 * seen) as u8));
    let list = items(p, u, s.sleep_timer);
    let width = (area.width() * 0.42).clamp(380.0, 560.0);
    let high = ((area.height() - 130.0) / list.len() as f32).clamp(26.0, 46.0);
    let full = Rect::from_min_size(egui::pos2(area.max.x - width - 24.0 + (1.0 - seen) * 60.0, area.center().y - (high * list.len() as f32 + 100.0) / 2.0), egui::vec2(width, high * list.len() as f32 + 100.0));
    draw.rect(full, 18.0, Color32::from_rgb(22, 23, 26).gamma_multiply(0.97 * seen), Stroke::new(1.0_f32, Color32::from_gray(70).gamma_multiply(seen)), egui::StrokeKind::Inside);
    let white = |g: u8| Color32::from_gray(g).gamma_multiply(seen);
    draw.text(full.min + egui::vec2(22.0, 18.0), Align2::LEFT_TOP, "Quick menu", FontId::proportional(21.0), white(255));
    // The bar slides between the lines.
    let to = row as f32;
    u.pad.menu_ring += (to - u.pad.menu_ring) * (1.0 - (-dt * 26.0).exp());
    if (u.pad.menu_ring - to).abs() < 0.004 {
        u.pad.menu_ring = to;
    } else {
        ctx.request_repaint();
    }
    let line = |i: f32| Rect::from_min_size(egui::pos2(full.min.x + 10.0, full.min.y + 52.0 + i * high), egui::vec2(width - 20.0, high));
    let bar = line(u.pad.menu_ring).shrink2(egui::vec2(0.0, 1.5));
    draw.rect_filled(bar, 9.0, Color32::from_rgb(84, 48, 8).gamma_multiply(seen));
    draw.rect_stroke(bar, 9.0, Stroke::new(1.6_f32, accent().gamma_multiply(seen)), egui::StrokeKind::Inside);
    for (i, item) in list.iter().enumerate() {
        let r = line(i as f32);
        let here = i == row;
        let (name, value, turns) = text(*item, p, s, u);
        let size = (high * 0.36).clamp(13.0, 17.0);
        let n = draw.text(egui::pos2(r.min.x + 14.0, r.center().y), Align2::LEFT_CENTER, name, FontId::proportional(size), white(if here { 255 } else { 205 }));
        let room = r.max.x - 14.0 - if here { 18.0 } else { 0.0 } - n.max.x - 30.0;
        let mut job = egui::text::LayoutJob::simple_singleline(shown(&value).into_owned(), FontId::proportional(size), if here { accent().gamma_multiply(seen) } else { white(160) });
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(40.0));
        let g = ctx.fonts_mut(|f| f.layout_job(job));
        let mut x = r.max.x - 14.0;
        let arrow = |x: f32, d: f32| {
            let v = |a: f32, b: f32| egui::pos2(x + a * d, r.center().y + b);
            draw.add(egui::Shape::convex_polygon(vec![v(4.0, 0.0), v(-3.0, -5.0), v(-3.0, 5.0)], accent().gamma_multiply(seen), Stroke::NONE));
        };
        if here && turns {
            arrow(x - 4.0, 1.0);
            x -= 18.0;
        }
        let w = g.size();
        draw.galley(egui::pos2(x - w.x, r.center().y - w.y / 2.0), g, Color32::WHITE);
        if here && turns {
            arrow(x - w.x - 12.0, -1.0);
        } else if !turns {
            draw.text(egui::pos2(x, r.center().y), Align2::RIGHT_CENTER, "\u{203a}", FontId::proportional(size * 1.3), white(150));
        }
    }
    let mut x = full.min.x + 22.0;
    let y = full.max.y - 25.0;
    for (b, t) in [(Btn::Left, "Change"), (Btn::A, "Choose"), (Btn::B, "Close")] {
        x += glyph(&draw, b, egui::pos2(x, y), 22.0, seen) + 7.0;
        x = draw.text(egui::pos2(x, y), Align2::LEFT_CENTER, t, FontId::proportional(14.0), white(190)).max.x + 18.0;
    }
}

/// The controller with everything it does, which lights up while buttons are tried.
fn guide(ctx: &egui::Context, u: &UiState) {
    let draw = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("guide")));
    let screen = ctx.viewport_rect();
    draw.rect_filled(screen, 0.0, Color32::from_black_alpha(225));
    let k = (screen.width() / 1180.0).min(screen.height() / 760.0).clamp(0.6, 1.5);
    let c = screen.center();
    let gray = Color32::from_gray(170);
    let name = u.pad.here.as_ref().map_or("Controller", |i| i.name.as_str());
    draw.text(egui::pos2(c.x, c.y - 345.0 * k), Align2::CENTER_CENTER, name, FontId::proportional(30.0 * k), Color32::WHITE);
    draw.text(egui::pos2(c.x, c.y - 312.0 * k), Align2::CENTER_CENTER, "Try the buttons: they light up here.", FontId::proportional(16.0 * k), gray);
    portrait(&draw, Rect::from_center_size(egui::pos2(c.x, c.y - 200.0 * k), egui::vec2(270.0, 170.0) * k), &u.pad.axes, 1.0);
    enum K {
        B(Btn),
        W(&'static str),
    }
    let film = [
        (K::B(Btn::A), "Play and pause"),
        (K::B(Btn::B), "Back to the series"),
        (K::B(Btn::X), "Subtitles on and off"),
        (K::B(Btn::Y), "Skip the intro, play the next episode"),
        (K::W("LT  RT"), "Wind: the harder, the faster"),
        (K::W("Left stick"), "Wind gently"),
        (K::B(Btn::Left), "Jump; up and down: volume"),
        (K::B(Btn::Rb), "Next episode; LB: the one before"),
        (K::B(Btn::Rs), "Compare with the original picture"),
    ];
    let pages = [
        (K::B(Btn::Left), "Move; the left stick too"),
        (K::B(Btn::A), "Open"),
        (K::B(Btn::B), "Back"),
        (K::B(Btn::X), "Options, or mark as watched"),
        (K::B(Btn::Y), "Continue where you stopped"),
        (K::B(Btn::Rb), "Next season; LB: the one before"),
        (K::W("LT  RT"), "Leaf through long lists"),
        (K::W("Right stick"), "Pointer, like a mouse; press to click"),
        (K::B(Btn::Menu), "Quick menu, everywhere"),
        (K::B(Btn::View), "Full screen, everywhere"),
    ];
    for (x, title, list) in [(c.x - 500.0 * k, "While watching", &film[..]), (c.x + 60.0 * k, "In the library", &pages[..])] {
        let y = c.y - 85.0 * k;
        draw.text(egui::pos2(x, y), Align2::LEFT_CENTER, title, FontId::proportional(20.0 * k), accent());
        for (i, (b, t)) in list.iter().enumerate() {
            let at = egui::pos2(x, y + (38.0 + i as f32 * 36.0) * k);
            match b {
                K::B(b) => glyph(&draw, *b, at, 26.0 * k, 1.0),
                K::W(w) => word(&draw, w, at, 26.0 * k, 1.0),
            };
            draw.text(at + egui::vec2(112.0 * k, 0.0), Align2::LEFT_CENTER, *t, FontId::proportional(16.5 * k), Color32::from_gray(228));
        }
    }
    let y = c.y + 345.0 * k;
    let w = glyph(&draw, Btn::A, egui::pos2(c.x - 60.0 * k, y), 26.0 * k, 1.0);
    draw.text(egui::pos2(c.x - 60.0 * k + w + 9.0, y), Align2::LEFT_CENTER, if u.pad.here.is_some() { "Got it" } else { "Got it, or click anywhere" }, FontId::proportional(17.0 * k), Color32::WHITE);
}

/// Slides in at the top when a controller comes or goes.
fn card(ctx: &egui::Context, area: Rect, u: &mut UiState) {
    let Some((what, since)) = u.pad.card.clone() else { return };
    let t = since.elapsed().as_secs_f32();
    const STAY: f32 = 4.0;
    if t > STAY {
        u.pad.card = None;
        return;
    }
    ctx.request_repaint();
    let seen = ease(t / 0.35) * (1.0 - ease((t - STAY + 0.4) / 0.4));
    let draw = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("controller card")));
    let r = Rect::from_center_size(egui::pos2(area.center().x, area.min.y + 24.0 + 42.0 - (1.0 - seen) * 70.0), egui::vec2(430.0, 84.0));
    draw.rect(r, 22.0, Color32::from_rgb(24, 25, 28).gamma_multiply(0.97 * seen), Stroke::new(1.5_f32, if what == Card::Gone { Color32::from_gray(90) } else { accent() }.gamma_multiply(seen)), egui::StrokeKind::Inside);
    let pad = Axes::default();
    portrait(&draw, Rect::from_min_size(r.min + egui::vec2(18.0, 13.0), egui::vec2(92.0, 58.0)), &pad, seen * if what == Card::Gone { 0.4 } else { 1.0 });
    let (title, below) = match &what {
        Card::Here(i) => (
            i.name.clone(),
            match i.battery {
                None => "Connected".to_string(),
                Some(0) => "Connected, the battery is nearly empty".into(),
                Some(n) => format!("Connected, battery {}", ["empty", "low", "good", "full"][n.min(3) as usize]),
            },
        ),
        Card::Gone => ("Controller disconnected".into(), "It is found again as soon as it is back.".into()),
        Card::Low => ("Controller battery".into(), "Nearly empty. Time for a cable or new batteries.".into()),
    };
    let x = r.min.x + 128.0;
    draw.text(egui::pos2(x, r.center().y - 12.0), Align2::LEFT_CENTER, title, FontId::proportional(18.5), Color32::WHITE.gamma_multiply(seen));
    let color = if matches!(&what, Card::Here(i) if i.battery != Some(0)) { GOOD } else { Color32::from_gray(180) };
    draw.text(egui::pos2(x, r.center().y + 13.0), Align2::LEFT_CENTER, below, FontId::proportional(14.0), color.gamma_multiply(seen));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Vec<(Id, Rect)> {
        // Two wide cards above, a button at the far right, three cards, then a row of small buttons.
        let r = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
        let all = [r(0.0, 100.0, 250.0, 200.0), r(270.0, 100.0, 250.0, 200.0), r(1100.0, 320.0, 90.0, 34.0), r(0.0, 370.0, 390.0, 280.0), r(400.0, 370.0, 390.0, 280.0), r(800.0, 370.0, 390.0, 280.0), r(0.0, 760.0, 46.0, 32.0), r(54.0, 760.0, 34.0, 28.0)];
        all.iter().enumerate().map(|(i, r)| (Id::new(i), *r)).collect()
    }

    #[test]
    fn focus_goes_where_one_expects() {
        let g = grid();
        let go = |i: usize, d: Dir| toward(g[i].1, d, &g, g[i].0).map(|id| g.iter().position(|x| x.0 == id).unwrap());
        assert_eq!(go(0, Dir::Right), Some(1));
        assert_eq!(go(0, Dir::Left), None, "the wall");
        assert_eq!(go(0, Dir::Down), Some(3));
        assert_eq!(go(5, Dir::Up), Some(2), "the button above");
        assert_eq!(go(2, Dir::Up), Some(1), "nothing is out of reach");
        assert_eq!(go(4, Dir::Up), Some(1));
        assert_eq!(go(4, Dir::Right), Some(5));
        assert_eq!(go(5, Dir::Down), Some(7), "from the far side down to the bar");
        assert_eq!(go(7, Dir::Left), Some(6));
        assert_eq!(first(&g), Some(g[0].0));
    }

    #[test]
    fn directions_repeat_faster_the_longer_they_are_held() {
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        let mut c = Couch { axes: Axes { left: (0.0, -0.9), ..Default::default() }, ..Default::default() };
        assert_eq!(c.step(ms(0)), Some(Dir::Down), "at once");
        assert_eq!(c.step(ms(200)), None, "then a pause");
        let count = |c: &mut Couch, from: u64, to: u64| (from..to).step_by(6).filter(|n| c.step(ms(*n)).is_some()).count();
        let (slow, fast) = (count(&mut c, 400, 1000), count(&mut c, 1600, 2200));
        assert!((4..=6).contains(&slow) && fast >= 8, "{slow} {fast}");
        c.axes.left = (0.0, -0.4);
        c.step(ms(2205));
        assert!(c.held.is_some(), "a little looser is still held");
        c.axes.left = (0.1, 0.0);
        assert_eq!((c.step(ms(2300)), c.held.is_some()), (None, false));
        c.axes.left = (0.0, -0.5);
        assert_eq!(c.step(ms(2400)), None, "not far enough to begin");
    }

    #[test]
    fn winding_is_gentle_first_and_fast_later() {
        let d = 1440.0;
        assert_eq!(wind(0.0, 0.0, d), 0.0);
        assert!(wind(0.2, 0.0, d) < 3.0 && wind(1.0, 0.0, d) > 90.0);
        assert!(wind(-1.0, 0.0, d) < -90.0 && wind(0.0, 1.0, d) == 25.0);
        assert!(wind(1.0, 0.0, 7200.0) > wind(1.0, 0.0, d), "long films need more");
    }

    #[test]
    fn choices_go_round() {
        assert_eq!((turn(&[1, 2, 3], 3, 1), turn(&[1, 2, 3], 1, -1), turn(&[1, 2, 3], 9, 1)), (1, 3, 2));
    }
}
