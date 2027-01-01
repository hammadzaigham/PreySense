use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::PI;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use preysense_contracts::lifecycle::SubsystemLifecycleState;
use preysense_contracts::lighting::{LightingRgb, LightingSinkKind, LightingSinkSyncMode};
use preysense_lighting::audio::{
    AudioSpectrum, BeatDetector, DemoAudio, LoopbackSpectrum, OutputMeter, SpectrumAnalyzer,
    fft_in_place,
};
use preysense_lighting::doc_bridge::{
    LightingLibrary, animation_from_doc, animation_to_doc, import_animation_json_to_store,
    profile_from_doc, profile_to_doc, save_animation_to_store,
};
use preysense_lighting::effects::{
    AnimationFrame, BuiltInEffect, EffectCategory, EffectContext, EffectRegistry, EffectSettings,
    Frame, LedCurve, PaintedEffect, rgb_format_hex, rgb_from_hsv, rgb_parse_hex, rgb_to_hsv,
};
use preysense_lighting::engine::{
    EC_WMI_MAX_FPS, ENE_MAX_FPS, EngineSinkConfig, FrameProjection, HID_BAR_LOGO_MAX_FPS,
    KeyPressSource, USB_PER_KEY_MAX_FPS, UnifiedLightingEngine,
};
use preysense_lighting::layouts::{
    BrightnessSteps, FRAME_CELL_COUNT, FourZoneLayout, KeyGeometry, KeyMap, LaptopLayout,
    OemKeyBridge, PhysicalLayout, ThreeZoneLayout, ZoneLayout,
};
use preysense_lighting::profiles::{
    AnimationTimeline, CustomSwatches, EffectCaptureRecorder, FavoriteEffects, LightBarMode,
    LightBarRequest, LightingProfile, clean_name, is_valid_slug, safe_json_filename,
    slug_from_link, unique_name,
};
use preysense_lighting::screen_mirror::{
    DisplayRotation, ScreenCapture, ScreenGrid, build_compute_shader_hlsl, rotation_uv,
    scrgb_to_srgb,
};
use preysense_lighting::transports::{
    AcerEcLightingCapabilities, AcerEcLightingProtocol, AcerHidLightingCapabilities,
    AcerHidLightingProtocol, AcerLightingPipeProtocol, DarfonCoverLogoProtocol,
    EnekCollectionCandidate, EnekRgbProtocol, LightingDeviceInfo, LightingEditorKind,
    LightingLedInfo, LightingModeInfo, ModeKeyLighting, NamedRecordingSink, OemUsbKeyboardFamily,
    OemUsbLightingProtocol, RecordedSinkCall, build_ec_modes, transport_gate,
};

struct FakeScreenCapture {
    next_fresh: bool,
    fill_color: u32,
    fail_with: Option<String>,
    calls: Arc<AtomicUsize>,
}

impl ScreenCapture for FakeScreenCapture {
    fn try_sample(&mut self, pixels: &mut [u32]) -> Result<bool, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some(err) = &self.fail_with {
            return Err(err.clone());
        }
        if self.next_fresh {
            pixels.fill(self.fill_color);
        }
        Ok(self.next_fresh)
    }
}

struct FakeKeyPressSource {
    queued: Vec<usize>,
}

impl KeyPressSource for FakeKeyPressSource {
    fn drain_presses(&mut self, out: &mut Vec<usize>) {
        out.append(&mut self.queued);
    }
}

// ── 1. Frame, Color Math, LedCurve, Layouts & Projection ─────────────────────

#[test]
fn frame_and_color_helpers_work() {
    let mut frame = Frame::new();
    assert_eq!(frame.cells().len(), FRAME_CELL_COUNT);
    assert_eq!(frame.get(0), LightingRgb::BLACK);
    assert_eq!(frame.get(FRAME_CELL_COUNT + 5), LightingRgb::BLACK);

    let teal = LightingRgb::new(0x00, 0xAE, 0xC7);
    frame.set(42, teal);
    assert_eq!(frame.get(42), teal);
    assert_eq!(rgb_parse_hex("#00aec7"), Some(teal));
    assert_eq!(rgb_parse_hex("00AEC7"), Some(teal));
    assert_eq!(rgb_parse_hex("not-hex"), None);
    assert_eq!(rgb_format_hex(teal), "00AEC7");

    for deg in [0.0, 60.0, 120.0, 180.0, 240.0, 300.0] {
        let rgb = rgb_from_hsv(deg, 1.0, 1.0);
        let (h, s, v) = rgb_to_hsv(rgb);
        assert!((h - deg).abs() < 1.5, "deg={deg} got h={h}");
        assert!((s - 1.0).abs() < 0.01);
        assert!((v - 1.0).abs() < 0.01);
    }
}

#[test]
fn led_curve_gamma_is_monotonic_and_matches_floored_2_2() {
    assert_eq!(LedCurve::apply_byte(0), 0);
    assert_eq!(LedCurve::apply_byte(255), 255);
    assert!(LedCurve::apply_byte(20) <= 1);
    assert!(LedCurve::apply_byte(21) >= 1);
    let mid = LedCurve::apply_byte(128);
    assert!((55..=57).contains(&mid), "mid={mid}");

    let mut prev = 0u8;
    for i in 0..=255u8 {
        let cur = LedCurve::apply_byte(i);
        assert!(cur >= prev, "non-monotonic at {i}: {cur} < {prev}");
        prev = cur;
    }
}

#[test]
fn keymap_physical_layout_zones_and_projection() {
    let mut projected = [LightingRgb::PREDATOR_TEAL; 5];
    OemKeyBridge::map_frame_to_oem_buffer(
        &[LightingRgb::PREDATOR_TEAL],
        &[0, -1, 128],
        &mut projected,
    );
    assert_eq!(projected[0], LightingRgb::PREDATOR_TEAL);
    assert_eq!(projected[1..], [LightingRgb::BLACK; 4]);
    assert!(KeyMap::KEYS.len() >= 100);
    assert_eq!(KeyMap::find("Esc").unwrap().cell, 5);
    assert_eq!(KeyMap::find("space").unwrap().cell, 24);
    assert_eq!(KeyMap::find("WASD"), None);
    assert!(!KeyGeometry::cells().is_empty());
    assert!(PhysicalLayout::width() > 1000.0);
    assert!(PhysicalLayout::height() > 300.0);
    assert_eq!(BrightnessSteps::LEVELS, &[0, 12, 25, 37, 50]);

    // Check 3-zone and 4-zone coverage for real keys.
    let mut frame = Frame::new();
    let red = LightingRgb::new(255, 0, 0);
    let green = LightingRgb::new(0, 255, 0);
    let blue = LightingRgb::new(0, 0, 255);
    let white = LightingRgb::new(255, 255, 255);

    let z3 = [red, green, blue];
    ThreeZoneLayout::spread(&z3, frame.cells_mut());
    let mut out3 = [LightingRgb::BLACK; 3];
    ThreeZoneLayout::average_into(frame.cells(), &mut out3);
    assert_eq!(out3, z3);

    let z4 = [red, green, blue, white];
    FourZoneLayout::spread(&z4, frame.cells_mut());
    let mut out4 = [LightingRgb::BLACK; 4];
    FourZoneLayout::average_into(frame.cells(), &mut out4);
    assert_eq!(out4, z4);

    // Generalized ZoneLayout handles 1..=16 without panic.
    for count in [1usize, 2, 3, 4, 6, 8, 12, 16] {
        let input: Vec<LightingRgb> = (0..count)
            .map(|i| LightingRgb::new((i * 15) as u8, 120, (255 - i * 10) as u8))
            .collect();
        ZoneLayout::spread(&input, frame.cells_mut(), count);
        let averaged = ZoneLayout::average(frame.cells(), count);
        assert_eq!(averaged.len(), count);
    }

    // FrameProjection modes.
    let mut per_key = [LightingRgb::BLACK; FRAME_CELL_COUNT];
    frame.fill(LightingRgb::new(10, 20, 30));
    FrameProjection::project_to_leds(
        frame.cells(),
        LightingSinkKind::PerKeyKeyboard,
        &mut per_key,
    );
    assert_eq!(per_key[0], LightingRgb::new(10, 20, 30));

    let mut bar = [LightingRgb::BLACK; 4];
    FrameProjection::project_to_leds(frame.cells(), LightingSinkKind::LightBar, &mut bar);
    assert!(bar.iter().all(|&c| c == LightingRgb::new(10, 20, 30)));

    let mut logo = [LightingRgb::BLACK; 1];
    FrameProjection::project_to_leds(frame.cells(), LightingSinkKind::CoverLogo, &mut logo);
    assert_eq!(logo[0], LightingRgb::new(10, 20, 30));

    // OemKeyBridge alias mapping.
    assert_eq!(
        OemKeyBridge::to_keymap_label(Some("Left Control")),
        Some("Ctrl")
    );
    assert_eq!(
        OemKeyBridge::to_keymap_label(Some("PredatorSense")),
        Some("Predator")
    );
    assert_eq!(
        OemKeyBridge::to_keymap_label(Some("Number Pad Enter")),
        Some("NumEnt")
    );
    assert_eq!(OemKeyBridge::cell_for_oem_key_name(Some("Escape"), 99), 5);
    assert_eq!(
        OemKeyBridge::cell_for_oem_key_name(Some("UnknownKey"), 200),
        -1
    );
}

