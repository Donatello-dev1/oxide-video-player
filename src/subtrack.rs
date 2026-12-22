//! Which subtitles are shown, when and how, remembered for each series.
use crate::episodes;
use crate::media::Track;
use crate::store::Kept;
use crate::subs::{self, SubItem};
use crate::subsync::{self, Fit, Speech};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How far subtitles can be scaled.
pub const SIZES: std::ops::RangeInclusive<f32> = 0.3..=3.0;

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Style {
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub color: [u8; 3],
    pub outline: f32,
    pub outline_color: [u8; 3],
    pub shadow: f32,
    /// Darkness of a box behind the text.
    pub back: f32,
    /// 0 at the bottom, 1 at the top.
    pub height: f32,
    /// Respect colours, fonts and places given by the file.
    pub file_style: bool,
    /// Leave out [sounds] and speaker names.
    pub hide_sounds: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            font: "Segoe UI".into(),
            size: 1.0,
            bold: true,
            color: [255; 3],
            outline: 1.0,
            outline_color: [0; 3],
            shadow: 0.0,
            back: 0.0,
            height: 0.0,
            file_style: true,
            hide_sounds: false,
        }
    }
}

/// Shown time = file time * scale + offset.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Debug)]
pub struct Timing {
    pub offset: f64,
    pub scale: f64,
}

impl Default for Timing {
    fn default() -> Self {
        Self { offset: 0.0, scale: 1.0 }
    }
}

impl Timing {
    pub fn shown(&self, t: f64) -> f64 {
        t * self.scale + self.offset
    }
    pub fn in_file(&self, t: f64) -> f64 {
        (t - self.offset) / self.scale
    }
    /// The timing that moves what is shown at `from` to `to` while what is shown at `fixed` stays.
    pub fn stretched(&self, fixed: f64, from: f64, to: f64) -> Self {
        let (a, b) = (self.in_file(fixed), self.in_file(from));
        if (b - a).abs() < 1.0 {
            return *self;
        }
        let scale = ((to - fixed) / (b - a)).clamp(0.8, 1.25);
        Self { scale, offset: fixed - a * scale }
    }
}

/// A choice in terms that also fit the next episode.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub enum Choice {
    Off,
    /// Name of a track inside the film.
    Inside(String),
    /// A file, by what its name has besides the episode, and the folder when that is away from the film.
    File {
        tag: String,
        language: String,
        #[serde(default)]
        from: Option<PathBuf>,
    },
}

impl Choice {
    fn id(&self) -> String {
        match self {
            Choice::Off => "off".into(),
            Choice::Inside(n) => format!("inside:{n}"),
            // Downloads often carry the title of each episode in their names, so the folder says more.
            Choice::File { language, from: Some(d), .. } => format!("folder:{}:{language}", d.display()),
            Choice::File { tag, .. } => format!("file:{tag}"),
        }
    }
}

/// A sound track in terms that also fit the next episode, where its position may differ.
#[derive(Clone, PartialEq, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct AudioChoice {
    language: String,
    name: String,
    place: usize,
}

impl AudioChoice {
    fn of(tracks: &[Track], index: i32) -> Option<Self> {
        let place = tracks.iter().position(|t| t.index == index)?;
        Some(Self { language: tracks[place].language.clone(), name: tracks[place].name.clone(), place })
    }

    /// The same track in another file, or `None` when there is nothing like it.
    fn find(&self, tracks: &[Track]) -> Option<i32> {
        let named = |t: &&Track| !self.name.is_empty() && t.name == self.name;
        let found = if self.language.is_empty() {
            tracks.iter().find(named).or_else(|| tracks.get(self.place).filter(|t| t.language.is_empty()))
        } else {
            // A language can come twice, such as with a commentary.
            let same = || tracks.iter().filter(|t| t.language == self.language);
            same().find(named).or_else(|| same().next())
        };
        found.map(|t| t.index)
    }
}

/// What is remembered for one series or film.
#[derive(Clone, PartialEq, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct Prefs {
    pub main: Option<Choice>,
    pub second: Option<Choice>,
    audio: Option<AudioChoice>,
    shape: crate::shape::Shape,
    /// By subtitle, as two translations are rarely off by the same amount.
    timings: HashMap<String, Timing>,
    /// What the speech said, by subtitle and episode.
    spoken: HashMap<String, HashMap<String, Spoken>>,
    /// Subtitles whose timing the user has set for the series. The speech has no say in them.
    /// Older versions also listed those matched with the button, under another name.
    #[serde(rename = "set_by_hand")]
    by_hand: std::collections::BTreeSet<String>,
    /// For subtitles without a timing of their own yet.
    pub start: Timing,
    /// Episodes that need something else than the rest of the series.
    episodes: HashMap<String, Timing>,
    style: Option<Style>,
    /// Text encoding picked by the user, 0 to guess.
    codepage: u32,
    /// The very file added by hand to a film, whose name may have nothing in common with it.
    added: HashMap<String, PathBuf>,
    /// Where subtitle files were picked by hand.
    folders: Vec<PathBuf>,
}

/// The outcome of comparing one subtitle with the sound of one episode.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
struct Spoken {
    /// `None` when the speech left it open.
    timing: Option<Timing>,
    /// The sound track listened to; a dub speaks at slightly other moments.
    sound: Option<i32>,
    /// Tells whether the lines are still the same.
    print: u64,
}

/// Who decides about the timing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Keep {
    /// The speech, for every episode on its own.
    Speech,
    /// The user, for all episodes alike.
    Series,
    /// The user, for this one.
    Episode,
}

/// Parts of the automatic subtitles that can be switched off one by one.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Look into zip, rar and 7z files.
    pub archives: bool,
    /// Also for films, OVAs and specials.
    pub extras: bool,
    /// Time the subtitles of every episode by its speech.
    pub check: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { archives: true, extras: true, check: true }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    style: Style,
    /// Subtitles come on by themselves. Otherwise every film starts without, whatever was chosen before.
    auto: bool,
    options: Options,
    /// The language to look for first; `None` goes by the keyboards that are installed.
    language: Option<String>,
    series: HashMap<String, Prefs>,
}

#[derive(Clone, PartialEq)]
pub struct General {
    pub auto: bool,
    pub language: String,
    pub options: Options,
    pub style: Style,
}

impl Default for General {
    fn default() -> Self {
        Self { auto: true, language: languages().first().cloned().unwrap_or_default(), options: Options::default(), style: Style::default() }
    }
}

impl Default for Saved {
    fn default() -> Self {
        Self { style: Style::default(), auto: true, options: Options::default(), language: None, series: HashMap::new() }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Inside(i32),
    File(PathBuf),
}

#[derive(Clone, PartialEq, Debug)]
pub struct SubFile {
    pub path: PathBuf,
    pub label: String,
    tag: String,
    language: String,
    /// Away from the film, such as among the downloads.
    far: bool,
}

/// Subtitles that are switched on.
#[derive(Clone)]
pub struct Loaded {
    pub source: Source,
    pub label: String,
    choice: Choice,
    /// Every line, once read. Until then an embedded track shows lines as they are played.
    pub items: Option<Arc<Vec<SubItem>>>,
}

/// Work on another thread that ends early when dropped.
struct Task<T> {
    result: Receiver<T>,
    stop: Arc<AtomicBool>,
}
impl<T: Send + 'static> Task<T> {
    fn new(f: impl FnOnce(&Arc<AtomicBool>) -> T + Send + 'static) -> Self {
        let (tx, result) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let _ = tx.send(f(&s));
        });
        Self { result, stop }
    }
    fn take(&self) -> Option<T> {
        self.result.try_recv().ok()
    }
}
impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

type Lines = Result<Vec<SubItem>>;

/// So many lines may begin after one that is still to be seen, such as a sign that stays through a whole song.
pub const BACK: usize = 4000;

pub struct Subtitles {
    saved: Saved,
    /// The same as it was last read or written, to tell what was changed since.
    kept: Saved,
    file: Option<Kept>,
    changed: Option<Instant>,
    path: PathBuf,
    key: String,
    /// Name of the series or film the settings belong to.
    pub title: String,
    pub series: bool,
    pub files: Vec<SubFile>,
    /// Folders to look through for subtitles that are not next to the film.
    pub places: Vec<PathBuf>,
    /// Where subtitles from archives in those folders are put.
    pub unpacked: Option<PathBuf>,
    pub inside: Vec<Track>,
    /// First and second subtitles.
    pub on: [Option<Loaded>; 2],
    reading: [Option<Task<Lines>>; 2],
    searching: Option<Task<Vec<SubFile>>>,
    /// The subtitles in an archive that was added by hand, while it is being unpacked.
    unpacking: Option<Task<Vec<PathBuf>>>,
    inside_default: Option<i32>,
    /// Pictures per second of the film; some files count them.
    pub fps: f64,
    pub speech: Option<Arc<Speech>>,
    /// The sound track that is heard.
    sound: Option<i32>,
    listening: Option<Task<Option<Speech>>>,
    matching: Option<Task<Option<Fit>>>,
    match_wanted: bool,
    /// The same for the second subtitles, which are always left to the speech.
    second_wanted: bool,
    second: Option<Task<Option<Fit>>>,
    /// The match was not asked for.
    checking: bool,
    /// Timing changes apply to this episode only.
    only_here: bool,
    /// Moment that stays put while the rest is stretched.
    pub anchor: Option<f64>,
    /// Set while drift is being corrected in steps: the timing to return to on cancelling.
    pub drift: Option<Timing>,
    undo: Vec<Timing>,
    /// When the user last moved something.
    adjusted: Option<Instant>,
    pub message: Option<String>,
    /// Set when subtitles the user picked have been read, to tell what came of it.
    pub ready: bool,
    picked: bool,
    /// The user has chosen during this film; nothing may change that by itself.
    manual: bool,
    /// Why another file than the given one is used.
    note: Option<String>,
}

