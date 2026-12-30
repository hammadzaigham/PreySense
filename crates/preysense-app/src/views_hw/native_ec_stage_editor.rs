//! `Fans.NativeAdvancedWindow` — NativeEcStageEditorWindow (width 680, `ShowInTaskbar = false`).
//!
//! Contracts enforced (`DESIGN.md` §3 + AGENTS.md):
//! - Stage 0 lead-in: rise and delay editable, fall protected; RPM editable `0..ceiling`.
//! - Stages 1–10: editable thresholds & RPM bounded by the configured Stage 11 ceiling.
//! - Stage 11 terminal: independent CPU/GPU ceiling RPM fields editable from `0` through
//!   factory maximum **ONLY on qualified PHN16S-71 EC 1.08 firmware**!
//! - Structural terminal fields (`cpu_rise_c`, `cpu_fall_c`, `gpu_rise_c`, `gpu_fall_c`,
//!   `transition_counter_raw`, `filter_enabled`) are ALWAYS protected read-only.
//! - Zero artificial min RPM clamps (`0 RPM` allowed on every fan).

use preysense_core::fans::types::{NativeFanTableLayout, NativeFieldAccess};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, SettingSliderRow, SettingValueRow,
    WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;
use std::time::Instant;

use crate::automation_ids;
use crate::fan_editor_state::{DISABLED_TRIP_CELSIUS, clamp_stage_11_ceiling};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, NativeEcStageRecord,
    draw_localized_title_bar, finish_uia_root, push_close_button_uia, push_uia_node,
    standard_content_rect,
};
use super::tuning_settings::finish_slider;

/// Firmware qualification gate controlling Stage 11 independent ceiling editability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeStageFirmwareProfile {
    /// Verified PHN16S-71 EC 1.08: Stage 0 lead-in, Stages 1–10 editable,
    /// Stage 11 terminal CPU/GPU ceilings independently editable `0..=factory_max`
    /// while all structural terminal fields stay read-only.
    QualifiedPhn16s71Ec108,
    /// Any other / unqualified firmware layout: Stage 11 is strictly read-only.
    #[default]
    OtherOrUnqualified,
}

/// Per-field edit permissions matching `NativeStageFieldPermissions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StageFieldPermissions {
    pub cpu_rise: bool,
    pub cpu_fall: bool,
    pub cpu_rpm: bool,
    pub gpu_rise: bool,
    pub gpu_fall: bool,
    pub gpu_rpm: bool,
    pub transition_delay: bool,
    pub is_terminal_custom_ceiling: bool,
}

/// Decodes raw EC transition counter (`0`/`0xFF` -> 0s off, `1..=254` -> seconds).
pub fn decode_delay_seconds(raw: u8) -> u8 {
    if raw == 0 || raw == 0xFF {
        0
    } else {
        raw.clamp(1, 254)
    }
}

