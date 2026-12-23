//! Menus, transport bar and the Technology panel.
use crate::app::{volume, Action, UiState};
use crate::arabic::shown;
use crate::audio::BANDS;
use crate::driver_ai;
use crate::home;
use crate::hotkeys::{self, Cmd};
use crate::look::{self, icon};
use crate::prefs;
use crate::pipeline::{AiState, Pipeline};
use crate::player::{clock_text, Player};
use crate::settings::{AnimeSize, FgRate, FrameGen, Settings, Upscaler};
use crate::subtrack::Source;
use crate::subui;
use egui::{Align, Align2, Color32, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Slider, Stroke, Ui};
use std::time::{Duration, Instant};

pub use look::accent;
pub const GOOD: Color32 = Color32::from_rgb(110, 200, 120);
const WARN: Color32 = Color32::from_rgb(240, 180, 70);
const PANEL: Color32 = look::SURFACE;

pub const TABS: [&str; 6] = ["Upscaling", "Frame generation", "Restoration", "Colour", "Audio", "Status"];

/// A picture on its way from the page to the place of the film.
pub struct Flight {
    picture: egui::TextureHandle,
    from: Rect,
    since: Instant,
    /// The film is there.
    landed: Option<Instant>,
    /// Chosen by a key: the picture stands at its place at once, only to bridge the opening.
    still: bool,
}

impl Flight {
    pub fn start(ctx: &egui::Context, picture: &egui::TextureHandle, from: Rect) -> Option<Self> {
        Some(Self { picture: picture.clone(), from, since: Instant::now(), landed: None, still: look::calm() || !look::by_mouse(ctx) })
    }
}

/// What was clicked grows until it is the film, so that there is no black in between and one sees where it went.
fn fly(ui: &Ui, area: Rect, p: &Player, u: &mut UiState) {
    let Some(f) = &mut u.flight else { return };
    let long = f.since.elapsed().as_secs_f32();
    if p.cur.is_some() && (f.still || long > 0.16) {
        f.landed.get_or_insert_with(Instant::now);
    }
    let seen = f.landed.map_or(1.0, |t| 1.0 - t.elapsed().as_secs_f32() / if f.still { 0.08 } else { 0.14 });
    if seen <= 0.0 || long > 5.0 || (p.media.is_none() && p.opening.is_none()) {
        u.flight = None;
        return;
    }
    let z = f.picture.size_vec2();
    let to = Rect::from_center_size(area.center(), z * (area.width() / z.x).min(area.height() / z.y));
    let k = if f.still { 1.0 } else { look::settle(f.since, 0.3) };
    let draw = ui.painter();
    draw.rect_filled(area, 0.0, Color32::from_black_alpha((255.0 * seen) as u8));
    crate::shelf::cover(draw, &f.picture, look::between(f.from, to, k), 10.0 * (1.0 - k), Color32::WHITE.gamma_multiply(seen));
    ui.ctx().request_repaint();
}

/// Lays everything out and returns the rectangle left for video, in points.
pub fn build(ctx: &egui::Context, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) -> Rect {
    // Larger menus and text, as far as the window has room for them.
    let room = ctx.content_rect().width() * ctx.zoom_factor() / 880.0;
    let scale = if u.mini { 1.0 } else { s.ui_scale.min(room).max(1.0) };
    if (ctx.zoom_factor() - scale).abs() > 0.005 {
        ctx.set_zoom_factor(scale);
    }
    look::set_accent(ctx, s.accent);
    if u.mini {
        return small(ctx, p, s, u);
    }
    let show = !u.fullscreen || u.clip.is_some() || u.last_move.elapsed() < Duration::from_secs(2) || u.scrub.is_some() || u.menu_open || u.pad.glide_at().is_some() || (u.pad.on && (u.subs.open || u.tech_open || u.playlist_open || u.episodes_open));
    // The click that closes a menu must not also pause.
    let menu_was_open = std::mem::take(&mut u.menu_open);
    if !u.fullscreen {
        egui::TopBottomPanel::top("menu").frame(Frame::new().fill(PANEL).inner_margin(Margin::symmetric(8, 3))).show(ctx, |ui| {
            egui::MenuBar::new().ui(ui, |ui| menus(ui, p, s, u));
        });
    }
    // The start page has no use for it, and more room for pictures without.
    let bar = show && (p.media.is_some() || p.opening.is_some());
    if bar {
        let fill = if u.fullscreen { Color32::TRANSPARENT } else { PANEL };
        egui::TopBottomPanel::bottom("controls").show_separator_line(false).frame(Frame::new().fill(fill).inner_margin(Margin { left: 18, right: 18, top: 6, bottom: 10 })).show(ctx, |ui| {
            if u.fullscreen {
                let r = ui.max_rect().expand2(egui::vec2(18.0, 10.0));
                let dark = Rect::from_min_max(egui::pos2(r.min.x, r.min.y - 70.0), r.max);
                let draw = ctx.layer_painter(egui::LayerId::background()); // beyond the edge of the bar
                look::scrim(&draw, Rect::from_min_max(dark.min, egui::pos2(dark.max.x, r.min.y + 10.0)), 190);
                draw.rect_filled(Rect::from_min_max(egui::pos2(r.min.x, r.min.y + 10.0), r.max), 0.0, Color32::from_black_alpha(190));
            }
            // Time runs from the left in every language.
            let whole = Rect::from_x_y_ranges(ctx.viewport_rect().x_range(), ui.max_rect().expand(12.0).y_range());
            crate::mirror::keep(ui, whole, |ui| controls(ui, p, s, u))
        });
    }
    crate::clipui::follow(p, s, u);
    crate::extras::follow(p, s, u);
    if u.clip.is_some() {
        egui::TopBottomPanel::bottom("clip").frame(Frame::new().fill(PANEL).inner_margin(Margin { left: 18, right: 18, top: 9, bottom: 5 })).show(ctx, |ui| crate::clipui::strip(ui, p, s, u));
    }
    if u.subs.timing && (show || !p.playing()) {
        egui::TopBottomPanel::bottom("timing").frame(Frame::new().fill(PANEL).inner_margin(Margin::symmetric(12, 6))).show(ctx, |ui| subui::strip(ui, p, u));
    }
    if u.subs.open && show && side(ctx, "Subtitles", &hotkeys::shown(s, Cmd::SubtitlePanel), false, 345.0, |ui| subui::panel(ui, p, s, u)) {
        (u.subs.open, u.subs.timing) = (false, false); // they were opened together
    }
    if u.tech_open && show && side(ctx, "Technology", &hotkeys::shown(s, Cmd::Technology), false, 360.0, |ui| technology(ui, p, s, u, pipe, hz)) {
        u.tech_open = false;
    }
    if u.playlist_open && show && side(ctx, "Playlist", &hotkeys::shown(s, Cmd::Playlist), true, 280.0, |ui| playlist(ui, p, s, u)) {
        u.playlist_open = false;
    }
    if u.episodes_open && show && side(ctx, "Episodes", &hotkeys::shown(s, Cmd::Episodes), true, 270.0, |ui| home::episode_list(ui, p, s, u)) {
        u.episodes_open = false;
    }
    if p.media.is_some() || p.opening.is_some() {
        u.home.leave();
    }
    if !s.thumbnails || u.thumbs.as_ref().is_some_and(|t| p.current() != Some(t.path.as_str())) {
        u.thumbs = None;
    }
    let mut area = Rect::ZERO;
    egui::CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
        area = ui.max_rect();
        let r = ui.allocate_rect(area, Sense::CLICK); // without Sense::FOCUSABLE: it is no place for the controller to go
        // Acts on the first click at once. A double click toggles twice, which leaves playback as it was.
        if r.clicked() && p.media.is_some() && !menu_was_open {
            p.toggle_pause(s);
            u.toggled = Some(Instant::now());
        }
        if r.double_clicked() {
            u.actions.push(Action::Fullscreen);
            u.toggled = None;
        }
        r.context_menu(|ui| {
            u.menu_open = true;
            if ui.button(if p.paused { "Play" } else { "Pause" }).clicked() {
                p.toggle_pause(s);
                ui.close();
            }
            menus(ui, p, s, u);
        });
        if r.hovered() {
            let (d, ctrl) = ctx.input(|i| {
                i.events.iter().fold((0.0, false), |(d, c), e| match e {
                    egui::Event::MouseWheel { delta, modifiers, .. } => (d + delta.y, c || modifiers.command),
                    _ => (d, c),
                })
            });
            if d != 0.0 && ctrl {
                if p.media.is_some() {
                    let said = p.subs.resize(Some(d.signum()));
                    p.say(said);
                }
            } else if d != 0.0 && p.media.is_some() {
                volume(p, s, 0.05 * d.signum());
            }
        }
        if let Some(o) = p.opening.as_ref().filter(|o| o.since.elapsed() > Duration::from_millis(if u.flight.is_some() { 900 } else { 250 })) {
            let name = o.url.rsplit(['/', '\\']).next().unwrap_or(&o.url);
            ui.put(Rect::from_center_size(area.center() - egui::vec2(0.0, 34.0), egui::vec2(36.0, 36.0)), egui::Spinner::new().size(34.0).color(accent()));
            ui.painter().text(area.center() + egui::vec2(0.0, 14.0), Align2::CENTER_CENTER, format!("Opening {}", shown(name)), FontId::proportional(18.0), Color32::from_gray(210));
        } else if p.media.is_none() && p.opening.is_none() && !home::first_screen(ui, area, p, s, u) {
            home::welcome(ui, area, s, u);
        }
        if let Some(t) = u.toggled.map(|t| t.elapsed().as_secs_f32() / 0.55).filter(|t| *t < 1.0 && p.media.is_some()) {
            let fade = 1.0 - t * t;
            let (at, size) = (area.center(), 34.0 + 10.0 * t);
            ui.painter().circle_filled(at, size, Color32::from_black_alpha((150.0 * fade) as u8));
            look::play_sign(ui.painter(), at, 27.0, p.paused, Color32::WHITE.gamma_multiply(fade));
            ctx.request_repaint();
        }
        if u.split > 0.0 && p.cur.is_some() {
            let place = if u.fullscreen { ctx.viewport_rect() } else { area };
            crate::mirror::keep(ui, place, |ui| divider(ui, place, p, u, show));
        }
        fly(ui, if u.fullscreen { ctx.viewport_rect() } else { area }, p, u);
        pause_title(ui, area, p, s, u);
        let c = ui.painter();
        if p.media.is_some() && p.cur.is_none() && p.media.as_ref().unwrap().info.video.is_none() {
            let t = p.media.as_ref().unwrap().info.title.clone();
            c.text(area.center(), Align2::CENTER_CENTER, shown(&t), FontId::proportional(26.0), Color32::from_gray(210));
        }
        if let Some((m, at)) = &p.message {
            let long = at.elapsed().as_secs_f32();
            if long < 3.0 {
                let seen = if look::calm() { 1.0 } else { ((3.0 - long) / 0.2).clamp(0.0, 1.0) };
                if seen < 1.0 {
                    ctx.request_repaint();
                }
                let g = c.layout(shown(m).into_owned(), FontId::proportional(17.0), look::TEXT, area.width() * 0.8);
                let pos = area.right_top() + egui::vec2(-g.size().x - 36.0, 28.0);
                c.rect_filled(Rect::from_min_size(pos, g.size()).expand2(egui::vec2(14.0, 9.0)), 10.0, Color32::from_black_alpha((205.0 * seen) as u8));
                c.galley_with_override_text_color(pos, g, look::TEXT.gamma_multiply(seen));
            }
        }
        if s.show_stats && p.media.is_some() {
            let list = figures(p, pipe, s, u, hz);
            figures_over(c, area.left_top() + egui::vec2(24.0, 22.0), &list, u, hz);
        }
    });
    if !u.prefs.up() {
        offer_next(ctx, p, s, area);
        offer_skip(ctx, p, s, area, show);
        good_night(ctx, p, u, area);
        if p.media.is_none() && p.opening.is_none() {
            let free = !u.home.shelf.taken_out() && p.history.forgotten().is_none();
            crate::update::show(ctx, s, &mut u.update, free, u.real);
        }
    }
    windows(ctx, p, s, u);
    prefs::window(ctx, p, s, u, pipe, hz);
    crate::features::window(ctx, p, s, u);
    crate::couch::draw(ctx, area, bar, p, s, u);
    area
}