impl Subtitles {
    /// `folder` holds the remembered settings; without one they last until the player closes.
    pub fn new(folder: Option<PathBuf>) -> Self {
        let mut file = folder.map(|f| Kept::new(f.join("subtitles.json")));
        let saved: Saved = file.as_mut().and_then(|f| f.read()).unwrap_or_default();
        Self {
            kept: saved.clone(),
            saved,
            file,
            changed: None,
            path: PathBuf::new(),
            key: String::new(),
            title: String::new(),
            series: false,
            files: vec![],
            places: vec![],
            unpacked: None,
            inside: vec![],
            on: [None, None],
            reading: [None, None],
            searching: None,
            unpacking: None,
            inside_default: None,
            fps: 0.0,
            speech: None,
            sound: None,
            listening: None,
            matching: None,
            match_wanted: false,
            second_wanted: false,
            second: None,
            checking: false,
            only_here: false,
            anchor: None,
            drift: None,
            undo: vec![],
            adjusted: None,
            message: None,
            ready: false,
            picked: false,
            manual: false,
            note: None,
        }
    }

    /// Takes over the single delay and size that older versions kept for everything.
    pub fn adopt(&mut self, last_watched: Option<&str>, delay: f32, size: f32) {
        if size != 1.0 {
            self.saved.style.size = size;
        }
        if let Some(p) = last_watched.filter(|_| delay != 0.0) {
            self.saved.series.entry(identity(Path::new(p)).0).or_default().start.offset = delay as f64;
        }
        self.changed = Some(Instant::now());
        self.save();
    }

    pub fn open(&mut self, path: &str, inside: &[Track], inside_default: Option<i32>) {
        self.close();
        if let Some(now) = self.file.as_mut().and_then(|f| f.news::<Saved>()) {
            (self.kept, self.saved) = (now.clone(), now); // set in another window
        }
        self.manual &= self.path == Path::new(path); // the same film opened again, as after a driver restart
        self.path = path.into();
        (self.key, self.title, self.series) = identity(&self.path);
        self.inside = inside.to_vec();
        self.inside_default = inside_default;
        self.only_here = self.prefs().episodes.contains_key(path);
        self.search();
    }

    fn search(&mut self) {
        if self.path.to_string_lossy().contains("://") {
            return self.files_found(vec![]);
        }
        let (p, folders, places, o) = (self.path.clone(), self.prefs().folders.clone(), self.places.clone(), self.saved.options);
        let cache = self.unpacked.clone().filter(|_| o.archives);
        self.searching = Some(Task::new(move |_| find_all(&p, &folders, &places, cache.as_deref(), o.extras)));
    }

    pub fn options(&self) -> Options {
        self.saved.options
    }

    pub fn set_options(&mut self, o: Options) {
        let check = o.check && !self.saved.options.check;
        let look = (o.archives, o.extras) != (self.saved.options.archives, self.saved.options.extras);
        self.saved.options = o;
        self.changed = Some(Instant::now());
        if look && !self.key.is_empty() {
            if !self.manual {
                (self.on, self.reading) = ([None, None], [None, None]);
                (self.matching, self.match_wanted, self.checking) = (None, false, false);
            }
            // What is in use stays listed even when it would not be found any more.
            let used: Vec<PathBuf> = self.on.iter().flatten().filter_map(|l| if let Source::File(f) = &l.source { Some(f.clone()) } else { None }).collect();
            self.files.retain(|f| used.contains(&f.path));
            self.search();
        }
        if check {
            self.check();
            self.check_second();
        }
    }

    /// The sound track that is heard from now on.
    pub fn set_sound(&mut self, track: Option<i32>) {
        if std::mem::replace(&mut self.sound, track) == track {
            return;
        }
        (self.speech, self.listening, self.matching, self.second) = (None, None, None, None);
        if std::mem::take(&mut self.match_wanted) && !self.checking {
            self.match_speech();
        } else {
            self.check();
        }
        self.check_second();
    }

    /// Under which name picture settings are kept: each series has its own, and all films together.
    pub fn picture_key(&self) -> Option<String> {
        (!self.key.is_empty()).then(|| if self.series { self.key.clone() } else { "*films".into() })
    }

    /// How the picture sits in the window, for the whole series.
    pub fn shape(&self) -> crate::shape::Shape {
        self.saved.series.get(&self.key).map(|p| p.shape).unwrap_or_default()
    }

    pub fn set_shape(&mut self, s: crate::shape::Shape) {
        self.edit(|p| p.shape = s);
    }

    /// Keeps the sound track the user picked for the whole series.
    pub fn remember_audio(&mut self, tracks: &[Track], index: i32) {
        if let Some(c) = AudioChoice::of(tracks, index) {
            self.edit(|p| p.audio = Some(c));
        }
    }

    /// The track picked earlier for this series, as found in this file.
    pub fn remembered_audio(&self, tracks: &[Track]) -> Option<i32> {
        self.saved.series.get(&self.key)?.audio.as_ref()?.find(tracks)
    }

    pub fn close(&mut self) {
        self.save();
        self.key.clear();
        self.files.clear();
        self.inside.clear();
        self.on = [None, None];
        self.reading = [None, None];
        (self.searching, self.listening, self.matching, self.speech) = (None, None, None, None);
        self.unpacking = None;
        (self.second_wanted, self.second) = (false, None);
        (self.match_wanted, self.checking) = (false, false);
        (self.anchor, self.drift) = (None, None);
        self.undo.clear();
    }

    fn prefs(&self) -> Prefs {
        self.saved.series.get(&self.key).cloned().unwrap_or_default()
    }

    fn edit(&mut self, f: impl FnOnce(&mut Prefs)) {
        if !self.key.is_empty() {
            f(self.saved.series.entry(self.key.clone()).or_default());
            self.changed = Some(Instant::now());
        }
    }

    fn save(&mut self) {
        if self.changed.take().is_none() {
            return;
        }
        let Some(f) = &mut self.file else { return };
        crate::store::alone(|| {
            // Another window may have set something since, for this series or others.
            if let Some(both) = f.news().and_then(|now| crate::store::together(&self.kept, &self.saved, now)) {
                self.saved = both;
            }
            f.write(&self.saved);
        });
        self.kept = self.saved.clone();
    }

