use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Upscaler {
    /// The picture is only fitted to the window.
    Off,
    Bilinear,
    Lanczos,
    Fsr,
    Nis,
    Anime4k,
    DriverAi,
}

/// The networks of Anime4K, by the names their maker gave them.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum AnimeSize {
    M,
    L,
    VL,
    UL,
}

impl AnimeSize {
    pub const ALL: [(AnimeSize, &str); 4] = [(AnimeSize::M, "Medium"), (AnimeSize::L, "Large"), (AnimeSize::VL, "Very large"), (AnimeSize::UL, "Ultra")];
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum FrameGen {
    /// "Cinema" was a mode of earlier versions. Without the alias its users would lose all their settings.
    #[serde(alias = "Cinema")]
    Off,
    Blend,
    Motion,
    NvFlow,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum FgRate {
    X2,
    X3,
    X4,
    Fps30,
    Fps60,
    Fps120,
    Display,
}

impl FgRate {
    /// A rate that is the same for every film.
    pub fn fixed(self) -> Option<f64> {
        match self {
            FgRate::Fps30 => Some(30.0),
            FgRate::Fps60 => Some(60.0),
            FgRate::Fps120 => Some(120.0),
            _ => None,
        }
    }

    /// Pictures per second that come out for a film of `fps` on a screen of `hz`. None are ever left out.
    pub fn out(self, fps: f64, hz: f64) -> f64 {
        match self {
            FgRate::X2 => fps * 2.0,
            FgRate::X3 => fps * 3.0,
            FgRate::X4 => fps * 4.0,
            FgRate::Display => hz,
            _ => self.fixed().unwrap_or(hz).max(fps),
        }
    }

    /// The film has as many pictures as this rate already.
    pub fn reached(self, fps: f64) -> bool {
        self.fixed().is_some_and(|f| fps > f * 0.99)
    }
}

/// How the picture is improved, which one series may want otherwise than another.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    upscaler: Upscaler,
    upscaler_kept: Upscaler,
    upscale_sharpness: f32,
    anime_size: AnimeSize,
    framegen: FrameGen,
    fg_rate: FgRate,
    denoise: f32,
    deband: f32,
    sharpen: f32,
    brightness: f32,
    contrast: f32,
    saturation: f32,
    hue: f32,
    gamma: f32,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Every series, and all films together, keep the picture settings made while they play.
    pub own_picture: bool,
    /// Those of everything without settings of its own. What is in use now stands in the fields below.
    pub usual: Option<Picture>,
    pub pictures: std::collections::BTreeMap<String, Picture>,
    /// Subtitles can be looked for on the internet.
    pub online_subs: bool,
    /// Rarely needed, in the Tools menu.
    pub discs: bool,
    pub record: bool,
    pub tv: bool,
    pub upscaler: Upscaler,
    /// The last one in use, which the switch turns on again.
    pub upscaler_kept: Upscaler,
    pub upscale_sharpness: f32,
    pub anime_size: AnimeSize,
    /// 10-bit films are corrected before the AI model of the graphics driver gets them, see narrow.hlsl.
    pub true_colors: bool,
    pub framegen: FrameGen,
    pub fg_rate: FgRate,
    pub denoise: f32,
    pub deband: f32,
    pub sharpen: f32,
    pub deinterlace: bool,
    pub hdr_peak: f32,
    /// HDR films stay HDR on a screen that shows it.
    pub hdr_out: bool,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
    pub gamma: f32,
    pub hw_decode: bool,
    pub volume: f32,
    pub muted: bool,
    pub eq_on: bool,
    pub eq_preamp: f32,
    pub eq: [f32; 10],
    pub normalize: bool,
    /// Sound with more than two channels: 0 mixed for two speakers, 1 what suits the device, 2 for headphones.
    pub surround: u8,
    pub sub_size: f32,
    pub sub_delay: f32,
    pub audio_delay: f32,
    pub sub_codepage: u32,
    pub loop_mode: u8,
    pub show_stats: bool,
    /// Closing the window hides it and keeps the player loaded, so it opens instantly next time.
    pub keep_ready: bool,
    /// Offer the next episode near the end.
    pub suggest_next: bool,
    /// Go to it when the current one ends, unless declined.
    pub auto_next: bool,
    /// Seconds before the end at which the offer appears.
    pub next_lead: f32,
    /// Offer to skip the opening of an episode.
    pub skip_intro: bool,
    /// Skip it without asking.
    pub auto_skip: bool,
    /// Keep a list of what was watched, to continue later.
    pub remember: bool,
    /// The last film as a large scene at the top of the first screen.
    pub hero: bool,
    /// A button for the box of features on the start page and in the bar.
    pub box_button: bool,
    /// Cards on the first screen grow and play scenes under the mouse.
    pub previews: bool,
    /// Name the film over the picture after a pause of some seconds.
    pub pause_title: bool,
    /// Show a picture of the moment under the mouse on the time bar.
    pub thumbnails: bool,
    /// Mark where the chapters of the file begin on the time bar.
    pub chapter_marks: bool,
    /// Show all series and films of these folders on the first screen.
    pub show_library: bool,
    pub library: Vec<String>,
    /// Name of the sound device to use instead of Windows' choice.
    pub audio_device: Option<String>,
    /// Files opened elsewhere go to the window that is already there.
    pub one_window: bool,
    /// Width of the small window.
    pub mini: u32,
    /// Parts of a film can be cut out, with the subtitles in them.
    pub clips: bool,
    pub clip_subs: bool,
    /// The film can end by itself after a while, and the computer sleep then.
    pub sleep_timer: bool,
    pub sleep_pc: bool,
    /// Draw signs and effects of anime subtitles in full.
    pub sub_effects: bool,
    /// Keys the user gave to commands, by the name of the command. Several are separated by '|'.
    pub keys: std::collections::BTreeMap<String, String>,
    /// Of the interface: "ar", "en", or nothing for what suits the keyboards.
    pub language: String,
    /// Size of menus and text.
    pub ui_scale: f32,
    /// The colour of buttons, progress and what is chosen (look::ACCENTS), orange at first.
    pub accent: [u8; 3],
    /// One button in the bar for the episodes of a series and for the playlist, as during a series they hold the same.
    pub one_list: bool,
    /// Films begin in full screen.
    pub start_full: bool,
    pub pause_minimized: bool,
    /// Seconds of the jumps by keys.
    pub jump: f64,
    pub jump_short: f64,
    pub jump_long: f64,
    /// Where snapshots go; `None` is a folder in the user's pictures.
    pub snapshots: Option<String>,
    /// Use an Xbox controller when there is one, let it vibrate, and show what its buttons do.
    pub pad: bool,
    pub pad_rumble: bool,
    pub pad_hints: bool,
    /// One has been used before, so the guide need not come up by itself.
    pub pad_known: bool,
    /// How the window was left: filling the screen, and otherwise its place and size in pixels.
    pub maximized: Option<bool>,
    /// Tell of new versions. The newest one heard of, when it was asked for (Unix seconds), and the one waved away.
    pub updates: bool,
    pub update_newest: String,
    pub update_asked: u64,
    pub update_told: String,
    pub window: Option<(i32, i32, u32, u32)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            own_picture: true,
            usual: None,
            pictures: Default::default(),
            online_subs: true,
            discs: true,
            record: true,
            tv: true,
            upscaler: Upscaler::DriverAi,
            upscaler_kept: Upscaler::DriverAi,
            upscale_sharpness: 0.5,
            anime_size: AnimeSize::M,
            true_colors: true,
            framegen: FrameGen::Off,
            fg_rate: FgRate::X2,
            denoise: 0.0,
            deband: 0.0,
            sharpen: 0.0,
            deinterlace: true,
            hdr_peak: 1000.0,
            hdr_out: true,
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            hue: 0.0,
            gamma: 1.0,
            hw_decode: true,
            volume: 1.0,
            muted: false,
            eq_on: false,
            eq_preamp: 0.0,
            eq: [0.0; 10],
            normalize: false,
            surround: 1,
            sub_size: 1.0,
            sub_delay: 0.0,
            audio_delay: 0.0,
            sub_codepage: 0,
            loop_mode: 0,
            show_stats: false,
            keep_ready: true,
            suggest_next: true,
            auto_next: true,
            next_lead: 30.0,
            skip_intro: true,
            auto_skip: false,
            remember: true,
            hero: true,
            box_button: true,
            previews: true,
            pause_title: true,
            thumbnails: true,
            chapter_marks: true,
            show_library: true,
            library: vec![],
            audio_device: None,
            one_window: true,
            mini: 520,
            clips: true,
            clip_subs: true,
            sleep_timer: true,
            sleep_pc: false,
            sub_effects: true,
            keys: Default::default(),
            language: String::new(),
            ui_scale: 1.0,
            accent: [255, 136, 0],
            one_list: true,
            start_full: false,
            pause_minimized: false,
            jump: 10.0,
            jump_short: 3.0,
            jump_long: 60.0,
            snapshots: None,
            pad: true,
            pad_rumble: true,
            pad_hints: true,
            pad_known: false,
            maximized: None,
            updates: true,
            update_newest: String::new(),
            update_asked: 0,
            update_told: String::new(),
            window: None,
        }
    }
}

