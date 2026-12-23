//! Reading subtitles: SubRip, WebVTT and ASS text with their styling, and anything else through FFmpeg.
use anyhow::{bail, Result};
use ffmpeg_sys_next as ff;
use std::collections::HashMap;
use std::ffi::{CStr};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use windows::Win32::Globalization::{MultiByteToWideChar, CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};

#[derive(Clone)]
pub struct SubImage {
    pub x: f32,
    pub y: f32,
    pub w: u32,
    pub h: u32,
    /// Canvas the coordinates refer to.
    pub cw: f32,
    pub ch: f32,
    pub pixels: Arc<Packed>,
}

/// A picture of few colours as runs of the same one: most of a subtitle picture is nothing, so this is a small part
/// of what its colours one by one would take.
pub struct Packed {
    /// Red, green, blue and how much is seen, for every number.
    colours: Vec<[u8; 4]>,
    /// How many in a row, then which colour.
    runs: Vec<u8>,
}

impl Packed {
    /// `rows` of `w` colour numbers each, `stride` apart.
    pub fn new(data: &[u8], w: usize, h: usize, stride: usize, colours: Vec<[u8; 4]>) -> Self {
        let mut runs = vec![];
        for row in data.chunks(stride.max(1)).take(h) {
            for same in row[..w.min(row.len())].chunk_by(|a, b| a == b) {
                for part in same.chunks(255) {
                    runs.extend([part.len() as u8, part[0]]);
                }
            }
        }
        runs.shrink_to_fit();
        Self { colours, runs }
    }

    /// The whole picture again, four values to a point.
    pub fn rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.runs.len() * 8);
        for r in self.runs.chunks_exact(2) {
            let c = self.colours.get(r[1] as usize).copied().unwrap_or_default();
            (0..r[0]).for_each(|_| out.extend_from_slice(&c));
        }
        out
    }
}

/// A stretch of text with one appearance. `None` leaves it to the player's own style.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Option<[u8; 3]>,
    /// Share of the picture height.
    pub size: Option<f32>,
    pub font: Option<String>,
}

/// Styling that comes from the subtitle file.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Look {
    pub runs: Vec<Run>,
    /// Place as on a numeric keypad: 1-3 bottom, 4-6 middle, 7-9 top. 0 when the file does not say.
    pub align: u8,
    /// Exact point in the picture, 0 to 1 each way.
    pub pos: Option<(f32, f32)>,
    pub outline: Option<[u8; 3]>,
    /// Seconds it takes to appear and to vanish.
    pub fade: Option<(f32, f32)>,
}

#[derive(Clone)]
pub struct SubItem {
    pub start: f64,
    pub end: f64,
    /// Plain text, for lists, searching and the timing strip.
    pub text: String,
    pub images: Vec<SubImage>,
    pub look: Option<Arc<Look>>,
    /// More than plain text: as the file has it, for libass.
    pub sign: Option<Arc<crate::signs::Sign>>,
}

impl SubItem {
    fn new(start: f64, end: f64, look: Look) -> Self {
        let text = look.runs.iter().map(|r| r.text.as_str()).collect::<String>().trim().to_string();
        Self { start, end, text, images: vec![], look: Some(Arc::new(look)), sign: None }
    }

    /// How much of it is there at file time `t`, from 0 to 1.
    pub fn seen(&self, t: f64) -> f32 {
        let Some((a, b)) = self.look.as_ref().and_then(|l| l.fade) else { return 1.0 };
        let (since, left) = ((t - self.start) as f32, (self.end - t) as f32);
        let part = |x: f32, whole: f32| if whole > 0.0 { (x / whole).clamp(0.0, 1.0) } else { 1.0 };
        part(since, a).min(part(left, b))
    }
}

pub fn insert(list: &mut Vec<SubItem>, items: Vec<SubItem>) {
    for it in items {
        // Bitmap formats end a picture with the next event.
        if let Some(prev) = list.iter_mut().rev().find(|p| !p.images.is_empty() && p.start < it.start && p.end > it.start) {
            if it.text.is_empty() {
                prev.end = it.start;
            }
        }
        if it.text.is_empty() && it.images.is_empty() && it.sign.is_none() {
            continue;
        }
        if list.iter().rev().take(50).any(|p| (p.start - it.start).abs() < 1e-3 && p.text == it.text && p.images.len() == it.images.len() && p.sign == it.sign) {
            continue;
        }
        let i = list.partition_point(|p| p.start <= it.start);
        list.insert(i, it);
    }
}

/// Size of the picture in which subtitles made of pictures have their places. In the bare files of a DVD (.vob) they do
/// not say it. Then it is the whole picture of a DVD, or else that of the `film`.
fn canvas(own: (i32, i32), dvd: bool, film: (i32, i32)) -> (f32, f32) {
    let usual = if dvd && film.1 <= 576 { (720, if [480, 240].contains(&film.1) { 480 } else { 576 }) } else { film };
    let (w, h) = [own, usual].into_iter().find(|x| x.0 > 0 && x.1 > 0).unwrap_or((720, 576));
    (w as f32, h as f32)
}

/// Turns one packet into lines. `styles` is the ASS header of the track, or `None` for formats without styling. `film`:
/// size of the pictures of the film.
pub unsafe fn decode(ctx: *mut ff::AVCodecContext, pkt: *mut ff::AVPacket, tb: f64, start: f64, styles: Option<&Styles>, film: (i32, i32)) -> Vec<SubItem> {
    let header = styles.map(|s| s.header.clone());
    let mut sub: ff::AVSubtitle = std::mem::zeroed();
    let mut got = 0;
    if ff::avcodec_decode_subtitle2(ctx, &mut sub, &mut got, pkt) < 0 || got == 0 {
        return vec![];
    }
    let t = (*pkt).pts as f64 * tb - start;
    let begin = t + sub.start_display_time as f64 / 1000.0;
    let end = if sub.end_display_time != 0 && sub.end_display_time != u32::MAX {
        t + sub.end_display_time as f64 / 1000.0
    } else if (*pkt).duration > 0 {
        t + (*pkt).duration as f64 * tb
    } else {
        begin + 20.0
    };
    let mut out = vec![];
    let mut images = vec![];
    let (cw, ch) = canvas(((*ctx).width, (*ctx).height), (*ctx).codec_id == ff::AVCodecID::AV_CODEC_ID_DVD_SUBTITLE, film);
    for i in 0..sub.num_rects as usize {
        let r = *sub.rects.add(i);
        if !(*r).ass.is_null() {
            let line = CStr::from_ptr((*r).ass).to_string_lossy().into_owned();
            let f: Vec<&str> = line.splitn(9, ',').collect();
            if f.len() == 9 {
                let plain = Styles::default();
                let look = styles.unwrap_or(&plain).look(f[2], f[8], styles.is_some());
                let mut item = SubItem::new(begin, end, look);
                // "ReadOrder,Layer,Style,Name,..."
                item.sign = header.as_ref().and_then(|h| crate::signs::sign(h, f[1].trim().parse().unwrap_or(0), &f[2..].join(","), f[8]));
                out.push(item);
            }
        } else if !(*r).text.is_null() {
            let text = CStr::from_ptr((*r).text).to_string_lossy().into_owned();
            out.push(SubItem::new(begin, end, Look { runs: vec![Run { text, ..Default::default() }], ..Default::default() }));
        } else if (*r).w > 0 && (*r).h > 0 && !(*r).data[0].is_null() && !(*r).data[1].is_null() {
            let (w, h, stride) = ((*r).w as usize, (*r).h as usize, (*r).linesize[0] as usize);
            let n = ((*r).nb_colors.clamp(1, 256)) as usize;
            let pal = std::slice::from_raw_parts((*r).data[1] as *const u32, n);
            let colours = pal.iter().map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8, (c >> 24) as u8]).collect();
            let data = std::slice::from_raw_parts((*r).data[0], stride * (h - 1) + w);
            let pixels = Arc::new(Packed::new(data, w, h, stride, colours));
            images.push(SubImage { x: (*r).x as f32, y: (*r).y as f32, w: w as u32, h: h as u32, cw, ch, pixels });
        }
    }
    ff::avsubtitle_free(&mut sub);
    if !images.is_empty() || out.is_empty() {
        out.push(SubItem { start: begin, end, text: String::new(), images, look: None, sign: None });
    }
    out
}

