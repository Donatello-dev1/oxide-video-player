//! What the keys do, and which ones the user has given to it. The usual keys of video players from the start.
use crate::settings::Settings;
use egui::{Key, Modifiers};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Cmd {
    PlayPause,
    Stop,
    Previous,
    Next,
    Back,
    Forward,
    ShortBack,
    ShortForward,
    LongBack,
    LongForward,
    FromStart,
    NextFrame,
    Faster,
    Slower,
    NormalSpeed,
    Loop,
    TellTime,
    VolumeUp,
    VolumeDown,
    Mute,
    NextAudio,
    AudioEarlier,
    AudioLater,
    Fullscreen,
    Mini,
    Fill,
    Aspect,
    Zoom,
    Compare,
    Snapshot,
    Clip,
    NextSubtitle,
    SubtitleEarlier,
    SubtitleLater,
    SubtitleLarger,
    SubtitleSmaller,
    SubtitleNormal,
    LineBefore,
    LineAfter,
    SubtitlePanel,
    SubtitleTiming,
    Home,
    OpenFiles,
    OpenFolder,
    OpenNetwork,
    Playlist,
    Episodes,
    Technology,
    Information,
    Features,
    Preferences,
    Quit,
}

pub const GROUPS: [&str; 5] = ["Playback", "Sound", "Picture", "Subtitles", "Player"];

/// Command, group, what it does, keys.
type Line = (Cmd, usize, &'static str, &'static str);

