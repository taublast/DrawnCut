//! What the speakers play, from WASAPI loopback, as 48 kHz stereo 16-bit chunks stamped on the
//! recording's clock. Loopback delivers nothing while nothing plays: those gaps are filled with
//! silence from the clock, so the sound never drifts against the picture.

use super::recorder::{Msg, qpc_100ns};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::time::Duration;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::Result;

pub const RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
const RATE_I: i64 = RATE as i64;

/// Captures until `stop`, sending `Msg::Audio` chunks from `origin` (100 ns units of the QPC clock).
pub fn run(origin: i64, stop: Arc<AtomicBool>, tx: Sender<Msg>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = capture(origin, &stop, &tx) {
            eprintln!("sound capture stopped: {e}");
        }
        CoUninitialize();
    }
}

unsafe fn capture(origin: i64, stop: &AtomicBool, tx: &Sender<Msg>) -> Result<()> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        // Float stereo at 48 kHz whatever the device mixes at: Windows converts.
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * CHANNELS * 4,
            nBlockAlign: (CHANNELS * 4) as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
        let packets: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        // Frames sent so far; the next one belongs at origin + written / RATE.
        let mut written: i64 = 0;
        let send = |samples: Vec<i16>, written: &mut i64| {
            let frames = samples.len() as i64 / CHANNELS as i64;
            let _ = tx.send(Msg::Audio {
                samples,
                time: *written * 10_000_000 / RATE_I,
            });
            *written += frames;
        };
        while !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            let mut got = false;
            while packets.GetNextPacketSize()? > 0 {
                got = true;
                let (mut data, mut frames, mut flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                packets.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let count = (frames * CHANNELS) as usize;
                let mut samples: Vec<i16> = if silent || data.is_null() {
                    vec![0; count]
                } else {
                    std::slice::from_raw_parts(data as *const f32, count)
                        .iter()
                        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                        .collect()
                };
                packets.ReleaseBuffer(frames)?;
                // Where this packet belongs against what was sent: fill a gap, or cut an overlap.
                let at = (qpc as i64 - origin) * RATE_I / 10_000_000;
                let gap = at - written;
                if gap > 48 {
                    send(vec![0; (gap * CHANNELS as i64) as usize], &mut written);
                } else if gap < -48 {
                    let cut = ((-gap) as usize * CHANNELS as usize).min(samples.len());
                    samples.drain(..cut);
                }
                if !samples.is_empty() {
                    send(samples, &mut written);
                }
            }
            // Nothing plays: silence up to 100 ms ago (a late packet is cut to fit after it).
            if !got {
                let behind = (qpc_100ns() - origin) * RATE_I / 10_000_000 - RATE_I / 10 - written;
                if behind > 0 {
                    send(vec![0; (behind * CHANNELS as i64) as usize], &mut written);
                }
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}