/// The small window: the film alone, and what one needs of the controls while the mouse is over it.
fn small(ctx: &egui::Context, p: &mut Player, s: &mut Settings, u: &mut UiState) -> Rect {
    let mut area = Rect::ZERO;
    egui::CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
        area = ui.max_rect();
        let r = ui.allocate_rect(area, Sense::CLICK | Sense::DRAG);
        let over = ui.rect_contains_pointer(area) && u.last_move.elapsed() < Duration::from_secs(3);
        let pos = r.interact_pointer_pos();
        let corner = Rect::from_min_max(area.max - egui::vec2(22.0, 22.0), area.max);
        if r.drag_started() {
            u.actions.push(if pos.is_some_and(|q| corner.contains(q)) { Action::ResizeWindow } else { Action::DragWindow });
        }
        if r.double_clicked() {
            u.actions.push(Action::Mini);
        } else if r.clicked() {
            p.toggle_pause(s);
        }
        let d: f32 = ctx.input(|i| i.events.iter().map(|e| if let egui::Event::MouseWheel { delta, .. } = e { delta.y } else { 0.0 }).sum());
        if d != 0.0 && over {
            volume(p, s, 0.05 * d.signum());
        }
        let c = ui.painter().clone();
        if over || p.paused {
            let dur = p.duration();
            if dur > 0.0 {
                let bar = Rect::from_min_max(egui::pos2(area.min.x, area.max.y - if over { 6.0 } else { 3.0 }), area.max);
                c.rect_filled(bar, 0.0, Color32::from_black_alpha(150));
                c.rect_filled(Rect::from_min_size(bar.min, egui::vec2(bar.width() * (p.time() / dur) as f32, bar.height())), 0.0, accent());
            }
        }
        if p.paused {
            c.circle_filled(area.center(), 24.0, Color32::from_black_alpha(150));
            look::play_sign(&c, area.center(), 18.0, false, Color32::WHITE);
        }
        if over {
            for (i, (sign, tip, what)) in [(icon::CLOSE, "Close the film", None), (icon::LARGE, "Back to the large window", Some(Action::Mini))].into_iter().enumerate() {
                let b = Rect::from_min_size(egui::pos2(area.max.x - 34.0 - 34.0 * i as f32, area.min.y + 6.0), egui::vec2(28.0, 28.0));
                let x = ui.interact(b, egui::Id::new(("small", i)), Sense::click()).on_hover_text(tip);
                c.rect_filled(b, 6.0, if x.hovered() { accent() } else { Color32::from_black_alpha(170) });
                c.text(b.center(), Align2::CENTER_CENTER, sign, look::icons(14.0), if x.hovered() { Color32::BLACK } else { Color32::WHITE });
                if x.clicked() {
                    match what {
                        Some(a) => u.actions.push(a),
                        None => p.stop(),
                    }
                }
            }
            // The corner by which it is made larger or smaller.
            for k in [6.0, 11.0, 16.0] {
                c.line_segment([corner.max - egui::vec2(k, 3.0), corner.max - egui::vec2(3.0, k)], Stroke::new(1.5_f32, Color32::from_gray(210)));
            }
            if ui.input(|i| i.pointer.hover_pos()).is_some_and(|q| corner.contains(q)) {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            }
        }
        if let Some((m, _)) = p.message.as_ref().filter(|m| m.1.elapsed() < Duration::from_secs(2)) {
            let g = c.layout(shown(m).into_owned(), FontId::proportional(14.0), Color32::WHITE, area.width() * 0.8);
            let at = area.left_top() + egui::vec2(12.0, 10.0);
            c.rect_filled(Rect::from_min_size(at, g.size()).expand(5.0), 5.0, Color32::from_black_alpha(170));
            c.galley(at, g, Color32::WHITE);
        }
    });
    area
}

/// A panel at the left or right edge. Its cross closes it, and so does pushing it out of the window by its inner edge or
/// any empty place. Returns whether it was closed.
fn side(ctx: &egui::Context, title: &str, key: &str, left: bool, width: f32, content: impl FnOnce(&mut Ui)) -> bool {
    let id = egui::Id::new(("side", title));
    let panel = if left { egui::SidePanel::left(id) } else { egui::SidePanel::right(id) };
    let out = if left { -1.0 } else { 1.0 };
    let mut close = false;
    panel.resizable(false).exact_width(width).show_separator_line(false).frame(Frame::NONE).show(ctx, |ui| {
        let full = ui.max_rect();
        // Opened by the mouse it slides in from its edge, by a key it is simply there.
        let pass = ctx.cumulative_pass_nr();
        let shown = id.with("shown");
        let opened = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or(shown, 0u64), pass)) + 2 < pass;
        let slides = opened && look::by_mouse(ctx) && !look::calm();
        let mut pushed: f32 = if opened { if slides { width * 0.6 } else { 0.0 } } else { ctx.data(|d| d.get_temp(id).unwrap_or(0.0)) };
        let r = full.translate(egui::vec2(pushed * out, 0.0));
        ui.set_clip_rect(full);
        ui.painter().rect_filled(r, 0.0, PANEL);
        // Below everything else, so buttons and sliders keep the mouse for themselves.
        let back = ui.interact(r, id.with("back"), Sense::DRAG);
        let mut inner = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(r.shrink(14.0)));
        inner.horizontal(|ui| {
            ui.label(RichText::new(title).font(look::title(20.0)).color(look::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.add_sized([28.0, 26.0], egui::Button::new(look::ic(icon::CLOSE, 13.0))).on_hover_text(if key.is_empty() { "Close".to_string() } else { format!("Close ({key})") }).clicked();
            });
        });
        content(&mut inner);

        let edge = if left { r.max.x } else { r.min.x };
        let grip = Rect::from_x_y_ranges(edge - 7.0..=edge + 7.0, r.y_range()).intersect(full);
        let grip = ui.interact(grip, id.with("grip"), Sense::DRAG).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let held = grip.hovered() || grip.dragged() || back.dragged();
        ui.painter().vline(edge, r.y_range(), Stroke::new(1.0_f32, Color32::from_gray(50)));
        let pill = Rect::from_center_size(egui::pos2(edge + 5.0 * out, r.center().y), egui::vec2(4.0, if held { 64.0 } else { 44.0 }));
        ui.painter().rect_filled(pill, 2.0, if held { accent() } else { Color32::from_gray(90) });

        let hand = if grip.dragged() || grip.drag_stopped() { &grip } else { &back };
        if hand.dragged() {
            pushed = (pushed + hand.drag_delta().x * out).clamp(0.0, width);
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if hand.drag_stopped() {
            // Far enough, or a quick push in that direction however short.
            close |= pushed > width * 0.25 || (pushed > 6.0 && ctx.input(|i| i.pointer.velocity().x) * out > 350.0);
        } else if pushed > 0.0 {
            // Let go too early: back into place.
            pushed = if pushed < 1.0 { 0.0 } else { pushed * (-ctx.input(|i| i.stable_dt).min(0.05) * 16.0).exp() };
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(id, if close { 0.0 } else { pushed }));
    });
    close
}

/// The line between original and enhanced picture, dragged with the mouse. A double click centres it.
fn divider(ui: &mut Ui, area: Rect, p: &Player, u: &mut UiState, visible: bool) {
    let Some(aspect) = p.aspect() else { return };
    let k = ui.ctx().pixels_per_point();
    let (x, y, w, h) = p.subs.shape().place((area.min.x * k, area.min.y * k, area.width() * k, area.height() * k), aspect as f32);
    let film = Rect::from_min_size(egui::pos2(x / k, y / k), egui::vec2(w / k, h / k));
    let line = |split: f32| film.min.x + film.width() * split;
    let grip = Rect::from_x_y_ranges(line(u.split) - 14.0..=line(u.split) + 14.0, film.y_range()).intersect(area);
    let r = ui.interact(grip, egui::Id::new("divider"), Sense::CLICK | Sense::DRAG).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if let Some(m) = r.interact_pointer_pos().filter(|_| r.dragged()) {
        u.split = ((m.x - film.min.x) / film.width()).clamp(0.01, 0.99);
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        ui.ctx().request_repaint();
    }
    if r.double_clicked() {
        u.split = 0.5;
    }
    if !visible {
        return;
    }
    let held = r.hovered() || r.dragged();
    let at = egui::pos2(line(u.split), film.center().y);
    let size = if held { 19.0 } else { 16.0 };
    let draw = ui.painter();
    draw.circle(at, size, if held { accent() } else { Color32::from_black_alpha(190) }, Stroke::new(2.0_f32, accent()));
    let ink = if held { Color32::BLACK } else { Color32::WHITE };
    for d in [-1.0, 1.0] {
        let v = |x: f32, y: f32| at + egui::vec2(x * d, y);
        draw.add(egui::Shape::convex_polygon(vec![v(11.0, 0.0), v(4.0, -5.5), v(4.0, 5.5)], ink, Stroke::NONE));
    }
    if held {
        for (side, text) in [(-1.0, "Original"), (1.0, "Enhanced")] {
            let g = draw.layout_no_wrap(text.into(), FontId::proportional(14.0), Color32::WHITE);
            let c = at + egui::vec2(side * (size + 16.0 + g.size().x / 2.0), 0.0);
            let b = Rect::from_center_size(c, g.size());
            draw.rect_filled(b.expand2(egui::vec2(8.0, 4.0)), 5.0, Color32::from_black_alpha(190));
            draw.galley(b.min, g, Color32::WHITE);
        }
    }
}

/// Seconds of rest after which a paused film names itself, and how long that takes to appear.
const REST: f32 = 4.0;
const REST_FADE: f32 = 0.9;

/// How long a film has been paused with nobody touching anything.
fn rested(p: &Player, s: &Settings, u: &UiState) -> Option<f32> {
    let since = u.paused_at.filter(|_| s.pause_title && p.paused && p.cur.is_some())?;
    Some(since.max(u.touched).elapsed().as_secs_f32())
}

/// The title is about to appear or just appearing, so keep drawing.
pub fn title_moving(p: &Player, s: &Settings, u: &UiState) -> bool {
    rested(p, s, u).is_some_and(|t| t > REST - 0.1 && t < REST + REST_FADE + 0.6)
}

/// Film or series, episode and position over the darkened picture, until the mouse or a key moves.
fn pause_title(ui: &Ui, area: Rect, p: &Player, s: &Settings, u: &mut UiState) {
    u.paused_at = if p.paused { u.paused_at.or(Some(Instant::now())) } else { None };
    // Not while the picture or the subtitles are being adjusted.
    let busy = u.subs.timing || u.subs.open || u.tech_open || u.info_open || u.about_open || u.online.open || u.extras.tv_open || u.menu_open || u.url.is_some() || u.scrub.is_some() || u.split > 0.0;
    let Some(t) = rested(p, s, u).filter(|t| *t > REST && !busy) else { return };
    let x = ((t - REST) / REST_FADE).clamp(0.0, 1.0);
    let seen = x * x * (3.0 - 2.0 * x);
    let Some(m) = &p.media else { return };
    let path = std::path::Path::new(p.current().unwrap_or(""));
    let network = path.to_string_lossy().contains("://");
    let episode = crate::episodes::of(path).filter(|_| !network);
    let title = if network { m.info.title.clone() } else { crate::history::group(path).1 };

    // Darker on the side of the text.
    let mut shade = egui::Mesh::default();
    for (at, dark) in [(area.left_top(), 195.0), (area.right_top(), 85.0), (area.right_bottom(), 85.0), (area.left_bottom(), 195.0)] {
        shade.colored_vertex(at, Color32::from_black_alpha((dark * seen) as u8));
    }
    shade.add_triangle(0, 1, 2);
    shade.add_triangle(0, 2, 3);
    let draw = ui.painter();
    draw.add(egui::Shape::mesh(shade));

    let big = (area.width() * 0.04).clamp(26.0, 64.0);
    let gray = |g: u8| Color32::from_gray(g).gamma_multiply(seen);
    let left = format!("{} of {}", clock_text(p.time()), clock_text(p.duration()));
    let minutes = ((p.duration() - p.time()) / 60.0).ceil().max(1.0);
    let mut lines = vec![(title, look::title(big), gray(255))];
    let name = if network { String::new() } else { crate::episodes::name(path).title };
    lines.extend(episode.map(|e| (if name.is_empty() { e.label() } else { format!("{}: {name}", e.label()) }, FontId::proportional(big * 0.42), gray(235))));
    if p.duration() > 0.0 {
        lines.push((format!("{left}, {minutes:.0} min left"), look::title(big * 0.34), gray(190)));
    }
    let room = area.width() * 0.8;
    let laid: Vec<_> = lines.into_iter().map(|(t, font, color)| draw.layout(shown(&t).into_owned(), font, color, room)).collect();
    let gap = big * 0.22;
    let height: f32 = laid.iter().map(|g| g.size().y + gap).sum::<f32>() - gap;
    // Low at the left, where the title of a film stands, and clear of faces.
    let mut at = egui::pos2(area.min.x + area.width() * 0.05, area.max.y - height - area.height() * 0.1 + (1.0 - seen) * 10.0);
    for g in laid {
        let h = g.size().y;
        draw.galley(at, g, Color32::WHITE);
        at.y += h + gap;
    }
}

