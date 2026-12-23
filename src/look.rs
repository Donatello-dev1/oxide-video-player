//! How the player looks: colours, letters, icons, and the parts all screens share.
//!
//! The film is the interface: pictures stand on black without boxes around them. The accent colour (orange unless the user picked another) means progress and the one thing
//! to do next. The strip, a line in as many parts as there are chapters or episodes, shows everywhere how far one is.
use egui::{Color32, FontFamily, FontId, Painter, Rect, Response, RichText, Sense, Stroke, TextureHandle, Ui, WidgetInfo, WidgetType};

pub const SURFACE: Color32 = Color32::from_rgb(20, 20, 22);
pub const RAISED: Color32 = Color32::from_rgb(40, 40, 43);
pub const LINE: Color32 = Color32::from_rgb(62, 62, 66);
pub const TEXT: Color32 = Color32::from_gray(240);
pub const DIM: Color32 = Color32::from_gray(172);
/// Behind the one of several that is current: a little of the accent in the dark.
pub fn current() -> Color32 {
    SURFACE.lerp_to_gamma(accent(), 0.17)
}

/// The colour of progress and of the one thing to do next. Orange unless the user picked another
/// (*Preferences > Interface > Colour*).
pub fn accent() -> Color32 {
    let [r, g, b, _] = ACCENT.load(std::sync::atomic::Ordering::Relaxed).to_le_bytes();
    Color32::from_rgb(r, g, b)
}

/// The accent made darker: `k` 1 is the accent itself.
pub fn deep(k: f32) -> Color32 {
    let c = accent();
    let m = |x: u8| (x as f32 * k).round() as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

/// The accent under the mouse.
pub fn lit() -> Color32 {
    accent().lerp_to_gamma(Color32::WHITE, 0.18)
}

static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::from_le_bytes([255, 136, 0, 0]));

/// The colours one can pick, the first being the player's own.
pub const ACCENTS: [([u8; 3], &str); 8] = [
    ([255, 136, 0], "Orange"),
    ([255, 197, 61], "Gold"),
    ([255, 92, 92], "Red"),
    ([255, 110, 180], "Pink"),
    ([176, 140, 255], "Violet"),
    ([77, 163, 255], "Blue"),
    ([45, 212, 191], "Teal"),
    ([110, 214, 100], "Green"),
];

