//! Turns decoded frames into what is shown: convert -> clean -> upscale -> (synthesise in-between frames).
use crate::driver_ai::{self, DriverScaler};
use crate::gpu::{compile, Cb, Gpu, Tex, PICTURE, R8, RG16F, RGBA16F};
use crate::media::VideoFrame;
use crate::nis_coef::{COEF_SCALE, COEF_USM};
use crate::nvof::NvOf;
use crate::settings::{AnimeSize, FrameGen, Settings, Upscaler};
use anyhow::Result;
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

type Cs = ID3D11ComputeShader;
type Size = (u32, u32);

/// The shape of one of the networks of Anime4K.
struct Net {
    code: &'static str,
    /// Textures in a layer.
    wide: usize,
    layers: usize,
    /// The last pass reads the layers from this one on.
    first: usize,
    outs: usize,
}

impl Net {
    fn of(size: AnimeSize) -> Net {
        match size {
            AnimeSize::M => Net { code: include_str!("../shaders/anime4k/m.hlsl"), wide: 1, layers: 7, first: 0, outs: 1 },
            AnimeSize::L => Net { code: include_str!("../shaders/anime4k/l.hlsl"), wide: 2, layers: 3, first: 2, outs: 3 },
            AnimeSize::VL => Net { code: include_str!("../shaders/anime4k/vl.hlsl"), wide: 2, layers: 7, first: 0, outs: 3 },
            AnimeSize::UL => Net { code: include_str!("../shaders/anime4k/ul.hlsl"), wide: 3, layers: 7, first: 2, outs: 3 },
        }
    }
}

struct Shaders {
    convert: Cs,
    narrow: Cs,
    tone: Cs,
    clean: Cs,
    scale: Cs,
    easu: Cs,
    rcas: Cs,
    nis: Cs,
    luma: Cs,
    half: Cs,
    matching: Cs,
    nvof: Cs,
    median: Cs,
    cut: Cs,
    project: Cs,
    refine: Cs,
    warp: Cs,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
}

/// A source frame after processing.
struct Slot {
    frame: Arc<VideoFrame>,
    key: String,
    rgb: Tex,
    up: Tex,
    pyr: Vec<Tex>,
}

struct Flow {
    fa: Tex,
    fb: Tex,
    cut: Tex,
    vec: Tex,
    ids: (u64, u64),
    used: FrameGen,
    /// Of the pictures it was found in; its numbers are in their pixels.
    size: Size,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum AiState {
    Unknown,
    Active,
    NoEffect,
}

pub struct Pipeline {
    pub gpu: Arc<Gpu>,
    sh: Shaders,
    anime: (Option<AnimeSize>, Vec<Cs>),
    anime_tex: Vec<Tex>,
    /// Why this size of it cannot be used for the film that plays.
    anime_error: Option<(AnimeSize, String)>,
    coef: [Tex; 2],
    slots: Vec<Slot>,
    spare: Vec<(Tex, Tex, Vec<Tex>)>,
    driver: Option<DriverScaler>,
    driver_error: Option<String>,
    /// Unlike an error, this outlives the film.
    driver_blocked: bool,
    nvof_blocked: bool,
    pub ai_state: AiState,
    ai_checks: u32,
    nvof: Option<NvOf>,
    nvof_error: Option<String>,
    flow: Option<Flow>,
    synth: Option<Tex>,
    /// What `synth` shows. With 2x on a fast screen the same picture is wanted several times in a row.
    synth_key: String,
    /// In-between pictures made so far.
    pub made: u32,
    /// Working textures, reused from frame to frame: (name, index, format, texture).
    temps: Vec<(&'static str, u32, DXGI_FORMAT, Tex)>,
    seed: u32,
    /// Cheaper motion search, for high frame rates or a busy GPU.
    pub fast_flow: bool,
    pub upscale_status: String,
    pub fg_status: String,
    /// For an HDR screen: how bright it gets and how bright its white is, in nits. HDR films then stay HDR.
    pub hdr: Option<(f32, f32)>,
    /// The pictures made last are PQ with the colours of BT.2020.
    pq: bool,
}

/// With the curves of HDR before it.
pub fn lit(src: &str) -> String {
    format!("{}{src}", include_str!("../shaders/light.hlsl"))
}

fn vendor(src: &str) -> String {
    src.replace("//@ffx_a.h", include_str!("../shaders/vendor/ffx_a.h"))
        .replace("//@ffx_fsr1.h", include_str!("../shaders/vendor/ffx_fsr1.h"))
        .replace("#include \"NIS_Scaler.h\"", include_str!("../shaders/vendor/NIS_Scaler.h"))
}

const G8: Size = (8, 8);
/// Motion pixels per vector of a synthesised frame.
const VECTOR_CELL: u32 = 8;

fn enlarged(a: Size, b: Size) -> String {
    format!("{} \u{d7} {}  \u{2192}  {} \u{d7} {}", a.0, a.1, b.0, b.1)
}

impl Pipeline {
    pub fn new(gpu: Arc<Gpu>) -> Result<Self> {
        let g = &gpu;
        let flow = include_str!("../shaders/flow.hlsl");
        let interp = include_str!("../shaders/interp.hlsl");
        let fsr = vendor(include_str!("../shaders/fsr.hlsl"));
        let nis = vendor(include_str!("../shaders/vendor/NIS_Main.hlsl"));
        let present = &lit(include_str!("../shaders/present.hlsl"));
        let pass = |src: &str, p: &str| g.compute(p, src, &[(p, "1")]);
        let (vsb, psb) = (compile("present", present, "vs", "vs_5_0", &[])?, compile("present", present, "ps", "ps_5_0", &[])?);
        let (mut vs, mut ps) = (None, None);
        unsafe {
            g.dev.CreateVertexShader(&vsb, None, Some(&mut vs))?;
            g.dev.CreatePixelShader(&psb, None, Some(&mut ps))?;
        }
        let sh = Shaders {
            convert: g.compute("convert", &lit(include_str!("../shaders/convert.hlsl")), &[])?,
            narrow: g.compute("narrow", include_str!("../shaders/narrow.hlsl"), &[])?,
            tone: g.compute("tone", &lit(include_str!("../shaders/tone.hlsl")), &[])?,
            clean: g.compute("clean", include_str!("../shaders/clean.hlsl"), &[])?,
            scale: g.compute("scale", include_str!("../shaders/scale.hlsl"), &[])?,
            easu: pass(&fsr, "PASS_EASU")?,
            rcas: pass(&fsr, "PASS_RCAS")?,
            nis: g.compute("nis", &nis, &[("NIS_SCALER", "1"), ("NIS_BLOCK_WIDTH", "32"), ("NIS_BLOCK_HEIGHT", "24"), ("NIS_THREAD_GROUP_SIZE", "256")])?,
            luma: pass(flow, "PASS_LUMA")?,
            half: pass(flow, "PASS_HALF")?,
            matching: pass(flow, "PASS_MATCH")?,
            nvof: pass(flow, "PASS_NVOF")?,
            median: pass(flow, "PASS_MEDIAN")?,
            cut: pass(flow, "PASS_CUT")?,
            project: pass(interp, "PASS_PROJECT")?,
            refine: pass(interp, "PASS_REFINE")?,
            warp: pass(interp, "PASS_WARP")?,
            vs: vs.unwrap(),
            ps: ps.unwrap(),
        };
        let coef = [coef_tex(g, &COEF_SCALE)?, coef_tex(g, &COEF_USM)?];
        Ok(Self {
            sh,
            anime: (None, vec![]),
            anime_tex: vec![],
            anime_error: None,
            coef,
            slots: vec![],
            spare: vec![],
            driver: None,
            driver_error: None,
            driver_blocked: false,
            nvof_blocked: false,
            ai_state: AiState::Unknown,
            ai_checks: 0,
            nvof: None,
            nvof_error: None,
            flow: None,
            synth: None,
            synth_key: String::new(),
            made: 0,
            temps: vec![],
            seed: 0,
            fast_flow: false,
            upscale_status: String::new(),
            fg_status: String::new(),
            hdr: None,
            pq: false,
            gpu,
        })
    }

