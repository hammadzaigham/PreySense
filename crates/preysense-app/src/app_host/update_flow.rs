//! In-app updater flow matching `PreySense.Frontend/Services/UpdateCheckService.cs`:
//! automatic check scheduling, manual checks, verified downloads, cancellation,
//! and the install-and-restart handoff. Network, disk, and process work runs on
//! background threads; this module only applies their results on the UI thread.
use super::*;

use std::io::Write;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, TryRecvError};

use preysense_config::logger::BoundedFileLogger;
use preysense_contracts::UpdateCheckFrequency;
use preysense_core::updater::{
    self as updater, DownloadProgressTracker, InstallPreconditions, StartupCheckOutcome,
    UpdateCoordinator as Coordinator, UpdateSettings as Settings, UpdateState as State,
    UpdateTransport,
};

use crate::services::http_client::{
    StreamingUpdateTransport, UpdateCancellation, UpdateHttpError, UpdateTransportEvent,
};
use crate::update_policy::{
    STARTUP_CHECK_DELAY_SECS, UpdateError, UpdateReleaseInfo as ReleaseInfo, format_timestamp,
    read_update_settings,
};
use crate::views::update_window::UpdateSnapshot as Snapshot;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const ERROR_CANCELLED: i32 = 1223;

type Observer = Box<dyn FnMut(UpdateTransportEvent) + Send>;

trait FlowTransport: UpdateTransport {
    fn http_error(&self) -> Option<UpdateHttpError>;
}

impl FlowTransport for StreamingUpdateTransport {
    fn http_error(&self) -> Option<UpdateHttpError> {
        self.last_error().cloned()
    }
}

/// Adapts a boxed transport for the generic coordinator methods.
struct TransportSlot(Box<dyn FlowTransport>);

impl UpdateTransport for TransportSlot {
    fn fetch_latest_release_json(&mut self) -> Result<String, String> {
        self.0.fetch_latest_release_json()
    }
    fn download_to_path(&mut self, url: &str, dest: &Path) -> Result<u64, String> {
        self.0.download_to_path(url, dest)
    }
    fn sha256_hex_file(&mut self, path: &Path) -> Result<String, String> {
        self.0.sha256_hex_file(path)
    }
    fn on_verifying(&mut self) {
        self.0.on_verifying();
    }
}

/// An installer process that waits for authorization before replacing PreySense.
trait PendingInstaller: Send {
    fn authorize(&mut self) -> Result<(), String>;
    fn abort(&mut self);
}

trait UpdateBackend: Send + Sync {
    fn transport(
        &self,
        cancel: Arc<UpdateCancellation>,
        expected_size: Option<u64>,
        observer: Observer,
    ) -> Box<dyn FlowTransport>;
    fn update_dir(&self) -> PathBuf;
    fn free_bytes(&self, dir: &Path) -> Result<u64, String>;
    fn current_exe(&self) -> PathBuf;
    fn launch(
        &self,
        source: &Path,
        target: &Path,
        digest: &str,
    ) -> Result<Box<dyn PendingInstaller>, String>;
    fn now_unix(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    }
}

struct NativeBackend;

impl UpdateBackend for NativeBackend {
    fn transport(
        &self,
        cancel: Arc<UpdateCancellation>,
        expected_size: Option<u64>,
        observer: Observer,
    ) -> Box<dyn FlowTransport> {
        Box::new(StreamingUpdateTransport::new(
            cancel,
            expected_size,
            observer,
        ))
    }

    fn update_dir(&self) -> PathBuf {
        std::env::temp_dir().join("PreySense-Update")
    }

    fn free_bytes(&self, dir: &Path) -> Result<u64, String> {
        use preysense_platform::windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let dir_w = HSTRING::from(dir.as_os_str());
        let mut free = 0u64;
        // SAFETY: `dir_w` is a valid NUL-terminated path and `free` is a valid out pointer.
        unsafe {
            GetDiskFreeSpaceExW(
                preysense_platform::windows_core::PCWSTR(dir_w.as_ptr()),
                Some(&mut free),
                None,
                None,
            )
        }
        .map_err(|e| format!("Could not query free disk space: {e}"))?;
        Ok(free)
    }

    fn current_exe(&self) -> PathBuf {
        std::env::current_exe().unwrap_or_default()
    }

    fn launch(
        &self,
        source: &Path,
        target: &Path,
        digest: &str,
    ) -> Result<Box<dyn PendingInstaller>, String> {
        if !updater::is_valid_sha256_hex(digest) {
            return Err("The GitHub release did not provide a valid SHA-256 digest.".into());
        }
        let (Some(source), Some(target)) = (source.to_str(), target.to_str()) else {
            return Err("Update paths are not valid Unicode.".into());
        };
        let script = updater::build_portable_replace_script(
            std::process::id(),
            source,
            target,
            digest,
            true,
        );
        let system = system_directory()?;
        let ps_home = system.join("WindowsPowerShell").join("v1.0");
        let child = Command::new(ps_home.join("powershell.exe"))
            .current_dir(&system)
            .env("PSModulePath", ps_home.join("Modules"))
            .args(["-NoProfile", "-EncodedCommand", &encode_command(&script)])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| {
                if e.raw_os_error() == Some(ERROR_CANCELLED) {
                    updater::ELEVATION_CANCELLED_ERROR.to_owned()
                } else {
                    format!("Update installation launch failed: {e}")
                }
            })?;
        Ok(Box::new(PowerShellInstaller { child: Some(child) }))
    }
}

struct PowerShellInstaller {
    child: Option<Child>,
}

impl PendingInstaller for PowerShellInstaller {
    fn authorize(&mut self) -> Result<(), String> {
        let Some(child) = self.child.as_mut() else {
            return Err("Installer is no longer running.".into());
        };
        if !matches!(child.try_wait(), Ok(None)) {
            return Err("Installer exited before authorization.".into());
        }
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Installer input is unavailable.".to_owned())?;
        stdin
            .write_all(b"install\r\n")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("Could not authorize the installer: {e}"))?;
        drop(stdin);
        // The authorized installer outlives PreySense and performs the replacement.
        self.child = None;
        Ok(())
    }

    fn abort(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Closing stdin also makes an unauthorized installer exit on its own.
            drop(child.stdin.take());
            let _ = child.kill();
        }
    }
}

impl Drop for PowerShellInstaller {
    fn drop(&mut self) {
        self.abort();
    }
}

fn system_directory() -> Result<PathBuf, String> {
    use preysense_platform::windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use std::os::windows::ffi::OsStringExt;
    let mut buf = vec![0u16; 260];
    loop {
        // SAFETY: `buf` is a writable UTF-16 buffer whose length is passed along.
        let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        if len == 0 {
            return Err("Could not locate the Windows system directory.".into());
        }
        if len < buf.len() {
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])));
        }
        buf.resize(len + 1, 0);
    }
}

/// Base64 of the UTF-16LE script, as `powershell.exe -EncodedCommand` expects.
fn encode_command(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn prepare_update_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create update directory: {e}"))?;
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("Failed to inspect update directory: {e}"))?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Update directory is not a regular directory.".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Check { user_initiated: bool },
    Download,
    Install,
}

