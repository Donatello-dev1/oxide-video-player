//! Finds subtitles among downloads that lie elsewhere, packed or not, under another name or another numbering.
use crate::episodes::{self, Episode, Extra, Kind};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

const TYPES: [&str; 5] = ["srt", "ass", "ssa", "vtt", "smi"];
/// Enough for a crowded desktop, and a bound for a folder that holds a whole disk.
const FOLDERS: usize = 600;

fn list(d: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// Where downloads usually end up.
pub fn usual_places() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else { return vec![] };
    ["Desktop", "Downloads", "OneDrive\\Desktop", "OneDrive\\Downloads"].iter().map(|d| home.join(d)).filter(|d| d.is_dir()).collect()
}

/// `a` begins with the words of `b`, as "wall kingdom the final season" does with "wall kingdom".
fn begins(a: &str, b: &str) -> bool {
    b.len() >= 4 && a.strip_prefix(b).is_some_and(|r| r.is_empty() || r.starts_with(' '))
}

fn holds(text: &str, words: &str) -> bool {
    words.len() >= 4 && format!(" {text} ").contains(&format!(" {words} "))
}

fn words(name: &str) -> HashSet<String> {
    name.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2 && !w.chars().all(|c| c.is_ascii_digit())).map(str::to_string).collect()
}

/// What is being looked for.
enum Wanted {
    Episode(Episode),
    /// A film or an extra episode of a series.
    Extra(Extra),
    /// A film on its own: its title in plain words, and its year.
    Film(String, Option<u32>),
}

/// What the films on this computer tell about the one that plays.
struct Search {
    wanted: Wanted,
    /// Every name the series goes by.
    names: BTreeSet<String>,
    /// Number counted from the first season on, when all seasons before are here to count.
    running: Option<u32>,
    one_season: bool,
    /// Words of the film's name with its [release] tags, to prefer subtitles made for that very release.
    words: HashSet<String>,
}

