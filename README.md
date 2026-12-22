<p align="center">
  <img src="assets/rust-video-player.svg" width="96" alt="Rust Video Player logo">
</p>

<h1 align="center">Rust Video Player</h1>

<p align="center">
  A free video player for Windows, written in Rust, that makes films, series and anime sharper and smoother.<br>
  AI upscaling, frame generation, a library for your series, and subtitles that time themselves.
</p>

<p align="center">
  <a href="https://github.com/Donatello-dev1/rust-video-player/releases/latest"><img src="https://img.shields.io/github/v/release/Donatello-dev1/rust-video-player?label=download&color=ff8800" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078d4" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/written%20in-Rust-b7410e" alt="Written in Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-GPL--3.0-2f9e44" alt="GPL-3.0"></a>
</p>

<p align="center">
  <img src="docs/images/player.jpg" width="860" alt="Rust Video Player playing a series, with the episode list open">
</p>

## Download

1. Download `Rust-Video-Player.zip` from [the latest release](https://github.com/Donatello-dev1/rust-video-player/releases/latest).
2. Right-click it and choose *Extract All*.
3. Open the new folder and double-click `Rust Video Player.exe`, then drop a video on the window.

Nothing is installed, and there is no account and no tracking (once a day the player asks GitHub whether a new version is out, which can be switched off): the folder can be moved or deleted. Windows may warn the first time because the file is not signed; choose *More info > Run anyway*. Windows 10 or 11, 64-bit, with a DirectX 11 graphics card.

## Features

**Picture**
- **AI upscaling**: NVIDIA RTX Video Super Resolution on RTX cards; Anime4K, AMD FSR 1 and NVIDIA Image Scaling on any GPU.
- **Frame generation**: NVIDIA optical flow or the player's own motion engine, for smooth motion on 120 and 144 Hz screens.
- **Restoration and colour**: noise reduction, debanding, sharpening, deinterlacing, HDR on HDR screens.
- **Compare with the original**: a line you drag across the picture shows the difference.

**Series and films**
- **Library**: pick your folders once; every series appears with pictures, seasons and episodes.
- **Continue watching**: picks up at the same minute and offers the next episode.
- **Skip intro**: openings and credits are found by comparing the sound of two episodes.

**Subtitles**
- Found by themselves next to the film, inside it, or in your downloads, also inside zip, rar and 7z files.
- Timed to the speech automatically, with a timing strip for fine changes.
- Optional search on OpenSubtitles.com with your own free account.

**Everything else**
- Xbox controller support for the couch, cut clips, a sleep timer, surround sound on headphones, DVD and Blu-ray, Chromecast.
- 14 languages: English, العربية, Español, Français, Deutsch, Português, Italiano, Русский, Türkçe, Bahasa Indonesia, Tiếng Việt, 中文, 日本語, 한국어.
- Every feature has an on/off switch, all on one page (Ctrl+K).

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/library.jpg" alt="The library page of a series"><br>The library: a series with its episodes</td>
    <td width="50%"><img src="docs/images/upscaling.jpg" alt="Comparing the original with the upscaled picture"><br>AI upscaling, original on the left of the line</td>
  </tr>
  <tr>
    <td><img src="docs/images/features.jpg" alt="Every feature on one page"><br>Every feature on one page</td>
    <td><img src="docs/framegen-comparison.png" alt="Frame generation compared"><br>Frame generation: blend against NVIDIA optical flow</td>
  </tr>
</table>

## Documentation

- **[User guide](docs/GUIDE.md)**: every feature in detail, shortcuts, the Xbox controller, and measurements of quality and memory.
- **[Technical notes](docs/TECHNICAL_NOTES.md)**: how the graphics driver is asked to upscale, and how sound and picture stay together.
- **[Changes](CHANGELOG.md)**: what is new in each version.

## Building

Windows, with these in `%USERPROFILE%\Tools`: llvm-mingw 20261202 (ucrt-x86_64), FFmpeg 9.1 LGPL shared and libclang 18.1.1; and Rust (`x86_64-pc-windows-gnullvm`) from rustup.

```powershell
.\build.ps1          # builds into .\dist
.\build.ps1 -Check   # type-checks
.\build.ps1 -Test    # runs the unit tests
.\build.ps1 -Share   # makes the zip to give away, with no folder of the building computer inside
```

`Rust Video Player.exe` at the top of this project is the same ready player as in the release, so whoever downloads the code with *Code > Download ZIP* can run it at once; `build.ps1 -Share` renews it.

### Project structure

| File | Role |
|---|---|
| `src/media.rs`, `audio.rs`, `subs.rs` | reading, decoding, sound, subtitles |
| `src/player.rs` | playback state, playlist, tracks, opening files in the background |
| `src/history.rs`, `home.rs` | watch history, "Continue watching" and the episode list |
| `src/library.rs`, `shelf.rs` | the library: finding series and films, names, pictures, the shelf |
| `src/subtrack.rs`, `subsync.rs`, `subui.rs`, `subfind.rs` | subtitles: choice and memory, matching to sound, interface, finding them |
| `src/intro.rs`, `episodes.rs` | finding openings and credits by sound, recognising episodes |
| `src/timing.rs`, `load.rs` | clock, frame selection and GPU-load decisions, with unit tests |
| `src/pipeline.rs`, `gpu.rs`, `shaders/` | upscaling, motion estimation, frame synthesis |
| `src/driver_ai.rs`, `nvof.rs` | NVIDIA and Intel driver features |
| `src/lang.rs`, `arabic.rs`, `mirror.rs`, `src/words/` | the 14 languages and right-to-left layout |
| `src/app.rs`, `ui.rs`, `draw.rs`, `look.rs` | window, interface, drawing, colours and letters |
| `src/settings.rs`, `prefs.rs`, `features.rs`, `hotkeys.rs` | saved settings, preferences, the box of features, keys |
| `src/store.rs`, `update.rs` | files with a copy in case of damage, which two windows can share; the notice of new versions |
| `src/bin/launch.rs` | `Rust Video Player.exe`, which starts the player in `lib` |

## Contributing

Bug reports and ideas are welcome in [Issues](https://github.com/Donatello-dev1/rust-video-player/issues). Please say which Windows, graphics card and video file you used. Pull requests are welcome too; run `.\build.ps1 -Test` before sending one.

## About the name

The name says what the player is written in. It is an independent project, not affiliated with or endorsed by the Rust Foundation
or the Rust Project, and it has nothing to do with the game *Rust*.

## Licence

Rust Video Player is free software under the [GNU General Public License, version 3 or later](LICENSE). Copyright (c) 2026 Rust Video Player contributors. Anyone may use, study, change and share it; whoever shares a changed version must share its code under the same licence.

It stands on [FFmpeg](https://ffmpeg.org), [egui](https://github.com/emilk/egui), AMD FSR 1, NVIDIA Image Scaling and [Anime4K](https://github.com/bloc97/Anime4K); their licences are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
