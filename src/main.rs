#![windows_subsystem = "windows"]
mod app;
mod arabic;
mod audio;
mod draw;
mod driver_ai;
mod episodes;
mod gpu;
mod features;
mod history;
mod lang;
mod library;
mod shelf;
mod cast;
mod clip;
mod disc;
mod extras;
mod record;
mod clipui;
mod couch;
mod pad;
mod assoc;
mod lists;
mod shape;
mod signs;
mod store;
mod sleep;
mod stats;
mod home;
mod hotkeys;
mod instance;
mod intro;
mod light;
mod load;
mod look;
mod media;
mod mem;
mod name;

#[global_allocator]
static ALLOC: mem::Counting = mem::Counting;
mod mirror;
mod nis_coef;
mod nvof;
mod online;
mod pipeline;
mod player;
mod prefs;
mod preview;
mod selftest;
mod settings;
mod subfind;
mod subs;
mod subsync;
mod subtrack;
mod subui;
mod surround;
mod timing;
#[cfg(test)]
mod torture;
mod tray;
mod ui;
mod update;

/// Usage: rust-video-player [files, folders or addresses...]
///
/// --quit ends a player that was closed but kept ready.
///
/// For building:
///   --compile-shaders FILE         write compiled shaders (build.ps1 embeds them for a fast start)
///
/// For testing:
///   --selftest FULL SMALL OUTDIR   measure upscaling and frame generation quality
///   --fgtest STEP SHADERS FILE...  rebuild the frames between every STEP-th one; SHADERS is a folder to try
///                                  edited motion shaders from, or - for the built-in ones
///   --intros FILE                  list the openings found in the series this episode belongs to
///   --subsync FILE                 match the subtitles of every episode of this series to its sound
///   --probe SECONDS PNG            play, save the window contents, print timing, exit
///   --script T:CMD,T:CMD           timed commands during --probe (see app::script)
///   --history FOLDER              keep the watch history there instead of the user's own
///   --settings JSON                use these settings for one run, without saving
///   --tab N / --seek SECONDS       open a Technology tab / start position
/// A fault ends the program without a word, as it has no console. This leaves the reason in a file.
fn note_faults() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(d) = history::History::default_folder() {
            use std::io::Write;
            let file = d.join("faults.txt");
            // Only the last ones matter.
            if std::fs::metadata(&file).is_ok_and(|m| m.len() > 200_000) {
                let _ = std::fs::remove_file(&file);
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let _ = writeln!(f, "[{now}] thread {:?}: {info}\n{}\n", std::thread::current().name().unwrap_or("?"), std::backtrace::Backtrace::force_capture());
            }
        }
        before(info);
    }));
}

fn main() {
    mem::note("start");
    note_faults();
    if let Err(e) = start() {
        eprintln!("{e:#}");
        // Build and test commands run unattended: a message box would leave them waiting for a click.
        let tool = args().any(|a| matches!(a.as_str(), "--selftest" | "--uptest" | "--fgtest" | "--clip" | "--subs" | "--subsync" | "--library" | "--pad" | "--lines" | "--disc" | "--intros" | "--compile-shaders" | "--probe"));
        if !tool {
            rfd::MessageDialog::new().set_title(name::NAME).set_description(format!("{e:#}")).show();
        }
        std::process::exit(1);
    }
}

/// What was given on the command line. A name can hold half a letter, as when it was cut off within an emoji.
fn args() -> impl Iterator<Item = String> {
    std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned())
}

fn start() -> anyhow::Result<()> {
    let mut args = args();
    let (mut files, mut settings, mut probe, mut tab, mut seek, mut script, mut history) = (vec![], None, None, None, None, vec![], None);
    let need = |a: &mut dyn Iterator<Item = String>| a.next().ok_or_else(|| anyhow::anyhow!("missing value on the command line"));
    while let Some(a) = args.next() {
        match a.as_str() {
            "--selftest" => return selftest::run(&need(&mut args)?, &need(&mut args)?, &need(&mut args)?),
            "--intros" => return intro::report(&need(&mut args)?),
            "--uptest" => {
                let dir = need(&mut args)?;
                return selftest::upscalers(&dir, args.collect());
            }
            "--clip" => return clip::report(&args.collect::<Vec<_>>()),
            "--subs" => return subfind::report(&args.collect::<Vec<_>>()),
            "--disc" => return disc::report(&need(&mut args)?),
            "--pad" => return Ok(pad::report(args.next().and_then(|a| a.parse().ok()).unwrap_or(20))),
            "--library" => return Ok(library::report(&args.collect::<Vec<_>>())),
            "--lines" => return subs::report(&args.collect::<Vec<_>>()),
            "--subsync" => return subsync::report(&need(&mut args)?, args.next().and_then(|a| a.parse().ok()).zip(args.next().and_then(|a| a.parse().ok()))),
            "--fgtest" => {
                let (step, shaders) = (need(&mut args)?.parse()?, need(&mut args)?);
                return selftest::frame_generation(step, &shaders, args.collect());
            }
            "--compile-shaders" => {
                let out = need(&mut args)?;
                let code = gpu::record_shaders(|| {
                    let g = std::sync::Arc::new(gpu::Gpu::new()?);
                    draw::Painter::new(&g)?;
                    let mut p = pipeline::Pipeline::new(g)?;
                    settings::AnimeSize::ALL.iter().try_for_each(|(n, _)| p.load_anime(*n))
                })?;
                return Ok(std::fs::write(out, code)?);
            }
            "--quit" => {
                instance::hand_over(&instance::Wake::Quit);
                return Ok(());
            }
            "--probe" => probe = Some(app::Probe { after: need(&mut args)?.parse()?, png: need(&mut args)?, script: vec![], mouse: Default::default(), fuzz: 0, pace: 1 }),
            "--script" => {
                for c in need(&mut args)?.split(',') {
                    let (t, c) = c.split_once(':').ok_or_else(|| anyhow::anyhow!("--script needs time:command"))?;
                    script.push((t.parse()?, c.to_string()));
                }
            }
            "--settings" => settings = Some(serde_json::from_str(&need(&mut args)?)?),
            "--history" => history = Some(std::path::PathBuf::from(need(&mut args)?)),
            "--subtitle-server" => online::pretend(need(&mut args)?),
            "--tab" => tab = Some(need(&mut args)?.parse()?),
            "--seek" => seek = Some(need(&mut args)?.parse()?),
            _ => files.push(a),
        }
    }
    let ordinary = settings.is_none() && probe.is_none() && tab.is_none() && seek.is_none();
    if ordinary {
        // The waiting player has its own working folder, so paths must be complete.
        for f in files.iter_mut().filter(|f| !f.contains("://")) {
            if let Ok(p) = std::path::absolute(&*f) {
                *f = p.to_string_lossy().into_owned();
            }
        }
        if instance::hand_over(&instance::Wake::Show(files.clone())) {
            return Ok(());
        }
    }
    if let Some(p) = probe.as_mut() {
        p.script = script;
    }
    app::run(app::Setup { files, history: history.or_else(|| settings.is_none().then(history::History::default_folder).flatten()), settings, probe, tab, seek })
}
