//! One-shot background jobs for GPU mode switching, routing readouts, NVIDIA
//! active-application detection, and display summaries. NVIDIA, DDS, CCD, Configuration
//! Manager, and BIOS MUX WMI calls never run on the UI thread; each job owns a
//! short-lived thread that posts a tray wake when its report is ready.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use preysense_contracts::{GpuModeTile, GpuMuxMode, PowerSourceKind};
use preysense_core::display::{
    DisplayManager, DisplayRefreshOutcome, apply_auto_refresh, apply_manual_preview,
};
use preysense_core::games::metadata::ExecutableMetadataReader;
use preysense_core::gpu_switch::{
    self, GpuDisplayReadout, GpuSwitchHw, GpuSwitchOutcome, GpuSwitchReport,
};
use preysense_core::hardware_runtime::{
    GpuSwitchHandles, ThreadedMtaWmiSession, probe_gpu_mux_on, write_gpu_mux_on,
};
use preysense_gpu::dds::{DdsDisplayMode, DdsStatus, DdsSwitchResult};
use preysense_gpu::power_gate::{GpuPowerStateProvider, POWER_DEVICE_D0};

use crate::services::display_platform::{
    ActiveDisplaySummary, Win32DisplayOsAdapter, read_active_display_summary,
};
use crate::services::game_launch_watcher::query_process_image_path;
use crate::services::game_metadata_win32::Win32ExecutableMetadataReader;
use crate::services::latest_background_worker::LatestBackgroundWorker;

const NVIDIA_VENDOR_TOKEN: &str = "VEN_10DE";
const SWITCH_GATE_TIMEOUT: Duration = Duration::from_secs(5);
const DISPLAY_WRITE_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuJob {
    Refresh {
        allow_wake: bool,
        read_firmware_mux: bool,
    },
    /// Validates iGPU Only and lists NVIDIA apps for the confirm dialog.
    PrepareIgpuOnly,
    /// Lists NVIDIA apps for the BIOS MUX restart dialog.
    PrepareBios(GpuModeTile),
    /// Ordinary unconfirmed tile click. Never writes BIOS MUX or triggers a reboot.
    Switch(GpuModeTile),
    /// Confirmed BIOS MUX change from the reboot confirmation dialog.
    SwitchConfirmedBios(GpuModeTile),
}

impl GpuJob {
    pub const fn is_switch(self) -> bool {
        matches!(self, Self::Switch(_) | Self::SwitchConfirmedBios(_))
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GpuJobContext {
    pub firmware_mux: Option<GpuMuxMode>,
    /// Set when automatic refresh rate is enabled.
    pub auto_refresh_source: Option<PowerSourceKind>,
}

#[derive(Debug, Clone)]
pub struct GpuJobReport {
    pub job: GpuJob,
    pub readout: GpuDisplayReadout,
    pub switch: Option<GpuSwitchReport>,
    /// `None` when NVIDIA process detection is unavailable.
    pub active_apps: Option<Vec<String>>,
    pub display: Option<ActiveDisplaySummary>,
}

/// In-flight job; dropping it abandons the result without blocking.
#[derive(Debug)]
pub struct GpuJobHandle {
    pub job: GpuJob,
    rx: Receiver<GpuJobReport>,
}

#[derive(Debug)]
pub enum GpuJobPoll {
    Pending,
    Done(Box<GpuJobReport>),
    /// The worker exited without a report (thread panic).
    Lost,
}

impl GpuJobHandle {
    pub fn poll(&self) -> GpuJobPoll {
        match self.rx.try_recv() {
            Ok(report) => GpuJobPoll::Done(Box::new(report)),
            Err(TryRecvError::Empty) => GpuJobPoll::Pending,
            Err(TryRecvError::Disconnected) => GpuJobPoll::Lost,
        }
    }
}

/// Spawns `job` on a dedicated short-lived thread.
pub fn spawn_gpu_job(
    handles: GpuSwitchHandles,
    job: GpuJob,
    ctx: GpuJobContext,
    cancel: Arc<AtomicBool>,
    wake_hwnd: isize,
    display_writes: Option<DisplayWriteIdle>,
) -> Option<GpuJobHandle> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("preysense-gpu-switch".into())
        .spawn(move || {
            // Drop the sender before waking even on panic. Otherwise the UI
            // could remain in the switching state until the next input event.
            struct Wake(isize);
            impl Drop for Wake {
                fn drop(&mut self) {
                    crate::tray_host::post_tray_wake(self.0);
                }
            }
            let _wake = Wake(wake_hwnd);
            let sender = tx;
            if job.is_switch()
                && let Some(writes) = display_writes
                && !writes.wait_idle_timeout(DISPLAY_WRITE_DRAIN_TIMEOUT)
            {
                return;
            }
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let mut hw = ProductionGpuSwitchHw::new(handles, cancel, ctx.auto_refresh_source);
            let report = run_gpu_job(&mut hw, job, ctx);
            let _ = sender.send(report);
        })
        .ok()?;
    Some(GpuJobHandle { job, rx })
}

/// Refresh-rate write executed by [`DisplayWriter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayWrite {
    Manual {
        display_id: String,
        refresh_hz: u32,
        expected_hz: u32,
    },
    Auto(PowerSourceKind),
}

