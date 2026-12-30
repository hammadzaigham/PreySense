// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Demand-driven audio analysis: pure-Rust radix-2 FFT `SpectrumAnalyzer`,
//! `BeatDetector`, deterministic `DemoAudio`, Windows `OutputMeter`, and
//! WASAPI loopback capture (`LoopbackSpectrum`).
//!
//! No threads, COM objects, or audio clients exist until a consumer actively
//! requests audio for a reactive lighting effect.

use std::f64::consts::PI;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use preysense_contracts::lifecycle::SubsystemLifecycleState;

/// Live analysis of system audio playback.
pub trait AudioSpectrum: Send {
    /// Writes levels `0..=1` for `destination.len()` log-spaced bands without allocating.
    fn copy_bands(&mut self, destination: &mut [f32]);

    /// Convenience allocating band reader matching the C# `GetBands`.
    fn get_bands(&mut self, count: usize) -> Vec<f32> {
        let mut bands = vec![0.0_f32; count];
        self.copy_bands(&mut bands);
        bands
    }

    /// Bass level `0..=1` from the most recent `copy_bands` call.
    fn bass(&self) -> f32;

    /// Overall level `0..=1` from the most recent `copy_bands` call.
    fn level(&self) -> f32;

    /// Absolute output volume `0..=1` from the most recent `copy_bands` call.
    fn volume(&self) -> f32;

    /// Advances synthetic audio sources (`DemoAudio`). Live sources ignore this.
    fn advance_time(&mut self, _delta_seconds: f64) {}
}

/// Spots beats in a level read once per frame (bass works best).
#[derive(Debug, Clone)]
pub struct BeatDetector {
    average: f64,
    since_beat: f64,
    armed: bool,
}

impl Default for BeatDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl BeatDetector {
    /// Shortest time between two beats (300 BPM).
    pub const MIN_GAP_SECONDS: f64 = 0.2;
    const AVERAGE_SECONDS: f64 = 1.0;
    const RISE: f64 = 0.1;
    const REARM: f64 = 0.03;
    const FLOOR: f64 = 0.2;

    pub const fn new() -> Self {
        Self {
            average: 0.0,
            since_beat: Self::MIN_GAP_SECONDS,
            armed: true,
        }
    }

    /// Feeds the newest level (`0..=1`) and elapsed seconds. Returns `true` on beat frames.
    pub fn update(&mut self, level: f64, delta_seconds: f64) -> bool {
        if !level.is_finite() || !delta_seconds.is_finite() || delta_seconds < 0.0 {
            return false;
        }
        self.since_beat += delta_seconds;

        let beat = self.armed
            && self.since_beat >= Self::MIN_GAP_SECONDS
            && level >= Self::FLOOR
            && level > self.average + Self::RISE;
        if beat {
            self.since_beat = 0.0;
            self.armed = false;
        } else if level < self.average + Self::REARM {
            self.armed = true;
        }

        self.average +=
            (level - self.average) * (1.0 - (-delta_seconds / Self::AVERAGE_SECONDS).exp());
        beat
    }

    pub fn reset(&mut self) {
        self.average = 0.0;
        self.since_beat = Self::MIN_GAP_SECONDS;
        self.armed = true;
    }
}

/// Synthetic 120 BPM music signal for gallery previews and deterministic unit tests.
#[derive(Debug, Clone)]
pub struct DemoAudio {
    pub time: f64,
    bass: f32,
    level: f32,
}

impl Default for DemoAudio {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoAudio {
    const BEAT_SECONDS: f64 = 0.5;

    pub const fn new() -> Self {
        Self {
            time: 0.0,
            bass: 0.0,
            level: 0.0,
        }
    }
}

impl AudioSpectrum for DemoAudio {
    fn copy_bands(&mut self, destination: &mut [f32]) {
        let beat = self.time / Self::BEAT_SECONDS;
        let since_kick = (beat - beat.floor()) * Self::BEAT_SECONDS;
        let kick = (-since_kick / 0.12).exp();
        let since_hat = ((beat + 0.5) - (beat + 0.5).floor()) * Self::BEAT_SECONDS;
        let hat = (-since_hat / 0.05).exp();
        let melody = 0.5 + 0.5 * (self.time * 1.3).sin();
        let len = destination.len();

        for (i, slot) in destination.iter_mut().enumerate() {
            let f = if len <= 1 {
                0.0
            } else {
                i as f64 / (len - 1) as f64
            };
            let low = kick * (-f * 6.0).exp();
            let mid_x = (f - 0.25 - 0.35 * melody) / 0.18;
            let mid = 0.45
                * (-(mid_x * mid_x)).exp()
                * (0.75 + 0.25 * (self.time * 7.0 + i as f64).sin());
            let high = hat * 0.6 * (f - 0.55).max(0.0) / 0.45;
            let floor = 0.06 + 0.04 * (self.time * 3.1 + i as f64 * 1.7).sin();
            *slot = (low + mid + high + floor).clamp(0.0, 1.0) as f32;
        }
        self.bass = (kick * 0.95 + 0.05).clamp(0.0, 1.0) as f32;
        self.level = (0.35 + 0.4 * kick + 0.15 * melody).clamp(0.0, 1.0) as f32;
    }

    fn bass(&self) -> f32 {
        self.bass
    }

    fn level(&self) -> f32 {
        self.level
    }

    fn volume(&self) -> f32 {
        self.level
    }

