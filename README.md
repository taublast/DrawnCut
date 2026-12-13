# DrawnCut

![DrawnCut: record your screen, cut to the exact frame](brand/banner/banner.png)

Comfortably record an area of your screen at 60 fps with audio, then trim the result and share it as MP4. Free tool for Mac and Windows; a web video cutter is also available at [drawncut.com](https://drawncut.com).

## Use

- The record hotkey (chosen in Settings), or **Record area** in the tray menu: the screen freezes, click a window or drag an area. Edges snap to windows on screen. Esc or right click cancels.
- Recording starts at once. A small bar beside the area shows the time, **Stop** and **Cancel**. The hotkey again stops too.
- Recordings go to your Videos folder (or the one set in Settings): `DrawnCut 2026-12-03 14-05-33.mp4`.
- **Settings** in the tray menu: record hotkey, aspect ratio (free, 16:9, 9:16, 1:1, 4:5, 4:3), 3-2-1 countdown, sound, mouse cursor, folder for recordings, keep the bar after recording, language, start with Windows. Changes apply at once.
- **Takes of the same area**: with *Keep the bar after recording* on, the bar stays after Stop with **Rec**: it, or the hotkey, records exactly the same area again. A gray frame shows the area between takes.
- **Cut**: after a take, **Cut** on the bar opens the recording in the cutter; **Trim video…** in the tray menu opens any video from disk. Drag the two handles on the timeline (or press I and O) to keep the part you want, **Save cut** writes it next to the original as `… cut.mp4`, frame exact. Space plays, the arrow keys step one frame, Shift + arrow one second. The original stays as it was.
- **In the browser**: the trimmer also runs as a web page (`web.ps1` builds it into `dist\`). Drop a video, trim it, save it as MP4. The video stays on the computer: the page plays it, and encodes the trim with [Mediabunny](https://mediabunny.dev) (WebCodecs).
- **Languages**: English, Deutsch, Español, Français, Italiano, Português, Srpski, Русский. Follows the Windows language until you pick one in Settings.

## Why it stays smooth

- Frames come straight from the Windows compositor (Windows.Graphics.Capture) as GPU textures; on macOS from ScreenCaptureKit, already cropped and in the encoder's format (NV12), into VideoToolbox's H.264 encoder.
- Cropping and color conversion run on the GPU, H.264 encoding on its media engine (NVENC, Quick Sync, AMF). No frame passes through the CPU, so the app you record keeps its frame rate.
- Video is a constant 60 fps on an exact 1/60 s grid; sound (what your speakers play) is stamped on the same clock.
- The recorder's own bar never shows in the video.

## Build

```
cargo build --release
```

Windows 10 2004 or newer, Windows 11 recommended (no yellow capture border).

macOS 14 or newer: `./mac.sh dev` builds `DrawnCut.app` for this Mac (it asks for the Screen Recording permission once); `./mac.sh` builds the release, universal, signed with Developer ID, notarized, as `drawncut-<version>-macos.dmg`.

Built with [DrawnUI for Rust](https://crates.io/crates/drawnui).

## License

MIT
