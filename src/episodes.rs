//! Recognises series episodes by file name and finds the one before or after.
use crate::player::is_media;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Episode {
    /// Series name in a form that can be compared, empty when the name holds only numbers.
    series: String,
    /// 0 when the name does not say.
    pub season: u32,
    pub number: u32,
}

impl Episode {
    pub fn series(&self) -> &str {
        &self.series
    }

    /// The name says which series, not only a number.
    pub fn named(&self) -> bool {
        !self.series.is_empty()
    }

    /// Whether two names may mean the same series: "of glass" also fits "river of glass".
    pub fn like(&self, other: &Episode) -> bool {
        let (a, b) = (&self.series, &other.series);
        a.is_empty() || b.is_empty() || a.contains(b.as_str()) || b.contains(a.as_str())
    }

    pub fn label(&self) -> String {
        if self.season > 0 { format!("Season {}, episode {}", self.season, self.number) } else { format!("Episode {}", self.number) }
    }
}

/// Lower case, plain digits, separators as single spaces, without [release tags] and (notes).
fn simplify(name: &str) -> Vec<char> {
    let mut out: Vec<char> = vec![];
    let mut depth = 0;
    for c in name.chars().flat_map(|c| c.to_lowercase()) {
        let c = match c {
            '[' | '(' | '{' => {
                depth += 1;
                ' '
            }
            ']' | ')' | '}' => {
                depth = (depth - 1).max(0);
                ' '
            }
            _ if depth > 0 => continue,
            '\u{660}'..='\u{669}' => (b'0' + (c as u32 - 0x660) as u8) as char,
            '\u{6f0}'..='\u{6f9}' => (b'0' + (c as u32 - 0x6f0) as u8) as char,
            '\u{2013}' | '\u{2014}' => '-',
            '.' | '_' | ',' => ' ',
            c if c.is_whitespace() => ' ',
            c => c,
        };
        if c != ' ' || out.last().is_some_and(|l| *l != ' ') {
            out.push(c);
        }
    }
    out
}