    /// Swaps in other motion shaders, to try changes without rebuilding.
    pub fn load_motion_shaders(&mut self, folder: &std::path::Path) -> Result<()> {
        let read = |n: &str| std::fs::read_to_string(folder.join(n));
        let (flow, interp) = (read("flow.hlsl")?, read("interp.hlsl")?);
        let pass = |src: &str, p: &str| self.gpu.compute(p, src, &[(p, "1")]);
        self.sh.matching = pass(&flow, "PASS_MATCH")?;
        self.sh.median = pass(&flow, "PASS_MEDIAN")?;
        self.sh.cut = pass(&flow, "PASS_CUT")?;
        self.sh.project = pass(&interp, "PASS_PROJECT")?;
        self.sh.refine = pass(&interp, "PASS_REFINE")?;
        self.sh.warp = pass(&interp, "PASS_WARP")?;
        Ok(())
    }

    /// Forget everything tied to the current file.
    pub fn reset(&mut self) {
        self.slots.clear();
        self.spare.clear();
        self.flow = None;
        self.synth_key.clear();
        self.temps.clear();
        (self.anime_tex, self.anime_error) = (vec![], None);
        self.synth = None;
        self.driver = None;
        self.driver_error = None;
        self.nvof = None;
        self.nvof_error = None;
        self.ai_state = AiState::Unknown;
        self.ai_checks = 0;
        self.upscale_status.clear();
        self.fg_status.clear();
    }

    /// Lets go of what a technology that was switched off was holding, at once rather than with the next film.
    fn trim(&mut self, s: &Settings) {
        let mut gone = false;
        if s.upscaler != Upscaler::Anime4k {
            gone |= !self.anime_tex.is_empty();
            (self.anime_tex, self.anime_error) = (vec![], None);
        }
        if s.upscaler != Upscaler::DriverAi && self.driver.is_some() {
            self.driver = None;
            gone = true;
        }
        if s.framegen != FrameGen::NvFlow && self.nvof.is_some() {
            self.nvof = None;
            gone = true;
        }
        if s.framegen == FrameGen::Off && (self.flow.is_some() || self.synth.is_some() || self.slots.iter().any(|x| !x.pyr.is_empty())) {
            (self.flow, self.synth) = (None, None);
            self.synth_key.clear();
            self.slots.iter_mut().for_each(|x| x.pyr.clear());
            self.spare.iter_mut().for_each(|x| x.2.clear());
            gone = true;
        }
        if gone {
            // Working textures of all kinds come back as they are needed.
            self.temps.clear();
            unsafe { self.gpu.ctx.Flush() };
        }
    }