/// Styles defined by an ASS file or track.
#[derive(Clone, Debug)]
pub struct Styles {
    /// The text they were read from, up to the lines.
    header: Arc<str>,
    width: f32,
    height: f32,
    named: HashMap<String, Style>,
}

impl Default for Styles {
    fn default() -> Self {
        Self { header: "".into(), width: 0.0, height: 0.0, named: HashMap::new() }
    }
}

#[derive(Clone, Default, Debug)]
struct Style {
    font: String,
    size: f32,
    color: Option<[u8; 3]>,
    outline: Option<[u8; 3]>,
    bold: bool,
    italic: bool,
    underline: bool,
    align: u8,
}

/// &HAABBGGRR, or a plain number in old files.
fn ass_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    let v = match s.parse::<i64>() {
        Ok(v) if !s.starts_with('&') => v as u32,
        _ => u32::from_str_radix(s.trim_matches('&').trim_start_matches(['H', 'h']), 16).ok()?,
    };
    Some([v as u8, (v >> 8) as u8, (v >> 16) as u8])
}

/// Places as numbered by SSA and by \\a: 1-3 bottom, 5-7 top, 9-11 middle.
fn old_place(v: u8) -> Option<u8> {
    match v {
        1..=3 => Some(v),
        5..=7 => Some(v + 2),
        9..=11 => Some(v - 5),
        _ => None,
    }
}

/// A number as a file should have it. Rust also reads "inf" and "nan", which would spoil every size and place reckoned from them.
fn real(s: &str) -> Option<f32> {
    s.trim().parse().ok().filter(|v: &f32| v.is_finite())
}

impl Styles {
    pub fn parse(header: &str) -> Self {
        let end = header.find("[Events]").or_else(|| header.find("[events]")).unwrap_or(header.len());
        let mut s = Self { header: header[..end].into(), width: 384.0, height: 288.0, named: HashMap::new() };
        let mut columns: Vec<String> = vec![];
        let mut old = false;
        for l in header.lines() {
            if l.trim_start().starts_with('[') {
                old = l.trim().eq_ignore_ascii_case("[V4 Styles]");
            }
            let Some((k, v)) = l.split_once(':') else { continue };
            match k.trim() {
                "PlayResX" => s.width = real(v).unwrap_or(s.width),
                "PlayResY" => s.height = real(v).unwrap_or(s.height),
                "Format" if columns.is_empty() || v.contains("Fontname") => columns = v.split(',').map(|c| c.trim().to_lowercase()).collect(),
                "Style" => {
                    let f: Vec<&str> = v.split(',').map(str::trim).collect();
                    let get = |n: &str| columns.iter().position(|c| c == n).and_then(|i| f.get(i)).copied().unwrap_or("");
                    let on = |n: &str| get(n).starts_with('-') || get(n) == "1";
                    let style = Style {
                        font: get("fontname").trim_start_matches('@').to_string(),
                        size: real(get("fontsize")).unwrap_or(0.0),
                        color: ass_color(get("primarycolour")),
                        outline: ass_color(get("outlinecolour")),
                        bold: on("bold"),
                        italic: on("italic"),
                        underline: on("underline"),
                        align: get("alignment").parse().ok().and_then(|a| if old { old_place(a) } else { Some(a).filter(|a| (1..=9).contains(a)) }).unwrap_or(2),
                    };
                    s.named.insert(get("name").trim_start_matches('*').to_string(), style);
                }
                _ => {}
            }
        }
        s
    }

    /// Applies a style and the override codes inside `text`. `styled` is false for formats where only codes count.
    fn look(&self, style: &str, text: &str, styled: bool) -> Look {
        let base = self.named.get(style.trim().trim_start_matches('*')).or_else(|| self.named.get("Default")).cloned().unwrap_or_default();
        let (w, h) = (self.width.max(1.0), self.height.max(1.0));
        let plain = |s: &Style| Run {
            bold: s.bold,
            italic: s.italic,
            underline: s.underline,
            color: s.color.filter(|_| styled),
            size: (styled && s.size > 0.0).then_some(s.size / h),
            font: (styled && !s.font.is_empty()).then(|| s.font.clone()),
            ..Default::default()
        };
        let mut look = Look { align: if styled { base.align } else { 0 }, outline: base.outline.filter(|_| styled), ..Default::default() };
        let mut now = plain(&base);
        let mut drawing = false;
        let mut rest = text;
        let add = |look: &mut Look, now: &Run, t: &str| {
            if !t.is_empty() {
                let text = t.replace("\\N", "\n").replace("\\n", " ").replace("\\h", " ");
                look.runs.push(Run { text, ..now.clone() });
            }
        };
        while let Some(i) = rest.find('{') {
            let Some(j) = rest[i..].find('}') else { break };
            if !drawing {
                add(&mut look, &now, &rest[..i]);
            }
            for code in rest[i + 1..i + j].split('\\').skip(1).map(str::trim) {
                let num = |p: &str| code.strip_prefix(p).and_then(real);
                if let Some(v) = code.strip_prefix("an").and_then(|v| v.parse::<u8>().ok()).filter(|v| (1..=9).contains(v)) {
                    look.align = v;
                } else if let Some(v) = code.strip_prefix('a').and_then(|v| v.parse().ok()).and_then(old_place) {
                    look.align = v;
                } else if let Some(v) = code.strip_prefix("pos(").or(code.strip_prefix("move(")) {
                    let n: Vec<f32> = v.trim_end_matches(')').split(',').filter_map(real).collect();
                    if n.len() >= 2 {
                        look.pos = Some((n[0] / w, n[1] / h));
                    }
                } else if let Some(v) = code.strip_prefix("fad(") {
                    let n: Vec<f32> = v.trim_end_matches(')').split(',').filter_map(real).collect();
                    if let [a, b] = n[..] {
                        look.fade = Some((a / 1000.0, b / 1000.0));
                    }
                } else if let Some(v) = num("fs").filter(|v| *v > 0.0) {
                    now.size = Some(v / h);
                } else if let Some(v) = code.strip_prefix("fn") {
                    now.font = (!v.is_empty()).then(|| v.to_string());
                } else if code == "c" || code == "1c" {
                    now.color = base.color.filter(|_| styled);
                } else if let Some(v) = code.strip_prefix("1c").or(code.strip_prefix("c")).filter(|v| v.starts_with('&')) {
                    now.color = ass_color(v);
                } else if let Some(v) = code.strip_prefix("3c").filter(|v| v.starts_with('&')) {
                    look.outline = ass_color(v);
                } else if let Some(v) = num("b") {
                    now.bold = v != 0.0 && v != 400.0;
                } else if let Some(v) = num("i") {
                    now.italic = v != 0.0;
                } else if let Some(v) = num("u") {
                    now.underline = v != 0.0;
                } else if let Some(v) = num("p") {
                    drawing = v != 0.0;
                } else if let Some(v) = code.strip_prefix('r') {
                    now = plain(self.named.get(v).unwrap_or(&base));
                }
            }
            rest = &rest[i + j + 1..];
        }
        if !drawing {
            add(&mut look, &now, rest);
        }
        look
    }
}

/// UTF-8 / UTF-16 by content, otherwise the chosen Windows codepage (0 = guess, 1256 = Arabic).
pub fn decode_text(b: &[u8], codepage: u32) -> String {
    if let Some(r) = b.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(r).into_owned();
    }
    let wide = |r: &[u8], f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&r.chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>());
    if let Some(r) = b.strip_prefix(&[0xff, 0xfe]) {
        return wide(r, u16::from_le_bytes);
    }
    if let Some(r) = b.strip_prefix(&[0xfe, 0xff]) {
        return wide(r, u16::from_be_bytes);
    }
    // UTF-16 without its mark: every other byte of digits, spaces and line ends is zero.
    let zeros = |at: usize| b.iter().take(4000).skip(at).step_by(2).filter(|c| **c == 0).count() * 10;
    if zeros(1).max(zeros(0)) > b.len().min(4000) {
        return wide(b, if zeros(1) > zeros(0) { u16::from_le_bytes } else { u16::from_be_bytes });
    }
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    let read = |cp: u32| unsafe {
        let n = MultiByteToWideChar(cp, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None);
        let mut w = vec![0u16; n.max(0) as usize];
        MultiByteToWideChar(cp, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut w));
        String::from_utf16_lossy(&w)
    };
    if codepage != 0 {
        return read(codepage);
    }
    // In codepage 1256 whole Arabic words are high bytes; Western text has an accented letter here and there.
    let words = b.split(|c| *c < 0xc0).filter(|w| !w.is_empty());
    let (long, all) = words.fold((0, 0), |(l, a), w| (l + if w.len() >= 3 { w.len() } else { 0 }, a + w.len()));
    if long * 2 > all { read(1256) } else { read(CP_ACP) }
}

