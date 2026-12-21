//! The microphone's audio made what the app asked for: the platform's
//! samples (at the device's rate and channel count, as floats or 16-bit
//! integers) mixed to the request's channels, resampled to its rate, cut
//! into frames of its length and encoded in its format, each with its
//! level. Pure Rust, the same on every platform, so a capture sounds the
//! same everywhere and the whole path is tested on every target.
//!
//! The resampler is a band-limited (windowed sinc) interpolator, as
//! described by J. O. Smith's "Digital Audio Resampling": each output
//! sample is the input convolved with a low-pass sinc at the lower of
//! the two rates' Nyquist frequency, so downsampling (a 48 kHz microphone
//! to 16 kHz) does not fold the upper band into speech. The kernel is
//! tabulated once per capture; converting allocates nothing but the
//! frames it hands out and the history it keeps between calls, which
//! grows once to the size of the platform's buffers and is then reused.

use super::{CaptureRequest, SampleFormat};

/// Zero crossings of the kernel's sinc on each side of an output sample,
/// at the cutoff. More is a steeper filter and more work per sample.
const ZERO_CROSSINGS: f64 = 16.0;
/// Where the pass band ends, as a fraction of the lower rate's Nyquist
/// frequency: the rest is the filter's transition band.
const ROLLOFF: f64 = 0.94;
/// Kernel table entries per input sample (linearly interpolated).
const TABLE_STEPS: usize = 64;

/// One request's conversion, fed with the platform's audio as it comes.
pub(crate) struct Converter {
    in_channels: usize,
    out_channels: usize,
    format: SampleFormat,
    /// Interleaved samples per frame (frames of `frame_ms`).
    frame_len: usize,
    /// The input mixed to the output's channels, reused between calls.
    mixed: Vec<f32>,
    /// `None`: the input already has the request's rate.
    resampler: Option<Resampler>,
    /// The output not reported yet, shorter than a frame.
    pending: Vec<f32>,
}

impl Converter {
    /// Converts audio of `in_rate` Hz and `in_channels` channels for
    /// `request`, which [`CaptureRequest::check`] accepted.
    pub(crate) fn new(in_rate: u32, in_channels: usize, request: &CaptureRequest) -> Self {
        let out_channels = usize::from(request.channels);
        let frames = (u64::from(request.sample_rate) * u64::from(request.frame_ms) / 1000).max(1);
        let frame_len = frames as usize * out_channels;
        Self {
            in_channels: in_channels.max(1),
            out_channels,
            format: request.format,
            frame_len,
            mixed: Vec::new(),
            resampler: (in_rate != request.sample_rate)
                .then(|| Resampler::new(in_rate, request.sample_rate, out_channels)),
            pending: Vec::with_capacity(frame_len),
        }
    }

    /// Takes `frames` input frames, `sample(frame, channel)` each sample in
    /// `-1.0..=1.0`, and reports each frame it completes to `emit` with its
    /// level.
    pub(crate) fn push_with(
        &mut self,
        frames: usize,
        sample: impl Fn(usize, usize) -> f32,
        emit: &mut impl FnMut(Vec<u8>, f32),
    ) {
        let mut mixed = std::mem::take(&mut self.mixed);
        mixed.clear();
        mixed.reserve(frames * self.out_channels);
        for frame in 0..frames {
            mix(
                self.in_channels,
                self.out_channels,
                |c| sample(frame, c),
                &mut mixed,
            );
        }
        match &mut self.resampler {
            Some(resampler) => {
                let (pending, frame_len, format) = (&mut self.pending, self.frame_len, self.format);
                resampler.push(&mixed, |out| {
                    pending.extend_from_slice(out);
                    if pending.len() >= frame_len {
                        emit_frame(pending, format, emit);
                    }
                });
            }
            None => {
                let mut rest: &[f32] = &mixed;
                while !rest.is_empty() {
                    let take = (self.frame_len - self.pending.len()).min(rest.len());
                    self.pending.extend_from_slice(&rest[..take]);
                    rest = &rest[take..];
                    if self.pending.len() == self.frame_len {
                        emit_frame(&mut self.pending, self.format, emit);
                    }
                }
            }
        }
        self.mixed = mixed;
    }

    /// Takes interleaved float samples (`-1.0..=1.0`).
    pub(crate) fn push_f32(&mut self, samples: &[f32], emit: &mut impl FnMut(Vec<u8>, f32)) {
        let channels = self.in_channels;
        self.push_with(
            samples.len() / channels,
            |f, c| samples[f * channels + c],
            emit,
        );
    }

    /// Takes interleaved 16-bit samples.
    pub(crate) fn push_i16(&mut self, samples: &[i16], emit: &mut impl FnMut(Vec<u8>, f32)) {
        let channels = self.in_channels;
        self.push_with(
            samples.len() / channels,
            |f, c| f32::from(samples[f * channels + c]) / 32768.0,
            emit,
        );
    }

