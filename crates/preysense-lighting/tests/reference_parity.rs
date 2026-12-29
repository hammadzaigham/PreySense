//! Hardware-free references from LightingFailureTests, LightingSyncEffectTests,
//! AllDeviceModeLightingTests and the non-WPF parts of LightingEditorUiTests.
use preysense_contracts::SubsystemLifecycleState;
use preysense_contracts::lighting::{LightingRgb as Rgb, LightingSinkKind};
use preysense_contracts::traits::LightingTransportSink;
use preysense_lighting::effects::{
    AnimationEffect, AnimationFrame, DissolveEffect, HardwareBreathingPreviewEffect,
    HardwareDiscoPreviewEffect, HardwareRipplePreviewEffect, HardwareSnakePreviewEffect,
    HardwareZoomPreviewEffect, KeyAnimation, StaticEffect,
};
use preysense_lighting::transports::{ModeKeyLighting, build_ec_modes};
use preysense_lighting::{
    Effect, EffectContext, EffectSettings, EngineSinkConfig, Frame, KeyMap, UnifiedLightingEngine,
    ZoneLayout, build_darfon_cover_logo_modes, build_ec_logo_modes,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct FailingSink {
    calls: Arc<AtomicUsize>,
    panic_on_frame: bool,
}

impl LightingTransportSink for FailingSink {
    fn device_id(&self) -> &str {
        if self.panic_on_frame {
            "throwing"
        } else {
            "failing"
        }
    }
    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::ZoneKeyboard
    }
    fn led_count(&self) -> usize {
        4
    }
    fn max_target_fps(&self) -> u32 {
        60
    }
    fn supports_hardware_effects(&self) -> bool {
        false
    }
    fn apply_frame(&mut self, _: &[Rgb], _: u8) -> bool {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.panic_on_frame {
            panic!("Simulated sink failure.");
        }
        false
    }
    fn apply_static(&mut self, _: &[Rgb], _: u8) -> bool {
        false
    }
    fn apply_hardware_effect(&mut self, _: i32, _: Rgb, _: u8, _: u8, _: i32, _: bool) -> bool {
        false
    }
}

