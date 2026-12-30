//! Offline draft for the verified 11 editable records plus a protected terminal record.
use super::*;
use crate::views_hw::{NativeEcStageEditorView, NativeEcStageRecord, NativeStageFirmwareProfile};
use preysense_config::schema::{V4NativeEcStage, pack_native_stages, unpack_native_stages};
use preysense_contracts::CompactNativeStageTable;
use preysense_core::fans::{
    NativeEcFanTableController,
    types::{NativeEcStageConfig, NativeFanTableLayout},
};

impl FanCurveView {
    fn qualified_factory(&self) -> Option<&FactoryFanTable> {
        let table = self.factory_table.as_ref()?;
        let expected = FanHardwareCapabilities::phn16s71_ec108();
        let caps_match = self.factory_capabilities.as_ref().is_some_and(|c| {
            c.model == expected.model
                && c.ec_version == expected.ec_version
                && c.factory_cpu_lead_in_zero == expected.factory_cpu_lead_in_zero
                && c.factory_gpu_lead_in_zero == expected.factory_gpu_lead_in_zero
                && c.below_factory_supported == expected.below_factory_supported
                && c.absolute_rpm_supported == expected.absolute_rpm_supported
                && c.hybrid_absolute_software_supported
                    == expected.hybrid_absolute_software_supported
                && c.native_table_software_supported == expected.native_table_software_supported
                && c.firmware_table_supported == expected.firmware_table_supported
                && c.direct_ec_boost_supported == expected.direct_ec_boost_supported
                && c.ec_gpu_temp_telemetry_qualified == expected.ec_gpu_temp_telemetry_qualified
        });
        (self.supports_native_ec
            && caps_match
            && table.layout == NativeFanTableLayout::neo16s()
            && table.wmi_mode == self.selected_mode.to_wmi_byte()
            && table.stages.len() == 12)
            .then_some(table)
    }

    // Only the qualified layout can interpret native_11. Never use a saved
    // terminal record or apply structural changes from a different controller.
    pub(super) fn firmware_table(
        &self,
        saved: Option<&CompactNativeStageTable>,
    ) -> Option<FactoryFanTable> {
        let factory = self.qualified_factory()?;
        let Some(saved) = saved else {
            return Some(factory.clone());
        };
        let data = unpack_native_stages(saved).ok()?;
        if saved.layout_id != "native_11" || data.stages.len() != 11 {
            return None;
        }
        let cpu = data.cpu_ceiling_rpm.map(i32::try_from).transpose().ok()?;
        let gpu = data.gpu_ceiling_rpm.map(i32::try_from).transpose().ok()?;
        let stages: Vec<_> = data
            .stages
            .into_iter()
            .map(|row| NativeEcStageConfig {
                cpu_rise_c: row.cpu_rise_c,
                gpu_rise_c: row.gpu_rise_c,
                cpu_fall_c: row.cpu_fall_c,
                gpu_fall_c: row.gpu_fall_c,
                cpu_target_rpm: row.cpu_target_rpm,
                gpu_target_rpm: row.gpu_target_rpm,
                transition_counter: row.transition_counter,
                filter_enabled: row.filter_enabled,
            })
            .collect();
        let bytes =
            NativeEcFanTableController::try_encode_native_stages(&stages, factory, cpu, gpu)
                .ok()?;
        preysense_core::fans::references::FactoryFanReference::try_decode_live_xram_table(
            &bytes,
            factory.wmi_mode,
            factory.variant_bit,
            true,
        )
        .ok()
    }

    pub(super) fn show_advanced_editor(&self) -> bool {
        self.supports_native_ec
            && self.fan_method == FanControlMethod::NativeEc
            && (!self.embedded || self.firmware_draft.is_some())
    }

    pub(crate) fn accepts_firmware_table(&self, table: &CompactNativeStageTable) -> bool {
        self.fan_method == FanControlMethod::NativeEc && self.firmware_table(Some(table)).is_some()
    }

    pub(crate) fn reload_firmware(&mut self, fan: &preysense_config::schema::ModeFanProfile) {
        self.undo_stack.clear();
        self.firmware_draft = self.firmware_table(fan.native_stages.as_ref());
        [self.cpu_canvas.points, self.gpu_canvas.points] = self.firmware_points();
        self.select_fan_method_silent(self.fan_method);
    }

