//! Hardware-free lighting regressions. All time-dependent effects and retries
//! advance on explicit engine ticks or a virtual device clock.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use preysense_config::schema::{DeviceLightingConfig, LightingSection};
use preysense_contracts::lighting::{
    LightingRgb as Rgb, LightingSinkKind as Kind, LightingSinkSyncMode,
};
use preysense_contracts::traits::LightingTransportSink;
use preysense_lighting::effects::{PaintedEffect, StaticEffect, rgb_parse_hex};
use preysense_lighting::profiles::LightingProfile;
use preysense_lighting::transports::{
    AcerEcLightingCapabilities, AcerEcLightingProtocol as Ec, AcerHidLightingProtocol as Hid,
    DarfonCoverLogoProtocol as Darfon, EnekCollectionCandidate, EnekRgbProtocol as Enek,
    LightingDeviceInfo, LightingLedInfo, LightingModeInfo, ModeKeyLighting,
};
use preysense_lighting::{
    AcerEcHidBacklight as Backlight, AcerEcLightingDevice, AcerEcTransportSink, BrightnessSteps,
    BuiltInEffect, DeviceTiming, EcBacklightStatus, EcWmiPayload, EcWmiSchema, EcWmiTransport,
    EffectRegistry, EnekRgbClient, EngineSinkConfig, FRAME_CELL_COUNT, FrameProjection,
    HidCollectionMetadata, HidReportTransport, HidTransportOpener, KeyMap,
    LightingControllerBackends, LightingDeviceError, OemKeyBridge, OemLightingController,
    PhysicalMemoryByteAccess, ScanCodes, UnifiedLightingEngine, ZoneLayout, profile_from_doc,
    profile_to_doc, resolve_follow_mode_for_apply, validate_device_lighting_config,
};

// AllDeviceModeLightingTests, LightingFailureTests, LightingSyncEffectTests,
// LightingIdleEventTests and the engine portion of ResumeLightingRecoveryTests.
type RecordedWrites = Arc<Mutex<Vec<(Vec<Rgb>, u8)>>>;

#[derive(Clone)]
struct Recorder {
    id: &'static str,
    kind: Kind,
    writes: RecordedWrites,
    failures_left: Arc<AtomicU8>,
}

impl Recorder {
    fn new(id: &'static str, kind: Kind) -> Self {
        Self {
            id,
            kind,
            writes: Default::default(),
            failures_left: Default::default(),
        }
    }

    fn attach(&self, engine: &mut UnifiedLightingEngine) {
        engine.add_sink(
            Box::new(self.clone()),
            EngineSinkConfig::sync_with_keyboard(),
        );
    }

    fn record(&self, colors: &[Rgb], brightness: u8) -> bool {
        self.writes
            .lock()
            .unwrap()
            .push((colors.to_vec(), brightness));
        self.failures_left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_err()
    }

    fn count(&self) -> usize {
        self.writes.lock().unwrap().len()
    }

    fn last(&self) -> (Vec<Rgb>, u8) {
        self.writes.lock().unwrap().last().unwrap().clone()
    }
}

impl LightingTransportSink for Recorder {
    fn device_id(&self) -> &str {
        self.id
    }
    fn kind(&self) -> Kind {
        self.kind
    }
    fn led_count(&self) -> usize {
        match self.kind {
            Kind::PerKeyKeyboard => FRAME_CELL_COUNT,
            Kind::LightBar | Kind::ZoneKeyboard => 4,
            _ => 1,
        }
    }
    fn max_target_fps(&self) -> u32 {
        60
    }
    fn supports_hardware_effects(&self) -> bool {
        false
    }
    fn apply_frame(&mut self, cells: &[Rgb], brightness: u8) -> bool {
        self.record(cells, brightness)
    }
    fn apply_static(&mut self, colors: &[Rgb], brightness: u8) -> bool {
        self.record(colors, brightness)
    }
    fn apply_hardware_effect(&mut self, _: i32, _: Rgb, _: u8, _: u8, _: i32, _: bool) -> bool {
        false
    }
}

// A worker can outlive the tick's 5 ms acknowledgement budget. Collect late
// acknowledgements at the same logical instant, without advancing the effect.
fn deliver(engine: &mut UnifiedLightingEngine, delta: f64, expected: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut sent = engine.step_once(delta).frames_sent;
    while sent < expected {
        assert!(
            Instant::now() < deadline,
            "{sent}/{expected} deliveries completed"
        );
        std::thread::yield_now();
        sent += engine.step_once(0.0).frames_sent;
    }
    assert_eq!(sent, expected);
}

fn finish_failure(engine: &mut UnifiedLightingEngine, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while engine.sink_health(id).unwrap().in_flight {
        assert!(Instant::now() < deadline, "{id} did not finish");
        std::thread::yield_now();
    }
    // Drain the completion if the result arrived after the initial tick.
    engine.step_once(0.0);
}