/// A colour of one's own made light enough that the black letters on buttons of the accent stay easy to read.
pub fn readable(c: [u8; 3]) -> [u8; 3] {
    let light = |c: Color32| (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0;
    let mut x = Color32::from_rgb(c[0], c[1], c[2]);
    let first = x;
    let mut k = 0.0;
    while light(x) < 0.45 && k < 1.0 {
        k += 0.05;
        x = first.lerp_to_gamma(Color32::WHITE, k);
    }
    [x.r(), x.g(), x.b()]
}

/// The colours to pick from as round spots, and one of one's own. Returns whether the colour changed.
pub fn swatches(ui: &mut Ui, v: &mut [u8; 3]) -> bool {
    const SIZE: f32 = 22.0;
    const GAP: f32 = 7.0;
    let n = ACCENTS.len() as f32 + 1.0;
    let (all, _) = ui.allocate_exact_size(egui::vec2(n * SIZE + (n - 1.0) * GAP, SIZE + 4.0), Sense::hover());
    let mut changed = false;
    let spot = |i: usize| Rect::from_min_size(egui::pos2(all.min.x + i as f32 * (SIZE + GAP), all.center().y - SIZE / 2.0), egui::vec2(SIZE, SIZE));
    for (i, (c, name)) in ACCENTS.iter().enumerate() {
        let r = spot(i);
        let resp = ui.interact(r, ui.id().with(("accent", i)), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, v == c, *name));
        let picked = v == c;
        let draw = ui.painter();
        draw.circle_filled(r.center(), SIZE / 2.0 - if picked { 3.5 } else { 0.0 }, Color32::from_rgb(c[0], c[1], c[2]));
        if picked || resp.hovered() {
            draw.circle_stroke(r.center(), SIZE / 2.0, Stroke::new(2.0_f32, if picked { Color32::WHITE } else { DIM }));
        }
        focus(ui, &resp, SIZE / 2.0);
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(*name).clicked() && !picked {
            *v = *c;
            changed = true;
        }
    }
    // One's own: a spot of every colour, which opens a picker.
    let r = spot(ACCENTS.len());
    let own = !ACCENTS.iter().any(|x| x.0 == *v);
    let mut c = *v;
    ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
        ui.spacing_mut().interact_size = egui::vec2(SIZE, SIZE);
        let resp = egui::widgets::color_picker::color_edit_button_srgb(ui, &mut c);
        let draw = ui.painter();
        // Drawn over the plain button: a ring of colours, with the user's own in the middle when it is in use.
        for k in 0..24 {
            let a = k as f32 / 24.0 * std::f32::consts::TAU;
            let hue = egui::ecolor::Hsva::new(k as f32 / 24.0, 0.75, 1.0, 1.0);
            draw.circle_filled(r.center() + egui::vec2(a.cos(), a.sin()) * (SIZE / 2.0 - 3.0), 3.2, Color32::from(hue));
        }
        draw.circle_filled(r.center(), SIZE / 2.0 - 6.0, if own { Color32::from_rgb(v[0], v[1], v[2]) } else { SURFACE });
        if own {
            draw.circle_stroke(r.center(), SIZE / 2.0 + 1.0, Stroke::new(2.0_f32, Color32::WHITE));
        }
        resp.on_hover_text("Your own colour");
    });
    if c != *v {
        *v = readable(c);
        changed = true;
    }
    changed
}

/// Takes the user's colour; also the selection of text and lists, which egui keeps itself.
pub fn set_accent(ctx: &egui::Context, c: [u8; 3]) {
    let v = u32::from_le_bytes([c[0], c[1], c[2], 0]);
    if ACCENT.swap(v, std::sync::atomic::Ordering::Relaxed) != v {
        ctx.style_mut(|s| s.visuals.selection.bg_fill = deep(0.66));
        ctx.request_repaint();
    }
}
/// Symbols of the icon font of Windows.
pub mod icon {
    pub const PREVIOUS: &str = "\u{e892}";
    pub const NEXT: &str = "\u{e893}";
    pub const FULL: &str = "\u{e740}";
    pub const UNFULL: &str = "\u{e73f}";
    pub const HOME: &str = "\u{e80f}";
    pub const SETTINGS: &str = "\u{e713}";
    pub const MUTE: &str = "\u{e74f}";
    pub const VOLUME: [&str; 3] = ["\u{e993}", "\u{e994}", "\u{e995}"];
    pub const LIST: &str = "\u{e8fd}";
    pub const EPISODES: &str = "\u{e786}";
    pub const SUBTITLES: &str = "\u{e7f0}";
    pub const OPEN: &str = "\u{e838}";
    pub const CLOSE: &str = "\u{e711}";
    pub const BACK: &str = "\u{e72b}";
    pub const SPARK: &str = "\u{e945}";
    pub const SMALL: &str = "\u{ee49}";
    pub const LARGE: &str = "\u{ee47}";
    pub const CHECK: &str = "\u{e73e}";
    pub const EDIT: &str = "\u{e70f}";
    pub const PICTURE: &str = "\u{e91b}";
    pub const MORE: &str = "\u{e712}";
    pub const SEARCH: &str = "\u{e721}";
    pub const UNDO: &str = "\u{e72c}";
}

fn family(n: &str) -> FontFamily {
    FontFamily::Name(n.into())
}

/// For titles and for times: the letters of road signs and film leaders.
pub fn title(size: f32) -> FontId {
    FontId::new(size, family("title"))
}

/// For names and headings among ordinary text.
pub fn semi(size: f32) -> FontId {
    FontId::new(size, family("semi"))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, family("icons"))
}