    /// Reports what is left, shorter than a frame, as a last frame (none
    /// when nothing is). The resampler's last few samples, which need input
    /// that will never come, are dropped.
    pub(crate) fn flush(&mut self, emit: &mut impl FnMut(Vec<u8>, f32)) {
        if !self.pending.is_empty() {
            emit_frame(&mut self.pending, self.format, emit);
        }
    }
}

/// Mixes one input frame (`sample(channel)`) to `out` channels: mono is the
/// mean of every channel, stereo the first two (a mono input in both).
fn mix(input: usize, out: usize, sample: impl Fn(usize) -> f32, to: &mut Vec<f32>) {
    if out == 1 {
        let sum: f32 = (0..input).map(&sample).sum();
        to.push(sum / input as f32);
    } else {
        for c in 0..out {
            to.push(sample(c.min(input - 1)));
        }
    }
}

/// Reports the samples of `pending` as a frame and empties it.
fn emit_frame(pending: &mut Vec<f32>, format: SampleFormat, emit: &mut impl FnMut(Vec<u8>, f32)) {
    let level = level(pending);
    let pcm = encode(pending, format);
    pending.clear();
    emit(pcm, level);
}

/// The level of `samples`: their root mean square, `0.0` (silence) to
/// `1.0` (a full-scale square wave).
pub(crate) fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|&s| {
            let s = f64::from(s.clamp(-1.0, 1.0));
            s * s
        })
        .sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// `samples` in `format`, little-endian.
pub(crate) fn encode(samples: &[f32], format: SampleFormat) -> Vec<u8> {
    match format {
        SampleFormat::I16 => {
            let mut out = Vec::with_capacity(samples.len() * 2);
            for &s in samples {
                out.extend_from_slice(&to_i16(s).to_le_bytes());
            }
            out
        }
        SampleFormat::F32 => {
            let mut out = Vec::with_capacity(samples.len() * 4);
            for &s in samples {
                out.extend_from_slice(&s.clamp(-1.0, 1.0).to_le_bytes());
            }
            out
        }
    }
}

/// A sample as a 16-bit integer: `-1.0` is `-32767`, as `1.0` is `32767`,
/// so the scale is symmetric; out of range, it clips.
fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// Band-limited interpolation of interleaved samples from one rate to
/// another, streaming.
struct Resampler {
    channels: usize,
    /// Input samples per output sample.
    step: f64,
    /// Half the kernel's width, in input samples.
    half: usize,
    /// The kernel at `i / TABLE_STEPS` input samples from its center, for
    /// `i` in `0..=half * TABLE_STEPS` (and one more, for interpolation).
    table: Vec<f32>,
    /// The input still needed, interleaved; starts with `half` frames of
    /// silence so the first output has its past.
    history: Vec<f32>,
    /// Where the next output sample is, in input frames from the history's
    /// first.
    position: f64,
    /// One output frame, reused.
    out: Vec<f32>,
}

impl Resampler {
    fn new(in_rate: u32, out_rate: u32, channels: usize) -> Self {
        let step = f64::from(in_rate) / f64::from(out_rate);
        // The cutoff in cycles per input sample, relative to the input's
        // Nyquist frequency: the lower rate's band, less the roll-off.
        let cutoff = (1.0 / step).min(1.0) * ROLLOFF;
        let half = (ZERO_CROSSINGS / cutoff).ceil() as usize;
        let table = (0..=half * TABLE_STEPS + 1)
            .map(|i| kernel(i as f64 / TABLE_STEPS as f64, cutoff, half as f64) as f32)
            .collect();
        let history = vec![0.0; half * channels];
        Self {
            channels,
            step,
            half,
            table,
            history,
            // The input's first sample, after the silence.
            position: half as f64,
            out: vec![0.0; channels],
        }
    }

    /// The kernel `distance` input samples from its center.
    fn at(&self, distance: f64) -> f32 {
        let x = distance * TABLE_STEPS as f64;
        let i = x as usize;
        if i + 1 >= self.table.len() {
            return 0.0;
        }
        let t = (x - i as f64) as f32;
        self.table[i] + (self.table[i + 1] - self.table[i]) * t
    }