/// A number starting at `i`: its value, digit count and the position after it.
fn number(s: &[char], i: usize) -> Option<(u32, usize, usize)> {
    let n = s[i.min(s.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 || n > 4 {
        return None;
    }
    Some((s[i..i + n].iter().collect::<String>().parse().ok()?, n, i + n))
}

fn skip(s: &[char], mut i: usize, set: &str) -> usize {
    while i < s.len() && set.contains(s[i]) {
        i += 1;
    }
    i
}

/// Position after `word` when it stands at `i` and is not the tail of a longer word.
fn word(s: &[char], i: usize, word: &str) -> Option<usize> {
    let n = word.chars().count();
    let fits = i + n <= s.len() && s[i..i + n].iter().copied().eq(word.chars());
    (fits && (i == 0 || !s[i - 1].is_alphanumeric())).then_some(i + n)
}

/// True when nothing that belongs to the number follows it (as in 720p or 1920x1080).
fn ends(s: &[char], i: usize) -> bool {
    // "05v2" is a corrected release of episode 5.
    s.get(i).is_none_or(|c| !c.is_alphanumeric() || (*c == 'v' && s.get(i + 1).is_some_and(|d| d.is_ascii_digit())))
}

fn series(s: &[char]) -> String {
    let t: String = s.iter().map(|c| if c.is_alphanumeric() { *c } else { ' ' }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Movie,
    /// Sold apart from the broadcast: OVA, OAD, ONA.
    Oad,
    Special,
    /// "13.5"
    Recap,
}

/// Films of a series, extra episodes and recaps. They have numbers too, but not those of the series.
#[derive(Debug, Clone, PartialEq)]
pub struct Extra {
    pub series: String,
    pub kind: Kind,
    pub season: Option<u32>,
    pub number: Option<u32>,
    /// The words after the number.
    pub title: String,
}

pub fn extra(name: &str) -> Option<Extra> {
    let c: Vec<char> = name.chars().collect();
    let half = c.windows(4).any(|w| w[0].is_ascii_digit() && w[1] == '.' && w[2] == '5' && !w[3].is_alphanumeric());
    let text = plain(name);
    let words: Vec<&str> = text.split(' ').collect();
    let digits = |s: &str| s.parse::<u32>().ok().filter(|_| s.len() <= 3);
    // "s04e05", "s04esp1", "s04p03" and "s04" as season, what follows, number.
    let code = |w: &str| {
        let r = w.strip_prefix('s')?;
        let n = r.len() - r.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let season = digits(&r[..n])?;
        let rest = &r[n..];
        let m = rest.trim_end_matches(|c: char| c.is_ascii_digit());
        Some((season, m.to_string(), digits(&rest[m.len()..])))
    };
    let mut found: Option<(Kind, usize)> = None;
    let (mut season, mut number, mut start, mut after) = (None, None, words.len(), words.len());
    for (i, w) in words.iter().enumerate() {
        if let Some((s, how, n)) = code(w) {
            match (how.as_str(), found) {
                ("e", None) if !half => return None, // an ordinary episode, whatever its title says
                ("esp" | "sp", None) => found = Some((Kind::Special, i)),
                ("e", Some(_)) => {}
                ("" | "p", _) => {
                    (season, start) = (Some(s), start.min(i));
                    continue;
                }
                _ => continue,
            }
            (season, number, start, after) = (season.or(Some(s)), n, start.min(i), i + 1);
            break;
        }
        if found.is_none() {
            let oad = ["oad", "ova", "ona"].iter().find_map(|k| w.strip_prefix(k)).map(|r| r.trim_start_matches('s').trim_start_matches('e')).filter(|r| r.is_empty() || digits(r).is_some());
            let kind = match *w {
                "movie" | "film" | "\u{641}\u{64a}\u{644}\u{645}" => Kind::Movie,
                "special" | "specials" | "sp" => Kind::Special,
                "recap" => Kind::Recap,
                _ if oad.is_some() => Kind::Oad,
                _ => continue,
            };
            found = Some((kind, i));
            (start, after) = (start.min(i), i + 1);
            if let Some(n) = oad.and_then(digits) {
                number = Some(n);
                break;
            }
        } else if let Some(n) = digits(w) {
            (number, after) = (Some(n), i + 1);
            break;
        } else if found.is_some_and(|f| f.0 != Kind::Oad) {
            break; // a title begins
        }
    }
    let (kind, _) = if half { (Kind::Recap, 0) } else { found? };
    Some(Extra { series: words[..start].join(" "), kind, season, number, title: words[after.min(words.len())..].join(" ") })
}

pub fn is_extra(name: &str) -> bool {
    extra(name).is_some()
}

/// A name as plain words, to compare with the name of a series.
pub fn plain(name: &str) -> String {
    series(&simplify(name))
}

const EPISODE: [&str; 6] = ["episode", "الحلقة", "الحلقه", "حلقة", "حلقه", "ep"];
const SEASON: [&str; 4] = ["season", "الموسم", "موسم", "s"];

/// "season 2" anywhere in the text, and where it begins.
fn season(s: &[char]) -> Option<(usize, u32)> {
    (0..s.len()).find_map(|i| {
        SEASON.iter().find_map(|w| {
            let (v, _, e) = number(s, skip(s, word(s, i, w)?, " -"))?;
            ends(s, e).then_some((i, v))
        })
    })
}

pub fn parse(name: &str) -> Option<Episode> {
    let s = simplify(name);
    let make = |at: usize, season: u32, number: u32| Some(Episode { series: series(&s[..at]), season, number });
    // S01E02, s1 e2
    for i in 0..s.len() {
        let Some((se, _, e)) = word(&s, i, "s").and_then(|e| number(&s, e)) else { continue };
        let e = skip(&s, e, " -");
        if let Some((ep, _, _)) = s.get(e).filter(|c| **c == 'e').and_then(|_| number(&s, skip(&s, e + 1, "p "))) {
            return make(i, se, ep);
        }
    }
    // 1x02
    for i in 0..s.len() {
        if i > 0 && s[i - 1].is_alphanumeric() {
            continue;
        }
        let Some((se, 1..=2, e)) = number(&s, i) else { continue };
        if let Some((ep, 2..=3, e)) = s.get(e).filter(|c| **c == 'x').and_then(|_| number(&s, e + 1)) {
            if ends(&s, e) {
                return make(i, se, ep);
            }
        }
    }
    // Episode 5, الحلقة 5
    for i in 0..s.len() {
        for w in EPISODE {
            let Some((ep, _, e)) = word(&s, i, w).and_then(|e| number(&s, skip(&s, e, " -#:"))) else { continue };
            if ends(&s, e) {
                let se = season(&s);
                return make(se.map_or(i, |x| x.0.min(i)), se.map_or(0, |x| x.1), ep);
            }
        }
    }
    // Name - 05, Name 05, 05: the last number that stands alone and is not a year or a picture size.
    let mut found = None;
    for i in 0..s.len() {
        if i > 0 && s[i - 1].is_alphanumeric() {
            continue;
        }
        if let Some((v, n, e)) = number(&s, i) {
            // Long-running shows pass 1000, but then only "Name - 1071" tells them from a year or 2160p.
            let long = n == 4 && s[..i].ends_with(&['-', ' ']) && !(1900..2100).contains(&v);
            if (n <= 3 || long) && ends(&s, e) && ![264, 265, 480, 576, 720].contains(&v) {
                found = Some((i, v));
            }
        }
    }
    let (i, v) = found?;
    let se = season(&s[..i]);
    make(se.map_or(i, |x| x.0), se.map_or(0, |x| x.1), v)
}

fn files(dir: &Path) -> Vec<(PathBuf, Episode)> {
    let Ok(d) = std::fs::read_dir(dir) else { return vec![] };
    d.flatten().map(|e| e.path()).filter(|p| is_media(p)).filter_map(|p| Some((p.clone(), parse(&p.file_stem()?.to_string_lossy())?))).collect()
}

/// Letters two names share at the end: picks the same release when an episode exists twice.
fn likeness(a: &Path, b: &Path) -> usize {
    let t = |p: &Path| p.to_string_lossy().chars().rev().collect::<Vec<_>>();
    t(a).iter().zip(&t(b)).take_while(|(x, y)| x == y).count()
}

fn folder_season(d: &Path) -> Option<u32> {
    season(&simplify(&d.file_name()?.to_string_lossy())).map(|s| s.1)
}

/// The episode a file holds, with the season taken from the folder when the name leaves it out.
pub fn of(path: &Path) -> Option<Episode> {
    let mut e = parse(&path.file_stem()?.to_string_lossy())?;
    if e.season == 0 {
        e.season = path.parent().and_then(folder_season).unwrap_or(0);
    }
    Some(e)
}

fn capitals(s: &str) -> String {
    let word = |w: &str| w.chars().next().map(|c| c.to_uppercase().chain(w.chars().skip(1)).collect::<String>()).unwrap_or_default();
    s.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

/// Identity and display name of the series a file belongs to, or `None` for anything that is not an episode.
pub fn show(path: &Path) -> Option<(String, String)> {
    let e = parse(&path.file_stem()?.to_string_lossy())?;
    let own = |key: &str| crate::library::own_name(key);
    if !e.series.is_empty() {
        return Some((e.series.clone(), own(&e.series).unwrap_or_else(|| capitals(&e.series))));
    }
    // Files named only by number: the folder carries the name, above any "Season 2".
    let dir = path.parent()?;
    let dir = if folder_season(dir).is_some() { dir.parent()? } else { dir };
    let key = dir.to_string_lossy().into_owned();
    let name = own(&key).or_else(|| Some(dir.file_name()?.to_string_lossy().into_owned()))?;
    Some((key, name))
}

/// How a file is written in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    /// Series and season, for a heading. Empty for anything that is not an episode.
    pub group: String,
    pub main: String,
    /// Title of the episode when the file name has one.
    pub title: String,
}

pub fn name(path: &Path) -> Name {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
    let tidy = |s: &str| crate::history::film_name(&format!("x {s}")).trim_start_matches('x').trim_matches([' ', '-', '\u{2013}', '_']).to_string();
    let (Some(e), Some((_, show)), false) = (of(path), show(path), is_extra(&stem)) else {
        let main = crate::history::film_name(&stem);
        return Name { group: String::new(), main, title: String::new() };
    };
    let group = if e.season > 0 { format!("{show}, season {}", e.season) } else { show };
    Name { group, main: format!("Episode {}", e.number), title: after_code(&stem).map(tidy).unwrap_or_default() }
}

/// What follows "S01E02" or "1x02".
fn after_code(stem: &str) -> Option<&str> {
    let b = stem.as_bytes();
    let digits = |i: usize| b[i.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    (0..b.len()).filter(|i| *i == 0 || !b[i - 1].is_ascii_alphanumeric()).find_map(|i| {
        let i = if b[i].eq_ignore_ascii_case(&b's') { i + 1 } else { i };
        let n = digits(i);
        let mid = i + n;
        let m = digits(mid + 1);
        let fits = (1..=2).contains(&n) && (1..=4).contains(&m) && matches!(b.get(mid), Some(b'e' | b'E' | b'x' | b'X'));
        let end = mid + 1 + m;
        (fits && b.get(end).is_none_or(|c| !c.is_ascii_alphanumeric())).then(|| &stem[end..])
    })
}

/// Every episode of the same series in this folder and the ones beside it, in order.
pub fn all(path: &Path) -> Vec<(PathBuf, Episode)> {
    let find = || {
        let cur = parse(&path.file_stem()?.to_string_lossy())?;
        let dir = path.parent()?;
        let from = |d: &Path| {
            let s = folder_season(d).unwrap_or(0);
            files(d).into_iter().filter(|(_, e)| e.series == cur.series).map(move |(p, mut e)| {
                if e.season == 0 {
                    e.season = s;
                }
                (p, e)
            })
        };
        let mut found: Vec<_> = from(dir).collect();
        for d in std::fs::read_dir(dir.parent()?).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir() && p != dir).take(300) {
            // Names such as "S02E01" do not say which series, so then the folder has to look like a season.
            if !cur.series.is_empty() || (folder_season(&d).is_some() && folder_season(dir).is_some()) {
                found.extend(from(&d));
            }
        }
        found.sort_by_key(|(p, e)| (e.season, e.number, std::cmp::Reverse(likeness(p, path))));
        // Keep the exact file in hand, otherwise the copy most like it.
        found.dedup_by(|b, a| {
            let same = (a.1.season, a.1.number) == (b.1.season, b.1.number);
            if same && b.0 == path {
                std::mem::swap(a, b);
            }
            same
        });
        Some(found)
    };
    find().unwrap_or_default()
}

/// The closest later (or earlier) episode of the same series, if it is on this computer.
pub fn neighbour(path: &Path, forward: bool) -> Option<(PathBuf, Episode)> {
    let list = all(path);
    let i = list.iter().position(|(p, _)| p == path)?;
    let j = if forward { i + 1 } else { i.checked_sub(1)? };
    list.get(j).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(name: &str) -> (String, u32, u32) {
        let e = parse(name).unwrap_or_else(|| panic!("not recognised: {name}"));
        (e.series, e.season, e.number)
    }

    #[test]
    fn common_names() {
        let t = |n: &str, s: &str, a, b| assert_eq!(ep(n), (s.to_string(), a, b), "{n}");
        t("Breaking.Bad.S01E02.1080p.BluRay.x264", "breaking bad", 1, 2);
        t("The Office s3 e11", "the office", 3, 11);
        t("Show.2019.S02E10.720p", "show 2019", 2, 10);
        t("Lost 4x08 - Meet Kevin", "lost", 4, 8);
        t("[SubsPlease] Frieren - 05 (1080p) [A1B2C3D4]", "frieren", 0, 5);
        t("[Group] One Piece - 1071v2", "one piece", 0, 1071);
        t("Dark Season 2 Episode 3", "dark", 2, 3);
        t("باب الحارة الحلقة 7", "باب الحارة", 0, 7);
        t("باب الحارة الموسم 3 الحلقة ١٢", "باب الحارة", 3, 12);
        t("03", "", 0, 3);
        t("S02E04", "", 2, 4);
    }

    #[test]
    fn extras_are_told_from_episodes() {
        for n in ["[Grp] Hollow X Hollow - Movie 1 - Crimson Mask", "Kabe no Kuni - OADE04 - No Return Part 1", "Show - S01E13.5 - Since That Day", "Show OVA 2"] {
            assert!(is_extra(n), "{n}");
        }
        let x = |n: &str| extra(n).map(|e| (e.series, e.kind, e.season, e.number, e.title)).unwrap();
        assert_eq!(x("[Grp] Hollow X Hollow - Movie 2 - The Final Errand"), ("hollow x hollow".into(), Kind::Movie, None, Some(2), "the final errand".into()));
        assert_eq!(x("Kabe no Kuni - OADE06 - Lost Sisters Part 1"), ("kabe no kuni".into(), Kind::Oad, None, Some(6), "lost sisters part 1".into()));
        assert_eq!(x("Wall Kingdom OADs - S66E08.ara"), ("wall kingdom".into(), Kind::Oad, Some(66), Some(8), "ara".into()));
        assert_eq!(x("Wall Kingdom Final Season - S04ESP1.ara"), ("wall kingdom final season".into(), Kind::Special, Some(4), Some(1), "ara".into()));
        let last = x("Kabe no Kuni - The Final Season - S04P03 - THE LAST PAGES - Special 1");
        assert_eq!((last.1, last.2, last.3), (Kind::Special, Some(4), Some(1)));
        assert_eq!(last.0, "kabe no kuni the final season");
        for n in ["Show - S01E05 - A Special Day", "Show - 05", "Wall Kingdom - S01E13.ara", "Casanova - 03"] {
            assert!(!is_extra(n), "{n}");
        }
    }

    #[test]
    fn names_for_lists() {
        let t = |f: &str, group: &str, main: &str, title: &str| assert_eq!(name(Path::new(f)), Name { group: group.into(), main: main.into(), title: title.into() }, "{f}");
        t("River.Of.Glass.S01E03.1080p.BluRay.x265-GROUP.mp4", "River Of Glass, season 1", "Episode 3", "");
        t("Moonfield - S01E01 - The Girl Who Crossed Time\u{2026} and the Boy.mkv", "Moonfield, season 1", "Episode 1", "The Girl Who Crossed Time\u{2026} and the Boy");
        t("Ronin Kite - S01E02 - II The Ronin Called Kite (1080p x265 GROUP).mkv", "Ronin Kite, season 1", "Episode 2", "II The Ronin Called Kite");
        t("Lost 4x08 - Meet Kevin.mkv", "Lost, season 4", "Episode 8", "Meet Kevin");
        t("Inception.2010.1080p.BluRay.x264.mkv", "", "Inception 2010", "");
        t("\u{62d}\u{644}\u{642}\u{629} 7.mp4", "", "\u{62d}\u{644}\u{642}\u{629} 7", "");
    }

    #[test]
    fn films_are_not_episodes() {
        for n in ["Inception.2010.1080p.BluRay.x264", "Big Buck Bunny", "clip 1920x1080", "Movie 2160p x265"] {
            assert!(parse(n).is_none(), "{n}: {:?}", parse(n));
        }
    }

    #[test]
    fn finds_neighbours_on_disk() {
        let root = std::env::temp_dir().join(format!("rust-video-player-episodes-{}", std::process::id()));
        let put = |p: &str| {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"").unwrap();
            f
        };
        let next = |p: &Path| neighbour(p, true).map(|x| x.0);
        let a1 = put("Season 1/Dark.S01E01.1080p.mkv");
        let a2 = put("Season 1/Dark.S01E02.1080p.mkv");
        put("Season 1/Dark.S01E02.480p.mkv");
        let a10 = put("Season 1/Dark.S01E10.1080p.mkv");
        put("Season 1/Other.S01E03.1080p.mkv");
        put("Season 1/Dark.S01E03.1080p.srt");
        let b1 = put("Season 2/Dark.S02E01.1080p.mkv");
        let x = put("Season 2/Dark.S02E02.1080p.mkv");
        assert_eq!(next(&a1), Some(a2.clone()), "same release preferred");
        assert_eq!(next(&a2), Some(a10.clone()), "by number, skipping other series and subtitles");
        assert_eq!(next(&a10), Some(b1.clone()), "next season in the folder beside");
        assert_eq!(next(&x), None);
        assert_eq!(neighbour(&a2, false).unwrap().0, a1);
        let m1 = put("مسلسل/الموسم 1/الحلقة 2.mp4");
        let m2 = put("مسلسل/الموسم 2/الحلقة 1.mp4");
        assert_eq!(next(&m1), Some(m2));
        assert_eq!(neighbour(&m1, true).unwrap().1.label(), "Season 2, episode 1");
        assert_eq!(show(&m1).unwrap().1, "مسلسل");
        assert_eq!(show(&a1).unwrap().1, "Dark");
        let list: Vec<_> = all(&a1).iter().map(|x| (x.1.season, x.1.number)).collect();
        assert_eq!(list, [(1, 1), (1, 2), (1, 10), (2, 1), (2, 2)]);
        // Each episode in a folder of its own.
        let s1 = put("Downloads/Lost.S01E01.720p/Lost.S01E01.720p.mkv");
        let s2 = put("Downloads/Lost.S01E02.720p/Lost.S01E02.720p.mkv");
        assert_eq!(next(&s1), Some(s2));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn strange_names() {
        let v = ["[Grp] Hollow x Hollow (2011) - S01E054 - Title [1080p]", "Kabe no Kuni - OADE02 - No Return Part 1", "Show 3x07", "Season 2 Episode 12", "\u{627}\u{644}\u{645}\u{648}\u{633}\u{645} 2 \u{627}\u{644}\u{62d}\u{644}\u{642}\u{629} 5", "Movie 1 - Name (1999)"].map(|s| s.as_bytes().to_vec());
        crate::torture::run("names", &v, &["S01E", "E99999999999", "Season ", "Movie ", "OVA", "x264", " - ", "(", "[", "\u{665}"], 60_000, |b| {
            let s = String::from_utf8_lossy(b);
            let p = PathBuf::from(format!("X:\\none\\{s}.mkv"));
            let _ = (parse(&s).map(|e| e.label()), extra(&s), plain(&s), is_extra(&s), name(&p), show(&p), of(&p));
            let _ = (crate::history::film_name(&s), crate::subfind::year(&s));
        });
    }
}
