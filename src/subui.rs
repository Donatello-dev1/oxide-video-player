//! The Subtitles panel and the timing strip.
use crate::app::{Action, UiState};
use crate::arabic::shown;
use crate::look;
use crate::player::{clock_text, Player};
use crate::subs::SubItem;
use crate::subsync::STEP;
use crate::subtrack::{Keep, Source, Timing, SIZES};
use crate::ui::{accent, GOOD};
use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Slider, Stroke, Ui};

#[derive(Default)]
pub struct SubtitleUi {
    /// The panel on the right and its page.
    pub open: bool,
    page: usize,
    /// The strip above the controls.
    pub timing: bool,
    /// Seconds across the strip.
    span: f64,
    /// Index of the line picked on the strip.
    picked: Option<usize>,
    search: String,
    fonts: Vec<String>,
}

impl SubtitleUi {
    /// The page before or after, for the controller.
    pub fn turn(&mut self, d: i32) {
        self.page = (self.page as i32 + d).rem_euclid(3) as usize;
    }
}

const GRAY: Color32 = look::DIM;

pub fn panel(ui: &mut Ui, p: &mut Player, s: &crate::settings::Settings, u: &mut UiState) {
    let right = egui::Layout::right_to_left(egui::Align::Center);
    let beside = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (i, t) in ["Files", "Appearance", "Lines"].iter().enumerate() {
            if look::tab(ui, u.subs.page == i, t).clicked() {
                u.subs.page = i;
            }
        }
        let beside = ui.available_width() > 112.0;
        if beside {
            ui.with_layout(right, |ui| sizes(ui, p));
        }
        beside
    });
    if !beside.inner {
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 26.0), right, |ui| sizes(ui, p)); // long names
    }
    ui.separator();
    match u.subs.page {
        0 => {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                files(ui, p, s, u);
                crate::couch::follow(ui, u);
            });
        }
        1 => appearance(ui, p, u),
        _ => lines(ui, p, u),
    }
}

/// Larger, the size now (a click returns to normal), smaller: from the right edge inwards.
pub fn sizes(ui: &mut Ui, p: &mut Player) {
    ui.spacing_mut().item_spacing.x = 3.0;
    ui.spacing_mut().button_padding.x = 6.0;
    if ui.button(RichText::new("+").strong()).on_hover_text("Larger subtitles (Ctrl and +, or Ctrl and the wheel over the picture)").clicked() {
        p.subs.resize(Some(1.0));
    }
    if ui.button(format!("{:.0}%", p.subs.style().size * 100.0)).on_hover_text("Back to the normal size (Ctrl+0)").clicked() {
        p.subs.resize(None);
    }
    if ui.button(RichText::new("\u{2212}").strong()).on_hover_text("Smaller subtitles (Ctrl and -)").clicked() {
        p.subs.resize(Some(-1.0));
    }
}

fn sources(p: &Player) -> Vec<(Source, String)> {
    let inside = p.subs.inside.iter().map(|t| (Source::Inside(t.index), format!("{} (in the film)", t.label)));
    inside.chain(p.subs.files.iter().map(|f| (Source::File(f.path.clone()), f.label.clone()))).collect()
}

pub const AUTO_TIP: &str = "On: every film and next episode gets its subtitles by itself, from next to the film, inside it, the desktop or the downloads.\nOff: films start without subtitles and you choose them yourself.";

/// A switch for each part of the automatic subtitles.
pub fn options(ui: &mut Ui, p: &mut Player) {
    let before = p.subs.options();
    let mut o = before;
    ui.checkbox(&mut o.archives, "Look inside zip files").on_hover_text("Finds subtitles in zip, rar and 7z files on the desktop and in the downloads, without unpacking them yourself.");
    ui.checkbox(&mut o.extras, "Films and special episodes").on_hover_text("Also looks for subtitles of films, OVAs and specials among the downloads.");
    ui.checkbox(&mut o.check, "Check the timing of each episode").on_hover_text("Times the subtitles of every episode by the sound you hear, also those inside the film. What you set by hand is left alone.");
    if o != before {
        p.subs.set_options(o);
    }
}

