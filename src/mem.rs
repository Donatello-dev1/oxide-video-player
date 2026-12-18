//! How much memory the player has taken for itself, at moments worth knowing, for tests (`--probe` prints them).
use std::sync::Mutex;

static SEEN: Mutex<Vec<(&'static str, u32, u32)>> = Mutex::new(vec![]);

/// Private memory of this process in megabytes.
pub fn now() -> u32 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut _, m.cb) };
    if ok.is_ok() { (m.PrivateUsage >> 20) as u32 } else { 0 }
}

/// Hands back to Windows what the heaps hold but nobody uses any more, as after a burst of work. Returns the megabytes
/// given back. Takes a few milliseconds, so it is done at quiet moments only. `whole`: also what is in memory but not
/// needed now, as while paused; it comes back by itself when it is used.
pub fn give_back(whole: bool) -> u32 {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Memory::{GetProcessHeaps, HeapCompact, HEAP_FLAGS};
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    let before = private_set();
    unsafe {
        let mut all = [HANDLE::default(); 64];
        let n = (GetProcessHeaps(&mut all) as usize).min(all.len());
        for h in &all[..n] {
            HeapCompact(*h, HEAP_FLAGS(0));
        }
        if whole {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
    before.saturating_sub(private_set())
}

/// What Task Manager shows: the memory of this process in use now that no other process shares, in megabytes.
pub fn private_set() -> u32 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut _, m.cb) };
    if ok.is_ok() { (m.PrivateWorkingSetSize >> 20) as u32 } else { 0 }
}

pub fn note(what: &'static str) {
    let n = now();
    if let Ok(mut s) = SEEN.lock() {
        s.push((what, n, ours()));
    }
}

pub fn seen() -> Vec<(&'static str, u32, u32)> {
    SEEN.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Bytes the player's own code holds at this moment, apart from libraries and drivers.
pub struct Counting;
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        LIVE.fetch_sub(l.size(), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n.wrapping_sub(l.size()), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.realloc(p, l, n) }
    }
}

pub fn ours() -> u32 {
    (LIVE.load(std::sync::atomic::Ordering::Relaxed) >> 20) as u32
}