// ── 2. Effect Registry & Complete Render Sweeps ──────────────────────────────

#[test]
fn all_registered_effects_have_unique_ids_valid_categories_and_render_cleanly() {
    let valid_cats: HashSet<&str> = EffectCategory::ORDER.iter().copied().collect();
    let per_key = EffectRegistry::per_key_ids();
    let nitro = EffectRegistry::nitro_ids();
    let three_zone = EffectRegistry::three_zone_ids();
    let previews = EffectRegistry::hardware_preview_ids();

    assert!(three_zone.contains(&"nitro-collision"));
    assert_eq!(three_zone.len(), nitro.len());
    assert_eq!(previews.len(), 5);
    assert_eq!(
        EffectRegistry::default_id_for_layout(LaptopLayout::Helios),
        "static"
    );
    assert_eq!(
        EffectRegistry::default_id_for_layout(LaptopLayout::FourZones),
        "nitro-drift"
    );

    let mut seen_pk = HashSet::new();
    let settings = EffectSettings::default();
    let mut audio = DemoAudio::new();
    let mut screen = ScreenGrid::new();
    let calls = Arc::new(AtomicUsize::new(0));
    screen
        .update(0.0, 15, || {
            Ok(Box::new(FakeScreenCapture {
                next_fresh: true,
                fill_color: 0x00_20_80_C0,
                fail_with: None,
                calls: Arc::clone(&calls),
            }))
        })
        .unwrap();

    let all_ids: Vec<&str> = per_key
        .iter()
        .chain(nitro.iter())
        .chain(previews.iter())
        .copied()
        .collect();

    for &id in per_key {
        assert!(seen_pk.insert(id), "duplicate per-key effect id: {id}");
    }
    let mut seen_nitro = HashSet::new();
    for &id in nitro {
        assert!(seen_nitro.insert(id), "duplicate nitro effect id: {id}");
    }

    let mut frame_a = Frame::new();
    let mut frame_b = Frame::new();
    for id in all_ids {
        let mut fx = EffectRegistry::create(id).unwrap_or_else(|| panic!("missing effect: {id}"));
        assert!(
            valid_cats.contains(fx.category()),
            "effect {id} has unknown category {}",
            fx.category()
        );
        audio.time = 0.0;
        for step in 0..10 {
            audio.advance_time(0.1);
            let presses: &[usize] = if step == 1 { &[21, 24] } else { &[] };
            let mut ctx = EffectContext {
                time: step as f64 * 0.1,
                real_time: step as f64 * 0.1,
                delta_time: 0.1,
                settings: &settings,
                audio: Some(&mut audio),
                presses,
                screen: Some(&screen),
            };
            fx.render(&mut frame_a, &mut ctx);
        }

        // Verify hardware previews actually light up at least one cell.
        if previews.contains(&id) {
            assert!(
                frame_a.cells().iter().any(|&c| c != LightingRgb::BLACK),
                "hardware preview {id} remained black"
            );
        }

        // Verify fresh instance produces identical deterministic output for static/non-random first frame.
        let mut fx2 = EffectRegistry::create(id).unwrap();
        let mut audio2 = DemoAudio::new();
        audio2.advance_time(0.05);
        let mut ctx1 = EffectContext {
            time: 0.05,
            real_time: 0.05,
            delta_time: 0.05,
            settings: &settings,
            audio: Some(&mut audio2),
            presses: &[],
            screen: Some(&screen),
        };
        let mut f1 = Frame::new();
        let mut f2 = Frame::new();
        fx2.render(&mut f1, &mut ctx1);

        let mut fx3 = EffectRegistry::create(id).unwrap();
        let mut audio3 = DemoAudio::new();
        audio3.advance_time(0.05);
        let mut ctx2 = EffectContext {
            time: 0.05,
            real_time: 0.05,
            delta_time: 0.05,
            settings: &settings,
            audio: Some(&mut audio3),
            presses: &[],
            screen: Some(&screen),
        };
        fx3.render(&mut f2, &mut ctx2);
        assert_eq!(f1.cells(), f2.cells(), "effect {id} is not deterministic");
        frame_a.copy_to(&mut frame_b);
    }

    // All BuiltInEffect previews exist and light up.
    for &bi in BuiltInEffect::ALL {
        let mut preview = EffectRegistry::create(bi.preview_id()).unwrap();
        let mut f = Frame::new();
        let mut ctx = EffectContext {
            time: 0.5,
            real_time: 0.5,
            delta_time: 0.05,
            settings: &settings,
            audio: None,
            presses: &[20],
            screen: None,
        };
        preview.render(&mut f, &mut ctx);
        assert!(
            f.cells().iter().any(|&c| c != LightingRgb::BLACK) || bi == BuiltInEffect::Raindrop,
            "BuiltInEffect {bi:?} preview {} stayed black",
            bi.preview_id()
        );
    }
}

#[test]
fn retro_grid_effects_survive_long_runs_large_steps_and_clock_resets() {
    let mut frame = Frame::new();
    let settings = EffectSettings {
        speed: 4.0,
        ..Default::default()
    };
    for id in ["ret-blocks", "ret-sort", "ret-snake-hunt", "ret-life"] {
        let mut fx = EffectRegistry::create(id).unwrap();
        let mut changed = false;
        let mut time = 0.0;
        for tick in 0..3200 {
            let dt = if tick % 97 == 0 { 60.0 } else { 0.1 };
            time = if tick == 2500 { 0.0 } else { time + dt };
            let before = *frame.cells();
            fx.render(
                &mut frame,
                &mut EffectContext {
                    time,
                    real_time: time,
                    delta_time: dt,
                    settings: &settings,
                    audio: None,
                    presses: &[],
                    screen: None,
                },
            );
            changed |= tick > 3000 && before != *frame.cells();
        }
        assert!(changed, "{id} stopped updating");
    }
}