impl Default for Picture {
    fn default() -> Self {
        Settings::default().picture()
    }
}

/// What can be understood of a file: one setting that is wrong, as from another version, does not cost the others.
/// `None` when it is no such file at all.
fn read(b: &[u8]) -> Option<Settings> {
    if let Ok(s) = serde_json::from_slice(b) {
        return Some(s);
    }
    let serde_json::Value::Object(all) = serde_json::from_slice(b).ok()? else { return None };
    let mut good = serde_json::Map::new();
    for (k, v) in all {
        let one = serde_json::Map::from_iter([(k.clone(), v.clone())]);
        if serde_json::from_value::<Settings>(one.into()).is_ok() {
            good.insert(k, v);
        }
    }
    serde_json::from_value(good.into()).ok()
}

/// The settings, or those of the last time they could be read.
fn load_from(p: &Path) -> Settings {
    crate::store::read_with(p, read).unwrap_or_default()
}

/// Writes what was changed since `was`. The rest stays as another window may have left it.
fn save_to(p: &Path, s: &Settings, was: &Settings) {
    crate::store::alone(|| {
        let now = std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let both = now.and_then(|now| crate::store::together(was, s, now));
        crate::store::write(p, both.as_ref().unwrap_or(s));
    });
}

fn path() -> Option<PathBuf> {
    Some(crate::name::data()?.join("settings.json"))
}