#[rustfmt::skip]
pub const ALL: [Line; 52] = [
    (Cmd::PlayPause, 0, "Play and pause", "Space"),
    (Cmd::Stop, 0, "Stop", "S"),
    (Cmd::Previous, 0, "Previous episode or file", "P"),
    (Cmd::Next, 0, "Next episode or file", "N"),
    (Cmd::Back, 0, "Jump back", "Left|Alt+Left"),
    (Cmd::Forward, 0, "Jump forward", "Right|Alt+Right"),
    (Cmd::ShortBack, 0, "Short jump back", "Shift+Left"),
    (Cmd::ShortForward, 0, "Short jump forward", "Shift+Right"),
    (Cmd::LongBack, 0, "Long jump back", "Ctrl+Left"),
    (Cmd::LongForward, 0, "Long jump forward", "Ctrl+Right"),
    (Cmd::FromStart, 0, "From the beginning", "Home"),
    (Cmd::NextFrame, 0, "Next frame", "E"),
    (Cmd::Faster, 0, "Faster", "]"),
    (Cmd::Slower, 0, "Slower", "["),
    (Cmd::NormalSpeed, 0, "Normal speed", "="),
    (Cmd::Loop, 0, "Repeat: off, file, list", "L"),
    (Cmd::TellTime, 0, "Show the time", "T"),
    (Cmd::VolumeUp, 1, "Louder", "Up"),
    (Cmd::VolumeDown, 1, "Quieter", "Down"),
    (Cmd::Mute, 1, "Mute", "M"),
    (Cmd::NextAudio, 1, "Next sound track", "B"),
    (Cmd::AudioEarlier, 1, "Sound earlier", "J"),
    (Cmd::AudioLater, 1, "Sound later", "K"),
    (Cmd::Fullscreen, 2, "Full screen", "F|F11"),
    (Cmd::Mini, 2, "Small window on top", "Ctrl+M"),
    (Cmd::Fill, 2, "Fill the screen", "C"),
    (Cmd::Aspect, 2, "Shape of the picture", "A"),
    (Cmd::Zoom, 2, "Enlarge the picture", "Z"),
    (Cmd::Compare, 2, "Compare with the original", ""),
    (Cmd::Snapshot, 2, "Take a snapshot", "Shift+S"),
    (Cmd::Clip, 2, "Cut out a clip", "X"),
    (Cmd::NextSubtitle, 3, "Next subtitles", "V"),
    (Cmd::SubtitleEarlier, 3, "Subtitles earlier", "G"),
    (Cmd::SubtitleLater, 3, "Subtitles later", "H"),
    (Cmd::SubtitleLarger, 3, "Larger subtitles", "Ctrl++|Ctrl+="),
    (Cmd::SubtitleSmaller, 3, "Smaller subtitles", "Ctrl+-"),
    (Cmd::SubtitleNormal, 3, "Normal size of subtitles", "Ctrl+0"),
    (Cmd::LineBefore, 3, "Line before", ","),
    (Cmd::LineAfter, 3, "Line after", "."),
    (Cmd::SubtitlePanel, 3, "Subtitle panel", "Ctrl+U"),
    (Cmd::SubtitleTiming, 3, "Timing of subtitles", "Ctrl+D"),
    (Cmd::Home, 4, "Back to the start page", "Backspace"),
    (Cmd::OpenFiles, 4, "Open files", "Ctrl+O"),
    (Cmd::OpenFolder, 4, "Open a folder", "Ctrl+F"),
    (Cmd::OpenNetwork, 4, "Open a network address", "Ctrl+N"),
    (Cmd::Playlist, 4, "Playlist", "Ctrl+L"),
    (Cmd::Episodes, 4, "Episodes", "Ctrl+E"),
    (Cmd::Technology, 4, "Technology panel", "Ctrl+T"),
    (Cmd::Information, 4, "Media information", "Ctrl+I"),
    (Cmd::Features, 4, "Features", "Ctrl+K"),
    (Cmd::Preferences, 4, "Preferences", "Ctrl+P"),
    (Cmd::Quit, 4, "Quit", "Ctrl+Q"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Combo {
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: Key,
}

const SIGNS: [(Key, &str); 14] = [
    (Key::ArrowLeft, "Left"),
    (Key::ArrowRight, "Right"),
    (Key::ArrowUp, "Up"),
    (Key::ArrowDown, "Down"),
    (Key::OpenBracket, "["),
    (Key::CloseBracket, "]"),
    (Key::Equals, "="),
    (Key::Plus, "+"),
    (Key::Minus, "-"),
    (Key::Comma, ","),
    (Key::Period, "."),
    (Key::Slash, "/"),
    (Key::Semicolon, ";"),
    (Key::Backslash, "\\"),
];

impl Combo {
    pub fn parse(s: &str) -> Option<Self> {
        let mut c = Self { ctrl: false, shift: false, alt: false, key: Key::Space };
        let mut rest = s.trim();
        loop {
            if let Some(r) = rest.strip_prefix("Ctrl+") {
                (c.ctrl, rest) = (true, r);
            } else if let Some(r) = rest.strip_prefix("Shift+") {
                (c.shift, rest) = (true, r);
            } else if let Some(r) = rest.strip_prefix("Alt+") {
                (c.alt, rest) = (true, r);
            } else {
                break;
            }
        }
        c.key = SIGNS.iter().find(|x| x.1 == rest).map(|x| x.0).or_else(|| Key::from_name(rest))?;
        Some(c)
    }

    pub fn of(key: Key, m: &Modifiers) -> Self {
        Self { ctrl: m.ctrl || m.command, shift: m.shift, alt: m.alt, key }
    }

    /// Exactly these modifiers. Signs such as + need Shift on some keyboards and not on others.
    fn is(&self, o: &Combo) -> bool {
        let sign = matches!(self.key, Key::Plus | Key::Minus | Key::Equals | Key::Comma | Key::Period | Key::Slash | Key::Semicolon | Key::OpenBracket | Key::CloseBracket | Key::Backslash);
        self.key == o.key && self.ctrl == o.ctrl && self.alt == o.alt && (sign || self.shift == o.shift)
    }
}

impl std::fmt::Display for Combo {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let name = SIGNS.iter().find(|x| x.0 == self.key).map_or(self.key.name(), |x| x.1);
        write!(f, "{}{}{}{name}", if self.ctrl { "Ctrl+" } else { "" }, if self.shift { "Shift+" } else { "" }, if self.alt { "Alt+" } else { "" })
    }
}

fn line(c: Cmd) -> &'static Line {
    ALL.iter().find(|l| l.0 == c).expect("every command is listed")
}

/// All keys of a command, as text.
fn keys(s: &Settings, c: Cmd) -> String {
    s.keys.get(&format!("{c:?}")).cloned().unwrap_or_else(|| line(c).3.to_string())
}

/// The key shown beside a command in menus; empty when it has none.
pub fn shown(s: &Settings, c: Cmd) -> String {
    keys(s, c).split('|').next().unwrap_or("").to_string()
}

/// All of them, for the list of keys.
pub fn listed(s: &Settings, c: Cmd) -> String {
    keys(s, c).replace('|', if crate::lang::active() { "  /  " } else { "  or  " })
}

/// A hint with the key behind it.
pub fn tip(s: &Settings, text: &str, c: Cmd) -> String {
    let k = shown(s, c);
    if k.is_empty() { text.into() } else { format!("{text} ({})", crate::lang::literal(&k)) }
}

