//! Concrete `preysense_core::display::DisplayOsAdapter` backed by Windows CCD
//! (`QueryDisplayConfig`, `DisplayConfigGetDeviceInfo`) and GDI (`EnumDisplayDevicesW`,
//! `EnumDisplaySettingsExW`, `ChangeDisplaySettingsExW`).

use preysense_core::display::{
    DisplayDeviceInfo, DisplayManager, DisplayMode, DisplayOsAdapter, DisplayTarget,
    DisplayWriteBlock, PanelRoute, adapter_key, extract_monitor_enum_instance,
};
use preysense_platform::windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    CDS_TYPE, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICEW,
    DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS,
    ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW, EnumDisplaySettingsExW,
};
use preysense_platform::windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use preysense_platform::windows_core::{HSTRING, PCWSTR};

/// Transient display mode change flags matching `PreySense.Core/Display/DisplayManager.cs:188`.
const DISPLAY_CHANGE_FLAGS: CDS_TYPE = CDS_TYPE(0);

fn utf16_z_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn devmode_to_model(dm: &DEVMODEW) -> DisplayMode {
    // SAFETY: `Anonymous1.Anonymous2` is the standard display variant for display `DEVMODEW`.
    let (orientation, fixed_output) = unsafe {
        let a2 = dm.Anonymous1.Anonymous2;
        (a2.dmDisplayOrientation.0, a2.dmDisplayFixedOutput)
    };
    // SAFETY: `Anonymous2.dmDisplayFlags` is the display flags field for display `DEVMODEW`.
    let flags = unsafe { dm.Anonymous2.dmDisplayFlags };
    DisplayMode {
        width: dm.dmPelsWidth,
        height: dm.dmPelsHeight,
        bits_per_pel: dm.dmBitsPerPel,
        display_orientation: orientation,
        display_fixed_output: fixed_output.0,
        display_flags: flags,
        display_frequency: dm.dmDisplayFrequency,
    }
}

/// Real Windows CCD/GDI display OS adapter.
#[derive(Debug, Default)]
pub struct Win32DisplayOsAdapter;

