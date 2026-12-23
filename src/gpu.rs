//! Direct3D 11 device, textures and small helpers for running compute passes.
use anyhow::{anyhow, Context, Result};
use std::collections::BTreeMap;
use std::sync::Mutex;
use windows::core::{Interface, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice1};

pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub vendor: u32,
    pub name: String,
    /// The number Windows gives this card.
    pub card: windows::Win32::Foundation::LUID,
    pub sampler: ID3D11SamplerState,
    cb: ID3D11Buffer,
}

#[derive(Clone)]
pub struct Tex {
    pub tex: ID3D11Texture2D,
    pub srv: Option<ID3D11ShaderResourceView>,
    pub uav: Option<ID3D11UnorderedAccessView>,
    pub w: u32,
    pub h: u32,
    pub format: DXGI_FORMAT,
}

pub const RGBA16F: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
pub const R8: DXGI_FORMAT = DXGI_FORMAT_R8_UNORM;
pub const RG16F: DXGI_FORMAT = DXGI_FORMAT_R16G16_FLOAT;
/// Pictures on their way to the screen: ten bits a colour are more than a screen shows, in half the room of RGBA16F.
pub const PICTURE: DXGI_FORMAT = DXGI_FORMAT_R10G10B10A2_UNORM;

// Laptops with two graphics cards look for these names in a program and then give it the faster one, which has the
// upscaling and the motion engine. What the user picks for the player in Windows' graphics settings goes before.
#[no_mangle]
#[used]
pub static NvOptimusEnablement: u32 = 1;
#[no_mangle]
#[used]
pub static AmdPowerXpressRequestHighPerformance: u32 = 1;
// Programs export nothing by themselves.
std::arch::global_asm!(".section .drectve,\"yn\"", ".ascii \" -export:NvOptimusEnablement,data -export:AmdPowerXpressRequestHighPerformance,data\"", ".text");