#[test]
fn default_mode_and_fn_brightness_rungs_preserve_saved_device_choices() {
    let defaults = LightingSection::default();
    assert_eq!(defaults.keyboard.effect_tag, "MODE");
    assert_eq!(defaults.keyboard.preset_theme, "Mode");
    assert_eq!(defaults.cover.mode, 4);
    assert_eq!(defaults.mode_brightness, 100);
    assert!(defaults.devices.is_empty());
    assert!(ModeKeyLighting::is_follow_mode(
        DeviceLightingConfig::default().mode
    ));
    let palette = ModeKeyLighting::only_custom_overrides(&HashMap::from([
        ("04".into(), "#2e09d0".into()),
        ("5".into(), "123456".into()),
        ("ff".into(), "#111111".into()),
    ]));
    assert_eq!(palette, HashMap::from([("05".into(), "#123456".into())]));
    assert_eq!(BrightnessSteps::next(60, false), 50);
    assert_eq!(BrightnessSteps::next(24, true), 25);
    assert_eq!(BrightnessSteps::next(37, false), 25);
}

#[test]
fn follow_mode_resolves_active_mode_palette_and_leaves_other_profiles_alone() {
    use std::collections::BTreeMap;
    let follow = DeviceLightingConfig {
        brightness: 40,
        ..DeviceLightingConfig::default()
    };
    let resolved = resolve_follow_mode_for_apply(&follow, 0x01, &BTreeMap::new());
    assert_eq!(resolved.color_hex, "#00AEC7");
    assert_eq!(resolved.brightness, 40);
    assert!((0..4).all(|i| resolved.led_colors[&i] == "#00AEC7"));

    let custom = BTreeMap::from([("05".to_owned(), "#123456".to_owned())]);
    let turbo = resolve_follow_mode_for_apply(&follow, 0x05, &custom);
    assert_eq!(turbo.color_hex, "#123456");
    assert!((0..4).all(|i| turbo.led_colors[&i] == "#123456"));
    let eco = resolve_follow_mode_for_apply(&follow, 0x06, &custom);
    assert_eq!(eco.color_hex, "#10FF10");

    let fixed = DeviceLightingConfig {
        mode: 1,
        color_hex: "#ABCDEF".into(),
        ..DeviceLightingConfig::default()
    };
    assert_eq!(resolve_follow_mode_for_apply(&fixed, 0x05, &custom), fixed);
    let off = DeviceLightingConfig {
        enabled: false,
        ..DeviceLightingConfig::default()
    };
    assert_eq!(resolve_follow_mode_for_apply(&off, 0x05, &custom), off);
    let animated = DeviceLightingConfig {
        software_effect_id: Some("custom_animation".into()),
        ..follow
    };
    assert_eq!(resolve_follow_mode_for_apply(&animated, 0x05, &custom), animated);
}

#[test]
fn shared_mode_palette_and_brightness_reach_all_followers_but_leave_static_alone() {
    let mut engine = UnifiedLightingEngine::new();
    let followers = [
        Recorder::new("mode-keyboard", Kind::ZoneKeyboard),
        Recorder::new("mode-cover", Kind::CoverLogo),
        Recorder::new("mode-base", Kind::CoverLogo),
        Recorder::new("mode-bar", Kind::LightBar),
        Recorder::new("mode-key", Kind::ModeKey),
    ];
    for sink in &followers {
        sink.attach(&mut engine);
    }
    let fixed = Recorder::new("fixed", Kind::LightBar);
    let mut config = EngineSinkConfig::default();
    config.base.sync_mode = LightingSinkSyncMode::IndependentStatic;
    config.base.static_color = Rgb::new(17, 17, 17);
    config.base.brightness_percent = Some(22);
    engine.add_sink(Box::new(fixed.clone()), config);
    engine.start();
    engine.set_brightness_percent(40);
    engine.settings_mut().color =
        rgb_parse_hex(&ModeKeyLighting::shared_color_for(None, 5)).unwrap();
    deliver(&mut engine, 0.1, 6);
    let palette = HashMap::from([("05".into(), "#123456".into())]);
    engine.settings_mut().color =
        rgb_parse_hex(&ModeKeyLighting::shared_color_for(Some(&palette), 5)).unwrap();
    engine.set_brightness_percent(25);
    deliver(&mut engine, 0.1, 5);
    for sink in followers {
        let writes = sink.writes.lock().unwrap();
        assert_eq!(writes.len(), 2);
        for ((cells, level), expected, brightness) in [
            (&writes[0], Rgb::new(199, 0, 255), 40),
            (&writes[1], Rgb::new(18, 52, 86), 25),
        ] {
            assert_eq!(FrameProjection::average_active_color(cells), expected);
            assert_eq!(*level, brightness);
        }
    }
    assert_eq!(fixed.count(), 1);
    assert_eq!(fixed.last(), (vec![Rgb::new(17, 17, 17)], 22));
}

#[test]
fn synchronized_effect_delivers_the_same_changing_frame_to_keyboard_bar_and_logo() {
    let mut engine = UnifiedLightingEngine::new();
    let sinks = [
        Recorder::new("sync-keys", Kind::PerKeyKeyboard),
        Recorder::new("sync-bar", Kind::LightBar),
        Recorder::new("sync-logo", Kind::CoverLogo),
    ];
    for sink in &sinks {
        sink.attach(&mut engine);
    }
    engine.set_effect(EffectRegistry::create("rainbow").unwrap());
    engine.set_brightness_percent(75);
    engine.start();
    for delta in [0.1, 0.35] {
        deliver(&mut engine, delta, 3);
        let frame = engine.latest_frame().cells();
        assert!(frame.iter().any(|&c| c != Rgb::BLACK));
        for sink in &sinks {
            assert_eq!(sink.last(), (frame.to_vec(), 75));
        }
    }
    let history = sinks[0].writes.lock().unwrap();
    assert_ne!(history[0], history[1]);
}

