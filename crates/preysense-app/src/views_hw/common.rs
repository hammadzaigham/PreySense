//! Shared helpers, typed action events, context, and layout/UIA utilities local
//! to `views_hw`. Views NEVER write hardware or `preysense.json` directly — every
//! user mutation emits a typed `HwViewAction` for the coordinator to execute.

use preysense_contracts::{
    FanControlMethod, FanControlMode, GpuModeTile, OverlayTheme, PowerMode, TemperatureUnit,
};
use preysense_core::games::{GameProfile, GameStorePlatform};
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{ScrollViewState, WindowFooterSurface};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize, DpiScale, PxRect};
use preysense_ui::renderer::{
    Canvas, DashboardRenderer, RenderError, RendererBackendMode, TextAlign, TextFormatKey,
    TextWeight, VerticalAlign,
};
use preysense_ui::theme::{Rgba, SpacingTokens, ThemeTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaNodeSnapshot, UiaRangeState, UiaTreeStore};
use preysense_ui::window::{BackdropMode, MouseButton, WindowConfig};

use crate::game_config_state::GameConfigDraft;
use crate::window_specs::{WindowSurfaceId, WindowSurfaceSpec, spec_for};

/// Shared environmental context passed into every `views_hw` surface.
#[derive(Debug, Clone)]
pub struct HwViewContext {
    pub locale: Locale,
    pub theme: ThemeTokens,
    pub temperature_unit: TemperatureUnit,
    pub dpi: DpiScale,
    pub work_area: PxRect,
    pub keyboard_nav_active: bool,
    pub can_write_hardware: bool,
    pub backdrop: BackdropMode,
}

impl Default for HwViewContext {
    fn default() -> Self {
        Self {
            locale: Locale::EnUs,
            theme: ThemeTokens::default(),
            temperature_unit: TemperatureUnit::Celsius,
            dpi: DpiScale::STANDARD,
            work_area: PxRect::new(0, 0, 1920, 1032),
            keyboard_nav_active: false,
            can_write_hardware: true,
            backdrop: BackdropMode::Solid,
        }
    }
}

impl HwViewContext {
    pub fn client_bounds(&self, origin_px: PxRect) -> DipRect {
        DipRect::new(
            0.0,
            0.0,
            self.dpi.px_to_dip_x(origin_px.width()),
            self.dpi.px_to_dip_y(origin_px.height()),
        )
    }

    pub fn backdrop_mode(&self) -> BackdropMode {
        if self.theme.is_glass_active {
            self.backdrop
        } else {
            BackdropMode::Solid
        }
    }

    pub fn locale_code(&self) -> &'static str {
        self.locale.code()
    }

    pub fn tr(&self, key: StringKey) -> &'static str {
        preysense_i18n::get(self.locale, key)
    }

    pub fn draw_game_search(
        &self,
        search: &preysense_ui::controls::SearchBox,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
    ) -> Result<(), RenderError> {
        let placeholder = search
            .inner
            .text()
            .is_empty()
            .then(|| self.tr(StringKey::Search_games));
        search.draw_with_placeholder(canvas, rect, &self.theme, self.locale_code(), placeholder)
    }

    pub fn max_work_height_dip(&self) -> f32 {
        preysense_ui::dpi::work_area_max_dip(
            self.work_area,
            self.dpi,
            preysense_ui::dpi::WORK_AREA_MARGIN_DIP,
        )
        .height
    }
}

/// Overlay orientation shared between `metrics` and `overlay_settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayOrientation {
    #[default]
    Horizontal,
    Vertical,
}

/// Overlay horizontal anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayHorizontalAnchor {
    #[default]
    Left,
    Center,
    Right,
}

/// Overlay vertical anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayVerticalAnchor {
    #[default]
    Top,
    Center,
    Bottom,
}

/// Single configurable metric slot (up to 8 coupled slots) on the HUD overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayMetricSlot {
    pub slot_id: u32,
    pub metric_key: String,
    pub show_graph: bool,
    pub enabled: bool,
}

/// Physical lighting target device identifier used in `HwViewAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightingTargetDevice {
    Keyboard,
    TurboKey,
    CoverLogo,
    LightBar,
}