    fn temp(&mut self, name: &'static str, size: Size) -> Result<Tex> {
        self.temp_as(name, 0, size, RGBA16F)
    }

    fn temp_as(&mut self, name: &'static str, i: u32, size: Size, format: DXGI_FORMAT) -> Result<Tex> {
        let at = self.temps.iter().position(|t| (t.0, t.1, t.2) == (name, i, format));
        if let Some(t) = at.map(|k| &self.temps[k].3).filter(|t| (t.w, t.h) == size) {
            return Ok(t.clone());
        }
        let t = self.gpu.storage(size.0, size.1, format)?;
        if let Some(k) = at {
            self.temps.swap_remove(k);
        }
        self.temps.push((name, i, format, t.clone()));
        Ok(t)
    }

    /// Processes a frame unless it is already cached for these settings. Returns its slot id.
    fn slot(&mut self, f: &Arc<VideoFrame>, rot: u32, out: Size, s: &Settings, keep: &[u64]) -> Result<usize> {
        let key = format!(
            "{out:?}{:?}{:?}{}{}{}{}{}{}{rot}{}{}{}",
            s.upscaler, s.anime_size, s.upscale_sharpness, s.true_colors, s.denoise, s.deband, s.deinterlace, s.hdr_peak, s.framegen != FrameGen::Off, self.fast_flow, self.hdr.is_some()
        );
        let motion = s.framegen != FrameGen::Off && s.framegen != FrameGen::Blend;
        if let Some(i) = self.slots.iter().position(|x| x.frame.id == f.id && x.key == key) {
            // Motion was switched on while this picture was already there, as in a pause.
            if motion && self.slots[i].pyr.is_empty() {
                let x = &self.slots[i];
                let (rgb, mut pyr) = (x.rgb.clone(), vec![]);
                self.pyramid(&rgb, &mut pyr, (rgb.w, rgb.h))?;
                self.slots[i].pyr = pyr;
            }
            return Ok(i);
        }
        // Recycle textures from frames nobody needs any more.
        let mut i = 0;
        while i < self.slots.len() {
            if !keep.contains(&self.slots[i].frame.id) || self.slots[i].frame.id == f.id {
                let x = self.slots.swap_remove(i);
                self.spare.push((x.rgb, x.up, x.pyr));
            } else {
                i += 1;
            }
        }
        let src = if rot % 2 == 1 { (f.h, f.w) } else { (f.w, f.h) };
        self.spare.retain(|(r, u, _)| (r.w, r.h) == src && (u.w, u.h) == out && r.format == PICTURE);
        let (rgb, up, mut pyr) = match self.spare.pop() {
            Some(t) => t,
            None => (self.gpu.storage(src.0, src.1, PICTURE)?, self.gpu.storage(out.0, out.1, PICTURE)?, vec![]),
        };
        let g = self.gpu.clone();
        g.run_views(&self.sh.convert, &[Some(f.y.clone()), Some(f.c.clone())], &rgb, &convert_cb(f, rot, src, s, self.hdr.is_some()).0, src, G8);
        self.upscale(f, rot, &rgb, &up, src, out, s)?;
        if motion {
            self.pyramid(&rgb, &mut pyr, src)?;
        } else {
            pyr.clear(); // what it was used for before is another picture
        }
        self.slots.push(Slot { frame: f.clone(), key, rgb, up, pyr });
        Ok(self.slots.len() - 1)
    }

    fn clean(&mut self, input: &Tex, out: &Tex, s: &Settings) {
        self.seed = self.seed.wrapping_add(1);
        let cb = Cb::default().f(&[out.w as f32, out.h as f32, s.denoise, s.deband]).u(&[self.seed, 0, 0, 0]);
        self.gpu.run(&self.sh.clean, &[input], out, &cb.0, (out.w, out.h), G8);
    }

    fn scale(&self, input: &Tex, out: &Tex, lanczos: bool) {
        let cb = Cb::default().f(&[input.w as f32, input.h as f32, out.w as f32, out.h as f32]).u(&[lanczos as u32, 0, 0, 0]);
        self.gpu.run(&self.sh.scale, &[input], out, &cb.0, (out.w, out.h), G8);
    }