#[test]
fn failed_key_source_is_retried_on_cooldown_instead_of_every_frame() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let mut engine = UnifiedLightingEngine::new();
    engine.set_key_source_factory(move || {
        count.fetch_add(1, Ordering::Relaxed);
        Err("hook unavailable".into())
    });
    engine.set_effect(EffectRegistry::create("reactive").unwrap());
    engine.start();
    for _ in 0..240 {
        engine.step_once(1.0 / 60.0);
    }
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
    engine.step_once(1.1);
    assert_eq!(attempts.load(Ordering::Relaxed), 2);
}

#[test]
fn overlay_effects_stay_dark_until_pressed_then_react() {
    let settings = EffectSettings::default();
    let overlay_ids: Vec<&str> = EffectRegistry::per_key_ids()
        .iter()
        .copied()
        .filter(|&id| EffectRegistry::create(id).is_some_and(|fx| fx.works_as_overlay()))
        .collect();
    assert!(!overlay_ids.is_empty());

    let mut frame = Frame::new();
    for id in overlay_ids {
        let mut fx = EffectRegistry::create(id).unwrap();
        frame.fill(LightingRgb::BLACK);
        let mut idle_ctx = EffectContext {
            time: 0.1,
            real_time: 0.1,
            delta_time: 0.05,
            settings: &settings,
            audio: None,
            presses: &[],
            screen: None,
        };
        fx.render(&mut frame, &mut idle_ctx);
        assert!(
            frame.cells().iter().all(|&c| c == LightingRgb::BLACK),
            "overlay {id} lit up with no keypresses"
        );

        let mut lit = false;
        for step in 0..6 {
            frame.fill(LightingRgb::BLACK);
            let presses: &[usize] = if step == 0 { &[21] } else { &[] };
            let mut ctx = EffectContext {
                time: 0.1 + step as f64 * 0.03,
                real_time: 0.1 + step as f64 * 0.03,
                delta_time: 0.03,
                settings: &settings,
                audio: None,
                presses,
                screen: None,
            };
            fx.render(&mut frame, &mut ctx);
            if frame.cells().iter().any(|&c| c != LightingRgb::BLACK) {
                lit = true;
                break;
            }
        }
        assert!(
            lit,
            "overlay {id} did not react within 6 frames of keypress"
        );
    }
}

// ── 3. Audio FFT, SpectrumAnalyzer, BeatDetector & DemoAudio ─────────────────