fn time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let mut t = 0.0;
    for p in s.split(':') {
        t = t * 60.0 + p.trim().parse::<f64>().ok()?;
    }
    Some(t).filter(|t| t.is_finite())
}

fn sorted(mut v: Vec<SubItem>) -> Vec<SubItem> {
    // Rust reads "nan" and "inf" as numbers too. An end of NaN is still to be found, see `close_open_ends`.
    v.retain(|i| i.start.is_finite() && !i.end.is_infinite() && (!i.text.is_empty() || !i.images.is_empty() || i.sign.is_some()));
    crate::signs::sort_out(&mut v);
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    v
}

/// SubRip and WebVTT.
pub fn parse_srt(text: &str) -> Vec<SubItem> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = vec![];
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let Some((a, b)) = l.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (time(a), b.trim().split_whitespace().next().and_then(time)) else { continue };
        let mut body: Vec<&str> = vec![];
        while let Some(n) = lines.next_if(|n| !n.trim().is_empty() && !n.contains("-->")) {
            body.push(n.trim_end());
        }
        // Without an empty line in between, the number of the next line ends up here.
        if body.len() > 1 && lines.peek().is_some_and(|n| n.contains("-->")) && body[body.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            body.pop();
        }
        let mut look = tagged(&body.join("\n"));
        // WebVTT: "line:0" and the like put it at the top.
        let line = b.split_whitespace().find_map(|w| w.strip_prefix("line:")).map(|v| v.split(',').next().unwrap_or(v));
        let high = line.is_some_and(|v| v.strip_suffix('%').map_or_else(|| v.parse::<f32>().is_ok_and(|v| (0.0..6.0).contains(&v)), |v| v.parse::<f32>().is_ok_and(|v| v < 40.0)));
        if high && look.align == 0 {
            look.align = 8;
        }
        out.push(SubItem::new(start, end, look));
    }
    sorted(out)
}

/// <i>, <b>, <u>, <font color> and {\an8} in SubRip text.
fn tagged(s: &str) -> Look {
    let mut look = Styles::default().look("", "", false);
    let mut now = Run::default();
    let mut rest = s;
    let mut text = String::new();
    while let Some(i) = rest.find(['<', '{']) {
        let close = if rest[i..].starts_with('<') { '>' } else { '}' };
        let Some(j) = rest[i..].find(close) else { break };
        let inner = &rest[i + 1..i + j];
        text.push_str(&rest[..i]);
        // Keep things like "a < b" that are not tags.
        // WebVTT marks the moment of each word with <00:00:02.500>.
        let moment = close == '>' && inner.contains(':') && inner.chars().all(|c| c.is_ascii_digit() || ":.".contains(c));
        if moment || inner.starts_with(|c: char| c.is_ascii_alphabetic() || "/\\".contains(c)) {
            if !text.is_empty() {
                look.runs.push(Run { text: std::mem::take(&mut text), ..now.clone() });
            }
            let low = inner.to_lowercase();
            match low.as_str() {
                "i" | "/i" => now.italic = low == "i",
                "b" | "/b" => now.bold = low == "b",
                "u" | "/u" => now.underline = low == "u",
                "/font" | "/c" => now.color = None,
                _ if low.starts_with("c.") => now.color = low.split('.').skip(1).find_map(html_color),
                _ if low.starts_with("font") => now.color = low.split("color=").nth(1).and_then(|c| html_color(c.trim_matches(['"', '\'', ' ']))),
                _ => {
                    for c in low.split('\\') {
                        match c.strip_prefix("an").and_then(|v| v.parse().ok()) {
                            Some(v @ 1..=9) => look.align = v,
                            _ => now.italic = if c == "i1" { true } else if c == "i0" { false } else { now.italic },
                        }
                    }
                }
            }
        } else {
            text.push_str(&rest[i..i + j + 1]);
        }
        rest = &rest[i + j + 1..];
    }
    text.push_str(rest);
    if !text.is_empty() {
        look.runs.push(Run { text, ..now });
    }
    look.runs.iter_mut().filter(|r| r.text.contains('&')).for_each(|r| r.text = entities(&r.text));
    look
}

fn entities(s: &str) -> String {
    let named = [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&#39;", "'"), ("&lrm;", "\u{200e}"), ("&rlm;", "\u{200f}"), ("&amp;", "&")];
    named.iter().fold(s.to_string(), |s, (a, b)| s.replace(a, b))
}

/// Text subtitles of any kind, told apart by what is in them rather than by their names. `fps` is the rate of the
/// film, for files that count pictures. `None` when it is none of these.
fn parse(text: &str, fps: f64) -> Option<Vec<SubItem>> {
    let head: String = text.chars().take(4000).collect::<String>().to_lowercase();
    let first = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(if head.contains("<sami") {
        parse_sami(text)
    } else if head.contains("<tt ") || head.contains("<tt>") || head.contains("<tt:tt") {
        parse_ttml(text, fps)
    } else if head.contains("[events]") || head.contains("[script info]") {
        parse_ass(text)
    } else if text.contains("-->") {
        parse_srt(text)
    } else if bracketed(first, '{', '}').is_some() || bracketed(first, '[', ']').is_some() {
        parse_counted(text, fps)
    } else {
        let v = parse_clocked(text);
        if v.is_empty() {
            return None;
        }
        v
    })
}

/// The two numbers in front of "{25}{50}text" or "[20][40]text".
fn bracketed(l: &str, open: char, close: char) -> Option<(f64, f64, &str)> {
    let (a, rest) = l.strip_prefix(open)?.split_once(close)?;
    let (b, rest) = rest.strip_prefix(open)?.split_once(close)?;
    let a: f64 = a.trim().parse().ok()?;
    // An empty end means until the next line.
    Some((a, if b.trim().is_empty() { f64::NAN } else { b.trim().parse().ok()? }, rest))
}

/// MicroDVD counts pictures, MPL2 tenths of a second.
fn parse_counted(text: &str, fps: f64) -> Vec<SubItem> {
    let mut rate = if fps > 1.0 { fps } else { 24000.0 / 1001.0 };
    let mut out: Vec<SubItem> = vec![];
    for (n, l) in text.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        let (unit, (a, b, body)) = match (bracketed(l, '{', '}'), bracketed(l, '[', ']')) {
            (Some(x), _) => (rate, x),
            (_, Some(x)) => (10.0, x),
            _ => continue,
        };
        // "{1}{1}25.000" tells the rate.
        if let Some(r) = body.trim().parse::<f64>().ok().filter(|r| n == 0 && a <= 1.0 && b <= 1.0 && (10.0..=121.0).contains(r)) {
            rate = r;
            continue;
        }
        let mut look = Look::default();
        let mut whole = Run::default();
        for (i, line) in body.split('|').enumerate() {
            let mut now = whole.clone();
            let mut line = line.trim();
            if i > 0 {
                look.runs.push(Run { text: "\n".into(), ..Default::default() });
            }
            // {y:i} and {c:$BBGGRR}; a capital letter holds for all lines. MPL2 writes "/" for slanted.
            while let Some((code, rest)) = line.strip_prefix('{').and_then(|x| x.split_once('}')).filter(|x| x.0.contains(':')) {
                let (k, v) = code.split_once(':').unwrap();
                match k {
                    "y" | "Y" => v.to_lowercase().split(',').for_each(|c| (now.italic, now.bold, now.underline) = (now.italic || c == "i", now.bold || c == "b", now.underline || c == "u")),
                    "c" | "C" => now.color = ass_color(&format!("&H{}", v.trim_start_matches('$'))),
                    _ => {}
                }
                if k.chars().all(char::is_uppercase) {
                    whole = now.clone();
                }
                line = rest.trim_start();
            }
            if let Some(rest) = line.strip_prefix('/').filter(|_| unit == 10.0) {
                now.italic = true;
                line = rest;
            }
            look.runs.push(Run { text: line.into(), ..now });
        }
        out.push(SubItem::new(a / unit, b / unit, look));
    }
    close_open_ends(sorted(out))
}

