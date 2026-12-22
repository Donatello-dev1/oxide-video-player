//! All series and films in the folders the user picked, and pictures for them taken from the films themselves.
use crate::episodes::{self, Kind};
use crate::history::film_name;
use egui::ColorImage;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    /// 0 when the files do not say. `EXTRA` for films, OVAs and specials of the series.
    pub season: u32,
    number: u32,
    pub main: String,
    pub title: String,
    /// On a drive that is not connected now.
    pub away: bool,
}

pub const EXTRA: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Title {
    pub name: String,
    /// What the files call it, when the user gave it another name.
    pub original: String,
    /// Every name under which its files are known elsewhere in the player.
    pub keys: Vec<String>,
    pub film: bool,
    pub entries: Vec<Entry>,
    /// A poster lying next to the files.
    pub art: Option<PathBuf>,
}

impl Title {
    pub fn seasons(&self) -> Vec<u32> {
        let mut s: Vec<u32> = self.entries.iter().map(|e| e.season).collect();
        s.dedup();
        s
    }

    /// Nothing of it can be played now.
    pub fn away(&self) -> bool {
        self.entries.iter().all(|e| e.away)
    }

    pub fn episodes(&self) -> usize {
        self.entries.iter().filter(|e| e.season != EXTRA).count()
    }
}

/// A video with its size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    root: PathBuf,
    path: PathBuf,
    size: u64,
    /// On a drive that is not connected now.
    #[serde(skip)]
    away: bool,
}

/// Clips from chats, cameras and games are not films.
const SMALL: u64 = 25_000_000;
const SMALL_FILM: u64 = 100_000_000;
/// Folders of programs, games and phones, where videos are something else.
const SKIP: [&str; 17] = [
    "android", "dcim", "whatsapp", "telegram", "windows", "program files", "program files (x86)", "programdata", "appdata", "steamlibrary", "steamapps", "$recycle.bin", "system volume information",
    "node_modules", "target", "sample", "samples",
];

pub fn find(roots: &[PathBuf]) -> Vec<Found> {
    fn walk(root: &Path, d: &Path, deep: u32, out: &mut Vec<Found>) {
        let mut dirs = vec![];
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            // Links are not followed, so nothing is visited twice.
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            if t.is_dir() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if deep > 0 && !n.starts_with('.') && !SKIP.contains(&n.as_str()) {
                    dirs.push(p);
                }
            } else if t.is_file() && out.len() < 20_000 && crate::player::is_media(&p) && !sound(&p) && !unfinished(&p) {
                let size = e.metadata().map_or(0, |m| m.len());
                if size >= SMALL {
                    out.push(Found { root: root.into(), path: p, size, away: false });
                }
            }
        }
        dirs.iter().for_each(|d| walk(root, d, deep - 1, out));
    }
    let mut out = vec![];
    for r in roots {
        walk(r, r, 6, &mut out);
    }
    // One folder may lie in another.
    let mut known = std::collections::HashSet::new();
    out.retain(|f| known.insert(f.path.clone()));
    out
}

/// How it stands with a folder of the library.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reach {
    Here,
    /// Its drive or network share is not connected.
    Away,
    /// The drive is there and the folder is not: renamed, moved or deleted.
    Gone,
}

fn reach_one(r: &Path) -> Reach {
    if r.is_dir() {
        return Reach::Here;
    }
    // The drive ("E:\\") or share ("\\\\server\\share\\") it lies on.
    if r.ancestors().last().is_some_and(|d| d != r && d.is_dir()) { Reach::Gone } else { Reach::Away }
}

pub fn reach(roots: &[PathBuf]) -> Vec<Reach> {
    roots.iter().map(|r| reach_one(r)).collect()
}

/// The answer of `f`, unless it takes too long, as a network drive that is off may.
pub fn within<T: Send + 'static>(limit: std::time::Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = channel();
    std::thread::spawn(move || _ = tx.send(f()));
    rx.recv_timeout(limit).ok()
}

