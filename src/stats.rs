//! The figures of the Status page: how many different pictures really reach the screen and how evenly, and what that
//! costs the computer. What the computer does is only asked for while somebody looks.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{FILETIME, LUID};

/// So long back the figures reach: for what happens every second, and for what should not happen.
const SHORT: Duration = Duration::from_secs(2);
const LONG: Duration = Duration::from_secs(10);

struct Shot {
    at: Instant,
    /// Milliseconds since the one before.
    ms: f32,
    /// It showed something else than the one before.
    new: bool,
    /// Refreshes of the screen found to have been missed.
    late: u32,
}

#[derive(Default)]
pub struct Meter {
    shots: VecDeque<Shot>,
    last: Option<(Instant, f64)>,
    /// Refreshes the pictures are behind, and for how many pictures already.
    behind: (f64, u32),
    asked: Option<Instant>,
    watch: Option<Watch>,
}

/// What the computer does for the player.
#[derive(Clone, Copy, Default, Debug)]
pub struct Costs {
    /// Percent of the busiest part of the graphics card, as Task Manager counts it, and of its video decoder.
    pub gpu: Option<(f32, f32)>,
    /// Megabytes on the graphics card: of the player, and there in all.
    pub video: Option<(u64, u64)>,
    /// Percent of the whole processor.
    pub cpu: Option<f32>,
    pub memory: u32,
}

impl Meter {
    /// A picture went to the screen. `place`: the moment of the film it shows, or nothing while that stands still.
    pub fn shot(&mut self, at: Instant, place: Option<f64>, hz: f64) {
        let Some(place) = place else {
            self.shots.clear();
            (self.last, self.behind) = (None, (0.0, 0));
            return;
        };
        if let Some((before, old)) = self.last.replace((at, place)) {
            let ms = at.saturating_duration_since(before).as_secs_f32() * 1000.0;
            // Some pictures always wait for their turn. One that comes late is made up for by the next, and nobody sees
            // it; only what stays behind was missed. The rate of a screen is not known exactly, so a little is let go.
            let (gone, held) = self.behind;
            let gone = gone + ms as f64 * hz / 1000.0 - 1.0;
            let gone = if gone > 0.0 { (gone - 0.002).max(0.0) } else { gone.max(-0.3) };
            let held = if gone > 0.7 { held + 1 } else { 0 };
            let late = if held >= 4 { gone.round().max(1.0) } else { 0.0 };
            self.behind = (gone - late, if late > 0.0 { 0 } else { held });
            self.shots.push_back(Shot { at, ms, new: (place - old).abs() > 1e-5, late: late as u32 });
        }
        while self.shots.front().is_some_and(|s| at.saturating_duration_since(s.at) > LONG) {
            self.shots.pop_front();
        }
    }

    /// Different pictures per second, once there are enough to tell.
    pub fn rate(&self) -> Option<f64> {
        let end = self.shots.back()?.at;
        let recent = self.shots.iter().rev().take_while(|s| end.saturating_duration_since(s.at) < SHORT);
        let (n, ms) = recent.fold((0, 0.0), |(n, ms), s| (n + s.new as u32, ms + s.ms as f64));
        (ms > 800.0).then(|| n as f64 / ms * 1000.0)
    }

    /// Refreshes of the screen that passed without the player being ready, in the last seconds.
    pub fn late(&self) -> u32 {
        self.shots.iter().map(|s| s.late).sum()
    }

    /// Milliseconds between the last pictures, the newest at the end.
    pub fn times(&self, n: usize) -> impl Iterator<Item = f32> + '_ {
        self.shots.iter().skip(self.shots.len().saturating_sub(n)).map(|s| s.ms)
    }

    /// The costs as last measured. Asking keeps the measuring going, `leave` ends it.
    pub fn costs(&mut self, card: LUID) -> Costs {
        self.asked = Some(Instant::now());
        let w = self.watch.get_or_insert_with(|| Watch::start(card));
        *w.0.lock().unwrap()
    }

    /// Somebody looked at them just now, so they are to be kept up to date.
    pub fn watched(&self) -> bool {
        self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    pub fn leave(&mut self) {
        if self.watch.is_some() && !self.watched() {
            (self.asked, self.watch) = (None, None);
        }
    }
}

/// Measures once a second on a thread of its own, for as long as this is held.
struct Watch(Arc<Mutex<Costs>>);

impl Watch {
    fn start(card: LUID) -> Self {
        let all: Arc<Mutex<Costs>> = Default::default();
        let to = Arc::downgrade(&all);
        std::thread::spawn(move || unsafe {
            use windows::Win32::System::Threading::*;
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            let engines = Engines::open(card);
            let memory = card_memory(card);
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            let mut before = (Instant::now(), busy());
            loop {
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_millis(100));
                    if to.strong_count() == 0 {
                        return;
                    }
                }
                let now = (Instant::now(), busy());
                let cpu = (now.1 - before.1) / (now.0 - before.0).as_secs_f64().max(0.001) / cores * 100.0;
                before = now;
                let c = Costs { gpu: engines.as_ref().and_then(|e| e.read()), video: memory.as_ref().and_then(|m| m()), cpu: Some(cpu as f32), memory: crate::mem::private_set() };
                let Some(to) = to.upgrade() else { return };
                *to.lock().unwrap() = c;
            }
        });
        Self(all)
    }
}

/// Seconds of the processor the player has used.
fn busy() -> f64 {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut t = [FILETIME::default(); 4];
    let [a, b, c, d] = &mut t;
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), a, b, c, d) };
    let secs = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
    if ok.is_ok() { secs(&t[2]) + secs(&t[3]) } else { 0.0 }
}

