//! The box of features: what can be switched on and off, on one page. Every switch is in its usual place as well.
use crate::app::UiState;
use crate::couch::{MOTIONS, UPSCALERS};
use crate::hotkeys::{self, Cmd, Combo};
use crate::look::{self, icon, DIM, TEXT};
use crate::player::Player;
use crate::settings::Settings;
use egui::{Align, Color32, FontId, Frame, Layout, Margin, RichText, Sense, Ui};

/// The sign on the buttons that open it.
pub const SIGN: &str = "\u{e71d}";
const HIGH: f32 = 33.0;

/// One line: the whole of it can be clicked, and what it does is said when the mouse rests on it.
fn row(ui: &mut Ui, usable: bool, name: &str, about: &str, v: &mut bool) {
    ui.add_enabled_ui(usable, |ui| {
        let (r, mut resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HIGH), Sense::click());
        if resp.clicked() {
            *v = !*v;
            resp.mark_changed();
        }
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, usable, *v, name));
        if let Some(c) = look::under(ui, &resp).filter(|_| usable) {
            ui.painter().rect_filled(r, 7.0, c);
        }
        let mut job = egui::text::LayoutJob::simple_singleline(name.into(), FontId::proportional(14.5), if usable { TEXT } else { Color32::from_gray(110) });
        job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 66.0);
        let g = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().galley(egui::pos2(r.min.x + 8.0, r.center().y - g.size().y / 2.0), g, TEXT);
        let at = egui::Rect::from_center_size(egui::pos2(r.max.x - 29.0, r.center().y), egui::vec2(42.0, 23.0));
        crate::prefs::paint_switch(ui, at, resp.id, *v, false);
        look::focus(ui, &resp, 7.0);
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !about.is_empty() {
            resp.on_hover_text(about);
        }
    });
}

/// A choice among several.
fn pick<T: PartialEq + Copy>(ui: &mut Ui, name: &str, v: &mut T, all: &[(T, &str)]) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), HIGH), Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(name).size(14.5).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            let wide = (ui.available_width() - 14.0).min(176.0);
            let now = all.iter().find(|x| x.0 == *v).map_or("", |x| x.1);
            egui::ComboBox::from_id_salt(name).width(wide).truncate().selected_text(now).show_ui(ui, |ui| {
                for (x, t) in all {
                    ui.selectable_value(v, *x, *t);
                }
            });
        });
    });
}

const GROUPS: [(&str, usize); 9] = [("Start page", 4), ("Series", 5), ("Controller", 3), ("Picture", 6), ("Playback", 7), ("Sound", 3), ("Subtitles", 8), ("Window", 7), ("Extras", 3)];

