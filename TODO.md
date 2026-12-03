# TODO

Prototype first: test recording quality. Items found on the way, one line each, decided after the first test round.

## Recording
- Microphone as a second sound source (mix or separate track).
- Area across two monitors (two capture sessions combined); today the area stays on the monitor under the mouse.
- Default sound device switched while recording: follow it.
- Monitors above 60 Hz: option for 120 fps output.
- Encoder settings from measurements: rate control mode, GOP length, bitrate per resolution.
- A file that fails half way keeps what was written so far.
- Start the encoder during the countdown: today the first frame comes about 0.5 to 1 s after the bar shows the clock, while the hardware encoder starts.

## UI
- Toast or notification when a recording saves while the bar is off screen.

## DrawnUI for Rust (library proposals, not done here)
- Window options in `run`: start hidden, borderless, topmost, no taskbar button, position. The app sets them through the window handle today (platform/win/window.rs).
- `Cursor::Crosshair`. The app sets it in a window subclass today.
- A per-frame hook outside the `designer` feature (`Ui::on_after_frame`). The app uses a control that draws nothing today (`Placer`).

## macOS
- `platform/mac`: ScreenCaptureKit + AVAssetWriter (VideoToolbox H.264), window list from CGWindowListCopyWindowInfo, window styling through NSWindow, screen recording permission prompt.
