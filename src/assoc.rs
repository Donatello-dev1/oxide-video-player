//! Makes the player known to Windows, so that it can open videos on a double click. Only for this user, and only when
//! asked. Which program opens a kind of file is Windows' question to the user; programs may not decide that themselves.
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub const KINDS: [&str; 15] = ["mkv", "mp4", "avi", "mov", "webm", "m4v", "ts", "m2ts", "mpg", "mpeg", "wmv", "flv", "ogv", "vob", "3gp"];

const CLASS: &str = r"Software\Classes\RustVideoPlayer.Video";
const APP: &str = r"Software\Classes\Applications\rust-video-player.exe";
const ABOUT: &str = r"Software\RustVideoPlayer\Capabilities";
const LIST: &str = r"Software\RegisteredApplications";

/// What is written: key, name of the value, text. An empty name is the key's own value.
fn entries(exe: &str) -> Vec<(String, String, String)> {
    let mut v = vec![];
    let mut put = |k: &str, n: &str, t: String| v.push((k.to_string(), n.to_string(), t));
    let open = format!("\"{exe}\" \"%1\"");
    put(CLASS, "", "Video".into());
    put(CLASS, "FriendlyTypeName", "Video".into());
    put(&format!(r"{CLASS}\DefaultIcon"), "", format!("\"{exe}\",0"));
    put(&format!(r"{CLASS}\shell\open\command"), "", open.clone());
    put(APP, "FriendlyAppName", crate::name::NAME.into());
    put(&format!(r"{APP}\shell\open\command"), "", open);
    put(ABOUT, "ApplicationName", crate::name::NAME.into());
    put(ABOUT, "ApplicationDescription", "Plays films and series".into());
    put(ABOUT, "ApplicationIcon", format!("\"{exe}\",0"));
    put(LIST, "RustVideoPlayer", ABOUT.into());
    for k in KINDS {
        put(&format!(r"{APP}\SupportedTypes"), &format!(".{k}"), String::new());
        put(&format!(r"{ABOUT}\FileAssociations"), &format!(".{k}"), "RustVideoPlayer.Video".into());
        put(&format!(r"Software\Classes\.{k}\OpenWithProgids"), "RustVideoPlayer.Video", String::new());
    }
    v
}

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn set(key: &str, name: &str, text: &str) -> bool {
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let n = wide(name);
    let name = if name.is_empty() { PCWSTR::null() } else { PCWSTR(n.as_ptr()) };
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &wide(key), name, REG_SZ.0, Some(data.as_ptr() as _), data.len() as u32 * 2).is_ok() }
}

fn get(key: &str, name: &str) -> Option<String> {
    let mut b = vec![0u16; 2048];
    let mut n = b.len() as u32 * 2;
    let v = wide(name);
    let name = if name.is_empty() { PCWSTR::null() } else { PCWSTR(v.as_ptr()) };
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, &wide(key), name, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)).is_ok() };
    ok.then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}

fn exe() -> Option<String> {
    Some(std::env::current_exe().ok()?.to_string_lossy().into_owned())
}

/// Known to Windows under the place where the program lies now.
pub fn known() -> bool {
    let Some(e) = exe() else { return false };
    get(&format!(r"{CLASS}\shell\open\command"), "").is_some_and(|c| c.to_lowercase().contains(&e.to_lowercase()))
}

pub fn register() -> bool {
    let Some(e) = exe() else { return false };
    let ok = entries(&e).iter().all(|(k, n, t)| set(k, n, t));
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    ok
}

pub fn open_folder(d: &std::path::Path) {
    let d = windows::core::HSTRING::from(d.as_os_str());
    unsafe { ShellExecuteW(None, w!("explore"), &d, None, None, SW_SHOWNORMAL) };
}

/// A page in the user's browser.
pub fn open_page(url: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &windows::core::HSTRING::from(url), None, None, SW_SHOWNORMAL) };
}

/// A folder with this file picked in it.
pub fn show_file(f: &std::path::Path) {
    let a = windows::core::HSTRING::from(format!("/select,\"{}\"", f.display()));
    unsafe { ShellExecuteW(None, w!("open"), w!("explorer.exe"), &a, None, SW_SHOWNORMAL) };
}

pub fn unregister() {
    remove([CLASS, APP, ABOUT], "RustVideoPlayer", "RustVideoPlayer.Video");
}

fn remove(keys: [&str; 3], listed: &str, class: &str) {
    unsafe {
        for k in keys {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &wide(k));
        }
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &wide(LIST), &wide(listed));
        for k in KINDS {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &wide(&format!(r"Software\Classes\.{k}\OpenWithProgids")), &wide(class));
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

/// Windows' own page, where the user makes the choice.
pub fn choose() {
    unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=RustVideoPlayer"), None, None, SW_SHOWNORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_written_is_under_our_own_names() {
        let e = entries(r"C:\Pro grams\rust-video-player.exe");
        assert!(e.iter().any(|x| x.0.ends_with("command") && x.2 == "\"C:\\Pro grams\\rust-video-player.exe\" \"%1\""));
        for (k, n, _) in &e {
            // Never the choice itself, nor a value that belongs to another program.
            assert!(k.contains("RustVideoPlayer") || k.contains("rust-video-player.exe") || n.contains("RustVideoPlayer"), "{k} {n}");
            assert!(!k.contains("UserChoice"));
        }
        assert_eq!(e.iter().filter(|x| x.0.ends_with("FileAssociations")).count(), KINDS.len());
    }
}
