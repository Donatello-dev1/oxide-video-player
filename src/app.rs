//! Window, input and drawing.
use crate::hotkeys::{self, Cmd, Combo};
use crate::draw::{Painter, Screen, SubtitleText};
use crate::gpu::{Gpu, Tex};
use crate::history::History;
use crate::home::Home;
use crate::instance::{Listener, Wake};
use crate::load::{Change, Load, Work};
use crate::media::VideoFrame;
use crate::pipeline::Pipeline;
use crate::player::{clock_text, Player, MEDIA_EXT};
use crate::selftest::save_png;
use crate::settings::{AnimeSize, FrameGen, Settings, Upscaler};
use crate::tray::{self, Tray};
use crate::subui::SubtitleUi;
use crate::ui;
use anyhow::Result;
use egui::{Key, Modifiers, ViewportId};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::System::Power::*;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Fullscreen, Window, WindowId};

/// Things the interface asks the application to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    OpenFile,
    OpenFolder,
    OpenDisc,
    AddFolders,
    SnapshotFolder,
    /// The folder with history, pictures and settings.
    ShowData,
    /// A picture file for the title whose picture is being chosen.
    PickPicture,
    /// The picture on screen becomes that of the series.
    KeepAsPicture,
    OpenSubtitle,
    SaveSubtitle,
    SavePlaylist,
    Fullscreen,
    /// A small window above all others, and back.
    Mini,
    /// The small window is being moved or resized by the mouse.
    DragWindow,
    ResizeWindow,
    /// Make the player known to Windows and open its page for that.
    Register,
    /// For tests.
    Maximize(bool),
    Snapshot,
    /// Rebuild everything on the graphics device, as after a driver restart.
    ResetGraphics,
    Quit,
}

pub struct UiState {
    /// The figures of the Status page.
    pub meter: crate::stats::Meter,
    pub tech_open: bool,
    pub tab: usize,
    pub playlist_open: bool,
    /// How files are written in the playlist.
    pub names: std::collections::HashMap<String, crate::episodes::Name>,
    pub info_open: bool,
    pub about_open: bool,
    pub update: crate::update::Update,
    /// The user's own player, not a test.
    pub real: bool,
    pub url: Option<String>,
    pub split: f32,
    pub fullscreen: bool,
    /// Shown as a small window above all others.
    pub mini: bool,
    /// The setting of that name, for the subtitle panel.
    pub sub_effects: bool,
    pub last_move: Instant,
    /// Last sign of life from mouse or keyboard.
    pub touched: Instant,
    pub paused_at: Option<Instant>,
    pub scrub: Option<f64>,
    pub actions: Vec<Action>,
    pub menu_open: bool,
    /// When the picture was last clicked to pause or play, for the sign in its middle.
    pub toggled: Option<Instant>,
    pub fg_paused: bool,
    pub upscale_paused: bool,
    /// Give the replaced upscaler another chance.
    pub retry: bool,
    pub episodes_open: bool,
    pub home: Home,
    pub subs: SubtitleUi,
    pub thumbs: Option<crate::preview::Thumbs>,
    pub pad: crate::couch::Couch,
    pub prefs: crate::prefs::Prefs,
    /// The strip for cutting out a clip, and the work on one.
    pub clip: Option<crate::clipui::Clip>,
    pub clip_job: Option<crate::clip::Job>,
    pub sleep: crate::sleep::Sleep,
    pub online: crate::online::Online,
    pub extras: crate::extras::Extras,
    /// The series whose picture settings are in use.
    pub picture_of: Option<String>,
    /// What the screen can show, once it was asked.
    pub light: Option<crate::light::Light>,
    /// An HDR film is on, and shown as such.
    pub hdr: (bool, bool),
    /// The picture that was clicked on its way to becoming the film.
    pub flight: Option<crate::ui::Flight>,
    /// Room in the bar that no button needs.
    pub free: egui::Rect,
    /// Where the mouse was, to tell a real movement from a window that moved under it.
    cursor: (f64, f64),
}

struct View {
    window: Arc<Window>,
    screen: Screen,
    egui: egui::Context,
    input: egui_winit::State,
    painter: Painter,
    subs: SubtitleText,
}

pub struct Probe {
    pub after: f64,
    pub png: String,
    /// Timed commands for tests, such as "2:seek=15,4:pause".
    pub script: Vec<(f64, String)>,
    /// Mouse events made by the script, fed to the interface one per frame.
    pub mouse: std::collections::VecDeque<egui::Event>,
    /// State of the random numbers while buttons are pushed at random, 0 when not.
    pub fuzz: u64,
    /// One push in so many frames.
    pub pace: u64,
}

/// `drag=X:Y:DX:DY` presses at a point, moves and releases; without a distance it is a click.
fn mouse_events(v: &str) -> Vec<egui::Event> {
    let n: Vec<f32> = v.split(':').filter_map(|x| x.parse().ok()).collect();
    let [x, y, dx, dy] = std::array::from_fn(|i| n.get(i).copied().unwrap_or(0.0));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let (from, way) = (egui::pos2(x, y), egui::vec2(dx, dy));
    let mut e = vec![egui::Event::PointerMoved(from), button(from, true)];
    if way != egui::Vec2::ZERO {
        e.extend((1..=20).map(|i| egui::Event::PointerMoved(from + way * i as f32 / 20.0)));
    }
    e.push(button(from + way, false));
    e
}

/// Everything that lives on the graphics device. Loading the driver takes most of the startup time, so this is
/// built on its own thread while the window and sound are set up.
struct Graphics {
    gpu: Arc<Gpu>,
    pipe: Pipeline,
    painter: Painter,
}
// D3D11 objects are free-threaded, and the struct is handed over whole before anything uses it.
unsafe impl Send for Graphics {}

impl Graphics {
    fn new() -> Result<Self> {
        let gpu = Arc::new(Gpu::new()?);
        crate::mem::note("graphics device");
        let pipe = Pipeline::new(gpu.clone())?;
        crate::mem::note("picture pipeline");
        let painter = Painter::new(&gpu)?;
        crate::mem::note("painter");
        Ok(Self { pipe, painter, gpu })
    }
}

/// Waits for the window, then runs the player.
struct Starter {
    graphics: Option<std::thread::JoinHandle<Result<Graphics>>>,
    setup: Option<Setup>,
    app: Option<App>,
    listener: Listener,
    wake: EventLoopProxy<Wake>,
}

pub struct Setup {
    pub files: Vec<String>,
    /// Where the watch history lives, if anywhere.
    pub history: Option<std::path::PathBuf>,
    pub settings: Option<Settings>,
    pub probe: Option<Probe>,
    pub tab: Option<usize>,
    pub seek: Option<f64>,
}

pub struct App {
    gpu: Arc<Gpu>,
    pipe: Pipeline,
    player: Player,
    settings: Settings,
    saved: (Settings, Instant),
    ui: UiState,
    view: Option<View>,
    media_key: usize,
    media_path: Option<String>,
    saving: Vec<std::thread::JoinHandle<()>>,
    last: Option<(Tex, Tex)>,
    awake: bool,
    hidden: bool,
    redraw_until: Instant,
    persist: bool,
    probe: Option<Probe>,
    began: Instant,
    frame_times: Vec<f32>,
    /// For tests: the refresh in which each different picture reached the screen, and its place in the film.
    shown: Vec<(u32, f64)>,
    sent: Vec<(u32, f64)>,
    showing: f64,
    last_present: Instant,
    load: Load,
    /// The upscaler last seen in the settings, to notice a new choice.
    chosen: Option<(Upscaler, AnimeSize)>,
    /// When to give unused memory back, and whether all that is not needed now may go too.
    calm: Option<(Instant, bool)>,
    /// What was seen last, to notice a pause, a new film or the start page.
    was: (usize, bool),
    used: (Upscaler, FrameGen),
    /// The driver's own scaler or motion search was used on this device, and when a new device would give its memory back.
    heavy: bool,
    fresh: bool,
    /// Files dropped on the window together, which Windows tells of one by one.
    dropped: Vec<String>,
    listener: Listener,
    /// Held for its icon, which goes away with it.
    _tray: Option<Tray>,
    /// Closed by the user but kept loaded.
    resident: bool,
    /// Losses of the graphics device with the driver's scaler in use, and with its motion engine.
    scaler: Suspect,
    motion: Suspect,
    signs: crate::signs::Signs,
    /// Asks what the screen can show, now and then.
    light_task: Option<std::sync::mpsc::Receiver<crate::light::Light>>,
    light_seen: Instant,
    /// For tests on screens without HDR: nits of the screen and of white.
    light_forced: Option<(f32, f32)>,
    /// It was said once that HDR is off in Windows.
    light_told: bool,
    /// How the window lay before it became small: maximised, place, size.
    before_mini: Option<(bool, winit::dpi::PhysicalPosition<i32>, winit::dpi::PhysicalSize<u32>)>,
    /// Paused because the window was minimised.
    paused_hidden: bool,
    /// Nothing was playing since the last film.
    idle: bool,
    started: Instant,
    /// Startup milestones in milliseconds, printed by --probe.
    marks: Vec<(&'static str, u128)>,
    faults: Faults,
}

/// Something of the graphics driver's own that was in use when the device was lost.
#[derive(Default)]
struct Suspect {
    last: Option<Instant>,
    /// It is left alone from now on.
    blocked: bool,
}

impl Suspect {
    /// Once may be a driver update. Twice in a row is the thing itself.
    fn note(&mut self, now: Instant) {
        self.blocked |= self.last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(30));
        self.last = Some(now);
    }
}

#[derive(Default)]
struct Faults {
    /// Frames in a row in which something failed, and when setting up anew was last tried.
    row: u32,
    renewed: Option<Instant>,
    /// How often in this run, as what does not help is tried less and less.
    tries: u32,
    said: Option<Instant>,
    /// For tests: frames whose picture, or whose whole drawing, is made to fail, or that have nothing to be drawn on.
    pretend: (u32, u32, u32),
}

/// So many failed frames in a row are more than a hiccup.
const FAULTS: u32 = 5;

impl Faults {
    /// Something could not be drawn. Returns whether to tell the user, which happens now and then only.
    fn note(&mut self, now: Instant) -> bool {
        self.row += 1;
        let say = self.said.is_none_or(|t| now.duration_since(t) > Duration::from_secs(10));
        if say {
            self.said = Some(now);
        }
        say
    }

    /// Everything on the graphics card should be set up anew now. Not again and again, as each time takes a moment.
    fn renew(&mut self, now: Instant) -> bool {
        let yes = self.row >= FAULTS && self.renewed.is_none_or(|t| now.duration_since(t) > Duration::from_secs(20 << self.tries.min(8)));
        if yes {
            (self.row, self.renewed, self.tries) = (0, Some(now), self.tries + 1);
        }
        yes
    }
}