fn stem(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// The episode's number counted from the first season on, as some count.
pub fn running(film: &Path) -> Option<u32> {
    Search::of(film)?.running
}

pub fn year(name: &str) -> Option<u32> {
    name.split(|c: char| !c.is_ascii_digit()).filter(|w| w.len() == 4).filter_map(|w| w.parse().ok()).find(|y| (1920..2100).contains(y))
}

impl Search {
    fn of(film: &Path) -> Option<Self> {
        let name = stem(film);
        let dir = film.parent()?;
        let words = words(&format!("{name} {}", dir.file_name().unwrap_or_default().to_string_lossy()));
        let wanted = match (episodes::extra(&name), episodes::of(film).filter(|e| e.named())) {
            (Some(x), _) => Wanted::Extra(x),
            (None, Some(e)) => Wanted::Episode(e),
            (None, None) => {
                let title = episodes::plain(&crate::history::film_name(&name));
                let title = title.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string();
                // One short word would fit too much.
                if title.len() < 6 && year(&name).is_none() {
                    return None;
                }
                let found = Self { wanted: Wanted::Film(title, year(&name)), names: BTreeSet::new(), running: None, one_season: true, words };
                return Some(found);
            }
        };
        let (mine, season, number) = match &wanted {
            Wanted::Episode(e) => (e.series().to_string(), e.season, e.number),
            Wanted::Extra(x) => (x.series.clone(), 0, 0),
            Wanted::Film(..) => unreachable!(),
        };
        if mine.is_empty() {
            return None;
        }
        let mut dirs = vec![dir.to_path_buf()];
        dirs.extend(dir.parent().map(list).unwrap_or_default().into_iter().filter(|d| d.is_dir() && d != dir).take(60));
        let mut names = BTreeSet::from([mine.clone()]);
        let mut seasons: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        for f in dirs.iter().flat_map(|d| list(d)).filter(|f| crate::player::is_media(f) && !episodes::is_extra(&stem(f))) {
            let Some(e) = episodes::of(&f).filter(|e| begins(e.series(), &mine) || begins(&mine, e.series())) else { continue };
            names.insert(e.series().to_string());
            seasons.entry(e.season).or_default().insert(e.number);
        }
        // An episode or two may be missing on the disk.
        let whole = |s: u32| seasons.get(&s).map(|n| (n.len() as u32, *n.last().unwrap())).filter(|(n, last)| n * 10 >= last * 8).map(|x| x.1);
        let before: Option<u32> = (1..season).map(whole).sum();
        let one_season = seasons.keys().filter(|s| **s > 0).count() <= 1;
        Some(Self { wanted, words, running: before.map(|b| b + number), names, one_season })
    }

    fn named(&self, name: &str) -> bool {
        self.names.iter().any(|n| begins(name, n))
    }

    fn fits_extra(&self, x: &Extra, f: &Path, by_title: bool) -> bool {
        let name = stem(f);
        let other = episodes::extra(&name);
        let numbered = other.as_ref().is_some_and(|o| {
            let season = x.season.is_none() || o.season.is_none() || x.season == o.season || x.kind == Kind::Oad;
            o.kind == x.kind && x.number.is_some() && o.number == x.number && season && (self.named(&o.series) || by_title)
        });
        // Films are often known by their title only.
        let text = episodes::plain(&name);
        let title: Vec<&str> = x.title.split(' ').filter(|w| w.len() >= 4).collect();
        let titled = x.kind == Kind::Movie && !title.is_empty() && self.named(&text) && title.iter().all(|w| holds(&text, w));
        match other {
            // With titles on both sides, the numbers need not agree: not everyone counts the films alike.
            _ if titled => true,
            Some(o) if x.kind == Kind::Movie && numbered => title.is_empty() || !o.title.split(' ').any(|w| w.len() >= 4 && !["1080p", "bluray"].contains(&w)),
            _ => numbered,
        }
    }
}

/// The subtitle files of one folder.
struct Pack {
    /// The folder's own name in plain words.
    title: String,
    files: Vec<PathBuf>,
    episodes: Vec<(PathBuf, Episode)>,
    /// Taken out of an archive by this program.
    unpacked: bool,
}

impl Pack {
    fn read(d: &Path, unpacked: bool) -> Option<Self> {
        let sub = |p: &PathBuf| p.extension().is_some_and(|e| TYPES.contains(&e.to_string_lossy().to_lowercase().as_str()));
        let files: Vec<_> = list(d).into_iter().filter(sub).collect();
        let episodes = files.iter().filter(|p| !episodes::is_extra(&stem(p))).filter_map(|p| episodes::parse(&stem(p)).map(|e| (p.clone(), e))).collect();
        (!files.is_empty()).then(|| Self { title: episodes::plain(&d.file_name().unwrap_or_default().to_string_lossy()), files, episodes, unpacked })
    }

    /// Lowest number of a season in this folder. Above 1 it counts on from the season before.
    fn first(&self, season: u32) -> u32 {
        self.episodes.iter().filter(|f| f.1.season == season).map(|f| f.1.number).min().unwrap_or(1)
    }

    /// No number comes twice although there are several seasons.
    fn running(&self) -> bool {
        let mut seen = HashSet::new();
        let seasons: HashSet<u32> = self.episodes.iter().map(|f| f.1.season).collect();
        seasons.len() > 1 && self.episodes.iter().all(|f| seen.insert((f.1.series().to_string(), f.1.number)))
    }

    fn matching(&self, s: &Search) -> Vec<PathBuf> {
        let by_title = s.names.iter().any(|n| holds(&self.title, n));
        let me = match &s.wanted {
            Wanted::Episode(e) => e,
            Wanted::Extra(x) => return self.files.iter().filter(|f| s.fits_extra(x, f, by_title)).cloned().collect(),
            Wanted::Film(title, y) => {
                let fits = |f: &&PathBuf| {
                    let name = stem(f);
                    let same_year = y.is_none() || year(&name).is_none() || year(&name) == *y;
                    begins(&episodes::plain(&name), title) && same_year && !episodes::is_extra(&name) && self.episodes.iter().all(|e| e.0 != **f || e.1.season == 0)
                };
                return self.files.iter().filter(fits).cloned().collect();
            }
        };
        let running = self.running();
        let fits = |e: &Episode| {
            let same = e.season == me.season && e.number == me.number;
            let counted_on = s.running == Some(e.number) && (e.season == 0 || (me.season == 0 && e.season == 1) || (e.season == me.season && e.season > 1 && self.first(e.season) > 1) || (running && s.one_season));
            same || counted_on
        };
        self.episodes.iter().filter(|(_, e)| (s.named(e.series()) || by_title) && fits(e)).map(|f| f.0.clone()).collect()
    }
}

/// Bytes the subtitles of one archive may take. Whole series stay far below.
const MOST: u64 = 300 << 20;

/// Bytes in a folder. Files still being written are asked themselves, as the folder does not know their size yet.
fn weight(d: &Path, deep: u32) -> u64 {
    let of = |p: PathBuf| match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() && deep > 0 => weight(&p, deep - 1),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    };
    std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| of(e.path())).sum()
}

