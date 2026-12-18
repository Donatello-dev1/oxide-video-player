//! The interface in Arabic. All text passes through one place in the drawing library (see vendor/epaint), where it is
//! translated with the words of arabic.txt, its letters are joined, and every line is put in the order it is read in.
//! So nothing else in the player has to know about it, apart from what is marked as [`literal`].
use egui::text::LayoutJob;
use egui::Galley;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use unicode_bidi::{BidiInfo, Level};

static ARABIC: AtomicBool = AtomicBool::new(false);
/// In front of names and spoken words, which are shown as they are.
const LITERAL: char = '\u{2060}';
/// Around what is read from the left within Arabic.
const LEFT: char = '\u{2066}';
const END: char = '\u{2069}';

thread_local! {
    /// A line of text is being typed into, where every letter has to stay in its place.
    static TYPING: Cell<bool> = const { Cell::new(false) };
    static READY: RefCell<HashMap<String, Arc<str>>> = RefCell::default();
    /// Words that are missing, for tests.
    static MISSING: RefCell<std::collections::BTreeSet<String>> = RefCell::default();
}

/// "ar", "en", or nothing: Arabic for those who have an Arabic keyboard. Returns whether it changed.
pub fn set(choice: &str) -> bool {
    static OWN: OnceLock<bool> = OnceLock::new();
    let on = match choice {
        "ar" => true,
        "en" => false,
        _ => *OWN.get_or_init(|| crate::subtrack::languages().first().is_some_and(|l| l == "Arabic")),
    };
    epaint::text::TEXT_HOOK.get_or_init(|| epaint::text::TextHook { before, after });
    ARABIC.swap(on, Relaxed) != on
}

pub fn on() -> bool {
    ARABIC.load(Relaxed)
}

/// A name, a file or a spoken line: never translated.
pub fn literal(t: &str) -> String {
    if on() { format!("{LITERAL}{t}") } else { crate::arabic::shown(t).into_owned() }
}

/// For Windows, which joins and orders letters itself.
pub fn raw(t: &str) -> String {
    if on() { find(t, 0).unwrap_or_else(|| t.into()).replace([LITERAL, LEFT, END], "") } else { t.into() }
}

/// Runs something that lays out typed text.
pub fn typing<R>(f: impl FnOnce() -> R) -> R {
    let old = TYPING.replace(true);
    let r = f();
    TYPING.set(old);
    r
}

pub fn missing() -> Vec<String> {
    MISSING.with_borrow(|m| m.iter().cloned().collect())
}

struct Form {
    /// What stands between the parts that change, and whether each part must be a number.
    fixed: Vec<&'static str>,
    number: Vec<bool>,
    arabic: &'static str,
}

struct Words {
    exact: HashMap<String, String>,
    forms: Vec<Form>,
}

fn words() -> &'static Words {
    static W: OnceLock<Words> = OnceLock::new();
    W.get_or_init(|| {
        let mut w = Words { exact: HashMap::new(), forms: vec![] };
        for l in include_str!("arabic.txt").lines().filter(|l| !l.starts_with('#')) {
            let Some((e, a)) = l.split_once(" | ").map(|(e, a)| (e.trim(), a.trim())).filter(|x| !x.0.is_empty() && !x.1.is_empty()) else { continue };
            if !e.contains('{') {
                w.exact.insert(e.into(), a.into());
                continue;
            }
            let (mut fixed, mut number, mut rest) = (vec![], vec![], e);
            while let Some(i) = rest.find('{') {
                fixed.push(&rest[..i]);
                let end = i + rest[i..].find('}').unwrap_or(0);
                number.push(&rest[i..=end] == "{n}");
                rest = &rest[end + 1..];
            }
            fixed.push(rest);
            w.forms.push(Form { fixed, number, arabic: a });
        }
        // The more a form says, the sooner it is tried.
        w.forms.sort_by_key(|f| std::cmp::Reverse(f.fixed.iter().map(|x| x.len()).sum::<usize>()));
        w
    })
}

fn numeric(t: &str) -> bool {
    t.starts_with(|c: char| c.is_ascii_digit() || "+-\u{2212}".contains(c)) && t.chars().all(|c| c.is_ascii_digit() || "+-\u{2212}.:%x/".contains(c))
}

fn arabic(t: &str) -> bool {
    t.chars().any(|c| matches!(c as u32, 0x600..=0x6ff | 0xfb50..=0xfdff | 0xfe70..=0xfefc))
}

/// Things that are counted, as Arabic does it: one, two, three to ten, more.
fn count(t: &str) -> Option<String> {
    let (n, what) = t.split_once(' ')?;
    let n: u64 = n.parse().ok()?;
    let [one, two, few, many] = match what {
        "episode" | "episodes" => ["حلقة واحدة", "حلقتان", "حلقات", "حلقة"],
        "season" | "seasons" => ["موسم واحد", "موسمان", "مواسم", "موسمًا"],
        "extra" | "extras" => ["إضافة واحدة", "إضافتان", "إضافات", "إضافة"],
        "min left" => ["باقي دقيقة", "باقي دقيقتين", "دقائق", "دقيقة"],
        "films and episodes" => ["فيلم أو حلقة", "فيلمان أو حلقتان", "أفلام وحلقات", "فيلمًا وحلقة"],
        _ => return None,
    };
    let before = if what == "min left" { "باقي " } else { "" };
    Some(match (n, n % 100) {
        (1, _) => one.into(),
        (2, _) => two.into(),
        (_, 3..=10) => format!("{before}{n} {few}"),
        _ => format!("{before}{n} {many}"),
    })
}