impl Settings {
    pub fn picture(&self) -> Picture {
        let Settings { upscaler, upscaler_kept, upscale_sharpness, anime_size, framegen, fg_rate, denoise, deband, sharpen, brightness, contrast, saturation, hue, gamma, .. } = *self;
        Picture { upscaler, upscaler_kept, upscale_sharpness, anime_size, framegen, fg_rate, denoise, deband, sharpen, brightness, contrast, saturation, hue, gamma }
    }

    fn set_picture(&mut self, p: &Picture) {
        let Picture { upscaler, upscaler_kept, upscale_sharpness, anime_size, framegen, fg_rate, denoise, deband, sharpen, brightness, contrast, saturation, hue, gamma } = *p;
        *self = Settings { upscaler, upscaler_kept, upscale_sharpness, anime_size, framegen, fg_rate, denoise, deband, sharpen, brightness, contrast, saturation, hue, gamma, ..std::mem::take(self) };
    }

    /// Puts the settings of what plays in place and keeps what was changed since. `now` is the series that plays, `last`
    /// the one these settings were for. Call once per frame.
    pub fn follow(&mut self, now: Option<&str>, last: &mut Option<String>) {
        let now = now.filter(|_| self.own_picture);
        if now != last.as_deref() {
            self.look_up(now);
            *last = now.map(str::to_string);
            return;
        }
        self.keep_upscaler();
        let p = self.picture();
        match now {
            None => self.usual = Some(p),
            Some(k) => {
                if self.usual.as_ref() == Some(&p) {
                    self.pictures.remove(k);
                } else if self.pictures.get(k) != Some(&p) {
                    self.pictures.insert(k.into(), p);
                }
            }
        }
    }

