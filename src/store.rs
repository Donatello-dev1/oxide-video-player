//! Small files the player keeps, each with the copy of the last time it could be read beside it.
use serde::{de::DeserializeOwned, Serialize};
use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::*;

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