impl DisplayOsAdapter for Win32DisplayOsAdapter {
    fn read_panel_routes(&self, include_inactive: bool) -> Vec<PanelRoute> {
        let flags = if include_inactive {
            QDC_ALL_PATHS
        } else {
            QDC_ONLY_ACTIVE_PATHS
        };
        let mut path_count: u32 = 0;
        let mut mode_count: u32 = 0;
        // SAFETY: Valid mutable count out-pointers passed to `GetDisplayConfigBufferSizes`.
        if unsafe { GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) }.is_err()
            || path_count == 0
        {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: Buffers match `path_count`/`mode_count` returned immediately above.
        if unsafe {
            QueryDisplayConfig(
                flags,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        }
        .is_err()
        {
            return Vec::new();
        }
        paths.truncate(path_count as usize);

        let mut routes = Vec::with_capacity(paths.len());
        for p in paths {
            let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: p.sourceInfo.adapterId,
                    id: p.sourceInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: Header type, size, adapterId, and id match `DISPLAYCONFIG_SOURCE_DEVICE_NAME`.
            let source = if unsafe { DisplayConfigGetDeviceInfo(&mut src_name.header) } == 0 {
                let s = utf16_z_to_string(&src_name.viewGdiDeviceName);
                (!s.is_empty()).then_some(s)
            } else {
                None
            };

            let mut tgt_name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: p.targetInfo.adapterId,
                    id: p.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: Header type, size, adapterId, and id match `DISPLAYCONFIG_TARGET_DEVICE_NAME`.
            let (device_path, friendly_name, base_technology) =
                if unsafe { DisplayConfigGetDeviceInfo(&mut tgt_name.header) } == 0 {
                    let dp = utf16_z_to_string(&tgt_name.monitorDevicePath);
                    let fnm = utf16_z_to_string(&tgt_name.monitorFriendlyDeviceName);
                    (
                        (!dp.is_empty()).then_some(dp),
                        (!fnm.is_empty()).then_some(fnm),
                        tgt_name.outputTechnology.0 as u32,
                    )
                } else {
                    (None, None, p.targetInfo.outputTechnology.0 as u32)
                };

            routes.push(PanelRoute {
                source,
                technology: p.targetInfo.outputTechnology.0 as u32,
                base_technology,
                device_path,
                friendly_name,
                source_adapter: adapter_key(
                    p.sourceInfo.adapterId.HighPart,
                    p.sourceInfo.adapterId.LowPart,
                ),
                source_id: p.sourceInfo.id,
                target_adapter: adapter_key(
                    p.targetInfo.adapterId.HighPart,
                    p.targetInfo.adapterId.LowPart,
                ),
                target_id: p.targetInfo.id,
                target_available: p.targetInfo.targetAvailable.as_bool(),
            });
        }
        routes
    }

    fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
        let mut out = Vec::new();
        for idx in 0..64u32 {
            let mut dd = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: `dd.cb` is initialized to the exact struct size.
            if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), idx, &mut dd, 0) }.as_bool() {
                break;
            }
            out.push(DisplayDeviceInfo {
                device_name: utf16_z_to_string(&dd.DeviceName),
                device_string: utf16_z_to_string(&dd.DeviceString),
                state_flags: dd.StateFlags.0,
                device_id: utf16_z_to_string(&dd.DeviceID),
                device_key: utf16_z_to_string(&dd.DeviceKey),
            });
        }
        out
    }

    fn enum_monitor_interfaces(&self, adapter_device_name: &str) -> Vec<DisplayDeviceInfo> {
        let adapter_w = HSTRING::from(adapter_device_name);
        let mut out = Vec::new();
        for idx in 0..16u32 {
            let mut dd = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: `dd.cb` is initialized; `EDD_GET_DEVICE_INTERFACE_NAME` (`1`) requests interface path.
            if !unsafe { EnumDisplayDevicesW(&adapter_w, idx, &mut dd, 1) }.as_bool() {
                break;
            }
            out.push(DisplayDeviceInfo {
                device_name: utf16_z_to_string(&dd.DeviceName),
                device_string: utf16_z_to_string(&dd.DeviceString),
                state_flags: dd.StateFlags.0,
                device_id: utf16_z_to_string(&dd.DeviceID),
                device_key: utf16_z_to_string(&dd.DeviceKey),
            });
        }
        out
    }

    fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode> {
        let name_w = HSTRING::from(device_name);
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: `dm.dmSize` is initialized and `name_w` is null-terminated UTF-16.
        if unsafe {
            EnumDisplaySettingsExW(
                &name_w,
                ENUM_CURRENT_SETTINGS,
                &mut dm,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            )
        }
        .as_bool()
        {
            Some(devmode_to_model(&dm))
        } else {
            None
        }
    }

    fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode> {
        let name_w = HSTRING::from(device_name);
        let mut out = Vec::new();
        for idx in 0..4096u32 {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            // SAFETY: `dm.dmSize` is initialized; enumerates modes until returning false.
            if !unsafe {
                EnumDisplaySettingsExW(
                    &name_w,
                    ENUM_DISPLAY_SETTINGS_MODE(idx),
                    &mut dm,
                    ENUM_DISPLAY_SETTINGS_FLAGS(0),
                )
            }
            .as_bool()
            {
                break;
            }
            out.push(devmode_to_model(&dm));
        }
        out
    }

    fn change_display_frequency(
        &mut self,
        device_name: &str,
        mode: &DisplayMode,
        hz: u32,
    ) -> Result<(), i32> {
        let name_w = HSTRING::from(device_name);
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: Read live current `DEVMODEW` before overriding only `dmDisplayFrequency`.
        if !unsafe {
            EnumDisplaySettingsExW(
                &name_w,
                ENUM_CURRENT_SETTINGS,
                &mut dm,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            )
        }
        .as_bool()
        {
            return Err(-1);
        }
        let current = devmode_to_model(&dm);
        if !preysense_core::display::is_same_display_mode(&current, mode) {
            return Err(-2);
        }
        dm.dmFields = DM_DISPLAYFREQUENCY;
        dm.dmDisplayFrequency = hz;
        // SAFETY: `name_w` and `dm` are valid; `CDS_TYPE(0)` applies a transient change matching
        // `DisplayManager.cs:188` without persisting it to the registry.
        let result = unsafe {
            ChangeDisplaySettingsExW(&name_w, Some(&dm), None, DISPLAY_CHANGE_FLAGS, None)
        };
        if result == DISP_CHANGE_SUCCESSFUL {
            Ok(())
        } else {
            Err(result.0)
        }
    }

    fn read_monitor_edid(&self, device_path: &str) -> Option<Vec<u8>> {
        let instance = extract_monitor_enum_instance(device_path)?;
        let subkey = HSTRING::from(format!(
            r"SYSTEM\CurrentControlSet\Enum\{instance}\Device Parameters"
        ));
        let mut hkey = HKEY::default();
        // SAFETY: Read-only registry lookup for monitor EDID bytes.
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &subkey, Some(0), KEY_READ, &mut hkey) }
            .is_err()
        {
            return None;
        }
        struct HkeyGuard(HKEY);
        impl Drop for HkeyGuard {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    // SAFETY: `self.0` was opened via `RegOpenKeyExW` and is closed once.
                    let _ = unsafe { RegCloseKey(self.0) };
                }
            }
        }
        let _guard = HkeyGuard(hkey);

        let value_name = HSTRING::from("EDID");
        let mut ty = REG_VALUE_TYPE::default();
        let mut byte_len: u32 = 0;
        // SAFETY: Probes required EDID byte length with null output buffer.
        if unsafe {
            RegQueryValueExW(
                hkey,
                &value_name,
                None,
                Some(&mut ty),
                None,
                Some(&mut byte_len),
            )
        }
        .is_err()
            || !(128..=4096).contains(&byte_len)
        {
            return None;
        }
        let mut buf = vec![0u8; byte_len as usize];
        // SAFETY: `buf` provides `byte_len` writable bytes for the EDID blob.
        if unsafe {
            RegQueryValueExW(
                hkey,
                &value_name,
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr()),
                Some(&mut byte_len),
            )
        }
        .is_err()
            || !(128..=buf.len()).contains(&(byte_len as usize))
        {
            return None;
        }
        buf.truncate(byte_len as usize);
        Some(buf)
    }

    fn read_active_internal_monitor_instances(&self) -> Vec<String> {
        self.read_panel_routes(false)
            .into_iter()
            .filter(|r| r.is_embedded_route())
            .filter_map(|r| r.device_path)
            .collect()
    }
}

