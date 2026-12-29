//! Native tray icon contract matching `TrayIconManager.cs` and `DESIGN.md`:
//! - Exactly two menu items: **PreySense** (show/activate Dashboard) and **Quit**.
//! - Left-click, double-click, keyboard select, and menu **PreySense** ALWAYS show
//!   and activate Dashboard (never toggle hidden).

pub const WM_TRAY_CALLBACK: u32 = 0x0400 + 2048; // WM_USER + 2048
pub const TRAY_ICON_ID: u32 = 1001;
pub const CMD_OPEN_DASHBOARD: u32 = 2001;
pub const CMD_QUIT: u32 = 2002;
pub const NOTIFYICON_VERSION_4: u32 = 4;

pub const NIN_SELECT: u32 = 0x0400;
pub const NIN_KEYSELECT: u32 = 0x0401;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_CONTEXTMENU: u32 = 0x007B;

pub const PREFERRED_APP_MODE_FORCE_DARK: i32 = 2;
pub const PREFERRED_APP_MODE_FORCE_LIGHT: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCallbackAction {
    None,
    ShowDashboard,
    ShowContextMenu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuItem {
    pub command_id: u32,
    pub label: &'static str,
}

pub const TRAY_MENU_ITEMS: [TrayMenuItem; 2] = [
    TrayMenuItem {
        command_id: CMD_OPEN_DASHBOARD,
        label: "PreySense",
    },
    TrayMenuItem {
        command_id: CMD_QUIT,
        label: "Quit",
    },
];

pub const fn classify_tray_event(lparam_low_word: u32) -> TrayCallbackAction {
    match lparam_low_word {
        WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_SELECT | NIN_KEYSELECT => {
            TrayCallbackAction::ShowDashboard
        }
        WM_RBUTTONUP | WM_CONTEXTMENU => TrayCallbackAction::ShowContextMenu,
        _ => TrayCallbackAction::None,
    }
}

pub const fn preferred_menu_app_mode(is_light: bool) -> i32 {
    if is_light {
        PREFERRED_APP_MODE_FORCE_LIGHT
    } else {
        PREFERRED_APP_MODE_FORCE_DARK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_has_exactly_two_items_and_clicks_always_show() {
        assert_eq!(TRAY_MENU_ITEMS.len(), 2);
        assert_eq!(TRAY_MENU_ITEMS[0].command_id, CMD_OPEN_DASHBOARD);
        assert_eq!(TRAY_MENU_ITEMS[1].command_id, CMD_QUIT);
        assert_eq!(
            classify_tray_event(WM_LBUTTONUP),
            TrayCallbackAction::ShowDashboard
        );
        assert_eq!(
            classify_tray_event(NIN_KEYSELECT),
            TrayCallbackAction::ShowDashboard
        );
        assert_eq!(
            classify_tray_event(WM_CONTEXTMENU),
            TrayCallbackAction::ShowContextMenu
        );
    }
}
