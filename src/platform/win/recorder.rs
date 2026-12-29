//! Recording on Windows, all on the GPU:
//!
//! Windows.Graphics.Capture gives every frame the compositor shows as a D3D11 texture; the area is
//! copied out of it, the D3D11 video processor turns it into NV12, and Media Foundation's hardware
//! H.264 encoder (NVENC, Quick Sync, AMF) reads that texture directly. No frame visits the CPU.
//!
//! The video is a constant 60 fps: every frame is stamped by its compositor time on the 1/60 s
//! grid, a tick with no new frame repeats the last picture, a second frame in the same tick only
//! replaces what the next tick shows. Sound (`audio`) is stamped on the same clock.
//!
//! Capture starts the moment the recording is asked for; the hardware encoder takes about half a
//! second to start, so frames made meanwhile wait in extra NV12 textures (up to `HOLD_BYTES`),
//! which are freed again once the encoder has caught up.

use super::super::{Monitor, RecordOptions};
use super::audio;
use crate::selection::RectI;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{HSTRING, Interface, Result, implement};

const FPS: i64 = 60;
/// NV12 textures the encoder can hold at once once it runs; with none free a tick waits.
const POOL: usize = 8;
/// Most GPU memory the frames waiting for the encoder's start may take, and at most a second of them.
// ponytail: past the budget (a 4K area) the start shows a short still picture; raise it if that matters.
const HOLD_BYTES: u64 = 256 << 20;

/// Now on the QPC clock in 100 ns units, the clock of capture and sound timestamps.
pub fn qpc_100ns() -> i64 {
    let (mut count, mut freq) = (0i64, 1i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut freq);
    }
    (count as i128 * 10_000_000 / freq as i128) as i64
}

fn tick_time(tick: i64) -> i64 {
    tick * 10_000_000 / FPS
}

pub enum Msg {
    Video { index: usize, tick: i64, texture: ID3D11Texture2D },
    Audio { samples: Vec<i16>, time: i64 },
}