/// Selection id for the verified built-in panel, as accepted by `apply_display_refresh`.
pub const INTERNAL_DISPLAY_ID: &str = "internal";

/// Passive snapshot of the verified built-in panel and every active display target.
///
/// `adapter_name`, `refresh_rates_hz`, and `current_refresh_hz` describe only the
/// verified built-in panel and stay empty when that panel cannot be verified.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveDisplaySummary {
    pub adapter_name: Option<String>,
    pub refresh_rates_hz: Vec<u32>,
    pub current_refresh_hz: Option<u32>,
    /// Every active CCD display target from `DisplayManager::read_display_targets`.
    pub targets: Vec<DisplayTarget>,
}

impl ActiveDisplaySummary {
    pub fn from_targets(targets: Vec<DisplayTarget>) -> Self {
        let mut summary = Self {
            targets,
            ..Self::default()
        };
        if let Some(panel) = summary.verified_internal_target() {
            let adapter_name = panel.gpu_name.clone();
            let refresh_rates_hz = panel.compatible_rates.clone();
            let current_refresh_hz = Some(panel.current_rate);
            summary.adapter_name = adapter_name;
            summary.refresh_rates_hz = refresh_rates_hz;
            summary.current_refresh_hz = current_refresh_hz;
        }
        summary
    }

    /// The single built-in panel when its identity, route, and mode are verified.
    pub fn verified_internal_target(&self) -> Option<&DisplayTarget> {
        self.target(INTERNAL_DISPLAY_ID)
            .filter(|t| manual_write_block(t) == DisplayWriteBlock::None)
    }

    /// Stable id for `targets[index]`: `"internal"` for the unique built-in panel,
    /// otherwise the monitor device path. `None` when the target has no unique identity.
    pub fn display_id(&self, index: usize) -> Option<&str> {
        display_id_at(&self.targets, index)
    }

    /// Looks up the target uniquely identified by `display_id`.
    pub fn target(&self, display_id: &str) -> Option<&DisplayTarget> {
        find_display_target(&self.targets, display_id).map(|i| &self.targets[i])
    }