/// Marks what is out of reach in last time's list. A drive that does not answer at once counts as away until it does.
pub fn mark_away(known: &mut [Found], roots: &[PathBuf]) {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(300);
    let asked: Vec<_> = roots
        .iter()
        .map(|r| {
            let ((tx, rx), one) = (channel(), r.clone());
            std::thread::spawn(move || _ = tx.send(reach_one(&one)));
            (r, rx)
        })
        .collect();
    let away: Vec<&PathBuf> = asked.iter().filter(|(_, rx)| rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).unwrap_or(Reach::Away) == Reach::Away).map(|a| a.0).collect();
    known.iter_mut().for_each(|f| f.away = away.iter().any(|a| f.path.starts_with(a)));
}

/// Looks through the folders; what was known of those that cannot be reached now stays, marked as away.
/// Returns how it stands with each folder, too.
pub fn look(roots: &[PathBuf], known: &[Found]) -> (Vec<Found>, Vec<Reach>) {
    let mut out = find(roots);
    // Asked afterwards, as a drive may be pulled out in the middle.
    let here = reach(roots);
    let away: Vec<&PathBuf> = roots.iter().zip(&here).filter(|r| *r.1 == Reach::Away).map(|r| r.0).collect();
    if !away.is_empty() {
        let have: std::collections::HashSet<PathBuf> = out.iter().map(|f| f.path.clone()).collect();
        out.iter_mut().filter(|f| away.contains(&&f.root)).for_each(|f| f.away = true);
        out.extend(known.iter().filter(|f| away.iter().any(|a| f.path.starts_with(a)) && !have.contains(&f.path)).cloned().map(|f| Found { away: true, ..f }));
    }
    (out, here)
}

fn sound(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "wma", "mka"].contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Left over by programs that convert or enlarge videos, such as "Show S01E01_chf3_temp.mov".
fn unfinished(p: &Path) -> bool {
    let s = p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    ["_temp", ".temp", "_tmp", ".tmp", "-sample", ".sample"].iter().any(|e| s.ends_with(e))
}

/// The folder directly below the picked one. What lies in it belongs together.
fn shelf(f: &Found) -> PathBuf {
    let mut parts = f.path.strip_prefix(&f.root).map(|p| p.components().collect::<Vec<_>>()).unwrap_or_default();
    parts.truncate(if parts.len() > 1 { 1 } else { 0 });
    parts.iter().fold(f.root.clone(), |d, c| d.join(c))
}

/// `a` begins with the words of `b`.
fn begins(a: &str, b: &str) -> bool {
    !b.is_empty() && a.strip_prefix(b).is_some_and(|r| r.is_empty() || r.starts_with(' '))
}

fn without_tags(stem: &str) -> String {
    let mut s = stem.trim();
    while let Some((_, rest)) = s.strip_prefix('[').and_then(|r| r.split_once(']')) {
        s = rest.trim();
    }
    film_name(if s.is_empty() { stem } else { s })
}

struct Group {
    keys: Vec<String>,
    words: String,
    name: String,
    shelves: Vec<PathBuf>,
    files: Vec<(Found, Entry)>,
}

/// Sorts videos into series and films, leaving out those the user took out of the library.
pub fn titles(found: &[Found]) -> Vec<Title> {
    let mut out = every_title(found);
    out.retain(|t| !is_hidden(t));
    out
}

/// Brings back what was taken out of the library and lies in these folders, as they were added again.
pub fn show_in(folders: &[PathBuf], found: &[Found]) {
    if folders.is_empty() || hidden() == 0 {
        return;
    }
    let back: Vec<Title> = every_title(found).into_iter().filter(|t| is_hidden(t) && t.entries.iter().any(|e| folders.iter().any(|f| Path::new(&e.path).starts_with(f)))).collect();
    if !back.is_empty() {
        change_own(|o| back.iter().flat_map(|t| &t.keys).for_each(|k| _ = o.hidden.remove(k)));
    }
}

/// Folders the user picked again, as their contents should all be in the library.
static AGAIN: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// A folder picked for the library, new or not.
pub fn picked(folder: &str) {
    AGAIN.lock().unwrap().push(PathBuf::from(folder));
}

pub fn take_picked() -> Vec<PathBuf> {
    std::mem::take(&mut *AGAIN.lock().unwrap())
}

