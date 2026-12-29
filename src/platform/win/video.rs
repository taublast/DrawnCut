//! Videos for the cutter: Media Foundation's source reader decodes on the GPU and its video
//! processor converts and scales there. The preview plays frames as BGRA pictures, the timeline gets
//! small pictures along the video, and a cut is encoded again on the GPU's H.264 encoder, so it
//! starts and ends on the exact frames chosen.

use super::recorder::{Encoder, shared_device};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, HSTRING, Interface, Result};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
const SECOND: i64 = 10_000_000;

/// A decoded picture: BGRA rows, top first; `time` in 100 ns units from the video's start.
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
    pub time: i64,
}

/// What the cutter needs to know about a video. Times in 100 ns units.
#[derive(Clone, Copy, Debug)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration: i64,
    /// One frame's duration.
    pub frame: i64,
}

/// Decodes one video stream into BGRA pictures fitted into a size.
struct Reader {
    path: PathBuf,
    reader: IMFSourceReader,
    /// Where the picture begins in its track.
    begin: i64,
    size: (u32, u32),
    info: VideoInfo,
    /// Time of the last frame read, None after a seek.
    last: Option<i64>,
}

fn attributes(manager: &IMFDXGIDeviceManager) -> Result<IMFAttributes> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 3)?;
        let a = a.unwrap();
        a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)?;
        a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        Ok(a)
    }
}

fn device_manager() -> Result<IMFDXGIDeviceManager> {
    let (device, _) = shared_device()?;
    unsafe {
        let (mut token, mut manager) = (0u32, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&device, token)?;
        Ok(manager)
    }
}

fn open_reader(path: &Path, manager: &IMFDXGIDeviceManager) -> Result<(IMFSourceReader, VideoInfo)> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attributes(manager)?)?;
        let native = reader.GetNativeMediaType(VIDEO, 0)?;
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (mut w, mut h) = ((size >> 32) as u32, size as u32);
        // Coded sizes run to 16-pixel blocks (1088 for 1080): the picture is the display aperture.
        let mut area = MFVideoArea::default();
        let bytes = std::slice::from_raw_parts_mut(&mut area as *mut _ as *mut u8, size_of::<MFVideoArea>());
        if native.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None).is_ok() && area.Area.cx > 0 && area.Area.cy > 0 {
            (w, h) = (area.Area.cx as u32, area.Area.cy as u32);
        }
        let rate = native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or((60 << 32) | 1);
        let (num, den) = ((rate >> 32).max(1), (rate as u32).max(1) as u64);
        let duration = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
        let duration = u64::try_from(&duration).unwrap_or(0) as i64;
        Ok((
            reader,
            VideoInfo {
                width: w,
                height: h,
                duration,
                frame: (SECOND as u64 * den / num) as i64,
            },
        ))
    }
}

/// The largest even size of the video's shape inside `fit`, never larger than the video.
fn fitted(info: &VideoInfo, fit: (u32, u32)) -> (u32, u32) {
    let k = (fit.0 as f64 / info.width as f64).min(fit.1 as f64 / info.height as f64).min(1.0);
    (((info.width as f64 * k) as u32 & !1).max(2), ((info.height as f64 * k) as u32 & !1).max(2))
}

fn video_type(subtype: &GUID, size: (u32, u32)) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((size.0 as u64) << 32) | size.1 as u64)?;
        Ok(t)
    }
}

/// Where the picture and the sound of an MP4 begin in their own tracks, in 100 ns units: its edit
/// lists say it, and the source reader leaves them out. Frames that follow others in decoding
/// order put the picture there, an AAC encoder's lead-in the sound. (0, 0) for other files.
fn begins(path: &Path) -> (i64, i64) {
    let mut at = (0, 0);
    if let Ok(mut file) = std::fs::File::open(path)
        && let Ok(end) = file.seek(SeekFrom::End(0))
    {
        let _ = tracks(&mut file, 0, end, &mut |kind, begin| match kind {
            b"vide" if at.0 == 0 => at.0 = begin,
            b"soun" if at.1 == 0 => at.1 = begin,
            _ => {}
        });
    }
    at
}

/// The boxes from `at` to `end`: `found` gets each track's kind and where it begins.
fn tracks(file: &mut (impl Read + Seek), mut at: u64, end: u64, found: &mut impl FnMut(&[u8; 4], i64)) -> std::io::Result<()> {
    while let Some((name, body, next)) = mp4_box(file, at, end)? {
        if &name == b"moov" {
            return tracks(file, body, next, found);
        }
        if &name == b"trak" {
            let mut track = ([0u8; 4], 0i64, 0i64);
            track_facts(file, body, next, &mut track)?;
            let (kind, scale, begin) = track;
            if scale > 0 && begin > 0 {
                found(&kind, (begin as i128 * SECOND as i128 / scale as i128) as i64);
            }
        }
        at = next;
    }
    Ok(())
}

