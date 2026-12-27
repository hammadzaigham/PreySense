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
    ring_state: Mutex<SampleRing>,
    fft_re: Vec<f64>,
    fft_im: Vec<f64>,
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
            ring_state: Mutex::new(SampleRing {
                samples: vec![0.0; Self::FFT_SIZE],
                pos: 0,
            }),
            fft_re: vec![0.0; Self::FFT_SIZE],
            fft_im: vec![0.0; Self::FFT_SIZE],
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
            let len = Self::FFT_SIZE;
            for &s in samples {
                let p = ring.pos;
                ring.samples[p] = if s.is_finite() { s } else { 0.0 };
                ring.pos = (p + 1) % len;
            }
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

    fn analyze(&mut self, count: usize, silent: bool) {
        if self.smoothed.len() != count {
            self.smoothed.resize(count, 0.0);
        }
        if self.raw_buffer.len() < count {
            self.raw_buffer.resize(count, 0.0);
        }

        let mut mean_square = 0.0_f64;
        if let Ok(ring) = self.ring_state.lock() {
            for i in 0..Self::FFT_SIZE {
                let sample = ring.samples[(ring.pos + i) % Self::FFT_SIZE] as f64;
                mean_square += sample * sample;
                self.fft_re[i] = sample * self.window[i];
                self.fft_im[i] = 0.0;
            }
        }

        self.volume = if silent {
            0.0
        } else {
            ((mean_square / Self::FFT_SIZE as f64).sqrt() * 2.0).clamp(0.0, 1.0) as f32
        };

        let raw = &mut self.raw_buffer[..count];
        raw.fill(0.0);
        let mut raw_bass = 0.0_f64;

        if !silent {
            fft_in_place(&mut self.fft_re, &mut self.fft_im);
            let bin_hz = self.sample_rate as f64 / Self::FFT_SIZE as f64;
            let first_bass = ((Self::MIN_HZ / bin_hz) as usize).max(1);
            let last_bass =
                ((Self::BASS_MAX_HZ / bin_hz) as usize).clamp(1, Self::FFT_SIZE / 2 - 1);
            for bin in first_bass..=last_bass {
                let mag = self.fft_re[bin].hypot(self.fft_im[bin]);
                if mag > raw_bass {
                    raw_bass = mag;
                }
            }

            let ratio = Self::MAX_HZ / Self::MIN_HZ;
            let count_f = count.max(1) as f64;
            for (band, slot) in raw.iter_mut().enumerate() {
                let lo = Self::MIN_HZ * ratio.powf(band as f64 / count_f);
                let hi = Self::MIN_HZ * ratio.powf((band + 1) as f64 / count_f);
                let first = ((lo / bin_hz) as usize).max(1);
                let last = ((hi / bin_hz) as usize)
                    .max(first)
                    .min(Self::FFT_SIZE / 2 - 1);
                let mut max_mag = 0.0_f64;
                for bin in first..=last {
                    let mag = self.fft_re[bin].hypot(self.fft_im[bin]);
                    if mag > max_mag {
                        max_mag = mag;
                    }
                }
                *slot = max_mag * (1.0 + 1.5 * band as f64 / count_f);
            }
        }

        let loudest = raw.iter().copied().fold(0.0_f64, f64::max);
        self.peak = (self.peak * 0.997).max(loudest);

        let mut sum = 0.0_f64;
        for (&raw_band, smoothed) in raw.iter().zip(self.smoothed.iter_mut()).take(count) {
            let target = if self.peak < 1e-4 {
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
        let bass_target = if bass_gain < 1e-4 {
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
    last_data: Mutex<Instant>,
    running: AtomicBool,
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
        let analyzer = Arc::new(Mutex::new(SpectrumAnalyzer::new(48_000)));
        Self {
            shared: Arc::new(CaptureShared {
                analyzer,
                last_data: Mutex::new(Instant::now() - Self::SILENCE_TIMEOUT * 2),
                running: AtomicBool::new(false),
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
        if self.thread.is_some() {
            return Ok(());
        }
        *self
            .shared
            .lifecycle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Starting;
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
                    let _ = tx.send(Err("WASAPI loopback thread panicked".into()));
                }
                shared.running.store(false, Ordering::Release);
                *shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner()) =
                    SubsystemLifecycleState::Stopped;
            })
            .map_err(|e| {
                self.shared.running.store(false, Ordering::Release);
                *self
                    .shared
                    .lifecycle
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Stopped;
                format!("Failed to spawn WASAPI loopback thread: {e}")
            })?;

        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => {
                self.thread = Some(handle);
                Ok(())
            }
            Ok(Err(err)) => {
                self.shared.running.store(false, Ordering::Release);
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                self.shared.running.store(false, Ordering::Release);
                let _ = handle.join();
                Err("Timed out initializing WASAPI loopback capture".into())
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
        let silent = self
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

/// Converts interleaved PCM (32-bit float or 16-bit signed integer) into mono `f32`.
pub(crate) fn decode_pcm_to_mono(
    raw: &[u8],
    channels: usize,
    bits_per_sample: usize,
    is_float: bool,
    mono_scratch: &mut Vec<f32>,
) -> usize {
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
            } else if !is_float && bits_per_sample == 32 {
                i32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]) as f32
                    / 2_147_483_648.0
            } else {
                0.0
            };
            sum += sample;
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
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    use preysense_platform::windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use preysense_platform::windows_core::GUID;

    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
        GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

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

    let init =
        (|| -> Result<(IAudioClient, IAudioCaptureClient, u32, usize, usize, bool), String> {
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
            let fmt_ptr: *mut WAVEFORMATEX = unsafe { client.GetMixFormat() }
                .map_err(|e| format!("GetMixFormat failed: {e}"))?;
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
            let wfx = unsafe { *fmt_ptr };
            let sample_rate = wfx.nSamplesPerSec;
            let channels = wfx.nChannels as usize;
            let bits = wfx.wBitsPerSample as usize;
            let is_float = if wfx.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
                true
            } else if wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE && wfx.cbSize as usize >= 22 {
                // SAFETY: cbSize >= 22 guarantees WAVEFORMATEXTENSIBLE layout.
                let ext = unsafe { *(fmt_ptr as *const WAVEFORMATEXTENSIBLE) };
                // SAFETY: Reading packed/unaligned SubFormat GUID from WAVEFORMATEXTENSIBLE.
                let sub = unsafe { std::ptr::addr_of!(ext.SubFormat).read_unaligned() };
                sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            } else {
                false
            };

            // 30 ms buffer duration in 100-ns units (~33–50 updates/sec).
            const BUFFER_100NS: i64 = 30 * 10_000;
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

            Ok((client, capture, sample_rate, channels, bits, is_float))
        })();

    let (client, capture, sample_rate, channels, bits, is_float) = match init {
        Ok(tuple) => tuple,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };

    if let Ok(mut analyzer) = shared.analyzer.lock()
        && analyzer.sample_rate() != sample_rate
    {
        *analyzer = SpectrumAnalyzer::new(sample_rate);
    }
    *shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner()) = SubsystemLifecycleState::Active;
    let _ = ready.send(Ok(()));

    let frame_bytes = (bits / 8).saturating_mul(channels);
    let mut mono_scratch = Vec::with_capacity(2048);

    while shared.running.load(Ordering::Acquire) {
        let mut received_any = false;
        loop {
            // SAFETY: Query available packet length on active capture client.
            let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(_) => {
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
            if unsafe {
                capture.GetBuffer(&mut data_ptr, &mut frames_to_read, &mut flags, None, None)
            }
            .is_err()
            {
                shared.running.store(false, Ordering::Release);
                break;
            }
            let silent_flag = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
            if frames_to_read > 0 && !silent_flag && !data_ptr.is_null() && frame_bytes > 0 {
                let byte_len = frames_to_read as usize * frame_bytes;
                // SAFETY: WASAPI guarantees data_ptr is valid for frames_to_read * frame_bytes until ReleaseBuffer.
                let slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                let count = decode_pcm_to_mono(slice, channels, bits, is_float, &mut mono_scratch);
                if count > 0 {
                    if let Ok(analyzer) = shared.analyzer.lock() {
                        analyzer.add(&mono_scratch[..count]);
                    }
                    received_any = true;
                }
            }
            // SAFETY: Always pair ReleaseBuffer with successful GetBuffer.
            let _ = unsafe { capture.ReleaseBuffer(frames_to_read) };
        }
        if received_any && let Ok(mut last) = shared.last_data.lock() {
            *last = Instant::now();
        }
        thread::sleep(Duration::from_millis(10));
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