/// "Skip intro", for the first seconds of the opening and then whenever the controls are up.
fn offer_skip(ctx: &egui::Context, p: &mut Player, s: &Settings, area: Rect, controls: bool) {
    let left = p.intro_left(s);
    let since = ctx.data_mut(|d| {
        let at = d.get_temp_mut_or::<Option<f64>>("intro".into(), None);
        *at = left.and(at.or(Some(p.time())));
        at.map_or(0.0, |t| p.time() - t)
    });
    if left.is_none() || (since > 10.0 && !controls) {
        return;
    }
    let mut go = !ctx.wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    egui::Area::new("skip".into()).order(egui::Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(area.right_bottom() - egui::vec2(28.0, 28.0)).show(ctx, |ui| {
        go |= look::quiet(ui, icon::NEXT, "Skip intro", 46.0).on_hover_text("Enter").clicked();
    });
    if go {
        p.skip_intro();
    }
}

/// The last minute of the sleep timer, with a way out.
fn good_night(ctx: &egui::Context, p: &mut Player, u: &mut UiState, area: Rect) {
    use crate::sleep::{after, When};
    if !u.sleep.close() {
        return;
    }
    let secs = |d: Duration| d.as_secs_f32().ceil();
    let text = match (u.sleep.nap, u.sleep.left()) {
        (Some(t), _) => format!("The computer goes to sleep in {:.0} s", secs(t.saturating_duration_since(Instant::now()))),
        (_, Some(l)) if p.media.is_some() => format!("The film pauses in {:.0} s", secs(l)),
        _ => return,
    };
    let (mut more, mut stop) = (false, false);
    let card = egui::Area::new("sleep".into()).order(egui::Order::Foreground).pivot(Align2::CENTER_BOTTOM).fixed_pos(area.center_bottom() - egui::vec2(0.0, 28.0));
    card.show(ctx, |ui| {
        Frame::new().fill(PANEL.gamma_multiply(0.96)).corner_radius(14.0).inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(look::ic(MOON, 18.0).color(accent()));
                ui.label(RichText::new(text).size(16.0).color(look::TEXT));
                ui.add_space(6.0);
                more = u.sleep.nap.is_none() && look::quiet(ui, "", "15 more minutes", 36.0).clicked();
                stop = look::quiet(ui, "", "Stay awake", 36.0).clicked();
            });
        });
    });
    if more {
        u.sleep.set(after(15), p);
    } else if stop {
        u.sleep.set(When::Off, p);
    }
}

/// The choices of the sleep timer, in a menu.
fn sleep_menu(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    use crate::sleep::{after, When, MINUTES};
    u.menu_open = true;
    if one(ui, u.sleep.when == When::Off, "Off") {
        u.sleep.set(When::Off, p);
    }
    for m in MINUTES {
        if one(ui, false, format!("{m} min")) {
            u.sleep.set(after(m), p);
        }
    }
    ui.add_enabled_ui(p.media.is_some(), |ui| {
        if one(ui, u.sleep.when == When::End, "Until the end of this film") {
            u.sleep.set(When::End, p);
        }
    });
    if let Some(l) = u.sleep.left() {
        ui.label(RichText::new(format!("Pauses in {}", clock_text(l.as_secs_f64()))).size(13.0).color(accent()));
    }
    ui.separator();
    tick(ui, &mut s.sleep_pc, "Then let the computer sleep", "");
}

const MOON: &str = "\u{e708}";

/// Card near the end of an episode: go on now, or stay.
fn offer_next(ctx: &egui::Context, p: &mut Player, s: &Settings, area: Rect) {
    let Some(next) = p.upcoming(s) else { return };
    let enter = !ctx.wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let (mut go, mut stay) = (enter, false);
    egui::Area::new("next".into()).order(egui::Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(area.right_bottom() - egui::vec2(28.0, 28.0)).show(ctx, |ui| {
        Frame::new().fill(PANEL.gamma_multiply(0.96)).corner_radius(14.0).inner_margin(Margin::same(20)).show(ui, |ui| {
            ui.set_width(270.0);
            ui.label(RichText::new("Up next").color(Color32::from_gray(165)));
            ui.add(egui::Label::new(RichText::new(shown(&next.title)).font(look::title(21.0)).color(Color32::WHITE)).truncate());
            if s.auto_next {
                ui.label(RichText::new(format!("Starts in {:.0} s", next.left.max(0.0).ceil())).color(Color32::from_gray(165)));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                go |= look::primary(ui, "", "Play now", 40.0).on_hover_text("Enter").clicked();
                stay = look::quiet(ui, "", "Stay here", 40.0).clicked();
            });
        });
    });
    if go {
        p.advance(s);
    } else if stay {
        p.stay = true;
    }
}

/// The icon at the beginning of a line in a menu, always as wide.
fn sign(t: &str, color: Color32) -> egui::Atom<'static> {
    use egui::AtomExt;
    let t = if t.starts_with(|c: char| c >= '\u{e000}') { look::ic(t, 14.0) } else { RichText::new(t).size(13.0) };
    t.color(color).atom_size(egui::vec2(20.0, 14.0))
}

/// A line of a menu: an icon, what it does, and its key.
fn entry(ui: &mut Ui, icon: &str, text: &str, key: &str, enabled: bool) -> bool {
    let b = egui::Button::new((sign(icon, Color32::from_gray(if enabled { 165 } else { 90 })), text)).shortcut_text(crate::lang::literal(key));
    let hit = ui.add_enabled(enabled, b).clicked();
    if hit {
        ui.close();
    }
    hit
}

/// A command with the key it has now.
fn command(ui: &mut Ui, icon: &str, text: &str, c: Cmd, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let always = matches!(c, Cmd::Loop | Cmd::PlayPause | Cmd::VolumeUp | Cmd::VolumeDown | Cmd::Mute | Cmd::Fullscreen);
    let needs_film = (hotkeys::group(c) < 4 && !always) || matches!(c, Cmd::Home | Cmd::Information);
    if entry(ui, icon, text, &hotkeys::shown(s, c), !needs_film || p.media.is_some()) {
        crate::app::perform(c, p, s, u);
    }
}

/// On or off.
fn tick(ui: &mut Ui, v: &mut bool, text: &str, key: &str) -> bool {
    let hit = ui.add(egui::Button::new((sign(if *v { "\u{e73e}" } else { "" }, accent()), text)).shortcut_text(crate::lang::literal(key))).clicked();
    if hit {
        *v = !*v;
        ui.close();
    }
    hit
}

/// One of several.
fn one(ui: &mut Ui, on: bool, text: impl Into<String>) -> bool {
    let hit = ui.add(egui::Button::new((sign(if on { "\u{e915}" } else { "" }, accent()), text.into()))).clicked();
    if hit {
        ui.close();
    }
    hit
}

fn sub(ui: &mut Ui, icon: &str, text: &str, enabled: bool, content: impl FnOnce(&mut Ui)) {
    use egui::containers::menu::SubMenuButton;
    ui.add_enabled_ui(enabled, |ui| {
        let b = egui::Button::new((sign(icon, Color32::from_gray(165)), text)).right_text(SubMenuButton::RIGHT_ARROW);
        SubMenuButton::from_button(b).ui(ui, content);
    });
}

/// What is rarely needed.
fn extras(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    if s.discs {
        for d in u.extras.drives() {
            if entry(ui, "\u{e958}", &format!("Play the disc in {}", crate::lang::literal(&d)), "", true) {
                p.open_files(vec![d], s);
            }
        }
        if entry(ui, "\u{e958}", "Open a disc image (ISO)...", "", true) {
            u.actions.push(Action::OpenDisc);
        }
        if entry(ui, "\u{e838}", "Open the folder of a disc...", "", true) {
            u.actions.push(Action::OpenFolder);
        }
        if let Some((path, all, now)) = u.extras.titles(p) {
            sub(ui, "\u{e8fd}", "Titles on this disc", true, |ui| {
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for (i, t) in all.iter().enumerate() {
                        if one(ui, i == now, format!("Title {}   {}", i + 1, clock_text(*t))) {
                            p.open_files(vec![crate::disc::with_title(std::path::Path::new(&path), i + 1)], s);
                        }
                    }
                });
            });
        }
    }
    if s.record {
        let on = u.extras.recording.as_ref().map(|r| format!("End the recording ({} MB)", r.megabytes() as u64));
        let network = p.media.is_some() && p.current().is_some_and(|c| c.contains("://"));
        if entry(ui, "\u{e7c8}", on.as_deref().unwrap_or("Record this stream"), "", network || on.is_some()) {
            crate::extras::record(p, u);
        }
    }
    if s.tv && entry(ui, "\u{e7f4}", "Play on the TV (Chromecast)...", "", true) {
        u.extras.open_tv();
    }
}

