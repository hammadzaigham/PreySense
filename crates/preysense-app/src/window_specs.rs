//! Canonical window metadata for all 23 PreySense window/dialog surfaces
//! (`MainWindow` + 22 `Views/`), aligned byte-for-byte with every `.xaml`
//! file's `Width`, `MinWidth`, `MaxWidth`, `Height`, `SizeToContent`,
//! `ShowInTaskbar`, and `AutomationProperties.AutomationId`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowSurfaceId {
    Dashboard,
    Battery,
    CustomModalDialog,
    CustomTheme,
    Diagnostics,
    FanCurve,
    FanSettings,
    GameConfig,
    GameDiscovery,
    Games,
    Hotkeys,
    Keyboard,
    LightingSettings,
    Metrics,
    ModeSettings,
    ModeToast,
    NativeEcStageEditor,
    OverlaySettings,
    Personalization,
    QuickGaming,
    Settings,
    TuningSettings,
    Update,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowGroup {
    /// Dashboard and primary feature subwindows (at most one active subwindow alongside Dashboard).
    GroupA,
    /// Game Launcher / Game Tuning flyout (mutually exclusive with Group A).
    GroupB,
    /// Child modal or modeless configuration dialog owned by a parent feature window.
    ChildDialog,
    /// Non-activating transient toast.
    Toast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizePolicy {
    ContentHeight,
    ContentWidth,
    ContentWidthAndHeight,
    FixedViewport,
}

#[derive(Debug, Clone, Copy)]
pub struct WindowSurfaceSpec {
    pub id: WindowSurfaceId,
    pub automation_id: &'static str,
    pub group: WindowGroup,
    pub width_dip: u32,
    pub min_width_dip: Option<u32>,
    pub max_width_dip: Option<u32>,
    pub height_dip: Option<u32>,
    pub max_height_dip: Option<u32>,
    pub size_policy: SizePolicy,
    pub is_primary_subwindow: bool,
    pub show_in_taskbar: bool,
    pub has_inset_footer: bool,
    pub activates_on_show: bool,
}

pub const ALL_WINDOW_SURFACES: &[WindowSurfaceSpec] = &[
    WindowSurfaceSpec {
        id: WindowSurfaceId::Dashboard,
        automation_id: "Dashboard.Window",
        group: WindowGroup::GroupA,
        width_dip: 500,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Battery,
        automation_id: "Battery.Window",
        group: WindowGroup::GroupA,
        width_dip: 450,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::CustomModalDialog,
        automation_id: "Confirmation.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 420,
        min_width_dip: Some(380),
        max_width_dip: Some(560),
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentWidthAndHeight,
        is_primary_subwindow: false,
        show_in_taskbar: false,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::CustomTheme,
        automation_id: "CustomTheme.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 460,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Diagnostics,
        automation_id: "Diagnostics.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 620,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::FanCurve,
        automation_id: "Fans.Window",
        group: WindowGroup::GroupA,
        width_dip: 560,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::FanSettings,
        automation_id: "FanSettings.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 460,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::GameConfig,
        automation_id: "GameConfiguration.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 600,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::GameDiscovery,
        automation_id: "GameDiscovery.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 620,
        min_width_dip: Some(480),
        max_width_dip: Some(620),
        height_dip: None,
        max_height_dip: Some(560),
        size_policy: SizePolicy::FixedViewport,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Games,
        automation_id: "Games.Window",
        group: WindowGroup::GroupA,
        width_dip: 920,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Hotkeys,
        automation_id: "Hotkeys.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 510,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Keyboard,
        automation_id: "Lighting.Window",
        group: WindowGroup::GroupA,
        width_dip: 940,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::LightingSettings,
        automation_id: "LightingSettings.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 500,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Metrics,
        automation_id: "Overlay.Window",
        group: WindowGroup::GroupA,
        width_dip: 520,
        min_width_dip: Some(460),
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::ModeSettings,
        automation_id: "Tuning.Window",
        group: WindowGroup::GroupA,
        width_dip: 996,
        min_width_dip: Some(720),
        max_width_dip: Some(996),
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::ModeToast,
        automation_id: "ModeToast.Window",
        group: WindowGroup::Toast,
        width_dip: 190,
        min_width_dip: Some(160),
        max_width_dip: Some(220),
        height_dip: Some(40),
        max_height_dip: Some(40),
        size_policy: SizePolicy::ContentWidth,
        is_primary_subwindow: false,
        show_in_taskbar: false,
        has_inset_footer: false,
        activates_on_show: false,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::NativeEcStageEditor,
        automation_id: "Fans.NativeAdvancedWindow",
        group: WindowGroup::ChildDialog,
        width_dip: 680,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::OverlaySettings,
        automation_id: "OverlaySettings.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 520,
        min_width_dip: Some(460),
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Personalization,
        automation_id: "Personalization.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 460,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::QuickGaming,
        automation_id: "QuickGaming.Window",
        group: WindowGroup::GroupB,
        width_dip: 576,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Settings,
        automation_id: "Settings.Window",
        group: WindowGroup::GroupA,
        width_dip: 480,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: true,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::TuningSettings,
        automation_id: "TuningSettings.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 460,
        min_width_dip: None,
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: false,
        activates_on_show: true,
    },
    WindowSurfaceSpec {
        id: WindowSurfaceId::Update,
        automation_id: "Update.Window",
        group: WindowGroup::ChildDialog,
        width_dip: 480,
        min_width_dip: Some(480),
        max_width_dip: None,
        height_dip: None,
        max_height_dip: None,
        size_policy: SizePolicy::ContentHeight,
        is_primary_subwindow: false,
        show_in_taskbar: true,
        has_inset_footer: true,
        activates_on_show: true,
    },
];

pub fn spec_for(id: WindowSurfaceId) -> &'static WindowSurfaceSpec {
    ALL_WINDOW_SURFACES
        .iter()
        .find(|s| s.id == id)
        .expect("every WindowSurfaceId has a registered spec")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registers_all_23_distinct_surfaces_matching_xaml_metrics() {
        assert_eq!(ALL_WINDOW_SURFACES.len(), 23);
        let ids: HashSet<_> = ALL_WINDOW_SURFACES.iter().map(|s| s.id).collect();
        let auto_ids: HashSet<_> = ALL_WINDOW_SURFACES
            .iter()
            .map(|s| s.automation_id)
            .collect();
        assert_eq!(ids.len(), 23);
        assert_eq!(auto_ids.len(), 23);
        assert!(!spec_for(WindowSurfaceId::ModeToast).activates_on_show);
        assert_eq!(spec_for(WindowSurfaceId::Keyboard).width_dip, 940);
        assert_eq!(spec_for(WindowSurfaceId::Games).width_dip, 920);
        assert_eq!(spec_for(WindowSurfaceId::QuickGaming).width_dip, 576);
        assert_eq!(spec_for(WindowSurfaceId::Dashboard).width_dip, 500);
        assert_eq!(spec_for(WindowSurfaceId::Battery).width_dip, 450);
        assert_eq!(spec_for(WindowSurfaceId::FanCurve).width_dip, 560);
        assert_eq!(spec_for(WindowSurfaceId::ModeSettings).width_dip, 996);
        assert_eq!(
            spec_for(WindowSurfaceId::ModeSettings).min_width_dip,
            Some(720)
        );
        assert_eq!(
            spec_for(WindowSurfaceId::NativeEcStageEditor).width_dip,
            680
        );
        assert_eq!(spec_for(WindowSurfaceId::Diagnostics).width_dip, 620);
        assert_eq!(spec_for(WindowSurfaceId::OverlaySettings).width_dip, 520);
        assert_eq!(spec_for(WindowSurfaceId::Hotkeys).width_dip, 510);
        assert_eq!(spec_for(WindowSurfaceId::Update).width_dip, 480);
    }
}
