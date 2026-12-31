//! `FanControlCoordinator`, `FanHardwareAdapter`, and thin per-family adapters
//! (`Neo16SMacan`, `Compass`, `Zpc`, `Discovery`, `Etron`, `Compal`, `Zgrj`),
//! plus comprehensive ported unit tests spanning all fan modules.

use std::sync::Mutex;

use crate::cpu::adapter_power_limit::PhysicalMemoryByteAccess;
use crate::fans::controllers::{
    CompassFanTableCompiler, DirectEcBoostWmiAdapter, FactoryBoostWriter,
    NativeEcFanTableController, ZgrjFanTableTransport, ZgrjSoftwareFanController,
    ZpcFanTableCompiler,
};
use crate::fans::quanta::{QuantaFanSlotMapping, SNAPSHOT_SIZE_BYTES};
use crate::fans::references::{
    ClubmanFanReference, CompalFanCurve, CompassFanReference, DiscoveryFanReference,
    EtronFanReference, FactoryFanReference, MacanFanReference, Phn1672FanReference, ZpcFanTable,
};
use crate::fans::registry::FanHardwareProfileRegistry;
use crate::fans::types::{FactoryFanTable, FanCurveProfile, FanFamilyId};

/// Thin per-family adapter trait (`IFanHardwareAdapter.cs`).
/// Orchestration, locking, ownership tracking, and resume/shutdown recovery live
/// in `FanControlCoordinator`.
pub trait FanHardwareAdapter: Send {
    fn family(&self) -> FanFamilyId;
    fn has_owned_table(&self) -> bool;
    fn requires_resume_ownership_proof(&self) -> bool;

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String>;
    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String>;
    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String>;
    fn try_restore_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String>;
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String>;
    fn verify_owned_table_after_resume(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
        expected_owned_table132: &[u8],
    ) -> bool;

    /// Reads the live EC cooling-group/variant selector (e.g. XRAM `0x054E`) when
    /// supported and the driver is already initialized. Returns `None` if unsupported
    /// or unavailable without starting a driver or writing hardware.
    fn try_read_cooling_variant(&self) -> Option<i32> {
        None
    }

    /// Whether [`Self::try_apply_software_rpm_targets`] is implemented.
    fn supports_software_rpm_targets(&self) -> bool {
        false
    }

    /// Reads the live factory table used for native-table Software control.
    /// `None` means the adapter relies on the static registry table.
    fn try_read_software_factory_table(
        &mut self,
        _wmi_mode: u8,
    ) -> Option<Result<FactoryFanTable, String>> {
        None
    }

    /// Verifies that the live EC still holds the owned Software table.
    fn check_software_table_ownership(&mut self) -> bool {
        true
    }

    /// Encodes or applies uniform absolute-RPM software targets `(cpu_rpm, gpu_rpm)`
    /// for native-table Software families (`ZGRJ`, `ZPC`, `Discovery`).
    /// Returns `Ok(Some(table132))` when the caller should apply via `FanControlCoordinator`,
    /// or `Ok(None)` when the adapter wrote and verified hardware directly (`ZGRJ`).
    #[allow(clippy::too_many_arguments)]
    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        _cpu_rpm: i32,
        _gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        _factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        Err("Native-table software RPM targets are not supported on this adapter.".into())
    }
}

fn uniform_software_native_stages(
    factory: &FactoryFanTable,
    cpu_rpm: i32,
    gpu_rpm: i32,
    writable_count: usize,
    max_cpu_rpm: i32,
    max_gpu_rpm: i32,
) -> Vec<crate::fans::types::NativeEcStageConfig> {
    let clamped_cpu = cpu_rpm.clamp(0, max_cpu_rpm.max(0));
    let clamped_gpu = gpu_rpm.clamp(0, max_gpu_rpm.max(0));
    factory
        .stages
        .iter()
        .enumerate()
        .map(|(idx, st)| crate::fans::types::NativeEcStageConfig {
            cpu_rise_c: st.cpu_rise_c,
            cpu_fall_c: st.cpu_fall_c,
            gpu_rise_c: st.gpu_rise_c,
            gpu_fall_c: st.gpu_fall_c,
            cpu_target_rpm: if idx < writable_count {
                clamped_cpu
            } else {
                st.cpu_target_rpm
            },
            gpu_target_rpm: if idx < writable_count {
                clamped_gpu
            } else {
                st.gpu_target_rpm
            },
            transition_counter: st.transition_counter_raw,
            filter_enabled: st.filter_flag_raw != 0,
        })
        .collect()
}

#[derive(Debug, Default)]
struct CoordinatorState {
    owned_mode: Option<u8>,
    owned_table132: Option<Vec<u8>>,
    native_ec_table_applied: bool,
    resume_requires_ownership_proof: bool,
}

/// Shared fan-control transaction & lifecycle coordinator (`FanControlCoordinator.cs`).
#[derive(Debug, Default)]
pub struct FanControlCoordinator {
    state: Mutex<CoordinatorState>,
}

impl FanControlCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_native_ec_table_applied(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .native_ec_table_applied
    }

    pub fn owned_mode(&self) -> Option<u8> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .owned_mode
    }

    pub fn resume_requires_ownership_proof(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resume_requires_ownership_proof
    }

    pub fn matches_owned_table(&self, wmi_mode: u8, table132: &[u8]) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.native_ec_table_applied
            && !st.resume_requires_ownership_proof
            && st.owned_mode == Some(wmi_mode)
            && st.owned_table132.as_deref() == Some(table132)
    }

    pub fn try_apply_native_table(
        &self,
        adapter: &mut dyn FanHardwareAdapter,
        wmi_mode: u8,
        table132: &[u8],
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        adapter.try_apply_table(wmi_mode, table132)?;
        st.native_ec_table_applied = true;
        st.owned_mode = Some(wmi_mode);
        st.owned_table132 = Some(table132.to_vec());
        st.resume_requires_ownership_proof = false;
        Ok(())
    }

    pub fn try_restore_factory_table_if_owned(
        &self,
        adapter: &mut dyn FanHardwareAdapter,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.native_ec_table_applied && !adapter.has_owned_table() {
            return Ok(());
        }
        if st.resume_requires_ownership_proof
            && !has_resume_ownership_proof(&st, adapter, wmi_mode, variant_bit)
        {
            return Err("Resume fan ownership proof failed; skipping factory table write.".into());
        }
        adapter.try_restore_factory_table(wmi_mode, variant_bit)?;
        clear_state(&mut st);
        Ok(())
    }

    pub fn reconcile_after_resume<F>(
        &self,
        adapter: Option<&mut dyn FanHardwareAdapter>,
        active_mode: Option<u8>,
        variant_bit: i32,
        mut restore_auto_mode: F,
    ) -> Result<(), String>
    where
        F: FnMut() -> bool,
    {
        let table_res = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.native_ec_table_applied && adapter.as_ref().is_none_or(|a| !a.has_owned_table())
            {
                return Ok(());
            }
            let Some(adapter) = adapter else {
                return Err("No fan hardware adapter available for resume reconciliation.".into());
            };
            st.resume_requires_ownership_proof =
                st.native_ec_table_applied && adapter.requires_resume_ownership_proof();

            let target_mode = st.owned_mode.or(active_mode);
            match target_mode {
                Some(mode) => {
                    if st.resume_requires_ownership_proof
                        && !has_resume_ownership_proof(&st, adapter, mode, variant_bit)
                    {
                        Err(
                            "Resume fan ownership proof failed; skipping factory table write."
                                .into(),
                        )
                    } else {
                        adapter
                            .try_restore_factory_table(mode, variant_bit)
                            .inspect(|()| clear_state(&mut st))
                    }
                }
                None => Ok(()),
            }
        };
        let auto_ok = restore_auto_mode();
        table_res?;
        if !auto_ok {
            return Err("OEM Auto fan mode could not be confirmed after resume.".into());
        }
        Ok(())
    }

    pub fn restore_on_shutdown<FM, FA>(
        &self,
        adapter: Option<&mut dyn FanHardwareAdapter>,
        mut try_get_power_mode: FM,
        variant_bit: i32,
        mut restore_auto_mode: FA,
    ) -> Result<(), String>
    where
        FM: FnMut() -> Option<u8>,
        FA: FnMut() -> bool,
    {
        let table_res = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut table_res = Ok(());
            if let Some(adapter) = adapter
                && (st.native_ec_table_applied || adapter.has_owned_table())
            {
                match try_get_power_mode().or(st.owned_mode) {
                    Some(mode) => {
                        if st.resume_requires_ownership_proof
                            && !has_resume_ownership_proof(&st, adapter, mode, variant_bit)
                        {
                            table_res =
                                Err("Resume fan ownership proof failed on shutdown.".into());
                        } else {
                            table_res = adapter
                                .try_restore_factory_table(mode, variant_bit)
                                .inspect(|()| clear_state(&mut st));
                        }
                    }
                    None => table_res = Err("Active mode could not be read on shutdown.".into()),
                }
            }
            table_res
        };
        let auto_ok = restore_auto_mode();
        table_res?;
        if !auto_ok {
            return Err("Could not confirm OEM Auto fan mode on shutdown.".into());
        }
        Ok(())
    }

    pub fn clear_owned_state(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        clear_state(&mut st);
    }
}

