//! Group-1 native Win32 + Direct2D views matching `DESIGN.md` and v3.4.8.5 XAML.

pub mod battery_window;
pub mod common;
pub mod custom_modal;
pub mod custom_theme;
pub mod dashboard;
pub mod diagnostics_window;
pub mod hotkeys;
pub mod mode_toast;
pub mod personalization;
pub mod settings;
pub mod update_window;

pub use battery_window::BatteryWindowView;
pub use common::{ControlRecord, NativeView, NativeViewWindow, ViewAction, ViewContext, ViewFrame};
pub use custom_modal::{CustomModalSpec, CustomModalView, ModalKind};
pub use custom_theme::CustomThemeView;
pub use dashboard::DashboardView;
pub use diagnostics_window::DiagnosticsWindowView;
pub use hotkeys::HotkeysView;
pub use mode_toast::ModeToastView;
pub use personalization::PersonalizationView;
pub use settings::SettingsWindowView;
pub use update_window::UpdateWindowView;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_specs::{WindowSurfaceId, spec_for};
    use preysense_i18n::Locale;
    use preysense_platform::windows::Win32::Foundation::HWND;
    use preysense_ui::dpi::PxPoint;
    use preysense_ui::theme::ThemeTokens;
    use preysense_ui::uia::UiaTreeStore;

    #[test]
    fn all_10_group1_views_match_window_specs_uia_and_all_7_locales() {
        struct ViewCase {
            id: WindowSurfaceId,
            width_dip: u32,
            show_in_taskbar: bool,
            automation_id: &'static str,
            view: Box<dyn NativeView>,
        }
        let cases = [
            ViewCase {
                id: WindowSurfaceId::Dashboard,
                width_dip: 500,
                show_in_taskbar: true,
                automation_id: "Dashboard.Window",
                view: Box::new(DashboardView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::Settings,
                width_dip: 480,
                show_in_taskbar: true,
                automation_id: "Settings.Window",
                view: Box::new(SettingsWindowView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::Personalization,
                width_dip: 460,
                show_in_taskbar: false,
                automation_id: "Personalization.Window",
                view: Box::new(PersonalizationView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::CustomTheme,
                width_dip: 460,
                show_in_taskbar: false,
                automation_id: "CustomTheme.Window",
                view: Box::new(CustomThemeView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::Hotkeys,
                width_dip: 510,
                show_in_taskbar: false,
                automation_id: "Hotkeys.Window",
                view: Box::new(HotkeysView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::CustomModalDialog,
                width_dip: 420,
                show_in_taskbar: false,
                automation_id: "Confirmation.Window",
                view: Box::new(CustomModalView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::ModeToast,
                width_dip: 190,
                show_in_taskbar: false,
                automation_id: "ModeToast.Window",
                view: Box::new(ModeToastView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::Update,
                width_dip: 480,
                show_in_taskbar: true,
                automation_id: "Update.Window",
                view: Box::new(UpdateWindowView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::Battery,
                width_dip: 450,
                show_in_taskbar: true,
                automation_id: "Battery.Window",
                view: Box::new(BatteryWindowView::default()),
            },
            ViewCase {
                id: WindowSurfaceId::Diagnostics,
                width_dip: 620,
                show_in_taskbar: false,
                automation_id: "Diagnostics.Window",
                view: Box::new(DiagnosticsWindowView::default()),
            },
        ];

        assert_eq!(cases.len(), 10);
        for case in &cases {
            let spec = spec_for(case.id);
            assert_eq!(case.view.surface_id(), case.id);
            assert_eq!(spec.width_dip, case.width_dip);
            assert_eq!(spec.show_in_taskbar, case.show_in_taskbar);
            assert_eq!(spec.automation_id, case.automation_id);

            for locale in Locale::ALL {
                let ctx = ViewContext::new(case.id, ThemeTokens::default(), locale);
                let frame = case.view.build_frame(&ctx, 1000.0);
                assert!(frame.window_size.width > 0.0 && frame.window_size.height > 0.0);
                assert!(
                    !frame.controls.is_empty(),
                    "{} has no controls",
                    case.automation_id
                );

                let mut store = UiaTreeStore::new(HWND::default(), 1);
                frame.sync_uia_store(&mut store, spec, PxPoint { x: 0, y: 0 }, ctx.dpi);
                let root = store.get(1).expect("UIA root must exist");
                assert_eq!(root.automation_id, case.automation_id);
                assert_eq!(root.child_ids.len(), frame.controls.len());
            }
        }
    }
}
