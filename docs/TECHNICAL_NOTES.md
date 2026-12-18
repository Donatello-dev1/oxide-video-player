# Technical notes

## 1. Upscaling by the graphics driver

Driver upscaling is not an algorithm of the player. The player sends a private message to the graphics driver through
`ID3D11VideoContext` (`src/driver_ai.rs`), and the driver does the rest:

| Feature | PCI vendor | Extension GUID | Payload |
|---|---|---|---|
| NVIDIA RTX Video Super Resolution | `10DE` | `d43ce1b3-1f4b-48ac-baee-c3c25375e6f7` | stream ext, 12 bytes: `{1, 2, enable}` |
| NVIDIA RTX Video HDR ("True HDR") | `10DE`, driver newer than 544.99 | `fdd62bb4-620b-4fd7-9ab3-1e59d0d544b3` | query 4 bytes, then 12 bytes: `{4, 3, 1}` |
| Intel VPE super resolution | `8086` | `edd1d4b9-8659-4cbc-a4d6-9831a2163ac3` | output ext `{0x01, &3}`, output ext `{0x20, &enable}`, stream ext `{0x37, &(2 or 0)}` |
| Moore Threads VSR | `1ED5` | `28d65b12-957f-4c0c-a934-3b5dbeb4310f` | stream ext, 16 bytes: `{1, 1, 1, enable}` |
| AMD | - | - | goes through `amfrt64.dll` (AMF) instead |

It is switched on only when the picture is being enlarged. What the driver does after receiving the message is closed.

## 2. Keeping sound and picture together

- A picture is dropped when it is later than half its own frame duration, or 20 ms if the frame rate is unknown.
- Sound and picture drifting apart by between -40 ms and +60 ms is left alone; further out the clock is corrected gradually,
  and it jumps only when playback is more than 180 ms late or 120 ms early (`src/timing.rs`).

## 3. "DLSS" and video

DLSS Super Resolution and DLSS Frame Generation need data that only a game engine has: per-pixel motion vectors, a depth
buffer and sub-pixel camera jitter. A decoded video has none of them, so neither can be applied properly to a film.
NVIDIA's equivalents for video are used instead:

| Game technology | Used here for video |
|---|---|
| DLSS Super Resolution | RTX Video Super Resolution (section 1) |
| DLSS Frame Generation | the RTX optical-flow engine (`nvofapi64.dll`) plus the player's own frame synthesis |
| FSR 2+, XeSS | same limitation; FSR 1 and NIS are image-only and do work |

## Licences

FFmpeg is used as an LGPL shared build. FSR 1, NIS and Anime4K are MIT.