/// A recording in progress. `stop` ends it and writes the file; `cancel` ends it and deletes it.
/// `done` is called once, from the recording's thread, with the file or what went wrong. Started
/// `armed`, it gets the encoder ready and waits for `go` to capture the first frame.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    go: Arc<AtomicBool>,
    /// When the first frame was asked for; None until capture starts.
    started: Arc<Mutex<Option<Instant>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Recorder {
    pub fn start(
        monitor: &Monitor,
        area: RectI,
        options: RecordOptions,
        armed: bool,
        path: PathBuf,
        done: impl FnOnce(std::result::Result<PathBuf, String>) + Send + 'static,
    ) -> Recorder {
        let (stop, cancel) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s, c, handle) = (stop.clone(), cancel.clone(), monitor.handle);
        let go = Arc::new(AtomicBool::new(!armed));
        let started = Arc::new(Mutex::new(None));
        let clock = Clock {
            go: go.clone(),
            started: started.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("recording".into())
            .spawn(move || {
                let result = unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let result = record(handle, area, options, &clock, &path, &s).map_err(|e| e.message().to_string());
                    CoUninitialize();
                    result
                };
                let result = match result {
                    Ok(()) if c.load(Relaxed) => {
                        let _ = std::fs::remove_file(&path);
                        Err("cancelled".to_string())
                    }
                    Ok(()) => Ok(path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&path);
                        Err(e)
                    }
                };
                done(result);
            })
            .expect("no thread");
        Recorder {
            stop,
            cancel,
            go,
            started,
            thread: Some(thread),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.lock().unwrap().map(|t| t.elapsed()).unwrap_or_default()
    }

    /// An armed recording captures from now on.
    pub fn go(&self) {
        self.go.store(true, Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
        self.stop.store(true, Relaxed);
    }

    /// Stops and waits until the file is written (app exit).
    pub fn finish(mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Recorder {
    /// In the background, starts the GPU device and Media Foundation for good and makes and drops
    /// a small encoder: the first one of an app run loads the hardware encoder (about a second).
    pub fn warm_up() {
        let _ = std::thread::Builder::new().name("encoder warm-up".into()).spawn(|| unsafe {
            let path = std::env::temp_dir().join(format!("DrawnCut warm-up {}.mp4", std::process::id()));
            if let Ok((device, _context)) = shared_device() {
                drop(Encoder::new(&device, &path, 640, 360, (FPS as u32, 1), Some((audio::RATE, audio::CHANNELS)), u32::MAX));
            }
            let _ = std::fs::remove_file(&path);
        });
    }
}

/// The recording's start: the go signal it waits for, and when capture began.
struct Clock {
    go: Arc<AtomicBool>,
    started: Arc<Mutex<Option<Instant>>>,
}

unsafe fn record(monitor: isize, area: RectI, options: RecordOptions, clock: &Clock, path: &std::path::Path, stop: &AtomicBool) -> Result<()> {
    unsafe {
        let (device, context) = shared_device()?;
        let (w, h) = (area.w as u32, area.h as u32);
        let free = Arc::new(Mutex::new((0..POOL).rev().collect::<Vec<_>>()));
        let (tx, rx) = channel::<Msg>();
        // Set again when capture starts.
        let mut origin = qpc_100ns();
        let hold = ((HOLD_BYTES / (w as u64 * h as u64 * 3 / 2)) as usize).clamp(POOL, FPS as usize);
        let pipe = Arc::new(Mutex::new(VideoPipe::new(&device, &context, area, origin, hold, free.clone(), tx.clone())?));
        let releases: Vec<IMFAsyncCallback> = (0..hold).map(|index| Release { index, free: free.clone() }.into()).collect();

        // Capture of the whole monitor; frames arrive on a thread pool thread.
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = interop.CreateForMonitor(HMONITOR(monitor as _))?;
        let winrt_device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
        let frames = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt_device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, item.Size()?)?;
        let frame_pipe = pipe.clone();
        frames.FrameArrived(&TypedEventHandler::new(move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
            let Some(pool) = pool.as_ref() else { return Ok(()) };
            let frame = pool.TryGetNextFrame()?;
            let time = frame.SystemRelativeTime()?.Duration;
            let texture: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            frame_pipe.lock().unwrap().on_frame(&texture, time);
            Ok(())
        }))?;
        let session: GraphicsCaptureSession = frames.CreateCaptureSession(&item)?;
        // Windows 11: no yellow frame around the captured monitor; no cap below the refresh rate.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(options.cursor);
        let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 10_000 });
        // An armed recording gets its encoder ready and waits here (the countdown).
        let mut encoder = None;
        if !clock.go.load(Relaxed) {
            encoder = Some(Encoder::new(&device, path, w, h, (FPS as u32, 1), options.sound.then_some((audio::RATE, audio::CHANNELS)), u32::MAX)?);
            pipe.lock().unwrap().encoding = true;
            while !clock.go.load(Relaxed) {
                if stop.load(Relaxed) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        origin = qpc_100ns();
        pipe.lock().unwrap().origin = origin;
        session.StartCapture()?;
        *clock.started.lock().unwrap() = Some(Instant::now());

        let audio_stop = Arc::new(AtomicBool::new(false));
        let audio = options
            .sound
            .then(|| {
                let (s, t) = (audio_stop.clone(), tx.clone());
                std::thread::Builder::new().name("sound".into()).spawn(move || audio::run(origin, s, t)).ok()
            })
            .flatten();
        drop(tx);
        // Otherwise the encoder starts now, while the first frames wait for it.
        let mut encoder = match encoder {
            Some(e) => e,
            None => Encoder::new(&device, path, w, h, (FPS as u32, 1), options.sound.then_some((audio::RATE, audio::CHANNELS)), u32::MAX)?,
        };
        {
            let mut pipe = pipe.lock().unwrap();
            pipe.encoding = true;
            eprintln!("encoder ready: {} of {} textures in use", pipe.outputs.len(), pipe.hold);
        }

        // Writes what arrives; between frames, repeats the last picture for ticks long past, so a
        // still screen still gives 60 fps and the encoder never waits for a burst.
        let mut failure = None;
        while !stop.load(Relaxed) {
            if let Err(e) = drain(&rx, &mut encoder, &releases, Duration::from_millis(16)) {
                failure = Some(e);
                break;
            }
            pipe.lock().unwrap().fill_until(qpc_100ns() - tick_time(3));
        }
        let _ = session.Close();
        let _ = frames.Close();
        pipe.lock().unwrap().fill_until(qpc_100ns());
        audio_stop.store(true, Relaxed);
        if let Some(audio) = audio {
            let _ = audio.join();
        }
        // The capture callback holds the last sender: drop it so the channel ends.
        pipe.lock().unwrap().tx = None;
        drop(pipe);
        if failure.is_none() {
            while let Ok(msg) = rx.recv_timeout(Duration::from_millis(200)) {
                if let Err(e) = encoder.write(msg, &releases) {
                    failure = Some(e);
                    break;
                }
            }
        }
        let finished = encoder.writer.Finalize();
        match failure {
            Some(e) => Err(e),
            None => finished,
        }
    }
}

