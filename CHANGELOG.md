# Changes

## 0.2.7, 23 December 2026

**Fixed**
- A film whose sound is in a format the player does not know no longer stands still after a jump, or when it goes on
  where it stopped. It plays without sound.
- The subtitles of a DVD are shown when its files (*.vob*, *.mpg*) are opened by themselves.
- Playlists saved by VLC find films with spaces or letters other than English in their names.
- After a jump in a recording that was joined from several, the next part plays from its beginning.
- Repeating a file, or a part of one, works with files and streams that do not say how long they are. The picture stood
  still.
- Where the sound of a film goes on longer than its pictures, a jump there shows the last of them.
- Damaged sound no longer silences the rest of a film while the equaliser, volume levelling or surround sound for
  headphones is on.
- The time bar no longer vanishes in files with hundreds of chapters.
- When the graphics card has no room for Anime4K, AMD FSR 1 takes over and *Technology* says so.

**Improved**
- Small windows: nothing lies over anything else in the bar below the film, in the strips for clips and for the timing of
  subtitles, and in the preferences, whatever the language. What has no room moves to a second row or is left out.

## 0.2.6, 22 December 2026

**Added**
- Frame generation can make a fixed 30, 60 or 120 pictures a second, whatever the rate of the film.
- Anime4K comes in four sizes. The larger networks stay closer to the original drawing and need a stronger graphics
  card; Medium is the one there was before.

**Fixed**
- Frame generation no longer makes torn pictures where a drawing is replaced by quite another one, as in quick scenes of
  anime. Such parts now fade from one picture to the next. Holds for NVIDIA Optical Flow and Motion Interpolation.
- What is picked in the Technology panel has the colour of the interface instead of always orange.
- RTX Video Super Resolution keeps the colours of 10-bit films. They came out a little darker and greener, as the driver
  reads such films on a slightly wrong scale. A switch below the upscalers turns this off. Films with the colours of
  BT.2020 have the right ones with it as well.
- 10-bit films with the colours of BT.601 (many DVDs) no longer make the graphics card start over with it.

**Improved**
- *Technology > Status* tells how many different pictures reach the screen and how many should, how evenly they come, and
  what the film costs the graphics card and the processor. The same figures over the video say when something is wrong by
  their colour, and can be copied to send along. In a pause they say so instead of counting on.

## 0.2.5, 22 December 2026

**Fixed**
- Films whose file says how wide the picture is, as many copies of DVDs do, have the right shape. They looked squeezed
  when the pictures in them did not say it as well.
- After a jump in a recording (*TS*, *M2TS*, *VOB*) the picture is there at once. It stood still for up to ten seconds, in
  some files for good. Clips cut from recordings and the pictures above the time bar begin at the right place, too.
- Sound that begins later than the picture, or has a hole, no longer makes the film skip that part. A film whose sound
  begins much later starts.
- A film goes on where it stopped also when a sound device was picked in the preferences.
- Recordings of television that change in the middle no longer close the player: from surround to stereo, or to a picture
  of another size. A picture that changes from 4:3 to 16:9 keeps its shape. Clips can be cut from such recordings, and
  they play on the TV.
- Recordings that were joined play to their end with picture and sound.
- Bare H.264 streams play at their speed.
- A drive or a network folder that stops answering no longer freezes the window when its film is closed.
- When the last episode of a series is damaged the player says so.
- Winding with the controller and then taking the mouse no longer leaves the film paused at the old place. A controller
  that is unplugged with a trigger held down no longer goes on winding.
- A sign in the subtitles that stays for long is still there after many other lines.
- *Match to speech* says when no subtitles are switched on, instead of working for ever.
- Archives of subtitles larger than 20 MB can be added, as those with all their fonts are, and the window goes on
  meanwhile.
- A file whose name was cut off within an emoji no longer keeps the player from starting.
- What one window saves is noticed by another also when the file was locked for a moment.

**Improved**
- Comparing subtitles with the speech takes a twentieth of the memory: 30 MB instead of 600 for a film of two hours.
- *About* names the licence of the player itself, the GNU GPL, beside those of the parts it uses.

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