/// Native EC fan stage snapshot passed to/from `native_ec_stage_editor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeEcStageRecord {
    pub cpu_rise_c: i32,
    pub cpu_fall_c: i32,
    pub cpu_target_rpm: i32,
    pub gpu_rise_c: i32,
    pub gpu_fall_c: i32,
    pub gpu_target_rpm: i32,
    /// Raw EC transition counter byte (`0` or `0xFF` = off; `1..=254` = seconds).
    pub transition_counter_raw: u8,
    pub filter_enabled: bool,
}

/// Frame payload emitted by `KeyboardLightingView` Animations tab to `app_host.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationCommitFrame {
    pub hold_ms: u32,
    pub fade_ms: u32,
    pub cells: Vec<[u8; 3]>,
}

/// Typed command/intent events emitted by `views_hw` views.
///
/// The app coordinator executes these asynchronously off the UI thread so views
/// never touch hardware registers, WMI, NVAPI, or `preysense.json` directly.
#[derive(Debug, Clone, PartialEq)]
pub enum HwViewAction {
    // Lifecycle & navigation
    CloseWindow(WindowSurfaceId),
    OpenWindow(WindowSurfaceId),
    WindowActivated(bool),
    OpenGameConfig(String),
    OpenGameDiscovery(Option<GameStorePlatform>),
    OpenNativeEcStageEditor,

    // Tuning & GPU mux
    SelectPerformanceMode(PowerMode),
    SaveTuningProfile {
        mode: PowerMode,
        apply_windows_power_mode: bool,
        windows_power_mode: u8,
        apply_cpu_boost: bool,
        cpu_boost_mode: Option<u8>,
        apply_cpu_limits: bool,
        pl1_watts: Option<i32>,
        pl2_watts: Option<i32>,
        tau_seconds: Option<u32>,
        apply_cpu_thermal_limit: bool,
        cpu_thermal_limit_celsius: Option<i32>,
        apply_cpu_processor_policy: bool,
        p_core_max_mhz: Option<u32>,
        e_core_max_mhz: Option<u32>,
        apply_gpu_limits: bool,
        gpu_power_cap_watts: Option<u32>,
    },
    ResetTuningProfile(PowerMode),
    CommitCpuThermalLimit {
        enabled: bool,
        target_celsius: Option<i32>,
        reset: bool,
    },
    SetIntelEpoOwnership(bool),
    SetBatteryDefaultMode(PowerMode),
    SetAdapterPowerLimitPreset(usize),
    SetGpuPowerCapWatts(Option<u32>),
    SetGpuModeTile(GpuModeTile),

    // Cooling & Fans
    SelectFanMode(FanControlMode),
    SelectFanMethod(FanControlMethod),
    SetCoolBoost(bool),
    SetFanHysteresis(u8),
    SetFanResponseLevel(u8),
    SaveFanProfile {
        mode: PowerMode,
        fan_mode: FanControlMode,
        method: FanControlMethod,
        cpu_boost_pct: u8,
        gpu_boost_pct: u8,
        cpu_curve: Vec<(i32, i32)>,
        gpu_curve: Vec<(i32, i32)>,
        native_stages: Option<Box<preysense_contracts::CompactNativeStageTable>>,
        hysteresis_c: u8,
        response_level: u8,
    },
    ResetFanProfile(PowerMode),
    SaveNativeEcStages {
        stages: Vec<NativeEcStageRecord>,
        custom_cpu_ceiling_rpm: Option<i32>,
        custom_gpu_ceiling_rpm: Option<i32>,
    },

