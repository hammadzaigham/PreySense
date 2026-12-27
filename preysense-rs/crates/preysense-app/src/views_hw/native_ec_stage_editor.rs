//! `Fans.NativeAdvancedWindow` — NativeEcStageEditorWindow (width 680, `ShowInTaskbar = false`).
//!
//! Contracts enforced (`DESIGN.md` §3 + AGENTS.md):
//! - Stage 0 lead-in: rise/fall thresholds protected read-only; RPM editable `0..ceiling`.
//! - Stages 1–10: editable thresholds & RPM bounded by the configured Stage 11 ceiling.
//! - Stage 11 terminal: independent CPU/GPU ceiling RPM fields editable from `0` through
//!   factory maximum **ONLY on qualified PHN16S-71 EC 1.08 firmware**!
//! - Structural terminal fields (`cpu_rise_c`, `cpu_fall_c`, `gpu_rise_c`, `gpu_fall_c`,
//!   `transition_counter_raw`, `filter_enabled`) are ALWAYS protected read-only.
//! - Zero artificial min RPM clamps (`0 RPM` allowed on every fan).

use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, SettingSliderRow, SettingValueRow, WindowFooterSurface, WindowTitleBar,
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
use super::tuning_settings::{cancel_slider, finish_slider};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    Rpm(usize),
    Delay,
    Reset,
    Save,
}

struct StageLayout {
    viewport: EditorViewport,
    table: DipRect,
    rpm: [DipRect; 2],
    delay: DipRect,
}

impl StageLayout {
    fn row(&self, i: usize) -> DipRect {
        DipRect::new(
            self.table.x + 8.0,
            self.table.y + 4.0 + i as f32 * 24.0,
            self.table.width - 16.0,
            22.0,
        )
    }

    // SettingValueRow reserves a 28 DIP unit label after its 72 x 30 edit box.
    fn field(&self, i: usize) -> DipRect {
        let row = self.rpm[i];
        DipRect::new(row.right() - 100.0, row.center_y() - 15.0, 72.0, 30.0)
    }
}

