use super::*;
use crate::game_tuning::{GameEdit, GameTuning, Overrides};
use preysense_contracts::FanControlMode;

#[derive(Debug, Clone)]
pub(super) struct GamePanel {
    pub edit: GameEdit,
    pub saved: GameTuning,
    pub modes: [Overrides; 5],
    pub name: String,
}

impl ModeSettingsView {
    pub(crate) fn for_game(
        edit: GameEdit,
        saved: GameTuning,
        modes: [Overrides; 5],
        name: String,
    ) -> Self {
        let mut view = Self::new();
        view.windows_power_mode_supported = true;
        view.gpu_mux_supported = false;
        view.title_bar =
            super::super::common::title_bar_for(automation_ids::games::QUICK_GAMING_WINDOW);
        view.game = Some(Box::new(GamePanel {
            edit,
            saved,
            modes,
            name,
        }));
        view.load_game_values();
        view
    }

    pub(crate) fn game_saved(&mut self, saved: GameTuning) {
        if let Some(game) = self.game.as_mut() {
            game.saved = saved;
        }
    }

    pub(crate) fn sync_game_mode(&mut self, mode: PowerMode) {
        if let Some(game) = self.game.as_mut() {
            game.edit.tuning.mode = mode;
            game.saved.mode = mode;
            self.load_game_values();
        }
    }

    pub(crate) fn revert_game_tuning(&mut self, previous: GameTuning) {
        if let Some(game) = self.game.as_mut() {
            game.edit.tuning = previous;
            self.load_game_values();
        }
    }

    pub(crate) fn set_factory_pl_by_mode(&mut self, defaults: [(Option<i32>, Option<i32>); 5]) {
        self.factory_pl_by_mode = defaults;
        let idx = power_mode_to_index(self.selected_mode);
        let (pl1, pl2) = defaults[idx];
        self.factory_pl1_readout_watts = pl1;
        self.factory_pl2_readout_watts = pl2;
    }

    pub(crate) fn hydrate_game_tuning_context(
        &mut self,
        factory_tau: [Option<u32>; 5],
        gpu_range: Option<(u32, u32)>,
        prochot_status: Option<(CpuThermalLimitStatus, i32)>,
    ) {
        let Some(game) = self.game.as_ref() else {
            return;
        };
        let t = game.edit.tuning;
        let idx = power_mode_to_index(t.mode);
        let mode = game.modes[idx];
        let o = t.overrides;
        self.set_factory_tau(factory_tau);
        self.set_tau_seconds(o.tau.or(mode.tau.filter(|_| mode.limits)));
        if let Some((lo, hi)) = gpu_range {
            let current = o
                .gpu_watts
                .or(mode.gpu_watts.filter(|_| mode.gpu));
            self.set_gpu_power_cap_range(
                Some(lo.max(1)),
                Some(hi.max(1)),
                current,
            );
        }
        if let Some((mut status, eff_c)) = prochot_status {
            let eff_enabled = o.thermal_limit;
            let eff_target = o
                .thermal_limit_celsius
                .filter(|_| o.thermal_limit)
                .or(mode.thermal_limit_celsius.filter(|_| mode.thermal_limit))
                .map(|c| c as i32)
                .or(status.factory_celsius);
            status.enabled = eff_enabled;
            status.target_celsius = eff_target;
            self.set_thermal_limit_status(status, Some(eff_c));
        }
    }

