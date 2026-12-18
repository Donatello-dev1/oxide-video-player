//! The player's name, and the folders named after it.
use std::path::PathBuf;

pub const NAME: &str = "Oxide Video Player";
/// After a film's title in the window's caption.
pub const SHORT: &str = "Oxide";
/// The folder name in the user's application data, pictures and videos, and in the temp folder.
pub const FOLDER: &str = "Oxide";

/// Settings, history and library.
pub fn data() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(FOLDER))
}

fn home(f: &str) -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(f).join(FOLDER)
}

pub fn pictures() -> PathBuf {
    home("Pictures")
}

pub fn videos() -> PathBuf {
    home("Videos")
}