    #[allow(clippy::too_many_arguments)]
    fn upscale(&mut self, f: &VideoFrame, rot: u32, rgb: &Tex, up: &Tex, src: Size, out: Size, s: &Settings) -> Result<()> {
        let cleaning = s.denoise > 0.0 || s.deband > 0.0;
        let bigger = out.0 > src.0 || out.1 > src.1;
        let mut mode = s.upscaler;
        let mut note = String::new();
        if mode == Upscaler::Off {
            self.upscale_status = "Off".into();
            mode = if bigger { Upscaler::Bilinear } else { Upscaler::Lanczos };
        } else if !bigger {
            self.upscale_status = format!("Not needed at this size  \u{b7}  {} \u{d7} {} shown at {} \u{d7} {}", src.0, src.1, out.0, out.1);
            mode = Upscaler::Lanczos;
        } else if mode == Upscaler::DriverAi {
            let why = if self.driver_blocked {
                Some("the graphics driver stopped responding".to_string())
            } else if !driver_ai::supported(self.gpu.vendor) {
                Some("this GPU does not support it".to_string())
            } else if f.color.transfer != 0 {
                Some("HDR video is not supported".into())
            } else if rot != 0 {
                Some("rotated video is not supported".into())
            } else if f.interlaced && s.deinterlace {
                Some("interlaced video is not supported".into())
            } else {
                match self.driver_scale(f, up, src, out, s, cleaning) {
                    Ok(()) => {
                        self.upscale_status = match self.ai_state {
                            AiState::Active => format!("Active  \u{b7}  {}", enlarged(src, out)),
                            AiState::NoEffect => format!(
                                "{} is not being applied by the driver. Turn on \"RTX video enhancement > Super resolution\" in the NVIDIA app.",
                                driver_ai::label(self.gpu.vendor)
                            ),
                            AiState::Unknown => format!("{}: checking...", driver_ai::label(self.gpu.vendor)),
                        };
                        return Ok(());
                    }
                    Err(e) => Some(format!("{e}")),
                }
            };
            mode = Upscaler::Fsr;
            note = format!("\nUsed instead of the AI upscaler: {}", why.unwrap());
        }
        let base = if cleaning {
            let t = self.temp("clean", src)?;
            self.clean(rgb, &t, s);
            t
        } else {
            rgb.clone()
        };
        let mut drawn = None;
        if mode == Upscaler::Anime4k {
            let made = match &self.anime_error {
                Some((size, e)) if *size == s.anime_size => Err(anyhow::anyhow!("{e}")),
                _ => self.anime4k(&base, src, s.anime_size),
            };
            match made {
                Ok(t) => drawn = Some(t),
                Err(e) if self.gpu.lost() => return Err(e),
                // Its many pictures found no room on the graphics card. Something smaller does the work.
                Err(e) => {
                    note = format!("\nUsed instead of the AI upscaler: {e}");
                    (self.anime_error, mode) = (Some((s.anime_size, e.to_string())), Upscaler::Fsr);
                }
            }
        }
        let g = self.gpu.clone();
        let dims = [src.0 as f32, src.1 as f32, out.0 as f32, out.1 as f32];
        let name = match mode {
            Upscaler::Off | Upscaler::Bilinear => {
                self.scale(&base, up, false);
                "Bilinear"
            }
            Upscaler::Lanczos | Upscaler::DriverAi => {
                self.scale(&base, up, true);
                "Lanczos"
            }
            Upscaler::Fsr => {
                // FSR 1 is designed for up to 2x per axis; beyond that Lanczos finishes the job.
                let mid = (out.0.min(src.0 * 2), out.1.min(src.1 * 2));
                let t = self.temp("easu", mid)?;
                g.run(&self.sh.easu, &[&base], &t, &Cb::default().f(&[dims[0], dims[1], mid.0 as f32, mid.1 as f32, 0.0]).0, mid, G8);
                let cb = Cb::default().f(&[dims[0], dims[1], mid.0 as f32, mid.1 as f32, 2.0 * (1.0 - s.upscale_sharpness)]);
                if mid == out {
                    g.run(&self.sh.rcas, &[&t], up, &cb.0, mid, G8);
                } else {
                    let r = self.temp("rcas", mid)?;
                    g.run(&self.sh.rcas, &[&t], &r, &cb.0, mid, G8);
                    self.scale(&r, up, true);
                }
                "AMD FSR 1"
            }
            Upscaler::Nis => {
                let mid = (out.0.min(src.0 * 2), out.1.min(src.1 * 2));
                let direct = mid == out;
                let t = if direct { up.clone() } else { self.temp("nis", mid)? };
                let srvs = [base.srv.clone(), self.coef[0].srv.clone(), self.coef[1].srv.clone()];
                g.run_views(&self.sh.nis, &srvs, &t, &nis_cb(src, mid, s.upscale_sharpness).0, mid, (32, 24));
                if !direct {
                    self.scale(&t, up, true);
                }
                "NVIDIA Image Scaling"
            }
            Upscaler::Anime4k => {
                self.scale(drawn.as_ref().unwrap_or(&base), up, true);
                "Anime4K"
            }
        };
        if bigger && s.upscaler != Upscaler::Off {
            self.upscale_status = if note.is_empty() { format!("Active  \u{b7}  {}", enlarged(src, out)) } else { format!("{name}  \u{b7}  {}{note}", enlarged(src, out)) };
        }
        Ok(())
    }