/// An icon as text, for buttons.
pub fn ic(t: &str, size: f32) -> RichText {
    RichText::new(t).font(icons(size))
}

/// Windows is set to show no animations.
pub fn calm() -> bool {
    use std::sync::OnceLock;
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    static CALM: OnceLock<bool> = OnceLock::new();
    *CALM.get_or_init(|| {
        let mut on = windows::core::BOOL(1);
        let asked = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
        asked.is_ok() && !on.as_bool()
    })
}

/// How far a movement of `length` seconds is that began at `since`: quick at first, settling softly.
pub fn settle(since: std::time::Instant, length: f32) -> f32 {
    let t = since.elapsed().as_secs_f32() / length;
    if t >= 1.0 || calm() { 1.0 } else { 1.0 - (-9.0 * t).exp2() }
}

pub fn between(a: Rect, b: Rect, k: f32) -> Rect {
    Rect::from_min_max(a.min + (b.min - a.min) * k, a.max + (b.max - a.max) * k)
}

const JA_DOWN: f32 = 0.2;

pub fn install(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = SURFACE;
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0_f32, LINE);
    v.window_corner_radius = 12.0.into();
    v.menu_corner_radius = 8.0.into();
    v.extreme_bg_color = Color32::from_rgb(11, 11, 12);
    v.selection.bg_fill = deep(0.66);
    v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(46, 46, 49));
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(190);
    for (w, fill, text) in [(&mut v.widgets.inactive, RAISED, 225), (&mut v.widgets.hovered, LINE, 255), (&mut v.widgets.active, Color32::from_rgb(80, 80, 85), 255), (&mut v.widgets.open, LINE, 255)] {
        (w.weak_bg_fill, w.bg_fill) = (fill, fill);
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke.color = Color32::from_gray(text);
        w.corner_radius = 6.0.into();
        w.expansion = 0.0; // nothing moves when the mouse passes
    }
    ctx.set_visuals(v);
    ctx.options_mut(|o| o.zoom_with_keyboard = false); // Ctrl with + and - resizes the subtitles
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.slider_width = 190.0;
        s.spacing.interact_size.y = 24.0; // otherwise boxes with numbers sit lower than their sliders
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
        if calm() {
            s.animation_time = 0.0;
        }
    });

    // Segoe UI covers scripts that egui's built-in font lacks (file names, track titles), and so do its relatives.
    let mut f = egui::FontDefinitions::default();
    let mut add = |name: &str, files: &[&str]| {
        let b = files.iter().find_map(|x| std::fs::read(format!("C:\\Windows\\Fonts\\{x}")).ok());
        b.map(|b| f.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(b)))).is_some() || f.font_data.contains_key(name)
    };
    let segoe = add("segoe", &["segoeui.ttf"]);
    let semi = add("semi", &["seguisb.ttf", "segoeuib.ttf"]);
    let sign = add("sign", &["bahnschrift.ttf"]);
    let icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    // Letters of Chinese, Japanese and Korean, read only for that language: each font is large.
    let far = match crate::lang::code() {
        "zh" => add("far", &["msyh.ttc", "simsun.ttc"]),
        "ja" => add("far", &["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"]),
        "ko" => add("far", &["malgun.ttf", "gulim.ttc"]),
        _ => false,
    };
    // Yu Gothic sits higher than Segoe UI, so a line of both would wave.
    if let Some(d) = f.font_data.get_mut("far").and_then(std::sync::Arc::get_mut).filter(|_| crate::lang::code() == "ja") {
        d.tweak.y_offset_factor = JA_DOWN;
    }
    let names = |list: &[(bool, &str)]| list.iter().filter(|x| x.0).map(|x| x.1.to_string()).collect::<Vec<_>>();
    let base = f.families[&FontFamily::Proportional].clone();
    let with = |first: Vec<String>| first.into_iter().chain(far.then(|| "far".to_string())).chain(base.iter().cloned()).collect::<Vec<_>>();
    f.families.insert(FontFamily::Proportional, with(names(&[(segoe, "segoe")])));
    f.families.insert(family("semi"), with(names(&[(semi, "semi"), (segoe, "segoe")])));
    f.families.insert(family("title"), with(names(&[(sign, "sign"), (semi, "semi"), (segoe, "segoe")])));
    f.families.insert(family("icons"), with(names(&[(icons, "icons"), (segoe, "segoe")])));
    if segoe {
        f.families.get_mut(&FontFamily::Monospace).unwrap().push("segoe".into());
    }
    if far {
        f.families.get_mut(&FontFamily::Monospace).unwrap().push("far".into());
    }
    ctx.set_fonts(f);
}