fn menus(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let film = p.media.is_some();
    let width = |ui: &mut Ui| {
        ui.set_min_width(250.0);
        look::unfold(ui);
    };
    ui.menu_button("Media", |ui| {
        u.menu_open = true;
        width(ui);
        command(ui, "\u{e8a5}", "Open files...", Cmd::OpenFiles, p, s, u);
        command(ui, "\u{e838}", "Open folder...", Cmd::OpenFolder, p, s, u);
        command(ui, "\u{e774}", "Open network address...", Cmd::OpenNetwork, p, s, u);
        let seen = p.history.seen();
        sub(ui, "\u{e81c}", "Open recent", !seen.is_empty(), |ui| {
            for x in seen.iter().take(12) {
                let n = crate::episodes::name(std::path::Path::new(&x.path));
                let text = if n.group.is_empty() { n.main } else { format!("{}, {}", n.group, n.main) };
                if entry(ui, "", &shown(&text), "", true) {
                    p.open_film(&x.path, s);
                }
            }
        });
        ui.separator();
        if entry(ui, "\u{e74e}", "Save playlist...", "", !p.playlist.is_empty()) {
            u.actions.push(Action::SavePlaylist);
        }
        ui.separator();
        command(ui, "\u{e80f}", "Back to the start page", Cmd::Home, p, s, u);
        command(ui, "\u{e711}", "Quit", Cmd::Quit, p, s, u);
    });
    ui.menu_button("Playback", |ui| {
        u.menu_open = true;
        width(ui);
        let (icon, name) = if p.playing() { ("\u{e769}", "Pause") } else { ("\u{e768}", "Play") };
        command(ui, icon, name, Cmd::PlayPause, p, s, u);
        command(ui, "\u{e71a}", "Stop", Cmd::Stop, p, s, u);
        command(ui, "\u{e892}", "Previous", Cmd::Previous, p, s, u);
        command(ui, "\u{e893}", "Next", Cmd::Next, p, s, u);
        ui.separator();
        command(ui, "\u{eb9d}", "Jump forward", Cmd::Forward, p, s, u);
        command(ui, "\u{eb9e}", "Jump back", Cmd::Back, p, s, u);
        command(ui, "", "From the beginning", Cmd::FromStart, p, s, u);
        command(ui, "", "Next frame", Cmd::NextFrame, p, s, u);
        ui.separator();
        sub(ui, "\u{ec4a}", "Speed", film, |ui| {
            command(ui, "", "Faster", Cmd::Faster, p, s, u);
            command(ui, "", "Slower", Cmd::Slower, p, s, u);
            ui.separator();
            for v in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0] {
                if one(ui, (p.speed - v).abs() < 0.01, format!("{v}x")) {
                    p.set_speed(v);
                }
            }
        });
        let ch = p.media.as_ref().map(|m| m.info.chapters.clone()).unwrap_or_default();
        sub(ui, "\u{e8a4}", "Chapters", !ch.is_empty(), |ui| {
            let now = p.time();
            let here = ch.iter().rposition(|c| c.0 <= now + 0.01);
            egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                for (i, (t, n)) in ch.iter().enumerate() {
                    if one(ui, here == Some(i), format!("{}   {}", clock_text(*t), shown(n))) {
                        p.seek(*t);
                    }
                }
            });
        });
        sub(ui, "\u{e8ee}", "Repeat", true, |ui| {
            for (i, n) in ["Nothing", "This file", "The whole list"].into_iter().enumerate() {
                if one(ui, s.loop_mode == i as u8, n) {
                    s.loop_mode = i as u8;
                }
            }
            ui.separator();
            let t = p.time();
            if entry(ui, "A", "A part of the film begins here", "", p.seekable()) {
                p.ab = (Some(t), None);
                p.say(format!("Repeat from {}", clock_text(t)));
            }
            if entry(ui, "B", "The part ends here", "", p.seekable() && p.ab.0.is_some_and(|a| a < t)) {
                p.ab.1 = Some(t);
                p.say("Repeating this part");
            }
            if entry(ui, "", "No part", "", p.ab.0.is_some()) {
                p.ab = (None, None);
            }
        });
        if s.sleep_timer {
            sub(ui, MOON, "Sleep timer", true, |ui| sleep_menu(ui, p, s, u));
        }
        sub(ui, "\u{e786}", "Series", true, |ui| {
            tick(ui, &mut s.suggest_next, "Suggest the next episode", "");
            ui.add_enabled_ui(s.suggest_next, |ui| tick(ui, &mut s.auto_next, "Start it by itself", ""));
            ui.separator();
            tick(ui, &mut s.skip_intro, "Offer to skip the intro", "");
            ui.add_enabled_ui(s.skip_intro, |ui| tick(ui, &mut s.auto_skip, "Skip it without asking", ""));
        });
    });
    let audio = p.media.as_ref().map(|m| m.info.audio.clone()).unwrap_or_default();
    ui.menu_button("Audio", |ui| {
        u.menu_open = true;
        width(ui);
        sub(ui, "\u{e8d6}", "Sound track", !audio.is_empty(), |ui| {
            for t in &audio {
                if one(ui, p.audio_track == Some(t.index), shown(&t.label)) {
                    p.choose_audio(t.index);
                }
            }
        });
        p.look_for_devices(Duration::from_secs(3));
        sub(ui, "\u{e7f6}", "Play on", true, |ui| {
            if one(ui, s.audio_device.is_none(), "What Windows uses") {
                s.audio_device = None;
            }
            for d in &p.devices {
                if one(ui, s.audio_device.as_ref() == Some(d), crate::lang::literal(d)) {
                    s.audio_device = Some(d.clone());
                }
            }
            if let Some(d) = s.audio_device.as_ref().filter(|d| !p.devices.contains(d)) {
                ui.weak(format!("{} is not connected; it is used again when it is back", shown(d)));
            }
        });
        ui.separator();
        command(ui, "\u{e995}", "Louder", Cmd::VolumeUp, p, s, u);
        command(ui, "\u{e993}", "Quieter", Cmd::VolumeDown, p, s, u);
        let key = hotkeys::shown(s, Cmd::Mute);
        tick(ui, &mut s.muted, "Mute", &key);
        ui.separator();
        tick(ui, &mut s.normalize, "Volume levelling", "");
        tick(ui, &mut s.eq_on, "Equaliser", "");
        sub(ui, "\u{e7f6}", "Surround sound", true, |ui| {
            for (v, n) in SURROUND {
                if one(ui, s.surround == v, n) {
                    s.surround = v;
                }
            }
        });
        if entry(ui, "\u{e9e9}", "Equaliser bands and delay...", "", true) {
            u.prefs.show(Some(prefs::AUDIO), p, s);
        }
    });
    ui.menu_button("Video", |ui| {
        u.menu_open = true;
        width(ui);
        command(ui, "\u{e740}", "Full screen", Cmd::Fullscreen, p, s, u);
        command(ui, "\u{ee49}", "Small window on top", Cmd::Mini, p, s, u);
        sub(ui, "\u{e799}", "Size and shape", film, |ui| picture_shape(ui, p, s));
        ui.separator();
        sub(ui, "\u{e945}", "Upscaling", true, |ui| {
            for (v, n) in crate::couch::UPSCALERS {
                if one(ui, s.upscaler == v, n) {
                    s.upscaler = v;
                }
            }
        });
        sub(ui, "\u{e81e}", "Frame generation", true, |ui| {
            for (v, n) in crate::couch::MOTIONS {
                if one(ui, s.framegen == v, n) {
                    s.framegen = v;
                }
            }
        });
        let (key, mut split) = (hotkeys::shown(s, Cmd::Compare), u.split > 0.0);
        ui.add_enabled_ui(film, |ui| {
            if tick(ui, &mut split, "Compare with the original", &key) {
                u.split = if split { 0.5 } else { 0.0 };
            }
        });
        tick(ui, &mut s.deinterlace, "Automatic deinterlacing", "");
        tick(ui, &mut s.hdr_out, "HDR on HDR screens", "");
        ui.separator();
        command(ui, "\u{e722}", "Take a snapshot", Cmd::Snapshot, p, s, u);
        if s.clips {
            command(ui, crate::clipui::SIGN, "Cut out a clip", Cmd::Clip, p, s, u);
        }
        if s.show_library && entry(ui, "\u{e718}", "Use this moment as the library picture", "", p.cur.is_some()) {
            u.actions.push(Action::KeepAsPicture);
        }
    });
    ui.menu_button("Subtitles", |ui| {
        u.menu_open = true;
        width(ui);
        if entry(ui, "\u{e710}", "Add subtitle file...", "", film) {
            u.actions.push(Action::OpenSubtitle);
        }
        if s.online_subs && entry(ui, look::icon::SEARCH, "Find subtitles online...", "", film) {
            u.online.show(p);
        }
        let inside = p.subs.inside.iter().map(|t| (Source::Inside(t.index), t.label.clone()));
        let all: Vec<_> = inside.chain(p.subs.files.iter().map(|f| (Source::File(f.path.clone()), f.label.clone()))).collect();
        for (slot, name) in [(0, "Subtitles"), (1, "Second subtitles")] {
            sub(ui, if slot == 0 { "\u{e7f0}" } else { "" }, name, film, |ui| {
                let now = p.subs.on[slot].as_ref().map(|l| l.source.clone());
                if one(ui, now.is_none(), "Off") {
                    p.subs.choose(slot, None);
                }
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    for (x, label) in &all {
                        if one(ui, now.as_ref() == Some(x), shown(label)) {
                            p.subs.choose(slot, Some(x.clone()));
                        }
                    }
                });
            });
        }
        let (mut auto, language) = p.subs.auto();
        if tick(ui, &mut auto, "Automatic subtitles", "") {
            p.subs.set_auto(auto, language);
            p.say(if auto { "Automatic subtitles on" } else { "Automatic subtitles off" });
        }
        ui.separator();
        sub(ui, "\u{e8e9}", "Size", film, |ui| {
            command(ui, "", "Larger", Cmd::SubtitleLarger, p, s, u);
            command(ui, "", "Smaller", Cmd::SubtitleSmaller, p, s, u);
            command(ui, "", "Normal", Cmd::SubtitleNormal, p, s, u);
        });
        if entry(ui, "\u{e720}", "Match to speech", "", film) {
            u.subs.timing = true;
            p.subs.match_speech();
        }
        let key = hotkeys::shown(s, Cmd::SubtitleTiming);
        tick(ui, &mut u.subs.timing, "Adjust timing", &key);
        let key = hotkeys::shown(s, Cmd::SubtitlePanel);
        tick(ui, &mut u.subs.open, "Files, look and lines", &key);
    });
    ui.menu_button("Tools", |ui| {
        u.menu_open = true;
        width(ui);
        command(ui, "\u{e946}", "Media information", Cmd::Information, p, s, u);
        command(ui, "\u{e945}", "Technology panel", Cmd::Technology, p, s, u);
        tick(ui, &mut s.show_stats, "Statistics over the picture", "");
        ui.separator();
        sub(ui, "\u{e7fc}", "Xbox controller", true, |ui| {
            tick(ui, &mut s.pad, "Use a controller", "");
            ui.add_enabled_ui(s.pad, |ui| {
                tick(ui, &mut s.pad_rumble, "Vibration", "");
                tick(ui, &mut s.pad_hints, "Show what the buttons do", "");
            });
        });
        if s.discs || s.record || s.tv {
            sub(ui, "\u{e712}", "Extras", true, |ui| extras(ui, p, s, u));
        }
        if entry(ui, "\u{e962}", "Open videos with a double click...", "", true) {
            u.prefs.show(Some(prefs::FILES), p, s);
        }
        ui.separator();
        command(ui, crate::features::SIGN, "Features...", Cmd::Features, p, s, u);
        command(ui, "\u{e713}", "Preferences...", Cmd::Preferences, p, s, u);
    });
    ui.menu_button("View", |ui| {
        u.menu_open = true;
        width(ui);
        let key = hotkeys::shown(s, Cmd::Playlist);
        tick(ui, &mut u.playlist_open, "Playlist", &key);
        let key = hotkeys::shown(s, Cmd::Episodes);
        tick(ui, &mut u.episodes_open, "Episodes", &key);
        sub(ui, "\u{e774}", "Language", true, |ui| {
            for (v, n) in prefs::languages() {
                if one(ui, s.language == v, n) {
                    s.language = v.into();
                }
            }
        });
        ui.separator();
        tick(ui, &mut s.show_library, "Library on the start page", "");
        tick(ui, &mut s.previews, "Moving previews on the start page", "");
        ui.separator();
        tick(ui, &mut s.thumbnails, "Pictures above the time bar", "");
        tick(ui, &mut s.chapter_marks, "Chapter marks on the time bar", "");
        tick(ui, &mut s.pause_title, "Title when paused", "");
    });
    ui.menu_button("Help", |ui| {
        u.menu_open = true;
        width(ui);
        if entry(ui, "\u{e765}", "Keys of the keyboard", "", true) {
            u.prefs.show(Some(prefs::HOTKEYS), p, s);
        }
        if entry(ui, "\u{e7fc}", "Buttons of the controller", "", true) {
            u.pad.explain();
        }
        ui.separator();
        if entry(ui, "\u{e946}", "About", "", true) {
            u.about_open = true;
        }
    });
}

/// Over the time bar: the picture of that moment, its time and its chapter.
fn time_card(ui: &Ui, tip: egui::Pos2, t: f64, dragging: bool, p: &Player, s: &Settings, u: &mut UiState) {
    let Some(m) = &p.media else { return };
    let path = p.current().unwrap_or("");
    // While dragging, the film itself follows the mouse.
    let wanted = s.thumbnails && !dragging && m.info.video.as_ref().is_some_and(|v| !v.still) && !crate::disc::stream(&path);
    let picture = if wanted {
        if u.thumbs.as_ref().is_none_or(|x| x.path != path) {
            u.thumbs = Some(crate::preview::Thumbs::start(path));
        }
        u.thumbs.as_mut().and_then(|x| x.picture(ui.ctx(), t, p.duration()))
    } else {
        None
    };
    let chapter = m.info.chapters.iter().rev().find(|c| c.0 <= t + 0.01).map(|c| c.1.clone()).unwrap_or_default();
    let size = picture.as_ref().map(|(x, _)| {
        let z = x.size_vec2();
        z * (256.0 / z.x).min(190.0 / z.y)
    });
    let half = size.map_or(40.0, |z| z.x / 2.0) + 8.0;
    let screen = ui.ctx().viewport_rect();
    let x = tip.x.clamp(screen.min.x + half, (screen.max.x - half).max(screen.min.x + half));
    let card = egui::Area::new("time card".into()).order(egui::Order::Tooltip).interactable(false).pivot(Align2::CENTER_BOTTOM).fixed_pos(egui::pos2(x, tip.y - 6.0)).show(ui.ctx(), |ui| {
        Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32, Color32::from_gray(80))).corner_radius(8.0).inner_margin(Margin::same(4)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.vertical_centered(|ui| {
                if let (Some((x, there)), Some(z)) = (&picture, size) {
                    ui.set_width(z.x);
                    let tint = Color32::from_gray(if *there { 255 } else { 110 });
                    ui.add(egui::Image::new((x.id(), z)).corner_radius(5.0).tint(tint));
                } else {
                    ui.set_width(64.0);
                }
                ui.label(RichText::new(clock_text(t)).font(look::title(15.0)).color(Color32::WHITE));
                if !chapter.is_empty() && picture.is_some() {
                    ui.add(egui::Label::new(RichText::new(shown(&chapter)).small().color(Color32::from_gray(165))).truncate());
                }
            });
        });
    });
    crate::mirror::follow(ui.ctx(), card.response.layer_id);
}

/// Leaves the film for the start page. The place is remembered, so it continues from there.
pub fn go_home(p: &mut Player, u: &mut UiState) {
    p.stop();
    u.home.shelf.close_all();
    // These belong to the film that was left.
    (u.subs.open, u.subs.timing, u.episodes_open, u.playlist_open) = (false, false, false, false);
}