    fn load_game_values(&mut self) {
        let game = self.game.as_ref().unwrap();
        let t = game.edit.tuning;
        self.hardware_tuning_enabled = t.enabled;
        self.selected_mode = t.mode;
        let idx = power_mode_to_index(t.mode);
        self.mode_dropdown.selected_index = self.selector_index(t.mode);
        let (f_pl1, f_pl2) = self.factory_pl_by_mode[idx];
        if f_pl1.is_some() || f_pl2.is_some() {
            self.factory_pl1_readout_watts = f_pl1;
            self.factory_pl2_readout_watts = f_pl2;
        }
        let o = t.overrides;
        let mode = game.modes[idx];
        self.apply_windows_power_mode = o.windows.is_some();
        let win = o
            .windows
            .or(mode.windows)
            .unwrap_or(match t.mode {
                PowerMode::Eco | PowerMode::Quiet => {
                    preysense_config::schema::WindowsPowerMode::Efficiency
                }
                PowerMode::Balanced => preysense_config::schema::WindowsPowerMode::Balanced,
                PowerMode::Performance | PowerMode::Turbo => {
                    preysense_config::schema::WindowsPowerMode::Performance
                }
            });
        self.windows_power_mode = match win {
            preysense_config::schema::WindowsPowerMode::Efficiency => {
                WindowsPowerModeChoice::BestPowerEfficiency
            }
            preysense_config::schema::WindowsPowerMode::Performance => {
                WindowsPowerModeChoice::BestPerformance
            }
            _ => WindowsPowerModeChoice::Balanced,
        };
        self.apply_cpu_limits = o.limits;
        self.apply_cpu_policy = o.frequency;
        self.apply_cpu_boost = o.boost;
        self.apply_gpu_limits = o.gpu;
        self.set_pl1_manual(o.pl1.or(mode.pl1.filter(|_| mode.limits)));
        self.set_pl2_manual(o.pl2.or(mode.pl2.filter(|_| mode.limits)));
        self.set_tau_seconds(o.tau.or(mode.tau.filter(|_| mode.limits)));
        if self.thermal_limit_supported {
            let target = o
                .thermal_limit_celsius
                .filter(|_| o.thermal_limit)
                .or(mode.thermal_limit_celsius.filter(|_| mode.thermal_limit))
                .map(|c| c as i32)
                .or(self.thermal_limit_prochot_celsius)
                .unwrap_or(self.thermal_limit_editor.ui_state().draft_target_c);
            let _ = self.thermal_limit_editor.set_toggle(o.thermal_limit);
            self.thermal_limit_editor.set_target_draft(target);
        }
        self.cpu_boost_mode = o.boost_mode.or(mode.boost_mode.filter(|_| mode.boost));
        self.refresh_frequency_rows();
        self.gpu_power_cap.set_value_from_code(f64::from(
            o.gpu_watts
                .or(mode.gpu_watts.filter(|_| mode.gpu))
                .unwrap_or(crate::tuning_view_state::DEFAULT_GPU_POWER_CAP_WATTS),
        ));
    }

