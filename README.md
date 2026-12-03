# DrawnRecorder

Records part of your screen at a true 60 fps with sound, into an MP4 ready to share. Made for showing smooth apps and games as smooth as they run.

## Use

- **Alt+4** (or the hotkey set in Settings), or **Record area** in the tray menu: the screen freezes, click a window or drag an area. Edges snap to windows on screen. Esc or right click cancels.
- Recording starts at once. A small bar beside the area shows the time, **Stop** and **Cancel**. Alt+4 again stops too.
- Recordings go to your Videos folder (or the one set in Settings): `DrawnRecorder 2026-12-03 14-05-33.mp4`. When saved, the bar offers **Play** and **Show in folder**.
- **Settings** in the tray menu: record hotkey, 3-2-1 countdown, sound, mouse cursor, folder for recordings, start with Windows. Changes apply at once.

## Why it stays smooth

- Frames come straight from the Windows compositor (Windows.Graphics.Capture) as GPU textures.
- Cropping and color conversion run on the GPU, H.264 encoding on its media engine (NVENC, Quick Sync, AMF). No frame passes through the CPU, so the app you record keeps its frame rate.
- Video is a constant 60 fps on an exact 1/60 s grid; sound (what your speakers play) is stamped on the same clock.
- The recorder's own bar never shows in the video.

## Build

```
cargo build --release
```

Windows 10 2004 or newer, Windows 11 recommended (no yellow capture border). macOS version planned.

Built with [DrawnUI for Rust](https://crates.io/crates/drawnui).

## License

MIT