    /// Picks up finished background work. Call once per frame.
    pub fn update(&mut self) {
        if self.changed.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
            self.save();
        }
        if let Some(f) = self.searching.as_ref().and_then(|t| t.take()) {
            self.searching = None;
            self.files_found(f);
        }
        if let Some(all) = self.unpacking.as_ref().and_then(|t| t.take()) {
            self.unpacking = None;
            match self.packed(&all) {
                Some(f) => self.add(&f),
                None => self.message = Some("No subtitles for this film were found in it".into()),
            }
        }
        for i in 0..2 {
            if let Some(r) = self.reading[i].as_ref().and_then(|t| t.take()) {
                self.reading[i] = None;
                match (r, &mut self.on[i]) {
                    (Ok(v), Some(l)) => {
                        l.items = Some(Arc::new(v));
                        self.ready |= std::mem::take(&mut self.picked);
                        if i == 0 { self.check() } else { self.check_second() }
                    }
                    (Err(e), Some(l)) if matches!(l.source, Source::File(_)) => {
                        self.message = Some(format!("{}: {e}", l.label));
                        self.on[i] = None;
                    }
                    _ => {}
                }
            }
        }
        if let Some(s) = self.listening.as_ref().and_then(|t| t.take()) {
            self.listening = None;
            self.speech = s.map(Arc::new);
            self.second_wanted &= self.speech.is_some();
            if self.speech.is_none() && self.match_wanted {
                self.match_wanted = false;
                if std::mem::take(&mut self.checking) {
                    return self.heard(None, false);
                }
                self.message = Some("The sound of this film could not be read".into());
            }
        }
        if self.second_wanted && self.second.is_none() {
            if let (Some(s), Some(items)) = (self.speech.clone(), self.lines(1)) {
                self.second = Some(Task::new(move |_| subsync::fit(&s, &items, 60.0)));
            }
        }
        if let Some(f) = self.second.as_ref().and_then(|t| t.take()) {
            (self.second, self.second_wanted) = (None, false);
            if let (Some(id), Some(items)) = (self.id_of(1), self.lines(1)) {
                let usual = self.usual(&id);
                let timing = f.filter(|f| f.certainty >= needed(f, usual)).map(|f| Timing { offset: f.offset, scale: f.scale });
                self.store_spoken(id, timing, &items);
            }
        }
        // Switched off by now, or never on: there is nothing to compare with the speech.
        if self.match_wanted && self.searching.is_none() && self.reading[0].is_none() && self.lines(0).is_none() {
            self.match_wanted = false;
            if !std::mem::take(&mut self.checking) {
                self.message = Some("Switch subtitles on first (Subtitles menu).".into());
            }
        }
        self.second_wanted &= self.lines(1).is_some();
        if self.match_wanted && self.matching.is_none() {
            if let (Some(s), Some(items)) = (self.speech.clone(), self.lines(0)) {
                self.matching = Some(Task::new(move |_| subsync::fit(&s, &items, 60.0)));
            }
        }
        if let Some(f) = self.matching.as_ref().and_then(|t| t.take()) {
            self.matching = None;
            self.match_wanted = false;
            let asked = !std::mem::take(&mut self.checking);
            self.heard(f, asked);
        }
    }

    /// Whether the speech decides where nobody else has.
    fn follows_speech(&self) -> bool {
        self.saved.auto && self.saved.options.check
    }

    fn id(&self) -> Option<String> {
        self.id_of(0)
    }

    fn id_of(&self, slot: usize) -> Option<String> {
        self.on[slot].as_ref().map(|l| l.choice.id())
    }

    /// Whether these lines have been compared with this sound before.
    fn known(&self, slot: usize) -> bool {
        let (Some(id), Some(items)) = (self.id_of(slot), self.lines(slot)) else { return false };
        self.prefs().spoken.get(&id).and_then(|e| e.get(&self.here())).is_some_and(|s| (s.sound, s.print) == (self.sound, print(&items)))
    }

    fn store_spoken(&mut self, id: String, timing: Option<Timing>, items: &[SubItem]) {
        let (path, s) = (self.here(), Spoken { timing, sound: self.sound, print: print(items) });
        self.edit(|p| _ = p.spoken.entry(id).or_default().insert(path, s));
    }

    fn check_second(&mut self) {
        self.second = None;
        self.second_wanted = self.lines(1).is_some() && self.follows_speech() && !self.known(1);
        if self.second_wanted {
            self.want_speech();
            self.second_wanted = self.listening.is_some() || self.speech.is_some();
        }
    }

    fn here(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    /// Compares the subtitles with the sound, unless the user has timed them or it is known already.
    fn check(&mut self) {
        if self.lines(0).is_some() && self.keep() == Keep::Speech && !self.known(0) {
            self.match_speech();
            self.checking = self.match_wanted;
        }
    }

    /// Takes in what the speech said.
    fn heard(&mut self, fit: Option<Fit>, asked: bool) {
        let (Some(id), Some(items)) = (self.id(), self.lines(0)) else { return };
        let (old, usual) = (self.timing(), self.usual(&id));
        let sure = fit.filter(|f| f.certainty >= if asked { subsync::SURE } else { needed(f, usual) }).map(|f| Timing { offset: f.offset, scale: f.scale });
        if asked && sure.is_none() {
            self.message = Some("No clear match with the speech was found. Nothing was changed.".into());
            return;
        }
        if asked && !self.follows_speech() {
            self.set_timing(sure.unwrap());
        } else {
            self.store_spoken(id, sure, &items);
            if asked {
                self.follow();
            }
            if old != self.timing() {
                self.adjusted = None;
                self.undo.push(old);
            }
        }
        let (now, by) = (self.timing(), self.timing().shown(60.0) - old.shown(60.0));
        if asked {
            self.message = Some(format!("Matched to the speech: {:+.2} s", now.offset));
        } else if [60.0, 1200.0].iter().any(|t| (now.shown(*t) - old.shown(*t)).abs() >= 0.4) {
            self.message = Some(format!("Subtitles of this episode moved by {by:+.1} s to fit the speech"));
        }
    }

    /// Leaves the timing to the speech.
    fn follow(&mut self) {
        let (id, path) = (self.id(), self.here());
        self.only_here = false;
        self.edit(|p| {
            p.episodes.remove(&path);
            id.map(|i| p.by_hand.remove(&i));
        });
    }

    /// The shift most episodes turned out to need. One alone says nothing about the others.
    fn usual(&self, id: &str) -> Option<f64> {
        let all = self.saved.series.get(&self.key)?.spoken.get(id)?;
        let mut v: Vec<f64> = all.values().filter_map(|s| s.timing).filter(|t| t.scale == 1.0).map(|t| t.offset).collect();
        v.sort_by(f64::total_cmp);
        let middle = *v.get(v.len() / 2)?;
        let near = v.iter().filter(|o| (**o - middle).abs() <= 0.3).count();
        (near >= 2 && near * 2 > v.len()).then_some(middle)
    }

    /// Whether the speech has been heard for what is shown, and if it was clear.
    pub fn spoken(&self) -> Option<bool> {
        let s = self.saved.series.get(&self.key)?.spoken.get(&self.id()?)?.get(&self.here())?;
        Some(s.timing.is_some())
    }

    pub fn busy(&self) -> bool {
        self.searching.is_some() || self.unpacking.is_some() || self.reading.iter().any(|r| r.is_some()) || self.listening.is_some() || self.match_wanted || self.second_wanted
    }

    /// Switches on what was used last for this series.
    fn files_found(&mut self, files: Vec<SubFile>) {
        // Anything added by hand in the meantime stays.
        let added = std::mem::replace(&mut self.files, files);
        for f in added {
            if !self.files.iter().any(|x| x.path == f.path) {
                self.files.push(f);
            }
        }
        if !self.saved.auto && !self.manual {
            return;
        }
        let prefs = self.prefs();
        if let Some(f) = prefs.added.get(&self.here()).filter(|f| f.is_file()) {
            if !self.files.iter().any(|x| x.path == *f) {
                self.files.push(describe(f, &self.path));
            }
            if self.on[0].is_none() {
                self.turn_on(0, Source::File(f.clone()));
            }
        }
        for (slot, choice) in [(0, &prefs.main), (1, &prefs.second)] {
            if self.on[slot].is_some() {
                continue;
            }
            let source = match choice {
                Some(Choice::Off) => None,
                Some(Choice::Inside(n)) => {
                    // The same track may have another number in the next episode.
                    let bare = |l: &str| l.split_once(": ").map_or(l.to_string(), |x| x.1.to_string());
                    let same = self.inside.iter().find(|t| t.label == *n).or_else(|| self.inside.iter().find(|t| bare(&t.label) == bare(n)));
                    same.map(|t| Source::Inside(t.index)).or_else(|| self.automatic(slot))
                }
                Some(Choice::File { tag, language, from }) => {
                    let there = |f: &&SubFile| from.is_some() && f.path.parent() == from.as_deref();
                    let find = |test: &dyn Fn(&&SubFile) -> bool| self.files.iter().find(|f| test(f));
                    let same = find(&|f| there(f) && f.tag == *tag).or_else(|| find(&|f| there(f) && f.language == *language)).or_else(|| find(&|f| f.tag == *tag));
                    let same = same.or_else(|| find(&|f| !language.is_empty() && f.language == *language));
                    same.map(|f| Source::File(f.path.clone())).or_else(|| self.automatic(slot))
                }
                None if slot == 0 && self.automatic(0).is_some() => {
                    self.picked = true; // say what appeared by itself
                    self.automatic(0)
                }
                // Nothing chosen yet: a file named after the film, else the track the film marks as default.
                None if slot == 0 => {
                    let stem = self.path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                    let beside = self.files.iter().find(|f| f.path.parent() == self.path.parent() && f.path.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with(&stem)));
                    beside.map(|f| Source::File(f.path.clone())).or(self.inside_default.map(Source::Inside))
                }
                None => None,
            };
            if let Some(s) = source {
                self.turn_on(slot, s);
            }
        }
    }

    fn automatic(&self, slot: usize) -> Option<Source> {
        if slot != 0 || !self.saved.auto {
            return None;
        }
        let mut wanted: Vec<String> = self.saved.language.iter().cloned().collect();
        wanted.extend(languages().into_iter().filter(|l| Some(l) != self.saved.language.as_ref()));
        automatic(&self.files, &self.inside, &self.path, &wanted).map(|x| x.0)
    }

    /// Whether subtitles come on by themselves, and the language looked for first.
    pub fn auto(&self) -> (bool, String) {
        (self.saved.auto, self.saved.language.clone().unwrap_or_else(|| languages().first().cloned().unwrap_or_default()))
    }

    pub fn set_auto(&mut self, on: bool, language: String) {
        self.saved.auto = on;
        self.saved.language = Some(language);
        self.changed = Some(Instant::now());
        // Takes effect at once, unless the user has decided for this film.
        if !self.manual {
            (self.on, self.reading) = ([None, None], [None, None]);
            (self.matching, self.match_wanted, self.checking) = (None, false, false);
            if self.searching.is_none() {
                let files = std::mem::take(&mut self.files);
                self.files_found(files);
            }
        }
    }

    fn turn_on(&mut self, slot: usize, source: Source) {
        let (label, choice) = match &source {
            Source::Inside(i) => {
                let n = self.inside.iter().find(|t| t.index == *i).map(|t| t.label.clone()).unwrap_or_default();
                (n.clone(), Choice::Inside(n))
            }
            Source::File(p) => {
                let f = self.files.iter().find(|f| f.path == *p).cloned().unwrap_or_else(|| describe(p, &self.path));
                (f.label.clone(), Choice::File { from: f.path.parent().filter(|_| f.far).map(Path::to_path_buf), tag: f.tag, language: f.language })
            }
        };
        let (film, s, codepage) = (self.path.clone(), source.clone(), (self.prefs().codepage, self.fps));
        self.reading[slot] = (!crate::disc::stream(&film.to_string_lossy()) || matches!(s, Source::File(_))).then(|| {
            Task::new(move |stop| match s {
                Source::Inside(i) => subs::extract(&film, i, stop),
                Source::File(p) => subs::load(&p, codepage.0, codepage.1, stop),
            })
        });
        self.on[slot] = Some(Loaded { source, label, choice, items: None });
    }

    /// The user's choice, remembered for the series. `None` switches off.
    pub fn choose(&mut self, slot: usize, source: Option<Source>) {
        self.manual = true;
        self.on[slot] = None;
        self.reading[slot] = None;
        if slot == 0 {
            self.undo.clear();
            (self.anchor, self.drift) = (None, None);
        }
        let choice = match source {
            Some(s) => {
                self.picked = true;
                self.turn_on(slot, s);
                self.on[slot].as_ref().map(|l| l.choice.clone())
            }
            None => Some(Choice::Off),
        };
        let film = self.here();
        self.edit(|p| {
            *(if slot == 0 { &mut p.main } else { &mut p.second }) = choice;
            if slot == 0 {
                p.added.remove(&film);
            }
        });
    }

    /// A file picked by hand or dropped on the window.
    pub fn add(&mut self, path: &Path) {
        if self.key.is_empty() {
            self.message = Some("Open a film first, then add its subtitles".into());
            return;
        }
        self.note = None;
        let kind = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ARCHIVES.contains(&kind.as_str()) {
            let (archive, cache) = (path.to_path_buf(), self.unpacked.clone().unwrap_or_else(|| std::env::temp_dir().join(crate::name::FOLDER)));
            self.unpacking = Some(Task::new(move |_| crate::subfind::inside(&archive, &cache)));
            return;
        }
        let mut path = path;
        let (mine, theirs) = (episodes::of(&self.path), belongs_to(path));
        let own;
        if let (Some(a), Some(b)) = (mine, theirs) {
            if b.like(&a) && (a.number != b.number || (a.season != b.season && b.season != 0 && a.season != 0)) {
                // Easily done in a folder full of episodes: take the same file of the right one.
                match counterpart(path, &self.path) {
                    Some(p) => {
                        self.note = Some(format!("That file is for {}, so the one for {} is used", b.label().to_lowercase(), a.label().to_lowercase()));
                        own = p;
                        path = &own;
                    }
                    None => self.note = Some(format!("Careful: this file seems to be for {}", b.label().to_lowercase())),
                }
            }
        }
        if !self.files.iter().any(|f| f.path == path) {
            self.files.push(describe(path, &self.path));
        }
        if let Some(d) = path.parent().map(Path::to_path_buf) {
            self.edit(|p| {
                if !p.folders.contains(&d) {
                    p.folders.push(d);
                }
            });
        }
        self.choose(0, Some(Source::File(path.into())));
        let (film, file) = (self.here(), path.to_path_buf());
        self.edit(|p| _ = p.added.insert(film, file));
    }

    /// The file for this film among all those of an archive.
    fn packed(&self, all: &[PathBuf]) -> Option<PathBuf> {
        let fits = |f: &&PathBuf| match (episodes::of(&self.path), belongs_to(f)) {
            (Some(a), Some(b)) => a.number == b.number && (a.season == b.season || a.season == 0 || b.season == 0),
            _ => all.len() <= 12, // several languages of one film, rather than a season without numbers
        };
        let mut v: Vec<&PathBuf> = all.iter().filter(fits).collect();
        let (first, others) = (self.auto().1, languages());
        v.sort_by_key(|f| {
            let l = describe(f, &self.path).language;
            if l == first { 0 } else { 1 + others.iter().position(|o| *o == l).unwrap_or(others.len()) }
        });
        v.first().map(|f| f.to_path_buf())
    }

    /// What to say once picked subtitles are there. `t` is the playing position.
    pub fn announce(&mut self, t: f64) -> Option<String> {
        if !std::mem::take(&mut self.ready) {
            return None;
        }
        let l = self.on[0].as_ref()?;
        let n = l.items.as_ref()?.len();
        let next = match self.line_start(t, true) {
            _ if !self.showing(0, t, &[]).is_empty() => String::new(),
            Some(at) => format!(", next line at {}", crate::player::clock_text(at)),
            None => ", none after this point".into(),
        };
        let head = self.note.take().map_or(String::new(), |n| format!("{n}\n"));
        Some(format!("{head}Subtitles on: {} ({n} lines{next})", l.label))
    }

    pub fn codepage(&self) -> u32 {
        self.saved.series.get(&self.key).map_or(0, |p| p.codepage)
    }

    /// Reads the files again in another text encoding, kept for the series.
    pub fn set_codepage(&mut self, c: u32) {
        self.edit(|p| p.codepage = c);
        for slot in 0..2 {
            if let Some(s) = self.on[slot].as_ref().map(|l| l.source.clone()) {
                self.turn_on(slot, s);
            }
        }
    }

    /// The moment of the subtitle file that belongs to film time `t`.
    pub fn in_file(&self, slot: usize, t: f64) -> f64 {
        self.timing_of(slot).in_file(t)
    }

    /// Index of the embedded track that the reader should decode while playing.
    pub fn live_track(&self) -> Option<i32> {
        let l = self.on[0].as_ref()?;
        match l.source {
            Source::Inside(i) if l.items.is_none() => Some(i),
            _ => None,
        }
    }

    pub fn lines(&self, slot: usize) -> Option<Arc<Vec<SubItem>>> {
        self.on[slot].as_ref()?.items.clone()
    }

    pub fn timing_of(&self, slot: usize) -> Timing {
        let Some(p) = self.saved.series.get(&self.key) else { return Timing::default() };
        let path = self.here();
        if slot == 0 {
            if let Some(t) = p.episodes.get(&path) {
                return *t;
            }
        }
        let Some(id) = self.on[slot].as_ref().map(|l| l.choice.id()) else { return p.start };
        if self.follows_speech() && !p.by_hand.contains(&id) {
            let heard = p.spoken.get(&id).and_then(|e| e.get(&path)).and_then(|s| s.timing);
            if let Some(t) = heard.or_else(|| self.usual(&id).map(|offset| Timing { offset, scale: 1.0 })) {
                return t;
            }
        }
        p.timings.get(&id).copied().unwrap_or(p.start)
    }

    pub fn timing(&self) -> Timing {
        self.timing_of(0)
    }

    /// The user's own timing. It stays until the user says otherwise.
    pub fn set_timing(&mut self, t: Timing) {
        if self.on[0].is_none() {
            return; // nothing to time
        }
        // A check that is still running would undo it.
        if std::mem::take(&mut self.checking) {
            (self.match_wanted, self.matching) = (false, None);
        }
        // One undo step per second of adjusting, not one per pixel dragged.
        let old = self.timing();
        if old != t && !self.adjusted.is_some_and(|c| c.elapsed() < Duration::from_millis(900) && !self.undo.is_empty()) {
            self.undo.push(old);
        }
        self.adjusted = Some(Instant::now());
        self.store_timing(t);
    }

    fn store_timing(&mut self, t: Timing) {
        let (path, Some(id), only) = (self.here(), self.id(), self.only_here) else { return };
        self.edit(|p| {
            if only {
                p.episodes.insert(path, t);
            } else {
                p.timings.insert(id.clone(), t);
                p.by_hand.insert(id);
            }
        });
    }

    /// Returns to an earlier timing, and to the speech when it came from there.
    fn put_back(&mut self, t: Timing) {
        let heard = self.id().and_then(|id| self.prefs().spoken.get(&id)?.get(&self.here())?.timing);
        if self.follows_speech() && heard == Some(t) { self.follow() } else { self.store_timing(t) }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) {
        self.adjusted = None;
        if let Some(t) = self.undo.pop() {
            self.put_back(t);
        }
    }

    /// Moves the subtitles; positive is later.
    pub fn nudge(&mut self, by: f64) {
        let t = self.timing();
        self.set_timing(Timing { offset: t.offset + by, ..t });
    }

    /// Drags what is shown at `at` by `by` seconds: everything moves, or stretches when one moment is pinned.
    pub fn drag(&mut self, at: f64, by: f64) {
        let t = self.timing();
        self.set_timing(match self.anchor {
            Some(a) if (at - a).abs() > 5.0 => t.stretched(a, at, at + by),
            Some(_) => t,
            None => Timing { offset: t.offset + by, ..t },
        });
    }

    /// Ends the correction of drift. Returns whether it changed anything.
    pub fn end_drift(&mut self, keep: bool) -> bool {
        self.anchor = None;
        let Some(old) = self.drift.take() else { return false };
        if !keep && old != self.timing() {
            self.put_back(old);
        }
        keep && old != self.timing()
    }

    pub fn keep(&self) -> Keep {
        let by_hand = || self.id().is_some_and(|id| self.prefs().by_hand.contains(&id));
        if self.only_here {
            Keep::Episode
        } else if self.follows_speech() && !by_hand() {
            Keep::Speech
        } else {
            Keep::Series
        }
    }

    /// Whether the timing can be left to the speech at all.
    pub fn can_follow(&self) -> bool {
        self.follows_speech()
    }

    pub fn set_keep(&mut self, k: Keep) {
        let now = self.timing();
        match k {
            Keep::Speech => {
                self.follow();
                self.check();
            }
            Keep::Episode => {
                self.only_here = true;
                self.store_timing(now);
            }
            Keep::Series => {
                // Back to the timing of the series if it has one, else this becomes it.
                let path = self.here();
                self.only_here = false;
                self.edit(|p| _ = p.episodes.remove(&path));
                if !self.id().is_some_and(|id| self.prefs().timings.contains_key(&id) && self.prefs().by_hand.contains(&id)) {
                    self.store_timing(now);
                }
            }
        }
    }

    /// Reads the sound for the timing strip.
    pub fn want_speech(&mut self) {
        if self.speech.is_none() && self.listening.is_none() && !self.path.as_os_str().is_empty() && !crate::disc::stream(&self.path.to_string_lossy()) {
            let (p, sound) = (self.path.clone(), self.sound);
            self.listening = Some(Task::new(move |stop| subsync::listen(&p, sound, stop).ok()));
        }
    }

    pub fn match_speech(&mut self) {
        self.checking = false;
        self.want_speech();
        self.match_wanted = self.listening.is_some() || self.speech.is_some();
    }

    /// What applies to everything, for the preferences.
    pub fn general(&self) -> General {
        let (auto, language) = self.auto();
        General { auto, language, options: self.saved.options, style: self.saved.style.clone() }
    }

    pub fn set_general(&mut self, g: General) {
        let old = self.general();
        if (g.auto, &g.language) != (old.auto, &old.language) {
            self.set_auto(g.auto, g.language);
        }
        if g.options != old.options {
            self.set_options(g.options);
        }
        if g.style != old.style {
            self.saved.style = g.style;
            self.changed = Some(Instant::now());
        }
    }

    /// Whether this film or series has a look of its own.
    pub fn own_style(&self) -> bool {
        self.saved.series.get(&self.key).is_some_and(|p| p.style.is_some())
    }

    pub fn drop_style(&mut self) {
        self.edit(|p| p.style = None);
    }

    pub fn style(&self) -> Style {
        self.saved.series.get(&self.key).and_then(|p| p.style.clone()).unwrap_or_else(|| self.saved.style.clone())
    }

    /// Whether the subtitles bring fonts or colours of their own.
    pub fn styled(&self) -> bool {
        self.lines(0).is_some_and(|v| v.iter().filter_map(|i| i.look.as_ref()).any(|l| l.outline.is_some() || l.runs.iter().any(|r| r.font.is_some() || r.color.is_some())))
    }

    pub fn set_style(&mut self, s: Style) {
        if self.key.is_empty() {
            self.saved.style = s;
            self.changed = Some(Instant::now());
        } else {
            self.edit(|p| p.style = Some(s));
        }
    }

    /// Makes the text larger or smaller by `steps` of 5%; `None` returns to the normal size. Says what came of it.
    pub fn resize(&mut self, steps: Option<f32>) -> String {
        let mut s = self.style();
        s.size = steps.map_or(1.0, |d| (((s.size * 20.0).round() + d) / 20.0).clamp(*SIZES.start(), *SIZES.end()));
        let text = format!("Subtitle size {:.0}%", s.size * 100.0);
        self.set_style(s);
        if self.on.iter().all(|l| l.is_none()) { format!("{text} (subtitles are off)") } else { text }
    }

    pub fn style_for_all(&mut self) {
        self.saved.style = self.style();
        self.saved.series.values_mut().for_each(|p| p.style = None);
        self.changed = Some(Instant::now());
    }

    /// Lines to show at film time `t`. `live` are those decoded while playing, for a track not fully read yet.
    pub fn showing(&self, slot: usize, t: f64, live: &[SubItem]) -> Vec<SubItem> {
        let Some(l) = &self.on[slot] else { return vec![] };
        let t = self.timing_of(slot).in_file(t);
        let at = |v: &[SubItem]| v[..v.partition_point(|i| i.start <= t)].iter().rev().take(BACK).filter(|i| t < i.end).cloned().collect::<Vec<_>>();
        let mut v = match &l.items {
            Some(v) => at(v),
            None if slot == 0 && matches!(l.source, Source::Inside(_)) => at(live),
            None => vec![],
        };
        v.reverse();
        v
    }

    /// Film time at which the previous or next line begins.
    pub fn line_start(&self, t: f64, forward: bool) -> Option<f64> {
        let (v, m) = (self.lines(0)?, self.timing());
        let i = if forward { v.partition_point(|x| m.shown(x.start) <= t + 0.15) } else { v.partition_point(|x| m.shown(x.start) < t - 0.6).checked_sub(1)? };
        v.get(i).map(|x| m.shown(x.start))
    }

    /// SubRip text with the corrected times, and a name for it.
    pub fn corrected(&self) -> Option<(String, String)> {
        let (v, t) = (self.lines(0)?, self.timing());
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Some((subs::to_srt(&v, t.offset, t.scale), format!("{stem}.srt")))
    }
}

