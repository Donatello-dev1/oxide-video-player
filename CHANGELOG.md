# Changes

## 0.2.4, 22 December 2026

**Fixed**
- A subtitle file with an endless line, or a very large one in TTML, no longer keeps the player from showing subtitles for
  minutes.
- An archive among the downloads that swells to many gigabytes when it is unpacked can no longer fill the disk.
- Subtitle files with impossible times are read as far as they make sense.

## 0.2.3, 22 December 2026

**Fixed**
- Videos and pictures stored in grey only, or with a palette, show true black and white. They looked washed out.
- When NVIDIA Optical Flow makes the graphics driver stop twice in a row, the player goes on with Motion Interpolation
  instead of trying it again and again.

## 0.2.2, 22 December 2026

**Fixed**
- *About* shows the version of the player. It said 0.1 in every version.
- A hard disk that has to wake up no longer holds up the start page: the library and what was begun are shown at once,
  and a film opens as soon as the disk is ready. Its titles are not called *not connected* meanwhile.
- *Continue watching* no longer waits for a network drive that is switched off, nor does *Preferences > Files*.
- Two windows open at the same time keep what each has noted: the place in a film, names, subtitle timing and settings.
- The still picture of a film taken off *Continue watching* is deleted when the player is closed right after, too.
- JPEG pictures can be chosen for a series, and those lying beside the files (*poster.jpg*, *fanart.jpg* and others) are
  used.
- *Enter* saves the new name of a film or series.
- Screens that do not tell their refresh rate, such as virtual ones, no longer upset the timing of the film.
- A line with impossible sizes in a subtitle file no longer interrupts the film.
- *Rust Video Player.exe* finds a file given by its name alone on the command line.
- *Cancel* in the preferences no longer lets the player ask for a new version twice a day.

**Improved**
- Large libraries open faster and need less of the processor.

## 0.2.1, 22 December 2026

**Fixed**
- An episode that lies on two drives plays from the one that is connected.
- A network drive that is switched off no longer holds up the window, at the start or when a title on it is clicked.
- Titles of a folder that was renamed or deleted leave the library instead of staying as *not connected*.
- A film that is paused lets the graphics card rest, also when news of a version came in while it was open.
- If switching to or from HDR fails, the player sets the graphics up anew instead of closing.
- What is taken off *Continue watching* leaves the copy of the history as well.
- Clearing out old passing files leaves alone what another open player still uses.

## 0.2.0, 22 December 2026

**Added**
- A small notice on the start page when a new version is out. The player asks GitHub once a day for the number of the
  newest one; nothing is downloaded by itself. Switch: *Preferences > Interface > Tell me about new versions*.

**Improved**
- Films and series on a drive that is not connected stay in the library, marked as such, and work again within seconds
  after the drive is back.
- The watch history, subtitle settings, library and names each have a copy that stands in when their file is damaged.
- When the picture cannot be drawn the menus stay, and the player sets the graphics up anew by itself.
- Fonts and other passing files in the temporary folder are cleared out when they are old.

## 0.1.0, download renewed on 21 December 2026

**Fixed**
- Without a sound device the picture could stop after a while. The film now plays on silently, and the sound begins when
  a device is connected.
- The sound follows when another device is chosen in Windows during a film.
- Playing 4K films on a TV and cutting clips from them is faster, as reading the film now uses more of the processor.
- Kinds of video the graphics card cannot decode use the whole processor instead of one core.
- Laptops with two graphics cards are asked to use the faster one.

## 0.1.0

First release, 18 December 2026. The download was renewed on 19 and 20 December with the changes below.

**Added in the renewed download**
- The interface in 14 languages: English, Arabic, Spanish, French, German, Portuguese, Italian, Russian, Turkish,
  Indonesian, Vietnamese, Chinese, Japanese and Korean. *Automatic* follows the first keyboard of Windows.
- The language setting is described instead of repeating its own name in another language.

**Licence**
- The player's own code is under the GNU General Public License, version 3 or later.

**In the first release**
- Playback of almost every video and subtitle format through FFmpeg, with hardware decoding.
- AI upscaling (NVIDIA RTX Video Super Resolution), Anime4K, AMD FSR 1, NVIDIA Image Scaling, Lanczos and bilinear.
- Frame generation with NVIDIA optical flow, the player's own motion engine, or blending.
- Restoration (noise reduction, debanding, sharpening, deinterlacing) and colour controls, kept per series.
- A library of series and films with pictures, seasons, episodes and what was watched.
- Continue watching, the next episode, and skip intro found by sound.
- Subtitles found by themselves, timed to the speech, with a timing strip and OpenSubtitles.com search.
- HDR on HDR screens, surround sound on headphones, Xbox controller support, clips, a sleep timer.
- DVD and Blu-ray, recording network streams, and playing on a Chromecast.
