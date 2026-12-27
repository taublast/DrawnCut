//! How loud each part of the sound's range is right now, for the media browser's visualizer.

use std::f32::consts::PI;

/// Samples looked at: 43 ms at 48 kHz.
pub const WINDOW: usize = 2048;
/// The range shown, Hz, and the loudness that reads as nothing and as full, dB.
const RANGE: (f32, f32) = (45.0, 15_000.0);
const QUIET: f32 = -66.0;
const LOUD: f32 = -16.0;

/// Fills `out` with 0..1 per band, low to high, each the same musical width.
pub fn bands(samples: &[f32; WINDOW], rate: u32, out: &mut [f32]) {
    let mut re = [0f32; WINDOW];
    let mut im = [0f32; WINDOW];
    let bits = WINDOW.trailing_zeros();
    for (i, s) in samples.iter().enumerate() {
        // Hann: a steady tone stays in its own band.
        let fade = 0.5 - 0.5 * (2.0 * PI * i as f32 / WINDOW as f32).cos();
        re[i.reverse_bits() >> (usize::BITS - bits)] = s * fade;
    }
    let mut size = 2;
    while size <= WINDOW {
        let half = size / 2;
        for k in 0..half {
            let (sin, cos) = (-2.0 * PI * k as f32 / size as f32).sin_cos();
            for a in (k..WINDOW).step_by(size) {
                let b = a + half;
                let (r, i) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - r, im[a] - i);
                (re[a], im[a]) = (re[a] + r, im[a] + i);
            }
        }
        size *= 2;
    }
    let loud = |bin: usize| {
        let bin = bin.min(WINDOW / 2 - 1);
        // A full tone gives 1.
        (re[bin] * re[bin] + im[bin] * im[bin]).sqrt() * 4.0 / WINDOW as f32
    };
    let count = out.len() as f32;
    let edge = |i: f32| RANGE.0 * (RANGE.1 / RANGE.0).powf(i / count) * WINDOW as f32 / rate.max(1) as f32;
    for (i, out) in out.iter_mut().enumerate() {
        let (from, to) = (edge(i as f32), edge(i as f32 + 1.0));
        // The low bands are narrower than a bin: between two of them.
        let middle = (from + to) / 2.0;
        let part = middle.fract();
        let mut most = loud(middle as usize) * (1.0 - part) + loud(middle as usize + 1) * part;
        for bin in from.ceil() as usize..to.ceil() as usize {
            most = most.max(loud(bin));
        }
        // Music has less in the high notes than the ear gives it: lifted along the range.
        let lift = 14.0 * i as f32 / count;
        *out = ((20.0 * most.max(1e-9).log10() + lift - QUIET) / (LOUD - QUIET)).clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_stands_in_its_own_band() {
        let mut out = [0f32; 48];
        bands(&[0.0; WINDOW], 48_000, &mut out);
        assert!(out.iter().all(|v| *v == 0.0), "silence shows nothing");
        for hz in [110.0f32, 1000.0, 8000.0] {
            let samples = std::array::from_fn(|i| (2.0 * PI * hz * i as f32 / 48_000.0).sin() * 0.3);
            bands(&samples, 48_000, &mut out);
            let top = (0..48).max_by(|a, b| out[*a].total_cmp(&out[*b])).unwrap() as f32;
            let want = 48.0 * (hz / RANGE.0).ln() / (RANGE.1 / RANGE.0).ln();
            assert!((top + 0.5 - want).abs() < 2.0, "{hz} Hz: band {top}, expected {want}");
        }
    }
}