    /// Resolves the Dashboard selection: the preferred target when still present,
    /// then the built-in panel, then the primary or first identified active display.
    /// Returns the index into `targets` and its canonical id.
    pub fn resolve_selection(&self, preferred_id: &str) -> Option<(usize, &str)> {
        let index = find_display_target(&self.targets, preferred_id)
            .or_else(|| find_display_target(&self.targets, INTERNAL_DISPLAY_ID))
            .or_else(|| {
                (0..self.targets.len())
                    .find(|&i| self.targets[i].is_primary && self.display_id(i).is_some())
            })
            .or_else(|| (0..self.targets.len()).find(|&i| self.display_id(i).is_some()))?;
        Some((index, self.display_id(index)?))
    }
}

fn display_id_at(targets: &[DisplayTarget], index: usize) -> Option<&str> {
    let target = targets.get(index)?;
    let binding = target.binding.as_ref()?;
    let path = binding.monitor_path.as_str();
    if path.trim().is_empty() || path.eq_ignore_ascii_case(INTERNAL_DISPLAY_ID) {
        return None;
    }
    // `apply_display_refresh` matches either field, so the id must name one target only.
    let collides = targets.iter().enumerate().any(|(i, other)| {
        i != index
            && other.binding.as_ref().is_some_and(|b| {
                b.monitor_path.eq_ignore_ascii_case(path)
                    || b.source_name.eq_ignore_ascii_case(path)
            })
    });
    if collides {
        return None;
    }
    if target.is_internal {
        let internals = targets.iter().filter(|t| t.is_internal).count();
        return (internals == 1).then_some(INTERNAL_DISPLAY_ID);
    }
    Some(path)
}

fn find_display_target(targets: &[DisplayTarget], display_id: &str) -> Option<usize> {
    (0..targets.len())
        .find(|&i| display_id_at(targets, i).is_some_and(|id| id.eq_ignore_ascii_case(display_id)))
}

/// Effective write block for a manual refresh-rate change on `target`.
pub fn manual_write_block(target: &DisplayTarget) -> DisplayWriteBlock {
    if target.write_block != DisplayWriteBlock::None {
        target.write_block
    } else if target.binding.is_none() {
        DisplayWriteBlock::IdentityUnavailable
    } else if target.current_rate <= 1 || !target.compatible_rates.contains(&target.current_rate) {
        DisplayWriteBlock::ModeUnavailable
    } else {
        DisplayWriteBlock::None
    }
}

/// Reads the verified built-in panel and all active display targets through CCD
/// (zero dGPU wakeup).
pub fn read_active_display_summary() -> ActiveDisplaySummary {
    read_display_summary_with(&mut DisplayManager::new(Win32DisplayOsAdapter))
}

