//! Display topology routing, internal-panel EDID alias matching, exclusive
//! binding revalidation, refresh-rate control, and RGB keyboard mode labels.
//!
//! Safety invariants:
//! - Cloned/shared CCD sources are rejected before any refresh-rate write.
//! - When NVIDIA reports the laptop panel as external DisplayPort, alias matching
//!   requires a single distinct embedded CCD reference in `QDC_ALL_PATHS` and an
//!   exact 126-byte EDID base-block match, failing closed if any active route
//!   lacks a valid EDID.
//! - `DisplayRouteBinding` revalidates exact monitor path, adapter/source/target
//!   IDs, `target_available`, exclusivity, and mode geometry before writing.
//! - Auto refresh and DDS restoration target ONLY the verified
//!   built-in panel; external displays are manual refresh-rate only.
//! - Redundant refresh-rate writes are skipped when the target rate is active.
//!
//! Platform wiring hook for `preysense-platform`:
//! - `DisplayOsAdapter`: `QueryDisplayConfig` / `DisplayConfigGetDeviceInfo`,
//!   `EnumDisplayDevices`, `EnumDisplaySettings`, `ChangeDisplaySettingsEx`,
//!   `HKLM\SYSTEM\CurrentControlSet\Enum\<instance>\Device Parameters\EDID`,
//!   and `root\WMI:WmiMonitorConnectionParams`.

use std::collections::HashMap;

/// `DISPLAY_DEVICE.StateFlags` bit: attached to desktop.
pub const DISPLAY_DEVICE_ATTACHED_TO_DESKTOP: u32 = 0x0000_0001;
/// `DISPLAY_DEVICE.StateFlags` bit: primary desktop device.
pub const DISPLAY_DEVICE_PRIMARY_DEVICE: u32 = 0x0000_0004;
/// `DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY` value for external DisplayPort.
pub const EXTERNAL_DISPLAY_PORT: u32 = 10;
/// `DEVMODE.dmFields` bit for `dmDisplayFrequency`.
pub const DM_DISPLAY_FREQUENCY: u32 = 0x0040_0000;
/// Standard 8-byte EDID base-block header.
pub const EDID_HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
/// Base-block byte length compared for panel aliasing (excludes extension count and checksum).
pub const EDID_BASE_COMPARE_LEN: usize = 126;

/// Display names for Predator Sense keyboard RGB modes (`RgbProfile.UiModeNames`).
pub const RGB_UI_MODE_NAMES: [&str; 26] = [
    "Static (4-Zone Custom)",
    "Breathing",
    "Neon",
    "Wave",
    "Ripple",
    "Zoom",
    "Snake",
    "Disco",
    "Rainbow Cycle",
    "CPU Thermal Heatmap",
    "Battery Fuel Gauge",
    "Police Strobe",
    "Fire Ember",
    "Matrix Cascade",
    "Cylon Scanner",
    "Aurora Drift",
    "Ocean Tide",
    "Heartbeat",
    "Lightning Storm",
    "Starlight",
    "Ice Crystal",
    "Neon Pulse",
    "Plasma Orb",
    "Glitch Storm",
    "BioHazard",
    "Solar Flare",
];

/// True when the CCD output technology represents an embedded laptop panel
/// (`INTERNAL`, `LVDS`, `DISPLAYPORT_EMBEDDED`, or `UDI_EMBEDDED`).
pub const fn is_embedded_technology(technology: u32) -> bool {
    matches!(technology, 0x8000_0000 | 6 | 11 | 13)
}

/// Reason a display target cannot currently be written safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayWriteBlock {
    None,
    IdentityUnavailable,
    SharedSource,
    ModeUnavailable,
}

/// Caller intent for a refresh-rate change.
/// Auto refresh and DDS restoration strictly target only the verified built-in panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayWritePurpose {
    Manual,
    AutoPowerSource,
    DdsRestoration,
}

/// Snapshot of a Windows `DISPLAY_DEVICE` record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DisplayDeviceInfo {
    pub device_name: String,
    pub device_string: String,
    pub state_flags: u32,
    pub device_id: String,
    pub device_key: String,
}

/// Snapshot of a Windows `DEVMODE` display mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub bits_per_pel: u32,
    pub display_orientation: u32,
    pub display_fixed_output: u32,
    pub display_flags: u32,
    pub display_frequency: u32,
}

/// Checks whether two display modes share identical geometry, color depth, orientation,
/// scaling, and flags (ignoring refresh rate).
pub const fn is_same_display_mode(current: &DisplayMode, candidate: &DisplayMode) -> bool {
    candidate.width == current.width
        && candidate.height == current.height
        && candidate.bits_per_pel == current.bits_per_pel
        && candidate.display_orientation == current.display_orientation
        && candidate.display_fixed_output == current.display_fixed_output
        && candidate.display_flags == current.display_flags
}

/// Snapshot of one CCD `QueryDisplayConfig` path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PanelRoute {
    pub source: Option<String>,
    pub technology: u32,
    pub base_technology: u32,
    pub device_path: Option<String>,
    pub friendly_name: Option<String>,
    pub source_adapter: u64,
    pub source_id: u32,
    pub target_adapter: u64,
    pub target_id: u32,
    pub target_available: bool,
}

impl PanelRoute {
    /// True when the target technology or DP base technology identifies an embedded panel.
    pub const fn is_embedded_route(&self) -> bool {
        is_embedded_technology(self.technology)
            || (self.technology == EXTERNAL_DISPLAY_PORT
                && is_embedded_technology(self.base_technology))
    }
}

/// Revalidatable CCD route binding for one target display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayRouteBinding {
    pub monitor_path: String,
    pub source_adapter: u64,
    pub source_id: u32,
    pub source_name: String,
    pub target_adapter: u64,
    pub target_id: u32,
    pub mode: Option<DisplayMode>,
}

/// Enumerated display target exposed to UI and refresh-rate orchestration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayTarget {
    pub binding: Option<DisplayRouteBinding>,
    pub name: Option<String>,
    pub is_internal: bool,
    pub gpu_name: Option<String>,
    pub is_primary: bool,
    pub current_rate: u32,
    pub compatible_rates: Vec<u32>,
    pub write_block: DisplayWriteBlock,
}

/// Summary returned by `read_internal_panel`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InternalPanelInfo {
    pub panel_id: Option<String>,
    pub current_rate: u32,
    pub supported_rates: Vec<u32>,
}