/// A track's kind, its time units a second and where it begins in them.
fn track_facts(file: &mut (impl Read + Seek), mut at: u64, end: u64, track: &mut ([u8; 4], i64, i64)) -> std::io::Result<()> {
    while let Some((name, body, next)) = mp4_box(file, at, end)? {
        let mut b = [0u8; 28];
        let n = b.len().min((next - body) as usize);
        file.seek(SeekFrom::Start(body))?;
        file.read_exact(&mut b[..n])?;
        let int = |i: usize| i32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as i64;
        let long = |i: usize| i64::from_be_bytes(b[i..i + 8].try_into().unwrap());
        let wide = b[0] == 1;
        match &name {
            b"mdia" | b"edts" => track_facts(file, body, next, track)?,
            b"hdlr" => track.0.copy_from_slice(&b[8..12]),
            b"mdhd" => track.1 = int(if wide { 20 } else { 12 }),
            // ponytail: the first edit alone; files put together from several parts play as stored.
            b"elst" if int(4) > 0 => track.2 = if wide { long(16) } else { int(12) },
            _ => {}
        }
        at = next;
    }
    Ok(())
}

/// The name of the box at `at`, where its content starts and where it ends.
fn mp4_box(file: &mut (impl Read + Seek), at: u64, end: u64) -> std::io::Result<Option<([u8; 4], u64, u64)>> {
    if at + 8 > end {
        return Ok(None);
    }
    let mut b = [0u8; 16];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut b[..8])?;
    let name = b[4..8].try_into().unwrap();
    let (head, size) = match u32::from_be_bytes(b[..4].try_into().unwrap()) {
        0 => (8, end - at),
        1 => {
            file.read_exact(&mut b[8..])?;
            (16, u64::from_be_bytes(b[8..].try_into().unwrap()))
        }
        size => (8, size as u64),
    };
    let next = at.saturating_add(size);
    Ok((size >= head && next <= end).then_some((name, at + head, next)))
}

fn seek_to(reader: &IMFSourceReader, time: i64) -> Result<()> {
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time.max(0))) }
}

impl Reader {
    fn open(path: &Path, fit: (u32, u32)) -> Result<Self> {
        let manager = device_manager()?;
        let (reader, info) = open_reader(path, &manager)?;
        let size = fitted(&info, fit);
        unsafe {
            reader.SetStreamSelection(ANY, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            reader.SetCurrentMediaType(VIDEO, None, &video_type(&MFVideoFormat_RGB32, size)?)?;
        }
        Ok(Self { path: path.to_path_buf(), reader, begin: begins(path).0, size, info, last: None })
    }

    fn seek(&mut self, time: i64) -> Result<()> {
        self.last = None;
        seek_to(&self.reader, time + self.begin)
    }

    /// The next decoded sample and its time; None at the end.
    fn next_sample(&mut self) -> Result<Option<(IMFSample, i64)>> {
        loop {
            let (mut flags, mut sample) = (0u32, None);
            unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))? };
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            if let Some(sample) = sample {
                let time = unsafe { sample.GetSampleTime()? } - self.begin;
                // Before the video's start.
                if time + self.info.frame / 2 < 0 {
                    continue;
                }
                let time = time.max(0);
                self.last = Some(time);
                return Ok(Some((sample, time)));
            }
        }
    }

    fn picture(&self, sample: &IMFSample, time: i64) -> Result<Frame> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut bgra = vec![0u8; w * h * 4];
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            if let Ok(b2) = buffer.cast::<IMF2DBuffer>() {
                let (mut data, mut pitch) = (std::ptr::null_mut(), 0i32);
                b2.Lock2D(&mut data, &mut pitch)?;
                for y in 0..h {
                    std::ptr::copy_nonoverlapping(data.offset(y as isize * pitch as isize), bgra.as_mut_ptr().add(y * w * 4), w * 4);
                }
                b2.Unlock2D()?;
            } else {
                let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                std::ptr::copy_nonoverlapping(data, bgra.as_mut_ptr(), (len as usize).min(bgra.len()));
                buffer.Unlock()?;
            }
        }
        Ok(Frame { width: w as i32, height: h as i32, bgra, time })
    }

    /// The frame shown at `time`: from the last frame read when it is a little ahead, else from
    /// the key frame before it. Frames before it are decoded but not copied.
    fn frame_at(&mut self, time: i64) -> Result<Option<Frame>> {
        let ahead = self.last.is_some_and(|last| time > last && time - last < SECOND / 2);
        if !ahead {
            self.seek(time)?;
        }
        let mut before = None;
        while let Some((sample, t)) = self.next_sample()? {
            if t + self.info.frame / 2 > time {
                return Ok(Some(self.picture(&sample, t)?));
            }
            before = Some((sample, t));
        }
        // Past the last frame: show the last one.
        before.map(|(s, t)| self.picture(&s, t)).transpose()
    }
}

/// `reader` gives its sound alone, as float samples at `rate` with `channels`.
unsafe fn read_floats(reader: &IMFSourceReader, rate: u32, channels: u32) -> Result<()> {
    unsafe {
        reader.SetStreamSelection(ANY, false)?;
        reader.SetStreamSelection(AUDIO, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 4)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels * 4)?;
        reader.SetCurrentMediaType(AUDIO, None, &t)
    }
}

