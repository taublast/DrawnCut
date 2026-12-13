# DrawnCut

![DrawnCut: record your screen, cut to the exact frame](brand/banner/banner.png)

Comfortably record an area of your screen at 60 fps with audio, then trim the result and share it as MP4. Free tool for Mac and Windows.  
A free web video cutter is also available.  
Safe: video never leaves your device, no account needed, open-source!
⭐ Please star if you like it!

**[Download for Mac and Windows](https://drawncut.com/download)** · **[Trim existing video in your browser](https://drawncut.com)**

## How to use

**Install**  
**[Download latest release](https://drawncut.com/download)**

**Record**
1. Press your hotkey (you pick it in Settings, default is Alt/Command + 4).
2. Click a window, or drag over the part of the screen you want.
3. Press the hotkey again to stop. Done: the video is in your Videos folder.

**Cut**
1. Press **Cut** right after recording, or open any video you have.
2. Drag the two yellow handles to keep the part you want.
3. Press **Save cut**. Your original stays untouched.

**Options**

TODO + screenshot
explain aspect, leave on screen etc

## What you get

- Smooth 60 fps video with sound, as smooth as what you see on screen
- Cuts result as you wish before sharing
- Small MP4 files, ready for chat, X, YouTube or a bug report
- Same area again with one key, for retakes
- Countdown, mouse cursor on or off, any shape or 16:9, 9:16, 1:1
- In 8 languages: English, Deutsch, Español, Français, Italiano, Português, Srpski, Русский

If DrawnCut saves you time, a ⭐ helps other people find it.

## Under the hood

For the curious.

- **Capture without slowing you down.** Frames come straight from the system as GPU textures: Windows.Graphics.Capture on Windows, ScreenCaptureKit on Mac. Cropping, color conversion and H.264 encoding run on the GPU and its media engine (NVENC, Quick Sync, AMF, VideoToolbox), so no frame passes through the CPU and the app you record keeps its frame rate.
- **True 60 fps.** Video sits on an exact 1/60 s grid, and sound (what your speakers play) is stamped on the same clock.
- **Invisible controls.** The recorder's own bar never shows in the video.
- **Browser cutter.** The web version plays your video locally and encodes the cut with [Mediabunny](https://mediabunny.dev) (WebCodecs). Nothing leaves your computer.
- **One codebase, drawn UI.** Written in Rust with [DrawnUI for Rust](https://crates.io/crates/drawnui): the same code draws the app on Windows, Mac and in the browser.

### Build it yourself

```
cargo build --release
```

- Windows 10 2004 or newer (Windows 11 recommended: no yellow capture border).
- Mac: macOS 14 or newer. `./mac.sh dev` builds `DrawnCut.app` for this Mac; `./mac.sh` builds the signed, notarized release `.dmg`.
- Web: `web.ps1` builds the browser cutter into `dist\`.

## License

MIT