/// Lines that only say when they begin last until the next one, but not forever.
fn close_open_ends(mut v: Vec<SubItem>) -> Vec<SubItem> {
    for i in 0..v.len() {
        if v[i].end.is_nan() {
            let next = v.get(i + 1).map_or(f64::MAX, |n| n.start);
            v[i].end = next.min(v[i].start + 5.0);
        }
    }
    v
}

/// SubViewer, "00:00:02.00,00:00:04.00" above the text, and TMPlayer, "00:00:02:text".
fn parse_clocked(text: &str) -> Vec<SubItem> {
    let clock = |s: &str| if s.matches(':').count() == 2 { time(s) } else { None };
    let mut out = vec![];
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(l) = lines.next() {
        if let Some((Some(a), Some(b))) = l.split_once(',').map(|(a, b)| (clock(a), clock(b))) {
            let mut body = vec![];
            while let Some(n) = lines.next_if(|n| !n.is_empty()) {
                body.push(n.replace("[br]", "\n"));
            }
            out.push(SubItem::new(a, b, tagged(&body.join("\n"))));
        } else if let Some((i, _)) = l.char_indices().filter(|(_, c)| ":=".contains(*c)).nth(2) {
            if let Some(a) = clock(&l[..i]) {
                out.push(SubItem::new(a, f64::NAN, tagged(&l[i + 1..].replace('|', "\n"))));
            }
        }
    }
    close_open_ends(sorted(out))
}

/// Text between two places of a page, with its line breaks as they are meant.
fn page_text(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('>') else { break };
        let t = rest[i + 1..i + j].trim().trim_end_matches('/').trim().to_lowercase();
        let t = t.strip_prefix("tt:").unwrap_or(&t);
        if t == "br" || t.starts_with("br ") {
            out.truncate(out.trim_end().len());
            out.push('\n');
        } else if ["i", "/i", "b", "/b", "u", "/u", "/font"].contains(&t) || t.starts_with("font ") {
            out += &rest[i..i + j + 1];
        }
        rest = rest[i + j + 1..].trim_start_matches(if t.starts_with("br") { ' ' } else { '\0' });
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// Positions of a tag, whatever its case.
fn tags<'a>(low: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    low.match_indices(name).map(|x| x.0).filter(move |i| low[i + name.len()..].starts_with(|c: char| c.is_whitespace() || c == '>'))
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let low = tag.to_ascii_lowercase();
    let i = low.match_indices(name).map(|x| x.0).find(|i| *i > 0 && low.as_bytes()[i - 1].is_ascii_whitespace() && low[i + name.len()..].trim_start().starts_with('='))?;
    let v = tag[i + name.len()..].trim_start()[1..].trim_start();
    match v.chars().next()? {
        q @ ('"' | '\'') => v[1..].split(q).next(),
        _ => v.split(|c: char| c.is_whitespace() || c == '>').next(),
    }
}

/// SAMI: every <SYNC Start=ms> replaces what was shown before.
fn parse_sami(text: &str) -> Vec<SubItem> {
    let low = text.to_ascii_lowercase();
    let at: Vec<usize> = tags(&low, "<sync").collect();
    let mut out: Vec<SubItem> = vec![];
    let mut class: Option<String> = None;
    for (n, i) in at.iter().enumerate() {
        let part = &text[*i..at.get(n + 1).copied().unwrap_or(text.len())];
        let Some((head, body)) = part.split_once('>') else { continue };
        let Some(t) = attribute(head, "start").and_then(|v| v.trim_end_matches("ms").parse::<f64>().ok()) else { continue };
        let t = t / 1000.0;
        // One file can hold several languages, each with a class of its own; the first is used.
        let mine = attribute(body.split('>').next().unwrap_or(""), "class").map(str::to_lowercase);
        if class.is_none() {
            class = mine.clone();
        }
        if mine.is_some() && mine != class {
            continue;
        }
        if let Some(p) = out.last_mut().filter(|p| p.end.is_nan()) {
            p.end = t;
        }
        let item = SubItem::new(t, f64::NAN, tagged(&page_text(body)));
        if !item.text.is_empty() {
            out.push(item);
        }
    }
    close_open_ends(sorted(out))
}

/// TTML, also called DFXP.
fn parse_ttml(text: &str, fps: f64) -> Vec<SubItem> {
    let low = text.to_ascii_lowercase();
    let number = |n: &str| attribute(&text[..low.find("<body").or(low.find("<tt:body")).unwrap_or(0)], n).and_then(|v| v.parse::<f64>().ok());
    let rate = number("ttp:framerate").filter(|r| *r > 0.0).unwrap_or(if fps > 1.0 { fps } else { 30.0 });
    let ticks = number("ttp:tickrate").filter(|r| *r > 0.0).unwrap_or(rate);
    let moment = |s: &str| -> Option<f64> {
        for (unit, f) in [("ms", 0.001), ("s", 1.0), ("t", 1.0 / ticks), ("f", 1.0 / rate), ("m", 60.0), ("h", 3600.0)] {
            if let Some(v) = s.strip_suffix(unit) {
                return Some(v.parse::<f64>().ok()? * f);
            }
        }
        // A fourth part counts pictures.
        match s.match_indices(':').nth(2) {
            Some((i, _)) => Some(time(&s[..i])? + s[i + 1..].parse::<f64>().ok()? / rate),
            None => time(s),
        }
    };
    let mut out = vec![];
    for name in ["<p", "<tt:p"] {
        let at: Vec<usize> = tags(&low, name).collect();
        for (n, i) in at.iter().enumerate() {
            // A line ends before the next one begins, so only so far is looked for its end.
            let part = *i..at.get(n + 1).copied().unwrap_or(text.len());
            let Some((head, rest)) = text[part.clone()].split_once('>') else { continue };
            let end = low[part.start + head.len() + 1..part.end].find(&format!("</{}", &name[1..])).unwrap_or(0);
            let Some(a) = attribute(head, "begin").and_then(moment) else { continue };
            let b = attribute(head, "end").and_then(moment).or_else(|| Some(a + attribute(head, "dur").and_then(moment)?)).unwrap_or(f64::NAN);
            out.push(SubItem::new(a, b, tagged(&page_text(&rest[..end]))));
        }
    }
    close_open_ends(sorted(out))
}

fn html_color(s: &str) -> Option<[u8; 3]> {
    let s = s.split(['"', '\'', ' ']).next()?;
    let hex = |h: &str| u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6).map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    hex(s.trim_start_matches('#')).or(match s {
        "white" => Some([255, 255, 255]),
        "yellow" => Some([255, 255, 0]),
        "red" => Some([255, 0, 0]),
        "green" | "lime" => Some([0, 255, 0]),
        "cyan" | "aqua" => Some([0, 255, 255]),
        "blue" => Some([60, 90, 255]),
        _ => None,
    })
}

/// .ass and .ssa files.
pub fn parse_ass(text: &str) -> Vec<SubItem> {
    let styles = Styles::parse(text);
    let mut columns: Vec<String> = ["layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text"].map(String::from).into();
    let mut events = false;
    let mut out = vec![];
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            events = l.eq_ignore_ascii_case("[events]");
        } else if let Some(f) = l.strip_prefix("Format:").filter(|_| events) {
            columns = f.split(',').map(|c| c.trim().to_lowercase()).collect();
        } else if let Some(d) = l.strip_prefix("Dialogue:") {
            let f: Vec<&str> = d.splitn(columns.len(), ',').collect();
            let get = |n: &str| columns.iter().position(|c| c == n).and_then(|i| f.get(i)).copied().unwrap_or("");
            if let (Some(a), Some(b)) = (time(get("start")), time(get("end"))) {
                let mut item = SubItem::new(a, b, styles.look(get("style"), get("text"), true));
                let margin = |n: &str| get(n).trim().parse::<i32>().unwrap_or(0);
                let rest = format!("{},{},{},{},{},{},{}", get("style").trim(), get("name").trim(), margin("marginl"), margin("marginr"), margin("marginv"), get("effect").trim(), get("text"));
                item.sign = crate::signs::sign(&styles.header, margin("layer"), &rest, get("text"));
                out.push(item);
            }
        }
    }
    sorted(out)
}