    fn driver_scale(&mut self, f: &VideoFrame, up: &Tex, _src: Size, out: Size, s: &Settings, cleaning: bool) -> Result<()> {
        if let Some(e) = &self.driver_error {
            anyhow::bail!("{e}");
        }
        let size = (f.w, f.h);
        if !self.driver.as_ref().is_some_and(|d| d.matches(size, out, &f.color, s.true_colors)) {
            self.driver = None;
            match DriverScaler::new(&self.gpu, size, out, &f.color, s.true_colors) {
                Ok(d) => self.driver = Some(d),
                Err(e) => {
                    self.driver_error = Some(e.to_string());
                    return Err(e);
                }
            }
        }
        let g = self.gpu.clone();
        let d = self.driver.as_ref().unwrap();
        let mut color = f.color;
        let input = match &d.fixed {
            Some(planes) => {
                color.ten_bit = false;
                for (from, to) in [&f.y, &f.c].into_iter().zip(planes) {
                    let cb = Cb::default().f(&[to.w as f32, to.h as f32]);
                    g.run_views(&self.sh.narrow, &[Some(from.clone())], to, &cb.0, (to.w, to.h), G8);
                }
                &planes[0].tex
            }
            None => &f.tex,
        };
        // The driver accepts the request even when the feature is switched off, so measure whether it did anything.
        if self.ai_state == AiState::Unknown && f.id % 8 == 1 {
            d.run(&g, input, &color, false)?;
            let off = g.read_rgb8(&d.out.tex)?.2;
            d.run(&g, input, &color, true)?;
            let on = g.read_rgb8(&d.out.tex)?.2;
            let diff: u64 = off.iter().zip(&on).map(|(a, b)| a.abs_diff(*b) as u64).sum();
            self.ai_checks += 1;
            if diff as f64 / off.len() as f64 > 0.02 {
                self.ai_state = AiState::Active;
            } else if self.ai_checks >= 6 {
                self.ai_state = AiState::NoEffect;
            }
        } else if let Err(e) = d.run(&g, input, &color, true) {
            self.driver_error = Some(e.to_string());
            return Err(e);
        }
        let o = d.out.clone();
        if cleaning {
            self.clean(&o, up, s);
        } else {
            self.scale(&o, up, false);
        }
        Ok(())
    }

    /// Something of the graphics driver's own is in use, which keeps memory inside the driver until the device goes.
    pub fn heavy(&self) -> bool {
        self.driver.is_some() || self.nvof.is_some()
    }

    /// The driver's scaler is in use, so it may be what brought the device down.
    pub fn driver_busy(&self) -> bool {
        self.driver.is_some()
    }

    /// Gives up on the driver's scaler until the player is started again.
    pub fn block_driver(&mut self) {
        self.driver = None;
        self.driver_blocked = true;
    }

    /// The driver's motion engine is in use, so it may be what brought the device down.
    pub fn nvof_busy(&self) -> bool {
        self.nvof.is_some()
    }

    /// Gives up on the driver's motion engine until the player is started again.
    pub fn block_nvof(&mut self) {
        self.nvof = None;
        self.nvof_blocked = true;
    }

    /// A network of Anime4K is loaded on first use.
    pub fn load_anime(&mut self, size: AnimeSize) -> Result<()> {
        if self.anime.0 != Some(size) {
            let net = Net::of(size);
            let mut all = vec![];
            for i in 0..=net.layers {
                all.push(self.gpu.compute("anime4k", net.code, &[("PASS", &i.to_string())])?);
            }
            all.push(self.gpu.compute("anime4k d2s", include_str!("../shaders/anime4k/d2s.hlsl"), &[("RGB", if net.outs == 3 { "1" } else { "0" })])?);
            self.anime = (Some(size), all);
            self.anime_tex.clear();
        }
        Ok(())
    }

    fn anime4k(&mut self, input: &Tex, src: Size, size: AnimeSize) -> Result<Tex> {
        self.load_anime(size)?;
        let net = Net::of(size);
        // The textures of the layers, then those of the last pass, then the picture.
        let places = net.first.max(net.layers - net.first) * net.wide;
        if self.anime_tex.first().is_none_or(|t| (t.w, t.h) != src) {
            self.anime_tex.clear();
            // All of them or none: the next picture would look for the rest.
            let mut all = (0..places + net.outs).map(|_| self.gpu.storage(src.0, src.1, RGBA16F)).collect::<Result<Vec<_>>>()?;
            all.push(self.gpu.storage(src.0 * 2, src.1 * 2, RGBA16F)?);
            self.anime_tex = all;
        }
        let (g, t, c) = (&self.gpu, &self.anime_tex, &self.anime.1);
        let layer = |i: usize| {
            // What the last pass does not read makes room for later layers.
            let at = if i < net.first { i } else { i - net.first } * net.wide;
            &t[at..at + net.wide]
        };
        let views = |l: &mut dyn Iterator<Item = &Tex>| l.map(|t| t.srv.clone()).collect::<Vec<_>>();
        for i in 0..net.layers {
            let from = if i == 0 { views(&mut std::iter::once(input)) } else { views(&mut layer(i - 1).iter()) };
            g.run_all(&c[i], &from, &layer(i).iter().collect::<Vec<_>>(), &[], src, G8);
        }
        let last = &t[places..places + net.outs];
        g.run_all(&c[net.layers], &views(&mut (net.first..net.layers).flat_map(layer)), &last.iter().collect::<Vec<_>>(), &[], src, G8);
        let picture = &t[places + net.outs];
        g.run_views(&c[net.layers + 1], &views(&mut [&last[0], input].into_iter().chain(&last[1..])), picture, &[], (src.0 * 2, src.1 * 2), G8);
        Ok(picture.clone())
    }

