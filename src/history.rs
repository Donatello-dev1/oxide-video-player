//! What was watched and how far, so a film continues where it stopped. Kept only on this computer.
use crate::episodes;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Seen {
    pub path: String,
    pub time: f64,
    pub duration: f64,
    /// Unix seconds.
    pub at: u64,
}

impl Seen {
    /// Close enough to the end that only credits remain.
    pub fn done(&self) -> bool {
        self.time >= self.duration - (self.duration * 0.05).clamp(20.0, 300.0)
    }
    pub fn fraction(&self) -> f32 {
        (self.time / self.duration.max(1.0)).clamp(0.0, 1.0) as f32
    }
}

pub struct History {
    /// Newest first.
    seen: Vec<Seen>,
    folder: Option<PathBuf>,
    /// What was last marked as watched, and what was known of it before, to take that back.
    before: Option<(Vec<String>, Vec<Seen>)>,
    /// What was just taken off the list, its name, and when; for a moment it can come back.
    gone: Option<(Vec<Seen>, String, std::time::Instant)>,
    /// Changes with every edit.
    pub revision: u64,
}

const LIMIT: usize = 2000;
/// Anything left earlier than this counts as not started.
const STARTED: f64 = 30.0;
/// How long something taken off the list can be brought back.
const UNDO: Duration = Duration::from_secs(10);

impl History {
    /// `folder` is where the list and the pictures live; without one nothing is written.
    pub fn load(folder: Option<PathBuf>) -> Self {
        let seen = folder.as_ref().and_then(|f| crate::store::read(&f.join("history.json")));
        Self { seen: seen.unwrap_or_default(), folder, before: None, gone: None, revision: 1 }
    }

    pub fn default_folder() -> Option<PathBuf> {
        crate::name::data()
    }

    fn save(&mut self) {
        self.revision += 1;
        let Some(f) = &self.folder else { return };
        crate::store::write(&f.join("history.json"), &self.seen);
    }

    pub fn get(&self, path: &str) -> Option<&Seen> {
        self.seen.iter().find(|s| s.path == path)
    }

    pub fn note(&mut self, path: &str, time: f64, duration: f64) {
        let at = self.seen.iter().position(|s| s.path == path);
        if at.is_none() && time < STARTED {
            return; // opened by mistake or just sampled
        }
        if let Some(i) = at {
            self.seen.remove(i);
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.seen.insert(0, Seen { path: path.into(), time, duration, at: now });
        for old in self.seen.split_off(self.seen.len().min(LIMIT)) {
            self.drop_picture(&old.path);
        }
        self.save();
    }

    /// Notes files as watched, or as not watched, without playing them. `paths` are in the order of the episodes.
    pub fn mark(&mut self, paths: &[String], watched: bool) {
        let (old, mut kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.seen).into_iter().partition(|s| paths.contains(&s.path));
        let undo = self.before.take().filter(|b| !watched && b.0 == paths);
        if let Some((_, was)) = undo {
            kept.extend(was);
            kept.sort_by_key(|s| std::cmp::Reverse(s.at));
        } else if watched {
            // What was really watched stays the newest, so that watching goes on from there.
            for p in paths.iter().rev() {
                let was = old.iter().find(|s| s.path == *p);
                let duration = was.map_or(1.0, |s| s.duration);
                let at = was.map_or(0, |s| s.at);
                let i = kept.partition_point(|s| s.at >= at);
                kept.insert(i, Seen { path: p.clone(), time: duration, duration, at });
            }
            self.before = Some((paths.to_vec(), old));
        } else {
            old.iter().for_each(|s| self.drop_picture(&s.path));
        }
        self.seen = kept;
        self.seen.truncate(LIMIT);
        self.save();
        if !watched {
            self.renew_copy();
        }
    }

    /// What was taken off the list should not live on in its copy.
    fn renew_copy(&self) {
        if let Some(f) = &self.folder {
            crate::store::renew_copy(&f.join("history.json"));
        }
    }

    /// Where to continue, when there is something left to see.
    pub fn resume_at(&self, path: &str) -> Option<f64> {
        self.get(path).filter(|s| s.time >= STARTED && !s.done()).map(|s| s.time)
    }

    /// Removes a film, or every episode of a series, from the list.
    pub fn forget(&mut self, key: &str) {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.seen).into_iter().partition(|s| group(Path::new(&s.path)).0 == key);
        self.seen = kept;
        self.let_go(Duration::ZERO);
        let name = gone.first().map(|s| group(Path::new(&s.path)).1).unwrap_or_default();
        self.gone = Some((gone, name, std::time::Instant::now()));
        self.save();
        self.renew_copy();
    }