enum WorkerEvent {
    Progress(DownloadProgressTracker),
    Verifying,
    Done(Box<WorkerResult>),
}

struct WorkerResult {
    coord: Coordinator,
    error: Option<UpdateError>,
    checked_at: Option<i64>,
    installer: Option<Box<dyn PendingInstaller>>,
}

struct ActiveOp {
    kind: OpKind,
    cancel: Arc<UpdateCancellation>,
    rx: Receiver<WorkerEvent>,
}

#[derive(Clone)]
struct Emitter {
    tx: Sender<WorkerEvent>,
    wake: isize,
}

impl Emitter {
    fn send(&self, event: WorkerEvent) {
        let _ = self.tx.send(event);
        crate::tray_host::post_tray_wake(self.wake);
    }
}

#[derive(Clone)]
struct FlowLog(Option<Arc<BoundedFileLogger>>);

impl FlowLog {
    fn info(&self, msg: &str) {
        if let Some(l) = &self.0 {
            l.info(msg);
        }
    }
    fn warn(&self, msg: &str) {
        if let Some(l) = &self.0 {
            l.warn(&sanitize_local_text(msg));
        }
    }
    fn error(&self, msg: &str) {
        if let Some(l) = &self.0 {
            l.error(&sanitize_local_text(msg));
        }
    }
}

fn check_error(http: Option<UpdateHttpError>, core: &str) -> UpdateError {
    match http {
        Some(UpdateHttpError::Status(403 | 429)) => UpdateError::RateLimit,
        Some(UpdateHttpError::Status(code)) => UpdateError::Server(code),
        Some(UpdateHttpError::Network(_)) => UpdateError::Offline,
        Some(UpdateHttpError::TooLarge | UpdateHttpError::Io(_)) => UpdateError::Malformed,
        Some(UpdateHttpError::UntrustedUrl) => UpdateError::UntrustedUrl,
        Some(UpdateHttpError::Cancelled) | None => {
            UpdateError::from_core(core, UpdateError::Generic)
        }
    }
}

fn download_error(http: Option<UpdateHttpError>, core: &str) -> UpdateError {
    match http {
        Some(UpdateHttpError::Status(code)) => UpdateError::DownloadFailed(code),
        Some(UpdateHttpError::Network(_)) => UpdateError::Interrupted,
        Some(UpdateHttpError::TooLarge) => UpdateError::VerifyFailed,
        Some(UpdateHttpError::UntrustedUrl) => UpdateError::UntrustedUrl,
        Some(UpdateHttpError::Io(_)) => UpdateError::DownloadGeneric,
        Some(UpdateHttpError::Cancelled) | None => {
            UpdateError::from_core(core, UpdateError::DownloadGeneric)
        }
    }
}

/// UI-thread state machine for the updater.
struct UpdateEngine {
    store: Arc<ConfigurationStore>,
    backend: Arc<dyn UpdateBackend>,
    log: FlowLog,
    wake: isize,
    current_version: String,
    experimental: bool,
    coord: Option<Coordinator>,
    active: Option<ActiveOp>,
    queued: Option<OpKind>,
    state: State,
    release: Option<ReleaseInfo>,
    progress: DownloadProgressTracker,
    error: Option<UpdateError>,
    has_checked_on_startup: bool,
    scheduler_active: bool,
    next_check: Option<Instant>,
    schedule_gen: u64,
    /// Schedule generation whose automatic check is waiting for or running in `active`.
    scheduled_run: Option<(u64, UpdateCheckFrequency)>,
    restart_requested: bool,
    changed: bool,
}

impl UpdateEngine {
    fn new(
        store: Arc<ConfigurationStore>,
        backend: Arc<dyn UpdateBackend>,
        log: FlowLog,
        wake: isize,
        current_version: &str,
        experimental: bool,
    ) -> Self {
        let mut coord = Coordinator::new();
        coord.set_experimental_build(experimental);
        Self {
            store,
            backend,
            log,
            wake,
            current_version: current_version.to_owned(),
            experimental,
            coord: Some(coord),
            active: None,
            queued: None,
            state: State::Idle,
            release: None,
            progress: DownloadProgressTracker::new(None),
            error: None,
            has_checked_on_startup: false,
            scheduler_active: false,
            next_check: None,
            schedule_gen: 0,
            scheduled_run: None,
            restart_requested: false,
            changed: false,
        }
    }

    fn settings(&self) -> Settings {
        self.store.read(|cfg| read_update_settings(&cfg.general))
    }

    fn set_state(&mut self, state: State, error: Option<UpdateError>) {
        self.state = state;
        self.error = error;
        self.changed = true;
    }