/// The video's sound for the preview, through drawnui-audio: decoded to stereo float at the
/// output's rate and pushed a little ahead of the picture.
struct Sound {
    audio: drawnui_audio::Audio,
    stream: Option<drawnui_audio::AudioStream>,
    reader: IMFSourceReader,
    /// Where the sound begins in its track.
    begin: i64,
    rate: u32,
    /// Sound before this time is not pushed (a seek lands on the packet before it).
    from: i64,
    /// The end of the sound pushed so far.
    pushed: i64,
    /// 0..1 as f32 bits, changed while it plays; None = as it is in the file.
    volume: Option<Arc<AtomicU32>>,
    /// Keeps what plays, for the visualizer.
    heard: Option<Arc<Mutex<Heard>>>,
}

/// The sound pushed last, both sides as one, and the clock that says which of it is heard now.
#[derive(Default)]
struct Heard {
    rate: u32,
    samples: std::collections::VecDeque<f32>,
    /// The time the samples end at.
    end: i64,
    clock: Option<(Instant, i64)>,
}

impl Sound {
    /// None when the video has no sound or no output device.
    fn open(path: &Path) -> Option<Sound> {
        let audio = drawnui_audio::Audio::open().ok()?;
        let rate = audio.sample_rate();
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).ok()?;
            read_floats(&reader, rate, 2).ok()?;
            Some(Sound { audio, stream: None, reader, begin: begins(path).1, rate, from: 0, pushed: 0, volume: None, heard: None })
        }
    }

    fn apply_volume(&self) {
        if let Some(v) = &self.volume {
            self.audio.set_volume(f32::from_bits(v.load(Relaxed)));
        }
    }

    /// Sound from `time` on, in a fresh stream (what the old one held is dropped with it).
    fn start(&mut self, time: i64) {
        self.apply_volume();
        self.stream = Some(self.audio.stream(drawnui_audio::Layout::Stereo, 1000));
        let _ = seek_to(&self.reader, time + self.begin);
        self.from = time;
        self.pushed = time;
        if let Some(heard) = &self.heard {
            let mut h = heard.lock().unwrap();
            h.samples.clear();
            (h.rate, h.end, h.clock) = (self.rate, time, None);
        }
    }

    fn stop(&mut self) {
        self.stream = None;
    }

    /// Pushes the sound up to `until`.
    fn fill(&mut self, until: i64) {
        self.apply_volume();
        let Some(stream) = &self.stream else { return };
        while self.pushed < until {
            let (mut flags, mut sample) = (0u32, None);
            if unsafe { self.reader.ReadSample(AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample)) }.is_err()
                || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0
            {
                self.pushed = i64::MAX;
                return;
            }
            let Some(sample) = sample else { continue };
            unsafe {
                let Ok(t) = sample.GetSampleTime() else { continue };
                let t = t - self.begin;
                let Ok(buffer) = sample.ConvertToContiguousBuffer() else { continue };
                let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
                if buffer.Lock(&mut data, None, Some(&mut len)).is_err() {
                    continue;
                }
                let floats = std::slice::from_raw_parts(data as *const f32, len as usize / 4);
                let frames = floats.len() as i64 / 2;
                let skip = ((self.from - t) * self.rate as i64 / SECOND).clamp(0, frames);
                let new = &floats[(skip * 2) as usize..];
                stream.push_slice(new);
                self.pushed = t + frames * SECOND / self.rate as i64;
                if let Some(heard) = &self.heard {
                    let mut h = heard.lock().unwrap();
                    h.samples.extend(new.chunks_exact(2).map(|s| (s[0] + s[1]) / 2.0));
                    // Two seconds hold any packet and the part of it still to be heard.
                    let extra = h.samples.len().saturating_sub(2 * self.rate as usize);
                    h.samples.drain(..extra);
                    h.end = self.pushed;
                }
                let _ = buffer.Unlock();
            }
        }
    }
}

/// How far the sound is pushed ahead of the picture.
const SOUND_AHEAD: i64 = SECOND / 8;
/// What a step or a click plays while paused, to hear where it is.
const SOUND_SNIPPET: i64 = SECOND / 12;

fn with_com<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let out = f();
    unsafe { CoUninitialize() };
    out
}

fn text(e: windows::core::Error) -> String {
    e.message().to_string()
}

enum Cmd {
    Seek(i64),
    /// Plays from the frame shown, from `start` to `end` (excluded), over and over when `true`.
    Play(i64, i64, bool),
    Pause,
}

/// Plays a video into a slot the preview draws from, on its own thread. Dropping it stops it.
pub struct Player {
    tx: Sender<Cmd>,
    frame: Arc<Mutex<Option<Frame>>>,
    shown: Arc<AtomicI64>,
    playing: Arc<AtomicBool>,
    heard: Arc<Mutex<Heard>>,
}