/// Encodes delay seconds back into raw EC transition counter (`0` -> `0xFF`, `1..=254`).
pub fn encode_delay_counter(seconds: u8) -> u8 {
    if seconds == 0 {
        0xFF
    } else {
        seconds.clamp(1, 254)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageHit {
    Row(usize),
    Field(usize),
    Delay,
    Reset,
    Save,
}

struct StageLayout {
    viewport: EditorViewport,
    table: DipRect,
    controls_card: DipRect,
    fields: [DipRect; 6],
    delay: DipRect,
}

const TABLE_HEADER_H: f32 = 42.0;
const TABLE_ROW_H: f32 = 24.0;
const TABLE_COL_WIDTHS: [f32; 7] = [92.0, 58.0, 58.0, 74.0, 58.0, 58.0, 74.0];
const CONTROLS_CARD_H: f32 = 2.0 * SpacingTokens::CARD_PADDING + 2.0 * 40.0 + 34.0 + 12.0 + 50.0;

// Visual order is also the UI Automation order, with CPU/GPU paired in each row.
const FIELDS: [(&str, StringKey); 6] = [
    ("Fans.NativeCpuRiseRow", StringKey::Native_Cpu_Rise),
    ("Fans.NativeGpuRiseRow", StringKey::Native_Gpu_Rise),
    ("Fans.NativeCpuFallRow", StringKey::Native_Cpu_Fall),
    ("Fans.NativeGpuFallRow", StringKey::Native_Gpu_Fall),
    ("Fans.NativeCpuRpmRow", StringKey::Native_Cpu_Rpm),
    ("Fans.NativeGpuRpmRow", StringKey::Native_Gpu_Rpm),
];

fn field_values(s: &NativeEcStageRecord) -> [i32; 6] {
    [
        s.cpu_rise_c,
        s.gpu_rise_c,
        s.cpu_fall_c,
        s.gpu_fall_c,
        s.cpu_target_rpm,
        s.gpu_target_rpm,
    ]
}

impl StageFieldPermissions {
    fn editable(self) -> [bool; 6] {
        [
            self.cpu_rise,
            self.gpu_rise,
            self.cpu_fall,
            self.gpu_fall,
            self.cpu_rpm,
            self.gpu_rpm,
        ]
    }
}

impl StageLayout {
    fn row(&self, i: usize) -> DipRect {
        DipRect::new(
            self.table.x + 8.0,
            self.table.y + TABLE_HEADER_H + 4.0 + i as f32 * TABLE_ROW_H,
            self.table.width - 16.0,
            22.0,
        )
    }

    /// Computes `[x, width]` for columns `0..=7` inside `row_rect`.
    fn column_spans(row_rect: DipRect) -> [(f32, f32); 8] {
        let mut x = row_rect.x + 8.0;
        let mut out = [(0.0, 0.0); 8];
        for (i, w) in TABLE_COL_WIDTHS.into_iter().enumerate() {
            out[i] = (x, w);
            x += w;
        }
        let rem = (row_rect.right() - 8.0 - x).max(48.0);
        out[7] = (x, rem);
        out
    }

    // All six value boxes reserve the same trailing space for their units.
    fn field(&self, i: usize) -> DipRect {
        let row = self.fields[i];
        let unit_w = SettingValueRow::unit_width(if i < 4 { "°C" } else { "RPM" });
        DipRect::new(
            row.right() - unit_w - 72.0,
            row.center_y() - 15.0,
            72.0,
            30.0,
        )
    }
}

#[derive(Debug, Clone)]
struct StageEdit {
    stage: usize,
    column: usize,
    initial: i32,
    origin_x: f32,
    text: Option<String>,
}

/// View state for `Fans.NativeAdvancedWindow` (`NativeEcStageEditorWindow`).
#[derive(Debug, Clone)]
pub struct NativeEcStageEditorView {
    pub title_bar: WindowTitleBar,
    pub firmware_profile: NativeStageFirmwareProfile,
    pub(crate) source_mode: Option<preysense_contracts::PowerMode>,
    pub factory_max_cpu_rpm: i32,
    pub factory_max_gpu_rpm: i32,
    pub stages: Vec<NativeEcStageRecord>,
    pub selected_index: usize,
    pub active_stage_index: Option<usize>,
    pub transition_delay_slider: SettingSliderRow,
    pub validation_error: Option<String>,
    loaded_stages: Vec<NativeEcStageRecord>,
    pub(super) factory_filters: [bool; 11],
    edit: Option<StageEdit>,
    hover: Option<StageHit>,
    pressed: Option<StageHit>,
    scroll_y: f32,
    motion: preysense_ui::motion::MotionEngine,
    pending_actions: Vec<HwViewAction>,
}

impl NativeEcStageEditorView {
    pub fn unavailable() -> Self {
        Self::new(
            NativeStageFirmwareProfile::OtherOrUnqualified,
            0,
            0,
            Vec::new(),
        )
    }

    pub fn has_qualified_table(&self) -> bool {
        self.firmware_profile == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108
            && self.factory_max_cpu_rpm > 0
            && self.factory_max_gpu_rpm > 0
            && self.loaded_stages.len() == 12
            && self.stages.len() == 12
    }

    pub fn new(
        firmware_profile: NativeStageFirmwareProfile,
        factory_max_cpu_rpm: i32,
        factory_max_gpu_rpm: i32,
        mut stages: Vec<NativeEcStageRecord>,
    ) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::fans::NATIVE_ADVANCED_WINDOW);
        let max_cpu = factory_max_cpu_rpm.max(0);
        let max_gpu = factory_max_gpu_rpm.max(0);
        if stages.len() != 12 {
            // A partial or differently shaped table cannot establish the terminal record.
            stages.clear();
        } else if firmware_profile == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108 {
            let term = &mut stages[11];
            term.cpu_target_rpm = clamp_stage_11_ceiling(term.cpu_target_rpm, max_cpu);
            term.gpu_target_rpm = clamp_stage_11_ceiling(term.gpu_target_rpm, max_gpu);
        }

        let mut transition_delay_slider = SettingSliderRow::new("", 0.0, 254.0, 0.0);
        transition_delay_slider.small_change = 1.0;
        transition_delay_slider.large_change = 10.0;
        transition_delay_slider.drag_snap_step = 1.0;
        transition_delay_slider.unit = "s".to_string();
        transition_delay_slider.automation_id = "Fans.NativeTransitionDelaySlider".to_string();

        Self {
            title_bar,
            firmware_profile,
            source_mode: None,
            factory_max_cpu_rpm: max_cpu,
            factory_max_gpu_rpm: max_gpu,
            factory_filters: std::array::from_fn(|i| {
                stages.get(i).is_some_and(|s| s.filter_enabled)
            }),
            loaded_stages: stages.clone(),
            stages,
            edit: None,
            hover: None,
            pressed: None,
            selected_index: 0,
            active_stage_index: None,
            transition_delay_slider,
            validation_error: None,
            scroll_y: 0.0,
            motion: preysense_ui::motion::MotionEngine::default(),
            pending_actions: Vec::new(),
        }
    }

    pub fn stage_permissions(&self, index: usize) -> StageFieldPermissions {
        if !self.has_qualified_table() || index >= self.stages.len() {
            return StageFieldPermissions::default();
        }
        let layout = NativeFanTableLayout::neo16s();
        let fields = match index {
            0 => layout.lead_in_permissions,
            1..=10 => layout.normal_permissions,
            _ => layout.terminal_permissions,
        };
        StageFieldPermissions {
            cpu_rise: fields.cpu_rise == NativeFieldAccess::Editable,
            gpu_rise: fields.gpu_rise == NativeFieldAccess::Editable,
            cpu_fall: fields.cpu_fall == NativeFieldAccess::Editable,
            gpu_fall: fields.gpu_fall == NativeFieldAccess::Editable,
            cpu_rpm: fields.cpu_target_rpm == NativeFieldAccess::Editable,
            gpu_rpm: fields.gpu_target_rpm == NativeFieldAccess::Editable,
            transition_delay: fields.transition_counter == NativeFieldAccess::Editable,
            is_terminal_custom_ceiling: fields.is_terminal_custom_ceiling,
        }
    }

    pub fn normal_stage_ceilings(&self) -> (i32, i32) {
        if self.firmware_profile == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108
            && let Some(term) = self.stages.get(11)
        {
            return (
                clamp_stage_11_ceiling(term.cpu_target_rpm, self.factory_max_cpu_rpm),
                clamp_stage_11_ceiling(term.gpu_target_rpm, self.factory_max_gpu_rpm),
            );
        }
        (self.factory_max_cpu_rpm, self.factory_max_gpu_rpm)
    }

    /// Attempts to edit a stage's CPU/GPU rise/fall temperatures, honoring permissions.
    pub fn set_stage_temperatures(
        &mut self,
        index: usize,
        cpu_rise_c: Option<i32>,
        cpu_fall_c: Option<i32>,
        gpu_rise_c: Option<i32>,
        gpu_fall_c: Option<i32>,
    ) -> bool {
        let perms = self.stage_permissions(index);
        let Some(stage) = self.stages.get_mut(index) else {
            return false;
        };
        let mut changed = false;
        if let Some(v) = cpu_rise_c
            && perms.cpu_rise
        {
            let rise = v.clamp(0, DISABLED_TRIP_CELSIUS);
            if rise != stage.cpu_rise_c {
                stage.cpu_rise_c = rise;
                stage.filter_enabled = rise < DISABLED_TRIP_CELSIUS || self.factory_filters[index];
            }
            changed = true;
        }
        if let Some(v) = cpu_fall_c
            && perms.cpu_fall
        {
            stage.cpu_fall_c = v.clamp(0, DISABLED_TRIP_CELSIUS);
            changed = true;
        }
        if let Some(v) = gpu_rise_c
            && perms.gpu_rise
        {
            stage.gpu_rise_c = v.clamp(0, DISABLED_TRIP_CELSIUS);
            changed = true;
        }
        if let Some(v) = gpu_fall_c
            && perms.gpu_fall
        {
            stage.gpu_fall_c = v.clamp(0, DISABLED_TRIP_CELSIUS);
            changed = true;
        }
        changed
    }

    /// Attempts to edit a stage's CPU/GPU target RPM (0 RPM always allowed).
    /// On Stage 11, edits succeed ONLY on qualified PHN16S-71 EC 1.08 and clamp normal
    /// stages 0..=10 down to stay within the configured ceiling.
    pub fn set_stage_rpm(
        &mut self,
        index: usize,
        cpu_rpm: Option<i32>,
        gpu_rpm: Option<i32>,
    ) -> bool {
        let perms = self.stage_permissions(index);
        let (normal_cpu_cap, normal_gpu_cap) = self.normal_stage_ceilings();
        let cpu_cap = if perms.is_terminal_custom_ceiling {
            self.factory_max_cpu_rpm
        } else {
            normal_cpu_cap
        };
        let gpu_cap = if perms.is_terminal_custom_ceiling {
            self.factory_max_gpu_rpm
        } else {
            normal_gpu_cap
        };

        let Some(stage) = self.stages.get_mut(index) else {
            return false;
        };
        let mut changed = false;
        if let Some(v) = cpu_rpm
            && perms.cpu_rpm
        {
            stage.cpu_target_rpm = clamp_stage_11_ceiling(v, cpu_cap);
            changed = true;
        }
        if let Some(v) = gpu_rpm
            && perms.gpu_rpm
        {
            stage.gpu_target_rpm = clamp_stage_11_ceiling(v, gpu_cap);
            changed = true;
        }
        if changed && perms.is_terminal_custom_ceiling {
            self.clamp_normal_stages_to_ceiling();
        }
        changed
    }

    /// Attempts to edit raw transition delay counter (`0` = Off / `0xFF`).
    pub fn set_stage_delay_seconds(&mut self, index: usize, seconds: u8) -> bool {
        if !self.stage_permissions(index).transition_delay {
            return false;
        }
        let Some(stage) = self.stages.get_mut(index) else {
            return false;
        };
        stage.transition_counter_raw = encode_delay_counter(seconds);
        self.transition_delay_slider
            .set_value_from_code(seconds.min(254) as f64);
        true
    }

    fn clamp_normal_stages_to_ceiling(&mut self) {
        let (max_cpu, max_gpu) = self.normal_stage_ceilings();
        for s in self.stages.iter_mut().take(11) {
            if s.cpu_target_rpm > max_cpu {
                s.cpu_target_rpm = max_cpu;
            }
            if s.gpu_target_rpm > max_gpu {
                s.gpu_target_rpm = max_gpu;
            }
        }
    }

    pub fn select_stage(&mut self, index: usize) {
        if self.stages.is_empty() {
            return;
        }
        let clamped = index.min(self.stages.len() - 1);
        self.selected_index = clamped;
        let delay = decode_delay_seconds(self.stages[clamped].transition_counter_raw);
        self.transition_delay_slider
            .set_value_from_code(delay.min(254) as f64);
    }

    pub fn format_stage_row_text(
        idx: usize,
        stage: &NativeEcStageRecord,
        ctx: &HwViewContext,
    ) -> String {
        let stage_label = preysense_i18n::format_key(
            ctx.locale,
            StringKey::Native_Stage_Row_Format,
            &[&idx.to_string()],
        );
        let delay_s = decode_delay_seconds(stage.transition_counter_raw);
        let delay_value = if delay_s == 0 {
            ctx.tr(StringKey::Off).to_string()
        } else {
            format!("{delay_s}s")
        };
        let rpm = ctx.tr(StringKey::RPM);
        format!(
            "{stage_label}   CPU {}°/{}° {} {rpm}   GPU {}°/{}° {} {rpm}   {}: {delay_value}",
            stage.cpu_rise_c,
            stage.cpu_fall_c,
            stage.cpu_target_rpm,
            stage.gpu_rise_c,
            stage.gpu_fall_c,
            stage.gpu_target_rpm,
            ctx.tr(StringKey::Native_Transition_Delay),
        )
    }

    pub fn click_save(&mut self) {
        if !self.has_qualified_table() {
            return;
        }
        self.validation_error = None;
        let (max_cpu, max_gpu) = self.normal_stage_ceilings();
        let custom_cpu = (max_cpu != self.factory_max_cpu_rpm).then_some(max_cpu);
        let custom_gpu = (max_gpu != self.factory_max_gpu_rpm).then_some(max_gpu);
        let mut writable = self.stages[..11].to_vec();
        for s in &mut writable {
            s.cpu_target_rpm = clamp_stage_11_ceiling(s.cpu_target_rpm, max_cpu);
            s.gpu_target_rpm = clamp_stage_11_ceiling(s.gpu_target_rpm, max_gpu);
        }
        self.pending_actions.push(HwViewAction::SaveNativeEcStages {
            stages: writable,
            custom_cpu_ceiling_rpm: custom_cpu,
            custom_gpu_ceiling_rpm: custom_gpu,
        });
    }

    fn layout(&self, bounds: DipRect) -> StageLayout {
        let viewport = self.viewport(bounds);
        let pad = SpacingTokens::CARD_PADDING;
        let table = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            TABLE_HEADER_H + self.stages.len() as f32 * TABLE_ROW_H + 8.0,
        );
        let controls_card = standard_content_rect(
            bounds,
            table.bottom() + SpacingTokens::MAIN_SECTION_MARGIN,
            CONTROLS_CARD_H,
        );
        let inner_x = controls_card.x + pad;
        let inner_w = (controls_card.width - pad * 2.0).max(0.0);
        let width = (inner_w - 16.0) * 0.5;
        let fields = std::array::from_fn(|i| {
            let unit_inset = if i < 4 {
                SettingValueRow::unit_width("RPM") - SettingValueRow::unit_width("°C")
            } else {
                0.0
            };
            DipRect::new(
                inner_x + (i % 2) as f32 * (width + 16.0),
                controls_card.y + pad + (i / 2) as f32 * 40.0,
                width - unit_inset,
                34.0,
            )
        });
        let delay = DipRect::new(inner_x, fields[4].bottom() + 12.0 + 20.0, inner_w, 30.0);
        StageLayout {
            viewport,
            table,
            controls_card,
            fields,
            delay,
        }
    }

    fn footer(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        reset.automation_id = "Fans.NativeResetButton".to_string();
        reset.state.disabled = !self.has_qualified_table();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "Fans.NativeSaveButton".to_string();
        save.state.disabled = !ctx.can_write_hardware || !self.has_qualified_table();
        for (button, hit) in [(&mut reset, StageHit::Reset), (&mut save, StageHit::Save)] {
            let disabled = button.state.disabled;
            button.state.hovered = !disabled && self.hover == Some(hit);
            button.state.pressed = !disabled && self.pressed == Some(hit);
        }
        WindowFooterSurface {
            buttons: vec![reset, save],
        }
    }

    fn hit(&self, pt: DipPoint, l: &StageLayout, ctx: &HwViewContext) -> Option<StageHit> {
        if !self.has_qualified_table() {
            return None;
        }
        if l.viewport.footer.contains(pt) {
            let rects = self.footer(ctx).action_rects(l.viewport.footer);
            if rects[0].contains(pt) {
                return Some(StageHit::Reset);
            }
            if ctx.can_write_hardware && rects[1].contains(pt) {
                return Some(StageHit::Save);
            }
        }
        if !l.viewport.rect.contains(pt) {
            return None;
        }
        if let Some(i) = (0..self.stages.len()).find(|&i| l.row(i).contains(pt)) {
            return Some(StageHit::Row(i));
        }
        if !ctx.can_write_hardware {
            return None;
        }
        let perms = self.stage_permissions(self.selected_index);
        for (i, enabled) in perms.editable().into_iter().enumerate() {
            if enabled && l.field(i).contains(pt) {
                return Some(StageHit::Field(i));
            }
        }
        (perms.transition_delay
            && !self.transition_delay_slider.state.disabled
            && l.delay.contains(pt))
        .then_some(StageHit::Delay)
    }

    fn apply_field(&mut self, index: usize, column: usize, value: i32) -> bool {
        match column {
            0 => self.set_stage_temperatures(index, Some(value), None, None, None),
            1 => self.set_stage_temperatures(index, None, None, Some(value), None),
            2 => self.set_stage_temperatures(index, None, Some(value), None, None),
            3 => self.set_stage_temperatures(index, None, None, None, Some(value)),
            4 => self.set_stage_rpm(index, Some(value), None),
            5 => self.set_stage_rpm(index, None, Some(value)),
            _ => false,
        }
    }

    fn field_cap(&self, column: usize) -> i32 {
        if column < 4 {
            return DISABLED_TRIP_CELSIUS;
        }
        let (cpu, gpu) = if self
            .stage_permissions(self.selected_index)
            .is_terminal_custom_ceiling
        {
            (self.factory_max_cpu_rpm, self.factory_max_gpu_rpm)
        } else {
            self.normal_stage_ceilings()
        };
        [cpu, gpu][column - 4]
    }

    // Only apply a completed number. Typing the first digit of a ceiling must
    // never truncate all the normal stages to that intermediate value.
    fn finish_edit(&mut self, ctx: &HwViewContext) {
        if let Some(edit) = self.edit.take()
            && ctx.can_write_hardware
            && edit.stage == self.selected_index
            && let Some(value) = edit.text.and_then(|s| s.parse::<i32>().ok())
        {
            self.apply_field(edit.stage, edit.column, value);
        }
    }

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 12.0;

    fn body_height(&self) -> f32 {
        if !self.has_qualified_table() {
            return CONTROLS_CARD_H;
        }
        // Stage table headers + rows, plus padded card for RPM controls and transition delay.
        TABLE_HEADER_H
            + self.stages.len() as f32 * TABLE_ROW_H
            + 8.0
            + SpacingTokens::MAIN_SECTION_MARGIN
            + CONTROLS_CARD_H
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, Self::BODY_TOP, self.body_height(), self.scroll_y)
    }
}