    fn is_update_available(&self) -> bool {
        self.release.is_some()
            && matches!(
                self.state,
                State::UpdateAvailable
                    | State::Downloading
                    | State::Verifying
                    | State::ReadyToInstall
            )
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            state: self.state,
            current_version: self.current_version.clone(),
            release: self.release.clone(),
            bytes_received: self.progress.bytes_received,
            total_bytes: self.progress.total_bytes,
            speed_bytes_per_sec: self.progress.bytes_per_second,
            eta_seconds: self
                .progress
                .estimated_remaining_secs
                .filter(|s| s.is_finite() && *s >= 0.0)
                .map(|s| s as u64),
            error_message: None,
            error: self.error,
        }
    }

    fn delay(&self, settings: &Settings) -> Option<u64> {
        updater::delay_until_next_auto_check_secs(
            settings,
            self.backend.now_unix(),
            self.has_checked_on_startup,
            &self.current_version,
        )
    }

    fn start_scheduler(&mut self, now: Instant, initial_delay_secs: u64) {
        if self.experimental {
            return;
        }
        self.scheduler_active = true;
        self.reschedule(now, Some(initial_delay_secs));
    }

    fn reschedule(&mut self, now: Instant, initial_delay_secs: Option<u64>) {
        self.schedule_gen = self.schedule_gen.wrapping_add(1);
        self.next_check = None;
        if !self.scheduler_active {
            return;
        }
        let Some(delay) = self.delay(&self.settings()) else {
            return;
        };
        let wait = initial_delay_secs.map_or(delay, |init| init.max(delay));
        self.next_check = Some(now + Duration::from_secs(wait));
    }

    fn finish_scheduled_run(&mut self, now: Instant) {
        let Some((generation, frequency)) = self.scheduled_run.take() else {
            return;
        };
        if frequency == UpdateCheckFrequency::OnStartup
            && matches!(self.state, State::UpToDate | State::UpdateAvailable)
        {
            self.has_checked_on_startup = true;
            if let Some(coord) = self.coord.as_mut() {
                coord.mark_startup_checked();
            }
        }
        if generation != self.schedule_gen || !self.scheduler_active {
            return;
        }
        let next = updater::next_retry_delay_secs(
            &self.settings(),
            self.backend.now_unix(),
            self.has_checked_on_startup,
            &self.current_version,
        );
        self.schedule_gen = self.schedule_gen.wrapping_add(1);
        self.next_check = next.map(|secs| now + Duration::from_secs(secs));
    }

    fn set_frequency(&mut self, frequency: UpdateCheckFrequency, now: Instant) {
        if let Err(err) = self.store.mark_dirty_update(now, |cfg| {
            cfg.general.update_check_frequency = frequency;
        }) {
            self.log
                .error(&format!("Failed to save update check frequency: {err}"));
        }
        self.reschedule(now, None);
    }

    fn run_due_check(&mut self, now: Instant, game_active: bool) {
        if self.next_check.is_none_or(|due| now < due) {
            return;
        }
        let settings = self.settings();
        if self.delay(&settings) != Some(0) {
            self.reschedule(now, None);
            return;
        }
        match self
            .active
            .as_ref()
            .map(|op| (op.kind, op.cancel.is_cancelled()))
        {
            Some((OpKind::Check { .. }, false)) => {
                self.next_check = None;
                self.scheduled_run = Some((self.schedule_gen, settings.frequency));
            }
            Some(_) => {
                // Wait for the running download or install to settle.
                self.next_check = None;
                self.scheduled_run = Some((self.schedule_gen, settings.frequency));
                if self.queued.is_none() {
                    self.queued = Some(OpKind::Check {
                        user_initiated: false,
                    });
                }
            }
            None => {
                self.next_check = None;
                self.scheduled_run = Some((self.schedule_gen, settings.frequency));
                self.start_check(false, game_active, now);
            }
        }
    }

    fn request_check(&mut self, game_active: bool, now: Instant) {
        if self.state == State::Installing {
            return;
        }
        if let Some(op) = self.active.as_ref() {
            let joins = matches!(op.kind, OpKind::Check { .. }) && !op.cancel.is_cancelled();
            if !joins && op.kind != OpKind::Install {
                self.queued = Some(OpKind::Check {
                    user_initiated: true,
                });
                if op.cancel.is_cancelled() {
                    self.set_state(State::Checking, None);
                }
            }
            return;
        }
        self.start_check(true, game_active, now);
    }

    fn request_download(&mut self) {
        if self.state == State::Installing {
            return;
        }
        if let Some(op) = self.active.as_ref() {
            let joins = op.kind == OpKind::Download && !op.cancel.is_cancelled();
            if !joins && op.kind != OpKind::Install {
                self.queued = Some(OpKind::Download);
                if op.cancel.is_cancelled() {
                    self.begin_download_view();
                }
            }
            return;
        }
        self.start_download();
    }

    fn begin_download_view(&mut self) {
        let total = self.release.as_ref().and_then(|r| r.asset_size_bytes);
        self.progress = DownloadProgressTracker::new(total);
        self.set_state(State::Downloading, None);
    }

    fn cancel(&mut self) {
        let Some(op) = self.active.as_ref() else {
            return;
        };
        if op.kind == OpKind::Install || self.state == State::Installing {
            return;
        }
        op.cancel.cancel();
        if self.queued.is_some_and(|q| {
            q != OpKind::Check {
                user_initiated: false,
            }
        }) {
            self.queued = None;
        }
        self.set_state(State::Cancelled, None);
    }

    fn dismiss(&mut self, now: Instant) {
        let Some(release) = self.release.as_ref() else {
            return;
        };
        let version = release.version.format_display();
        if let Err(err) = self.store.mark_dirty_update(now, |cfg| {
            cfg.general.skipped_update_version = SparseField::Value(version);
        }) {
            self.log
                .error(&format!("Failed to persist skipped update version: {err}"));
        }
    }

    fn spawn(
        &mut self,
        kind: OpKind,
        failure: UpdateError,
        work: impl FnOnce(Coordinator, Arc<UpdateCancellation>, Emitter) -> WorkerResult
        + Send
        + 'static,
    ) -> bool {
        let Some(coord) = self.coord.take() else {
            return false;
        };
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(UpdateCancellation::default());
        let worker_cancel = Arc::clone(&cancel);
        let emitter = Emitter {
            tx,
            wake: self.wake,
        };
        let spawned = std::thread::Builder::new()
            .name("preysense-update".to_owned())
            .spawn(move || {
                let result = work(coord, worker_cancel, emitter.clone());
                emitter.send(WorkerEvent::Done(Box::new(result)));
            });
        if let Err(err) = spawned {
            self.log
                .error(&format!("Could not start the update worker: {err}"));
            self.reset_after_worker_loss(failure);
            return false;
        }
        self.active = Some(ActiveOp { kind, cancel, rx });
        true
    }

    fn reset_after_worker_loss(&mut self, failure: UpdateError) {
        let mut coord = Coordinator::new();
        coord.set_experimental_build(self.experimental);
        if self.has_checked_on_startup {
            coord.mark_startup_checked();
        }
        coord.fail_with("Update worker stopped unexpectedly.");
        self.coord = Some(coord);
        self.active = None;
        self.queued = None;
        self.release = None;
        self.set_state(State::Failed, Some(failure));
    }

    fn start_check(&mut self, user_initiated: bool, game_active: bool, now: Instant) {
        if self.experimental {
            self.set_state(State::Failed, Some(UpdateError::Experimental));
            self.finish_scheduled_run(now);
            return;
        }
        if self.state == State::Installing {
            self.finish_scheduled_run(now);
            return;
        }
        let backend = Arc::clone(&self.backend);
        let log = self.log.clone();
        let version = self.current_version.clone();
        let mut settings = self.settings();
        self.set_state(State::Checking, None);
        let started = self.spawn(
            OpKind::Check { user_initiated },
            UpdateError::Generic,
            move |mut coord, cancel, _| {
                let mut transport =
                    TransportSlot(backend.transport(Arc::clone(&cancel), None, Box::new(|_| {})));
                let checked_at = backend.now_unix();
                // Clear the previous timestamp so a successful check is always observable.
                let previous = settings.last_update_check_utc.take();
                let state = if user_initiated {
                    coord.check_now_cancellable(
                        &mut transport,
                        &version,
                        &mut settings,
                        checked_at,
                        true,
                        Some(cancel.flag()),
                    )
                } else {
                    settings.last_update_check_utc = previous;
                    let outcome = coord.check_on_startup_cancellable(
                        &mut transport,
                        &version,
                        &mut settings,
                        checked_at,
                        game_active,
                        Some(cancel.flag()),
                    );
                    match &outcome {
                        StartupCheckOutcome::IndicatorOnlyGameSession { tag_name } => {
                            log.info(&format!(
                                "Update {tag_name} detected during active game session; indicator only."
                            ));
                        }
                        StartupCheckOutcome::UpdateAvailableIndicator { tag_name } => {
                            log.info(&format!(
                                "Update {tag_name} available; waiting for explicit user action."
                            ));
                        }
                        _ => {}
                    }
                    if outcome == StartupCheckOutcome::SkippedSchedule || !matches!(
                        coord.state(),
                        State::UpToDate | State::UpdateAvailable
                    ) {
                        settings.last_update_check_utc = None;
                    }
                    coord.state()
                };
                let error = (state == State::Failed).then(|| {
                    let core = coord.last_error().unwrap_or_default();
                    log.warn(&format!("Update check failed: {core}"));
                    check_error(transport.0.http_error(), core)
                });
                WorkerResult {
                    coord,
                    error,
                    checked_at: settings.last_update_check_utc,
                    installer: None,
                }
            },
        );
        if !started {
            self.finish_scheduled_run(now);
        }
    }

    fn start_download(&mut self) {
        if self.experimental {
            self.set_state(State::Failed, Some(UpdateError::Experimental));
            return;
        }
        let backend = Arc::clone(&self.backend);
        let log = self.log.clone();
        self.begin_download_view();
        self.spawn(
            OpKind::Download,
            UpdateError::DownloadGeneric,
            move |mut coord, cancel, emitter| {
                let Some(release) = coord.available_release().cloned() else {
                    coord.fail_with("No compatible release package was found.");
                    return WorkerResult {
                        coord,
                        error: Some(UpdateError::NoAsset),
                        checked_at: None,
                        installer: None,
                    };
                };
                let fail = |mut coord: Coordinator, error: UpdateError, detail: &str| {
                    log.error(&format!("Update download failed: {detail}"));
                    coord.fail_with(detail);
                    WorkerResult {
                        coord,
                        error: Some(error),
                        checked_at: None,
                        installer: None,
                    }
                };
                if !crate::update_policy::is_trusted_github_url(&release.download_url) {
                    return fail(
                        coord,
                        UpdateError::UntrustedUrl,
                        "Release download URL is not from a trusted GitHub HTTPS host.",
                    );
                }
                if !release
                    .expected_sha256
                    .as_deref()
                    .is_some_and(updater::is_valid_sha256_hex)
                {
                    return fail(
                        coord,
                        UpdateError::VerifyFailed,
                        "The GitHub release did not provide a valid SHA-256 digest.",
                    );
                }
                let dir = backend.update_dir();
                if let Err(err) = prepare_update_dir(&dir) {
                    return fail(coord, UpdateError::DownloadGeneric, &err);
                }
                let free = match backend.free_bytes(&dir) {
                    Ok(free) => free,
                    Err(err) => return fail(coord, UpdateError::DownloadGeneric, &err),
                };

                let mut tracker = DownloadProgressTracker::new(release.asset_size_bytes);
                let mut started: Option<Instant> = None;
                let observer: Observer = Box::new(move |event| match event {
                    UpdateTransportEvent::ContentLength(len) => {
                        tracker.total_bytes = Some(len);
                        started = Some(Instant::now());
                        emitter.send(WorkerEvent::Progress(tracker.clone()));
                    }
                    UpdateTransportEvent::Received(bytes) => {
                        let start = *started.get_or_insert_with(Instant::now);
                        if tracker.record(bytes, start.elapsed().as_millis() as u64) {
                            emitter.send(WorkerEvent::Progress(tracker.clone()));
                        }
                    }
                    UpdateTransportEvent::Verifying => emitter.send(WorkerEvent::Verifying),
                });
                let mut transport = TransportSlot(backend.transport(
                    Arc::clone(&cancel),
                    release.asset_size_bytes,
                    observer,
                ));
                let result = coord.download_and_verify_cancellable(
                    &mut transport,
                    &dir,
                    &release.version.safe_executable_name(),
                    Some(free),
                    true,
                    Some(cancel.flag()),
                );
                let error = match result {
                    Err(detail) if coord.state() != State::Cancelled => {
                        log.warn(&format!("Update download failed: {detail}"));
                        Some(download_error(transport.0.http_error(), &detail))
                    }
                    _ => None,
                };
                WorkerResult {
                    coord,
                    error,
                    checked_at: None,
                    installer: None,
                }
            },
        );
    }

    fn request_install(&mut self, game_active: bool, shutdown_ready: bool) {
        if self.active.is_some() || self.state == State::Installing {
            return;
        }
        if self.state != State::ReadyToInstall {
            self.set_state(self.state, Some(UpdateError::NotReady));
            return;
        }
        if game_active {
            self.set_state(State::ReadyToInstall, Some(UpdateError::GameActive));
            return;
        }
        if !shutdown_ready {
            self.set_state(State::ReadyToInstall, Some(UpdateError::Shutdown));
            return;
        }
        let backend = Arc::clone(&self.backend);
        let store = Arc::clone(&self.store);
        let log = self.log.clone();
        self.set_state(State::ReadyToInstall, None);
        self.spawn(
            OpKind::Install,
            UpdateError::InstallLaunch,
            move |mut coord, _, _| {
                let preconditions = InstallPreconditions {
                    is_game_session_active: false,
                    current_exe_path: backend.current_exe(),
                    config_flushed: false,
                    shutdown_ready: true,
                };
                let mut installer = None;
                let result = coord.prepare_install_with_flush(
                    &preconditions,
                    || match store.flush() {
                        Ok(_) => true,
                        Err(err) => {
                            log.error(&format!("Configuration flush before update failed: {err}"));
                            false
                        }
                    },
                    |source, target, digest| {
                        installer = Some(backend.launch(source, target, digest)?);
                        Ok(())
                    },
                );
                let error = result.err().map(|detail| {
                    log.warn(&format!("Update installation did not start: {detail}"));
                    let fallback = if coord.state() == State::Failed {
                        UpdateError::InstallLaunch
                    } else {
                        UpdateError::VerifyFailed
                    };
                    UpdateError::from_core(&detail, fallback)
                });
                if error.is_some()
                    && let Some(mut pending) = installer.take()
                {
                    pending.abort();
                }
                WorkerResult {
                    coord,
                    error,
                    checked_at: None,
                    installer,
                }
            },
        );
    }

    fn poll(&mut self, now: Instant, game_active: bool, shutdown_ready: bool) {
        while let Some(op) = self.active.as_ref() {
            let cancelled = op.cancel.is_cancelled();
            match op.rx.try_recv() {
                Ok(WorkerEvent::Progress(progress)) => {
                    if !cancelled {
                        self.progress = progress;
                        self.changed = true;
                    }
                }
                Ok(WorkerEvent::Verifying) => {
                    if !cancelled {
                        self.set_state(State::Verifying, None);
                    }
                }
                Ok(WorkerEvent::Done(result)) => {
                    let kind = op.kind;
                    self.active = None;
                    self.complete(kind, *result, cancelled, now, game_active, shutdown_ready);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let failure = match op.kind {
                        OpKind::Check { .. } => UpdateError::Generic,
                        OpKind::Download => UpdateError::DownloadGeneric,
                        OpKind::Install => UpdateError::InstallLaunch,
                    };
                    self.log.error("Update worker stopped unexpectedly.");
                    self.reset_after_worker_loss(failure);
                    self.finish_scheduled_run(now);
                }
            }
        }
        self.run_due_check(now, game_active);
    }

    fn complete(
        &mut self,
        kind: OpKind,
        mut result: WorkerResult,
        cancelled: bool,
        now: Instant,
        game_active: bool,
        shutdown_ready: bool,
    ) {
        if let Some(checked_at) = result.checked_at {
            let stamp = format_timestamp(checked_at);
            let version = self.current_version.clone();
            if let Err(err) = self.store.mark_dirty_update(now, |cfg| {
                cfg.general.last_update_check_utc = SparseField::Value(stamp);
                cfg.general.last_update_check_version = SparseField::Value(version);
            }) {
                self.log
                    .error(&format!("Failed to record update check timestamp: {err}"));
            }
        }

        if cancelled && kind != OpKind::Install {
            result.coord.mark_cancelled();
            result.error = None;
        }
        if kind == OpKind::Install
            && let Some(mut installer) = result.installer.take()
        {
            let blocked = if game_active {
                Some(UpdateError::GameActive)
            } else if !shutdown_ready || result.coord.state() != State::ReadyToInstall {
                Some(UpdateError::Shutdown)
            } else if result.coord.downloaded_path().is_none() {
                Some(UpdateError::VerifyFailed)
            } else {
                None
            };
            if let Some(error) = blocked {
                installer.abort();
                result.error = Some(error);
            } else if !result.coord.mark_installing() {
                let detail = "Update coordinator refused transition to Installing.".to_owned();
                installer.abort();
                self.log.error(&detail);
                result.coord.fail_with(&detail);
                result.error = Some(UpdateError::InstallLaunch);
            } else if let Err(detail) = installer.authorize() {
                installer.abort();
                self.log.error(&detail);
                // `Coordinator` cannot leave `Installing` once entered; replace it with a
                // fresh failed coordinator so Retry/Check remain usable after authorize failure.
                let mut rolled_back = Coordinator::new();
                rolled_back.set_experimental_build(self.experimental);
                if self.has_checked_on_startup || result.coord.has_checked_on_startup() {
                    rolled_back.mark_startup_checked();
                }
                rolled_back.fail_with(&detail);
                result.coord = rolled_back;
                result.error = Some(UpdateError::InstallLaunch);
            } else {
                self.restart_requested = true;
                self.scheduler_active = false;
                self.next_check = None;
                self.scheduled_run = None;
                self.queued = None;
            }
        }

        let state = result.coord.state();
        self.has_checked_on_startup |= result.coord.has_checked_on_startup();
        self.release = result.coord.available_release().map(ReleaseInfo::from);
        if kind == OpKind::Download && state == State::ReadyToInstall {
            self.progress = result.coord.progress().clone();
        }
        self.coord = Some(result.coord);
        self.set_state(state, result.error);

        match kind {
            OpKind::Check { user_initiated } => {
                if self.scheduled_run.is_some() {
                    self.finish_scheduled_run(now);
                } else if user_initiated && result.checked_at.is_some() && self.scheduler_active {
                    self.reschedule(now, None);
                }
            }
            OpKind::Download | OpKind::Install => {}
        }

        if let Some(next) = self.queued.take() {
            match next {
                OpKind::Check {
                    user_initiated: false,
                } => {
                    let settings = self.settings();
                    let current = self
                        .scheduled_run
                        .is_some_and(|(generation, _)| generation == self.schedule_gen);
                    if current && self.scheduler_active && self.delay(&settings) == Some(0) {
                        self.start_check(false, game_active, now);
                    } else {
                        self.finish_scheduled_run(now);
                    }
                }
                OpKind::Check {
                    user_initiated: true,
                } => self.start_check(true, game_active, now),
                OpKind::Download => self.start_download(),
                OpKind::Install => {}
            }
        } else if self.scheduled_run.is_some() && self.active.is_none() {
            self.finish_scheduled_run(now);
        }
    }

    fn shutdown(&mut self) {
        self.scheduler_active = false;
        self.next_check = None;
        self.scheduled_run = None;
        self.queued = None;
        if let Some(op) = self.active.take() {
            op.cancel.cancel();
            // Dropping the receiver discards any pending installer, which aborts it.
        }
    }
}