impl Drop for Subtitles {
    fn drop(&mut self) {
        self.save();
    }
}

fn identity(p: &Path) -> (String, String, bool) {
    match episodes::show(p) {
        Some((k, t)) => (k, t, true),
        None => (p.to_string_lossy().into_owned(), p.file_stem().map(|s| s.to_string_lossy().replace(['.', '_'], " ")).unwrap_or_default(), false),
    }
}

pub const EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi", "sami", "ttml", "dfxp", "mpl2", "txt"];
/// Those taken without being picked; any readme is a .txt.
const OWN: usize = 11;
pub const ARCHIVES: [&str; 3] = ["zip", "rar", "7z"];

const LANGUAGES: [(&str, &[&str]); 12] = [
    ("Arabic", &["ar", "ara", "arabic", "عربي", "العربية", "مترجم"]),
    ("English", &["en", "eng", "english"]),
    ("French", &["fr", "fra", "fre", "french"]),
    ("Spanish", &["es", "spa", "spanish"]),
    ("German", &["de", "ger", "deu", "german"]),
    ("Turkish", &["tr", "tur", "turkish"]),
    ("Japanese", &["ja", "jpn", "japanese"]),
    ("Italian", &["it", "ita", "italian"]),
    ("Portuguese", &["pt", "por", "portuguese"]),
    ("Russian", &["ru", "rus", "russian"]),
    ("Korean", &["ko", "kor", "korean"]),
    ("Chinese", &["zh", "chi", "zho", "chinese"]),
];