/// Takes the subtitles out of the archives lying in `places`, once for each archive, and returns where they are.
/// Windows brings a tool that reads zip, rar and 7z. `asked`: the user picked it, so it may be large and take longer.
fn unpack(places: &[PathBuf], into: &Path, asked: bool) -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let Some(tool) = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("tar.exe")).filter(|t| t.is_file()) else { return vec![] };
    let mut out = vec![];
    for a in places.iter().flat_map(|p| if p.is_file() { vec![p.clone()] } else { list(p) }) {
        let kind = a.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let Ok(m) = std::fs::metadata(&a) else { continue };
        // Text packs small; whole programs need not be searched. With all their fonts subtitles get larger.
        if !crate::subtrack::ARCHIVES.contains(&kind.as_str()) || !m.is_file() || (m.len() > 20_000_000 && !asked) {
            continue;
        }
        // By name and size, as the same download often lies on the desktop and in the downloads.
        let key = format!("{} {}", a.file_name().unwrap_or_default().to_string_lossy(), m.len());
        let hash = key.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193));
        let home = into.join(format!("{hash:08x}"));
        let name: String = stem(&a).chars().take(70).collect();
        let dir = home.join(name.trim_end_matches([' ', '.']));
        if !home.join("done").exists() {
            if std::fs::create_dir_all(&dir).is_err() {
                continue;
            }
            let mut c = std::process::Command::new(&tool);
            c.arg("-xf").arg(&a).arg("-C").arg(&dir).creation_flags(NO_WINDOW);
            c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            for t in TYPES {
                c.arg("--include").arg(format!("*.{t}")).arg("--include").arg(format!("*.{}", t.to_uppercase()));
            }
            let Ok(mut run) = c.spawn() else { continue };
            let (began, mut looked) = (std::time::Instant::now(), std::time::Instant::now());
            while run.try_wait().ok().flatten().is_none() {
                // A small archive can hold any amount of the same letter over and over, enough to fill the disk.
                let mut bomb = false;
                if looked.elapsed().as_millis() > 100 {
                    bomb = weight(&dir, 6) > MOST;
                    looked = std::time::Instant::now();
                }
                if bomb || began.elapsed().as_secs() > if asked { 60 } else { 15 } {
                    let _ = run.kill();
                    let _ = run.wait();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if weight(&dir, 6) > MOST {
                let _ = std::fs::remove_dir_all(&dir);
            }
            let _ = std::fs::write(home.join("done"), b"");
        }
        if !out.contains(&home) {
            out.push(home);
        }
    }
    out
}

/// All subtitles in one archive.
pub fn inside(archive: &Path, cache: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, deep: u32, out: &mut Vec<PathBuf>) {
        for p in list(d) {
            if p.is_dir() && deep > 0 {
                walk(&p, deep - 1, out);
            } else if p.extension().is_some_and(|e| TYPES.contains(&e.to_string_lossy().to_lowercase().as_str())) {
                out.push(p);
            }
        }
    }
    let mut out = vec![];
    unpack(&[archive.to_path_buf()], cache, true).iter().for_each(|d| walk(d, 5, &mut out));
    out
}

