//! Offline firmware drafts use the registered layout and the same compilers as the hardware adapters.
use super::*;
use crate::views_hw::{NativeEcStageEditorView, NativeEcStageRecord};
use preysense_config::schema::{V4NativeEcStage, pack_native_stages, unpack_native_stages};
use preysense_contracts::CompactNativeStageTable;
use preysense_core::fans::{
    CompassFanTableCompiler, DiscoveryFanReference, EtronFanReference, FanHardwareProfileRegistry,
    NativeEcFanTableController, NativeFanTableBinaryCodec, ZpcFanTable, ZpcFanTableCompiler,
    types::{NativeEcStageConfig, NativeFanTableLayout},
};

impl FanCurveView {
    fn qualified_factory(&self) -> Option<&FactoryFanTable> {
        let table = self.factory_table.as_ref()?;
        let caps = self.factory_capabilities.as_ref()?;
        let registered = FanHardwareProfileRegistry::all_profiles()
            .into_iter()
            .any(|p| {
                p.layout == table.layout
                    && p.capabilities.model == caps.model
                    && p.capabilities.ec_version == caps.ec_version
            });
        (self.supports_native_ec
            && caps.firmware_table_supported
            && registered
            && table.layout.is_live_write_supported()
            && table.wmi_mode == self.selected_mode.to_wmi_byte()
            && table.stages.len() == table.layout.record_count)
            .then_some(table)
    }