    // Lighting
    SetLightingOff {
        device: LightingTargetDevice,
        off: bool,
    },
    SetLightingBrightness {
        device: LightingTargetDevice,
        percent: u8,
    },
    SelectLightingEffect {
        device: LightingTargetDevice,
        effect_id: String,
    },
    SetSecondaryLightingMode {
        device: LightingTargetDevice,
        mode: i32,
        sync_with_keyboard: bool,
        software_effect_id: Option<String>,
    },
    SelectLightingDirection {
        device: LightingTargetDevice,
        direction: u8,
    },
    SetLightingSpeed {
        device: LightingTargetDevice,
        speed: u8,
    },
    SetLightingColorSlot {
        device: LightingTargetDevice,
        slot: u8,
        color: Rgba,
    },
    SetLightingAutoColor {
        device: LightingTargetDevice,
        enabled: bool,
    },
    SetTypingOverlayAutoColor(bool),
    SetTypingOverlayColor(Rgba),
    SetSyncAllBarLeds(bool),
    SetRandomColors {
        device: LightingTargetDevice,
        enabled: bool,
    },
    FillAllKeys(Rgba),
    ClearAllKeys,
    PaintCell {
        cell: usize,
        color: Option<Rgba>,
    },
    FillLightBarGradient,
    SetLightBarLed { index: usize, color: Rgba },
    SelectStaticPreset(String),
    SaveLightingModeColor {
        mode: PowerMode,
        color: Rgba,
    },
    ResetLightingModeColors,
    SetBacklightTimeoutSeconds(u16),
    SetLightingZoneFollowsFn {
        device: LightingTargetDevice,
        follows: bool,
    },
    SetDemoBeat(bool),
    CommitAnimation {
        name: String,
        frames: Vec<AnimationCommitFrame>,
        play: bool,
    },
    SaveCustomSwatches(Vec<u32>),
    ImportAnimation,
    ExportAnimation(String),
    RenameAnimation {
        old_name: String,
        new_name: String,
    },
    DeleteAnimation(String),
    BrowseDiscoveryFolder,

    // Games, Config, Discovery & QuickGaming
    LaunchGame(String),
    ToggleFavorite(String),
    AddGameManual,
    SaveGameConfig {
        game_id: String,
        draft: Box<GameConfigDraft>,
    },
    RemoveGame(String),
    BrowseArtwork(String),
    RefreshArtwork(String),
    ResetArtwork(String),
    OpenGameFolder(String),
    BrowseGameInstallDirectory(String),
    BrowseGameExecutable(String),
    BrowseGameWorkingDirectory(String),
    BrowseGameLaunchTarget(String),
    BrowseGameAdditionalExecutable(String),
    ClearArtworkCache,
    UpdateSteamGridDbApiKey(String),
    StartDirectoryScan(Vec<String>),
    StartStoreDiscovery(Option<GameStorePlatform>),
    UpdateScanDirectories(Vec<String>),
    CancelDiscoveryScan,
    ImportDiscoveredGames(Vec<GameProfile>),
    SaveQuickTuningProfile(crate::game_tuning::GameEdit),
    ApplyQuickTuningSession(crate::game_tuning::GameEdit),

    // Overlay & Metrics
    SetOverlayEnabled(bool),
    SetOverlayTheme(OverlayTheme),
    SetOverlayScale(u16),
    SetOverlayOpacity(u8),
    SetOverlayTextOpacity(u8),
    SetOverlayPositionOffset { x: i32, y: i32 },
    SetOverlayPosition {
        horizontal: OverlayHorizontalAnchor,
        vertical: OverlayVerticalAnchor,
    },
    SetOverlayOrientation(OverlayOrientation),
    SetOverlayShowFps(bool),
    SetOverlaySlots(Vec<OverlayMetricSlot>),
    ApplyOverlayDesignPreset(preysense_overlay::OverlayDesignPreset),
    ApplyCustomOverlayPreset(String),
    MoveOverlaySlot {
        index: usize,
        delta: isize,
    },
    ToggleOverlaySlotGraph {
        index: usize,
        show: bool,
    },
    TriggerOverlayHotkey,
}

/// Uniform contract implemented by every `views_hw` window state/render controller.
pub trait HwViewSurface {
    fn surface_id(&self) -> WindowSurfaceId;

