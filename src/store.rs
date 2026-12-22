//! Small files the player keeps, each with the copy of the last time it could be read beside it. Two windows of the
//! player are two programs, each with these files in its memory. What one writes must not undo what the other wrote.
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the file holds, or its copy when the file is damaged or gone.
pub fn read<T: DeserializeOwned>(p: &Path) -> Option<T> {
    read_with(p, |b| serde_json::from_slice(b).ok())
}

pub fn read_with<T>(p: &Path, f: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    // A file saved again by another program may begin with the mark of UTF-8, which serde does not take.
    let f = |b: &[u8]| f(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b));
    let spare = p.with_extension("bak");
    if let Some((b, x)) = std::fs::read(p).ok().and_then(|b| f(&b).map(|x| (b, x))) {
        if std::fs::read(&spare).ok().as_ref() != Some(&b) {
            put(&spare, "bak-tmp", &b);
        }
        return Some(x);
    }
    let x = std::fs::read(spare).ok().and_then(|b| f(&b))?;
    eprintln!("{} could not be read, using its copy", p.display());
    Some(x)
}

/// Written beside and swapped in, so that the computer going down cannot leave half a file.
pub fn write<T: Serialize>(p: &Path, x: &T) {
    let _ = std::fs::create_dir_all(p.parent().unwrap_or(p));
    if let Ok(b) = serde_json::to_vec_pretty(x) {
        put(p, "tmp", &b);
    }
}

fn put(p: &Path, ending: &str, b: &[u8]) {
    let temp = p.with_extension(ending);
    if std::fs::write(&temp, b).is_ok() {
        let _ = std::fs::rename(temp, p);
    }
}

/// For what the user took out of the file: the copy holds the same as the file from now on.
pub fn renew_copy(p: &Path) {
    match std::fs::read(p) {
        Ok(b) => put(&p.with_extension("bak"), "bak-tmp", &b),
        Err(_) => forget_copy(p),
    }
}

/// For what the user wants forgotten.
pub fn forget_copy(p: &Path) {
    let _ = std::fs::remove_file(p.with_extension("bak"));
}

/// Runs `f` while no other window changes the files.
pub fn alone<R>(f: impl FnOnce() -> R) -> R {
    use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
    unsafe {
        let m = CreateMutexW(None, false, windows::core::w!("Local\\Rust Video Player files")).ok();
        // No longer than a second: a window that hangs must not hold up this one.
        let got = m.is_some_and(|m| [WAIT_OBJECT_0, WAIT_ABANDONED].contains(&WaitForSingleObject(m, 1000)));
        let r = f();
        if let Some(m) = m {
            if got {
                let _ = ReleaseMutex(m);
            }
            let _ = CloseHandle(m);
        }
        r
    }
}

/// A file that another window may write, too.
pub struct Kept {
    file: PathBuf,
    /// When it was written and how long it was, as this window last read or wrote it.
    left: Option<(SystemTime, u64)>,
}

impl Kept {
    pub fn new(file: PathBuf) -> Self {
        Self { file, left: None }
    }

