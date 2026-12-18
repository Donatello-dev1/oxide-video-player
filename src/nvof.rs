//! NVIDIA's hardware optical-flow engine (the same unit DLSS Frame Generation uses), loaded from the driver.
use crate::gpu::{Gpu, Tex, R8};
use anyhow::{anyhow, bail, Result};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows::core::{w, Interface, PCSTR};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16_SINT;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

type Handle = *mut c_void;
type Status = i32;

#[repr(C)]
#[derive(Default)]
struct InitParams {
    width: u32,
    height: u32,
    out_grid: u32,
    hint_grid: u32,
    mode: u32,
    perf: u32,
    external_hints: u32,
    output_cost: u32,
    priv_data: usize,
    disparity_range: u32,
    enable_roi: u32,
}
#[repr(C)]
struct ExecIn {
    input: Handle,
    reference: Handle,
    hints: Handle,
    disable_temporal: u32,
    padding: u32,
    priv_data: Handle,
    padding2: u32,
    num_rois: u32,
    rois: Handle,
}
#[repr(C)]
struct ExecOut {
    output: Handle,
    cost: Handle,
    priv_data: Handle,
}
#[repr(C)]
struct Api {
    create: Option<unsafe extern "system" fn(Handle, Handle, *mut Handle) -> Status>,
    init: Option<unsafe extern "system" fn(Handle, *const InitParams) -> Status>,
    format_count: Handle,
    format: Handle,
    register: Option<unsafe extern "system" fn(Handle, Handle, *mut Handle) -> Status>,
    unregister: Option<unsafe extern "system" fn(Handle) -> Status>,
    execute: Option<unsafe extern "system" fn(Handle, *const ExecIn, *mut ExecOut) -> Status>,
    destroy: Option<unsafe extern "system" fn(Handle) -> Status>,
    last_error: Option<unsafe extern "system" fn(Handle, *mut u8, *mut u32) -> Status>,
    caps: Handle,
}

pub struct NvOf {
    api: Api,
    of: Handle,
    frames: Vec<(Tex, Handle)>,
    flows: Vec<(Tex, Handle)>,
    pub w: u32,
    pub h: u32,
    pub fast: bool,
}

const GRID: u32 = 4;

impl NvOf {
    /// Luma inputs are R8 textures of `w`x`h`; flow comes out on a 4x4 grid.
    pub fn new(gpu: &Gpu, w: u32, h: u32, fast: bool) -> Result<Self> {
        unsafe {
            let lib = LoadLibraryExW(w!("nvofapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| anyhow!("NVIDIA optical flow is not installed with this driver"))?;
            let f = GetProcAddress(lib, PCSTR(c"NvOFAPICreateInstanceD3D11".as_ptr() as _))
                .ok_or_else(|| anyhow!("the driver has no D3D11 optical-flow entry point"))?;
            let create: unsafe extern "system" fn(u32, *mut Api) -> Status = std::mem::transmute(f);
            let mut api: Api = std::mem::zeroed();
            let st = create(0x20, &mut api);
            if st != 0 || api.create.is_none() || api.execute.is_none() {
                bail!("optical-flow API refused to start (status {st})");
            }
            let mut of = null_mut();
            let st = api.create.unwrap()(gpu.dev.as_raw(), gpu.ctx.as_raw(), &mut of);
            if st != 0 {
                bail!("this GPU has no optical-flow engine (status {st})");
            }
            let mut s = Self { api, of, frames: vec![], flows: vec![], w, h, fast };
            let p = InitParams { width: w, height: h, out_grid: GRID, mode: 1, perf: if fast { 20 } else { 5 }, ..Default::default() };
            s.check(s.api.init.unwrap()(of, &p), "init")?;
            let bind = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_RENDER_TARGET;
            for _ in 0..2 {
                let t = gpu.texture(w, h, R8, bind)?;
                let r = s.register(&t)?;
                s.frames.push((t, r));
                let t = gpu.texture(w.div_ceil(GRID), h.div_ceil(GRID), DXGI_FORMAT_R16G16_SINT, bind)?;
                let r = s.register(&t)?;
                s.flows.push((t, r));
            }
            Ok(s)
        }
    }

    unsafe fn register(&self, t: &Tex) -> Result<Handle> {
        let mut h = null_mut();
        self.check(self.api.register.unwrap()(self.of, t.tex.as_raw(), &mut h), "registering a texture")?;
        Ok(h)
    }

    unsafe fn check(&self, st: Status, what: &str) -> Result<()> {
        if st == 0 {
            return Ok(());
        }
        let mut buf = [0u8; 256];
        let mut n = buf.len() as u32;
        if let Some(f) = self.api.last_error {
            f(self.of, buf.as_mut_ptr(), &mut n);
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(0);
        bail!("optical flow {what}: status {st} {}", String::from_utf8_lossy(&buf[..end]))
    }

    /// Estimates motion both ways between two luma frames. Returns raw S10.5 flow textures (a->b, b->a).
    pub fn run(&self, gpu: &Gpu, a: &Tex, b: &Tex) -> Result<(&Tex, &Tex)> {
        unsafe {
            gpu.ctx.CopyResource(&self.frames[0].0.tex, &a.tex);
            gpu.ctx.CopyResource(&self.frames[1].0.tex, &b.tex);
            for (i, j) in [(0usize, 1usize), (1, 0)] {
                let input = ExecIn {
                    input: self.frames[i].1,
                    reference: self.frames[j].1,
                    hints: null_mut(),
                    disable_temporal: 1,
                    padding: 0,
                    priv_data: null_mut(),
                    padding2: 0,
                    num_rois: 0,
                    rois: null::<c_void>() as _,
                };
                let mut out = ExecOut { output: self.flows[i].1, cost: null_mut(), priv_data: null_mut() };
                self.check(self.api.execute.unwrap()(self.of, &input, &mut out), "execute")?;
            }
            Ok((&self.flows[0].0, &self.flows[1].0))
        }
    }
}

impl Drop for NvOf {
    fn drop(&mut self) {
        unsafe {
            for (_, h) in self.frames.iter().chain(&self.flows) {
                self.api.unregister.map(|f| f(*h));
            }
            self.api.destroy.map(|f| f(self.of));
        }
    }
}
