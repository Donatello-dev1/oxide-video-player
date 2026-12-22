//! Damaged files of every kind, made at random. What comes from the internet can hold anything, and none of it may
//! bring the player down or keep it busy for long. Only for tests; `TORTURE=60` tries for that many seconds.
use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

pub struct Dice(pub u64);
impl Dice {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n.max(1)
    }
}

const ODD: [&str; 26] = [
    "-1", "0", "4294967295", "4294967296", "99999999999999999999", "1e308", "-1e308", "nan", "inf", "0.0000001", "\0", "\r", "\n\n", "\u{feff}", "\u{202e}", "\u{1f600}", "\u{130}", "ß", "ﷺ", "-->",
    "{", "}", "<", ">", "\\", ":",
];

/// One or several kinds of damage.
pub fn damage(d: &mut Dice, seeds: &[Vec<u8>], words: &[&str]) -> Vec<u8> {
    let mut b = seeds[d.below(seeds.len())].clone();
    for _ in 0..1 + d.below(6) {
        let i = d.below(b.len() + 1);
        let most = 1 << d.below(9);
        let n = (1 + d.below(most)).min(b.len() - i);
        match d.below(10) {
            0 if i < b.len() => b[i] = d.next() as u8,
            1 if i < b.len() => b[i] ^= 1 << d.below(8),
            2 if i < b.len() => b[i] = [0, 1, 0x7f, 0x80, 0xff][d.below(5)],
            3 if i + 4 <= b.len() => b[i..i + 4].copy_from_slice(&[[0u8; 4], [0xff; 4], [0x7f, 0xff, 0xff, 0xff], [0, 0, 0, 1], [0x80, 0, 0, 0]][d.below(5)]),
            4 => drop(b.drain(i..i + n)),
            5 => {
                let part = b[i..i + n].to_vec();
                let times = 1 + d.below(8);
                b.splice(i..i, part.repeat(times));
            }
            6 => drop(b.splice(i..i, ODD[d.below(ODD.len())].bytes())),
            7 if !words.is_empty() => drop(b.splice(i..i, words[d.below(words.len())].bytes())),
            8 => {
                let o = &seeds[d.below(seeds.len())];
                let j = d.below(o.len() + 1);
                let part = o[j..(j + n).min(o.len())].to_vec();
                b.splice(i..i, part);
            }
            9 if d.below(4) == 0 => b.truncate(i),
            _ => {}
        }
    }
    b
}

thread_local!(static PLACE: RefCell<Option<String>> = const { RefCell::new(None) });

/// Hands damaged copies of `seeds` to `f`, after the seeds themselves. Fails when it panics or takes too long.
pub fn run(name: &str, seeds: &[Vec<u8>], words: &[&str], rounds: u32, mut f: impl FnMut(&[u8])) {
    unsafe { ffmpeg_sys_next::av_log_set_level(-8) };
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |i| {
            if PLACE.with_borrow(|p| p.is_none()) {
                return before(i);
            }
            PLACE.set(Some(format!("{} {}", i.location().map_or(String::new(), |l| l.to_string()), i.payload_as_str().unwrap_or(""))));
        }));
    });
    let seconds: Option<u64> = std::env::var("TORTURE").ok().and_then(|v| v.parse().ok());
    let keep = |what: &str, b: &[u8]| {
        let p = std::env::temp_dir().join(format!("torture-{name}-{what}"));
        let _ = std::fs::write(&p, b);
        p
    };
    // Whoever never comes back is told of by somebody else.
    let now = Arc::new(Mutex::new(Some((Instant::now(), vec![]))));
    let (n, w) = (name.to_string(), now.clone());
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        let g = w.lock().unwrap();
        let Some((since, b)) = &*g else { return };
        if since.elapsed() > Duration::from_secs(20) {
            let p = std::env::temp_dir().join(format!("torture-{n}-hang"));
            let _ = std::fs::write(&p, b);
            eprintln!("{n}: does not come back, see {}", p.display());
            std::process::exit(3);
        }
    });
    let mut d = Dice(seconds.map_or(0x9e3779b97f4a7c15, |_| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 | 1));
    let (began, mut done, mut bad, mut slow) = (Instant::now(), 0u32, std::collections::BTreeMap::<String, String>::new(), (Duration::ZERO, vec![]));
    while seconds.map_or(done < rounds, |s| began.elapsed().as_secs() < s) {
        let b = seeds.get(done as usize).cloned().unwrap_or_else(|| damage(&mut d, seeds, words));
        *now.lock().unwrap() = Some((Instant::now(), b.clone()));
        let t = Instant::now();
        PLACE.set(Some(String::new()));
        let r = catch_unwind(AssertUnwindSafe(|| f(&b)));
        let place = PLACE.take().unwrap_or_default();
        if r.is_err() && !bad.contains_key(&place) {
            let p = keep(&format!("panic{}", bad.len()), &b);
            bad.insert(place, p.display().to_string());
        }
        if t.elapsed() > slow.0 {
            slow = (t.elapsed(), b);
        }
        done += 1;
    }
    *now.lock().unwrap() = None;
    println!("{name}: {done} tried, slowest {:.0?} with {} bytes", slow.0, slow.1.len());
    // Letters as high as a house take libass a while. It draws on a thread of its own, so the film goes on.
    if slow.0 > Duration::from_secs(if name == "signs" { 10 } else { 2 }) {
        bad.insert(format!("{:.1?} for {} bytes", slow.0, slow.1.len()), keep("slow", &slow.1).display().to_string());
    }
    assert!(bad.is_empty(), "{name}: {bad:#?}");
}