    pub(super) fn game_change(&mut self, change: impl FnOnce(&mut GameTuning)) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        let old = game.edit.tuning;
        change(&mut game.edit.tuning);
        if old == game.edit.tuning {
            return;
        }
        if !game.edit.tuning.enabled || !game.edit.tuning.overrides.boost {
            self.boost_open = false;
        }
        self.pending_actions
            .push(HwViewAction::ApplyQuickTuningSession(game.edit.clone()));
        let before = old.overrides;
        let after = game.edit.tuning.overrides;
        for (node, prev, next) in [
            (
                NODE_WINDOWS_REVEAL,
                before.windows.is_some(),
                after.windows.is_some(),
            ),
            (NODE_BOOST_REVEAL, before.boost, after.boost),
            (NODE_LIMITS_REVEAL, before.limits, after.limits),
            (NODE_PROCHOT_REVEAL, before.thermal_limit, after.thermal_limit),
            (NODE_POLICY_REVEAL, before.frequency, after.frequency),
            (NODE_GPU_REVEAL, before.gpu, after.gpu),
        ] {
            if prev != next {
                self.motion
                    .trigger_content_reveal(node, next, Instant::now());
            }
        }
        self.load_game_values();
    }

    pub(super) fn game_slider(&mut self, id: TuningSlider, value: f64) {
        let v = value.round() as u32;
        let tau = self.tau_stops.get(v as usize).copied();
        let p_core = self.frequency_cap_for(0, value);
        let e_core = self.frequency_cap_for(1, value);
        self.game_change(|t| match id {
            TuningSlider::Pl1 => t.overrides.pl1 = Some(v),
            TuningSlider::Pl2 => t.overrides.pl2 = Some(v),
            TuningSlider::Tau => t.overrides.tau = tau,
            TuningSlider::Thermal => t.overrides.thermal_limit_celsius = Some(v),
            TuningSlider::PCore => t.overrides.p_core = p_core,
            TuningSlider::ECore => t.overrides.e_core = e_core,
            TuningSlider::Gpu => t.overrides.gpu_watts = Some(v),
            _ => {}
        });
        // An unchanged edit skips the reload, so snap the row back to its resolved value.
        self.refresh_frequency_rows();
    }

    pub(super) fn game_action(&mut self, hit: TuningHit) {
        use TuningHit::*;
        let now = Instant::now();
        match hit {
            Profile => {
                let prev = self.game.as_ref().is_some_and(|g| g.edit.tuning.enabled);
                self.game_change(|t| t.enabled = !t.enabled);
                self.motion
                    .trigger_switch_progress(NODE_GAME_PROFILE_SW, prev, !prev, now);
            }
            Windows => {
                let current = match self.windows_power_mode {
                    WindowsPowerModeChoice::BestPowerEfficiency => {
                        preysense_config::schema::WindowsPowerMode::Efficiency
                    }
                    WindowsPowerModeChoice::Balanced => {
                        preysense_config::schema::WindowsPowerMode::Balanced
                    }
                    WindowsPowerModeChoice::BestPerformance => {
                        preysense_config::schema::WindowsPowerMode::Performance
                    }
                };
                self.game_change(|t| {
                    t.overrides.windows = t.overrides.windows.is_none().then_some(current);
                });
            }
            WindowsChoice(i) => {
                let choice = [
                    preysense_config::schema::WindowsPowerMode::Efficiency,
                    preysense_config::schema::WindowsPowerMode::Balanced,
                    preysense_config::schema::WindowsPowerMode::Performance,
                ]
                .get(i)
                .copied();
                self.game_change(|t| t.overrides.windows = choice);
            }
            FanOverride => {
                let prev = self
                    .game
                    .as_ref()
                    .is_some_and(|g| g.edit.tuning.overrides.fans.is_some());
                self.game_change(|t| {
                    let o = &mut t.overrides;
                    o.fans = o.fans.is_none().then_some(FanControlMode::Auto);
                });
                self.motion
                    .trigger_switch_progress(NODE_GAME_FAN_SW, prev, !prev, now);
            }
            FanChoice(i) => {
                self.game_change(|t| {
                    t.overrides.fans = [
                        FanControlMode::Auto,
                        FanControlMode::Max,
                        FanControlMode::Custom,
                    ]
                    .get(i)
                    .copied();
                });
            }
            Boost => self.game_change(|t| t.overrides.boost = !t.overrides.boost),
            Policy => self.game_change(|t| t.overrides.frequency = !t.overrides.frequency),
            Limits => self.game_change(|t| t.overrides.limits = !t.overrides.limits),
            Thermal => {
                if self.thermal_limit_supported && self.thermal_limit_editor.can_set() {
                    let fallback = self.thermal_limit_editor.ui_state().draft_target_c as u32;
                    self.game_change(|t| {
                        t.overrides.thermal_limit = !t.overrides.thermal_limit;
                        if t.overrides.thermal_limit && t.overrides.thermal_limit_celsius.is_none() {
                            t.overrides.thermal_limit_celsius = Some(fallback);
                        }
                    });
                }
            }
            Gpu => self.game_change(|t| t.overrides.gpu = !t.overrides.gpu),
            Item(i) => {
                let boost = self.boost_open;
                self.dismiss_popup();
                let picked_mode = self.available_modes.get(i).copied();
                self.game_change(|t| {
                    if boost {
                        t.overrides.boost_mode = Some(i as u8);
                    } else if let Some(mode) = picked_mode {
                        t.mode = mode;
                    }
                });
            }
            Footer(0) => {
                let game = self.game.as_ref().unwrap();
                if game.edit.tuning != game.saved {
                    self.pending_actions
                        .push(HwViewAction::SaveQuickTuningProfile(game.edit.clone()));
                }
            }
            _ => {}
        }
    }

    pub(super) fn body_top(&self) -> f32 {
        if self.embedded {
            return 0.0;
        }
        if self.game.is_some() {
            Self::BODY_TOP + 84.0 + SpacingTokens::MAIN_SECTION_MARGIN
        } else {
            Self::BODY_TOP
        }
    }

    pub(super) fn game_header(bounds: DipRect) -> DipRect {
        standard_content_rect(bounds, bounds.y + Self::BODY_TOP, 84.0)
    }

    pub(crate) fn game_cover(bounds: DipRect) -> DipRect {
        let r = Self::game_header(bounds);
        DipRect::new(r.x + 12.0, r.y + 12.0, 40.0, 60.0)
    }

    pub(super) fn game_switch(bounds: DipRect) -> DipRect {
        let r = Self::game_header(bounds);
        DipRect::new(r.x + 64.0, r.y + 41.0, r.width - 76.0, 27.0)
    }

    pub(super) fn draw_game_header(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let game = self.game.as_ref().unwrap();
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        canvas.fill_rounded_rect(Self::game_header(bounds), RadiiTokens::CARD, theme.card_bg)?;
        let row = Self::game_switch(bounds);
        canvas.draw_text(
            &game.name,
            DipRect::new(row.x, row.y - 27.0, row.width, 24.0),
            &TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                16.0,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true),
            theme.text_primary,
            None,
        )?;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Enable_Game_Profile).to_owned(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: game.edit.tuning.enabled,
                on_text: None,
                off_text: None,
                state: InteractionState {
                    hovered: self.hover == Some(TuningHit::Profile),
                    ..Default::default()
                },
                automation_id: "QuickGaming.ProfileEnabled".into(),
            },
        }
        .draw_with_motion(canvas, row, theme, loc, &self.motion, NODE_GAME_PROFILE_SW)
    }

    pub(super) fn draw_game_fans(
        &self,
        canvas: &mut Canvas<'_>,
        card: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let game = self.game.as_ref().unwrap();
        let fans = game.edit.tuning.overrides.fans;
        let state = |hit| InteractionState {
            disabled: !self.hardware_tuning_enabled || !ctx.can_write_hardware,
            hovered: self.hover == Some(hit),
            pressed: self.pressed == Some(hit),
            keyboard_focused: false,
        };
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Game_Override_Fan_Control).to_string(),
            icon_key: Some("Lucide.Fan"),
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: fans.is_some(),
                on_text: None,
                off_text: None,
                state: state(TuningHit::FanOverride),
                automation_id: "QuickGaming.FanOverride".into(),
            },
        }
        .draw_with_motion(
            canvas,
            card_row(card, 12.0, 24.0),
            theme,
            loc,
            &self.motion,
            NODE_GAME_FAN_SW,
        )?;
        if let Some(mode) = fans {
            let mut tabs = SegmentedTabs::new(
                [StringKey::Auto, StringKey::Max, StringKey::Custom]
                    .map(|k| ctx.tr(k).to_owned())
                    .to_vec(),
            );
            tabs.selected_index = mode as usize;
            tabs.states = (0..3).map(|i| state(TuningHit::FanChoice(i))).collect();
            tabs.draw_with_motion(
                canvas,
                card_row(card, 48.0, 38.0),
                theme,
                loc,
                &self.motion,
                NODE_GAME_FAN_TABS,
            )?;
        }
        Ok(())
    }
}