fn has_resume_ownership_proof(
    st: &CoordinatorState,
    adapter: &mut dyn FanHardwareAdapter,
    wmi_mode: u8,
    variant_bit: i32,
) -> bool {
    if adapter
        .try_verify_factory_table(wmi_mode, variant_bit)
        .is_ok()
    {
        return true;
    }
    st.owned_table132
        .as_deref()
        .is_some_and(|owned| adapter.verify_owned_table_after_resume(wmi_mode, variant_bit, owned))
}

fn clear_state(st: &mut CoordinatorState) {
    st.native_ec_table_applied = false;
    st.owned_mode = None;
    st.owned_table132 = None;
    st.resume_requires_ownership_proof = false;
}

/// Thin adapter for Neo16S (ZBJ-KQ EC 1.08) and Macan (Macan_ARX EC 1.08) 12x11 coupled tables.
#[derive(Debug)]
pub struct Neo16SMacanFanAdapter {
    family: FanFamilyId,
    owned_table: Option<Vec<u8>>,
}

impl Neo16SMacanFanAdapter {
    pub fn new(family: FanFamilyId) -> Result<Self, String> {
        if !matches!(family, FanFamilyId::Neo16S | FanFamilyId::Macan) {
            return Err("Expected Neo16S or Macan family.".into());
        }
        Ok(Self {
            family,
            owned_table: None,
        })
    }
}

impl FanHardwareAdapter for Neo16SMacanFanAdapter {
    fn family(&self) -> FanFamilyId {
        self.family
    }

    fn has_owned_table(&self) -> bool {
        self.owned_table.is_some()
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        true
    }

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        match self.family {
            FanFamilyId::Macan => MacanFanReference::get_factory_table(wmi_mode, variant_bit)
                .ok_or_else(|| "Macan factory reference unavailable.".into()),
            _ => FactoryFanReference::get_table(wmi_mode, variant_bit)
                .ok_or_else(|| "Neo16S factory reference unavailable.".into()),
        }
    }

    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        let factory = self.try_read_live_factory_table(wmi_mode, variant_bit)?;
        let expected = NativeEcFanTableController::encode_factory_table(&factory);
        match &self.owned_table {
            Some(owned) if owned != &expected => {
                Err("Active table differs from factory reference.".into())
            }
            _ => Ok(()),
        }
    }

    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        if QuantaFanSlotMapping::standard()
            .slot_for_mode(wmi_mode)
            .is_none()
        {
            return Err(format!("Unsupported WMI mode 0x{wmi_mode:02X}."));
        }
        FactoryFanReference::try_decode_live_xram_table(table132, wmi_mode, 0, true)?;
        self.owned_table = Some(table132.to_vec());
        Ok(())
    }

    fn try_restore_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        let _ = self.try_read_live_factory_table(wmi_mode, variant_bit)?;
        self.owned_table = None;
        Ok(())
    }

    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        let stages = profile.resolve_native_stages(factory);
        NativeEcFanTableController::try_encode_native_stages(
            &stages,
            factory,
            profile.native_custom_cpu_ceiling_rpm,
            profile.native_custom_gpu_ceiling_rpm,
        )
    }

    fn verify_owned_table_after_resume(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
        expected_owned_table132: &[u8],
    ) -> bool {
        self.owned_table.as_deref() == Some(expected_owned_table132)
    }
}

/// Thin adapter for Compass (PHN16-71 ZGRJ EC 1.05) 11x10 tables.
#[derive(Debug, Default)]
pub struct CompassFanAdapter {
    owned_table: Option<Vec<u8>>,
}

impl CompassFanAdapter {
    pub fn new() -> Self {
        Self::default()
    }
}

impl FanHardwareAdapter for CompassFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Compass
    }
    fn has_owned_table(&self) -> bool {
        self.owned_table.is_some()
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }
    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        FactoryFanReference::create_compass_table(wmi_mode, None)
            .ok_or_else(|| format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."))
    }
    fn try_verify_factory_table(&mut self, wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        let slot = CompassFanReference::factory_slot_for_mode(wmi_mode)
            .ok_or_else(|| format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."))?;
        let stages = CompassFanReference::load_table(slot)?;
        let expected = CompassFanTableCompiler::compile(&stages)?;
        match &self.owned_table {
            Some(owned) if owned != &expected => Err("Compass factory table mismatch.".into()),
            _ => Ok(()),
        }
    }
    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        if CompassFanReference::factory_slot_for_mode(wmi_mode).is_none() {
            return Err(format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."));
        }
        let table = if table132.len() == SNAPSHOT_SIZE_BYTES {
            &table132[..CompassFanReference::TABLE_SIZE_BYTES]
        } else {
            table132
        };
        let decoded = CompassFanReference::try_decode_table(table)?;
        let _ = CompassFanTableCompiler::compile(&decoded)?;
        self.owned_table = Some(table.to_vec());
        Ok(())
    }
    fn try_restore_factory_table(&mut self, wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        if CompassFanReference::factory_slot_for_mode(wmi_mode).is_none() {
            return Err(format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."));
        }
        self.owned_table = None;
        Ok(())
    }
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        let stages = profile.resolve_native_stages(factory);
        CompassFanTableCompiler::compile_from_native_stages(&stages)
    }
    fn verify_owned_table_after_resume(&mut self, _wmi_mode: u8, _v: i32, _exp: &[u8]) -> bool {
        false
    }
}

/// Thin adapter for ZPC / ZPD 11x11 independent fan tables.
#[derive(Debug, Default)]
pub struct ZpcFanAdapter {
    owned_table: Option<Vec<u8>>,
}

impl ZpcFanAdapter {
    pub fn new() -> Self {
        Self::default()
    }
}

impl FanHardwareAdapter for ZpcFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Zpc
    }
    fn has_owned_table(&self) -> bool {
        self.owned_table.is_some()
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }
    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        let fanm =
            crate::fans::references::ZpcFanReference::try_get_verified_fanm_for_wmi_mode(wmi_mode)
                .ok_or_else(|| format!("Unverified ZPC mode mapping for 0x{wmi_mode:02X}."))?;
        let table = crate::fans::references::ZpcFanReference::get_factory_table(fanm, variant_bit)
            .ok_or_else(|| "Invalid ZPC variant bit.".to_string())?;
        Ok(table.to_factory_fan_table(wmi_mode, variant_bit, fanm))
    }
    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        let _ = self.try_read_live_factory_table(wmi_mode, variant_bit)?;
        Ok(())
    }
    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        let factory = self.try_read_live_factory_table(wmi_mode, 0)?;
        let zpc = ZpcFanTable {
            stages: factory.stages,
        };
        ZpcFanTableCompiler::validate_compiled(table132, &zpc)?;
        self.owned_table = Some(table132.to_vec());
        Ok(())
    }
    fn try_restore_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<(), String> {
        self.owned_table = None;
        Ok(())
    }
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        let stages = profile.resolve_native_stages(factory);
        if stages.len() < ZpcFanTableCompiler::WRITABLE_STAGE_COUNT {
            return Err("ZPC Firmware requires all normal stages.".into());
        }
        let zpc = ZpcFanTable {
            stages: factory.stages.clone(),
        };
        ZpcFanTableCompiler::try_compile_stages(
            &stages[..ZpcFanTableCompiler::WRITABLE_STAGE_COUNT],
            &zpc,
            true,
        )
    }
    fn verify_owned_table_after_resume(&mut self, _wmi_mode: u8, _v: i32, _exp: &[u8]) -> bool {
        false
    }
    fn supports_software_rpm_targets(&self) -> bool {
        true
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        let stages = uniform_software_native_stages(
            factory,
            cpu_rpm,
            gpu_rpm,
            ZpcFanTableCompiler::WRITABLE_STAGE_COUNT,
            factory.max_cpu_rpm(),
            factory.max_gpu_rpm(),
        );
        if stages.len() < ZpcFanTableCompiler::WRITABLE_STAGE_COUNT {
            return Err("ZPC Software requires all normal stages.".into());
        }
        let zpc = ZpcFanTable {
            stages: factory.stages.clone(),
        };
        ZpcFanTableCompiler::try_compile_stages(
            &stages[..ZpcFanTableCompiler::WRITABLE_STAGE_COUNT],
            &zpc,
            true,
        )
        .map(Some)
    }
}

/// Thin adapter for Discovery / EQS (ZGRB-E EC 1.06) 12x10 coupled tables.
#[derive(Debug, Default)]
pub struct DiscoveryFanAdapter {
    owned_table: Option<Vec<u8>>,
}

impl DiscoveryFanAdapter {
    pub fn new() -> Self {
        Self::default()
    }
}

