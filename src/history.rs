//! What was watched and how far, so a film continues where it stopped. Kept only on this computer.
use crate::episodes;
use crate::store::Kept;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    file: Option<Kept>,
    /// What was last marked as watched, and what was known of it before, to take that back.
    before: Option<(Vec<String>, Vec<Seen>)>,
    /// What was just taken off the list, its name, and when; for a moment it can come back.
    gone: Option<(Vec<Seen>, String, Instant)>,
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
        let mut file = folder.as_ref().map(|f| Kept::new(f.join("history.json")));
        let seen: Option<Vec<Seen>> = file.as_mut().and_then(|f| f.read());
        let known = seen.is_some();
        let h = Self { seen: seen.unwrap_or_default(), folder, file, before: None, gone: None, revision: 1 };
        // A list that could not be read says nothing about the pictures.
        if known {
            h.tidy();
        }
        h
    }

    /// Takes away pictures of films that are not on the list, as a player leaves them that ended before it could.
    fn tidy(&self) -> Option<std::thread::JoinHandle<()>> {
        let dir = self.folder.as_ref()?.join("pictures");
        let paths: Vec<String> = self.seen.iter().map(|s| s.path.clone()).collect();
        let now = SystemTime::now();
        Some(std::thread::spawn(move || {
            let known: HashSet<String> = paths.iter().map(|p| picture_name(p)).collect();
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                // One made since then is of a film that another window plays.
                let old = || e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < now);
                if e.path().extension().is_some_and(|x| x == "png") && !known.contains(&*e.file_name().to_string_lossy()) && old() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }))
    }

    pub fn default_folder() -> Option<PathBuf> {
        crate::name::data()
    }

    /// Takes in what another window of the player has noted since.
    pub fn follow(&mut self) {
        if let Some(seen) = self.file.as_mut().and_then(|f| f.news()) {
            self.seen = seen;
            self.revision += 1;
        }
    }

    /// Changes the list as it is now, whoever wrote it last, and saves it.
    fn change(&mut self, f: impl FnOnce(&mut Self)) {
        crate::store::alone(|| {
            self.follow();
            f(self);
            self.revision += 1;
            if let Some(f) = &mut self.file {
                f.write(&self.seen);
            }
        });
    }

    pub fn get(&self, path: &str) -> Option<&Seen> {
        self.seen.iter().find(|s| s.path == path)
    }

    pub fn note(&mut self, path: &str, time: f64, duration: f64) {
        self.follow();
        if time < STARTED && self.get(path).is_none() {
            return; // opened by mistake or just sampled
        }
        self.change(|h| {
            h.seen.retain(|s| s.path != path);
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            h.seen.insert(0, Seen { path: path.into(), time, duration, at: now });
            for old in h.seen.split_off(h.seen.len().min(LIMIT)) {
                h.drop_picture(&old.path);
            }
        });
    }

    /// Notes files as watched, or as not watched, without playing them. `paths` are in the order of the episodes.
    pub fn mark(&mut self, paths: &[String], watched: bool) {
        self.change(|h| h.set(paths, watched));
        if !watched {
            self.renew_copy();
        }
    }

    fn set(&mut self, paths: &[String], watched: bool) {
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
    }

    /// What was taken off the list should not live on in its copy.
    fn renew_copy(&self) {
        if let Some(f) = &self.file {
            f.renew_copy();
        }
    }

    /// Where to continue, when there is something left to see.
    pub fn resume_at(&self, path: &str) -> Option<f64> {
        self.get(path).filter(|s| s.time >= STARTED && !s.done()).map(|s| s.time)
    }

    /// Removes a film, or every episode of a series, from the list.
    pub fn forget(&mut self, key: &str) {
        self.let_go(Duration::ZERO);
        let mut gone = vec![];
        self.change(|h| (gone, h.seen) = std::mem::take(&mut h.seen).into_iter().partition(|s| group(Path::new(&s.path)).0 == key));
        let name = gone.first().map(|s| group(Path::new(&s.path)).1).unwrap_or_default();
        self.gone = Some((gone, name, Instant::now()));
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
        self.change(|h| {
            let known: Vec<Seen> = old.into_iter().filter(|s| h.get(&s.path).is_none()).collect();
            h.seen.extend(known);
            h.seen.sort_by_key(|s| std::cmp::Reverse(s.at));
        });
    }

    /// The window goes, and with it the way to bring something back.
    pub fn end(&mut self) {
        self.let_go(Duration::ZERO);
    }

    /// Its pictures go once it cannot come back any more.
    fn let_go(&mut self, after: Duration) {
        if let Some((old, ..)) = self.gone.take_if(|g| g.2.elapsed() >= after) {
            self.follow(); // another window may play it again
            old.iter().filter(|s| self.get(&s.path).is_none()).for_each(|s| self.drop_picture(&s.path));
        }
    }

    pub fn clear(&mut self) {
        let mut all = vec![];
        self.change(|h| all = std::mem::take(&mut h.seen));
        // Nor can anything be brought back that was taken off just before.
        all.extend(self.gone.take().into_iter().flat_map(|g| g.0));
        self.before = None;
        all.iter().for_each(|s| self.drop_picture(&s.path));
        if let Some(f) = &self.file {
            f.forget_copy();
        }
    }

    pub fn picture(&self, path: &str) -> Option<PathBuf> {
        Some(self.folder.as_ref()?.join("pictures").join(picture_name(path)))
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

    /// How many films and episodes are on the list.
    pub fn count(&self) -> usize {
        self.seen.len()
    }
}