    pub(super) fn firmware_table(
        &self,
        saved: Option<&CompactNativeStageTable>,
    ) -> Option<FactoryFanTable> {
        let factory = self.qualified_factory()?;
        let Some(saved) = saved else {
            return Some(factory.clone());
        };
        let data = unpack_native_stages(saved).ok()?;
        let layout = factory.layout;
        let id = match layout.writable_record_count {
            10 => "native_10",
            11 => "native_11",
            12 => "discovery_12",
            _ => return None,
        };
        if saved.layout_id != id || data.stages.len() != layout.writable_record_count {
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
        let bytes = if layout == NativeFanTableLayout::neo16s()
            || layout == NativeFanTableLayout::macan()
        {
            NativeEcFanTableController::try_encode_native_stages(&stages, factory, cpu, gpu)
        } else if cpu.is_some() || gpu.is_some() {
            return None;
        } else if layout == NativeFanTableLayout::compass() {
            CompassFanTableCompiler::compile_from_native_stages(&stages)
        } else if layout == NativeFanTableLayout::discovery() {
            DiscoveryFanReference::try_compile(&stages)
        } else if layout == NativeFanTableLayout::etron() {
            EtronFanReference::try_compile(&stages)
        } else if layout == NativeFanTableLayout::emira() {
            ZpcFanTableCompiler::try_compile_stages(
                &stages,
                &ZpcFanTable {
                    stages: factory.stages.clone(),
                },
                false,
            )
        } else {
            return None;
        }
        .ok()?;
        if bytes.len() < layout.table_size_bytes() {
            return None;
        }
        let mut table = factory.clone();
        // Emira moves nonzero lead-ins into feedback records only on the wire.
        // Keep the validated logical draft so reopening it cannot shift twice.
        if layout == NativeFanTableLayout::emira() {
            for (row, saved) in table.stages.iter_mut().zip(stages) {
                row.cpu_rise_c = saved.cpu_rise_c;
                row.cpu_fall_c = saved.cpu_fall_c;
                row.gpu_rise_c = saved.gpu_rise_c;
                row.gpu_fall_c = saved.gpu_fall_c;
                row.cpu_target_rpm = saved.cpu_target_rpm;
                row.gpu_target_rpm = saved.gpu_target_rpm;
                row.transition_counter_raw = saved.transition_counter;
                row.filter_flag_raw = i32::from(saved.filter_enabled);
                row.raw_hex.clear();
            }
            return Some(table);
        }
        table.stages = NativeFanTableBinaryCodec::decode_stages(
            &bytes,
            layout.record_count,
            layout.record_size,
            layout.has_filter_flag,
            true,
        );
        Some(table)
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
        self.clear_curve_history();
        self.firmware_reset_pending = false;
        self.firmware_draft = self.firmware_table(fan.native_stages.as_ref());
        [self.cpu_canvas.points, self.gpu_canvas.points] = self.firmware_points();
        self.select_fan_method_silent(self.fan_method);
    }

    fn draft_table(&self) -> Option<FactoryFanTable> {
        if self.fan_method != FanControlMethod::NativeEc {
            return None;
        }
        let mut table = self.firmware_draft.clone()?;
        let writable = table.layout.writable_record_count;
        for (gpu, canvas) in [(false, &self.cpu_canvas), (true, &self.gpu_canvas)] {
            let old = factory_points_from_table(&table, gpu);
            if canvas.points.is_empty() || canvas.points.len() > writable {
                return None;
            }
            // Opening the editor must preserve even unreachable rows verbatim.
            if old.len() == canvas.points.len()
                && old
                    .iter()
                    .zip(&canvas.points)
                    .all(|(a, b)| a.value == b.value && a.temperature_c == b.temperature_c)
            {
                continue;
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
            for s in &mut table.stages[canvas.points.len()..writable] {
                if gpu {
                    s.gpu_target_rpm = s.gpu_target_rpm.max(last);
                } else {
                    s.cpu_target_rpm = s.cpu_target_rpm.max(last);
                }
            }
            if canvas.points.len() < old.len() {
                for s in &mut table.stages[canvas.points.len() - 1..writable] {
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
        let caps = self
            .factory_capabilities
            .as_ref()?
            .for_factory_table(factory);
        let mut editor = NativeEcStageEditorView::new(
            Some(factory.layout),
            caps.max_cpu_rpm,
            caps.max_gpu_rpm,
            stages,
        );
        editor.factory_filters = factory
            .stages
            .iter()
            .map(|s| s.filter_flag_raw == 1)
            .collect();
        editor.source_mode = Some(self.selected_mode);
        editor.select_stage(0);
        Some(editor)
    }

    #[cfg(test)]
    pub(super) fn packed_firmware_draft(&self) -> Option<Box<CompactNativeStageTable>> {
        self.checked_firmware_draft().ok().flatten()
    }

    // An unchanged table needs no write. An edited, invalid table must block Save.
    pub(super) fn checked_firmware_draft(
        &self,
    ) -> Result<Option<Box<CompactNativeStageTable>>, ()> {
        if self.fan_method != FanControlMethod::NativeEc || self.firmware_draft.is_none() {
            return Ok(None);
        }
        let table = self.draft_table().ok_or(())?;
        if !self.firmware_reset_pending && self.firmware_draft.as_ref() == Some(&table) {
            return Ok(None);
        }
        let factory = self.qualified_factory().ok_or(())?;
        let stages: Vec<_> = table.stages[..table.layout.writable_record_count]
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
        let ceiling = table.layout.terminal_permissions.is_terminal_custom_ceiling;
        let packed = pack_native_stages(
            &stages,
            (ceiling && table.max_cpu_rpm() != factory.max_cpu_rpm())
                .then_some(table.max_cpu_rpm() as u32),
            (ceiling && table.max_gpu_rpm() != factory.max_gpu_rpm())
                .then_some(table.max_gpu_rpm() as u32),
        );
        self.firmware_table(Some(&packed)).ok_or(())?;
        Ok(Some(Box::new(packed)))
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
    fn invalid_firmware_draft_blocks_save_without_discarding_edits() {
        let mut view = view_for(PowerMode::Balanced, 0);
        view.cpu_canvas.points.clear();
        view.unsaved_custom_draft = true;
        assert!(!view.queue_save());
        assert!(view.pending_actions.is_empty());
        assert!(view.unsaved_custom_draft);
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
    fn registered_firmware_layouts_open_edit_and_round_trip_their_own_records() {
        use crate::views_hw::common::HwViewSurface;
        for profile in FanHardwareProfileRegistry::all_profiles() {
            let (mode, factory) = if profile.layout == NativeFanTableLayout::emira() {
                use preysense_core::fans::{ZpcFanReference, ZpdFanReference};
                let mode = PowerMode::Turbo;
                // Supply the fixture directly. Live ZPD mode mapping requires an observation.
                let reference = if profile.profile_id == "Zpd" {
                    ZpdFanReference::get_factory_table(0, 0)
                } else {
                    ZpcFanReference::get_factory_table(0, 0)
                }
                .unwrap();
                (
                    mode,
                    reference.to_factory_fan_table(mode.to_wmi_byte(), 0, 0),
                )
            } else {
                let mode = PowerMode::Balanced;
                (
                    mode,
                    profile.get_factory_table(mode.to_wmi_byte(), 0).unwrap(),
                )
            };
            let caps = profile.capabilities.for_factory_table(&factory);
            let mut view = FanCurveView::new();
            view.embedded = true;
            view.selected_mode = mode;
            view.apply_hardware_capabilities(Some(&caps), true);
            view.set_factory_table(Some(&factory), Some(&caps));
            view.fan_mode = FanControlMode::Custom;
            view.fan_method = FanControlMethod::NativeEc;
            view.load_profile_points(&Default::default());
            assert!(view.show_advanced_editor(), "{}", profile.profile_id);
            let mut editor = view.stage_editor().unwrap();
            assert_eq!(editor.stages.len(), profile.layout.record_count);
            let last = profile.layout.writable_record_count - 1;
            assert!(editor.set_stage_delay_seconds(last, 7));
            assert_eq!(
                editor.stage_permissions(last).cpu_rise,
                profile.layout.writable_record_count != 12
            );
            editor.click_save();
            let Some(HwViewAction::SaveNativeEcStages { stages, .. }) =
                editor.drain_actions().pop()
            else {
                panic!("save unavailable")
            };
            assert_eq!(stages.len(), last + 1);
            assert_eq!(stages[last].transition_counter_raw, 7);
            if profile.layout == NativeFanTableLayout::emira() {
                assert!(!editor.set_stage_rpm(last + 1, Some(1), Some(1)));
            }
            let index = if profile.profile_id == "Zpd" { 1 } else { 0 };
            view.cpu_canvas.points[index].value += 1;
            let packed = view
                .packed_firmware_draft()
                .unwrap_or_else(|| panic!("{}", profile.profile_id));
            assert_eq!(packed.rows.len(), last + 1);
            let reloaded = view.firmware_table(Some(&packed)).unwrap();
            assert_eq!(reloaded.layout, profile.layout);
            assert_eq!(
                reloaded.stages[index].cpu_target_rpm,
                view.cpu_canvas.points[index].value
            );
        }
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