/// Abstract OS display adapter seam for deterministic unit testing.
pub trait DisplayOsAdapter: Send {
    fn read_panel_routes(&self, include_inactive: bool) -> Vec<PanelRoute>;
    fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo>;
    fn enum_monitor_interfaces(&self, adapter_device_name: &str) -> Vec<DisplayDeviceInfo>;
    fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode>;
    fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode>;
    fn change_display_frequency(
        &mut self,
        device_name: &str,
        mode: &DisplayMode,
        hz: u32,
    ) -> Result<(), i32>;
    fn read_monitor_edid(&self, device_path: &str) -> Option<Vec<u8>>;
    fn read_active_internal_monitor_instances(&self) -> Vec<String>;
}

// ---------------------------------------------------------------------------
// Pure routing, EDID, and binding helpers
// ---------------------------------------------------------------------------

/// Packs a Windows `LUID` into a single `u64` adapter key.
pub const fn adapter_key(high_part: i32, low_part: u32) -> u64 {
    ((high_part as u32 as u64) << 32) | (low_part as u64)
}

/// Validates an EDID blob and returns the first 126 bytes of the base block.
/// Bytes 126..128 (extension count and checksum) are excluded because MUX routes
/// can expose different extension blocks for the same physical panel.
pub fn edid_base_fingerprint(edid: &[u8]) -> Option<[u8; EDID_BASE_COMPARE_LEN]> {
    if edid.len() < 128 || edid[..8] != EDID_HEADER {
        return None;
    }
    let mut out = [0u8; EDID_BASE_COMPARE_LEN];
    out.copy_from_slice(&edid[..EDID_BASE_COMPARE_LEN]);
    Some(out)
}

/// Returns the uppercase hex encoding of the first 126 base-block EDID bytes.
pub fn edid_base_fingerprint_hex(edid: &[u8]) -> Option<String> {
    let bytes = edid_base_fingerprint(edid)?;
    let mut hex = String::with_capacity(EDID_BASE_COMPARE_LEN * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02X}");
    }
    Some(hex)
}

/// Extracts `DISPLAY\<hardware>\<instance>` from a `\\?\DISPLAY#...#{guid}` path.
pub fn extract_monitor_enum_instance(device_path: &str) -> Option<String> {
    let prefix = r"\\?\DISPLAY#";
    if device_path
        .get(..prefix.len())
        .is_none_or(|p| !p.eq_ignore_ascii_case(prefix))
    {
        return None;
    }
    let class_sep = device_path.rfind("#{")?;
    if class_sep <= 4 {
        return None;
    }
    Some(device_path[4..class_sep].replace('#', r"\"))
}

/// Checks whether a WMI `InstanceName` matches a display monitor interface name.
pub fn is_same_monitor(instance: &str, interface_name: &str) -> bool {
    const PREFIX: &str = r"\\?\";
    if interface_name.is_empty() || !interface_name.starts_with(PREFIX) {
        return false;
    }
    let Some(class_sep) = interface_name.rfind("#{") else {
        return false;
    };
    let Some(instance_suffix) = instance.rfind('_') else {
        return false;
    };
    if class_sep <= PREFIX.len() {
        return false;
    }
    let device_instance = interface_name[PREFIX.len()..class_sep].replace('#', r"\");
    instance[..instance_suffix].eq_ignore_ascii_case(&device_instance)
}

/// Extracts the EDID vendor/product ID segment from a WMI monitor instance name.
pub fn read_panel_id(instance: &str) -> Option<String> {
    let parts: Vec<&str> = instance.split('\\').collect();
    if parts.len() == 3 && parts[0].eq_ignore_ascii_case("DISPLAY") && !parts[1].is_empty() {
        Some(parts[1].to_string())
    } else {
        None
    }
}

/// Selects the unique, non-cloned internal-panel GDI source name from active routes.
/// Updates `known_panel_path` when a single embedded panel route with a device path is seen.
pub fn select_internal_source(
    routes: &[PanelRoute],
    known_panel_path: &mut Option<String>,
) -> Option<String> {
    let embedded: Vec<&PanelRoute> = routes.iter().filter(|r| r.is_embedded_route()).collect();
    if embedded.len() > 1 {
        return None;
    }
    if let [panel] = embedded.as_slice()
        && let Some(path) = panel
            .device_path
            .as_deref()
            .filter(|p| !p.trim().is_empty())
    {
        *known_panel_path = Some(path.to_string());
    }

    let known = known_panel_path.as_deref();
    let candidates: Vec<&PanelRoute> = if !embedded.is_empty() {
        embedded
    } else {
        routes
            .iter()
            .filter(|r| {
                r.technology == EXTERNAL_DISPLAY_PORT
                    && known.is_some_and(|k| {
                        r.device_path
                            .as_deref()
                            .is_some_and(|p| p.eq_ignore_ascii_case(k))
                    })
            })
            .collect()
    };

    let [candidate] = candidates.as_slice() else {
        return None;
    };
    let source = candidate
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())?;

    // A cloned source also drives another target; changing it would affect both panels.
    let same_source_count = routes
        .iter()
        .filter(|r| {
            r.source
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(source))
        })
        .count();
    if same_source_count == 1 {
        Some(source.to_string())
    } else {
        None
    }
}

/// Resolves an internal-panel alias when NVIDIA reports the laptop panel as external
/// DisplayPort (even in base technology). Requires:
/// - exactly one distinct embedded reference path across `all` (including inactive paths),
/// - a valid 126-byte base-block EDID for that reference AND every active route,
/// - exactly one matching active route, reported as `EXTERNAL_DISPLAY_PORT`,
/// - an exclusive (non-cloned) source on that active route.
pub fn select_internal_alias(
    active: &[PanelRoute],
    all: &[PanelRoute],
    read_edid: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let mut references: Vec<&str> = Vec::new();
    for route in all.iter().filter(|r| r.is_embedded_route()) {
        if let Some(path) = route
            .device_path
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            && !references
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(path))
        {
            references.push(path);
        }
    }

    let [reference] = references.as_slice() else {
        return None;
    };
    let embedded_edid = read_edid(reference)?;

    let mut candidate: Option<&PanelRoute> = None;
    for route in active {
        let path = route
            .device_path
            .as_deref()
            .filter(|p| !p.trim().is_empty())?;
        // Fail closed if any active route's EDID cannot be read.
        let edid = read_edid(path)?;
        if edid != embedded_edid {
            continue;
        }
        if candidate.is_some() || route.technology != EXTERNAL_DISPLAY_PORT {
            return None;
        }
        candidate = Some(route);
    }

    let source = candidate?.source.as_deref().filter(|s| !s.is_empty())?;
    let same_source_count = active
        .iter()
        .filter(|r| {
            r.source
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(source))
        })
        .count();
    if same_source_count == 1 {
        Some(source.to_string())
    } else {
        None
    }
}