impl Drop for UpdateEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Updater state owned by `AppRuntimeCore`.
#[derive(Default)]
pub(super) struct UpdateFlow {
    engine: Option<UpdateEngine>,
    simulated: bool,
}

impl std::fmt::Debug for UpdateFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateFlow")
            .field("state", &self.engine.as_ref().map(|e| e.state))
            .field("simulated", &self.simulated)
            .finish()
    }
}

impl AppRuntimeCore {
    fn update_engine(&mut self) -> &mut UpdateEngine {
        let wake = self.tray_hwnd_raw;
        let engine = self.update_flow.engine.get_or_insert_with(|| {
            UpdateEngine::new(
                Arc::clone(&self.store),
                Arc::new(NativeBackend),
                FlowLog(Some(self.log.logger_arc())),
                wake,
                preysense_defs::APP_VERSION,
                cfg!(feature = "experimental"),
            )
        });
        engine.wake = wake;
        engine
    }

    fn update_shutdown_ready(&self) -> bool {
        !self.shut_down && !self.gpu_switch_in_progress()
    }

    /// Starts automatic update checks. Call once after the tray wake handle is set.
    pub(super) fn start_update_scheduler(&mut self) {
        if self.simulate_mode || self.shut_down {
            return;
        }
        self.update_engine()
            .start_scheduler(Instant::now(), STARTUP_CHECK_DELAY_SECS);
    }