impl Player {
    /// Opens `path` with pictures fitted into `fit` pixels; `on_frame` runs on the player's thread
    /// for every new picture and when playing stops.
    pub fn open(path: &Path, fit: (u32, u32), on_frame: impl Fn() + Send + 'static) -> std::result::Result<(Player, VideoInfo), String> {
        Self::start(path, fit, None, on_frame)
    }

    /// Opens any media file: a video as `open` does, or a file with sound alone (its info then has
    /// no width). `volume`: 0..1 as f32 bits, followed while it plays.
    pub fn open_media(path: &Path, fit: (u32, u32), volume: Arc<AtomicU32>, on_frame: impl Fn() + Send + 'static) -> std::result::Result<(Player, VideoInfo), String> {
        Self::start(path, fit, Some(volume), on_frame)
    }

    /// With a `volume` a file without video opens too.
    fn start(path: &Path, fit: (u32, u32), volume: Option<Arc<AtomicU32>>, on_frame: impl Fn() + Send + 'static) -> std::result::Result<(Player, VideoInfo), String> {
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let frame = Arc::new(Mutex::new(None));
        let shown = Arc::new(AtomicI64::new(0));
        let playing = Arc::new(AtomicBool::new(false));
        let heard = Arc::new(Mutex::new(Heard::default()));
        let keep = heard.clone();
        let (f, s, p, path) = (frame.clone(), shown.clone(), playing.clone(), path.to_path_buf());
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                with_com(|| match Reader::open(&path, fit) {
                    Ok(reader) => {
                        let _ = ready_tx.send(Ok(reader.info));
                        play_loop(reader, volume, rx, f, s, p, on_frame);
                    }
                    Err(e) if volume.is_some() => match sound_alone(&path) {
                        Some(info) => {
                            let _ = ready_tx.send(Ok(info));
                            sound_loop(&path, info, volume, keep, rx, s, p, on_frame);
                        }
                        None => {
                            let _ = ready_tx.send(Err(text(e)));
                        }
                    },
                    Err(e) => {
                        let _ = ready_tx.send(Err(text(e)));
                    }
                })
            })
            .map_err(|e| e.to_string())?;
        let info = ready_rx.recv().map_err(|e| e.to_string())??;
        Ok((Player { tx, frame, shown, playing, heard }, info))
    }

    pub fn seek(&self, time: i64) {
        let _ = self.tx.send(Cmd::Seek(time));
    }

    /// Plays the part from `start` to `end` (excluded) in a loop, from the frame shown when it is
    /// inside, else from `start`.
    pub fn play(&self, start: i64, end: i64) {
        self.playing.store(true, Relaxed);
        let _ = self.tx.send(Cmd::Play(start, end, true));
    }

    /// Plays from where it is to `end` and stops there.
    pub fn play_once(&self, end: i64) {
        self.playing.store(true, Relaxed);
        let _ = self.tx.send(Cmd::Play(0, end, false));
    }

    pub fn pause(&self) {
        self.playing.store(false, Relaxed);
        let _ = self.tx.send(Cmd::Pause);
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Relaxed)
    }

    /// Time of the newest picture.
    pub fn shown(&self) -> i64 {
        self.shown.load(Relaxed)
    }

    /// The samples heard up to now into `out`, silence where there are none; their rate, 0 while
    /// nothing plays or for a video.
    pub fn heard(&self, out: &mut [f32]) -> u32 {
        out.fill(0.0);
        let h = self.heard.lock().unwrap();
        let Some((start, from)) = h.clock.filter(|_| self.playing()) else { return 0 };
        let now = from + start.elapsed().as_nanos() as i64 / 100;
        let end = h.samples.len() as i64 - (h.end - now) * h.rate as i64 / SECOND;
        let first = end - out.len() as i64;
        for (i, v) in out.iter_mut().enumerate() {
            *v = usize::try_from(first + i as i64).ok().and_then(|i| h.samples.get(i)).copied().unwrap_or(0.0);
        }
        h.rate
    }

    /// Where the preview takes the newest picture from.
    pub fn slot(&self) -> Arc<Mutex<Option<Frame>>> {
        self.frame.clone()
    }
}

/// What a file without video says of its sound; None when it has a video stream or no sound.
fn sound_alone(path: &Path) -> Option<VideoInfo> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).ok()?;
        if reader.GetNativeMediaType(VIDEO, 0).is_ok() {
            return None;
        }
        reader.GetNativeMediaType(AUDIO, 0).ok()?;
        let duration = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
        let duration = u64::try_from(&duration).ok()? as i64;
        Some(VideoInfo { width: 0, height: 0, duration, frame: SOUND_TICK })
    }
}

/// How often a file with sound alone tells where it is.
const SOUND_TICK: i64 = SECOND / 30;