#[test]
fn fft_in_place_detects_exact_bin_peak() {
    const N: usize = 64;
    let mut re = [0.0f64; N];
    let mut im = [0.0f64; N];
    for (i, slot) in re.iter_mut().enumerate() {
        *slot = (2.0 * PI * 7.0 * i as f64 / N as f64).cos();
    }
    fft_in_place(&mut re, &mut im);
    let (peak_bin, peak_mag) = re
        .iter()
        .zip(im.iter())
        .take(N / 2)
        .enumerate()
        .map(|(i, (r, m))| (i, r.hypot(*m)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert_eq!(peak_bin, 7);
    assert!((peak_mag - (N as f64 / 2.0)).abs() < 1e-6);
}

#[test]
fn spectrum_analyzer_separates_bass_from_treble() {
    let sample_rate = 48_000u32;
    let n = SpectrumAnalyzer::FFT_SIZE;

    let mut bass_analyzer = SpectrumAnalyzer::new(sample_rate);
    let bass_wave: Vec<f32> = (0..n)
        .map(|i| (2.0 * PI * 100.0 * i as f64 / sample_rate as f64).sin() as f32 * 0.8)
        .collect();
    bass_analyzer.add(&bass_wave);
    let mut bass_bands = [0.0f32; 16];
    for _ in 0..8 {
        bass_analyzer.copy_bands(&mut bass_bands, false);
    }
    assert!(bass_analyzer.bass() > 0.5);
    assert!(bass_bands[0..4].iter().sum::<f32>() > bass_bands[12..16].iter().sum::<f32>());

    let mut treble_analyzer = SpectrumAnalyzer::new(sample_rate);
    let treble_wave: Vec<f32> = (0..n)
        .map(|i| (2.0 * PI * 4_000.0 * i as f64 / sample_rate as f64).sin() as f32 * 0.8)
        .collect();
    treble_analyzer.add(&treble_wave);
    let mut treble_bands = [0.0f32; 16];
    for _ in 0..8 {
        treble_analyzer.copy_bands(&mut treble_bands, false);
    }
    assert!(treble_bands[10..16].iter().sum::<f32>() > treble_bands[0..4].iter().sum::<f32>());
    assert!(treble_analyzer.bass() < 0.25);

    // Silence drains smoothly.
    treble_analyzer.copy_bands(&mut treble_bands, true);
    assert_eq!(treble_analyzer.volume(), 0.0);
}

#[test]
fn beat_detector_triggers_and_obeys_rearm_and_min_gap() {
    let mut bd = BeatDetector::new();
    assert!(!bd.update(0.05, 0.05));
    assert!(bd.update(0.85, 0.05), "kick should trigger beat");
    // Too soon (within MIN_GAP_SECONDS) and still elevated: must not retrigger.
    assert!(!bd.update(0.90, 0.05));
    assert!(!bd.update(0.90, 0.05));
    // Drop below average + REARM and wait past MIN_GAP_SECONDS.
    for _ in 0..6 {
        let _ = bd.update(0.0, 0.05);
    }
    assert!(bd.update(0.85, 0.05), "rearmed kick should trigger beat");
    // Inactive loopback & output meter construct safely without threads or COM activation.
    let inactive = LoopbackSpectrum::new_inactive();
    assert_eq!(inactive.state(), SubsystemLifecycleState::Uninitialized);
    let mut meter = OutputMeter::new();
    meter.release();
}

// ── 4. Screen Mirror Grid & Math ─────────────────────────────────────────────

#[test]
fn screen_grid_rate_limits_stills_and_recovers_after_cooldown() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut grid = ScreenGrid::new();
    assert_eq!(grid.state(), SubsystemLifecycleState::Uninitialized);

    let c1 = Arc::clone(&calls);
    grid.update(0.0, 15, || {
        Ok(Box::new(FakeScreenCapture {
            next_fresh: true,
            fill_color: 0x00_FF_00_00,
            fail_with: None,
            calls: c1,
        }))
    })
    .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(grid.average(0, 0, 48, 24), LightingRgb::new(255, 0, 0));

    // Too soon: skipped.
    grid.update(0.01, 15, || Err("should not open".into()))
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // Advance past still threshold with no fresh frames -> drops to STILL_FPS (5 FPS).
    let mut grid2 = ScreenGrid::new();
    let fresh_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag_clone = Arc::clone(&fresh_flag);
    let calls2 = Arc::new(AtomicUsize::new(0));
    let c2 = Arc::clone(&calls2);
    struct DynamicFake {
        fresh: Arc<std::sync::atomic::AtomicBool>,
        calls: Arc<AtomicUsize>,
    }
    impl ScreenCapture for DynamicFake {
        fn try_sample(&mut self, pixels: &mut [u32]) -> Result<bool, String> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let f = self.fresh.load(Ordering::Relaxed);
            if f {
                pixels.fill(0x00_00_FF_00);
            }
            Ok(f)
        }
    }
    grid2
        .update(0.0, 15, || {
            Ok(Box::new(DynamicFake {
                fresh: flag_clone,
                calls: c2,
            }))
        })
        .unwrap();
    fresh_flag.store(false, Ordering::Relaxed);
    grid2.update(0.7, 15, || Err("unused".into())).unwrap();
    assert!(grid2.is_still());
    // At STILL_FPS = 5 (200 ms interval), calling at 0.8s (100 ms later) must skip capture.
    grid2.update(0.8, 15, || Err("unused".into())).unwrap();
    assert_eq!(calls2.load(Ordering::Relaxed), 2);
    grid2.release();
    assert_eq!(grid2.state(), SubsystemLifecycleState::Stopped);

    // Failure enters 3-second cooldown.
    let err = grid2.update(1.0, 15, || Err("device lost".into()));
    assert!(err.is_err());
    let before = calls2.load(Ordering::Relaxed);
    let during_cooldown = grid2.update(2.0, 15, || Err("should stay cooled down".into()));
    assert!(during_cooldown.is_ok());
    assert_eq!(calls2.load(Ordering::Relaxed), before);

    // Consecutive failures back off exponentially up to MAX_RETRY_COOLDOWN_SECONDS (60s).
    assert_eq!(ScreenGrid::retry_cooldown_seconds(1), 3.0);
    assert_eq!(ScreenGrid::retry_cooldown_seconds(2), 6.0);
    assert_eq!(ScreenGrid::retry_cooldown_seconds(3), 12.0);
    assert_eq!(ScreenGrid::retry_cooldown_seconds(4), 24.0);
    assert_eq!(ScreenGrid::retry_cooldown_seconds(5), 48.0);
    assert_eq!(ScreenGrid::retry_cooldown_seconds(6), 60.0);
    assert_eq!(ScreenGrid::retry_cooldown_seconds(10), 60.0);
    assert!(grid2.update(4.1, 15, || Err("0x887A0004".into())).is_err());
    // Second failure sets a 6s cooldown (next attempt due at 10.1s).
    let mut retried = false;
    grid2
        .update(9.9, 15, || {
            retried = true;
            Err("too early".into())
        })
        .unwrap();
    assert!(!retried);
    // Recovery after cooldown succeeds and resets backoff back to 3s.
    struct FailSecondCapture(bool);
    impl ScreenCapture for FailSecondCapture {
        fn try_sample(&mut self, pixels: &mut [u32]) -> Result<bool, String> {
            if self.0 {
                return Err("device lost again".into());
            }
            self.0 = true;
            pixels.fill(0x00_00_00_FF);
            Ok(true)
        }
    }
    grid2
        .update(10.2, 15, || Ok(Box::new(FailSecondCapture(false))))
        .unwrap();
    assert!(grid2.update(11.0, 15, || Err("unused".into())).is_err());
    retried = false;
    assert!(grid2
        .update(14.1, 15, || {
            retried = true;
            Err("expected 3s reset".into())
        })
        .is_err());
    assert!(retried);
    // Explicit release resets backoff immediately.
    grid2.release();
    assert!(!grid2.is_in_cooldown());
    assert!(grid2.update(14.2, 15, || Err("after release".into())).is_err());
    assert!(grid2.is_in_cooldown());

    // Clock rewind does not stall ScreenGrid permanently.
    let mut rewound = false;
    assert!(grid2
        .update(-100.0, 15, || {
            rewound = true;
            Err("clock rewound".into())
        })
        .is_err());
    assert!(rewound);

    // HLSL shader guards against pow(0) NaNs and out-of-bounds rotated UV rounding.
    let hdr_hlsl = build_compute_shader_hlsl(DisplayRotation::Rotate270, true);
    assert!(hdr_hlsl.contains("max(rgb, 1e-6)"));
    assert!(hdr_hlsl.contains("clamp("));

    // Rotation UV checks & scRGB hue preservation & HLSL output.
    assert_eq!(
        rotation_uv(DisplayRotation::Identity, 0.25, 0.75),
        (0.25, 0.75)
    );
    assert_eq!(
        rotation_uv(DisplayRotation::Rotate90, 0.25, 0.75),
        (0.75, 0.75)
    );
    assert_eq!(
        rotation_uv(DisplayRotation::Rotate180, 0.25, 0.75),
        (0.75, 0.25)
    );
    assert_eq!(
        rotation_uv(DisplayRotation::Rotate270, 0.25, 0.75),
        (0.25, 0.25)
    );
    let hdr = scrgb_to_srgb(2.0, 1.0, 0.0);
    assert_eq!(hdr.r, 255);
    assert!(hdr.g > 150 && hdr.g < 210);
    assert_eq!(hdr.b, 0);
    let hlsl = build_compute_shader_hlsl(DisplayRotation::Rotate90, true);
    assert!(hlsl.contains("48, 24"));
    assert!(hlsl.contains("true"));
}

// ── 5. UnifiedLightingEngine Lifecycle, Change Detection & Rate Limiting ─────