#[derive(Debug, Clone)]
pub struct DisplayWriteReport {
    pub write: DisplayWrite,
    pub outcome: DisplayRefreshOutcome,
    pub summary: ActiveDisplaySummary,
}

/// Latest-wins background refresh-rate writer serialized with GPU switches through the
/// hardware operation gate; a burst of selections applies only the final rate.
pub struct DisplayWriter {
    worker: DisplayWriteIdle,
    rx: Receiver<DisplayWriteReport>,
}

/// Lets a GPU switch wait for queued refresh-rate writes (such as a preview revert).
pub type DisplayWriteIdle = Arc<LatestBackgroundWorker<Vec<DisplayWrite>>>;

impl std::fmt::Debug for DisplayWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayWriter").finish_non_exhaustive()
    }
}

impl DisplayWriter {
    pub fn new(handles: GpuSwitchHandles, wake_hwnd: isize) -> Self {
        let (tx, rx) = mpsc::channel();
        let gate = Arc::clone(&handles.hardware_gate);
        let worker = LatestBackgroundWorker::new(
            move |writes: Vec<DisplayWrite>| {
                for write in writes {
                    let outcome = match gate.enter_display_switch(SWITCH_GATE_TIMEOUT) {
                        Ok(_lease) => apply_display_write(&write),
                        Err(e) => DisplayRefreshOutcome::TemporarilyUnavailable(e.to_string()),
                    };
                    let report = DisplayWriteReport {
                        write,
                        outcome,
                        summary: read_active_display_summary(),
                    };
                    if tx.send(report).is_ok() {
                        crate::tray_host::post_tray_wake(wake_hwnd);
                    }
                }
            },
            |mut pending, next| {
                for write in next {
                    // Coalesce repeated power notifications, never a manual rollback.
                    if matches!(write, DisplayWrite::Auto(_))
                        && matches!(pending.last(), Some(DisplayWrite::Auto(_)))
                    {
                        pending.pop();
                    }
                    pending.push(write);
                }
                pending
            },
        );
        Self {
            worker: Arc::new(worker),
            rx,
        }
    }

    pub fn submit(&self, write: DisplayWrite) -> bool {
        self.worker.submit(vec![write])
    }

    pub fn idle_handle(&self) -> DisplayWriteIdle {
        Arc::clone(&self.worker)
    }

    pub fn try_recv(&self) -> Option<DisplayWriteReport> {
        self.rx.try_recv().ok()
    }

    /// Preserve a queued preview rollback during orderly exit.
    pub fn stop(&self) {
        self.worker.stop_and_join(true);
    }
}

fn apply_display_write(write: &DisplayWrite) -> DisplayRefreshOutcome {
    let mut mgr = DisplayManager::new(Win32DisplayOsAdapter);
    match write {
        DisplayWrite::Manual {
            display_id,
            refresh_hz,
            expected_hz,
        } => apply_manual_preview(&mut mgr, display_id, *refresh_hz, *expected_hz),
        DisplayWrite::Auto(source) => apply_auto_refresh(&mut mgr, *source),
    }
}