    /// Takes the picture settings that are kept for this series, or the usual ones.
    pub fn look_up(&mut self, of: Option<&str>) {
        let usual = self.usual.clone().unwrap_or_else(|| self.picture());
        let p = of.and_then(|k| self.pictures.get(k)).unwrap_or(&usual).clone();
        self.set_picture(&p);
        self.usual = Some(usual);
    }

    /// The player may have ended in the middle of a film with settings of its own.
    pub fn follow_start(&mut self) {
        self.keep_upscaler(); // so that it compares equal later
        self.back_to_usual();
    }

    /// What is in use now becomes what everything else has too, apart from those with settings of their own.
    pub fn make_usual(&mut self) {
        self.usual = Some(self.picture());
    }

    pub fn back_to_usual(&mut self) {
        if let Some(u) = self.usual.clone() {
            self.set_picture(&u);
        }
    }

    /// Takes over what the player itself notes in `now`, such as how the window lies and when it asked for a new version:
    /// that is nothing the user set and could take back.
    pub fn keep_notes(&mut self, now: &Settings) {
        (self.window, self.maximized, self.pad_known) = (now.window, now.maximized, now.pad_known);
        (self.update_newest, self.update_asked, self.update_told) = (now.update_newest.clone(), now.update_asked, now.update_told.clone());
    }