/// Marks without a direction of their own. The Arabic question mark and comma have one and are typed where they belong.
fn mark(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | ',' | ':' | ';' | '\u{2026}' | '-')
}

/// Marks no Arabic line can begin with, whatever the rest of the file is like.
fn closing(c: char) -> bool {
    matches!(c, '\u{60c}' | '\u{61b}' | '\u{61f}')
}

fn right_to_left(s: &str) -> bool {
    s.chars().find(|c| c.is_alphabetic()).is_some_and(|c| matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff))
}

/// Many Arabic subtitles are typed for players that only write from left to right: the full stop then stands before
/// the first word. When a whole file is like that, the marks go back to where they belong.
fn mend_punctuation(mut items: Vec<SubItem>) -> Vec<SubItem> {
    let (mut front, mut back) = (0, 0);
    for l in items.iter().flat_map(|i| i.text.lines()).map(str::trim).filter(|l| right_to_left(l)) {
        // A dash in front opens a dialogue line, which is right as it is.
        match (l.starts_with(|c| mark(c) && c != '-'), l.ends_with(|c| mark(c) && c != '-')) {
            (true, false) => front += 1,
            (false, true) => back += 1,
            _ => {}
        }
    }
    let whole = front >= 8 && front >= back * 4;
    let stray = |l: &str| {
        let l = l.trim();
        l.starts_with(closing) && right_to_left(l) && !l.ends_with(|c| mark(c) || closing(c))
    };
    for i in &mut items {
        if !whole && !i.text.lines().any(stray) {
            continue;
        }
        let Some(look) = &i.look else { continue };
        let mut look = (**look).clone();
        // Letters with the run they belong to, line by line.
        let all: Vec<(char, usize)> = look.runs.iter().enumerate().flat_map(|(n, r)| r.text.chars().map(move |c| (c, n))).collect();
        let mut out: Vec<(char, usize)> = vec![];
        for (n, line) in all.split(|x| x.0 == '\n').enumerate() {
            if n > 0 {
                let before = out.last().map_or(0, |x| x.1);
                out.push(('\n', before));
            }
            let text: String = line.iter().map(|x| x.0).collect();
            if !right_to_left(&text) || (!whole && !stray(&text)) {
                out.extend(line);
                continue;
            }
            let blank = |x: &&(char, usize)| x.0.is_whitespace();
            let (a, b) = (line.iter().take_while(blank).count(), line.iter().rev().take_while(blank).count());
            let core = &line[a..line.len() - b];
            let lead = core.iter().take_while(|x| (whole && mark(x.0)) || closing(x.0)).count();
            let tail = if whole { core[lead..].iter().rev().take_while(|x| mark(x.0)).count() } else { 0 };
            let (first, middle, last) = (&core[..lead], &core[lead..core.len() - tail], &core[core.len() - tail..]);
            let gap = |m: &[(char, usize)]| m.iter().rev().take_while(|x| x.0.is_whitespace()).count();
            let middle = &middle[..middle.len() - gap(middle)];
            let middle = &middle[middle.iter().take_while(|x| x.0.is_whitespace()).count()..];
            let (from, to) = (middle.first().map_or(0, |x| x.1), middle.last().map_or(0, |x| x.1));
            // Runs have to stay in order, so moved marks take the look of their new neighbour.
            out.extend(last.iter().map(|x| (x.0, from)));
            out.extend(middle);
            out.extend(first.iter().map(|x| (x.0, to)));
        }
        look.runs.iter_mut().for_each(|r| r.text.clear());
        out.iter().for_each(|(c, n)| look.runs[*n].text.push(*c));
        i.text = look.runs.iter().map(|r| r.text.as_str()).collect::<String>().trim().to_string();
        i.look = Some(Arc::new(look));
    }
    items
}

/// Text is parsed here; pictures go through FFmpeg. `fps` is the rate of the film.
pub fn load(path: &Path, codepage: u32, fps: f64, stop: &Arc<AtomicBool>) -> Result<Vec<SubItem>> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let index = path.with_extension("idx");
    let read = || -> Result<Option<Vec<SubItem>>> {
        // Pictures take megabytes, text does not.
        if ["sup", "idx"].contains(&ext.as_str()) || std::fs::metadata(path)?.len() > 20_000_000 {
            return Ok(None);
        }
        let b = std::fs::read(path)?;
        Ok(if b.starts_with(&[0, 0, 1]) { None } else { parse(&decode_text(&b, codepage), fps) })
    };
    let items = match read()? {
        Some(v) => v,
        // The pictures of VobSub are in the .sub, but their times and colours are in the .idx.
        None if ext == "sub" && index.exists() => extract(&index, -1, stop)?,
        None => extract(path, -1, stop)?,
    };
    if items.is_empty() {
        bail!("no subtitles could be read from it");
    }
    Ok(mend_punctuation(items))
}

unsafe extern "C" fn stopped(flag: *mut std::ffi::c_void) -> i32 {
    (*(flag as *const AtomicBool)).load(SeqCst) as i32
}

/// Reads a whole subtitle track at once, so that lines ahead of the playing position are known too.
pub fn extract(path: &Path, stream: i32, stop: &Arc<AtomicBool>) -> Result<Vec<SubItem>> {
    struct Open(*mut ff::AVFormatContext, *mut ff::AVCodecContext, *mut ff::AVPacket);
    impl Drop for Open {
        fn drop(&mut self) {
            unsafe {
                ff::av_packet_free(&mut self.2);
                ff::avcodec_free_context(&mut self.1);
                crate::disc::close(&mut self.0);
            }
        }
    }
    unsafe {
        let mut fmt = ff::avformat_alloc_context();
        (*fmt).interrupt_callback = ff::AVIOInterruptCB { callback: Some(stopped), opaque: Arc::as_ptr(stop) as *mut _ };
        crate::disc::open(&mut fmt, &path.to_string_lossy(), null_mut())?;
        let mut o = Open(fmt, null_mut(), ff::av_packet_alloc());
        crate::disc::streams(fmt);
        let i = if stream >= 0 { stream } else { ff::av_find_best_stream(fmt, ff::AVMediaType::AVMEDIA_TYPE_SUBTITLE, -1, -1, null_mut(), 0) };
        if i < 0 || i as u32 >= (*fmt).nb_streams {
            bail!("no subtitle track");
        }
        let film = picture_size(fmt, ff::av_find_best_stream(fmt, ff::AVMediaType::AVMEDIA_TYPE_VIDEO, -1, -1, null_mut(), 0));
        for k in 0..(*fmt).nb_streams as i32 {
            if k != i {
                (**(*fmt).streams.add(k as usize)).discard = ff::AVDiscard::AVDISCARD_ALL;
            }
        }
        let st = *(*fmt).streams.add(i as usize);
        let codec = ff::avcodec_find_decoder((*(*st).codecpar).codec_id);
        if codec.is_null() {
            bail!("unknown subtitle format");
        }
        o.1 = ff::avcodec_alloc_context3(codec);
        ff::avcodec_parameters_to_context(o.1, (*st).codecpar);
        (*o.1).pkt_timebase = (*st).time_base;
        if ff::avcodec_open2(o.1, codec, null_mut()) < 0 {
            bail!("cannot read this subtitle format");
        }
        let styles = track_styles(o.1);
        let tb = (*st).time_base.num as f64 / (*st).time_base.den.max(1) as f64;
        // Times count from the start of the film, as everywhere in the player.
        let start = if stream >= 0 && (*fmt).start_time != ff::AV_NOPTS_VALUE { (*fmt).start_time as f64 / 1e6 } else { 0.0 };
        let mut out = vec![];
        while ff::av_read_frame(fmt, o.2) >= 0 {
            if (*o.2).stream_index == i {
                insert(&mut out, decode(o.1, o.2, tb, start, styles.as_ref(), film));
            }
            ff::av_packet_unref(o.2);
        }
        if stop.load(SeqCst) {
            bail!("cancelled");
        }
        crate::signs::sort_out(&mut out);
        Ok(mend_punctuation(out))
    }
}