/// Time since Windows created this process, which includes loading the DLLs.
fn process_age() -> Duration {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::{SystemInformation::GetSystemTimePreciseAsFileTime, Threading::*};
    let n = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    let (mut born, mut a, mut b, mut c) = Default::default();
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut born, &mut a, &mut b, &mut c).is_err() {
            return Duration::ZERO;
        }
        Duration::from_nanos(n(GetSystemTimePreciseAsFileTime()).saturating_sub(n(born)) * 100)
    }
}

pub fn run(setup: Setup) -> Result<()> {
    let graphics = std::thread::spawn(Graphics::new);
    if !setup.files.is_empty() {
        crate::media::preload();
    }
    let events = EventLoop::<Wake>::with_user_event().build()?;
    let proxy = events.create_proxy();
    let wake = proxy.clone();
    let listener = if setup.settings.is_none() { Listener::start(move |w| drop(proxy.send_event(w))) } else { Listener::default() };
    let mut s = Starter { graphics: Some(graphics), setup: Some(setup), app: None, listener, wake };
    events.run_app(&mut s)?;
    if let Some(mut app) = s.app {
        if let Some(j) = app.ui.clip_job.take() {
            j.abandon();
        }
        app.ui.extras.end();
        app.player.stop();
        app.keep_picture();
        app.player.history.end();
        app.saving.drain(..).for_each(|t| drop(t.join()));
        if app.persist {
            app.save_settings();
        }
    }
    Ok(())
}

impl Starter {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<App> {
        let setup = self.setup.take().expect("started once");
        let t0 = Instant::now().checked_sub(process_age()).unwrap_or_else(Instant::now);
        let mut marks = vec![];
        let mut mark = |n: &'static str| {
            crate::mem::note(n);
            marks.push((n, t0.elapsed().as_millis()))
        };
        mark("main");
        let persist = setup.settings.is_none();
        let mut settings = setup.settings.unwrap_or_else(Settings::load);
        settings.follow_start();
        let window = create_window(el, &settings, persist)?;
        mark("window");
        let device = settings.audio_device.clone();
        let audio = Player::open_audio(device.as_deref());
        let (egui, input) = interface(&window);
        mark("audio and interface");
        let g = self.graphics.take().expect("started once").join().map_err(|_| anyhow::anyhow!("graphics setup failed"))??;
        mark("graphics");
        let view = View::new(&g.gpu, g.painter, window, egui, input)?;
        let now = Instant::now();
        let settings_effects = settings.sub_effects;
        let mut app = App {
            started: t0,
            marks,
            pipe: g.pipe,
            player: {
                crate::library::load_own(setup.history.clone());
                Player::new(g.gpu.clone(), audio, device, History::load(setup.history))
            },
            gpu: g.gpu,
            saved: (settings.clone(), now),
            settings,
            ui: UiState {
                meter: Default::default(),
                tech_open: setup.tab.is_some(),
                tab: setup.tab.unwrap_or(0),
                playlist_open: false,
                names: Default::default(),
                info_open: false,
                about_open: false,
                url: None,
                split: 0.0,
                fullscreen: false,
                mini: false,
                sub_effects: settings_effects,
                last_move: now,
                touched: now,
                paused_at: None,
                scrub: None,
                actions: vec![],
                menu_open: false,
                toggled: None,
                fg_paused: false,
                upscale_paused: false,
                retry: false,
                episodes_open: false,
                home: Home::default(),
                update: Default::default(),
                real: persist,
                subs: SubtitleUi::default(),
                thumbs: None,
                pad: Default::default(),
                prefs: Default::default(),
                clip: None,
                clip_job: None,
                sleep: Default::default(),
                online: Default::default(),
                extras: Default::default(),
                picture_of: None,
                light: None,
                hdr: (false, false),
                free: egui::Rect::NOTHING,
                flight: None,
                cursor: (0.0, 0.0),
            },
            view: Some(view),
            media_key: 0,
            media_path: None,
            saving: vec![],
            last: None,
            awake: false,
            hidden: false,
            redraw_until: now + Duration::from_millis(100),
            persist,
            probe: setup.probe,
            began: now,
            frame_times: vec![],
            shown: vec![],
            sent: vec![],
            showing: 0.0,
            last_present: now,
            load: Load::new(),
            chosen: None,
            dropped: vec![],
            calm: None,
            was: (0, false),
            used: (Upscaler::Off, FrameGen::Off),
            heavy: false,
            fresh: false,
            listener: self.listener.clone(),
            _tray: None,
            resident: false,
            scaler: Suspect::default(),
            motion: Suspect::default(),
            signs: crate::signs::Signs::new(),
            light_task: None,
            light_seen: now,
            light_forced: None,
            light_told: false,
            before_mini: None,
            paused_hidden: false,
            idle: true,
            faults: Faults::default(),
        };
        if app.settings.sub_delay != 0.0 || app.settings.sub_size != 1.0 {
            // These used to apply to everything; now each series has its own.
            let last = app.player.history.seen().first().map(|s| s.path.clone());
            app.player.subs.adopt(last.as_deref(), app.settings.sub_delay, app.settings.sub_size);
            (app.settings.sub_delay, app.settings.sub_size) = (0.0, 1.0);
        }
        if !setup.files.is_empty() {
            app.player.open_files(setup.files, &app.settings);
            if let Some(t) = setup.seek {
                app.player.seek(t);
            }
        }
        // Draw at once instead of waiting for Windows to ask.
        app.frame(el)?;
        if let Some(v) = &app.view {
            transitions(&v.window, true);
        }
        Ok(app)
    }
}

impl ApplicationHandler<Wake> for Starter {
    fn user_event(&mut self, el: &ActiveEventLoop, w: Wake) {
        match (w, &mut self.app) {
            (Wake::Show(files), Some(a)) if a.resident => a.wake(files, el),
            (Wake::Show(files), Some(a)) => {
                a.come_forward();
                if !files.is_empty() {
                    a.player.open_files(files, &a.settings);
                }
            }

            _ => el.exit(),
        }
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.app.is_some() || self.setup.is_none() {
            return;
        }
        match self.start(el) {
            Ok(mut a) => {
                if a.persist {
                    let wake = self.wake.clone();
                    a._tray = Tray::new(move |w| drop(wake.send_event(w)));
                    crate::signs::tidy();
                }
                self.app = Some(a);
            }
            Err(e) => {
                rfd::MessageDialog::new().set_title(crate::name::NAME).set_description(format!("Could not start: {e:#}")).show();
                el.exit();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        if let Some(a) = &mut self.app {
            a.window_event(el, e);
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(a) = &mut self.app {
            a.about_to_wait(el);
        }
    }
}

impl App {
    fn window_event(&mut self, el: &ActiveEventLoop, e: WindowEvent) {
        let Some(v) = self.view.as_mut() else { return };
        if matches!(e, WindowEvent::CursorMoved { .. } | WindowEvent::MouseInput { .. }) {
            self.ui.last_move = Instant::now();
        }
        if matches!(e, WindowEvent::CursorMoved { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } | WindowEvent::KeyboardInput { .. }) {
            self.ui.touched = Instant::now();
        }
        match &e {
            WindowEvent::CursorMoved { position: p, .. } => {
                let old = std::mem::replace(&mut self.ui.cursor, (p.x, p.y));
                if (old.0 - p.x).abs() + (old.1 - p.y).abs() > 3.0 {
                    self.ui.pad.yield_to_mouse();
                }
            }
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => self.ui.pad.yield_to_mouse(),
            WindowEvent::KeyboardInput { .. } => self.ui.pad.yield_to_keys(),
            // In the background the controller belongs to whatever is in front.
            WindowEvent::Focused(on) => self.ui.pad.set_front(*on),
            _ => {}
        }
        let r = v.input.on_window_event(&v.window, &e);
        // egui-winit also reports "repaint" for the redraw itself, which would keep an idle window drawing forever.
        if r.repaint && !matches!(e, WindowEvent::RedrawRequested) {
            self.redraw_until = self.redraw_until.max(Instant::now() + Duration::from_millis(60));
        }
        match e {
            WindowEvent::CloseRequested => self.close(el),
            WindowEvent::Moved(_) => self.note_window(),
            WindowEvent::Resized(s) => {
                self.hidden = s.width == 0 || s.height == 0;
                if self.hidden {
                    self.ui.home.leave();
                    if self.settings.pause_minimized && self.player.playing() && !self.resident {
                        (self.player.paused, self.paused_hidden) = (true, true);
                    }
                } else if std::mem::take(&mut self.paused_hidden) {
                    self.player.paused = false;
                }
                if let Err(e) = v.screen.resize(&self.gpu, (s.width, s.height)) {
                    eprintln!("resize: {e}");
                }
                v.window.request_redraw();
                self.note_window();
            }
            WindowEvent::DroppedFile(p) => {
                self.dropped.push(p.to_string_lossy().into_owned());
            }
            WindowEvent::RedrawRequested if self.resident => {}
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.frame(el) {
                    eprintln!("draw: {e:#}");
                    if self.gpu.lost() {
                        self.recover(el);
                        return;
                    }
                    if self.faults.note(Instant::now()) {
                        self.player.say(format!("Drawing error: {e}"));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if self.faults.renew(Instant::now()) {
                    eprintln!("drawing keeps failing, setting up anew");
                    self.new_device(el);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.resident {
            el.set_control_flow(ControlFlow::Wait);
            return;
        }
        self.give_back(el);
        if !self.dropped.is_empty() {
            let mut all = std::mem::take(&mut self.dropped);
            all.sort_by_key(|f| f.to_lowercase());
            self.player.open_files(all, &self.settings);
            self.redraw_until = self.redraw_until.max(Instant::now() + Duration::from_millis(100));
        }
        if self.ui.sleep.step(&mut self.player, &self.settings) {
            if self.persist {
                self.save_settings();
                crate::sleep::computer();
            } else {
                println!("the computer would sleep now");
            }
        }
        let Some(v) = &self.view else { return };
        let active = self.player.opening.is_some()
            || (self.player.media.is_some() && (!self.player.paused || self.player.buffering))
            || Instant::now() < self.redraw_until
            || self.player.message.as_ref().is_some_and(|m| m.1.elapsed() < Duration::from_secs(3))
            || self.ui.home.busy()
            || self.ui.update.ready()
            || ui::title_moving(&self.player, &self.settings, &self.ui)
            || self.player.subs.busy()
            || self.ui.sleep.close()
            || self.ui.clip_job.is_some()
            || self.ui.online.busy()
            || self.ui.extras.busy()
            || self.ui.pad.busy()
            || self.probe.is_some();
        if self.hidden {
            // Minimised: keep the clock and sound going without drawing.
            let _ = self.player.update(&self.settings, 60.0, 1);
            self.keep_awake();
            el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(30)));
        } else if active {
            v.window.request_redraw();
            el.set_control_flow(ControlFlow::Poll);
        } else {
            if self.ui.meter.watched() && self.last_present.elapsed() > Duration::from_secs(1) {
                v.window.request_redraw(); // the figures of the computer go on in a pause
            }
            el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500)));
        }
    }
}

/// Opens the window the way it was left; the first time it fills the screen.
fn create_window(el: &ActiveEventLoop, s: &Settings, real: bool) -> Result<Arc<Window>> {
    // A place on a screen that is no longer connected would be out of reach.
    let place = s.window.filter(|w| {
        el.available_monitors().any(|m| {
            let (p, z) = (m.position(), m.size());
            let (x, y) = (w.0 + w.2 as i32 / 2, w.1 + 20);
            x >= p.x && x < p.x + z.width as i32 && y >= p.y && y < p.y + z.height as i32
        })
    });
    let window = el.create_window(
        Window::default_attributes()
            .with_visible(false)
            .with_theme(Some(winit::window::Theme::Dark))
            .with_title(crate::name::NAME)
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(640.0, 400.0)),
    )?;
    if let Some((x, y, w, h)) = place {
        window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(w, h));
    }
    // Show it straight away in the interface colour; the graphics device needs a moment longer.
    if let RawWindowHandle::Win32(h) = window.window_handle()?.as_raw() {
        use windows::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};
        let hwnd = HWND(h.hwnd.get() as _);
        transitions(&window, false);
        unsafe {
            for (kind, size) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                if let Some(i) = tray::icon(GetSystemMetrics(size)) {
                    SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(i.0 as isize)));
                }
            }
            SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, CreateSolidBrush(COLORREF(0x001c1918)).0 as isize);
            if s.maximized.unwrap_or(real) {
                window.set_maximized(true);
            }
            window.set_visible(true);
            let _ = UpdateWindow(hwnd);
        }
    }
    Ok(Arc::new(window))
}