    fn spec(&self) -> &'static WindowSurfaceSpec {
        spec_for(self.surface_id())
    }

    fn title(&self, ctx: &HwViewContext) -> String;

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32;

    fn drain_actions(&mut self) -> Vec<HwViewAction>;

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect);

    fn handle_uia_edit(&mut self, _id: &str, _value: Option<&str>) -> bool {
        false
    }

    /// Handles UIA `RangeValuePattern.SetValue` directly so sliders with coarse pointer
    /// drag snapping (e.g. 5 W power-limit snaps) still honor exact 1 W / stop values.
    fn handle_uia_range_value(&mut self, _id: &str, _value: f64, _ctx: &HwViewContext) -> bool {
        false
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError>;

    /// Returns `true` when `pt` hovers an editable text input that should use `IDC_IBEAM`.
    fn wants_text_cursor(&self, _pt: DipPoint, _bounds: DipRect, _ctx: &HwViewContext) -> bool {
        false
    }

    /// Optional cursor override for custom-drawn interactive controls not backed by UIA nodes.
    fn cursor_hint(
        &self,
        _pt: DipPoint,
        _bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        None
    }

    /// Handles pointer motion in window DIP coordinates. Return `true` to repaint.
    fn handle_pointer_move(
        &mut self,
        _pt: DipPoint,
        _bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        false
    }

    /// Handles pointer press in window DIP coordinates. Return `true` to repaint.
    fn handle_pointer_down(
        &mut self,
        _pt: DipPoint,
        _button: MouseButton,
        _bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        false
    }

    /// Handles pointer release in window DIP coordinates. Return `true` to repaint.
    fn handle_pointer_up(
        &mut self,
        _pt: DipPoint,
        _button: MouseButton,
        _bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        false
    }

    /// Handles mouse-wheel scrolling in window DIP coordinates. Return `true` to repaint.
    fn handle_mouse_wheel(
        &mut self,
        _pt: DipPoint,
        _delta_notches: f32,
        _bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        false
    }

    /// Handles virtual-key press. Return `true` to repaint.
    fn handle_key_down(&mut self, _vk: u16, _ctx: &HwViewContext) -> bool {
        false
    }

    fn handle_key_up(&mut self, _vk: u16, _ctx: &HwViewContext) -> bool {
        false
    }

    /// Handles decoded character input (`WM_CHAR` / `WindowEvent::TextChar`).
    /// Return `true` to repaint.
    fn handle_char(&mut self, _ch: char) -> bool {
        false
    }

    /// Handles pointer leaving the client window (`WM_MOUSELEAVE`).
    fn handle_pointer_leave(&mut self) {}

    /// Drop any in-flight press or drag without committing its value.
    fn cancel_pointer(&mut self) {}

    fn set_motion_allowed(&mut self, _allowed: bool) {}

    /// Advances any active view-local animations (e.g., dropdown popups).
    /// Returns `true` if a repaint is needed.
    fn poll_motion(&mut self, _now: std::time::Instant) -> bool {
        false
    }

    /// Returns the next demanded animation wakeup deadline, or `None` when idle.
    fn next_deadline(&self) -> Option<std::time::Instant> {
        None
    }

    /// Returns `true` when `pt` lies inside a non-close interactive button inside
    /// the title bar (e.g. Lighting settings gear) so it stays clickable instead of dragging.
    fn hit_test_title_bar_control(&self, _pt: DipPoint, _bounds: DipRect) -> bool {
        false
    }

    /// Invoked whenever the window transitions from hidden to visible so lazy caches
    /// released in `on_hidden()` re-activate even when re-shown directly (for example
    /// when Dashboard restores paired companion windows).
    fn on_shown(&mut self) {}

    /// Invoked whenever the window hides or closes so lazy caches/timers/surfaces drop.
    fn on_hidden(&mut self) {
        self.cancel_pointer();
    }
}

pub(crate) use preysense_ui::controls::{is_ctrl_held, is_shift_held};

/// Builds a `WindowTitleBar` with the canonical `{window_id}.BtnClose` automation ID.
pub fn title_bar_for(window_automation_id: &str) -> preysense_ui::controls::WindowTitleBar {
    preysense_ui::controls::WindowTitleBar {
        close_automation_id: format!("{window_automation_id}.BtnClose"),
        ..Default::default()
    }
}

/// Canonical Windows `PERFBOOSTMODE` (`0..=6`) localization keys shared across
/// Tuning and Game Configuration dropdowns.
pub const CPU_BOOST_MODE_KEYS: [StringKey; 7] = [
    StringKey::Disabled,
    StringKey::Enabled,
    StringKey::Aggressive,
    StringKey::Efficient_Enabled,
    StringKey::Efficient_Aggressive,
    StringKey::Aggressive_At_Guaranteed,
    StringKey::Efficient_Aggressive_At_Guaranteed,
];