/// Where the parts of the time bar meet, from one end to the other. Chapters too close together to tell apart, as when
/// there are hundreds, share one.
fn parts(from: f32, to: f32, chapters: impl Iterator<Item = f32>) -> Vec<f32> {
    const LEAST: f32 = 8.0;
    let mut all: Vec<f32> = chapters.filter(|x| *x < to - LEAST).collect();
    all.sort_by(f32::total_cmp);
    let mut edges = vec![from];
    for x in all {
        if x >= edges[edges.len() - 1] + LEAST {
            edges.push(x);
        }
    }
    edges.push(to);
    edges
}

/// The time bar: a part for every chapter, filled up to where the film is.
fn timeline(ui: &mut Ui, p: &mut Player, s: &Settings, u: &mut UiState) {
    let dur = p.duration();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::CLICK | Sense::DRAG);
    let held = resp.hovered() || resp.dragged() || u.pad.glide_at().is_some();
    let thick = 4.0 + 3.0 * ui.ctx().animate_bool_with_time(resp.id.with("thick"), held, 0.1);
    let y = r.center().y;
    let part = |a: f32, b: f32, color: Color32, thick: f32| {
        if b > a {
            ui.painter().rect_filled(Rect::from_min_max(egui::pos2(a, y - thick / 2.0), egui::pos2(b, y + thick / 2.0)), thick / 2.0, color);
        }
    };
    if dur <= 0.0 {
        part(r.min.x, r.max.x, look::RAISED, 4.0);
        return;
    }
    let at = |x: f32| ((x - r.min.x) / r.width()).clamp(0.0, 1.0) as f64 * dur;
    if let Some(m) = resp.interact_pointer_pos() {
        let t = at(m.x);
        if resp.dragged() && u.scrub.is_none_or(|o| (o - t).abs() > dur / r.width() as f64) {
            p.seek(t); // live preview while dragging
        }
        u.scrub = Some(t);
        if resp.clicked() || resp.drag_stopped() {
            p.seek(t);
            u.scrub = None;
        }
    } else {
        u.scrub = None;
    }
    let place = |t: f64| r.min.x + (t / dur).clamp(0.0, 1.0) as f32 * r.width();
    let now = place(u.scrub.or(u.pad.glide_at()).unwrap_or(p.time()));
    let chapters = p.media.iter().flat_map(|m| m.info.chapters.iter()).filter(|c| s.chapter_marks && c.0 > 0.5 && c.0 < dur - 0.5).map(|c| place(c.0));
    let edges = parts(r.min.x - 1.5, r.max.x + 1.5, chapters);
    let mouse = resp.hover_pos().map(|m| m.x);
    for w in edges.windows(2) {
        let (a, b) = (w[0] + 1.5, w[1] - 1.5);
        // The chapter under the mouse stands out, so one sees where it begins and ends.
        let thick = if edges.len() > 2 && mouse.is_some_and(|m| m >= w[0] && m < w[1]) { thick + 3.0 } else { thick };
        part(a, b, Color32::from_white_alpha(56), thick);
        part(a, now.min(b), accent(), thick);
    }
    if let Some(c) = &u.clip {
        part(place(c.from), place(c.to).max(place(c.from) + 3.0), GOOD, thick + 4.0);
    }
    for t in [p.ab.0, p.ab.1].into_iter().flatten().filter(|_| u.clip.is_none()) {
        ui.painter().vline(place(t), r.y_range(), Stroke::new(2.0_f32, GOOD));
    }
    if held {
        ui.painter().circle_filled(egui::pos2(now, y), 8.0, Color32::WHITE);
    }
    if let Some(h) = resp.on_hover_cursor(egui::CursorIcon::PointingHand).hover_pos() {
        time_card(ui, egui::pos2(h.x, r.min.y), at(h.x), u.scrub.is_some(), p, s, u);
    } else if let Some(t) = u.pad.glide_at() {
        time_card(ui, egui::pos2(now, r.min.y), t, false, p, s, u);
    }
}

fn controls(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    use look::{icon, tool, TEXT};
    timeline(ui, p, s, u);
    let full = ui.available_width();
    let now = u.scrub.or(u.pad.glide_at()).unwrap_or(p.time());
    let clock = clock_text(now);
    let whole = if p.duration() > 0.0 { format!("/  {}", clock_text(p.duration())) } else { String::new() };
    // In a narrow window, or with long names, there is no room for everything. What is needed least is asked for last.
    let wide = |t: &str, font: FontId| ui.painter().layout_no_wrap(t.into(), font, TEXT).size().x + 4.0;
    let name = |t: &str| wide(t, FontId::proportional(13.5));
    let series = one_series(ui.ctx(), p);
    let always = 180.0 + if s.one_list { 6.0 } else { 7.0 } * 42.0 + wide(&clock, look::title(16.0)) + if (p.speed - 1.0).abs() > 0.001 { 40.0 } else { 0.0 };
    let mut left = full - always;
    let mut fits = |w: f32| {
        left -= w;
        left >= 0.0
    };
    let (slider, length, small, percent) = (fits(64.0), fits(wide(&whole, look::title(16.0))), fits(42.0), fits(40.0));
    let clip = s.clips && p.media.is_some() && full > 900.0 && fits(42.0);
    let sleeping = u.sleep.when != crate::sleep::When::Off;
    let timer = s.sleep_timer && full > 900.0 && fits(if sleeping { name(&u.sleep.short()) } else { 0.0 } + 42.0);
    let features = s.box_button && full > 900.0 && fits(42.0);
    let long = full > 800.0 && fits(40.0);
    let lists = if !s.one_list { name("Playlist") + name("Episodes") } else { name(if series { "Episodes" } else { "Playlist" }) };
    let named = full > 1180.0 && fits(name("Home") + name("Subtitles") + name("Technology") + lists);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if tool(ui, icon::PREVIOUS, "Previous", false, &hotkeys::tip(s, "Previous", Cmd::Previous), false, TEXT).clicked() {
            p.next(-1, s);
        }
        let (r, play) = ui.allocate_exact_size(egui::vec2(46.0, 42.0), Sense::click());
        play.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Play or pause"));
        let fill = if play.hovered() { look::lit() } else { accent() };
        let press = look::Press::begin(ui);
        ui.painter().circle_filled(r.center(), 21.0, fill);
        look::play_sign(ui.painter(), r.center(), 14.0, p.playing(), Color32::BLACK);
        press.end(ui, &play, 0.06);
        if look::hint(play.on_hover_cursor(egui::CursorIcon::PointingHand), &hotkeys::tip(s, "Play / pause", Cmd::PlayPause)).clicked() {
            p.toggle_pause(s);
        }
        if tool(ui, icon::NEXT, "Next", false, &hotkeys::tip(s, "Next", Cmd::Next), false, TEXT).clicked() {
            p.next(1, s);
        }
        ui.add_space(8.0);
        let loud = if s.muted || s.volume == 0.0 { icon::MUTE } else { icon::VOLUME[((s.volume * 2.6) as usize).min(2)] };
        if tool(ui, loud, "Mute", false, &hotkeys::tip(s, "Mute", Cmd::Mute), false, TEXT).clicked() {
            s.muted = !s.muted;
        }
        ui.spacing_mut().interact_size.y = 17.0; // a small knob
        let mut v = if s.muted { 0.0 } else { s.volume * 100.0 };
        if slider {
            ui.spacing_mut().slider_width = if long { 100.0 } else { 60.0 };
            let slide = ui.add(Slider::new(&mut v, 0.0..=150.0).show_value(false));
            if slide.changed() {
                (s.volume, s.muted) = (v / 100.0, false);
            }
            look::hint(slide, "Volume. Above 100% makes quiet films louder.");
        }
        if percent {
            ui.label(RichText::new(format!("{v:.0}%")).font(look::title(13.0)).color(look::DIM));
        }
        ui.add_space(12.0);
        ui.label(RichText::new(clock).font(look::title(16.0)).color(TEXT));
        if length && !whole.is_empty() {
            ui.label(RichText::new(whole).font(look::title(16.0)).color(look::DIM));
        }
        if (p.speed - 1.0).abs() > 0.001 {
            ui.label(RichText::new(format!("{:.2}x", p.speed)).font(look::title(14.0)).color(accent()));
        }
        let left = ui.cursor().min.x;
        let mut right = left;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (i, t) = if u.fullscreen { (icon::UNFULL, "Leave full screen") } else { (icon::FULL, "Full screen") };
            if tool(ui, i, t, false, &hotkeys::tip(s, t, Cmd::Fullscreen), false, TEXT).clicked() {
                u.actions.push(Action::Fullscreen);
            }
            if p.media.is_some() && small && tool(ui, icon::SMALL, "Small window", false, &hotkeys::tip(s, "Small window on top", Cmd::Mini), false, TEXT).clicked() {
                u.actions.push(Action::Mini);
            }
            if clip && tool(ui, crate::clipui::SIGN, "Cut out a clip", false, &hotkeys::tip(s, "Cut out a clip", Cmd::Clip), u.clip.is_some(), TEXT).clicked() {
                crate::clipui::toggle(p, u);
            }
            if timer {
                let text = if sleeping { u.sleep.short() } else { "Sleep timer".into() };
                let b = tool(ui, MOON, &text, sleeping, "Sleep timer", false, if sleeping { accent() } else { TEXT });
                // The bar is not turned over in Arabic, but what opens above it is, so its place is given turned.
                egui::Popup::menu(&b).anchor(egui::PopupAnchor::ParentRect(crate::mirror::rect(b.rect))).show(|ui| {
                    ui.set_min_width(230.0);
                    sleep_menu(ui, p, s, u);
                });
            }
            if tool(ui, icon::SETTINGS, "Preferences", false, &hotkeys::tip(s, "Preferences", Cmd::Preferences), u.prefs.open, TEXT).clicked() {
                u.prefs.show(None, p, s);
            }
            if features && tool(ui, crate::features::SIGN, "Features", false, &hotkeys::tip(s, "Features", Cmd::Features), u.prefs.features, TEXT).clicked() {
                u.prefs.features = true;
            }
            // With one button for both, it stands where Episodes stands.
            let one = s.one_list;
            if !one && tool(ui, icon::LIST, "Playlist", named, &hotkeys::tip(s, "Playlist", Cmd::Playlist), u.playlist_open, TEXT).clicked() {
                u.playlist_open = !u.playlist_open;
            }
            if tool(ui, icon::SPARK, "Technology", named, &hotkeys::tip(s, "Upscaling and frame generation", Cmd::Technology), u.tech_open, TEXT).clicked() {
                u.tech_open = !u.tech_open;
            }
            if tool(ui, icon::SUBTITLES, "Subtitles", named, &hotkeys::tip(s, "Files, look, lines and timing of subtitles", Cmd::SubtitlePanel), u.subs.open, TEXT).clicked() {
                u.subs.open = !u.subs.open;
                u.subs.timing = u.subs.open;
            }
            if one && !series {
                // Files of their own, not one series: the button is the playlist.
                if tool(ui, icon::LIST, "Playlist", named, &hotkeys::tip(s, "The files you opened", Cmd::Playlist), u.playlist_open, TEXT).clicked() {
                    u.playlist_open = !u.playlist_open;
                    u.episodes_open = false;
                }
            } else if tool(ui, icon::EPISODES, "Episodes", named, &hotkeys::tip(s, "All episodes of this series", Cmd::Episodes), u.episodes_open, TEXT).clicked() {
                u.episodes_open = !u.episodes_open;
                if one {
                    u.playlist_open = false;
                }
            }
            if tool(ui, icon::HOME, "Home", named, &hotkeys::tip(s, "Back to the start page. Your place is remembered.", Cmd::Home), false, TEXT).clicked() {
                go_home(p, u);
            }
            right = ui.cursor().max.x;
        });
        // What is playing, in the room that is left. The controller writes its buttons there.
        let free = Rect::from_x_y_ranges(left + 24.0..=(right - 24.0).max(left + 24.0), ui.min_rect().y_range());
        u.free = free;
        if free.width() < 150.0 || (u.pad.on && s.pad_hints) {
            return;
        }
        let Some(f) = p.current().map(str::to_string) else { return };
        let network = f.contains("://");
        let n = u.names.entry(f.clone()).or_insert_with(|| crate::episodes::name(std::path::Path::new(&f)));
        let (big, small) = if network {
            (p.media.as_ref().map_or(f, |m| m.info.title.clone()), String::new())
        } else if n.group.is_empty() {
            (n.main.clone(), String::new())
        } else {
            (n.group.clone(), if n.title.is_empty() { n.main.clone() } else { format!("{}: {}", n.main, n.title) })
        };
        let lay = |t: &str, font: FontId, color: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(shown(t).into_owned(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(free.width());
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let mut lines = vec![lay(&big, look::semi(14.0), TEXT)];
        if !small.is_empty() {
            lines.push(lay(&small, FontId::proportional(12.5), look::DIM));
        }
        let mut y = free.center().y - lines.iter().map(|g| g.size().y).sum::<f32>() / 2.0;
        for g in lines {
            let z = g.size();
            ui.painter().galley(egui::pos2(free.center().x - z.x / 2.0, y), g, TEXT);
            y += z.y;
        }
    });
}