fn group(ui: &mut Ui, n: usize, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    match n {
        0 => {
            row(ui, true, "Large scene of the last film", "Where you stopped, with the button to go on", &mut s.hero);
            row(ui, true, "Moving previews", "Cards grow and play scenes you have already seen", &mut s.previews);
            row(ui, true, "Library", "All series and films of your folders", &mut s.show_library);
            row(ui, true, "Button for this box", "Beside the settings. Without it the box is in the Tools menu.", &mut s.box_button);
        }
        1 => {
            row(ui, true, "Suggest the next episode", "Near the end of an episode", &mut s.suggest_next);
            row(ui, s.suggest_next, "Start it by itself", "When this one ends, unless you say no", &mut s.auto_next);
            row(ui, true, "Offer to skip the intro", "Found by comparing the sound of two episodes", &mut s.skip_intro);
            row(ui, s.skip_intro, "Skip it without asking", "", &mut s.auto_skip);
            row(ui, true, "Remember what I watch", "To go on where you stopped. Kept only on this computer.", &mut s.remember);
        }
        2 => {
            row(ui, true, "Use a controller", "Xbox controller", &mut s.pad);
            row(ui, s.pad, "Vibration", "Small ticks while moving and at chapters", &mut s.pad_rumble);
            row(ui, s.pad, "Show what the buttons do", "In the bar at the bottom", &mut s.pad_hints);
        }
        3 => {
            pick(ui, "Upscaling", &mut s.upscaler, &UPSCALERS);
            pick(ui, "Frame generation", &mut s.framegen, &MOTIONS);
            row(ui, true, "Picture settings for each series", "Every series, and all films together, keep the settings made while they play.", &mut s.own_picture);
            let mut on = u.split > 0.0;
            row(ui, p.media.is_some(), "Compare with the original", "", &mut on);
            if on != (u.split > 0.0) {
                u.split = if on { 0.5 } else { 0.0 };
            }
            row(ui, true, "Automatic deinterlacing", "Removes comb lines from interlaced TV and DVD recordings.", &mut s.deinterlace);
            row(ui, true, "HDR on HDR screens", "HDR films keep their full brightness and colours when the screen shows HDR.", &mut s.hdr_out);
        }
        4 => {
            row(ui, true, "Pictures above the time bar", "Shows a moment before you go there", &mut s.thumbnails);
            row(ui, true, "Chapter marks on the time bar", "Small lines where chapters begin", &mut s.chapter_marks);
            row(ui, true, "Show the title when paused", "Series, episode and time left after a few seconds", &mut s.pause_title);
            row(ui, true, "Statistics over the picture", "Frame rate, decoding and skipped frames", &mut s.show_stats);
            row(ui, true, "One button for episodes and the playlist", "During a series it shows its episodes; otherwise the files you opened.", &mut s.one_list);
            row(ui, true, "Cut out clips", "Saves a part of the film as a video to send to others", &mut s.clips);
            row(ui, true, "Sleep timer", "The film pauses by itself after a while, or ends with the episode", &mut s.sleep_timer);
        }
        5 => {
            pick(ui, "Surround sound", &mut s.surround, &crate::ui::SURROUND);
            row(ui, true, "Volume levelling", "Balances quiet dialogue and loud scenes", &mut s.normalize);
            row(ui, true, "Equaliser", "Ten bands, with presets", &mut s.eq_on);
        }
        6 => {
            let mut g = p.subs.general();
            let old = g.clone();
            row(ui, true, "Automatic subtitles", "From next to the film, inside it, the desktop and the downloads", &mut g.auto);
            row(ui, g.auto, "Look inside zip files", "Also rar and 7z", &mut g.options.archives);
            row(ui, g.auto, "Films and special episodes", "Not only numbered episodes", &mut g.options.extras);
            row(ui, true, "Find subtitles online", "A button that searches OpenSubtitles.com. It needs your own free account.", &mut s.online_subs);
            row(ui, g.auto, "Time them by the speech", "Every episode on its own", &mut g.options.check);
            row(ui, true, "Signs and effects", "Text that moves, turns, fades or is drawn", &mut s.sub_effects);
            row(ui, true, "Use the file's own styling", "Fonts and colours set by the subtitle itself", &mut g.style.file_style);
            row(ui, true, "Hide [sounds] and speaker names", "", &mut g.style.hide_sounds);
            if g != old {
                p.subs.set_general(g);
            }
            u.sub_effects = s.sub_effects;
        }
        7 => {
            // The spots need a line of their own: beside the name there is no room for them.
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), HIGH - 6.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("Interface colour").size(14.5).color(TEXT)).on_hover_text("Of buttons, progress and what is chosen. Orange is the player's own.");
            });
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                look::swatches(ui, &mut s.accent);
            });
            row(ui, true, "Start films in full screen", "", &mut s.start_full);
            row(ui, true, "Pause when minimised", "Goes on when the window is back", &mut s.pause_minimized);
            row(ui, true, "Open everything in this window", "Files opened from a folder go to the player that is already open", &mut s.one_window);
            row(ui, true, "Stay ready after closing", "The closed window opens again at once. Quit always ends the player.", &mut s.keep_ready);
            row(ui, true, "Tell me about new versions", "Asks GitHub once a day for the newest version. Nothing is downloaded by itself.", &mut s.updates);
        }
        _ => {
            row(ui, true, "DVD and Blu-ray", "Discs, their folders and ISO files. In the menu Tools > Extras.", &mut s.discs);
            row(ui, true, "Record streams", "Keeps a stream from the network as a file. In the menu Tools > Extras.", &mut s.record);
            row(ui, true, "Play on the TV", "For Chromecast and Google TV. In the menu Tools > Extras.", &mut s.tv);
        }
    }
}

