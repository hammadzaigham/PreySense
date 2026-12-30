//! Shared `DESIGN.md` control library reused across all 23 PreySense windows.

pub mod color_picker;
pub mod fan_curve;
pub mod focus;
pub mod game_card;
pub mod inputs;
pub mod keyboard;
pub mod odometer;
pub mod primitives;
pub mod settings;
pub mod tabs;

pub use color_picker::{ColorSwatch, ColorSwatchPicker, ColorWheel, draw_color_swatch};
pub use fan_curve::{DiscreteHeadroomTable, FanCurveCanvas, FanCurveMode, FanGraphPoint};
pub use focus::{InputModalityTracker, NAVIGATION_GESTURE_WINDOW, NavigationKey};
pub use game_card::{
    CARD_HOVER_SCALE, CARD_PRESS_SCALE, CardAction, CardArtworkBitmap, CardMotionState,
    GameCardItem, PortraitGameCard, VirtualPortraitGrid, sample_portrait_card_motion,
    sync_portrait_card_motion,
};
pub use inputs::{
    PasswordBox, SearchBox, TextBox, caret_index_from_x, input_surface_colors, is_ctrl_held,
    is_shift_held, scroll_to_keep_caret,
};
pub use keyboard::{
    FOUR_ZONE_STARTS, KeyCapPlacement, KeyboardEditTool, RgbKeyboardCanvas, THREE_ZONE_STARTS,
};
pub use odometer::{ODOMETER_DURATION, OdometerState};
pub use primitives::{
    BatteryMeter, BatteryMeterState, Button, ButtonVariant, Card, Checkbox, CollapsibleSection,
    DashboardNavigationGrid, InteractionState, ModalShell, ScrollViewState, ThemedIcon, Tooltip,
    TooltipMotionState, WindowFooterSurface, WindowTitleBar, draw_focus_ring,
};
pub use settings::{
    CpuFrequencySliderRow, CpuPowerLimitSliderRow, DropdownPopup, DropdownPopupState,
    RectangularSwitch, SettingActionRow,
    SettingDropdownRow, SettingProgressIndicator, SettingSliderRow, SettingSwitchRow,
    SettingValueRow, draw_dropdown_trigger,
};
pub use tabs::{CompactModeTile, LabeledTabSwitcher, ModeTile, SegmentedTabs};

/// Fixed-capacity stack UTF-8 formatter for hot paint paths (zero heap allocations
/// when formatted text fits within `N` bytes, truncating cleanly on char boundaries).
pub(crate) struct StackText<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackText<N> {
    #[inline]
    pub const fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).expect("StackText only writes valid UTF-8")
    }
}

impl<const N: usize> core::fmt::Write for StackText<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let avail = N.saturating_sub(self.len);
        let bytes = s.as_bytes();
        let copy_len = if bytes.len() <= avail {
            bytes.len()
        } else {
            let mut end = avail;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            end
        };
        self.buf[self.len..self.len + copy_len].copy_from_slice(&bytes[..copy_len]);
        self.len += copy_len;
        Ok(())
    }
}
