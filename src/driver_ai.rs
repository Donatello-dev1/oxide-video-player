//! GPU-vendor video super resolution, reached through the D3D11 video processor.
//! The GUIDs and payloads are listed in docs/TECHNICAL_NOTES.md, section 1.
use crate::gpu::{Gpu, Tex};
use crate::media::ColorInfo;
use anyhow::{bail, Result};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use windows::core::{Interface, GUID};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const NVIDIA_PPE: GUID = GUID::from_u128(0xd43ce1b3_1f4b_48ac_baee_c3c25375e6f7);
const INTEL_VPE: GUID = GUID::from_u128(0xedd1d4b9_8659_4cbc_a4d6_9831a2163ac3);
const MTHREADS: GUID = GUID::from_u128(0x28d65b12_957f_4c0c_a934_3b5dbeb4310f);

pub const VENDOR_NVIDIA: u32 = 0x10de;
pub const VENDOR_INTEL: u32 = 0x8086;
const VENDOR_MTHREADS: u32 = 0x1ed5;

pub fn supported(vendor: u32) -> bool {
    matches!(vendor, VENDOR_NVIDIA | VENDOR_INTEL | VENDOR_MTHREADS)
}

pub fn label(vendor: u32) -> &'static str {
    match vendor {
        VENDOR_NVIDIA => "NVIDIA RTX Video Super Resolution",
        VENDOR_INTEL => "Intel Video Super Resolution",
        VENDOR_MTHREADS => "Moore Threads Super Resolution",
        _ => "Driver super resolution (not available on this GPU)",
    }
}

/// For tests: hands small 10-bit video over as it is, to lose the device on purpose.
pub static PROVOKE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// NVIDIA driver 621.01 loses the device when asked to enhance 10-bit video below about 900 pixels across (measured:
/// 848x480 and 800x600 fail, 960x720 and larger work), and about every other time with the colours of BT.601 at any size.
/// With the colours of BT.2020 it gets 10-bit video wrong by up to half the range.
/// Such video is handed over in 8 bits, which is also what comes back.
fn needs_eight_bits(color: &ColorInfo, size: (u32, u32)) -> bool {
    color.ten_bit && !PROVOKE.load(std::sync::atomic::Ordering::Relaxed) && (color.bt601 || color.bt2020 || size.0 < 960 || size.1 < 720)
}