/// Hit rect for a `Lucide.Settings` button immediately left of the title-bar close (`X`) button.
pub fn title_bar_settings_gear_rect(bar: DipRect) -> DipRect {
    DipRect::new(
        bar.right() - SpacingTokens::CLOSE_BUTTON_WIDTH * 2.0,
        bar.y,
        SpacingTokens::CLOSE_BUTTON_WIDTH,
        SpacingTokens::TITLE_BAR_HEIGHT,
    )
}

/// Draws the shared title-bar `Lucide.Settings` gear button beside the close (`X`) button.
pub fn draw_title_bar_settings_gear(
    canvas: &mut Canvas<'_>,
    bar: DipRect,
    hovered: bool,
    pressed: bool,
    theme: &ThemeTokens,
) -> Result<DipRect, RenderError> {
    let gear_hit = title_bar_settings_gear_rect(bar);
    if pressed {
        canvas.fill_rect(gear_hit, theme.button_second)?;
    } else if hovered {
        canvas.fill_rect(gear_hit, theme.button_hover)?;
    }
    preysense_ui::controls::ThemedIcon::stroke("Lucide.Settings").draw(
        canvas,
        DipRect::new(
            gear_hit.center_x() - 8.0,
            gear_hit.center_y() - 8.0,
            16.0,
            16.0,
        ),
        if hovered {
            theme.text_primary
        } else {
            theme.text_secondary
        },
    )?;
    Ok(gear_hit)
}

/// Draws `title_bar`, substituting `localized_title` whenever `title_bar.title`
/// is still empty or the default `"PreySense"` placeholder.
pub fn draw_localized_title_bar(
    title_bar: &preysense_ui::controls::WindowTitleBar,
    canvas: &mut Canvas<'_>,
    bar_rect: DipRect,
    theme: &ThemeTokens,
    locale: &str,
    localized_title: &str,
) -> Result<(), RenderError> {
    if title_bar.title.is_empty() || title_bar.title == "PreySense" {
        let mut copy = title_bar.clone();
        copy.title = localized_title.to_string();
        copy.draw(canvas, bar_rect, theme, locale)
    } else {
        title_bar.draw(canvas, bar_rect, theme, locale)
    }
}

/// Computes the clamped `(visible_rows, clamped_scroll_row)` pair so portrait
/// grids never clip a partial row on shorter work areas.
pub fn clamped_portrait_grid_viewport(
    grid: &preysense_ui::controls::VirtualPortraitGrid,
    available_height_dip: f32,
) -> (usize, usize) {
    let total_rows = grid.total_rows();
    let visible_rows = grid
        .layout
        .fit_complete_rows(available_height_dip.max(0.0), total_rows)
        .min(grid.viewport_rows.max(1))
        .max(1);
    let max_scroll = total_rows.saturating_sub(visible_rows);
    (visible_rows, grid.scroll_row.min(max_scroll))
}

/// Draws only realized complete rows of `grid` fitting inside `available_height_dip`.
pub fn draw_clamped_portrait_grid(
    grid: &preysense_ui::controls::VirtualPortraitGrid,
    canvas: &mut Canvas<'_>,
    origin: DipPoint,
    available_height_dip: f32,
    theme: &ThemeTokens,
    locale: &str,
) -> Result<(), RenderError> {
    let total_rows = grid.total_rows();
    if total_rows == 0 {
        return Ok(());
    }
    let (visible_rows, scroll_row) = clamped_portrait_grid_viewport(grid, available_height_dip);
    let clip_h = grid.layout.viewport_height_for_rows(visible_rows);
    let clip = DipRect::new(origin.x, origin.y, grid.layout.grid_content_width(), clip_h);
    let range = grid
        .layout
        .visible_row_range(scroll_row, visible_rows, total_rows);
    let cols = grid.layout.columns.max(1);
    canvas.push_clip(clip);
    for row in range {
        for col in 0..cols {
            let idx = row * cols + col;
            if idx >= grid.items.len() {
                break;
            }
            let local = grid.layout.slot_rect(idx, grid.items.len(), scroll_row);
            let rect = DipRect::new(
                origin.x + local.x,
                origin.y + local.y,
                local.width,
                local.height,
            );
            grid.items[idx].draw(canvas, rect, theme, locale)?;
        }
    }
    canvas.pop_clip();
    Ok(())
}