/// True when more than one route shares the candidate's `(source_adapter, source_id)`
/// or GDI `source` name (case-insensitive).
pub fn has_shared_source(routes: &[PanelRoute], candidate: &PanelRoute) -> bool {
    routes
        .iter()
        .filter(|r| {
            (r.source_adapter == candidate.source_adapter && r.source_id == candidate.source_id)
                || match (&r.source, &candidate.source) {
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    (None, None) => true,
                    _ => false,
                }
        })
        .count()
        > 1
}

/// True iff `binding` uniquely matches one available, non-shared route with identical
/// monitor path, adapter/source/target IDs, and GDI source name.
pub fn is_exclusive_binding(routes: &[PanelRoute], binding: &DisplayRouteBinding) -> bool {
    if binding.monitor_path.trim().is_empty() {
        return false;
    }
    let matches: Vec<&PanelRoute> = routes
        .iter()
        .filter(|r| {
            r.device_path
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(&binding.monitor_path))
        })
        .collect();

    let [route] = matches.as_slice() else {
        return false;
    };
    route.target_available
        && route.source_adapter == binding.source_adapter
        && route.source_id == binding.source_id
        && route.target_adapter == binding.target_adapter
        && route.target_id == binding.target_id
        && route
            .source
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&binding.source_name))
        && !has_shared_source(routes, route)
}

// ---------------------------------------------------------------------------
// Stateful display manager
// ---------------------------------------------------------------------------

/// Coordinates CCD internal-panel resolution, GPU name caching, display target
/// enumeration, and revalidated refresh-rate writes over a `DisplayOsAdapter`.
pub struct DisplayManager<A: DisplayOsAdapter> {
    adapter: A,
    built_in_panel_path: Option<String>,
    cached_primary_gpu_name: Option<String>,
    has_cached_primary_gpu_name: bool,
    cached_panel_gpu_name: Option<String>,
    has_cached_panel_gpu_name: bool,
    topology_revision: u64,
}

impl<A: DisplayOsAdapter + std::fmt::Debug> std::fmt::Debug for DisplayManager<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayManager")
            .field("adapter", &self.adapter)
            .field("built_in_panel_path", &self.built_in_panel_path)
            .field("topology_revision", &self.topology_revision)
            .finish()
    }
}

impl<A: DisplayOsAdapter> DisplayManager<A> {
    pub fn new(adapter: A) -> Self {
        Self {
            adapter,
            built_in_panel_path: None,
            cached_primary_gpu_name: None,
            has_cached_primary_gpu_name: false,
            cached_panel_gpu_name: None,
            has_cached_panel_gpu_name: false,
            topology_revision: 0,
        }
    }

    pub fn adapter(&self) -> &A {
        &self.adapter
    }

    pub fn adapter_mut(&mut self) -> &mut A {
        &mut self.adapter
    }

    /// Drops cached adapter labels after display/MUX/resume topology changes.
    pub fn invalidate_primary_display_gpu_name_cache(&mut self) {
        self.cached_primary_gpu_name = None;
        self.has_cached_primary_gpu_name = false;
        self.cached_panel_gpu_name = None;
        self.has_cached_panel_gpu_name = false;
        self.topology_revision = self.topology_revision.wrapping_add(1);
    }

    pub fn try_get_cached_internal_display_gpu_name(&self) -> Option<&str> {
        self.cached_panel_gpu_name.as_deref()
    }

    pub fn get_primary_device_name(&self) -> Option<String> {
        self.adapter
            .enum_display_devices()
            .into_iter()
            .find(|d| (d.state_flags & DISPLAY_DEVICE_PRIMARY_DEVICE) != 0)
            .map(|d| d.device_name)
    }

    pub fn get_primary_display_gpu_name(&mut self) -> Option<String> {
        if self.has_cached_primary_gpu_name {
            return self.cached_primary_gpu_name.clone();
        }
        let name = self
            .adapter
            .enum_display_devices()
            .into_iter()
            .find(|d| (d.state_flags & 5) == 5)
            .and_then(|d| {
                let trimmed = d.device_string.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            });
        self.cached_primary_gpu_name = name.clone();
        self.has_cached_primary_gpu_name = true;
        name
    }

    pub fn get_internal_display_gpu_name(&mut self) -> Option<String> {
        if self.has_cached_panel_gpu_name {
            return self.cached_panel_gpu_name.clone();
        }
        let gpu = self
            .get_built_in_panel_device_name()
            .and_then(|source| {
                Self::read_display_source_from(&self.adapter.enum_display_devices(), &source).0
            });
        self.cached_panel_gpu_name = gpu.clone();
        self.has_cached_panel_gpu_name = true;
        gpu
    }

    /// Checks active desktop adapters without opening a vendor driver client.
    pub fn can_disable_nvidia_display_adapter(&self) -> bool {
        let mut primary_confirmed = false;
        for device in self.adapter.enum_display_devices() {
            if (device.state_flags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) == 0 {
                continue;
            }
            let id = device.device_id.to_ascii_uppercase();
            if !id.starts_with(r"PCI\VEN_") || id.starts_with(r"PCI\VEN_10DE") {
                return false;
            }
            primary_confirmed |= (device.state_flags & DISPLAY_DEVICE_PRIMARY_DEVICE) != 0;
        }
        primary_confirmed
    }

    /// Resolves the verified built-in laptop panel GDI source name.
    pub fn get_built_in_panel_device_name(&mut self) -> Option<String> {
        let active = self.adapter.read_panel_routes(false);
        self.resolve_built_in_panel_from_routes(&active)
    }

    pub fn get_supported_refresh_rates(&mut self) -> Vec<u32> {
        let Some(device) = self.get_built_in_panel_device_name() else {
            return Vec::new();
        };
        let Some(current) = self.adapter.current_display_mode(&device) else {
            return Vec::new();
        };
        self.supported_rates_for_mode(&device, &current)
    }

    pub fn get_current_refresh_rate(&mut self) -> u32 {
        let Some(device) = self.get_built_in_panel_device_name() else {
            return 0;
        };
        self.adapter
            .current_display_mode(&device)
            .map(|m| m.display_frequency)
            .unwrap_or(0)
    }