/// Subtitles for this film in and one or two folders below `places`, and in the archives there, which are unpacked
/// into `cache`.
pub fn elsewhere(film: &Path, places: &[PathBuf], cache: Option<&Path>, extras: bool) -> Vec<PathBuf> {
    let Some(mut s) = Search::of(film).filter(|s| extras || matches!(s.wanted, Wanted::Episode(_))) else { return vec![] };
    let archives = cache.map(|c| unpack(places, c, false)).unwrap_or_default();
    let mut dirs: Vec<(bool, PathBuf)> = vec![];
    for (own, p) in places.iter().map(|p| (false, p)).chain(archives.iter().map(|p| (true, p))) {
        dirs.push((own, p.clone()));
        for d in list(p).into_iter().filter(|d| d.is_dir()) {
            dirs.extend(list(&d).into_iter().filter(|x| x.is_dir()).take(12).map(|x| (own, x)));
            dirs.push((own, d));
        }
    }
    dirs.sort();
    dirs.dedup();
    let packs: Vec<Pack> = dirs.iter().take(FOLDERS).filter(|d| film.parent() != Some(&d.1)).filter_map(|d| Pack::read(&d.1, d.0)).collect();
    // A folder called "kabe no kuni ... wall kingdom" whose files say "Wall Kingdom" gives away the other name.
    for p in &packs {
        if s.names.iter().any(|n| holds(&p.title, n)) {
            let other: Vec<String> = p.episodes.iter().map(|f| f.1.series().to_string()).filter(|n| n.contains(' ') && holds(&p.title, n)).collect();
            s.names.extend(other);
        }
    }
    let mut found: Vec<(std::cmp::Reverse<usize>, bool, std::cmp::Reverse<usize>, PathBuf)> = vec![];
    for p in &packs {
        for f in p.matching(&s) {
            let shared = words(&stem(&f)).intersection(&s.words).count();
            found.push((std::cmp::Reverse(shared), p.unpacked, std::cmp::Reverse(p.files.len()), f));
        }
    }
    // The same release first, then folders before archives, then the more complete collection.
    found.sort();
    found.into_iter().map(|x| x.3).collect()
}