fn drain(rx: &Receiver<Msg>, encoder: &mut Encoder, releases: &[IMFAsyncCallback], wait: Duration) -> Result<()> {
    let Ok(first) = rx.recv_timeout(wait) else { return Ok(()) };
    encoder.write(first, releases)?;
    while let Ok(msg) = rx.try_recv() {
        encoder.write(msg, releases)?;
    }
    Ok(())
}

/// The GPU device, with Media Foundation started, made once and kept while the app runs, so a take
/// skips their start-up (about 0.1 s). A device lost to a driver reset or a GPU change is made again.
pub(super) fn shared_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    static MF: std::sync::Once = std::sync::Once::new();
    static DEVICE: Mutex<Option<(ID3D11Device, ID3D11DeviceContext)>> = Mutex::new(None);
    // Never shut down: the app's whole run uses it.
    MF.call_once(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    });
    let mut kept = DEVICE.lock().unwrap();
    if kept.as_ref().is_some_and(|(device, _)| unsafe { device.GetDeviceRemovedReason() }.is_err()) {
        *kept = None;
    }
    if kept.is_none() {
        let (device, context) = unsafe { create_device()? };
        // Recordings and the warm-up may use it from their own threads.
        let _ = unsafe { device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
        *kept = Some((device, context));
    }
    Ok(kept.clone().unwrap())
}

unsafe fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((device.unwrap(), context.unwrap()))
}

/// Area copy, BGRA to NV12 conversion and the 60 fps grid.
struct VideoPipe {
    context: ID3D11DeviceContext,
    video: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    /// The latest picture of the area, BGRA.
    latest: ID3D11Texture2D,
    latest_view: ID3D11VideoProcessorInputView,
    /// NV12 textures: `POOL` for good, more (up to `hold`) only until the encoder runs.
    outputs: Vec<Option<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>>,
    hold: usize,
    /// The encoder runs: no more textures are added, the extra ones go once free.
    encoding: bool,
    device: ID3D11Device,
    video_device: ID3D11VideoDevice,
    kinds: ID3D11VideoProcessorEnumerator,
    free: Arc<Mutex<Vec<usize>>>,
    tx: Option<Sender<Msg>>,
    area: RectI,
    origin: i64,
    next_tick: i64,
    has_frame: bool,
    dropped: u64,
}