    /// Next automatic update check, for the event loop's wait deadline.
    pub(super) fn update_check_deadline(&self) -> Option<Instant> {
        self.update_flow
            .engine
            .as_ref()
            .and_then(|engine| engine.next_check)
    }

    /// Applies finished update work and starts due automatic checks.
    /// Returns `true` once an install has been committed and PreySense should exit.
    pub(super) fn poll_update_flow(&mut self) -> bool {
        if self.update_flow.engine.is_none() || self.shut_down {
            return false;
        }
        let game_active = self.game_session.is_active();
        let shutdown_ready = self.update_shutdown_ready();
        let engine = self.update_engine();
        engine.poll(Instant::now(), game_active, shutdown_ready);
        let restart = engine.restart_requested;
        self.publish_update_state();
        restart
    }

    /// Cancels update work during application shutdown.
    pub(super) fn shutdown_update_flow(&mut self) {
        if let Some(engine) = self.update_flow.engine.as_mut() {
            engine.shutdown();
        }
    }

    /// Current contents for the update window.
    pub(super) fn update_snapshot(&self) -> Snapshot {
        if let Some(engine) = self.update_flow.engine.as_ref() {
            return engine.snapshot();
        }
        Snapshot {
            state: if self.update_flow.simulated {
                State::UpToDate
            } else {
                State::Idle
            },
            ..Snapshot::default()
        }
    }

    fn publish_update_state(&mut self) {
        let Some(engine) = self.update_flow.engine.as_mut() else {
            return;
        };
        if !std::mem::take(&mut engine.changed) {
            return;
        }
        let available = engine.is_update_available();
        if let Some(win) = self.windows.update.as_ref() {
            let snapshot = engine.snapshot();
            let relayout = win.with_view_mut(|v| {
                let relayout = v.snapshot.state != snapshot.state
                    || v.snapshot.error != snapshot.error
                    || v.snapshot.total_bytes.is_some() != snapshot.total_bytes.is_some()
                    || v.snapshot.release.as_ref().map(|r| &r.tag_name)
                        != snapshot.release.as_ref().map(|r| &r.tag_name);
                v.set_snapshot(snapshot);
                relayout
            });
            if relayout {
                win.sync_height_to_content();
            }
            win.invalidate();
        }
        if self.state.update_available != available {
            self.state.update_available = available;
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            self.sync_open_window_snapshots(WindowSurfaceId::Settings);
        }
    }