/// The press of a button, the mouse over it, or neither.
pub fn under(ui: &Ui, r: &Response) -> Option<Color32> {
    if !ui.is_enabled() {
        None
    } else if r.is_pointer_button_down_on() {
        Some(LINE)
    } else if r.hovered() {
        Some(RAISED)
    } else {
        None
    }
}

pub fn focus(ui: &Ui, r: &Response, round: f32) {
    if r.has_focus() {
        ui.painter().rect_stroke(r.rect.shrink(1.0), round, Stroke::new(2.0_f32, Color32::WHITE), egui::StrokeKind::Inside);
    }
}

/// Everything drawn between the two calls shrinks a little while `r` is held down, so that one feels the press arrive.
pub struct Press(egui::layers::ShapeIdx);

impl Press {
    pub fn begin(ui: &Ui) -> Self {
        let layer = ui.layer_id();
        Self(ui.ctx().graphics_mut(|g| g.entry(layer).next_idx()))
    }

    /// `depth`: 0.03 for a button; large pictures need less.
    pub fn end(self, ui: &Ui, r: &Response, depth: f32) {
        let down = r.is_pointer_button_down_on() && !calm();
        let k = ui.ctx().animate_bool_with_time(r.id.with("press"), down, 0.1);
        if k > 0.0 {
            let (layer, scaling) = (ui.layer_id(), 1.0 - depth * k);
            let move_back = r.rect.center().to_vec2() * (1.0 - scaling);
            let t = egui::emath::TSTransform::new(move_back, scaling);
            ui.ctx().graphics_mut(|g| {
                let list = g.entry(layer);
                let end = list.next_idx();
                list.transform_range(self.0, end, t);
            });
        }
    }
}

/// Lets a menu that was opened by the mouse unfold from the corner at its button. Going on from one menu to the next
/// shows that one at once. Call at the beginning of its contents.
pub fn unfold(ui: &Ui) {
    let ctx = ui.ctx();
    let (layer, pass, now) = (ui.layer_id(), ctx.cumulative_pass_nr(), std::time::Instant::now());
    let since = ctx.data_mut(|d| {
        let last = d.get_temp::<u64>(egui::Id::new("any menu")).unwrap_or(0);
        d.insert_temp(egui::Id::new("any menu"), pass);
        let own = layer.id.with("unfold");
        let (seen, since) = d.get_temp::<(u64, Option<std::time::Instant>)>(own).unwrap_or((0, None));
        let since = if seen + 2 >= pass { since } else { (last + 2 < pass).then_some(now) };
        d.insert_temp(own, (pass, since));
        since
    });
    let k = since.map_or(1.0, |t| settle(t, 0.16));
    let scaling = 0.95 + 0.05 * k;
    let corner = ui.max_rect().min.to_vec2();
    ctx.set_transform_layer(layer, egui::emath::TSTransform::new(corner * (1.0 - scaling), scaling));
    if k < 1.0 {
        ctx.request_repaint();
    }
}

/// Whether the mouse did what is being done now. What comes from the keyboard happens at once.
pub fn by_mouse(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.pointer.any_released())
}