fn check_failed_delivery(panic_on_frame: bool) {
    let calls = Arc::new(AtomicUsize::new(0));
    let sink = FailingSink {
        calls: calls.clone(),
        panic_on_frame,
    };
    let id = sink.device_id().to_owned();
    let mut engine = UnifiedLightingEngine::new();
    engine.set_effect(Box::new(StaticEffect));
    engine.add_sink(Box::new(sink), EngineSinkConfig::sync_with_keyboard());
    engine.start();
    assert_eq!(engine.step_once(0.016).frames_sent, 0);
    // The worker may complete after the render tick's 5 ms budget.
    let deadline = Instant::now() + Duration::from_secs(2);
    while engine.sink_health(&id).unwrap().in_flight {
        assert!(Instant::now() < deadline, "sink worker did not finish");
        std::thread::yield_now();
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    // Rust exposes per-device failure counts instead of exception text.
    assert_eq!(engine.sink_health(&id).unwrap().consecutive_failures, 1);
    engine.stop();
    assert_eq!(engine.lifecycle_state(), SubsystemLifecycleState::Stopped);
}

#[test]
fn failing_sink_records_error_without_crashing_engine() {
    check_failed_delivery(false);
    check_failed_delivery(true);
}

#[test]
fn device_mode_catalogs_offer_exactly_one_follow_mode() {
    for (device, modes) in [
        ("keyboard", build_ec_modes(true, 4)),
        ("hotkey", build_ec_modes(false, 1)),
        ("logo", build_ec_logo_modes()),
        ("cover logo", build_darfon_cover_logo_modes()),
        ("light bar", build_ec_modes(false, 8)),
    ] {
        assert_eq!(
            modes
                .iter()
                .filter(|m| ModeKeyLighting::is_follow_mode(m.value))
                .count(),
            1,
            "{device}"
        );
    }
}

#[test]
fn mode_palette_defaults_and_shared_overrides_reach_every_zone() {
    for (mode, expected) in [(4, "#2E09D0"), (5, "#C700FF")] {
        assert_eq!(ModeKeyLighting::get_zone_colors(mode, None), [expected; 4]);
    }
    let palette = HashMap::from([
        ("01".into(), "#123456".into()),
        ("04".into(), "#123456".into()),
        ("05".into(), "#123456".into()),
    ]);
    for mode in [1, 1, 4, 5] {
        assert_eq!(
            ModeKeyLighting::get_zone_colors(mode, Some(&palette)),
            ["#123456"; 4]
        );
    }
}

fn render(effect: &mut dyn Effect, time: f64, delta_time: f64) -> Frame {
    let mut frame = Frame::new();
    effect.render(
        &mut frame,
        &mut EffectContext {
            time,
            real_time: time,
            delta_time,
            settings: &EffectSettings {
                color: Rgb::new(0, 174, 199),
                color2: Rgb::new(255, 0, 128),
                speed: 1.0,
                auto_color: false,
                zone_count: 4,
                ..Default::default()
            },
            audio: None,
            presses: &[],
            screen: None,
        },
    );
    frame
}

#[test]
fn dissolve_advances_smoothly_through_turnarounds() {
    let mut effect = DissolveEffect;
    for start in [0.0, 5.0] {
        assert_ne!(
            render(&mut effect, start, 0.016),
            render(&mut effect, start + 0.35, 0.016),
            "time {start}"
        );
    }
}

fn zones(effect: &mut dyn Effect, time: f64) -> Vec<Rgb> {
    ZoneLayout::average(render(effect, time, 0.016).cells(), 4)
}

fn intensity(c: &Rgb) -> u16 {
    u16::from(c.r) + u16::from(c.g) + u16::from(c.b)
}

#[test]
fn hardware_zoom_expands_from_middle_and_changes_color() {
    let mut zoom = HardwareZoomPreviewEffect;
    let early = zones(&mut zoom, 0.35);
    assert!(intensity(&early[1]) > intensity(&early[0]));
    let peak = zones(&mut zoom, 1.0);
    assert_ne!(peak[0], Rgb::BLACK);
    assert_ne!(peak[1], zones(&mut zoom, 2.95)[1]);
}

#[test]
fn hardware_disco_lights_two_distinct_zones_and_varies_colors() {
    let mut disco = HardwareDiscoPreviewEffect;
    let mut masks = HashSet::new();
    let mut colors = HashSet::new();
    for step in 0..8 {
        let frame = zones(&mut disco, f64::from(step) * 0.4 + 0.05);
        let lit: Vec<_> = frame
            .iter()
            .enumerate()
            .filter_map(|(i, &c)| (c != Rgb::BLACK).then_some(i))
            .collect();
        assert_eq!(lit.len(), 2);
        assert_ne!(frame[lit[0]], frame[lit[1]]);
        colors.extend(lit.iter().map(|&i| frame[i]));
        masks.insert(lit);
    }
    assert!(masks.len() > 1);
    assert!(colors.len() > 3);
}

#[test]
fn hardware_breathing_changes_color_each_cycle_and_goes_dark_between_breaths() {
    let mut breathing = HardwareBreathingPreviewEffect;
    let mut colors = HashSet::new();
    for start in [0.0, 3.0, 6.0, 9.0] {
        assert_eq!(zones(&mut breathing, start)[0], Rgb::BLACK);
        let peak = zones(&mut breathing, start + 1.5);
        assert_ne!(peak[0], Rgb::BLACK);
        assert_eq!(peak[0], peak[3]);
        colors.insert(peak[0]);
    }
    assert_eq!(colors.len(), 4);
}

#[test]
fn hardware_snake_changes_color_only_after_return_sweep() {
    let mut snake = HardwareSnakePreviewEffect;
    let [outbound, back, next] = [0.35, 1.40, 2.45].map(|time| {
        zones(&mut snake, time)
            .into_iter()
            .max_by_key(intensity)
            .unwrap()
    });
    assert_ne!(outbound, Rgb::BLACK);
    assert_eq!(outbound, back);
    assert_ne!(outbound, next);
}

#[test]
fn hardware_ripple_varies_origin_then_spreads_to_all_zones() {
    let mut ripple = HardwareRipplePreviewEffect;
    let mut origins = HashSet::new();
    for cycle in 0..4 {
        let start = f64::from(cycle) * 1.65;
        let initial = zones(&mut ripple, start + 0.14);
        assert_eq!(initial.iter().filter(|&&c| c != Rgb::BLACK).count(), 1);
        origins.insert(initial.iter().position(|&c| c != Rgb::BLACK).unwrap());
        let spread = zones(&mut ripple, start + 1.07);
        assert!(!spread.contains(&Rgb::BLACK));
        assert!(spread.iter().any(|&c| c != spread[0]));
    }
    assert!(origins.len() > 1);
}

#[test]
fn animation_preview_advances_independently_of_live_playback() {
    let animation = KeyAnimation {
        name: "LiveIso".into(),
        music: None,
        frames: ["FF0000", "0000FF"]
            .map(|hex| AnimationFrame {
                hold: 0.5,
                fade: 0.0,
                keys: HashMap::from([("Esc".into(), hex.into())]),
            })
            .into(),
    };
    let compiled = Arc::new(animation.compile());
    let mut live = AnimationEffect::new();
    let mut preview = AnimationEffect::new();
    live.show(Some(compiled.clone()), -1, true);
    let esc = KeyMap::find("Esc").unwrap().cell;
    assert_eq!(
        render(&mut live, 0.0, 0.016).cells()[esc],
        Rgb::new(255, 0, 0)
    );
    preview.show(Some(compiled.clone()), -1, true);
    render(&mut preview, 0.0, 0.016);
    assert_eq!(
        render(&mut preview, 0.6, 0.6).cells()[esc],
        Rgb::new(0, 0, 255)
    );
    assert_eq!(preview.active_frame_index(), 1);
    assert_eq!(live.active_frame_index(), 0);
    assert!(std::ptr::eq(live.animation().unwrap(), compiled.as_ref()));
}

// Phn16s71HardwareValidationTests, section 4. Both descriptor discovery
// and report delivery terminate in memory.
mod phn16s71 {
    use super::*;
    use preysense_lighting::{
        AcerEcHidBacklight, EnekRgbClient, HidCollectionMetadata, HidReportTransport,
        HidTransportOpener, LightingDeviceError,
    };
    use std::sync::Mutex;

    const ENEK: &str = "hid#enek5130#col01";
    const BACKLIGHT: &str = "hid#1025174b&col03";

    #[derive(Debug, Default, Clone)]
    struct HidBus(Arc<Mutex<Vec<Vec<u8>>>>);

    impl HidTransportOpener for HidBus {
        fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError> {
            Ok(vec![ENEK.into(), BACKLIGHT.into()])
        }
        fn inspect_collection(
            &self,
            path: &str,
        ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError> {
            let keyboard = path == ENEK;
            Ok(Some(HidCollectionMetadata {
                path: path.to_owned(),
                usage_page: if keyboard { 0xff5a } else { 0xff05 },
                feature_report_len: if keyboard { 11 } else { 65 },
                has_report_a1: keyboard,
                has_report_a4: keyboard,
                ..Default::default()
            }))
        }
        fn open_collection(
            &self,
            path: &str,
            writable: bool,
        ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError> {
            Ok(Box::new(Collection {
                path: path.into(),
                bus: self.clone(),
                writable,
            }))
        }
    }

    #[derive(Debug)]
    struct Collection {
        path: String,
        bus: HidBus,
        writable: bool,
    }
    impl HidReportTransport for Collection {
        fn path(&self) -> &str {
            &self.path
        }
        fn get_feature(&mut self, report: &mut [u8]) -> Result<(), LightingDeviceError> {
            match (self.path(), report[0]) {
                (ENEK, 0xa1) => report[..4].copy_from_slice(&[0xa1, 2, 0x21, 0x83]),
                (BACKLIGHT, 0xa0) => {
                    report[..13].copy_from_slice(&[0xa0, 0, 0xe0, 10, 0, 0, 2, 1, 0, 75, 0, 30, 0])
                }
                _ => panic!("unexpected feature query"),
            }
            Ok(())
        }
        fn set_feature(&mut self, report: &[u8]) -> Result<(), LightingDeviceError> {
            assert!(self.writable);
            self.bus.0.lock().unwrap().push(report.to_vec());
            Ok(())
        }
        fn write_output(&mut self, _: &[u8]) -> Result<usize, LightingDeviceError> {
            panic!("expected feature reports only")
        }
    }

    #[test]
    fn enek_static_dynamic_logo_and_backlight_restore() {
        let bus = Arc::new(HidBus::default());
        let enek = EnekRgbClient::new(bus.clone(), None);
        let backlight = AcerEcHidBacklight::new(bus.clone(), None);
        let initial = backlight.try_get().unwrap();
        assert!(enek.is_available());
        let cyan = Rgb::new(0, 255, 255);
        assert!(enek.set_zone_colors(&[cyan; 4], 75));
        assert!(
            enek.set_dynamic_effect(1, Rgb::new(0, 180, 255), 75, 5, 1)
                .unwrap()
        );
        assert!(enek.set_logo_lighting(1, cyan, 75, 3));
        assert!(backlight.try_set(initial.brightness.into(), initial.timeout_seconds.into()));
        let reports = bus.0.lock().unwrap();
        assert_eq!(reports.len(), 5);
        assert_eq!(reports[0][5], 2);
        assert_eq!(reports[1], [0xa4, 0x21, 2, 75, 0, 0, 0, 255, 255, 15, 0]);
        assert_eq!(reports[2], [0xa4, 0x21, 4, 75, 5, 1, 0, 180, 255, 15, 0]);
        assert_eq!(reports[3], [0xa4, 0x83, 2, 75, 3, 0, 0, 255, 255, 1, 0]);
        assert_eq!(&reports[4][5..13], &[1, 2, 1, 0, 75, 0, 30, 0]);
    }
}

// LightingEditorUiTests: exercise the capabilities and frames consumed by
// the editor. Visibility, input and selections live in the application.
#[test]
fn three_and_four_zone_layouts_project_live_frames_and_offer_typing_effects() {
    use preysense_lighting::{EffectRegistry, FrameProjection, LaptopLayouts};
    let color = Rgb::new(12, 34, 56);
    for count in [3, 4] {
        let layout = LaptopLayouts::for_zone_count(None, count);
        assert!(layout.has_zones());
        assert_eq!(layout.zone_count(), count);
        let mut projected = vec![Rgb::BLACK; count];
        FrameProjection::project_to_leds(
            &[color; 128],
            LightingSinkKind::ZoneKeyboard,
            &mut projected,
        );
        assert_eq!(projected, vec![color; count]);
        let ids = EffectRegistry::ids_for_layout(layout);
        for id in ["nitro-type-ripple", "nitro-type-flash", "nitro-type-heat"] {
            assert!(ids.contains(&id));
            let effect = EffectRegistry::create(id).unwrap();
            assert!(effect.uses_keys(), "{id}");
        }
        for id in ["static", "nitro-sweep", "nitro-forest", "nitro-aurora"] {
            assert!(ids.contains(&id));
        }
    }
}

#[test]
fn darfon_wave_snake_and_ripple_round_trip_logical_modes() {
    use preysense_lighting::transports::{
        OemUsbKeyboardFamily::Darfon, OemUsbLightingProtocol as Usb,
    };
    let modes = Usb::get_editor_modes(Darfon, 0xba51).unwrap();
    for (name, id) in [("wave", 4), ("snake", 3), ("ripple", 88)] {
        let mode = modes
            .iter()
            .find(|mode| Usb::effect_key(&mode.name) == name)
            .unwrap();
        assert_eq!(mode.id, id);
        let wire = Usb::resolve_wire_mode_id(Darfon, 0xba51, id);
        assert_eq!(Usb::normalize_logical_mode_id(Darfon, 0xba51, wire), id);
    }
}

#[test]
fn base_and_cover_logo_color_and_speed_capabilities() {
    for (modes, expected) in [
        (
            build_ec_logo_modes(),
            [
                (1, "Static", true, false),
                (3, "Breathing", true, true),
                (4, "Neon", false, true),
            ],
        ),
        (
            build_darfon_cover_logo_modes(),
            [
                (1, "Static", true, false),
                (3, "Wave", false, false),
                (5, "Neon", false, false),
            ],
        ),
    ] {
        for (id, name, color, speed) in expected {
            let mode = modes.iter().find(|m| m.value == id).unwrap();
            assert_eq!(
                (mode.name.as_str(), mode.supports_color, mode.supports_speed),
                (name, color, speed)
            );
        }
    }
}

#[test]
fn dynamic_bar_exposes_color_for_wave_ripple_scanner_and_strobe() {
    let modes = build_ec_modes(false, 6);
    for (id, name) in [
        (3, "Rainbow"),
        (4, "Wave"),
        (5, "Ripple"),
        (6, "Scanner"),
        (7, "Strobe"),
    ] {
        let mode = modes.iter().find(|m| m.value == id).unwrap();
        assert_eq!(mode.name, name);
        assert_eq!(mode.supports_color, name != "Rainbow");
    }
    assert!(modes.iter().any(|m| m.value == -1 && m.supports_color));
}