#[test]
fn engine_skips_redundant_writes_rate_limits_and_manages_lazy_resources() {
    assert_eq!(USB_PER_KEY_MAX_FPS, 60);
    assert_eq!(ENE_MAX_FPS, 60);
    assert_eq!(EC_WMI_MAX_FPS, 10);
    assert_eq!(HID_BAR_LOGO_MAX_FPS, 60);
    assert_eq!(ScreenGrid::MAX_FPS, 15);

    let audio_creates = Arc::new(AtomicUsize::new(0));
    let key_creates = Arc::new(AtomicUsize::new(0));
    let ac = Arc::clone(&audio_creates);
    let kc = Arc::clone(&key_creates);

    let mut engine = UnifiedLightingEngine::new();
    engine.set_audio_factory(move || {
        ac.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(DemoAudio::new()))
    });
    engine.set_key_source_factory(move || {
        kc.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(FakeKeyPressSource { queued: vec![21] }))
    });

    let usb = NamedRecordingSink::new(
        "usb-kb",
        LightingSinkKind::PerKeyKeyboard,
        128,
        USB_PER_KEY_MAX_FPS,
    );
    let ec = NamedRecordingSink::new("ec-bar", LightingSinkKind::LightBar, 4, EC_WMI_MAX_FPS);
    engine.add_sink(
        Box::new(usb.clone()),
        EngineSinkConfig::sync_with_keyboard(),
    );
    engine.add_sink(Box::new(ec.clone()), EngineSinkConfig::sync_with_keyboard());

    // Static effect allocates zero audio/key sources.
    engine.start();
    assert_eq!(engine.lifecycle_state(), SubsystemLifecycleState::Active);
    assert!(!engine.has_active_audio_capture());
    assert!(!engine.has_active_key_source());
    assert_eq!(audio_creates.load(Ordering::Relaxed), 0);
    assert_eq!(key_creates.load(Ordering::Relaxed), 0);

    // Change detection: first static tick sends to both sinks; identical ticks skip writes.
    let o1 = engine.step_once(0.016);
    assert_eq!(o1.frames_sent, 2);
    let o2 = engine.step_once(0.016);
    assert_eq!(o2.frames_sent, 0);
    let o3 = engine.step_once(0.200);
    assert_eq!(o3.frames_sent, 0);
    assert_eq!(usb.inner.lock().unwrap().frame_calls(), 1);
    assert_eq!(ec.inner.lock().unwrap().frame_calls(), 1);

    // Continuous rainbow wave: USB (60 FPS) receives more frames than EC (10 FPS) over 0.5 s.
    engine.set_effect(EffectRegistry::create("rainbow").unwrap());
    engine.set_idle_timeout_seconds(60);
    assert!(engine.is_hardware_timeout_suppressed());
    for _ in 0..30 {
        engine.step_once(1.0 / 60.0);
    }
    let usb_frames = usb.inner.lock().unwrap().frame_calls();
    let ec_frames = ec.inner.lock().unwrap().frame_calls();
    assert!(usb_frames >= 20, "usb_frames={usb_frames}");
    assert!(ec_frames <= 8, "ec_frames={ec_frames}");

    // Switching to music effect lazily activates audio; switching to typing activates keys and releases audio.
    engine.set_effect(EffectRegistry::create("spectrum").unwrap());
    assert!(engine.has_active_audio_capture());
    assert!(!engine.has_active_key_source());
    assert_eq!(audio_creates.load(Ordering::Relaxed), 1);

    engine.set_effect(EffectRegistry::create("reactive").unwrap());
    assert!(!engine.has_active_audio_capture());
    assert!(engine.has_active_key_source());
    assert_eq!(key_creates.load(Ordering::Relaxed), 1);

    // Idle dimming sends zero brightness and releases key source.
    engine.set_idle_dimmed(true);
    assert!(!engine.has_active_key_source());
    let _ = engine.step_once(0.2);
    let last_usb = usb.inner.lock().unwrap().calls.last().cloned().unwrap();
    assert!(matches!(
        last_usb,
        RecordedSinkCall::Frame { brightness: 0, .. }
    ));

    // Off sync mode sends static black 0 brightness once.
    let mut off_cfg = EngineSinkConfig::default();
    off_cfg.base.sync_mode = LightingSinkSyncMode::Off;
    engine.set_sink_config("ec-bar", off_cfg);
    engine.set_idle_dimmed(false);
    let _ = engine.step_once(0.2);
    let _ = engine.step_once(0.2);
    assert_eq!(ec.inner.lock().unwrap().static_calls(), 1);

    // Stop releases all lazy resources cleanly.
    engine.stop();
    assert_eq!(engine.lifecycle_state(), SubsystemLifecycleState::Stopped);
    assert!(!engine.has_active_audio_capture());
    assert!(!engine.has_active_key_source());
    assert!(!engine.has_active_screen_capture());
    assert!(!engine.is_hardware_timeout_suppressed());
}

#[test]
fn independent_screen_mirror_follows_capture_rate_without_throttling_animated_peers() {
    let mut engine = UnifiedLightingEngine::new();
    engine.set_screen_capture_factory(|| {
        Ok(Box::new(FakeScreenCapture {
            next_fresh: false,
            fill_color: 0,
            fail_with: None,
            calls: Arc::new(AtomicUsize::new(0)),
        }))
    });
    let mut config = EngineSinkConfig::default();
    config.base.sync_mode = LightingSinkSyncMode::IndependentSoftwareEffect;
    config.software_effect = EffectRegistry::create("nitro-screen-mirror");
    engine.add_sink(
        Box::new(NamedRecordingSink::new("mirror-bar", LightingSinkKind::LightBar, 4, 60)),
        config,
    );
    engine.start();
    assert_eq!(engine.step_once(0.0).effective_fps, ScreenGrid::MAX_FPS);
    assert_eq!(engine.step_once(0.7).effective_fps, ScreenGrid::STILL_FPS);
    engine.set_display_off(true);
    assert_eq!(engine.effective_render_fps(), 1);
    engine.add_sink(
        Box::new(NamedRecordingSink::new("animated-kb", LightingSinkKind::PerKeyKeyboard, 128, 60)),
        EngineSinkConfig::sync_with_keyboard(),
    );
    engine.set_effect(EffectRegistry::create("rainbow").unwrap());
    assert_eq!(engine.effective_render_fps(), 60);
}

// ── 6. Transport Protocol Byte-for-Byte Encoders & Decoders ──────────────────

#[test]
fn acer_ec_protocol_and_smbios_capabilities() {
    // Type 172 entry with major=2, minor=91, offset 8=4 zones, 10=2 (RGB), 23=1 (lightbars).
    let smbios = [172u8, 15, 0, 0, 2, 91, 8, 4, 0, 10, 2, 0, 23, 1, 0, 0, 0];
    let caps = AcerEcLightingCapabilities::from_smbios(&smbios).unwrap();
    assert_eq!(caps.major, 2);
    assert_eq!(caps.minor, 91);
    assert!(caps.keyboard);
    assert!(caps.lightbars);
    assert_eq!(caps.keyboard_zone_count, 4);

    assert!(AcerEcLightingProtocol::requires_psee_ec_enable(
        Some("Predator PT314-51s"),
        Some("Clubman_TLM")
    ));
    assert!(AcerEcLightingProtocol::requires_logo_psee(
        Some("PHN16-72"),
        Some("EQE_RTX")
    ));
    assert!(AcerEcLightingProtocol::uses_legacy_lightbar_state(Some(
        "Predator PHN16-72"
    )));
    assert!(AcerEcLightingProtocol::is_base_logo_model(Some("PH16-72")));

    let kb = AcerEcLightingProtocol::create_keyboard_mode(3, 5, 100, 1, 0x11, 0x22, 0x33);
    assert_eq!(
        kb,
        [3, 5, 100, 0, 1, 0x11, 0x22, 0x33, 3, 1, 0, 0, 0, 0, 0, 0]
    );
    let bar = AcerEcLightingProtocol::create_lightbar_mode(2, 4, 80, 0, 0xAA, 0xBB, 0xCC);
    assert_eq!(
        bar,
        [2, 4, 80, 0, 0, 0xAA, 0xBB, 0xCC, 3, 2, 0, 0, 0, 0, 0, 0]
    );

    assert_eq!(
        AcerEcLightingProtocol::create_keyboard_zone_color(2, 0x10, 0x20, 0x30).unwrap(),
        0x00_30_20_10_04
    );
    assert_eq!(
        AcerEcLightingProtocol::create_lightbar_color(4, 3, 0xAA, 0xBB, 0xCC).unwrap(),
        (4u64 << 32) | (1u64 << 43) | (0xAA << 8) | (0xBB << 16) | (0xCC << 24)
    );
    assert_eq!(
        AcerEcLightingProtocol::get_led_command_length(2, 91).unwrap(),
        16
    );
    assert_eq!(
        AcerEcLightingProtocol::get_led_command_length(2, 86).unwrap(),
        12
    );
    assert_eq!(
        AcerEcLightingProtocol::get_led_command_length(2, 80).unwrap(),
        8
    );

    let kb_mask = AcerEcLightingProtocol::create_keyboard_led_mask(2, 91, &[1, 0, 1, 1]).unwrap();
    assert_eq!(kb_mask[0], 8);
    assert_eq!(kb_mask[5], 0b1101);
    let bar_mask = AcerEcLightingProtocol::create_lightbar_led_mask(2, 91, 2, &[1, 0, 1]).unwrap();
    assert_eq!(bar_mask[0], 0x10);
    assert_eq!(u16::from_le_bytes([bar_mask[8], bar_mask[9]]), 0b010001);
    assert_eq!(
        AcerEcLightingProtocol::decode_lightbar_led_count(
            2,
            91,
            1,
            0,
            &[0, 0, 0, 0, 0, 0x05, 0xFF]
        )
        .unwrap(),
        4
    );
}