/// Maps a window-local DIP rect into physical screen coordinates relative to `origin_px`.
pub fn dip_rect_to_screen_px(rect: DipRect, origin_px: PxRect, dpi: DpiScale) -> PxRect {
    let local = dpi.dip_to_px_rect(rect);
    PxRect::new(
        origin_px.left + local.left,
        origin_px.top + local.top,
        origin_px.left + local.right,
        origin_px.top + local.bottom,
    )
}

/// Registers the canonical `{window_id}.BtnClose` title-bar close button node.
pub fn push_close_button_uia(
    store: &mut UiaTreeStore,
    root_id: u64,
    child_ids: &mut Vec<u64>,
    window_automation_id: &str,
    ctx: &HwViewContext,
    origin_px: PxRect,
) {
    let close_w = ctx
        .dpi
        .dip_to_px_x(SpacingTokens::CLOSE_BUTTON_WIDTH)
        .max(1);
    let close_h = ctx.dpi.dip_to_px_y(SpacingTokens::TITLE_BAR_HEIGHT).max(1);
    let close_px = PxRect::new(
        origin_px.right - close_w,
        origin_px.top,
        origin_px.right,
        origin_px.top + close_h,
    );
    push_uia_node(
        store,
        root_id,
        child_ids,
        root_id + 90,
        &format!("{window_automation_id}.BtnClose"),
        ctx.tr(StringKey::Close),
        UiaControlKind::Button,
        close_px,
        true,
        None,
        None,
        None,
        None,
    );
}

/// Registers every button in a `WindowFooterSurface` into the UIA tree using its
/// exact rendered rect, label, automation ID, and enabled state so centralized
/// cursor resolution (`cursor_for_hw_view` -> `cursor_for_control`) and UIA
/// automation stay in lockstep with what the footer draws.
#[allow(clippy::too_many_arguments)]
pub fn push_footer_buttons_uia(
    store: &mut UiaTreeStore,
    root_id: u64,
    child_ids: &mut Vec<u64>,
    base_node_id: u64,
    footer: &WindowFooterSurface,
    footer_rect: DipRect,
    ctx: &HwViewContext,
    origin_px: PxRect,
) {
    let rects = footer.action_rects(footer_rect);
    for (i, (btn, rect)) in footer.buttons.iter().zip(rects).enumerate() {
        push_uia_node(
            store,
            root_id,
            child_ids,
            base_node_id + i as u64,
            &btn.automation_id,
            &btn.label,
            UiaControlKind::Button,
            dip_rect_to_screen_px(rect, origin_px, ctx.dpi),
            !btn.state.disabled,
            None,
            None,
            None,
            None,
        );
    }
}

/// Builds a dormant `DashboardRenderer` (allocates zero GPU/Direct2D/DirectWrite resources).
pub fn create_dormant_renderer() -> DashboardRenderer {
    DashboardRenderer::new(RendererBackendMode::Software)
}

/// Converts canonical `WindowSurfaceSpec` into a `preysense_ui::window::WindowConfig`.
pub fn window_config_for(id: WindowSurfaceId, ctx: &HwViewContext, title: String) -> WindowConfig {
    let spec = spec_for(id);
    WindowConfig {
        title,
        width_dip: spec.width_dip as f32,
        height_dip: spec.height_dip.unwrap_or(480) as f32,
        min_width_dip: spec.min_width_dip.unwrap_or(spec.width_dip) as f32,
        max_width_dip: spec.max_width_dip.unwrap_or(spec.width_dip) as f32,
        max_height_dip: spec
            .max_height_dip
            .map(|h| h as f32)
            .unwrap_or_else(|| ctx.max_work_height_dip()),
        backdrop: ctx.backdrop_mode(),
        is_light_theme: ctx.theme.is_light,
        solid_background: ctx.theme.window_shell_bg,
        show_in_taskbar: spec.show_in_taskbar,
        topmost: false,
    }
}

/// Computes content width inside standard 14 DIP horizontal margins.
pub fn standard_content_rect(window_bounds: DipRect, top_y: f32, height: f32) -> DipRect {
    DipRect::new(
        window_bounds.x + SpacingTokens::WINDOW_CONTENT_MARGIN.left,
        top_y,
        (window_bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal()).max(0.0),
        height.max(0.0),
    )
}