#[test]
fn failing_logo_backs_off_while_keyboard_keeps_receiving_new_frames() {
    let mut engine = UnifiedLightingEngine::new();
    let logo = Recorder::new("failure-logo", Kind::CoverLogo);
    logo.failures_left.store(1, Ordering::Relaxed);
    let keys = Recorder::new("healthy-keys", Kind::ZoneKeyboard);
    logo.attach(&mut engine);
    keys.attach(&mut engine);
    engine.start();
    deliver(&mut engine, 0.0, 1);
    finish_failure(&mut engine, logo.id);
    assert_eq!(engine.sink_health(logo.id).unwrap().consecutive_failures, 1);
    engine.settings_mut().color = Rgb::new(255, 17, 34);
    deliver(&mut engine, 0.025, 1);
    assert_eq!((logo.count(), keys.count()), (1, 2));
    deliver(&mut engine, 0.030, 1);
    assert_eq!(logo.last(), keys.last());
    assert_eq!(engine.sink_health(logo.id).unwrap().consecutive_failures, 0);
}

#[test]
fn idle_is_written_once_and_only_a_valid_key_reasserts_synced_brightness() {
    let mut engine = UnifiedLightingEngine::new();
    let keys = Recorder::new("idle-keys", Kind::ZoneKeyboard);
    let cover = Recorder::new("idle-cover", Kind::CoverLogo);
    keys.attach(&mut engine);
    cover.attach(&mut engine);
    engine.set_idle_timeout_seconds(60);
    engine.set_brightness_percent(80);
    engine.start();
    deliver(&mut engine, 0.1, 2);
    engine.set_idle_dimmed(true);
    deliver(&mut engine, 0.1, 2);
    for sink in [&keys, &cover] {
        let (colors, bri) = sink.last();
        assert_eq!(bri, 0);
        assert!(!colors.is_empty() && colors.iter().all(|&c| c == Rgb::BLACK));
    }
    engine.notify_key_press(FRAME_CELL_COUNT);
    engine.set_idle_dimmed(true);
    assert!(engine.is_idle_dimmed());
    assert_eq!(engine.step_once(120.0).frames_sent, 0);
    engine.notify_key_press(KeyMap::find("W").unwrap().cell);
    assert!(!engine.is_idle_dimmed());
    deliver(&mut engine, 0.1, 2);
    for sink in [&keys, &cover] {
        let writes = sink.writes.lock().unwrap();
        assert_eq!(writes.len(), 3);
        assert_eq!(writes[0].1, 80);
        assert_eq!(writes[0], writes[2]);
    }
}

#[test]
fn continuous_software_effect_reasserts_timeout_suppression_after_resume() {
    let mut engine = UnifiedLightingEngine::new();
    engine.set_effect(EffectRegistry::create("rainbow").unwrap());
    engine.set_idle_timeout_seconds(60);
    engine.start();
    assert!(engine.is_hardware_timeout_suppressed());
    engine.suspend();
    assert!(!engine.is_hardware_timeout_suppressed());
    engine.set_idle_timeout_seconds(45);
    engine.start();
    assert!(engine.is_hardware_timeout_suppressed());
    engine.set_idle_dimmed(true);
    engine.set_idle_timeout_seconds(0);
    assert!(!engine.is_idle_dimmed());
    assert!(!engine.is_hardware_timeout_suppressed());
    engine.set_idle_timeout_seconds(60);
    assert!(engine.is_hardware_timeout_suppressed());
    engine.set_effect(Box::new(StaticEffect));
    assert!(!engine.is_hardware_timeout_suppressed());
}

#[test]
fn second_suspend_cancels_retry_and_next_resume_applies_only_the_new_selection() {
    let mut engine = UnifiedLightingEngine::new();
    let sink = Recorder::new("resume-keys", Kind::ZoneKeyboard);
    sink.attach(&mut engine);
    engine.settings_mut().color = Rgb::new(0xab, 0xcd, 0xef);
    engine.set_brightness_percent(40);
    engine.start();
    deliver(&mut engine, 0.1, 1);
    engine.suspend();
    sink.failures_left.store(1, Ordering::Relaxed);
    engine.start();
    engine.step_once(0.1);
    finish_failure(&mut engine, sink.id);
    assert_eq!(sink.count(), 2);
    engine.suspend();
    assert_eq!(engine.step_once(30.0).min_next_retry_at, None);
    assert_eq!(sink.count(), 2);
    engine.settings_mut().color = Rgb::new(0xff, 0x11, 0x22);
    engine.start();
    deliver(&mut engine, 0.0, 1);
    engine.step_once(30.0);
    assert_eq!(sink.count(), 3);
    let (frame, level) = sink.last();
    assert_eq!(
        (FrameProjection::average_active_color(&frame), level),
        (Rgb::new(255, 17, 34), 40)
    );
}

