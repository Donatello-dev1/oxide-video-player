//! `rust-video-player --selftest <60fps clip> <same clip at lower resolution> <output folder>`
//! Measures picture quality against ground truth instead of trusting that a mode "looks better".
use crate::gpu::Gpu;
use crate::media::{Media, Prepared, VideoFrame};
use crate::pipeline::Pipeline;
use crate::settings::{AnimeSize, FrameGen, Settings, Upscaler};
use anyhow::{bail, Result};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn save_png(path: &std::path::Path, w: u32, h: u32, rgb: &[u8]) -> Result<()> {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header()?.write_image_data(rgb)?;
    Ok(())
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let e: u64 = a.iter().zip(b).map(|(x, y)| (*x as i64 - *y as i64).pow(2) as u64).sum();
    10.0 * (255.0f64 * 255.0 / (e as f64 / a.len() as f64).max(1e-9)).log10()
}

struct Reader(Media);
impl Reader {
    fn next(&self) -> Result<Option<Arc<VideoFrame>>> {
        let t = Instant::now();
        loop {
            if let Some(f) = self.0.shared.frames.lock().unwrap().pop_front() {
                self.0.shared.frames_taken();
                return Ok(Some(f));
            }
            if let Some(e) = self.0.shared.error.lock().unwrap().take() {
                bail!("{e}");
            }
            if self.0.shared.video_eof.load(SeqCst) {
                return Ok(None);
            }
            if t.elapsed() > Duration::from_secs(20) {
                bail!("timed out waiting for a frame");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

pub fn run(full: &str, small: &str, dir: &str) -> Result<()> {
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir)?;
    let gpu = Arc::new(Gpu::new()?);
    println!("GPU: {}", gpu.name);
    let t = Instant::now();
    let mut p = Pipeline::new(gpu.clone())?;
    println!("shaders compiled in {:.1}s", t.elapsed().as_secs_f32());

    let open = |u: &str, hw| -> Result<Reader> { Ok(Reader(Prepared::new(u, &gpu, hw, false, Default::default())?.start(None)?)) };
    let r = open(full, true)?;
    let mut frames = vec![];
    let count = 121;
    let t = Instant::now();
    while frames.len() < count {
        let Some(f) = r.next()? else { break };
        frames.push(f);
    }
    println!(
        "decoded {} frames {}x{} in {:.2}s, GPU decoding: {}",
        frames.len(), frames[0].w, frames[0].h, t.elapsed().as_secs_f32(), r.0.shared.hw_active.load(SeqCst)
    );
    let size = (frames[0].w, frames[0].h);
    let base = Settings { upscaler: Upscaler::Bilinear, ..Default::default() };
    let show = |p: &mut Pipeline, f: &Arc<VideoFrame>| -> Result<Vec<u8>> {
        let t = p.picture(f, None, 0, size, &base)?.0;
        Ok(gpu.read_rgb8(&t.tex)?.2)
    };

    println!("\nFrame generation: rebuild every odd frame from its neighbours (higher PSNR is better)");
    let truth: Vec<Vec<u8>> = (1..frames.len() - 1).step_by(2).map(|i| show(&mut p, &frames[i])).collect::<Result<_>>()?;
    let mut sum = 0.0;
    for (k, i) in (1..frames.len() - 1).step_by(2).enumerate() {
        sum += psnr(&show(&mut p, &frames[i - 1])?, &truth[k]);
    }
    println!("  {:<28} {:.2} dB", "Off (previous frame held)", sum / truth.len() as f64);
    let pick = truth.len() / 2;
    save_png(&dir.join("fg_truth.png"), size.0, size.1, &truth[pick])?;
    for (name, mode, fast) in [
        ("Blend", FrameGen::Blend, false),
        ("Motion", FrameGen::Motion, false),
        ("Motion fast", FrameGen::Motion, true),
        ("NvFlow", FrameGen::NvFlow, false),
        ("NvFlow fast", FrameGen::NvFlow, true),
    ] {
        p.fast_flow = fast;
        let s = Settings { framegen: mode, ..base.clone() };
        p.reset();
        let mut sum = 0.0;
        for (k, i) in (1..frames.len() - 1).step_by(2).enumerate() {
            let t = p.picture(&frames[i - 1], Some((&frames[i + 1], 0.5)), 0, size, &s)?.0;
            let img = gpu.read_rgb8(&t.tex)?.2;
            sum += psnr(&img, &truth[k]);
            if k == pick {
                save_png(&dir.join(format!("fg_{name}.png")), size.0, size.1, &img)?;
            }
        }
        // Cost of one new source pair plus three synthesised frames, GPU finished.
        let n = 20;
        let t = Instant::now();
        let mut last = None;
        for i in 0..n {
            for ph in [0.25, 0.5, 0.75] {
                last = Some(p.picture(&frames[i * 2], Some((&frames[i * 2 + 2], ph)), 0, size, &s)?.0);
            }
        }
        gpu.read_rgb8(&last.unwrap().tex)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0 / (n * 3) as f64;
        println!("  {name:<28} {:.2} dB   {ms:.2} ms per shown frame   [{}]", sum / truth.len() as f64, p.fg_status);
    }

    println!("\nUpscaling {small} back to {}x{}", size.0, size.1);
    let r = open(small, true)?;
    let mut lows = vec![];
    while lows.len() < 49 {
        let Some(f) = r.next()? else { break };
        lows.push(f);
    }
    p.reset();
    let truth: Vec<_> = lows.iter().step_by(8).enumerate().map(|(k, _)| show(&mut p, &frames[k * 8])).collect::<Result<_>>()?;
    save_png(&dir.join("up_truth.png"), size.0, size.1, &truth[3])?;
    for u in [Upscaler::Bilinear, Upscaler::Lanczos, Upscaler::Fsr, Upscaler::Nis, Upscaler::Anime4k, Upscaler::DriverAi] {
        p.reset();
        let s = Settings { upscaler: u, ..base.clone() };
        if u == Upscaler::DriverAi {
            for f in &lows {
                p.picture(f, None, 0, size, &s)?; // let the effect check settle
            }
        }
        let mut sum = 0.0;
        for (k, f) in lows.iter().step_by(8).enumerate() {
            let t = p.picture(f, None, 0, size, &s)?.0;
            let img = gpu.read_rgb8(&t.tex)?.2;
            sum += psnr(&img, &truth[k]);
            if k == 3 {
                save_png(&dir.join(format!("up_{u:?}.png")), size.0, size.1, &img)?;
            }
        }
        let t = Instant::now();
        let mut last = None;
        for f in lows.iter().take(40) {
            last = Some(p.picture(f, None, 0, size, &s)?.0);
        }
        gpu.read_rgb8(&last.unwrap().tex)?;
        println!("  {:<10} {:.2} dB   {:.2} ms per frame   [{}]", format!("{u:?}"), sum / truth.len() as f64, t.elapsed().as_secs_f64() * 25.0, p.upscale_status);
    }
    Ok(())
}

/// Root-mean-square error of the worst hundredth of 8x8 blocks: what the eye notices as damage.
fn damage(a: &[u8], b: &[u8], w: usize) -> f64 {
    let h = a.len() / 3 / w;
    let mut blocks = Vec::with_capacity(w * h / 64);
    for by in 0..h / 8 {
        for bx in 0..w / 8 {
            let mut e = 0u64;
            for y in by * 8..by * 8 + 8 {
                let i = (y * w + bx * 8) * 3;
                e += a[i..i + 24].iter().zip(&b[i..i + 24]).map(|(x, y)| (*x as i64 - *y as i64).pow(2) as u64).sum::<u64>();
            }
            blocks.push(e);
        }
    }
    blocks.sort_unstable_by(|a, b| b.cmp(a));
    let n = (blocks.len() / 100).max(1);
    (blocks[..n].iter().sum::<u64>() as f64 / (n * 192) as f64).sqrt()
}

/// Removes the frames between every `step`-th one, rebuilds them and compares with the originals.
pub fn frame_generation(step: usize, shaders: &str, files: Vec<String>) -> Result<()> {
    let gpu = Arc::new(Gpu::new()?);
    let mut p = Pipeline::new(gpu.clone())?;
    if shaders != "-" {
        p.load_motion_shaders(std::path::Path::new(shaders))?;
    }
    let modes = [("Hold", FrameGen::Off), ("Blend", FrameGen::Blend), ("Motion", FrameGen::Motion), ("NvFlow", FrameGen::NvFlow)];
    let mut total = vec![(0.0, 0.0); modes.len()];
    println!("{:<14}{}", "PSNR / damage", modes.iter().map(|m| format!("{:>16}", m.0)).collect::<String>());
    for f in &files {
        let r = Reader(Prepared::new(f, &gpu, true, false, Default::default())?.start(None)?);
        let mut frames = vec![];
        while frames.len() < 40 * step + 1 {
            let Some(x) = r.next()? else { break };
            frames.push(x);
        }
        let size = (frames[0].w, frames[0].h);
        let base = Settings { upscaler: Upscaler::Bilinear, ..Default::default() };
        let mut line = format!("{:<14}", std::path::Path::new(f).file_stem().unwrap_or_default().to_string_lossy());
        for (m, (_, mode)) in modes.iter().enumerate() {
            p.reset();
            let s = Settings { framegen: *mode, ..base.clone() };
            let (mut q, mut d, mut n) = (0.0, 0.0, 0.0);
            for i in (0..frames.len() - step).step_by(step) {
                for k in 1..step {
                    let next = (*mode != FrameGen::Off).then_some((&frames[i + step], k as f32 / step as f32));
                    let got = gpu.read_rgb8(&p.picture(&frames[i], next, 0, size, &s)?.0.tex)?.2;
                    let want = gpu.read_rgb8(&p.picture(&frames[i + k], None, 0, size, &base)?.0.tex)?.2;
                    q += psnr(&got, &want);
                    d += damage(&got, &want, size.0 as usize);
                    n += 1.0;
                }
            }
            line += &format!("{:>9.2} /{:>5.1}", q / n, d / n);
            total[m].0 += q / n / files.len() as f64;
            total[m].1 += d / n / files.len() as f64;
        }
        println!("{line}");
    }
    println!("{:<14}{}", "average", total.iter().map(|t| format!("{:>9.2} /{:>5.1}", t.0, t.1)).collect::<String>());
    Ok(())
}

const UPSCALERS: [(&str, Upscaler, AnimeSize); 9] = [
    ("Bilinear", Upscaler::Bilinear, AnimeSize::M),
    ("Lanczos", Upscaler::Lanczos, AnimeSize::M),
    ("Fsr", Upscaler::Fsr, AnimeSize::M),
    ("Nis", Upscaler::Nis, AnimeSize::M),
    ("Anime4k", Upscaler::Anime4k, AnimeSize::M),
    ("DriverAi", Upscaler::DriverAi, AnimeSize::M),
    ("Anime4kL", Upscaler::Anime4k, AnimeSize::L),
    ("Anime4kVL", Upscaler::Anime4k, AnimeSize::VL),
    ("Anime4kUL", Upscaler::Anime4k, AnimeSize::UL),
];

fn luma(rgb: &[u8]) -> Vec<f32> {
    rgb.chunks_exact(3).map(|c| 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32).collect()
}

/// Strength of the edge at every pixel.
fn edges(y: &[f32], w: usize) -> Vec<f32> {
    let h = y.len() / w;
    let mut e = vec![0.0; y.len()];
    for j in 0..h - 1 {
        for i in 0..w - 1 {
            let k = j * w + i;
            e[k] = (y[k + 1] - y[k]).hypot(y[k + w] - y[k]);
        }
    }
    e
}

/// Structural similarity over 8x8 blocks, 1 is identical.
fn ssim(a: &[f32], b: &[f32], w: usize) -> f64 {
    let (mut sum, mut n) = (0.0, 0.0);
    for by in (0..a.len() / w - 7).step_by(4) {
        for bx in (0..w - 7).step_by(4) {
            let (mut sa, mut sb, mut aa, mut bb, mut ab) = (0f64, 0f64, 0f64, 0f64, 0f64);
            for y in by..by + 8 {
                for k in y * w + bx..y * w + bx + 8 {
                    let (p, q) = (a[k] as f64, b[k] as f64);
                    (sa, sb, aa, bb, ab) = (sa + p, sb + q, aa + p * p, bb + q * q, ab + p * q);
                }
            }
            let (ma, mb) = (sa / 64.0, sb / 64.0);
            let (va, vb, c) = (aa / 64.0 - ma * ma, bb / 64.0 - mb * mb, ab / 64.0 - ma * mb);
            sum += (2.0 * ma * mb + 6.5) * (2.0 * c + 58.5) / ((ma * ma + mb * mb + 6.5) * (va + vb + 58.5));
            n += 1.0;
        }
    }
    sum / n
}

/// `--uptest OUTDIR FULL SMALL [FULL SMALL ...]`: enlarges each small clip with every upscaler and compares it with the
/// full one, then enlarges the full one the way it is shown on a 1440-line screen.
pub fn upscalers(dir: &str, files: Vec<String>) -> Result<()> {
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir)?;
    let gpu = Arc::new(Gpu::new()?);
    let mut p = Pipeline::new(gpu.clone())?;
    println!("GPU: {}", gpu.name);
    let read = |u: &str| -> Result<Vec<Arc<VideoFrame>>> {
        let r = Reader(Prepared::new(u, &gpu, true, false, Default::default())?.start(None)?);
        let mut v = vec![];
        while v.len() < 33 {
            let Some(f) = r.next()? else { break };
            v.push(f);
        }
        Ok(v)
    };
    let mut total = vec![[0.0f64; 5]; UPSCALERS.len()];
    let pairs: Vec<_> = files.chunks_exact(2).collect();
    for (n, pair) in pairs.iter().enumerate() {
        let (full, small) = (read(&pair[0])?, read(&pair[1])?);
        let size = (full[0].w, full[0].h);
        let w = size.0 as usize;
        let picks: Vec<usize> = (0..full.len().min(small.len())).step_by(8).collect();
        println!("\n{}: {}x{} back to {}x{}", pair[1], small[0].w, small[0].h, size.0, size.1);
        println!("  {:<10}{:>9}{:>9}{:>9}{:>11}{:>12}", "", "PSNR", "edges", "SSIM", "sharpness", "vs bilinear");
        let plain = Settings { upscaler: Upscaler::Bilinear, ..Default::default() };
        let mut truth = vec![];
        for i in &picks {
            let t = gpu.read_rgb8(&p.picture(&full[*i], None, 0, size, &plain)?.0.tex)?.2;
            let y = luma(&t);
            let e = edges(&y, w);
            let mut order = e.clone();
            order.sort_unstable_by(f32::total_cmp);
            truth.push((t, y, e.iter().sum::<f32>(), e.iter().map(|v| *v >= order[order.len() * 9 / 10]).collect::<Vec<bool>>()));
        }
        save_png(&dir.join(format!("{n}_0_truth.png")), size.0, size.1, &truth[truth.len() / 2].0)?;
        let mut base: Vec<Vec<u8>> = vec![];
        for (m, (u, up, net)) in UPSCALERS.iter().enumerate() {
            p.reset();
            let s = Settings { upscaler: *up, anime_size: *net, ..Default::default() };
            for f in &small {
                p.picture(f, None, 0, size, &s)?;
            }
            let mut r = [0.0f64; 5];
            for (k, i) in picks.iter().enumerate() {
                let img = gpu.read_rgb8(&p.picture(&small[*i], None, 0, size, &s)?.0.tex)?.2;
                let (t, ty, sharp, strong) = &truth[k];
                let y = luma(&img);
                let (e, c) = y.iter().zip(ty).zip(strong).filter(|x| *x.1).fold((0.0, 0.0), |(e, c), ((a, b), _)| (e + (*a as f64 - *b as f64).powi(2), c + 1.0));
                if m == 0 {
                    base.push(img.clone());
                }
                let moved = img.iter().zip(&base[k]).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / img.len() as f64;
                let one = [psnr(&img, t), 10.0 * (65025.0 * c / e).log10(), ssim(&y, ty, w), (edges(&y, w).iter().sum::<f32>() / sharp) as f64 * 100.0, moved];
                r.iter_mut().zip(one).for_each(|(a, b)| *a += b / picks.len() as f64);
                if k == truth.len() / 2 {
                    save_png(&dir.join(format!("{n}_{}_{u}.png", m + 1)), size.0, size.1, &img)?;
                }
            }
            total[m].iter_mut().zip(r).for_each(|(a, b)| *a += b / pairs.len() as f64);
            println!("  {:<10}{:>9.2}{:>9.2}{:>9.4}{:>10.0}%{:>12.2}   [{}]", format!("{u}"), r[0], r[1], r[2], r[3], r[4], p.upscale_status);
        }
    }
    println!("\naverage\n  {:<10}{:>9}{:>9}{:>9}{:>11}{:>12}", "", "PSNR", "edges", "SSIM", "sharpness", "vs bilinear");
    for ((u, ..), r) in UPSCALERS.iter().zip(&total) {
        println!("  {:<10}{:>9.2}{:>9.2}{:>9.4}{:>10.0}%{:>12.2}", format!("{u}"), r[0], r[1], r[2], r[3], r[4]);
    }

    let full = read(&pairs[0][0])?;
    if full.is_empty() {
        bail!("no pictures in {}", pairs[0][0]);
    }
    let out = ((1440 * full[0].w / full[0].h) & !1, 1440);
    println!("\nAs watched in full screen: {}x{} to {}x{}", full[0].w, full[0].h, out.0, out.1);
    let mut base: Option<(Vec<u8>, f32)> = None;
    for (m, (u, up, net)) in UPSCALERS.iter().enumerate() {
        p.reset();
        let s = Settings { upscaler: *up, anime_size: *net, ..Default::default() };
        for f in &full {
            p.picture(f, None, 0, out, &s)?;
        }
        let img = gpu.read_rgb8(&p.picture(&full[full.len().min(17) - 1], None, 0, out, &s)?.0.tex)?.2;
        let sharp = edges(&luma(&img), out.0 as usize).iter().sum::<f32>();
        let (b, bs) = base.get_or_insert_with(|| (img.clone(), sharp));
        let moved = img.iter().zip(b.iter()).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / img.len() as f64;
        let t = Instant::now();
        let mut last = None;
        for f in &full {
            last = Some(p.picture(f, None, 0, out, &s)?.0);
        }
        gpu.read_rgb8(&last.unwrap().tex)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0 / full.len() as f64;
        println!("  {:<10} sharpness {:>4.0}% of bilinear, changed by {moved:.2} of 255, {ms:.2} ms   [{}]", format!("{u}"), sharp / *bs * 100.0, p.upscale_status);
        save_png(&dir.join(format!("screen_{}_{u}.png", m + 1)), out.0, out.1, &img)?;
    }
    Ok(())
}
