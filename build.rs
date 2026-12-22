//! Puts the player's icon into rust-video-player.exe, so that Explorer, the shortcut and the files the player opens show it.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/rust-video-player.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = std::fs::canonicalize("assets/rust-video-player.ico").unwrap();
    // The resource compiler takes forward slashes in its own file.
    let rc = out.join("icon.rc");
    // The icon, and the name Task Manager and the file's properties show instead of the file name.
    let name = "Rust Video Player";
    let v = env!("CARGO_PKG_VERSION");
    let n: Vec<&str> = v.split('.').collect();
    let rc_text = format!(
        "1 ICON \"{icon}\"\n1 VERSIONINFO\nFILEVERSION {a},{b},{c},0\nPRODUCTVERSION {a},{b},{c},0\nFILEOS 0x40004\nFILETYPE 0x1\n{{\n BLOCK \"StringFileInfo\"\n {{\n  BLOCK \"040904B0\"\n  {{\n   VALUE \"FileDescription\", \"{name}\"\n   VALUE \"ProductName\", \"{name}\"\n   VALUE \"FileVersion\", \"{v}\"\n   VALUE \"ProductVersion\", \"{v}\"\n   VALUE \"OriginalFilename\", \"rust-video-player.exe\"\n  }}\n }}\n BLOCK \"VarFileInfo\"\n {{\n  VALUE \"Translation\", 0x409, 1200\n }}\n}}\n",
        icon = ico.to_string_lossy().replace('\\', "/").trim_start_matches("//?/"),
        a = n[0], b = n.get(1).unwrap_or(&"0"), c = n.get(2).unwrap_or(&"0"),
    );
    std::fs::write(&rc, rc_text).unwrap();
    let res = out.join("icon.res.o");
    // build.ps1 puts llvm-mingw on the PATH; without it the player is built without an icon of its own.
    let done = ["x86_64-w64-mingw32-windres", "llvm-windres", "windres"].iter().any(|tool| {
        std::process::Command::new(tool).args(["-O", "coff", "-i"]).arg(&rc).arg("-o").arg(&res).status().is_ok_and(|s| s.success())
    });
    if done {
        println!("cargo:rustc-link-arg-bins={}", res.display());
    } else {
        println!("cargo:warning=no resource compiler found: rust-video-player.exe gets no icon");
    }
}