fn files(ui: &mut Ui, p: &mut Player, s: &crate::settings::Settings, u: &mut UiState) {
    if p.media.is_none() {
        ui.weak("Play something to choose its subtitles.");
        return;
    }
    let list = sources(p);
    for (slot, title) in [(0, "Subtitles"), (1, "Second subtitles, at the top")] {
        ui.add_space(4.0);
        let now = p.subs.on[slot].as_ref().map(|l| l.source.clone());
        let mut choices = |ui: &mut Ui| {
            if ui.radio(now.is_none(), "Off").clicked() {
                p.subs.choose(slot, None);
            }
            for (s, label) in &list {
                if ui.add(egui::RadioButton::new(now.as_ref() == Some(s), shown(label))).clicked() {
                    p.subs.choose(slot, Some(s.clone()));
                }
            }
        };
        if slot == 0 {
            ui.label(RichText::new(title).strong());
            choices(ui);
        } else {
            // Rarely wanted, and as long as the list above.
            egui::CollapsingHeader::new(RichText::new(title).strong()).default_open(now.is_some()).show(ui, choices);
        }
        if slot == 0 && list.is_empty() {
            ui.weak("None were found inside the film, next to it, on the desktop or in the downloads.");
        }
    }
    ui.add_space(6.0);
    if ui.button("Add a subtitle file...").on_hover_text("Or drop it on the window. The same folder is searched for the other episodes too.").clicked() {
        u.actions.push(Action::OpenSubtitle);
    }
    if s.online_subs && ui.button("Find subtitles online...").on_hover_text("Searches OpenSubtitles.com for this episode or film.").clicked() {
        u.online.show(p);
    }
    ui.separator();
    let (mut auto, mut language) = p.subs.auto();
    let before = (auto, language.clone());
    ui.checkbox(&mut auto, "Automatic subtitles").on_hover_text(AUTO_TIP);
    ui.add_enabled_ui(auto, |ui| {
        ui.indent("automatic", |ui| options(ui, p));
        ui.horizontal(|ui| {
            ui.label("First choice");
            egui::ComboBox::from_id_salt("first language").selected_text(&language).show_ui(ui, |ui| {
                for l in crate::subtrack::language_names() {
                    ui.selectable_value(&mut language, l.to_string(), l);
                }
            });
        });
    });
    if (auto, &language) != (before.0, &before.1) {
        p.subs.set_auto(auto, language);
    }
    ui.separator();
    ui.checkbox(&mut u.subs.timing, "Show the timing strip (Ctrl+D)");
    ui.horizontal(|ui| {
        ui.label("Text encoding");
        let names = [(0, "Automatic"), (1256, "Arabic (1256)"), (1252, "Western (1252)"), (1251, "Cyrillic (1251)"), (1254, "Turkish (1254)")];
        let current = names.iter().find(|n| n.0 == p.subs.codepage()).map_or("", |n| n.1);
        egui::ComboBox::from_id_salt("codepage").selected_text(current).show_ui(ui, |ui| {
            for (c, n) in names {
                if ui.selectable_label(p.subs.codepage() == c, n).clicked() {
                    p.subs.set_codepage(c);
                }
            }
        });
    });
    ui.add_enabled_ui(p.subs.lines(0).is_some(), |ui| {
        if ui.button("Save corrected file...").on_hover_text("Writes an .srt with the timing you set, for use elsewhere.").clicked() {
            u.actions.push(Action::SaveSubtitle);
        }
    });
    remembered(ui, p);
}

fn remembered(ui: &mut Ui, p: &Player) {
    if !p.subs.title.is_empty() {
        let what = if p.subs.series { "Remembered for every episode of" } else { "Remembered for" };
        ui.label(RichText::new(format!("{what} {}", shown(&p.subs.title))).color(GOOD).small());
    }
}