    fn advance_time(&mut self, delta_seconds: f64) {
        self.time += delta_seconds;
    }
}

/// Pure-Rust in-place iterative radix-2 Cooley-Tukey FFT.
///
/// `re.len()` must equal `im.len()` and be a power of two. Zero allocations.
pub fn fft_in_place(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert_eq!(n, im.len());
    debug_assert!(n.is_power_of_two());
    if n <= 1 || n != im.len() || !n.is_power_of_two() {
        return;
    }

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len / 2;
        let angle = -2.0 * PI / len as f64;
        let step_re = angle.cos();
        let step_im = angle.sin();
        let mut i = 0;
        while i < n {
            let mut w_re = 1.0_f64;
            let mut w_im = 0.0_f64;
            for k in 0..half {
                let even = i + k;
                let odd = even + half;
                let u_re = re[even];
                let u_im = im[even];
                let v_re = re[odd] * w_re - im[odd] * w_im;
                let v_im = re[odd] * w_im + im[odd] * w_re;
                re[even] = u_re + v_re;
                im[even] = u_im + v_im;
                re[odd] = u_re - v_re;
                im[odd] = u_im - v_im;
                let next_re = w_re * step_re - w_im * step_im;
                w_im = w_re * step_im + w_im * step_re;
                w_re = next_re;
            }
            i += len;
        }
        len <<= 1;
    }
}

/// Converts mono PCM samples into log-spaced normalized frequency bands with automatic gain.
pub struct SpectrumAnalyzer {
    sample_rate: u32,
    ring_state: Arc<Mutex<SampleRing>>,
    fft_re: Vec<f64>,
    fft_im: Vec<f64>,
    fft_volume: f32,
    window: Vec<f64>,
    smoothed: Vec<f32>,
    raw_buffer: Vec<f64>,
    peak: f64,
    bass_peak: f64,
    bass: f32,
    level: f32,
    volume: f32,
}

impl fmt::Debug for SpectrumAnalyzer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpectrumAnalyzer")
            .field("sample_rate", &self.sample_rate)
            .field("bass", &self.bass)
            .field("level", &self.level)
            .field("volume", &self.volume)
            .finish_non_exhaustive()
    }
}

struct SampleRing {
    samples: Vec<f32>,
    pos: usize,
    dirty: bool,
}

impl SampleRing {
    fn push_samples(&mut self, samples: &[f32]) {
        for &sample in samples {
            self.samples[self.pos] = if sample.is_finite() { sample } else { 0.0 };
            self.pos = (self.pos + 1) % SpectrumAnalyzer::FFT_SIZE;
        }
        self.dirty |= !samples.is_empty();
    }
}

impl SpectrumAnalyzer {
    pub const FFT_SIZE: usize = 2048;
    const MIN_HZ: f64 = 40.0;
    const MAX_HZ: f64 = 16_000.0;
    const BASS_MAX_HZ: f64 = 150.0;
    const BASS_FLOOR: f64 = 0.1;