/// `play_loop` for a file with sound alone: the clock says where it is.
fn sound_loop(path: &Path, info: VideoInfo, volume: Option<Arc<AtomicU32>>, heard: Arc<Mutex<Heard>>, rx: Receiver<Cmd>, shown: Arc<AtomicI64>, playing: Arc<AtomicBool>, on_frame: impl Fn()) {
    // No output device: the clock runs all the same.
    let mut sound = Sound::open(path);
    if let Some(s) = &mut sound {
        s.volume = volume;
        s.heard = Some(heard.clone());
    }
    let mut clock: Option<(Instant, i64)> = None;
    let mut end = info.duration;
    let begin = |sound: &mut Option<Sound>, at: i64| {
        if let Some(s) = sound {
            s.start(at);
            s.fill(at + 2 * SOUND_AHEAD);
        }
        let clock = Some((Instant::now(), at));
        heard.lock().unwrap().clock = clock;
        clock
    };
    loop {
        let cmd = if clock.is_some() {
            rx.recv_timeout(Duration::from_nanos(SOUND_TICK as u64 * 100))
        } else {
            rx.recv().map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected)
        };
        match cmd {
            Ok(Cmd::Seek(mut t)) => {
                // A drag sends many: only the newest counts.
                let mut play = false;
                while let Ok(next) = rx.try_recv() {
                    match next {
                        Cmd::Seek(n) => t = n,
                        Cmd::Play(_, e, _) => (play, end) = (true, e),
                        Cmd::Pause => play = false,
                    }
                }
                let t = t.clamp(0, info.duration);
                shown.store(t, Relaxed);
                clock = None;
                if play {
                    playing.store(true, Relaxed);
                    clock = begin(&mut sound, t);
                } else if let Some(s) = &mut sound {
                    s.start(t);
                    s.fill(t + SOUND_SNIPPET);
                }
                on_frame();
            }
            Ok(Cmd::Play(_, e, _)) => {
                end = e;
                playing.store(true, Relaxed);
                clock = begin(&mut sound, shown.load(Relaxed));
            }
            Ok(Cmd::Pause) => {
                playing.store(false, Relaxed);
                clock = None;
                if let Some(s) = &mut sound {
                    s.stop();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Err(_) => {}
        }
        if let Some((start, from)) = clock {
            let at = from + start.elapsed().as_nanos() as i64 / 100;
            shown.store(at.min(end), Relaxed);
            if at >= end {
                clock = None;
                playing.store(false, Relaxed);
            } else if let Some(s) = &mut sound {
                s.fill(at + 2 * SOUND_AHEAD);
            }
            on_frame();
        }
    }
}

/// The loudest sample of each of `count` equal parts of the file's sound, 0..1, for drawing it;
/// None when it has no sound or `wanted` says to stop.
pub fn waveform(path: &Path, count: usize, wanted: impl Fn() -> bool) -> Option<Vec<f32>> {
    // Enough to see the shape, and a fraction of the work of the full rate.
    const RATE: u32 = 8000;
    with_com(|| unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).ok()?;
        read_floats(&reader, RATE, 1).ok()?;
        let duration = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
        let samples = (u64::try_from(&duration).ok()? as f64 / SECOND as f64 * RATE as f64).max(1.0);
        let mut peaks = vec![0f32; count];
        let mut at = 0f64;
        while wanted() {
            let (mut flags, mut sample) = (0u32, None);
            reader.ReadSample(AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample)).ok()?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Some(peaks);
            }
            let Some(sample) = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer().ok()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut len)).ok()?;
            for v in std::slice::from_raw_parts(data as *const f32, len as usize / 4) {
                let part = ((at / samples * count as f64) as usize).min(count - 1);
                peaks[part] = peaks[part].max(v.abs().min(1.0));
                at += 1.0;
            }
            let _ = buffer.Unlock();
        }
        None
    })
}