#[test]
fn resume_retries_until_success_then_reapplies_unchanged_color_only_after_invalidation() {
    let mut engine = UnifiedLightingEngine::new();
    let sink = Recorder::new("resume-bar", Kind::LightBar);
    sink.attach(&mut engine);
    engine.start();
    deliver(&mut engine, 0.0, 1);
    engine.suspend();
    sink.failures_left.store(2, Ordering::Relaxed);
    engine.start();
    for (attempt, delta) in [(1, 0.0), (2, 0.06)] {
        engine.step_once(delta);
        finish_failure(&mut engine, sink.id);
        assert_eq!(
            engine.sink_health(sink.id).unwrap().consecutive_failures,
            attempt
        );
    }
    deliver(&mut engine, 0.11, 1);
    assert_eq!(engine.step_once(30.0).min_next_retry_at, None);
    assert_eq!(sink.count(), 4);
    engine.invalidate_all_sinks();
    deliver(&mut engine, 0.0, 1);
    let writes = sink.writes.lock().unwrap();
    assert_eq!(writes.len(), 5);
    assert!(writes.iter().all(|write| write == &writes[0]));
}

// LightingDirectionAndDiscoveryTests and Ph1672LogoLightingTests.
#[test]
fn direction_options_match_the_descriptor_and_encode_native_oem_order() {
    let directions = LightingModeInfo::directions_for_flags;
    assert_eq!(
        directions(Hid::direction_flags(7, true)),
        [(0, "Left"), (1, "Right"), (2, "Up"), (3, "Down")]
    );
    assert_eq!(
        directions(Hid::direction_flags(8, true)),
        [(0, "Left"), (1, "Right")]
    );
    assert_eq!(directions(8), [(4, "Horizontal"), (5, "Vertical")]);
    assert!(directions(Hid::direction_flags(7, false)).is_empty());
    assert!(directions(Hid::direction_flags(4, true)).is_empty());
    assert_eq!(
        [0, 1, 2, 3, 4, 5].map(|d| Hid::native_direction(d).unwrap()),
        [2, 1, 3, 4, 5, 6]
    );
    for direction in [-1, 6] {
        assert!(Hid::native_direction(direction).is_err());
        assert!(
            validate_device_lighting_config(&DeviceLightingConfig {
                direction: Some(direction),
                ..Default::default()
            })
            .is_err()
        );
    }
}

fn device(id: &str, name: &str, kind: &str, count: i32) -> LightingDeviceInfo {
    let leds = (0..count)
        .map(|index| LightingLedInfo {
            index,
            name: if count == 26 {
                char::from(b'A' + index as u8).to_string()
            } else {
                format!("LED {index}")
            },
        })
        .collect();
    LightingDeviceInfo {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        leds,
        modes: vec![],
        details: String::new(),
    }
}

#[test]
fn ph1672_discovery_keeps_cover_base_keyboard_and_rear_bar_in_stable_order() {
    let mut devices = vec![
        device("acer-ec-rear", "Rear lightbar", "LightBar", 7),
        device("acer-ec-baselogo", "Base Logo", "Logo", 1),
        device("usb:darfonba51", "Cover Logo", "Logo", 3),
        device("usb:sunrex666a", "Keyboard", "Keyboard", 26),
        device("acer-ec-keyboard", "Keyboard", "Keyboard", 4),
        device("acer-hid-83", "Cover Logo", "Logo", 1),
    ];
    let unique = LightingDeviceInfo::unique_targets(devices.clone());
    assert_eq!(
        unique.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        [
            "usb:sunrex666a",
            "usb:darfonba51",
            "acer-ec-baselogo",
            "acer-ec-rear"
        ]
    );
    assert!(unique[0].has_named_keys());
    assert!(unique[1].is_cover_logo() && !unique[1].is_base_logo());
    assert!(unique[2].is_base_logo() && !unique[2].is_cover_logo());
    assert!(unique[3].is_light_bar());
    devices.reverse();
    assert_eq!(LightingDeviceInfo::unique_targets(devices), unique);
    for (model, base) in [
        ("Predator PH16-72", true),
        ("Predator PH18-72", true),
        ("Predator PH16-71", false),
        ("Predator PHN16S-71", false),
    ] {
        assert_eq!(Ec::is_base_logo_model(Some(model)), base);
    }
}

#[test]
fn discovery_deduplicates_hotkeys_and_front_bars_without_dropping_rear_bar() {
    let mut devices = vec![
        device("acer-hid-z-65", "Mode Key", "Hotkey", 1),
        device("acer-hid-a-64", "Turbo Key", "Hotkey", 1),
        device("acer-ec-front", "Front lightbar", "LightBar", 4),
        device("acer-hid-a-22", "Front Lightbar", "LightBar", 4),
        device("acer-ec-rear", "Rear lightbar", "LightBar", 7),
        device("acer-hid-a-21", "Keyboard", "Keyboard", 4),
    ];
    let expected = LightingDeviceInfo::unique_targets(devices.clone());
    assert_eq!(
        expected.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        [
            "acer-hid-a-21",
            "acer-ec-rear",
            "acer-hid-a-22",
            "acer-hid-z-65"
        ]
    );
    for _ in 0..devices.len() {
        devices.rotate_left(1);
        assert_eq!(
            LightingDeviceInfo::unique_targets(devices.clone()),
            expected
        );
    }
}