/// Builds an [`ActiveDisplaySummary`] from an existing display manager.
pub fn read_display_summary_with<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
) -> ActiveDisplaySummary {
    ActiveDisplaySummary::from_targets(mgr.read_display_targets())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_utf16_null_terminated_arrays_cleanly() {
        let buf: [u16; 6] = [b'H' as u16, b'i' as u16, 0, b'X' as u16, 0, 0];
        assert_eq!(utf16_z_to_string(&buf), "Hi");
    }

    #[test]
    fn display_change_flags_match_csharp_transient_zero() {
        assert_eq!(DISPLAY_CHANGE_FLAGS.0, 0);
    }

    const EXT_SRC: &str = r"\\.\DISPLAY1";
    const INT_SRC: &str = r"\\.\DISPLAY2";
    const EXT_PATH: &str = r"\\?\DISPLAY#EXT#1#{g}";
    const INT_PATH: &str = r"\\?\DISPLAY#INT#2#{g}";

    struct FakeDisplayOs {
        routes: Vec<PanelRoute>,
        devices: Vec<DisplayDeviceInfo>,
        modes: Vec<(&'static str, DisplayMode, Vec<DisplayMode>)>,
    }

    impl DisplayOsAdapter for FakeDisplayOs {
        fn read_panel_routes(&self, _include_inactive: bool) -> Vec<PanelRoute> {
            self.routes.clone()
        }
        fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
            self.devices.clone()
        }
        fn enum_monitor_interfaces(&self, _: &str) -> Vec<DisplayDeviceInfo> {
            Vec::new()
        }
        fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode> {
            self.modes
                .iter()
                .find(|(s, _, _)| *s == device_name)
                .map(|(_, m, _)| *m)
        }
        fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode> {
            self.modes
                .iter()
                .find(|(s, _, _)| *s == device_name)
                .map(|(_, _, all)| all.clone())
                .unwrap_or_default()
        }
        fn change_display_frequency(
            &mut self,
            _: &str,
            _: &DisplayMode,
            _: u32,
        ) -> Result<(), i32> {
            panic!("display summary must not write");
        }
        fn read_monitor_edid(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
        fn read_active_internal_monitor_instances(&self) -> Vec<String> {
            Vec::new()
        }
    }

    fn mode(hz: u32) -> DisplayMode {
        DisplayMode {
            width: 2560,
            height: 1600,
            bits_per_pel: 32,
            display_frequency: hz,
            ..DisplayMode::default()
        }
    }

    fn route(source: &str, technology: u32, path: &str, id: u32) -> PanelRoute {
        PanelRoute {
            source: Some(source.into()),
            technology,
            base_technology: technology,
            device_path: Some(path.into()),
            friendly_name: None,
            source_adapter: u64::from(id),
            source_id: id,
            target_adapter: u64::from(id),
            target_id: id,
            target_available: true,
        }
    }

    fn device(source: &str, gpu: &str, flags: u32) -> DisplayDeviceInfo {
        DisplayDeviceInfo {
            device_name: source.into(),
            device_string: gpu.into(),
            state_flags: flags,
            ..DisplayDeviceInfo::default()
        }
    }

    fn external_primary_os() -> FakeDisplayOs {
        FakeDisplayOs {
            routes: vec![
                route(EXT_SRC, 5, EXT_PATH, 1),
                route(INT_SRC, 11, INT_PATH, 2),
            ],
            devices: vec![device(EXT_SRC, "dGPU", 5), device(INT_SRC, "iGPU", 1)],
            modes: vec![
                (EXT_SRC, mode(144), vec![mode(60), mode(144)]),
                (INT_SRC, mode(240), vec![mode(60), mode(240)]),
            ],
        }
    }

    #[test]
    fn summary_reports_internal_panel_when_external_display_is_primary() {
        let summary = read_display_summary_with(&mut DisplayManager::new(external_primary_os()));
        assert_eq!(summary.adapter_name.as_deref(), Some("iGPU"));
        assert_eq!(summary.current_refresh_hz, Some(240));
        assert_eq!(summary.refresh_rates_hz, vec![240, 60]);
        assert_eq!(summary.targets.len(), 2);
        assert!(summary.targets[0].is_primary && !summary.targets[0].is_internal);

        assert_eq!(
            summary.resolve_selection(INTERNAL_DISPLAY_ID),
            Some((1, INTERNAL_DISPLAY_ID))
        );
        assert_eq!(
            summary.resolve_selection(""),
            Some((1, INTERNAL_DISPLAY_ID))
        );
        assert_eq!(summary.resolve_selection(EXT_PATH), Some((0, EXT_PATH)));
        assert_eq!(summary.target(EXT_PATH).map(|t| t.current_rate), Some(144));
        assert!(summary.target("Panel").is_none());
    }

    #[test]
    fn summary_has_no_primary_fallback_without_verified_internal_panel() {
        let mut os = external_primary_os();
        os.routes.truncate(1);
        let summary = read_display_summary_with(&mut DisplayManager::new(os));
        assert_eq!(summary.adapter_name, None);
        assert_eq!(summary.current_refresh_hz, None);
        assert!(summary.refresh_rates_hz.is_empty());
        assert!(summary.verified_internal_target().is_none());
        assert_eq!(
            summary.resolve_selection(INTERNAL_DISPLAY_ID),
            Some((0, EXT_PATH))
        );

        let mut shared = external_primary_os();
        shared.routes[0] = route(INT_SRC, 5, EXT_PATH, 2);
        let summary = read_display_summary_with(&mut DisplayManager::new(shared));
        assert!(summary.refresh_rates_hz.is_empty());
        assert_eq!(summary.current_refresh_hz, None);
        let internal = summary.target(INTERNAL_DISPLAY_ID).unwrap();
        assert_eq!(
            manual_write_block(internal),
            DisplayWriteBlock::SharedSource
        );
    }
}