fn picture_name(path: &str) -> String {
    let h = path.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}.png")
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

/// How long the cards wait for a slow drive before the others are shown: one in this computer that has to wake up, or one
/// on the network that is off. Longer when the newest of all may still come, which gets the large scene at the top: that
/// should not be one film now and another in a moment.
const PATIENCE: [Duration; 2] = [Duration::from_millis(250), Duration::from_millis(1000)];

/// A film or series that may get a card: its newest entry on the list, its key and its name.
type Newest = (usize, String, String);

/// The cards of "Continue watching", `max` at most. Reads folders, so call it away from the interface thread.
/// Every drive is asked on its own: `show` gets what is known after a moment, and more whenever another one has answered.
pub fn cards(seen: Vec<Seen>, max: usize, show: impl Fn(Vec<Card>)) {
    cards_of(seen, max, Path::is_dir, show);
}

fn cards_of(seen: Vec<Seen>, max: usize, there: fn(&Path) -> bool, show: impl Fn(Vec<Card>)) {
    let mut drives: BTreeMap<PathBuf, Vec<Newest>> = BTreeMap::new();
    let mut known = HashSet::new();
    for (i, s) in seen.iter().enumerate() {
        let path = Path::new(&s.path);
        let (key, title) = group(path);
        if known.insert(key.clone()) {
            drives.entry(path.ancestors().last().unwrap_or(path).into()).or_default().push((i, key, title));
        }
    }
    let (tx, rx) = channel();
    let all = Arc::new((seen, drives));
    for d in all.1.keys().cloned() {
        let (all, tx) = (all.clone(), tx.clone());
        std::thread::spawn(move || {
            // Of a drive that is not there nothing more needs to be asked.
            let found: Vec<(usize, Card)> = if there(&d) { all.1[&d].iter().filter_map(|n| card(&all.0, n, true)).take(max).collect() } else { vec![] };
            let _ = tx.send((d, found));
        });
    }
    drop(tx);
    let began = Instant::now();
    let mut waiting: Vec<&PathBuf> = all.1.keys().collect();
    let (mut have, mut late) = (vec![], false);
    loop {
        // What was begun on a drive that has to wake up needs no question to be shown.
        let asleep: Vec<&PathBuf> = waiting.iter().copied().filter(|d| !crate::library::remote(d)).collect();
        let begun = asleep.iter().flat_map(|d| &all.1[*d]).filter_map(|n| card(&all.0, n, false));
        let mut row: Vec<(usize, Card)> = have.iter().cloned().chain(begun).collect();
        row.sort_by_key(|x| x.0);
        let sure = asleep.is_empty() || row.first().is_some_and(|x| x.0 == 0);
        if late || waiting.is_empty() {
            show(row.into_iter().take(max).map(|x| x.1).collect());
        }
        if waiting.is_empty() {
            return;
        }
        let limit = PATIENCE[!sure as usize].saturating_sub(began.elapsed());
        match if late { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { rx.recv_timeout(limit) } {
            Ok((d, found)) => {
                waiting.retain(|w| **w != d);
                have.extend(found);
            }
            Err(RecvTimeoutError::Timeout) => late = true,
            Err(RecvTimeoutError::Disconnected) => waiting.clear(),
        }
    }
}

/// `ask`: look whether the film is still there, and what follows one that is finished.
fn card(seen: &[Seen], (at, key, title): &Newest, ask: bool) -> Option<(usize, Card)> {
    let s = &seen[*at];
    let path = Path::new(&s.path);
    let episode = episodes::of(path);
    let mut card = Card { key: key.clone(), title: title.clone(), detail: left(s), play: s.path.clone(), last: s.path.clone(), progress: s.fraction(), series: episode.is_some(), seen: (s.time, s.duration) };
    if s.done() {
        // Nothing left of this one: offer what follows, or drop it from the list.
        let done = |p: &Path| seen.iter().any(|x| Path::new(&x.path) == p && x.done());
        let list = if ask { episodes::all(path) } else { vec![] };
        let after = list.iter().position(|x| x.0 == path).map_or(0, |i| i + 1);
        let (next, e) = list.into_iter().skip(after).find(|x| !done(&x.0))?;
        card.play = next.to_string_lossy().into_owned();
        let begun = seen.iter().find(|x| x.path == card.play && !x.done());
        card.progress = begun.map_or(0.0, |x| x.fraction());
        card.detail = begun.map_or(format!("Next: {}", e.label()), |x| format!("{}, {}", e.label(), left(x)));
    } else if ask && !crate::disc::file(path).0.exists() {
        return None; // moved or deleted
    } else if let Some(e) = episode {
        card.detail = format!("{}, {}", e.label(), left(s));
    }
    Some((*at, card))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row of cards that is shown, one after the other.
    fn shown(seen: &[Seen], there: fn(&Path) -> bool) -> Vec<Vec<Card>> {
        let rows = std::cell::RefCell::new(vec![]);
        cards_of(seen.to_vec(), 9, there, |c| rows.borrow_mut().push(c));
        rows.into_inner()
    }

    fn cards(seen: &[Seen]) -> Vec<Card> {
        let mut rows = shown(seen, Path::is_dir);
        assert_eq!(rows.len(), 1, "at once when no drive is slow");
        rows.remove(0)
    }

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
        assert_eq!(cards(&h.seen())[0].play, f[2], "goes on after what is marked");
        h.note(&f[3], 500.0, 3000.0);
        h.mark(&f[..3], true);
        assert_eq!((cards(&h.seen())[0].play.as_str(), h.resume_at(&f[3])), (f[3].as_str(), Some(500.0)));
        h.mark(&f[..4], true);
        assert_eq!(cards(&h.seen())[0].play, f[4]);
        let was = h.seen();
        h.mark(&f, true);
        h.mark(&f, false);
        assert_eq!(h.seen(), was, "pressed by mistake and taken back");
        h.mark(&f, false);
        assert!(h.seen().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn films_in_two_windows_all_stay() {
        let d = temp("windows");
        let (mut one, mut other) = (History::load(Some(d.clone())), History::load(Some(d.clone())));
        let on_the_list = || History::load(Some(d.clone())).seen().into_iter().map(|s| s.path).collect::<Vec<_>>();
        one.note("a.mkv", 100.0, 3000.0);
        other.note("b.mkv", 200.0, 3000.0);
        one.note("a.mkv", 1000.0, 3000.0);
        other.note("b.mkv", 2000.0, 3000.0);
        assert_eq!(on_the_list(), ["b.mkv", "a.mkv"]);
        assert_eq!((other.resume_at("a.mkv"), one.resume_at("b.mkv")), (Some(1000.0), Some(200.0)));
        let before = one.revision;
        one.follow();
        assert_eq!((one.resume_at("b.mkv"), one.revision), (Some(2000.0), before + 1));
        one.follow();
        assert_eq!(one.revision, before + 1, "nothing new");
        // What one takes off the list the other does not put back.
        one.forget(&group(Path::new("a.mkv")).0);
        other.note("c.mkv", 100.0, 3000.0);
        assert_eq!(on_the_list(), ["c.mkv", "b.mkv"]);
        one.bring_back();
        assert_eq!(on_the_list().len(), 3);
        one.clear();
        other.note("c.mkv", 200.0, 3000.0);
        assert_eq!(on_the_list(), ["c.mkv"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn pictures_go_with_their_films() {
        let d = temp("pictures");
        std::fs::create_dir_all(d.join("pictures")).unwrap();
        let mut h = History::load(Some(d.clone()));
        let film = |h: &mut History, p: &str| {
            h.note(p, 100.0, 3000.0);
            std::fs::write(h.picture(p).unwrap(), p).unwrap();
            h.picture(p).unwrap()
        };
        let [a, b, c] = ["a.mkv", "b.mkv", "c.mkv"].map(|p| film(&mut h, p));
        h.forget("a.mkv");
        assert!(a.exists(), "it may come back");
        h.end();
        assert!(!a.exists() && b.exists() && h.forgotten().is_none());
        h.forget("b.mkv");
        h.bring_back();
        h.end();
        assert!(b.exists());
        // Taken off a moment before everything is cleared.
        h.forget("c.mkv");
        h.clear();
        h.bring_back();
        assert!(!b.exists() && !c.exists() && h.seen().is_empty());
        // Left by a player that was killed. One made since the list was read is of another window.
        let a = film(&mut h, "a.mkv");
        let (left, other) = (h.picture("left.mkv").unwrap(), h.picture("other.mkv").unwrap());
        std::fs::write(&left, "").unwrap();
        let new = std::fs::File::create(&other).unwrap();
        new.set_modified(SystemTime::now() + Duration::from_secs(60)).unwrap();
        drop(new);
        std::thread::sleep(Duration::from_millis(30));
        h.tidy().unwrap().join().unwrap();
        assert!(a.exists() && !left.exists() && other.exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_slow_drive_does_not_hold_back_the_others() {
        let d = temp("slow");
        let film = d.join("Alma.mkv");
        std::fs::write(&film, b"").unwrap();
        let seen = |p: &str, time| Seen { path: p.into(), time, duration: 3000.0, at: 0 };
        let list = |c: &[Card]| c.iter().map(|c| c.title.clone()).collect::<Vec<_>>();
        let here = seen(&film.to_string_lossy(), 600.0);
        let off = seen("\\\\server\\films\\Bo.mkv", 600.0);
        // On the network and off: it says so late.
        let began = Instant::now();
        let rows = shown(&[off.clone(), here.clone()], |p| {
            let far = crate::library::remote(p);
            std::thread::sleep(Duration::from_millis(if far { 900 } else { 0 }));
            !far
        });
        assert_eq!(rows.iter().map(|r| list(r)).collect::<Vec<_>>(), [["Alma"], ["Alma"]], "and what it holds is left out");
        assert!(began.elapsed() < Duration::from_secs(5));
        // One in this computer that has to wake up: what was begun is shown, what follows a finished one only later.
        let off: String = ('D'..='Z').rev().map(|c| format!("{c}:\\")).find(|p| !Path::new(p).exists()).unwrap();
        let there = |p: &Path| {
            std::thread::sleep(Duration::from_millis(if p.exists() { 0 } else { 1500 }));
            true
        };
        let (begun, over) = (seen(&format!("{off}Cy.mkv"), 600.0), seen(&format!("{off}Kite.S01E01.mkv"), 2990.0));
        let rows = shown(&[begun, over.clone(), here.clone()], there);
        assert_eq!(rows.iter().map(|r| list(r)).collect::<Vec<_>>(), [vec!["Cy", "Alma"], vec!["Alma"]], "it was not there after all");
        assert_eq!(shown(&[over, here], there).len(), 2, "also when the newest is a finished one");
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
        let c = cards(&[seen(&e1, 2990.0), seen(&film, 600.0)]);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].title.as_str(), c[0].detail.as_str(), &c[0].play), ("Dark", "Next: Season 1, episode 2", &e2));
        assert_eq!((c[1].detail.as_str(), c[1].series), ("40 min left", false));
        // The last episode is finished: nothing more to offer.
        assert!(cards(&[seen(&e2, 2990.0), seen(&e1, 2990.0)]).is_empty());
        assert!(cards(&[seen("Z:\\gone.mkv", 600.0)]).is_empty() && cards(&[]).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}