/// `--subs FILE|FOLDER...`: what would be found for each film. Changes nothing.
pub fn report(files: &[String]) -> anyhow::Result<()> {
    fn films(p: &Path, out: &mut Vec<String>) {
        if p.is_dir() {
            list(p).iter().for_each(|x| films(x, out));
        } else if crate::player::is_media(p) {
            out.push(p.to_string_lossy().into_owned());
        }
    }
    // With the word "timing" first, also compares with the sound.
    let timing = files.first().is_some_and(|f| f == "timing");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut all = vec![];
    files.iter().for_each(|f| films(Path::new(f), &mut all));
    for f in &all {
        let t = std::time::Instant::now();
        let found = crate::subtrack::find_all(Path::new(f), &[], &usual_places(), crate::history::History::default_folder().map(|f| f.join("unpacked")).as_deref(), true);
        let took = t.elapsed().as_millis();
        let pick = crate::subtrack::automatic(&found, &[], Path::new(f), &crate::subtrack::languages());
        println!("{}\t{took} ms\t{} found\t{}", Path::new(f).file_name().unwrap_or_default().to_string_lossy(), found.len(), pick.as_ref().map_or("-", |p| &p.1));
        if let (true, Some((crate::subtrack::Source::File(s), _))) = (timing, &pick) {
            let fit = crate::subsync::listen(Path::new(f), None, &stop).and_then(|h| Ok(crate::subsync::fit(&h, &crate::subs::load(s, 0, 0.0, &stop)?, 60.0)));
            println!("\tTIMING {fit:?}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp {
        fn new(n: &str) -> Self {
            Self(std::env::temp_dir().join(format!("rust-video-player-find-{n}-{}", std::process::id())))
        }
        fn put(&self, p: &str) -> PathBuf {
            let f = self.0.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "").unwrap();
            f
        }
        fn names(&self, film: &Path) -> Vec<String> {
            elsewhere(film, &[self.0.join("desk")], None, true).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn another_name_and_numbers_that_count_on() {
        let d = Temp::new("kingdom");
        let mut films = vec![];
        for (s, n) in [(1, 25), (2, 12), (3, 22)] {
            for e in 1..=n {
                films.push(d.put(&format!("films/Season {s}/Kabe no Kuni - S{s:02}E{e:02} - Part {e}.mkv")));
            }
        }
        for e in 1..=25 {
            d.put(&format!("desk/Wall Kingdom - Arabic/Wall Kingdom - S01E{e:02}.ara.ass"));
        }
        for e in 38..=59 {
            d.put(&format!("desk/third/Wall Kingdom Season 3 - S03E{e}.ara.ass"));
        }
        assert!(d.names(&films[0]).is_empty(), "nothing says that the two names mean the same");
        for e in 1..=12 {
            d.put(&format!("desk/kabe-no-kuni-second-season-wall-kingdom-2/Wall.Kingdom.S02E{e:02}.1080p.srt"));
        }
        assert_eq!(d.names(&films[0]), ["Wall Kingdom - S01E01.ara.ass"]);
        assert_eq!(d.names(&films[25]), ["Wall.Kingdom.S02E01.1080p.srt"]);
        assert_eq!(d.names(&films[37]), ["Wall Kingdom Season 3 - S03E38.ara.ass"]);
        assert_eq!(d.names(&films[58]), ["Wall Kingdom Season 3 - S03E59.ara.ass"]);
    }

    #[test]
    fn one_long_season_against_several() {
        let d = Temp::new("hollow");
        let films: Vec<_> = (1..=60).map(|e| d.put(&format!("films/[Grp] Hollow x Hollow (2011) - S01E{e:03}.mkv"))).collect();
        for e in 1..=60 {
            let s = if e <= 26 { 1 } else if e <= 53 { 2 } else { 3 };
            d.put(&format!("desk/netflix/Hollow.X.Hollow.(2011).S{s:02}E{e:02}.WEBRip.ar.srt"));
            d.put(&format!("desk/grp/[Grp] Hollow x Hollow (2011) - {e:03} [BD].ass"));
        }
        assert_eq!(d.names(&films[53]), ["[Grp] Hollow x Hollow (2011) - 054 [BD].ass", "Hollow.X.Hollow.(2011).S03E54.WEBRip.ar.srt"]);
    }

    #[test]
    fn other_series_and_seasons_stay_out() {
        let d = Temp::new("kite");
        let film = d.put("films/Season 2/Ronin Kite - S02E01 - XIV.mkv");
        d.put("desk/a/Ronin Kite (2001) - S01E01 - I.ass");
        d.put("desk/a/Ronin Harbor - S02E01.ass");
        d.put("desk/b/Ronin Kite (2001) - S02E02 - XV.ass");
        assert!(d.names(&film).is_empty());
        d.put("desk/b/Ronin Kite (2001) - S02E01 - XIV.ass");
        assert_eq!(d.names(&film), ["Ronin Kite (2001) - S02E01 - XIV.ass"]);
    }

    /// `TORTURE_ARCHIVES=FOLDER` says where such archives lie; they are made with tools this program does not have.
    #[test]
    #[ignore]
    fn archives_that_swell() {
        let from = PathBuf::from(std::env::var("TORTURE_ARCHIVES").expect("TORTURE_ARCHIVES"));
        let d = Temp::new("swell");
        for a in list(&from) {
            let t = std::time::Instant::now();
            let n = inside(&a, &d.0).len();
            println!("{:?}: {n} subtitles, {} MB left behind, {:.1?}", a.file_name().unwrap(), weight(&d.0, 6) >> 20, t.elapsed());
            assert!(weight(&d.0, 6) <= MOST);
        }
    }

    #[test]
    fn films_and_extra_episodes() {
        let d = Temp::new("extras");
        for e in 1..=3 {
            d.put(&format!("films/Season 1/Kabe no Kuni - S01E0{e}.mkv"));
            d.put(&format!("desk/kabe-no-kuni-wall-kingdom/Wall Kingdom - S01E0{e}.ara.ass"));
            d.put(&format!("desk/kabe-no-kuni-wall-kingdom/Wall Kingdom OADs - S66E0{e}.ara.ass"));
        }
        let oad = d.put("films/OADs/Kabe no Kuni - OADE02 - No Return Part 1.mkv");
        assert_eq!(d.names(&oad), ["Wall Kingdom OADs - S66E02.ara.ass"]);
        d.put("desk/h/[U] Hollow x Hollow Ep001 [BD].ass");
        d.put("desk/h/[U] Hollow X Hollow - Crimson Mask 2013 [BD].ass");
        d.put("desk/h/[U] Hollow X Hollow - The Final Errand 2013 [BD].ass");
        let movie = d.put("films/h/[Grp] Hollow X Hollow - Movie 1 - Crimson Mask.mkv");
        assert_eq!(d.names(&movie), ["[U] Hollow X Hollow - Crimson Mask 2013 [BD].ass"]);
        d.put("desk/m/Inception.2010.720p.BluRay.ar.srt");
        d.put("desk/m/Heat.1995.ar.srt");
        assert_eq!(d.names(&d.put("films/Inception (2010) 1080p.mkv")), ["Inception.2010.720p.BluRay.ar.srt"]);
        assert!(d.names(&d.put("films/Heat.2023.1080p.mkv")).is_empty(), "another film of that name");
    }
}