#[test]
fn acer_hid_darfon_and_enek_protocols_match_oracle() {
    let _guard = transport_gate().lock().unwrap();

    // Acer HID capabilities & report encoding.
    let attr = [0xA1, 4, 0x21, 0x64, 0x83, 0xFF];
    let targets = AcerHidLightingCapabilities::parse_attribute_report(&attr);
    assert_eq!(targets, BTreeSet::from([0x21, 0x64, 0x83]));
    assert_eq!(
        AcerHidLightingProtocol::bake_static_brightness(50, 200, 100, 0),
        (100, 50, 0, 100)
    );
    assert_eq!(
        AcerHidLightingProtocol::bake_static_brightness(0, 200, 100, 0),
        (0, 0, 0, 0)
    );

    let mut widths = HashMap::new();
    for u in [0x41u16, 0x43, 0x42, 0x44, 0x45, 0x46, 0x47] {
        widths.insert(u, 1usize);
    }
    widths.insert(0x48, 2);
    let report = AcerHidLightingProtocol::create_update_report(
        11, 0x21, 7, 5, 2, 80, 0x11, 0x22, 0x33, 0x000F, &widths,
    )
    .unwrap();
    assert_eq!(
        report,
        [0xA4, 0x21, 7, 80, 5, 2, 0x11, 0x22, 0x33, 0x0F, 0x00]
    );

    let mut info_widths = HashMap::new();
    info_widths.insert(0x34, 1);
    info_widths.insert(0x32, 1);
    info_widths.insert(0x35, 1);
    info_widths.insert(0x31, 4);
    let base = AcerHidLightingProtocol::parse_base_info(
        &[0xA3, 0x21, 1, 10, 4, 0x0B, 0, 0, 0],
        0x21,
        &info_widths,
    )
    .unwrap();
    assert_eq!(base.version, 1);
    assert_eq!(base.maximum_speed, 10);
    assert_eq!(base.led_count, 4);
    assert_eq!(base.effect_mask, 0x0B);

    // Darfon cover logo checksummed 9-byte reports.
    let mut r = [0u8; 9];
    DarfonCoverLogoProtocol::write_brightness_report(&mut r, 50).unwrap();
    assert_eq!(r[0..8], [0x00, 0x08, 0x01, 0x01, 0x05, 50, 0x01, 0x00]);
    let sum: u32 = r[1..8].iter().map(|&b| b as u32).sum();
    assert_eq!(r[8], 0xFFu8.wrapping_sub((sum & 0xFF) as u8));

    let mut f1 = [0u8; 9];
    let mut f2 = [0u8; 9];
    DarfonCoverLogoProtocol::write_mode_reports(
        DarfonCoverLogoProtocol::MODE_NEON,
        100,
        &mut f1,
        &mut f2,
    )
    .unwrap();
    assert_eq!(f1[1..8], [0x14, 0x08, 0x00, 0x00, 0x00, 0x00, 0x02]);
    assert_eq!(f2[1..8], [0x08, 0x00, 0x08, 0x05, 100, 0x08, 0x01]);

    // ENEK5130 reports & target selection.
    let uniform = [LightingRgb::new(10, 20, 30); 4];
    let u_reports = EnekRgbProtocol::encode_static_zones(&uniform, 80);
    assert_eq!(u_reports.len(), 1);
    assert_eq!(
        u_reports[0],
        [0xA4, 0x21, 0x02, 80, 0, 0, 10, 20, 30, 0x0F, 0]
    );

    let mixed = [
        LightingRgb::new(1, 0, 0),
        LightingRgb::new(0, 2, 0),
        LightingRgb::new(0, 0, 3),
        LightingRgb::new(4, 4, 4),
    ];
    let m_reports = EnekRgbProtocol::encode_static_zones(&mixed, 100);
    assert_eq!(m_reports.len(), 4);
    assert_eq!(
        m_reports.iter().map(|x| x[9]).collect::<Vec<_>>(),
        vec![1, 2, 4, 8]
    );

    let sel = EnekRgbProtocol::select_target_collections(&[
        EnekCollectionCandidate {
            path: "kb".into(),
            usage_page: 0xFF5A,
            feature_report_byte_length: 11,
            has_report_a4: true,
            advertised_targets: BTreeSet::from([0x21]),
        },
        EnekCollectionCandidate {
            path: "logo".into(),
            usage_page: 0xFF5A,
            feature_report_byte_length: 11,
            has_report_a4: true,
            advertised_targets: BTreeSet::from([0x83]),
        },
    ]);
    assert_eq!(sel.keyboard.unwrap().path, "kb");
    assert_eq!(sel.cover_logo.unwrap().path, "logo");
}

#[test]
fn oem_usb_protocol_embedded_layouts_and_ph1673_translation() {
    assert!(OemUsbLightingProtocol::is_known_product(
        OemUsbKeyboardFamily::Acer,
        0x0117
    ));
    assert!(OemUsbLightingProtocol::is_known_product(
        OemUsbKeyboardFamily::Darfon,
        0xBA51
    ));
    assert!(OemUsbLightingProtocol::is_known_product(
        OemUsbKeyboardFamily::Sunrex,
        0x667B
    ));
    assert_eq!(
        OemUsbLightingProtocol::get_keys(OemUsbKeyboardFamily::Sunrex, 0x666A)
            .unwrap()
            .len(),
        103
    );

    // Init & commit checksums.
    let init = OemUsbLightingProtocol::build_initialization_report();
    assert_eq!(init[1], 0x41);
    assert_eq!(init[2], 1);
    let mut commit = [0u8; 9];
    OemUsbLightingProtocol::write_commit_feature_report(50, &mut commit).unwrap();
    assert_eq!(
        commit,
        [0, 8, 2, 0x33, 5, 50, 8, 1, !0x4Bu8.wrapping_add(50)]
    );

    // PH16-73 Sunrex 05AF:667B translations.
    assert_eq!(
        OemUsbLightingProtocol::resolve_wire_mode_id(OemUsbKeyboardFamily::Sunrex, 0x667B, 0x03),
        0x31
    );
    assert_eq!(
        OemUsbLightingProtocol::resolve_wire_mode_id(OemUsbKeyboardFamily::Sunrex, 0x667B, 0x08),
        0x02
    );
    assert_eq!(
        OemUsbLightingProtocol::normalize_logical_mode_id(
            OemUsbKeyboardFamily::Sunrex,
            0x667B,
            0x31
        ),
        0x03
    );

    let steps = OemUsbLightingProtocol::build_mode_transfer(
        OemUsbKeyboardFamily::Sunrex,
        0x667B,
        OemUsbLightingProtocol::PH1673_COLOR_CYCLE_MODE_ID,
        LightingRgb::new(0x11, 0x22, 0x33),
        100,
        None,
        0,
        false,
    )
    .unwrap();
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[2].report[1..8], [8, 2, 0x02, 1, 50, 0xE0, 0]);
    assert!(
        OemUsbLightingProtocol::build_mode_transfer(
            OemUsbKeyboardFamily::Sunrex,
            0x667B,
            0,
            LightingRgb::BLACK,
            0,
            None,
            0,
            false
        )
        .is_err()
    );

    // Static transfer writes 8 x 65-byte chunks for Acer 512-byte payload and applies gamma 2.2.
    let transfer = OemUsbLightingProtocol::build_transfer(
        OemUsbKeyboardFamily::Acer,
        0x0117,
        &vec![LightingRgb::new(128, 255, 0); 127],
        25,
    )
    .unwrap();
    assert_eq!(
        transfer.begin_feature_report,
        OemUsbLightingProtocol::BEGIN_FEATURE_REPORT
    );
    assert_eq!(transfer.body_write_reports.len(), 8);
    assert!(transfer.body_write_reports.iter().all(|r| r.len() == 65));
    let raw_bytes: Vec<u8> = transfer
        .body_write_reports
        .iter()
        .flat_map(|r| r[1..].iter().copied())
        .collect();
    assert!(raw_bytes.contains(&LedCurve::apply_byte(128)));
}