fn appearance(ui: &mut Ui, p: &mut Player, u: &mut UiState) {
    let old = p.subs.style();
    let mut s = old.clone();
    if u.subs.fonts.is_empty() {
        u.subs.fonts = crate::draw::font_names();
    }
    egui::Grid::new("look").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Font");
        egui::ComboBox::from_id_salt("font").width(170.0).selected_text(&s.font).show_ui(ui, |ui| {
            for f in &u.subs.fonts {
                ui.selectable_value(&mut s.font, f.clone(), crate::lang::literal(f));
            }
        });
        ui.end_row();
        for (name, v, range) in [
            ("Size", &mut s.size, SIZES),
            ("Height", &mut s.height, 0.0..=1.0),
            ("Outline", &mut s.outline, 0.0..=3.0),
            ("Shadow", &mut s.shadow, 0.0..=3.0),
            ("Background", &mut s.back, 0.0..=1.0),
        ] {
            ui.label(name);
            ui.spacing_mut().slider_width = 120.0;
            ui.add(Slider::new(v, range).fixed_decimals(2));
            ui.end_row();
        }
        ui.label("Colours");
        ui.horizontal(|ui| {
            ui.color_edit_button_srgb(&mut s.color).on_hover_text("Text");
            ui.color_edit_button_srgb(&mut s.outline_color).on_hover_text("Outline");
            ui.checkbox(&mut s.bold, "Bold");
        });
        ui.end_row();
    });
    // Many anime subtitles bring a font and colours of their own, which would hide what was just picked.
    let picked = (&s.font, s.color, s.outline_color, s.bold) != (&old.font, old.color, old.outline_color, old.bold);
    if picked && s.file_style && p.subs.styled() {
        s.file_style = false;
        p.say("Your font and colours now replace those of the file");
    }
    ui.checkbox(&mut s.file_style, "Use the file's own styling").on_hover_text("Fonts and colours set by the subtitle itself, as in anime. Signs keep their place either way.");
    ui.checkbox(&mut s.hide_sounds, "Hide [sounds] and speaker names");
    ui.checkbox(&mut u.sub_effects, "Signs and effects of anime subtitles").on_hover_text("Text that moves, turns, fades or is drawn, exactly as its makers meant it. It keeps its own size and font.");
    ui.horizontal(|ui| {
        if ui.button("Reset").clicked() {
            s = Default::default();
        }
        if ui.button("Use for everything").on_hover_text("Makes this the look of all films and series.").clicked() {
            p.subs.style_for_all();
        }
    });
    if s != old {
        p.subs.set_style(s);
    }
    remembered(ui, p);
}

fn lines(ui: &mut Ui, p: &mut Player, u: &mut UiState) {
    let Some(list) = p.subs.lines(0) else {
        ui.weak(if p.subs.on[0].is_some() { "Reading..." } else { "Switch subtitles on to list their lines." });
        return;
    };
    crate::arabic::field(ui, &mut u.subs.search, "Search the dialogue", f32::INFINITY, 14.0);
    let find = crate::subs::for_search(u.subs.search.trim());
    let hits: Vec<usize> = (0..list.len()).filter(|i| find.is_empty() || crate::subs::for_search(&list[*i].text).contains(&find)).collect();
    let (t, m) = (p.time(), p.subs.timing());
    let here = list.partition_point(|i| m.shown(i.start) <= t).saturating_sub(1);
    let row = 40.0;
    let mut area = egui::ScrollArea::vertical().auto_shrink(false);
    // Follow the film, unless the list is being read or searched.
    if find.is_empty() && !ui.rect_contains_pointer(ui.available_rect_before_wrap()) && p.playing() {
        area = area.vertical_scroll_offset((here as f32 * (row + ui.spacing().item_spacing.y) - 160.0).max(0.0));
    }
    let mut go = None;
    area.show_rows(ui, row, hits.len(), |ui, range| {
        for i in &hits[range] {
            let l = &list[*i];
            let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row), Sense::click());
            let now = *i == here && find.is_empty();
            if now || resp.hovered() {
                ui.painter().rect_filled(r, 4.0, if now { Color32::from_rgb(62, 40, 14) } else { Color32::from_gray(44) });
            }
            let draw = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
            draw.text(r.min + egui::vec2(6.0, 3.0), Align2::LEFT_TOP, clock_text(m.shown(l.start)), look::title(12.5), GRAY);
            let text = one_line(l);
            draw.text(r.min + egui::vec2(6.0, 18.0), Align2::LEFT_TOP, crate::lang::literal(&text), FontId::proportional(13.5), if now { accent() } else { Color32::from_gray(225) });
            if resp.on_hover_text(crate::lang::literal(&l.text)).clicked() {
                go = Some(m.shown(l.start));
            }
        }
    });
    if let Some(t) = go {
        p.seek(t.max(0.0));
    }
}