    /// Handles every update-related `ViewAction`. Returns `false` for other actions.
    pub(super) fn handle_update_action(&mut self, action: &ViewAction) -> bool {
        let now = Instant::now();
        match action {
            ViewAction::SetUpdateCheckFrequency(frequency) => {
                let frequency = *frequency;
                if self.simulate_mode {
                    let _ = self.store.mark_dirty_update(now, |cfg| {
                        cfg.general.update_check_frequency = frequency;
                    });
                } else {
                    self.update_engine().set_frequency(frequency, now);
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::CheckForUpdates => {
                let opened = self.windows.update.is_none();
                if opened
                    && matches!(
                        self.update_snapshot().state,
                        State::Idle | State::UpToDate | State::Failed | State::Cancelled
                    )
                {
                    self.check_for_updates_now(now);
                }
                self.open_window(WindowSurfaceId::Update);
            }
            ViewAction::UpdateCheckNow => self.check_for_updates_now(now),
            ViewAction::UpdateRetry => {
                let retry_download = self
                    .update_flow
                    .engine
                    .as_ref()
                    .is_some_and(|e| e.state == State::Cancelled && e.release.is_some());
                if retry_download {
                    self.update_engine().request_download();
                } else {
                    self.check_for_updates_now(now);
                }
            }
            ViewAction::UpdateDownload => {
                if !self.simulate_mode {
                    self.update_engine().request_download();
                }
            }
            ViewAction::UpdateInstallAndRestart => {
                if !self.simulate_mode {
                    let game_active = self.game_session.is_active();
                    let ready = self.update_shutdown_ready();
                    self.update_engine().request_install(game_active, ready);
                }
            }
            ViewAction::UpdateCancel => {
                if let Some(engine) = self.update_flow.engine.as_mut() {
                    engine.cancel();
                }
            }
            ViewAction::UpdateLater | ViewAction::UpdateSkipVersion(_) => {
                if let Some(engine) = self.update_flow.engine.as_mut()
                    && (engine.state == State::UpdateAvailable
                        || matches!(action, ViewAction::UpdateSkipVersion(_)))
                {
                    engine.dismiss(now);
                }
                self.windows
                    .close_surface(WindowSurfaceId::Update, &mut self.state.window_coordinator);
            }
            _ => return false,
        }
        self.publish_update_state();
        true
    }

    fn check_for_updates_now(&mut self, now: Instant) {
        if self.simulate_mode {
            self.update_flow.simulated = true;
            self.sync_open_window_snapshots(WindowSurfaceId::Update);
            return;
        }
        let game_active = self.game_session.is_active();
        self.update_engine().request_check(game_active, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, AtomicUsize};

    const NOW: i64 = 1_796_126_400;

    #[derive(Default)]
    struct Fake {
        dir: PathBuf,
        json: Mutex<String>,
        payload: Mutex<Vec<u8>>,
        check_failure: Mutex<Option<UpdateHttpError>>,
        download_failure: Mutex<Option<UpdateHttpError>>,
        launch_failure: Mutex<Option<String>>,
        hold_check: AtomicBool,
        hold_download: AtomicBool,
        checks: AtomicUsize,
        downloads: AtomicUsize,
        launches: AtomicUsize,
        authorized: Arc<AtomicUsize>,
        aborted: Arc<AtomicUsize>,
        clock: AtomicI64,
        free: Mutex<Option<u64>>,
    }

    struct FakeTransport {
        fake: Arc<Fake>,
        cancel: Arc<UpdateCancellation>,
        observer: Observer,
        error: Option<UpdateHttpError>,
    }

    impl FakeTransport {
        fn hold(&self, flag: &AtomicBool) -> Result<(), String> {
            while flag.load(Ordering::SeqCst) {
                if self.cancel.is_cancelled() {
                    return Err("cancelled".into());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        }

        fn fail(&mut self, err: UpdateHttpError) -> String {
            let msg = err.to_string();
            self.error = Some(err);
            msg
        }
    }

    impl UpdateTransport for FakeTransport {
        fn fetch_latest_release_json(&mut self) -> Result<String, String> {
            self.fake.checks.fetch_add(1, Ordering::SeqCst);
            self.hold(&self.fake.hold_check)?;
            let failure = self.fake.check_failure.lock().unwrap().clone();
            if let Some(err) = failure {
                return Err(self.fail(err));
            }
            Ok(self.fake.json.lock().unwrap().clone())
        }

        fn download_to_path(&mut self, _url: &str, dest: &Path) -> Result<u64, String> {
            self.fake.downloads.fetch_add(1, Ordering::SeqCst);
            let payload = self.fake.payload.lock().unwrap().clone();
            (self.observer)(UpdateTransportEvent::ContentLength(payload.len() as u64));
            std::fs::write(dest, &payload).map_err(|e| e.to_string())?;
            (self.observer)(UpdateTransportEvent::Received(payload.len() as u64));
            self.hold(&self.fake.hold_download)?;
            let failure = self.fake.download_failure.lock().unwrap().clone();
            if let Some(err) = failure {
                return Err(self.fail(err));
            }
            Ok(payload.len() as u64)
        }

        fn sha256_hex_file(&mut self, _path: &Path) -> Result<String, String> {
            Err("inline verification expected".into())
        }

        fn on_verifying(&mut self) {
            (self.observer)(UpdateTransportEvent::Verifying);
        }
    }

    impl FlowTransport for FakeTransport {
        fn http_error(&self) -> Option<UpdateHttpError> {
            self.error.clone()
        }
    }

    struct FakeInstaller {
        authorized: Arc<AtomicUsize>,
        aborted: Arc<AtomicUsize>,
        done: bool,
    }

    impl PendingInstaller for FakeInstaller {
        fn authorize(&mut self) -> Result<(), String> {
            self.done = true;
            self.authorized.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn abort(&mut self) {
            if !self.done {
                self.done = true;
                self.aborted.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl Drop for FakeInstaller {
        fn drop(&mut self) {
            self.abort();
        }
    }

    struct FakeBackend(Arc<Fake>);

    impl UpdateBackend for FakeBackend {
        fn transport(
            &self,
            cancel: Arc<UpdateCancellation>,
            _expected: Option<u64>,
            observer: Observer,
        ) -> Box<dyn FlowTransport> {
            Box::new(FakeTransport {
                fake: Arc::clone(&self.0),
                cancel,
                observer,
                error: None,
            })
        }
        fn update_dir(&self) -> PathBuf {
            self.0.dir.join("PreySense-Update")
        }
        fn free_bytes(&self, _dir: &Path) -> Result<u64, String> {
            Ok(self.0.free.lock().unwrap().unwrap_or(1 << 30))
        }
        fn current_exe(&self) -> PathBuf {
            self.0.dir.join("PreySense.exe")
        }
        fn launch(
            &self,
            source: &Path,
            _target: &Path,
            digest: &str,
        ) -> Result<Box<dyn PendingInstaller>, String> {
            assert!(source.is_file());
            assert!(updater::is_valid_sha256_hex(digest));
            if let Some(err) = self.0.launch_failure.lock().unwrap().clone() {
                return Err(err);
            }
            self.0.launches.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeInstaller {
                authorized: Arc::clone(&self.0.authorized),
                aborted: Arc::clone(&self.0.aborted),
                done: false,
            }))
        }
        fn now_unix(&self) -> i64 {
            self.0.clock.load(Ordering::SeqCst)
        }
    }

    fn payload() -> Vec<u8> {
        let mut bytes = vec![0x41; 8192];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        bytes
    }

    fn release_json(tag: &str, digest: Option<&str>) -> String {
        let digest = digest
            .map(|d| format!(r#","digest":"sha256:{d}""#))
            .unwrap_or_default();
        format!(
            r#"{{"tag_name":"{tag}","published_at":"2026-11-30T12:00:00Z","body":"Notes",
            "assets":[{{"name":"PreySense.exe","size":8192,
            "browser_download_url":"https://github.com/hammadzaigham/PreySense/releases/download/{tag}/PreySense.exe"{digest}}}]}}"#
        )
    }

    struct Harness {
        engine: UpdateEngine,
        fake: Arc<Fake>,
        store: Arc<ConfigurationStore>,
        t0: Instant,
    }

    impl Harness {
        fn new(tag: &str, frequency: UpdateCheckFrequency) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "preysense_update_flow_{tag}_{}_{}",
                std::process::id(),
                now_ns()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("PreySense.exe"), b"MZ").unwrap();
            let (store, _) = ConfigurationStore::open(dir.join("preysense.json")).unwrap();
            let store = Arc::new(store);
            store
                .mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.update_check_frequency = frequency;
                })
                .unwrap();
            let bytes = payload();
            let fake = Arc::new(Fake {
                dir,
                json: Mutex::new(release_json(
                    "v4.0.1",
                    Some(&updater::sha256_hex_bytes(&bytes)),
                )),
                payload: Mutex::new(bytes),
                clock: AtomicI64::new(NOW),
                ..Fake::default()
            });
            let engine = UpdateEngine::new(
                Arc::clone(&store),
                Arc::new(FakeBackend(Arc::clone(&fake))),
                FlowLog(None),
                0,
                "4.0.0",
                false,
            );
            Self {
                engine,
                fake,
                store,
                t0: Instant::now(),
            }
        }

        fn settle(&mut self, now: Instant) {
            self.settle_with(now, false, true);
        }

        fn settle_with(&mut self, now: Instant, game: bool, ready: bool) {
            let limit = Instant::now() + Duration::from_secs(10);
            loop {
                self.engine.poll(now, game, ready);
                if self.engine.active.is_none() {
                    return;
                }
                assert!(Instant::now() < limit, "update worker did not finish");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn wait_for(&self, counter: &AtomicUsize, value: usize) {
            let limit = Instant::now() + Duration::from_secs(10);
            while counter.load(Ordering::SeqCst) < value {
                assert!(Instant::now() < limit, "worker did not start");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn settings(&self) -> Settings {
            self.store.read(|cfg| read_update_settings(&cfg.general))
        }

        fn ready(&mut self) {
            let t0 = self.t0;
            self.engine.request_check(false, t0);
            self.settle(t0);
            assert_eq!(self.engine.state, State::UpdateAvailable);
            self.engine.request_download();
            self.settle(t0);
            assert_eq!(self.engine.state, State::ReadyToInstall);
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.fake.hold_check.store(false, Ordering::SeqCst);
            self.fake.hold_download.store(false, Ordering::SeqCst);
            self.engine.shutdown();
            let _ = std::fs::remove_dir_all(&self.fake.dir);
        }
    }

    #[test]
    fn daily_scheduler_checks_once_records_time_and_only_indicates() {
        let mut h = Harness::new("daily", UpdateCheckFrequency::Daily);
        let t0 = h.t0;
        h.engine.start_scheduler(t0, STARTUP_CHECK_DELAY_SECS);
        h.engine.poll(t0, false, true);
        assert!(h.engine.active.is_none());
        let due = t0 + Duration::from_secs(STARTUP_CHECK_DELAY_SECS);
        assert_eq!(h.engine.next_check, Some(due));
        h.settle(due);
        assert_eq!(h.fake.checks.load(Ordering::SeqCst), 1);
        assert_eq!(h.fake.downloads.load(Ordering::SeqCst), 0);
        assert!(h.engine.is_update_available());
        let settings = h.settings();
        assert_eq!(settings.last_update_check_utc, Some(NOW));
        assert_eq!(settings.last_update_check_version.as_deref(), Some("4.0.0"));
        assert_eq!(h.engine.next_check, Some(due + Duration::from_secs(86_400)));
    }

    #[test]
    fn startup_and_never_frequencies_and_retry_are_honored() {
        let mut h = Harness::new("startup", UpdateCheckFrequency::Never);
        let t0 = h.t0;
        h.engine.start_scheduler(t0, 0);
        assert_eq!(h.engine.next_check, None);
        h.settle(t0);
        assert_eq!(h.fake.checks.load(Ordering::SeqCst), 0);

        *h.fake.check_failure.lock().unwrap() = Some(UpdateHttpError::Network("offline".into()));
        h.engine.set_frequency(UpdateCheckFrequency::OnStartup, t0);
        h.settle(t0);
        assert_eq!(h.engine.state, State::Failed);
        assert_eq!(h.engine.error, Some(UpdateError::Offline));
        assert_eq!(h.settings().last_update_check_utc, None);
        let retry = t0 + Duration::from_secs(updater::FAILED_CHECK_RETRY_DELAY_SECS);
        assert_eq!(h.engine.next_check, Some(retry));

        *h.fake.check_failure.lock().unwrap() = None;
        h.settle(retry);
        assert_eq!(h.engine.state, State::UpdateAvailable);
        assert_eq!(h.engine.next_check, None);
        h.engine
            .set_frequency(UpdateCheckFrequency::OnStartup, retry);
        assert_eq!(h.engine.next_check, None);
    }

    #[test]
    fn skipped_version_is_hidden_from_automatic_checks_only() {
        let mut h = Harness::new("skip", UpdateCheckFrequency::Weekly);
        let t0 = h.t0;
        h.engine.request_check(false, t0);
        h.settle(t0);
        h.engine.dismiss(t0);
        assert_eq!(
            h.settings().skipped_update_version.as_deref(),
            Some("4.0.1")
        );

        h.fake.clock.store(NOW + 7 * 86_400, Ordering::SeqCst);
        h.engine.start_scheduler(t0, 0);
        h.settle(t0);
        assert_eq!(h.engine.state, State::UpToDate);
        assert!(!h.engine.is_update_available());

        h.engine.request_check(false, t0);
        h.settle(t0);
        assert_eq!(h.engine.state, State::UpdateAvailable);
    }

    #[test]
    fn concurrent_checks_share_one_request_and_report_rate_limits() {
        let mut h = Harness::new("join", UpdateCheckFrequency::Daily);
        let t0 = h.t0;
        h.fake.hold_check.store(true, Ordering::SeqCst);
        *h.fake.check_failure.lock().unwrap() = Some(UpdateHttpError::Status(429));
        h.engine.request_check(false, t0);
        h.wait_for(&h.fake.checks, 1);
        h.engine.request_check(false, t0);
        h.engine.start_scheduler(t0, 0);
        h.engine.poll(t0, false, true);
        h.fake.hold_check.store(false, Ordering::SeqCst);
        h.settle(t0);
        assert_eq!(h.fake.checks.load(Ordering::SeqCst), 1);
        assert_eq!(h.engine.error, Some(UpdateError::RateLimit));
        assert_eq!(
            h.engine.next_check,
            Some(t0 + Duration::from_secs(updater::FAILED_CHECK_RETRY_DELAY_SECS))
        );
    }

    #[test]
    fn cancelled_download_cleans_up_and_can_be_retried() {
        let mut h = Harness::new("cancel", UpdateCheckFrequency::Never);
        let t0 = h.t0;
        h.engine.request_check(false, t0);
        h.settle(t0);
        h.fake.hold_download.store(true, Ordering::SeqCst);
        h.engine.request_download();
        h.wait_for(&h.fake.downloads, 1);
        h.engine.cancel();
        assert_eq!(h.engine.state, State::Cancelled);
        h.settle(t0);
        assert_eq!(h.engine.state, State::Cancelled);
        assert!(h.engine.release.is_some());
        let part = h
            .fake
            .dir
            .join("PreySense-Update")
            .join("PreySense-4.0.1.exe.part");
        assert!(!part.exists());

        h.fake.hold_download.store(false, Ordering::SeqCst);
        h.engine.request_download();
        h.settle(t0);
        assert_eq!(h.engine.state, State::ReadyToInstall);
        assert_eq!(h.engine.snapshot().bytes_received, 8192);
    }

    #[test]
    fn retry_queued_behind_a_cancelled_check_runs_afterwards() {
        let mut h = Harness::new("requeue", UpdateCheckFrequency::Never);
        let t0 = h.t0;
        h.fake.hold_check.store(true, Ordering::SeqCst);
        h.engine.request_check(false, t0);
        h.wait_for(&h.fake.checks, 1);
        h.engine.cancel();
        h.engine.request_check(false, t0);
        assert_eq!(h.engine.state, State::Checking);
        h.fake.hold_check.store(false, Ordering::SeqCst);
        h.settle(t0);
        assert_eq!(h.fake.checks.load(Ordering::SeqCst), 2);
        assert_eq!(h.engine.state, State::UpdateAvailable);
    }

    #[test]
    fn unverified_or_failed_downloads_never_become_installable() {
        let mut h = Harness::new("verify", UpdateCheckFrequency::Never);
        let t0 = h.t0;
        *h.fake.json.lock().unwrap() = release_json("v4.0.1", None);
        h.engine.request_check(false, t0);
        h.settle(t0);
        assert!(h.engine.is_update_available());
        h.engine.request_download();
        h.settle(t0);
        assert_eq!(h.engine.error, Some(UpdateError::VerifyFailed));
        assert_eq!(h.fake.downloads.load(Ordering::SeqCst), 0);

        let good = updater::sha256_hex_bytes(&payload());
        *h.fake.json.lock().unwrap() = release_json("v4.0.1", Some(&good));
        h.engine.request_check(false, t0);
        h.settle(t0);

        *h.fake.free.lock().unwrap() = Some(1024);
        h.engine.request_download();
        h.settle(t0);
        assert_eq!(h.engine.error, Some(UpdateError::DiskSpace));
        *h.fake.free.lock().unwrap() = None;

        *h.fake.download_failure.lock().unwrap() = Some(UpdateHttpError::Status(404));
        h.engine.request_download();
        h.settle(t0);
        assert_eq!(h.engine.error, Some(UpdateError::DownloadFailed(404)));
        *h.fake.download_failure.lock().unwrap() = None;

        h.fake.payload.lock().unwrap()[100] ^= 0xFF;
        h.engine.request_download();
        h.settle(t0);
        assert_eq!(h.engine.state, State::Failed);
        assert_eq!(h.engine.error, Some(UpdateError::VerifyFailed));
        h.engine.request_install(false, true);
        assert!(h.engine.active.is_none());
        assert_eq!(h.fake.launches.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn install_rechecks_preconditions_and_commits_restart_once() {
        let mut h = Harness::new("install", UpdateCheckFrequency::Never);
        let t0 = h.t0;
        h.ready();

        h.engine.request_install(true, true);
        assert_eq!(h.engine.error, Some(UpdateError::GameActive));
        h.engine.request_install(false, false);
        assert_eq!(h.engine.error, Some(UpdateError::Shutdown));
        assert_eq!(h.fake.launches.load(Ordering::SeqCst), 0);

        // A game that starts while the installer is being prepared aborts it.
        h.engine.request_install(false, true);
        h.settle_with(t0, true, true);
        assert_eq!(h.engine.state, State::ReadyToInstall);
        assert_eq!(h.engine.error, Some(UpdateError::GameActive));
        assert_eq!(h.fake.aborted.load(Ordering::SeqCst), 1);
        assert!(!h.engine.restart_requested);

        *h.fake.launch_failure.lock().unwrap() =
            Some(updater::ELEVATION_CANCELLED_ERROR.to_owned());
        h.engine.request_install(false, true);
        h.settle(t0);
        assert_eq!(h.engine.state, State::ReadyToInstall);
        assert_eq!(h.engine.error, Some(UpdateError::ElevationCancelled));
        *h.fake.launch_failure.lock().unwrap() = None;

        let downloaded = h
            .fake
            .dir
            .join("PreySense-Update")
            .join("PreySense-4.0.1.exe");
        let mut tampered = payload();
        tampered[10] ^= 1;
        std::fs::write(&downloaded, tampered).unwrap();
        h.engine.request_install(false, true);
        h.settle(t0);
        assert_eq!(h.engine.error, Some(UpdateError::VerifyFailed));
        assert_eq!(h.fake.launches.load(Ordering::SeqCst), 1);
        std::fs::write(&downloaded, payload()).unwrap();

        h.engine.request_install(false, true);
        h.settle(t0);
        assert_eq!(h.engine.state, State::Installing);
        assert!(h.engine.restart_requested);
        assert_eq!(h.fake.authorized.load(Ordering::SeqCst), 1);
        h.engine.cancel();
        h.engine.request_check(false, t0);
        assert_eq!(h.engine.state, State::Installing);
        assert!(h.fake.dir.join("preysense.json").is_file());
    }

    #[test]
    fn failed_installer_launch_keeps_the_app_running() {
        let mut h = Harness::new("launch", UpdateCheckFrequency::Never);
        let t0 = h.t0;
        h.ready();
        *h.fake.launch_failure.lock().unwrap() = Some("spawn failed".into());
        h.engine.request_install(false, true);
        h.settle(t0);
        assert_eq!(h.engine.state, State::Failed);
        assert_eq!(h.engine.error, Some(UpdateError::InstallLaunch));
        assert!(!h.engine.restart_requested);
    }

    #[test]
    fn experimental_builds_disable_updates() {
        let mut h = Harness::new("experimental", UpdateCheckFrequency::Daily);
        h.engine.experimental = true;
        let t0 = h.t0;
        h.engine.start_scheduler(t0, 0);
        assert_eq!(h.engine.next_check, None);
        h.engine.request_check(false, t0);
        assert_eq!(h.engine.error, Some(UpdateError::Experimental));
        assert_eq!(h.fake.checks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn encodes_powershell_commands_as_utf16_base64() {
        assert_eq!(encode_command("a"), "YQA=");
        assert_eq!(encode_command("ab"), "YQBiAA==");
        assert_eq!(encode_command("abc"), "YQBiAGMA");
        assert!(system_directory().unwrap().is_absolute());
    }
}