fn play_loop(
    mut reader: Reader,
    volume: Option<Arc<AtomicU32>>,
    rx: Receiver<Cmd>,
    frame: Arc<Mutex<Option<Frame>>>,
    shown: Arc<AtomicI64>,
    playing: Arc<AtomicBool>,
    on_frame: impl Fn(),
) {
    let mut sound = Sound::open(&reader.path);
    if let Some(s) = &mut sound {
        s.volume = volume;
    }
    let publish = |f: Frame| {
        shown.store(f.time, Relaxed);
        *frame.lock().unwrap() = Some(f);
        on_frame();
    };
    // Playing: the clock's start and the video time it matches.
    let mut clock: Option<(Instant, i64)> = None;
    // The part played, and whether it starts over at its end.
    let mut range = (0i64, i64::MAX, true);
    loop {
        let cmd = if clock.is_some() {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => return,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };
        match cmd {
            Some(Cmd::Seek(mut t)) => {
                // A drag sends many: only the newest counts.
                let mut play = None;
                while let Ok(next) = rx.try_recv() {
                    match next {
                        Cmd::Seek(n) => t = n,
                        Cmd::Play(s, e, again) => play = Some((s, e, again)),
                        Cmd::Pause => play = None,
                    }
                }
                // Its end may have come just before the command.
                if play.is_some() {
                    playing.store(true, Relaxed);
                }
                clock = None;
                if let Ok(Some(f)) = reader.frame_at(t) {
                    publish(f);
                }
                let at = shown.load(Relaxed);
                if let Some(s) = &mut sound {
                    s.start(at);
                    s.fill(at + if play.is_some() { SOUND_AHEAD } else { SOUND_SNIPPET });
                }
                if let Some(r) = play {
                    range = r;
                    clock = Some((Instant::now(), at));
                }
            }
            Some(Cmd::Play(s, e, again)) => {
                range = (s, e, again);
                playing.store(true, Relaxed);
                let shown_now = shown.load(Relaxed);
                let from = if shown_now >= s && shown_now + reader.info.frame / 2 < e { shown_now } else { s };
                if reader.last != Some(from) {
                    if let Ok(Some(f)) = reader.frame_at(from) {
                        publish(f);
                    }
                }
                if reader.last != Some(from) {
                    let _ = reader.frame_at(from);
                }
                if let Some(s) = &mut sound {
                    s.start(from);
                    s.fill(from + SOUND_AHEAD);
                }
                clock = Some((Instant::now(), from));
            }
            Some(Cmd::Pause) => {
                playing.store(false, Relaxed);
                clock = None;
                if let Some(s) = &mut sound {
                    s.stop();
                }
            }
            None => {}
        }
        if let Some((start, from)) = clock {
            let next = reader.next_sample();
            let over = match &next {
                Ok(Some((_, t))) => t + reader.info.frame / 2 >= range.1,
                Ok(None) => true,
                Err(_) => false,
            };
            if over && !range.2 {
                clock = None;
                playing.store(false, Relaxed);
                on_frame();
                continue;
            }
            match next {
                // Past the part's end, or the video's: again from its start.
                Ok(Some((_, t))) if t + reader.info.frame / 2 >= range.1 => loop_back(&mut reader, &mut clock, &mut sound, range.0, &publish),
                Ok(None) => loop_back(&mut reader, &mut clock, &mut sound, range.0, &publish),
                Ok(Some((sample, t))) => {
                    if let Some(s) = &mut sound {
                        s.fill((t + SOUND_AHEAD).min(range.1));
                    }
                    let due = start + Duration::from_nanos(((t - from).max(0) * 100) as u64);
                    let late = Instant::now().saturating_duration_since(due);
                    // Behind by more than two frames: skip the copy, the next one catches up.
                    if late.as_nanos() as i64 > reader.info.frame * 200 {
                        continue;
                    }
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    if let Ok(f) = reader.picture(&sample, t) {
                        publish(f);
                    }
                }
                _ => {
                    clock = None;
                    playing.store(false, Relaxed);
                    on_frame();
                }
            }
        }
    }
}

fn loop_back(reader: &mut Reader, clock: &mut Option<(Instant, i64)>, sound: &mut Option<Sound>, start: i64, publish: &impl Fn(Frame)) {
    if let Ok(Some(f)) = reader.frame_at(start) {
        let t = f.time;
        publish(f);
        if let Some(s) = sound {
            s.start(t);
            s.fill(t + SOUND_AHEAD);
        }
        *clock = Some((Instant::now(), t));
    }
}

/// Small pictures at `times` with `height` pixels, on a thread; `done` gets them in order.
pub fn thumbnails(path: &Path, times: Vec<i64>, height: u32, done: impl FnOnce(Vec<Frame>) + Send + 'static) {
    let path = path.to_path_buf();
    let _ = std::thread::Builder::new().name("thumbnails".into()).spawn(move || {
        let frames = with_com(|| {
            // Any width: the height decides the size.
            let Ok(mut reader) = Reader::open(&path, (100_000, height)) else { return Vec::new() };
            times.iter().filter_map(|&t| reader.frame_at(t).ok().flatten()).collect()
        });
        done(frames);
    });
}

/// `dst` gets the part of `src` from `start` to `end` (100 ns units, `end` excluded), its video
/// encoded again so it starts and ends on those exact frames, its sound cut to the same times.
/// `progress` gets 0..1; a set `cancel` stops it. A failed or cancelled cut leaves no file.
pub fn cut_video(src: &Path, dst: &Path, start: i64, end: i64, progress: impl Fn(f32), cancel: &AtomicBool) -> std::result::Result<PathBuf, String> {
    let result = with_com(|| unsafe { cut(src, dst, start, end, &progress, cancel) });
    match result {
        Ok(true) => Ok(dst.to_path_buf()),
        Ok(false) => {
            let _ = std::fs::remove_file(dst);
            Err("cancelled".into())
        }
        Err(e) => {
            let _ = std::fs::remove_file(dst);
            Err(text(e))
        }
    }
}