fn one_line(l: &SubItem) -> String {
    if l.text.is_empty() { "(picture)".into() } else { l.text.replace('\n', " ") }
}

/// Lines and speech sliding past a fixed playhead. Dragging the lines moves them, and the picture above follows.
pub fn strip(ui: &mut Ui, p: &mut Player, u: &mut UiState) {
    p.subs.want_speech();
    ui.spacing_mut().interact_size.y = 27.0; // labels level with the buttons
    if u.subs.span < 2.0 {
        u.subs.span = 12.0;
    }
    let m = p.subs.timing();
    let whole = ui.available_width();
    // What can be done with a click stands behind the steps where there is room, else below them.
    let long = ["Line starts now", "Match to speech", "Undo", "Zero", "Back 3 s"].map(|t| button_width(ui, t)).iter().sum::<f32>() + 60.0;
    let steps = ["-1", "-0.1", "-0.02", "+0.02", "+0.1", "+1"].map(|t| button_width(ui, t)).iter().sum::<f32>() + button_width(ui, "Subtitle timing") + 130.0;
    let one_row = steps + long < whole;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Subtitle timing").strong());
        for d in [-1.0, -0.1, -0.02] {
            if ui.button(format!("{d}")).on_hover_text("Earlier").clicked() {
                p.subs.drag(p.time(), d);
            }
        }
        let mut v = m.offset;
        if ui.add_enabled(p.subs.anchor.is_none(), egui::DragValue::new(&mut v).speed(0.01).fixed_decimals(2).suffix(" s")).on_hover_text("Minus: earlier. Plus: later. Drag, or click to type.").changed() {
            p.subs.set_timing(Timing { offset: v, ..m });
        }
        for d in [0.02, 0.1, 1.0] {
            if ui.button(format!("+{d}")).on_hover_text("Later").clicked() {
                p.subs.drag(p.time(), d);
            }
        }
        if one_row {
            ui.separator();
            actions(ui, p, u);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(look::ic(look::icon::CLOSE, 12.0)).on_hover_text("Close (Ctrl+D)").clicked() {
                u.subs.timing = false;
            }
        });
    });

    if !one_row {
        ui.horizontal_wrapped(|ui| actions(ui, p, u));
    }

    let (r, resp) = ui.allocate_exact_size(egui::vec2(whole, 112.0), Sense::click_and_drag());
    // Time runs from the left in every language.
    let keep = crate::mirror::Keep::begin(ui.ctx(), ui.layer_id(), r);
    let draw = ui.painter().with_clip_rect(r);
    draw.rect_filled(r, 6.0, Color32::from_gray(18));
    let (now, span) = (p.time(), u.subs.span);
    let scale = r.width() as f64 / span;
    let x = |t: f64| r.center().x + ((t - now) * scale) as f32;
    let at = |x: f32| now + (x - r.center().x) as f64 / scale;
    let wave = Rect::from_min_max(r.min, egui::pos2(r.max.x, r.min.y + 46.0));

    // Speech
    if let Some(s) = p.subs.speech.clone() {
        let around = s.level.iter().skip((at(r.min.x) / STEP).max(0.0) as usize).take((span / STEP) as usize);
        let (low, high) = around.fold((1.0f32, 0.0f32), |(a, b), v| (a.min(*v), b.max(*v)));
        let room = (high - low).max(0.12);
        for px in 0..(r.width() / 2.0) as usize {
            let sx = r.min.x + px as f32 * 2.0;
            let (i, j) = ((at(sx) / STEP) as i64, (at(sx + 2.0) / STEP) as i64);
            if i < 0 || i as usize >= s.level.len() {
                continue;
            }
            let v = s.level[i as usize..(j.max(i + 1) as usize).min(s.level.len())].iter().fold(0.0f32, |a, b| a.max(*b));
            let h = ((v - low) / room).clamp(0.03, 1.0) * 19.0;
            draw.vline(sx, wave.center().y - h..=wave.center().y + h, Stroke::new(1.4_f32, Color32::from_rgb(70, 110, 140)));
        }
    } else {
        draw.text(wave.center(), Align2::CENTER_CENTER, "Listening to the film...", FontId::proportional(13.0), GRAY);
    }
    let every = if span > 20.0 { 5.0 } else if span > 8.0 { 2.0 } else { 1.0 };
    let mut t = (at(r.min.x) / every).ceil() * every;
    while t < at(r.max.x) {
        if t >= 0.0 {
            draw.vline(x(t), r.y_range(), Stroke::new(1.0_f32, Color32::from_gray(38)));
            draw.text(egui::pos2(x(t) + 3.0, r.max.y - 1.0), Align2::LEFT_BOTTOM, clock_text(t), look::title(11.5), Color32::from_gray(150));
        }
        t += every;
    }

    // Lines, in two rows so that neighbours do not hide each other.
    let list = p.subs.lines(0);
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let mut under = None;
    if let Some(list) = &list {
        let first = list.partition_point(|l| m.shown(l.end) < at(r.min.x) - 10.0);
        for (i, l) in list.iter().enumerate().skip(first) {
            let (a, b) = (m.shown(l.start), m.shown(l.end));
            if a > at(r.max.x) {
                break;
            }
            let y = wave.max.y + 4.0 + (i % 2) as f32 * 24.0;
            let block = Rect::from_min_max(egui::pos2(x(a), y), egui::pos2(x(b).max(x(a) + 4.0), y + 21.0));
            let (live, picked) = (a <= now && now < b, u.subs.picked == Some(i));
            let fill = if live { look::deep(0.59) } else { Color32::from_rgb(52, 58, 66) };
            let edge = if picked { Stroke::new(2.0_f32, Color32::WHITE) } else if live { Stroke::new(1.0_f32, accent()) } else { Stroke::new(1.0_f32, Color32::from_gray(85)) };
            draw.rect(block, 4.0, fill, edge, egui::StrokeKind::Inside);
            draw.with_clip_rect(block.shrink2(egui::vec2(4.0, 0.0)).intersect(r)).text(block.left_center() + egui::vec2(6.0, 0.0), Align2::LEFT_CENTER, crate::lang::literal(&one_line(l)), FontId::proportional(12.5), Color32::WHITE);
            if pointer.is_some_and(|q| block.contains(q)) {
                under = Some(i);
            }
        }
    } else {
        let t = if p.subs.on[0].is_some() { "Reading the subtitles..." } else { "Switch subtitles on first (Subtitles menu)." };
        draw.text(egui::pos2(r.center().x, r.max.y - 34.0), Align2::CENTER_CENTER, t, FontId::proportional(13.0), GRAY);
    }
    if let Some(a) = p.subs.anchor {
        draw.vline(x(a), r.y_range(), Stroke::new(2.0_f32, GOOD));
        draw.text(egui::pos2(x(a) + 4.0, r.min.y + 2.0), Align2::LEFT_TOP, "fits here", FontId::proportional(11.0), GOOD);
    }
    draw.vline(r.center().x, r.y_range(), Stroke::new(2.0_f32, accent()));

    keep.end(ui.ctx(), r, true);

    // The upper half moves through the film, the lower half moves the subtitles.
    let on_wave = resp.interact_pointer_pos().is_some_and(|q| q.y < wave.max.y);
    let id = resp.id.with("wave");
    if resp.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, on_wave));
    }
    if resp.dragged() {
        let moved = resp.drag_delta().x as f64 / scale;
        if ui.data(|d| d.get_temp(id).unwrap_or(false)) {
            p.seek((now - moved).max(0.0));
        } else if moved != 0.0 {
            p.subs.drag(now, moved);
        }
    } else if resp.clicked() {
        u.subs.picked = if u.subs.picked == under { None } else { under };
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(if pointer.is_some_and(|q| q.y >= wave.max.y) { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::Grab });
        let wheel = ui.input(|i| i.raw_scroll_delta.y);
        if wheel != 0.0 {
            u.subs.span = (span * if wheel > 0.0 { 0.85 } else { 1.18 }).clamp(3.0, 60.0);
        }
    }

    ui.horizontal_wrapped(|ui| {
        if p.subs.drift.is_some() {
            drift_steps(ui, p, now);
            return;
        }
        if p.subs.series || p.subs.can_follow() {
            ui.label("Timing:");
            let before = p.subs.keep();
            let mut keep = before;
            let choices: &[&str] = if p.subs.series { &["Automatic", "Mine, all episodes", "Mine, this episode"] } else { &["Automatic", "Mine"] };
            let wide = choices.iter().map(|t| button_width(ui, t)).sum();
            room(ui, wide);
            egui::Frame::new().fill(Color32::from_gray(44)).corner_radius(5).show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if p.subs.can_follow() {
                ui.selectable_value(&mut keep, Keep::Speech, "Automatic").on_hover_text("The player listens and times every episode by itself.");
            }
            ui.selectable_value(&mut keep, Keep::Series, if p.subs.series { "Mine, all episodes" } else { "Mine" }).on_hover_text("The timing you set. Every episode opens with it and nothing changes it.");
            if p.subs.series {
                ui.selectable_value(&mut keep, Keep::Episode, "Mine, this episode").on_hover_text("For an episode that differs. What you change now leaves the other episodes alone.");
            }
            });
            if keep != before {
                p.subs.set_keep(keep);
            }
            let (text, color) = match p.subs.spoken() {
                _ if p.subs.on[0].is_none() => ("", GRAY),
                _ if p.subs.keep() != Keep::Speech => ("saved", GOOD),
                Some(true) => ("matched to the speech", GOOD),
                Some(false) => ("the speech is unclear here, please check", GRAY),
                None => ("listening...", GRAY),
            };
            if !text.is_empty() {
                let wide = look::width(ui, text, FontId::proportional(12.0));
                room(ui, wide);
                ui.add(egui::Label::new(RichText::new(text).color(color).small()).extend());
            }
        } else {
            remembered(ui, p);
        }
        let wide = button_width(ui, "Gets worse over time? Fix it...") + 14.0;
        if room(ui, wide) {
            ui.add_space(14.0);
        }
        let tip = "For subtitles that fit at the start but are seconds off by the end. Two steps correct everything in between.";
        if ui.add_enabled(list.is_some(), egui::Button::new("Gets worse over time? Fix it...")).on_hover_text(tip).clicked() {
            p.subs.drift = Some(m);
        }
        let speed = |ui: &mut Ui| {
            if (m.scale - 1.0).abs() > 1e-6 {
                ui.label(RichText::new(format!("speed {:.2}%", m.scale * 100.0)).color(GRAY).small()).on_hover_text("The subtitles run at another speed than their file, to correct drift. Zero removes it.");
            }
        };
        if ui.available_size_before_wrap().x < look::width(ui, "drag the lines, scroll to zoom", FontId::proportional(12.0)) + 110.0 {
            return speed(ui);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            speed(ui);
            ui.label(RichText::new("drag the lines, scroll to zoom").color(GRAY).small());
        });
    });
}