/// A button of the bar below the film: an icon, with its name where there is room. `on`: what it opens is open.
pub fn tool(ui: &mut Ui, icon: &str, name: &str, named: bool, tip: &str, on: bool, color: Color32) -> Response {
    let text = named.then(|| ui.painter().layout_no_wrap(name.into(), FontId::proportional(13.5), color));
    let size = egui::vec2(text.as_ref().map_or(38.0, |g| g.size().x + 42.0), 38.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
    let press = Press::begin(ui);
    let draw = ui.painter();
    if let Some(c) = under(ui, &resp).or(on.then_some(RAISED)) {
        draw.rect_filled(r, 8.0, c);
    }
    // The icon comes first, which is at the right in Arabic.
    let right = crate::lang::on() && !crate::mirror::turned();
    let x = if text.is_none() { r.center().x } else if right { r.max.x - 19.0 } else { r.min.x + 19.0 };
    draw.text(egui::pos2(x, r.center().y), egui::Align2::CENTER_CENTER, icon, icons(17.0), color);
    if let Some(g) = text {
        draw.galley(egui::pos2(if right { r.max.x - 33.0 - g.size().x } else { r.min.x + 33.0 }, r.center().y - g.size().y / 2.0), g, color);
    }
    if on {
        draw.rect_filled(Rect::from_min_max(egui::pos2(r.min.x + 10.0, r.max.y - 4.0), egui::pos2(r.max.x - 10.0, r.max.y - 2.0)), 1.0, accent());
    }
    focus(ui, &resp, 8.0);
    press.end(ui, &resp, 0.05);
    hint(resp.on_hover_cursor(egui::CursorIcon::PointingHand), tip)
}

/// What a hint says, also for things in a part that is not turned over.
pub fn hint(resp: Response, text: &str) -> Response {
    if !crate::mirror::on() || crate::mirror::turned() {
        return resp.on_hover_text(text);
    }
    let shown = egui::Tooltip::for_enabled(&resp).show(|ui| ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend)));
    if let Some(s) = shown {
        crate::mirror::follow(&resp.ctx, s.response.layer_id);
    }
    resp
}

/// The sign for playing, or for pausing, drawn full rather than as a line.
pub fn play_sign(draw: &Painter, at: egui::Pos2, size: f32, playing: bool, color: Color32) {
    // It points the way films run, also where the rest is turned over.
    let way = if crate::mirror::turned() { -1.0 } else { 1.0 };
    let v = |x: f32, y: f32| at + egui::vec2(x * way, y) * size;
    if playing {
        for x in [-0.28, 0.28] {
            draw.rect_filled(Rect::from_center_size(v(x, 0.0), egui::vec2(0.3, 1.0) * size), 0.07 * size, color);
        }
    } else {
        draw.add(egui::Shape::convex_polygon(vec![v(-0.32, -0.54), v(0.6, 0.0), v(-0.32, 0.54)], color, Stroke::new(0.08 * size, color)));
    }
}

/// The one thing to do next on a screen. Without an icon of its own it plays something.
pub fn primary(ui: &mut Ui, icon: &str, text: &str, high: f32) -> Response {
    let g = ui.painter().layout_no_wrap(text.into(), semi(high * 0.36), Color32::BLACK);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + high * 1.4, high), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    let fill = if resp.is_pointer_button_down_on() { deep(0.88) } else if resp.hovered() { lit() } else { accent() };
    let press = Press::begin(ui);
    ui.painter().rect_filled(r, 8.0, fill);
    let at = egui::pos2(r.min.x + high * 0.5, r.center().y);
    if icon.is_empty() {
        play_sign(ui.painter(), at, high * 0.32, false, Color32::BLACK);
    } else {
        ui.painter().text(at, egui::Align2::CENTER_CENTER, icon, icons(high * 0.4), Color32::BLACK);
    }
    ui.painter().galley(egui::pos2(r.min.x + high * 0.92, r.center().y - g.size().y / 2.0), g, Color32::BLACK);
    focus(ui, &resp, 8.0);
    press.end(ui, &resp, 0.03);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Any other button; also stands on a picture.
pub fn quiet(ui: &mut Ui, icon: &str, text: &str, high: f32) -> Response {
    quiet_for(ui, icon, text, high, Sense::click())
}