fn fill(f: &Form, t: &str, depth: u8) -> Option<String> {
    let mut rest = t.strip_prefix(f.fixed[0])?;
    let mut parts = vec![];
    for (i, next) in f.fixed[1..].iter().enumerate() {
        let last = i + 2 == f.fixed.len();
        let at = if next.is_empty() && last { rest.len() } else if last { rest.len().checked_sub(next.len()).filter(|_| rest.ends_with(next))? } else { rest.find(next)? };
        let part = &rest[..at];
        if part.is_empty() || (f.number[i] && !numeric(part)) {
            return None;
        }
        parts.push(part);
        rest = &rest[at + next.len()..];
    }
    let done: Vec<Option<String>> = parts.iter().map(|p| find(p, depth + 1)).collect();
    // A form of mere signs says nothing unless one of its parts does.
    if !arabic(f.arabic) && done.iter().all(|d| d.is_none()) {
        return None;
    }
    let mut out = String::new();
    let (mut rest, mut n) = (f.arabic, 0);
    while let Some(i) = rest.find('{') {
        let end = i + rest[i..].find('}')?;
        let which = rest[i + 1..end].parse().unwrap_or(n);
        n += 1;
        out += &rest[..i];
        let part = done.get(which)?.clone().unwrap_or_else(|| parts[which].replace(LITERAL, ""));
        if arabic(&part) { out += &part } else { out.extend([LEFT].into_iter().chain(part.chars()).chain([END])) }
        rest = &rest[end + 1..];
    }
    Some(out + rest)
}

