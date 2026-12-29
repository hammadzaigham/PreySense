//! Hardware, cooling, lighting, gaming, and overlay views (13 surfaces)
//! built on `preysense-ui`, `preysense-i18n`, and canonical `window_specs` /
//! `automation_ids`. Views emit typed `HwViewAction` events and never write
//! hardware or configuration files directly.

pub mod artwork_cache;
pub mod common;
pub mod controller_poll;
pub mod effect_thumbnail;
pub mod fan_curve;
pub mod fan_settings;
pub mod game_config;
pub mod game_discovery;
pub mod games;
pub mod host;
pub mod keyboard;
pub mod light_bar_artwork;
pub mod lighting_settings;
pub mod metrics;
pub mod mode_settings;
pub mod native_ec_stage_editor;
pub mod overlay_settings;
pub mod quick_gaming;
pub mod secondary_device_preview;
pub mod tuning_settings;
pub mod tuning_workspace;

pub use artwork_cache::{
    DecodedPortraitBitmap, PortraitArtworkCache, PortraitBitmapDecoder, WicBitmapDecoder,
};
pub use common::{
    HwViewAction, HwViewContext, HwViewSurface, LightingTargetDevice, NativeEcStageRecord,
    OverlayHorizontalAnchor, OverlayMetricSlot, OverlayOrientation, OverlayVerticalAnchor,
};
pub use controller_poll::{DemandControllerPoller, Win32XInputReader, XInputReader};
pub use effect_thumbnail::{
    DEFAULT_THUMBNAIL_HEIGHT_DIP, EffectThumbnail, THUMBNAIL_GAP_SENTINEL, THUMBNAIL_OFF_KEY_COLOR,
    THUMBNAIL_OUTSIDE_SENTINEL, THUMBNAIL_PLATE_COLOR, ThumbnailPixelMapCache, ThumbnailTopology,
    draw_mini_keyboard_cells,
};
pub use fan_curve::{FanCurveView, FanSensorTab};
pub use fan_settings::FanSettingsView;
pub use game_config::{GameConfigTab, GameConfigView};
pub use game_discovery::{DiscoveryCandidate, GameDiscoveryView};
pub use games::{GamesLibraryView, LibraryGameEntry};
pub use host::{
    HwViewWindow, clamp_hw_window_size, clamp_hw_window_size_to_work, hit_test_title_bar_close,
    title_bar_close_rect,
};
pub use keyboard::KeyboardLightingView;
pub use light_bar_artwork::{
    ContinuousHeliosLightBarArtwork, LIGHT_BAR_HEIGHT, LIGHT_BAR_LED_LEFT, LIGHT_BAR_LED_RIGHT,
    LIGHT_BAR_WIDTH, LightBarTransform,
};
pub use lighting_settings::LightingSettingsView;
pub use metrics::{
    FormattedLivePower, LivePowerSnapshot, MetricsTab, MetricsView, OverlayHudFlags,
};
pub use mode_settings::ModeSettingsView;
pub use native_ec_stage_editor::{
    NativeEcStageEditorView, NativeStageFirmwareProfile, StageFieldPermissions,
};
pub use overlay_settings::{ALL_OVERLAY_THEMES, OverlaySettingsView};
pub use quick_gaming::{QuickGamingMode, QuickGamingView};
pub use secondary_device_preview::{
    SECONDARY_PREVIEW_DEFAULT_WIDTH_DIP, SECONDARY_PREVIEW_HEIGHT_DIP,
    SECONDARY_PREVIEW_MIN_WIDTH_DIP, SecondaryDevicePreview, SecondaryDevicePreviewKind,
    SecondaryPreviewEffectKind,
};
pub use tuning_settings::TuningSettingsView;
pub use tuning_workspace::TuningWorkspace;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation_ids;
    use crate::window_specs::{WindowSurfaceId, spec_for};
    use preysense_i18n::Locale;
    use preysense_ui::dpi::PxRect;
    use preysense_ui::uia::UiaTreeStore;

    struct SurfaceCheck {
        view: Box<dyn HwViewSurface>,
        id: WindowSurfaceId,
        width_dip: u32,
        show_in_taskbar: bool,
        automation_id: &'static str,
        root_uia_id: u64,
    }

    #[test]
    fn all_13_hw_views_match_window_specs_taskbar_automation_and_7_locales() {
        let views: Vec<SurfaceCheck> = vec![
            SurfaceCheck {
                view: Box::new(TuningWorkspace::new()),
                id: WindowSurfaceId::ModeSettings,
                width_dip: 996,
                show_in_taskbar: true,
                automation_id: automation_ids::tuning::WINDOW,
                root_uia_id: 1001,
            },
            SurfaceCheck {
                view: Box::new(TuningSettingsView::new()),
                id: WindowSurfaceId::TuningSettings,
                width_dip: 460,
                show_in_taskbar: true,
                automation_id: automation_ids::tuning::SETTINGS_WINDOW,
                root_uia_id: 1101,
            },
            SurfaceCheck {
                view: Box::new(FanCurveView::new()),
                id: WindowSurfaceId::FanCurve,
                width_dip: 560,
                show_in_taskbar: true,
                automation_id: automation_ids::fans::WINDOW,
                root_uia_id: 1201,
            },
            SurfaceCheck {
                view: Box::new(FanSettingsView::new()),
                id: WindowSurfaceId::FanSettings,
                width_dip: 460,
                show_in_taskbar: true,
                automation_id: automation_ids::fans::SETTINGS_WINDOW,
                root_uia_id: 1301,
            },
            SurfaceCheck {
                view: Box::new(NativeEcStageEditorView::new(
                    NativeStageFirmwareProfile::OtherOrUnqualified,
                    6800,
                    6400,
                    Vec::new(),
                )),
                id: WindowSurfaceId::NativeEcStageEditor,
                width_dip: 680,
                show_in_taskbar: true,
                automation_id: automation_ids::fans::NATIVE_ADVANCED_WINDOW,
                root_uia_id: 1401,
            },
            SurfaceCheck {
                view: Box::new(KeyboardLightingView::new(4, true)),
                id: WindowSurfaceId::Keyboard,
                width_dip: 940,
                show_in_taskbar: true,
                automation_id: automation_ids::lighting::WINDOW,
                root_uia_id: 1501,
            },
            SurfaceCheck {
                view: Box::new(LightingSettingsView::new()),
                id: WindowSurfaceId::LightingSettings,
                width_dip: 500,
                show_in_taskbar: true,
                automation_id: automation_ids::lighting::SETTINGS_WINDOW,
                root_uia_id: 1601,
            },
            SurfaceCheck {
                view: Box::new(GamesLibraryView::new()),
                id: WindowSurfaceId::Games,
                width_dip: 920,
                show_in_taskbar: true,
                automation_id: automation_ids::games::WINDOW,
                root_uia_id: 1701,
            },
            SurfaceCheck {
                view: Box::new(GameConfigView::new(
                    "g1",
                    GameConfigView::default_draft("Game", "D:\\game.exe"),
                )),
                id: WindowSurfaceId::GameConfig,
                width_dip: 600,
                show_in_taskbar: true,
                automation_id: automation_ids::games::CONFIG_WINDOW,
                root_uia_id: 1801,
            },
            SurfaceCheck {
                view: Box::new(GameDiscoveryView::new(false)),
                id: WindowSurfaceId::GameDiscovery,
                width_dip: 620,
                show_in_taskbar: true,
                automation_id: automation_ids::games::DISCOVERY_WINDOW,
                root_uia_id: 1901,
            },
            SurfaceCheck {
                view: Box::new(QuickGamingView::new()),
                id: WindowSurfaceId::QuickGaming,
                width_dip: 576,
                show_in_taskbar: true,
                automation_id: automation_ids::games::QUICK_GAMING_WINDOW,
                root_uia_id: 2001,
            },
            SurfaceCheck {
                view: Box::new(MetricsView::new()),
                id: WindowSurfaceId::Metrics,
                width_dip: 520,
                show_in_taskbar: true,
                automation_id: automation_ids::overlay::METRICS_WINDOW,
                root_uia_id: 2101,
            },
            SurfaceCheck {
                view: Box::new(OverlaySettingsView::new()),
                id: WindowSurfaceId::OverlaySettings,
                width_dip: 520,
                show_in_taskbar: true,
                automation_id: automation_ids::overlay::SETTINGS_WINDOW,
                root_uia_id: 2201,
            },
        ];

        assert_eq!(views.len(), 13);
        for check in &views {
            assert_eq!(check.view.surface_id(), check.id);
            let spec = spec_for(check.id);
            assert_eq!(
                spec.width_dip, check.width_dip,
                "{} width mismatch",
                check.automation_id
            );
            assert_eq!(
                spec.show_in_taskbar, check.show_in_taskbar,
                "{} ShowInTaskbar mismatch",
                check.automation_id
            );
            assert_eq!(spec.automation_id, check.automation_id);

            for locale in Locale::ALL {
                let ctx = HwViewContext {
                    locale,
                    ..Default::default()
                };
                let title = check.view.title(&ctx);
                assert!(
                    !title.is_empty(),
                    "{} empty title for {locale:?}",
                    check.automation_id
                );
                assert!(
                    check.view.measure_height_dip(&ctx) >= 90.0,
                    "{} measured height too small",
                    check.automation_id
                );

                let mut store = UiaTreeStore::new(Default::default(), 1);
                check.view.register_uia(
                    &mut store,
                    &ctx,
                    PxRect::new(0, 0, check.width_dip as i32, 600),
                );
                let root = store
                    .get(check.root_uia_id)
                    .expect("root UIA node registered");
                assert_eq!(root.automation_id, check.automation_id);
                assert_eq!(root.name, title);
                let close = store
                    .get(check.root_uia_id + 90)
                    .expect("title-bar close button UIA node registered");
                assert_eq!(
                    close.automation_id,
                    format!("{}.BtnClose", check.automation_id)
                );
            }
        }
    }

    #[test]
    fn secondary_panels_draw_without_panic_across_all_7_locales() {
        use crate::lighting_editor_state::{AnimationFrameState, LightingWorkspaceTab};
        use crate::tuning_view_state::{CpuThermalLimitEditor, CpuThermalLimitStatus};
        use preysense_contracts::FanControlMode;
        use preysense_core::games::{GameProfile, GameStorePlatform};
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        use preysense_ui::controls::FanGraphPoint;
        use preysense_ui::dpi::{DipRect, DpiScale, PxSize};
        use preysense_ui::renderer::{DashboardRenderer, RendererBackendMode};
        use preysense_ui::window::{
            WindowConfig, WindowEvent, WindowEventHandler, WindowHost, create_window,
        };

        struct NoopHandler;
        impl WindowEventHandler for NoopHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }

        // Hidden WS_POPUP window (never shown on screen) for software D2D render verification.
        let hwnd = create_window(
            WindowConfig {
                width_dip: 1100.0,
                height_dip: 980.0,
                show_in_taskbar: false,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("create hidden software test HWND");
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);

        let mut mode_view = ModeSettingsView::new();
        mode_view.apply_windows_power_mode = true;
        mode_view.apply_cpu_boost = true;
        mode_view.apply_cpu_limits = true;
        mode_view.apply_cpu_policy = true;
        mode_view.hybrid_cpu = true;
        mode_view.apply_gpu_limits = true;
        mode_view.tuning_settings_expanded = true;
        mode_view.intel_epo_supported = true;
        mode_view.intel_epo_override_stale = true;
        mode_view.intel_epo_status_text = "Active override".to_string();
        mode_view.thermal_limit_supported = true;
        mode_view.thermal_limit_editor = CpuThermalLimitEditor::new(CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: Some(105),
            factory_celsius: Some(100),
            target_celsius: Some(92),
            minimum_celsius: 70,
            requires_reset: false,
        });

        let mut fan_view = FanCurveView::new();
        fan_view.select_fan_mode(FanControlMode::Custom);
        fan_view.settings_expanded = true;
        fan_view.supports_coolboost = true;

        let mut fan_with_ref = fan_view.clone();
        fan_with_ref.cpu_canvas.factory_points = vec![
            FanGraphPoint::software(0, 40, 1800),
            FanGraphPoint::software(1, 80, 5200),
        ];

        let mut kb_gallery = KeyboardLightingView::new(4, true);
        kb_gallery.select_workspace_tab(LightingWorkspaceTab::EffectGallery);

        let mut kb_anim_empty = KeyboardLightingView::new(4, true);
        kb_anim_empty.select_workspace_tab(LightingWorkspaceTab::Animations);

        let mut kb_anim_populated = KeyboardLightingView::new(4, true);
        kb_anim_populated.select_workspace_tab(LightingWorkspaceTab::Animations);
        kb_anim_populated.editor.add_frame(AnimationFrameState {
            hold_ms: 250,
            fade_ms: 80,
            cells: vec![[0, 174, 199]; 128],
        });
        kb_anim_populated.editor.add_frame(AnimationFrameState {
            hold_ms: 400,
            fade_ms: 120,
            cells: vec![[167, 139, 250]; 128],
        });

        let mut gc_general = GameConfigView::new(
            "g-gen",
            GameConfigView::default_draft("Hades II", r"D:\Games\Hades2.exe"),
        );
        gc_general.editor.launch_detection_expanded = true;
        gc_general.artwork_status = Some("Refreshing...".to_string());

        let mut gc_perf = GameConfigView::new(
            "g-perf",
            GameConfigView::default_draft("Hades II", r"D:\Games\Hades2.exe"),
        );
        gc_perf.active_tab = GameConfigTab::Performance;
        gc_perf.editor.draft.enable_game_profile = true;
        gc_perf.editor.draft.cpu_tau_seconds = Some(28);

        let mut disc_view = GameDiscoveryView::new(false);
        disc_view.set_results(
            (0..20)
                .map(|i| GameProfile {
                    id: format!("d-{i}"),
                    display_name: format!("Discovered {i}"),
                    store: Some(GameStorePlatform::Steam),
                    store_id: Some(format!("{}", 500 + i)),
                    ..GameProfile::default()
                })
                .collect(),
            &[],
        );
        disc_view.scroll_wheel(-6.0, 400.0);

        let overlay_settings = OverlaySettingsView::new();
        let tuning_workspace = TuningWorkspace::new();
        let stage_editor = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            Vec::new(),
        );

        let surfaces: Vec<(&str, &dyn HwViewSurface)> = vec![
            ("mode_settings", &mode_view),
            ("tuning_workspace", &tuning_workspace),
            ("fan_curve_empty_ref", &fan_view),
            ("fan_curve_with_ref", &fan_with_ref),
            ("kb_gallery", &kb_gallery),
            ("kb_anim_empty", &kb_anim_empty),
            ("kb_anim_populated", &kb_anim_populated),
            ("game_config_general", &gc_general),
            ("game_config_perf", &gc_perf),
            ("game_discovery_scrolled", &disc_view),
            ("overlay_settings", &overlay_settings),
            ("native_ec_stage_editor", &stage_editor),
        ];

        for locale in Locale::ALL {
            let ctx = HwViewContext {
                locale,
                ..Default::default()
            };
            for (name, view) in &surfaces {
                let w = view.spec().width_dip as f32;
                let h = view.measure_height_dip(&ctx).max(400.0);
                let bounds = DipRect::new(0.0, 0.0, w, h);
                let res = renderer.render_frame(
                    hwnd,
                    PxSize {
                        width: w as i32,
                        height: h as i32,
                    },
                    DpiScale::STANDARD,
                    false,
                    ctx.theme.window_shell_bg.with_alpha(255),
                    |canvas| view.draw(canvas, bounds, &ctx),
                );
                assert!(res.is_ok(), "{name} draw failed for {locale:?}: {res:?}");
            }
        }

        renderer.release_all();
        assert!(!renderer.has_surface());
        // SAFETY: Destroys the test-owned hidden window handle created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