/// The editor body scrolls between fixed navigation and footer controls.
pub(super) struct EditorViewport {
    pub rect: DipRect,
    pub footer: DipRect,
    pub scroll: ScrollViewState,
}

impl EditorViewport {
    pub fn height(top: f32, content_height: f32) -> f32 {
        top + content_height
            + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical()
            + WindowFooterSurface::desired_height()
    }

    pub fn new(bounds: DipRect, top: f32, content_height: f32, offset: f32) -> Self {
        Self::with_footer_height(
            bounds,
            top,
            content_height,
            offset,
            WindowFooterSurface::desired_height(),
        )
    }

    pub fn with_footer_height(
        bounds: DipRect,
        top: f32,
        content_height: f32,
        offset: f32,
        footer_h: f32,
    ) -> Self {
        let (gap, bottom) = if footer_h > 0.0 {
            let margin = SpacingTokens::WINDOW_FOOTER_MARGIN;
            (margin.top, margin.bottom)
        } else {
            (0.0, SpacingTokens::WINDOW_CONTENT_MARGIN.bottom)
        };
        let footer = standard_content_rect(bounds, bounds.bottom() - bottom - footer_h, footer_h);
        let y = bounds.y + top;
        let rect = DipRect::new(bounds.x, y, bounds.width, (footer.y - gap - y).max(0.0));
        let mut scroll = ScrollViewState {
            scroll_y: offset,
            viewport_height: rect.height,
            content_height,
        };
        scroll.scroll_by(0.0);
        Self {
            rect,
            footer,
            scroll,
        }
    }

    pub fn wheel(mut self, pt: DipPoint, delta: f32, offset: &mut f32) -> bool {
        if !self.rect.contains(pt) {
            return false;
        }
        let before = self.scroll.scroll_y;
        self.scroll.scroll_by(-delta * 48.0);
        *offset = self.scroll.scroll_y;
        before != *offset
    }

    pub fn draw_scrollbar(
        &self,
        canvas: &mut Canvas<'_>,
        theme: &ThemeTokens,
    ) -> Result<(), RenderError> {
        let track = DipRect::new(self.rect.right() - 10.0, self.rect.y, 8.0, self.rect.height);
        if self.scroll.max_scroll() > 0.5 {
            crate::views::common::record_scrollbar_track(track);
        }
        self.scroll.draw_scrollbar_with_expand(
            canvas,
            track,
            theme,
            false,
            crate::views::common::active_scrollbar_expand(),
        )
    }
}

/// Draws a standard section heading row inside a card.
pub fn draw_section_heading(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    title: &str,
    theme: &ThemeTokens,
    locale: &str,
) -> Result<(), RenderError> {
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_SECTION,
        TextWeight::SemiBold,
        locale,
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    canvas.draw_text(title, rect, &fmt, theme.text_primary, None)
}

/// Draws a standard section heading with a leading 14×14 Lucide icon (`20` DIP advance).
pub fn draw_section_heading_with_icon(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    icon_key: &'static str,
    title: &str,
    icon_color: Rgba,
    theme: &ThemeTokens,
    locale: &str,
) -> Result<(), RenderError> {
    preysense_ui::controls::ThemedIcon::stroke(icon_key).draw(
        canvas,
        DipRect::new(rect.x, rect.center_y() - 7.0, 14.0, 14.0),
        icon_color,
    )?;
    let title_rect = DipRect::new(
        rect.x + 20.0,
        rect.y,
        (rect.width - 20.0).max(0.0),
        rect.height,
    );
    draw_section_heading(canvas, title_rect, title, theme, locale)
}

/// Draws a quiet elevated status/metadata pill using `RadiiTokens::TELEMETRY_PILL`.
pub fn draw_pill(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    text: &str,
    fg: Rgba,
    bg: Rgba,
    locale: &str,
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(rect, preysense_ui::theme::RadiiTokens::TELEMETRY_PILL, bg)?;
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CAPTION,
        TextWeight::SemiBold,
        locale,
    )
    .with_tabular(true)
    .with_align(TextAlign::Center, VerticalAlign::Center)
    .with_ellipsis(true);
    canvas.draw_text(text, rect, &fmt, fg, None)
}