/// The same inside of something that takes the focus itself: only for the mouse, with `Sense::CLICK`.
pub fn quiet_for(ui: &mut Ui, icon: &str, text: &str, high: f32, sense: Sense) -> Response {
    let g = ui.painter().layout_no_wrap(text.into(), FontId::proportional((high * 0.36).clamp(13.5, 16.0)), TEXT);
    let lead = if icon.is_empty() { high * 0.4 } else { high * 0.95 };
    let wide = if text.is_empty() { high } else { g.size().x + lead + high * 0.4 };
    let (r, resp) = ui.allocate_exact_size(egui::vec2(wide, high), sense);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    let press = Press::begin(ui);
    ui.painter().rect_filled(r, 8.0, under(ui, &resp).map_or(Color32::from_rgba_unmultiplied(40, 40, 43, 215), |c| if c == RAISED { LINE } else { Color32::from_gray(85) }));
    if !icon.is_empty() {
        let x = if text.is_empty() { r.center().x } else { r.min.x + high * 0.5 };
        ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::CENTER_CENTER, icon, icons((high * 0.4).clamp(14.0, 18.0)), TEXT);
    }
    ui.painter().galley(egui::pos2(r.min.x + lead, r.center().y - g.size().y / 2.0), g, TEXT);
    focus(ui, &resp, 8.0);
    press.end(ui, &resp, 0.03);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// How wide a text of the interface is, as it is written in the language in use.
pub fn width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(text.into(), font, TEXT).size().x
}

/// How wide [`quiet`] and [`primary`] will be, to leave out in time what has no room.
pub fn quiet_width(ui: &Ui, icon: &str, text: &str, high: f32) -> f32 {
    if text.is_empty() { high } else { width(ui, text, FontId::proportional((high * 0.36).clamp(13.5, 16.0))) + high * if icon.is_empty() { 0.8 } else { 1.35 } }
}

pub fn primary_width(ui: &Ui, text: &str, high: f32) -> f32 {
    width(ui, text, semi(high * 0.36)) + high * 1.4
}

/// One of several pages: its name over a line of the strip.
pub fn tab(ui: &mut Ui, on: bool, text: &str) -> Response {
    let g = ui.painter().layout_no_wrap(text.into(), semi(14.0), if on { Color32::WHITE } else { DIM });
    let (r, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + 8.0, 36.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, text));
    let color = if on || resp.hovered() { Color32::WHITE } else { DIM };
    ui.painter().galley_with_override_text_color(egui::pos2(r.min.x + 4.0, r.center().y - g.size().y / 2.0 - 2.0), g, color);
    let line = Rect::from_min_max(egui::pos2(r.min.x + 4.0, r.max.y - 4.0), egui::pos2(r.max.x - 4.0, r.max.y - 1.0));
    if on || resp.hovered() {
        ui.painter().rect_filled(line, 1.5, if on { accent() } else { LINE });
    }
    focus(ui, &resp, 6.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The frame of a small window: its name, a cross, and the contents. Returns whether the cross was clicked.
pub fn window(ctx: &egui::Context, name: &str, wide: f32, content: impl FnOnce(&mut Ui)) -> bool {
    let frame = egui::Frame::new().fill(SURFACE).stroke(Stroke::new(1.0_f32, LINE)).corner_radius(14.0).inner_margin(egui::Margin::same(22)).shadow(egui::Shadow { offset: [0, 10], blur: 34, spread: 0, color: Color32::from_black_alpha(150) });
    let mut close = false;
    egui::Window::new(name).title_bar(false).resizable(false).frame(frame).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).show(ctx, |ui| {
        ui.set_width(wide);
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).font(title(21.0)).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.add_sized([32.0, 30.0], egui::Button::new(ic(icon::CLOSE, 13.0))).on_hover_text("Close").clicked();
            });
        });
        ui.add_space(8.0);
        content(ui);
    });
    close
}