    fn state(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(&self.file).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    pub fn read<T: DeserializeOwned>(&mut self) -> Option<T> {
        let now = self.state();
        let x = read(&self.file);
        self.left = now.filter(|_| x.is_some()); // one that is locked just now is read later
        x
    }

    /// What it holds, if another window has written it since.
    pub fn news<T: DeserializeOwned>(&mut self) -> Option<T> {
        let now = self.state().filter(|n| Some(*n) != self.left)?;
        let bytes = std::fs::read(&self.file).ok()?; // locked just now: asked again next time
        self.left = Some(now);
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()
    }

    pub fn write<T: Serialize>(&mut self, x: &T) {
        write(&self.file, x);
        self.left = self.state();
    }

    pub fn renew_copy(&self) {
        renew_copy(&self.file);
    }

    pub fn forget_copy(&self) {
        forget_copy(&self.file);
    }
}

/// What was changed here, from `was` to `mine`, done to what the file holds `now`.
pub fn together<T: Serialize + DeserializeOwned>(was: &T, mine: &T, now: Value) -> Option<T> {
    serde_json::from_value(merge(&serde_json::to_value(was).ok()?, serde_json::to_value(mine).ok()?, now)).ok()
}

fn merge(was: &Value, mine: Value, now: Value) -> Value {
    match (mine, now) {
        (mine, now) if mine == *was => now,
        (Value::Object(mine), Value::Object(mut now)) => {
            for k in was.as_object().into_iter().flat_map(|w| w.keys()).filter(|k| !mine.contains_key(*k)) {
                now.remove(k); // taken out here
            }
            for (k, v) in mine {
                match (was.get(&k), now.remove(&k)) {
                    (w, Some(n)) => _ = now.insert(k, merge(w.unwrap_or(&Value::Null), v, n)),
                    (Some(w), None) if *w == v => {} // taken out there, and not touched here
                    _ => _ = now.insert(k, v),
                }
            }
            Value::Object(now)
        }
        (mine, _) => mine,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn two_windows_do_not_undo_each_other() {
        let was = json!({ "volume": 1.0, "folder": null, "eq": [0, 0], "series": { "a": { "off": 1 }, "b": { "off": 2 }, "c": {} } });
        let mine = json!({ "volume": 0.5, "folder": null, "eq": [0, 0], "series": { "a": { "off": 1, "size": 3 }, "c": {}, "d": { "off": 4 } } });
        let now = json!({ "volume": 1.0, "folder": "x", "eq": [1, 1], "series": { "a": { "off": 9 }, "b": { "off": 2 }, "d": { "size": 5 }, "e": {} } });
        let both = json!({ "volume": 0.5, "folder": "x", "eq": [1, 1], "series": { "a": { "off": 9, "size": 3 }, "d": { "off": 4, "size": 5 }, "e": {} } });
        assert_eq!(merge(&was, mine.clone(), now), both);
        assert_eq!(merge(&was, mine.clone(), was.clone()), mine, "nobody else wrote");
        assert_eq!(together(&vec![1], &vec![2], json!([3])), Some(vec![2]));
        assert_eq!(together(&vec![1], &vec![2], json!("no list")), Some(vec![2]));
        assert_eq!(together(&vec![1], &vec![1], json!("no list")), None);
    }

    #[test]
    fn what_another_window_wrote_is_noticed() {
        let d = std::env::temp_dir().join(format!("rust-video-player-kept-{}", std::process::id()));
        let f = d.join("x.json");
        let (mut a, mut b) = (Kept::new(f.clone()), Kept::new(f.clone()));
        assert_eq!((a.read::<Vec<u32>>(), a.news::<Vec<u32>>()), (None, None));
        a.write(&vec![1]);
        assert_eq!(a.news::<Vec<u32>>(), None, "its own");
        assert_eq!((b.read(), b.news::<Vec<u32>>()), (Some(vec![1]), None));
        b.write(&vec![1, 2]);
        assert_eq!((a.news(), a.news::<Vec<u32>>()), (Some(vec![1, 2]), None), "told once");
        // Locked by another program as it starts, and free again before it writes anything.
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::remove_file(f.with_extension("bak")).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&f).unwrap();
        let mut late = Kept::new(f.clone());
        assert_eq!(late.read::<Vec<u32>>(), None);
        drop(lock);
        assert_eq!(late.news(), Some(vec![1, 2]));
        // The same while it runs, and by an editor that puts a mark before the text.
        std::fs::write(&f, b"\xef\xbb\xbf[1, 2, 3, 4]").unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&f).unwrap();
        assert_eq!(late.news::<Vec<u32>>(), None, "locked");
        drop(lock);
        assert_eq!((late.news(), late.news::<Vec<u32>>()), (Some(vec![1, 2, 3, 4]), None));
        std::fs::write(&f, b"[1, 2, 3").unwrap();
        assert_eq!(a.news::<Vec<u32>>(), None, "damaged");
        std::fs::remove_dir_all(d).unwrap();
        assert_eq!(a.news::<Vec<u32>>(), None, "gone");
    }

    #[test]
    fn one_window_at_a_time() {
        let busy = std::sync::atomic::AtomicU32::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    alone(|| {
                        assert_eq!(busy.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 0);
                        assert_eq!(alone(|| 7), 7, "one in the other");
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        busy.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    })
                });
            }
        });
    }

    #[test]
    fn a_damaged_file_is_replaced_by_its_copy() {
        let d = std::env::temp_dir().join(format!("rust-video-player-store-{}", std::process::id()));
        let f = d.join("x.json");
        assert_eq!(read::<Vec<u32>>(&f), None);
        write(&f, &vec![1, 2]);
        assert_eq!(read(&f), Some(vec![1, 2]));
        for bad in [&b"[1, 2"[..], b"", &[0; 50], b"{\"a\": 1}"] {
            std::fs::write(&f, bad).unwrap();
            assert_eq!(read(&f), Some(vec![1, 2]), "{bad:?}");
        }
        std::fs::remove_file(&f).unwrap();
        assert_eq!(read(&f), Some(vec![1, 2]));
        std::fs::write(&f, b"\xEF\xBB\xBF[3]").unwrap();
        assert_eq!(read(&f), Some(vec![3]));
        forget_copy(&f);
        std::fs::write(&f, b"").unwrap();
        assert_eq!(read::<Vec<u32>>(&f), None);
        std::fs::remove_dir_all(d).unwrap();
    }
}