    /// The name of what was taken off the list a moment ago.
    /// With the seconds since then and those that are left.
    pub fn forgotten(&mut self) -> Option<(String, f32, f32)> {
        self.let_go(UNDO);
        let g = self.gone.as_ref()?;
        let t = g.2.elapsed();
        Some((g.1.clone(), t.as_secs_f32(), UNDO.saturating_sub(t).as_secs_f32()))
    }

    /// Lets the time stand still while someone is about to decide.
    pub fn wait(&mut self, t: f32) {
        if let Some(g) = &mut self.gone {
            g.2 += Duration::from_secs_f32(t);
        }
    }

    /// Puts it back where it was.
    pub fn bring_back(&mut self) {
        let Some((old, ..)) = self.gone.take() else { return };
        let known: Vec<Seen> = old.into_iter().filter(|s| self.get(&s.path).is_none()).collect();
        self.seen.extend(known);
        self.seen.sort_by_key(|s| std::cmp::Reverse(s.at));
        self.save();
    }

    /// Its pictures go once it cannot come back any more.
    fn let_go(&mut self, after: Duration) {
        if let Some((old, ..)) = self.gone.take_if(|g| g.2.elapsed() >= after) {
            old.iter().filter(|s| self.get(&s.path).is_none()).for_each(|s| self.drop_picture(&s.path));
        }
    }

    pub fn clear(&mut self) {
        for s in std::mem::take(&mut self.seen) {
            self.drop_picture(&s.path);
        }
        self.save();
        if let Some(f) = &self.folder {
            crate::store::forget_copy(&f.join("history.json"));
        }
    }

    pub fn picture(&self, path: &str) -> Option<PathBuf> {
        let h = path.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        Some(self.folder.as_ref()?.join("pictures").join(format!("{h:016x}.png")))
    }

    fn drop_picture(&self, path: &str) {
        if let Some(p) = self.picture(path) {
            let _ = std::fs::remove_file(p);
        }
    }

    pub fn folder(&self) -> Option<PathBuf> {
        self.folder.clone()
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.clone()
    }
}

/// One entry of "Continue watching".
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub key: String,
    pub title: String,
    pub detail: String,
    /// What a click opens.
    pub play: String,
    /// Whose picture to show.
    pub last: String,
    pub progress: f32,
    pub series: bool,
    /// How far `last` was watched, and its length.
    pub seen: (f64, f64),
}

/// Identity and display name of the film or series a file belongs to.
pub fn group(p: &Path) -> (String, String) {
    episodes::show(p).unwrap_or_else(|| {
        let key = p.to_string_lossy().into_owned();
        let name = crate::library::own_name(&key).unwrap_or_else(|| p.file_stem().map(|s| film_name(&s.to_string_lossy())).unwrap_or_default());
        (key, name)
    })
}