#[test]
fn mode_key_pipe_protocol_and_device_deduplication() {
    assert!(ModeKeyLighting::is_follow_mode(
        ModeKeyLighting::FOLLOW_OPERATING_MODE
    ));
    assert_eq!(ModeKeyLighting::default_hex(0x01), Some("#00AEC7"));
    let mut custom = HashMap::new();
    custom.insert("01".into(), "#00aec7".into());
    custom.insert("05".into(), "#ff1122".into());
    let overrides = ModeKeyLighting::only_custom_overrides(&custom);
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides.get("05").map(String::as_str), Some("#FF1122"));
    assert_eq!(
        ModeKeyLighting::get_zone_colors(0x05, Some(&overrides))[3],
        "#FF1122"
    );

    let req = AcerLightingPipeProtocol::encode_request(0x1234, &[b"abc", &[9, 8]]).unwrap();
    let decoded = AcerLightingPipeProtocol::decode_response(&req[2..]).unwrap();
    assert_eq!(decoded, vec![b"abc".to_vec(), vec![9, 8]]);
    assert!(AcerLightingPipeProtocol::decode_response(&[1, 5, 0, 0, 0, 1]).is_err());

    let kb_usb = LightingDeviceInfo {
        id: "usb:04f2:0117".into(),
        name: "Per-Key Keyboard".into(),
        kind: "Keyboard".into(),
        leds: (b'A'..=b'Z')
            .enumerate()
            .map(|(i, ch)| LightingLedInfo {
                index: i as i32,
                name: (ch as char).to_string(),
            })
            .collect(),
        modes: build_ec_modes(true, 128),
        details: String::new(),
    };
    let kb_ec = LightingDeviceInfo {
        id: "acer-ec-keyboard".into(),
        name: "4-Zone Keyboard".into(),
        kind: "Keyboard".into(),
        leds: (0..4)
            .map(|i| LightingLedInfo {
                index: i,
                name: format!("Zone {i}"),
            })
            .collect(),
        modes: build_ec_modes(true, 4),
        details: String::new(),
    };
    assert_eq!(kb_usb.editor_kind(), LightingEditorKind::PerKeyKeyboard);
    assert_eq!(kb_ec.editor_kind(), LightingEditorKind::FourZoneKeyboard);
    assert!(LightingDeviceInfo::is_numpad_key_name("NumEnt"));
    assert!(LightingDeviceInfo::is_tenkeyless_model(Some(
        "Predator PT314-51s"
    )));
    assert!(!LightingDeviceInfo::is_tenkeyless_model(Some("PHN16-71")));

    let deduped = LightingDeviceInfo::unique_targets(vec![kb_ec, kb_usb]);
    assert_eq!(deduped.len(), 1);
    assert_eq!(deduped[0].id, "usb:04f2:0117");
    let _ = LightingModeInfo::directions_for_flags(0x0E);
}

// ── 7. Profiles, Timeline, Capture Recorder, Swatches & Favorites ────────────

#[test]
fn profiles_capture_swatches_favorites_and_slugs() {
    let mut engine = UnifiedLightingEngine::new();
    engine.update_settings(|s| {
        s.color = LightingRgb::new(0x12, 0x34, 0x56);
        s.speed = 2.0;
    });
    engine.set_brightness_percent(75);
    engine.set_effect(EffectRegistry::create("rainbow").unwrap());
    engine.set_overlay(EffectRegistry::create("ripple"));

    let painted = PaintedEffect::new();
    painted.set(5, LightingRgb::new(0xFF, 0x00, 0x00));
    let profile = LightingProfile::capture(
        "Night",
        &engine,
        &painted,
        None,
        Some(LightBarRequest {
            mode: Some(LightBarMode::Breathing),
            ..Default::default()
        }),
    );
    assert_eq!(profile.effect, "rainbow");
    assert_eq!(profile.overlay.as_deref(), Some("ripple"));
    assert_eq!(profile.brightness, Some(75));
    assert_eq!(profile.keys.get("Esc").map(String::as_str), Some("FF0000"));

    let mut engine2 = UnifiedLightingEngine::new();
    let painted2 = PaintedEffect::new();
    profile.apply_to(&mut engine2, &painted2, |_| None);
    assert_eq!(engine2.effect_id(), "rainbow");
    assert_eq!(engine2.overlay_id(), Some("ripple"));
    assert_eq!(engine2.brightness_percent(), 75);
    assert_eq!(painted2.get(5), LightingRgb::new(0xFF, 0x00, 0x00));

    // Recorder coalesces identical frames and enforces capacity bound.
    let mut rec = EffectCaptureRecorder::new("Demo", 10, 2);
    let mut f = Frame::new();
    f.fill(LightingRgb::new(10, 10, 10));
    assert!(rec.record(&f));
    assert!(rec.record(&f));
    assert_eq!(rec.frame_count(), 1);
    f.fill(LightingRgb::new(20, 20, 20));
    assert!(rec.record(&f));
    assert!(rec.is_full());
    f.fill(LightingRgb::new(30, 30, 30));
    assert!(!rec.record(&f));
    let anim = rec.finish();
    assert_eq!(anim.frames.len(), 2);

    let mut tl = AnimationTimeline::new("Seq");
    assert!(tl.push_frame(AnimationFrame::from_cells(f.cells(), 0.5, 0.0)));
    assert!(tl.total_duration_seconds() >= 0.5);

    let mut swatches = CustomSwatches::new(2);
    assert!(swatches.add("#112233"));
    assert!(!swatches.add("112233"));
    assert!(swatches.add("aabbcc"));
    assert!(swatches.add("00ff00"));
    assert_eq!(swatches.items(), &["AABBCC", "00FF00"]);
    assert!(swatches.remove("#aabbcc"));

    let mut favs = FavoriteEffects::default();
    assert!(favs.toggle("Rainbow"));
    assert!(favs.contains("rainbow"));
    assert!(!favs.toggle("rainbow"));
    assert!(!favs.contains("rainbow"));

    assert!(is_valid_slug("cyber-wave-2"));
    assert!(!is_valid_slug("-bad"));
    assert_eq!(
        slug_from_link("raptorsense://add-animation/Neon-Pulse.json?ref=1"),
        Some("neon-pulse".into())
    );
    assert_eq!(clean_name("  Hello\nWorld  "), "HelloWorld");
    assert_eq!(safe_json_filename("CON"), "_CON.json");
    assert_eq!(safe_json_filename("a/b:c"), "a_b_c.json");
    let used = HashSet::from(["Profile".to_string(), "Profile 2".to_string()]);
    assert_eq!(unique_name("Profile", |n| used.contains(n)), "Profile 3");
}

