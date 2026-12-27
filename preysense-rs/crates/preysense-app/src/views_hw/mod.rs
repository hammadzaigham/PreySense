//! Hardware, cooling, lighting, gaming, and overlay views (13 surfaces)
//! built on `preysense-ui`, `preysense-i18n`, and canonical `window_specs` /
//! `automation_ids`. Views emit typed `HwViewAction` events and never write
//! hardware or configuration files directly.

pub mod artwork_cache;
pub mod common;
pub mod controller_poll;
pub mod fan_curve;
pub mod fan_settings;
pub mod game_config;
pub mod game_discovery;
pub mod games;
pub mod keyboard;
pub mod lighting_settings;
pub mod metrics;
pub mod mode_settings;
pub mod native_ec_stage_editor;
pub mod overlay_settings;
pub mod quick_gaming;
pub mod tuning_settings;

pub use artwork_cache::{
    DecodedPortraitBitmap, PortraitArtworkCache, PortraitBitmapDecoder, WicBitmapDecoder,
};
pub use common::{
    HwViewAction, HwViewContext, HwViewSurface, LightingTargetDevice, NativeEcStageRecord,
    OverlayHorizontalAnchor, OverlayMetricSlot, OverlayOrientation, OverlayVerticalAnchor,
};
pub use controller_poll::{DemandControllerPoller, Win32XInputReader, XInputReader};
pub use fan_curve::{FanCurveView, FanSensorTab};
pub use fan_settings::FanSettingsView;
pub use game_config::{GameConfigTab, GameConfigView};
pub use game_discovery::{DiscoveryCandidate, GameDiscoveryView};
pub use games::{GamesLibraryView, LibraryGameEntry};
pub use keyboard::KeyboardLightingView;
pub use lighting_settings::LightingSettingsView;
pub use metrics::{
    FormattedLivePower, LivePowerSnapshot, MetricsTab, MetricsView, OverlayHudFlags,
};
pub use mode_settings::{ModeSettingsView, TAU_STOPS_SECONDS};
pub use native_ec_stage_editor::{
    NativeEcStageEditorView, NativeStageFirmwareProfile, StageFieldPermissions,
};
pub use overlay_settings::{ALL_OVERLAY_THEMES, OverlaySettingsView};
pub use quick_gaming::{QuickGamingMode, QuickGamingView};
pub use tuning_settings::TuningSettingsView;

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
                view: Box::new(ModeSettingsView::new()),
                id: WindowSurfaceId::ModeSettings,
                width_dip: 540,
                show_in_taskbar: true,
                automation_id: automation_ids::tuning::WINDOW,
                root_uia_id: 1001,
            },
            SurfaceCheck {
                view: Box::new(TuningSettingsView::new()),
                id: WindowSurfaceId::TuningSettings,
                width_dip: 460,
                show_in_taskbar: false,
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
                show_in_taskbar: false,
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
                show_in_taskbar: false,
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
                show_in_taskbar: false,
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
                show_in_taskbar: false,
                automation_id: automation_ids::games::CONFIG_WINDOW,
                root_uia_id: 1801,
            },
            SurfaceCheck {
                view: Box::new(GameDiscoveryView::new(false)),
                id: WindowSurfaceId::GameDiscovery,
                width_dip: 620,
                show_in_taskbar: false,
                automation_id: automation_ids::games::DISCOVERY_WINDOW,
                root_uia_id: 1901,
            },
            SurfaceCheck {
                view: Box::new(QuickGamingView::new()),
                id: WindowSurfaceId::QuickGaming,
                width_dip: 576,
                show_in_taskbar: false,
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
}