/// Windows fades new windows in over about a fifth of a second. Switched off while opening.
fn transitions(window: &Window, on: bool) {
    use windows::Win32::{Foundation::HWND, Graphics::Dwm::*};
    let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) else { return };
    let off = !on as i32;
    let _ = unsafe { DwmSetWindowAttribute(HWND(h.hwnd.get() as _), DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const i32 as _, 4) };
}

fn interface(window: &Window) -> (egui::Context, egui_winit::State) {
    let egui = egui::Context::default();
    crate::look::install(&egui);
    let input = egui_winit::State::new(egui.clone(), ViewportId::ROOT, window, Some(window.scale_factor() as f32), None, Some(16384));
    (egui, input)
}

impl View {
    fn new(gpu: &Gpu, painter: Painter, window: Arc<Window>, egui: egui::Context, input: egui_winit::State) -> Result<Self> {
        let RawWindowHandle::Win32(h) = window.window_handle()?.as_raw() else { anyhow::bail!("not a Win32 window") };
        let s = window.inner_size();
        Ok(Self { screen: Screen::new(gpu, h.hwnd.get(), (s.width, s.height))?, painter, subs: SubtitleText::new()?, window, egui, input })
    }
}

/// Refreshes of the screen in a second. Windows says 0 or 1 where it does not know, as for virtual screens and remote ones.
fn refresh_rate(said: Option<u32>) -> f64 {
    said.filter(|r| *r >= 20_000).map_or(60.0, |r| r as f64 / 1000.0)
}

/// A rectangle in window pixels: left, top, width, height.
pub type Area = (f32, f32, f32, f32);

/// Largest rectangle of this shape that fits, centred.
pub fn fit(area: Area, aspect: f32) -> Area {
    let (mut w, mut h) = (area.2, area.2 / aspect);
    if h > area.3 {
        (w, h) = (area.3 * aspect, area.3);
    }
    let (w, h) = (w.round().max(16.0), h.round().max(16.0));
    (area.0 + ((area.2 - w) / 2.0).round(), area.1 + ((area.3 - h) / 2.0).round(), w, h)
}

impl App {
    /// Remembers how the window lies, for the next start.
    fn note_window(&mut self) {
        let Some(v) = &self.view else { return };
        let w = &v.window;
        if self.hidden || self.resident || self.ui.mini || self.ui.fullscreen || w.fullscreen().is_some() || w.is_minimized() == Some(true) {
            return;
        }
        self.settings.maximized = Some(w.is_maximized());
        if !w.is_maximized() {
            if let Ok(p) = w.outer_position() {
                let z = w.inner_size();
                self.settings.window = Some((p.x, p.y, z.width, z.height));
            }
        }
    }

