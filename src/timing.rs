//! The time decisions behind smooth playback, kept free of threads and graphics so they can be tested.
use crate::settings::FgRate;
use std::time::Instant;

/// Media time that runs on the system timer and is steered by the audio device.
pub struct Clock {
    base: f64,
    at: Instant,
    pub speed: f64,
    running: bool,
}

impl Clock {
    pub fn new() -> Self {
        Self { base: 0.0, at: Instant::now(), speed: 1.0, running: false }
    }
    pub fn now(&self) -> f64 {
        self.at_time(Instant::now())
    }
    fn at_time(&self, t: Instant) -> f64 {
        if self.running { self.base + t.saturating_duration_since(self.at).as_secs_f64() * self.speed } else { self.base }
    }
    pub fn set(&mut self, t: f64) {
        self.base = t;
        self.at = Instant::now();
    }
    pub fn run(&mut self, on: bool) {
        if on != self.running {
            let t = self.now();
            self.running = on;
            self.set(t);
        }
    }
}

/// How far to move the clock for a given distance from the sound. It is corrected gradually and jumps only when playback
/// is far out (+180 / -120 ms).
pub fn correction(drift: f64) -> f64 {
    if drift > 0.18 || drift < -0.12 { drift } else { drift * 0.02 }
}

/// How many finished pictures may wait for their refresh while playing. AI upscaling keeps the GPU busy for about 12 ms
/// at a stretch, which is two refreshes of a fast screen and less than one of an ordinary screen.
pub fn waiting(hz: f64) -> u32 {
    if hz < 90.0 { 1 } else { 1 + (0.0125 * hz).round().min(2.0) as u32 }
}

/// Where recordings were joined their times begin anew. The sound goes over the join a little sooner or later than the
/// pictures; until both have, the clock, which follows the sound, and the pictures count differently.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Joins {
    /// How far the times of the pictures are ahead of the clock.
    ahead: f64,
    /// Joins only the sound has passed; below zero those only the pictures have.
    sound: i32,
}

/// Times that go back by more than this begin anew. Less is disorder.
pub const ANEW: f64 = 1.0;

impl Joins {
    fn pass(&mut self, by: f64, n: i32) {
        self.ahead += by;
        self.sound += n;
        if self.sound == 0 {
            self.ahead = 0.0;
        }
    }

    /// The clock went back by this much with the sound.
    pub fn heard(&mut self, by: f64) {
        self.pass(by, 1);
    }

    /// What the clock says when a picture is due, and what the pictures say at a time of the clock.
    pub fn on_clock(&self, pts: f64) -> f64 {
        pts - self.ahead
    }
    pub fn in_film(&self, clock: f64) -> f64 {
        clock + self.ahead
    }

    /// How it stands once the picture at `p` follows the one at `last` (time, length).
    pub fn after(mut self, last: Option<(f64, f64)>, p: f64) -> Self {
        if let Some((l, long)) = last.filter(|l| p < l.0 - ANEW) {
            self.pass(p - l - long, -1);
        }
        self
    }

    /// Number of queued pictures (time, length) whose time has come. `last` is the one on the screen.
    pub fn due(&mut self, mut last: Option<(f64, f64)>, queue: impl Iterator<Item = (f64, f64)>, target: f64) -> usize {
        let mut n = 0;
        for (p, length) in queue {
            let then = self.after(last, p);
            if then.on_clock(p) > target {
                break;
            }
            *self = then;
            last = Some((p, length));
            n += 1;
        }
        n
    }
}

/// The last moment, in film time, at which a picture of a fixed rate is due: `rate` of them in every real second. The
/// pictures of the film are taken by it as well, or those that fall between two such moments would come out of step.
pub fn tick(target: f64, rate: f64, speed: f64) -> f64 {
    let step = speed / rate;
    (target / step + 1e-6).floor() * step
}