/// Reads the active display summary (EnumDisplaySettings) off the UI thread.
pub fn spawn_display_summary(wake_hwnd: isize) -> Option<Receiver<ActiveDisplaySummary>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("preysense-display-summary".into())
        .spawn(move || {
            if tx.send(read_active_display_summary()).is_ok() {
                crate::tray_host::post_tray_wake(wake_hwnd);
            }
        })
        .ok()?;
    Some(rx)
}

fn run_gpu_job(hw: &mut ProductionGpuSwitchHw, job: GpuJob, ctx: GpuJobContext) -> GpuJobReport {
    let mut report = GpuJobReport {
        job,
        readout: GpuDisplayReadout::default(),
        switch: None,
        active_apps: None,
        display: None,
    };
    match job {
        GpuJob::Refresh {
            allow_wake,
            read_firmware_mux: _,
        } => {
            report.readout = gpu_switch::read_display_state(hw, allow_wake, ctx.firmware_mux);
        }
        GpuJob::PrepareIgpuOnly => {
            // Validation already read DDS/MUX; avoid redundant read_routing_state on success.
            let validated = gpu_switch::validate_igpu_only(hw);
            match validated {
                Ok(status) => {
                    report.readout.dds_status = Some(status);
                    report.active_apps = detect_active_nvidia_apps(&hw.handles);
                }
                Err(blocked) => {
                    report.readout = gpu_switch::read_routing_state(hw, false);
                    report.readout.dds_status = blocked.dds_status;
                    report.switch = Some(blocked);
                }
            }
        }
        GpuJob::PrepareBios(_) => {
            report.active_apps = detect_active_nvidia_apps(&hw.handles);
            report.readout = gpu_switch::read_display_state(hw, false, ctx.firmware_mux);
        }
        GpuJob::Switch(_) | GpuJob::SwitchConfirmedBios(_) => {
            let gate = Arc::clone(&hw.handles.hardware_gate);
            let switch = match gate.enter_display_switch(SWITCH_GATE_TIMEOUT) {
                Ok(_lease) if !hw.cancel.load(Ordering::Acquire) => {
                    switch_tile(hw, job, ctx.firmware_mux)
                }
                Ok(_) => return report,
                Err(e) => {
                    let tile = match job {
                        GpuJob::Switch(t) | GpuJob::SwitchConfirmedBios(t) => t,
                        _ => GpuModeTile::Auto,
                    };
                    GpuSwitchReport {
                        tile,
                        outcome: GpuSwitchOutcome::Failed(format!("GPU switch postponed: {e}")),
                        dds_status: None,
                        topology_changed: false,
                        applied_refresh_hz: None,
                    }
                }
            };
            if switch.outcome != GpuSwitchOutcome::Cancelled {
                // A live selection from the switch is reported through `switch.dds_status`;
                // no further NvCpl session is opened while the route may still be settling.
                report.readout = if switch.dds_status.is_some_and(|s| s.has_known_selection()) {
                    gpu_switch::read_routing_state(hw, false)
                } else {
                    gpu_switch::read_display_state(hw, false, ctx.firmware_mux)
                };
                if switch.topology_changed {
                    report.display = Some(hw.settled_display_summary());
                }
            }
            report.switch = Some(switch);
        }
    }
    report
}

fn switch_tile(
    hw: &mut ProductionGpuSwitchHw,
    job: GpuJob,
    firmware_mux: Option<GpuMuxMode>,
) -> GpuSwitchReport {
    // Only an explicit confirmation dialog submission (`SwitchConfirmedBios`) may write
    // the BIOS MUX. Ordinary clicks (`Switch`) never write BIOS MUX or trigger a restart.
    match job {
        GpuJob::SwitchConfirmedBios(tile @ (GpuModeTile::DgpuOnly | GpuModeTile::Auto)) => {
            gpu_switch::stage_bios_mux(hw, tile, firmware_mux)
        }
        GpuJob::Switch(GpuModeTile::IgpuOnly) => gpu_switch::enter_igpu_only(hw),
        GpuJob::Switch(GpuModeTile::DgpuOnly) => GpuSwitchReport {
            tile: GpuModeTile::DgpuOnly,
            outcome: GpuSwitchOutcome::ConfirmationRequired,
            dds_status: None,
            topology_changed: false,
            applied_refresh_hz: None,
        },
        GpuJob::Switch(tile) => gpu_switch::switch_dds_tile(hw, tile, firmware_mux),
        _ => GpuSwitchReport {
            tile: GpuModeTile::Auto,
            outcome: GpuSwitchOutcome::Failed("Invalid GPU switch job.".into()),
            dds_status: None,
            topology_changed: false,
            applied_refresh_hz: None,
        },
    }
}

