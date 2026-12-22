//! Tells of a new version on the start page. Asks GitHub once a day for the number of the newest one, sends nothing
//! about the user or the computer, and downloads nothing.
use crate::look::{self, TEXT};
use crate::settings::Settings;
use egui::{Align2, RichText};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ASK: &str = "https://api.github.com/repos/Donatello-dev1/rust-video-player/releases/latest";
const PAGE: &str = "https://github.com/Donatello-dev1/rust-video-player/releases/latest";
const DAY: u64 = 24 * 3600;

type Answer = Option<String>;

#[derive(Default)]
pub struct Update {
    /// Being asked, with the answer once it is there.
    asking: Option<Arc<Mutex<Option<Answer>>>>,
    tried: Option<Instant>,
}

/// "v1.2.3" as numbers. Anything else is no version.
fn number(t: &str) -> Option<[u32; 3]> {
    let mut n = [0; 3];
    let parts: Vec<&str> = t.trim().trim_start_matches('v').split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    for (n, p) in n.iter_mut().zip(parts) {
        *n = p.parse().ok()?;
    }
    Some(n)
}

/// The version to tell of: newer than this one, and not the one the user has already waved away.
fn news(s: &Settings) -> Option<String> {
    let n = number(&s.update_newest)?;
    (s.updates && n > number(env!("CARGO_PKG_VERSION"))? && number(&s.update_told).is_none_or(|t| n > t)).then(|| format!("{}.{}.{}", n[0], n[1], n[2]))
}

fn ask() -> Answer {
    let url = crate::online::SERVER.get().map_or(ASK.to_string(), |s| format!("{s}/latest"));
    let (status, body) = crate::online::get(&url).ok()?;
    let v: serde_json::Value = (status == 200).then(|| serde_json::from_slice(&body).ok())??;
    // Kept as numbers only, so that nothing else from the answer can reach the screen.
    number(v["tag_name"].as_str()?).map(|n| format!("{}.{}.{}", n[0], n[1], n[2]))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Update {
    /// An answer has come in that nobody has seen yet.
    pub fn ready(&self) -> bool {
        self.asking.as_ref().is_some_and(|a| a.lock().unwrap().is_some())
    }

    /// Takes in the answer. Called with every frame, whatever is on screen, or the window would never come to rest.
    pub fn take_in(&mut self, s: &mut Settings) {
        let answer = self.asking.as_ref().and_then(|a| a.lock().unwrap().take());
        if let Some(a) = answer {
            self.asking = None;
            if let Some(v) = a {
                (s.update_newest, s.update_asked) = (v, now());
            }
        }
    }

    fn step(&mut self, s: &mut Settings, may_ask: bool) {
        // A clock that was set back must not silence it for years. After a failure it waits an hour.
        let due = now().abs_diff(s.update_asked) >= DAY && self.tried.is_none_or(|t| t.elapsed() > Duration::from_secs(3600));
        if s.updates && may_ask && due && self.asking.is_none() {
            self.tried = Some(Instant::now());
            let a: Arc<Mutex<Option<Answer>>> = Default::default();
            self.asking = Some(a.clone());
            std::thread::spawn(move || {
                let r = ask();
                *a.lock().unwrap() = Some(r);
            });
        }
    }
}

/// The small bar at the bottom of the start page. `free`: nothing else is shown there. `may_ask`: this is no test.
pub fn show(ctx: &egui::Context, s: &mut Settings, u: &mut Update, free: bool, may_ask: bool) {
    u.step(s, may_ask || crate::online::SERVER.get().is_some());
    let Some(v) = news(s).filter(|_| free) else { return };
    let at = ctx.content_rect().center_bottom() - egui::vec2(0.0, 28.0);
    let (mut look_at, mut no) = (false, false);
    egui::Area::new("new version".into()).order(egui::Order::Middle).pivot(Align2::CENTER_BOTTOM).fixed_pos(at).show(ctx, |ui| {
        egui::Frame::new().fill(look::RAISED).corner_radius(12.0).inner_margin(egui::Margin { left: 18, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(egui::vec2(60.0, 36.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("Version {v} is out")).size(15.0).color(TEXT));
                ui.add_space(6.0);
                look_at = look::quiet(ui, "", "See what is new", 36.0).on_hover_text("Opens the page of the player in your browser").clicked();
                no = look::quiet(ui, "", "Not now", 36.0).clicked();
            });
        });
    });
    if look_at {
        ctx.open_url(egui::OpenUrl::new_tab(PAGE));
    }
    if look_at || no {
        s.update_told = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_only_of_newer_versions_and_once() {
        assert_eq!(number("v1.2.3"), Some([1, 2, 3]));
        assert_eq!(number("0.10"), Some([0, 10, 0]));
        for t in ["", "v", "1.2.3.4", "1.x", "<b>9</b>", "-1.0"] {
            assert_eq!(number(t), None, "{t}");
        }
        let mut s = Settings::default();
        assert_eq!(news(&s), None);
        s.update_newest = env!("CARGO_PKG_VERSION").into();
        assert_eq!(news(&s), None, "this very version");
        s.update_newest = "99.10.0".into();
        assert_eq!(news(&s).as_deref(), Some("99.10.0"));
        s.update_told = "99.9.0".into();
        assert!(news(&s).is_some(), "a later one than the one waved away");
        s.update_told = "99.10.0".into();
        assert_eq!(news(&s), None);
        s.update_told.clear();
        s.updates = false;
        assert_eq!(news(&s), None);
    }

    /// Needs the internet: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn github_answers() {
        assert!(number(&ask().expect("an answer")).is_some());
    }

    #[test]
    fn an_answer_is_taken_in_during_a_film() {
        let (mut u, mut s) = (Update::default(), Settings::default());
        u.asking = Some(Arc::new(Mutex::new(Some(Some("99.0.0".into())))));
        assert!(u.ready());
        u.take_in(&mut s);
        assert!(!u.ready() && s.update_newest == "99.0.0" && s.update_asked > 0);
        u.asking = Some(Arc::new(Mutex::new(Some(None))));
        u.take_in(&mut s);
        assert!(!u.ready() && s.update_newest == "99.0.0", "no answer changes nothing");
    }

    #[test]
    fn switched_off_it_asks_nobody() {
        let (mut u, mut s) = (Update::default(), Settings { updates: false, ..Default::default() });
        u.step(&mut s, true);
        assert!(u.asking.is_none());
        s.updates = true;
        u.step(&mut s, false);
        assert!(u.asking.is_none(), "nor in a test");
    }
}
