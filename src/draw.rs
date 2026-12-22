//! Window swapchain, the egui painter, and subtitle text (DirectWrite, so Arabic and other scripts shape correctly).
use crate::gpu::{compile, Cb, Gpu, Tex, RGBA16F};
use crate::subs::{without_sounds, Look, SubImage, SubItem};
use crate::subtrack::Style;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::Vector2;

/// Something to draw on: a window, or a picture for a file.
pub struct Canvas {
    pub rtv: Option<ID3D11RenderTargetView>,
    pub size: (u32, u32),
    picture: Option<Tex>,
}

impl Canvas {
    /// A picture of its own, with opacity.
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let t = gpu.texture(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        let mut rtv = None;
        unsafe { gpu.dev.CreateRenderTargetView(&t.tex, None, Some(&mut rtv))? };
        Ok(Self { rtv, size, picture: Some(t) })
    }

    pub fn picture(&self) -> &ID3D11Texture2D {
        &self.picture.as_ref().expect("made by `new`").tex
    }

    pub fn clear(&self, gpu: &Gpu, color: [f32; 4]) {
        unsafe { gpu.ctx.ClearRenderTargetView(self.rtv.as_ref().unwrap(), &color) }
    }
}

pub struct Screen {
    swap: IDXGISwapChain1,
    /// Where everything is drawn: the window itself, or `scene`.
    canvas: Canvas,
    /// On an HDR screen the window is put together here, in the usual curve going on above white, and turned into light
    /// at the end. So menus and subtitles look as they always do.
    scene: Option<Tex>,
    back: Option<ID3D11RenderTargetView>,
    /// Nits of white while the window shows HDR.
    hdr: Option<f32>,
    /// Pictures that may wait for their refresh.
    pub waiting: u32,
}

impl std::ops::Deref for Screen {
    type Target = Canvas;
    fn deref(&self) -> &Canvas {
        &self.canvas
    }
}
impl std::ops::DerefMut for Screen {
    fn deref_mut(&mut self) -> &mut Canvas {
        &mut self.canvas
    }
}