fn every_title(found: &[Found]) -> Vec<Title> {
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut extras = vec![];
    let mut films: Vec<(&Found, String)> = vec![];
    for f in found {
        let stem = f.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if let Some(x) = episodes::extra(&stem) {
            extras.push((f, x, stem));
        } else if let (Some(e), Some((key, name))) = (episodes::of(&f.path), episodes::show(&f.path)) {
            let n = episodes::name(&f.path);
            let entry = Entry { path: f.path.to_string_lossy().into_owned(), season: e.season, number: e.number, main: n.main, title: n.title, away: f.away };
            let words = if e.named() { e.series().to_string() } else { episodes::plain(&Path::new(&key).file_name().unwrap_or_default().to_string_lossy()) };
            let g = groups.entry(key.clone()).or_insert_with(|| Group { keys: vec![key], words, name, shelves: vec![], files: vec![] });
            g.shelves.push(shelf(f));
            g.files.push((f.clone(), entry));
        } else {
            films.push((f, stem));
        }
    }
    // "wall kingdom the final season" is a season of "wall kingdom" when both lie on one shelf.
    let mut all: Vec<Group> = vec![];
    let mut rest: Vec<Group> = groups.into_values().collect();
    rest.sort_by_key(|g| g.words.len());
    for g in rest {
        match all.iter_mut().find(|a| begins(&g.words, &a.words) && a.shelves.iter().any(|s| g.shelves.contains(s))) {
            Some(a) => {
                a.keys.extend(g.keys);
                a.shelves.extend(g.shelves);
                a.files.extend(g.files);
            }
            None => all.push(g),
        }
    }
    // "Toy Story 3" alone is a film, not the third episode of something.
    all.retain(|g| {
        let film = g.files.len() == 1 && g.files[0].1.season == 0;
        if film {
            if let Some(f) = found.iter().find(|f| f.path == g.files[0].0.path) {
                films.push((f, f.path.file_stem().unwrap_or_default().to_string_lossy().into_owned()));
            }
        }
        !film
    });
    for (f, x, stem) in extras {
        let s = shelf(f);
        let home = all.iter().position(|g| begins(&x.series, &g.words) && g.shelves.contains(&s));
        let home = home.or_else(|| all.iter().position(|g| begins(&x.series, &g.words)));
        // "OVA 1" without any name goes with its neighbours, if they are of one series.
        let home = home.or_else(|| {
            let mut near = (0..all.len()).filter(|i| x.series.is_empty() && all[*i].shelves.contains(&s) && s != f.root);
            near.next().filter(|_| near.next().is_none())
        });
        let Some(i) = home else {
            films.push((f, stem));
            continue;
        };
        let (kind, order) = match x.kind {
            Kind::Movie => ("Film", 0),
            Kind::Oad => ("OVA", 1),
            Kind::Special => ("Special", 2),
            Kind::Recap => ("Recap", 3),
        };
        let parts: Vec<&str> = stem.split(" - ").map(str::trim).collect();
        let at = parts.iter().position(|p| episodes::is_extra(p));
        let title = at.map(|i| if i + 1 < parts.len() { parts[i + 1..].join(" - ") } else if i > 1 { parts[i - 1].to_string() } else { String::new() });
        let title = title.or_else(|| parts.last().filter(|_| parts.len() > 2).map(|p| p.to_string())).unwrap_or_default();
        let number = x.number.unwrap_or(0);
        let main = if number > 0 { format!("{kind} {number}") } else { kind.to_string() };
        let title = if title.is_empty() { title } else { film_name(&title) };
        all[i].files.push((f.clone(), Entry { path: f.path.to_string_lossy().into_owned(), season: EXTRA, number: order * 10_000 + number, main, title, away: f.away }));
    }
    let mut out: Vec<Title> = all
        .into_iter()
        .map(|mut g| {
            // Of two copies of an episode the larger one is shown, but one that can be played comes first.
            g.files.sort_by(|(f, a), (h, b)| (a.season, a.number, f.away, std::cmp::Reverse(f.size)).cmp(&(b.season, b.number, h.away, std::cmp::Reverse(h.size))));
            g.files.dedup_by(|b, a| a.1.season != EXTRA && (a.1.season, a.1.number) == (b.1.season, b.1.number));
            let art = own_picture(&g.keys[0]).or_else(|| poster(&g.files.iter().map(|f| &f.0).collect::<Vec<_>>()));
            Title { name: g.name, original: g.words, keys: g.keys, film: false, entries: g.files.into_iter().map(|f| f.1).collect(), art }
        })
        .collect();
    for (f, stem) in films.into_iter().filter(|f| f.0.size >= SMALL_FILM) {
        let (original, path) = (without_tags(&stem), f.path.to_string_lossy().into_owned());
        let name = own_name(&path).unwrap_or_else(|| original.clone());
        let art = own_picture(&path).or_else(|| poster(&[f]));
        let entry = Entry { path: path.clone(), season: 0, number: 0, main: name.clone(), title: String::new(), away: f.away };
        out.push(Title { name, original, keys: vec![path], film: true, entries: vec![entry], art });
    }
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

fn is_hidden(t: &Title) -> bool {
    OWN.read().unwrap().as_ref().is_some_and(|o| t.keys.iter().any(|k| o.hidden.contains(k)))
}

/// Takes a series or film out of the library, or puts it back. Nothing happens to its files.
pub fn hide(t: &Title, out: bool) {
    change_own(|o| {
        for k in &t.keys {
            if out { o.hidden.insert(k.clone()) } else { o.hidden.remove(k) };
        }
    });
}

/// How many were taken out of the library.
pub fn hidden() -> usize {
    OWN.read().unwrap().as_ref().map_or(0, |o| o.hidden.len())
}

/// Every one taken out comes back.
pub fn show_all() {
    change_own(|o| o.hidden.clear());
    SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Counts the times everything was brought back from elsewhere, for the start page to sort its titles again.
pub static SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A picture that other programs, or the one who made the collection, left in its folder.
fn poster(files: &[&Found]) -> Option<PathBuf> {
    // Asking a network drive that is off could take very long.
    let files: Vec<&Found> = files.iter().copied().filter(|f| !f.away).collect();
    let first = files.first()?;
    let mut dir = first.path.parent()?.to_path_buf();
    while !files.iter().all(|f| f.path.starts_with(&dir)) {
        dir = dir.parent()?.to_path_buf();
    }
    // In a folder of many films it would belong to none of them.
    if dir == first.root && files.len() == 1 {
        return None;
    }
    let names = ["poster", "folder", "cover", "fanart", "backdrop"];
    let mut found: Vec<(usize, PathBuf)> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| ["jpg", "jpeg", "png", "webp"].contains(&e.to_string_lossy().to_lowercase().as_str())))
        .filter_map(|p| Some((names.iter().position(|n| p.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(n)))?, p)))
        .collect();
    found.sort();
    found.into_iter().next().map(|f| f.1)
}