    fn draft_table(&self) -> Option<FactoryFanTable> {
        if self.fan_method != FanControlMethod::NativeEc {
            return None;
        }
        let mut table = self.firmware_draft.clone()?;
        for (gpu, canvas) in [(false, &self.cpu_canvas), (true, &self.gpu_canvas)] {
            let old = factory_points_from_table(&table, gpu);
            if canvas.points.is_empty() || canvas.points.len() > 11 {
                return None;
            }
            // Entry temperatures live in the preceding record. Only touch a
            // boundary if it moved, preserving independent factory hysteresis.
            for (i, point) in canvas.points.iter().enumerate() {
                let stage = &mut table.stages[i];
                if gpu {
                    stage.gpu_target_rpm = point.value;
                } else {
                    stage.cpu_target_rpm = point.value;
                }
                if i == 0
                    || old
                        .get(i)
                        .is_some_and(|p| p.temperature_c == point.temperature_c)
                {
                    continue;
                }
                let rise = point.temperature_c;
                if gpu {
                    stage.gpu_fall_c = (rise - 1).max(0);
                    table.stages[i - 1].gpu_rise_c = rise;
                } else {
                    stage.cpu_fall_c = (rise - 1).max(0);
                    table.stages[i - 1].cpu_rise_c = rise;
                }
            }
            // Disabled trailing rows still share the last enabled target as a floor.
            let last = canvas.points.last()?.value;
            for s in &mut table.stages[canvas.points.len()..11] {
                if gpu {
                    s.gpu_target_rpm = s.gpu_target_rpm.max(last);
                } else {
                    s.cpu_target_rpm = s.cpu_target_rpm.max(last);
                }
            }
            if canvas.points.len() < old.len() {
                for s in &mut table.stages[canvas.points.len() - 1..11] {
                    if gpu {
                        s.gpu_rise_c = CORE_DISABLED_TRIP_CELSIUS;
                    } else {
                        s.cpu_rise_c = CORE_DISABLED_TRIP_CELSIUS;
                    }
                }
            }
        }
        Some(table)
    }

    pub(crate) fn stage_editor(&self) -> Option<NativeEcStageEditorView> {
        let factory = self.qualified_factory()?;
        let draft = self.draft_table()?;
        let stages = draft
            .stages
            .iter()
            .map(|s| NativeEcStageRecord {
                cpu_rise_c: s.cpu_rise_c,
                cpu_fall_c: s.cpu_fall_c,
                gpu_rise_c: s.gpu_rise_c,
                gpu_fall_c: s.gpu_fall_c,
                cpu_target_rpm: s.cpu_target_rpm,
                gpu_target_rpm: s.gpu_target_rpm,
                transition_counter_raw: s.transition_counter_raw as u8,
                filter_enabled: s.filter_flag_raw == 1,
            })
            .collect();
        let mut editor = NativeEcStageEditorView::new(
            NativeStageFirmwareProfile::QualifiedPhn16s71Ec108,
            factory.max_cpu_rpm(),
            factory.max_gpu_rpm(),
            stages,
        );
        editor.factory_filters = std::array::from_fn(|i| factory.stages[i].filter_flag_raw == 1);
        editor.source_mode = Some(self.selected_mode);
        editor.select_stage(0);
        Some(editor)
    }