#[derive(Debug, Clone)]
struct RpmEdit {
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
    pub factory_max_cpu_rpm: i32,
    pub factory_max_gpu_rpm: i32,
    pub stages: Vec<NativeEcStageRecord>,
    pub selected_index: usize,
    pub active_stage_index: Option<usize>,
    pub transition_delay_slider: SettingSliderRow,
    pub validation_error: Option<String>,
    loaded_stages: Vec<NativeEcStageRecord>,
    edit: Option<RpmEdit>,
    hover: Option<StageHit>,
    pressed: Option<StageHit>,
    scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl NativeEcStageEditorView {
    pub fn new(
        firmware_profile: NativeStageFirmwareProfile,
        factory_max_cpu_rpm: i32,
        factory_max_gpu_rpm: i32,
        mut stages: Vec<NativeEcStageRecord>,
    ) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::fans::NATIVE_ADVANCED_WINDOW);
        let max_cpu = factory_max_cpu_rpm.max(0);
        let max_gpu = factory_max_gpu_rpm.max(0);
        while stages.len() < 12 {
            let idx = stages.len();
            stages.push(NativeEcStageRecord {
                cpu_rise_c: if idx == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    40 + idx as i32 * 5
                },
                cpu_fall_c: if idx == 0 {
                    0
                } else if idx == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    38 + idx as i32 * 5
                },
                cpu_target_rpm: if idx == 11 { max_cpu } else { 0 },
                gpu_rise_c: if idx == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    40 + idx as i32 * 5
                },
                gpu_fall_c: if idx == 0 {
                    0
                } else if idx == 11 {
                    DISABLED_TRIP_CELSIUS
                } else {
                    38 + idx as i32 * 5
                },
                gpu_target_rpm: if idx == 11 { max_gpu } else { 0 },
                transition_counter_raw: 0xFF,
                filter_enabled: false,
            });
        }
        stages.truncate(12);
        if firmware_profile == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108
            && let Some(term) = stages.get_mut(11)
        {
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
            factory_max_cpu_rpm: max_cpu,
            factory_max_gpu_rpm: max_gpu,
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
            pending_actions: Vec::new(),
        }
    }

    pub fn stage_permissions(&self, index: usize) -> StageFieldPermissions {
        if index == 0 {
            // Stage 0 is lead-in: rise/fall thresholds protected; RPM 0..ceiling editable.
            StageFieldPermissions {
                cpu_rise: false,
                cpu_fall: false,
                cpu_rpm: true,
                gpu_rise: false,
                gpu_fall: false,
                gpu_rpm: true,
                transition_delay: false,
                is_terminal_custom_ceiling: false,
            }
        } else if (1..=10).contains(&index) {
            StageFieldPermissions {
                cpu_rise: true,
                cpu_fall: true,
                cpu_rpm: true,
                gpu_rise: true,
                gpu_fall: true,
                gpu_rpm: true,
                transition_delay: true,
                is_terminal_custom_ceiling: false,
            }
        } else {
            // Stage 11 terminal: independent 0..=factory_max CPU/GPU ceilings ONLY on qualified
            // PHN16S-71 EC 1.08 firmware. Structural terminal fields are ALWAYS protected.
            let allow_ceiling_edit =
                self.firmware_profile == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108;
            StageFieldPermissions {
                cpu_rise: false,
                cpu_fall: false,
                cpu_rpm: allow_ceiling_edit,
                gpu_rise: false,
                gpu_fall: false,
                gpu_rpm: allow_ceiling_edit,
                transition_delay: false,
                is_terminal_custom_ceiling: allow_ceiling_edit,
            }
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
            stage.cpu_rise_c = v.clamp(0, DISABLED_TRIP_CELSIUS);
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
        self.validation_error = None;
        let (max_cpu, max_gpu) = self.normal_stage_ceilings();
        let (custom_cpu, custom_gpu) = if self.firmware_profile
            == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108
            && let Some(term) = self.stages.get(11)
        {
            let eff_cpu = clamp_stage_11_ceiling(term.cpu_target_rpm, self.factory_max_cpu_rpm);
            let eff_gpu = clamp_stage_11_ceiling(term.gpu_target_rpm, self.factory_max_gpu_rpm);
            (
                (eff_cpu != self.factory_max_cpu_rpm).then_some(eff_cpu),
                (eff_gpu != self.factory_max_gpu_rpm).then_some(eff_gpu),
            )
        } else {
            (None, None)
        };
        let end = self.stages.len().min(11);
        let mut writable = self.stages[..end].to_vec();
        if self.firmware_profile == NativeStageFirmwareProfile::QualifiedPhn16s71Ec108 {
            for s in &mut writable {
                s.cpu_target_rpm = clamp_stage_11_ceiling(s.cpu_target_rpm, max_cpu);
                s.gpu_target_rpm = clamp_stage_11_ceiling(s.gpu_target_rpm, max_gpu);
            }
        }
        self.pending_actions.push(HwViewAction::SaveNativeEcStages {
            stages: writable,
            custom_cpu_ceiling_rpm: custom_cpu,
            custom_gpu_ceiling_rpm: custom_gpu,
        });
    }

    fn layout(&self, bounds: DipRect) -> StageLayout {
        let viewport = self.viewport(bounds);
        let table = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            self.stages.len() as f32 * 24.0 + 8.0,
        );
        let width = (table.width - 16.0) * 0.5;
        let rpm = [0.0, 1.0].map(|i| {
            DipRect::new(
                table.x + i * (width + 16.0),
                table.bottom() + 10.0,
                width,
                34.0,
            )
        });
        let delay = DipRect::new(table.x, rpm[0].y + 62.0, table.width, 30.0);
        StageLayout {
            viewport,
            table,
            rpm,
            delay,
        }
    }

    fn footer(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        reset.automation_id = "Fans.NativeResetButton".to_string();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "Fans.NativeSaveButton".to_string();
        save.state.disabled = !ctx.can_write_hardware;
        for (button, hit) in [(&mut reset, StageHit::Reset), (&mut save, StageHit::Save)] {
            button.state.hovered = self.hover == Some(hit);
            button.state.pressed = self.pressed == Some(hit);
        }
        WindowFooterSurface {
            buttons: vec![reset, save],
        }
    }

    fn hit(&self, pt: DipPoint, l: &StageLayout, ctx: &HwViewContext) -> Option<StageHit> {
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
        for (i, enabled) in [perms.cpu_rpm, perms.gpu_rpm].into_iter().enumerate() {
            if enabled && l.field(i).contains(pt) {
                return Some(StageHit::Rpm(i));
            }
        }
        (perms.transition_delay
            && !self.transition_delay_slider.state.disabled
            && l.delay.contains(pt))
        .then_some(StageHit::Delay)
    }

    fn rpm_cap(&self, column: usize) -> i32 {
        let (cpu, gpu) = if self
            .stage_permissions(self.selected_index)
            .is_terminal_custom_ceiling
        {
            (self.factory_max_cpu_rpm, self.factory_max_gpu_rpm)
        } else {
            self.normal_stage_ceilings()
        };
        [cpu, gpu][column]
    }

    // Only apply a completed number. Typing the first digit of a ceiling must
    // never truncate all the normal stages to that intermediate value.
    fn finish_edit(&mut self, ctx: &HwViewContext) {
        if let Some(edit) = self.edit.take()
            && ctx.can_write_hardware
            && edit.stage == self.selected_index
            && let Some(value) = edit.text.and_then(|s| s.parse::<i32>().ok())
        {
            self.set_stage_rpm(
                edit.stage,
                (edit.column == 0).then_some(value),
                (edit.column == 1).then_some(value),
            );
        }
    }

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 12.0;

    fn body_height(&self) -> f32 {
        // Stage table, RPM controls and transition delay.
        self.stages.len() as f32 * 24.0 + 8.0 + 10.0 + 42.0 + 50.0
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
            Some(StageHit::Rpm(i)) if ctx.can_write_hardware => {
                let cap = self.rpm_cap(i);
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
        std::mem::replace(&mut self.hover, hit) != hit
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
            Some(StageHit::Rpm(column)) => {
                let stage = self.stages[self.selected_index];
                self.edit = Some(RpmEdit {
                    stage: self.selected_index,
                    column,
                    initial: [stage.cpu_target_rpm, stage.gpu_target_rpm][column],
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
            Some(StageHit::Rpm(_)) => {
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
                    cancel_slider(&mut self.transition_delay_slider);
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
        if vk == 0x1b {
            if self.edit.is_none() && self.pressed.is_none() {
                self.pending_actions
                    .push(HwViewAction::CloseWindow(self.surface_id()));
            }
            self.on_hidden();
            return true;
        }
        if self.pressed.is_some() {
            return false;
        }
        let Some(edit) = self.edit.as_ref() else {
            if matches!(vk, 0x26 | 0x28) {
                self.select_stage(if vk == 0x26 {
                    self.selected_index.saturating_sub(1)
                } else {
                    self.selected_index + 1
                });
                return true;
            }
            return false;
        };
        if !ctx.can_write_hardware {
            self.edit = None;
            return true;
        }
        let cap = self.rpm_cap(edit.column);
        let edit = self.edit.as_mut().expect("focused RPM field");
        match vk {
            0x30..=0x39 | 0x60..=0x69 => {
                let text = edit.text.get_or_insert_with(String::new);
                if text.len() < 6 {
                    text.push(char::from(b'0' + (vk & 0xf) as u8));
                }
            }
            0x08 => {
                edit.text.get_or_insert_with(String::new).pop();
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

    fn on_hidden(&mut self) {
        self.edit = None;
        self.hover = None;
        if self.pressed.take() == Some(StageHit::Delay) {
            cancel_slider(&mut self.transition_delay_slider);
            self.select_stage(self.selected_index);
        }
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

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1401;
        let mut children = Vec::new();
        let perms = self.stage_permissions(self.selected_index);
        let stage = &self.stages[self.selected_index.min(self.stages.len() - 1)];

        push_uia_node(
            store,
            root_id,
            &mut children,
            1402,
            "Fans.NativeStageList",
            ctx.tr(StringKey::Native_Stage_Header),
            UiaControlKind::Group,
            origin_px,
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
        for (idx, id, key, enabled, val) in [
            (
                0,
                "Fans.NativeCpuRiseRow",
                StringKey::Native_Cpu_Rise,
                perms.cpu_rise,
                stage.cpu_rise_c,
            ),
            (
                1,
                "Fans.NativeGpuRiseRow",
                StringKey::Native_Gpu_Rise,
                perms.gpu_rise,
                stage.gpu_rise_c,
            ),
            (
                2,
                "Fans.NativeCpuFallRow",
                StringKey::Native_Cpu_Fall,
                perms.cpu_fall,
                stage.cpu_fall_c,
            ),
            (
                3,
                "Fans.NativeGpuFallRow",
                StringKey::Native_Gpu_Fall,
                perms.gpu_fall,
                stage.gpu_fall_c,
            ),
            (
                4,
                "Fans.NativeCpuRpmRow",
                StringKey::Native_Cpu_Rpm,
                perms.cpu_rpm,
                stage.cpu_target_rpm,
            ),
            (
                5,
                "Fans.NativeGpuRpmRow",
                StringKey::Native_Gpu_Rpm,
                perms.gpu_rpm,
                stage.gpu_target_rpm,
            ),
        ] {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1403 + idx,
                id,
                ctx.tr(key),
                UiaControlKind::Edit,
                origin_px,
                enabled,
                Some(val.to_string()),
                None,
                None,
                None,
            );
        }
        let delay_sec = decode_delay_seconds(stage.transition_counter_raw);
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
            origin_px,
            perms.transition_delay,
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
        push_uia_node(
            store,
            root_id,
            &mut children,
            1411,
            "Fans.NativeSaveButton",
            ctx.tr(StringKey::Save),
            UiaControlKind::Button,
            origin_px,
            true,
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
            origin_px,
            true,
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
        canvas.push_clip(viewport.rect);
        let table_rect = l.table;
        canvas.fill_rounded_rect(table_rect, RadiiTokens::CARD, theme.elevated_card_bg)?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            loc,
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        for (idx, s) in self.stages.iter().enumerate() {
            let row_rect = l.row(idx);
            if idx == self.selected_index {
                canvas.fill_rounded_rect(row_rect, 4.0, theme.card_bg)?;
            } else if self.hover == Some(StageHit::Row(idx)) {
                canvas.fill_rounded_rect(row_rect, 4.0, theme.button_hover)?;
            }
            let text = Self::format_stage_row_text(idx, s, ctx);
            let fg = if self.active_stage_index == Some(idx) {
                theme.accent
            } else {
                theme.text_primary
            };
            canvas.draw_text(&text, row_rect, &fmt, fg, None)?;
        }

        let sel = self.selected_index.min(self.stages.len() - 1);
        let stage = &self.stages[sel];
        let perms = self.stage_permissions(sel);

        let rows = [
            (
                ctx.tr(StringKey::Native_Cpu_Rpm),
                stage.cpu_target_rpm.to_string(),
                ctx.tr(StringKey::RPM),
                perms.cpu_rpm,
                "Fans.NativeCpuRpmRow",
            ),
            (
                ctx.tr(StringKey::Native_Gpu_Rpm),
                stage.gpu_target_rpm.to_string(),
                ctx.tr(StringKey::RPM),
                perms.gpu_rpm,
                "Fans.NativeGpuRpmRow",
            ),
        ];
        for (i, (label, val, unit, editable, aid)) in rows.into_iter().enumerate() {
            let edit = self
                .edit
                .as_ref()
                .filter(|e| e.column == i && e.stage == sel);
            let vr = SettingValueRow {
                title: label.to_string(),
                value_text: edit.and_then(|e| e.text.clone()).unwrap_or(val),
                unit: unit.to_string(),
                show_stepper: editable,
                state: preysense_ui::controls::InteractionState {
                    keyboard_focused: edit.is_some(),
                    hovered: self.hover == Some(StageHit::Rpm(i)),
                    disabled: !editable || !ctx.can_write_hardware,
                    ..Default::default()
                },
                automation_id: aid.to_string(),
            };
            vr.draw(canvas, l.rpm[i], theme, loc)?;
        }

        let mut delay_slider = self.transition_delay_slider.clone();
        delay_slider.title = ctx.tr(StringKey::Native_Transition_Delay).to_string();
        delay_slider.zero_value_text = Some(ctx.tr(StringKey::Off).to_string());
        delay_slider.state.pressed = self.pressed == Some(StageHit::Delay);
        delay_slider.state.hovered = self.hover == Some(StageHit::Delay);
        if !delay_slider.state.pressed {
            delay_slider
                .set_value_from_code(decode_delay_seconds(stage.transition_counter_raw) as f64);
        }
        delay_slider.state.disabled |= !perms.transition_delay || !ctx.can_write_hardware;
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

    #[test]
    fn stage_click_edit_drag_reset_and_save_keep_terminal_structure() {
        let ctx = HwViewContext::default();
        let mut v = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            vec![],
        );
        let bounds = DipRect::new(0.0, 0.0, 680.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);
        let footer = v.footer(&ctx).action_rects(l.viewport.footer);
        click(&mut v, bounds, l.row(4));
        assert_eq!(v.selected_index, 4);
        click(&mut v, bounds, l.delay);
        assert_eq!(v.stages[4].transition_counter_raw, 127);
        click(&mut v, bounds, l.row(11));
        let original = v.stages[11];
        click(&mut v, bounds, l.field(0));
        v.handle_key_down(0x30, &ctx);
        v.handle_key_down(0x0d, &ctx);
        assert_eq!(v.normal_stage_ceilings(), (0, 6400));
        click(&mut v, bounds, footer[0]);
        assert_eq!(v.stages[11], original);
        let r = l.field(1);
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
        v.handle_key_down(0x1b, &ctx);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::CloseWindow(
                WindowSurfaceId::NativeEcStageEditor
            )]
        );
    }

    #[test]
    fn unqualified_terminal_rejects_pointer_edits() {
        let ctx = HwViewContext::default();
        let mut v = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::OtherOrUnqualified,
            6800,
            6400,
            vec![],
        );
        let bounds = DipRect::new(0.0, 0.0, 680.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);
        click(&mut v, bounds, l.row(11));
        for r in [l.field(0), l.field(1), l.delay] {
            assert!(!v.handle_pointer_down(
                DipPoint::new(r.center_x(), r.center_y()),
                MouseButton::Left,
                bounds,
                &ctx
            ));
        }
        assert!(v.drain_actions().is_empty());
    }
    #[test]
    fn stage_11_ceiling_is_editable_only_on_qualified_phn16s71_ec108_and_protects_structure() {
        let mut qualified = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            6800,
            6400,
            Vec::new(),
        );
        assert_eq!(qualified.spec().width_dip, 680);
        assert!(!qualified.spec().show_in_taskbar);

        // Stage 0 lead-in: thresholds protected, 0 RPM allowed.
        assert!(!qualified.set_stage_temperatures(0, Some(30), None, None, None));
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
            Vec::new(),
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
}