    fn pyramid(&self, rgb: &Tex, pyr: &mut Vec<Tex>, src: Size) -> Result<()> {
        let (mw, mh) = if self.fast_flow { (960.0, 544.0) } else { (1920.0, 1088.0) };
        // Small pictures are enlarged first: motion is then found to a fraction of their pixels.
        let k = (mw / src.0 as f32).min(mh / src.1 as f32).min(2.0);
        let fit = |v: u32| (((v as f32 * k) as u32 + 8) / 16 * 16).max(16);
        let (w, h) = (fit(src.0), fit(src.1));
        if pyr.first().is_none_or(|t| (t.w, t.h) != (w, h)) {
            pyr.clear();
            let (mut a, mut b) = (w, h);
            loop {
                pyr.push(self.gpu.storage(a, b, R8)?);
                if (pyr.len() >= 3 && a.min(b) <= 40) || pyr.len() >= 7 {
                    break;
                }
                (a, b) = ((a / 2).max(4), (b / 2).max(4));
            }
        }
        for i in 0..pyr.len() {
            let (t, cs, from) = if i == 0 { (&pyr[0], &self.sh.luma, rgb) } else { (&pyr[i], &self.sh.half, &pyr[i - 1]) };
            self.gpu.run(cs, &[from], t, &Cb::default().f(&[t.w as f32, t.h as f32, 0.0, 0.0]).0, (t.w, t.h), G8);
        }
        Ok(())
    }

    fn estimate(&mut self, a: usize, b: usize, mode: FrameGen) -> Result<()> {
        let ids = (self.slots[a].frame.id, self.slots[b].frame.id);
        let (pa, pb) = (self.slots[a].pyr.clone(), self.slots[b].pyr.clone());
        let (w, h) = (pa[0].w, pa[0].h);
        let mut used = mode;
        if self.nvof_blocked && self.nvof_error.is_none() {
            self.nvof_error = Some("the graphics driver stopped responding".into());
        }
        if mode == FrameGen::NvFlow && self.nvof_error.is_none() && !self.nvof.as_ref().is_some_and(|n| (n.w, n.h, n.fast) == (w, h, self.fast_flow)) {
            self.nvof = None;
            match NvOf::new(&self.gpu, w, h, self.fast_flow) {
                Ok(n) => self.nvof = Some(n),
                Err(e) => self.nvof_error = Some(e.to_string()),
            }
        }
        if mode == FrameGen::NvFlow && self.nvof_error.is_some() {
            used = FrameGen::Motion;
        }
        if self.flow.as_ref().is_some_and(|f| (f.ids, f.used, f.size) == (ids, used, (w, h))) {
            return Ok(());
        }
        let g = self.gpu.clone();
        let cell = if used == FrameGen::NvFlow { 4 } else { 8 };
        let grid = (w.div_ceil(cell), h.div_ceil(cell));
        if !self.flow.as_ref().is_some_and(|f| (f.fa.w, f.fa.h) == grid) {
            self.flow = Some(Flow {
                fa: g.storage(grid.0, grid.1, RG16F)?,
                fb: g.storage(grid.0, grid.1, RG16F)?,
                cut: g.storage(1, 1, DXGI_FORMAT_R16_FLOAT)?,
                vec: g.storage(w.div_ceil(VECTOR_CELL), h.div_ceil(VECTOR_CELL), RGBA16F)?,
                ids: (0, 0),
                used,
                size: (w, h),
            });
        }
        let gf = [grid.0 as f32, grid.1 as f32];
        let raw = if used == FrameGen::NvFlow {
            let o = [self.temp_as("flow", 0, grid, RG16F)?, self.temp_as("flow", 1, grid, RG16F)?];
            self.nvof.as_ref().unwrap().run(&g, &pa[0], &pb[0]).map(|(x, y)| {
                for (t, d) in [(x, &o[0]), (y, &o[1])] {
                    g.run(&self.sh.nvof, &[t], d, &Cb::default().f(&[w as f32, h as f32, gf[0], gf[1]]).0, grid, G8);
                }
                o.clone()
            })
        } else {
            Ok([self.block_match(&pa, &pb, 0)?, self.block_match(&pb, &pa, 1)?])
        };
        let raw = match raw {
            Ok(r) => r,
            Err(e) => {
                // One failure switches this file to the shader path instead of retrying every frame.
                self.nvof_error = Some(e.to_string());
                self.nvof = None;
                return self.estimate(a, b, mode);
            }
        };
        let fl = self.flow.as_mut().unwrap();
        let k = if used == FrameGen::NvFlow { 1.0 } else { 2.0 };
        for (r, d) in [(&raw[0], &fl.fa), (&raw[1], &fl.fb)] {
            let cb = Cb::default().f(&[w as f32, h as f32, gf[0], gf[1]]).u(&[0]).f(&[0.0, k, k]);
            g.run(&self.sh.median, &[r], d, &cb.0, grid, G8);
        }
        g.run(&self.sh.cut, &[&pa[0], &pb[0], &fl.fa], &fl.cut, &Cb::default().f(&[w as f32, h as f32, gf[0], gf[1]]).0, (1, 1), (1, 1));
        (fl.ids, fl.used, fl.size) = (ids, used, (w, h));
        self.fg_status = match (mode, used, &self.nvof_error) {
            (_, FrameGen::NvFlow, _) => format!("Active  \u{b7}  motion field {w} \u{d7} {h}"),
            (FrameGen::NvFlow, _, Some(e)) => format!("Motion Interpolation in use: NVIDIA Optical Flow is unavailable ({e})"),
            _ => format!("Active  \u{b7}  motion field {w} \u{d7} {h}"),
        };
        Ok(())
    }

