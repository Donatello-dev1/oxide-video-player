//! The controller itself: finding it as soon as it is connected, reading it, and its vibration. What the buttons do is
//! in couch.rs.
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::XboxController::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Btn {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    View,
    Menu,
    Ls,
    Rs,
    Up,
    Down,
    Left,
    Right,
}

pub const ALL: [(Btn, u16); 14] = [
    (Btn::A, 0x1000),
    (Btn::B, 0x2000),
    (Btn::X, 0x4000),
    (Btn::Y, 0x8000),
    (Btn::Lb, 0x0100),
    (Btn::Rb, 0x0200),
    (Btn::View, 0x0020),
    (Btn::Menu, 0x0010),
    (Btn::Ls, 0x0040),
    (Btn::Rs, 0x0080),
    (Btn::Up, 0x0001),
    (Btn::Down, 0x0002),
    (Btn::Left, 0x0004),
    (Btn::Right, 0x0008),
];

/// Sticks from -1 to 1 with up positive, triggers from 0 to 1, without their play around the middle.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Axes {
    pub buttons: u16,
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub lt: f32,
    pub rt: f32,
}

impl Axes {
    pub fn held(&self, b: Btn) -> bool {
        ALL.iter().any(|x| x.0 == b && self.buttons & x.1 != 0)
    }
    /// Something is being pushed, so every frame counts.
    pub fn moving(&self) -> bool {
        self.buttons != 0 || self.left != (0.0, 0.0) || self.right != (0.0, 0.0) || self.lt > 0.0 || self.rt > 0.0
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Info {
    pub name: String,
    /// 0 empty to 3 full; `None` on a cable or when it does not say.
    pub battery: Option<u8>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Event {
    Connected(Info),
    Gone,
    /// The battery is nearly empty.
    Low,
    Pressed(Btn),
}

/// Strength of the heavy and the light motor, and how long.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Buzz(pub f32, pub f32, pub u64);

/// The thread that watches for controllers.
pub struct Link {
    events: Receiver<Event>,
    buzz: Sender<Vec<Buzz>>,
    axes: Arc<Mutex<Axes>>,
    /// The player's window is in front. Otherwise the controller belongs to a game.
    front: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

impl Link {
    /// `wake` is called whenever there is something to react to.
    pub fn start(wake: impl Fn() + Send + 'static) -> Self {
        let (tx, events) = channel();
        let (buzz, orders) = channel();
        let axes: Arc<Mutex<Axes>> = Default::default();
        let (front, stop) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let (a, f, s) = (axes.clone(), front.clone(), stop.clone());
        std::thread::spawn(move || watch(&tx, &orders, &a, &f, &s, &wake));
        Self { events, buzz, axes, front, stop }
    }

    pub fn take(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
    pub fn axes(&self) -> Axes {
        *self.axes.lock().unwrap()
    }
    pub fn set_front(&self, on: bool) {
        self.front.store(on, SeqCst);
    }
    pub fn buzz(&self, b: &[Buzz]) {
        let _ = self.buzz.send(b.to_vec());
    }
}

/// Takes the play out of a stick and keeps full tilt at 1 in every direction.
fn stick(x: i16, y: i16, dead: f32) -> (f32, f32) {
    let (x, y) = (x as f32 / 32767.0, y as f32 / 32767.0);
    let r = (x * x + y * y).sqrt();
    if r <= dead {
        return (0.0, 0.0);
    }
    let k = ((r - dead) / (0.97 - dead)).min(1.0) / r;
    ((x * k).clamp(-1.0, 1.0), (y * k).clamp(-1.0, 1.0))
}

fn axes_of(g: &XINPUT_GAMEPAD) -> Axes {
    let trigger = |v: u8| ((v as f32 - 24.0) / 226.0).clamp(0.0, 1.0);
    Axes { buttons: g.wButtons.0, left: stick(g.sThumbLX, g.sThumbLY, 0.24), right: stick(g.sThumbRX, g.sThumbRY, 0.22), lt: trigger(g.bLeftTrigger), rt: trigger(g.bRightTrigger) }
}

fn read(slot: u32) -> Option<XINPUT_GAMEPAD> {
    let mut s = XINPUT_STATE::default();
    (unsafe { XInputGetState(slot, &mut s) } == 0).then_some(s.Gamepad)
}

fn motors(slot: u32, heavy: f32, light: f32) {
    let v = XINPUT_VIBRATION { wLeftMotorSpeed: (heavy.clamp(0.0, 1.0) * 65535.0) as u16, wRightMotorSpeed: (light.clamp(0.0, 1.0) * 65535.0) as u16 };
    unsafe { XInputSetState(slot, &v) };
}

fn battery(slot: u32) -> Option<u8> {
    let mut b = XINPUT_BATTERY_INFORMATION::default();
    let ok = unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut b) } == 0;
    // Types 2 and 3 are batteries; 1 is a cable.
    (ok && matches!(b.BatteryType.0, 2 | 3)).then_some(b.BatteryLevel.0)
}

/// The model, which the documented functions leave out.
fn name(slot: u32) -> String {
    #[repr(C)]
    #[derive(Default)]
    struct Extended {
        caps: XINPUT_CAPABILITIES,
        vendor: u16,
        product: u16,
        version: u16,
        unused: u16,
        id: u32,
    }
    type Ask = unsafe extern "system" fn(u32, u32, u32, *mut Extended) -> u32;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let mut e = Extended::default();
    let known = unsafe {
        let ask = GetModuleHandleW(windows::core::w!("xinput1_4.dll")).ok().and_then(|m| GetProcAddress(m, windows::core::PCSTR(108 as *const u8)));
        ask.is_some_and(|f| std::mem::transmute::<_, Ask>(f)(1, slot, 0, &mut e) == 0)
    };
    match (e.vendor, e.product) {
        (0x045e, 0x0b12 | 0x0b13) if known => "Xbox Series controller",
        (0x045e, 0x02e3 | 0x0b00 | 0x0b05 | 0x0b22) if known => "Xbox Elite controller",
        (0x045e, 0x02d1 | 0x02dd | 0x02e0 | 0x02ea | 0x02fd | 0x0b20 | 0x0b21) if known => "Xbox One controller",
        _ => "Xbox controller",
    }
    .into()
}

fn watch(tx: &Sender<Event>, orders: &Receiver<Vec<Buzz>>, axes: &Mutex<Axes>, front: &AtomicBool, stop: &AtomicBool, wake: &dyn Fn()) {
    // What every place held last; several controllers may be used in turn.
    let mut known: [Option<Axes>; 4] = [None; 4];
    let mut current = 0usize;
    // Buttons that were down when the window came to the front still belong to the game before.
    let mut armed = false;
    let mut looked: Option<Instant> = None;
    let mut asked = Instant::now();
    let mut warned = false;
    let mut queue: std::collections::VecDeque<Buzz> = Default::default();
    let mut until: Option<Instant> = None;
    while !stop.load(SeqCst) {
        let mut news = false;
        if looked.is_none_or(|t| t.elapsed() > Duration::from_millis(400)) {
            looked = Some(Instant::now());
            for i in 0..4 {
                if known[i].is_none() {
                    if let Some(g) = read(i as u32) {
                        known[i] = Some(axes_of(&g));
                        (current, armed, warned) = (i, false, false);
                        news = true;
                        let _ = tx.send(Event::Connected(Info { name: name(i as u32), battery: battery(i as u32) }));
                    }
                }
            }
        }
        let in_front = front.load(SeqCst);
        armed &= in_front;
        for i in 0..4 {
            let Some(old) = known[i] else { continue };
            let Some(g) = read(i as u32) else {
                known[i] = None;
                news = true;
                if i == current {
                    *axes.lock().unwrap() = Axes::default(); // it may have gone with a trigger held down
                }
                if known.iter().all(|k| k.is_none()) {
                    *axes.lock().unwrap() = Axes::default();
                    (until, armed) = (None, false);
                    let _ = tx.send(Event::Gone);
                }
                continue;
            };
            let now = axes_of(&g);
            known[i] = Some(now);
            if !in_front {
                continue;
            }
            if !armed {
                armed = !now.moving();
                continue;
            }
            for (b, bit) in ALL {
                if now.buttons & bit != 0 && old.buttons & bit == 0 {
                    let _ = tx.send(Event::Pressed(b));
                    current = i;
                }
            }
            if now.moving() && !old.moving() {
                current = i;
            }
            if i == current && (now != old || now.moving()) {
                *axes.lock().unwrap() = now;
                news |= now != old;
            }
        }
        if !armed {
            let mut a = axes.lock().unwrap();
            if a.moving() {
                *a = Axes::default();
                news = true;
            }
        }
        let some = known.iter().any(|k| k.is_some());
        if some && asked.elapsed() > Duration::from_secs(60) {
            asked = Instant::now();
            if battery(current as u32) == Some(0) && !warned {
                warned = true;
                news = true;
                let _ = tx.send(Event::Low);
            }
        }
        // Vibration: one after another, always ending in rest.
        while let Ok(v) = orders.try_recv() {
            queue = v.into();
            until = until.map(|_| Instant::now());
        }
        if until.is_some_and(|t| Instant::now() >= t) || (until.is_none() && !queue.is_empty()) {
            match queue.pop_front().filter(|_| some && in_front) {
                Some(Buzz(heavy, light, ms)) => {
                    motors(current as u32, heavy, light);
                    until = Some(Instant::now() + Duration::from_millis(ms));
                }
                None => {
                    motors(current as u32, 0.0, 0.0);
                    queue.clear();
                    until = None;
                }
            }
        }
        if news {
            wake();
        }
        std::thread::sleep(Duration::from_millis(if !some { 200 } else if in_front { 4 } else { 60 }));
    }
    if until.is_some() {
        motors(current as u32, 0.0, 0.0);
    }
}

/// `--pad SECONDS`: what the player sees of a controller, with a greeting by vibration.
pub fn report(seconds: u64) {
    let l = Link::start(|| {});
    let (began, mut last) = (Instant::now(), Axes::default());
    let mut peak = [0.0f32; 6];
    while began.elapsed() < Duration::from_secs(seconds) {
        while let Some(e) = l.take() {
            println!("{:6.2} s  {e:?}", began.elapsed().as_secs_f32());
            if matches!(e, Event::Connected(_)) {
                l.buzz(&[Buzz(0.35, 0.2, 70), Buzz(0.0, 0.0, 90), Buzz(0.6, 0.45, 130)]);
            }
        }
        let a = l.axes();
        for (p, v) in peak.iter_mut().zip([a.left.0, a.left.1, a.right.0, a.right.1, a.lt, a.rt]) {
            *p = p.max(v.abs());
        }
        last = a;
        std::thread::sleep(Duration::from_millis(4));
    }
    println!("furthest: left stick {:.2} {:.2}, right stick {:.2} {:.2}, triggers {:.2} {:.2}; at the end {last:?}", peak[0], peak[1], peak[2], peak[3], peak[4], peak[5]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticks_rest_in_the_middle_and_reach_the_edge() {
        assert_eq!(stick(0, 0, 0.24), (0.0, 0.0));
        assert_eq!(stick(6000, -4000, 0.24), (0.0, 0.0), "worn sticks do not come back exactly");
        let (x, y) = stick(32767, 0, 0.24);
        assert!((x - 1.0).abs() < 1e-3 && y == 0.0);
        let (x, y) = stick(-23000, 23000, 0.24);
        assert!(x < -0.65 && y > 0.65, "{x} {y}");
        let (x, _) = stick(9000, 0, 0.24);
        assert!(x > 0.0 && x < 0.1, "begins gently: {x}");
    }

    #[test]
    fn every_button_is_told_apart() {
        for (b, bit) in ALL {
            let a = Axes { buttons: bit, ..Default::default() };
            assert_eq!(ALL.iter().filter(|x| a.held(x.0)).map(|x| x.0).collect::<Vec<_>>(), [b]);
            assert!(a.moving());
        }
        let g = XINPUT_GAMEPAD { bLeftTrigger: 10, bRightTrigger: 255, ..Default::default() };
        assert_eq!((axes_of(&g).lt, axes_of(&g).rt), (0.0, 1.0));
    }
}