/// Standard full-width title bar rect anchored to the top of `bounds`.
pub fn title_bar_rect(bounds: DipRect) -> DipRect {
    DipRect::new(
        bounds.x,
        bounds.y,
        bounds.width,
        SpacingTokens::TITLE_BAR_HEIGHT,
    )
}

/// Standard 22 DIP slider header rect positioned directly above `track`.
pub fn slider_header_rect(track: DipRect) -> DipRect {
    DipRect::new(track.x, track.y - 22.0, track.width, 22.0)
}

pub use crate::views::common::draw_separator;

/// Helper to insert one UIA node into `UiaTreeStore` and link it to `root_id`.
#[allow(clippy::too_many_arguments)]
pub fn push_uia_node(
    store: &mut UiaTreeStore,
    root_id: u64,
    child_ids: &mut Vec<u64>,
    node_id: u64,
    automation_id: &str,
    name: &str,
    control_type: UiaControlKind,
    bounds_screen_px: PxRect,
    is_enabled: bool,
    value: Option<String>,
    toggle_state: Option<bool>,
    range_value: Option<UiaRangeState>,
    is_selected: Option<bool>,
) {
    child_ids.push(node_id);
    store.upsert(UiaNodeSnapshot {
        id: node_id,
        parent_id: Some(root_id),
        child_ids: Vec::new(),
        automation_id: automation_id.to_string(),
        name: name.to_string(),
        help_text: String::new(),
        control_type,
        bounds_screen_px,
        is_enabled,
        is_offscreen: bounds_screen_px.width() <= 0 || bounds_screen_px.height() <= 0,
        is_keyboard_focusable: is_enabled
            && !matches!(control_type, UiaControlKind::Text | UiaControlKind::Group),
        has_keyboard_focus: false,
        value,
        is_read_only: matches!(control_type, UiaControlKind::Text | UiaControlKind::Group),
        toggle_state,
        range_value,
        is_selected,
    });
}

/// Registers a window's root UIA snapshot with its collected child IDs.
pub fn finish_uia_root(
    store: &mut UiaTreeStore,
    root_id: u64,
    automation_id: &str,
    name: &str,
    bounds_screen_px: PxRect,
    child_ids: Vec<u64>,
) {
    store.set_root(root_id);
    store.upsert(UiaNodeSnapshot {
        id: root_id,
        parent_id: None,
        child_ids,
        automation_id: automation_id.to_string(),
        name: name.to_string(),
        help_text: String::new(),
        control_type: UiaControlKind::Window,
        bounds_screen_px,
        is_enabled: true,
        is_offscreen: false,
        is_keyboard_focusable: true,
        has_keyboard_focus: false,
        value: None,
        is_read_only: false,
        toggle_state: None,
        range_value: None,
        is_selected: None,
    });
}

/// Clamps desired size against `work_area` height at current DPI.
pub fn clamp_window_size(width_dip: f32, content_height_dip: f32, ctx: &HwViewContext) -> DipSize {
    let max_h = ctx.max_work_height_dip();
    DipSize::new(width_dip, content_height_dip.min(max_h).max(120.0))
}

/// Formats `PowerMode` label in active locale.
pub fn power_mode_label(mode: PowerMode, ctx: &HwViewContext) -> &'static str {
    match mode {
        PowerMode::Eco => ctx.tr(StringKey::Eco),
        PowerMode::Quiet => ctx.tr(StringKey::Quiet),
        PowerMode::Balanced => ctx.tr(StringKey::Balanced),
        PowerMode::Performance => ctx.tr(StringKey::Performance),
        PowerMode::Turbo => ctx.tr(StringKey::Turbo),
    }
}

/// Converts `0..=4` selector index to `PowerMode` in canonical order.
pub fn power_mode_from_index(idx: usize) -> PowerMode {
    PowerMode::ALL
        .get(idx)
        .copied()
        .unwrap_or(PowerMode::Balanced)
}

/// Converts `PowerMode` to `0..=4` selector index in canonical order.
pub fn power_mode_to_index(mode: PowerMode) -> usize {
    PowerMode::ALL.iter().position(|&m| m == mode).unwrap_or(2)
}

/// Validates and parses an editable integer inside a string (used by numeric inputs).
pub fn parse_bounded_i32(text: &str, min: i32, max: i32) -> Option<i32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val = trimmed.parse::<i32>().ok()?;
    Some(val.clamp(min, max))
}