    /// The window's close button.
    fn close(&mut self, el: &ActiveEventLoop) {
        if !(self.persist && self.settings.keep_ready) {
            el.exit();
            return;
        }
        let Some(v) = &self.view else { return };
        let window = v.window.clone();
        self.small(false);
        // Leaving full screen shows the window again, so it has to come before hiding.
        if std::mem::take(&mut self.ui.fullscreen) {
            window.set_fullscreen(None);
        }
        window.set_visible(false);
        self.ui.extras.end();
        self.player.stop();
        self.keep_picture();
        self.player.close_audio();
        self.player.message = None;
        self.pipe.reset();
        self.last = None;
        // Unseen, it needs no pictures the size of the screen.
        if let Some(v) = self.view.as_mut() {
            v.subs.release();
            let _ = v.screen.set_hdr(&self.gpu, None);
            let _ = v.screen.resize(&self.gpu, (8, 8));
        }
        self.media_key = 0;
        window.set_title(crate::name::NAME);
        self.player.history.end();
        self.save_settings();
        self.awake = false;
        self.resident = true;
        crate::signs::tidy(); // it may stay for weeks
        self.ui.thumbs = None;
        self.ui.home.leave();
        unsafe {
            use windows::Win32::System::Threading::*;
            SetThreadExecutionState(ES_CONTINUOUS);
            self.gpu.ctx.ClearState();
            self.gpu.ctx.Flush();
            // Hand memory back until it is needed again.
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
        if !self.listener.wait() {
            el.exit(); // another player is already waiting
        }
    }

    /// The tray icon was clicked while the window is open, perhaps behind others or minimised.
    fn come_forward(&self) {
        if let Some(v) = &self.view {
            v.window.set_minimized(false);
            v.window.focus_window();
        }
    }

    /// Reappears after `close`, for a new launch.
    fn wake(&mut self, files: Vec<String>, el: &ActiveEventLoop) {
        self.resident = false;
        self.listener.stop_waiting();
        let Some(window) = self.view.as_ref().map(|v| v.window.clone()) else { return };
        self.ui.last_move = Instant::now();
        self.redraw_until = Instant::now() + Duration::from_millis(300);
        if self.gpu.lost() {
            self.recover(el);
        }
        if let Some(v) = self.view.as_mut() {
            let z = window.inner_size();
            if let Err(e) = v.screen.resize(&self.gpu, (z.width, z.height)) {
                eprintln!("resize: {e}");
            }
        }
        // Draw while still hidden, so the window appears complete.
        self.hidden = false;
        if let Err(e) = self.frame(el) {
            eprintln!("draw: {e:#}");
        }
        transitions(&window, false);
        window.set_minimized(false);
        window.set_visible(true);
        window.focus_window();
        transitions(&window, true);
        self.player.reopen_audio(self.settings.audio_device.as_deref());
        if !files.is_empty() {
            self.player.open_files(files, &self.settings);
        }
        window.request_redraw();
    }

    /// Draws one frame: playback state, interface layout, video, subtitles, interface.
    fn frame(&mut self, el: &ActiveEventLoop) -> Result<()> {
        if self.hidden {
            return Ok(());
        }
        let Some(mut v) = self.view.take() else { return Ok(()) };
        let r = self.draw(&mut v, el);
        let window = v.window.clone();
        self.view = Some(v);
        r?;
        for a in std::mem::take(&mut self.ui.actions) {
            self.act(a, &window, el);
        }
        Ok(())
    }

    fn draw(&mut self, v: &mut View, el: &ActiveEventLoop) -> Result<()> {
        let hz = refresh_rate(v.window.current_monitor().and_then(|m| m.refresh_rate_millihertz()));
        self.run_script();
        self.fuzz();
        // The start page may have looked for a picture before it was written.
        let before = self.saving.len();
        self.saving.retain(|t| !t.is_finished());
        if self.saving.len() < before {
            self.ui.home.forget_pictures();
        }
        if before > 0 {
            self.redraw_until = self.redraw_until.max(Instant::now() + Duration::from_millis(100));
        }
        // Between two episodes the settings stay, as the picture does.
        if self.player.media.is_some() || self.player.opening.is_none() {
            let key = self.player.media.as_ref().and_then(|_| self.player.subs.picture_key());
            self.settings.follow(key.as_deref(), &mut self.ui.picture_of);
        }
        let eff = self.govern(v.screen.size, hz);
        let waiting = if self.player.playing() { crate::timing::waiting(hz) } else { 1 };
        v.screen.set_waiting(&self.gpu, waiting);
        let next = self.player.update(&eff, hz, waiting);
        self.follow_media(&v.window);
        self.ui.update.take_in(&mut self.settings);
        let mut fault = self.follow_light(v).err();
        if self.faults.pretend.2 > 0 {
            self.faults.pretend.2 -= 1;
            v.screen.lose();
            fault = Some(anyhow::anyhow!("made up for a test"));
        }
        // Without anything to draw on there is no going on: the caller sets up a lost device anew.
        if self.gpu.lost() {
            return Err(fault.unwrap_or_else(|| anyhow::anyhow!("the graphics device is lost")));
        }
        v.screen.ready(&self.gpu)?;
        self.idle |= self.player.media.is_none() && self.player.opening.is_none();

        // Interface first: it decides how much room the video gets.
        self.settings.sub_effects = self.ui.sub_effects;
        self.listener.set_share(self.settings.one_window && self.persist);
        if self.ui.mini && self.player.media.is_none() && self.player.opening.is_none() {
            self.ui.actions.push(Action::Mini); // nothing left to watch
        }
        // A controller is looked for from the first moment, and not at all when that is switched off. Tests make up theirs.
        if self.settings.pad != self.ui.pad.linked() && self.persist {
            if self.settings.pad {
                let w = v.window.clone();
                let link = crate::pad::Link::start(move || w.request_redraw());
                link.set_front(v.window.has_focus());
                self.ui.pad.connect(link);
            } else {
                self.ui.pad.disconnect();
            }
        }
        if crate::lang::set(&self.settings.language) {
            crate::look::install(&v.egui); // lays out all text again
        }
        crate::mirror::begin(crate::lang::on() && !self.ui.mini, v.screen.size.0 as f32 / v.egui.pixels_per_point());
        let pushed = crate::couch::act(&v.egui, &mut self.player, &mut self.settings, &mut self.ui);
        let mut raw = v.input.take_egui_input(&v.window);
        raw.events.extend(pushed);
        raw.events.extend(self.probe.as_mut().and_then(|p| p.mouse.pop_front()));
        crate::mirror::events(&v.egui, &mut raw.events);
        self.ui.pad.close_guide(&mut raw.events);
        // On the start page the arrows go from picture to picture, as the controller does.
        if self.player.media.is_none() && self.player.opening.is_none() && !self.ui.prefs.open && !typing(&v.egui) {
            self.ui.pad.arrows(&mut raw.events);
        } else if self.ui.pad.by_keys() && !self.ui.prefs.open {
            self.ui.pad.yield_to_mouse(); // in a film the keys mean something else
        }
        let mut free = egui::Rect::ZERO;
        let mut out = v.egui.clone().run(raw, |ctx| {
            crate::mirror::lay_out();
            keys(ctx, &mut self.player, &mut self.settings, &mut self.ui);
            free = ui::build(ctx, &mut self.player, &mut self.settings, &mut self.ui, &self.pipe, hz);
        });
        crate::mirror::finish(&mut out.shapes);
        let free = crate::mirror::rect(free);
        v.input.handle_platform_output(&v.window, out.platform_output);
        let delay = out.viewport_output.get(&ViewportId::ROOT).map_or(Duration::MAX, |o| o.repaint_delay);
        if delay < Duration::from_millis(400) {
            self.redraw_until = self.redraw_until.max(Instant::now() + delay + Duration::from_millis(20));
        }
        let hide = self.ui.pad.on || self.ui.fullscreen && self.ui.last_move.elapsed() > Duration::from_secs(2) && !self.ui.menu_open;
        v.window.set_cursor_visible(!hide);

        let ppp = out.pixels_per_point;
        // While a clip is cut out, nothing of the picture may be hidden.
        let area = if self.ui.fullscreen && self.ui.clip.is_none() {
            (0.0, 0.0, v.screen.size.0 as f32, v.screen.size.1 as f32)
        } else {
            (free.min.x * ppp, free.min.y * ppp, free.width() * ppp, free.height() * ppp)
        };
        v.screen.clear(&self.gpu, [0.0, 0.0, 0.0, 1.0]);
        // Without its menus the player could not even be told to stop, so they are drawn whatever happens here.
        let video = self.draw_video(v, area, next, &eff).unwrap_or_else(|e| {
            fault = Some(e);
            area
        });
        if let Err(e) = self.draw_subtitles(v, area, video) {
            fault = Some(e);
        }
        let prims = v.egui.tessellate(out.shapes, ppp);
        v.painter.egui(&self.gpu, &v.screen, ppp, &out.textures_delta, &prims)?;
        v.painter.finish(&self.gpu, &v.screen);
        if self.faults.pretend.1 > 0 {
            self.faults.pretend.1 -= 1;
            anyhow::bail!("made up for a test");
        }

        let finished = self.probe.as_ref().filter(|p| self.began.elapsed().as_secs_f64() > p.after).map(|p| p.png.clone());
        if let Some(png) = &finished {
            let (w, h, px) = v.screen.capture(&self.gpu)?;
            save_png(std::path::Path::new(png), w, h, &px)?;
            let at: Vec<_> = (0..6).map(|i| ((video.0 + video.2 * (i as f32 + 0.5) / 6.0) as u32, (video.1 + video.3 * 0.1) as u32)).collect();
            for n in v.screen.nits(&self.gpu, &at)? {
                println!("hdr light: {n:.1?} nits");
            }
        }
        if !v.screen.present()? {
            std::thread::sleep(Duration::from_millis(15));
        }
        self.after_present(hz);
        match fault {
            None => self.faults.row = 0,
            Some(e) => {
                eprintln!("draw: {e:#}");
                // A lost device is dealt with by the caller.
                if self.gpu.lost() {
                    return Err(e);
                }
                if self.faults.note(Instant::now()) {
                    self.player.say(format!("Drawing error: {e}"));
                }
            }
        }
        if let (true, Some((sent, seen, refresh))) = (self.probe.is_some() && self.player.playing() && self.began.elapsed().as_secs_f64() > 4.0, v.screen.shown()) {
            self.sent.push((sent, self.showing));
            let pos = self.sent.iter().find(|x| x.0 == seen).map(|x| x.1);
            if let Some(pos) = pos.filter(|p| self.shown.last().is_none_or(|l| (l.1 - p).abs() > 1e-5)) {
                self.shown.push((refresh, pos));
                self.sent.retain(|x| x.0 >= seen);
            }
        }
        if finished.is_some() {
            self.probe = None;
            self.report(hz, v.screen.size);
            el.exit();
        }
        Ok(())
    }

    /// Pushes the controller's buttons wildly, to find what the player does not bear.
    fn fuzz(&mut self) {
        let Some(p) = self.probe.as_mut().filter(|p| p.fuzz != 0) else { return };
        let pace = p.pace;
        let mut next = |n: u64| {
            p.fuzz ^= p.fuzz << 13;
            p.fuzz ^= p.fuzz >> 7;
            p.fuzz ^= p.fuzz << 17;
            (p.fuzz >> 8) % n
        };
        let pushes = if pace > 1 { (next(pace) == 0) as u64 } else { next(3) };
        for _ in 0..pushes {
            let what = match next(40) {
                0 => "off".to_string(),
                1..=2 => "on".into(),
                3..=12 => format!("{}/{}", ["lt", "rt", "lx", "ly", "rx", "ry", "Down", "Up", "Left", "Right"][next(10) as usize], [0.0, 0.0, 1.0, -1.0, 0.5][next(5) as usize]),
                _ => format!("{:?}", crate::pad::ALL[next(14) as usize].0),
            };
            println!("{:.3} {what}", self.began.elapsed().as_secs_f64());
            self.ui.pad.pretend(&what);
        }
    }

    fn run_script(&mut self) {
        let elapsed = self.began.elapsed().as_secs_f64();
        while let Some(c) = self.probe.as_mut().and_then(|p| p.script.first().is_some_and(|c| c.0 <= elapsed).then(|| p.script.remove(0).1)) {
            println!("[{elapsed:.2}s at {:.2}] {c}", self.player.time());
            if let Some(v) = c.strip_prefix("drag=") {
                self.probe.as_mut().unwrap().mouse.extend(mouse_events(v));
                continue;
            }
            // Pressed and held.
            if let Some((x, y)) = c.strip_prefix("down=").and_then(|v| v.split_once(':')) {
                let pos = egui::pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                let press = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
                self.probe.as_mut().unwrap().mouse.extend([egui::Event::PointerMoved(pos), egui::Event::PointerMoved(pos), press]);
                continue;
            }
            // A folder picked for the library, as with Add folders.
            if let Some(f) = c.strip_prefix("folder=") {
                crate::library::picked(f);
                if !self.settings.library.iter().any(|x| x == f) {
                    self.settings.library.push(f.to_string());
                }
                continue;
            }
            // A click of the right button.
            if let Some((x, y)) = c.strip_prefix("right=").and_then(|v| v.split_once(':')) {
                let pos = egui::pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                let b = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
                self.probe.as_mut().unwrap().mouse.extend([egui::Event::PointerMoved(pos), b(true), b(false)]);
                continue;
            }
            if let Some((x, y)) = c.strip_prefix("hover=").and_then(|v| v.split_once(':')) {
                let at = egui::pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                self.probe.as_mut().unwrap().mouse.push_back(egui::Event::PointerMoved(at));
                continue;
            }
            if let Some(v) = c.strip_prefix("ctrl=") {
                let m = Modifiers::COMMAND | Modifiers::CTRL;
                self.probe.as_mut().unwrap().mouse.push_back(match v {
                    "up" | "down" => egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, if v == "up" { 1.0 } else { -1.0 }), modifiers: m },
                    _ => egui::Event::Key { key: Key::from_name(v).unwrap_or(Key::Num0), physical_key: None, pressed: true, repeat: false, modifiers: m },
                });
                continue;
            }
            if let Some(v) = c.strip_prefix("key=") {
                let e = egui::Event::Key { key: Key::from_name(v).unwrap_or(Key::F35), physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
                self.probe.as_mut().unwrap().mouse.push_back(e);
                let up = egui::Event::Key { key: Key::from_name(v).unwrap_or(Key::F35), physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE };
                self.probe.as_mut().unwrap().mouse.push_back(up);
                continue;
            }
            if let Some(v) = c.strip_prefix("fuzz=") {
                let (seed, pace) = v.split_once('/').unwrap_or((v, "1"));
                let p = self.probe.as_mut().unwrap();
                (p.fuzz, p.pace) = (seed.parse::<u64>().unwrap_or(0).wrapping_mul(0x9e3779b97f4a7c15), pace.parse().unwrap_or(1));
                continue;
            }
            if let Some(v) = c.strip_prefix("pad=") {
                self.ui.pad.pretend(v);
                continue;
            }
            if let Some(v) = c.strip_prefix("type=") {
                self.probe.as_mut().unwrap().mouse.push_back(egui::Event::Text(v.into()));
                continue;
            }
            if let Some(v) = c.strip_prefix("save=") {
                println!("saved: {:?}", self.player.subs.corrected().map(|t| std::fs::write(v.replace('|', ":"), t.0)));
                continue;
            }
            if let Some(v) = c.strip_prefix("hdr=") {
                // Nits of the screen and of its white; 0 for what the screen says.
                let (a, b) = v.split_once('/').unwrap_or((v, "80"));
                self.light_forced = a.parse().ok().zip(b.parse().ok()).filter(|x: &(f32, f32)| x.0 > 0.0);
                continue;
            }
            if let Some(v) = c.strip_prefix("faults=") {
                let mut n = v.split('/').map(|x| x.parse().unwrap_or(0));
                let mut next = || n.next().unwrap_or(0);
                self.faults.pretend = (next(), next(), next());
                continue;
            }
            if c == "missing" {
                crate::lang::missing().iter().for_each(|t| println!("MISSING {t:?}"));
                continue;
            }
            if c == "state" {
                let (p, u) = (&self.player, &self.ui);
                println!(
                    "  state: language {:?}, preferences {}, keys {:?}, scale {}, stats {}, jump {}, {} at {:.1}, volume {:.2}, full {}, split {:.2}, subs {:?}, panels {}{}{}{}, page {}, asking {}, focus {:?}, said {:?}",
                    self.settings.language, u.prefs.up(), self.settings.keys, self.settings.ui_scale, self.settings.show_stats, self.settings.jump, if p.media.is_none() { "no film" } else if p.paused { "paused" } else { "playing" }, p.time(), self.settings.volume, u.fullscreen, u.split, p.subs.on[0].as_ref().map(|l| &l.label),
                    u.subs.open as u8, u.tech_open as u8, u.episodes_open as u8, u.playlist_open as u8, u.home.shelf.open(), u.home.shelf.asking(), u.pad.ring(), p.message.as_ref().map(|m| &m.0)
                );
                continue;
            }
            if c == "show" {
                let p = &self.player;
                println!("  timing {:?} {:?}, style {:?}, showing {:?}", p.subs.timing(), p.subs.keep(), p.subs.style(), p.subtitles().map(|v| v.iter().map(|l| if l.images.is_empty() { l.text.clone() } else { "(picture)".into() }).collect::<Vec<_>>()));
                continue;
            }
            if let Some(v) = c.strip_prefix("drop=") {
                // '|' stands for the colon and ';' for the comma, which separate commands.
                self.dropped.push(v.replace('|', ":").replace(';', ","));
                continue;
            }
            if let Some(how) = c.strip_prefix("tv=") {
                crate::extras::try_tv(&mut self.player, &self.settings, &mut self.ui, how);
                continue;
            }
            script(&c, &mut self.player, &mut self.settings, &mut self.ui);
        }
    }

