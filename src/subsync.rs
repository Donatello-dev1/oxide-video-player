//! Lining subtitles up with speech: the sound curve shown while adjusting, and the automatic match.
use crate::intro::Reader;
use crate::subs::SubItem;
use anyhow::{bail, Result};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Loudness of the voice range through a whole film.
pub struct Speech {
    /// 0 to 1, STEP seconds apart.
    pub level: Vec<f32>,
}

pub const STEP: f64 = 0.02;

/// Where subtitles belong: shown time = file time * scale + offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub offset: f64,
    pub scale: f64,
    /// How far the best place stands out from all others. Below SURE it is a guess.
    pub certainty: f32,
}

pub const SURE: f32 = 5.0;

/// Good subtitles appear a moment before the voice is heard. Measured on correctly timed ones.
const LEAD: f64 = 0.12;

pub fn listen(path: &Path, track: Option<i32>, stop: &Arc<AtomicBool>) -> Result<Speech> {
    let mut r = Reader::open(path, track, stop)?;
    let (mut l, mut heard) = (Levels::default(), 0);
    r.hear(0.0, f64::MAX, stop, |sound, start| {
        if heard == 0 {
            l.level = vec![0.0; (start.clamp(0.0, 86400.0) / STEP) as usize];
        }
        heard += sound.len();
        l.add(sound);
    })?;
    if heard < 8000 * 20 {
        bail!("too little sound");
    }
    Ok(Speech { level: l.level })
}

/// Makes the curve from the sound as it comes, 8000 samples a second.
#[derive(Default)]
struct Levels {
    level: Vec<f32>,
    low: f32,
    high: f32,
    /// Loudness of the step that is not complete yet, and its samples.
    sum: f32,
    count: usize,
}

impl Levels {
    fn add(&mut self, sound: &[f32]) {
        // Two simple filters leave roughly 300 to 3000 Hz, where voices are and most music and effects are not.
        let (low, high) = (1.0 - (-std::f32::consts::TAU * 3000.0 / 8000.0).exp(), 1.0 - (-std::f32::consts::TAU * 300.0 / 8000.0).exp());
        const N: usize = (STEP * 8000.0) as usize;
        for x in sound {
            self.low += (x - self.low) * low;
            self.high += (self.low - self.high) * high;
            let voice = self.low - self.high;
            self.sum += voice * voice;
            self.count += 1;
            if self.count == N {
                // -60 dB to 0 dB becomes 0 to 1.
                self.level.push(((10.0 * (self.sum / N as f32 + 1e-9).log10() + 60.0) / 60.0).clamp(0.0, 1.0));
                (self.sum, self.count) = (0.0, 0);
            }
        }
    }
}

/// Running sums, so that the total over any stretch is one subtraction.
struct Sums(Vec<f64>);
impl Sums {
    fn new(v: impl Iterator<Item = f32>) -> Self {
        let mut s = vec![0.0];
        v.fold(0.0, |t, x| {
            let t = t + x as f64;
            s.push(t);
            t
        });
        Self(s)
    }
    fn mean(&self, from: f64, to: f64) -> f64 {
        let last = self.0.len() - 1;
        let at = |t: f64| ((t / STEP).round().max(0.0) as usize).min(last);
        let (i, j) = (at(from), at(to));
        if j > i { (self.0[j] - self.0[i]) / (j - i) as f64 } else { 0.0 }
    }
}

/// Finds the shift (and, for a wrong frame rate, the stretch) at which lines fall on speech.
pub fn fit(s: &Speech, items: &[SubItem], reach: f64) -> Option<Fit> {
    // Compare each moment with its surroundings: speech over loud music and over silence then count the same.
    let around = Sums::new(s.level.iter().copied());
    let lively = Sums::new(s.level.iter().enumerate().map(|(i, v)| (*v as f64 - around.mean(i as f64 * STEP - 5.0, i as f64 * STEP + 5.0)).clamp(-0.25, 0.25) as f32));
    let lines: Vec<(f64, f64)> =
        items.iter().filter(|i| !i.images.is_empty() || (!i.text.contains('♪') && i.text.chars().any(char::is_alphabetic))).map(|i| (i.start, i.end)).filter(|(a, b)| (0.3..8.0).contains(&(b - a))).collect();
    if lines.len() < 20 {
        return None;
    }
    let total: f64 = lines.iter().map(|(a, b)| b - a).sum();
    let score = |offset: f64, scale: f64| lines.iter().map(|(a, b)| lively.mean(a * scale + offset, b * scale + offset) * (b - a)).sum::<f64>() / total;
    let rates = [24.0, 24000.0 / 1001.0, 25.0];
    let mut scales = vec![1.0];
    scales.extend(rates.iter().flat_map(|a| rates.iter().map(move |b| a / b)).filter(|s| (s - 1.0f64).abs() > 1e-5));
    let mut best = Fit { offset: 0.0, scale: 1.0, certainty: 0.0 };
    for scale in scales {
        let n = (reach / 0.1) as i64;
        let all: Vec<(f64, f64)> = (-n..=n).map(|i| i as f64 * 0.1).map(|o| (o, score(o, scale))).collect();
        let mean = all.iter().map(|x| x.1).sum::<f64>() / all.len() as f64;
        let spread = (all.iter().map(|x| (x.1 - mean).powi(2)).sum::<f64>() / all.len() as f64).sqrt().max(1e-9);
        let top = all.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let certainty = ((top.1 - mean) / spread) as f32;
        // A stretch must be clearly better than none before it is believed.
        if certainty > best.certainty * if scale == 1.0 { 1.0 } else { 1.15 } {
            best = Fit { offset: top.0, scale, certainty };
        }
    }
    // Then the exact place: speech should set in where lines begin.
    let edge = |offset: f64| lines.iter().map(|(a, _)| a * best.scale + offset).map(|t| lively.mean(t, t + 0.35) - lively.mean(t - 0.35, t)).sum::<f64>();
    let near = (-20..=20).map(|i| best.offset + i as f64 * STEP);
    best.offset = near.max_by(|a, b| edge(*a).total_cmp(&edge(*b))).unwrap() - LEAD;
    Some(best)
}