    pub fn new(sample_rate: u32) -> Self {
        let mut window = vec![0.0_f64; Self::FFT_SIZE];
        let denom = (Self::FFT_SIZE - 1) as f64;
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 - 0.5 * (2.0 * PI * i as f64 / denom).cos();
        }
        Self {
            sample_rate: sample_rate.max(1),
            ring_state: Arc::new(Mutex::new(SampleRing {
                samples: vec![0.0; Self::FFT_SIZE],
                pos: 0,
                dirty: false,
            })),
            fft_re: vec![0.0; Self::FFT_SIZE],
            fft_im: vec![0.0; Self::FFT_SIZE],
            fft_volume: 0.0,
            window,
            smoothed: Vec::new(),
            raw_buffer: Vec::new(),
            peak: 1e-6,
            bass_peak: 1e-6,
            bass: 0.0,
            level: 0.0,
            volume: 0.0,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn ring_handle(&self) -> Arc<Mutex<SampleRing>> {
        Arc::clone(&self.ring_state)
    }

    fn replace_ring_and_rate(&mut self, sample_rate: u32, ring: Arc<Mutex<SampleRing>>) {
        self.sample_rate = sample_rate.max(1);
        self.ring_state = ring;
        if let Ok(mut r) = self.ring_state.lock() {
            r.samples.fill(0.0);
            r.pos = 0;
            r.dirty = true;
        }
        self.peak = 1e-6;
        self.bass_peak = 1e-6;
        self.bass = 0.0;
        self.level = 0.0;
        self.volume = 0.0;
    }

    pub fn bass(&self) -> f32 {
        self.bass
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Thread-safe sample ingestion from a capture thread.
    pub fn add(&self, samples: &[f32]) {
        if let Ok(mut ring) = self.ring_state.lock() {
            ring.push_samples(samples);
        }
    }

    /// Computes bands into `destination` without allocating in steady state.
    pub fn copy_bands(&mut self, destination: &mut [f32], silent: bool) {
        let count = destination.len();
        self.analyze(count, silent);
        destination.copy_from_slice(&self.smoothed[..count]);
    }

    /// Allocating convenience wrapper matching C# `GetBands`.
    pub fn get_bands(&mut self, count: usize, silent: bool) -> Vec<f32> {
        self.analyze(count, silent);
        self.smoothed[..count].to_vec()
    }

    // Multiple effects can consume the same PCM window with different band counts.
    // Share only the transform and RMS. Gain and smoothing advance on every read.
    fn refresh_fft(&mut self) {
        let mut mean_square = 0.0_f64;
        {
            let mut ring = self.ring_state.lock().unwrap_or_else(|e| e.into_inner());
            if !std::mem::take(&mut ring.dirty) {
                return;
            }
            for i in 0..Self::FFT_SIZE {
                let sample = ring.samples[(ring.pos + i) % Self::FFT_SIZE] as f64;
                mean_square += sample * sample;
                self.fft_re[i] = sample * self.window[i];
                self.fft_im[i] = 0.0;
            }
        }
        self.fft_volume = ((mean_square / Self::FFT_SIZE as f64).sqrt() * 2.0).clamp(0.0, 1.0) as f32;
        fft_in_place(&mut self.fft_re, &mut self.fft_im);
    }

    // The FFT of 2048 finite f32 samples fits comfortably when squared in f64.
    // Compare powers first, taking just one square root per band.
    fn peak_magnitude(re: &[f64], im: &[f64], first: usize, last: usize) -> f64 {
        let mut peak = 0.0_f64;
        for i in first..=last {
            peak = peak.max(re[i] * re[i] + im[i] * im[i]);
        }
        peak.sqrt()
    }

    fn analyze(&mut self, count: usize, silent: bool) {
        if self.smoothed.len() != count {
            self.smoothed.resize(count, 0.0);
        }
        if self.raw_buffer.len() < count {
            self.raw_buffer.resize(count, 0.0);
        }

        self.volume = if silent {
            0.0
        } else {
            self.refresh_fft();
            self.fft_volume
        };

        let raw = &mut self.raw_buffer[..count];
        raw.fill(0.0);
        let mut raw_bass = 0.0_f64;

        if !silent {
            let bin_hz = self.sample_rate as f64 / Self::FFT_SIZE as f64;
            let first_bass = ((Self::MIN_HZ / bin_hz) as usize).max(1);
            let last_bass =
                ((Self::BASS_MAX_HZ / bin_hz) as usize).clamp(1, Self::FFT_SIZE / 2 - 1);
            raw_bass = Self::peak_magnitude(&self.fft_re, &self.fft_im, first_bass, last_bass);

            let ratio = Self::MAX_HZ / Self::MIN_HZ;
            let count_f = count.max(1) as f64;
            let mut lo = Self::MIN_HZ;
            for (band, slot) in raw.iter_mut().enumerate() {
                let hi = Self::MIN_HZ * ratio.powf((band + 1) as f64 / count_f);
                let first = ((lo / bin_hz) as usize).max(1);
                let last = ((hi / bin_hz) as usize)
                    .max(first)
                    .min(Self::FFT_SIZE / 2 - 1);
                lo = hi;
                let max_mag = Self::peak_magnitude(&self.fft_re, &self.fft_im, first, last);
                *slot = max_mag * (1.0 + 1.5 * band as f64 / count_f);
            }
        }

        let loudest = raw.iter().copied().fold(0.0_f64, f64::max);
        self.peak = (self.peak * 0.997).max(loudest);

        let mut sum = 0.0_f64;
        for (&raw_band, smoothed) in raw.iter().zip(self.smoothed.iter_mut()).take(count) {
            let target = if self.peak < 1e-3 {
                0.0_f32
            } else {
                (raw_band / self.peak).clamp(0.0, 1.0).sqrt() as f32
            };
            let next = Self::follow(*smoothed, target);
            *smoothed = next;
            sum += next as f64;
        }
        self.level = if count > 0 {
            (sum / count as f64) as f32
        } else {
            0.0
        };

        self.bass_peak = (self.bass_peak * 0.997).max(raw_bass);
        let bass_gain = self.bass_peak.max(self.peak * Self::BASS_FLOOR);
        let bass_target = if bass_gain < 1e-3 {
            0.0_f32
        } else {
            (raw_bass / bass_gain).clamp(0.0, 1.0).sqrt() as f32
        };
        self.bass = Self::follow(self.bass, bass_target);
    }

    fn follow(current: f32, target: f32) -> f32 {
        if target > current {
            current * 0.3 + target * 0.7
        } else {
            current * 0.85 + target * 0.15
        }
    }
}

/// Shared silence state between the WASAPI capture thread and the spectrum reader.
struct CaptureShared {
    analyzer: Arc<Mutex<SpectrumAnalyzer>>,
    ring: Arc<Mutex<SampleRing>>,
    last_data: Mutex<Instant>,
    has_data: AtomicBool,
    running: AtomicBool,
    last_error: Mutex<Option<String>>,
    lifecycle: Mutex<SubsystemLifecycleState>,
}

/// Demand-driven Windows WASAPI loopback audio capture feeding a `SpectrumAnalyzer`.
///
/// Starting spawns a single lightweight capture thread (30 ms buffer); stopping or
/// dropping sets the stop flag, joins the thread, and releases every COM interface.
pub struct LoopbackSpectrum {
    shared: Arc<CaptureShared>,
    thread: Option<JoinHandle<()>>,
    cached_bass: f32,
    cached_level: f32,
    cached_volume: f32,
}

impl fmt::Debug for LoopbackSpectrum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopbackSpectrum")
            .field("state", &self.state())
            .field("bass", &self.cached_bass)
            .field("level", &self.cached_level)
            .finish_non_exhaustive()
    }
}

impl LoopbackSpectrum {
    const SILENCE_TIMEOUT: Duration = Duration::from_millis(200);

    /// Creates a stopped `LoopbackSpectrum` with zero threads or COM handles allocated.
    pub fn new_inactive() -> Self {
        let spectrum = SpectrumAnalyzer::new(48_000);
        let ring = spectrum.ring_handle();
        let analyzer = Arc::new(Mutex::new(spectrum));
        let stale = Instant::now()
            .checked_sub(Self::SILENCE_TIMEOUT * 2)
            .unwrap_or_else(Instant::now);
        Self {
            shared: Arc::new(CaptureShared {
                analyzer,
                ring,
                last_data: Mutex::new(stale),
                has_data: AtomicBool::new(false),
                running: AtomicBool::new(false),
                last_error: Mutex::new(None),
                lifecycle: Mutex::new(SubsystemLifecycleState::Uninitialized),
            }),
            thread: None,
            cached_bass: 0.0,
            cached_level: 0.0,
            cached_volume: 0.0,
        }
    }

    /// Starts WASAPI loopback capture on demand.
    pub fn start(&mut self) -> Result<(), String> {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return Ok(());
        }
        if let Some(dead) = self.thread.take() {
            let _ = dead.join();
        }
        *self
            .shared
            .lifecycle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Starting;
        *self
            .shared
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.shared.has_data.store(false, Ordering::Release);
        self.shared.running.store(true, Ordering::Release);