/// What plays is an episode, and the playlist holds nothing but episodes of the same series: then the list of its
/// episodes says all the playlist would, and more. Worked out again only when the playlist or what plays changes.
fn one_series(ctx: &egui::Context, p: &Player) -> bool {
    use std::hash::{Hash, Hasher};
    let Some(now) = p.current() else { return false };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (now, p.playlist.len(), p.playlist.first(), p.playlist.last()).hash(&mut h);
    let key = h.finish();
    let id = egui::Id::new("one series");
    if let Some((k, v)) = ctx.data(|d| d.get_temp::<(u64, bool)>(id)) {
        if k == key {
            return v;
        }
    }
    let series = |f: &str| crate::episodes::show(std::path::Path::new(f)).map(|x| x.0);
    let v = series(now).is_some_and(|mine| p.playlist.iter().all(|f| series(f).as_ref() == Some(&mine)));
    ctx.data_mut(|d| d.insert_temp(id, (key, v)));
    v
}

fn playlist(ui: &mut Ui, p: &mut Player, s: &Settings, u: &mut UiState) {
    if p.playlist.is_empty() {
        ui.weak("Open or drop files to fill the list.");
        return;
    }
    let mut go = None;
    let now = p.playlist.get(p.index).filter(|_| p.media.is_some()).cloned();
    // Bring what plays into view whenever that changes, and when the list opens.
    let key = egui::Id::new("playlist shows");
    let pass = ui.ctx().cumulative_pass_nr();
    let (last, at) = ui.data(|d| d.get_temp::<(Option<String>, u64)>(key)).unwrap_or_default();
    let scroll = last != now || at + 2 < pass;
    ui.data_mut(|d| d.insert_temp(key, (now.clone(), pass)));
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            ui.visuals_mut().selection.bg_fill = look::current();
            let mut group = String::new();
            for (i, f) in p.playlist.iter().enumerate() {
                let n = u.names.entry(f.clone()).or_insert_with(|| crate::episodes::name(std::path::Path::new(f)));
                if n.group != group {
                    group = n.group.clone();
                    ui.add_space(4.0);
                    ui.label(RichText::new(shown(&group)).color(Color32::from_gray(165)));
                }
                let here = i == p.index && now.is_some();
                let mut text = egui::text::LayoutJob::default();
                let part = |size, color| egui::TextFormat { font_id: FontId::proportional(size), color, ..Default::default() };
                text.append(&shown(&n.main), 0.0, part(14.5, if here { accent() } else { Color32::from_gray(225) }));
                if p.history.get(f).is_some_and(|h| h.done()) {
                    text.append("watched", 10.0, part(12.0, if here { Color32::WHITE } else { GOOD }));
                }
                if !n.title.is_empty() {
                    text.append("\n", 0.0, part(12.5, Color32::WHITE));
                    text.append(&shown(&n.title), 0.0, part(12.5, if here { Color32::from_gray(235) } else { Color32::from_gray(160) }));
                }
                let r = ui.add(egui::Button::selectable(here, text).wrap());
                if here && scroll {
                    r.scroll_to_me(Some(Align::Center));
                }
                let file = std::path::Path::new(f).file_name().map_or(f.clone(), |n| n.to_string_lossy().into_owned());
                if r.on_hover_text(crate::lang::literal(&file)).clicked() {
                    go = Some(i);
                }
            }
            crate::couch::follow(ui, u);
        });
    });
    if let Some(i) = go {
        p.play(i, s);
    }
}

/// How hard a technology works the GPU. Measured on an RTX 4060 with 1080p enlarged to 1692x1269, frame generation at
/// 165 Hz, as busy time x clock: 100-125 for what is low here, 350 for medium, 620-720 for high.
#[derive(Clone, Copy, PartialEq)]
enum Cost {
    Low = 1,
    Medium,
    High,
}

/// A technology as it is presented: what it is, how it works, what it suits and what it costs.
struct Tech {
    title: &'static str,
    about: &'static str,
    suits: &'static str,
    cost: Option<Cost>,
    /// For those who want to know more.
    more: &'static str,
}

fn choice<T: PartialEq + Copy>(ui: &mut Ui, cur: &mut T, v: T, t: Tech, enabled: bool) {
    let on = *cur == v;
    let dim = |c: u8| Color32::from_gray(if enabled { c } else { c / 2 + 20 });
    let f = Frame::new()
        .fill(if on { look::current() } else { Color32::from_gray(33) })
        .stroke(Stroke::new(1.0_f32, if on { accent() } else { Color32::from_gray(50) }))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(12, 9));
    let r = f
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            let text = |ui: &mut Ui, t: RichText| ui.add(egui::Label::new(t).selectable(false).wrap());
            text(ui, RichText::new(t.title).size(14.5).strong().color(if on { accent() } else { dim(238) }));
            text(ui, RichText::new(t.about).size(12.0).color(dim(172)));
            if !t.suits.is_empty() {
                let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
                let draw = ui.painter();
                let y = line.center().y + 2.0;
                let g = draw.layout_no_wrap(t.suits.into(), FontId::proportional(11.0), dim(200));
                let chip = Rect::from_min_size(egui::pos2(line.min.x, y - 8.5), egui::vec2(g.size().x + 14.0, 17.0));
                draw.rect_filled(chip, 8.5, if on { look::SURFACE.lerp_to_gamma(accent(), 0.32) } else { Color32::from_gray(52) });
                draw.galley(egui::pos2(chip.min.x + 7.0, y - g.size().y / 2.0), g, Color32::WHITE);
                if let Some(c) = t.cost {
                    for i in 0..3 {
                        let h = 5.0 + 3.0 * i as f32;
                        let x = line.max.x - 13.0 + 5.0 * i as f32;
                        let lit = i < c as usize;
                        draw.rect_filled(Rect::from_min_max(egui::pos2(x, y + 5.5 - h), egui::pos2(x + 3.0, y + 5.5)), 1.0, if lit { if on { accent() } else { dim(200) } } else { Color32::from_gray(66) });
                    }
                    draw.text(egui::pos2(line.max.x - 20.0, y), Align2::RIGHT_CENTER, "GPU load", FontId::proportional(11.0), dim(140));
                }
            }
        })
        .response
        .interact(Sense::click());
    let r = if t.more.is_empty() { r } else { r.on_hover_text(t.more) };
    if enabled && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *cur = v;
    }
}

/// The name of a group of cards.
fn heading(ui: &mut Ui, t: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(t).size(12.5).strong().color(Color32::from_gray(150)));
}

/// A setting with its switch at the right.
fn toggle(ui: &mut Ui, v: &mut bool, title: &str, about: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let room = ui.available_width() - 54.0;
        ui.vertical(|ui| {
            ui.set_width(room);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(egui::Label::new(RichText::new(title).size(14.0).color(Color32::from_gray(230))).selectable(false));
            if !about.is_empty() {
                ui.add(egui::Label::new(RichText::new(about).size(12.0).color(Color32::from_gray(160))).selectable(false).wrap());
            }
        });
        changed = prefs::switch(ui, v).changed();
    });
    changed
}

/// A setting with its slider below.
fn amount(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, title: &str, about: &str) {
    ui.add(egui::Label::new(RichText::new(title).size(14.0).color(Color32::from_gray(230))).selectable(false));
    ui.add(egui::Label::new(RichText::new(about).size(12.0).color(Color32::from_gray(160))).selectable(false).wrap());
    let mut x = *v * 100.0;
    if ui.add(Slider::new(&mut x, *range.start() * 100.0..=*range.end() * 100.0).fixed_decimals(0).suffix("%")).changed() {
        *v = x / 100.0;
    }
    ui.add_space(6.0);
}

fn picture_shape(ui: &mut Ui, p: &mut Player, s: &Settings) {
    use crate::shape::{Shape, ASPECTS, ZOOMS};
    let old = p.subs.shape();
    let mut x = old;
    if ui.checkbox(&mut x.fill, hotkeys::tip(s, "Fill the screen", Cmd::Fill)).on_hover_text("No black bars: what does not fit is cut off at the edges.").changed() {
        x.stretch = false;
    }
    if ui.checkbox(&mut x.stretch, "Stretch to the screen").on_hover_text("Nothing is cut off, but people get wider.").changed() {
        x.fill = false;
    }
    ui.separator();
    ui.label(hotkeys::tip(s, "Shape", Cmd::Aspect));
    for a in ASPECTS {
        if ui.radio(x.aspect == a && !x.stretch, Shape::aspect_name(a)).clicked() {
            (x.aspect, x.stretch) = (a, false);
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(hotkeys::tip(s, "Larger", Cmd::Zoom));
        for z in ZOOMS {
            if ui.selectable_label((x.zoom - z).abs() < 0.01, format!("{:.0}%", z * 100.0)).clicked() {
                x.zoom = z;
            }
        }
    });
    ui.separator();
    if ui.add_enabled(x != Shape::default(), egui::Button::new("Back to the whole picture")).clicked() {
        x = Shape::default();
    }
    if p.subs.series {
        ui.weak(format!("Remembered for {}", shown(&p.subs.title)));
    }
    if x != old {
        p.subs.set_shape(x);
    }
}

fn status(ui: &mut Ui, t: &str, good: bool) {
    if !t.is_empty() {
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(9.0, 17.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, if good { GOOD } else { WARN });
            ui.add(egui::Label::new(RichText::new(t).size(12.5).color(if good { GOOD } else { WARN })).wrap());
        });
    }
}

/// For what the picture settings are, and the way to others.
pub fn picture_note(ui: &mut Ui, p: &Player, s: &mut Settings) {
    let Some(key) = p.media.as_ref().and_then(|_| p.subs.picture_key()).filter(|_| s.own_picture) else { return };
    let own = s.pictures.contains_key(&key);
    let text = match (own, p.subs.series) {
        (true, true) => format!("Remembered for {}", shown(&p.subs.title)),
        (true, false) => "Remembered for all films".into(),
        (false, true) => format!("What you change here is kept for {}", shown(&p.subs.title)),
        (false, false) => "What you change here is kept for all films".into(),
    };
    ui.add(egui::Label::new(RichText::new(text).size(12.5).color(if own { GOOD } else { look::DIM })).wrap());
    if own {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Back to the usual").on_hover_text("The settings of everything that has none of its own").clicked() {
                s.back_to_usual();
            }
            if ui.button("Make it the usual").on_hover_text("For everything that has no settings of its own").clicked() {
                s.make_usual();
            }
        });
    }
    ui.add_space(2.0);
}

fn technology(ui: &mut Ui, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) {
    ui.spacing_mut().slider_width = 150.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 0.0);
        for (i, t) in TABS.iter().enumerate() {
            if look::tab(ui, u.tab == i, t).clicked() {
                u.tab = i;
            }
        }
    });
    ui.separator();
    if u.tab < 4 {
        picture_note(ui, p, s);
    }
    let target = u.pad.target();
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        tech_tab(ui, u.tab, p, s, u, pipe, hz);
        crate::couch::follow_at(ui, target);
    });
}