/// What was found last time, to show it at once on the next start.
pub fn remembered(folder: Option<&Path>) -> Vec<Found> {
    folder.and_then(|f| crate::store::read(&f.join("library.json"))).unwrap_or_default()
}

pub fn remember(folder: Option<&Path>, found: &[Found]) {
    if let Some(f) = folder {
        crate::store::write(&f.join("library.json"), &found);
    }
}

/// Names and pictures the user has given to series and films.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Own {
    names: HashMap<String, String>,
    /// File names in the folder of the posters.
    pictures: HashMap<String, String>,
    /// Series and films taken out of the library, by their first key. Their files are left alone.
    hidden: std::collections::BTreeSet<String>,
    #[serde(skip)]
    folder: Option<PathBuf>,
}

static OWN: std::sync::RwLock<Option<Own>> = std::sync::RwLock::new(None);

pub fn load_own(folder: Option<PathBuf>) {
    let mut o: Own = folder.as_ref().and_then(|f| crate::store::read(&f.join("titles.json"))).unwrap_or_default();
    o.folder = folder;
    *OWN.write().unwrap() = Some(o);
}

pub fn own_name(key: &str) -> Option<String> {
    OWN.read().unwrap().as_ref()?.names.get(key).cloned()
}

fn own_picture(key: &str) -> Option<PathBuf> {
    let g = OWN.read().unwrap();
    let o = g.as_ref()?;
    Some(o.folder.as_ref()?.join("posters").join(o.pictures.get(key)?)).filter(|f| f.is_file())
}