// ── 8. Lighting Document Bridge & Lazy Persistence ──────────────────────────

#[test]
fn doc_bridge_roundtrips_lazily_sanitizes_and_enforces_5mb_cap() {
    use preysense_config::atomic::AtomicWriteOutcome;
    use preysense_config::lighting_doc::{
        LightingDocError, LightingDocumentStore, MAX_IMPORT_BYTES,
    };
    use preysense_lighting::effects::KeyAnimation;

    // Profile + LightBarRequest lossless round-trip (including None -> -1 brightness).
    let profile = LightingProfile {
        name: "Studio".into(),
        effect: "animation".into(),
        color: "#00aec7".into(),
        color2: "ff0080".into(),
        speed: 1.5,
        auto_color: true,
        overlay: Some("ripple".into()),
        brightness: None,
        keys: HashMap::from([
            ("Esc".into(), "#ff1122".into()),
            ("A".into(), "00FF00".into()),
        ]),
        animation: Some("Intro".into()),
        light_bar: Some(LightBarRequest {
            mode: Some(LightBarMode::Scanner),
            color: "#112233".into(),
            zones: vec!["#aabbcc".into(), "001122".into()],
            brightness: 80,
            speed: 7,
        }),
    };
    let doc_profile = profile_to_doc(&profile);
    assert_eq!(doc_profile.brightness, -1);
    assert_eq!(doc_profile.color, "00AEC7");
    let rt_profile = profile_from_doc(&doc_profile);
    assert_eq!(rt_profile.name, "Studio");
    assert_eq!(rt_profile.brightness, None);
    assert_eq!(
        rt_profile.keys.get("Esc").map(String::as_str),
        Some("FF1122")
    );
    assert_eq!(
        rt_profile.light_bar.as_ref().and_then(|b| b.mode),
        Some(LightBarMode::Scanner)
    );
    assert_eq!(
        rt_profile.light_bar.as_ref().unwrap().zones,
        vec!["AABBCC", "001122"]
    );

    // Animation sanitization (hold/fade clamps, music normalization, invalid hex dropped).
    let anim = KeyAnimation {
        name: "ClampTest".into(),
        music: Some("BEAT".into()),
        frames: vec![AnimationFrame {
            hold: 999.0,
            fade: f64::NAN,
            keys: HashMap::from([
                ("W".into(), "#00ffaa".into()),
                ("BAD".into(), "not-hex".into()),
                ("   ".into(), "FFFFFF".into()),
            ]),
        }],
    };
    let doc_anim = animation_to_doc(&anim);
    assert_eq!(doc_anim.music.as_deref(), Some("beat"));
    assert_eq!(doc_anim.frames[0].hold, AnimationFrame::MAX_HOLD);
    assert_eq!(doc_anim.frames[0].fade, 0.0);
    assert_eq!(doc_anim.frames[0].keys.len(), 1);
    let rt_anim = animation_from_doc(&doc_anim);
    assert_eq!(rt_anim.music.as_deref(), Some("beat"));
    assert_eq!(
        rt_anim.frames[0].keys.get("W").map(String::as_str),
        Some("00FFAA")
    );

    // Lazy persistence: empty library must NOT create lighting.json or its parent dir.
    let root = std::env::temp_dir().join(format!(
        "preysense_lighting_bridge_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let nested = root.join("nested").join("lighting.json");
    let store = LightingDocumentStore::open(&nested);
    let empty = LightingLibrary::default();
    assert!(empty.is_empty());
    assert_eq!(
        empty.save_to_store(&store).unwrap(),
        AtomicWriteOutcome::SkippedUnchanged
    );
    assert!(!nested.exists());
    assert!(!nested.parent().unwrap().exists());

    // Saving non-empty library writes atomically and round-trips through load_from_store.
    let mut lib = LightingLibrary::default();
    lib.favorites.toggle("Rainbow");
    lib.swatches.add("#123456");
    lib.animations.push(rt_anim.clone());
    lib.save_to_store(&store).unwrap();
    assert!(nested.is_file());
    let loaded = LightingLibrary::load_from_store(&store).unwrap();
    assert!(loaded.favorites.contains("rainbow"));
    assert_eq!(loaded.swatches.items(), &["123456"]);
    assert_eq!(loaded.animations.len(), 1);
    assert_eq!(loaded.animations[0].name, "ClampTest");

    // Save + import assigns collision-free unique names.
    let saved = save_animation_to_store(&store, &rt_anim).unwrap();
    assert_eq!(saved.name, "ClampTest");
    let import_payload =
        r##"{"Name":"ClampTest","Frames":[{"Hold":0.5,"Fade":0.0,"Keys":{"Esc":"#112233"}}]}"##;
    let imported1 = import_animation_json_to_store(&store, import_payload, "Fallback").unwrap();
    let imported2 = import_animation_json_to_store(&store, import_payload, "Fallback").unwrap();
    assert_eq!(imported1.name, "ClampTest 2");
    assert_eq!(imported2.name, "ClampTest 3");

    // 5 MB import cap enforced.
    let huge = " ".repeat(MAX_IMPORT_BYTES as usize + 1);
    assert!(matches!(
        import_animation_json_to_store(&store, &huge, "Huge"),
        Err(LightingDocError::ImportTooLarge)
    ));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn software_effect_direction_flags_match_instances_and_affect_output() {
    use std::collections::BTreeSet;

    let mut ids = BTreeSet::new();
    for &id in EffectRegistry::per_key_ids() {
        ids.insert(id);
    }
    for &id in EffectRegistry::nitro_ids() {
        ids.insert(id);
    }

    let mut demo = DemoAudio::new();
    demo.time = 0.7;

    let mut render_dir = |id: &str, dir: u8| {
        let mut fx = EffectRegistry::create(id).unwrap();
        let mut frame = Frame::new();
        let settings = EffectSettings {
            direction: dir,
            zone_count: 4,
            ..EffectSettings::default()
        };
        let audio: Option<&mut dyn AudioSpectrum> = if fx.uses_audio() {
            Some(&mut demo)
        } else {
            None
        };
        let mut ctx = EffectContext {
            time: 0.73,
            real_time: 0.73,
            delta_time: 0.016,
            settings: &settings,
            audio,
            presses: &[],
            screen: None,
        };
        fx.render(&mut frame, &mut ctx);
        frame
    };

    for id in ids {
        let fx = EffectRegistry::create(id).unwrap();
        let flags = EffectRegistry::direction_flags(id);
        assert_eq!(
            flags,
            fx.direction_flags(),
            "direction_flags mismatch between EffectRegistry and trait impl for {id}"
        );
        if (flags & 0x02) != 0 {
            let left = render_dir(id, 0);
            let right = render_dir(id, 1);
            assert_ne!(left, right, "expected direction 0 vs 1 to differ for {id}");
        }
        if (flags & 0x04) != 0 {
            let up = render_dir(id, 2);
            let down = render_dir(id, 3);
            assert_ne!(up, down, "expected direction 2 vs 3 to differ for {id}");
        }
        if (flags & 0x08) != 0 {
            let horiz = render_dir(id, 4);
            let vert = render_dir(id, 5);
            assert_ne!(horiz, vert, "expected direction 4 vs 5 to differ for {id}");
        }
    }
}