impl VideoPipe {
    unsafe fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        area: RectI,
        origin: i64,
        hold: usize,
        free: Arc<Mutex<Vec<usize>>>,
        tx: Sender<Msg>,
    ) -> Result<Self> {
        unsafe {
            let (w, h) = (area.w as u32, area.h as u32);
            let texture = |format: DXGI_FORMAT, bind: D3D11_BIND_FLAG| -> Result<ID3D11Texture2D> {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: bind.0 as u32,
                    ..Default::default()
                };
                let mut t = None;
                device.CreateTexture2D(&desc, None, Some(&mut t))?;
                Ok(t.unwrap())
            };
            let video_device: ID3D11VideoDevice = device.cast()?;
            let rate = DXGI_RATIONAL {
                Numerator: FPS as u32,
                Denominator: 1,
            };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: w,
                InputHeight: h,
                OutputFrameRate: rate,
                OutputWidth: w,
                OutputHeight: h,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let kinds = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&kinds, 0)?;
            let video: ID3D11VideoContext = context.cast()?;
            // Screen RGB is full range; the video is BT.709 limited range, what players expect.
            video.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            video.VideoProcessorSetOutputColorSpace(
                &processor,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (1 << 2) | (1 << 4),
                },
            );
            video.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            video.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);

            let latest = texture(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
            let input = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
                },
            };
            let mut latest_view = None;
            video_device.CreateVideoProcessorInputView(&latest, &kinds, &input, Some(&mut latest_view))?;
            let mut pipe = Self {
                context: context.clone(),
                video,
                processor,
                latest,
                latest_view: latest_view.unwrap(),
                outputs: Vec::with_capacity(hold),
                hold,
                encoding: false,
                device: device.clone(),
                video_device,
                kinds,
                free,
                tx: Some(tx),
                area,
                origin,
                next_tick: 0,
                has_frame: false,
                dropped: 0,
            };
            for _ in 0..POOL {
                let index = pipe.add_output()?;
                pipe.free.lock().unwrap().push(index);
            }
            Ok(pipe)
        }
    }

    /// One more NV12 texture; its index.
    fn add_output(&mut self) -> Result<usize> {
        unsafe {
            let a = self.area;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: a.w as u32,
                Height: a.h as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut nv12 = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut nv12))?;
            let nv12 = nv12.unwrap();
            let output = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut view = None;
            self.video_device.CreateVideoProcessorOutputView(&nv12, &self.kinds, &output, Some(&mut view))?;
            self.outputs.push(Some((nv12, view.unwrap())));
            Ok(self.outputs.len() - 1)
        }
    }

    /// A free NV12 texture. Once the encoder runs, the extra ones made while it started are
    /// dropped as soon as they are free; before that, when all are busy, one more is made while
    /// the budget allows.
    fn take_output(&mut self) -> Option<usize> {
        let free = self.free.clone();
        let mut free = free.lock().unwrap();
        if self.encoding {
            let outputs = &mut self.outputs;
            free.retain(|&index| {
                if index >= POOL {
                    outputs[index] = None;
                }
                index < POOL
            });
        }
        if let Some(index) = free.pop() {
            return Some(index);
        }
        drop(free);
        if self.encoding || self.outputs.len() >= self.hold {
            return None;
        }
        self.add_output().map_err(|e| eprintln!("no texture for a waiting frame: {e}")).ok()
    }

    /// A captured frame of the whole monitor, at `time` on the QPC clock.
    fn on_frame(&mut self, monitor: &ID3D11Texture2D, time: i64) {
        let tick = (((time - self.origin) * FPS + 5_000_000) / 10_000_000).max(0);
        // Ticks this frame skipped show the previous picture.
        if self.has_frame {
            self.emit_until(tick - 1);
        }
        let a = self.area;
        let area = D3D11_BOX {
            left: a.x as u32,
            top: a.y as u32,
            front: 0,
            right: a.right() as u32,
            bottom: a.bottom() as u32,
            back: 1,
        };
        unsafe { self.context.CopySubresourceRegion(&self.latest, 0, 0, 0, 0, monitor, 0, Some(&area)) };
        // The video starts at 0 with the first picture.
        self.has_frame = true;
        self.emit_until(tick);
    }

    /// Repeats the last picture for every tick up to `time`.
    fn fill_until(&mut self, time: i64) {
        if self.has_frame {
            self.emit_until((time - self.origin) * FPS / 10_000_000);
        }
    }

    /// Sends the latest picture for every tick from `next_tick` to `last`. A tick the encoder has
    /// no free texture for waits (it goes out later, with its own timestamp); only when the
    /// encoder is a second behind are ticks skipped.
    fn emit_until(&mut self, last: i64) {
        if last - self.next_tick > FPS {
            self.dropped += (last - FPS - self.next_tick) as u64;
            eprintln!("encoder behind: skipped to tick {} ({} skipped so far)", last - FPS, self.dropped);
            self.next_tick = last - FPS;
        }
        while self.next_tick <= last && self.emit(self.next_tick) {
            self.next_tick += 1;
        }
    }

    /// Converts the latest picture into a free NV12 texture and sends it for `tick`; false when
    /// no texture is free.
    fn emit(&mut self, tick: i64) -> bool {
        if self.tx.is_none() {
            return true;
        }
        let Some(index) = self.take_output() else { return false };
        let (texture, view) = self.outputs[index].clone().expect("a free texture exists");
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(self.latest_view.clone())),
            ..Default::default()
        };
        let streams = [stream];
        let blitted = unsafe { self.video.VideoProcessorBlt(&self.processor, &view, 0, &streams) };
        let [stream] = streams;
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        match blitted {
            Ok(()) => {
                if let Some(tx) = &self.tx {
                    let _ = tx.send(Msg::Video { index, tick, texture });
                }
            }
            Err(e) => {
                eprintln!("color conversion failed: {e}");
                self.free.lock().unwrap().push(index);
            }
        }
        true
    }
}