fn change_own(f: impl FnOnce(&mut Own)) {
    let mut g = OWN.write().unwrap();
    let o = g.get_or_insert_default();
    f(o);
    if let Some(d) = &o.folder {
        crate::store::write(&d.join("titles.json"), &*o);
    }
}

/// An empty name returns to what the files say.
pub fn rename(t: &Title, name: &str) {
    let name = name.trim();
    change_own(|o| {
        for k in &t.keys {
            if name.is_empty() { o.names.remove(k) } else { o.names.insert(k.clone(), name.into()) };
        }
    });
}

/// `None` returns to the picture found by itself.
pub fn set_picture(t: &Title, image: Option<&ColorImage>) {
    change_own(|o| {
        let Some(dir) = o.folder.as_ref().map(|f| f.join("posters")) else { return };
        if let Some(old) = o.pictures.remove(&t.keys[0]) {
            let _ = std::fs::remove_file(dir.join(old));
        }
        let Some(i) = image else { return };
        // A name of its own each time, so that nothing keeps showing the one before.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let name = format!("own-{now:x}.png");
        let _ = std::fs::create_dir_all(&dir);
        if write(&dir.join(&name), i) {
            o.pictures.insert(t.keys[0].clone(), name);
        }
    });
}

fn write(f: &Path, i: &ColorImage) -> bool {
    let px: Vec<u8> = i.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
    crate::selftest::save_png(f, i.size[0] as u32, i.size[1] as u32, &px).is_ok()
}

/// A picture to be made or fetched.
#[derive(Clone, PartialEq, Debug)]
pub struct Job {
    /// Name of the picture.
    pub key: String,
    pub film: PathBuf,
    pub art: Option<PathBuf>,
    /// Large, and picked from several places of the film.
    pub large: bool,
}

#[derive(Default)]
struct Wanted {
    list: Vec<Job>,
    now: Option<String>,
    quit: bool,
}

/// Makes pictures one after another on a thread of its own, those on screen first.
pub struct Artist {
    wanted: Arc<(Mutex<Wanted>, Condvar)>,
    done: Receiver<(String, Option<ColorImage>)>,
}

impl Drop for Artist {
    fn drop(&mut self) {
        self.wanted.0.lock().unwrap().quit = true;
        self.wanted.1.notify_all();
    }
}

impl Artist {
    /// Finished pictures are kept in `folder`.
    pub fn new(folder: Option<PathBuf>) -> Self {
        let wanted: Arc<(Mutex<Wanted>, Condvar)> = Default::default();
        let (tx, done) = channel();
        let w = wanted.clone();
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            loop {
                let job = {
                    let mut g = w.1.wait_while(w.0.lock().unwrap(), |g| g.list.is_empty() && !g.quit).unwrap();
                    if g.quit {
                        return;
                    }
                    let j = g.list.remove(0);
                    g.now = Some(j.key.clone());
                    j
                };
                let image = paint(&job, folder.as_deref());
                w.0.lock().unwrap().now = None;
                if tx.send((job.key, image)).is_err() {
                    return;
                }
            }
        });
        Self { wanted, done }
    }

    /// Replaces what is waiting, so that nothing is done for what has left the screen.
    pub fn want(&self, mut list: Vec<Job>) {
        let mut g = self.wanted.0.lock().unwrap();
        list.retain(|j| Some(&j.key) != g.now.as_ref());
        if g.list != list {
            g.list = list;
            self.wanted.1.notify_all();
        }
    }

    pub fn busy(&self) -> bool {
        let g = self.wanted.0.lock().unwrap();
        g.now.is_some() || !g.list.is_empty()
    }

    pub fn take(&self) -> Option<(String, Option<ColorImage>)> {
        self.done.try_recv().ok()
    }
}