/// Goes on in another row where there is no room for what comes next. Texts are not broken for that: in Arabic a line
/// that begins in the middle of a row would not find its place. Returns whether it stays in this one.
fn room(ui: &mut Ui, wide: f32) -> bool {
    let stays = ui.available_size_before_wrap().x >= wide;
    if !stays {
        ui.end_row();
    }
    stays
}

/// How much room a button with this text takes in a row.
fn button_width(ui: &Ui, text: &str) -> f32 {
    look::width(ui, text, egui::TextStyle::Button.resolve(ui.style())) + 2.0 * ui.spacing().button_padding.x + ui.spacing().item_spacing.x
}

/// What can be done to the timing with a click.
fn actions(ui: &mut Ui, p: &mut Player, u: &UiState) {
    if ui.button("Line starts now").on_hover_text("Press at the moment you hear the picked line, or the nearest one.").clicked() {
        starts_now(p, u);
    }
    if ui.button("Match to speech").on_hover_text("Finds the timing from the sound that is playing. After that every episode is timed by itself again.").clicked() {
        p.subs.match_speech();
    }
    if p.subs.busy() {
        ui.spinner();
    }
    if ui.add_enabled(p.subs.can_undo(), egui::Button::new("Undo")).clicked() {
        p.subs.undo();
    }
    if ui.button("Zero").clicked() {
        p.subs.set_timing(Timing::default());
    }
    if ui.button("Back 3 s").on_hover_text("Hear the last seconds again").clicked() {
        let t = p.time();
        p.seek((t - 3.0).max(0.0));
    }
}