    /// After a burst of work, when nothing much happens: a film has settled, a pause, the start page.
    fn give_back(&mut self, el: &ActiveEventLoop) {
        let now = (self.media_key, self.player.paused || self.player.media.is_none());
        // A technology that was switched off leaves room behind.
        let used = (self.settings.upscaler, self.settings.framegen);
        if used != self.used {
            let lighter = matches!(self.used.0, Upscaler::Anime4k | Upscaler::DriverAi) && !matches!(used.0, Upscaler::Anime4k | Upscaler::DriverAi) || self.used.1 != FrameGen::Off && used.1 == FrameGen::Off;
            if lighter {
                self.calm = Some((Instant::now() + Duration::from_secs(3), now.1));
                let still = matches!(used.0, Upscaler::DriverAi) || used.1 == FrameGen::NvFlow;
                self.fresh = self.heavy && !still;
            }
            self.used = used;
        }
        let mut new_film = false;
        if now != self.was {
            let film = now.0 != self.was.0 && now.0 != 0;
            new_film = film;
            // A film needs some seconds until everything that starts with it is done; a pause or the start page less.
            self.calm = Some((Instant::now() + Duration::from_secs(if film { 12 } else { 4 }), now.1));
            self.was = now;
        }
        let busy = self.player.opening.is_some() || self.player.buffering || self.ui.scrub.is_some() || self.ui.clip_job.is_some() || self.ui.extras.busy();
        // Not in the middle of a film: it would stop for half a second. In a pause, on the start page, or as the next one begins.
        if self.fresh && !busy && (now.1 || new_film) {
            self.fresh = false;
            self.new_device(el);
        }
        let Some((at, whole)) = self.calm.filter(|c| Instant::now() >= c.0 && !busy) else { return };
        self.calm = None;
        let t = Instant::now();
        // Only what is not needed now goes while the film runs; while it waits, everything may.
        let n = crate::mem::give_back(whole && (self.player.paused || self.player.media.is_none()));
        if self.probe.is_some() {
            println!("gave back {n} MB in {:.1} ms ({}), {} MB left", t.elapsed().as_secs_f64() * 1000.0, if whole { "waiting" } else { "playing" }, crate::mem::private_set());
        }
        let _ = at;
    }

    /// A different file invalidates every cached picture.
    fn follow_media(&mut self, window: &Window) {
        let media = self.player.media.as_ref();
        let key = media.map_or(0, |m| Arc::as_ptr(&m.shared) as usize);
        if key != self.media_key {
            let title = media.map_or(crate::name::NAME.into(), |m| format!("{} - {}", m.info.title, crate::name::SHORT));
            self.keep_picture();
            self.media_path = self.player.current().map(str::to_string);
            self.media_key = key;
            self.pipe.reset();
            self.last = None;
            window.set_title(&title);
            if key != 0 && std::mem::take(&mut self.idle) && self.settings.start_full && !self.ui.fullscreen && !self.ui.mini {
                self.ui.actions.push(Action::Fullscreen);
            }
        }
    }

