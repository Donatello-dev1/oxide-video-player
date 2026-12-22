# Third-party code

Rust Video Player's own code is under the GNU General Public License, version 3 or (at your option) any later version, in [LICENSE](LICENSE).
The code below keeps its own licence:

- **FFmpeg 9.1**: LGPL 2.1 or later, used as separate shared libraries in [lib](lib) and in the release zip, with its licence in
  [lib/FFMPEG-LICENSE.txt](lib/FFMPEG-LICENSE.txt). These are the LGPL shared builds of [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds);
  their source code is FFmpeg's own release 9.1 at [ffmpeg.org](https://ffmpeg.org/download.html) and [git.ffmpeg.org](https://git.ffmpeg.org/ffmpeg.git).
  They can be replaced with any other build of the same version.
- **AMD FSR 1, NVIDIA Image Scaling and Anime4K**: MIT, see [shaders/LICENSES.txt](shaders/LICENSES.txt).
- **egui's epaint**: MIT or Apache-2.0, vendored in [vendor/epaint](vendor/epaint).