/// Correcting subtitles that drift: fit the start, then the end.
fn drift_steps(ui: &mut Ui, p: &mut Player, now: f64) {
    let go = |p: &mut Player, t: f64| {
        let t = p.subs.line_start(t, true).unwrap_or(t);
        p.seek((t - 1.0).max(0.0));
    };
    let step = |ui: &mut Ui, n: &str, text: &str| {
        ui.add(egui::Label::new(RichText::new(n).strong().color(accent())).extend());
        let wide = look::width(ui, text, egui::TextStyle::Body.resolve(ui.style()));
        room(ui, wide);
        ui.add(egui::Label::new(text).extend());
    };
    let main = |t: &str| egui::Button::new(RichText::new(t).color(Color32::BLACK)).fill(accent());
    match p.subs.anchor {
        None => {
            step(ui, "Step 1 of 2", "Near the start, drag the line until it fits the voice.");
            let wide = button_width(ui, "Go to the start") + button_width(ui, "It fits here") + button_width(ui, "Cancel");
            room(ui, wide);
            if ui.button("Go to the start").clicked() {
                go(p, 0.0);
            }
            if ui.add(main("It fits here")).clicked() {
                p.subs.anchor = Some(now);
            }
        }
        Some(a) if (now - a).abs() < 60.0 => {
            step(ui, "Step 2 of 2", "The start is fixed. Now go to a scene near the end.");
            let wide = button_width(ui, "Go near the end") + button_width(ui, "Cancel");
            room(ui, wide);
            if ui.add(main("Go near the end")).clicked() {
                go(p, p.duration() * 0.85);
            }
        }
        Some(_) => {
            step(ui, "Step 2 of 2", "Drag the line until it fits the voice here too.");
            let wide = button_width(ui, "Done") + button_width(ui, "Cancel");
            room(ui, wide);
            if ui.add(main("Done")).clicked() {
                let changed = p.subs.end_drift(true);
                p.say(if changed { "Corrected from start to end, and saved" } else { "Nothing was changed" });
            }
        }
    }
    if ui.button("Cancel").on_hover_text("Returns to the timing from before").clicked() {
        p.subs.end_drift(false);
    }
}

fn starts_now(p: &mut Player, u: &UiState) {
    let Some(list) = p.subs.lines(0) else { return };
    let (t, m) = (p.time(), p.subs.timing());
    let near = || (0..list.len()).min_by(|a, b| (m.shown(list[*a].start) - t).abs().total_cmp(&(m.shown(list[*b].start) - t).abs()));
    if let Some(i) = u.subs.picked.filter(|i| *i < list.len()).or_else(near) {
        let at = m.shown(list[i].start);
        p.subs.drag(at, t - at);
    }
}