/// "Inception.2010.1080p.BluRay.x265-GROUP" is "Inception 2010".
pub fn film_name(stem: &str) -> String {
    const TAGS: [&str; 22] = [
        "480p", "576p", "720p", "1080p", "1080i", "2160p", "4k", "uhd", "bluray", "blu-ray", "bdrip", "brrip", "web", "web-dl", "webrip", "hdtv", "dvdrip", "x264", "x265", "h264", "h265", "hevc",
    ];
    let stem = stem.split("?title=").next().unwrap_or(stem);
    let text = stem.replace(['.', '_'], " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let end = words.iter().position(|w| TAGS.contains(&w.trim_matches(['[', ']', '(', ')']).to_lowercase().as_str())).filter(|i| *i > 0).unwrap_or(words.len());
    words[..end].join(" ")
}

pub fn left(s: &Seen) -> String {
    let m = ((s.duration - s.time) / 60.0).ceil().max(1.0) as u32;
    if m >= 60 { format!("{} h {} min left", m / 60, m % 60) } else { format!("{m} min left") }
}

/// Reads folders, so call it away from the interface thread.
pub fn cards(seen: &[Seen], max: usize) -> Vec<Card> {
    let mut out: Vec<Card> = vec![];
    let mut known = std::collections::HashSet::new();
    for s in seen {
        if out.len() >= max {
            break;
        }
        let path = Path::new(&s.path);
        let (key, title) = group(path);
        if !known.insert(key.clone()) {
            continue;
        }
        let episode = episodes::of(path);
        let mut card = Card { key, title, detail: left(s), play: s.path.clone(), last: s.path.clone(), progress: s.fraction(), series: episode.is_some(), seen: (s.time, s.duration) };
        if s.done() {
            // Nothing left of this one: offer what follows, or drop it from the list.
            let done = |p: &Path| seen.iter().any(|x| Path::new(&x.path) == p && x.done());
            let list = episodes::all(path);
            let after = list.iter().position(|x| x.0 == path).map_or(0, |i| i + 1);
            let Some((next, e)) = list.into_iter().skip(after).find(|x| !done(&x.0)) else { continue };
            card.play = next.to_string_lossy().into_owned();
            let begun = seen.iter().find(|x| x.path == card.play && !x.done());
            card.progress = begun.map_or(0.0, |x| x.fraction());
            card.detail = begun.map_or(format!("Next: {}", e.label()), |x| format!("{}, {}", e.label(), left(x)));
        } else if !crate::disc::file(path).0.exists() {
            continue; // moved, deleted, or on a drive that is not connected
        } else if let Some(e) = episode {
            card.detail = format!("{}, {}", e.label(), left(s));
        }
        out.push(card);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rust-video-player-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn remembers_and_continues() {
        let d = temp("history");
        let mut h = History::load(Some(d.clone()));
        h.note("a.mkv", 10.0, 3000.0);
        assert!(h.get("a.mkv").is_none(), "a glance is not watching");
        h.note("a.mkv", 700.0, 3000.0);
        h.note("b.mkv", 2950.0, 3000.0);
        let mut h = History::load(Some(d.clone()));
        assert_eq!(h.resume_at("a.mkv"), Some(700.0));
        assert_eq!(h.resume_at("b.mkv"), None, "finished films start over");
        assert_eq!(h.seen()[0].path, "b.mkv");
        h.note("a.mkv", 5.0, 3000.0);
        assert_eq!(h.resume_at("a.mkv"), None, "restarted from the beginning");
        // Half a list, as after the power went: the one from the last start stands in.
        std::fs::write(d.join("history.json"), b"[{\"path\": \"a.m").unwrap();
        assert_eq!(History::load(Some(d.clone())).seen().len(), 2);
        h.forget(&group(Path::new("a.mkv")).0);
        let copy = std::fs::read_to_string(d.join("history.bak")).unwrap();
        assert!(!copy.contains("a.mkv") && copy.contains("b.mkv"), "what was taken off is not in the copy either");
        h.bring_back();
        assert!(h.get("a.mkv").is_some());
        h.clear();
        assert!(History::load(Some(d.clone())).seen().is_empty());
        std::fs::write(d.join("history.json"), b"").unwrap();
        assert!(History::load(Some(d.clone())).seen().is_empty(), "what was cleared does not come back");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn marking_leaves_the_place_alone() {
        let d = temp("marks");
        let f: Vec<String> = (1..=5).map(|i| { let p = d.join(format!("Murk.S01E0{i}.mkv")); std::fs::write(&p, b"").unwrap(); p.to_string_lossy().into_owned() }).collect();
        let mut h = History::load(None);
        h.mark(&f[..2], true);
        assert_eq!(cards(&h.seen(), 9)[0].play, f[2], "goes on after what is marked");
        h.note(&f[3], 500.0, 3000.0);
        h.mark(&f[..3], true);
        assert_eq!((cards(&h.seen(), 9)[0].play.as_str(), h.resume_at(&f[3])), (f[3].as_str(), Some(500.0)));
        h.mark(&f[..4], true);
        assert_eq!(cards(&h.seen(), 9)[0].play, f[4]);
        let was = h.seen();
        h.mark(&f, true);
        h.mark(&f, false);
        assert_eq!(h.seen(), was, "pressed by mistake and taken back");
        h.mark(&f, false);
        assert!(h.seen().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn film_names_lose_their_release_tags() {
        assert_eq!(film_name("Inception.2010.1080p.BluRay.x265-GROUP"), "Inception 2010");
        assert_eq!(film_name("My holiday_video"), "My holiday video");
        assert_eq!(film_name("1080p"), "1080p");
    }

    #[test]
    fn one_card_per_series_pointing_at_what_comes_next() {
        let d = temp("cards");
        let put = |n: &str| {
            std::fs::write(d.join(n), b"").unwrap();
            d.join(n).to_string_lossy().into_owned()
        };
        let (e1, e2, film) = (put("Dark.S01E01.mkv"), put("Dark.S01E02.mkv"), put("Inception.2010.mkv"));
        let seen = |p: &str, time| Seen { path: p.into(), time, duration: 3000.0, at: 0 };
        let c = cards(&[seen(&e1, 2990.0), seen(&film, 600.0)], 9);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].title.as_str(), c[0].detail.as_str(), &c[0].play), ("Dark", "Next: Season 1, episode 2", &e2));
        assert_eq!((c[1].detail.as_str(), c[1].series), ("40 min left", false));
        // The last episode is finished: nothing more to offer.
        assert!(cards(&[seen(&e2, 2990.0), seen(&e1, 2990.0)], 9).is_empty());
        assert!(cards(&[seen("Z:\\gone.mkv", 600.0)], 9).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}