struct ProductionGpuSwitchHw {
    handles: GpuSwitchHandles,
    cancel: Arc<AtomicBool>,
    auto_refresh_source: Option<PowerSourceKind>,
    wmi: Option<ThreadedMtaWmiSession>,
    display: Option<DisplayManager<Win32DisplayOsAdapter>>,
}

impl ProductionGpuSwitchHw {
    fn new(
        handles: GpuSwitchHandles,
        cancel: Arc<AtomicBool>,
        auto_refresh_source: Option<PowerSourceKind>,
    ) -> Self {
        Self {
            handles,
            cancel,
            auto_refresh_source,
            wmi: None,
            display: None,
        }
    }

    fn display(&mut self) -> &mut DisplayManager<Win32DisplayOsAdapter> {
        self.display
            .get_or_insert_with(|| DisplayManager::new(Win32DisplayOsAdapter))
    }

    fn wmi(&mut self) -> &mut ThreadedMtaWmiSession {
        self.wmi.get_or_insert_with(ThreadedMtaWmiSession::acer_wmi)
    }

    /// Display summary after a topology change, read once the built-in panel's mode list
    /// includes its current rate (5 x 250 ms).
    fn settled_display_summary(&mut self) -> ActiveDisplaySummary {
        let cancel = Arc::clone(&self.cancel);
        let _ = gpu_switch::read_settled_display_targets(self.display(), |delay| {
            cancel_aware_sleep(&cancel, delay)
        });
        read_active_display_summary()
    }
}

fn cancel_aware_sleep(cancel: &AtomicBool, delay: Duration) -> bool {
    if cancel.load(Ordering::Acquire) {
        return false;
    }
    std::thread::sleep(delay);
    !cancel.load(Ordering::Acquire)
}

impl GpuSwitchHw for ProductionGpuSwitchHw {
    fn nvidia_display_disabled(&mut self) -> Option<bool> {
        self.handles
            .power_gate
            .provider()
            .read_nvidia_display_disabled()
    }

    fn set_nvidia_display_enabled(&mut self, enabled: bool) -> Result<(), String> {
        if !enabled {
            if self.cancel.load(Ordering::Acquire) {
                return Err("GPU switch cancelled before disabling NVIDIA.".into());
            }
            // A disable is transactional. Finish the bounded verification and
            // any required rollback even if Quit arrives after this point.
            self.cancel = Arc::new(AtomicBool::new(false));
        }
        let result = self
            .handles
            .power_gate
            .provider()
            .set_nvidia_display_enabled(enabled);
        self.handles.power_gate.invalidate_cache();
        result
    }

    fn bios_discrete_display(&mut self) -> bool {
        self.handles
            .power_gate
            .provider()
            .is_discrete_gpu_only_display()
    }

    fn nvidia_adapter_present(&mut self) -> bool {
        self.handles
            .power_gate
            .provider()
            .has_single_nvidia_display_adapter()
    }

    fn can_disable_nvidia_display_adapter(&mut self) -> bool {
        self.display().can_disable_nvidia_display_adapter()
    }

    fn dds_installed(&self) -> bool {
        self.handles.dds.is_some() && preysense_gpu::dds::resolve_nvcpl_path().is_some()
    }

    fn dds_status(&mut self, allow_wake: bool) -> Option<DdsStatus> {
        let dds = self.handles.dds.as_ref()?;
        if allow_wake {
            dds.get_status_for_switch()
        } else {
            dds.get_status().1
        }
    }