/// Films, damaged: opened, played, wound, and looked at for pictures. `TORTURE_FILMS=FOLDER` says of which.
#[test]
#[ignore]
fn damaged_films() {
    use crate::media::{Cmd, Prepared};
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let from = std::path::PathBuf::from(std::env::var("TORTURE_FILMS").expect("TORTURE_FILMS"));
    let films: Vec<_> = std::fs::read_dir(from).unwrap().flatten().map(|e| e.path()).collect();
    let gpu = Arc::new(crate::gpu::Gpu::new().unwrap());
    let dir = std::env::temp_dir().join(format!("torture-films-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut opened = (0, 0);
    let mut frames = 0;
    let all: Vec<Vec<u8>> = films.iter().map(|f| std::fs::read(f).unwrap()).collect();
    for (k, f) in films.iter().enumerate() {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let ext = f.extension().unwrap_or_default().to_string_lossy().into_owned();
        let p = dir.join(format!("film.{ext}"));
        let mut n = 0;
        // More than a few bytes at a time, as films are big.
        let mut d = Dice(k as u64 * 7919 + std::process::id() as u64 + 1);
        run(&format!("film-{name}"), &[all[k].clone()], &[], 60, |b| {
            let mut b = b.to_vec();
            if n > 0 {
                for _ in 0..d.below(40) {
                    let i = if d.below(3) == 0 { d.below(b.len().min(3000)) } else { d.below(b.len()) };
                    if let Some(x) = b.get_mut(i) {
                        *x = d.next() as u8;
                    }
                }
            }
            n += 1;
            std::fs::write(&p, &b).unwrap();
            let path = p.to_string_lossy().into_owned();
            let stop = Arc::new(AtomicBool::new(false));
            opened.1 += 1;
            if let Ok(x) = Prepared::new(&path, &gpu, n % 2 == 0, true, stop.clone()) {
                opened.0 += 1;
                if let Ok(m) = x.start(None) {
                    let mut no = 0;
                    for to in [0.0, 1.5, 0.3, 99.0, 0.0] {
                        no += 1;
                        m.send(Cmd::Seek(to, no));
                        let t = Instant::now();
                        while t.elapsed() < Duration::from_millis(60) {
                            if m.shared.frames.lock().unwrap().pop_front().is_some() {
                                frames += 1;
                                m.shared.frames_taken();
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                    for i in m.info.subs.iter().map(|s| s.index).chain([-1]) {
                        m.send(Cmd::Subtitle((i >= 0).then_some(i)));
                    }
                    let t = Instant::now();
                    let subs: Vec<i32> = m.info.subs.iter().map(|s| s.index).collect();
                    drop(m);
                    assert!(t.elapsed() < Duration::from_secs(2), "closing took {:?}", t.elapsed());
                    subs.iter().for_each(|i| drop(crate::subs::extract(&p, *i, &Arc::new(AtomicBool::new(false)))));
                }
            }
            stop.store(true, SeqCst);
            let _ = crate::preview::best_picture(&p, 320, &[0.1, 0.5]);
            let _ = crate::subsync::listen(&p, None, &Arc::new(AtomicBool::new(false)));
            assert!(!gpu.lost(), "the device is lost");
        });
    }
    println!("opened {} of {}, {frames} pictures", opened.0, opened.1);
    let _ = std::fs::remove_dir_all(&dir);
}
