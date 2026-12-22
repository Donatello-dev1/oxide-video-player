//! Lets a new launch hand its files to a player that was closed but kept ready, so the window appears at once.
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Wake {
    Show(Vec<String>),
    Quit,
}

/// One pipe per user and desktop session.
fn pipe_name(player: &str) -> String {
    let mut session = 0;
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    format!(r"\\.\pipe\{player}-{}-{session}", std::env::var("USERNAME").unwrap_or_default())
}

/// Returns true when a waiting player took the request, in which case this process has nothing left to do.
pub fn hand_over(w: &Wake) -> bool {
    send(&pipe_name(crate::name::SHORT), w).unwrap_or(false)
}

fn send(name: &str, w: &Wake) -> std::io::Result<bool> {
    // The other side serves one request at a time and needs a moment between two.
    let mut tries = 0;
    let mut f = loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && tries < 20 => tries += 1,
            r => break r?,
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    unsafe {
        // Only the program the user just started may bring a window to the front; pass that right on.
        let mut pid = 0;
        if GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle()), &mut pid).is_ok() {
            let _ = AllowSetForegroundWindow(pid);
        }
    }
    let mut line = serde_json::to_vec(w)?;
    line.push(b'\n');
    f.write_all(&line)?;
    let mut answer = [0u8];
    f.read_exact(&mut answer)?;
    Ok(answer[0] == 1)
}

/// The receiving side. Requests are accepted only while `waiting` is set.
#[derive(Clone, Default)]
pub struct Listener {
    waiting: Arc<AtomicBool>,
    /// Requests to show something are also taken while the window is open.
    share: Arc<AtomicBool>,
    owner: Arc<AtomicBool>,
}

impl Listener {
    pub fn start(on_wake: impl Fn(Wake) + Send + 'static) -> Self {
        Self::on(pipe_name(crate::name::SHORT), on_wake)
    }

    fn on(name: String, on_wake: impl Fn(Wake) + Send + 'static) -> Self {
        let l = Self::default();
        let me = l.clone();
        std::thread::spawn(move || me.serve(&name, on_wake));
        l
    }

    /// Starts accepting. False when another player already has this role.
    pub fn wait(&self) -> bool {
        let ok = self.owner.load(SeqCst);
        self.waiting.store(ok, SeqCst);
        ok
    }

    pub fn set_share(&self, on: bool) {
        self.share.store(on, SeqCst);
    }

    /// Stops accepting, because the window is back.
    pub fn stop_waiting(&self) {
        self.waiting.store(false, SeqCst);
    }

    fn serve(&self, name: &str, on_wake: impl Fn(Wake)) {
        let pipe = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(name),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                65536,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            return;
        }
        let file = unsafe { std::fs::File::from_raw_handle(pipe.0) };
        self.owner.store(true, SeqCst);
        loop {
            if let Err(e) = unsafe { ConnectNamedPipe(pipe, None) } {
                if e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                    self.owner.store(false, SeqCst);
                    return;
                }
            }
            let mut line = String::new();
            let read = BufReader::new((&file).take(1 << 20)).read_line(&mut line);
            let wake = read.ok().and_then(|_| serde_json::from_str::<Wake>(&line).ok());
            let accepted = wake.filter(|w| self.waiting.swap(false, SeqCst) || (matches!(w, Wake::Show(_)) && self.share.load(SeqCst)));
            let _ = (&file).write_all(&[accepted.is_some() as u8]);
            if let Some(w) = accepted {
                on_wake(w);
            }
            let _ = file.sync_all(); // lets the other side read the answer before the pipe is cut
            let _ = unsafe { DisconnectNamedPipe(pipe) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_taken_once_and_only_while_waiting() {
        let name = format!(r"\\.\pipe\RustVideoPlayer-test-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let l = Listener::on(name.clone(), move |w| tx.send(w).unwrap());
        while !l.owner.load(SeqCst) {
            std::thread::yield_now();
        }
        let w = Wake::Show(vec!["C:\\أفلام\\فيلم 1.mkv".into()]);
        assert!(!send(&name, &w).unwrap(), "a visible player keeps its own window");
        assert!(l.wait());
        assert!(send(&name, &w).unwrap());
        assert_eq!(rx.recv().unwrap(), w);
        assert!(!send(&name, &w).unwrap(), "already woken");
        l.set_share(true);
        assert!(send(&name, &w).unwrap() && rx.recv().unwrap() == w, "an open window takes files when it may");
        assert!(!send(&name, &Wake::Quit).unwrap(), "but is not closed from outside");
        l.set_share(false);
        let second = Listener::on(name, |_| {});
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!second.wait(), "only one player can wait");
    }
}
