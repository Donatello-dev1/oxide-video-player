//! The icon next to the clock, shown for as long as the player is running, hidden or not.
use crate::instance::Wake;
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CALLBACK: u32 = WM_APP + 1;
const OPEN: usize = 1;
const QUIT: usize = 2;

type OnWake = Rc<dyn Fn(Wake)>;

#[derive(Default)]
struct State {
    on_wake: Option<OnWake>,
    /// Explorer broadcasts this after restarting, when every icon has to be added again.
    taskbar_created: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// The player's icon in the size nearest to `size` from above, as small sizes are drawn on whole pixels of their own.
pub fn icon(size: i32) -> Option<HICON> {
    let png = picture(include_bytes!("../assets/rust-video-player.ico"), size)?;
    unsafe { CreateIconFromResourceEx(png, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR).ok() }
}

/// One image out of an .ico file: the smallest that is not smaller than `size`, else the largest.
fn picture(ico: &[u8], size: i32) -> Option<&[u8]> {
    let n = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?) as usize;
    let entry = |i: usize| -> Option<(i32, &[u8])> {
        let e = ico.get(6 + i * 16..22 + i * 16)?;
        let side = if e[0] == 0 { 256 } else { e[0] as i32 };
        let len = u32::from_le_bytes(e[8..12].try_into().ok()?) as usize;
        let at = u32::from_le_bytes(e[12..16].try_into().ok()?) as usize;
        Some((side, ico.get(at..at.checked_add(len)?)?))
    };
    let all: Vec<(i32, &[u8])> = (0..n).filter_map(entry).collect();
    let fits = all.iter().filter(|e| e.0 >= size).min_by_key(|e| e.0);
    fits.or_else(|| all.iter().max_by_key(|e| e.0)).map(|e| e.1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_size_finds_its_picture() {
        let ico = include_bytes!("../assets/rust-video-player.ico");
        for (want, side) in [(16, 16), (17, 20), (32, 32), (33, 40), (300, 256)] {
            let png = super::picture(ico, want).unwrap();
            assert_eq!(&png[1..4], b"PNG");
            let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
            assert_eq!(w, side, "for {want}");
        }
    }
}

pub struct Tray {
    hwnd: HWND,
}

impl Tray {
    /// Must be called on the thread that runs the event loop, which then also delivers the icon's messages.
    pub fn new(on_wake: impl Fn(Wake) + 'static) -> Option<Self> {
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(procedure), lpszClassName: w!("RustVideoPlayerTray"), ..Default::default() };
            RegisterClassW(&class);
            // A normal hidden window rather than a message-only one: those do not receive Explorer's broadcast.
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("RustVideoPlayerTray"), PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()?;
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            STATE.set(State { on_wake: Some(Rc::new(on_wake)), taskbar_created });
            add(hwnd);
            Some(Self { hwnd })
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data(self.hwnd));
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

unsafe fn add(hwnd: HWND) {
    let mut d = data(hwnd);
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    d.uCallbackMessage = CALLBACK;
    let icon = icon(GetSystemMetrics(SM_CXSMICON));
    d.hIcon = icon.unwrap_or_default();
    for (to, c) in d.szTip.iter_mut().zip(crate::name::NAME.encode_utf16()) {
        *to = c;
    }
    let _ = Shell_NotifyIconW(NIM_ADD, &d);
    if let Some(i) = icon {
        let _ = DestroyIcon(i); // the shell keeps its own copy
    }
}

unsafe fn menu(hwnd: HWND) -> Option<Wake> {
    let m = CreatePopupMenu().ok()?;
    let _ = AppendMenuW(m, MF_STRING, OPEN, &windows::core::HSTRING::from(crate::lang::raw("Open Rust Video Player")));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(m, MF_STRING, QUIT, &windows::core::HSTRING::from(crate::lang::raw("Quit")));
    let _ = SetMenuDefaultItem(m, OPEN as u32, 0);
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    // Without this the menu would stay open after a click elsewhere.
    let _ = SetForegroundWindow(hwnd);
    let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
    let _ = DestroyMenu(m);
    match picked.0 as usize {
        OPEN => Some(Wake::Show(vec![])),
        QUIT => Some(Wake::Quit),
        _ => None,
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (created, on_wake) = STATE.with_borrow(|s| (s.taskbar_created, s.on_wake.clone()));
    let wake = match msg {
        CALLBACK => match lp.0 as u32 {
            WM_LBUTTONUP => Some(Wake::Show(vec![])),
            WM_RBUTTONUP => menu(hwnd),
            _ => None,
        },
        m if m != 0 && m == created => {
            add(hwnd);
            None
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    };
    if let (Some(w), Some(f)) = (wake, on_wake) {
        f(w);
    }
    LRESULT(0)
}