fn describe(file: &Path, film: &Path) -> SubFile {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let low = name.to_lowercase();
    let stem = film.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let own_folder = file.parent().and_then(|d| d.file_name()).is_some_and(|d| d.to_string_lossy().to_lowercase() == stem);
    let tag = match low.strip_prefix(&stem).filter(|_| !stem.is_empty()) {
        Some(rest) => rest.to_string(),
        None if own_folder => low.clone(),
        // "Show 1x02 AR.srt" and "Show 1x03 AR.srt" become the same thing.
        None => {
            let mut t = String::new();
            for c in low.chars() {
                let c = if c.is_numeric() { '#' } else { c };
                if c != '#' || !t.ends_with('#') {
                    t.push(c);
                }
            }
            t
        }
    };
    let rest = low.strip_prefix(&stem).unwrap_or(&low);
    let words: Vec<&str> = rest.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
    let words = &words[..words.len().saturating_sub(1)]; // the last one is the extension
    let named = LANGUAGES.iter().find(|(_, w)| words.iter().any(|x| w.contains(x))).map_or("", |l| l.0);
    let language = if is_arabic(file) { "Arabic" } else { named };
    let far = film.parent().is_some_and(|d| !d.as_os_str().is_empty() && !file.starts_with(d));
    let label = if own_folder || low.starts_with(&stem) { if language.is_empty() { name.clone() } else { format!("{language} ({})", if own_folder { &name } else { rest }) } } else if far && !language.is_empty() { format!("{language} ({name})") } else { name };
    SubFile { path: file.into(), label, tag, language: language.into(), far }
}

/// Whether the text itself is Arabic; names often do not say.
fn is_arabic(file: &Path) -> bool {
    use std::io::Read;
    let mut b = vec![];
    if !file.extension().is_some_and(|e| ["srt", "ass", "ssa", "vtt", "smi"].contains(&e.to_string_lossy().to_lowercase().as_str())) {
        return false;
    }
    let Ok(f) = std::fs::File::open(file) else { return false };
    let _ = f.take(60_000).read_to_end(&mut b);
    let text = subs::decode_text(&b, 0);
    let arabic = text.chars().filter(|c| ('\u{621}'..='\u{64a}').contains(c)).count();
    let latin = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    arabic > 200 && arabic * 4 > latin
}

/// Languages of the installed keyboards, the user's own before English.
pub fn languages() -> Vec<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};
    let mut list = [HKL::default(); 32];
    let n = unsafe { GetKeyboardLayoutList(Some(&mut list)) }.max(0) as usize;
    let mut out: Vec<String> = vec![];
    for k in &list[..n.min(32)] {
        let name = match k.0 as usize & 0x3ff {
            0x01 => "Arabic",
            0x0c => "French",
            0x0a => "Spanish",
            0x07 => "German",
            0x1f => "Turkish",
            0x11 => "Japanese",
            0x10 => "Italian",
            0x16 => "Portuguese",
            0x19 => "Russian",
            0x12 => "Korean",
            0x04 => "Chinese",
            _ => continue,
        };
        if !out.iter().any(|x| x == name) {
            out.push(name.into());
        }
    }
    out.push("English".into());
    out
}