fn find(t: &str, depth: u8) -> Option<String> {
    let inner = t.trim();
    if inner.is_empty() || inner.starts_with(LITERAL) || depth > 4 {
        return None;
    }
    let w = words();
    let around = |a: String| Some(t.replacen(inner, &a, 1));
    if let Some(a) = w.exact.get(inner) {
        return around(a.clone());
    }
    if let Some(a) = count(inner) {
        return around(a);
    }
    // Several lines, then one line made of parts.
    let pieces = |by: &str, joined: &str| {
        let v: Vec<&str> = inner.split(by).collect();
        let done: Vec<Option<String>> = if v.len() > 1 { v.iter().map(|x| find(x, depth + 1)).collect() } else { vec![] };
        let any = done.iter().any(|d| d.is_some());
        any.then(|| done.into_iter().zip(v).map(|(d, x)| d.unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join(joined))
    };
    if inner.contains('\n') {
        return pieces("\n", "\n").and_then(around);
    }
    if let Some(a) = w.forms.iter().find_map(|f| fill(f, inner, depth)) {
        return around(a);
    }
    pieces(", ", "\u{60c} ").and_then(around)
}

fn mirrored(c: char) -> char {
    const PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'), ('\u{ab}', '\u{bb}'), ('\u{2039}', '\u{203a}')];
    PAIRS.iter().find_map(|(a, b)| if c == *a { Some(*b) } else if c == *b { Some(*a) } else { None }).unwrap_or(c)
}

/// Translated, with joined letters and brackets that open to the right side; still in the order it is spoken in.
fn ready(t: &str) -> Arc<str> {
    if let Some(r) = READY.with_borrow(|m| m.get(t).cloned()) {
        return r;
    }
    let known = find(t, 0);
    if known.is_none() && !t.starts_with(LITERAL) && t.chars().filter(|c| c.is_ascii_alphabetic()).count() > 2 {
        MISSING.with_borrow_mut(|m| if m.len() < 2000 { _ = m.insert(t.into()) });
    }
    let t2 = known.unwrap_or_else(|| t.into()).replace(LITERAL, "");
    // Towards the start, which is at the right now.
    let t2 = t2.replace('\u{e72b}', "\u{e72a}").replace('\u{23f5}', "\u{23f4}");
    let out: Arc<str> = if arabic(&t2) {
        let turned: Vec<String> = t2
            .split('\n')
            .map(|l| {
                if !arabic(l) {
                    return l.to_string();
                }
                let info = BidiInfo::new(l, Some(Level::rtl()));
                l.char_indices().map(|(i, c)| if info.levels[i].is_rtl() { mirrored(c) } else { c }).collect()
            })
            .collect();
        crate::arabic::join(&turned.join("\n")).into()
    } else {
        t2.into()
    };
    READY.with_borrow_mut(|m| {
        if m.len() > 4000 {
            m.clear(); // times and figures pile up
        }
        m.insert(t.into(), out.clone());
    });
    out
}

/// Before a text is laid out.
fn before(job: &mut LayoutJob) {
    if !on() || TYPING.get() || job.text.is_empty() {
        return;
    }
    let mut text = String::with_capacity(job.text.len());
    for s in &mut job.sections {
        let r = ready(&job.text[s.byte_range.clone()]);
        let start = text.len();
        text += &r;
        s.byte_range = start..text.len();
    }
    job.text = text;
}

/// After it was laid out: every line in the order for the eye, and beginning at the right.
fn after(g: &mut Galley) {
    if !on() || TYPING.get() {
        return;
    }
    let ppp = g.pixels_per_point;
    let rtl = arabic(&g.job.text);
    // A row without an Arabic letter still belongs to its paragraph.
    let mut reads: Vec<bool> = vec![false; g.rows.len()];
    let mut from = 0;
    for i in 0..g.rows.len() {
        if g.rows[i].row.ends_with_newline || i + 1 == g.rows.len() {
            let rtl = g.rows[from..=i].iter().any(|r| r.row.glyphs.iter().any(|g| arabic(g.chr.encode_utf8(&mut [0; 4]))));
            reads[from..=i].fill(rtl);
            from = i + 1;
        }
    }
    for (placed, rtl) in g.rows.iter_mut().zip(reads) {
        if !rtl {
            continue;
        }
        let text: String = placed.row.glyphs.iter().map(|g| g.chr).collect();
        let row = Arc::make_mut(&mut placed.row);
        let info = BidiInfo::new(&text, Some(Level::rtl()));
        let Some(p) = info.paragraphs.first() else { continue };
        let starts: Vec<usize> = text.char_indices().map(|x| x.0).collect();
        let (levels, runs) = info.visual_runs(p, 0..text.len());
        let mut x = row.glyphs.iter().map(|g| g.pos.x).fold(f32::MAX, f32::min);
        for run in runs {
            let a = starts.partition_point(|s| *s < run.start);
            let b = starts.partition_point(|s| *s < run.end);
            let turned = levels[run.start].is_rtl();
            for k in 0..b - a {
                let g = &mut row.glyphs[if turned { b - 1 - k } else { a + k }];
                // By whole pixels, or the letters get blurred.
                let by = ((x - g.pos.x) * ppp).round() / ppp;
                g.pos.x += by;
                x += g.advance_width;
                if !g.uv_rect.is_nothing() {
                    for v in row.visuals.mesh.vertices.iter_mut().skip(g.first_vertex as usize).take(4) {
                        v.pos.x += by;
                    }
                }
            }
        }
        row.visuals.mesh_bounds = row.visuals.mesh.calc_bounds();
    }
    if g.rows.len() > 1 && rtl && g.job.halign == egui::Align::LEFT {
        for r in &mut g.rows {
            r.pos.x = g.rect.max.x - r.row.size.x;
        }
    }
    g.mesh_bounds = g.mesh_bounds.union(g.rect.expand(2.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(t: &str) -> String {
        find(t, 0).unwrap_or_default().replace([LEFT, END], "")
    }

    #[test]
    fn sentences_numbers_and_parts() {
        assert_eq!(tr("Continue"), "متابعة");
        assert_eq!(tr("Season 1, episode 3, 23 min left"), "الموسم 1، الحلقة 3، باقي 23 دقيقة");
        assert_eq!(tr("Moonfield, season 1"), "Moonfield، الموسم 1");
        assert_eq!(tr("5 seasons, 62 episodes"), "5 مواسم، 62 حلقة");
        assert_eq!(tr("148 episodes, 2 extras, 1 watched"), "148 حلقة، إضافتان، شاهدت 1");
        assert_eq!(tr("Play next: season 2, episode 4"), "التالي: الموسم 2، الحلقة 4");
        assert_eq!(tr("Continuing from 04:18 (Home key: start over)"), "المتابعة من 04:18 (مفتاح Home: من البداية)");
        assert_eq!(tr("Subtitles on: Arabic (a.srt) (250 lines, next line at 00:13)"), "الترجمة: العربية (a.srt) (250 جملة، التالية عند 00:13)");
        assert_eq!(tr("+0.25 s"), "+0.25 ث");
        assert_eq!(tr("Loud, quiet"), "", "not ours");
        assert_eq!(tr("Ronin Kite (2001)"), "");
        assert_eq!(tr("Track 1 [eng] (in the film)"), "المسار 1 [eng] (داخل الفيلم)");
        assert_eq!(tr("Track 2: [x] [jpn]"), "المسار 2: [x] [jpn]");
        assert_eq!(tr("Automatic (+0.00 s)"), "تلقائي (+0.00 ث)");
        assert_eq!(tr("\u{2060}Play"), "", "a name");
        assert_eq!(count("3 episodes").unwrap(), "3 حلقات");
        assert_eq!(count("103 episodes").unwrap(), "103 حلقات");
    }

    #[test]
    fn every_form_can_be_filled() {
        for l in include_str!("arabic.txt").lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let (e, a) = l.split_once(" | ").unwrap_or_else(|| panic!("no translation: {l}"));
            assert_eq!(e.matches('{').count(), a.matches('{').count(), "{l}");
            assert!(!a.trim().is_empty(), "{l}");
        }
    }
}