/// Whether video is corrected on its way to the driver: all of 10 bits if that is wanted, else what is not safe without.
fn wants_planes(color: &ColorInfo, size: (u32, u32), correct: bool) -> bool {
    needs_eight_bits(color, size) || correct && color.ten_bit && !PROVOKE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Both of them: what a scaler was made for. In one file the kind of video can change without its size.
fn ways(color: &ColorInfo, size: (u32, u32), correct: bool) -> (bool, bool) {
    (wants_planes(color, size, correct), needs_eight_bits(color, size))
}

/// Rewrites a 10-bit picture in 8 bits at the same size, without the vendor's extension. Only for cards whose shaders
/// cannot do it, see `DriverScaler::fixed`.
struct Narrow {
    en: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
    tex: Tex,
    view: ID3D11VideoProcessorOutputView,
}

pub struct DriverScaler {
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext1,
    en: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
    pub out: Tex,
    out_view: ID3D11VideoProcessorOutputView,
    key: (u32, u32, u32, u32),
    narrow: Option<Narrow>,
    /// 10-bit video is first written into these planes of 8 bits, as the driver gets the numbers of 10-bit video wrong
    /// (see narrow.hlsl) and is not safe with every kind of it. Films come out closest to the original this way.
    pub fixed: Option<[Tex; 2]>,
    ways: (bool, bool),
}

impl DriverScaler {
    pub fn new(gpu: &Gpu, src: (u32, u32), dst: (u32, u32), color: &ColorInfo, correct: bool) -> Result<Self> {
        let vdev: ID3D11VideoDevice = gpu.dev.cast()?;
        let vctx: ID3D11VideoContext1 = gpu.ctx.cast()?;
        let (en, vp, out, out_view) = Self::processor(gpu, &vdev, src, dst, DXGI_FORMAT_B8G8R8A8_UNORM)?;
        let fixed = if wants_planes(color, src, correct) {
            gpu.planes(src.0.next_multiple_of(2), src.1.next_multiple_of(2)).map_err(|e| eprintln!("10-bit planes: {e:#}")).ok()
        } else {
            None
        };
        let narrow = if fixed.is_none() && needs_eight_bits(color, src) {
            let (en, vp, tex, view) = Self::processor(gpu, &vdev, src, src, DXGI_FORMAT_NV12)?;
            Some(Narrow { en, vp, tex, view })
        } else {
            None
        };
        Ok(Self { vdev, vctx, en, vp, out, out_view, key: (src.0, src.1, dst.0, dst.1), narrow, fixed, ways: ways(color, src, correct) })
    }

    #[allow(clippy::type_complexity)]
    fn processor(gpu: &Gpu, vdev: &ID3D11VideoDevice, src: (u32, u32), dst: (u32, u32), format: DXGI_FORMAT) -> Result<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, Tex, ID3D11VideoProcessorOutputView)> {
        unsafe {
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let en = vdev.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: src.0,
                InputHeight: src.1,
                OutputFrameRate: rate,
                OutputWidth: dst.0,
                OutputHeight: dst.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
            let vp = vdev.CreateVideoProcessor(&en, 0)?;
            let out = gpu.texture(dst.0, dst.1, format, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
            let mut v = None;
            vdev.CreateVideoProcessorOutputView(
                &out.tex,
                &en,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut v),
            )?;
            Ok((en, vp, out, v.unwrap()))
        }
    }

    pub fn matches(&self, src: (u32, u32), dst: (u32, u32), color: &ColorInfo, correct: bool) -> bool {
        self.key == (src.0, src.1, dst.0, dst.1) && self.ways == ways(color, src, correct)
    }

    /// Scales an NV12 / P010 texture into `self.out`, with the vendor's AI model on or off.
    pub fn run(&self, gpu: &Gpu, input: &ID3D11Texture2D, color: &ColorInfo, enable: bool) -> Result<()> {
        let Some(n) = &self.narrow else {
            return self.blt(gpu, input, color, (&self.en, &self.vp, &self.out_view), Some(enable));
        };
        self.blt(gpu, input, color, (&n.en, &n.vp, &n.view), None)?;
        self.blt(gpu, &n.tex.tex, color, (&self.en, &self.vp, &self.out_view), Some(enable))
    }

    /// One pass of a video processor. `enable` is the vendor's AI model, or `None` to keep the size and only change the format.
    fn blt(&self, gpu: &Gpu, input: &ID3D11Texture2D, color: &ColorInfo, to: (&ID3D11VideoProcessorEnumerator, &ID3D11VideoProcessor, &ID3D11VideoProcessorOutputView), enable: Option<bool>) -> Result<()> {
        let (en, vp, view) = to;
        unsafe {
            let mut iv = None;
            self.vdev.CreateVideoProcessorInputView(
                input,
                en,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut iv),
            )?;
            let (sw, sh, mut dw, mut dh) = self.key;
            if enable.is_none() {
                (dw, dh) = (sw, sh);
            }
            let (s, d) = (
                RECT { left: 0, top: 0, right: sw as i32, bottom: sh as i32 },
                RECT { left: 0, top: 0, right: dw as i32, bottom: dh as i32 },
            );
            let c = &self.vctx;
            c.VideoProcessorSetStreamFrameFormat(vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            c.VideoProcessorSetStreamAutoProcessingMode(vp, 0, false);
            c.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&s));
            c.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&d));
            c.VideoProcessorSetOutputTargetRect(vp, true, Some(&d));
            let cs = match (color.bt601, color.full_range) {
                _ if color.bt2020 && color.full_range => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020,
                _ if color.bt2020 => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020,
                (true, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
                (true, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
                (false, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                (false, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
            };
            c.VideoProcessorSetStreamColorSpace1(vp, 0, cs);
            c.VideoProcessorSetOutputColorSpace1(vp, if enable.is_some() { DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 } else { cs });
            if let Some(on) = enable {
                self.extension(gpu.vendor, on)?;
            }
            let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(iv),
                ..Default::default()
            }];
            let r = c.VideoProcessorBlt(vp, view, 0, &streams);
            let [st] = streams;
            drop(ManuallyDrop::into_inner(st.pInputSurface));
            r?;
            Ok(())
        }
    }

    unsafe fn extension(&self, vendor: u32, enable: bool) -> Result<()> {
        let on = enable as u32;
        let c = &self.vctx;
        let check = |hr: i32, what: &str| if hr < 0 { bail!("{what} failed (0x{hr:08x})") } else { Ok(()) };
        match vendor {
            VENDOR_NVIDIA => {
                let p = [1u32, 2, on];
                check(c.VideoProcessorSetStreamExtension(&self.vp, 0, &NVIDIA_PPE, 12, p.as_ptr() as _), "RTX Video request")
            }
            VENDOR_INTEL => {
                #[repr(C)]
                struct Ext {
                    func: u32,
                    param: *const c_void,
                }
                let (ver, scale) = (3u32, on * 2);
                let send = |func: u32, v: &u32, stream: bool| {
                    let e = Ext { func, param: v as *const u32 as _ };
                    let p = &e as *const Ext as *const c_void;
                    if stream {
                        c.VideoProcessorSetStreamExtension(&self.vp, 0, &INTEL_VPE, 16, p)
                    } else {
                        c.VideoProcessorSetOutputExtension(&self.vp, &INTEL_VPE, 16, p)
                    }
                };
                check(send(0x01, &ver, false), "Intel VPE version")?;
                check(send(0x20, &on, false), "Intel VPE mode")?;
                check(send(0x37, &scale, true), "Intel VPE scaling")
            }
            VENDOR_MTHREADS => {
                let p = [1u32, 1, 1, on];
                check(c.VideoProcessorSetStreamExtension(&self.vp, 0, &MTHREADS, 16, p.as_ptr() as _), "MTT VSR request")
            }
            _ => Ok(()),
        }
    }
}
