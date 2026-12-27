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
        if search.inner.text().is_empty() {
            let mut empty = search.clone();
            empty.inner.placeholder = self.tr(StringKey::Search_games).to_string();
            empty.draw(canvas, rect, &self.theme, self.locale_code())
        } else {
            search.draw(canvas, rect, &self.theme, self.locale_code())
        }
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

/// Typed command/intent events emitted by `views_hw` views.
///
/// The app coordinator executes these asynchronously off the UI thread so views
/// never touch hardware registers, WMI, NVAPI, or `preysense.json` directly.
#[derive(Debug, Clone, PartialEq)]
pub enum HwViewAction {
    // Lifecycle & navigation
    CloseWindow(WindowSurfaceId),
    OpenWindow(WindowSurfaceId),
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
        tau_index: u8,
        apply_cpu_processor_policy: bool,
        p_core_max_mhz: u32,
        e_core_max_mhz: u32,
        apply_gpu_limits: bool,
        gpu_power_cap_watts: Option<u32>,
        gpu_mode_tile: GpuModeTile,
    },
    ApplyTuningProfile {
        mode: PowerMode,
        pl1_watts: Option<i32>,
        pl2_watts: Option<i32>,
        tau_index: u8,
        gpu_power_cap_watts: Option<u32>,
        gpu_mode_tile: GpuModeTile,
    },
    ResetTuningProfile(PowerMode),
    CommitCpuThermalLimit {
        enabled: bool,
        target_celsius: Option<i32>,
        reset: bool,
    },
    SetIntelEpoOwnership(bool),
    ApplyIntelEpoOverride,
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
    SetZoneBrightness {
        zone: u8,
        percent: u8,
    },
    SelectLightingEffect {
        device: LightingTargetDevice,
        effect_id: String,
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
    SetSyncAllZones(bool),
    SetSyncAllBarLeds(bool),
    SetRandomColors(bool),
    FillAllKeys(Rgba),
    ClearAllKeys,
    PaintCell {
        cell: usize,
        color: Option<Rgba>,
    },
    FillLightBarGradient,
    SelectStaticPreset(String),
    SaveLightingModeColor {
        mode: PowerMode,
        color: Rgba,
    },
    ResetLightingModeColors,
    SetBacklightTimeoutSeconds(u16),
    SetDemoBeat(bool),
    CommitAnimationFrames,

    // Games, Config, Discovery & QuickGaming
    LaunchGame(String),
    RetryGameLaunch(String),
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
    ClearArtworkCache,
    UpdateSteamGridDbApiKey(String),
    StartDirectoryScan(Vec<String>),
    CancelDiscoveryScan,
    ImportDiscoveredGames(Vec<GameProfile>),
    SaveQuickTuningProfile {
        game_id: String,
        draft: Box<GameConfigDraft>,
    },
    ApplyQuickTuningSession {
        game_id: String,
        draft: Box<GameConfigDraft>,
    },

    // Overlay & Metrics
    SetOverlayEnabled(bool),
    SetOverlayTheme(OverlayTheme),
    SetOverlayScale(u16),
    SetOverlayOpacity(u8),
    SetOverlayTextOpacity(u8),
    SetOverlayPosition {
        horizontal: OverlayHorizontalAnchor,
        vertical: OverlayVerticalAnchor,
    },
    SetOverlayOrientation(OverlayOrientation),
    SetOverlayEntryGap(u8),
    SetOverlayShowFps(bool),
    SetOverlayShowCpu(bool),
    SetOverlayShowGpu(bool),
    SetOverlayShowHeaders(bool),
    SetOverlayShowLabels(bool),
    SetOverlaySlots(Vec<OverlayMetricSlot>),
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

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError>;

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

    /// Invoked whenever the window hides or closes so lazy caches/timers/surfaces drop.
    fn on_hidden(&mut self) {}
}

/// Builds a `WindowTitleBar` with the canonical `{window_id}.BtnClose` automation ID.
pub fn title_bar_for(window_automation_id: &str) -> preysense_ui::controls::WindowTitleBar {
    preysense_ui::controls::WindowTitleBar {
        close_automation_id: format!("{window_automation_id}.BtnClose"),
        ..Default::default()
    }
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

/// Registers the canonical `{window_id}.BtnClose` title-bar close button node.
pub fn push_close_button_uia(
    store: &mut UiaTreeStore,
    root_id: u64,
    child_ids: &mut Vec<u64>,
    window_automation_id: &str,
    ctx: &HwViewContext,
    origin_px: PxRect,
) {
    push_uia_node(
        store,
        root_id,
        child_ids,
        root_id + 90,
        &format!("{window_automation_id}.BtnClose"),
        ctx.tr(StringKey::Close),
        UiaControlKind::Button,
        origin_px,
        true,
        None,
        None,
        None,
        None,
    );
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
        backdrop: ctx.backdrop,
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
        self.scroll
            .draw_scrollbar(canvas, track, theme, false, false)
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

/// Draws subtle horizontal separator inside a card.
pub fn draw_separator(
    canvas: &mut Canvas<'_>,
    x: f32,
    y: f32,
    width: f32,
    theme: &ThemeTokens,
) -> Result<(), RenderError> {
    canvas.draw_line(
        DipPoint::new(x, y),
        DipPoint::new(x + width.max(0.0), y),
        theme.separator,
        1.0,
        false,
    )
}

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
        is_offscreen: false,
        is_keyboard_focusable: is_enabled,
        has_keyboard_focus: false,
        value,
        is_read_only: false,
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