    /// HDR films go to an HDR screen as they are. Everything else leaves the window as it always was.
    fn follow_light(&mut self, v: &mut View) -> Result<()> {
        let film = self.player.media.is_some() && self.player.cur.as_ref().is_some_and(|f| f.color.transfer != 0);
        let wanted = film && self.settings.hdr_out || self.ui.prefs.up() || self.ui.tech_open;
        if let Some(l) = self.light_task.as_ref().and_then(|t| t.try_recv().ok()) {
            (self.ui.light, self.light_task) = (Some(l), None);
        }
        if wanted && self.light_task.is_none() && (self.ui.light.is_none() || self.light_seen.elapsed() > Duration::from_secs(2)) {
            self.light_seen = Instant::now();
            let RawWindowHandle::Win32(h) = v.window.window_handle()?.as_raw() else { return Ok(()) };
            let hwnd = h.hwnd.get();
            if self.ui.light.is_none() {
                self.ui.light = Some(crate::light::of(hwnd)); // so that the film does not begin twice
            } else {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || _ = tx.send(crate::light::of(hwnd)));
                self.light_task = Some(rx);
            }
        }
        let light = self.ui.light.unwrap_or(crate::light::Light::NONE);
        let screen = self.light_forced.or(light.on.then_some((light.peak, light.white)));
        let now = screen.filter(|_| film && self.settings.hdr_out);
        if film && self.settings.hdr_out && screen.is_none() && light.able && !std::mem::replace(&mut self.light_told, true) {
            self.player.say("This film is HDR. Switch HDR on in Windows to see it in full.");
        }
        self.ui.hdr = (film, now.is_some());
        self.pipe.hdr = now;
        v.screen.set_hdr(&self.gpu, now.map(|n| n.1))
    }

    /// Saves a small copy of the last picture for "Continue watching".
    fn keep_picture(&mut self) {
        let (Some(path), Some((_, pic))) = (self.media_path.take(), self.last.as_ref()) else { return };
        let Some(file) = self.player.history.get(&path).and_then(|s| self.player.history.picture(&s.path)) else { return };
        let pic = pic.clone();
        if let Ok((w, h, px)) = self.pipe.small(&pic, 480, &self.settings) {
            // Compressing takes a moment; no need to hold up the next video for it.
            self.saving.push(std::thread::spawn(move || {
                let _ = std::fs::create_dir_all(file.parent().unwrap());
                let _ = save_png(&file, w, h, &px);
            }));
        }
    }

    /// Returns where the picture went, or the whole area when there is none.
    fn draw_video(&mut self, v: &View, area: Area, next: Option<(Arc<VideoFrame>, f32)>, eff: &Settings) -> Result<Area> {
        let turn = self.player.media.as_ref().and_then(|m| m.info.video.as_ref()).map(|v| v.rotation);
        let (Some(cur), Some(turn), Some(aspect)) = (self.player.cur.clone(), turn, self.player.aspect()) else { return Ok(area) };
        let rect = self.player.subs.shape().place(area, aspect as f32);
        if self.faults.pretend.0 > 0 {
            self.faults.pretend.0 -= 1;
            anyhow::bail!("made up for a test");
        }
        // What is cut off needs no care: very large pictures are made smaller and stretched at the end.
        let k = (area.2 * 1.4 / rect.2).min(area.3 * 1.4 / rect.3).min(1.0);
        let made = ((rect.2 * k) as u32, (rect.3 * k) as u32);
        let next = next.as_ref().map(|(f, t)| (f, *t));
        self.showing = cur.pts + next.map_or(0.0, |(f, t)| (f.pts - cur.pts) * t as f64);
        let before = self.pipe.made;
        let (pic, orig) = self.pipe.picture(&cur, next, turn, made, eff)?;
        self.heavy |= self.pipe.heavy();
        self.pipe.present(&pic, &orig, v.screen.rtv.as_ref().unwrap(), rect, self.ui.split, &self.settings);
        self.last = Some((pic, orig));
        self.player.count_generated(self.pipe.made.wrapping_sub(before));
        Ok(rect)
    }

    /// Subtitles sit under the interface and above the video, in the letterbox when there is one.
    fn draw_subtitles(&mut self, v: &mut View, area: Area, video: Area) -> Result<()> {
        let [mut main, second] = self.player.subtitles();
        let now = self.player.sub_time();
        let at = [self.player.subs.in_file(0, now), self.player.subs.in_file(1, now)];
        // Signs first, below the dialogue. Too large a picture of them would only cost time.
        if let Some(items) = self.player.subs.lines(0).filter(|_| self.settings.sub_effects) {
            let k = (1600.0 / video.3).min(1.0);
            let size = ((video.2 * k) as u32, (video.3 * k) as u32);
            let film = self.player.current().map(str::to_string);
            if let Some(p) = self.signs.picture(&items, film.as_deref(), at[0], self.player.subs.fps, size) {
                let t = v.subs.sign(&self.gpu, &p)?;
                v.painter.quad(&self.gpu, &v.screen, &t, (video.0 + p.x as f32 / k, video.1 + p.y as f32 / k, t.w as f32 / k, t.h as f32 / k))?;
            }
            if !self.signs.failed {
                main.retain(|i| i.sign.is_none());
            }
        }
        let style = self.player.subs.style();
        v.subs.lay(&mut v.painter, &self.gpu, &v.screen, [&main, &second], at, &style, area, video)
    }

    /// The screen stays on while a film plays.
    fn keep_awake(&mut self) {
        let awake = self.player.playing() && self.player.cur.is_some() || self.ui.extras.busy();
        if awake != self.awake {
            self.awake = awake;
            let extra = if awake { ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { EXECUTION_STATE(0) };
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | extra) };
        }
    }

    /// Bookkeeping once a frame is on its way to the screen.
    fn after_present(&mut self, hz: f64) {
        if self.probe.is_some() && self.player.playing() && self.began.elapsed().as_secs_f64() > 2.0 {
            self.frame_times.push(self.last_present.elapsed().as_secs_f32() * 1000.0);
        }
        self.last_present = Instant::now();
        let moving = self.player.playing() && !self.player.buffering && self.player.cur.is_some();
        self.ui.meter.shot(self.last_present, moving.then_some(self.showing), hz);
        self.ui.meter.leave();
        if self.marks.last().is_some_and(|m| m.0 == "graphics") {
            self.marks.push(("first picture", self.started.elapsed().as_millis()));
            crate::mem::note("first picture");
            crate::media::preload();
        }
        if self.player.cur.is_some() && self.marks.last().is_some_and(|m| m.0 == "first picture") {
            self.marks.push(("first video frame", self.started.elapsed().as_millis()));
            crate::mem::note("first video frame");
        }
        self.keep_awake();
        if self.persist && self.saved.0 != self.settings && self.saved.1.elapsed() > Duration::from_secs(2) {
            self.save_settings();
        }
    }

    fn save_settings(&mut self) {
        self.settings.save(&self.saved.0);
        self.saved = (self.settings.clone(), Instant::now());
    }

    /// Settings to use for this frame after accounting for GPU load.
    fn govern(&mut self, size: (u32, u32), hz: f64) -> Settings {
        let mut s = self.settings.clone();
        let video = self.player.media.as_ref().and_then(|m| m.info.video.as_ref());
        let fps = video.map_or(0.0, |v| v.fps * self.player.speed);
        let generating = s.framegen != FrameGen::Off;
        let heavy = matches!(s.upscaler, Upscaler::DriverAi | Upscaler::Anime4k);
        let work = Work {
            key: format!("{}{size:?}{:?}{:?}{:?}{:?}{}{fps}", self.media_key, s.framegen, s.fg_rate, s.upscaler, s.anime_size, s.denoise > 0.0),
            generating,
            heavy,
            fps,
            wanted: s.fg_rate.out(fps, hz),
            rate: video.map_or(0.0, |v| v.w as f64 * v.h as f64) * fps,
            hz,
            steady: self.player.playing() && !self.player.buffering && fps > 0.0,
        };
        if self.chosen != Some((s.upscaler, s.anime_size)) || std::mem::take(&mut self.ui.retry) {
            self.chosen = Some((s.upscaler, s.anime_size));
            self.load.forget();
        }
        let change = self.load.step(&work, Instant::now());
        if let (Some(c), true) = (&change, self.probe.is_some()) {
            println!("load [{:.1}s]: {c:?} at {:.0} frames/s", self.began.elapsed().as_secs_f64(), self.load.drawn);
        }
        match change {
            Some(Change::UpscalerReplaced) => self.player.say(if generating { "AI upscaling and frame generation together are too much, using FSR" } else { "AI upscaling is too slow for this video on this GPU, using FSR" }),
            Some(Change::GenerationPaused) => self.player.say("Frame generation paused: the GPU cannot keep up"),
            None => {}
        }
        let level = self.load.level;
        self.pipe.fast_flow = level >= 1;
        self.ui.upscale_paused = level >= 2 && heavy;
        self.ui.fg_paused = level >= 3 && generating;
        if self.ui.upscale_paused {
            s.upscaler = Upscaler::Fsr;
        }
        if self.ui.fg_paused {
            s.framegen = FrameGen::Off;
        }
        s
    }

    /// What the driver keeps for its own scaler and motion search goes only with the device. So after those were
    /// switched off the device is made anew, and the film goes on where it was.
    fn new_device(&mut self, el: &ActiveEventLoop) {
        let Some(v) = self.view.take() else { return };
        let window = v.window.clone();
        let t = Instant::now();
        let resume = self.player.suspend();
        self.ui.home.forget_all_pictures();
        self.ui.thumbs = None;
        self.last = None;
        self.pipe.reset();
        drop(v);
        unsafe {
            self.gpu.ctx.ClearState();
            self.gpu.ctx.Flush();
        }
        if !self.rebuild_patiently(&window, el) {
            return;
        }
        self.heavy = false;
        self.player.restore(resume, &self.settings);
        self.calm = Some((Instant::now() + Duration::from_secs(4), false));
        if self.probe.is_some() {
            println!("new device in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
        window.request_redraw();
    }

    /// Rebuilds everything that lived on a lost graphics device and continues at the same place.
    fn recover(&mut self, el: &ActiveEventLoop) {
        let Some(v) = self.view.take() else { return };
        let window = v.window.clone();
        let (scaler, motion) = (self.pipe.driver_busy(), self.pipe.nvof_busy());
        eprintln!("[{:.2}s] graphics device lost, AI scaler in use: {scaler}, motion engine: {motion}", self.started.elapsed().as_secs_f64());
        if scaler {
            self.scaler.note(Instant::now());
        }
        if motion {
            self.motion.note(Instant::now());
        }
        let resume = self.player.suspend();
        self.ui.home.forget_all_pictures();
        self.ui.thumbs = None;
        self.last = None;
        self.pipe.reset();
        drop(v);
        unsafe {
            // Lets go of the old swapchain at once; a window can only have one.
            self.gpu.ctx.ClearState();
            self.gpu.ctx.Flush();
        }
        if self.rebuild_patiently(&window, el) {
            self.player.restore(resume, &self.settings);
            self.player.say(if scaler && self.scaler.blocked {
                "AI upscaling made the graphics driver stop, using FSR"
            } else if motion && self.motion.blocked {
                "NVIDIA Optical Flow made the graphics driver stop, using Motion Interpolation"
            } else {
                "The graphics driver restarted"
            });
            window.request_redraw();
        }
    }

    /// While a driver is being replaced there may be no usable device for a few seconds. Without any the player ends.
    fn rebuild_patiently(&mut self, window: &Arc<Window>, el: &ActiveEventLoop) -> bool {
        let mut last_error = String::new();
        for _ in 0..30 {
            match self.rebuild(window.clone()) {
                Ok(()) => return true,
                Err(e) => last_error = format!("{e:#}"),
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        rfd::MessageDialog::new().set_title(crate::name::NAME).set_description(format!("The graphics card stopped responding: {last_error}")).show();
        el.exit();
        false
    }

    fn rebuild(&mut self, window: Arc<Window>) -> Result<()> {
        let g = Graphics::new()?;
        let (egui, input) = interface(&window);
        self.view = Some(View::new(&g.gpu, g.painter, window, egui, input)?);
        self.pipe = g.pipe;
        if self.scaler.blocked {
            self.pipe.block_driver();
        }
        if self.motion.blocked {
            self.pipe.block_nvof();
        }
        self.player.set_gpu(g.gpu.clone());
        self.gpu = g.gpu;
        Ok(())
    }

    fn act(&mut self, a: Action, window: &Arc<Window>, el: &ActiveEventLoop) {
        // Windows of their own would wait for somebody, and quitting would end the test.
        if self.probe.as_ref().is_some_and(|p| p.fuzz != 0) && !matches!(a, Action::Fullscreen | Action::KeepAsPicture) {
            return;
        }
        let text = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        match a {
            Action::OpenFile => {
                let d = rfd::FileDialog::new().set_parent(window).add_filter(crate::lang::raw("Media"), &[MEDIA_EXT, &["m3u", "m3u8", "pls"]].concat()).add_filter(crate::lang::raw("All files"), &["*"]);
                if let Some(f) = d.pick_files() {
                    self.player.open_files(f.into_iter().map(text).collect(), &self.settings);
                }
            }
            Action::OpenFolder => {
                if let Some(f) = rfd::FileDialog::new().set_parent(window).pick_folder() {
                    self.player.open_files(vec![text(f)], &self.settings);
                }
            }
            Action::OpenDisc => {
                let d = rfd::FileDialog::new().set_parent(window).add_filter(crate::lang::raw("Image of a disc"), &["iso"]);
                if let Some(f) = d.pick_file() {
                    self.player.open_files(vec![text(f)], &self.settings);
                }
            }
            Action::AddFolders => {
                for f in rfd::FileDialog::new().set_parent(window).set_title(crate::lang::raw("Folders with your series and films")).pick_folders().into_iter().flatten().map(text) {
                    crate::library::picked(&f);
                    if !self.settings.library.contains(&f) {
                        self.settings.library.push(f);
                    }
                }
            }
            Action::ShowData => {
                if let Some(d) = self.player.history.folder() {
                    crate::assoc::open_folder(&d);
                }
            }
            Action::SnapshotFolder => {
                if let Some(f) = rfd::FileDialog::new().set_parent(window).set_title(crate::lang::raw("Where snapshots go")).pick_folder() {
                    self.settings.snapshots = Some(text(f));
                }
            }
            Action::PickPicture => {
                let d = rfd::FileDialog::new().set_parent(window).add_filter(crate::lang::raw("Pictures"), &["jpg", "jpeg", "png", "webp", "bmp"]);
                if let Some(f) = d.pick_file() {
                    match crate::preview::best_picture(&f, 720, &[0.0]) {
                        Ok(i) => self.ui.home.use_picture(&i),
                        Err(e) => self.player.say(format!("This picture cannot be read: {e}")),
                    }
                }
            }
            Action::KeepAsPicture => {
                let film = self.player.current().map(str::to_string);
                let small = self.last.as_ref().map(|l| l.0.clone()).and_then(|t| self.pipe.small(&t, 720, &self.settings).ok());
                if let (Some(film), Some((w, h, px))) = (film, small) {
                    let i = egui::ColorImage::from_rgb([w as usize, h as usize], &px);
                    let said = self.ui.home.keep_as_picture(&self.player, &self.settings, &film, &i);
                    self.player.say(said);
                }
            }
            Action::OpenSubtitle => {
                let d = rfd::FileDialog::new().set_parent(window).add_filter(crate::lang::raw("Subtitles"), &[crate::subtrack::EXTENSIONS, &crate::subtrack::ARCHIVES].concat()).add_filter(crate::lang::raw("All files"), &["*"]);
                if let Some(f) = d.pick_file() {
                    self.player.subs.add(&f);
                }
            }
            Action::SaveSubtitle => {
                let Some((text, name)) = self.player.subs.corrected() else { return };
                let mut d = rfd::FileDialog::new().set_parent(window).set_file_name(name).add_filter("SubRip", &["srt"]);
                // Next to the film, where it is found again by itself.
                if let Some(dir) = self.player.current().map(std::path::Path::new).and_then(|p| p.parent()).filter(|d| d.is_dir()) {
                    d = d.set_directory(dir);
                }
                if let Some(f) = d.save_file() {
                    let r = std::fs::write(&f, text);
                    self.player.say(r.map_or_else(|e| format!("Could not save: {e}"), |_| format!("Saved {}", f.display())));
                }
            }
            Action::SavePlaylist => {
                if let Some(f) = rfd::FileDialog::new().set_parent(window).set_file_name("playlist.m3u8").add_filter(crate::lang::raw("Playlist"), &["m3u8", "m3u"]).save_file() {
                    let r = std::fs::write(&f, crate::lists::write(&self.player.playlist));
                    self.player.say(r.map_or_else(|e| format!("Could not save: {e}"), |_| format!("Saved {}", f.display())));
                }
            }
            Action::Mini => self.small(!self.ui.mini),
            Action::DragWindow => _ = window.drag_window(),
            Action::ResizeWindow => _ = window.drag_resize_window(winit::window::ResizeDirection::SouthEast),
            Action::Register => {
                if crate::assoc::register() {
                    crate::assoc::choose();
                    self.player.say("Now pick Rust Video Player in the window of Windows that opens");
                } else {
                    self.player.say("Windows did not accept it");
                }
            }
            Action::Fullscreen => {
                self.small(false);
                self.ui.fullscreen = !self.ui.fullscreen;
                self.ui.last_move = Instant::now();
                window.set_fullscreen(self.ui.fullscreen.then_some(Fullscreen::Borderless(None)));
            }
            Action::Maximize(on) => window.set_maximized(on),
            Action::Snapshot => {
                let r = self.snapshot();
                self.player.say(match r {
                    Ok(p) => format!("Saved {p}"),
                    Err(e) => format!("Snapshot failed: {e}"),
                });
            }
            Action::ResetGraphics => self.recover(el),
            Action::Quit => el.exit(),
        }
    }

    /// Turns the window into a small one in the corner above all others, or back into what it was.
    fn small(&mut self, on: bool) {
        use winit::dpi::{PhysicalPosition, PhysicalSize};
        use winit::window::WindowLevel;
        let Some(w) = self.view.as_ref().map(|v| v.window.clone()) else { return };
        if on == self.ui.mini || (on && self.player.media.is_none()) {
            return;
        }
        if on {
            if std::mem::take(&mut self.ui.fullscreen) {
                w.set_fullscreen(None);
            }
            let wide = w.is_maximized();
            w.set_maximized(false);
            self.before_mini = Some((wide, w.outer_position().unwrap_or_default(), w.inner_size()));
            self.ui.mini = true;
            w.set_min_inner_size(Some(PhysicalSize::new(240, 135)));
            w.set_decorations(false);
            w.set_window_level(WindowLevel::AlwaysOnTop);
            let k = w.scale_factor();
            let film = self.player.aspect().unwrap_or(16.0 / 9.0);
            let film = self.player.subs.shape().aspect.map_or(film, |(w, h)| w as f64 / h as f64);
            let width = (self.settings.mini as f64 * k).round();
            let size = PhysicalSize::new(width as u32, (width / film).round() as u32);
            let _ = w.request_inner_size(size);
            if let Some(m) = w.current_monitor() {
                // Clear of the taskbar.
                let (p, z) = (m.position(), m.size());
                let gap = |v: f64| (v * k) as i32;
                w.set_outer_position(PhysicalPosition::new(p.x + z.width as i32 - size.width as i32 - gap(24.0), p.y + z.height as i32 - size.height as i32 - gap(72.0)));
            }
        } else {
            self.settings.mini = ((w.inner_size().width as f64 / w.scale_factor()) as u32).clamp(240, 1400);
            self.ui.mini = false;
            w.set_window_level(WindowLevel::Normal);
            w.set_decorations(true);
            w.set_min_inner_size(Some(winit::dpi::LogicalSize::new(640.0, 400.0)));
            if let Some((wide, place, size)) = self.before_mini.take() {
                let _ = w.request_inner_size(size);
                w.set_outer_position(place);
                w.set_maximized(wide);
            }
        }
        self.ui.last_move = Instant::now();
        w.request_redraw();
    }

    fn snapshot(&self) -> Result<String> {
        let (pic, _) = self.last.as_ref().ok_or_else(|| anyhow::anyhow!("nothing is playing"))?;
        let (w, h, px) = self.gpu.read_rgb8(&self.pipe.plain(pic, &self.settings)?.tex)?;
        let dir = snapshot_folder(&self.settings);
        std::fs::create_dir_all(&dir)?;
        let mut n = 1;
        let path = loop {
            let p = dir.join(format!("snapshot-{}-{n}.png", clock_text(self.player.time()).replace(':', ".")));
            if !p.exists() {
                break p;
            }
            n += 1;
        };
        save_png(&path, w, h, &px)?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// How evenly the different pictures reached the screen.
    fn report_pace(&self, hz: f64) {
        let l = &self.shown;
        if l.len() < 10 {
            return;
        }
        let mut held = std::collections::BTreeMap::new();
        for w in l.windows(2) {
            *held.entry(w[1].0 - w[0].0).or_insert(0) += 1;
        }
        // Distance between when a picture came and when its moment in the film was.
        let off: Vec<f64> = l.iter().map(|x| (x.0 - l[0].0) as f64 / hz * self.player.speed - (x.1 - l[0].1)).collect();
        let mean = off.iter().sum::<f64>() / off.len() as f64;
        let spread = (off.iter().map(|o| (o - mean).powi(2)).sum::<f64>() / off.len() as f64).sqrt();
        let secs = (l[l.len() - 1].0 - l[0].0) as f64 / hz;
        let usual = (l[l.len() - 1].0 - l[0].0) as f64 / (l.len() - 1) as f64;
        let long: Vec<String> = l.windows(2).filter(|w| (w[1].0 - w[0].0) as f64 > usual * 1.6 + 1.0).map(|w| format!("{:.1}s", w[0].1)).collect();
        println!("stayed too long at: {long:?}");
        println!("different pictures {:.1}/s, refreshes each stayed: {held:?}, off by {:.2} ms on average", (l.len() - 1) as f64 / secs, spread * 1000.0);
    }

    fn report(&mut self, hz: f64, size: (u32, u32)) {
        let mut t = std::mem::take(&mut self.frame_times);
        t.sort_by(f32::total_cmp);
        let at = |q: f32| t.get(((t.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(0.0);
        let s = &self.player.stats;
        crate::mem::note("end");
        println!("startup ms: {:?}", self.marks);
        println!("private MB: {:?}", crate::mem::seen());
        println!("task manager MB: {}", crate::mem::private_set());
        println!("paused: {}, full screen: {}", self.player.paused, self.ui.fullscreen);
        println!("subtitles {:?}, {:?}, showing {:?}", self.player.subs.on[0].as_ref().map(|l| &l.label), self.player.subs.timing(), self.player.subtitles()[0].iter().map(|l| l.text.clone()).collect::<Vec<_>>());
        if let Some(t) = &self.ui.thumbs {
            println!("time bar pictures, ms: first {:.0?}, exact {:.0?}", t.took[0], t.took[1]);
        }
        println!("panels: technology {}, subtitles {}, timing {}, playlist {}, episodes {}", self.ui.tech_open, self.ui.subs.open, self.ui.subs.timing, self.ui.playlist_open, self.ui.episodes_open);
        println!("window left as: maximized {:?}, {:?}", self.settings.maximized, self.settings.window);
        println!("intro left: {:?}", self.player.intro_left(&self.settings).map(|t| t.round()));
        println!("playing {:?}, audio track {:?}, offered next: {:?}", self.player.playlist.get(self.player.index).filter(|_| self.player.media.is_some()), self.player.audio_track, self.player.upcoming(&self.settings).map(|n| (n.title, n.left.round())));
        println!("window {}x{} at {hz:.1} Hz, position {:.2}s of {:.2}s", size.0, size.1, self.player.time(), self.player.duration());
        println!(
            "screen updates {:.1}/s, generated {:.1}/s, source frames skipped {}, audio drift {:.1} ms",
            s.fps, s.gen_fps, s.dropped, s.drift_ms
        );
        println!("frame interval ms: median {:.2}, 95% {:.2}, 99% {:.2}, worst {:.2}", at(0.5), at(0.95), at(0.99), at(1.0));
        self.report_pace(hz);
        println!("figures: {:.1?} pictures/s, late {}, {:?}", self.ui.meter.rate(), self.ui.meter.late(), self.ui.meter.costs(self.gpu.card));
        println!("upscale: {}\nframe generation: {}", self.pipe.upscale_status, if self.settings.framegen == FrameGen::Off { "off" } else { &self.pipe.fg_status });
    }
}

fn script(c: &str, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    let (name, v) = c.split_once('=').unwrap_or((c, "0"));
    let n: f64 = v.parse().unwrap_or(0.0);
    let track = |l: &[crate::media::Track]| l.get(n as usize).map(|t| t.index);
    let info = p.media.as_ref().map(|m| m.info.clone()).unwrap_or_default();
    match name {
        "seek" => p.seek(n),
        "pause" => p.toggle_pause(s),
        "speed" => p.set_speed(n),
        "audio" => _ = track(&info.audio).map(|i| p.choose_audio(i)),
        "sub" => p.subs.choose(0, p.subs.files.get(n as usize).map(|f| crate::subtrack::Source::File(f.path.clone()))),
        // A subtitle track inside the film, by its place among them.
        "subin" => _ = track(&info.subs).map(|i| p.subs.choose(0, Some(crate::subtrack::Source::Inside(i)))),
        "second" => p.subs.choose(1, p.subs.files.get(n as usize).map(|f| crate::subtrack::Source::File(f.path.clone()))),
        "nudge" => p.subs.nudge(n),
        "match" => p.subs.match_speech(),
        "timing" => u.subs.timing = true,
        "window" => u.actions.push(Action::Maximize(n > 0.0)),
        "fg" => s.framegen = [FrameGen::Off, FrameGen::Blend, FrameGen::Motion, FrameGen::NvFlow][n as usize % 4],
        "upscale" => s.upscaling(n != 0.0),
        "truecolors" => s.true_colors = n != 0.0,
        "animesize" => s.anime_size = AnimeSize::ALL[n as usize % 4].0,
        "ownpicture" => s.own_picture = n != 0.0,
        "usual" => if n != 0.0 { s.make_usual() } else { s.back_to_usual() },
        "picture" => println!("picture {:?} {:?}, own {:?}, usual {:?}", s.upscaler, s.framegen, s.pictures.keys().collect::<Vec<_>>(), s.usual.as_ref().map(|u| format!("{u:?}"))),
        "online" => u.online.show(p),
        "record" => crate::extras::record(p, u),
        "list" => println!("list: {:?} at {}", p.playlist.iter().map(|f| std::path::Path::new(f).file_name().unwrap_or_default().to_string_lossy().into_owned()).collect::<Vec<_>>(), p.index),
        "titles" => println!("titles {:?}, chapters {:?}", u.extras.titles(p), p.media.as_ref().map(|m| m.info.chapters.iter().map(|c| c.0).collect::<Vec<_>>())),
        "online-pretend" => u.online.pretend(),
        "online-first" => u.online.take_first(p),
        "crash" => crate::driver_ai::PROVOKE.store(true, std::sync::atomic::Ordering::Relaxed),
        "lose" => crate::gpu::LOSE.store(true, std::sync::atomic::Ordering::Relaxed),
        "subs" => u.subs.open = true,
        "step" => p.step_frame(),
        "next" => p.next(1, s),
        "stop" => p.stop(),
        "advance" => p.advance(s),
        "skip" => p.skip_intro(),
        "stay" => p.stay = true,
        "episodes" => u.episodes_open = true,
        "playlist" => u.playlist_open = true,
        "prev" => p.next(-1, s),
        "full" => u.actions.push(Action::Fullscreen),
        "mini" => u.actions.push(Action::Mini),
        "prefs" => u.prefs.show((n >= 0.0).then_some(n as usize), p, s),
        "clip" => crate::clipui::toggle(p, u),
        "saveclip" => crate::clipui::save(p, s, u),
        "sleep" => u.sleep.set(if n > 0.0 { crate::sleep::When::At(Instant::now() + Duration::from_secs_f64(n)) } else if n < 0.0 { crate::sleep::When::End } else { crate::sleep::When::Off }, p),
        "features" => u.prefs.features = n != 0.0,
        "register" => println!("registered: {}", crate::assoc::register()),
        "unregister" => crate::assoc::unregister(),
        "known" => println!("known: {}", crate::assoc::known()),
        "snapshot" => u.actions.push(Action::Snapshot),
        "split" => u.split = n as f32,
        "reset" => u.actions.push(Action::ResetGraphics),
        "reopen" => p.reopen(s),
        _ => println!("unknown command {c}"),
    }
}

/// Letters go into a line of text now.
pub fn typing(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

/// Runs the commands whose keys were pressed.
fn keys(ctx: &egui::Context, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    if typing(ctx) || u.online.open || u.extras.tv_open || u.pad.typed || (u.prefs.up() && !u.mini) {
        return;
    }
    let chosen = ctx.memory(|m| m.focused()).is_some();
    let mut due = vec![];
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = e else { return true };
            if u.clip.is_some() && *key == Key::Escape {
                due.push(Cmd::Clip);
                return false;
            }
            if u.fullscreen && *key == Key::Escape {
                due.push(Cmd::Fullscreen);
                return false;
            }
            if *key == Key::Escape && p.media.is_none() && u.home.shelf.open() && !u.home.shelf.asking() {
                due.push(Cmd::Home);
                return false;
            }
            // These belong to the button that has the focus.
            if chosen && modifiers.is_none() && matches!(key, Key::Enter | Key::Space | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight) {
                return true;
            }
            let Some(c) = hotkeys::find(s, &Combo::of(*key, modifiers)) else { return true };
            if !repeat || hotkeys::repeats(c) {
                due.push(c);
            }
            false
        });
    });
    for c in due {
        perform(c, p, s, u);
    }
}

/// Does what a key or a line in a menu stands for.
pub fn perform(c: Cmd, p: &mut Player, s: &mut Settings, u: &mut UiState) {
    use crate::shape::{ASPECTS, ZOOMS};
    let film = p.media.is_some();
    match c {
        Cmd::PlayPause => p.toggle_pause(s),
        Cmd::Stop => p.stop(),
        Cmd::Previous => p.next(-1, s),
        Cmd::Next => p.next(1, s),
        Cmd::Back => p.jump(-s.jump),
        Cmd::Forward => p.jump(s.jump),
        Cmd::ShortBack => p.jump(-s.jump_short),
        Cmd::ShortForward => p.jump(s.jump_short),
        Cmd::LongBack => p.jump(-s.jump_long),
        Cmd::LongForward => p.jump(s.jump_long),
        Cmd::FromStart => p.seek(0.0),
        Cmd::NextFrame => p.step_frame(),
        Cmd::Faster => p.set_speed(p.speed + 0.1),
        Cmd::Slower => p.set_speed(p.speed - 0.1),
        Cmd::NormalSpeed => p.set_speed(1.0),
        Cmd::Loop => {
            s.loop_mode = (s.loop_mode + 1) % 3;
            p.say(["Loop off", "Loop one", "Loop all"][s.loop_mode as usize]);
        }
        Cmd::TellTime => p.say(format!("{} / {}", clock_text(p.time()), clock_text(p.duration()))),
        Cmd::VolumeUp => volume(p, s, 0.05),
        Cmd::VolumeDown => volume(p, s, -0.05),
        Cmd::Mute => {
            s.muted = !s.muted;
            p.say(if s.muted { "Muted" } else { "Sound on" });
        }
        Cmd::NextAudio => {
            let audio = p.media.as_ref().map(|m| m.info.audio.clone()).unwrap_or_default();
            if !audio.is_empty() {
                let i = audio.iter().position(|t| Some(t.index) == p.audio_track).map_or(0, |i| (i + 1) % audio.len());
                p.choose_audio(audio[i].index);
            }
        }
        Cmd::AudioEarlier | Cmd::AudioLater => {
            s.audio_delay += if c == Cmd::AudioLater { 0.05 } else { -0.05 };
            p.say(format!("Audio delay {:.0} ms", s.audio_delay * 1000.0));
        }
        Cmd::Fullscreen => u.actions.push(Action::Fullscreen),
        Cmd::Mini => u.actions.push(Action::Mini),
        Cmd::Fill | Cmd::Aspect | Cmd::Zoom if film => {
            let mut x = p.subs.shape();
            match c {
                Cmd::Fill => (x.fill, x.stretch) = (!x.fill, false),
                Cmd::Aspect => {
                    let i = ASPECTS.iter().position(|a| *a == x.aspect).unwrap_or(0);
                    (x.aspect, x.stretch) = (ASPECTS[(i + 1) % ASPECTS.len()], false);
                }
                _ => x.zoom = ZOOMS.iter().copied().find(|z| *z > x.zoom + 0.01).unwrap_or(1.0),
            }
            p.subs.set_shape(x);
            p.say(format!("Picture: {}", x.name()));
        }
        Cmd::Compare if film => u.split = if u.split > 0.0 { 0.0 } else { 0.5 },
        Cmd::Clip if s.clips && film => crate::clipui::toggle(p, u),
        Cmd::Snapshot => u.actions.push(Action::Snapshot),
        Cmd::NextSubtitle if film => {
            // Round through everything there is, then off.
            use crate::subtrack::Source;
            let all: Vec<Source> = p.subs.inside.iter().map(|t| Source::Inside(t.index)).chain(p.subs.files.iter().map(|f| Source::File(f.path.clone()))).collect();
            let next = p.subs.on[0].as_ref().and_then(|l| all.iter().position(|s| *s == l.source)).map_or(0, |i| i + 1);
            p.subs.choose(0, all.get(next).cloned());
            p.say(p.subs.on[0].as_ref().map_or(if all.is_empty() { "No subtitles found" } else { "Subtitles off" }.into(), |l| format!("Subtitles: {}", l.label)));
        }
        Cmd::SubtitleEarlier | Cmd::SubtitleLater => {
            p.subs.drag(p.time(), if c == Cmd::SubtitleLater { 0.05 } else { -0.05 });
            p.say(format!("Subtitle timing {:+.2} s", p.subs.timing().offset));
        }
        Cmd::SubtitleLarger | Cmd::SubtitleSmaller | Cmd::SubtitleNormal if film => {
            let said = p.subs.resize(match c {
                Cmd::SubtitleLarger => Some(1.0),
                Cmd::SubtitleSmaller => Some(-1.0),
                _ => None,
            });
            p.say(said);
        }
        Cmd::LineBefore | Cmd::LineAfter => {
            if let Some(t) = p.subs.line_start(p.time(), c == Cmd::LineAfter) {
                // A moment early so that the word is heard whole; a still picture should show the line.
                p.seek((t + if p.playing() { -0.1 } else { 0.03 }).max(0.0));
            }
        }
        Cmd::SubtitlePanel => {
            u.subs.open = !u.subs.open;
            u.subs.timing = u.subs.open;
        }
        Cmd::SubtitleTiming => u.subs.timing = !u.subs.timing,
        Cmd::Home if film || p.opening.is_some() => ui::go_home(p, u),
        Cmd::Home => u.home.shelf.close(),
        Cmd::OpenFiles => u.actions.push(Action::OpenFile),
        Cmd::OpenFolder => u.actions.push(Action::OpenFolder),
        Cmd::OpenNetwork => u.url = Some(String::new()),
        Cmd::Playlist => u.playlist_open = !u.playlist_open,
        Cmd::Episodes => u.episodes_open = !u.episodes_open,
        Cmd::Technology => u.tech_open = !u.tech_open,
        Cmd::Information => u.info_open = !u.info_open,
        Cmd::Features => u.prefs.features = true,
        Cmd::Preferences => u.prefs.show(None, p, s),
        Cmd::Quit => u.actions.push(Action::Quit),
        _ => {} // needs a film
    }
}

pub fn snapshot_folder(s: &Settings) -> std::path::PathBuf {
    s.snapshots.as_ref().map(Into::into).unwrap_or_else(|| crate::name::pictures())
}

pub fn volume(p: &mut Player, s: &mut Settings, d: f32) {
    s.volume = ((s.volume + d) * 100.0).round().clamp(0.0, 150.0) / 100.0;
    s.muted = false;
    p.say(format!("Volume {:.0}%", s.volume * 100.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_brings_the_device_down_twice_is_left_alone() {
        let (mut s, now) = (Suspect::default(), Instant::now());
        s.note(now);
        assert!(!s.blocked);
        s.note(now + Duration::from_secs(60));
        assert!(!s.blocked); // long after
        s.note(now + Duration::from_secs(70));
        assert!(s.blocked);
        s.note(now + Duration::from_secs(700));
        assert!(s.blocked);
    }

    #[test]
    fn a_screen_that_does_not_know_its_rate() {
        assert_eq!([None, Some(0), Some(1000)].map(refresh_rate), [60.0; 3]);
        assert_eq!([Some(23_000), Some(59_940), Some(165_000)].map(refresh_rate), [23.0, 59.94, 165.0]);
    }

    #[test]
    fn drawing_is_set_up_anew_but_not_all_the_time() {
        let (mut f, now) = (Faults::default(), Instant::now());
        let after = |s: u64| now + Duration::from_secs(s);
        assert!(f.note(now) && !f.note(now) && !f.renew(now), "said once, and a hiccup passes");
        (0..3).for_each(|_| _ = f.note(now));
        assert!(f.renew(now) && !f.renew(now));
        (0..9).for_each(|_| _ = f.note(after(30)));
        assert!(!f.renew(after(30)) && f.renew(after(41)));
        (0..9).for_each(|_| _ = f.note(after(100)));
        assert!(!f.renew(after(100)) && f.renew(after(122)));
    }
}
