//! Surround sound over headphones: every speaker of the film is placed around the head. What tells the ear where a sound
//! comes from is made by calculation: it reaches the far ear later and duller (the spherical head of Brown and Duda,
//! 1998), and a few soft reflections of a room take it out of the head.

const HEAD: f32 = 0.0875;
const SOUND: f32 = 343.0;
/// Where the speakers stand, in degrees to the right, and how loud they are. `None` is the bass, which has no place.
const SIX: [(Option<f32>, f32); 6] = [(Some(-30.0), 0.85), (Some(30.0), 0.85), (Some(0.0), 0.75), (None, 0.5), (Some(-110.0), 0.7), (Some(110.0), 0.7)];
const EIGHT: [(Option<f32>, f32); 8] =
    [(Some(-30.0), 0.85), (Some(30.0), 0.85), (Some(0.0), 0.75), (None, 0.5), (Some(-145.0), 0.65), (Some(145.0), 0.65), (Some(-90.0), 0.65), (Some(90.0), 0.65)];

/// One way of the sound from a speaker to an ear: a delay and a filter of the first order.
struct Way {
    from: usize,
    ear: usize,
    delay: usize,
    b: [f32; 2],
    a: f32,
    z: f32,
}

pub struct Room {
    channels: usize,
    ways: Vec<Way>,
    /// What each speaker played last, `LEN` samples each.
    past: Vec<Vec<f32>>,
    at: usize,
}

/// Long enough for the last reflection at 192 kHz.
const LEN: usize = 8192;

/// How much the treble is raised or lowered for a sound at this angle from the axis of the ear.
fn shade(angle: f32) -> f32 {
    1.05 + 0.95 * (angle / 150.0 * std::f32::consts::PI).cos()
}

/// Seconds until the sound is at an ear, counted from when it would pass the middle of the head.
fn late(angle: f32) -> f32 {
    let t = if angle < 90.0 { -angle.to_radians().cos() } else { (angle - 90.0).to_radians() };
    (t + 1.0) * HEAD / SOUND
}

impl Room {
    /// For sound with `channels` speakers in the order of 5.1 or 7.1.
    pub fn new(rate: f32, channels: usize) -> Self {
        let plan: &[(Option<f32>, f32)] = if channels == 8 { &EIGHT } else { &SIX };
        let mut ways = vec![];
        for (from, (place, loud)) in plan.iter().enumerate() {
            let Some(place) = *place else {
                ways.extend([0, 1].map(|ear| Way { from, ear, delay: (late(90.0) * rate) as usize, b: [*loud, 0.0], a: 0.0, z: 0.0 }));
                continue;
            };
            let mut add = |place: f32, after: f32, loud: f32, dull: f32| {
                for (ear, axis) in [(0, -90.0f32), (1, 90.0)] {
                    let mut angle = (place - axis).abs();
                    if angle > 180.0 {
                        angle = 360.0 - angle;
                    }
                    // Measured against a sound from straight ahead, so that voices keep their tone.
                    let (own, ahead) = (shade(angle).min(1.1) * dull, shade(90.0));
                    let (k, beta) = (2.0 * rate, 2.0 * SOUND / HEAD);
                    let n = ahead * k + beta;
                    let b = [(own * k + beta) / n * loud, (beta - own * k) / n * loud];
                    ways.push(Way { from, ear, delay: (((after + late(angle)) * rate).round() as usize).min(LEN - 1), b, a: (beta - ahead * k) / n, z: 0.0 });
                }
            };
            // The outer ear takes treble from what is behind.
            add(place, 0.0, *loud, if place.abs() > 90.0 { 0.75 } else { 1.0 });
            if place == 0.0 {
                // The same for both ears, or voices would drift to a side.
                add(-70.0, 0.0093, loud * 0.12, 0.6);
                add(70.0, 0.0093, loud * 0.12, 0.6);
                add(180.0, 0.0179, loud * 0.1, 0.4);
                continue;
            }
            let near = if place < 0.0 { -70.0 } else { 70.0 };
            add(near, 0.0073, loud * 0.2, 0.6);
            add(-near, 0.0117, loud * 0.17, 0.6);
            add(if place < 0.0 { -160.0 } else { 160.0 }, 0.0179, loud * 0.13, 0.4);
        }
        Self { channels, ways, past: vec![vec![0.0; LEN]; channels], at: 0 }
    }

