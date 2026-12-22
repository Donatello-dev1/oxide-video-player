//! The file people see first in the shared folder: it starts `lib\rust-video-player.exe`, where the player sits beside the FFmpeg
//! libraries it needs as it starts. Opened from inside the zip (Windows copies only this file out), it says what to do.
#![windows_subsystem = "windows"]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The player works in the folder of this program, where a name without its path would mean another file.
fn whole(a: OsString) -> OsString {
    let p = Path::new(&a);
    if p.is_absolute() || !p.exists() {
        return a;
    }
    std::path::absolute(p).map_or(a, PathBuf::into_os_string)
}

fn main() {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
    let player = dir.join("lib").join("rust-video-player.exe");
    let started = player.exists()
        && std::process::Command::new(&player).args(std::env::args_os().skip(1).map(whole)).current_dir(&dir).spawn().is_ok();
    if !started {
        // Each line is in one language: the message box does not order Arabic mixed with Latin words.
        let text = "The player cannot find its files.\n\nUnpack the whole zip first (right-click it > Extract All), then open \
                    Rust Video Player.exe in the unpacked folder.\n\n\
                    لا يجد المشغّل ملفاته\n\
                    فك ضغط الملف كاملًا أولًا بزر الفأرة الأيمن عليه ثم اختر\n\
                    Extract All\n\
                    ثم افتح هذا الملف من المجلد الجديد\n\
                    Rust Video Player.exe";
        let (t, c) = (wide(text), wide("Rust Video Player"));
        unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), MB_OK | MB_ICONINFORMATION) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_whole_paths() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(whole("Cargo.toml".into()), here.join("Cargo.toml").into_os_string());
        assert_eq!(whole("src/../Cargo.toml".into()), here.join("Cargo.toml").into_os_string());
        for a in ["--quit", "https://example.org/a.mkv", "not there.mkv", "Z:\\films\\a.mkv", ""] {
            assert_eq!(whole(a.into()), OsString::from(a));
        }
    }
}