/// Asks how much of a card's memory the player uses, and how much there is.
fn card_memory(card: LUID) -> Option<impl Fn() -> Option<(u64, u64)>> {
    use windows::Win32::Graphics::Dxgi::*;
    unsafe {
        let f: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
        let a: IDXGIAdapter3 = f.EnumAdapterByLuid(card).ok()?;
        let all = a.GetDesc().ok()?.DedicatedVideoMemory as u64 >> 20;
        Some(move || {
            let mut m = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut m).ok()?;
            Some((m.CurrentUsage >> 20, all))
        })
    }
}

/// The counters of Windows for the parts of a graphics card.
struct Engines {
    query: windows::Win32::System::Performance::PDH_HQUERY,
    counter: windows::Win32::System::Performance::PDH_HCOUNTER,
    card: String,
}

impl Drop for Engines {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::Performance::PdhCloseQuery(self.query) };
    }
}

impl Engines {
    fn open(card: LUID) -> Option<Self> {
        use windows::Win32::System::Performance::*;
        let mut e = Self { query: Default::default(), counter: Default::default(), card: format!("luid_0x{:08x}_0x{:08x}_", card.HighPart, card.LowPart) };
        unsafe {
            if PdhOpenQueryW(None, 0, &mut e.query) != 0 {
                std::mem::forget(e);
                return None;
            }
            if PdhAddEnglishCounterW(e.query, windows::core::w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut e.counter) != 0 {
                return None;
            }
            PdhCollectQueryData(e.query);
        }
        Some(e)
    }

    fn read(&self) -> Option<(f32, f32)> {
        use windows::Win32::System::Performance::*;
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut n) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut n, None);
            if size == 0 {
                return None;
            }
            // Numbers first, their names behind them in the same place.
            let mut room = vec![0u64; size as usize / 8 + 1];
            let items = room.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut n, Some(items)) != 0 {
                return None;
            }
            let all = std::slice::from_raw_parts(items, n as usize);
            Some(sum(all.iter().filter(|i| i.FmtValue.CStatus <= 1).filter_map(|i| Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue))), &self.card))
        }
    }
}

/// Every program has its share of every part. The busiest part is the load; the decoder is told apart.
fn sum(all: impl Iterator<Item = (String, f64)>, card: &str) -> (f32, f32) {
    let mut parts = std::collections::HashMap::<String, f64>::new();
    for (name, v) in all {
        let name = name.to_lowercase();
        if let Some((_, part)) = name.split_once(card) {
            *parts.entry(part.to_string()).or_default() += v;
        }
    }
    let most = |f: &dyn Fn(&str) -> bool| parts.iter().filter(|p| f(p.0)).map(|p| *p.1).fold(0.0, f64::max).min(100.0) as f32;
    (most(&|_| true), most(&|n| n.contains("decode")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_pictures_and_late_ones_are_counted() {
        let (mut m, t) = (Meter::default(), Instant::now());
        // A film of 24 on a screen of 144: every sixth refresh something new.
        let at = |i: u32| t + Duration::from_secs_f64(i as f64 / 144.0);
        (0..100).for_each(|i| m.shot(at(i), Some((i / 6) as f64 / 24.0), 144.0));
        assert_eq!(m.rate(), None, "too early to tell");
        (100..720).for_each(|i| m.shot(at(i), Some((i / 6) as f64 / 24.0), 144.0));
        assert!((m.rate().unwrap() - 24.0).abs() < 0.6, "{:?}", m.rate());
        assert_eq!(m.late(), 0);
        // Two refreshes are missed, then everything is new.
        (723..1200).for_each(|i| m.shot(at(i), Some(i as f64 / 144.0), 144.0));
        assert!((m.rate().unwrap() - 144.0).abs() < 0.6);
        assert_eq!((m.late(), m.times(50).count()), (3, 50));
        m.shot(at(1300), None, 144.0);
        assert_eq!((m.rate(), m.late()), (None, 0), "a pause is not late");
        m.shot(at(9000), Some(1.0), 144.0);
        assert_eq!(m.late(), 0);
    }

    #[test]
    fn what_is_made_up_for_is_not_late() {
        // Uneven by most of a refresh, and the screen a little slower than it says.
        let (mut m, t) = (Meter::default(), Instant::now());
        for i in 0..1600 {
            let when = i as f64 / 164.85 + if i % 7 == 0 { 0.8 / 165.0 } else { 0.0 };
            m.shot(t + Duration::from_secs_f64(when), Some(when), 165.0);
        }
        assert_eq!(m.late(), 0);
    }

    #[test]
    fn the_busiest_part_of_the_right_card() {
        let l = [("pid_1_luid_0x00000000_0x0000AB12_phys_0_eng_0_engtype_3D", 20.0), ("pid_2_luid_0x00000000_0x0000AB12_phys_0_eng_0_engtype_3D", 15.0), ("pid_1_luid_0x00000000_0x0000AB12_phys_0_eng_4_engtype_VideoDecode", 7.0), ("pid_1_luid_0x00000000_0x00000007_phys_0_eng_0_engtype_3D", 90.0)];
        assert_eq!(sum(l.iter().map(|x| (x.0.to_string(), x.1)), "luid_0x00000000_0x0000ab12_"), (35.0, 7.0));
    }

    #[test]
    fn the_computer_can_be_measured() {
        assert!(busy() > 0.0);
    }
}