/// Position between two source pictures (0 = first, 1 = second) at which to synthesise one, or `None` when
/// nothing should be generated.
pub fn phase(target: f64, cur: f64, next: f64, speed: f64, hz: f64, rate: FgRate) -> Option<f32> {
    let gap = next - cur;
    // Long gaps are stills or missing data; short ones mean the file is already as fast as the screen.
    if gap <= 0.0 || gap >= 0.2 || gap / speed < 1.05 / hz {
        return None;
    }
    let t = ((target - cur) / gap).clamp(0.0, 1.0) as f32;
    let step = |n: f32| (t * n + 0.001).floor() / n;
    let t = match rate {
        FgRate::X2 => step(2.0),
        FgRate::X3 => step(3.0),
        FgRate::X4 => step(4.0),
        _ => t, // by the screen, or `target` is a tick already
    };
    Some(t.min(0.998))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn clock_follows_speed_and_holds_when_stopped() {
        let mut c = Clock::new();
        c.set(10.0);
        let later = c.at + Duration::from_secs(4);
        assert_eq!(c.at_time(later), 10.0);
        c.run(true);
        c.speed = 1.5;
        let (base, at) = (c.base, c.at);
        assert!((c.at_time(at + Duration::from_secs(4)) - (base + 6.0)).abs() < 1e-9);
        c.run(false);
        let held = c.now();
        assert_eq!(c.at_time(c.at + Duration::from_secs(9)), held);
    }

    #[test]
    fn small_drift_is_absorbed_without_a_visible_jump() {
        let mut drift = 0.05;
        let mut frames = 0;
        while f64::abs(drift) > 0.005 {
            let c = correction(drift);
            assert!(c.abs() < 0.002, "a single step must stay invisible");
            drift -= c;
            frames += 1;
        }
        assert!(frames < 165, "should settle within about a second at 165 Hz, took {frames} frames");
        assert_eq!(correction(0.5), 0.5);
        assert_eq!(correction(-0.2), -0.2);
    }

    #[test]
    fn pictures_are_released_on_time_and_late_ones_skipped() {
        let q = [1.0, 1.04, 1.08, 1.12];
        let due_at = |t| Joins::default().due(None, q.iter().map(|p| (*p, 0.04)), t);
        assert_eq!(due_at(0.99), 0);
        assert_eq!(due_at(1.0), 1);
        assert_eq!(due_at(1.09), 3); // two are late, the third is shown
        assert_eq!(due_at(9.0), 4);
    }

    #[test]
    fn joined_recordings_play_on() {
        // Fourteen seconds, twice, at 25 pictures a second; the sound goes over the join sooner, later or never.
        let all: Vec<(f64, f64)> = (0..700).map(|i| (i % 350) as f64 / 25.0).map(|p| (p, 0.04)).collect();
        for sound in [Some(13.6), Some(14.3), None] {
            let (mut j, mut shown, mut left, mut back) = (Joins::default(), 0, 0.0, false);
            for frame in 0..1700 {
                let real = frame as f64 / 60.0;
                if sound.is_some_and(|s| real >= s && !back) {
                    (back, left) = (true, 14.0);
                    j.heard(14.0);
                }
                let last = (shown > 0).then(|| all[shown - 1]);
                shown += j.due(last, all[shown..].iter().take(5).copied(), real - left);
                // Every picture at its time, from the first to the last.
                let wanted = ((real * 25.0 + 1e-6).floor() as usize + 1).min(700);
                assert!(shown.abs_diff(wanted) <= 1, "{sound:?}: {shown} at {real:.2}, not {wanted}");
            }
            assert_eq!((shown, j == Joins::default()), (700, sound.is_some()), "{sound:?} {j:?}");
        }
        assert_eq!(Joins::default().due(Some((5.0, 0.04)), [(4.92, 0.04), (5.04, 0.04)].into_iter(), 5.05), 2, "a little disorder is no join");
    }

    #[test]
    fn fixed_rates_give_as_many_pictures_evenly() {
        for (fps, rate, speed, hz) in [(24.0, 60.0, 1.0, 165.0), (24000.0 / 1001.0, 30.0, 1.0, 165.0), (24000.0 / 1001.0, 120.0, 1.0, 144.0), (25.0, 60.0, 1.0, 60.0), (24.0, 60.0, 1.5, 165.0), (30.0, 60.0, 0.5, 120.0)] {
            let queue: Vec<(f64, f64)> = (0..2000).map(|i| (i as f64 / fps, 1.0 / fps)).collect();
            let (mut j, mut shown, mut seen) = (Joins::default(), 0, vec![]);
            for i in 0..(hz * 10.0) as usize {
                let real = i as f64 / hz + 0.001;
                let target = tick(real * speed, rate, speed);
                let last = (shown > 0).then(|| queue[shown - 1]);
                shown += j.due(last, queue[shown..].iter().take(5).copied(), target);
                let (cur, next) = (queue[shown - 1].0, queue[shown].0);
                let pos = cur + phase(target, cur, next, speed, hz, FgRate::Fps60).unwrap() as f64 * (next - cur);
                if seen.last().is_none_or(|l: &f64| (l - pos).abs() > 2e-4) {
                    seen.push(pos);
                }
            }
            assert!((seen.len() as f64 / 10.0 - rate).abs() <= 0.3, "{fps} to {rate}: {}", seen.len());
            assert!(seen.windows(2).all(|w| (w[1] - w[0] - speed / rate).abs() < 4e-4), "{fps} to {rate} at {speed}: all the same way apart");
        }
        assert!(FgRate::Fps30.reached(29.97) && FgRate::Fps60.reached(60.0) && !FgRate::Fps30.reached(25.0) && !FgRate::X2.reached(500.0));
        assert_eq!((FgRate::Fps60.out(24.0, 165.0), FgRate::Fps30.out(60.0, 165.0), FgRate::X3.out(24.0, 165.0)), (60.0, 60.0, 72.0));
    }

    /// Plays 24 fps on a 165 Hz screen and records every distinct picture position.
    fn positions(rate: FgRate) -> Vec<f64> {
        let (hz, fps) = (165.0, 24.0);
        let mut seen: Vec<f64> = vec![];
        for i in 0..1650 {
            let t = i as f64 / hz;
            let n = (t * fps + 1e-9).floor();
            let p = phase(t, n / fps, (n + 1.0) / fps, 1.0, hz, rate).unwrap();
            assert!((0.0..1.0).contains(&p));
            let pos = n + p as f64;
            if seen.last().is_none_or(|l| (l - pos).abs() > 1e-4) {
                assert!(seen.last().is_none_or(|l| *l < pos), "time must never run backwards");
                seen.push(pos);
            }
        }
        seen
    }

    #[test]
    fn rates_produce_the_promised_number_of_pictures() {
        for (rate, per_second) in [(FgRate::X2, 48.0), (FgRate::X3, 72.0), (FgRate::X4, 96.0), (FgRate::Display, 165.0)] {
            let got = positions(rate).len() as f64 / 10.0;
            assert!((got - per_second).abs() <= 1.0, "{rate:?}: {got} per second, expected {per_second}");
        }
    }

    #[test]
    fn only_fast_screens_keep_pictures_waiting() {
        assert_eq!([60.0, 75.0, 120.0, 144.0, 165.0, 240.0, 360.0].map(waiting), [1, 1, 3, 3, 3, 3, 3]);
    }

    #[test]
    fn nothing_is_generated_when_it_cannot_help() {
        let p = |gap, speed, hz| phase(0.0, 0.0, gap, speed, hz, FgRate::Display);
        assert!(p(1.0 / 60.0, 1.0, 60.0).is_none()); // file as fast as the screen
        assert!(p(1.0 / 60.0, 1.0, 165.0).is_some());
        assert!(p(1.0 / 60.0, 4.0, 165.0).is_none()); // fast-forward already outruns it
        assert!(p(2.0, 1.0, 165.0).is_none()); // slideshow
        assert!(p(0.0, 1.0, 165.0).is_none());
        assert!(p(-0.04, 1.0, 165.0).is_none());
    }
}