    /// Sets refresh rate on the verified built-in panel only.
    pub fn set_refresh_rate(&mut self, hz: u32) -> bool {
        let Some(device) = self.get_built_in_panel_device_name() else {
            return false;
        };
        self.try_set_refresh_rate_for_source(&device, hz, |mgr, src| {
            if mgr
                .get_built_in_panel_device_name()
                .is_some_and(|panel| panel.eq_ignore_ascii_case(src))
            {
                Ok(())
            } else {
                Err("target route is not the verified built-in panel".into())
            }
        })
        .is_ok()
    }

    /// Enumerates all active display targets with exclusivity and write-block metadata.
    pub fn read_display_targets(&mut self) -> Vec<DisplayTarget> {
        let routes = self.adapter.read_panel_routes(false);
        let devices = self.adapter.enum_display_devices();
        let internal_source = self.resolve_built_in_panel_from_routes(&routes);
        let mut source_modes: HashMap<String, (Option<DisplayMode>, Vec<u32>)> = HashMap::new();
        let mut targets = Vec::with_capacity(routes.len());

        for route in &routes {
            let source_opt = route.source.as_deref().filter(|s| !s.is_empty());
            let (gpu_name, is_primary) = source_opt
                .map(|src| Self::read_display_source_from(&devices, src))
                .unwrap_or((None, false));
            let internal_panel = route.is_embedded_route()
                || match (internal_source.as_deref(), source_opt) {
                    (Some(i), Some(s)) => i.eq_ignore_ascii_case(s),
                    _ => false,
                };

            let (mode_opt, rates) = if let Some(src) = source_opt {
                let key = src.to_ascii_uppercase();
                source_modes
                    .entry(key)
                    .or_insert_with(|| match self.try_read_source_mode(src) {
                        Some(mode) => {
                            let compatible = self.supported_rates_for_mode(src, &mode);
                            (Some(mode), compatible)
                        }
                        None => (None, Vec::new()),
                    })
                    .clone()
            } else {
                (None, Vec::new())
            };

            let binding = match (route.device_path.as_deref(), source_opt) {
                (Some(path), Some(src)) if !path.trim().is_empty() => Some(DisplayRouteBinding {
                    monitor_path: path.to_string(),
                    source_adapter: route.source_adapter,
                    source_id: route.source_id,
                    source_name: src.to_string(),
                    target_adapter: route.target_adapter,
                    target_id: route.target_id,
                    mode: mode_opt,
                }),
                _ => None,
            };

            let current_rate = mode_opt.map(|m| m.display_frequency).unwrap_or(0);
            let write_block = if has_shared_source(&routes, route) {
                DisplayWriteBlock::SharedSource
            } else if binding
                .as_ref()
                .is_none_or(|b| !is_exclusive_binding(&routes, b))
            {
                DisplayWriteBlock::IdentityUnavailable
            } else if current_rate < 2 || rates.is_empty() {
                DisplayWriteBlock::ModeUnavailable
            } else {
                DisplayWriteBlock::None
            };

            let name = route.friendly_name.as_deref().and_then(|raw| {
                let trimmed = raw.trim();
                if trimmed.is_empty()
                    || trimmed
                        .get(..11)
                        .is_some_and(|p| p.eq_ignore_ascii_case(r"\\.\DISPLAY"))
                {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            });

            targets.push(DisplayTarget {
                binding,
                name,
                is_internal: internal_panel,
                gpu_name,
                is_primary,
                current_rate,
                compatible_rates: rates,
                write_block,
            });
        }

        if internal_source.is_some()
            && let Some(gpu_name) = targets
                .iter()
                .find(|t| t.is_internal)
                .and_then(|t| t.gpu_name.as_deref())
                .filter(|s| !s.is_empty())
        {
            self.cached_panel_gpu_name = Some(gpu_name.to_string());
            self.has_cached_panel_gpu_name = true;
        }

        targets
    }

    /// Reads the live refresh rate only if `binding` remains exclusive and mode-compatible.
    pub fn read_bound_display_rate(&self, binding: &DisplayRouteBinding) -> u32 {
        let Some(expected) = binding.mode else {
            return 0;
        };
        let routes = self.adapter.read_panel_routes(false);
        if !is_exclusive_binding(&routes, binding) {
            return 0;
        }
        match self.try_read_source_mode(&binding.source_name) {
            Some(mode) if is_same_display_mode(&expected, &mode) => mode.display_frequency,
            _ => 0,
        }
    }

    /// Applies a manual refresh-rate change to a bound display after full exclusivity
    /// and mode revalidation.
    pub fn set_bound_display_rate(
        &mut self,
        binding: &DisplayRouteBinding,
        hz: u32,
        expected_current_rate: u32,
    ) -> bool {
        self.set_refresh_rate_for_purpose(
            binding,
            hz,
            expected_current_rate,
            DisplayWritePurpose::Manual,
        )
    }

    /// Applies a refresh-rate change enforcing display targeting policy:
    /// - `Manual`: any active internal or external display with a valid exclusive binding.
    /// - `AutoPowerSource` / `DdsRestoration`: verified built-in panel ONLY.
    pub fn set_refresh_rate_for_purpose(
        &mut self,
        binding: &DisplayRouteBinding,
        hz: u32,
        expected_current_rate: u32,
        purpose: DisplayWritePurpose,
    ) -> bool {
        self.try_set_refresh_rate_for_purpose(binding, hz, expected_current_rate, purpose)
            .is_ok()
    }

    /// Like [`Self::set_refresh_rate_for_purpose`], returning the specific reason on failure.
    pub fn try_set_refresh_rate_for_purpose(
        &mut self,
        binding: &DisplayRouteBinding,
        hz: u32,
        expected_current_rate: u32,
        purpose: DisplayWritePurpose,
    ) -> Result<(), String> {
        let Some(expected_mode) = binding.mode else {
            return Err("display mode metadata missing".into());
        };
        if expected_current_rate <= 1 {
            return Err("current refresh rate unavailable".into());
        }
        self.validate_binding_reason(binding, expected_mode, expected_current_rate, purpose)?;
        let source = binding.source_name.clone();
        self.try_set_refresh_rate_for_source(&source, hz, |mgr, src| {
            if !src.eq_ignore_ascii_case(&binding.source_name) {
                return Err("display source name changed during apply".into());
            }
            mgr.validate_binding_reason(binding, expected_mode, expected_current_rate, purpose)
        })
    }

    /// Queries WMI-backed internal panel ID, current refresh rate, and compatible rates.
    pub fn read_internal_panel(&self) -> InternalPanelInfo {
        if let Some(instance) = self
            .adapter
            .read_active_internal_monitor_instances()
            .into_iter()
            .next()
        {
            let panel_id = read_panel_id(&instance);
            let Some(device) = self.find_panel_device(&instance) else {
                return InternalPanelInfo {
                    panel_id,
                    current_rate: 0,
                    supported_rates: Vec::new(),
                };
            };
            let current_mode = self.adapter.current_display_mode(&device);
            let current_rate = current_mode
                .map(|m| m.display_frequency)
                .filter(|&hz| hz > 1)
                .unwrap_or(0);
            let supported_rates = current_mode
                .map(|m| self.supported_rates_for_mode(&device, &m))
                .unwrap_or_default();
            return InternalPanelInfo {
                panel_id,
                current_rate,
                supported_rates,
            };
        }
        InternalPanelInfo::default()
    }

    fn validate_binding_reason(
        &mut self,
        binding: &DisplayRouteBinding,
        expected_mode: DisplayMode,
        expected_current_rate: u32,
        purpose: DisplayWritePurpose,
    ) -> Result<(), String> {
        let Some(current) = self.try_read_source_mode(&binding.source_name) else {
            return Err("live display mode could not be read".into());
        };
        if current.display_frequency != expected_current_rate
            || !is_same_display_mode(&expected_mode, &current)
        {
            return Err(format!(
                "live display mode changed ({}x{}@{} Hz -> {}x{}@{} Hz)",
                expected_mode.width,
                expected_mode.height,
                expected_current_rate,
                current.width,
                current.height,
                current.display_frequency
            ));
        }
        let active = self.adapter.read_panel_routes(false);
        if !is_exclusive_binding(&active, binding) {
            return Err("display route binding is no longer exclusive".into());
        }
        if matches!(
            purpose,
            DisplayWritePurpose::AutoPowerSource | DisplayWritePurpose::DdsRestoration
        ) {
            // Auto refresh and DDS restoration strictly target only the built-in panel.
            let Some(internal_source) = self.resolve_built_in_panel_from_routes(&active) else {
                return Err("verified built-in panel route not found".into());
            };
            if !internal_source.eq_ignore_ascii_case(&binding.source_name) {
                return Err("target route is not the verified built-in panel".into());
            }
        }
        Ok(())
    }

    fn resolve_built_in_panel_from_routes(&mut self, active: &[PanelRoute]) -> Option<String> {
        let direct = select_internal_source(active, &mut self.built_in_panel_path);
        if direct.is_some()
            || active.iter().any(PanelRoute::is_embedded_route)
            || !active.iter().any(|r| r.technology == EXTERNAL_DISPLAY_PORT)
        {
            return direct;
        }
        let all = self.adapter.read_panel_routes(true);
        select_internal_alias(active, &all, |path| {
            self.adapter
                .read_monitor_edid(path)
                .and_then(|bytes| edid_base_fingerprint_hex(&bytes))
        })
    }

    fn read_display_source_from(devices: &[DisplayDeviceInfo], source: &str) -> (Option<String>, bool) {
        for device in devices {
            if device.device_name.eq_ignore_ascii_case(source) {
                let name = {
                    let trimmed = device.device_string.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                };
                return (
                    name,
                    (device.state_flags & DISPLAY_DEVICE_PRIMARY_DEVICE) != 0,
                );
            }
        }
        (None, false)
    }

    fn find_panel_device(&self, instance: &str) -> Option<String> {
        for adapter in self.adapter.enum_display_devices() {
            if (adapter.state_flags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) == 0 {
                continue;
            }
            for monitor in self.adapter.enum_monitor_interfaces(&adapter.device_name) {
                if is_same_monitor(instance, &monitor.device_id) {
                    return Some(adapter.device_name);
                }
            }
        }
        None
    }

    fn try_read_source_mode(&self, source: &str) -> Option<DisplayMode> {
        self.adapter
            .current_display_mode(source)
            .filter(|m| m.display_frequency > 1)
    }

    fn supported_rates_for_mode(&self, device: &str, current: &DisplayMode) -> Vec<u32> {
        let mut rates = Vec::new();
        if current.display_frequency > 1 {
            rates.push(current.display_frequency);
        }
        for candidate in self.adapter.enumerate_display_modes(device) {
            if is_same_display_mode(current, &candidate)
                && candidate.display_frequency > 1
                && !rates.contains(&candidate.display_frequency)
            {
                rates.push(candidate.display_frequency);
            }
        }
        rates.sort_unstable_by(|a, b| b.cmp(a));
        rates
    }

    fn try_set_refresh_rate_for_source(
        &mut self,
        device_name: &str,
        hz: u32,
        validate_source: impl FnOnce(&mut Self, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        if hz <= 1 {
            return Err(format!("invalid refresh rate {hz} Hz"));
        }
        let Some(current) = self.adapter.current_display_mode(device_name) else {
            return Err("live display mode could not be read".into());
        };
        // Skip redundant hardware writes when target refresh rate is already active.
        if current.display_frequency == hz {
            return Ok(());
        }
        let supported = self
            .adapter
            .enumerate_display_modes(device_name)
            .into_iter()
            .any(|candidate| {
                is_same_display_mode(&current, &candidate) && candidate.display_frequency == hz
            });
        if !supported {
            return Err(format!("{hz} Hz is not enumerated for the active mode"));
        }
        validate_source(self, device_name)?;
        self.adapter
            .change_display_frequency(device_name, &current, hz)
            .map_err(|code| format!("ChangeDisplaySettingsEx returned {code}"))
    }
}

/// Result of [`apply_display_refresh`]; `display_id` is the bound CCD source name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayRefreshOutcome {
    Applied { display_id: String, refresh_hz: u32 },
    NoOp { display_id: String, refresh_hz: u32 },
    Partial { display_id: String, refresh_hz: u32, message: String },
    Rejected(String),
    TemporarilyUnavailable(String),
    Failed(String),
}

/// Validates and writes one refresh rate with binding revalidation and readback.
/// `display_id` is `"internal"` (verified built-in panel) or a CCD source/monitor path.
pub fn apply_display_refresh<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
    display_id: &str,
    refresh_hz: u32,
    purpose: DisplayWritePurpose,
) -> DisplayRefreshOutcome {
    let targets = mgr.read_display_targets();
    apply_target_refresh(mgr, &targets, display_id, refresh_hz, purpose, None)
}