/// `--subsync FILE [SOUND SUBTITLE]`: where the subtitles of each episode seem to belong. Changes nothing.
/// The two numbers are tracks inside the file.
pub fn report(path: &str, tracks: Option<(i32, i32)>) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    if let Some((sound, sub)) = tracks {
        let (s, items) = (listen(Path::new(path), Some(sound), &stop)?, crate::subs::extract(Path::new(path), sub, &stop)?);
        let part = |i: usize| fit(&s, &items[items.len() * i / 3..items.len() * (i + 1) / 3], 5.0).map_or("-".into(), |f| format!("{:+.2}", f.offset));
        println!("{} lines: {:?}, thirds {} {} {}", items.len(), fit(&s, &items, 60.0), part(0), part(1), part(2));
        return Ok(());
    }
    for (film, e) in crate::episodes::all(Path::new(path)).iter().take(8) {
        let t = std::time::Instant::now();
        let s = listen(film, None, &stop)?;
        let heard = t.elapsed().as_secs_f32();
        for f in crate::subtrack::find(film, &[]) {
            let items = crate::subs::load(&f.path, 0, 0.0, &stop)?;
            let t = std::time::Instant::now();
            println!("{}, {}: {:?} (sound {heard:.1}s, match {:.2}s)", e.label(), f.label, fit(&s, &items, 60.0), t.elapsed().as_secs_f32());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines at irregular times, and sound that is louder during them.
    fn film(shift: f64, scale: f64) -> (Speech, Vec<SubItem>) {
        let mut r = 12345u32;
        let mut next = move || {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            (r >> 8) as f64 / (1u32 << 24) as f64
        };
        let mut t = 20.0;
        let mut items = vec![];
        while t < 1200.0 {
            let len = 0.8 + 2.5 * next();
            items.push(SubItem { start: t, end: t + len, text: "word".into(), images: vec![], look: None, sign: None });
            t += len + 0.3 + 6.0 * next() * next();
        }
        let mut level: Vec<f32> = (0..(1400.0 / STEP) as usize).map(|_| 0.3 + 0.2 * next() as f32).collect();
        for i in &items {
            let at = |t: f64| ((t * scale + shift) / STEP) as usize;
            level[at(i.start)..at(i.end)].iter_mut().for_each(|v| *v += 0.2 * next() as f32 + 0.05);
        }
        (Speech { level }, items)
    }

    #[test]
    fn the_curve_is_the_same_in_pieces() {
        let sound: Vec<f32> = (0..8000 * 3).map(|i| (i as f32 * 0.7).sin() * if i / 4000 % 2 == 0 { 0.5 } else { 0.001 }).collect();
        let (mut whole, mut parts) = (Levels::default(), Levels::default());
        whole.add(&sound);
        sound.chunks(333).for_each(|c| parts.add(c));
        assert_eq!((whole.level.len(), &whole.level), (150, &parts.level));
        assert!(whole.level[10] > 0.7 && whole.level[40] < 0.3, "{:?}", &whole.level[..50]);
    }

    #[test]
    fn finds_shift_and_stretch() {
        for (shift, scale) in [(0.0, 1.0), (-2.8, 1.0), (17.3, 1.0), (3.0, 25.0 / (24000.0 / 1001.0))] {
            let (s, items) = film(shift, scale);
            let f = fit(&s, &items, 60.0).unwrap();
            assert!((f.offset + LEAD - shift).abs() < 0.12 && (f.scale - scale).abs() < 1e-4, "wanted {shift} x{scale}, got {f:?}");
            assert!(f.certainty > SURE, "{f:?}");
        }
    }

    #[test]
    fn unrelated_subtitles_are_not_trusted() {
        let (s, _) = film(0.0, 1.0);
        let other: Vec<SubItem> = (0..200).map(|i| SubItem { start: i as f64 * 5.7 + (i * i % 7) as f64 * 0.3, end: i as f64 * 5.7 + 2.0, text: "word".into(), images: vec![], look: None, sign: None }).filter(|i| i.end - i.start > 0.3).collect();
        assert!(fit(&s, &other, 60.0).is_none_or(|f| f.certainty < SURE));
    }
}