#[test]
fn key_bridge_matches_iso_media_and_predator_scan_codes() {
    let media = Some("Media Next Track");
    assert_eq!(OemKeyBridge::to_keymap_label(media), Some("Next"));
    assert_eq!(
        OemKeyBridge::cell_for_oem_key_name(media, -1),
        KeyMap::find("Next").unwrap().cell as i32
    );
    for (scan, extended, vk, label) in [
        (0x56, false, 0, "Z"),
        (0x36, true, 0, "RShift"),
        (0x20, true, 0, "Next"),
        (0x2e, true, 0, "Prev"),
        (0x30, true, 0, "Play"),
        (0x75, true, 0, "Predator"),
        (0, false, 0xad, "Next"),
        (0, false, 0xae, "Prev"),
        (0, false, 0xaf, "Play"),
        (0, false, 0xe2, "Z"),
    ] {
        assert_eq!(
            ScanCodes::cell_for_with_vk(scan, extended, vk),
            Some(KeyMap::find(label).unwrap().cell),
            "{label}"
        );
    }
}

#[derive(Debug, Default)]
struct Clock(AtomicU64);
impl DeviceTiming for Clock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
    fn sleep(&self, duration: Duration) {
        self.0
            .fetch_add(duration.as_millis() as u64, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
struct EcLog {
    calls: Mutex<Vec<(String, EcWmiPayload)>>,
    psee: AtomicU8,
}
impl EcWmiTransport for EcLog {
    fn invoke(&self, method: &str, input: EcWmiPayload) -> Result<u64, LightingDeviceError> {
        self.calls.lock().unwrap().push((method.into(), input));
        Ok(0)
    }
    fn get_backlight(&self, _: Option<u32>) -> Result<Option<Vec<u8>>, LightingDeviceError> {
        Ok(None)
    }
    fn invoke_sys_info(&self, _: u32) -> Result<(), LightingDeviceError> {
        Ok(())
    }
    fn read_logo(&self, method: &str) -> Result<Option<u64>, LightingDeviceError> {
        // Correct static behavior but stale firmware color, even on retry.
        Ok(Some(if method == "GetGamingLEDBehavior" {
            1
        } else {
            0xdead_beef
        }))
    }
}
impl PhysicalMemoryByteAccess for EcLog {
    fn read_physical_byte(&self, addr: u64) -> Option<u8> {
        assert_eq!(addr, Ec::CLUBMAN_PSEE_PHYSICAL_ADDRESS);
        Some(self.psee.load(Ordering::Relaxed))
    }
    fn write_physical_byte(&self, addr: u64, value: u8) -> bool {
        assert_eq!(addr, Ec::CLUBMAN_PSEE_PHYSICAL_ADDRESS);
        self.psee.store(value, Ordering::Relaxed);
        true
    }
}

impl EcLog {
    fn base_logo(self: &Arc<Self>, verify: bool) -> Arc<AcerEcLightingDevice> {
        Arc::new(
            AcerEcLightingDevice::new(
                AcerEcLightingCapabilities {
                    major: 2,
                    minor: 92,
                    keyboard: true,
                    lightbars: true,
                    keyboard_zone_count: 0,
                },
                AcerEcLightingDevice::BASE_LOGO_SIDE_SELECTOR,
                1,
                EcWmiSchema::default(),
                self.clone(),
                Some(self.clone()),
                verify,
                verify,
                Some(Arc::new(Clock::default())),
            )
            .unwrap(),
        )
    }
}

#[test]
fn base_logo_maps_built_ins_to_behavior_opcodes_and_resets_cached_static_behavior() {
    let log = Arc::new(EcLog::default());
    let logo = log.base_logo(false);
    let mut sink = AcerEcTransportSink::new(logo.clone(), None);
    assert_eq!(sink.device_id(), "acer-ec-baselogo");
    assert_eq!((sink.kind(), sink.led_count()), (Kind::CoverLogo, 1));
    for (effect, payload, behavior) in [
        (BuiltInEffect::Static, 0x0000_004b_1e14_0a01, 0x10001),
        (BuiltInEffect::Breathing, 0x0000_054b_1e14_0a01, 0x30001),
        (BuiltInEffect::Wave, 0x0000_054b_0000_0001, 0x40001),
    ] {
        assert!(sink.apply_hardware_effect(effect as i32, Rgb::new(10, 20, 30), 50, 75, 0, false));
        let calls = std::mem::take(&mut *log.calls.lock().unwrap());
        assert_eq!(
            calls,
            [
                ("SetGamingLEDColor".into(), EcWmiPayload::U64(payload)),
                ("SetGamingLEDBehavior".into(), EcWmiPayload::U64(behavior))
            ]
        );
    }
    logo.apply_frame_colors(&[0x112233], 60).unwrap();
    logo.apply_frame_colors(&[0x445566], 60).unwrap();
    assert_eq!(log.calls.lock().unwrap().len(), 3);
    log.calls.lock().unwrap().clear();
    logo.reset_platform_enablement_verification();
    assert!(log.calls.lock().unwrap().is_empty());
    logo.apply_frame_colors(&[0x010203], 50).unwrap();
    assert_eq!(
        *log.calls.lock().unwrap(),
        [
            (
                "SetGamingLEDColor".into(),
                EcWmiPayload::U64(0x0032_0102_0301)
            ),
            ("SetGamingLEDBehavior".into(), EcWmiPayload::U64(0x10001))
        ]
    );
}

#[test]
fn base_logo_failed_verification_retries_once_and_restores_only_owned_psee_bits() {
    for initial in [0xa5, 0xb5] {
        let log = Arc::new(EcLog::default());
        log.psee.store(initial, Ordering::Relaxed);
        let logo = log.base_logo(true);
        assert!(logo.apply_colors(&[0xc7ae00], 80).is_err());
        let calls = log.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[..2], calls[2..]);
        assert_eq!(calls[0].1, EcWmiPayload::U64(0x0050_c7ae_0001));
        assert_eq!(log.psee.load(Ordering::Relaxed), initial);
        logo.dispose();
        assert_eq!(log.psee.load(Ordering::Relaxed), initial);
    }
}

#[test]
fn three_zone_ec_sink_projects_each_color_then_switches_to_native_wave() {
    let log = Arc::new(EcLog::default());
    let device = AcerEcLightingDevice::new(
        AcerEcLightingCapabilities {
            major: 1,
            minor: 0,
            keyboard: true,
            lightbars: false,
            keyboard_zone_count: 3,
        },
        0,
        3,
        EcWmiSchema::default(),
        log.clone(),
        None,
        false,
        false,
        Some(Arc::new(Clock::default())),
    )
    .unwrap();
    let mut sink = AcerEcTransportSink::new(Arc::new(device), None);
    assert_eq!(
        (sink.kind(), sink.led_count(), sink.max_target_fps()),
        (Kind::ZoneKeyboard, 3, 10)
    );
    let mut frame = [Rgb::BLACK; FRAME_CELL_COUNT];
    ZoneLayout::spread(
        &[
            Rgb::new(255, 0, 0),
            Rgb::new(0, 255, 0),
            Rgb::new(0, 0, 255),
        ],
        &mut frame,
        3,
    );
    assert!(sink.apply_frame(&frame, 80));
    let calls = std::mem::take(&mut *log.calls.lock().unwrap());
    let colors: Vec<_> = calls
        .iter()
        .filter(|(m, _)| m == "SetGamingRgbKb")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(
        colors,
        [0xff01, 0xff0002, 0xff000004].map(EcWmiPayload::U64)
    );
    assert!(sink.apply_hardware_effect(
        BuiltInEffect::Wave as i32,
        Rgb::new(10, 20, 30),
        50,
        75,
        1,
        false
    ));
    assert_eq!(
        *log.calls.lock().unwrap(),
        [(
            "SetGamingKBBacklight".into(),
            EcWmiPayload::Bytes(Ec::create_keyboard_mode(3, 5, 75, 1, 10, 20, 30).to_vec())
        )]
    );
}

// LightingIntegrationTests and the Darfon and ENEK transport cases.
#[derive(Debug, Default)]
struct HidLog {
    features: Vec<Vec<u8>>,
    outputs: usize,
    opens: usize,
    closes: usize,
    fail_at: Option<usize>,
}

#[derive(Clone, Debug)]
struct FakeHid {
    meta: HidCollectionMetadata,
    log: Arc<Mutex<HidLog>>,
}

impl HidTransportOpener for FakeHid {
    fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError> {
        Ok(vec![self.meta.path.clone()])
    }
    fn inspect_collection(
        &self,
        path: &str,
    ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError> {
        assert_eq!(path, self.meta.path);
        Ok(Some(self.meta.clone()))
    }
    fn open_collection(
        &self,
        path: &str,
        _: bool,
    ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError> {
        assert_eq!(path, self.meta.path);
        self.log.lock().unwrap().opens += 1;
        Ok(Box::new(self.clone()))
    }
}
impl HidReportTransport for FakeHid {
    fn path(&self) -> &str {
        &self.meta.path
    }
    fn get_feature(&mut self, _: &mut [u8]) -> Result<(), LightingDeviceError> {
        Err(LightingDeviceError::Io("unreadable attributes".into()))
    }
    fn set_feature(&mut self, report: &[u8]) -> Result<(), LightingDeviceError> {
        let mut log = self.log.lock().unwrap();
        log.features.push(report.to_vec());
        if log.fail_at == Some(log.features.len()) {
            return Err(LightingDeviceError::Io(
                "injected feature write failure".into(),
            ));
        }
        Ok(())
    }
    fn write_output(&mut self, report: &[u8]) -> Result<usize, LightingDeviceError> {
        self.log.lock().unwrap().outputs += 1;
        Ok(report.len())
    }
    fn close(&mut self) {
        self.log.lock().unwrap().closes += 1;
    }
}

fn darfon_controller() -> (OemLightingController, Arc<Mutex<HidLog>>) {
    let hid = FakeHid {
        meta: HidCollectionMetadata {
            path: r"\\?\hid#vid_0d62&pid_ba51#col01".into(),
            vendor_id: 0x0d62,
            product_id: 0xba51,
            usage_page: 0xff01,
            output_report_len: 65,
            feature_report_len: 9,
            ..Default::default()
        },
        log: Default::default(),
    };
    let log = hid.log.clone();
    let controller = OemLightingController::new(LightingControllerBackends {
        hid_opener: Some(Arc::new(hid)),
        timing: Some(Arc::new(Clock::default())),
        ..Default::default()
    });
    (controller, log)
}

#[test]
fn editor_profile_round_trip_drives_controller_created_sink_and_reasserts_after_resume() {
    let (controller, log) = darfon_controller();
    let devices = controller.discover(false).unwrap();
    assert_eq!(devices.len(), 1);
    assert!(devices[0].is_cover_logo());
    let mut sinks = controller.create_lighting_sinks(None, None).unwrap();
    assert_eq!(sinks.len(), 1);
    let sink = sinks.pop().unwrap();
    assert_eq!((sink.kind(), sink.led_count()), (Kind::CoverLogo, 3));
    assert_eq!(log.lock().unwrap().outputs, 0);
    let profile = LightingProfile {
        name: "Desk".into(),
        color: "FF0000".into(),
        brightness: Some(100),
        ..Default::default()
    };
    let restored = profile_from_doc(&profile_to_doc(&profile));
    let mut engine = UnifiedLightingEngine::new();
    restored.apply_to(&mut engine, &PaintedEffect::new(), |_| None);
    engine.add_sink(sink, EngineSinkConfig::sync_with_keyboard());
    engine.start();
    deliver(&mut engine, 0.1, 1);
    let first = log.lock().unwrap().features.clone();
    assert_eq!(first.len(), 4);
    assert_eq!(first[0], [0, 8, 1, 1, 5, 100, 1, 0, 0x8b]);
    assert_eq!(first[1], [0, 0x14, 1, 1, 255, 0, 0, 3, 0xe7]);
    assert_eq!(first[3], [0, 0x14, 1, 3, 255, 0, 0, 3, 0xe5]);
    engine.suspend();
    controller.reassert_platform_enablement();
    assert_eq!(log.lock().unwrap().outputs, 1);
    assert_eq!(log.lock().unwrap().features, first);
    engine.start();
    deliver(&mut engine, 0.1, 1);
    let log = log.lock().unwrap();
    assert_eq!(log.outputs, 2);
    assert_eq!(log.features[4..], first);
}

#[test]
fn partial_darfon_segment_failure_forces_header_and_full_repaint_on_next_frame() {
    let (controller, log) = darfon_controller();
    let mut sink = controller
        .create_lighting_sinks(None, None)
        .unwrap()
        .pop()
        .unwrap();
    let frame = [Rgb::new(0, 0, 255); FRAME_CELL_COUNT];
    log.lock().unwrap().fail_at = Some(3);
    assert!(!sink.apply_frame(&frame, 75));
    assert_eq!(log.lock().unwrap().features.len(), 3);
    assert!(sink.apply_frame(&frame, 75));
    let log = log.lock().unwrap();
    assert_eq!(log.features.len(), 7);
    assert_eq!(log.features[..3], log.features[3..6]);
    assert_eq!(log.features[6], [0, 0x14, 1, 3, 0, 0, 255, 3, 0xe5]);
}

#[test]
fn darfon_hardware_modes_match_captured_command_pairs_and_reject_bad_segments() {
    for (mode, command, header) in [
        (
            3,
            [0, 0x14, 3, 0, 0, 0, 0, 2, 0xe6],
            [0, 8, 0, 3, 5, 100, 8, 4, 0x7f],
        ),
        (
            5,
            [0, 0x14, 8, 0, 0, 0, 0, 2, 0xe1],
            [0, 8, 0, 8, 5, 100, 8, 1, 0x7d],
        ),
    ] {
        let (mut a, mut b) = ([0; 9], [0; 9]);
        Darfon::write_mode_reports(mode, 255, &mut a, &mut b).unwrap();
        assert_eq!((a, b), (command, header));
    }
    for segment in [0, 4] {
        assert!(Darfon::write_segment_color_report(&mut [0; 9], segment, 0, 0, 0).is_err());
    }
}

fn candidate(path: &str, targets: &[u8]) -> EnekCollectionCandidate {
    EnekCollectionCandidate {
        path: path.into(),
        usage_page: 0xff5a,
        feature_report_byte_length: 11,
        has_report_a4: true,
        advertised_targets: targets.iter().copied().collect(),
    }
}

#[test]
fn legacy_enek_collection_is_a_fallback_per_target_regardless_of_enumeration_order() {
    let legacy = candidate("col01", &[]);
    let explicit = candidate("col02", &[0x21, 0x65]);
    let logo = candidate("col03", &[0x83]);
    let selected = Enek::select_target_collections(std::slice::from_ref(&legacy));
    assert_eq!(selected.keyboard.as_ref(), Some(&legacy));
    assert_eq!(selected.cover_logo.as_ref(), Some(&legacy));
    let mut candidates = [legacy.clone(), explicit.clone(), logo.clone()];
    for _ in 0..3 {
        let selected = Enek::select_target_collections(&candidates);
        assert_eq!(selected.keyboard.as_ref(), Some(&explicit));
        assert_eq!(selected.cover_logo.as_ref(), Some(&logo));
        candidates.rotate_left(1);
    }
    let mixed = Enek::select_target_collections(&[legacy.clone(), explicit.clone()]);
    assert_eq!(mixed.keyboard, Some(explicit));
    assert_eq!(mixed.cover_logo, Some(legacy));
}

#[test]
fn enek_rejects_ambiguous_mode_key_only_and_malformed_collections_before_usb_fallback() {
    let mut candidates = vec![
        EnekCollectionCandidate {
            usage_page: 0xff00,
            ..candidate("col01", &[])
        },
        EnekCollectionCandidate {
            feature_report_byte_length: 64,
            ..candidate("col02", &[0x21])
        },
        EnekCollectionCandidate {
            has_report_a4: false,
            ..candidate("col03", &[0x21])
        },
        candidate("col04", &[0x65]),
    ];
    let rejected = Enek::select_target_collections(&candidates);
    assert!(rejected.keyboard.is_none() && rejected.cover_logo.is_none());
    candidates.push(candidate("col05", &[0x65, 0x83]));
    let selected = Enek::select_target_collections(&candidates);
    assert!(selected.keyboard.is_none());
    assert_eq!(selected.cover_logo.unwrap().path, "col05");
}

#[test]
fn enek_feature_caps_ignore_truncated_entries_and_other_usage_pages() {
    let mut value = [0; 72];
    value[..3].copy_from_slice(&[0x5a, 0xff, 0xa1]);
    let mut button = value;
    button[2] = 0xa4;
    assert_eq!(
        Enek::detect_feature_reports(&value, 1, &button, 1),
        (true, true)
    );
    assert_eq!(
        Enek::detect_feature_reports(&button, 1, &value, 1),
        (true, true)
    );
    button[0] = 0;
    assert_eq!(
        Enek::detect_feature_reports(&value[..71], 1, &button, 1),
        (false, false)
    );
}

#[test]
fn enek_mixed_batch_failure_is_reported_and_next_write_reopens_and_replays_all_zones() {
    let hid = Arc::new(FakeHid {
        meta: HidCollectionMetadata {
            path: r"\\?\hid#enek5130&col01".into(),
            usage_page: 0xff5a,
            feature_report_len: 11,
            has_report_a1: true,
            has_report_a4: true,
            ..Default::default()
        },
        log: Default::default(),
    });
    let client = EnekRgbClient::new(hid.clone(), Some(Arc::new(Clock::default())));
    let zones = [
        Rgb::new(255, 0, 0),
        Rgb::new(0, 255, 0),
        Rgb::new(0, 0, 255),
        Rgb::new(1, 2, 3),
    ];
    hid.log.lock().unwrap().fail_at = Some(2);
    assert!(!client.set_zone_colors(&zones, 75));
    let opens = {
        let log = hid.log.lock().unwrap();
        assert_eq!(log.features[0], [0xa4, 0x21, 2, 75, 0, 0, 255, 0, 0, 1, 0]);
        assert_eq!(log.features[1], [0xa4, 0x21, 2, 75, 0, 0, 0, 255, 0, 2, 0]);
        assert!(log.closes > 0);
        log.opens
    };
    assert!(client.set_zone_colors(&zones, 75));
    let log = hid.log.lock().unwrap();
    assert!(log.opens > opens);
    for (i, report) in log.features.last_chunk::<4>().unwrap().iter().enumerate() {
        assert_eq!((report[3], report[9]), (75, 1 << i));
        assert_eq!(report[6..9], [zones[i].r, zones[i].g, zones[i].b]);
    }
}

// AcerEcHidBacklightTests. The physical channel probe stays out of this suite.
#[test]
fn ec_backlight_encodes_little_endian_clamped_fields_and_zero_fills_reserved_bytes() {
    let get = Backlight::build_get_payload();
    assert_eq!(get.len(), 64);
    assert_eq!(get[..6], [0, 0xa0, 10, 0, 2, 2]);
    assert!(get[6..].iter().all(|&b| b == 0));
    for (brightness, timeout, expected) in [
        (100, 15, [100, 0, 15, 0]),
        (250, 300, [100, 0, 44, 1]),
        (-5, -1, [0; 4]),
        (1, i32::MAX, [1, 0, 255, 255]),
    ] {
        let set = Backlight::build_set_payload(brightness, timeout);
        assert_eq!(set[..8], [0, 0xa0, 10, 0, 1, 2, 1, 0]);
        assert_eq!(set[8..12], expected);
        assert!(set[12..].iter().all(|&b| b == 0));
    }
}

#[test]
fn ec_backlight_distinguishes_phn1673_status_set_ack_echo_and_error_replies() {
    let reply = [0, 0xe0, 10, 0, 0, 2, 1, 0, 100, 0, 20, 0, 255, 255];
    assert_eq!(
        Backlight::try_parse_status(&reply),
        Some(EcBacklightStatus {
            enabled: true,
            brightness: 100,
            timeout_seconds: 20
        })
    );
    for len in 0..12 {
        assert_eq!(Backlight::is_acknowledged(&reply[..len]), len >= 4);
        assert!(Backlight::try_parse_status(&reply[..len]).is_none());
    }
    let mut ack = reply;
    ack[4..].fill(255);
    assert!(Backlight::is_acknowledged(&ack));
    assert!(Backlight::try_parse_status(&ack).is_none());
    assert!(!Backlight::is_acknowledged(&Backlight::build_get_payload()));
    for (index, bad) in [(0, 15), (1, 0xa0), (2, 11), (3, 1), (5, 3)] {
        let mut invalid = reply;
        invalid[index] = bad;
        assert_eq!(Backlight::is_acknowledged(&invalid), index == 5);
        assert!(Backlight::try_parse_status(&invalid).is_none());
    }
}