/// A preview and its rollback are bound to the same physical monitor. Refuse
/// stale selections if another application changed the rate in the meantime.
pub fn apply_manual_preview<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
    monitor_path: &str,
    refresh_hz: u32,
    expected_hz: u32,
) -> DisplayRefreshOutcome {
    let targets = mgr.read_display_targets();
    apply_target_refresh(mgr, &targets, monitor_path, refresh_hz, DisplayWritePurpose::Manual, Some(expected_hz))
}

pub fn apply_auto_refresh<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
    source: preysense_contracts::PowerSourceKind,
) -> DisplayRefreshOutcome {
    if source == preysense_contracts::PowerSourceKind::Unknown {
        return DisplayRefreshOutcome::Rejected("Power source is unknown.".into());
    }
    let targets = mgr.read_display_targets();
    match auto_refresh_target(&targets, source) {
        Ok(hz) => apply_target_refresh(mgr, &targets, "internal", hz, DisplayWritePurpose::AutoPowerSource, None),
        Err(reason) => DisplayRefreshOutcome::Rejected(reason),
    }
}

fn apply_target_refresh<A: DisplayOsAdapter>(
    mgr: &mut DisplayManager<A>,
    targets: &[DisplayTarget],
    display_id: &str,
    refresh_hz: u32,
    purpose: DisplayWritePurpose,
    expected_hz: Option<u32>,
) -> DisplayRefreshOutcome {
    use DisplayRefreshOutcome as O;
    let target = if expected_hz.is_none() && display_id.eq_ignore_ascii_case("internal") {
        let mut matches = targets.iter().filter(|t| t.is_internal);
        match (matches.next(), matches.next()) {
            (Some(t), None) => Some(t),
            (Some(_), Some(_)) => {
                return O::Rejected(
                    "Multiple displays report internal identity; refresh rate write disabled."
                        .into(),
                );
            }
            (None, _) => None,
        }
    } else {
        let mut matches = targets.iter().filter(|t| {
            t.binding.as_ref().is_some_and(|b| {
                (expected_hz.is_none() && b.source_name.eq_ignore_ascii_case(display_id))
                    || (!display_id.is_empty() && b.monitor_path.eq_ignore_ascii_case(display_id))
            })
        });
        let first = matches.next();
        if matches.next().is_some() {
            return O::Rejected("Display identity is ambiguous.".into());
        }
        first
    };
    let Some(target) = target else {
        return O::Rejected("The selected display is no longer active.".into());
    };
    match target.write_block {
        DisplayWriteBlock::SharedSource => {
            return O::Rejected(
                "Display source is cloned/shared; refresh rate write disabled.".into(),
            );
        }
        DisplayWriteBlock::IdentityUnavailable => {
            return O::Rejected(
                "Display identity/binding could not be exclusively verified.".into(),
            );
        }
        DisplayWriteBlock::ModeUnavailable => {
            return O::TemporarilyUnavailable("Display modes are currently unavailable.".into());
        }
        DisplayWriteBlock::None => {}
    }
    if matches!(
        purpose,
        DisplayWritePurpose::AutoPowerSource | DisplayWritePurpose::DdsRestoration
    ) && !target.is_internal
    {
        return O::Rejected(
            "Automatic refresh-rate changes target only the verified built-in panel.".into(),
        );
    }
    let Some(binding) = target.binding.clone() else {
        return O::Rejected("Display route binding is unavailable.".into());
    };
    if target.current_rate == refresh_hz {
        return O::NoOp {
            display_id: binding.source_name,
            refresh_hz,
        };
    }
    if expected_hz.is_some_and(|hz| hz != target.current_rate) {
        return O::Rejected("The refresh rate changed during preview.".into());
    }
    if !target.compatible_rates.contains(&refresh_hz) {
        return O::Rejected(format!(
            "{refresh_hz} Hz is not compatible with active mode on '{}'.",
            binding.source_name
        ));
    }
    if let Err(reason) =
        mgr.try_set_refresh_rate_for_purpose(&binding, refresh_hz, target.current_rate, purpose)
    {
        return O::Failed(format!(
            "Failed to apply {refresh_hz} Hz on '{}' ({reason}).",
            binding.source_name
        ));
    }
    let readback = mgr.read_bound_display_rate(&binding);
    if readback != refresh_hz {
        return O::Partial {
            display_id: binding.source_name,
            refresh_hz: readback,
            message: format!("Requested {refresh_hz} Hz, readback returned {readback} Hz."),
        };
    }
    O::Applied {
        display_id: binding.source_name,
        refresh_hz: readback,
    }
}