pub fn language_names() -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().map(|l| l.0)
}

/// What to show when nobody has chosen: the wanted languages in turn, and for each the files next to the film, the
/// tracks inside it, and downloads. With the name of what was found.
pub fn automatic(files: &[SubFile], inside: &[Track], film: &Path, wanted: &[String]) -> Option<(Source, String)> {
    let file = |f: &SubFile| (Source::File(f.path.clone()), f.label.clone());
    let spoken = |t: &&Track, l: &str| LANGUAGES.iter().any(|(n, w)| *n == l && w.contains(&t.language.to_lowercase().as_str()));
    // Tracks with only signs and songs are for those who understand the sound.
    let partial = |t: &Track| ["forced", "forz", "sign", "song", "karaoke", "comment"].iter().any(|w| t.label.to_lowercase().contains(w));
    let stem = film.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    for (i, l) in wanted.iter().enumerate() {
        let near = files.iter().find(|f| !f.far && f.language == *l);
        let track = || inside.iter().find(|t| spoken(t, l) && !partial(t));
        let far = || files.iter().find(|f| f.far && f.language == *l);
        if let Some(x) = near.map(file).or_else(|| track().map(|t| (Source::Inside(t.index), t.label.clone()))).or_else(|| far().map(file)) {
            return Some(x);
        }
        if i == 0 {
            // Named after the film but silent about its language: someone put it there on purpose.
            let own = files.iter().find(|f| !f.far && f.language.is_empty() && f.path.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with(&stem)));
            if own.is_some() {
                return own.map(file);
            }
        }
    }
    None
}

/// The episode a subtitle file is for, from its own name or from the folder it lies in.
fn belongs_to(file: &Path) -> Option<episodes::Episode> {
    let parse = |n: Option<&std::ffi::OsStr>| episodes::parse(&n?.to_string_lossy()).filter(|e| e.named());
    let own = parse(file.file_stem()).filter(|_| describe(file, Path::new("")).language.is_empty() || episodes::parse(&file.file_stem().unwrap_or_default().to_string_lossy()).is_some_and(|e| e.season > 0));
    own.or_else(|| parse(file.parent().and_then(|d| d.file_name())))
}

/// The file that is to `film` what `file` is to its own episode.
fn counterpart(file: &Path, film: &Path) -> Option<PathBuf> {
    let all = find(film, &[file.parent()?.to_path_buf()]);
    let name = file.file_name()?;
    let same_name = all.iter().find(|f| f.path.file_name() == Some(name) && f.path.parent() != file.parent());
    let tag = describe(file, film).tag;
    same_name.or_else(|| all.iter().find(|f| f.tag == tag && f.path != file)).map(|f| f.path.clone())
}

/// Those next to the film first, then the ones that lie among the downloads.
pub fn find_all(film: &Path, folders: &[PathBuf], places: &[PathBuf], cache: Option<&Path>, extras: bool) -> Vec<SubFile> {
    let mut out = find(film, folders);
    // The same download often lies around twice.
    let twin = |p: &Path| Some((p.file_name()?.to_os_string(), std::fs::metadata(p).ok()?.len()));
    let mut known: std::collections::HashSet<_> = out.iter().filter_map(|f| twin(&f.path)).collect();
    for p in crate::subfind::elsewhere(film, places, cache, extras) {
        if twin(&p).is_some_and(|t| known.insert(t)) {
            out.push(describe(&p, film));
        }
    }
    out
}

/// Subtitle files for a film: beside it, in a "Subs" folder, and where the user took others from.
pub fn find(film: &Path, folders: &[PathBuf]) -> Vec<SubFile> {
    let Some(dir) = film.parent() else { return vec![] };
    let stem = film.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let me = episodes::of(film).filter(|_| !episodes::is_extra(&film.file_stem().unwrap_or_default().to_string_lossy()));
    let read = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let is_sub = |p: &Path| p.extension().is_some_and(|e| EXTENSIONS[..OWN].contains(&e.to_string_lossy().to_lowercase().as_str()));
    let mut places = vec![(dir.to_path_buf(), false)];
    for d in read(dir).into_iter().filter(|p| p.is_dir()) {
        let n = d.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ["subs", "sub", "subtitles", "subtitle", "ترجمة", "الترجمة", "ترجمات"].contains(&n.as_str()) {
            for inner in read(&d).into_iter().filter(|p| p.is_dir()) {
                let n = inner.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                if n == stem || (me.is_some() && episodes::parse(&n) == episodes::parse(&stem)) {
                    places.push((inner, true));
                }
            }
            places.push((d, false));
        }
    }
    for f in folders.iter().filter(|f| f.as_path() != dir) {
        // A folder that belongs to one episode says nothing about the others, but its neighbours may.
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match (episodes::parse(&name).filter(|e| e.named()), &me) {
            (Some(e), Some(m)) if e.like(m) => {
                for d in f.parent().map(read).unwrap_or_default().into_iter().filter(|p| p.is_dir()) {
                    let same = d.file_name().and_then(|n| episodes::parse(&n.to_string_lossy())).is_some_and(|x| x.like(m) && (x.season, x.number) == (m.season, m.number));
                    if same && !places.iter().any(|p| p.0 == d) {
                        places.push((d, true));
                    }
                }
            }
            _ => places.push((f.clone(), false)),
        }
    }
    let films = read(dir).iter().filter(|p| crate::player::is_media(p)).count();
    let mut out: Vec<SubFile> = vec![];
    for (d, all) in places {
        let mut list: Vec<PathBuf> = read(&d).into_iter().filter(|p| is_sub(p)).collect();
        list.sort();
        // An .idx belongs to its .sub; one entry is enough.
        let pair: Vec<PathBuf> = list.iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("idx"))).map(|p| p.with_extension("sub")).collect();
        for p in list.into_iter().filter(|p| !pair.contains(p)) {
            let n = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            let same_episode = || {
                let (Some(a), Some(b)) = (&me, episodes::parse(&n)) else { return false };
                // "2_English.srt" counts the tracks of one film, not episodes.
                let track = !b.named() && !describe(&p, film).language.is_empty();
                !track && !episodes::is_extra(&n) && a.number == b.number && (b.season == a.season || b.season == 0 || a.season == 0) && b.like(a)
            };
            if (all || n == stem || n.starts_with(&format!("{stem}.")) || same_episode() || (films == 1 && d == dir)) && !out.iter().any(|f| f.path == p) {
                out.push(describe(&p, film));
            }
        }
    }
    out
}

/// Certainty needed to move subtitles that nobody asked to move. A small shift, or one like that of the other
/// episodes, is likely from the start; a big jump is not.
fn needed(f: &Fit, usual: Option<f64>) -> f32 {
    let likely = f.offset.abs() <= 1.0 || usual.is_some_and(|u| (u - f.offset).abs() <= 0.5);
    if f.scale == 1.0 && likely { subsync::SURE } else if f.offset.abs() > 10.0 { 9.0 } else { 6.0 }
}