        let shared = Arc::clone(&self.shared);
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

        let handle = thread::Builder::new()
            .name("preysense-wasapi-loopback".into())
            .spawn(move || {
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_wasapi_loopback(&shared, &tx);
                }));
                if res.is_err() {
                    let msg = "WASAPI loopback thread panicked".to_owned();
                    *shared.last_error.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(msg.clone());
                    let _ = tx.send(Err(msg));
                }
                shared.running.store(false, Ordering::Release);
                *shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner()) =
                    SubsystemLifecycleState::Stopped;
            })
            .map_err(|e| {
                let msg = format!("Failed to spawn WASAPI loopback thread: {e}");
                self.shared.running.store(false, Ordering::Release);
                *self
                    .shared
                    .last_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(msg.clone());
                *self
                    .shared
                    .lifecycle
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Stopped;
                msg
            })?;

        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => {
                self.thread = Some(handle);
                Ok(())
            }
            Ok(Err(err)) => {
                self.shared.running.store(false, Ordering::Release);
                *self
                    .shared
                    .last_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(err.clone());
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let msg = "Timed out initializing WASAPI loopback capture".to_owned();
                self.shared.running.store(false, Ordering::Release);
                *self
                    .shared
                    .last_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(msg.clone());
                let _ = handle.join();
                Err(msg)
            }
        }
    }

    /// Stops capture and releases the thread and COM objects deterministically.
    pub fn stop(&mut self) {
        self.shared.running.store(false, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        *self
            .shared
            .lifecycle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Stopped;
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::Acquire)
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn state(&self) -> SubsystemLifecycleState {
        *self
            .shared
            .lifecycle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

impl AudioSpectrum for LoopbackSpectrum {
    fn copy_bands(&mut self, destination: &mut [f32]) {
        let silent = !self.shared.has_data.load(Ordering::Acquire)
            || self
                .shared
                .last_data
                .lock()
                .map(|t| t.elapsed() > Self::SILENCE_TIMEOUT)
                .unwrap_or(true);
        if let Ok(mut analyzer) = self.shared.analyzer.lock() {
            analyzer.copy_bands(destination, silent);
            self.cached_bass = analyzer.bass();
            self.cached_level = analyzer.level();
            self.cached_volume = analyzer.volume();
        }
    }

    fn bass(&self) -> f32 {
        self.cached_bass
    }

    fn level(&self) -> f32 {
        self.cached_level
    }

    fn volume(&self) -> f32 {
        self.cached_volume
    }
}

impl Drop for LoopbackSpectrum {
    fn drop(&mut self) {
        self.stop();
    }
}

const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
// KSDATAFORMAT_SUBTYPE_PCM = {00000001-0000-0010-8000-00aa00389b71}
const KSDATAFORMAT_SUBTYPE_PCM_U128: u128 = 0x0000_0001_0000_0010_8000_00aa_0038_9b71;
// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_U128: u128 = 0x0000_0003_0000_0010_8000_00aa_0038_9b71;

/// Validated WASAPI PCM/float mix format descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PcmFormat {
    pub(crate) sample_rate: u32,
    pub(crate) channels: usize,
    pub(crate) bits_per_sample: usize,
    pub(crate) frame_bytes: usize,
    pub(crate) is_float: bool,
}

pub(crate) fn decode_wave_format_spec(
    format_tag: u16,
    cb_size: u16,
    sub_format_u128: Option<u128>,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    block_align: u16,
) -> Result<PcmFormat, String> {
    if sample_rate == 0 || channels == 0 || block_align == 0 {
        return Err(format!(
            "Invalid WASAPI mix format (rate={sample_rate}, channels={channels}, block_align={block_align})"
        ));
    }
    let is_float = match format_tag {
        WAVE_FORMAT_IEEE_FLOAT => true,
        WAVE_FORMAT_PCM => false,
        WAVE_FORMAT_EXTENSIBLE => {
            if cb_size < 22 {
                return Err(format!(
                    "Invalid WAVEFORMATEXTENSIBLE cbSize ({cb_size} < 22)"
                ));
            }
            match sub_format_u128 {
                Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_U128) => true,
                Some(KSDATAFORMAT_SUBTYPE_PCM_U128) => false,
                _ => {
                    return Err("Unsupported WAVEFORMATEXTENSIBLE SubFormat".into());
                }
            }
        }
        other => {
            return Err(format!("Unsupported WASAPI mix format tag 0x{other:04X}"));
        }
    };
    let bits = usize::from(bits_per_sample);
    if is_float {
        if bits != 32 {
            return Err(format!("Unsupported IEEE float sample width: {bits}-bit"));
        }
    } else if !matches!(bits, 16 | 24 | 32) {
        return Err(format!("Unsupported PCM sample width: {bits}-bit"));
    }
    let ch = usize::from(channels);
    let expected_frame_bytes = (bits / 8).saturating_mul(ch);
    let frame_bytes = usize::from(block_align);
    if frame_bytes != expected_frame_bytes {
        return Err(format!(
            "WASAPI mix format block align mismatch (block_align={frame_bytes}, expected={expected_frame_bytes})"
        ));
    }
    Ok(PcmFormat {
        sample_rate,
        channels: ch,
        bits_per_sample: bits,
        frame_bytes,
        is_float,
    })
}

