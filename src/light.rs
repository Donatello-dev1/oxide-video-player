//! What the screen of a window can show: HDR or not, and how bright.
use std::mem::size_of;
use windows::core::Interface;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Light {
    /// HDR is switched on in Windows for this screen.
    pub on: bool,
    /// The screen can do it.
    pub able: bool,
    /// Brightness of ordinary white, in nits.
    pub white: f32,
    /// The brightest it can show.
    pub peak: f32,
}

impl Light {
    pub const NONE: Self = Self { on: false, able: false, white: 80.0, peak: 1000.0 };
}

/// DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2, of Windows 11 24H2. The older question cannot tell HDR from colour management.
#[repr(C)]
struct Colour2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    value: u32,
    encoding: i32,
    bits: u32,
    mode: i32,
}

/// Looks it up anew. Takes some milliseconds.
pub fn of(hwnd: isize) -> Light {
    let mut l = Light::NONE;
    unsafe {
        let here = MonitorFromWindow(HWND(hwnd as _), MONITOR_DEFAULTTONEAREST);
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return l };
        let mut name = None;
        'all: for a in 0.. {
            let Ok(card) = f.EnumAdapters1(a) else { break };
            for o in 0.. {
                let Ok(out) = card.EnumOutputs(o) else { break };
                let Some(d) = out.cast::<IDXGIOutput6>().ok().and_then(|o| o.GetDesc1().ok()) else { continue };
                if d.Monitor == here {
                    l.on = d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                    if d.MaxLuminance >= 200.0 && d.MaxLuminance <= 10000.0 {
                        l.peak = d.MaxLuminance;
                    }
                    name = Some(d.DeviceName);
                    break 'all;
                }
            }
        }
        let Some(name) = name else { return l };
        let (mut np, mut nm) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
            return l;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).is_err() {
            return l;
        }
        for p in &paths[..(np as usize).min(paths.len())] {
            let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            s.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32, adapterId: p.sourceInfo.adapterId, id: p.sourceInfo.id };
            if DisplayConfigGetDeviceInfo(&mut s.header) != 0 || s.viewGdiDeviceName != name {
                continue;
            }
            let ask = |kind, size: usize| DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind), size: size as u32, adapterId: p.targetInfo.adapterId, id: p.targetInfo.id };
            let mut c = Colour2 { header: ask(15, size_of::<Colour2>()), value: 0, encoding: 0, bits: 0, mode: 0 };
            if DisplayConfigGetDeviceInfo(&mut c.header) == 0 {
                l.able = c.value & 0x10 != 0;
            } else {
                let mut c = Colour2 { header: ask(9, size_of::<Colour2>() - 4), value: 0, encoding: 0, bits: 0, mode: 0 };
                l.able = DisplayConfigGetDeviceInfo(&mut c.header) == 0 && c.value & 1 != 0;
            }
            let mut w = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            w.header = ask(11, size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>());
            if DisplayConfigGetDeviceInfo(&mut w.header) == 0 && w.SDRWhiteLevel > 0 {
                l.white = w.SDRWhiteLevel as f32 / 1000.0 * 80.0;
            }
            break;
        }
        l.able |= l.on;
        l
    }
}

/// The page of Windows' settings where HDR is switched on.
pub fn settings() {
    use windows::core::w;
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:display"), None, None, SW_SHOWNORMAL) };
}