pub fn group(c: Cmd) -> usize {
    line(c).1
}

/// Whether holding the key goes on doing it.
pub fn repeats(c: Cmd) -> bool {
    use Cmd::*;
    matches!(
        c,
        Back | Forward | ShortBack | ShortForward | LongBack | LongForward | NextFrame | Faster | Slower | VolumeUp | VolumeDown | AudioEarlier | AudioLater | SubtitleEarlier | SubtitleLater | SubtitleLarger | SubtitleSmaller
    )
}

pub fn changed(s: &Settings, c: Cmd) -> bool {
    s.keys.contains_key(&format!("{c:?}"))
}

pub fn find(s: &Settings, k: &Combo) -> Option<Cmd> {
    ALL.iter().map(|l| l.0).find(|c| keys(s, *c).split('|').filter_map(Combo::parse).any(|x| x.is(k)))
}

/// Gives a key to a command, and takes it from the one that had it, which is returned.
pub fn assign(s: &mut Settings, c: Cmd, k: &Combo) -> Option<Cmd> {
    let old = find(s, k).filter(|o| *o != c);
    if let Some(o) = old {
        let rest: Vec<String> = keys(s, o).split('|').filter(|x| !Combo::parse(x).is_some_and(|x| x.is(k))).map(str::to_string).collect();
        store(s, o, rest.join("|"));
    }
    store(s, c, k.to_string());
    old
}

pub fn clear(s: &mut Settings, c: Cmd) {
    store(s, c, String::new());
}

/// Back to the key it had from the start, unless another command has it now.
pub fn reset(s: &mut Settings, c: Cmd) {
    s.keys.remove(&format!("{c:?}"));
    let own: Vec<Combo> = line(c).3.split('|').filter_map(Combo::parse).collect();
    for o in ALL.iter().map(|l| l.0).filter(|o| *o != c) {
        let now = keys(s, o);
        let rest: Vec<&str> = now.split('|').filter(|x| !Combo::parse(x).is_some_and(|x| own.iter().any(|k| k.is(&x)))).collect();
        if rest.len() < now.split('|').count() {
            let rest = rest.join("|");
            store(s, o, rest);
        }
    }
}

fn store(s: &mut Settings, c: Cmd, v: String) {
    if v == line(c).3 {
        s.keys.remove(&format!("{c:?}"));
    } else {
        s.keys.insert(format!("{c:?}"), v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_understood_and_used_once() {
        let s = Settings::default();
        let mut seen: Vec<(Combo, Cmd)> = vec![];
        for l in ALL {
            for k in l.3.split('|').filter(|k| !k.is_empty()) {
                let c = Combo::parse(k).unwrap_or_else(|| panic!("{k}"));
                assert_eq!(c.to_string(), k);
                assert!(seen.iter().all(|x| !x.0.is(&c)), "{k} twice: {:?} and {seen:?}", l.0);
                seen.push((c, l.0));
                assert_eq!(find(&s, &c), Some(l.0));
            }
            assert!(l.1 < GROUPS.len());
        }
        // With another modifier it is another key.
        assert_eq!(find(&s, &Combo::parse("Shift+Left").unwrap()), Some(Cmd::ShortBack));
        assert_eq!(find(&s, &Combo::parse("Ctrl+Shift+Left").unwrap()), None);
        assert_eq!(find(&s, &Combo::parse("Ctrl+S").unwrap()), None, "does not stop the film");
    }

    #[test]
    fn keys_can_be_given_away_and_back() {
        let mut s = Settings::default();
        let k = Combo::parse("F").unwrap();
        assert_eq!(assign(&mut s, Cmd::PlayPause, &k), Some(Cmd::Fullscreen));
        assert_eq!((find(&s, &k), shown(&s, Cmd::Fullscreen).as_str()), (Some(Cmd::PlayPause), "F11"), "the other key stays");
        assert_eq!(find(&s, &Combo::parse("Space").unwrap()), None);
        reset(&mut s, Cmd::Fullscreen);
        assert_eq!((find(&s, &k), shown(&s, Cmd::PlayPause).as_str()), (Some(Cmd::Fullscreen), ""));
        reset(&mut s, Cmd::PlayPause);
        assert!(s.keys.is_empty(), "{:?}", s.keys);
        clear(&mut s, Cmd::Stop);
        assert!(changed(&s, Cmd::Stop) && shown(&s, Cmd::Stop).is_empty());
    }
}