fn paint(j: &Job, folder: Option<&Path>) -> Option<ColorImage> {
    let place = |key: &str| {
        let h = key.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        folder.map(|f| f.join("posters").join(format!("{h:016x}.png")))
    };
    if let Some(first) = j.key.strip_prefix("away ") {
        return [&j.key, &format!("title {first} ")].iter().find_map(|k| load(&place(k)?));
    }
    let file = place(&j.key);
    let keep = |f: &Path| {
        // Made from a picture beside the files: a copy for when their drive is not connected.
        if let Some(c) = j.art.as_ref().and_then(|_| place(&format!("away {}", j.film.to_string_lossy()))).filter(|c| j.large && !c.exists()) {
            let _ = std::fs::copy(f, c);
        }
    };
    // A picture the user chose is kept already.
    if let Some(i) = j.art.as_ref().filter(|a| file.as_ref().is_some_and(|f| a.parent() == f.parent())).and_then(|a| load(a)) {
        return Some(i);
    }
    if let Some((f, i)) = file.as_ref().and_then(|f| Some((f, load(f)?))) {
        keep(f);
        return Some(i);
    }
    let width = if j.large { 720 } else { 320 };
    let from_art = j.art.as_ref().and_then(|a| crate::preview::best_picture(a, width, &[0.0]).ok());
    // Early in the film: it should look good without giving anything away.
    let places: &[f64] = if j.large { &[0.1, 0.16, 0.22, 0.28, 0.34, 0.4] } else { &[0.12, 0.18] };
    let image = from_art.or_else(|| crate::preview::best_picture(&j.film, width, places).map_err(|e| eprintln!("picture of {}: {e}", j.film.display())).ok())?;
    if let Some(f) = file {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        write(&f, &image);
        keep(&f);
    }
    Some(image)
}

pub fn load(file: &Path) -> Option<ColorImage> {
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).ok()?)).read_info().ok()?;
    let mut px = vec![0; r.output_buffer_size()];
    let i = r.next_frame(&mut px).ok()?;
    (i.color_type == png::ColorType::Rgb).then(|| ColorImage::from_rgb([i.width as usize, i.height as usize], &px[..i.buffer_size()]))
}

/// Where a title goes on: the entry to play, and whether it was begun.
pub fn next_up(t: &Title, seen: &HashMap<String, crate::history::Seen>) -> (usize, Option<f32>) {
    let last = t.entries.iter().enumerate().filter_map(|(i, e)| Some((i, seen.get(&e.path)?))).max_by_key(|x| x.1.at);
    match last {
        Some((i, s)) if !s.done() => (i, Some(s.fraction())),
        // On to what is not watched yet; when everything is, it starts over.
        Some((i, _)) => {
            let n = t.entries.len();
            let open = |j: &usize| !seen.get(&t.entries[*j].path).is_some_and(|s| s.done());
            let j = (i + 1..n).chain(0..i).find(open).unwrap_or(0);
            (j, seen.get(&t.entries[j].path).filter(|s| !s.done()).map(|s| s.fraction()))
        }
        None => (0, None),
    }
}