    fn passive_dds_probe_allowed(&mut self) -> bool {
        let awake = self
            .handles
            .power_gate
            .provider()
            .query_display_power_state(NVIDIA_VENDOR_TOKEN)
            == Some(POWER_DEVICE_D0);
        awake
            && self
                .display()
                .get_internal_display_gpu_name()
                .is_some_and(|gpu| {
                    !gpu.trim().is_empty() && !gpu.to_ascii_uppercase().contains("NVIDIA")
                })
    }

    fn switch_dds(
        &mut self,
        mode: DdsDisplayMode,
        attempts: usize,
        delay: Duration,
    ) -> DdsSwitchResult {
        match self.handles.dds.as_ref() {
            Some(dds) => dds.switch_mode(mode, attempts, delay),
            None => DdsSwitchResult {
                success: false,
                message: "NVIDIA DDS Service is unavailable.".into(),
                status: None,
                blocked: false,
            },
        }
    }

    fn firmware_mux_supported(&self) -> Option<bool> {
        self.handles.firmware_mux_supported()
    }

    fn read_firmware_mux(&mut self) -> Result<Option<GpuMuxMode>, String> {
        let support = Arc::clone(&self.handles.firmware_mux_support);
        let probe = probe_gpu_mux_on(self.wmi());
        support.record(&probe);
        probe.into_readback()
    }

    fn write_firmware_mux(&mut self, mux: GpuMuxMode) -> Result<(), String> {
        write_gpu_mux_on(self.wmi(), mux)
    }

    fn release_gpu_resources(&mut self) {
        self.handles.release_gpu_resources();
        if let Some(mgr) = self.display.as_mut() {
            mgr.invalidate_primary_display_gpu_name_cache();
        }
    }

    fn internal_refresh_rate(&mut self) -> u32 {
        gpu_switch::read_internal_refresh_rate(self.display())
    }

    fn apply_post_switch_refresh(&mut self, previous_hz: u32) -> Option<u32> {
        let auto = self.auto_refresh_source;
        let cancel = Arc::clone(&self.cancel);
        gpu_switch::apply_internal_refresh_after_switch(self.display(), previous_hz, auto, |d| {
            cancel_aware_sleep(&cancel, d)
        })
    }

    fn wait(&mut self, delay: Duration) -> bool {
        cancel_aware_sleep(&self.cancel, delay)
    }
}

/// Process reported by NVAPI, enriched with session and version metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuProcessCandidate {
    pub process_id: u32,
    pub session_id: Option<u32>,
    pub process_name: String,
    pub file_description: Option<String>,
    pub product_name: Option<String>,
    pub executable_path: Option<String>,
}

const IGNORED_GPU_SYSTEM_PROCESSES: &[&str] = &[
    "dwm",
    "csrss",
    "winlogon",
    "services",
    "lsass",
    "smss",
    "wininit",
    "svchost",
    "fontdrvhost",
    "igfxem",
    "igfxhk",
    "igfxext",
    "nvcontainer",
    "nvdisplay.container",
    "nvsettings",
    "nvspcaps64",
    "nvsphelper64",
    "nvwmi64",
    "nvcplui",
    "atieclxx",
    "atiesrxx",
    "explorer",
    "taskhostw",
    "sihost",
    "runtimebroker",
    "shellexperiencehost",
    "searchhost",
    "startmenuexperiencehost",
    "textinputhost",
    "applicationframehost",
    "systemsettings",
    "dllhost",
    "conhost",
    "audiodg",
    "ctfloader",
    "spoolsv",
    "wlanext",
    "msdtc",
];

/// `ResolveFriendlyApplicationName`: FileDescription, then ProductName, then file stem.
pub fn friendly_application_name(candidate: &GpuProcessCandidate) -> String {
    let non_blank = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if let Some(name) = non_blank(&candidate.file_description) {
        return name;
    }
    if let Some(name) = non_blank(&candidate.product_name) {
        return name;
    }
    let raw = candidate
        .executable_path
        .as_deref()
        .unwrap_or(&candidate.process_name)
        .trim();
    Path::new(raw)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(raw)
        .to_owned()
}