/// Converts interleaved PCM (32-bit float or 16/24/32-bit signed integer) into mono `f32`.
pub(crate) fn decode_pcm_to_mono(
    raw: &[u8],
    channels: usize,
    bits_per_sample: usize,
    is_float: bool,
    mono_scratch: &mut Vec<f32>,
) -> usize {
    if channels == 0 || !bits_per_sample.is_multiple_of(8) {
        return 0;
    }
    let bytes_per_sample = bits_per_sample / 8;
    let frame_bytes = bytes_per_sample.saturating_mul(channels);
    if frame_bytes == 0 || raw.is_empty() {
        return 0;
    }
    let frames = raw.len() / frame_bytes;
    if mono_scratch.len() < frames {
        mono_scratch.resize(frames, 0.0);
    }
    for (frame, out) in mono_scratch.iter_mut().take(frames).enumerate() {
        let mut sum = 0.0_f32;
        for ch in 0..channels {
            let at = frame * frame_bytes + ch * bytes_per_sample;
            let sample = if is_float && bits_per_sample == 32 {
                f32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]])
            } else if !is_float && bits_per_sample == 16 {
                i16::from_le_bytes([raw[at], raw[at + 1]]) as f32 / 32_768.0
            } else if !is_float && bits_per_sample == 24 {
                i32::from_le_bytes([0, raw[at], raw[at + 1], raw[at + 2]]) as f32 / 2_147_483_648.0
            } else if !is_float && bits_per_sample == 32 {
                i32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]) as f32
                    / 2_147_483_648.0
            } else {
                0.0
            };
            if sample.is_finite() {
                sum += sample;
            }
        }
        *out = sum / channels as f32;
    }
    frames
}

#[cfg(windows)]
fn run_wasapi_loopback(
    shared: &CaptureShared,
    ready: &std::sync::mpsc::SyncSender<Result<(), String>>,
) {
    use preysense_platform::windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
        IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
        WAVEFORMATEXTENSIBLE, eMultimedia, eRender,
    };
    use preysense_platform::windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use preysense_platform::windows_core::GUID;

    const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID::from_u128(KSDATAFORMAT_SUBTYPE_PCM_U128);
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
        GUID::from_u128(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_U128);

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Paired with successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    // SAFETY: Initialize COM on the dedicated WASAPI worker thread.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = ComGuard(hr.is_ok());

    let init = (|| -> Result<(IAudioClient, IAudioCaptureClient, PcmFormat), String> {
        // SAFETY: Standard COM activation of MMDeviceEnumerator.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| format!("MMDeviceEnumerator failed: {e}"))?;
        // SAFETY: Query default multimedia render endpoint for loopback.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .map_err(|e| format!("GetDefaultAudioEndpoint failed: {e}"))?;
        // SAFETY: Activate IAudioClient on the endpoint.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("IAudioClient Activate failed: {e}"))?;
        // SAFETY: Retrieve system mix format; freed via CoTaskMemFree below.
        let fmt_ptr: *mut WAVEFORMATEX =
            unsafe { client.GetMixFormat() }.map_err(|e| format!("GetMixFormat failed: {e}"))?;
        struct FormatGuard(*mut WAVEFORMATEX);
        impl Drop for FormatGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: Pointer returned by IAudioClient::GetMixFormat.
                    unsafe { CoTaskMemFree(Some(self.0.cast())) };
                }
            }
        }
        let _fmt_guard = FormatGuard(fmt_ptr);

        // SAFETY: fmt_ptr is non-null and initialized by GetMixFormat.
        let wfx = unsafe { fmt_ptr.read_unaligned() };
        let sub_format_u128 = if wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE && wfx.cbSize >= 22 {
            // SAFETY: cbSize >= 22 guarantees WAVEFORMATEXTENSIBLE layout; read_unaligned
            // avoids misaligned packed-field reads.
            let sub = unsafe {
                let ext_ptr = fmt_ptr as *const WAVEFORMATEXTENSIBLE;
                std::ptr::addr_of!((*ext_ptr).SubFormat).read_unaligned()
            };
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_U128)
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                Some(KSDATAFORMAT_SUBTYPE_PCM_U128)
            } else {
                Some(0)
            }
        } else {
            None
        };
        let pcm_format = decode_wave_format_spec(
            wfx.wFormatTag,
            wfx.cbSize,
            sub_format_u128,
            wfx.nSamplesPerSec,
            wfx.nChannels,
            wfx.wBitsPerSample,
            wfx.nBlockAlign,
        )?;

        // 100 ms shared-mode loopback buffer gives ample headroom over Windows' 15.6 ms
        // default timer resolution so polling never overflows and induces audio glitches.
        const BUFFER_100NS: i64 = 100 * 10_000;
        // SAFETY: Shared-mode loopback initialization with validated mix format.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                BUFFER_100NS,
                0,
                fmt_ptr,
                None,
            )
        }
        .map_err(|e| format!("IAudioClient::Initialize failed: {e}"))?;

        // SAFETY: Acquire capture service after Initialize succeeds.
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|e| format!("GetService<IAudioCaptureClient> failed: {e}"))?;

        // SAFETY: Start loopback stream.
        unsafe { client.Start() }.map_err(|e| format!("IAudioClient::Start failed: {e}"))?;

        Ok((client, capture, pcm_format))
    })();

    let (client, capture, pcm_format) = match init {
        Ok(tuple) => tuple,
        Err(err) => {
            *shared.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err.clone());
            let _ = ready.send(Err(err));
            return;
        }
    };

    if let Ok(mut analyzer) = shared.analyzer.lock()
        && analyzer.sample_rate() != pcm_format.sample_rate
    {
        analyzer.replace_ring_and_rate(pcm_format.sample_rate, Arc::clone(&shared.ring));
    }
    *shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Active;
    let _ = ready.send(Ok(()));

    let mut mono_scratch = Vec::with_capacity(2048);

    while shared.running.load(Ordering::Acquire) {
        let mut received_any = false;
        loop {
            // SAFETY: Query available packet length on active capture client.
            let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => {
                    *shared.last_error.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(format!("WASAPI GetNextPacketSize failed: {e}"));
                    shared.running.store(false, Ordering::Release);
                    break;
                }
            };
            if packet_frames == 0 {
                break;
            }
            let mut data_ptr = std::ptr::null_mut();
            let mut frames_to_read = 0u32;
            let mut flags = 0u32;
            // SAFETY: GetBuffer pairs with ReleaseBuffer below.
            if let Err(e) = unsafe {
                capture.GetBuffer(&mut data_ptr, &mut frames_to_read, &mut flags, None, None)
            } {
                *shared.last_error.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(format!("WASAPI GetBuffer failed: {e}"));
                shared.running.store(false, Ordering::Release);
                break;
            }
            let silent_flag = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
            // DATA_DISCONTINUITY indicates a gap *before* this packet; its audio samples remain valid.
            if frames_to_read > 0
                && !silent_flag
                && !data_ptr.is_null()
                && pcm_format.frame_bytes > 0
            {
                let byte_len = frames_to_read as usize * pcm_format.frame_bytes;
                // SAFETY: WASAPI guarantees data_ptr is valid for frames_to_read * frame_bytes until ReleaseBuffer.
                let slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                let count = decode_pcm_to_mono(
                    slice,
                    pcm_format.channels,
                    pcm_format.bits_per_sample,
                    pcm_format.is_float,
                    &mut mono_scratch,
                );
                if count > 0 {
                    // Lock only the tiny PCM ring (microseconds), never blocking behind the FFT.
                    if let Ok(mut ring) = shared.ring.lock() {
                        ring.push_samples(&mono_scratch[..count]);
                    }
                    received_any = true;
                }
            }
            // SAFETY: Always pair ReleaseBuffer with successful GetBuffer.
            let _ = unsafe { capture.ReleaseBuffer(frames_to_read) };
        }
        if received_any {
            if let Ok(mut last) = shared.last_data.lock() {
                *last = Instant::now();
            }
            shared.has_data.store(true, Ordering::Release);
        }
        thread::sleep(Duration::from_millis(15));
    }

    // SAFETY: Stop loopback stream before releasing client.
    let _ = unsafe { client.Stop() };
}

