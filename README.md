# Oxide Video Player

A video player for Windows, written in Rust, with GPU upscaling and frame generation.

**To use it:** download `Oxide-Video-Player.zip` from [Releases](https://github.com/Donatello-dev1/oxide-video-player/releases/latest),
right-click it > *Extract All*, open the new folder and double-click `Oxide Video Player.exe`, then drop a video on the window. Windows 10 or 11, 64-bit. Nothing is installed; the folder
can be moved or deleted. Windows may warn the first time because the file is not signed: *More info > Run anyway*.

The same player is also at the top of this project: whoever downloads it with *Code > Download ZIP* can unpack it and
double-click `Oxide Video Player.exe` there. To build it yourself, see [Building](#building).

Closing the window hides the player and it stays loaded, so it opens instantly next time. An icon next to the clock
shows that it is running: click to open, right-click to quit. Turn this off with *Preferences > Interface > Stay ready after closing*, or end the
player completely with Ctrl+Q. *Home* in the bottom bar (Backspace) leaves a film for the start page.

The start page holds a *Library*: pick folders once (*Folders > Add folders*, a whole drive is fine) and every series and film in them
appears with a picture taken from the film, or with `poster.jpg`/`folder.jpg` when there is one. A series opens a page with its seasons,
episodes, extras and what was watched. Folders of phones, games and programs are passed over, and so are clips under 25 MB. *View > Library on the start page*
switches it off. `oxide --library FOLDER` lists what would be shown.
A title can be renamed, also in Arabic, and given another picture: a moment of any episode, a picture file, or what is on screen (*Video > Use this moment
as the library picture*). Episodes, seasons or everything can be marked as watched; pressing the same button again takes that back. Names and pictures are
kept in `%APPDATA%\Oxide\titles.json`; the files themselves are never touched.
Right-click a title and choose *Remove from library* to take it off the shelf (it can be brought back for ten seconds);
*Preferences > Files > Bring back all* or adding its folder again returns it.

### Xbox controller

Found by itself within half a second, by cable or wireless (XInput; `src/pad.rs` reads it, `src/couch.rs` decides what it does). It only acts while the
player's window is in front. *Preferences > Controller* switches it, its vibration and the button hints off, and shows all buttons.

| | Watching | Library and panels |
|---|---|---|
| A / B | play and pause / back to the series | choose / back |
| X / Y | subtitles / skip intro, next episode, or what is playing | options, mark as watched / continue |
| LT, RT, left stick | wind, faster the harder they are pushed; the film goes there when let go | leaf through / move |
| Cross | 10 seconds, volume | move |
| LB, RB | episode before, after | season or page before, after |
| Right stick | press: compare with the original | a pointer, press to click |
| Menu / View | quick menu / full screen | the same |

Losing the controller pauses the film. `oxide --pad 20` prints what is read from it for 20 seconds.

The window fills the screen at first and afterwards opens the way it was left.

## Continue watching

The empty screen shows what was watched last; a click continues at the same minute, or offers the next episode when one is
finished. *Episodes* (Ctrl+E) lists every episode of the series with what has been seen. Films and episodes of three
minutes or more are remembered, only on this computer, in `%APPDATA%\Oxide`. *Preferences > Playback > Remember what I watch* turns it
off, and *Preferences > Files > Watch history > Clear* empties it.

## Series

Near the end of an episode a card offers the next one (Enter plays it, *Stay here* declines). Episodes are recognised by
file name (`S01E02`, `1x02`, `Episode 5`, `الحلقة 5`, `Name - 05`) in the same folder or the next season's folder. The
card appears when a credits chapter starts, otherwise 30 seconds before the end. Options are in the Playback menu.

**Skip intro** appears while the opening plays (Enter skips). The opening and the closing credits are found by comparing the
sound of two episodes of the same season, once per episode, in the background; chapters are used when the file has them.
It needs at least two episodes on the computer. The Playback menu can turn it off or make it skip without asking.
`oxide --intros EPISODE` lists what is found for a series.

Resting the mouse on a card enlarges it and plays silent scenes from the part already seen. A film paused for four seconds with
nothing touched shows its title, episode and remaining time over the picture. The mouse over the time bar shows a
picture of that moment, and small lines show where the chapters of the file begin. Each can be switched off in the View menu.

## Subtitles

*Subtitles* (Ctrl+U) opens everything in one place while the film keeps playing.

- **Files**: tracks in the film, files beside it, in a `Subs` folder, or added by hand (also by dropping). A file added from
  another folder is followed for the other episodes by episode number. If a dropped file
  belongs to another episode, the matching file of the playing episode is used and a message says so. A second translation can be shown at the top.
- **Appearance**: font, size, height, outline, shadow, background, colours. ASS styling (colours, fonts, places) is respected;
  karaoke, rotation and animation are not.
- **Lines**: all dialogue, searchable; a click jumps there.
- Reads SRT, ASS, SSA, WebVTT, SAMI, MicroDVD, MPL2, SubViewer, TMPlayer, TTML, PGS and VobSub, in any encoding; an archive dropped on the window
  gives the file for the episode that plays. `oxide --lines FILE` prints what is read.
- **Timing strip** (Ctrl+D): drag the lines against the speech curve and watch the picture follow. *Line starts now*, *Match to
  speech* (finds the timing from the sound), *Gets worse over time?* for subtitles that drift (fit the start, then the end), *Save corrected file*.

Subtitles come on by themselves, for every new series and each next episode: the language of your keyboard first, then English
(switch: *Subtitles > Automatic subtitles*; off means every film starts without). They are looked for next to the film, inside it, and in the folders of the desktop
and the downloads, by series name, season and episode; another name of the series and numbering that runs on through the seasons
are recognised when the folders give them away. Films, OVAs and specials are included, and so are subtitles inside zip, rar and 7z files
(up to 20 MB; copies are kept in `%APPDATA%\Oxide\unpacked`). All of them, also those inside the film, are timed by the sound
track that is playing, for every episode on its own. Each of the three has a switch of its own. Nothing is fetched
from the internet by itself. `oxide --subs FOLDER` lists what would be used.

*Find subtitles online...* in the same panel (`src/online.rs`) searches OpenSubtitles.com by the name, the episode and the service's checksum of the file, and
downloads with the user's own free account: a key made there under *API consumers*, name and password, kept in `%APPDATA%\Oxide\opensubtitles.bin`
locked by Windows for this user, and sent to that site only. Machine translations are left out. Files go to `%APPDATA%\Oxide\downloaded` and are used like
any file added by hand. A switch in the box of features takes the button away. `--subtitle-server http://127.0.0.1:PORT` uses a server of your own for tests.

Choice, timing and look, and the sound track picked in the Audio menu or with B, are remembered per series in `%APPDATA%\Oxide\subtitles.json`; under the timing strip, *Automatic* leaves the timing to the speech, and *Mine* (all episodes or this one) is what you set by hand and is never changed.
Ctrl with + and -, or Ctrl with the wheel over the picture, resizes the text; Ctrl+0 returns to normal. G and H shift the timing, comma and full stop step between lines, V switches tracks.

## Technology panel (Ctrl+T)

Every side panel closes with its cross, its shortcut, or by dragging its inner edge out of the window.

| Tab | What it offers |
|---|---|
| Upscaling | NVIDIA RTX Video Super Resolution (or Intel's equivalent), Anime4K, AMD FSR 1, NVIDIA Image Scaling, Lanczos, bilinear, a switch to turn it off (it comes back with the same method), and a before/after divider |
| Frame generation | NVIDIA optical flow, shader motion compensation, blending; 2x, 3x, 4x or match the screen |
| Restoration | Noise reduction, debanding, sharpening, deinterlacing |
| Colour | Brightness, contrast, saturation, gamma, hue, HDR film peak |
| Audio | Loudness levelling, delay, 10-band equaliser |
| Status | What the GPU is really doing |

Upscaling, frame generation, restoration and colour are kept for each series, and once for all films together: what is changed while one plays belongs to it
and comes back with it (`Settings::follow`). Everything else has the usual ones, which are those set on the start page; *Make it the usual* and *Back to the
usual* stand at the top of the panel. *Preferences > Video > Picture settings for each series* turns this off without forgetting them.

If the GPU cannot keep up, the player first lightens the motion search, then swaps AI upscaling for FSR, then pauses
frame generation, and says so.

## Memory

The same films in a window of 1280 x 720, without upscaling or frame generation. "Task Manager" is the memory Task Manager shows.

| | Task Manager / graphics card |
|---|---|
| HEVC 10-bit 1080p | 60 / 203 MB |
| H.264 1080p with subtitles | 60 / 119 MB |
| 60 fps 1080p | 64 / 143 MB |

Pictures on their way to the screen are kept in ten bits a colour (`gpu::PICTURE`), the window's textures only on the graphics card, and the
hardware decoder works in one thread with two spare surfaces. `--probe` prints the private memory at each step of starting and opening a film
(`src/mem.rs`). At quiet moments (a film has settled, a pause, the start page) the player hands memory it no longer uses back to Windows (`mem::give_back`); while paused or on the start page also what it does not need right now, which comes back by itself when used. A technology switched off lets go of its textures at once. What the driver keeps for RTX upscaling and NVIDIA optical flow goes only with the device, so the device is made anew at the next pause, on the start page or as the next film begins; never in the middle of a film, where it would stop for half a second.

## Measured on an RTX 4060

Big Buck Bunny, 1920x1080, against the real frames. PSNR: higher is closer to the original.

| Frame generation | PSNR | | Upscaling 960x540 to 1080p | PSNR |
|---|---|---|---|---|
| Off (frame repeated) | 34.8 dB | | Bilinear | 33.4 dB |
| Blend | 41.0 dB | | Lanczos | 33.7 dB |
| Motion compensated | 43.8 dB | | FSR 1 | 33.7 dB |
| NVIDIA optical flow | 43.6 dB | | Anime4K | 33.5 dB |
| | | | RTX Video | 33.4 dB |
| | | | NIS (50% sharpness) | 29.6 dB |

On screens above 90 Hz up to three finished pictures wait for their refresh while a film plays. AI upscaling keeps the GPU
busy for about 12 ms at a stretch, and without the wait 3x, 4x and Match display came out uneven.

PSNR punishes sharpening, so judge the upscalers by eye with the Compare box (drag the line on the picture). This was one four-second clip.

Motion that cannot be followed, such as flapping wings, falls back to the nearest real frame in that area. This costs a
little PSNR but keeps objects whole.

### Upscalers on a cartoon

Four scenes of a 10-bit HEVC cartoon, reduced to 720x540 and enlarged back to 1440x1080. *Sharpness* is the edge strength
compared with the original (100%); the last column is the time per frame for 1440x1080 to 1920x1440.

| | PSNR | SSIM | Sharpness | Time |
|---|---|---|---|---|
| Bilinear | 37.7 dB | 0.985 | 78% | 2.7 ms |
| Lanczos | 41.3 dB | 0.991 | 90% | 3.3 ms |
| FSR 1 | 40.3 dB | 0.990 | 92% | 3.0 ms |
| Anime4K | 40.6 dB | 0.991 | 94% | 5.6 ms |
| NIS | 35.4 dB | 0.982 | 113% | 2.8 ms |
| RTX Video | 34.7 dB | 0.972 | 132% | 12.3 ms |

RTX Video redraws edges and shifts colours by up to 3 of 255, so it scores low here while looking sharpest. NVIDIA driver 621.01
loses the device on 10-bit video below about 900 pixels across; such video is handed to it in 8 bits. If the device is
still lost twice within 30 seconds, the player stays with FSR. Repeat with `oxide --uptest OUTDIR FULL SMALL ...`

### Harder frame-generation test

Six live-action research clips (tennis, football, a face, skating, a city) with every second frame removed and rebuilt.
*Damage* is the error in the worst hundredth of the picture, which is what the eye notices; lower is better.

| | PSNR | Damage |
|---|---|---|
| Frame repeated | 21.0 dB | 91 |
| Blend | 24.0 dB | 65 |
| Motion engine, first version | 27.3 dB | 71 |
| Motion engine, current | 30.2 dB | 49 |

The same instant in Blend and NVIDIA optical flow: [docs/framegen-comparison.png](docs/framegen-comparison.png) (the third picture is a mode that has been removed).
Repeat with `oxide --fgtest 2 - CLIP...`

## Picture, windows, sound device and playlists

- *Video > Size and shape*: fill the screen (C), another shape (A), larger (Z), stretch. Remembered per series.
- *Video > Small window on top* (Ctrl+M): drag it anywhere, pull its corner, double click to return.
- *Audio > Play on*: another sound device than Windows uses. When it is unplugged, Windows' choice stands in until it is back.
- *Media > Save playlist*: M3U8. M3U, M3U8 and PLS are read; a local file of a live stream is played as such.
- *Preferences > Files > Open videos with a double click* makes the player known to Windows (`src/assoc.rs`, only under this user) and opens Windows' page for the choice.
  *Preferences > Interface > Open everything in this window* sends such files to the player that is already open.
- Signs of ASS subtitles (moving, turned, faded, drawn) are drawn by libass (`src/signs.rs`), with fonts attached to the film; dialogue keeps the player's own look.

## Clips and the sleep timer

- *Video > Cut out a clip* (X, or the scissors below the film) opens a strip with the last ten seconds picked; drag its ends or
  press *Begins here* and *Ends here*. *Save clip* writes an MP4 (H.264 by the graphics card where it can, AAC, ordinary colours,
  at most 1080 lines) to `Videos\Oxide` while the film goes on, with the subtitles drawn as they are seen (`src/clip.rs`,
  `src/clipui.rs`). *Copy* puts the file on the clipboard. `oxide --clip FILM FROM TO OUT [AUDIO STREAM]` does it without a window.
- *Playback > Sleep timer* (or the moon below the film; `src/sleep.rs`): after 15 to 90 minutes the sound goes down and the film
  pauses, or nothing follows this film. If wanted the computer sleeps half a minute later.
- Both are switched off in the box of features or in the preferences; buttons, menus and the key go with them.

## HDR and surround sound

- HDR films (PQ, HLG) go to the screen as they are when HDR is on in Windows for it (`src/light.rs` asks; *Preferences > Video >
  HDR on HDR screens*). Pictures are then kept as PQ with BT.2020 through all steps, the window is put together in 16-bit
  floats in the usual curve going on above white, so that menus and subtitles look as always, and turned into light at the end
  (`Painter::finish`). What is brighter than the screen rolls off. Otherwise they are converted to SDR as before. RTX upscaling
  does not take HDR; FSR does it instead. `--script "0.2:hdr=1000/80"` pretends a screen of 1000 nits with white at 80, and
  `--probe` then prints the light sent at six places.
- Films with 5.1 or 7.1 (*Preferences > Audio > Surround sound*): a device with 4 or more speakers gets them all; headphones get
  every speaker placed around the head (`src/surround.rs`); others a mix for two.

## Logo

A play sign that sharpens from coarse pixels on the left to a clean edge: upscaling in one shape. `docs/logo/make.py` draws it as
`assets/oxide.svg`; `docs/logo/small.ps1` draws the sizes up to 48 on whole pixels, takes the larger ones from the SVG and writes
`assets/oxide.ico`. `build.rs` puts that into oxide.exe; the window and the icon next to the clock take the size that fits from it.

## Look

Colours, letters, icons and shared parts are in `src/look.rs`; screens take them from there. Pictures stand on black without
boxes. The interface colour (orange at first; *Preferences > Interface > Interface colour* offers seven others or any colour) is for
progress and the one thing to do next. The strip, a line in as many parts as there are chapters or
episodes, shows how far one is, on the time bar, the start page, the library and the page of a series. Titles and times use
Bahnschrift, the rest Segoe UI (Arabic too), icons the icon font of Windows 11 or 10. The large scene at the top of the start
page is the last film where it was left, never later, and the film is also first in the row below; *Preferences > Interface > Large scene of the last film* turns it off.
The picture that is clicked grows into the film or the page of its series; without animations in Windows' settings nothing moves.
Rules for motion: what comes from the keyboard happens at once, what comes from the mouse may move for at most 0.3 s, buttons give
way under the press, and things leave quicker than they come.
On the start page the arrows, Enter and Esc go everywhere. What is removed from it can be brought back for ten seconds.

## Languages

English, Arabic, Spanish, French, German, Portuguese, Italian, Russian, Turkish, Indonesian, Vietnamese, Chinese, Japanese
and Korean: *Preferences > Interface > Language*, or *View > Language*. *Automatic* takes the language of the first keyboard
of Windows when there is one for it, otherwise English. The words are in `src/arabic.txt` and `src/words/*.txt` (English |
translation, {} for what changes; lines starting with `=` count things, with Russian's three forms), compiled into the player.
Chinese, Japanese and Korean letters come from Windows' own fonts, read only while that language is chosen.

- All text passes one door in the drawing library, `vendor/epaint` (0.33.3 with a hook in `text/fonts.rs`). `src/lang.rs`
  translates it there; for Arabic it also joins the letters and orders every line. Names, files and spoken lines are marked
  `lang::literal`.
- `src/mirror.rs` turns the finished layout over, and the mouse with it. Pictures and letters are not turned, nor is what runs
  along time: the bar with the time and buttons, the timing strip, the comparison (`mirror::keep`).
- `--script "...,3:missing"` lists texts without a translation that were shown.

## Preferences

*Tools > Features* (Ctrl+K, or the button beside the gear; `src/features.rs`) has the switches of all features on one page;
they are in their usual places too. *Tools > Preferences* (Ctrl+P, or the gear below the film) holds every setting in eight sections (`src/prefs.rs`), with a
search over all of them. Changes show at once; *Cancel* takes back everything changed since the window was opened.
*Hotkeys* gives any command another key (`src/hotkeys.rs`): click the key, then press the new one; Delete leaves it without.
The menus show the keys as they are now.

## Shortcuts

Click the picture to pause, double-click for full screen. Every key below can be changed under *Hotkeys*.

| | Keys |
|---|---|
| Playing | Space pause, S stop, N / P next / previous, E next frame, `[` `]` `=` speed, L repeat, T show the time, Home from the beginning |
| Jumping | Left / Right 10 s, with Shift 3 s, with Ctrl 1 min |
| Sound | Up / Down volume, M mute, B sound track, J / K sound earlier / later |
| Picture | F full screen, Ctrl+M small window, C fill, A shape, Z enlarge, Shift+S snapshot, X clip |
| Subtitles | V next track, G / H earlier / later, comma / full stop line before / after, Ctrl+U panel, Ctrl+D timing |
| Player | Ctrl+O open files, Ctrl+F folder, Ctrl+N network address, Ctrl+L playlist, Ctrl+E episodes, Ctrl+T technology, Ctrl+I media information, Ctrl+K features, Ctrl+P preferences, Backspace start page, Ctrl+Q quit |

## Extras (Tools > Extras)

Rarely needed, so they are kept out of the way; each has a switch in the box of features.

- **DVD and Blu-ray** (`src/disc.rs`): a drive, the folder of a disc or an ISO file, also dropped on the window. The longest title plays, others are in
  *Titles on this disc*. A DVD title is read as one file whose clock is set right on the way, with chapters, languages and subtitles. Blu-rays go through
  libbluray. Copy protected discs are refused. `oxide --disc PATH` lists what is on one. Tried with discs made for the test only.
- **Record this stream** (`src/record.rs`): keeps a stream from the network as it comes, as MKV in `Videos\Oxide`.
- **Play on the TV** (`src/cast.rs`): Chromecast and Google TV in the own network. The film is converted to H.264 in pieces of four seconds with its
  subtitles drawn in, at most 90 seconds ahead, and only that TV can fetch them. Tried with a stand-in for a TV only.

## Not included

Streaming out, the menus of DVDs and Blu-rays and discs with copy protection, TV tuners, skins, extensions
and most visual effects. Also: sound passed on undecoded to a receiver, and Dolby Vision's own data.

## Building

`.\build.ps1` builds into `dist`; `-Check` type-checks; `-Test` runs unit tests; `-Share` makes a zip to give away, with no folder of the building computer inside: `Oxide Video Player.exe` (`src/bin/launch.rs`) in front, and the player with FFmpeg in `lib`. It expects these in `%USERPROFILE%\Tools`:
llvm-mingw 20261202 (ucrt-x86_64), FFmpeg 9.1 LGPL shared, libclang 18.1.1; and Rust (`x86_64-pc-windows-gnullvm`) from rustup.

Quality can be re-measured with `oxide --selftest FULL.mp4 SMALL.mp4 OUTDIR`.

| File | Role |
|---|---|
| `src/media.rs`, `audio.rs`, `subs.rs` | reading, decoding, sound, subtitles |
| `src/player.rs` | playback state, playlist, tracks, opening files in the background |
| `src/history.rs`, `home.rs` | watch history, "Continue watching" and the episode list |
| `src/library.rs`, `shelf.rs` | the library: finding series and films, names, pictures, the shelf |
| `src/arabic.rs` | joins and orders Arabic letters for the interface |
| `src/subtrack.rs`, `subs.rs`, `subsync.rs`, `subui.rs` | subtitles: choice and memory, reading, matching to sound, interface |
| `src/subfind.rs` | finds subtitles among the downloads |
| `src/preview.rs` | moving previews on the first screen, pictures above the time bar |
| `src/intro.rs` | finds openings and credits by sound |
| `src/episodes.rs` | recognises series episodes and finds the next one |
| `src/timing.rs`, `load.rs` | clock, frame selection and GPU-load decisions, with unit tests |
| `src/pipeline.rs`, `gpu.rs`, `shaders/` | upscaling, motion estimation, frame synthesis |
| `src/driver_ai.rs`, `nvof.rs` | NVIDIA / Intel driver features |
| `src/instance.rs` | hands a new launch to the player that is waiting in the background |
| `src/app.rs`, `ui.rs`, `draw.rs` | window, interface, drawing, recovery after a graphics driver restart |
| `src/settings.rs`, `tray.rs`, `name.rs` | saved settings, the icon next to the clock, the player's name and folders |

Licence: MIT, see [LICENSE](LICENSE). Third-party code keeps its own licence: [THIRD_PARTY.md](THIRD_PARTY.md).