fn print(items: &[SubItem]) -> u64 {
    items.iter().fold(items.len() as u64, |h, i| h.wrapping_mul(31).wrapping_add((i.start * 1000.0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(s: &mut Subtitles) {
        for _ in 0..500 {
            s.update();
            if !s.busy() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("still busy");
    }

    #[test]
    fn what_two_windows_set_all_stays() {
        let d = Folder::new("subtitle-windows");
        let (mut one, mut other) = (Subtitles::new(Some(d.0.clone())), Subtitles::new(Some(d.0.clone())));
        let zoom = |s: &mut Subtitles, series: &str, z: f32| {
            s.key = series.into();
            s.edit(|p| p.shape.zoom = z);
            s.save();
        };
        zoom(&mut one, "kite", 1.2);
        zoom(&mut other, "alma", 1.3);
        other.saved.language = Some("Arabic".into());
        zoom(&mut other, "alma", 1.4);
        zoom(&mut one, "kite", 1.5);
        let now = Subtitles::new(Some(d.0.clone())).saved.clone();
        assert_eq!((now.series["kite"].shape.zoom, now.series["alma"].shape.zoom, now.language.as_deref()), (1.5, 1.4, Some("Arabic")));
        // A film opened later has what the other window set for its series.
        zoom(&mut one, "alma", 1.1);
        other.open(&d.put("Alma.S01E01.mkv"), &[], None);
        assert_eq!(other.shape().zoom, 1.1);
        std::fs::remove_dir_all(&d.0).unwrap();
    }

    struct Folder(PathBuf);
    impl Folder {
        fn new(n: &str) -> Self {
            Self(std::env::temp_dir().join(format!("rust-video-player-{n}-{}", std::process::id())))
        }
        fn put(&self, p: &str) -> String {
            let f = self.0.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "1\n00:00:10,000 --> 00:00:12,000\nHello\n\n2\n00:00:20,000 --> 00:00:22,000\nThere\n").unwrap();
            f.to_string_lossy().into_owned()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_long_line_outlasts_many_short_ones() {
        let d = Folder::new("long-line");
        let film = d.put("Film (2001).mkv");
        let mut text = String::from("1\n00:00:01,000 --> 00:10:00,000\nA sign that stays\n");
        for i in 0..600 {
            let t = |s: usize, ms: usize| format!("00:{:02}:{:02},{ms:03}", s / 60, s % 60);
            text += &format!("\n{}\n{} --> {}\nword {i}\n", i + 2, t(i / 2 + 2, i % 2 * 500), t(i / 2 + 2, i % 2 * 500 + 400));
        }
        std::fs::write(d.0.join("Film (2001).srt"), text).unwrap();
        let mut s = Subtitles::new(None);
        s.open(&film, &[], None);
        wait(&mut s);
        let f = s.files[0].path.clone();
        s.choose(0, Some(Source::File(f)));
        wait(&mut s);
        assert_eq!(s.lines(0).unwrap().len(), 601);
        assert_eq!(s.showing(0, 301.2, &[]).iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["A sign that stays", "word 598"]);
    }

    #[test]
    fn without_subtitles_nothing_is_matched_for_ever() {
        let d = Folder::new("nothing-on");
        let film = d.put("Film (2001).mkv");
        let mut s = Subtitles::new(None);
        s.open(&film, &[], None);
        wait(&mut s);
        s.speech = Some(Arc::new(subsync::Speech { level: vec![0.0; 100] }));
        s.match_speech();
        assert!(s.busy());
        wait(&mut s);
        assert_eq!(s.message.as_deref(), Some("Switch subtitles on first (Subtitles menu)."));
        // Switched off while the player compared them on its own: no word about it.
        s.message = None;
        (s.match_wanted, s.checking) = (true, true);
        wait(&mut s);
        assert_eq!((s.message.as_deref(), s.checking), (None, false));
    }

    #[test]
    fn an_archive_with_all_its_fonts_is_not_too_large_when_picked() {
        let d = Folder::new("large-archive");
        let film = d.put("tv/Show.S01E02.mkv");
        (1..=3).for_each(|i| _ = d.put(&format!("pack/Show.S01E0{i}.srt")));
        let mut n = 1u32;
        let noise: Vec<u8> = (0..22_000_000).map(|_| { n = n.wrapping_mul(1664525).wrapping_add(1013904223); (n >> 24) as u8 }).collect();
        std::fs::write(d.0.join("pack/font.ttf"), noise).unwrap();
        let zip = d.0.join("Show.zip");
        let tool = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32").join("tar.exe");
        assert!(std::process::Command::new(tool).arg("-a").arg("-cf").arg(&zip).arg("-C").arg(d.0.join("pack")).arg(".").status().unwrap().success());
        assert!(zip.metadata().unwrap().len() > 20_000_000);
        let mut s = Subtitles::new(None);
        s.unpacked = Some(d.0.join("unpacked"));
        s.open(&film, &[], None);
        wait(&mut s);
        s.add(&zip);
        assert!(s.busy(), "the window goes on meanwhile");
        wait(&mut s);
        assert_eq!(s.on[0].as_ref().map(|l| l.label.as_str()), Some("Show.S01E02.srt"), "{:?}", s.message);
    }

    #[test]
    fn one_adjustment_serves_the_whole_series() {
        let d = Folder::new("series");
        let films: Vec<String> = (1..=3).map(|i| d.put(&format!("Show.S01E0{i}.1080p.mp4"))).collect();
        for i in 1..=3 {
            d.put(&format!("Subs/Show.S01E0{i}.1080p/2_English.srt"));
            d.put(&format!("Subs/Show.S01E0{i}.1080p/3_Arabic.srt"));
        }
        let keep = Some(d.0.join("settings"));
        let mut s = Subtitles::new(keep.clone());
        s.saved.language = Some("Arabic".into());
        s.open(&films[0], &[], None);
        wait(&mut s);
        assert_eq!(s.files.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(), ["English (2_English.srt)", "Arabic (3_Arabic.srt)"]);
        assert_eq!(s.on[0].as_ref().unwrap().label, "Arabic (3_Arabic.srt)", "the wanted language comes on by itself");
        assert!(s.prefs().main.is_none(), "but that is not a choice of the user");
        let arabic = s.files[1].path.clone();
        s.choose(0, Some(Source::File(arabic)));
        s.nudge(-2.8);
        s.set_style(Style { size: 1.4, ..Default::default() });
        wait(&mut s);
        drop(s);
        // Another day, another episode.
        let mut s = Subtitles::new(keep);
        s.open(&films[1], &[], None);
        wait(&mut s);
        assert_eq!(s.on[0].as_ref().unwrap().label, "Arabic (3_Arabic.srt)");
        assert_eq!((s.timing().offset, s.style().size), (-2.8, 1.4));
        assert_eq!(s.showing(0, 8.0, &[])[0].text, "Hello");
        assert!(s.showing(0, 10.0, &[]).is_empty());
        // Another translation starts from zero, and the first one keeps its own timing.
        let english = s.files[0].path.clone();
        s.choose(0, Some(Source::File(english)));
        assert_eq!(s.timing().offset, 0.0);
        let arabic = s.files[1].path.clone();
        s.choose(0, Some(Source::File(arabic)));
        assert_eq!(s.timing().offset, -2.8);
        // An exception for one episode leaves the others alone.
        s.set_keep(Keep::Episode);
        s.nudge(1.0);
        assert!((s.timing().offset + 1.8).abs() < 1e-9);
        s.open(&films[2], &[], None);
        wait(&mut s);
        assert_eq!(s.timing().offset, -2.8);
        s.open(&films[1], &[], None);
        wait(&mut s);
        assert!((s.timing().offset + 1.8).abs() < 1e-9);
        s.set_keep(Keep::Series);
        assert_eq!(s.timing().offset, -2.8);
    }

    #[test]
    fn files_from_elsewhere_are_followed_by_episode_number() {
        let d = Folder::new("elsewhere");
        let (a, b) = (d.put("tv/Show.S01E01.mkv"), d.put("tv/Show.S01E02.mkv"));
        let first = d.put("downloads/Show - 1x01 - AR.srt");
        d.put("downloads/Show - 1x02 - AR.srt");
        d.put("downloads/Other Thing - 1x02 - AR.srt");
        let mut s = Subtitles::new(None);
        s.open(&a, &[], None);
        wait(&mut s);
        s.add(Path::new(&first));
        s.nudge(0.5);
        s.open(&b, &[], None);
        wait(&mut s);
        assert_eq!(s.on[0].as_ref().unwrap().label, "Arabic (Show - 1x02 - AR.srt)");
        assert_eq!(s.files.len(), 1);
        assert_eq!(s.timing().offset, 0.5);
    }

    #[test]
    fn a_file_added_by_hand_is_there_next_time_whatever_its_name() {
        let d = Folder::new("added");
        let (film, sub) = (d.put("films/Some Film.mkv"), d.put("other/xyz.srt"));
        let mut s = Subtitles::new(Some(d.0.join("settings")));
        s.open(&film, &[], None);
        wait(&mut s);
        s.add(Path::new(&sub));
        wait(&mut s);
        let mut s = Subtitles::new(Some({ drop(s); d.0.join("settings") }));
        s.open(&film, &[], None);
        wait(&mut s);
        assert_eq!(s.on[0].as_ref().unwrap().source, Source::File(sub.into()));
        s.choose(0, None);
        s.open(&film, &[], None);
        wait(&mut s);
        assert!(s.on[0].is_none(), "unless switched off");
    }

    #[test]
    fn a_file_of_another_episode_is_replaced_by_the_right_one() {
        let d = Folder::new("wrong");
        let films: Vec<String> = (1..=3).map(|i| d.put(&format!("Show.S01E0{i}.1080p.mp4"))).collect();
        let mut subs = vec![];
        for i in 1..=3 {
            for n in ["2_English.srt", "3_English.srt"] {
                subs.push(d.put(&format!("Subs/Show.S01E0{i}.1080p/{n}")));
            }
        }
        let mut s = Subtitles::new(None);
        s.open(&films[1], &[], None);
        wait(&mut s);
        s.add(Path::new(&subs[1])); // episode 1, third track
        wait(&mut s);
        assert_eq!(s.on[0].as_ref().unwrap().source, Source::File(subs[3].clone().into()));
        let said = s.announce(15.0).unwrap();
        assert!(said.contains("for season 1, episode 1") && said.contains("2 lines, next line at 00:20"), "{said}");
        // The next episode again gets its own file, not one that merely has a 3 in its name.
        s.open(&films[2], &[], None);
        wait(&mut s);
        assert_eq!(s.files.len(), 2);
        assert_eq!(s.on[0].as_ref().unwrap().source, Source::File(subs[5].clone().into()));
        assert_eq!(s.announce(0.0), None, "only what the user picked is announced");
    }

    #[test]
    fn the_sound_language_holds_for_the_series_only() {
        let track = |index, language: &str, name: &str| Track { index, label: format!("{index}"), language: language.into(), name: name.into() };
        let d = Folder::new("audio");
        let films: Vec<String> = (1..=2).map(|i| d.put(&format!("Show.S01E0{i}.mkv"))).collect();
        let other = d.put("Elsewhere.S01E01.mkv");
        let first = [track(1, "eng", "Dub"), track(2, "jpn", "Original")];
        let mut s = Subtitles::new(Some(d.0.clone()));
        s.open(&films[0], &[], None);
        assert_eq!(s.remembered_audio(&first), None, "nothing picked yet");
        s.remember_audio(&first, 2);
        s.close();
        let mut s = Subtitles::new(Some(d.0.clone()));
        s.open(&films[1], &[], None);
        assert_eq!(s.remembered_audio(&[track(1, "jpn", ""), track(2, "eng", "")]), Some(1), "other order, other names");
        assert_eq!(s.remembered_audio(&[track(1, "jpn", "Commentary"), track(4, "jpn", "Original")]), Some(4));
        assert_eq!(s.remembered_audio(&[track(1, "eng", "")]), None, "not in this file");
        s.open(&other, &[], None);
        assert_eq!(s.remembered_audio(&first), None);
        // Files that say nothing about languages: go by position.
        let plain = [track(1, "", ""), track(2, "", "")];
        s.remember_audio(&plain, 2);
        assert_eq!(s.remembered_audio(&plain), Some(2));
    }

    #[test]
    fn switched_off_nothing_comes_by_itself() {
        let d = Folder::new("manual");
        let films: Vec<String> = (1..=3).map(|i| d.put(&format!("Show.S01E0{i}.mkv"))).collect();
        (1..=3).for_each(|i| _ = d.put(&format!("Show.S01E0{i}.ar.srt")));
        let mut s = Subtitles::new(Some(d.0.clone()));
        let open = |s: &mut Subtitles, i: usize| {
            s.open(&films[i], &[], None);
            wait(s);
        };
        open(&mut s, 0);
        assert!(s.on[0].is_some());
        s.set_auto(false, "Arabic".into());
        assert!(s.on[0].is_none(), "gone at once");
        open(&mut s, 1);
        assert!(s.on[0].is_none() && s.files.len() == 1, "only offered");
        let f = s.files[0].path.clone();
        s.choose(0, Some(Source::File(f)));
        s.nudge(-2.0);
        open(&mut s, 1);
        assert!(s.on[0].is_some(), "the same film again keeps what was chosen in it");
        open(&mut s, 2);
        assert!(s.on[0].is_none(), "the next episode starts without");
        s.set_auto(true, "Arabic".into());
        wait(&mut s);
        assert_eq!((s.on[0].is_some(), s.timing().offset), (true, -2.0), "and nothing was forgotten");
    }

    fn said(offset: f64, certainty: f32) -> Option<Fit> {
        Some(Fit { offset, scale: 1.0, certainty })
    }

    #[test]
    fn the_speech_times_every_episode() {
        let d = Folder::new("checked");
        let films: Vec<String> = (1..=5).map(|i| d.put(&format!("films/Show.S01E0{i}.mkv"))).collect();
        (1..=5).for_each(|i| _ = d.put(&format!("films/Show.S01E0{i}.ar.srt")));
        let mut s = Subtitles::new(None);
        let steps = [(0, said(-0.18, 9.0), -0.18), (0, None, -0.18), (1, None, 0.0), (1, said(-0.1, 5.5), -0.1), (2, None, -0.1), (2, said(0.02, 8.0), 0.02), (3, said(7.0, 5.5), -0.1), (4, said(7.0, 8.0), 7.0), (0, None, -0.18)];
        for (i, heard, then) in steps {
            s.open(&films[i], &[], None);
            s.set_sound(Some(2));
            wait(&mut s); // the files hold no sound, so nothing comes of the real check
            assert_eq!(s.keep(), Keep::Speech);
            if heard.is_some() {
                s.heard(heard, false);
            }
            assert_eq!(s.timing().offset, then, "episode {i} {heard:?}");
        }
        // Known now, but another sound track has to be heard anew.
        s.check();
        assert!(!s.match_wanted);
        s.set_sound(Some(1));
        assert!(s.match_wanted && s.checking);
    }

    #[test]
    fn what_the_user_sets_is_final_until_matched_again() {
        let d = Folder::new("hand");
        let films: Vec<String> = (1..=3).map(|i| d.put(&format!("films/Show.S01E0{i}.mkv"))).collect();
        (1..=3).for_each(|i| _ = d.put(&format!("desk/show/Show.S01E0{i}.ar.srt")));
        let mut s = Subtitles::new(None);
        s.places = vec![d.0.join("desk")];
        let open = |s: &mut Subtitles, i: usize| {
            s.open(&films[i], &[], None);
            wait(s);
        };
        open(&mut s, 0);
        s.heard(said(-1.1, 8.0), false);
        s.nudge(-1.4);
        assert_eq!(s.keep(), Keep::Series);
        s.undo();
        assert_eq!((s.keep(), s.timing().offset), (Keep::Speech, -1.1), "undo hands it back");
        s.nudge(-1.4);
        open(&mut s, 1);
        assert!((s.timing().offset + 2.5).abs() < 1e-9, "the next episode follows");
        s.check();
        assert!(!s.match_wanted, "and is not checked");
        // An exception the user asks for stays one.
        s.set_keep(Keep::Episode);
        s.nudge(1.0);
        open(&mut s, 2);
        assert!((s.timing().offset + 2.5).abs() < 1e-9);
        // The button hands all episodes back to the speech, except that one.
        s.heard(said(-1.0, 8.0), true);
        assert_eq!((s.keep(), s.timing().offset), (Keep::Speech, -1.0));
        open(&mut s, 0);
        assert_eq!(s.timing().offset, -1.1);
        open(&mut s, 1);
        assert!((s.timing().offset + 1.5).abs() < 1e-9 && s.keep() == Keep::Episode);
        // Without the automatic check the button sets it once, for the series.
        open(&mut s, 2);
        s.set_options(Options { check: false, ..s.options() });
        s.heard(said(-0.9, 8.0), true);
        open(&mut s, 0);
        assert_eq!((s.keep(), s.timing().offset), (Keep::Series, -0.9));
    }

    #[test]
    fn size_goes_in_steps_and_stays_in_range() {
        let mut s = Subtitles::new(None);
        s.set_style(Style { size: 1.05, ..Default::default() });
        assert!(s.resize(Some(1.0)).starts_with("Subtitle size 110%"));
        assert!((s.style().size - 1.1).abs() < 1e-5);
        s.resize(Some(1000.0));
        assert_eq!(s.style().size, *SIZES.end());
        s.resize(Some(-1000.0));
        assert_eq!(s.style().size, *SIZES.start());
        s.resize(None);
        assert_eq!(s.style().size, 1.0);
    }

    #[test]
    fn drift_is_corrected_in_two_steps_or_not_at_all() {
        let d = Folder::new("drift");
        let film = d.put("Film.mp4");
        d.put("Film.en.srt");
        let mut s = Subtitles::new(None);
        s.open(&film, &[], None);
        wait(&mut s);
        let first = s.files[0].path.clone();
        s.choose(0, Some(Source::File(first)));
        wait(&mut s);
        s.nudge(1.0);
        for keep in [false, true] {
            s.drift = Some(s.timing());
            s.anchor = Some(60.0);
            s.drag(1200.0, 3.0);
            let t = s.timing();
            assert!((t.shown(59.0) - 60.0).abs() < 1e-6 && (t.shown(1199.0) - 1203.0).abs() < 1e-6, "{t:?}");
            assert_eq!(s.end_drift(keep), keep);
            assert!(s.anchor.is_none() && s.drift.is_none());
            if !keep {
                assert_eq!(s.timing(), Timing { offset: 1.0, scale: 1.0 });
            }
        }
        assert!(s.timing().scale > 1.0);
    }

    #[test]
    fn nothing_open_or_nothing_on_is_harmless() {
        let mut s = Subtitles::new(None);
        s.add(Path::new("x.srt"));
        assert!(s.message.take().unwrap().contains("Open a film first"));
        s.nudge(-2.0);
        assert_eq!(s.timing(), Timing::default());
    }

    #[test]
    fn stretching_keeps_the_pinned_moment() {
        let t = Timing { offset: -2.0, scale: 1.0 };
        // Right at 60 s, but 3 s late at 1200 s.
        let n = t.stretched(60.0, 1200.0, 1197.0);
        assert!((n.shown(t.in_file(60.0)) - 60.0).abs() < 1e-9);
        assert!((n.shown(t.in_file(1200.0)) - 1197.0).abs() < 1e-9);
        assert!((n.shown(t.in_file(630.0)) - 628.5).abs() < 1e-9);
    }

    #[test]
    fn adjusting_can_be_undone_and_lines_stepped_through() {
        let d = Folder::new("undo");
        let (film, sub) = (d.put("Film.mkv"), d.put("Film.ar.srt"));
        let mut s = Subtitles::new(None);
        s.open(&film, &[], None);
        wait(&mut s);
        assert_eq!(s.on[0].as_ref().unwrap().source, Source::File(sub.into()), "a file named after the film is used at once");
        s.nudge(1.0);
        s.nudge(1.0);
        assert_eq!(s.timing().offset, 2.0);
        s.undo();
        assert_eq!(s.timing().offset, 0.0);
        assert_eq!((s.line_start(5.0, true), s.line_start(11.0, true), s.line_start(21.0, false)), (Some(10.0), Some(20.0), Some(20.0)));
        assert!(s.corrected().unwrap().0.contains("00:00:10,000"));
    }
}