#[cfg(not(windows))]
fn run_wasapi_loopback(
    _shared: &CaptureShared,
    ready: &std::sync::mpsc::SyncSender<Result<(), String>>,
) {
    let _ = ready.send(Err("WASAPI loopback is Windows-only".into()));
}

/// Demand-driven peak level meter for Windows' default render endpoint (no audio capture).
///
/// Zero COM calls or endpoint handles are created until `peak()` is invoked, and all COM
/// interfaces are released deterministically by `release()` or `Drop` (before `CoUninitialize`).
pub struct OutputMeter {
    #[cfg(windows)]
    meter:
        Option<preysense_platform::windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation>,
    #[cfg(windows)]
    device: Option<preysense_platform::windows::Win32::Media::Audio::IMMDevice>,
    #[cfg(windows)]
    enumerator: Option<preysense_platform::windows::Win32::Media::Audio::IMMDeviceEnumerator>,
    #[cfg(windows)]
    com_initialized: bool,
    reads: u32,
}

impl fmt::Debug for OutputMeter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutputMeter")
            .field("reads", &self.reads)
            .finish_non_exhaustive()
    }
}

impl Default for OutputMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputMeter {
    const READS_PER_LOOKUP: u32 = 20;

    pub const fn new() -> Self {
        Self {
            #[cfg(windows)]
            meter: None,
            #[cfg(windows)]
            device: None,
            #[cfg(windows)]
            enumerator: None,
            #[cfg(windows)]
            com_initialized: false,
            reads: 0,
        }
    }

    /// Releases cached COM endpoint interfaces and uninitializes COM if this meter initialized it.
    pub fn release(&mut self) {
        #[cfg(windows)]
        {
            self.meter = None;
            self.device = None;
            self.enumerator = None;
            if self.com_initialized {
                self.com_initialized = false;
                // SAFETY: Paired with successful CoInitializeEx on this thread; all COM interfaces
                // owned by this meter were already dropped above.
                unsafe {
                    preysense_platform::windows::Win32::System::Com::CoUninitialize();
                }
            }
        }
        self.reads = 0;
    }

    /// Returns the loudest sample of the last ~10 ms in `0..=1`, or `0.0` if unavailable.
    ///
    /// Lazily initializes COM and queries `IAudioMeterInformation::GetPeakValue` on the default
    /// multimedia render endpoint. Re-resolves the default endpoint periodically so plugging or
    /// unplugging headphones takes effect automatically.
    #[cfg(windows)]
    pub fn peak(&mut self) -> f32 {
        use preysense_platform::windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
        use preysense_platform::windows::Win32::Media::Audio::{
            IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender,
        };
        use preysense_platform::windows::Win32::System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        };

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> f32 {
            if self.enumerator.is_none() {
                // SAFETY: Demand-driven COM initialization on the calling thread; RPC_E_CHANGED_MODE
                // returns Err so com_initialized stays false and we never over-uninitialize.
                let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                if hr.is_ok() {
                    self.com_initialized = true;
                }
                // SAFETY: Standard COM activation of MMDeviceEnumerator.
                let enumerator: IMMDeviceEnumerator =
                    match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                        Ok(e) => e,
                        Err(_) => return 0.0,
                    };
                self.enumerator = Some(enumerator);
            }