    /// Sound of all speakers in, sound for both ears out, sample after sample.
    pub fn run(&mut self, data: &[f32], out: &mut Vec<f32>) {
        for f in data.chunks_exact(self.channels) {
            for (p, x) in self.past.iter_mut().zip(f) {
                p[self.at] = *x;
            }
            let mut ears = [0.0f32; 2];
            for w in &mut self.ways {
                let x = self.past[w.from][(self.at + LEN - w.delay) % LEN];
                let y = w.b[0] * x + w.z;
                let z = w.b[1] * x - w.a * y;
                // Numbers too small to hear make processors slow.
                w.z = if z.abs() < 1e-15 { 0.0 } else { z };
                ears[w.ear] += y;
            }
            self.at = (self.at + 1) % LEN;
            out.extend(ears);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What both ears hear of a tone from one speaker: how loud, and after how many samples it begins.
    fn hear(channels: usize, speaker: usize, hz: f32) -> ([f32; 2], [usize; 2]) {
        let mut r = Room::new(48000.0, channels);
        let mut data = vec![0.0; 48000 * channels];
        for i in 0..48000 {
            data[i * channels + speaker] = (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin();
        }
        let mut out = vec![];
        r.run(&data, &mut out);
        assert_eq!(out.len(), 96000);
        let loud = [0, 1].map(|e| (out.chunks_exact(2).skip(4800).map(|f| f[e] * f[e]).sum::<f32>() / 43200.0 * 2.0).sqrt());
        let first = [0, 1].map(|e| out.chunks_exact(2).position(|f| f[e].abs() > 1e-5).unwrap());
        (loud, first)
    }

    #[test]
    fn sounds_come_from_where_the_speaker_stands() {
        for (n, left, right) in [(6, 0, 1), (6, 4, 5), (8, 4, 5), (8, 6, 7)] {
            let (a, at) = hear(n, left, 4000.0);
            let (b, bt) = hear(n, right, 4000.0);
            assert!(a[0] > 1.5 * a[1] && at[0] < at[1], "left of {n}: {a:?} {at:?}");
            assert!(b[1] > 1.5 * b[0] && bt[1] < bt[0], "right of {n}: {b:?} {bt:?}");
            assert!((a[0] - b[1]).abs() < 0.01 && (a[1] - b[0]).abs() < 0.01, "the same on both sides");
        }
    }

    #[test]
    fn voices_stay_in_the_middle_and_keep_their_tone() {
        for hz in [150.0, 400.0, 1000.0, 2500.0, 6000.0, 12000.0] {
            let (a, at) = hear(6, 2, hz);
            assert_eq!(at[0], at[1]);
            let db = 20.0 * (a[0] / 0.75).log10();
            assert!((a[0] / a[1] - 1.0).abs() < 0.01 && db.abs() < 3.0, "{hz} Hz: {a:?}, {db:.1} dB");
        }
    }

    #[test]
    fn it_costs_next_to_nothing() {
        let mut r = Room::new(48000.0, 6);
        let mut n = 1u32;
        let loud: Vec<f32> = (0..480000 * 6).map(|i| { n = n.wrapping_mul(1664525).wrapping_add(1013904223); if i / 6 % 48000 < 24000 { n as f32 / u32::MAX as f32 - 0.5 } else { 0.0 } }).collect();
        let (t, mut out) = (std::time::Instant::now(), vec![]);
        r.run(&loud, &mut out);
        let t = t.elapsed().as_secs_f32() / 10.0;
        println!("surround for headphones: {:.1}% of one core", t * 100.0);
        assert!(t < 0.15 || cfg!(debug_assertions));
    }

    #[test]
    fn silence_stays_silent_and_noise_bounded() {
        let mut r = Room::new(48000.0, 8);
        let mut out = vec![];
        r.run(&vec![0.0; 8000], &mut out);
        assert!(out.iter().all(|x| *x == 0.0));
        let mut n = 1u32;
        let noise: Vec<f32> = (0..80000).map(|_| { n = n.wrapping_mul(1664525).wrapping_add(1013904223); n as f32 / u32::MAX as f32 - 0.5 }).collect();
        out.clear();
        r.run(&noise, &mut out);
        assert!(out.iter().all(|x| x.is_finite() && x.abs() < 4.0));
    }
}