/// Puts an NV12 texture back in the free list once the encoder let go of its sample.
#[implement(IMFAsyncCallback)]
struct Release {
    index: usize,
    free: Arc<Mutex<Vec<usize>>>,
}

impl IMFAsyncCallback_Impl for Release_Impl {
    fn GetParameters(&self, _flags: *mut u32, _queue: *mut u32) -> Result<()> {
        Err(windows::Win32::Foundation::E_NOTIMPL.into())
    }

    fn Invoke(&self, _result: windows::core::Ref<IMFAsyncResult>) -> Result<()> {
        self.free.lock().unwrap().push(self.index);
        Ok(())
    }
}

/// Media Foundation's sink writer: H.264 (hardware) + AAC into an MP4.
pub(super) struct Encoder {
    pub(super) writer: IMFSinkWriter,
    pub(super) video: u32,
    /// None when the recording has no sound.
    pub(super) audio: Option<u32>,
    _manager: IMFDXGIDeviceManager,
}

impl Encoder {
    /// An MP4 writer: H.264 at `fps` (numerator, denominator) from NV12 textures of `device`, and
    /// AAC from 16-bit PCM at `sound` (rate, channels) when there is sound. The picture gets no more
    /// than `most` bits a second.
    pub(super) unsafe fn new(device: &ID3D11Device, path: &std::path::Path, w: u32, h: u32, fps: (u32, u32), sound: Option<(u32, u32)>, most: u32) -> Result<Self> {
        unsafe {
            let (mut token, mut manager) = (0u32, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;

            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 4)?;
            let attributes = attributes.unwrap();
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attributes.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attributes)?;

            // About 0.2 bits per pixel per frame: 25 Mbps at 1080p60, sharp enough for UI and games.
            let bitrate = ((w as f64 * h as f64 * fps.0 as f64 / fps.1.max(1) as f64 * 0.2) as u32).clamp(4_000_000, 120_000_000).min(most);
            let video_type = |subtype: &windows::core::GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
                t.SetUINT64(&MF_MT_FRAME_RATE, ((fps.0 as u64) << 32) | fps.1 as u64)?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let out = video_type(&MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let video = writer.AddStream(&out)?;
            writer.SetInputMediaType(video, &video_type(&MFVideoFormat_NV12)?, None)?;

            let audio = if let Some((rate, channels)) = sound {
                let audio_type = |subtype: &windows::core::GUID| -> Result<IMFMediaType> {
                    let t = MFCreateMediaType()?;
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
                    Ok(t)
                };
                let out = audio_type(&MFAudioFormat_AAC)?;
                out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?; // 192 kbps
                let audio = writer.AddStream(&out)?;
                let input = audio_type(&MFAudioFormat_PCM)?;
                input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2)?;
                input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels * 2)?;
                writer.SetInputMediaType(audio, &input, None)?;
                Some(audio)
            } else {
                None
            };

            writer.BeginWriting()?;
            eprintln!("video chain: {}", transforms(&writer, video).join(" -> "));
            Ok(Self {
                writer,
                video,
                audio,
                _manager: manager,
            })
        }
    }
}