    /// Hierarchical block matching from the smallest pyramid level up to half resolution.
    fn block_match(&mut self, a: &[Tex], b: &[Tex], direction: u32) -> Result<Tex> {
        let g = self.gpu.clone();
        let mut prev: Option<Tex> = None;
        for l in (1..a.len()).rev() {
            let (w, h) = (a[l].w, a[l].h);
            let grid = (w.div_ceil(4), h.div_ceil(4));
            let out = self.temp_as("match", direction * 16 + l as u32, grid, RG16F)?;
            let cb = Cb::default().f(&[w as f32, h as f32, grid.0 as f32, grid.1 as f32]).u(&[prev.is_some() as u32]).f(&[0.0015, 1.0, 1.0]);
            let mut srv = vec![a[l].srv.clone(), b[l].srv.clone()];
            srv.push(prev.as_ref().and_then(|p| p.srv.clone()));
            g.run_views(&self.sh.matching, &srv, &out, &cb.0, grid, G8);
            prev = Some(out);
        }
        Ok(prev.unwrap())
    }

    /// The picture for this moment. `next` and `t` (0..1) are given when an in-between frame is wanted.
    pub fn picture(&mut self, cur: &Arc<VideoFrame>, next: Option<(&Arc<VideoFrame>, f32)>, rot: u32, out: Size, s: &Settings) -> Result<(Tex, Tex)> {
        self.pq = self.hdr.is_some() && cur.color.transfer != 0;
        self.trim(s);
        let keep = [cur.id, next.map_or(0, |n| n.0.id)];
        let a = self.slot(cur, rot, out, s, &keep)?;
        let Some((n, t)) = next else {
            return Ok((self.slots[a].up.clone(), self.slots[a].rgb.clone()));
        };
        self.slot(n, rot, out, s, &keep)?;
        let a = self.slots.iter().position(|x| x.frame.id == cur.id).unwrap();
        let b = self.slots.iter().position(|x| x.frame.id == n.id).unwrap();
        let orig = self.slots[a].rgb.clone();
        // Another size, shape or kind of light: a new part of a recording begins, and nothing lies between the two.
        let kind = |x: &Slot| (x.rgb.w, x.rgb.h, x.frame.aspect, x.frame.color.transfer);
        if kind(&self.slots[a]) != kind(&self.slots[b]) {
            return Ok((self.slots[a].up.clone(), orig));
        }
        if s.framegen != FrameGen::Blend {
            self.estimate(a, b, s.framegen)?; // ready before it is needed, so the work is spread evenly
        } else {
            self.fg_status = "Active".into();
        }
        if t <= 0.001 {
            return Ok((self.slots[a].up.clone(), orig));
        }
        if t >= 0.999 {
            return Ok((self.slots[b].up.clone(), orig));
        }
        let g = self.gpu.clone();
        if !self.synth.as_ref().is_some_and(|x| (x.w, x.h) == out) {
            self.synth = Some(g.storage(out.0, out.1, PICTURE)?);
        }
        let dst = self.synth.clone().unwrap();
        let key = format!("{} {} {t} {:?} {} {}", cur.id, n.id, s.framegen, self.slots[a].key, self.slots[b].key);
        if key == self.synth_key {
            return Ok((dst, orig));
        }
        self.synth_key = key;
        self.made += 1;
        let (sa, sb) = (&self.slots[a], &self.slots[b]);
        if s.framegen == FrameGen::Blend {
            let cb = Cb::default().f(&[1.0, 1.0, out.0 as f32, out.1 as f32, 1.0, 1.0, t]).u(&[0]);
            g.run(&self.sh.warp, &[&sa.up, &sb.up], &dst, &cb.0, out, G8);
            return Ok((dst, orig));
        }
        let (pa, pb) = (sa.pyr[0].clone(), sb.pyr[0].clone());
        let (ua, ub) = (sa.up.clone(), sb.up.clone());
        let f = self.flow.as_ref().unwrap();
        let (vec, fa, fb, cut) = (f.vec.clone(), f.fa.clone(), f.fb.clone(), f.cut.clone());
        let (w, h) = (pa.w as f32, pa.h as f32);
        let grid = (vec.w, vec.h);
        let other = self.temp_as("vectors", 0, grid, RGBA16F)?;
        let cb = Cb::default().f(&[w, h, out.0 as f32, out.1 as f32, grid.0 as f32, grid.1 as f32, t]).u(&[1]);
        g.run(&self.sh.project, &[&pa, &pb, &fa, &fb], &vec, &cb.0, grid, G8);
        g.run(&self.sh.refine, &[&pa, &pb, &vec, &fa, &fb], &other, &cb.0, grid, G8);
        g.run(&self.sh.refine, &[&pa, &pb, &other, &fa, &fb], &vec, &cb.0, grid, G8);
        g.run(&self.sh.warp, &[&ua, &ub, &vec, &fa, &fb, &cut], &dst, &cb.0, out, G8);
        Ok((dst, orig))
    }

    /// The picture made last as an ordinary screen shows it, for files.
    pub fn plain(&self, t: &Tex, s: &Settings) -> Result<Tex> {
        if !self.pq {
            return Ok(t.clone());
        }
        let to = self.gpu.storage(t.w, t.h, RGBA16F)?;
        self.gpu.run(&self.sh.tone, &[t], &to, &Cb::default().f(&[t.w as f32, t.h as f32, s.hdr_peak / 203.0, 0.0]).0, (t.w, t.h), G8);
        Ok(to)
    }