/// One page of the technology panel, also shown in the preferences.
pub fn tech_tab(ui: &mut Ui, tab: usize, p: &mut Player, s: &mut Settings, u: &mut UiState, pipe: &Pipeline, hz: f64) {
    match tab {
        0 => {
            let ai = driver_ai::supported(pipe.gpu.vendor);
            let nvidia = pipe.gpu.vendor == driver_ai::VENDOR_NVIDIA;
            let mut on = s.upscaler != Upscaler::Off;
            let about = if on { "Enhances the picture when it is enlarged." } else { "Off. The picture is only fitted to the window." };
            if toggle(ui, &mut on, "Upscaling", about) {
                s.upscaling(on);
            }
            heading(ui, "AI-enhanced");
            let driver = Tech {
                title: driver_ai::label(pipe.gpu.vendor),
                about: if nvidia { "AI model that reconstructs detail, sharpens edges and reduces compression artefacts." } else { "AI upscaling provided by the graphics driver." },
                suits: "Films and series",
                cost: Some(Cost::High),
                more: if nvidia { "NVIDIA's counterpart to DLSS for video. DLSS itself relies on motion and depth data that only games provide." } else { "" },
            };
            choice(ui, &mut s.upscaler, Upscaler::DriverAi, driver, ai);
            let t = Tech { title: "Anime4K", about: "Convolutional neural network trained on anime. Restores crisp, clean line art.", suits: "Anime and cartoons", cost: Some(if s.anime_size == AnimeSize::M { Cost::Medium } else { Cost::High }), more: "" };
            choice(ui, &mut s.upscaler, Upscaler::Anime4k, t, true);
            if s.upscaler == Upscaler::Anime4k {
                ui.horizontal(|ui| {
                    for (n, t) in AnimeSize::ALL {
                        ui.selectable_value(&mut s.anime_size, n, t);
                    }
                });
                ui.add(egui::Label::new(RichText::new("A larger network stays closer to the original drawing and loads the GPU more. If it cannot keep up, AMD FSR 1 takes over.").small().color(look::DIM)).wrap());
                ui.add_space(4.0);
            }
            heading(ui, "Standard scaling");
            let t = Tech { title: "AMD FSR 1", about: "Edge-adaptive spatial upscaling with contrast-adaptive sharpening.", suits: "All content", cost: Some(Cost::Low), more: "" };
            choice(ui, &mut s.upscaler, Upscaler::Fsr, t, true);
            let t = Tech { title: "NVIDIA Image Scaling", about: "Directional scaling with adaptive sharpening for a more pronounced, crisper image.", suits: "Soft sources", cost: Some(Cost::Low), more: "" };
            choice(ui, &mut s.upscaler, Upscaler::Nis, t, true);
            let t = Tech { title: "Lanczos", about: "High-precision resampling that stays faithful to the source, with no added sharpening.", suits: "Accurate to the source", cost: Some(Cost::Low), more: "" };
            choice(ui, &mut s.upscaler, Upscaler::Lanczos, t, true);
            let t = Tech { title: "Bilinear", about: "Basic linear interpolation with minimal processing and a softer image.", suits: "Maximum efficiency", cost: Some(Cost::Low), more: "" };
            choice(ui, &mut s.upscaler, Upscaler::Bilinear, t, true);
            if matches!(s.upscaler, Upscaler::Fsr | Upscaler::Nis) {
                ui.add(Slider::new(&mut s.upscale_sharpness, 0.0..=1.0).text("Sharpness"));
            }
            if s.upscaler == Upscaler::DriverAi {
                toggle(ui, &mut s.true_colors, "Colour correction for 10-bit films", "Keeps the colours true to the film. When off, they come out slightly darker and greener. Films the driver cannot handle are always corrected.");
            }
            if p.media.is_some() && s.upscaler != Upscaler::Off {
                ui.add_space(4.0);
                let bad = pipe.upscale_status.contains("instead") || s.upscaler == Upscaler::DriverAi && pipe.ai_state == AiState::NoEffect;
                status(ui, &pipe.upscale_status, !bad && !u.upscale_paused);
                if u.upscale_paused {
                    let why = if s.framegen == FrameGen::Off {
                        "The GPU cannot sustain this mode at the current size. AMD FSR 1 is in use."
                    } else {
                        "The GPU cannot sustain this mode together with frame generation. AMD FSR 1 is in use. Lower the output rate or turn frame generation off."
                    };
                    status(ui, why, false);
                    if ui.button("Try again").clicked() {
                        u.retry = true;
                    }
                }
            }
            ui.separator();
            let mut on = u.split > 0.0;
            if toggle(ui, &mut on, "Compare with the original", "Original on the left, enhanced on the right. Drag the divider on the picture.") {
                u.split = if on { 0.5 } else { 0.0 };
            }
            if on {
                ui.add(Slider::new(&mut u.split, 0.02..=1.0).show_value(false).text("Position"));
            }
        }
        1 => {
            let nv = pipe.gpu.vendor == driver_ai::VENDOR_NVIDIA;
            let t = Tech { title: "Off", about: "Plays the original frames at their original rate.", suits: "", cost: None, more: "" };
            choice(ui, &mut s.framegen, FrameGen::Off, t, true);
            let t = Tech {
                title: "NVIDIA Optical Flow",
                about: "Tracks motion on dedicated hardware in the GPU and generates new frames along it.",
                suits: "GeForce RTX",
                cost: Some(Cost::High),
                more: "DLSS 3 Frame Generation uses the same optical-flow hardware in games.",
            };
            choice(ui, &mut s.framegen, FrameGen::NvFlow, t, nv);
            let t = Tech { title: "Motion Interpolation", about: "Estimates motion with compute shaders and generates new frames along it.", suits: "All GPUs", cost: Some(Cost::High), more: "" };
            choice(ui, &mut s.framegen, FrameGen::Motion, t, true);
            let t = Tech { title: "Frame Blending", about: "Cross-fades between consecutive frames. Fast motion may show ghosting.", suits: "All GPUs", cost: Some(Cost::Low), more: "" };
            choice(ui, &mut s.framegen, FrameGen::Blend, t, true);
            heading(ui, "Output frame rate");
            ui.add_enabled_ui(s.framegen != FrameGen::Off, |ui| {
                for row in [&[(FgRate::X2, "2x"), (FgRate::X3, "3x"), (FgRate::X4, "4x"), (FgRate::Display, "Match display")][..], &[(FgRate::Fps30, "30 fps"), (FgRate::Fps60, "60 fps"), (FgRate::Fps120, "120 fps")]] {
                    ui.horizontal(|ui| {
                        for (r, t) in row {
                            ui.selectable_value(&mut s.fg_rate, *r, *t);
                        }
                    });
                }
            });
            if let Some(v) = p.media.as_ref().and_then(|m| m.info.video.as_ref()) {
                let src = v.fps * p.speed;
                let out = if s.framegen == FrameGen::Off { src } else { s.fg_rate.out(src, hz) };
                ui.label(format!("{src:.2} fps source  \u{2192}  {:.0} fps on a {hz:.0} Hz display", out.min(hz.max(src))));
                if s.framegen != FrameGen::Off {
                    if src * 1.05 >= hz {
                        status(ui, "The source already matches the display. No frames are generated.", false);
                    } else if s.fg_rate.reached(src) {
                        status(ui, "The source has this rate already. No frames are generated.", false);
                    } else if u.fg_paused {
                        status(ui, "Paused: the GPU cannot sustain these settings. Choose a lighter upscaler, a lower output rate or a smaller window.", false);
                    } else {
                        status(ui, &pipe.fg_status, !pipe.fg_status.contains("unavailable"));
                    }
                }
            }
        }
        2 => {
            amount(ui, &mut s.denoise, 0.0..=1.0, "Noise reduction", "Reduces film grain and compression noise.");
            amount(ui, &mut s.deband, 0.0..=1.0, "Debanding", "Smooths visible steps in skies and dark gradients.");
            amount(ui, &mut s.sharpen, 0.0..=1.0, "Sharpening", "Enhances fine detail and edges.");
            toggle(ui, &mut s.deinterlace, "Automatic deinterlacing", "Removes comb lines from interlaced TV and DVD recordings.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Light preset").clicked() {
                    (s.denoise, s.deband, s.sharpen) = (0.15, 0.4, 0.25);
                }
                if ui.button("Reset").clicked() {
                    (s.denoise, s.deband, s.sharpen) = (0.0, 0.0, 0.0);
                }
            });
        }
        3 => {
            ui.add(Slider::new(&mut s.brightness, -0.5..=0.5).text("Brightness"));
            ui.add(Slider::new(&mut s.contrast, 0.5..=2.0).text("Contrast"));
            ui.add(Slider::new(&mut s.saturation, 0.0..=2.0).text("Saturation"));
            ui.add(Slider::new(&mut s.gamma, 0.4..=2.5).text("Gamma"));
            ui.add(Slider::new(&mut s.hue, -180.0..=180.0).suffix("\u{b0}").text("Hue"));
            if ui.button("Reset").clicked() {
                let d = Settings::default();
                (s.brightness, s.contrast, s.saturation, s.gamma, s.hue) = (d.brightness, d.contrast, d.saturation, d.gamma, d.hue);
            }
            ui.separator();
            heading(ui, "HDR");
            toggle(ui, &mut s.hdr_out, "HDR on HDR screens", "HDR films keep their full brightness and colours when the screen shows HDR.");
            hdr_note(ui, s, u);
            ui.add_space(4.0);
            heading(ui, "HDR tone mapping");
            ui.add(egui::Label::new(RichText::new("Maps HDR video to the range of a standard display.").size(12.0).color(Color32::from_gray(160))).selectable(false).wrap());
            ui.add(Slider::new(&mut s.hdr_peak, 400.0..=4000.0).suffix(" nits").text("Peak brightness"));
        }
        4 => {
            toggle(ui, &mut s.normalize, "Volume levelling", "Balances quiet dialogue and loud scenes.");
            heading(ui, "Surround sound");
            ui.horizontal(|ui| {
                for (v, n) in SURROUND {
                    ui.selectable_value(&mut s.surround, v, n);
                }
            });
            surround_note(ui, p, s);
            ui.add_space(4.0);
            ui.add(Slider::new(&mut s.audio_delay, -2.0..=2.0).step_by(0.01).suffix(" s").text("Audio delay"));
            ui.separator();
            toggle(ui, &mut s.eq_on, "Equaliser", "Ten bands with presets.");
            ui.add_enabled_ui(s.eq_on, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (n, g) in [
                        ("Flat", [0.0; 10]),
                        ("Bass", [7.0, 6.0, 4.0, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                        ("Voice", [-4.0, -2.0, 0.0, 3.0, 4.5, 4.5, 2.0, 0.0, -1.0, -2.0]),
                        ("Rock", [5.0, 3.5, -2.0, -3.0, -1.0, 2.5, 4.5, 5.5, 5.5, 5.5]),
                        ("Night", [-6.0, -4.0, -1.0, 2.0, 3.0, 2.0, 0.0, -2.0, -3.0, -3.0]),
                    ] {
                        if ui.button(n).clicked() {
                            s.eq = g;
                        }
                    }
                });
                ui.add(Slider::new(&mut s.eq_preamp, -12.0..=12.0).suffix(" dB").text("Preamp"));
                for (i, f) in BANDS.iter().enumerate() {
                    let n = if *f >= 1000.0 { format!("{} kHz", f / 1000.0) } else { format!("{f} Hz") };
                    ui.add(Slider::new(&mut s.eq[i], -12.0..=12.0).fixed_decimals(1).suffix(" dB").text(n));
                }
            });
        }
        _ => {
            toggle(ui, &mut s.show_stats, "Show over the video", "Keeps these figures on the picture.");
            figures_page(ui, p, pipe, s, u, hz);
        }
    }
}

pub const SURROUND: [(u8, &str); 3] = [(1, "Automatic"), (2, "Headphones"), (0, "Off")];

/// What becomes of HDR films on this screen.
pub fn hdr_note(ui: &mut Ui, s: &Settings, u: &UiState) {
    let Some(l) = u.light else { return };
    if !s.hdr_out {
        status(ui, "Off. HDR films are converted to standard colours.", false);
    } else if u.hdr.1 {
        status(ui, &format!("Active. The screen goes up to {:.0} nits.", l.peak), true);
    } else if l.on {
        status(ui, "Ready. HDR is on in Windows.", true);
    } else if l.able {
        status(ui, "Your screen can show HDR, but it is off in Windows.", false);
        if ui.button("Display settings...").clicked() {
            crate::light::settings();
        }
    } else {
        status(ui, "This screen does not show HDR. HDR films are converted to standard colours.", false);
    }
}

/// What becomes of sound with more than two channels.
pub fn surround_note(ui: &mut Ui, p: &Player, s: &Settings) {
    use crate::audio::Around;
    let Some(a) = &p.audio else { return };
    let film = p.media.is_some();
    match a.shared.around().filter(|_| film) {
        Some(Around::Head) => status(ui, "Active. The sound of this film is placed around your head.", true),
        Some(Around::Speakers(n)) => status(ui, &format!("Active on {n} speakers"), true),
        Some(Around::Mixed) => status(ui, "This film has surround sound. It is mixed for two speakers.", false),
        None if film => status(ui, "This film has stereo sound. It is played as it is.", false),
        None if s.surround == 0 => {}
        None if s.surround == 2 || a.headphones && a.channels < 4 => status(ui, "Ready for headphones", true),
        None if a.channels >= 4 => status(ui, &format!("Ready for {} speakers", a.channels), true),
        None => status(ui, "Your device has two speakers. Surround sound is mixed for them.", false),
    }
}

