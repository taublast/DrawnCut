# DrawnCut

![DrawnCut: record your screen, cut to the exact frame](brand/banner/banner.png)

Comfortably record an area of your screen at 60 fps with audio, then trim the result to share as MP4. Free tool for Mac and Windows.  
A free web video cutter is also available.  
Safe: video never leaves your device, no account needed, open-source!
⭐ Please star if you like it!

**[Download for Mac and Windows](https://drawncut.com/download)** · **[Trim existing video in your browser](https://drawncut.com)**

## Features

- Smooth 60 fps video with sound, as smooth as what you see on screen
- Cuts result as you wish before sharing
- Small MP4 files with high FPS, ready to share on chat, X, YouTube etc
- Same area again with one key, for retakes
- Countdown, mouse cursor on or off, any shape or 16:9, 9:16, 1:1
- Localized to different languages
- 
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

Open **Settings** from the tray icon (Windows) or the menu bar icon (Mac).

<img src="brand/settings.png" width="420" alt="DrawnCut Settings">

- **Aspect ratio**: Free lets you drag any shape. 16:9, 9:16, 1:1, 4:5 or 4:3 keep the area in that shape, ready for YouTube, Shorts, Reels or a post.
- **3-2-1 countdown**: a short countdown before recording starts, so you can get ready.
- **Record sound**: includes what your speakers play.
- **Record mouse cursor**: draws the mouse pointer into the video. Off by default.
- **Save recordings to**: the folder for your videos (your Videos folder at first).
- **Keep the bar after recording**: the small bar stays on screen after you stop, so one press records the same area again. Handy for retakes.
- **Language**: follows your system until you pick one.
- **Start with Windows** / **Open at login**: DrawnCut waits in the tray or menu bar from the moment you sign in.
- **Check for updates**: once a day, tells you when a new version is out.
- **Keys** tab: change the record hotkey and the cutter's keys.

## What you get

- Smooth 60 fps video with sound, as smooth as what you see on screen
- Cuts result as you wish before sharing
- Small MP4 files, ready for chat, X, YouTube or a bug report
- Same area again with one key, for retakes
- Countdown, mouse cursor on or off, any shape or 16:9, 9:16, 1:1
- In 8 languages: English, Deutsch, Español, Français, Italiano, Português, Srpski, Русский

If DrawnCut saves you time, a ⭐ helps other people find it.

**Share it:**

[![X](https://img.shields.io/badge/X-000000?style=for-the-badge&logo=x&logoColor=white)](https://x.com/intent/post?text=DrawnCut%3A%20record%20your%20screen%20at%2060%20fps%20with%20sound%2C%20then%20trim%20the%20result%20to%20share%20as%20MP4.%20Free%20for%20Mac%20and%20Windows.&url=https%3A%2F%2Fdrawncut.com%2F) [![Facebook](https://img.shields.io/badge/Facebook-1877F2?style=for-the-badge&logo=facebook&logoColor=white)](https://www.facebook.com/sharer/sharer.php?u=https%3A%2F%2Fdrawncut.com%2F) [![LinkedIn](https://img.shields.io/badge/LinkedIn-0A66C2?style=for-the-badge&logo=linkedin&logoColor=white)](https://www.linkedin.com/sharing/share-offsite/?url=https%3A%2F%2Fdrawncut.com%2F) [![Reddit](https://img.shields.io/badge/Reddit-FF4500?style=for-the-badge&logo=reddit&logoColor=white)](https://www.reddit.com/submit?url=https%3A%2F%2Fdrawncut.com%2F&title=DrawnCut%3A%20record%20your%20screen%20at%2060%20fps%20with%20sound%2C%20then%20trim%20the%20result%20to%20share%20as%20MP4.%20Free%20for%20Mac%20and%20Windows.) [![Telegram](https://img.shields.io/badge/Telegram-26A5E4?style=for-the-badge&logo=telegram&logoColor=white)](https://t.me/share/url?url=https%3A%2F%2Fdrawncut.com%2F&text=DrawnCut%3A%20record%20your%20screen%20at%2060%20fps%20with%20sound%2C%20then%20trim%20the%20result%20to%20share%20as%20MP4.%20Free%20for%20Mac%20and%20Windows.) [![WhatsApp](https://img.shields.io/badge/WhatsApp-25D366?style=for-the-badge&logo=whatsapp&logoColor=white)](https://wa.me/?text=DrawnCut%3A%20record%20your%20screen%20at%2060%20fps%20with%20sound%2C%20then%20trim%20the%20result%20to%20share%20as%20MP4.%20Free%20for%20Mac%20and%20Windows.%20https%3A%2F%2Fdrawncut.com%2F)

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