impl FanHardwareAdapter for DiscoveryFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Discovery
    }
    fn has_owned_table(&self) -> bool {
        self.owned_table.is_some()
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }
    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        DiscoveryFanReference::get_factory_table(wmi_mode, variant_bit)
            .ok_or_else(|| "Discovery factory reference unavailable.".into())
    }
    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        if self.owned_table.is_some() {
            return Err("Discovery table currently owned.".into());
        }
        let _ = self.try_read_live_factory_table(wmi_mode, variant_bit)?;
        Ok(())
    }
    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        if QuantaFanSlotMapping::balanced_first()
            .slot_for_mode(wmi_mode)
            .is_none()
        {
            return Err(format!("Unsupported Discovery mode 0x{wmi_mode:02X}."));
        }
        let body = if table132.len() == SNAPSHOT_SIZE_BYTES {
            &table132[..DiscoveryFanReference::TABLE_SIZE_BYTES]
        } else {
            table132
        };
        if !DiscoveryFanReference::is_valid_candidate(body) {
            return Err("Invalid Discovery native table candidate.".into());
        }
        self.owned_table = Some(body.to_vec());
        Ok(())
    }
    fn try_restore_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<(), String> {
        self.owned_table = None;
        Ok(())
    }
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        DiscoveryFanReference::try_compile(&profile.resolve_native_stages(factory))
    }
    fn verify_owned_table_after_resume(&mut self, _wmi_mode: u8, _v: i32, _exp: &[u8]) -> bool {
        false
    }
    fn supports_software_rpm_targets(&self) -> bool {
        true
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        let writable = factory.stages.len().saturating_sub(1);
        let stages = uniform_software_native_stages(
            factory,
            cpu_rpm,
            gpu_rpm,
            writable,
            DiscoveryFanReference::MAX_CPU_RPM,
            DiscoveryFanReference::MAX_GPU_RPM,
        );
        DiscoveryFanReference::try_compile(&stages).map(Some)
    }
}

/// Thin adapter for Etron (PH16-72 ZGWB-E EC 1.05): supports both native 12x10 EC XRAM
/// (`0x0800..0x0877`) Software/Firmware tables and EFN1/EFN2 headroom boost requests.
#[derive(Debug, Default)]
pub struct EtronFanAdapter {
    owned_table: Option<Vec<u8>>,
}

impl EtronFanAdapter {
    pub fn try_update_boost(
        memory: &mut dyn PhysicalMemoryByteAccess,
        group: i32,
        fanm: u8,
        cpu: u8,
        gpu: u8,
    ) -> bool {
        const ERAM: u64 = 0xFE70_8500;
        FactoryBoostWriter::try_update(memory, ERAM + 0x49, ERAM + 0x4A, cpu, gpu, |mem| {
            mem.read_physical_byte(ERAM + 0x4E)
                .is_some_and(|v| (v & 3) as i32 == group)
                && mem.read_physical_byte(ERAM + 0x54) == Some(fanm)
                && mem
                    .read_physical_byte(ERAM + 0x63)
                    .is_some_and(|v| (v & 0x10) == 0)
                && mem
                    .read_physical_byte(ERAM + 0x64)
                    .is_some_and(|v| (v & 0x30) == 0x30)
                && mem.read_physical_byte(ERAM + 0x5F0) == Some(0x0F)
        })
    }
}

impl FanHardwareAdapter for EtronFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Etron
    }
    fn has_owned_table(&self) -> bool {
        self.owned_table.is_some()
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }
    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        EtronFanReference::get_factory_table(wmi_mode, variant_bit)
            .ok_or_else(|| "Etron factory reference unavailable.".into())
    }
    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        if self.owned_table.is_some() {
            return Err("Etron table currently owned.".into());
        }
        let _ = self.try_read_live_factory_table(wmi_mode, variant_bit)?;
        Ok(())
    }
    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        if QuantaFanSlotMapping::balanced_first()
            .slot_for_mode(wmi_mode)
            .is_none()
        {
            return Err(format!("Unsupported Etron mode 0x{wmi_mode:02X}."));
        }
        let body = if table132.len() == SNAPSHOT_SIZE_BYTES {
            &table132[..EtronFanReference::TABLE_LENGTH]
        } else {
            table132
        };
        if !EtronFanReference::is_valid_candidate(body) {
            return Err("Invalid Etron native table candidate.".into());
        }
        self.owned_table = Some(body.to_vec());
        Ok(())
    }
    fn try_restore_factory_table(&mut self, _wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        self.owned_table = None;
        Ok(())
    }
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        EtronFanReference::try_compile(&profile.resolve_native_stages(factory))
    }
    fn verify_owned_table_after_resume(&mut self, _wmi_mode: u8, _v: i32, _exp: &[u8]) -> bool {
        false
    }
    fn supports_software_rpm_targets(&self) -> bool {
        true
    }
    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        EtronFanReference::build_software_targets(factory, cpu_rpm, gpu_rpm).map(Some)
    }
}

/// ROM calibration selector for Compal PECM headroom boost (`CompalFanBoost.Calibration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompalCalibration {
    Clubman,
    Neo08,
    NeoDefault,
    NeoUnknown,
}

/// Thin adapter for Compal PECM ROM-boost systems (Clubman PT314-51s & PHN16-72):
/// native EC table writes are strictly disabled; headroom boost uses `FactoryBoostWriter::try_update_compal`.
#[derive(Debug, Default)]
pub struct CompalFanAdapter {
    qualified_calibration: Option<CompalCalibration>,
}

impl CompalFanAdapter {
    pub const fn new() -> Self {
        Self {
            qualified_calibration: None,
        }
    }

    pub const fn calibration(&self) -> Option<CompalCalibration> {
        self.qualified_calibration
    }

    pub fn curve_for(mode: u8, calibration: CompalCalibration) -> Option<CompalFanCurve> {
        match calibration {
            CompalCalibration::Clubman => CompalFanCurve::for_clubman(mode),
            CompalCalibration::Neo08 => CompalFanCurve::for_neo(mode, true),
            CompalCalibration::NeoDefault => CompalFanCurve::for_neo(mode, false),
            CompalCalibration::NeoUnknown => CompalFanCurve::for_unidentified_neo(mode),
        }
    }

    pub fn get_curve(&self, mode: u8) -> Option<CompalFanCurve> {
        self.qualified_calibration
            .and_then(|cal| Self::curve_for(mode, cal))
    }

    /// Reads and validates the Compal PECM window without mutating hardware.
    pub fn try_read_profile(
        memory: &dyn PhysicalMemoryByteAccess,
        is_phn1672: bool,
    ) -> Result<(CompalCalibration, Option<&'static str>), String> {
        const BASE: u64 = ClubmanFanReference::PECM_MMIO_BASE;
        let cpu = memory
            .read_physical_byte(BASE + ClubmanFanReference::CPUF_OFFSET as u64)
            .filter(|&v| v <= 100)
            .ok_or_else(|| "invalid or unreadable fan requests".to_string())?;
        let gpu = memory
            .read_physical_byte(BASE + ClubmanFanReference::GPUF_OFFSET as u64)
            .filter(|&v| v <= 100)
            .ok_or_else(|| "invalid or unreadable fan requests".to_string())?;
        let cpu_mode = memory
            .read_physical_byte(BASE + ClubmanFanReference::FAN_BEHAVIOR_CPU_OFFSET as u64)
            .filter(|&v| v != 0xFF)
            .ok_or_else(|| "unreadable fan behavior".to_string())?;
        let gpu_mode = memory
            .read_physical_byte(BASE + ClubmanFanReference::FAN_BEHAVIOR_GPU_OFFSET as u64)
            .filter(|&v| v != 0xFF)
            .ok_or_else(|| "unreadable fan behavior".to_string())?;
        if (cpu | gpu | cpu_mode | gpu_mode) == 0 {
            let flags = memory
                .read_physical_byte(BASE + ClubmanFanReference::PSEE_OFFSET as u64)
                .filter(|&v| v != 0 && v != 0xFF);
            if flags.is_none() {
                return Err("empty PECM window".into());
            }
        }
        if !is_phn1672 {
            return Ok((CompalCalibration::Clubman, None));
        }
        const SELECTOR: u64 = BASE
            + (Phn1672FanReference::ROM_VARIANT_SELECTOR_XRAM
                - Phn1672FanReference::XRAM_MAPPED_BASE) as u64;
        match memory.read_physical_byte(SELECTOR) {
            None => Ok((CompalCalibration::NeoUnknown, Some("read failed"))),
            Some(0xFF) => Ok((CompalCalibration::NeoUnknown, Some("returned 0xFF"))),
            Some(0x08) => Ok((CompalCalibration::Neo08, None)),
            Some(_) => Ok((CompalCalibration::NeoDefault, None)),
        }
    }

    pub fn try_qualify(
        &mut self,
        identity: Option<&crate::fans::types::FanReferenceIdentity>,
        memory: &dyn PhysicalMemoryByteAccess,
        verified_pecm_base: Option<u64>,
    ) -> Result<CompalCalibration, String> {
        self.qualified_calibration = None;
        if !FanHardwareProfileRegistry::supports_rom_boost(identity) {
            return Err("Model/BIOS does not qualify for Compal ROM boost.".into());
        }
        if verified_pecm_base != Some(ClubmanFanReference::PECM_MMIO_BASE) {
            return Err("PECM mapping not verified.".into());
        }
        let is_neo = Phn1672FanReference::matches(identity);
        let (calibration, _note) = Self::try_read_profile(memory, is_neo)?;
        self.qualified_calibration = Some(calibration);
        Ok(calibration)
    }

    pub fn try_set_boost(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu: u8,
        gpu: u8,
    ) -> bool {
        if self.qualified_calibration.is_none() || !wmi.ensure_custom_fan_behavior() {
            return false;
        }
        if !FactoryBoostWriter::try_update_compal(memory, cpu, gpu) {
            wmi.invalidate_fan_targets();
            return false;
        }
        wmi.note_direct_fan_speeds(cpu, gpu);
        true
    }
}