/// `--library FOLDER...`: what would be shown. Changes nothing.
pub fn report(folders: &[String]) {
    let began = std::time::Instant::now();
    let found = find(&folders.iter().map(PathBuf::from).collect::<Vec<_>>());
    let took = began.elapsed();
    let list = titles(&found);
    println!("{} videos in {took:.1?}, sorted in {:.1?}", found.len(), began.elapsed() - took);
    for t in &list {
        println!("{} ({}), poster {:?}", t.name, if t.film { "film" } else { "series" }, t.art);
        for s in t.seasons().into_iter().filter(|_| !t.film) {
            let e: Vec<&Entry> = t.entries.iter().filter(|e| e.season == s).collect();
            println!("   season {s}: {} from {} {:?} to {} {:?}", e.len(), e[0].main, e[0].title, e[e.len() - 1].main, e[e.len() - 1].title);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(p: &str) -> Found {
        Found { root: "E:\\".into(), path: Path::new("E:\\").join(p), size: 300_000_000, away: false }
    }

    #[test]
    fn seasons_films_and_extras_come_together() {
        let files = [
            "Kuni\\Season 1\\Kuni Show - S01E02 - Two.mkv",
            "Kuni\\Season 1\\Kuni Show - S01E01 - One.mkv",
            "Kuni\\Season 4\\Kuni Show - The Final Season - S04E01 - Sea.mkv",
            "Kuni\\OADs\\Kuni Show - OADE04 - No Return Part 1.mkv",
            "Kuni\\Kuni Show - The Final Season - S04P03 - LAST CHAPTERS - Special 1.mkv",
            "Hollow\\Movies\\[Grp] Hollow X Hollow - Movie 2 - The Final Errand.mkv",
            "Hollow\\Episodes\\[Grp] Hollow x Hollow (2011) - S01E001.mkv",
            "Films\\Inception.2010.1080p.BluRay.mkv",
            "Films\\Toy Story 3.mkv",
        ];
        let t = titles(&files.map(found));
        let names: Vec<(&str, bool, usize)> = t.iter().map(|t| (t.name.as_str(), t.film, t.entries.len())).collect();
        assert_eq!(names, [("Hollow X Hollow", false, 2), ("Inception 2010", true, 1), ("Kuni Show", false, 5), ("Toy Story 3", true, 1)]);
        let k = &t[2];
        assert_eq!((k.seasons(), k.episodes()), (vec![1, 4, EXTRA], 3));
        let list: Vec<(&str, &str)> = k.entries.iter().map(|e| (e.main.as_str(), e.title.as_str())).collect();
        assert_eq!(list, [("Episode 1", "One"), ("Episode 2", "Two"), ("Episode 1", "Sea"), ("OVA 4", "No Return Part 1"), ("Special 1", "LAST CHAPTERS")]);
        assert_eq!((t[0].entries[1].main.as_str(), t[0].entries[1].title.as_str()), ("Film 2", "The Final Errand"));
    }

    #[test]
    fn a_drive_that_is_pulled_out_keeps_its_titles() {
        let d = std::env::temp_dir().join(format!("rust-video-player-drives-{}", std::process::id()));
        let (a, b) = (d.join("a"), d.join("b"));
        for f in [a.join("Alma.mkv"), b.join("Kite.S01E01.mkv"), b.join("Kite.S01E02.mkv")] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::File::create(f).unwrap().set_len(120_000_000).unwrap();
        }
        let (all, here) = look(&[a.clone(), b.clone()], &[]);
        assert_eq!((all.len(), here, titles(&all).len()), (3, vec![Reach::Here; 2], 2));
        // As it is kept in the file, and as if the second folder were on a drive that is not there.
        let mut kept: Vec<Found> = serde_json::from_slice(&serde_json::to_vec(&all).unwrap()).unwrap();
        let off = ('D'..='Z').rev().map(|c| PathBuf::from(format!("{c}:\\"))).find(|p| !p.exists()).unwrap().join("b");
        for f in kept.iter_mut().filter(|f| f.root == b) {
            (f.path, f.root) = (off.join(f.path.file_name().unwrap()), off.clone());
        }
        let roots = [a.clone(), off.clone()];
        let mut marked = kept.clone();
        mark_away(&mut marked, &roots);
        assert_eq!(marked.iter().map(|f| f.away).collect::<Vec<_>>(), [false, true, true]);
        let (now, here) = look(&roots, &kept);
        assert_eq!((now.len(), here), (3, vec![Reach::Here, Reach::Away]));
        let t = titles(&now);
        assert_eq!(t.iter().map(|t| (t.name.as_str(), t.away())).collect::<Vec<_>>(), [("Alma", false), ("Kite", true)]);
        assert_eq!(look(&roots, &now).0, now, "nothing piles up");
        assert_eq!(look(&roots[..1], &now).0.len(), 1, "a folder the user took out is gone");
        std::fs::remove_file(b.join("Kite.S01E02.mkv")).unwrap();
        let (back, _) = look(&[a.clone(), b.clone()], &all);
        assert!(back.len() == 2 && back.iter().all(|f| !f.away), "what was deleted meanwhile is gone");
        // A folder that was renamed is not on a drive that is away.
        std::fs::rename(&b, d.join("c")).unwrap();
        let (left, here) = look(&[a.clone(), b.clone()], &back);
        assert_eq!((left.len(), here), (1, vec![Reach::Here, Reach::Gone]));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_copy_that_can_be_played_comes_first() {
        let large = Found { size: 2_000_000_000, away: true, ..found("a\\Kite.S01E01.mkv") };
        let files = [large.clone(), found("b\\Kite.S01E01.mkv"), found("b\\Kite.S01E02.mkv")];
        let t = titles(&files);
        assert!(t.len() == 1 && t[0].entries.len() == 2 && t[0].entries.iter().all(|e| !e.away), "{t:?}");
        let t = titles(&[Found { away: false, ..large }, files[1].clone(), files[2].clone()]);
        assert!(t[0].entries[0].path.contains("\\a\\"), "the larger one otherwise");
    }

    #[test]
    fn a_slow_drive_does_not_hold_up_the_window() {
        let limit = std::time::Duration::from_millis(50);
        assert_eq!(within(limit, || 1), Some(1));
        let began = std::time::Instant::now();
        assert_eq!(within(limit, || std::thread::sleep(std::time::Duration::from_secs(3))), None);
        assert!(began.elapsed().as_secs_f32() < 1.0);
    }

    #[test]
    fn own_names_are_used_everywhere() {
        let files = ["Zed\\Zed Show - S01E01.mkv", "Zed\\Zed Show - Last Part - S02E01.mkv"].map(found);
        let t = titles(&files).remove(0);
        assert_eq!((t.name.as_str(), t.keys.len()), ("Zed Show", 2));
        rename(&t, " \u{647}\u{62c}\u{648}\u{645} ");
        let n = titles(&files).remove(0);
        assert_eq!((n.name.as_str(), n.original.as_str()), ("\u{647}\u{62c}\u{648}\u{645}", "zed show"));
        assert_eq!(crate::history::group(&files[1].path).1, "\u{647}\u{62c}\u{648}\u{645}", "also for the season with a longer name");
        rename(&t, "");
        assert_eq!(titles(&files)[0].name, "Zed Show");
    }

    #[test]
    fn copies_and_leftovers_do_not_replace_an_episode() {
        assert!(unfinished(Path::new("Kite - S01E01 (1080p)_chf3_temp.mov")) && !unfinished(Path::new("Contempt.mkv")));
        let t = titles(&["S\\A - S01E01 - One.mkv", "S\\A - S01E01 - One.mp4", "S\\A - S01E13.5 - Since That Day.mkv"].map(found));
        assert_eq!(t[0].entries.len(), 2);
        assert_eq!((t[0].entries[1].main.as_str(), t[0].entries[1].title.as_str()), ("Recap", "Since That Day"));
    }

    #[test]
    fn goes_on_where_it_was_left() {
        let t = &titles(&["S\\A.S01E01.mkv", "S\\A.S01E02.mkv", "S\\A.S01E03.mkv"].map(found))[0];
        let seen = |l: &[(usize, f64, u64)]| l.iter().map(|(i, time, at)| (t.entries[*i].path.clone(), crate::history::Seen { path: t.entries[*i].path.clone(), time: *time, duration: 1000.0, at: *at })).collect::<HashMap<_, _>>();
        assert_eq!(next_up(t, &seen(&[])), (0, None));
        assert_eq!(next_up(t, &seen(&[(0, 990.0, 1)])), (1, None));
        assert_eq!(next_up(t, &seen(&[(0, 990.0, 1), (1, 500.0, 2)])), (1, Some(0.5)));
        assert_eq!(next_up(t, &seen(&[(2, 990.0, 5)])), (0, None), "starts over");
        assert_eq!(next_up(t, &seen(&[(0, 990.0, 5), (1, 990.0, 0)])), (2, None), "marked ones are passed over");
        assert_eq!(next_up(t, &seen(&[(0, 990.0, 0), (1, 990.0, 0)])), (2, None));
    }
}
