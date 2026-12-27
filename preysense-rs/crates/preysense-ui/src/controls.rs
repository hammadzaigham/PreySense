//! Shared `DESIGN.md` control library reused across all 23 PreySense windows.

pub mod color_picker;
pub mod fan_curve;
pub mod focus;
pub mod game_card;
pub mod inputs;
pub mod keyboard;
pub mod primitives;
pub mod settings;
pub mod tabs;

pub use color_picker::{ColorSwatch, ColorSwatchPicker, ColorWheel};
pub use fan_curve::{FanCurveCanvas, FanCurveMode, FanGraphPoint};
pub use focus::{InputModalityTracker, NAVIGATION_GESTURE_WINDOW, NavigationKey};
pub use game_card::{CardAction, GameCardItem, PortraitGameCard, VirtualPortraitGrid};
pub use inputs::{PasswordBox, SearchBox, TextBox};
pub use keyboard::{
    FOUR_ZONE_STARTS, KeyCapPlacement, KeyboardEditTool, RgbKeyboardCanvas, THREE_ZONE_STARTS,
};
pub use primitives::{
    BatteryMeter, Button, ButtonVariant, Card, Checkbox, CollapsibleSection,
    DashboardNavigationGrid, InteractionState, ModalShell, ScrollViewState, ThemedIcon, Tooltip,
    WindowFooterSurface, WindowTitleBar, draw_focus_ring,
};
pub use settings::{
    CpuPowerLimitSliderRow, RectangularSwitch, SettingActionRow, SettingDropdownRow,
    SettingProgressIndicator, SettingSliderRow, SettingSwitchRow, SettingValueRow,
};
pub use tabs::{CompactModeTile, LabeledTabSwitcher, ModeTile, SegmentedTabs};