/// For tests: the device counts as lost until there is a new one.
pub static LOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Gpu {
    pub fn new() -> Result<Self> {
        LOSE.store(false, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            let (mut dev, mut ctx) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
            .context("creating the Direct3D 11 device")?;
            let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
            // The decoder thread and the render thread share this device.
            let mt: ID3D11Multithread = ctx.cast()?;
            let _ = mt.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = dev.cast()?;
            if let Ok(d1) = dev.cast::<IDXGIDevice1>() {
                let _ = d1.SetMaximumFrameLatency(1);
            }
            let desc = dxgi.GetAdapter()?.GetDesc()?;
            let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();
            let mut sampler = None;
            dev.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            let mut cb = None;
            dev.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 256,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;
            Ok(Self { dev, ctx, vendor: desc.VendorId, name, card: desc.AdapterLuid, sampler: sampler.unwrap(), cb: cb.unwrap() })
        }
    }

    /// True after the driver was updated, crashed or was reset; every object on this device is then dead.
    pub fn lost(&self) -> bool {
        LOSE.load(std::sync::atomic::Ordering::Relaxed) || unsafe { self.dev.GetDeviceRemovedReason().is_err() }
    }

    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<Tex> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: bind.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            self.dev
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .with_context(|| format!("creating a {w}x{h} texture (format {})", format.0))?;
            let tex: ID3D11Texture2D = tex.unwrap();
            let (mut srv, mut uav) = (None, None);
            if bind.contains(D3D11_BIND_SHADER_RESOURCE) && format != DXGI_FORMAT_NV12 && format != DXGI_FORMAT_P010 {
                self.dev.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
            }
            if bind.contains(D3D11_BIND_UNORDERED_ACCESS) && format != DXGI_FORMAT_NV12 {
                self.dev.CreateUnorderedAccessView(&tex, None, Some(&mut uav))?;
            }
            Ok(Tex { tex, srv, uav, w, h, format })
        }
    }

    /// A texture that compute shaders can write and everything can sample.
    pub fn storage(&self, w: u32, h: u32, format: DXGI_FORMAT) -> Result<Tex> {
        self.texture(w.max(1), h.max(1), format, D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS)
    }

    /// Per-plane view of an NV12 / P010 texture.
    pub fn plane_view(&self, tex: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
        unsafe {
            let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 },
                },
            };
            let mut v = None;
            self.dev.CreateShaderResourceView(tex, Some(&desc), Some(&mut v))?;
            Ok(v.unwrap())
        }
    }

    /// The two planes of a new NV12 texture for compute shaders to write to. Not every card can do that.
    pub fn planes(&self, w: u32, h: u32) -> Result<[Tex; 2]> {
        let t = self.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET)?;
        let plane = |format, w, h| unsafe {
            let desc = D3D11_UNORDERED_ACCESS_VIEW_DESC { Format: format, ViewDimension: D3D11_UAV_DIMENSION_TEXTURE2D, Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_UAV { MipSlice: 0 } } };
            let mut v = None;
            self.dev.CreateUnorderedAccessView(&t.tex, Some(&desc), Some(&mut v))?;
            Ok::<_, anyhow::Error>(Tex { tex: t.tex.clone(), srv: None, uav: v, w, h, format })
        };
        Ok([plane(DXGI_FORMAT_R8_UNORM, w, h)?, plane(DXGI_FORMAT_R8G8_UNORM, w / 2, h / 2)?])
    }

    pub fn set_constants(&self, data: &[u8]) {
        let mut buf = [0u8; 256];
        buf[..data.len()].copy_from_slice(data);
        unsafe { self.ctx.UpdateSubresource(&self.cb, 0, None, buf.as_ptr() as _, 0, 0) }
    }

    pub fn constants(&self) -> &ID3D11Buffer {
        &self.cb
    }

    /// Runs one compute pass over `size` pixels in `group`-sized tiles.
    pub fn run(&self, cs: &ID3D11ComputeShader, inputs: &[&Tex], out: &Tex, cb: &[u8], size: (u32, u32), group: (u32, u32)) {
        let srvs: Vec<_> = inputs.iter().map(|t| t.srv.clone()).collect();
        self.run_views(cs, &srvs, out, cb, size, group)
    }

    pub fn run_views(
        &self,
        cs: &ID3D11ComputeShader,
        srvs: &[Option<ID3D11ShaderResourceView>],
        out: &Tex,
        cb: &[u8],
        size: (u32, u32),
        group: (u32, u32),
    ) {
        self.run_all(cs, srvs, &[out], cb, size, group)
    }

    /// With several textures to write to.
    pub fn run_all(
        &self,
        cs: &ID3D11ComputeShader,
        srvs: &[Option<ID3D11ShaderResourceView>],
        outs: &[&Tex],
        cb: &[u8],
        size: (u32, u32),
        group: (u32, u32),
    ) {
        unsafe {
            self.set_constants(cb);
            let c = &self.ctx;
            c.CSSetShader(cs, None);
            c.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            c.CSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.CSSetShaderResources(0, Some(srvs));
            let uavs: Vec<_> = outs.iter().map(|t| t.uav.clone()).collect();
            c.CSSetUnorderedAccessViews(0, uavs.len() as u32, Some(uavs.as_ptr()), None);
            c.Dispatch(size.0.div_ceil(group.0), size.1.div_ceil(group.1), 1);
            let none: Vec<Option<ID3D11UnorderedAccessView>> = vec![None; uavs.len()];
            c.CSSetUnorderedAccessViews(0, none.len() as u32, Some(none.as_ptr()), None);
            let empty: Vec<Option<ID3D11ShaderResourceView>> = vec![None; srvs.len()];
            c.CSSetShaderResources(0, Some(&empty));
        }
    }

    pub fn compute(&self, name: &str, src: &str, defines: &[(&str, &str)]) -> Result<ID3D11ComputeShader> {
        let code = compile(name, src, "main", "cs_5_0", defines)?;
        unsafe {
            let mut s = None;
            self.dev.CreateComputeShader(&code, None, Some(&mut s))?;
            Ok(s.unwrap())
        }
    }

    /// Reads a texture back as tightly packed rows. Slow; used by snapshots and the self-test.
    pub fn read_back(&self, t: &ID3D11Texture2D) -> Result<(u32, u32, usize, Vec<u8>)> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.MiscFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut s = None;
            self.dev.CreateTexture2D(&d, None, Some(&mut s))?;
            let s: ID3D11Texture2D = s.unwrap();
            self.ctx.CopyResource(&s, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let bpp = match d.Format {
                DXGI_FORMAT_R16G16B16A16_FLOAT => 8,
                DXGI_FORMAT_R8_UNORM => 1,
                _ => 4,
            };
            let format = d.Format;
            let row = d.Width as usize * bpp;
            let mut out = Vec::with_capacity(row * d.Height as usize);
            for y in 0..d.Height as usize {
                let p = (m.pData as *const u8).add(y * m.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(p, row));
            }
            self.ctx.Unmap(&s, 0);
            // Ten bits a colour become eight, in the order of the others.
            if format == PICTURE {
                for p in out.chunks_exact_mut(4) {
                    let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    let c = |s: u32| (((v >> s) & 1023) * 255 + 511) / 1023;
                    p.copy_from_slice(&[c(20) as u8, c(10) as u8, c(0) as u8, 255]);
                }
            }
            Ok((d.Width, d.Height, bpp, out))
        }
    }

    /// Reads a texture back as 8-bit RGB.
    pub fn read_rgb8(&self, t: &ID3D11Texture2D) -> Result<(u32, u32, Vec<u8>)> {
        let (w, h, bpp, raw) = self.read_back(t)?;
        let mut out = Vec::with_capacity((w * h * 3) as usize);
        for px in raw.chunks_exact(bpp) {
            if bpp == 8 {
                for c in 0..3 {
                    let v = half_to_f32(u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]));
                    out.push((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                }
            } else {
                out.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        Ok((w, h, out))
    }
}

pub fn half_to_f32(h: u16) -> f32 {
    let (s, e, m) = ((h >> 15) as u32, ((h >> 10) & 31) as i32, (h & 1023) as f32);
    let v = if e == 0 { m / 1024.0 * 2f32.powi(-14) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
    if s == 1 { -v } else { v }
}

/// Shaders compiled at build time: repeated (key: u64, length: u32, bytecode). Written by `--compile-shaders`.
static COMPILED: &[u8] = include_bytes!("../shaders/compiled.bin");
/// While `Some`, every shader is compiled from source and collected here.
static RECORD: Mutex<Option<BTreeMap<u64, Vec<u8>>>> = Mutex::new(None);

/// Runs `f` and returns the bytecode of every shader it asked for, in the COMPILED format.
pub fn record_shaders(f: impl FnOnce() -> Result<()>) -> Result<Vec<u8>> {
    *RECORD.lock().unwrap() = Some(BTreeMap::new());
    let r = f();
    let map = RECORD.lock().unwrap().take().unwrap_or_default();
    r?;
    let mut out = vec![];
    for (k, v) in map {
        out.extend_from_slice(&k.to_le_bytes());
        out.extend_from_slice(&(v.len() as u32).to_le_bytes());
        out.extend_from_slice(&v);
    }
    Ok(out)
}

fn find_compiled(key: u64) -> Option<&'static [u8]> {
    let mut b = COMPILED;
    while b.len() >= 12 {
        let k = u64::from_le_bytes(b[..8].try_into().unwrap());
        let n = u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize;
        let code = b.get(12..12 + n)?;
        if k == key {
            return Some(code);
        }
        b = &b[12 + n..];
    }
    None
}

/// FNV-1a over everything that affects the result, so an edited shader never matches stale bytecode.
fn shader_key(parts: &[&str]) -> u64 {
    parts.iter().flat_map(|p| p.bytes().chain([0])).fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

pub fn compile(name: &str, src: &str, entry: &str, target: &str, defines: &[(&str, &str)]) -> Result<Vec<u8>> {
    let mut full = String::new();
    for (k, v) in defines {
        full += &format!("#define {k} {v}\n");
    }
    full += "#line 1\n";
    full += src;
    let key = shader_key(&[&full, entry, target]);
    let recording = RECORD.lock().unwrap().is_some();
    if let Some(c) = find_compiled(key).filter(|_| !recording) {
        return Ok(c.to_vec());
    }
    let (e, t) = (format!("{entry}\0"), format!("{target}\0"));
    unsafe {
        let (mut code, mut err) = (None, None);
        let r = D3DCompile(
            full.as_ptr() as _,
            full.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(e.as_ptr()),
            PCSTR(t.as_ptr()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut err),
        );
        if let Err(e) = r {
            let msg = err.map(|b: ID3DBlob| String::from_utf8_lossy(blob(&b)).into_owned()).unwrap_or_default();
            return Err(anyhow!("shader {name}: {e}\n{msg}"));
        }
        let code = blob(&code.unwrap()).to_vec();
        if let Some(m) = RECORD.lock().unwrap().as_mut() {
            m.insert(key, code.clone());
        }
        Ok(code)
    }
}

unsafe fn blob(b: &ID3DBlob) -> &[u8] {
    std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())
}

/// Packs constants in HLSL order. Callers keep fields aligned to 16-byte rows.
#[derive(Default)]
pub struct Cb(pub Vec<u8>);
impl Cb {
    pub fn f(mut self, v: &[f32]) -> Self {
        for x in v {
            self.0.extend_from_slice(&x.to_le_bytes());
        }
        self
    }
    pub fn u(mut self, v: &[u32]) -> Self {
        for x in v {
            self.0.extend_from_slice(&x.to_le_bytes());
        }
        self
    }
}