            let needs_lookup = self.device.is_none()
                || self.meter.is_none()
                || self.reads >= Self::READS_PER_LOOKUP;
            if needs_lookup {
                self.meter = None;
                self.device = None;
                let Some(enumerator) = self.enumerator.as_ref() else {
                    return 0.0;
                };
                // SAFETY: Query default multimedia render endpoint without opening any audio stream.
                let device =
                    match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) } {
                        Ok(d) => d,
                        Err(_) => return 0.0,
                    };
                // SAFETY: Activate passive peak meter interface on the render endpoint.
                let meter: IAudioMeterInformation =
                    match unsafe { device.Activate(CLSCTX_ALL, None) } {
                        Ok(m) => m,
                        Err(_) => return 0.0,
                    };
                self.device = Some(device);
                self.meter = Some(meter);
                self.reads = 0;
            } else {
                self.reads = self.reads.saturating_add(1);
            }

            let Some(meter) = self.meter.as_ref() else {
                return 0.0;
            };
            // SAFETY: Valid IAudioMeterInformation interface activated on the current render endpoint.
            match unsafe { meter.GetPeakValue() } {
                Ok(v) if v.is_finite() => v.clamp(0.0, 1.0),
                _ => {
                    self.meter = None;
                    self.device = None;
                    self.reads = 0;
                    0.0
                }
            }
        }));

        match result {
            Ok(peak) => peak,
            Err(_) => {
                self.meter = None;
                self.device = None;
                self.reads = 0;
                0.0
            }
        }
    }

    #[cfg(not(windows))]
    pub fn peak(&mut self) -> f32 {
        0.0
    }
}

impl Drop for OutputMeter {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_format_spec_validates_pcm_float_and_extensible() {
        let f32_fmt =
            decode_wave_format_spec(WAVE_FORMAT_IEEE_FLOAT, 0, None, 48_000, 2, 32, 8).unwrap();
        assert!(f32_fmt.is_float);
        assert_eq!(f32_fmt.frame_bytes, 8);

        let ext_f32 = decode_wave_format_spec(
            WAVE_FORMAT_EXTENSIBLE,
            22,
            Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_U128),
            48_000,
            2,
            32,
            8,
        )
        .unwrap();
        assert!(ext_f32.is_float);

        let ext_pcm24 = decode_wave_format_spec(
            WAVE_FORMAT_EXTENSIBLE,
            22,
            Some(KSDATAFORMAT_SUBTYPE_PCM_U128),
            48_000,
            2,
            24,
            6,
        )
        .unwrap();
        assert!(!ext_pcm24.is_float);
        assert_eq!(ext_pcm24.bits_per_sample, 24);
        assert_eq!(ext_pcm24.frame_bytes, 6);

        let pcm16 = decode_wave_format_spec(WAVE_FORMAT_PCM, 0, None, 44_100, 2, 16, 4).unwrap();
        assert!(!pcm16.is_float);