    /// The switch for upscaling goes back to what was chosen before.
    pub fn upscaling(&mut self, on: bool) {
        if on && self.upscaler == Upscaler::Off {
            self.upscaler = if self.upscaler_kept == Upscaler::Off { Upscaler::DriverAi } else { self.upscaler_kept };
        } else if !on {
            self.keep_upscaler();
            self.upscaler = Upscaler::Off;
        }
    }
    /// Remembers the one in use.
    pub fn keep_upscaler(&mut self) {
        if self.upscaler != Upscaler::Off {
            self.upscaler_kept = self.upscaler;
        }
    }
    pub fn load() -> Self {
        path().map(|p| load_from(&p)).unwrap_or_default()
    }
    /// `was`: as they were when they were last loaded or saved.
    pub fn save(&self, was: &Settings) {
        if let Some(p) = path() {
            save_to(&p, self, was);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_series_keeps_its_own_picture() {
        let mut s = Settings { upscaler: Upscaler::Fsr, ..Default::default() };
        s.follow_start();
        let mut last = None;
        let mut on = |s: &mut Settings, k: Option<&str>| {
            s.follow(k, &mut last);
            s.follow(k, &mut last);
            s.upscaler
        };
        assert!(on(&mut s, None) == Upscaler::Fsr, "as before the first time");
        assert!(on(&mut s, Some("a")) == Upscaler::Fsr && s.pictures.is_empty(), "nothing was changed yet");
        (s.upscaler, s.sharpen) = (Upscaler::Anime4k, 0.5);
        on(&mut s, Some("a"));
        assert!(on(&mut s, Some("b")) == Upscaler::Fsr && s.sharpen == 0.0);
        s.upscaler = Upscaler::DriverAi;
        on(&mut s, Some("b"));
        assert!(on(&mut s, None) == Upscaler::Fsr, "the start page has the usual ones");
        // Saved in the middle of a film and loaded again.
        on(&mut s, Some("b"));
        let mut t: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        let mut again = None;
        t.follow_start();
        assert!(t.upscaler == Upscaler::Fsr);
        t.follow(Some("a"), &mut again);
        assert!(t.upscaler == Upscaler::Anime4k && t.sharpen == 0.5);
        // Switched off, all have the usual ones, and nothing is forgotten.
        s.own_picture = false;
        assert!(on(&mut s, Some("a")) == Upscaler::Fsr);
        s.own_picture = true;
        assert!(on(&mut s, Some("a")) == Upscaler::Anime4k);
        s.make_usual();
        on(&mut s, Some("a"));
        assert!(!s.pictures.contains_key("a") && on(&mut s, Some("c")) == Upscaler::Anime4k && on(&mut s, Some("b")) == Upscaler::DriverAi);
        s.back_to_usual();
        assert!(on(&mut s, Some("b")) == Upscaler::Anime4k && s.pictures.is_empty());
    }

    #[test]
    fn a_damaged_file_costs_little() {
        let d = std::env::temp_dir().join(format!("rust-video-player-settings-{}", std::process::id()));
        let f = d.join("settings.json");
        let s = Settings { volume: 0.3, library: vec!["E:\\".into()], upscaler: Upscaler::Nis, ..Default::default() };
        save_to(&f, &s, &Settings::default());
        assert!(load_from(&f) == s);
        // One word that this version does not know.
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, t.replace("Nis", "Future")).unwrap();
        let x = load_from(&f);
        assert!(x.volume == 0.3 && x.library == s.library && x.upscaler == Upscaler::DriverAi);
        // Half a file, zeros, nothing: as it was last time.
        save_to(&f, &s, &Settings::default());
        load_from(&f);
        for b in [t[..t.len() / 2].as_bytes(), &[0; 900], b""] {
            std::fs::write(&f, b).unwrap();
            assert!(load_from(&f) == s);
        }
        std::fs::remove_file(&f).unwrap();
        assert!(load_from(&f) == s);
        std::fs::remove_dir_all(&d).unwrap();
        assert!(load_from(&f) == Settings::default());
    }

    #[test]
    fn two_windows_save_what_each_has_changed() {
        let d = std::env::temp_dir().join(format!("rust-video-player-settings-windows-{}", std::process::id()));
        let f = d.join("settings.json");
        let was = Settings { volume: 0.3, gamma: 1.1, ..Default::default() };
        save_to(&f, &was, &was);
        let one = Settings { library: vec!["E:\\".into()], keys: [("Mute".to_string(), "K".to_string())].into(), ..was.clone() };
        let mut other = Settings { volume: 0.9, keys: [("Quit".to_string(), "X".to_string())].into(), ..was.clone() };
        other.pictures.insert("kite".into(), Picture { sharpen: 0.7, ..Default::default() });
        save_to(&f, &one, &was);
        save_to(&f, &other, &was);
        let both = load_from(&f);
        assert!(both.library == one.library && both.volume == 0.9 && both.gamma == 1.1 && both.keys.len() == 2 && both.pictures["kite"].sharpen == 0.7);
        save_to(&f, &Settings { volume: 0.1, ..one.clone() }, &one);
        assert!(load_from(&f).pictures.len() == 1 && load_from(&f).volume == 0.1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn taking_changes_back_leaves_the_notes() {
        let old = Settings { volume: 0.5, update_asked: 1, ..Default::default() };
        let now = Settings { volume: 1.2, updates: false, update_asked: 900, update_newest: "9.0.0".into(), update_told: "8.0.0".into(), maximized: Some(true), window: Some((1, 2, 3, 4)), pad_known: true, ..Default::default() };
        let mut back = old.clone();
        back.keep_notes(&now);
        assert!(back.volume == 0.5 && back.updates, "what the user changed is as before");
        assert!(back == Settings { volume: 0.5, updates: true, ..now });
    }

    #[test]
    fn upscaling_comes_back_as_it_was() {
        let mut s = Settings { upscaler: Upscaler::Anime4k, ..Default::default() };
        s.upscaling(false);
        assert!(s.upscaler == Upscaler::Off);
        s.upscaling(false);
        let mut s: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        s.upscaling(true);
        assert!(s.upscaler == Upscaler::Anime4k);
    }

    #[test]
    fn settings_of_older_versions_survive() {
        let old = r#"{"upscaler":"Anime4k","framegen":"Cinema","fg_rate":"Display","cinema_smooth":0.03,"cinema_blur":0.0,"volume":0.4}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.framegen == FrameGen::Off && s.upscaler == Upscaler::Anime4k && s.volume == 0.4);
    }
}