/// The bits a second the picture takes in the file from `start` to `end`, read without decoding: the
/// cut takes no more.
unsafe fn bitrate(src: &Path, start: i64, end: i64, cancel: &AtomicBool) -> Result<u32> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(src), None)?;
        reader.SetStreamSelection(ANY, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        seek_to(&reader, start)?;
        let mut bytes = 0u64;
        while !cancel.load(Relaxed) {
            let (mut flags, mut sample) = (0u32, None);
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let t = sample.GetSampleTime()?;
                if (start..end).contains(&t) {
                    bytes += sample.GetTotalLength()? as u64;
                }
                // Frames come in decoding order: a few after the last one may belong before it.
                if t > end + SECOND / 2 {
                    break;
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(per_second(bytes, end - start))
    }
}

/// Bits a second of `bytes` over `time` (100 ns units); a picture that hardly moves still gets
/// enough for clean text.
fn per_second(bytes: u64, time: i64) -> u32 {
    (bytes as f64 * 8.0 * SECOND as f64 / time.max(1) as f64).clamp(500_000.0, u32::MAX as f64) as u32
}

unsafe fn cut(src: &Path, dst: &Path, start: i64, end: i64, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<bool> {
    unsafe {
        let (device, _) = shared_device()?;
        let manager = device_manager()?;
        let (reader, info) = open_reader(src, &manager)?;
        let size = (info.width & !1, info.height & !1);
        reader.SetStreamSelection(ANY, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        reader.SetCurrentMediaType(VIDEO, None, &video_type(&MFVideoFormat_NV12, size)?)?;
        // Sound as 16-bit PCM at its own rate and channels.
        let sound = (|| -> Result<(u32, u32)> {
            reader.SetStreamSelection(AUDIO, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            reader.SetCurrentMediaType(AUDIO, None, &t)?;
            let t = reader.GetCurrentMediaType(AUDIO)?;
            Ok((t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?))
        })()
        .ok();
        if sound.is_none() {
            let _ = reader.SetStreamSelection(AUDIO, false);
        }
        let rate = (SECOND as f64 / info.frame as f64 * 1000.0).round() as u32;
        let begin = begins(src);
        // The encoder overshoots what it is asked for, by its first frames most.
        let most = bitrate(src, start + begin.0, end + begin.0, cancel).map_or(u32::MAX, |b| (b as f64 * 0.9) as u32);
        let encoder = Encoder::new(&device, dst, size.0, size.1, (rate, 1000), sound, most)?;
        seek_to(&reader, start + begin.0.min(begin.1))?;
        // Every frame's time in the cut is after the one before it.
        let mut free = 0;

        let video_stream = video_index(&reader);
        let (mut video_done, mut audio_done) = (false, sound.is_none());
        while !(video_done && audio_done) {
            if cancel.load(Relaxed) {
                let _ = encoder.writer.Finalize();
                return Ok(false);
            }
            let (mut stream, mut flags, mut sample) = (0u32, 0u32, None);
            reader.ReadSample(ANY, 0, Some(&mut stream), Some(&mut flags), None, Some(&mut sample))?;
            let is_video = stream == video_stream;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                if is_video {
                    video_done = true;
                } else {
                    audio_done = true;
                }
                continue;
            }
            let Some(sample) = sample else { continue };
            let t = sample.GetSampleTime()? - if is_video { begin.0 } else { begin.1 };
            if is_video {
                if video_done || t + info.frame / 2 < start {
                    continue;
                }
                if t + info.frame / 2 >= end {
                    video_done = true;
                    continue;
                }
                // The first frame may begin a little before `start`: the writer drops one with a
                // time below zero, and nothing can be shown without the first.
                let at = (t - start).max(free);
                free = at + 1;
                sample.SetSampleTime(at)?;
                sample.SetSampleDuration(info.frame)?;
                encoder.writer.WriteSample(encoder.video, &sample)?;
                progress(((t - start) as f32 / (end - start).max(1) as f32).clamp(0.0, 1.0));
            } else if let (Some(stream), Some((rate, channels))) = (encoder.audio, sound) {
                if audio_done {
                    continue;
                }
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                let bytes = std::slice::from_raw_parts(data, len as usize);
                let block = channels as i64 * 2;
                let frames = len as i64 / block;
                let at = |i: i64| t + i * SECOND / rate as i64;
                // The sample frames inside [start, end).
                let first = ((start - t) * rate as i64 / SECOND).clamp(0, frames);
                let last = ((end - t) * rate as i64 / SECOND).clamp(0, frames);
                let part = bytes[(first * block) as usize..(last * block) as usize].to_vec();
                buffer.Unlock()?;
                if at(frames) >= end {
                    audio_done = true;
                }
                if part.is_empty() {
                    continue;
                }
                let out = MFCreateMemoryBuffer(part.len() as u32)?;
                let mut p = std::ptr::null_mut();
                out.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(part.as_ptr(), p, part.len());
                out.Unlock()?;
                out.SetCurrentLength(part.len() as u32)?;
                let s = MFCreateSample()?;
                s.AddBuffer(&out)?;
                s.SetSampleTime(at(first) - start)?;
                s.SetSampleDuration(part.len() as i64 / block * SECOND / rate as i64)?;
                encoder.writer.WriteSample(stream, &s)?;
            }
        }
        encoder.writer.Finalize()?;
        Ok(true)
    }
}

/// The source reader's index of its first video stream.
fn video_index(reader: &IMFSourceReader) -> u32 {
    // ponytail: the first stream of the file that is video; files with video after sound map here too.
    for i in 0..16 {
        match unsafe { reader.GetNativeMediaType(i, 0) } {
            Ok(t) if unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE) }.is_ok_and(|g| g == MFMediaType_Video) => return i,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cuts 0.5 s to 2 s out of DRAWNCUT_TEST_IN (default: the recorder test's output) and
    /// reads frames back. Real decoder and encoder: `cargo test cuts_a_video -- --ignored`.
    #[test]
    #[ignore]
    fn cuts_a_video() {
        let src = std::env::var_os("DRAWNCUT_TEST_IN")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("drawncut-test.mp4"));
        let dst = std::env::temp_dir().join("drawncut-cut.mp4");
        let (player, info) = Player::open(&src, (640, 360), || {}).expect("open");
        let mut sound = with_com(|| Sound::open(&src)).expect("sound");
        sound.start(SECOND);
        sound.fill(SECOND + SECOND / 2);
        let queued = sound.stream.as_ref().unwrap().queued_ms();
        println!("sound queued {queued} ms");
        assert!(queued > 400.0, "queued {queued}");
        drop(sound);
        println!("{info:?}");
        player.seek(SECOND);
        std::thread::sleep(Duration::from_millis(500));
        let f = player.slot().lock().unwrap().take().expect("a frame at 1 s");
        println!("frame at {} ({}x{})", f.time, f.width, f.height);
        assert!((f.time - SECOND).abs() <= info.frame);
        let t = Instant::now();
        let out = cut_video(&src, &dst, SECOND / 2 + 1000, 2 * SECOND, |_| {}, &AtomicBool::new(false)).expect("cut");
        println!("cut in {} ms: {}", t.elapsed().as_millis(), out.display());
        let (_p, cut) = Player::open(&out, (640, 360), || {}).expect("open cut");
        println!("cut {cut:?}");
        assert!((cut.duration - 3 * SECOND / 2).abs() <= 2 * info.frame, "duration {}", cut.duration);
        let (tx, rx) = channel();
        thumbnails(&out, vec![0, SECOND / 2, SECOND], 56, move |v| tx.send(v.len()).unwrap());
        assert_eq!(rx.recv().unwrap(), 3);
    }

    /// An MP4's edit lists say where its picture and its sound begin.
    /// A long cut of DRAWNCUT_TEST_IN is no heavier a second than the part it came from.
    #[test]
    #[ignore]
    fn a_long_cut_is_no_heavier_than_its_source() {
        let src = PathBuf::from(std::env::var_os("DRAWNCUT_TEST_IN").expect("DRAWNCUT_TEST_IN"));
        let dst = std::env::temp_dir().join("drawncut-long.mp4");
        let (player, info) = Player::open(&src, (640, 360), || {}).expect("open");
        drop(player);
        let (start, end, no) = (SECOND, info.duration - SECOND, AtomicBool::new(false));
        cut_video(&src, &dst, start, end, |_| {}, &no).expect("cut");
        let rate = |path: &Path, from, to| with_com(|| unsafe { bitrate(path, from, to, &no) }).unwrap();
        let (was, is) = (rate(&src, start, end), rate(&dst, 0, end - start));
        println!("{was} bits a second, cut {is}");
        assert!(is <= was);
    }

    #[test]
    fn a_cut_takes_no_more_bits_than_its_source() {
        assert_eq!(per_second(812_500, SECOND), 6_500_000);
        assert_eq!(per_second(812_500, 2 * SECOND), 3_250_000);
        assert_eq!(per_second(0, 0), 500_000);
    }

    #[test]
    fn tracks_begin_where_the_file_says() {
        let part = |name: &str, body: Vec<u8>| [&(body.len() as u32 + 8).to_be_bytes()[..], name.as_bytes(), &body].concat();
        let ints = |v: &[u32]| v.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
        let track = |kind: &str, scale: u32, begin: u32| {
            let edit = part("edts", part("elst", ints(&[0, 1, 4000, begin, 0x10000])));
            let head = part("mdhd", ints(&[0, 0, 0, scale, 4000, 0]));
            let kind = part("hdlr", [&ints(&[0, 0])[..], kind.as_bytes(), &[0; 13]].concat());
            part("trak", [edit, part("mdia", [head, kind].concat())].concat())
        };
        let movie = part("moov", [part("mvhd", vec![0; 100]), track("vide", 15360, 1024), track("soun", 48000, 1024)].concat());
        let file = std::env::temp_dir().join("drawncut-begins.mp4");
        std::fs::write(&file, [part("ftyp", vec![0; 16]), part("mdat", vec![7; 99]), movie].concat()).unwrap();
        assert_eq!(begins(&file), (666_666, 213_333));
        std::fs::write(&file, b"ID3 not a movie at all, and long enough to be read").unwrap();
        assert_eq!(begins(&file), (0, 0));
        let _ = std::fs::remove_file(&file);
    }
}