        assert!(
            decode_wave_format_spec(WAVE_FORMAT_EXTENSIBLE, 10, None, 48_000, 2, 32, 8).is_err()
        );
        assert!(
            decode_wave_format_spec(WAVE_FORMAT_EXTENSIBLE, 22, Some(0x99), 48_000, 2, 32, 8)
                .is_err()
        );
        assert!(decode_wave_format_spec(WAVE_FORMAT_IEEE_FLOAT, 0, None, 0, 2, 32, 8).is_err());
        assert!(decode_wave_format_spec(WAVE_FORMAT_PCM, 0, None, 48_000, 2, 16, 8).is_err());
        assert!(decode_wave_format_spec(0x0055, 0, None, 48_000, 2, 16, 4).is_err());
    }

    #[test]
    fn decode_pcm_to_mono_handles_float_16_24_32_and_sanitizes_nan() {
        let mut mono = Vec::new();

        // Stereo f32 with NaN on right channel -> only finite left contributes / 2.
        let mut f32_bytes = Vec::new();
        f32_bytes.extend_from_slice(&0.5_f32.to_le_bytes());
        f32_bytes.extend_from_slice(&(-0.5_f32).to_le_bytes());
        f32_bytes.extend_from_slice(&0.8_f32.to_le_bytes());
        f32_bytes.extend_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(decode_pcm_to_mono(&f32_bytes, 2, 32, true, &mut mono), 2);
        assert!(mono[0].abs() < 1e-6);
        assert!((mono[1] - 0.4).abs() < 1e-6);

        // Stereo 16-bit PCM.
        let mut i16_bytes = Vec::new();
        i16_bytes.extend_from_slice(&16_384_i16.to_le_bytes());
        i16_bytes.extend_from_slice(&16_384_i16.to_le_bytes());
        assert_eq!(decode_pcm_to_mono(&i16_bytes, 2, 16, false, &mut mono), 1);
        assert!((mono[0] - 0.5).abs() < 1e-4);

        // Stereo 24-bit packed signed LE PCM (+0.5, -0.5).
        let pos24: i32 = 4_194_304;
        let neg24: i32 = -4_194_304;
        let mut i24_bytes = Vec::new();
        i24_bytes.extend_from_slice(&pos24.to_le_bytes()[..3]);
        i24_bytes.extend_from_slice(&pos24.to_le_bytes()[..3]);
        i24_bytes.extend_from_slice(&neg24.to_le_bytes()[..3]);
        i24_bytes.extend_from_slice(&neg24.to_le_bytes()[..3]);
        assert_eq!(decode_pcm_to_mono(&i24_bytes, 2, 24, false, &mut mono), 2);
        assert!((mono[0] - 0.5).abs() < 1e-4);
        assert!((mono[1] + 0.5).abs() < 1e-4);

        // Stereo 32-bit signed LE PCM.
        let mut i32_bytes = Vec::new();
        i32_bytes.extend_from_slice(&(1_073_741_824_i32).to_le_bytes());
        i32_bytes.extend_from_slice(&(1_073_741_824_i32).to_le_bytes());
        assert_eq!(decode_pcm_to_mono(&i32_bytes, 2, 32, false, &mut mono), 1);
        assert!((mono[0] - 0.5).abs() < 1e-4);

        assert_eq!(decode_pcm_to_mono(&[], 2, 32, true, &mut mono), 0);
        assert_eq!(decode_pcm_to_mono(&f32_bytes, 0, 32, true, &mut mono), 0);
    }

    #[test]
    fn band_peaks_match_per_bin_magnitudes_for_pcm_extremes() {
        let limit = f32::MAX as f64 * SpectrumAnalyzer::FFT_SIZE as f64;
        let re = [0.0, -3.0, 1.0, -limit];
        let im = [0.0, 4.0, -8.0, limit];
        for first in 0..=re.len() {
            for last in 0..re.len() {
                let expected = (first..=last)
                    .map(|i| re[i].hypot(im[i]))
                    .fold(0.0_f64, f64::max);
                let peak = SpectrumAnalyzer::peak_magnitude(&re, &im, first, last);
                assert!((peak - expected).abs() <= expected * f64::EPSILON);
            }
        }
    }

    #[test]
    fn spectrum_reuses_transform_until_new_samples_and_still_smooths_each_read() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let mut samples = [0.0; SpectrumAnalyzer::FFT_SIZE];
        samples[SpectrumAnalyzer::FFT_SIZE / 2] = 1.0;
        analyzer.add(&samples);
        let first = analyzer.get_bands(8, false);
        let volume = analyzer.volume();
        assert!(volume > 0.0);
        // DC is outside the analyzed bands. A fresh transform would overwrite this sentinel.
        analyzer.fft_re[0] = -42.0;
        let second = analyzer.get_bands(8, false);
        assert!(second[0] > first[0]);
        analyzer.get_bands(16, true);
        assert_eq!(analyzer.volume(), 0.0);
        analyzer.get_bands(16, false);
        assert_eq!(analyzer.volume(), volume);
        assert_eq!(analyzer.fft_re[0], -42.0);
        analyzer.add(&[0.0; SpectrumAnalyzer::FFT_SIZE]);
        analyzer.get_bands(16, false);
        assert_eq!(analyzer.fft_re[0], 0.0);
        assert_eq!(analyzer.volume(), 0.0);
    }

    #[test]
    fn loopback_spectrum_decodes_bands_and_enforces_silence_timeout() {
        let mut loopback = LoopbackSpectrum::new_inactive();
        let mut bands = [0.0_f32; 16];

        // Before any packet arrives, output remains silent.
        loopback.copy_bands(&mut bands);
        assert_eq!(loopback.volume(), 0.0);
        assert!(bands.iter().all(|&b| b == 0.0));

        // Feed a decoded 100 Hz stereo float sine wave.
        let sample_rate = 48_000u32;
        let mut raw = Vec::with_capacity(SpectrumAnalyzer::FFT_SIZE * 8);
        for i in 0..SpectrumAnalyzer::FFT_SIZE {
            let s = (2.0 * PI * 100.0 * i as f64 / sample_rate as f64).sin() as f32 * 0.8;
            raw.extend_from_slice(&s.to_le_bytes());
            raw.extend_from_slice(&s.to_le_bytes());
        }
        let mut mono = Vec::new();
        let count = decode_pcm_to_mono(&raw, 2, 32, true, &mut mono);
        assert_eq!(count, SpectrumAnalyzer::FFT_SIZE);
        loopback.shared.analyzer.lock().unwrap().add(&mono[..count]);
        *loopback.shared.last_data.lock().unwrap() = Instant::now();
        loopback.shared.has_data.store(true, Ordering::Release);

        for _ in 0..6 {
            loopback.copy_bands(&mut bands);
        }
        assert!(loopback.volume() > 0.5);
        assert!(loopback.bass() > 0.5);
        assert!(loopback.level() > 0.0);
        assert!(bands[0..4].iter().sum::<f32>() > bands[12..16].iter().sum::<f32>());

        // Match get_bands output shape and finiteness.
        let vec_bands = loopback.get_bands(16);
        assert_eq!(vec_bands.len(), 16);
        assert!(
            vec_bands
                .iter()
                .all(|b| b.is_finite() && (0.0..=1.0).contains(b))
        );

        // Age last_data past SILENCE_TIMEOUT -> volume drops to zero and bands decay.
        let prev_bass = loopback.bass();
        *loopback.shared.last_data.lock().unwrap() =
            Instant::now() - (LoopbackSpectrum::SILENCE_TIMEOUT + Duration::from_millis(50));
        loopback.copy_bands(&mut bands);
        assert_eq!(loopback.volume(), 0.0);
        assert!(loopback.bass() < prev_bass);

        // Feed 4 kHz stereo 24-bit PCM -> high bands dominate low bands.
        let mut fresh = LoopbackSpectrum::new_inactive();
        let mut raw24 = Vec::with_capacity(SpectrumAnalyzer::FFT_SIZE * 6);
        for i in 0..SpectrumAnalyzer::FFT_SIZE {
            let v = ((2.0 * PI * 4_000.0 * i as f64 / sample_rate as f64).sin() * 6_000_000.0)
                .round() as i32;
            raw24.extend_from_slice(&v.to_le_bytes()[..3]);
            raw24.extend_from_slice(&v.to_le_bytes()[..3]);
        }
        let n24 = decode_pcm_to_mono(&raw24, 2, 24, false, &mut mono);
        assert_eq!(n24, SpectrumAnalyzer::FFT_SIZE);
        fresh.shared.analyzer.lock().unwrap().add(&mono[..n24]);
        *fresh.shared.last_data.lock().unwrap() = Instant::now();
        fresh.shared.has_data.store(true, Ordering::Release);
        for _ in 0..6 {
            fresh.copy_bands(&mut bands);
        }
        assert!(bands[10..16].iter().sum::<f32>() > bands[0..4].iter().sum::<f32>());
        assert!(fresh.bass() < 0.25);
    }
}