impl Screen {
    pub fn new(gpu: &Gpu, hwnd: isize, size: (u32, u32)) -> Result<Self> {
        unsafe {
            let d: IDXGIDevice = gpu.dev.cast()?;
            let f: IDXGIFactory2 = d.GetAdapter()?.GetParent()?;
            let swap = f.CreateSwapChainForHwnd(
                &gpu.dev,
                HWND(hwnd as _),
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0.max(1),
                    Height: size.1.max(1),
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 4,
                    Scaling: DXGI_SCALING_NONE,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    ..Default::default()
                },
                None,
                None,
            )?;
            let _ = f.MakeWindowAssociation(HWND(hwnd as _), DXGI_MWA_NO_ALT_ENTER);
            let mut s = Self { swap, canvas: Canvas { rtv: None, size, picture: None }, scene: None, back: None, hdr: None, waiting: 1 };
            s.view(gpu)?;
            Ok(s)
        }
    }

    fn view(&mut self, gpu: &Gpu) -> Result<()> {
        unsafe {
            let b: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let mut v = None;
            gpu.dev.CreateRenderTargetView(&b, None, Some(&mut v))?;
            if self.hdr.is_none() {
                self.rtv = v;
                return Ok(());
            }
            let t = gpu.texture(self.size.0.max(1), self.size.1.max(1), RGBA16F, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
            let mut r = None;
            gpu.dev.CreateRenderTargetView(&t.tex, None, Some(&mut r))?;
            (self.back, self.rtv, self.scene) = (v, r, Some(t));
            Ok(())
        }
    }

    /// Switches the window to HDR with white of so many nits, or back.
    pub fn set_hdr(&mut self, gpu: &Gpu, white: Option<f32>) -> Result<()> {
        if white.is_some() == self.hdr.is_some() {
            self.hdr = white;
            return Ok(());
        }
        let before = std::mem::replace(&mut self.hdr, white);
        // Tried again with the next frame if it fails.
        self.switch(gpu, white).inspect_err(|_| self.hdr = before)
    }

    fn switch(&mut self, gpu: &Gpu, white: Option<f32>) -> Result<()> {
        let (format, space) = if white.is_some() { (RGBA16F, DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709) } else { (DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709) };
        self.rebuild(gpu, self.size, format)?;
        unsafe { self.swap.cast::<IDXGISwapChain3>()?.SetColorSpace1(space)? };
        Ok(())
    }

    fn rebuild(&mut self, gpu: &Gpu, size: (u32, u32), format: DXGI_FORMAT) -> Result<()> {
        unsafe {
            gpu.ctx.OMSetRenderTargets(None, None);
            (self.rtv, self.back, self.scene) = (None, None, None);
            gpu.ctx.Flush();
            self.swap.ResizeBuffers(0, size.0.max(1), size.1.max(1), format, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.size = size;
        self.view(gpu)
    }

    pub fn resize(&mut self, gpu: &Gpu, size: (u32, u32)) -> Result<()> {
        if size == self.size || size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        self.rebuild(gpu, size, DXGI_FORMAT_UNKNOWN)
    }

    /// Makes what is drawn on once more if switching to HDR or another size failed half way.
    pub fn ready(&mut self, gpu: &Gpu) -> Result<()> {
        if self.rtv.is_none() { self.view(gpu) } else { Ok(()) }
    }

    /// For tests: as after such a failure.
    pub fn lose(&mut self) {
        (self.rtv, self.back, self.scene) = (None, None, None);
    }

    pub fn capture(&self, gpu: &Gpu) -> Result<(u32, u32, Vec<u8>)> {
        if let Some(t) = &self.scene {
            return gpu.read_rgb8(&t.tex);
        }
        gpu.read_rgb8(&unsafe { self.swap.GetBuffer::<ID3D11Texture2D>(0)? })
    }

    /// Light in nits that an HDR screen is sent at these places, for tests.
    pub fn nits(&self, gpu: &Gpu, at: &[(u32, u32)]) -> Result<Vec<[f32; 3]>> {
        if self.hdr.is_none() {
            return Ok(vec![]);
        }
        let (w, h, bpp, px) = gpu.read_back(&unsafe { self.swap.GetBuffer::<ID3D11Texture2D>(0)? })?;
        let one = |x: u32, y: u32, c: usize| {
            let i = (y.min(h - 1) * w + x.min(w - 1)) as usize * bpp + c * 2;
            crate::gpu::half_to_f32(u16::from_le_bytes([px[i], px[i + 1]])) * 80.0
        };
        Ok(at.iter().map(|(x, y)| [0, 1, 2].map(|c| one(*x, *y, c))).collect())
    }

    /// How many finished pictures may wait for their refresh. More of them carry playback over a moment in which the
    /// GPU is busy, at the price of a later answer to the mouse.
    pub fn set_waiting(&mut self, gpu: &Gpu, n: u32) {
        if self.waiting != n {
            self.waiting = n;
            let _ = unsafe { gpu.dev.cast::<IDXGIDevice1>().and_then(|d| d.SetMaximumFrameLatency(n)) };
        }
    }

    /// Number of the last present, and for the newest one known to be on the screen its number and the refresh it came in.
    pub fn shown(&self) -> Option<(u32, u32, u32)> {
        let mut s = DXGI_FRAME_STATISTICS::default();
        unsafe {
            self.swap.GetFrameStatistics(&mut s).ok()?;
            Some((self.swap.GetLastPresentCount().ok()?, s.PresentCount, s.PresentRefreshCount))
        }
    }

    /// Returns false while the window is hidden, so the caller can idle.
    pub fn present(&self) -> Result<bool> {
        let r = unsafe { self.swap.Present(1, DXGI_PRESENT(0)) };
        r.ok()?;
        Ok(r.0 != 0x087A0001) // DXGI_STATUS_OCCLUDED
    }
}

pub struct Painter {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    /// Turns a window put together for an HDR screen into light.
    last: (ID3D11VertexShader, ID3D11PixelShader),
    layout: ID3D11InputLayout,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    vb: Option<(ID3D11Buffer, usize)>,
    ib: Option<(ID3D11Buffer, usize)>,
    tex: HashMap<egui::TextureId, Tex>,
}

const VERTEX: u32 = std::mem::size_of::<egui::epaint::Vertex>() as u32;

impl Painter {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let src = &crate::pipeline::lit(include_str!("../shaders/present.hlsl"));
        let def = [("PASS_UI", "1")];
        let end = [("PASS_SCREEN", "1")];
        let (ev, ep) = (compile("screen", src, "vs", "vs_5_0", &end)?, compile("screen", src, "ps", "ps_5_0", &end)?);
        let (v, p) = (compile("ui", src, "vs", "vs_5_0", &def)?, compile("ui", src, "ps", "ps_5_0", &def)?);
        let el = |name: windows::core::PCSTR, format, at| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            Format: format,
            AlignedByteOffset: at,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            ..Default::default()
        };
        unsafe {
            let (mut vs, mut ps, mut layout, mut blend, mut raster) = (None, None, None, None, None);
            gpu.dev.CreateVertexShader(&v, None, Some(&mut vs))?;
            gpu.dev.CreatePixelShader(&p, None, Some(&mut ps))?;
            let (mut lv, mut lp) = (None, None);
            gpu.dev.CreateVertexShader(&ev, None, Some(&mut lv))?;
            gpu.dev.CreatePixelShader(&ep, None, Some(&mut lp))?;
            gpu.dev.CreateInputLayout(
                &[
                    el(windows::core::s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
                    el(windows::core::s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 8),
                    el(windows::core::s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, 16),
                ],
                &v,
                Some(&mut layout),
            )?;
            let mut b = D3D11_BLEND_DESC::default();
            b.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            gpu.dev.CreateBlendState(&b, Some(&mut blend))?;
            gpu.dev.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    ScissorEnable: true.into(),
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            Ok(Self {
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                last: (lv.unwrap(), lp.unwrap()),
                layout: layout.unwrap(),
                blend: blend.unwrap(),
                raster: raster.unwrap(),
                vb: None,
                ib: None,
                tex: HashMap::new(),
            })
        }
    }

    fn buffer(gpu: &Gpu, slot: &mut Option<(ID3D11Buffer, usize)>, data: &[u8], bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
        unsafe {
            if slot.as_ref().is_none_or(|b| b.1 < data.len()) {
                let size = data.len().next_power_of_two().max(4096);
                let mut b = None;
                gpu.dev.CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: size as u32,
                        Usage: D3D11_USAGE_DYNAMIC,
                        BindFlags: bind.0 as u32,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut b),
                )?;
                *slot = Some((b.unwrap(), size));
            }
            let b = slot.as_ref().unwrap().0.clone();
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx.Map(&b, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), m.pData as *mut u8, data.len());
            gpu.ctx.Unmap(&b, 0);
            Ok(b)
        }
    }

    fn begin(&self, gpu: &Gpu, screen: &Canvas, points: (f32, f32)) {
        unsafe {
            gpu.set_constants(&Cb::default().f(&[points.0, points.1, 0.0, 0.0]).0);
            let c = &gpu.ctx;
            c.OMSetRenderTargets(Some(&[screen.rtv.clone()]), None);
            c.OMSetBlendState(&self.blend, None, u32::MAX);
            c.RSSetState(&self.raster);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: screen.size.0 as f32, Height: screen.size.1 as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.IASetInputLayout(&self.layout);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.VSSetConstantBuffers(0, Some(&[Some(gpu.constants().clone())]));
            c.PSSetShader(&self.ps, None);
            c.PSSetSamplers(0, Some(&[Some(gpu.sampler.clone())]));
        }
    }

    fn draw(&mut self, gpu: &Gpu, verts: &[egui::epaint::Vertex], idx: &[u32], srv: &Option<ID3D11ShaderResourceView>, clip: RECT) -> Result<()> {
        if idx.is_empty() || clip.right <= clip.left || clip.bottom <= clip.top {
            return Ok(());
        }
        let bytes = |p: *const u8, n| unsafe { std::slice::from_raw_parts(p, n) };
        let vb = Self::buffer(gpu, &mut self.vb, bytes(verts.as_ptr() as _, std::mem::size_of_val(verts)), D3D11_BIND_VERTEX_BUFFER)?;
        let ib = Self::buffer(gpu, &mut self.ib, bytes(idx.as_ptr() as _, std::mem::size_of_val(idx)), D3D11_BIND_INDEX_BUFFER)?;
        unsafe {
            let c = &gpu.ctx;
            c.IASetVertexBuffers(0, 1, Some(&Some(vb)), Some(&VERTEX), Some(&0));
            c.IASetIndexBuffer(&ib, DXGI_FORMAT_R32_UINT, 0);
            c.RSSetScissorRects(Some(&[clip]));
            c.PSSetShaderResources(0, Some(&[srv.clone()]));
            c.DrawIndexed(idx.len() as u32, 0, 0);
        }
        Ok(())
    }

    /// The last step for an HDR screen; nothing to do on others.
    pub fn finish(&self, gpu: &Gpu, screen: &Screen) {
        let (Some(scene), Some(back), Some(white)) = (&screen.scene, &screen.back, screen.hdr) else { return };
        unsafe {
            gpu.set_constants(&Cb::default().f(&[white, 0.0, 0.0, 0.0]).0);
            let c = &gpu.ctx;
            c.OMSetRenderTargets(Some(&[Some(back.clone())]), None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.RSSetState(None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: screen.size.0 as f32, Height: screen.size.1 as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.last.0, None);
            c.PSSetShader(&self.last.1, None);
            c.PSSetConstantBuffers(0, Some(&[Some(gpu.constants().clone())]));
            c.PSSetShaderResources(0, Some(&[scene.srv.clone()]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
        }
    }

    /// One textured rectangle in pixels.
    pub fn quad(&mut self, gpu: &Gpu, screen: &Canvas, tex: &Tex, r: (f32, f32, f32, f32)) -> Result<()> {
        let s = (screen.size.0 as f32, screen.size.1 as f32);
        self.begin(gpu, screen, s);
        let v = |x: f32, y: f32| egui::epaint::Vertex {
            pos: egui::pos2(r.0 + x * r.2, r.1 + y * r.3),
            uv: egui::pos2(x, y),
            color: egui::Color32::WHITE,
        };
        let full = RECT { left: 0, top: 0, right: s.0 as i32, bottom: s.1 as i32 };
        self.draw(gpu, &[v(0., 0.), v(1., 0.), v(1., 1.), v(0., 1.)], &[0, 1, 2, 0, 2, 3], &tex.srv, full)
    }

    pub fn egui(&mut self, gpu: &Gpu, screen: &Screen, ppp: f32, delta: &egui::TexturesDelta, prims: &[egui::ClippedPrimitive]) -> Result<()> {
        for (id, d) in &delta.set {
            let egui::ImageData::Color(img) = &d.image;
            let [w, h] = img.size;
            // Only the part that changed goes to the graphics card; nothing is kept here.
            let [x, y] = d.pos.unwrap_or([0, 0]);
            if d.pos.is_none() || !self.tex.contains_key(id) {
                self.tex.insert(*id, gpu.texture(w as u32, h as u32, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE)?);
            }
            let t = &self.tex[id];
            let b = D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: (x + w) as u32, bottom: (y + h) as u32, back: 1 };
            unsafe { gpu.ctx.UpdateSubresource(&t.tex, 0, Some(&b), img.pixels.as_ptr() as _, (w * 4) as u32, 0) };
        }
        self.begin(gpu, screen, (screen.size.0 as f32 / ppp, screen.size.1 as f32 / ppp));
        for p in prims {
            let egui::epaint::Primitive::Mesh(m) = &p.primitive else { continue };
            let c = p.clip_rect;
            let clip = RECT {
                left: (c.min.x * ppp).round().max(0.0) as i32,
                top: (c.min.y * ppp).round().max(0.0) as i32,
                right: ((c.max.x * ppp).round() as i32).min(screen.size.0 as i32),
                bottom: ((c.max.y * ppp).round() as i32).min(screen.size.1 as i32),
            };
            let srv = self.tex.get(&m.texture_id).and_then(|t| t.srv.clone());
            self.draw(gpu, &m.vertices, &m.indices, &srv, clip)?;
        }
        for id in &delta.free {
            self.tex.remove(id);
        }
        Ok(())
    }
}

pub struct SubtitleText {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    target: Option<(Tex, ID2D1RenderTarget)>,
    shown: String,
    images: Vec<(Arc<crate::subs::Packed>, Tex)>,
    sign: Option<(Arc<crate::signs::Picture>, Tex)>,
}

impl SubtitleText {
    pub fn new() -> Result<Self> {
        unsafe {
            Ok(Self {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dw: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                target: None,
                shown: Default::default(),
                images: vec![],
                sign: None,
            })
        }
    }

    /// Lets go of everything on the graphics card, while the player waits unseen.
    pub fn release(&mut self) {
        (self.target, self.sign) = (None, None);
        self.images.clear();
        self.shown.clear();
    }

    /// Draws the lines due now where they belong: below the film if there is room, else in it.
    #[allow(clippy::too_many_arguments)]
    pub fn lay(&mut self, painter: &mut Painter, gpu: &Gpu, canvas: &Canvas, lines: [&[SubItem]; 2], at: [f64; 2], style: &Style, area: (f32, f32, f32, f32), video: (f32, f32, f32, f32)) -> Result<()> {
        let [main, second] = lines;
        // Second subtitles made of pictures go from the bottom to the same distance from the top.
        let under = |i: &&SubImage| i.y + i.h as f32 / 2.0 > i.ch / 2.0;
        let (top, bottom) = second.iter().flat_map(|it| &it.images).filter(under).fold((f32::MAX, 0.0f32), |(a, b), i| (a.min(i.y), b.max(i.y + i.h as f32)));
        let raised = second.iter().flat_map(|it| &it.images).map(|i| {
            let y = if under(&i) { i.y - top + (i.ch - bottom).max(0.0) } else { i.y };
            SubImage { y, ..i.clone() }
        });
        for i in main.iter().flat_map(|it| it.images.iter().cloned()).chain(raised).collect::<Vec<_>>().iter() {
            let t = self.image(gpu, i)?;
            let (sx, sy) = (video.2 / i.cw, video.3 / i.ch);
            // Picture subtitles grow from their middle, away from the edge of the film they are nearest to.
            let (k, height) = (style.size, style.height);
            let (w, h) = (i.w as f32 * sx, i.h as f32 * sy);
            let low = i.y + i.h as f32 / 2.0 > i.ch / 2.0;
            let (x, y) = (video.0 + i.x * sx - w * (k - 1.0) / 2.0, video.1 + i.y * sy - if low { h * (k - 1.0) } else { 0.0 });
            let y = if low { y - height * (y - video.1 - video.3 * 0.05).max(0.0) } else { y };
            painter.quad(gpu, canvas, &t, (x, y, w * k, h * k))?;
        }
        if area.2 > 50.0 && area.3 > 50.0 {
            let inner = (video.0 - area.0, video.1 - area.1, video.2, video.3);
            if let Some(t) = self.compose(gpu, (area.2 as u32, area.3 as u32), inner, [main, second], at, style)? {
                painter.quad(gpu, canvas, &t, (area.0, area.1, t.w as f32, t.h as f32))?;
            }
        }
        Ok(())
    }

    /// Draws all lines into a transparent picture of `size`, in which the film occupies `film`. Returns `None` when
    /// there is nothing to show. Redrawn only when something changed.
    pub fn compose(&mut self, gpu: &Gpu, size: (u32, u32), film: (f32, f32, f32, f32), lines: [&[SubItem]; 2], at: [f64; 2], style: &Style) -> Result<Option<Tex>> {
        let mut blocks: Vec<(usize, Look, f32)> = vec![];
        for (slot, items) in lines.iter().enumerate() {
            for (l, seen) in items.iter().filter_map(|i| Some((i.look.as_deref()?, (i.seen(at[slot]) * 32.0).round() / 32.0))) {
                let mut l = if style.hide_sounds { without_sounds(l) } else { l.clone() };
                if !style.file_style {
                    // Slanted words keep their meaning in any style, and signs their place; the rest is the user's choice.
                    l.outline = None;
                    l.runs.iter_mut().for_each(|r| (r.color, r.size, r.font, r.bold) = (None, None, None, false));
                }
                if !l.runs.is_empty() {
                    blocks.push((slot, l, seen));
                }
            }
        }
        if blocks.is_empty() {
            return Ok(None);
        }
        unsafe {
            if self.target.as_ref().is_none_or(|t| (t.0.w, t.0.h) != size) {
                let t = gpu.texture(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
                let surf: IDXGISurface = t.tex.cast()?;
                let rt = self.d2d.CreateDxgiSurfaceRenderTarget(
                    &surf,
                    &D2D1_RENDER_TARGET_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    },
                )?;
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                self.target = Some((t, rt));
                self.shown.clear();
            }
            let (tex, rt) = self.target.as_ref().unwrap();
            let key = format!("{film:?}{blocks:?}{style:?}");
            if self.shown != key {
                rt.BeginDraw();
                rt.Clear(Some(&D2D1_COLOR_F::default()));
                // Lines without a place of their own pile up from the bottom, second subtitles down from the top.
                let mut low = (size.1 as f32 * 0.975) * (1.0 - style.height) + (film.3 * 0.12) * style.height;
                let mut high = film.1.max(0.0) + film.3 * 0.03;
                for (slot, l, seen) in blocks.iter().rev() {
                    if *seen < 1.0 {
                        let whole = D2D_RECT_F { left: 0.0, top: 0.0, right: size.0 as f32, bottom: size.1 as f32 };
                        let p = D2D1_LAYER_PARAMETERS { contentBounds: whole, maskTransform: windows_numerics::Matrix3x2::identity(), opacity: *seen, ..Default::default() };
                        rt.PushLayer(&p, None);
                    }
                    // A line that cannot be drawn costs only itself, neither the others nor the film.
                    if let Err(e) = self.block(rt, size, film, *slot == 1, l, style, &mut low, &mut high) {
                        eprintln!("a line of the subtitles is left out: {e}");
                    }
                    if *seen < 1.0 {
                        rt.PopLayer();
                    }
                }
                let done = rt.EndDraw(None, None);
                self.shown = key;
                if let Err(e) = done {
                    self.target = None; // it takes nothing more
                    return Err(e.into());
                }
            }
            Ok(Some(tex.clone()))
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn block(&self, rt: &ID2D1RenderTarget, size: (u32, u32), film: (f32, f32, f32, f32), second: bool, l: &Look, style: &Style, low: &mut f32, high: &mut f32) -> Result<()> {
        let text: String = l.runs.iter().map(|r| r.text.as_str()).collect();
        let text = text.trim_end();
        // Letters keep their size when the picture is enlarged beyond the window.
        let tall = film.3.min(size.1 as f32);
        let px = (tall * 0.055 * style.size * if second { 0.85 } else { 1.0 }).clamp(10.0, 300.0);
        let font = |n: &str| HSTRING::from(n);
        let weight = |b: bool| if b { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let fmt = self.dw.CreateTextFormat(&font(&style.font), None, weight(style.bold), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, px, w!(""))?;
        let align = if second { 8 } else if l.align == 0 { 2 } else { l.align };
        let rtl = is_rtl(text);
        let side = (align - 1) % 3;
        fmt.SetTextAlignment(match (side, rtl) {
            (1, _) => DWRITE_TEXT_ALIGNMENT_CENTER,
            (0, false) | (2, true) => DWRITE_TEXT_ALIGNMENT_LEADING,
            _ => DWRITE_TEXT_ALIGNMENT_TRAILING,
        })?;
        if rtl {
            fmt.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT)?;
        }
        let h: HSTRING = text.into();
        let width = size.0 as f32 * 0.92;
        let brush = |c: [u8; 3], a: f32| rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a }, None);
        // One copy carries the colours of its parts, the other is drawn underneath as outline and shadow.
        let mut made = vec![];
        for coloured in [false, true] {
            let t = self.dw.CreateTextLayout(&h, &fmt, width, 10000.0)?;
            let mut at = 0u32;
            for r in &l.runs {
                let n = r.text.encode_utf16().count() as u32;
                let range = DWRITE_TEXT_RANGE { startPosition: at, length: n.min((h.len() as u32).saturating_sub(at)) };
                at += n;
                if range.length == 0 {
                    continue;
                }
                if r.bold {
                    t.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
                }
                if r.italic {
                    t.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
                }
                if r.underline {
                    t.SetUnderline(true, range)?;
                }
                if let Some(s) = r.size {
                    // ASS measures the whole line height, DirectWrite the letters.
                    t.SetFontSize((s * tall * 0.82 * style.size).clamp(6.0, 600.0), range)?;
                }
                if let Some(f) = &r.font {
                    t.SetFontFamilyName(&font(f), range)?;
                }
                if let Some(c) = r.color.filter(|_| coloured) {
                    t.SetDrawingEffect(&brush(c, 1.0)?, range)?;
                }
            }
            made.push(t);
        }
        let mut m = DWRITE_TEXT_METRICS::default();
        made[1].GetMetrics(&mut m)?;
        let left = (size.0 as f32 - width) / 2.0;
        let (mut x, y);
        if let Some((px, py)) = l.pos.filter(|_| !second) {
            // The point is the corner, edge or middle of the text that its alignment names.
            let want = film.0 + px * film.2;
            x = match side {
                0 => want - m.left,
                1 => want - width / 2.0,
                _ => want - (m.left + m.width),
            };
            y = film.1 + py * film.3 - match align {
                1..=3 => m.height,
                4..=6 => m.height / 2.0,
                _ => 0.0,
            };
        } else {
            x = left;
            match align {
                1..=3 => {
                    *low -= m.height;
                    y = low.max(0.0); // never off the picture
                }
                4..=6 => y = film.1 + (film.3 - m.height) / 2.0,
                _ => {
                    y = *high;
                    *high += m.height;
                }
            }
        }
        x = x.round();
        // Far beyond any screen, or no place at all, which would spoil the whole drawing.
        anyhow::ensure!([x, y, m.width, m.height].iter().all(|v| v.abs() < 1e6), "it has no place on the picture");
        if style.back > 0.0 {
            let pad = px * 0.2;
            let r = D2D_RECT_F { left: x + m.left - pad, top: y - pad * 0.3, right: x + m.left + m.width + pad, bottom: y + m.height + pad * 0.3 };
            rt.FillRectangle(&r, &brush([0; 3], style.back)?);
        }
        let edge = brush(l.outline.unwrap_or(style.outline_color), 0.92)?;
        if style.shadow > 0.0 {
            let d = px * 0.05 * style.shadow;
            rt.DrawTextLayout(Vector2 { X: x + d, Y: y + d }, &made[0], &brush([0; 3], 0.6)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        if style.outline > 0.0 {
            let o = (px * 0.055 * style.outline).max(0.8);
            let steps = if o > 4.0 { 20 } else { 12 };
            for k in 0..steps {
                let (s, c) = (k as f32 / steps as f32 * std::f32::consts::TAU).sin_cos();
                rt.DrawTextLayout(Vector2 { X: x + c * o, Y: y + s * o }, &made[0], &edge, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        rt.DrawTextLayout(Vector2 { X: x, Y: y }, &made[1], &brush(style.color, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(())
    }

    /// Signs, whose colours are multiplied by their opacity already.
    pub fn sign(&mut self, gpu: &Gpu, p: &Arc<crate::signs::Picture>) -> Result<Tex> {
        if let Some((old, t)) = &self.sign {
            if Arc::ptr_eq(old, p) {
                return Ok(t.clone());
            }
        }
        // Moving signs change their size a little with every picture.
        let (w, h) = (p.w.next_multiple_of(64), p.h.next_multiple_of(64));
        let t = match self.sign.take() {
            Some((_, t)) if (t.w, t.h) == (w, h) => t,
            _ => gpu.texture(w, h, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE)?,
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let row = (p.w * 4) as usize;
        for (d, s) in px.chunks_exact_mut((w * 4) as usize).zip(p.px.chunks_exact(row)) {
            d[..row].copy_from_slice(s);
        }
        unsafe { gpu.ctx.UpdateSubresource(&t.tex, 0, None, px.as_ptr() as _, w * 4, 0) };
        self.sign = Some((p.clone(), t.clone()));
        Ok(t)
    }

    pub fn image(&mut self, gpu: &Gpu, i: &SubImage) -> Result<Tex> {
        if let Some((_, t)) = self.images.iter().find(|(d, _)| Arc::ptr_eq(d, &i.pixels)) {
            return Ok(t.clone());
        }
        let mut px = i.pixels.rgba();
        px.resize((i.w * i.h * 4) as usize, 0);
        for p in px.chunks_exact_mut(4) {
            for k in 0..3 {
                p[k] = (p[k] as u32 * p[3] as u32 / 255) as u8;
            }
        }
        let t = gpu.texture(i.w, i.h, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE)?;
        unsafe { gpu.ctx.UpdateSubresource(&t.tex, 0, None, px.as_ptr() as _, i.w * 4, 0) };
        if self.images.len() > 8 {
            self.images.remove(0);
        }
        self.images.push((i.pixels.clone(), t.clone()));
        Ok(t)
    }
}

/// Names of the installed fonts, in order.
pub fn font_names() -> Vec<String> {
    let list = || -> windows::core::Result<Vec<String>> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut c = None;
            dw.GetSystemFontCollection(&mut c, false)?;
            let Some(c) = c else { return Ok(vec![]) };
            let mut out = vec![];
            for i in 0..c.GetFontFamilyCount() {
                let names = c.GetFontFamily(i)?.GetFamilyNames()?;
                let (mut at, mut found) = (0, windows::core::BOOL(0));
                names.FindLocaleName(w!("en-us"), &mut at, &mut found)?;
                let at = if found.as_bool() { at } else { 0 };
                let mut b = vec![0u16; names.GetStringLength(at)? as usize + 1];
                names.GetString(at, &mut b)?;
                out.push(String::from_utf16_lossy(&b[..b.len() - 1]));
            }
            out.sort_by_key(|n| n.to_lowercase());
            Ok(out)
        }
    };
    list().ok().filter(|l| !l.is_empty()).unwrap_or_else(|| vec!["Segoe UI".into()])
}

/// First strong letter decides, as in the Unicode bidi rules.
fn is_rtl(s: &str) -> bool {
    s.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff))
}