/// A line in as many parts as there are episodes, each filled as far as it was watched. Parts too narrow to tell apart
/// become one.
pub fn strip(draw: &Painter, r: Rect, parts: &[f32]) {
    if parts.is_empty() {
        return;
    }
    let gap = if r.width() / parts.len() as f32 > 14.0 { 3.0 } else { 1.5 };
    let whole = [parts.iter().sum::<f32>() / parts.len() as f32];
    let parts = if r.width() / (parts.len() as f32) < 4.5 { &whole[..] } else { parts };
    let w = (r.width() + gap) / parts.len() as f32 - gap;
    let round = (r.height() / 2.0).min(w / 2.0).min(2.0);
    for (i, seen) in parts.iter().enumerate() {
        let x = r.min.x + i as f32 * (w + gap);
        let full = Rect::from_min_size(egui::pos2(x, r.min.y), egui::vec2(w, r.height()));
        draw.rect_filled(full, round, Color32::from_white_alpha(62));
        if *seen > 0.0 {
            draw.rect_filled(Rect::from_min_size(full.min, egui::vec2((w * seen.min(1.0)).max(1.5), r.height())), round, accent());
        }
    }
}

/// Darkness from `a` to `b` across a rectangle, sideways or downwards. In many steps along a soft curve, as the eye sees
/// the ends of a straight one as lines.
fn fade(draw: &Painter, r: Rect, down: bool, a: f32, b: f32) {
    const STEPS: u32 = 24;
    let mut m = egui::Mesh::default();
    for i in 0..=STEPS {
        let k = i as f32 / STEPS as f32;
        let c = Color32::from_black_alpha(((a + (b - a) * k * k * (3.0 - 2.0 * k)) * 255.0).round() as u8);
        let (p, q) = if down {
            let y = egui::lerp(r.y_range(), k);
            (egui::pos2(r.min.x, y), egui::pos2(r.max.x, y))
        } else {
            let x = egui::lerp(r.x_range(), k);
            (egui::pos2(x, r.min.y), egui::pos2(x, r.max.y))
        };
        m.colored_vertex(p, c);
        m.colored_vertex(q, c);
        if i > 0 {
            m.add_triangle(2 * i - 2, 2 * i - 1, 2 * i);
            m.add_triangle(2 * i - 1, 2 * i, 2 * i + 1);
        }
    }
    draw.add(egui::Shape::mesh(m));
}

/// Darkness that grows towards the bottom, so that white letters can be read on any film.
pub fn scrim(draw: &Painter, r: Rect, dark: u8) {
    fade(draw, r, true, 0.0, dark as f32 / 255.0);
}

/// Where the picture of a large heading goes: at the right, running into the black of the page.
pub fn scene_place(r: Rect) -> Rect {
    let size = egui::vec2((r.height() * 16.0 / 9.0).max(r.width() * 0.62).min(r.width()), r.height());
    Rect::from_min_size(egui::pos2(r.max.x - size.x, r.min.y), size)
}

/// Pictures over one another with soft edges at the left and below, which run into the black around them. `soft`: how far
/// the edges are there, while a picture is on its way to its place.
pub fn scene(draw: &Painter, place: Rect, pictures: &[(&TextureHandle, f32)], soft: f32) {
    for (t, seen) in pictures {
        crate::shelf::cover(draw, t, place, 10.0 * (1.0 - soft), Color32::WHITE.gamma_multiply(*seen));
    }
    if pictures.is_empty() {
        return;
    }
    let x = |k: f32| place.min.x + place.width() * k;
    fade(draw, Rect::from_x_y_ranges(place.min.x - 1.0..=x(0.62), place.y_range()), false, soft, 0.0);
    fade(draw, Rect::from_x_y_ranges(place.x_range(), place.max.y - place.height() * 0.5..=place.max.y + 1.0), true, 0.0, soft);
    fade(draw, Rect::from_x_y_ranges(place.x_range(), place.min.y..=place.min.y + 110.0), true, 0.45 * soft, 0.0);
}