impl FanHardwareAdapter for CompalFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Compal
    }
    fn has_owned_table(&self) -> bool {
        false
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }
    fn try_read_live_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        Err("Compal ROM-only PECM boost does not expose Quanta native fan tables.".into())
    }
    fn try_verify_factory_table(&mut self, _wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        Ok(())
    }
    fn try_apply_table(&mut self, _wmi_mode: u8, _table132: &[u8]) -> Result<(), String> {
        Err("Compal ROM-only PECM boost disables native EC table writes.".into())
    }
    fn try_restore_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<(), String> {
        Ok(())
    }
    fn try_encode_firmware_profile(
        &self,
        _profile: &FanCurveProfile,
        _factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        Err("Compal ROM-only PECM boost disables native EC table writes.".into())
    }
    fn verify_owned_table_after_resume(&mut self, _wmi_mode: u8, _v: i32, _exp: &[u8]) -> bool {
        false
    }
}

/// Thin adapter for ZGRJ Software Custom closed-loop controller (`ZgrjSoftwareFanController`).
#[derive(Debug)]
pub struct ZgrjFanAdapter<T: ZgrjFanTableTransport> {
    pub controller: ZgrjSoftwareFanController<T>,
}

impl<T: ZgrjFanTableTransport + Send> ZgrjFanAdapter<T> {
    pub fn new(transport: T) -> Self {
        Self {
            controller: ZgrjSoftwareFanController::new(transport),
        }
    }
}

impl<T: ZgrjFanTableTransport + Send> FanHardwareAdapter for ZgrjFanAdapter<T> {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Compass
    }
    fn has_owned_table(&self) -> bool {
        self.controller.is_table_owned()
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }
    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        FactoryFanReference::create_compass_table(wmi_mode, None)
            .ok_or_else(|| "ZGRJ factory table unavailable.".into())
    }
    fn try_verify_factory_table(&mut self, wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        if self.controller.is_table_owned() {
            return Err("ZGRJ Software Custom currently owns the EC table.".into());
        }
        let _ = self.try_read_live_factory_table(wmi_mode, 0)?;
        Ok(())
    }
    fn try_apply_table(&mut self, _wmi_mode: u8, _table132: &[u8]) -> Result<(), String> {
        Err("Use ZgrjSoftwareFanController::apply_targets for closed-loop Software mode.".into())
    }
    fn try_restore_factory_table(&mut self, wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        self.controller.try_release_to_auto_or_max(wmi_mode)
    }
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        CompassFanTableCompiler::compile_from_native_stages(&profile.resolve_native_stages(factory))
    }
    fn verify_owned_table_after_resume(&mut self, _wmi_mode: u8, _v: i32, _exp: &[u8]) -> bool {
        false
    }
    fn supports_software_rpm_targets(&self) -> bool {
        true
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        stage: usize,
        preserve_cooling_demand: bool,
        _factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        let res = self.controller.apply_targets(
            wmi_mode,
            cpu_rpm,
            gpu_rpm,
            stage,
            CompassFanReference::MAX_DEFENSIBLE_CPU_RPM,
            CompassFanReference::MAX_DEFENSIBLE_GPU_RPM,
            preserve_cooling_demand,
        );
        if res.succeeded {
            Ok(None)
        } else if res.detail.is_empty() {
            Err("ZGRJ software fan write failed.".into())
        } else {
            Err(res.detail)
        }
    }
}

