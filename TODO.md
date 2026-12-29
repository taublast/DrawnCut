# TODO

Prototype first: test recording quality. Items found on the way, one line each, decided after the first test round.

## Recording
- Microphone as a second sound source (mix or separate track).
- Area across two monitors (two capture sessions combined); today the area stays on the monitor under the mouse.
- Click highlight: a ring where the mouse clicks.
- "Smaller file" switch for a cut.
- Default sound device switched while recording: follow it.
- Monitors above 60 Hz: option for 120 fps output.
- Encoder settings from measurements: rate control mode, GOP length, bitrate per resolution.
- A file that fails half way keeps what was written so far.

## UI
- Toast or notification when a recording saves while the bar is off screen.

## Media browser
- Windows only until approved; then macOS (file facts, pictures, waveform, sound-only player) and the web's shape of it.
- Network folders and removable drives are looked at every 2 seconds for files that came, went or got another name; a file there that only grew needs F5.
- Pictures: animated GIFs show their first frame; zoom and full screen.
- Files: rename, delete and copy from the browser; type a name to jump to it.
- A standalone app of its own.

## DrawnUI for Rust (library proposals, not done here)
- Window options in `run`: start hidden, borderless, topmost, no taskbar button, position. The app sets them through the window handle today (platform/win/window.rs).
- `Cursor::Crosshair`. The app sets it in a window subclass today.
- A per-frame hook outside the `designer` feature (`Ui::on_after_frame`). The app uses a control that draws nothing today (`Placer`).

## macOS
- Done in `platform/mac` (2026-12-11): ScreenCaptureKit + AVAssetWriter (VideoToolbox H.264), window list from CGWindowListCopyWindowInfo, window styling through NSWindow, Screen Recording permission prompt, AVAssetReader player and frame-exact cut, LaunchAgent for Open at login, `mac.sh` release.
- The bar is a non-activating panel (the window's class becomes an NSPanel subclass at start): a click on it leaves the recorded app in front. Once, right after System Settings' "Quit & Reopen", a click on the bar went through to the window below; not seen again in later runs.
- macOS 15+ asks again from time to time (monthly) whether DrawnCut may keep bypassing the system's window picker: SCContentSharingPicker would avoid it but cannot do our own frozen-screen picker.
- Starting a recording waits about 0.3 s for ScreenCaptureKit (shareable content + stream start); the clock starts at the first frame, so nothing is lost, but the bar's timer starts late by that much.
- Unexplained 6 s take of the old area after a tray Record click, not reproduced (2026-12-11).
- Retina: an area is recorded in the display's backing pixels (2× points); option for point size (smaller files)?
- Windows: tests save Settings into the user's real settings file (`app::tests::the_language_menu_switches_the_window`); macOS uses a temp file under cfg(test).