/// Auto AC/battery target for the verified built-in panel: highest rate on AC,
/// lowest rate of at least 60 Hz on battery.
pub fn auto_refresh_target(
    targets: &[DisplayTarget],
    source: preysense_contracts::PowerSourceKind,
) -> Result<u32, String> {
    use preysense_contracts::PowerSourceKind;
    let mut internal_matches = targets.iter().filter(|t| t.is_internal);
    let internal = match (internal_matches.next(), internal_matches.next()) {
        (Some(t), None) => t,
        (Some(_), Some(_)) => {
            return Err(
                "Multiple displays report internal identity; auto refresh rate disabled.".into(),
            );
        }
        (None, _) => return Err("Verified built-in panel not found for auto refresh rate.".into()),
    };
    let rates = &internal.compatible_rates;
    if rates.is_empty() {
        return Err("No compatible refresh rates reported for built-in panel.".into());
    }
    Ok(match source {
        PowerSourceKind::Battery => rates
            .iter()
            .copied()
            .filter(|&hz| hz >= 60)
            .min()
            .or_else(|| rates.iter().copied().min())
            .unwrap_or(60),
        PowerSourceKind::Ac => rates.iter().copied().max().unwrap_or(60),
        PowerSourceKind::Unknown => internal.current_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct FakeDisplayOs {
        active_routes: Vec<PanelRoute>,
        all_routes: Vec<PanelRoute>,
        devices: Vec<DisplayDeviceInfo>,
        modes: HashMap<String, (DisplayMode, Vec<DisplayMode>)>,
        edids: HashMap<String, Vec<u8>>,
        writes: Vec<(String, u32)>,
        monitors: HashMap<String, Vec<DisplayDeviceInfo>>,
        wmi_instances: Vec<String>,
    }

    impl DisplayOsAdapter for FakeDisplayOs {
        fn read_panel_routes(&self, include_inactive: bool) -> Vec<PanelRoute> {
            if include_inactive {
                self.all_routes.clone()
            } else {
                self.active_routes.clone()
            }
        }
        fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
            self.devices.clone()
        }
        fn enum_monitor_interfaces(&self, adapter_device_name: &str) -> Vec<DisplayDeviceInfo> {
            self.monitors
                .get(adapter_device_name)
                .cloned()
                .unwrap_or_default()
        }
        fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode> {
            self.modes.get(device_name).map(|(cur, _)| *cur)
        }
        fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode> {
            self.modes
                .get(device_name)
                .map(|(_, all)| all.clone())
                .unwrap_or_default()
        }
        fn change_display_frequency(
            &mut self,
            device_name: &str,
            _mode: &DisplayMode,
            hz: u32,
        ) -> Result<(), i32> {
            self.writes.push((device_name.to_string(), hz));
            if let Some((cur, _)) = self.modes.get_mut(device_name) {
                cur.display_frequency = hz;
            }
            Ok(())
        }
        fn read_monitor_edid(&self, device_path: &str) -> Option<Vec<u8>> {
            self.edids.get(device_path).cloned()
        }
        fn read_active_internal_monitor_instances(&self) -> Vec<String> {
            self.wmi_instances.clone()
        }
    }

    fn make_edid(serial: u8, ext_count: u8, checksum: u8) -> Vec<u8> {
        let mut edid = vec![0u8; 128];
        edid[..8].copy_from_slice(&EDID_HEADER);
        edid[12] = serial;
        edid[126] = ext_count;
        edid[127] = checksum;
        edid
    }

    fn mode(w: u32, h: u32, hz: u32) -> DisplayMode {
        DisplayMode {
            width: w,
            height: h,
            bits_per_pel: 32,
            display_orientation: 0,
            display_fixed_output: 0,
            display_flags: 0,
            display_frequency: hz,
        }
    }

    fn route(
        source: &str,
        tech: u32,
        base_tech: u32,
        path: &str,
        adapter: u64,
        src_id: u32,
        tgt_id: u32,
    ) -> PanelRoute {
        PanelRoute {
            source: Some(source.to_string()),
            technology: tech,
            base_technology: base_tech,
            device_path: Some(path.to_string()),
            friendly_name: Some("Panel".to_string()),
            source_adapter: adapter,
            source_id: src_id,
            target_adapter: adapter,
            target_id: tgt_id,
            target_available: true,
        }
    }

    #[test]
    fn edid_alias_matches_126_bytes_and_ignores_extension_and_checksum() {
        let edp_path = r"\\?\DISPLAY#BOE0A1F#1&abc#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        let dp_alias_path = r"\\?\DISPLAY#BOE0A1F#2&def#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        let ext_path = r"\\?\DISPLAY#DEL4220#3&ghi#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

        let mut os = FakeDisplayOs {
            active_routes: vec![
                route(
                    r"\\.\DISPLAY1",
                    EXTERNAL_DISPLAY_PORT,
                    EXTERNAL_DISPLAY_PORT,
                    dp_alias_path,
                    1,
                    0,
                    10,
                ),
                route(r"\\.\DISPLAY2", 5, 5, ext_path, 1, 1, 11),
            ],
            all_routes: vec![
                route(r"\\.\DISPLAY5", 11, 11, edp_path, 2, 0, 20), // inactive embedded reference
                route(
                    r"\\.\DISPLAY1",
                    EXTERNAL_DISPLAY_PORT,
                    EXTERNAL_DISPLAY_PORT,
                    dp_alias_path,
                    1,
                    0,
                    10,
                ),
                route(r"\\.\DISPLAY2", 5, 5, ext_path, 1, 1, 11),
            ],
            ..FakeDisplayOs::default()
        };
        os.edids.insert(edp_path.into(), make_edid(0x42, 0, 0x11));
        os.edids
            .insert(dp_alias_path.into(), make_edid(0x42, 1, 0x99)); // different ext/checksum
        os.edids.insert(ext_path.into(), make_edid(0x77, 0, 0x22));

        let mut mgr = DisplayManager::new(os);
        assert_eq!(
            mgr.get_built_in_panel_device_name().as_deref(),
            Some(r"\\.\DISPLAY1")
        );

        // Removing any active route's EDID must fail closed.
        mgr.adapter_mut().edids.remove(ext_path);
        assert_eq!(mgr.get_built_in_panel_device_name(), None);
    }

    #[test]
    fn cloned_shared_source_is_rejected_and_auto_write_blocks_external_displays() {
        let int_path = r"\\?\DISPLAY#INT#1#{g}";
        let ext_path = r"\\?\DISPLAY#EXT#2#{g}";
        let m240 = mode(2560, 1600, 240);
        let m60 = mode(2560, 1600, 60);

        // Shared source blocks both select_internal_source and DisplayTarget writes.
        let cloned = vec![
            route(r"\\.\DISPLAY1", 11, 11, int_path, 1, 0, 10),
            route(r"\\.\DISPLAY1", 5, 5, ext_path, 1, 0, 11),
        ];
        let mut known = None;
        assert_eq!(select_internal_source(&cloned, &mut known), None);
        assert!(has_shared_source(&cloned, &cloned[0]));

        // Separate sources: AutoPowerSource / DdsRestoration reject external, allow internal.
        let mut os = FakeDisplayOs {
            active_routes: vec![
                route(r"\\.\DISPLAY1", 11, 11, int_path, 1, 0, 10),
                route(r"\\.\DISPLAY2", 5, 5, ext_path, 1, 1, 11),
            ],
            ..FakeDisplayOs::default()
        };
        os.modes
            .insert(r"\\.\DISPLAY1".into(), (m240, vec![m60, m240]));
        os.modes
            .insert(r"\\.\DISPLAY2".into(), (m240, vec![m60, m240]));

        let mut mgr = DisplayManager::new(os);
        let targets = mgr.read_display_targets();
        let ext_binding = targets[1].binding.clone().unwrap();
        let int_binding = targets[0].binding.clone().unwrap();

        assert!(!mgr.set_refresh_rate_for_purpose(
            &ext_binding,
            60,
            240,
            DisplayWritePurpose::AutoPowerSource
        ));
        assert!(!mgr.set_refresh_rate_for_purpose(
            &ext_binding,
            60,
            240,
            DisplayWritePurpose::DdsRestoration
        ));
        assert!(mgr.adapter().writes.is_empty());

        // Redundant write skipped when already 240 Hz.
        assert!(mgr.set_refresh_rate_for_purpose(
            &int_binding,
            240,
            240,
            DisplayWritePurpose::AutoPowerSource
        ));
        assert!(mgr.adapter().writes.is_empty());

        // A stale rollback cannot replace a third-party rate or follow a recycled source.
        for (path, expected) in [(ext_path, 120), (r"\\.\DISPLAY2", 240)] {
            assert!(matches!(
                apply_manual_preview(&mut mgr, path, 60, expected),
                DisplayRefreshOutcome::Rejected(_)
            ));
        }
        assert!(mgr.adapter().writes.is_empty());

        // Manual external write allowed when binding is exclusive.
        assert!(mgr.set_refresh_rate_for_purpose(
            &ext_binding,
            60,
            240,
            DisplayWritePurpose::Manual
        ));
        assert_eq!(
            mgr.adapter().writes,
            vec![(r"\\.\DISPLAY2".to_string(), 60)]
        );

        // Changing target_id invalidates binding before write.
        mgr.adapter_mut().active_routes[0].target_id = 99;
        assert!(!mgr.set_refresh_rate_for_purpose(
            &int_binding,
            60,
            240,
            DisplayWritePurpose::AutoPowerSource
        ));
        assert_eq!(RGB_UI_MODE_NAMES.len(), 26);
    }

    #[test]
    fn monitor_identity_and_mode_comparison_helpers() {
        assert!(is_same_monitor(
            r"DISPLAY\BOE0A1F\4&1234&0&UID256_0",
            r"\\?\DISPLAY#BOE0A1F#4&1234&0&UID256#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert_eq!(
            read_panel_id(r"DISPLAY\BOE0A1F\4&1234_0").as_deref(),
            Some("BOE0A1F")
        );
        assert_eq!(extract_monitor_enum_instance("ééééééé"), None);
        assert!(is_same_display_mode(
            &mode(1920, 1080, 60),
            &mode(1920, 1080, 165)
        ));
        let mut rotated = mode(1920, 1080, 165);
        rotated.display_orientation = 1;
        assert!(!is_same_display_mode(&mode(1920, 1080, 60), &rotated));
    }

    #[test]
    fn binding_rejects_whitespace_path_and_orientation_change_and_reverts_cleanly() {
        let m240 = mode(2560, 1600, 240);
        let m60 = mode(2560, 1600, 60);
        let ws_path = "   ";
        let int_path = r"\\?\DISPLAY#INT#1#{g}";
        let mut os = FakeDisplayOs {
            active_routes: vec![
                route(r"\\.\DISPLAY1", 11, 11, int_path, 1, 0, 10),
                route(r"\\.\DISPLAY2", 5, 5, ws_path, 1, 1, 11),
            ],
            ..FakeDisplayOs::default()
        };
        os.modes
            .insert(r"\\.\DISPLAY1".into(), (m240, vec![m60, m240]));
        os.modes
            .insert(r"\\.\DISPLAY2".into(), (m240, vec![m60, m240]));

        let mut mgr = DisplayManager::new(os);
        let targets = mgr.read_display_targets();
        assert!(targets[1].binding.is_none());
        assert_eq!(targets[1].write_block, DisplayWriteBlock::IdentityUnavailable);

        let blank_binding = DisplayRouteBinding {
            monitor_path: "   ".into(),
            source_adapter: 1,
            source_id: 1,
            source_name: r"\\.\DISPLAY2".into(),
            target_adapter: 1,
            target_id: 11,
            mode: Some(m240),
        };
        assert!(!is_exclusive_binding(&mgr.adapter().active_routes, &blank_binding));

        // Apply manual change then revert cleanly back to prior mode.
        let int_binding = targets[0].binding.clone().unwrap();
        assert!(mgr.set_bound_display_rate(&int_binding, 60, 240));
        assert!(mgr.set_bound_display_rate(&int_binding, 240, 60));
        assert_eq!(
            mgr.adapter().writes,
            vec![
                (r"\\.\DISPLAY1".to_string(), 60),
                (r"\\.\DISPLAY1".to_string(), 240),
            ]
        );

        // Orientation drift between bind and write rejects the write.
        let mut rotated_current = m240;
        rotated_current.display_orientation = 1;
        mgr.adapter_mut()
            .modes
            .insert(r"\\.\DISPLAY1".into(), (rotated_current, vec![rotated_current]));
        assert!(!mgr.set_bound_display_rate(&int_binding, 60, 240));
        assert_eq!(mgr.adapter().writes.len(), 2);
    }

    #[test]
    fn refresh_rate_failure_reports_specific_reason() {
        struct FailingWriteOs(FakeDisplayOs);
        impl DisplayOsAdapter for FailingWriteOs {
            fn read_panel_routes(&self, include_inactive: bool) -> Vec<PanelRoute> {
                self.0.read_panel_routes(include_inactive)
            }
            fn enum_display_devices(&self) -> Vec<DisplayDeviceInfo> {
                self.0.enum_display_devices()
            }
            fn enum_monitor_interfaces(&self, adapter: &str) -> Vec<DisplayDeviceInfo> {
                self.0.enum_monitor_interfaces(adapter)
            }
            fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode> {
                self.0.current_display_mode(device_name)
            }
            fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode> {
                self.0.enumerate_display_modes(device_name)
            }
            fn change_display_frequency(&mut self, _: &str, _: &DisplayMode, _: u32) -> Result<(), i32> {
                Err(-2)
            }
            fn read_monitor_edid(&self, path: &str) -> Option<Vec<u8>> {
                self.0.read_monitor_edid(path)
            }
            fn read_active_internal_monitor_instances(&self) -> Vec<String> {
                self.0.read_active_internal_monitor_instances()
            }
        }

        let m240 = mode(2560, 1600, 240);
        let m60 = mode(2560, 1600, 60);
        let mut inner = FakeDisplayOs {
            active_routes: vec![route(r"\\.\DISPLAY1", 11, 11, r"\\?\DISPLAY#INT#1#{g}", 1, 0, 10)],
            ..FakeDisplayOs::default()
        };
        inner.modes.insert(r"\\.\DISPLAY1".into(), (m240, vec![m60, m240]));
        let mut mgr = DisplayManager::new(FailingWriteOs(inner));
        let binding = mgr.read_display_targets()[0].binding.clone().unwrap();
        let err = mgr
            .try_set_refresh_rate_for_purpose(&binding, 60, 240, DisplayWritePurpose::AutoPowerSource)
            .unwrap_err();
        assert!(err.contains("ChangeDisplaySettingsEx returned -2"), "{err}");

        let err_missing = mgr
            .try_set_refresh_rate_for_purpose(&binding, 120, 240, DisplayWritePurpose::AutoPowerSource)
            .unwrap_err();
        assert!(err_missing.contains("120 Hz is not enumerated"), "{err_missing}");
    }
}