/// Helper to keep DirectEcBoostWmiAdapter exercised in tests without dead code.
pub fn apply_direct_ec_boost_checked(
    controller: &crate::fans::controllers::DirectEcFanBoostController,
    memory: &mut dyn PhysicalMemoryByteAccess,
    wmi: &mut dyn DirectEcBoostWmiAdapter,
    cpu: u8,
    gpu: u8,
) -> bool {
    controller.set_fan_speeds(memory, wmi, cpu, gpu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fans::controllers::{DirectEcFanBoostController, NativeEcSimulator};
    use crate::fans::curve::{
        FanCurveFollower, SoftwareCpuTempFilter, SoftwareCpuThermalHints, SoftwareFanResponseMode,
        SoftwareGpuTempFilter, SoftwareGpuThermalPolicy, SoftwareGpuThermalPolicyResolver,
    };
    use crate::fans::references::{
        ClubmanFanReference, CompalFanCurve, Phn1672FanReference, ZpcFanReference, ZpdFanReference,
    };
    use crate::fans::registry::{
        FanHardwareProfileRegistry, FanReferenceResolver, FanVariantSource,
    };
    use crate::fans::types::{
        EcFanPolicy, FanControlAuthority, FanHardwareCapabilities, FanReferenceIdentity,
        NativeRestorationCapability, SoftwareCoolingPoint,
    };
    use preysense_contracts::GpuSensorSupply;
    use std::collections::HashMap;

    struct FakePhysMem {
        bytes: HashMap<u64, u8>,
        fail_writes: bool,
    }

    impl crate::diagnostics::ec_telemetry::PhysicalMemoryByteAccess for FakePhysMem {
        fn read_physical_byte(&self, address: u64) -> Option<u8> {
            self.bytes.get(&address).copied()
        }
    }

    impl PhysicalMemoryByteAccess for FakePhysMem {
        fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
            if self.fail_writes {
                return false;
            }
            self.bytes.insert(address, value);
            true
        }
        fn read_ite_chip_id(&self) -> Option<u16> {
            Some(0x5570)
        }
        fn read_ite_xram_byte(&self, _xram_addr: u16) -> Option<u8> {
            None
        }
    }

    struct FakeBoostWmi {
        custom: bool,
        last: Option<(u8, u8)>,
        ensure_calls: usize,
    }

    impl DirectEcBoostWmiAdapter for FakeBoostWmi {
        fn ensure_custom_fan_behavior(&mut self) -> bool {
            self.ensure_calls += 1;
            self.custom = true;
            true
        }
        fn last_custom_speeds(&self) -> Option<(u8, u8)> {
            self.last
        }
        fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8) {
            self.last = Some((cpu, gpu));
        }
        fn invalidate_fan_targets(&mut self) {
            self.custom = false;
            self.last = None;
        }
        fn system_identity(&self) -> FanReferenceIdentity {
            FanReferenceIdentity::new(
                "Predator PHN16-73",
                Some("V1.28"),
                Some("1.08"),
                Some("Macan_ARX"),
            )
        }
    }

    struct FakeZgrjTransport {
        auto_calls: usize,
        apply_calls: usize,
        restore_calls: usize,
    }

    impl ZgrjFanTableTransport for FakeZgrjTransport {
        fn ensure_auto_fan_mode(&mut self) -> bool {
            self.auto_calls += 1;
            true
        }
        fn try_apply_stage_targets(
            &mut self,
            _wmi_mode: u8,
            _stages: &[crate::fans::references::CompassFanStage],
        ) -> Result<(), String> {
            self.apply_calls += 1;
            Ok(())
        }
        fn try_restore_factory_table(&mut self, _wmi_mode: u8) -> Result<(), String> {
            self.restore_calls += 1;
            Ok(())
        }
    }

    #[test]
    fn profile_registry_matches_all_verified_and_gated_families() {
        let neo = FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None);
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&neo))
                .unwrap()
                .family,
            FanFamilyId::Neo16S
        );

        let macan = FanReferenceIdentity::new(
            "Predator PHN16-73",
            Some("V1.28"),
            Some("1.08"),
            Some("Macan_ARX"),
        );
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&macan))
                .unwrap()
                .family,
            FanFamilyId::Macan
        );

        let compass = FanReferenceIdentity::new("Predator PHN16-71", None, Some("1.05"), None);
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&compass))
                .unwrap()
                .family,
            FanFamilyId::Compass
        );

        let disc = FanReferenceIdentity::new(
            "Predator PH16-71",
            None,
            Some("1.06"),
            Some("Discovery_RTX"),
        );
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&disc))
                .unwrap()
                .family,
            FanFamilyId::Discovery
        );

        let eqs = FanReferenceIdentity::new(
            "Predator PH18-71",
            Some("V1.18"),
            Some("1.06"),
            Some("EQS_RTX"),
        );
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&eqs))
                .unwrap()
                .family,
            FanFamilyId::Discovery
        );

        let zpc = FanReferenceIdentity::new("Predator PH16-73", None, Some("1.05"), None);
        let zpc_res = FanHardwareProfileRegistry::try_resolve(Some(&zpc)).unwrap();
        assert_eq!(zpc_res.family, FanFamilyId::Zpc);
        assert_eq!(
            zpc_res.layout.restoration_capability,
            NativeRestorationCapability::Unverified
        );

        let zpd = FanReferenceIdentity::new(
            "Predator PH18-73",
            Some("V1.54"),
            Some("1.09"),
            Some("Vantage_ARX"),
        );
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&zpd))
                .unwrap()
                .profile_id,
            "Zpd"
        );

        let etron = FanReferenceIdentity::new(
            "Predator PH16-72",
            Some("V1.11"),
            Some("1.05"),
            Some("eTron_RTX"),
        );
        assert_eq!(
            FanHardwareProfileRegistry::try_resolve(Some(&etron))
                .unwrap()
                .family,
            FanFamilyId::Etron
        );

        // Unverified EC version rejected.
        let bad_neo = FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.05"), None);
        assert!(FanHardwareProfileRegistry::try_resolve(Some(&bad_neo)).is_none());
        let bad_res = FanReferenceResolver::resolve(Some(&bad_neo), None, None, None, None, None);
        assert!(bad_res.reference_source.contains("Unverified EC version"));

        // Gated Compal models return immutable ROM-only diagnostics.
        let phn1672 = FanReferenceIdentity::new(
            Phn1672FanReference::MODEL,
            Some("V1.20"),
            Some("1.15"),
            Some("EQE_RTX"),
        );
        let r72 = FanReferenceResolver::resolve(Some(&phn1672), None, None, None, None, None);
        assert!(!r72.has_verified_reference);
        assert!(r72.reference_source.contains("immutable ROM-only"));
        assert!(FanHardwareProfileRegistry::supports_rom_boost(Some(
            &phn1672
        )));

        let clubman = FanReferenceIdentity::new(
            ClubmanFanReference::MODEL,
            Some("V1.11"),
            Some("1.08"),
            Some("Clubman_TLM"),
        );
        let rc = FanReferenceResolver::resolve(Some(&clubman), None, None, None, None, None);
        assert!(!rc.has_verified_reference);
        assert!(rc.reference_source.contains("immutable ROM-only"));
        assert!(FanHardwareProfileRegistry::supports_rom_boost(Some(
            &clubman
        )));

        // Variant inference rejects CPU/GPU disagreement.
        assert_eq!(
            FanReferenceResolver::infer_phn16s71_variant(Some(6800), Some(4900)).1,
            FanVariantSource::AssumedDefaultVariant0
        );
        assert_eq!(
            FanReferenceResolver::infer_phn16s71_variant(Some(4850), Some(4900)),
            (1, FanVariantSource::InferredFromMeasuredMaxRpm)
        );
    }

    #[test]
    fn zero_rpm_allowed_and_no_min_rpm_clamp() {
        for caps in [
            FanHardwareCapabilities::phn16s71_ec108(),
            FanHardwareCapabilities::phn1673_ec108(),
            FanHardwareCapabilities::phn1671_ec105(),
            FanHardwareCapabilities::ph1673_ec105(),
            FanHardwareCapabilities::ph1873_ec109(),
            FanHardwareCapabilities::discovery_ec106(),
        ] {
            assert_eq!(caps.selectable_native_min_rpm(false), 0);
            assert_eq!(caps.selectable_software_min_rpm(true), 0);
            assert!(caps.is_native_target_rpm_qualified(0, 0, false));
            assert!(caps.is_native_target_rpm_qualified(1, 0, true));
            let auth = FanControlAuthority::from_capabilities(Some(&caps));
            assert!(auth.has_complete_control);
            assert!(!auth.restrict_to_factory_envelope());
        }
        assert_eq!(EcFanPolicy::clamp_duty(0), 0);
        assert_eq!(EcFanPolicy::clamp_duty(-10), 0);
        assert_eq!(EcFanPolicy::clamp_duty(150), 100);
    }

    #[test]
    fn factory_codecs_simulator_and_compilers_round_trip() {
        let neo_turbo = FactoryFanReference::get_table(0x05, 0).unwrap();
        assert_eq!(neo_turbo.max_cpu_rpm(), 6800);
        assert_eq!(neo_turbo.max_gpu_rpm(), 6400);
        let raw132 = NativeEcFanTableController::encode_factory_table(&neo_turbo);
        assert_eq!(raw132.len(), 132);
        let decoded =
            FactoryFanReference::try_decode_live_xram_table(&raw132, 0x05, 0, false).unwrap();
        assert_eq!(decoded.stages.len(), 12);

        // Hybrid baseline zeros stages 0..10 and keeps Stage 11 verbatim.
        let hybrid = NativeEcFanTableController::build_absolute_hybrid_baseline(&neo_turbo);
        assert_eq!(&hybrid[6..10], &[0, 0, 0, 0]);
        assert_eq!(&hybrid[121..], &raw132[121..]);

        // Simulator replay: rising happens before falling, 5-sample average filters spikes.
        let mut sim = NativeEcSimulator::new(&raw132).unwrap();
        assert_eq!(sim.stage(), 0);
        let (st, _, _) = sim.step(90, 40);
        assert_eq!(st, 1);

        // Macan table + bounded probe.
        let macan = MacanFanReference::get_factory_table(0x05, 0).unwrap();
        assert!(NativeEcFanTableController::try_compile_macan_probe(&macan, 2).is_some());

        // Compass 11x10 compile + safe write order (inactive before active).
        let c_stages = CompassFanReference::load_table(2).unwrap();
        let c_bytes = CompassFanTableCompiler::compile(&c_stages).unwrap();
        assert_eq!(c_bytes.len(), 110);
        let mut raised = c_stages.clone();
        raised[5].cpu_target_rpm = 2500;
        raised[2].cpu_target_rpm = 2000;
        let r_bytes = CompassFanTableCompiler::compile(&raised).unwrap();
        let order =
            CompassFanTableCompiler::build_safe_write_order(&c_bytes, &r_bytes, 11, Some(2))
                .unwrap();
        let idx_stage5 = order
            .iter()
            .position(|(a, _)| *a >= 0x0800 + 50 && *a < 0x0800 + 60)
            .unwrap();
        let idx_stage2 = order
            .iter()
            .position(|(a, _)| *a >= 0x0800 + 20 && *a < 0x0800 + 30)
            .unwrap();
        assert!(
            idx_stage5 < idx_stage2,
            "inactive stage must be written before active CPU stage"
        );

        // ZPC 11x11 Stage 10 immutable ceiling.
        let zpc = ZpcFanReference::get_factory_table(0, 0).unwrap();
        assert_eq!(zpc.cpu_custom_ceiling_rpm(), 6000);
        assert_eq!(zpc.gpu_custom_ceiling_rpm(), 6100);
        let zpc_bytes = ZpcFanTableCompiler::encode_table(&zpc, true);
        assert_eq!(zpc_bytes.len(), 132);
        assert!(ZpcFanTableCompiler::validate_compiled(&zpc_bytes, &zpc).is_ok());

        // ZPD 5000 RPM ceiling.
        let zpd = ZpdFanReference::get_factory_table(0, 0).unwrap();
        assert_eq!(zpd.cpu_custom_ceiling_rpm(), 5000);

        // Discovery 12x10 compile + factory check.
        let disc = DiscoveryFanReference::get_factory_table(0x01, 0).unwrap();
        let disc_bytes =
            DiscoveryFanReference::try_compile(&FanCurveProfile::default_native_stages(&disc))
                .unwrap();
        assert!(DiscoveryFanReference::is_valid_candidate(&disc_bytes));

        // Etron integer-divide-before-multiply boost math.
        let etron = EtronFanReference::get_factory_table(0x01, 0).unwrap();
        assert_eq!(
            etron.estimate_custom_target_rpm(1, 50, false),
            1800 + (5810 - 1800) / 100 * 50
        );

        // Compal ROM curves.
        let clubman = CompalFanCurve::for_clubman(0x01).unwrap();
        assert!(clubman.create_default_points().len() >= 9);
        let neo_comb = CompalFanCurve::for_unidentified_neo(0x05).unwrap();
        assert!(neo_comb.uses_combined_estimate());
    }

    #[test]
    fn two_zone_thermal_smoothing_and_gpu_policy() {
        let mut cpu_filter = SoftwareCpuTempFilter::new(95, SoftwareFanResponseMode::Balanced);
        assert_eq!(SoftwareCpuTempFilter::QUIET_PACKAGE_POWER_WATTS, 18.0);
        assert_eq!(SoftwareCpuTempFilter::LOADED_PACKAGE_POWER_WATTS, 35.0);
        assert_eq!(SoftwareCpuTempFilter::CPU_GRACE_WINDOW_MS, 3000);
        assert_eq!(SoftwareCpuTempFilter::SENSOR_GRACE_WINDOW_MS, 5000);

        // Seed at 50 C.
        assert_eq!(
            cpu_filter.update(
                Some(50),
                Some(10.0),
                1000,
                SoftwareCpuThermalHints::default(),
                false
            ),
            50
        );
        // Immediate zone (95 C) snaps upward instantly.
        assert_eq!(
            cpu_filter.update(
                Some(96),
                Some(10.0),
                2000,
                SoftwareCpuThermalHints::default(),
                false
            ),
            96
        );
        // Freeze-falling holds smoothed value during grace window.
        assert_eq!(
            cpu_filter.update(
                Some(60),
                Some(10.0),
                3000,
                SoftwareCpuThermalHints::default(),
                true
            ),
            96
        );
        // After grace ends, decays gradually via 4.5 s tau (never snaps straight to 60).
        let decayed = cpu_filter.update(
            Some(60),
            Some(10.0),
            4000,
            SoftwareCpuThermalHints::default(),
            false,
        );
        assert!(decayed > 60 && decayed < 96);

        let mut gpu_filter = SoftwareGpuTempFilter::default();
        assert_eq!(gpu_filter.update(Some(50), 1000, false), 50);
        assert_eq!(gpu_filter.update(Some(88), 2000, false), 88);

        assert_eq!(
            SoftwareGpuThermalPolicyResolver::resolve(
                None,
                Some(false),
                GpuSensorSupply::ConfirmedAsleep
            ),
            SoftwareGpuThermalPolicy::ExcludeAsleep
        );
        assert_eq!(
            SoftwareGpuThermalPolicyResolver::resolve(
                Some(72),
                Some(true),
                GpuSensorSupply::Available
            ),
            SoftwareGpuThermalPolicy::UseMeasuredTemperature
        );
        assert_eq!(
            SoftwareGpuThermalPolicyResolver::resolve(
                None,
                Some(true),
                GpuSensorSupply::Unavailable
            ),
            SoftwareGpuThermalPolicy::ActiveSensorFailed
        );
        assert_eq!(
            SoftwareGpuThermalPolicyResolver::resolve(None, None, GpuSensorSupply::Unknown),
            SoftwareGpuThermalPolicy::FallbackToCpuTemperature
        );

        // Non-zero-anchored linear Software curve.
        let mut follower = FanCurveFollower::new();
        let mut profile = FanCurveProfile::generic_default();
        profile.software_cooling_points = vec![
            SoftwareCoolingPoint {
                cpu_temp_c: 40,
                gpu_temp_c: 40,
                cooling_percent: 20,
                ..Default::default()
            },
            SoftwareCoolingPoint {
                cpu_temp_c: 80,
                gpu_temp_c: 80,
                cooling_percent: 100,
                ..Default::default()
            },
        ];
        assert_eq!(
            follower.evaluate_profile(
                60,
                40,
                &profile,
                None,
                false,
                SoftwareGpuThermalPolicy::ExcludeAsleep
            ),
            (60, 60, 1)
        );
    }

    #[test]
    fn direct_ec_boost_compal_etron_zgrj_and_coordinator_lifecycle() {
        const ERAM: u64 = 0xFE80_0500;
        let ctrl = DirectEcFanBoostController::new(ERAM, true);
        let mut mem = FakePhysMem {
            bytes: HashMap::from([
                (ERAM + 0x5F0, 0x0F),
                (ERAM + 0x64, 0x30),
                (ERAM + 0x49, 0),
                (ERAM + 0x4A, 0),
            ]),
            fail_writes: false,
        };
        let mut wmi = FakeBoostWmi {
            custom: false,
            last: None,
            ensure_calls: 0,
        };
        assert!(apply_direct_ec_boost_checked(
            &ctrl, &mut mem, &mut wmi, 35, 45
        ));
        assert_eq!(mem.bytes.get(&(ERAM + 0x5F1)), Some(&35));
        assert_eq!(mem.bytes.get(&(ERAM + 0x5F2)), Some(&45));
        assert_eq!(mem.bytes.get(&(ERAM + 0x49)), Some(&35));
        assert_eq!(mem.bytes.get(&(ERAM + 0x4A)), Some(&45));

        // Refuse to write when WMI reports success but EC mode mirror remains Auto (0x05).
        let mut unflipped_mem = FakePhysMem {
            bytes: HashMap::from([
                (ERAM + 0x5F0, 0x05),
                (ERAM + 0x64, 0x30),
                (ERAM + 0x49, 0),
                (ERAM + 0x4A, 0),
            ]),
            fail_writes: false,
        };
        let mut unflipped_wmi = FakeBoostWmi {
            custom: false,
            last: None,
            ensure_calls: 0,
        };
        assert!(!apply_direct_ec_boost_checked(
            &ctrl,
            &mut unflipped_mem,
            &mut unflipped_wmi,
            35,
            45
        ));
        assert_eq!(unflipped_mem.bytes.get(&(ERAM + 0x49)), Some(&0));
        assert_eq!(unflipped_mem.bytes.get(&(ERAM + 0x4A)), Some(&0));
        assert_eq!(unflipped_wmi.last, None);

        // Compal PECM Custom boost requires PSEE + dual Custom bits.
        let mut compal_mem = FakePhysMem {
            bytes: HashMap::from([
                (0xFE0B_0803, 0x10),
                (0xFE0B_0821, 0x30),
                (0xFE0B_0822, 0x0C),
                (0xFE0B_0837, 0),
                (0xFE0B_083A, 0),
            ]),
            fail_writes: false,
        };
        assert!(FactoryBoostWriter::try_update_compal(
            &mut compal_mem,
            20,
            30
        ));
        assert_eq!(compal_mem.bytes.get(&0xFE0B_0837), Some(&20));

        // Etron supports validated 12x10 native tables, uniform software RPM targets, and restore.
        let mut etron = EtronFanAdapter::default();
        assert!(etron.try_apply_table(0x01, &[0u8; 132]).is_err());
        let etron_factory = EtronFanReference::get_factory_table(0x01, 0).unwrap();
        let etron_sw = etron
            .try_apply_software_rpm_targets(0x01, 2800, 2900, 2, false, &etron_factory)
            .unwrap()
            .unwrap();
        assert!(etron.try_apply_table(0x01, &etron_sw).is_ok());
        assert!(etron.has_owned_table());
        assert!(etron.try_restore_factory_table(0x01, 0).is_ok());
        assert!(!etron.has_owned_table());

        // ZGRJ closed-loop skips redundant writes and clears ownership on mode change.
        let mut zgrj = ZgrjSoftwareFanController::new(FakeZgrjTransport {
            auto_calls: 0,
            apply_calls: 0,
            restore_calls: 0,
        });
        let r1 = zgrj.apply_targets(0x01, 2500, 2500, 2, 6436, 6100, false);
        assert!(r1.succeeded && r1.wrote_hardware);
        let r2 = zgrj.apply_targets(0x01, 2500, 2500, 2, 6436, 6100, false);
        assert!(r2.succeeded && !r2.wrote_hardware);
        zgrj.on_mode_changed(0x05);
        assert!(!zgrj.is_table_owned());

        // Coordinator tracks ownership, requires resume proof, and restores on shutdown.
        let coord = FanControlCoordinator::new();
        let mut adapter = Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap();
        let factory = FactoryFanReference::get_table(0x05, 0).unwrap();
        let custom132 = NativeEcFanTableController::build_absolute_hybrid_baseline(&factory);
        coord
            .try_apply_native_table(&mut adapter, 0x05, &custom132)
            .unwrap();
        assert!(coord.is_native_ec_table_applied());
        assert_eq!(coord.owned_mode(), Some(0x05));
        assert!(
            coord
                .reconcile_after_resume(Some(&mut adapter), Some(0x05), 0, || true)
                .is_ok()
        );
        assert!(!coord.is_native_ec_table_applied());
        assert!(
            coord
                .restore_on_shutdown(Some(&mut adapter), || Some(0x05), 0, || true)
                .is_ok()
        );
    }

    #[test]
    fn compal_adapter_etron_boost_zpc_lead_in_and_simulator_edge_cases() {
        // Compal qualification + ROM calibration selection + PECM write & failure invalidation.
        let clubman_id = FanReferenceIdentity::new(
            ClubmanFanReference::MODEL,
            Some(ClubmanFanReference::VERIFIED_BIOS_VERSION),
            Some("1.08"),
            Some("Clubman_TLM"),
        );
        let mut compal_mem = FakePhysMem {
            bytes: HashMap::from([
                (
                    ClubmanFanReference::PECM_MMIO_BASE + ClubmanFanReference::PSEE_OFFSET as u64,
                    0x10,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE
                        + ClubmanFanReference::FAN_BEHAVIOR_GPU_OFFSET as u64,
                    0x30,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE
                        + ClubmanFanReference::FAN_BEHAVIOR_CPU_OFFSET as u64,
                    0x0C,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE + ClubmanFanReference::CPUF_OFFSET as u64,
                    0,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE + ClubmanFanReference::GPUF_OFFSET as u64,
                    0,
                ),
            ]),
            fail_writes: false,
        };
        let mut compal = CompalFanAdapter::new();
        assert_eq!(
            compal
                .try_qualify(
                    Some(&clubman_id),
                    &compal_mem,
                    Some(ClubmanFanReference::PECM_MMIO_BASE)
                )
                .unwrap(),
            CompalCalibration::Clubman
        );
        assert!(compal.get_curve(0x01).is_some());
        assert!(compal.try_apply_table(0x01, &[0u8; 132]).is_err());
        let mut wmi = FakeBoostWmi {
            custom: false,
            last: None,
            ensure_calls: 0,
        };
        assert!(compal.try_set_boost(&mut compal_mem, &mut wmi, 25, 35));
        assert_eq!(wmi.last, Some((25, 35)));
        compal_mem.fail_writes = true;
        assert!(!compal.try_set_boost(&mut compal_mem, &mut wmi, 50, 60));
        assert_eq!(wmi.last, None);

        // Neo selector variants (0x08, default, 0xFF -> NeoUnknown).
        const NEO_SEL: u64 = ClubmanFanReference::PECM_MMIO_BASE
            + (Phn1672FanReference::ROM_VARIANT_SELECTOR_XRAM
                - Phn1672FanReference::XRAM_MAPPED_BASE) as u64;
        compal_mem.bytes.insert(NEO_SEL, 0x08);
        assert_eq!(
            CompalFanAdapter::try_read_profile(&compal_mem, true)
                .unwrap()
                .0,
            CompalCalibration::Neo08
        );
        compal_mem.bytes.insert(NEO_SEL, 0x01);
        assert_eq!(
            CompalFanAdapter::try_read_profile(&compal_mem, true)
                .unwrap()
                .0,
            CompalCalibration::NeoDefault
        );
        compal_mem.bytes.insert(NEO_SEL, 0xFF);
        assert_eq!(
            CompalFanAdapter::try_read_profile(&compal_mem, true)
                .unwrap()
                .0,
            CompalCalibration::NeoUnknown
        );

        // Empty PECM window rejected.
        let empty_mem = FakePhysMem {
            bytes: HashMap::from([
                (
                    ClubmanFanReference::PECM_MMIO_BASE + ClubmanFanReference::CPUF_OFFSET as u64,
                    0,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE + ClubmanFanReference::GPUF_OFFSET as u64,
                    0,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE
                        + ClubmanFanReference::FAN_BEHAVIOR_CPU_OFFSET as u64,
                    0,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE
                        + ClubmanFanReference::FAN_BEHAVIOR_GPU_OFFSET as u64,
                    0,
                ),
                (
                    ClubmanFanReference::PECM_MMIO_BASE + ClubmanFanReference::PSEE_OFFSET as u64,
                    0,
                ),
            ]),
            fail_writes: false,
        };
        assert!(CompalFanAdapter::try_read_profile(&empty_mem, false).is_err());

        // Etron boost checks group/fanm/max/custom/mirror before writing.
        const ETRON_ERAM: u64 = 0xFE70_8500;
        let mut etron_mem = FakePhysMem {
            bytes: HashMap::from([
                (ETRON_ERAM + 0x4E, 0x01),
                (ETRON_ERAM + 0x54, 0x02),
                (ETRON_ERAM + 0x63, 0x00),
                (ETRON_ERAM + 0x64, 0x30),
                (ETRON_ERAM + 0x5F0, 0x0F),
                (ETRON_ERAM + 0x49, 10),
                (ETRON_ERAM + 0x4A, 15),
            ]),
            fail_writes: false,
        };
        assert!(EtronFanAdapter::try_update_boost(
            &mut etron_mem,
            1,
            2,
            40,
            50
        ));
        assert_eq!(etron_mem.bytes.get(&(ETRON_ERAM + 0x49)), Some(&40));
        assert_eq!(etron_mem.bytes.get(&(ETRON_ERAM + 0x4A)), Some(&50));
        etron_mem.bytes.insert(ETRON_ERAM + 0x4E, 0x00); // wrong group
        assert!(!EtronFanAdapter::try_update_boost(
            &mut etron_mem,
            1,
            2,
            60,
            70
        ));
        assert_eq!(etron_mem.bytes.get(&(ETRON_ERAM + 0x49)), Some(&40));

        // Direct EC boost recovers from external ownership drop.
        const ZBJ_ERAM: u64 = 0xFE80_0500;
        let ctrl = DirectEcFanBoostController::new(ZBJ_ERAM, false);
        let mut zbj_mem = FakePhysMem {
            bytes: HashMap::from([
                (ZBJ_ERAM + 0x64, 0x30),
                (ZBJ_ERAM + 0x49, 0),
                (ZBJ_ERAM + 0x4A, 0),
            ]),
            fail_writes: false,
        };
        let mut zbj_wmi = FakeBoostWmi {
            custom: true,
            last: Some((10, 10)),
            ensure_calls: 0,
        };
        zbj_mem.bytes.insert(ZBJ_ERAM + 0x64, 0x00); // simulate OEM takeover
        assert!(!apply_direct_ec_boost_checked(
            &ctrl,
            &mut zbj_mem,
            &mut zbj_wmi,
            25,
            30
        ));
        assert_eq!(zbj_wmi.last, None);
        assert_eq!(zbj_wmi.ensure_calls, 1);

        // ZPC asymmetric vs symmetric lead-in shift & rejection without room.
        let zpc = ZpcFanReference::get_factory_table(0, 0).unwrap();
        let zpc_factory = zpc.to_factory_fan_table(0x05, 0, 0);
        let mut zpc_stages = FanCurveProfile::default_native_stages(&zpc_factory);
        zpc_stages[0].cpu_target_rpm = 1200;
        zpc_stages[0].gpu_target_rpm = 0;
        let last_norm = ZpcFanTableCompiler::WRITABLE_STAGE_COUNT - 2;
        zpc_stages[last_norm].cpu_rise_c = 127;
        let shifted = ZpcFanTableCompiler::try_compile_stages(&zpc_stages, &zpc, true).unwrap();
        assert_eq!(u16::from_be_bytes([shifted[6], shifted[7]]), 0);
        assert_eq!(u16::from_be_bytes([shifted[17], shifted[18]]), 1200);
        zpc_stages[last_norm].cpu_rise_c = 90;
        assert!(ZpcFanTableCompiler::try_compile_stages(&zpc_stages, &zpc, true).is_err());

        // NativeEcSimulator 5-sample average filters single spike; fall counter delays descent.
        let mut table = [0u8; 132];
        // Stage 0: counter=3, cpu_rise=60, gpu_rise=127, filter=1
        table[1] = 3;
        table[2] = 60;
        table[4] = 127;
        table[10] = 1;
        // Stage 1: counter=2, cpu_rise=127, cpu_fall=45, gpu_rise=127, gpu_fall=127, filter=0
        let s1 = 11;
        table[s1] = 1;
        table[s1 + 1] = 2;
        table[s1 + 2] = 127;
        table[s1 + 3] = 45;
        table[s1 + 4] = 127;
        table[s1 + 5] = 127;
        table[s1 + 10] = 0;
        let mut sim = NativeEcSimulator::new(&table).unwrap();
        // Seed 4 cool samples (40 C), then 1 spike (90 C) -> avg = 50 C < 60 C.
        for _ in 0..4 {
            assert_eq!(sim.step(40, 30).0, 0);
        }
        assert_eq!(sim.step(90, 30).0, 0);
        sim.reset(1);
        assert_eq!(sim.step(40, 30).0, 1); // fall_counter = 1 < 2
        assert_eq!(sim.step(40, 30).0, 0); // fall_counter = 2 -> drops to stage 0
    }

    #[test]
    fn audit_regression_tests_for_compass_zgrj_zpc_and_curve_follower() {
        // Compass compile_from_native_stages rejects transition_counter == 0 (matches C# 1..=255).
        let c_factory = FactoryFanReference::create_compass_table(0x01, None).unwrap();
        let mut c_stages = FanCurveProfile::default_native_stages(&c_factory);
        c_stages[0].transition_counter = 0;
        assert!(CompassFanTableCompiler::compile_from_native_stages(&c_stages).is_err());

        // ZgrjSoftwareFanController clamps stored & returned targets to max RPM so next clamped tick is a no-op.
        let mut zgrj = ZgrjSoftwareFanController::new(FakeZgrjTransport {
            auto_calls: 0,
            apply_calls: 0,
            restore_calls: 0,
        });
        let r1 = zgrj.apply_targets(0x01, 9000, 8000, 2, 6436, 6100, false);
        assert!(r1.succeeded && r1.wrote_hardware);
        assert_eq!(r1.cpu_target_rpm, 6436);
        assert_eq!(r1.gpu_target_rpm, 6100);
        let r2 = zgrj.apply_targets(0x01, 6436, 6100, 2, 6436, 6100, true);
        assert!(r2.succeeded && !r2.wrote_hardware);
        assert_eq!(r2.cpu_target_rpm, 6436);
        assert_eq!(r2.gpu_target_rpm, 6100);

        // ZpcFanAdapter::try_encode_firmware_profile rejects fewer than 10 normal stages.
        let zpc_adapter = ZpcFanAdapter::new();
        let zpc = ZpcFanReference::get_factory_table(0, 0).unwrap();
        let zpc_factory = zpc.to_factory_fan_table(0x05, 0, 0);
        let mut incomplete = FanCurveProfile::generic_default();
        incomplete.native_stages =
            Some(FanCurveProfile::default_native_stages(&zpc_factory)[..3].to_vec());
        assert!(
            zpc_adapter
                .try_encode_firmware_profile(&incomplete, &zpc_factory)
                .is_err()
        );

        // FanCurveFollower::evaluate_absolute_rpm_profile preserves separate gpu_cooling_percent.
        let mut follower = FanCurveFollower::new();
        let mut profile = FanCurveProfile::generic_default();
        profile.software_cooling_points = vec![
            SoftwareCoolingPoint {
                cpu_temp_c: 40,
                gpu_temp_c: 40,
                cooling_percent: 20,
                gpu_cooling_percent: Some(50),
                ..Default::default()
            },
            SoftwareCoolingPoint {
                cpu_temp_c: 80,
                gpu_temp_c: 80,
                cooling_percent: 60,
                gpu_cooling_percent: Some(100),
                ..Default::default()
            },
        ];
        // At 60 C (pos = 0.5): CPU demand = 40% (2400 RPM), GPU demand = 75% (3750 RPM).
        let (cpu_rpm, gpu_rpm, stage) = follower.evaluate_absolute_rpm_profile(
            60,
            40,
            &profile,
            0,
            6000,
            0,
            5000,
            SoftwareGpuThermalPolicy::ExcludeAsleep,
        );
        assert_eq!((cpu_rpm, gpu_rpm, stage), (2400, 3750, 1));
    }

    #[test]
    fn reconcile_and_shutdown_release_mutex_before_restore_auto_mode() {
        let coord = FanControlCoordinator::new();
        let mut adapter = Neo16SMacanFanAdapter::new(FanFamilyId::Neo16S).unwrap();
        let factory = FactoryFanReference::get_table(0x05, 0).unwrap();
        let custom132 = NativeEcFanTableController::build_absolute_hybrid_baseline(&factory);

        // Resume reconciliation drops lock before calling `restore_auto_mode` and clears state first.
        coord
            .try_apply_native_table(&mut adapter, 0x05, &custom132)
            .unwrap();
        let mut reentered = false;
        let res = coord.reconcile_after_resume(Some(&mut adapter), Some(0x05), 0, || {
            reentered = true;
            assert!(!coord.is_native_ec_table_applied());
            assert_eq!(coord.owned_mode(), None);
            assert!(!coord.resume_requires_ownership_proof());
            true
        });
        assert!(res.is_ok());
        assert!(reentered);

        // Shutdown restoration drops lock before calling `restore_auto_mode` and preserves error precedence.
        coord
            .try_apply_native_table(&mut adapter, 0x05, &custom132)
            .unwrap();
        let mut shutdown_reentered = false;
        let err = coord
            .restore_on_shutdown(
                Some(&mut adapter),
                || Some(0x05),
                0,
                || {
                    shutdown_reentered = true;
                    assert!(!coord.is_native_ec_table_applied());
                    assert_eq!(coord.owned_mode(), None);
                    false
                },
            )
            .unwrap_err();
        assert!(shutdown_reentered);
        assert!(err.contains("OEM Auto fan mode on shutdown"));

        // Failing table restore still invokes `restore_auto_mode` unlocked and returns table error.
        struct FailingRestoreAdapter {
            owned: bool,
        }
        impl FanHardwareAdapter for FailingRestoreAdapter {
            fn family(&self) -> FanFamilyId {
                FanFamilyId::Neo16S
            }
            fn has_owned_table(&self) -> bool {
                self.owned
            }
            fn requires_resume_ownership_proof(&self) -> bool {
                false
            }
            fn try_read_live_factory_table(
                &mut self,
                _wmi_mode: u8,
                _variant_bit: i32,
            ) -> Result<FactoryFanTable, String> {
                Err("unused".into())
            }
            fn try_verify_factory_table(
                &mut self,
                _wmi_mode: u8,
                _variant_bit: i32,
            ) -> Result<(), String> {
                Ok(())
            }
            fn try_apply_table(&mut self, _wmi_mode: u8, _table132: &[u8]) -> Result<(), String> {
                self.owned = true;
                Ok(())
            }
            fn try_restore_factory_table(
                &mut self,
                _wmi_mode: u8,
                _variant_bit: i32,
            ) -> Result<(), String> {
                Err("restore table boom".into())
            }
            fn try_encode_firmware_profile(
                &self,
                _profile: &FanCurveProfile,
                _factory: &FactoryFanTable,
            ) -> Result<Vec<u8>, String> {
                Err("unused".into())
            }
            fn verify_owned_table_after_resume(
                &mut self,
                _wmi_mode: u8,
                _variant_bit: i32,
                _expected_owned_table132: &[u8],
            ) -> bool {
                false
            }
        }
        let mut failing = FailingRestoreAdapter { owned: false };
        coord
            .try_apply_native_table(&mut failing, 0x05, &custom132)
            .unwrap();
        let mut auto_called = false;
        let resume_err = coord
            .reconcile_after_resume(Some(&mut failing), Some(0x05), 0, || {
                auto_called = true;
                assert!(coord.is_native_ec_table_applied());
                assert_eq!(coord.owned_mode(), Some(0x05));
                false
            })
            .unwrap_err();
        assert!(auto_called);
        assert_eq!(resume_err, "restore table boom");
    }

    #[test]
    fn native_table_software_adapters_compile_uniform_rpm_preserving_terminal_stage() {
        let stages = (0..12)
            .map(|i| crate::fans::types::FactoryFanStage {
                index: i,
                transition_counter_raw: 1,
                cpu_rise_c: if i == 11 { 127 } else { 40 + (i as i32) * 5 },
                cpu_fall_c: if i == 11 { 90 } else { 35 + (i as i32) * 5 },
                gpu_rise_c: if i == 11 { 127 } else { 40 + (i as i32) * 5 },
                gpu_fall_c: if i == 11 { 90 } else { 35 + (i as i32) * 5 },
                cpu_target_rpm: if i == 11 { 5000 } else { (i as i32) * 400 },
                gpu_target_rpm: if i == 11 { 5200 } else { (i as i32) * 420 },
                filter_flag_raw: 1,
                raw_hex: String::new(),
            })
            .collect();
        let factory = FactoryFanTable {
            mode_name: "Performance",
            wmi_mode: 0x05,
            variant_bit: 0,
            ec_mode_code: 0x01,
            ec_image_offset: 0,
            stages,
            layout: crate::fans::types::NativeFanTableLayout::neo16s(),
        };

        let uniform = uniform_software_native_stages(
            &factory,
            3200,
            3400,
            11,
            factory.max_cpu_rpm(),
            factory.max_gpu_rpm(),
        );
        assert_eq!(uniform.len(), 12);
        for st in &uniform[..11] {
            assert_eq!(st.cpu_target_rpm, 3200);
            assert_eq!(st.gpu_target_rpm, 3400);
        }
        assert_eq!(uniform[11].cpu_target_rpm, 5000);
        assert_eq!(uniform[11].gpu_target_rpm, 5200);

        let mut discovery = DiscoveryFanAdapter::new();
        let disc_table = discovery
            .try_apply_software_rpm_targets(0x05, 3200, 3400, 5, false, &factory)
            .expect("discovery software compile")
            .expect("discovery returns table");
        assert_eq!(disc_table.len(), 120);

        // Discovery Quiet factory table has lower max RPMs, but Software targets allow 5900/6100.
        let disc_quiet =
            crate::fans::references::DiscoveryFanReference::get_factory_table(0x00, 0)
                .expect("discovery quiet table");
        assert!(disc_quiet.max_cpu_rpm() < DiscoveryFanReference::MAX_CPU_RPM);
        let disc_maxed = discovery
            .try_apply_software_rpm_targets(0x00, 7000, 7000, 0, false, &disc_quiet)
            .expect("discovery maxed software compile")
            .expect("discovery maxed returns table");
        assert_eq!(
            u16::from_be_bytes([disc_maxed[6], disc_maxed[7]]) as i32,
            DiscoveryFanReference::MAX_CPU_RPM
        );
        assert_eq!(
            u16::from_be_bytes([disc_maxed[8], disc_maxed[9]]) as i32,
            DiscoveryFanReference::MAX_GPU_RPM
        );

        let mut zpc = ZpcFanAdapter::new();
        let zpc_ref = crate::fans::references::ZpcFanReference::get_factory_table(1, 0)
            .expect("zpc factory table");
        let zpc_factory = zpc_ref.to_factory_fan_table(0x05, 0, 1);
        let zpc_table = zpc
            .try_apply_software_rpm_targets(0x05, 3200, 3400, 5, false, &zpc_factory)
            .expect("zpc software compile")
            .expect("zpc returns table");
        assert_eq!(zpc_table.len(), 132);
    }

    #[test]
    fn compal_rom_curve_evaluates_as_firmware_like_10_percent_stages() {
        let rom = CompalFanCurve::for_unidentified_neo(0x01).expect("PHN16-72 Balanced ROM");
        assert!(rom.max_rpm(false) >= 5000);
        assert!(!rom.temperatures(false).is_empty());
        assert_eq!(rom.temperatures(false).len(), rom.targets(false).len());

        let mut profile = FanCurveProfile::generic_default();
        profile.hysteresis_celsius = 3;
        profile.rom_curve = Some(rom.clone());
        profile.software_cooling_points = vec![
            SoftwareCoolingPoint {
                cpu_temp_c: 42,
                gpu_temp_c: 55,
                cooling_percent: 0,
                gpu_cooling_percent: Some(0),
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            },
            SoftwareCoolingPoint {
                cpu_temp_c: 60,
                gpu_temp_c: 65,
                cooling_percent: 10,
                gpu_cooling_percent: Some(20),
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            },
            SoftwareCoolingPoint {
                cpu_temp_c: 75,
                gpu_temp_c: 75,
                cooling_percent: 30,
                gpu_cooling_percent: Some(30),
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            },
        ];

        let mut follower = FanCurveFollower::new();
        // Below first point -> stage 0, 0% headroom (ROM floor).
        assert_eq!(
            follower.evaluate_profile(
                35,
                40,
                &profile,
                None,
                false,
                SoftwareGpuThermalPolicy::UseMeasuredTemperature,
            ),
            (0, 0, 0)
        );
        // At 59°C (just below 60°C stage) -> NO linear ramp; stays cleanly at 0% headroom!
        assert_eq!(
            follower.evaluate_profile(
                59,
                50,
                &profile,
                None,
                false,
                SoftwareGpuThermalPolicy::UseMeasuredTemperature,
            ),
            (0, 0, 1)
        );
        // Crossing 60°C steps cleanly into stage 2 (10% CPU, 20% GPU — whole tens).
        let (cpu_60, gpu_60, stage_60) = follower.evaluate_profile(
            60,
            50,
            &profile,
            None,
            false,
            SoftwareGpuThermalPolicy::UseMeasuredTemperature,
        );
        assert_eq!(stage_60, 2);
        assert_eq!(cpu_60, 10);
        assert_eq!(gpu_60 % 10, 0);
        assert!(gpu_60 >= 10);
        // Cooling to 58°C stays in stage 2 due to 3°C hysteresis (firmware-like hysteresis).
        let (cpu_58, _, stage_58) = follower.evaluate_profile(
            58,
            50,
            &profile,
            None,
            false,
            SoftwareGpuThermalPolicy::UseMeasuredTemperature,
        );
        assert_eq!(stage_58, 2);
        assert_eq!(cpu_58, 10);
        // Cooling to 57°C (60 - 3) drops back to stage 1 (0% headroom).
        assert_eq!(
            follower.evaluate_profile(
                57,
                50,
                &profile,
                None,
                false,
                SoftwareGpuThermalPolicy::UseMeasuredTemperature,
            ),
            (0, 0, 1)
        );
    }
}