/// `DetectActiveNvidiaGpuProcessesCore`: skips this process, session 0, and shell/driver
/// processes, then dedupes friendly names case-insensitively.
pub fn filter_gpu_process_candidates(
    candidates: &[GpuProcessCandidate],
    self_pid: u32,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for candidate in candidates {
        if candidate.process_id == self_pid || candidate.session_id.is_none_or(|s| s == 0) {
            continue;
        }
        let name = candidate.process_name.trim();
        if name.is_empty()
            || IGNORED_GPU_SYSTEM_PROCESSES
                .iter()
                .any(|ignored| ignored.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let friendly = friendly_application_name(candidate);
        if !friendly.trim().is_empty() && seen.insert(friendly.to_lowercase()) {
            apps.push(friendly);
        }
    }
    apps
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ProcessIdToSessionId(process_id: u32, session_id: *mut u32) -> i32;
}

fn process_session_id(process_id: u32) -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: `session` is a valid out pointer; the call only reads process metadata.
    (unsafe { ProcessIdToSessionId(process_id, &mut session) } != 0).then_some(session)
}

/// Never wakes the dGPU: an asleep GPU has no active applications.
fn detect_active_nvidia_apps(handles: &GpuSwitchHandles) -> Option<Vec<String>> {
    match handles
        .power_gate
        .provider()
        .query_display_power_state(NVIDIA_VENDOR_TOKEN)
    {
        None => return None,
        Some(state) if state != POWER_DEVICE_D0 => return Some(Vec::new()),
        Some(_) => {}
    }
    let reader = Win32ExecutableMetadataReader;
    let candidates: Vec<GpuProcessCandidate> =
        preysense_gpu::active_apps::query_nvidia_active_apps()?
            .into_iter()
            .map(|app| {
                let path = query_process_image_path(app.process_id)
                    .map(|p| p.to_string_lossy().into_owned())
                    .or_else(|| (!app.process_name.is_empty()).then(|| app.process_name.clone()));
                let (product_name, file_description) = path
                    .as_deref()
                    .and_then(|p| reader.read_version_strings(p))
                    .map(|(product, description, _)| (product, description))
                    .unwrap_or_default();
                let process_name = path
                    .as_deref()
                    .and_then(|p| Path::new(p).file_stem())
                    .and_then(|s| s.to_str())
                    .map_or_else(|| app.process_name.clone(), str::to_owned);
                GpuProcessCandidate {
                    process_id: app.process_id,
                    session_id: process_session_id(app.process_id),
                    process_name,
                    file_description,
                    product_name,
                    executable_path: path,
                }
            })
            .collect();
    Some(filter_gpu_process_candidates(
        &candidates,
        std::process::id(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(pid: u32, session: u32, name: &str) -> GpuProcessCandidate {
        GpuProcessCandidate {
            process_id: pid,
            session_id: Some(session),
            process_name: name.into(),
            executable_path: Some(format!(r"C:\Games\{name}.exe")),
            ..GpuProcessCandidate::default()
        }
    }

    #[test]
    fn filters_self_session_zero_and_system_processes_and_dedupes_names() {
        let mut described = candidate(30, 1, "game");
        described.file_description = Some("  Cyber Game  ".into());
        let mut duplicate = candidate(31, 1, "game2");
        duplicate.file_description = Some("cyber game".into());
        let mut product = candidate(32, 1, "launcher");
        product.product_name = Some("Store Launcher".into());
        let candidates = vec![
            candidate(10, 1, "PreySense"),
            candidate(11, 0, "service"),
            candidate(12, 1, "DWM"),
            candidate(13, 1, "nvdisplay.container"),
            GpuProcessCandidate {
                session_id: None,
                ..candidate(14, 1, "exited")
            },
            described,
            duplicate,
            product,
            candidate(33, 1, "blender"),
        ];
        assert_eq!(
            filter_gpu_process_candidates(&candidates, 10),
            vec!["Cyber Game", "Store Launcher", "blender"]
        );
    }

    #[test]
    fn friendly_name_falls_back_to_process_name_without_a_path() {
        let c = GpuProcessCandidate {
            process_id: 5,
            session_id: Some(1),
            process_name: "obs64".into(),
            ..GpuProcessCandidate::default()
        };
        assert_eq!(friendly_application_name(&c), "obs64");
    }
}
