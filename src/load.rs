//! Steps quality down when the GPU cannot keep up, so playback does not keep stuttering because of it.
use std::time::{Duration, Instant};

/// What is being asked of the GPU right now.
pub struct Work {
    /// Changes whenever the file, size or relevant settings change; that starts a fresh measurement.
    pub key: String,
    pub generating: bool,
    /// A heavy AI upscaler is selected.
    pub heavy: bool,
    pub fps: f64,
    /// Different pictures per second that should reach the screen.
    pub wanted: f64,
    /// Source pixels per second.
    pub rate: f64,
    pub hz: f64,
    /// Playing normally, so the frame rate is meaningful.
    pub steady: bool,
}

#[derive(Debug, PartialEq)]
pub enum Change {
    UpscalerReplaced,
    GenerationPaused,
}

pub struct Load {
    /// What proved too much for AI upscaling: source pixels per second, and generated pictures per second beside it.
    /// Remembered until the player closes or another upscaler is picked.
    failed: Vec<(f64, f64)>,
    /// Frames drawn per second in the last measurement.
    pub drawn: f64,
    key: String,
    /// 1 uses a lighter motion search, 2 swaps a heavy AI upscaler for FSR, 3 stops generating frames.
    pub level: u8,
    since: Instant,
    frames: u32,
    slow: u32,
}

const WINDOW: f64 = 0.5;
/// Slow windows in a row before giving something up. A short hiccup can straddle two.
const PATIENCE: u32 = 3;

impl Load {
    pub fn new() -> Self {
        Self { failed: vec![], drawn: 0.0, key: String::new(), level: 0, since: Instant::now(), frames: 0, slow: 0 }
    }

    /// The user picked an upscaler, so it gets another chance.
    pub fn forget(&mut self) {
        self.failed.clear();
        self.key.clear();
    }

    /// As much work as something that failed before, or more. Failing beside frame generation says nothing about
    /// upscaling alone or beside fewer generated frames.
    fn hopeless(&self, w: &Work) -> bool {
        self.failed.iter().any(|f| w.rate >= f.0 && Self::beside(w) >= f.1)
    }

    fn beside(w: &Work) -> f64 {
        if w.generating { w.wanted } else { 0.0 }
    }

    /// Call once per drawn frame.
    pub fn step(&mut self, w: &Work, now: Instant) -> Option<Change> {
        if self.key != w.key {
            self.key.clone_from(&w.key);
            self.level = if w.heavy && self.hopeless(w) { 2 } else { (w.generating && w.fps > 45.0) as u8 };
            self.restart(now + Duration::from_millis(700));
            self.slow = 0;
            return None;
        }
        if !w.steady || !(w.generating || w.heavy) {
            self.restart(now);
            return None;
        }
        if now <= self.since {
            return None;
        }
        self.frames += 1;
        let e = (now - self.since).as_secs_f64();
        if e < WINDOW {
            return None;
        }
        let pictures = if w.generating && self.level < 3 { w.wanted } else { w.fps };
        // Matching the screen may miss a few refreshes; that is hardly seen, unlike a weaker upscaler.
        let need = (pictures * 1.5).min(w.hz * 0.8);
        self.drawn = self.frames as f64 / e;
        self.slow = if self.drawn < need { self.slow + 1 } else { 0 };
        self.restart(now);
        if self.slow < PATIENCE || self.level >= 3 {
            return None;
        }
        self.slow = 0;
        self.level += 1;
        if self.level == 1 && !w.generating {
            self.level = 2;
        }
        if self.level == 2 && !w.heavy {
            self.level = 3;
        }
        match self.level {
            2 => {
                self.failed.push((w.rate, Self::beside(w)));
                Some(Change::UpscalerReplaced)
            }
            3 if w.generating => Some(Change::GenerationPaused),
            _ => None,
        }
    }