    /// A reduced 8-bit copy of the picture made last, `width` pixels wide.
    pub fn small(&mut self, t: &Tex, width: u32, s: &Settings) -> Result<(u32, u32, Vec<u8>)> {
        let t = &self.plain(t, s)?;
        let size = |w: u32| (w, (w * t.h / t.w.max(1)).max(1));
        let mut from = t.clone();
        // One pass can shrink to a third without missing pixels.
        while from.w > width * 3 {
            let to = self.gpu.storage(size(from.w / 3).0, size(from.w / 3).1, RGBA16F)?;
            self.scale(&from, &to, true);
            from = to;
        }
        let (w, h) = size(width);
        let to = self.gpu.storage(w, h, RGBA16F)?;
        self.scale(&from, &to, true);
        self.gpu.read_rgb8(&to.tex)
    }

    /// Draws a processed picture into the bound window area.
    pub fn present(&mut self, pic: &Tex, orig: &Tex, rtv: &ID3D11RenderTargetView, rect: (f32, f32, f32, f32), split: f32, s: &Settings) {
        self.seed = self.seed.wrapping_add(1);
        let g = &self.gpu;
        let (peak, white) = self.hdr.unwrap_or((203.0, 203.0));
        let cb = Cb::default()
            .f(&[rect.2, rect.3, s.brightness, s.contrast, s.saturation, s.hue.to_radians(), s.gamma, s.sharpen, split])
            .u(&[self.seed])
            .f(&[s.hdr_peak, peak, white])
            .u(&[self.pq as u32]);
        unsafe {
            g.set_constants(&cb.0);
            let c = &g.ctx;
            c.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.RSSetState(None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: rect.0, TopLeftY: rect.1, Width: rect.2, Height: rect.3, MinDepth: 0.0, MaxDepth: 1.0 }]));
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.sh.vs, None);
            c.PSSetShader(&self.sh.ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(g.constants().clone())]));
            c.PSSetSamplers(0, Some(&[Some(g.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[pic.srv.clone(), orig.srv.clone()]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None, None]));
        }
    }
}

fn convert_cb(f: &VideoFrame, rot: u32, src: Size, s: &Settings, keep: bool) -> Cb {
    let c = &f.color;
    let (kr, kb) = if c.bt2020 { (0.2627, 0.0593) } else if c.bt601 { (0.299, 0.114) } else { (0.2126, 0.0722) };
    let kg = 1.0 - kr - kb;
    let max = if c.ten_bit { 1023.0f32 } else { 255.0 };
    let q = if c.ten_bit { 4.0 } else { 1.0 };
    let (yo, ys, cs) = if c.full_range { (0.0, 1.0, 1.0) } else { (16.0 * q / max, max / (219.0 * q), max / (224.0 * q)) };
    let co = 128.0 * q / max;
    let row = |u: f32, v: f32| [ys, u * cs, v * cs, -yo * ys - co * cs * (u + v)];
    let r = row(0.0, 2.0 * (1.0 - kr));
    let g = row(-2.0 * kb * (1.0 - kb) / kg, -2.0 * kr * (1.0 - kr) / kg);
    let b = row(2.0 * (1.0 - kb), 0.0);
    Cb::default()
        .f(&r)
        .f(&g)
        .f(&b)
        .f(&[src.0 as f32, src.1 as f32, 2.0 / f.tex_w as f32, 2.0 / f.tex_h as f32])
        .f(&[if c.ten_bit { 65535.0 / 65472.0 } else { 1.0 }])
        .u(&[c.transfer, c.bt2020 as u32, (f.interlaced && s.deinterlace) as u32])
        .f(&[s.hdr_peak / 203.0])
        .u(&[rot, f.w, f.h, keep as u32])
}

fn nis_cb(src: Size, dst: Size, sharp: f32) -> Cb {
    let sl = sharp.clamp(0.0, 1.0) - 0.5;
    let (max_s, min_s, lim) = if sl >= 0.0 { (1.25, 1.25, 1.25) } else { (1.75, 1.0, 1.0) };
    let (smin, smax) = ((0.4 + sl * min_s * 1.2f32).max(0.0), 1.6 + sl * max_s * 1.8);
    let (lmin, lmax) = ((0.14 + sl * lim * 0.32f32).max(0.1), 0.5 + sl * lim * 0.6);
    Cb::default()
        .f(&[2.0 * 1127.0 / 1024.0, 64.0 / 1024.0, 2.0, 1.0 / 8.0])
        .f(&[1.0, 1.0 / 255.0, 0.45, 1.0 / 0.45])
        .f(&[smin, smax - smin, lmin, lmax - lmin])
        .f(&[src.0 as f32 / dst.0 as f32, src.1 as f32 / dst.1 as f32])
        .f(&[1.0 / dst.0 as f32, 1.0 / dst.1 as f32, 1.0 / src.0 as f32, 1.0 / src.1 as f32])
        .u(&[0, 0, src.0, src.1, 0, 0, dst.0, dst.1])
        .f(&[0.0, 0.0])
}

fn coef_tex(g: &Gpu, data: &[f32; 512]) -> Result<Tex> {
    let t = g.texture(2, 64, DXGI_FORMAT_R32G32B32A32_FLOAT, D3D11_BIND_SHADER_RESOURCE)?;
    unsafe { g.ctx.UpdateSubresource(&t.tex, 0, None, data.as_ptr() as _, 32, 0) };
    Ok(t)
}