    pub(super) fn packed_firmware_draft(&self) -> Option<Box<CompactNativeStageTable>> {
        if self.fan_method != FanControlMethod::NativeEc {
            return None;
        }
        let factory = self.qualified_factory()?;
        let table = self.draft_table()?;
        if self.firmware_draft.as_ref() == Some(&table) {
            return None;
        }
        let stages: Vec<_> = table.stages[..11]
            .iter()
            .map(|s| V4NativeEcStage {
                cpu_rise_c: s.cpu_rise_c,
                cpu_fall_c: s.cpu_fall_c,
                gpu_rise_c: s.gpu_rise_c,
                gpu_fall_c: s.gpu_fall_c,
                cpu_target_rpm: s.cpu_target_rpm,
                gpu_target_rpm: s.gpu_target_rpm,
                transition_counter: s.transition_counter_raw,
                filter_enabled: s.filter_flag_raw == 1,
            })
            .collect();
        let packed = pack_native_stages(
            &stages,
            (table.max_cpu_rpm() != factory.max_cpu_rpm()).then_some(table.max_cpu_rpm() as u32),
            (table.max_gpu_rpm() != factory.max_gpu_rpm()).then_some(table.max_gpu_rpm() as u32),
        );
        self.firmware_table(Some(&packed))?;
        Some(Box::new(packed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_core::fans::references::FactoryFanReference;

    fn view_for(mode: PowerMode, variant: i32) -> FanCurveView {
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.selected_mode = mode;
        let table = FactoryFanReference::get_table(mode.to_wmi_byte(), variant).unwrap();
        view.set_factory_table(
            Some(&table),
            Some(&FanHardwareCapabilities::phn16s71_ec108()),
        );
        view.fan_mode = FanControlMode::Custom;
        view.fan_method = FanControlMethod::NativeEc;
        view.load_profile_points(&Default::default());
        view
    }

    #[test]
    fn firmware_graph_and_editor_share_the_qualified_mode_without_changing_terminal_structure() {
        for mode in PowerMode::ALL {
            for variant in 0..=1 {
                let mut view = view_for(mode, variant);
                assert!(view.packed_firmware_draft().is_none());
                let original = view.stage_editor().unwrap();
                assert!(original.has_qualified_table());
                assert_eq!(original.source_mode, Some(mode));
                view.cpu_canvas.points[0].value = 150;
                let editor = view.stage_editor().unwrap();
                assert_eq!(editor.stages[0].cpu_target_rpm, 150);
                assert_eq!(editor.stages[0].cpu_rise_c, original.stages[0].cpu_rise_c);
                assert_eq!(editor.stages[11], original.stages[11]);
                view.click_save();
                let HwViewAction::SaveFanProfile {
                    native_stages: Some(saved),
                    ..
                } = view.drain_actions().pop().unwrap()
                else {
                    panic!("Missing saved stages for {mode:?} variant {variant}")
                };
                assert_eq!(saved.rows.len(), 11);
                let fan = preysense_config::schema::ModeFanProfile {
                    native_stages: Some(*saved),
                    ..Default::default()
                };
                view.load_profile_points(&fan);
                assert_eq!(view.cpu_canvas.points[0].value, 150);
                assert_eq!(view.stage_editor().unwrap().stages, editor.stages);
            }
        }
    }

    #[test]
    fn qualified_zero_ceiling_does_not_affect_software_or_the_factory_axis() {
        let mut view = view_for(PowerMode::Balanced, 0);
        view.cpu_canvas.points[0].value = 150;
        let mut saved = view.packed_firmware_draft().unwrap();
        saved.cpu_ceiling_rpm = Some(0);
        for row in &mut saved.rows {
            row[4] = 0;
        }
        let fan = preysense_config::schema::ModeFanProfile {
            native_stages: Some(*saved),
            ..Default::default()
        };
        view.reload_firmware(&fan);
        assert_eq!(view.cpu_canvas.max_editable_y, Some(0));
        assert_eq!(view.cpu_canvas.max_rpm, 6800);
        assert_eq!(view.stage_editor().unwrap().stages[11].cpu_target_rpm, 0);
        view.select_fan_method(FanControlMethod::Software);
        assert_eq!(view.cpu_canvas.max_editable_y, Some(6800));
        view.select_fan_method(FanControlMethod::NativeEc);
        assert_eq!(view.cpu_canvas.max_editable_y, Some(0));
    }

    #[test]
    fn phn16s71_variant_1_keeps_real_max_rpm_and_firmware_editor() {
        let mut view = FanCurveView::new();
        view.embedded = true;
        view.selected_mode = PowerMode::Turbo;
        let table = FactoryFanReference::get_table(PowerMode::Turbo.to_wmi_byte(), 1).unwrap();
        let caps = FanHardwareCapabilities::phn16s71_ec108().for_factory_table(&table);
        view.apply_hardware_capabilities(Some(&caps), true);
        view.set_factory_table(Some(&table), Some(&caps));
        view.fan_mode = FanControlMode::Custom;
        view.fan_method = FanControlMethod::NativeEc;
        view.load_profile_points(&Default::default());
        assert_eq!(view.cpu_canvas.max_rpm, 4850);
        assert_eq!(view.gpu_canvas.max_rpm, 4900);
        assert_eq!(view.cpu_canvas.max_editable_y, Some(4850));
        assert_eq!(view.gpu_canvas.max_editable_y, Some(4900));
        assert!(view.stage_editor().is_some());
    }

    #[test]
    fn unqualified_and_mismatched_tables_stay_out_of_the_editor() {
        let mut view = view_for(PowerMode::Balanced, 0);
        view.selected_mode = PowerMode::Turbo;
        assert!(view.stage_editor().is_none());
        view.selected_mode = PowerMode::Balanced;
        view.factory_capabilities.as_mut().unwrap().ec_version = "unknown";
        view.load_profile_points(&Default::default());
        assert!(!view.show_advanced_editor());
        assert!(view.stage_editor().is_none());
        assert!(view.packed_firmware_draft().is_none());
    }
}