impl HwViewSurface for NativeEcStageEditorView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::NativeEcStageEditor
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::Advanced_Stage_Editor).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        EditorViewport::height(Self::BODY_TOP, self.body_height()).min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let l = self.layout(bounds);
        match self.pressed {
            Some(StageHit::Delay) if ctx.can_write_hardware => {
                let slider = &mut self.transition_delay_slider;
                let old = slider.draft_value;
                return slider.drag_to_x(l.delay, pt.x, Instant::now()) != old;
            }
            Some(StageHit::Field(i)) if ctx.can_write_hardware => {
                let cap = self.field_cap(i);
                if let Some(edit) = self.edit.as_mut() {
                    let dx = pt.x - edit.origin_x;
                    if dx.abs() >= 2.0 || edit.text.is_some() {
                        let value =
                            (edit.initial + (dx * cap as f32 / 160.0).round() as i32).clamp(0, cap);
                        edit.text = Some(value.to_string());
                        return true;
                    }
                }
            }
            _ => {}
        }
        let hit = self.hit(pt, &l, ctx);
        let prev = std::mem::replace(&mut self.hover, hit);
        prev != hit
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let l = self.layout(bounds);
        let edited = self.edit.is_some();
        self.finish_edit(ctx);
        self.pressed = self.hit(pt, &l, ctx);
        self.hover = self.pressed;
        match self.pressed {
            Some(StageHit::Field(column)) => {
                let stage = self.stages[self.selected_index];
                self.edit = Some(StageEdit {
                    stage: self.selected_index,
                    column,
                    initial: field_values(&stage)[column],
                    origin_x: pt.x,
                    text: None,
                });
            }
            Some(StageHit::Delay) => {
                self.transition_delay_slider
                    .set_value_from_code(decode_delay_seconds(
                        self.stages[self.selected_index].transition_counter_raw,
                    ) as f64);
                self.transition_delay_slider
                    .drag_to_x(l.delay, pt.x, Instant::now());
            }
            _ => {}
        }
        edited || self.pressed.is_some()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left || self.pressed.is_none() {
            return false;
        }
        self.handle_pointer_move(pt, bounds, ctx);
        match self.pressed.take() {
            Some(StageHit::Field(_)) => {
                if self.edit.as_ref().is_some_and(|e| e.text.is_some()) {
                    self.finish_edit(ctx);
                }
            }
            Some(StageHit::Delay) => {
                if ctx.can_write_hardware
                    && !self.transition_delay_slider.state.disabled
                    && let Some(value) = finish_slider(&mut self.transition_delay_slider)
                {
                    self.set_stage_delay_seconds(self.selected_index, value as u8);
                } else {
                    self.transition_delay_slider.cancel_drag();
                    self.select_stage(self.selected_index);
                }
            }
            Some(hit) if self.hover == Some(hit) => match hit {
                StageHit::Row(i) => self.select_stage(i),
                StageHit::Save => self.click_save(),
                StageHit::Reset => {
                    self.stages.clone_from(&self.loaded_stages);
                    self.select_stage(self.selected_index);
                    self.validation_error = None;
                }
                _ => {}
            },
            _ => {}
        }
        self.hover = None;
        true
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        if !self.has_qualified_table() || self.pressed.is_some() {
            return false;
        }
        let Some(edit) = self.edit.as_ref() else {
            return false;
        };
        if !ctx.can_write_hardware {
            self.edit = None;
            return true;
        }
        let cap = self.field_cap(edit.column);
        let edit = self.edit.as_mut().expect("focused stage field");
        match vk {
            0x08 => {
                let text = edit.text.get_or_insert_with(|| edit.initial.to_string());
                text.pop();
            }
            0x1b => {
                self.edit = None;
            }
            0x26 | 0x28 => {
                let value = edit
                    .text
                    .as_ref()
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(edit.initial);
                edit.text = Some(
                    (value + if vk == 0x26 { 1 } else { -1 })
                        .clamp(0, cap)
                        .to_string(),
                );
            }
            0x0d => self.finish_edit(ctx),
            _ => return false,
        }
        true
    }

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        if !self.has_qualified_table() || !ctx.can_write_hardware {
            return false;
        }
        let l = self.layout(bounds);
        if !l.viewport.rect.contains(pt) {
            return false;
        }
        let perms = self.stage_permissions(self.selected_index);
        perms
            .editable()
            .into_iter()
            .enumerate()
            .any(|(i, enabled)| enabled && l.field(i).contains(pt))
    }

    fn handle_char(&mut self, ch: char) -> bool {
        if !self.has_qualified_table() || self.pressed.is_some() || !ch.is_ascii_digit() {
            return false;
        }
        let Some(edit) = self.edit.as_mut() else {
            return false;
        };
        let text = edit.text.get_or_insert_with(String::new);
        if text.len() < 6 {
            text.push(ch);
            true
        } else {
            false
        }
    }

    fn cancel_pointer(&mut self) {
        self.edit = None;
        self.hover = None;
        if self.pressed.take() == Some(StageHit::Delay) {
            self.transition_delay_slider.cancel_drag();
            self.select_stage(self.selected_index);
        }
    }

    fn on_hidden(&mut self) {
        self.cancel_pointer();
        self.motion.clear_all();
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.pressed.is_some() {
            return false;
        }
        self.hover = None;
        self.viewport(bounds).wheel(pt, delta, &mut self.scroll_y)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        let l = self.layout(bounds);
        match self.hit(pt, &l, ctx)? {
            StageHit::Field(_) => Some(preysense_ui::window::CursorKind::IBeam),
            StageHit::Row(_) | StageHit::Delay | StageHit::Reset | StageHit::Save => {
                Some(preysense_ui::window::CursorKind::Hand)
            }
        }
    }

    fn handle_uia_edit(&mut self, id: &str, value: Option<&str>) -> bool {
        let perms = self.stage_permissions(self.selected_index);
        let Some(column) = FIELDS.iter().position(|(name, _)| *name == id) else {
            return false;
        };
        if !perms.editable()[column] || self.pressed.is_some() {
            return false;
        }
        if let Some(text) = value {
            let text = text.trim();
            if text.is_empty() || text.len() > 6 || !text.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            let Ok(value) = text.parse::<i32>() else {
                return false;
            };
            // Like pointer edits, UI Automation changes the draft until Save.
            self.apply_field(self.selected_index, column, value);
        } else if self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.column == column && edit.stage == self.selected_index)
        {
            return true;
        }
        let stage = self.stages[self.selected_index];
        self.edit = Some(StageEdit {
            stage: self.selected_index,
            column,
            initial: field_values(&stage)[column],
            origin_x: 0.0,
            text: None,
        });
        true
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1401;
        let mut children = Vec::new();
        let l = self.layout(ctx.client_bounds(origin_px));
        let screen = |r| super::common::dip_rect_to_screen_px(r, origin_px, ctx.dpi);
        let body = |r: DipRect| screen(r.intersect(l.viewport.rect).unwrap_or(DipRect::ZERO));
        let footer = self.footer(ctx).action_rects(l.viewport.footer);
        let available = self.has_qualified_table();
        if available {
            let sel = self.selected_index.min(self.stages.len() - 1);
            let perms = self.stage_permissions(sel);
            let stage = &self.stages[sel];

            push_uia_node(
                store,
                root_id,
                &mut children,
                1402,
                "Fans.NativeStageList",
                ctx.tr(StringKey::Native_Stage_Header),
                UiaControlKind::Group,
                body(l.table),
                true,
                Some(preysense_i18n::format_key(
                    ctx.locale,
                    StringKey::Native_Stage_Row_Format,
                    &[&self.selected_index.to_string()],
                )),
                None,
                None,
                None,
            );
            for (column, (id, key)) in FIELDS.into_iter().enumerate() {
                let enabled = perms.editable()[column] && ctx.can_write_hardware;
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1403 + column as u64,
                    id,
                    ctx.tr(key),
                    if enabled {
                        UiaControlKind::Edit
                    } else {
                        UiaControlKind::Text
                    },
                    body(l.field(column)),
                    enabled,
                    Some(
                        self.edit
                            .as_ref()
                            .filter(|edit| edit.column == column && edit.stage == sel)
                            .and_then(|edit| edit.text.clone())
                            .unwrap_or_else(|| field_values(stage)[column].to_string()),
                    ),
                    None,
                    None,
                    None,
                );
            }
            let delay_enabled = perms.transition_delay
                && ctx.can_write_hardware
                && !self.transition_delay_slider.state.disabled;
            let delay_sec = if delay_enabled && self.pressed == Some(StageHit::Delay) {
                self.transition_delay_slider.draft_value as u8
            } else {
                decode_delay_seconds(stage.transition_counter_raw)
            };
            let delay_text = if delay_sec == 0 {
                ctx.tr(StringKey::Off).to_string()
            } else {
                format!("{delay_sec} s")
            };
            push_uia_node(
                store,
                root_id,
                &mut children,
                1410,
                "Fans.NativeTransitionDelaySlider",
                ctx.tr(StringKey::Native_Transition_Delay),
                UiaControlKind::Slider,
                body(l.delay),
                delay_enabled,
                Some(delay_text),
                None,
                Some(UiaRangeState {
                    value: delay_sec as f64,
                    min: 0.0,
                    max: 254.0,
                    small_change: 1.0,
                    large_change: 10.0,
                }),
                None,
            );
        } else {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1402,
                "Fans.NativeStageList",
                ctx.tr(StringKey::Fan_Factory_Curve_Unavailable),
                UiaControlKind::Group,
                screen(l.viewport.rect),
                false,
                None,
                None,
                None,
                None,
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1411,
            "Fans.NativeSaveButton",
            ctx.tr(StringKey::Save),
            UiaControlKind::Button,
            screen(footer[1]),
            available && ctx.can_write_hardware,
            None,
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1412,
            "Fans.NativeResetButton",
            ctx.tr(StringKey::Reset),
            UiaControlKind::Button,
            screen(footer[0]),
            available,
            None,
            None,
            None,
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::fans::NATIVE_ADVANCED_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::fans::NATIVE_ADVANCED_WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let bar = DipRect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            SpacingTokens::TITLE_BAR_HEIGHT,
        );
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Advanced_Stage_Editor),
        )?;

        let l = self.layout(bounds);
        let viewport = &l.viewport;
        if !self.has_qualified_table() {
            let format = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Normal,
                loc,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center)
            .with_wrap(true);
            canvas.draw_text(
                ctx.tr(StringKey::Fan_Factory_Curve_Unavailable),
                viewport.rect,
                &format,
                theme.text_secondary,
                None,
            )?;
            return self.footer(ctx).draw(canvas, viewport.footer, theme, loc);
        }
        canvas.push_clip(viewport.rect);
        let table_rect = l.table;
        canvas.fill_rounded_rect(table_rect, RadiiTokens::CARD, theme.elevated_card_bg)?;

        // Group header pills ("CPU" / "GPU") and aligned column headers matching XAML.
        let hdr_row = DipRect::new(
            table_rect.x + 8.0,
            table_rect.y + 4.0,
            table_rect.width - 16.0,
            18.0,
        );
        let cols = StageLayout::column_spans(hdr_row);
        let group_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::SemiBold,
            loc,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center);
        let col_hdr_left = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::SemiBold,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let col_hdr_right = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::SemiBold,
            loc,
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);

        let cpu_pill = DipRect::new(
            cols[1].0 + 16.0,
            table_rect.y + 6.0,
            cols[1].1 + cols[2].1 + cols[3].1 - 16.0,
            16.0,
        );
        let gpu_pill = DipRect::new(
            cols[4].0 + 16.0,
            table_rect.y + 6.0,
            cols[4].1 + cols[5].1 + cols[6].1 - 16.0,
            16.0,
        );
        canvas.fill_rounded_rect(cpu_pill, RadiiTokens::TELEMETRY_PILL, theme.card_bg)?;
        canvas.fill_rounded_rect(gpu_pill, RadiiTokens::TELEMETRY_PILL, theme.card_bg)?;
        canvas.draw_text("CPU", cpu_pill, &group_fmt, theme.text_primary, None)?;
        canvas.draw_text("GPU", gpu_pill, &group_fmt, theme.text_primary, None)?;

        let sub_y = table_rect.y + 23.0;
        let sub_h = 17.0;
        let rise_lbl = ctx.tr(StringKey::Native_Rising_Temperature);
        let fall_lbl = ctx.tr(StringKey::Native_Falling_Temperature);
        let rpm_lbl = ctx.tr(StringKey::RPM);
        let delay_lbl = ctx.tr(StringKey::Native_Transition_Delay);
        canvas.draw_text(
            ctx.tr(StringKey::Native_Stage_Header),
            DipRect::new(cols[0].0 + 4.0, sub_y, (cols[0].1 - 4.0).max(20.0), sub_h),
            &col_hdr_left,
            theme.text_secondary,
            None,
        )?;
        for (col_idx, label) in [
            (1, rise_lbl),
            (2, fall_lbl),
            (3, rpm_lbl),
            (4, rise_lbl),
            (5, fall_lbl),
            (6, rpm_lbl),
            (7, delay_lbl),
        ] {
            canvas.draw_text(
                label,
                DipRect::new(cols[col_idx].0, sub_y, cols[col_idx].1, sub_h),
                &col_hdr_right,
                theme.text_secondary,
                None,
            )?;
        }

        // Subtle divider below headers.
        canvas.fill_rect(
            DipRect::new(
                table_rect.x + 8.0,
                table_rect.y + TABLE_HEADER_H,
                table_rect.width - 16.0,
                1.0,
            ),
            theme.border_subtle,
        )?;

        let cell_left = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::SemiBold,
            loc,
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let cell_left_bold = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Bold,
            loc,
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let cell_right = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            loc,
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);

        let off_str = ctx.tr(StringKey::Off);
        for (idx, s) in self.stages.iter().enumerate() {
            let row_rect = l.row(idx);
            let is_selected = idx == self.selected_index;
            let is_active = self.active_stage_index == Some(idx);
            if is_selected {
                canvas.fill_rounded_rect(row_rect, 5.0, theme.card_bg)?;
                canvas.fill_rounded_rect(
                    DipRect::new(row_rect.x + 2.0, row_rect.center_y() - 7.0, 3.0, 14.0),
                    1.5,
                    theme.accent,
                )?;
            } else if self.hover == Some(StageHit::Row(idx)) {
                canvas.fill_rounded_rect(row_rect, 5.0, theme.button_hover)?;
            }
            let rcols = StageLayout::column_spans(row_rect);
            let stage_label = preysense_i18n::format_key(
                ctx.locale,
                StringKey::Native_Stage_Row_Format,
                &[&idx.to_string()],
            );
            let mut label_x = rcols[0].0 + 4.0;
            let mut label_w = (rcols[0].1 - 4.0).max(20.0);
            if is_active {
                canvas.fill_ellipse(
                    DipPoint::new(label_x + 3.5, row_rect.center_y()),
                    3.5,
                    3.5,
                    theme.accent,
                )?;
                label_x += 12.0;
                label_w = (label_w - 12.0).max(20.0);
            }
            let stage_fg = if is_active {
                theme.accent
            } else {
                theme.text_primary
            };
            canvas.draw_text(
                &stage_label,
                DipRect::new(label_x, row_rect.y, label_w, row_rect.height),
                if is_active {
                    &cell_left_bold
                } else {
                    &cell_left
                },
                stage_fg,
                None,
            )?;

            let perms = self.stage_permissions(idx);
            let cpu_rise_fg = if perms.cpu_rise {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let gpu_rise_fg = if perms.gpu_rise {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let cpu_rpm_fg = if perms.cpu_rpm {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let gpu_rpm_fg = if perms.gpu_rpm {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let delay_s = if is_selected && self.pressed == Some(StageHit::Delay) {
                self.transition_delay_slider.draft_value.round() as u8
            } else {
                decode_delay_seconds(s.transition_counter_raw)
            };
            let delay_text = if delay_s == 0 {
                off_str.to_string()
            } else {
                format!("{delay_s}s")
            };

            let fmt_ec_temp = |temp_c: i32| -> String {
                if temp_c >= DISABLED_TRIP_CELSIUS {
                    off_str.to_string()
                } else {
                    format!("{temp_c}°C")
                }
            };
            let cells: [(usize, String, _); 7] = [
                (1, fmt_ec_temp(s.cpu_rise_c), cpu_rise_fg),
                (2, fmt_ec_temp(s.cpu_fall_c), theme.text_secondary),
                (3, s.cpu_target_rpm.to_string(), cpu_rpm_fg),
                (4, fmt_ec_temp(s.gpu_rise_c), gpu_rise_fg),
                (5, fmt_ec_temp(s.gpu_fall_c), theme.text_secondary),
                (6, s.gpu_target_rpm.to_string(), gpu_rpm_fg),
                (7, delay_text, theme.text_secondary),
            ];
            for (ci, text, color) in cells {
                canvas.draw_text(
                    &text,
                    DipRect::new(rcols[ci].0, row_rect.y, rcols[ci].1, row_rect.height),
                    &cell_right,
                    color,
                    None,
                )?;
            }
        }

        let sel = self.selected_index.min(self.stages.len() - 1);
        let stage = &self.stages[sel];
        let perms = self.stage_permissions(sel);

        canvas.fill_rounded_rect(l.controls_card, RadiiTokens::CARD, theme.card_bg)?;

        for (i, (aid, key)) in FIELDS.into_iter().enumerate() {
            let editable = perms.editable()[i];
            let label = ctx.tr(key);
            let unit = if i < 4 { "°C" } else { ctx.tr(StringKey::RPM) };
            let val = field_values(stage)[i].to_string();
            let edit = self
                .edit
                .as_ref()
                .filter(|e| e.column == i && e.stage == sel);
            let disabled = !editable || !ctx.can_write_hardware;
            let vr = SettingValueRow {
                title: label.to_string(),
                value_text: edit.and_then(|e| e.text.clone()).unwrap_or(val),
                unit: unit.to_string(),
                show_stepper: editable,
                state: preysense_ui::controls::InteractionState {
                    keyboard_focused: !disabled && edit.is_some(),
                    hovered: !disabled && self.hover == Some(StageHit::Field(i)),
                    disabled,
                    ..Default::default()
                },
                automation_id: aid.to_string(),
            };
            vr.draw(canvas, l.fields[i], theme, loc)?;
        }

        let mut delay_slider = self.transition_delay_slider.clone();
        delay_slider.title = ctx.tr(StringKey::Native_Transition_Delay).to_string();
        delay_slider.zero_value_text = Some(ctx.tr(StringKey::Off).to_string());
        delay_slider.state.disabled |= !perms.transition_delay || !ctx.can_write_hardware;
        delay_slider.state.pressed =
            !delay_slider.state.disabled && self.pressed == Some(StageHit::Delay);
        delay_slider.state.hovered =
            !delay_slider.state.disabled && self.hover == Some(StageHit::Delay);
        if !delay_slider.state.pressed {
            delay_slider
                .set_value_from_code(decode_delay_seconds(stage.transition_counter_raw) as f64);
        }
        delay_slider.automation_id = "Fans.NativeDelaySlider".to_string();
        delay_slider.draw(
            canvas,
            DipRect::new(l.delay.x, l.delay.y - 20.0, l.delay.width, 20.0),
            l.delay,
            theme,
            loc,
        )?;

        let footer = self.footer(ctx);
        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        footer.draw(canvas, viewport.footer, theme, loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::views_hw::mode_settings::click;

    fn factory_stages() -> Vec<NativeEcStageRecord> {
        (0..12)
            .map(|i| NativeEcStageRecord {
                cpu_rise_c: if i == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    40 + i
                },
                cpu_fall_c: if i == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    38 + i
                },
                cpu_target_rpm: if i == 11 { 6800 } else { 0 },
                gpu_rise_c: if i == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    40 + i
                },
                gpu_fall_c: if i == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    38 + i
                },
                gpu_target_rpm: if i == 11 { 6400 } else { 0 },
                transition_counter_raw: 0xFF,
                filter_enabled: false,
            })
            .collect()
    }

    #[test]
    fn uia_stage_cells_and_footer_match_hit_targets_after_scrolling() {
        let ctx = HwViewContext::default();
        let mut v = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            factory_stages(),
        );
        v.select_stage(1);
        v.scroll_y = 500.0;
        let origin = PxRect::new(70, 100, 750, 470);
        let l = v.layout(ctx.client_bounds(origin));
        let mut store = UiaTreeStore::new(Default::default(), 1401);
        v.register_uia(&mut store, &ctx, origin);
        let temp = store.get(1403).unwrap();
        assert!(!temp.is_read_only && !temp.is_offscreen);
        for (id, hit) in [
            (1403, StageHit::Field(0)),
            (1404, StageHit::Field(1)),
            (1405, StageHit::Field(2)),
            (1406, StageHit::Field(3)),
            (1407, StageHit::Field(4)),
            (1408, StageHit::Field(5)),
            (1410, StageHit::Delay),
            (1411, StageHit::Save),
            (1412, StageHit::Reset),
        ] {
            let r = store.get(id).unwrap().bounds_screen_px;
            let pt = DipPoint::new(
                (r.left + r.width() / 2 - origin.left) as f32,
                (r.top + r.height() / 2 - origin.top) as f32,
            );
            assert_eq!(v.hit(pt, &l, &ctx), Some(hit));
        }
        assert!(v.handle_uia_edit("Fans.NativeCpuRiseRow", Some("50")));
        assert_eq!(v.stages[1].cpu_rise_c, 50);
        assert!(v.stages[1].filter_enabled);
        assert!(v.handle_uia_edit("Fans.NativeCpuRiseRow", Some("127")));
        assert!(!v.stages[1].filter_enabled);
        assert!(!v.handle_uia_edit("Fans.NativeCpuRpmRow", Some("-1")));
        assert!(v.handle_uia_edit("Fans.NativeCpuRpmRow", Some("2400")));
        assert_eq!(v.stages[1].cpu_target_rpm, 2400);
        assert!(v.drain_actions().is_empty());
    }

    #[test]
    fn stage_click_edit_drag_reset_and_save_keep_terminal_structure() {
        let ctx = HwViewContext::default();
        let mut v = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            factory_stages(),
        );
        let bounds = DipRect::new(0.0, 0.0, 680.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);
        let footer = v.footer(&ctx).action_rects(l.viewport.footer);
        click(&mut v, bounds, l.row(4));
        assert_eq!(v.selected_index, 4);
        for (column, digits) in ["79", "70", "65", "57"].iter().enumerate() {
            click(&mut v, bounds, l.field(column));
            for digit in digits.bytes() {
                assert!(v.handle_char(char::from(digit)));
            }
            assert!(v.handle_key_down(0x0d, &ctx));
        }
        assert_eq!(field_values(&v.stages[4])[..4], [79, 70, 65, 57]);
        v.click_save();
        assert!(matches!(v.drain_actions().as_slice(),
            [HwViewAction::SaveNativeEcStages { stages, .. }]
            if field_values(&stages[4])[..4] == [79, 70, 65, 57]));
        click(&mut v, bounds, l.delay);
        assert_eq!(v.stages[4].transition_counter_raw, 127);
        click(&mut v, bounds, l.row(11));
        let original = v.stages[11];
        click(&mut v, bounds, l.field(4));
        assert!(v.handle_char('0'));
        v.handle_key_down(0x0d, &ctx);
        assert_eq!(v.normal_stage_ceilings(), (0, 6400));
        click(&mut v, bounds, footer[0]);
        assert_eq!(v.stages[11], original);
        let r = l.field(5);
        let start = DipPoint::new(r.center_x(), r.center_y());
        let end = DipPoint::new(start.x - 200.0, start.y);
        v.handle_pointer_down(start, MouseButton::Left, bounds, &ctx);
        v.handle_pointer_move(end, bounds, &ctx);
        v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert_eq!(v.normal_stage_ceilings(), (6800, 0));
        assert_eq!(
            v.stages[11],
            NativeEcStageRecord {
                gpu_target_rpm: 0,
                ..original
            }
        );
        click(&mut v, bounds, footer[1]);
        assert!(
            matches!(v.drain_actions().as_slice(),[HwViewAction::SaveNativeEcStages{custom_cpu_ceiling_rpm:None,custom_gpu_ceiling_rpm:Some(0),stages}] if stages.len()==11)
        );
        assert!(!v.handle_key_down(0x1b, &ctx));
        assert!(v.drain_actions().is_empty());
    }

    #[test]
    fn missing_or_unqualified_tables_cannot_be_edited_or_saved() {
        use NativeStageFirmwareProfile::{OtherOrUnqualified, QualifiedPhn16s71Ec108};

        let ctx = HwViewContext::default();
        let mut partial = factory_stages();
        partial.pop();
        let mut oversized = factory_stages();
        oversized.push(oversized[11]);
        for mut v in [
            NativeEcStageEditorView::unavailable(),
            NativeEcStageEditorView::new(QualifiedPhn16s71Ec108, 6800, 6400, vec![]),
            NativeEcStageEditorView::new(QualifiedPhn16s71Ec108, 6800, 6400, partial),
            NativeEcStageEditorView::new(QualifiedPhn16s71Ec108, 6800, 6400, oversized),
            NativeEcStageEditorView::new(QualifiedPhn16s71Ec108, 0, 6400, factory_stages()),
            NativeEcStageEditorView::new(OtherOrUnqualified, 6800, 6400, factory_stages()),
        ] {
            assert!(!v.has_qualified_table());
            assert!(!v.set_stage_rpm(1, Some(0), Some(0)));
            assert!(!v.set_stage_delay_seconds(1, 10));
            assert!(v.footer(&ctx).buttons[1].state.disabled);
            let bounds = DipRect::new(0.0, 0.0, 680.0, v.measure_height_dip(&ctx));
            let l = v.layout(bounds);
            let save = v.footer(&ctx).action_rects(l.viewport.footer)[1];
            for r in [save, l.field(4), l.field(5), l.delay] {
                assert!(!v.handle_pointer_down(
                    DipPoint::new(r.center_x(), r.center_y()),
                    MouseButton::Left,
                    bounds,
                    &ctx
                ));
            }
            let mut store = UiaTreeStore::new(Default::default(), 1401);
            v.register_uia(&mut store, &ctx, PxRect::new(0, 0, 680, 600));
            assert!(!store.get(1411).unwrap().is_enabled);
            assert!(store.get(1403).is_none());
            v.click_save();
            assert!(v.drain_actions().is_empty());
        }
        assert!(NativeEcStageEditorView::unavailable().stages.is_empty());
    }

    #[test]
    fn stage_11_ceiling_is_editable_only_on_qualified_phn16s71_ec108_and_protects_structure() {
        let mut qualified = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            factory_stages(),
        );
        assert_eq!(qualified.spec().width_dip, 680);
        assert!(qualified.spec().show_in_taskbar);

        // Stage 0 cannot fall to a lower stage.
        assert!(qualified.set_stage_temperatures(0, Some(30), None, Some(35), None));
        assert!(qualified.set_stage_delay_seconds(0, 3));
        assert!(!qualified.set_stage_temperatures(0, None, Some(10), None, Some(12)));
        assert!(qualified.set_stage_rpm(0, Some(0), Some(0)));

        // Stage 11 structural fields ALWAYS protected.
        assert!(!qualified.set_stage_temperatures(11, Some(99), Some(90), Some(99), Some(90)));
        assert!(!qualified.set_stage_delay_seconds(11, 10));

        // Stage 11 independent CPU/GPU ceilings editable 0..=factory_max on qualified firmware.
        assert!(qualified.set_stage_rpm(10, Some(6000), Some(5800)));
        assert!(qualified.set_stage_rpm(11, Some(5000), Some(0)));
        assert_eq!(qualified.stages[11].cpu_target_rpm, 5000);
        assert_eq!(qualified.stages[11].gpu_target_rpm, 0);
        // Normal stage 10 clamped to updated Stage 11 ceilings!
        assert_eq!(qualified.stages[10].cpu_target_rpm, 5000);
        assert_eq!(qualified.stages[10].gpu_target_rpm, 0);

        // Unqualified / other firmware locks Stage 11 RPM completely.
        let mut other = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::OtherOrUnqualified,
            6800,
            6400,
            factory_stages(),
        );
        assert!(!other.set_stage_rpm(11, Some(4000), Some(4000)));
        assert_eq!(other.stages[11].cpu_target_rpm, 6800);
        assert_eq!(other.stages[11].gpu_target_rpm, 6400);
    }

    #[test]
    fn save_clamps_preloaded_stages_and_overrange_terminal_and_syncs_delay() {
        let mut stages: Vec<NativeEcStageRecord> = (0..12)
            .map(|i| NativeEcStageRecord {
                cpu_rise_c: 40 + i,
                cpu_fall_c: 38 + i,
                cpu_target_rpm: if i == 11 { 9999 } else { 6500 },
                gpu_rise_c: 40 + i,
                gpu_fall_c: 38 + i,
                gpu_target_rpm: if i == 11 { 5000 } else { 6200 },
                transition_counter_raw: if i == 3 { 12 } else { 0xFF },
                filter_enabled: false,
            })
            .collect();
        stages[10].cpu_target_rpm = 7500;
        let mut view = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            stages,
        );
        // Out-of-range terminal CPU RPM clamped to factory max (6800).
        assert_eq!(view.stages[11].cpu_target_rpm, 6800);
        assert_eq!(view.stages[11].gpu_target_rpm, 5000);

        view.select_stage(3);
        assert_eq!(view.transition_delay_slider.draft_value, 12.0);

        view.click_save();
        match view.drain_actions().pop().expect("save emitted") {
            HwViewAction::SaveNativeEcStages {
                stages,
                custom_cpu_ceiling_rpm,
                custom_gpu_ceiling_rpm,
            } => {
                assert_eq!(stages.len(), 11);
                assert_eq!(stages[10].cpu_target_rpm, 6800);
                assert_eq!(stages[10].gpu_target_rpm, 5000);
                assert_eq!(custom_cpu_ceiling_rpm, None);
                assert_eq!(custom_gpu_ceiling_rpm, Some(5000));
            }
            other => panic!("unexpected action: {other:?}"),
        }
    }

    #[test]
    fn stage_row_format_is_localized_across_all_7_locales() {
        let stage = NativeEcStageRecord {
            cpu_rise_c: 55,
            cpu_fall_c: 50,
            cpu_target_rpm: 2800,
            gpu_rise_c: 58,
            gpu_fall_c: 52,
            gpu_target_rpm: 2600,
            transition_counter_raw: 0xFF,
            filter_enabled: false,
        };
        for locale in preysense_i18n::Locale::ALL {
            let ctx = HwViewContext {
                locale,
                ..Default::default()
            };
            let expected_stage =
                preysense_i18n::format_key(locale, StringKey::Native_Stage_Row_Format, &["4"]);
            let row = NativeEcStageEditorView::format_stage_row_text(4, &stage, &ctx);
            assert!(row.starts_with(&expected_stage));
            let rpm = ctx.tr(StringKey::RPM);
            assert!(row.contains(&format!("2800 {rpm}")));
            assert!(row.contains(&format!("2600 {rpm}")));
            assert!(row.contains(ctx.tr(StringKey::Native_Transition_Delay)));
            assert!(row.contains(ctx.tr(StringKey::Off)));
        }
    }

    #[test]
    fn table_columns_fit_five_digit_rpm_without_clipping_and_unqualified_blocks_keys() {
        let mut unqualified = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::OtherOrUnqualified,
            6800,
            6400,
            factory_stages(),
        );
        let ctx = HwViewContext::default();
        // Disabled/unqualified table must ignore keyboard stage selection.
        assert!(!unqualified.handle_key_down(0x28, &ctx));
        assert_eq!(unqualified.selected_index, 0);

        let qualified = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            factory_stages(),
        );
        let bounds = DipRect::new(0.0, 0.0, 680.0, qualified.measure_height_dip(&ctx));
        let layout = qualified.layout(bounds);
        let row = layout.row(0);
        let spans = StageLayout::column_spans(row);
        // CPU RPM (col 3) and GPU RPM (col 6) each have >= 72 DIP for up to 5-digit RPM values,
        // and all 8 columns fit strictly inside the row with right padding.
        assert!(spans[3].1 >= 72.0);
        assert!(spans[6].1 >= 72.0);
        assert!(spans[7].0 + spans[7].1 <= row.right() - 7.5);
    }
}