    /// Takes `input` and reports each output frame it makes.
    fn push(&mut self, input: &[f32], mut out: impl FnMut(&[f32])) {
        self.history.extend_from_slice(input);
        let frames = self.history.len() / self.channels;
        let half = self.half as isize;
        loop {
            let center = self.position.floor() as isize;
            // The kernel's last tap must be there.
            if center + half >= frames as isize {
                break;
            }
            self.out.fill(0.0);
            for i in (center + 1 - half)..=(center + half) {
                let weight = self.at((self.position - i as f64).abs());
                let base = i as usize * self.channels;
                for (c, acc) in self.out.iter_mut().enumerate() {
                    *acc += self.history[base + c] * weight;
                }
            }
            out(&self.out);
            self.position += self.step;
        }
        // What no later output needs any more.
        let keep_from = (self.position.floor() as isize + 1 - half).max(0) as usize;
        let drop = keep_from.min(frames);
        if drop > 0 {
            self.history.drain(..drop * self.channels);
            self.position -= drop as f64;
        }
    }
}

/// A windowed sinc low-pass at `cutoff` (relative to the input's Nyquist
/// frequency), `distance` input samples from its center, its window
/// (Blackman) `half` samples wide on each side. Its area is 1: the level
/// of what passes does not change.
fn kernel(distance: f64, cutoff: f64, half: f64) -> f64 {
    use std::f64::consts::PI;
    if distance >= half {
        return 0.0;
    }
    let x = cutoff * distance;
    let sinc = if x == 0.0 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    };
    let w = distance / half;
    let window = 0.42 + 0.5 * (PI * w).cos() + 0.08 * (2.0 * PI * w).cos();
    cutoff * sinc * window
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        sample_rate: u32,
        channels: u16,
        format: SampleFormat,
        frame_ms: u32,
    ) -> CaptureRequest {
        CaptureRequest {
            sample_rate,
            channels,
            format,
            frame_ms,
        }
    }

    /// The frames `converter` reports for `input` (interleaved floats).
    fn frames(converter: &mut Converter, input: &[f32]) -> Vec<(Vec<u8>, f32)> {
        let mut out = Vec::new();
        converter.push_f32(input, &mut |pcm, level| out.push((pcm, level)));
        out
    }

    fn i16s(pcm: &[u8]) -> Vec<i16> {
        pcm.as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }

    fn sine(rate: u32, hz: f64, amplitude: f64, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                (amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin())
                    as f32
            })
            .collect()
    }

    #[test]
    fn samples_encode_little_endian_and_clip() {
        assert_eq!(
            i16s(&encode(
                &[0.0, 1.0, -1.0, 0.5, 2.0, -3.0],
                SampleFormat::I16
            )),
            [0, 32767, -32767, 16384, 32767, -32767]
        );
        let pcm = encode(&[0.25, -2.0], SampleFormat::F32);
        assert_eq!(pcm.len(), 8);
        assert_eq!(f32::from_le_bytes(pcm[..4].try_into().unwrap()), 0.25);
        assert_eq!(f32::from_le_bytes(pcm[4..].try_into().unwrap()), -1.0);
    }

    #[test]
    fn the_level_is_the_root_mean_square() {
        assert_eq!(level(&[]), 0.0);
        assert_eq!(level(&[0.0; 160]), 0.0);
        assert!((level(&[0.5, -0.5, 0.5, -0.5]) - 0.5).abs() < 1e-6);
        assert!((level(&[1.0, -1.0]) - 1.0).abs() < 1e-6);
        // Out of range clips, as the encoded samples do.
        assert!((level(&[4.0, -4.0]) - 1.0).abs() < 1e-6);
        // A full-scale sine: 1/√2.
        let sine = sine(16_000, 440.0, 1.0, 16_000);
        assert!((level(&sine) - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
    }

    #[test]
    fn the_same_rate_cuts_exact_frames() {
        let mut converter = Converter::new(16_000, 1, &request(16_000, 1, SampleFormat::I16, 20));
        // 20 ms at 16 kHz: 320 samples, 640 bytes.
        assert!(frames(&mut converter, &[0.5; 319]).is_empty());
        let out = frames(&mut converter, &[0.5; 81]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0.len(), 640);
        assert!(i16s(&out[0].0).iter().all(|&s| s == 16384));
        assert!((out[0].1 - 0.5).abs() < 1e-6);
        // 80 samples left; a flush reports them as a shorter last frame.
        let mut tail = Vec::new();
        converter.flush(&mut |pcm, _| tail.push(pcm));
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].len(), 80 * 2);
        converter.flush(&mut |_, _| panic!("nothing is left"));
    }

    #[test]
    fn channels_mix_down_and_up() {
        // Stereo to mono: the mean.
        let mut mono = Converter::new(16_000, 2, &request(16_000, 1, SampleFormat::F32, 10));
        let stereo: Vec<f32> = (0..160).flat_map(|_| [0.5, -0.25]).collect();
        let out = frames(&mut mono, &stereo);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0.len(), 160 * 4);
        assert_eq!(f32::from_le_bytes(out[0].0[..4].try_into().unwrap()), 0.125);
        // Mono to stereo: the same sample in both.
        let mut stereo = Converter::new(16_000, 1, &request(16_000, 2, SampleFormat::I16, 10));
        let out = frames(&mut stereo, &[0.5; 160]);
        assert_eq!(out.len(), 1);
        assert_eq!(i16s(&out[0].0).len(), 320);
        assert!(i16s(&out[0].0).iter().all(|&s| s == 16384));
        // Four channels to stereo: the first two.
        let mut first_two = Converter::new(16_000, 4, &request(16_000, 2, SampleFormat::F32, 10));
        let quad: Vec<f32> = (0..160).flat_map(|_| [0.1, 0.2, 0.9, 0.9]).collect();
        let out = frames(&mut first_two, &quad);
        let pcm = &out[0].0;
        assert_eq!(f32::from_le_bytes(pcm[..4].try_into().unwrap()), 0.1);
        assert_eq!(f32::from_le_bytes(pcm[4..8].try_into().unwrap()), 0.2);
    }

    #[test]
    fn integer_input_scales_to_full_range() {
        let mut converter = Converter::new(16_000, 1, &request(16_000, 1, SampleFormat::I16, 10));
        let mut out = Vec::new();
        converter.push_i16(&[16384; 160], &mut |pcm, _| out.push(pcm));
        assert!(i16s(&out[0]).iter().all(|&s| (s - 16384).abs() <= 1));
    }

    /// 48 kHz to 16 kHz: a second in is a second out, a tone in the pass
    /// band keeps its level, one above the new Nyquist frequency is gone
    /// instead of folding into speech.
    #[test]
    fn downsampling_keeps_the_band_and_removes_what_would_alias() {
        let request = request(16_000, 1, SampleFormat::F32, 20);
        let decode = |frames: Vec<(Vec<u8>, f32)>| -> Vec<f32> {
            frames
                .iter()
                .flat_map(|(pcm, _)| {
                    pcm.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        // Fed in uneven chunks, as platforms deliver.
        let run = |hz: f64| {
            let mut converter = Converter::new(48_000, 1, &request);
            let input = sine(48_000, hz, 0.5, 48_000);
            let mut out = Vec::new();
            for chunk in input.chunks(997) {
                out.extend(frames(&mut converter, chunk));
            }
            assert!(
                out.iter().all(|(pcm, _)| pcm.len() == 320 * 4),
                "whole frames"
            );
            converter.flush(&mut |pcm, level| out.push((pcm, level)));
            decode(out)
        };
        let pass = run(1_000.0);
        // All but the end the kernel's last half has no input for yet.
        assert!((15_900..=16_000).contains(&pass.len()), "{}", pass.len());
        let steady = &pass[1_000..15_000];
        let rms = level(steady);
        assert!(
            (rms - 0.5 * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01,
            "{rms}"
        );
        // 12 kHz would alias to 4 kHz at 16 kHz.
        let stop = run(12_000.0);
        assert!(level(&stop[1_000..15_000]) < 0.005);
    }

    #[test]
    fn upsampling_keeps_the_tone() {
        let request = request(16_000, 1, SampleFormat::F32, 10);
        let mut converter = Converter::new(8_000, 1, &request);
        let input = sine(8_000, 500.0, 0.5, 8_000);
        let mut out = Vec::new();
        let mut collect = |pcm: Vec<u8>, _| {
            out.extend(
                pcm.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b)),
            )
        };
        converter.push_f32(&input, &mut collect);
        converter.flush(&mut collect);
        assert!((15_900..=16_000).contains(&out.len()), "{}", out.len());
        let rms = level(&out[1_000..15_000]);
        assert!(
            (rms - 0.5 * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01,
            "{rms}"
        );
        // 44.1 kHz to 16 kHz, a rate ratio that is no integer.
        let mut odd = Converter::new(44_100, 1, &request);
        let mut count = 0;
        let mut add = |pcm: Vec<u8>, _| count += pcm.len() / 4;
        for chunk in sine(44_100, 300.0, 0.5, 44_100).chunks(441) {
            odd.push_f32(chunk, &mut add);
        }
        odd.flush(&mut add);
        assert!((15_900..=16_000).contains(&count), "{count}");
    }

    #[test]
    fn the_kernel_passes_its_level_and_is_zero_outside() {
        for cutoff in [0.94, 0.94 / 3.0, 0.94 * 16.0 / 44.1] {
            let half = (ZERO_CROSSINGS / cutoff).ceil();
            let area: f64 = (-(half as i64)..=half as i64)
                .map(|i| kernel((i as f64).abs(), cutoff, half))
                .sum();
            assert!((area - 1.0).abs() < 0.01, "{cutoff}: {area}");
            assert_eq!(kernel(half, cutoff, half), 0.0);
        }
    }
}
