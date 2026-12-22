//! Playlists as files: M3U, which every player knows, and PLS for reading.
use std::path::Path;

pub fn is_list(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["m3u", "m3u8", "pls"].contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// The entries with complete paths. `None` for a live stream, which looks the same from outside but is one film.
pub fn read(p: &Path) -> Option<Vec<String>> {
    let text = crate::subs::decode_text(&std::fs::read(p).ok()?, 0);
    if text.contains("#EXT-X-") {
        return None;
    }
    let dir = p.parent().unwrap_or(Path::new(""));
    let whole = |s: &str| {
        let s = s.trim().trim_matches('"');
        let s = s.strip_prefix("file:///").unwrap_or(s);
        if s.contains("://") { s.to_string() } else { dir.join(s).to_string_lossy().into_owned() }
    };
    let lines = text.lines().map(|l| l.trim().trim_start_matches('\u{feff}')).filter(|l| !l.is_empty());
    let pls = text.trim_start_matches('\u{feff}').trim_start().to_lowercase().starts_with("[playlist]");
    Some(if pls {
        lines.filter_map(|l| l.split_once('=').filter(|(k, _)| k.to_lowercase().starts_with("file")).map(|x| whole(x.1))).collect()
    } else {
        lines.filter(|l| !l.starts_with('#')).map(whole).collect()
    })
}

pub fn write(files: &[String]) -> String {
    let mut s = String::from("#EXTM3U\r\n");
    for f in files {
        let name = Path::new(f).file_stem().map_or(f.clone(), |n| n.to_string_lossy().into_owned());
        s += &format!("#EXTINF:-1,{name}\r\n{f}\r\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_lists_are_read_back() {
        let d = std::env::temp_dir().join(format!("rust-video-player-lists-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |n: &str, t: &str| {
            std::fs::write(d.join(n), t).unwrap();
            read(&d.join(n))
        };
        let files = vec!["E:\\\u{623}\u{641}\u{644}\u{627}\u{645}\\1.mkv".to_string(), "https://example.com/a.mp4".into()];
        assert_eq!(put("a.m3u8", &write(&files)).unwrap(), files);
        let here = d.join("film.mkv").to_string_lossy().into_owned();
        assert_eq!(put("b.m3u", "\u{feff}#EXTM3U\nfilm.mkv\n\n# note\n").unwrap(), [here.clone()]);
        assert_eq!(put("c.pls", "[playlist]\nNumberOfEntries=1\nFile1=film.mkv\nTitle1=x\n").unwrap(), [here]);
        assert!(put("live.m3u8", "#EXTM3U\n#EXT-X-VERSION:3\nseg.ts\n").is_none(), "a stream is played, not listed");
        assert!(is_list(Path::new("x.M3U")) && !is_list(Path::new("x.mkv")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn damaged_lists() {
        let f = std::env::temp_dir().join(format!("rust-video-player-torture-{}.m3u", std::process::id()));
        let v = ["#EXTM3U\r\n#EXTINF:-1,x\r\nE:\\a.mkv\r\nfile:///C:/b.mkv\n", "[playlist]\nFile1=film.mkv\nTitle1=x\nNumberOfEntries=1\n"].map(|s| s.as_bytes().to_vec());
        crate::torture::run("lists", &v, &["File=", "://", "file:///", "[playlist]", "\""], 2000, |b| {
            std::fs::write(&f, b).unwrap();
            for x in read(&f).unwrap_or_default() {
                let _ = (crate::disc::stream(&x), crate::disc::is(Path::new(&x)), crate::disc::name(Path::new(&x)), crate::episodes::name(Path::new(&x)));
            }
        });
        let _ = std::fs::remove_file(f);
    }
}