/// Width and height of the pictures in a stream; nothing when there is none.
pub unsafe fn picture_size(fmt: *const ff::AVFormatContext, stream: i32) -> (i32, i32) {
    if stream < 0 {
        return (0, 0);
    }
    let par = (**(*fmt).streams.add(stream as usize)).codecpar;
    ((*par).width, (*par).height)
}

/// Styles of an embedded ASS track. Other text formats are given a made-up header by FFmpeg, which is ignored.
pub unsafe fn track_styles(ctx: *mut ff::AVCodecContext) -> Option<Styles> {
    let ass = matches!((*ctx).codec_id, ff::AVCodecID::AV_CODEC_ID_ASS | ff::AVCodecID::AV_CODEC_ID_SSA);
    if !ass || (*ctx).subtitle_header.is_null() {
        return None;
    }
    let h = std::slice::from_raw_parts((*ctx).subtitle_header, (*ctx).subtitle_header_size.max(0) as usize);
    Some(Styles::parse(&String::from_utf8_lossy(h)))
}

/// SubRip text with corrected times, for saving.
pub fn to_srt(items: &[SubItem], offset: f64, scale: f64) -> String {
    let stamp = |t: f64| {
        let ms = (t.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let shown = items.iter().map(|i| (i.start * scale + offset, i.end * scale + offset, i)).filter(|(_, e, i)| *e > 0.0 && !i.text.is_empty());
    let mut out = String::new();
    for (n, (a, b, i)) in shown.enumerate() {
        let body: String = i.look.as_ref().map_or(i.text.clone(), |l| {
            let place = if l.align > 3 { format!("{{\\an{}}}", l.align) } else { String::new() };
            let runs = l.runs.iter().map(|r| if r.italic && !r.text.trim().is_empty() { format!("<i>{}</i>", r.text) } else { r.text.clone() });
            place + runs.collect::<String>().trim()
        });
        out += &format!("{}\n{} --> {}\n{}\n\n", n + 1, stamp(a), stamp(b), body.trim());
    }
    out
}

/// Text as compared in a search: without vowel marks and stretching, and with the forms of a letter that are often
/// typed for one another made equal.
pub fn for_search(s: &str) -> String {
    let same = |c: char| match c {
        'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
        'ى' => 'ي',
        'ة' => 'ه',
        '\n' => ' ',
        c => c,
    };
    let skip = |c: &char| matches!(*c as u32, 0x640 | 0x64b..=0x652 | 0x670 | 0x200e | 0x200f | 0x202a..=0x202e);
    s.to_lowercase().chars().filter(|c| !skip(c)).map(same).collect()
}

/// Drops [door creaks], (sighs), music notes and "NAME:" from a line. Nothing left means the line is hidden.
pub fn without_sounds(look: &Look) -> Look {
    let mut out = look.clone();
    let mut depth = 0i32;
    for r in &mut out.runs {
        let mut t = String::new();
        for c in r.text.chars() {
            match c {
                '[' | '(' => depth += 1,
                ']' | ')' => depth = (depth - 1).max(0),
                '♪' | '♫' => {}
                _ if depth == 0 => t.push(c),
                _ => {}
            }
        }
        let lines = t.split('\n').map(|l| {
            let dash = l.trim_start().starts_with('-');
            let name = l.split_once(':').filter(|(n, rest)| {
                let n = n.trim().trim_start_matches('-').trim();
                !n.is_empty() && n.split(' ').count() <= 2 && n.chars().next().is_some_and(char::is_uppercase) && !n.contains(|c: char| c.is_ascii_digit() || ",.!?".contains(c)) && !rest.starts_with("//")
            });
            match name {
                Some((_, rest)) if dash => format!("- {}", rest.trim_start()),
                Some((_, rest)) => rest.trim_start().to_string(),
                None => l.to_string(),
            }
        });
        r.text = lines.collect::<Vec<_>>().join("\n");
    }
    // Lines that held nothing but a sound leave no gap.
    if out.runs.len() == 1 {
        let t = &mut out.runs[0].text;
        *t = t.split('\n').filter(|l| !l.trim().trim_matches('-').trim().is_empty()).collect::<Vec<_>>().join("\n");
    }
    // Nor does a sound above words that look different.
    for r in &mut out.runs {
        r.text = r.text.trim_start_matches('\n').to_string();
        if !r.text.is_empty() {
            break;
        }
    }
    if out.runs.iter().all(|r| r.text.trim().trim_matches('-').trim().is_empty()) {
        out.runs.clear();
    }
    out
}

/// `--lines FILE...`: what is read from subtitle files. Changes nothing.
pub fn report(files: &[String]) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    for f in files {
        match load(Path::new(f), 0, 25.0, &stop) {
            Ok(v) => {
                println!("{f}: {} lines", v.len());
                for i in v.iter().take(4) {
                    let l = i.look.as_deref().cloned().unwrap_or_default();
                    println!("  {:.2}-{:.2} {:?} place {} {:?} colour {:?} pictures {}", i.start, i.end, i.text, l.align, l.pos, l.runs.first().and_then(|r| r.color), i.images.len());
                }
            }
            Err(e) => println!("{f}: FAILED {e}"),
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_subtitles_have_a_place_even_without_a_size() {
        assert_eq!(canvas((1920, 1080), true, (720, 480)), (1920.0, 1080.0), "what they say");
        assert_eq!((canvas((0, 0), true, (720, 480)), canvas((0, 0), true, (352, 288))), ((720.0, 480.0), (720.0, 576.0)));
        assert_eq!((canvas((0, 0), true, (1280, 720)), canvas((0, 0), false, (640, 360))), ((1280.0, 720.0), (640.0, 360.0)));
        assert_eq!(canvas((0, 0), false, (0, 0)), (720.0, 576.0));
    }

    #[test]
    fn pictures_shrink_and_come_back_the_same() {
        let (w, h, stride) = (700, 60, 704);
        let mut data = vec![0u8; stride * h];
        for y in 20..40 {
            for x in 100..600 {
                data[y * stride + x] = if x % 7 == 0 { 2 } else { 1 };
            }
        }
        let colours = vec![[0, 0, 0, 0], [255, 255, 255, 255], [10, 20, 30, 128]];
        let p = Packed::new(&data, w, h, stride, colours.clone());
        let px = p.rgba();
        assert_eq!(px.len(), w * h * 4);
        for (i, c) in px.chunks_exact(4).enumerate() {
            assert_eq!(c, colours[data[i / w * stride + i % w] as usize], "point {i}");
        }
        assert!(p.runs.len() * 10 < w * h * 4, "{} bytes", p.runs.len());
    }

    #[test]
    fn marks_typed_on_the_wrong_side_are_moved() {
        let file = |line: &dyn Fn(usize) -> String| (0..12).map(|i| format!("{}\n00:00:{:02},000 --> 00:00:{:02},500\n{}\n\n", i + 1, i + 1, i + 1, line(i))).collect::<String>();
        let wrong = mend_punctuation(parse_srt(&file(&|i| if i == 0 { "...لم تفعل\n<i>!شكرا</i> لك -".into() } else { ".مرحبا بكم".into() })));
        assert_eq!(wrong[1].text, "مرحبا بكم.");
        let asked = mend_punctuation(parse_srt(&file(&|i| if i == 0 { "هل تريد أن تجرب؟".into() } else if i == 1 { "!ماذا قلت؟".into() } else { "!لنذهب".into() })));
        assert_eq!((asked[0].text.as_str(), asked[1].text.as_str(), asked[2].text.as_str()), ("هل تريد أن تجرب؟", "ماذا قلت؟!", "لنذهب!"));
        assert_eq!(wrong[0].text, "لم تفعل...\n-شكرا لك !".replace(" !", "!"));
        let right = mend_punctuation(parse_srt(&file(&|i| if i == 0 { "...ثم ماذا".into() } else { "مرحبا بكم.".into() })));
        assert_eq!((right[0].text.as_str(), right[1].text.as_str()), ("...ثم ماذا", "مرحبا بكم."), "a good file is left alone");
        let commas = mend_punctuation(parse_srt(&file(&|i| if i == 0 { "\u{60c} \u{645}\u{646}\u{630} \u{632}\u{645}\u{646}\n<i>\u{60c}\u{648}\u{642}\u{627}\u{644}</i>".into() } else { "\u{645}\u{631}\u{62d}\u{628}\u{627}.".into() })));
        assert_eq!((commas[0].text.as_str(), commas[1].text.as_str()), ("\u{645}\u{646}\u{630} \u{632}\u{645}\u{646}\u{60c}\n\u{648}\u{642}\u{627}\u{644}\u{60c}", "\u{645}\u{631}\u{62d}\u{628}\u{627}."), "a comma never opens a line");
        let english = mend_punctuation(parse_srt(&file(&|_| "...and then".into())));
        assert_eq!(english[3].text, "...and then");
    }

    #[test]
    fn srt_with_tags_and_arabic_codepage() {
        // "مرحبا" in Windows-1256
        let mut b = b"1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>".to_vec();
        b.extend_from_slice(&[0xe3, 0xd1, 0xcd, 0xc8, 0xc7]);
        b.extend_from_slice(b"</i>\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,000\r\n1 < 2\r\nsecond\r\n");
        let s = parse_srt(&decode_text(&b, 0));
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].text, "مرحبا", "Arabic is recognised without choosing it");
        assert!(s[0].look.as_ref().unwrap().runs[0].italic);
        assert_eq!((s[0].start, s[0].end), (1.5, 3.0));
        assert_eq!(s[1].text, "1 < 2\nsecond");
        assert_eq!(s[1].start, 60.0);
        assert_eq!(decode_text(b"caf\xe9 ol\xe9 d\xe9j\xe0 vu", 1252), "café olé déjà vu");
    }

    #[test]
    fn srt_colour_and_place() {
        let s = parse_srt("1\n00:00:01,000 --> 00:00:02,000\n{\\an8}<font color=\"#FF8000\">Sign</font> rest\n");
        let l = s[0].look.as_ref().unwrap();
        assert_eq!((l.align, l.runs[0].color, l.runs[1].color), (8, Some([255, 128, 0]), None));
        assert_eq!(s[0].text, "Sign rest");
    }

    #[test]
    fn ass_styles_and_overrides() {
        let f = "[Script Info]\nPlayResX: 1280\nPlayResY: 720\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, Bold, Italic, Alignment\nStyle: Default,Arial,36,&H00FFFFFF,&H00000000,0,0,2\nStyle: Sign,Impact,72,&H000000FF,&H00FF0000,-1,0,8\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.50,Sign,{\\pos(640,360)\\i1}Hello,\\N{\\c&H00FF00&}world{\\p1}m 0 0 l 5 5{\\p0}{\\c}!\n";
        let s = parse_ass(f);
        let l = s[0].look.as_ref().unwrap();
        assert_eq!(s[0].text, "Hello,\nworld!");
        assert_eq!((s[0].end, l.align, l.pos), (2.5, 8, Some((0.5, 0.5))));
        assert_eq!((l.runs[0].color, l.runs[0].bold, l.runs[0].italic), (Some([255, 0, 0]), true, true));
        assert_eq!((l.runs[1].color, l.runs[0].size, l.outline), (Some([0, 255, 0]), Some(0.1), Some([0, 0, 255])));
        assert_eq!(l.runs[2].color, Some([255, 0, 0]), "back to the colour of the style");
        assert_eq!(l.runs[0].font.as_deref(), Some("Impact"));
    }

    #[test]
    fn impossible_numbers_are_passed_over() {
        let f = "[Script Info]\nPlayResX: nan\nPlayResY: inf\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, Alignment\nStyle: Default,Arial,infinity,2\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,{\\fsinf\\pos(nan,inf)\\fad(inf,inf)}One{\\fs-nan} two\nDialogue: 0,0:00:inf,0:00:09.00,Default,Never\n";
        let s = parse_ass(f);
        assert_eq!(s.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["One two"]);
        let l = s[0].look.as_ref().unwrap();
        assert_eq!((l.pos, l.fade, s[0].seen(1.5)), (None, None, 1.0));
        assert!(l.runs.iter().all(|r| r.size.is_none()), "{l:?}");
    }

    fn texts(s: &[SubItem]) -> Vec<(f64, f64, &str)> {
        s.iter().map(|i| ((i.start * 100.0).round() / 100.0, (i.end * 100.0).round() / 100.0, i.text.as_str())).collect()
    }

    #[test]
    fn old_ssa_files_have_their_own_numbers() {
        let f = "[Script Info]\n[V4 Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, TertiaryColour, Bold, Italic, Alignment\nStyle: Default,Arial,28,65535,0,0,0,6\n[Events]\nFormat: Marked, Start, End, Style, Text\nDialogue: Marked=0,0:00:02.00,0:00:04.00,Default,One\\ntwo\nDialogue: Marked=0,0:00:05.00,0:00:06.00,Default,{\\a2}Low\n";
        let s = parse(f, 25.0).unwrap();
        let l = |i: usize| s[i].look.as_ref().unwrap();
        assert_eq!((s[0].text.as_str(), l(0).align, l(0).runs[0].color), ("One two", 8, Some([255, 255, 0])));
        assert_eq!(l(1).align, 2);
    }

    #[test]
    fn web_subtitles() {
        let s = parse("WEBVTT\n\n00:02.000 --> 00:04.000 align:start line:0\nHello<00:00:02.500><c> there</c>\n\n00:05.000 --> 00:07.000 line:90%\n<v Bob>Tom &amp; <c.yellow>Jerry</c> &lt;3</v>\n", 25.0).unwrap();
        assert_eq!(texts(&s), [(2.0, 4.0, "Hello there"), (5.0, 7.0, "Tom & Jerry <3")]);
        let l = |i: usize| s[i].look.as_ref().unwrap();
        assert_eq!((l(0).align, l(1).align, l(1).runs[1].color), (8, 0, Some([255, 255, 0])));
    }

    #[test]
    fn rarer_text_formats() {
        let micro = "{50}{100}{y:i}one|{c:$0000FF}two\n{125}{}three\n{150}{}four\n";
        let s = parse(micro, 25.0).unwrap();
        assert_eq!(texts(&s), [(2.0, 4.0, "one\ntwo"), (5.0, 6.0, "three"), (6.0, 11.0, "four")]);
        let l = s[0].look.as_ref().unwrap();
        assert_eq!((l.runs[0].italic, l.runs[2].italic, l.runs[2].color), (true, false, Some([255, 0, 0])));
        assert_eq!(texts(&parse(&format!("{{1}}{{1}}50.0\n{micro}"), 25.0).unwrap())[0], (1.0, 2.0, "one\ntwo"), "the file knows its rate");
        assert_eq!(texts(&parse("[20][40]/one|two\n[50][70]three\n", 25.0).unwrap()), [(2.0, 4.0, "one\ntwo"), (5.0, 7.0, "three")]);
        assert_eq!(texts(&parse("[INFORMATION]\n[TITLE]x\n00:00:02.00,00:00:04.00\none[br]two\n\n", 25.0).unwrap()), [(2.0, 4.0, "one\ntwo")]);
        assert_eq!(texts(&parse("00:00:02:one|two\n00:00:05:At 10:30\n", 25.0).unwrap()), [(2.0, 5.0, "one\ntwo"), (5.0, 10.0, "At 10:30")]);
        let sami = "<SAMI><BODY>\n<SYNC Start=2000><P Class=AR>مرحبا<br>بكم\n<SYNC Start=2000><P Class=EN>Hi\n<SYNC Start=4000><P Class=AR>&nbsp;\n<SYNC Start=5000><P Class=AR><i>نعم</i></BODY></SAMI>";
        assert_eq!(texts(&parse(sami, 25.0).unwrap()), [(2.0, 4.0, "مرحبا\nبكم"), (5.0, 10.0, "نعم")]);
        let ttml = "<?xml?><tt xmlns=\"x\"><head/><body><div><p begin=\"00:00:02.000\" end=\"4s\">one<br/>\n   <span>two</span></p><p dur=\"1s\" begin=\"00:00:05:12\">&amp;</p></div></body></tt>";
        assert_eq!(texts(&parse(ttml, 24.0).unwrap()), [(2.0, 4.0, "one\ntwo"), (5.5, 6.5, "&")]);
        assert!(parse("Just some notes.\nNothing else.", 25.0).is_none());
    }

    #[test]
    fn arabic_is_found_however_it_is_typed() {
        assert!(for_search("نختمها بقُبــــلة!").contains(&for_search("قبله")));
        assert!(for_search("إلى\nالأمام").contains(&for_search("الي الامام")));
    }

    #[test]
    fn untidy_files() {
        assert_eq!(texts(&parse_srt("1\n00:00:02,000 --> 00:00:04,000\none\n2\n00:00:05,000 --> 00:00:07,000\n1999\n"))[..], [(2.0, 4.0, "one"), (5.0, 7.0, "1999")]);
        let wide: Vec<u8> = "1\n00:00:02,000 --> 00:00:04,000\nمرحبا\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_srt(&decode_text(&wide, 0))[0].text, "مرحبا");
    }

    #[test]
    fn saving_applies_the_correction() {
        let s = parse_srt("1\n00:00:10,000 --> 00:00:12,000\n<i>One</i>\n\n2\n00:01:40,000 --> 00:01:41,000\nTwo\n");
        let t = to_srt(&s, -2.8, 1.0);
        assert!(t.starts_with("1\n00:00:07,200 --> 00:00:09,200\n<i>One</i>\n\n2\n00:01:37,200"), "{t}");
        let again = parse_srt(&to_srt(&s, 1.0, 1.1));
        assert!((again[1].start - 111.0).abs() < 1e-6);
        assert_eq!(parse_srt(&to_srt(&s, -50.0, 1.0)).len(), 1, "lines before the start are dropped");
    }

    #[test]
    fn sounds_and_names_can_be_hidden() {
        let clean = |t: &str| without_sounds(&tagged(t)).runs.iter().map(|r| r.text.as_str()).collect::<String>();
        assert_eq!(clean("[door creaks]\nWho is there?"), "Who is there?");
        assert_eq!(clean("Mira: Water, earth,"), "Water, earth,");
        assert_eq!(clean("(sighs)"), "");
        assert_eq!(clean("[door]\n<i>We're #1</i>"), "We're #1");
        assert_eq!(clean("At 10:30 we leave"), "At 10:30 we leave");
        assert_eq!(clean("- TOV: Hi.\n- Hello."), "- Hi.\n- Hello.");
    }

    fn samples() -> Vec<Vec<u8>> {
        [
            "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i> <font color=\"#ff0000\">you</font>\r\n\r\n2\n00:00:03,000 --> 00:00:04,000\n{\\an8}- .\u{645}\u{631}\u{62d}\u{628}\u{627}\n- NAME: [door] text &amp; more\n",
            "WEBVTT\n\n00:01.000 --> 00:02.000 line:0 align:start\n<c.yellow>One</c> <00:00:01.500>two\n",
            "[Script Info]\nPlayResX: 640\nPlayResY: 360\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, Bold, Italic, Underline, Alignment\nStyle: Default,Arial,20,&H00FFFFFF,&H00000000,-1,0,0,2\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\pos(10,20)\\fad(200,300)\\fs30\\c&H0000FF&\\b1}Text\\Nmore{\\r}{\\p1}m 0 0 l 10 0{\\p0}\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\move(1,2,3,4)\\t(0,100,\\frz20)\\k20}Song\n",
            "{1}{1}25.000\n{25}{50}{Y:i}One|{c:$0000FF}two\n{75}{}Open\n",
            "[10][20]/One|two\n[30][]three\n",
            "[INFORMATION]\n00:00:02.00,00:00:04.00\nOne[br]two\n\n",
            "00:00:02:One|two\n00:00:05=Three\n",
            "<SAMI><BODY><SYNC Start=1000><P Class=ENCC>One<br>two<SYNC Start=2000><P Class=ENCC>&nbsp;<SYNC Start='3000ms'><P Class=ARCC><i>x</i></BODY></SAMI>",
            "<?xml version=\"1.0\"?><tt xmlns=\"x\" ttp:frameRate=\"25\" ttp:tickRate=\"10000\"><body><div><p begin=\"00:00:01.000\" end=\"2s\">One<br/>two</p><p begin=\"30000t\" dur=\"500ms\"><i>x</i></p><tt:p begin=\"00:00:04:12\">y</tt:p></div></body></tt>",
        ]
        .iter()
        .flat_map(|s| [s.as_bytes().to_vec(), s.encode_utf16().flat_map(u16::to_le_bytes).collect()])
        .collect()
    }

    #[test]
    fn damaged_subtitles() {
        let words = ["\\pos(", "\\fs", "\\t(", "\\p1", "\\an8", "Dialogue: ", "Format: ", "Style: ", "<SYNC Start=", "<p begin=\"", "</p>", "<tt ", "<sami", "[Events]", "<body", "\u{643}\u{644}.", ".\u{643}", "&amp;", "|", "[br]", "00:00:01,000 --> 00:00:02,000\n"];
        crate::torture::run("subtitles", &samples(), &words, 20_000, |b| {
            for page in [0, 1256] {
                let t = decode_text(b, page);
                let Some(v) = parse(&t, 0.0).map(mend_punctuation) else { continue };
                let _ = to_srt(&v, -0.5, 1.04);
                for i in &v {
                    assert!(i.start.is_finite() && i.end.is_finite());
                    let _ = (i.seen(1.2), for_search(&i.text), i.look.as_ref().map(|l| without_sounds(l)));
                }
                let mut list = vec![];
                insert(&mut list, v);
            }
        });
    }

    /// The most a subtitle file may hold, in the ways that make the most work.
    #[test]
    fn huge_subtitles_are_read_in_good_time() {
        let big = |head: &str, line: &str, tail: &str| format!("{head}{}{tail}", line.repeat(4_000_000 / line.len()));
        let ar = "\u{643}\u{644}\u{645}\u{629}";
        let mut late = false;
        for (n, t) in [
            ("srt", big("", "00:00:01,000 --> 00:00:02,000\nx\n\n", "")),
            ("srt, one line", big("00:00:01,000 --> 00:00:02,000\n", "<i>x</i>{\\an8}", "")),
            ("srt, one arabic line", big("00:00:01,000 --> 00:00:02,000\n\u{61f}", &format!("<i>{ar}</i>"), "")),
            ("srt, open tags", big("00:00:01,000 --> 00:00:02,000\n", "<", "")),
            ("ass", big("[Events]\n", "Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\pos(1,2)}x\n", "")),
            ("ass, one line", big("[Events]\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,", "{\\b1}x", "")),
            ("ass, columns", big("[Events]\nFormat: ", "a,", "\nDialogue: 0,0:00:01.00\n")),
            ("ttml", big("<tt ><body>", "<p begin=\"1s\" end=\"2s\">x</p>", "</body></tt>")),
            ("ttml, never closed", big("<tt ><body>", "<p begin=\"1s\">", "")),
            ("ttml, breaks", big("<tt ><body><p begin=\"1s\" end=\"2s\">", "x<br/>", "</p></body></tt>")),
            ("sami", big("<sami><body>", "<SYNC Start=1><P Class=a>x", "")),
            ("counted", big("", "{1}{2}x|y\n", "")),
            ("counted, one line", big("{1}{2}", "{y:i}x|", "")),
            ("clocked", big("", "00:00:01:x\n", "")),
        ] {
            let at = std::time::Instant::now();
            let v = parse(&t, 0.0).map(mend_punctuation).unwrap_or_default();
            let took = at.elapsed();
            println!("{n}: {} lines in {took:.1?}", v.len());
            late |= took.as_secs() >= 5;
        }
        assert!(!late);
    }
}