/// Which groups stand in which column, so that the columns end at about the same height.
fn share(columns: usize) -> Vec<Vec<usize>> {
    if columns == 3 {
        return vec![vec![0, 1, 2], vec![3, 4, 5], vec![6, 7, 8]];
    }
    let mut all = vec![(0, vec![]); columns];
    for (i, g) in GROUPS.iter().enumerate() {
        let least = (0..columns).min_by_key(|c| all[*c].0).unwrap_or(0);
        all[least].0 += g.1 + 2;
        all[least].1.push(i);
    }
    all.into_iter().map(|x| x.1).collect()
}

pub fn window(ctx: &egui::Context, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    if !u.prefs.features {
        return;
    }
    let screen = ctx.content_rect().size();
    let wide = (screen.x - 40.0).min(1120.0) - 44.0;
    let columns = if wide > 900.0 { 3 } else if wide > 600.0 { 2 } else { 1 };
    // The key that opened it closes it too.
    let mut close = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } if hotkeys::find(s, &Combo::of(*key, modifiers)) == Some(Cmd::Features))));
    let mut all = false;
    let frame = Frame::new().fill(look::SURFACE).corner_radius(14.0).stroke(egui::Stroke::new(1.0_f32, look::LINE)).inner_margin(Margin::symmetric(22, 18));
    let m = egui::Modal::new(egui::Id::new("features")).frame(frame).show(ctx, |ui| {
        ui.set_width(wide);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("Features").font(look::title(25.0)).color(TEXT));
                ui.label(RichText::new("Every switch on one page. Changes take effect at once.").size(13.5).color(DIM));
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                close |= look::quiet(ui, icon::CLOSE, "", 36.0).on_hover_text("Close").clicked();
                all = look::quiet(ui, icon::SETTINGS, "All preferences", 36.0).clicked();
            });
        });
        ui.add_space(10.0);
        egui::ScrollArea::vertical().max_height((screen.y - 150.0).max(120.0)).min_scrolled_height((screen.y - 150.0).max(120.0)).auto_shrink([false, true]).show(ui, |ui| {
            let gap = 14.0;
            let each = (ui.available_width() - gap * (columns - 1) as f32 - if columns < 3 { 10.0 } else { 0.0 }) / columns as f32;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for list in share(columns) {
                    ui.allocate_ui_with_layout(egui::vec2(each, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(each);
                        ui.spacing_mut().item_spacing.y = 10.0;
                        for n in list {
                            Frame::new().fill(Color32::from_gray(34)).corner_radius(10.0).inner_margin(Margin { left: 8, right: 4, top: 9, bottom: 6 }).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(GROUPS[n].0).font(look::semi(15.0)).color(look::accent()));
                                });
                                ui.add_space(4.0);
                                group(ui, n, p, s, u);
                            });
                        }
                    });
                }
            });
            crate::couch::follow(ui, u);
        });
    });
    if all {
        u.prefs.features = false;
        u.prefs.show(None, p, s);
    } else if close || m.should_close() {
        u.prefs.features = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_has_one_place() {
        for n in 1..=3 {
            let mut all: Vec<usize> = share(n).concat();
            all.sort();
            assert_eq!(all, (0..GROUPS.len()).collect::<Vec<_>>(), "{n} columns");
        }
    }
}