/// The transforms the sink writer put in front of a stream, each with its name and whether it
/// runs on the GPU's media engine.
unsafe fn transforms(writer: &IMFSinkWriter, stream: u32) -> Vec<String> {
    let Ok(ex) = writer.cast::<IMFSinkWriterEx>() else { return Vec::new() };
    let mut names = Vec::new();
    for index in 0.. {
        let (mut category, mut transform) = (windows::core::GUID::zeroed(), None);
        if unsafe { ex.GetTransformForStream(stream, index, Some(&mut category), &mut transform) }.is_err() {
            break;
        }
        let attributes = transform.and_then(|t| unsafe { t.cast::<IMFTransform>().ok()?.GetAttributes().ok() });
        let text = |key: &windows::core::GUID| -> Option<String> {
            let a = attributes.as_ref()?;
            let mut buffer = [0u16; 256];
            let mut len = 0;
            unsafe { a.GetString(key, &mut buffer, Some(&mut len)).ok()? };
            Some(String::from_utf16_lossy(&buffer[..len as usize]))
        };
        let kind = if category == MFT_CATEGORY_VIDEO_ENCODER { "encoder" } else { "converter" };
        let name = text(&MFT_FRIENDLY_NAME_Attribute).unwrap_or_else(|| kind.to_string());
        let place = if text(&MFT_ENUM_HARDWARE_URL_Attribute).is_some() {
            "hardware"
        } else {
            "software"
        };
        names.push(format!("{name} ({place})"));
    }
    names
}

impl Encoder {
    fn write(&mut self, msg: Msg, releases: &[IMFAsyncCallback]) -> Result<()> {
        unsafe {
            match msg {
                Msg::Video { index, tick, texture } => {
                    let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)?;
                    buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                    let tracked = MFCreateTrackedSample()?;
                    let sample: IMFSample = tracked.cast()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(tick_time(tick))?;
                    sample.SetSampleDuration(tick_time(tick + 1) - tick_time(tick))?;
                    tracked.SetAllocator(&releases[index], None)?;
                    self.writer.WriteSample(self.video, &sample)
                }
                Msg::Audio { samples, time } => {
                    let Some(stream) = self.audio else { return Ok(()) };
                    let bytes = samples.len() * 2;
                    let buffer = MFCreateMemoryBuffer(bytes as u32)?;
                    let mut data = std::ptr::null_mut();
                    buffer.Lock(&mut data, None, None)?;
                    std::ptr::copy_nonoverlapping(samples.as_ptr() as *const u8, data, bytes);
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(bytes as u32)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(time)?;
                    let frames = (samples.len() / audio::CHANNELS as usize) as i64;
                    sample.SetSampleDuration(frames * 10_000_000 / audio::RATE as i64)?;
                    self.writer.WriteSample(stream, &sample)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records 3 s of a 640 x 360 area of the monitor under the mouse (the whole monitor with
    /// DRAWNCUT_TEST_FULL=1) into DRAWNCUT_TEST_OUT (or the temp folder), then checks the file. Real capture and encoder: run by hand with
    /// `cargo test -- --ignored`, then look at the file with ffprobe.
    #[test]
    #[ignore]
    fn records_three_seconds() {
        let out = std::env::var_os("DRAWNCUT_TEST_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("drawncut-test.mp4"));
        let monitor = super::super::monitor_at_cursor();
        let (tx, rx) = channel();
        let area = if std::env::var_os("DRAWNCUT_TEST_FULL").is_some() {
            RectI::new(0, 0, monitor.rect.w & !1, monitor.rect.h & !1)
        } else {
            RectI::new(0, 0, 640, 360)
        };
        // DRAWNCUT_TEST_WARM: as the app does, warm the encoder up first.
        if std::env::var_os("DRAWNCUT_TEST_WARM").is_some() {
            Recorder::warm_up();
            std::thread::sleep(Duration::from_secs(3));
        }
        let asked = Instant::now();
        let recorder = Recorder::start(&monitor, area, RecordOptions { sound: true, cursor: true }, false, out.clone(), move |r| {
            tx.send(r).unwrap()
        });
        while recorder.elapsed().is_zero() {
            std::thread::sleep(Duration::from_millis(1));
        }
        println!("capture began {} ms after start", asked.elapsed().as_millis());
        std::thread::sleep(Duration::from_secs(3));
        recorder.stop();
        let result = rx.recv_timeout(Duration::from_secs(20)).expect("no answer");
        let path = result.expect("recording failed");
        assert!(std::fs::metadata(&path).unwrap().len() > 10_000, "file too small");
        println!("written: {}", path.display());
    }
}