    fn restart(&mut self, at: Instant) {
        (self.since, self.frames) = (at, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(key: &str, fps: f64) -> Work {
        Work { key: key.into(), generating: true, heavy: true, fps, wanted: 165.0, rate: fps * 2e6, hz: 165.0, steady: true }
    }

    /// Draws at `rate` frames per second for `secs`, returning what happened.
    fn play(l: &mut Load, w: &Work, t: &mut Instant, rate: f64, secs: f64) -> Vec<Change> {
        let mut out = vec![];
        for _ in 0..(rate * secs) as usize {
            *t += Duration::from_secs_f64(1.0 / rate);
            out.extend(l.step(w, *t));
        }
        out
    }

    #[test]
    fn fast_enough_changes_nothing() {
        let (mut l, mut t) = (Load::new(), Instant::now());
        assert!(play(&mut l, &work("a", 24.0), &mut t, 165.0, 10.0).is_empty());
        assert_eq!(l.level, 0);
    }

    #[test]
    fn overload_steps_down_in_order_and_is_remembered() {
        let (mut l, mut t) = (Load::new(), Instant::now());
        let w = work("a", 60.0);
        assert_eq!(play(&mut l, &w, &mut t, 60.0, 10.0), [Change::UpscalerReplaced, Change::GenerationPaused]);
        assert_eq!(l.level, 3);
        // The next equally heavy file skips the stutter; a light one gets full quality again.
        play(&mut l, &work("b", 60.0), &mut t, 165.0, 1.0);
        assert_eq!(l.level, 2);
        play(&mut l, &work("c", 24.0), &mut t, 165.0, 1.0);
        assert_eq!(l.level, 0);
    }

    #[test]
    fn failing_beside_frame_generation_does_not_ban_the_upscaler() {
        let (mut l, mut t) = (Load::new(), Instant::now());
        let both = work("both", 24.0);
        assert_eq!(play(&mut l, &both, &mut t, 120.0, 4.3), [Change::UpscalerReplaced]);
        play(&mut l, &Work { generating: false, ..work("alone", 24.0) }, &mut t, 117.0, 3.0);
        assert_eq!(l.level, 0, "alone it was never too slow");
        play(&mut l, &Work { wanted: 48.0, ..work("2x", 24.0) }, &mut t, 117.0, 3.0);
        assert_eq!(l.level, 0, "fewer generated frames may work");
        play(&mut l, &work("again", 24.0), &mut t, 120.0, 0.5);
        assert_eq!(l.level, 2, "the same load again skips the stutter");
        l.forget();
        play(&mut l, &work("again", 24.0), &mut t, 165.0, 3.0);
        assert_eq!(l.level, 0, "picking it again tries it again");
    }

    #[test]
    fn one_hiccup_or_a_pause_is_not_overload() {
        let (mut l, mut t) = (Load::new(), Instant::now());
        let mut w = work("a", 24.0);
        play(&mut l, &w, &mut t, 165.0, 3.0);
        assert!(play(&mut l, &w, &mut t, 40.0, 0.5).is_empty());
        assert!(play(&mut l, &w, &mut t, 165.0, 2.0).is_empty());
        w.steady = false;
        assert!(play(&mut l, &w, &mut t, 5.0, 10.0).is_empty());
        assert_eq!(l.level, 0);
    }

    #[test]
    fn a_fixed_rate_needs_less_than_the_screen() {
        let (mut l, mut t) = (Load::new(), Instant::now());
        let w = Work { wanted: 48.0, ..work("a", 24.0) };
        assert!(play(&mut l, &w, &mut t, 110.0, 6.0).is_empty());
        assert!(!play(&mut l, &w, &mut t, 50.0, 6.0).is_empty());
    }

    #[test]
    fn without_generation_only_the_upscaler_is_replaced() {
        let (mut l, mut t) = (Load::new(), Instant::now());
        let w = Work { generating: false, ..work("a", 60.0) };
        assert_eq!(play(&mut l, &w, &mut t, 59.0, 2.6), [Change::UpscalerReplaced]);
        assert!(play(&mut l, &w, &mut t, 165.0, 5.0).is_empty());
    }
}