/// How a figure stands: as it should, not quite, or neither.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Good,
    Poor,
    Plain,
}

impl Tone {
    fn colour(self) -> Color32 {
        match self {
            Tone::Good => GOOD,
            Tone::Poor => WARN,
            Tone::Plain => look::TEXT,
        }
    }
}

struct Figure {
    name: &'static str,
    value: String,
    tone: Tone,
    /// Also shown over the video, where there is room for the most telling ones only.
    short: bool,
}

/// Everything the Status page tells, in groups.
fn figures(p: &Player, pipe: &Pipeline, s: &Settings, u: &mut UiState, hz: f64) -> Vec<(&'static str, Vec<Figure>)> {
    use crate::lang::literal as raw;
    let plain = |name, value: String| Figure { name, value, tone: Tone::Plain, short: false };
    let mut out = vec![];
    if let Some(m) = &p.media {
        let mut v = vec![];
        let film = m.info.video.as_ref().filter(|v| !v.still);
        let making = s.framegen != FrameGen::Off && !u.fg_paused;
        if let Some(f) = film {
            let fps = f.fps * p.speed;
            let making = making && fps * 1.05 < hz && !s.fg_rate.reached(fps);
            let wanted = if making { s.fg_rate.out(fps, hz) } else { fps }.min(hz);
            v.push(match u.meter.rate() {
                Some(r) => Figure { name: "Pictures per second", value: raw(&format!("{r:.0} / {wanted:.0}")), tone: if r > wanted * 0.95 - 0.5 { Tone::Good } else { Tone::Poor }, short: true },
                None => Figure { name: "Pictures per second", value: if p.paused { "Paused".into() } else { raw("\u{2026}") }, tone: Tone::Plain, short: true },
            });
            let made = match making {
                false => "Off".into(),
                true if p.paused => "Paused".into(),
                true => raw(&format!("{:.0}", p.stats.gen_fps)),
            };
            v.push(Figure { short: true, ..plain("Generated per second", made) });
            let late = u.meter.late();
            v.push(Figure { name: "Late in the last 10 s", value: raw(&late.to_string()), tone: if late > 3 { Tone::Poor } else { Tone::Good }, short: true });
            v.push(Figure { tone: if p.stats.dropped > 20 { Tone::Poor } else { Tone::Plain }, ..plain("Skipped film frames", raw(&p.stats.dropped.to_string())) });
        }
        let sound = match p.audio_track {
            Some(_) => Figure { name: "Sound offset", value: raw(&format!("{:+.0} ms", if p.stats.drift_ms.abs() < 0.5 { 0.0 } else { p.stats.drift_ms })), tone: if p.stats.drift_ms.abs() < 40.0 { Tone::Good } else { Tone::Poor }, short: true },
            None => plain("Sound offset", "No sound".into()),
        };
        v.push(sound);
        out.push(("Playback", v));
        if let Some(f) = film {
            let mut v = vec![];
            let light = p.cur.as_ref().map(|c| (c.color.ten_bit, c.color.transfer)).unwrap_or_default();
            v.push(plain("Film", raw(&format!("{} {} \u{d7} {}, {:.2} fps", f.codec.to_uppercase(), f.w, f.h, f.fps))));
            v.push(plain("Colours", raw(&format!("{}, {}", if light.0 { "10 bit" } else { "8 bit" }, ["SDR", "HDR (PQ)", "HDR (HLG)"][light.1.min(2) as usize]))));
            v.push(plain("Decoding", if m.shared.hw_active.load(std::sync::atomic::Ordering::SeqCst) { "Graphics card" } else { "Processor" }.into()));
            let using = if u.upscale_paused { Upscaler::Fsr } else { s.upscaler };
            v.push(plain("Upscaling", crate::couch::UPSCALERS.iter().find(|x| x.0 == using).map_or(String::new(), |x| x.1.into())));
            v.push(plain("Frame generation", if making { crate::couch::MOTIONS.iter().find(|x| x.0 == s.framegen).map_or(String::new(), |x| x.1.into()) } else { "Off".into() }));
            v.push(plain("Screen", raw(&format!("{hz:.0} Hz"))));
            out.push(("Picture", v));
        }
    }
    let c = u.meter.costs(pipe.gpu.card);
    let unknown = || raw("\u{2026}");
    let size = |mb: u64| if mb >= 1000 { format!("{:.1} GB", mb as f64 / 1024.0) } else { format!("{mb} MB") };
    out.push((
        "Computer",
        vec![
            plain("Graphics card", raw(&pipe.gpu.name)),
            Figure { name: "Load of the graphics card", value: c.gpu.map_or_else(unknown, |g| raw(&format!("{:.0}%", g.0))), tone: if c.gpu.is_some_and(|g| g.0 > 92.0) { Tone::Poor } else { Tone::Plain }, short: true },
            plain("Its video decoder", c.gpu.map_or_else(unknown, |g| raw(&format!("{:.0}%", g.1)))),
            Figure { short: true, ..plain("Video memory", c.video.map_or_else(unknown, |v| raw(&format!("{} / {}", size(v.0), size(v.1))))) },
            Figure { short: true, ..plain("Processor", c.cpu.map_or_else(unknown, |v| raw(&format!("{v:.0}%")))) },
            plain("Memory", c.cpu.map_or_else(unknown, |_| raw(&size(c.memory as u64)))),
        ],
    ));
    out
}

/// The time each of the last pictures took, as bars: all the same height when everything is even.
fn pace(draw: &egui::Painter, r: Rect, u: &UiState, hz: f64) {
    draw.rect_filled(r, 4.0, Color32::from_black_alpha(90));
    let one = 1000.0 / hz.max(1.0) as f32;
    let n = (r.width() / 2.0) as usize;
    let all: Vec<f32> = u.meter.times(n).collect();
    // A refresh fills a third; three and more reach the top.
    let y = |ms: f32| r.max.y - (ms / one / 3.0).min(1.0) * r.height();
    for (i, ms) in all.iter().enumerate() {
        let x = r.max.x - (all.len() - i) as f32 * 2.0;
        draw.rect_filled(Rect::from_min_max(egui::pos2(x, y(*ms)), egui::pos2(x + 1.4, r.max.y)), 0.0, if *ms > one * 1.5 { WARN } else { GOOD.gamma_multiply(0.75) });
    }
}

/// The most telling figures over a corner of the film.
fn figures_over(draw: &egui::Painter, at: egui::Pos2, list: &[(&'static str, Vec<Figure>)], u: &UiState, hz: f64) {
    let rows: Vec<_> = list
        .iter()
        .flat_map(|g| &g.1)
        .filter(|f| f.short)
        .map(|f| (draw.layout_no_wrap(f.name.into(), FontId::proportional(13.0), Color32::from_gray(185)), draw.layout_no_wrap(f.value.clone(), look::semi(13.5), f.tone.colour())))
        .collect();
    let widest = |f: &dyn Fn(&(std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>)) -> f32| rows.iter().map(f).fold(0.0, f32::max);
    let (high, gap) = (20.0, 20.0);
    let wide = (widest(&|r| r.0.size().x) + gap + widest(&|r| r.1.size().x).max(90.0)).max(220.0);
    let graph = if u.meter.times(1).next().is_some() { 38.0 } else { 0.0 };
    let r = Rect::from_min_size(at, egui::vec2(wide, rows.len() as f32 * high + graph));
    draw.rect_filled(r.expand2(egui::vec2(13.0, 10.0)), 10.0, Color32::from_black_alpha(185));
    for (i, (name, value)) in rows.into_iter().enumerate() {
        let y = r.min.y + i as f32 * high;
        let x = r.max.x - value.size().x;
        draw.galley(egui::pos2(r.min.x, y + 1.0), name, Color32::WHITE);
        draw.galley(egui::pos2(x, y), value, Color32::WHITE);
    }
    if graph > 0.0 {
        pace(draw, Rect::from_min_max(egui::pos2(r.min.x, r.max.y - 30.0), r.max), u, hz);
    }
}

/// The Status page.
fn figures_page(ui: &mut Ui, p: &Player, pipe: &Pipeline, s: &Settings, u: &mut UiState, hz: f64) {
    let list = figures(p, pipe, s, u, hz);
    if p.media.as_ref().is_some_and(|m| m.info.video.as_ref().is_some_and(|v| !v.still)) {
        heading(ui, "Evenness of the last pictures");
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::hover());
        pace(ui.painter(), r, u, hz);
        resp.on_hover_text("Every bar is a picture on its way to the screen. Bars of the same height are even; tall ones came late.");
    }
    for (name, rows) in &list {
        heading(ui, name);
        Frame::new().fill(Color32::from_gray(33)).corner_radius(8.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            for f in rows {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(f.name).size(13.0).color(Color32::from_gray(165)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&f.value).font(look::semi(13.5)).color(f.tone.colour())).truncate());
                    });
                });
            }
        });
    }
    ui.add_space(4.0);
    if ui.button("Copy the figures").on_hover_text("As text, to send along when something is wrong").clicked() {
        let mut t = format!("{} {}\n", crate::name::NAME, env!("CARGO_PKG_VERSION"));
        for (name, rows) in &list {
            t += &format!("\n{name}\n");
            rows.iter().for_each(|f| t += &format!("  {}: {}\n", f.name, f.value.trim_start_matches('\u{2060}')));
        }
        ui.ctx().copy_text(t);
    }
}

fn windows(ctx: &egui::Context, p: &mut Player, s: &Settings, u: &mut UiState) {
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    crate::online::window(ctx, p, u, escape);
    crate::extras::window(ctx, p, s, u, escape);
    if let Some(mut url) = u.url.take() {
        let mut go = false;
        let close = look::window(ctx, "Open network address", 440.0, |ui| {
            ui.label(RichText::new("The address of a video or a live stream").color(look::DIM));
            let r = crate::arabic::field(ui, &mut url, "https://example.com/video.mp4", ui.available_width() - 20.0, 14.0);
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            ui.add_space(8.0);
            ui.add_enabled_ui(!url.trim().is_empty(), |ui| go = look::primary(ui, "", "Play", 40.0).clicked());
            go |= ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        if go && !url.trim().is_empty() {
            p.open_files(vec![url.trim().to_string()], s);
        } else if !close && !escape {
            u.url = Some(url);
        }
    }
    if u.info_open {
        let close = look::window(ctx, "Media information", 420.0, |ui| {
            let Some(m) = &p.media else {
                ui.label(RichText::new("Nothing is playing.").color(look::DIM));
                return;
            };
            egui::Grid::new("info").num_columns(2).spacing([22.0, 8.0]).show(ui, |ui| {
                let mut row = |k: &str, v: &str| {
                    let name: String = k.chars().take(1).flat_map(char::to_uppercase).chain(k.chars().skip(1)).collect();
                    ui.label(RichText::new(name).color(look::DIM));
                    let v: String = v.chars().take(300).collect(); // some files hold a whole text there
                    ui.add(egui::Label::new(RichText::new(shown(&v)).color(look::TEXT)).wrap());
                    ui.end_row();
                };
                row("Title", &m.info.title);
                row("Container", &m.info.format);
                row("Length", &clock_text(m.info.duration));
                m.info.details.iter().for_each(|(k, v)| row(k, &crate::lang::literal(v)));
            });
        });
        u.info_open = !(close || escape);
    }
    if u.about_open {
        let close = look::window(ctx, "About", 420.0, |ui| {
            for t in [concat!("Rust Video Player ", env!("CARGO_PKG_VERSION"), ", written in Rust."), "Free software under the GNU GPL, version 3 or later.", "Decoding by FFmpeg (LGPL).", "Includes AMD FSR 1, NVIDIA Image Scaling and Anime4K (MIT)."] {
                ui.label(t);
            }
        });
        u.about_open = !(close || escape);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_bar_is_whole_however_many_chapters_there_are() {
        assert_eq!(parts(0.0, 100.0, [].into_iter()), [0.0, 100.0]);
        assert_eq!(parts(0.0, 100.0, [60.0, 20.0].into_iter()), [0.0, 20.0, 60.0, 100.0]);
        assert_eq!(parts(0.0, 100.0, [3.0, 20.0, 24.0, 97.0].into_iter()), [0.0, 20.0, 100.0]);
        let many = parts(0.0, 1000.0, (0..900).map(|i| i as f32 * 1000.0 / 900.0));
        assert!(many.windows(2).all(|w| w[1] - w[0] >= 8.0) && many.len() > 90);
    }
}
