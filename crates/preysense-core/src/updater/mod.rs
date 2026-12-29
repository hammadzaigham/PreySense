//! Update lifecycle coordinator, release parser, scheduler policy, download
//! progress/ETA tracker, cancellation cleanup, inline FIPS 180-4 SHA-256
//! verifier, and installer launch policy matching
//! `PreySense.Frontend/Services/UpdateCheckService.cs`.
//!
//! Transport, disk space, game-session state, config flush, and installer
//! launch are all injected so unit tests perform zero network or process I/O.

pub mod sha256;

pub use sha256::{Sha256, is_valid_sha256_hex, sha256_bytes, sha256_hex_bytes, sha256_hex_file};

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use preysense_contracts::UpdateCheckFrequency;
use serde_json::Value;

pub const MIN_EXECUTABLE_BYTES: u64 = 4096;
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/hammadzaigham/PreySense/releases/latest";
pub const RELEASES_URL: &str = "https://github.com/hammadzaigham/PreySense/releases";
pub const FAILED_CHECK_RETRY_DELAY_SECS: u64 = 15 * 60;
pub const PROGRESS_REPORT_INTERVAL_MS: u64 = 100;
/// Launch error that leaves a verified package ready to install (Win32 error 1223).
pub const ELEVATION_CANCELLED_ERROR: &str =
    "Administrator permission was cancelled. Your current installation was not changed.";

const TRUSTED_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    UpdateAvailable,
    Downloading,
    Verifying,
    ReadyToInstall,
    Installing,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReleaseVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub revision: u32,
}

impl ReleaseVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut cleaned = raw.trim().trim_start_matches(['v', 'V']);
        if let Some(idx) = cleaned.find(['-', '+']) {
            cleaned = &cleaned[..idx];
        }
        let mut parts = cleaned.split('.');
        let parse_digits = |s: &str| -> Option<u32> {
            (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse().ok())
                .flatten()
        };
        let major: u32 = parse_digits(parts.next()?)?;
        let minor: u32 = parse_digits(parts.next()?)?;
        let patch: u32 = parse_digits(parts.next()?)?;
        let revision: u32 = match parts.next() {
            Some(r) => parse_digits(r)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            revision,
        })
    }

    pub fn format_display(&self) -> String {
        if self.revision == 0 {
            format!("{}.{}.{}", self.major, self.minor, self.patch)
        } else {
            format!(
                "{}.{}.{}.{}",
                self.major, self.minor, self.patch, self.revision
            )
        }
    }

    pub fn safe_executable_name(&self) -> String {
        format!("PreySense-{}.exe", self.format_display())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReleaseInfo {
    pub version: ReleaseVersion,
    pub tag_name: String,
    pub published_at: Option<String>,
    pub html_url: String,
    pub release_notes: String,
    pub asset_name: String,
    pub download_url: String,
    pub asset_size_bytes: Option<u64>,
    pub expected_sha256: Option<String>,
}

impl UpdateReleaseInfo {
    pub fn to_package_spec(&self) -> Option<UpdatePackageSpec> {
        Some(UpdatePackageSpec {
            version_tag: self.tag_name.clone(),
            download_url: self.download_url.clone(),
            expected_size_bytes: self.asset_size_bytes,
            expected_sha256_hex: self.expected_sha256.clone()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedRelease {
    UpToDate,
    UpdateAvailable(UpdateReleaseInfo),
    Malformed(String),
    NoCompatibleAsset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePackageSpec {
    pub version_tag: String,
    pub download_url: String,
    pub expected_size_bytes: Option<u64>,
    pub expected_sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateProgress {
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
}

/// Download progress snapshot including throughput and ETA matching
/// `UpdateCheckService.cs`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadProgressTracker {
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
    pub bytes_per_second: f64,
    pub estimated_remaining_secs: Option<f64>,
    last_report_ms: u64,
}

impl DownloadProgressTracker {
    pub const fn new(total_bytes: Option<u64>) -> Self {
        Self {
            bytes_received: 0,
            total_bytes,
            bytes_per_second: 0.0,
            estimated_remaining_secs: None,
            last_report_ms: 0,
        }
    }

    /// Updates received bytes and returns `true` when the 100 ms reporting
    /// throttle allows publishing a progress notification.
    pub fn record(&mut self, bytes_received: u64, elapsed_ms: u64) -> bool {
        self.bytes_received = bytes_received;
        if elapsed_ms.saturating_sub(self.last_report_ms) < PROGRESS_REPORT_INTERVAL_MS {
            return false;
        }
        self.last_report_ms = elapsed_ms;
        let seconds = (elapsed_ms as f64 / 1000.0).max(0.1);
        self.bytes_per_second = bytes_received as f64 / seconds;
        if let Some(total) = self.total_bytes
            && total > 0
            && self.bytes_per_second > 1024.0
        {
            let remaining = total.saturating_sub(bytes_received) as f64;
            self.estimated_remaining_secs = Some(remaining / self.bytes_per_second);
        }
        true
    }

    pub fn mark_complete(&mut self, final_size_bytes: u64) {
        self.bytes_received = final_size_bytes;
        self.total_bytes = Some(final_size_bytes);
        self.estimated_remaining_secs = Some(0.0);
    }

    pub fn as_basic_progress(&self) -> UpdateProgress {
        UpdateProgress {
            bytes_received: self.bytes_received,
            total_bytes: self.total_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSettings {
    pub frequency: UpdateCheckFrequency,
    pub last_update_check_utc: Option<i64>,
    pub last_update_check_version: Option<String>,
    pub skipped_update_version: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            frequency: UpdateCheckFrequency::Daily,
            last_update_check_utc: None,
            last_update_check_version: None,
            skipped_update_version: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupCheckOutcome {
    SkippedSchedule,
    Failed {
        retry_after_secs: u64,
        error: String,
    },
    Cancelled,
    UpToDate,
    SkippedVersion {
        tag_name: String,
    },
    IndicatorOnlyGameSession {
        tag_name: String,
    },
    UpdateAvailableIndicator {
        tag_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPreconditions {
    pub is_game_session_active: bool,
    pub current_exe_path: PathBuf,
    pub config_flushed: bool,
    pub shutdown_ready: bool,
}

pub trait UpdateTransport {
    fn fetch_latest_release_json(&mut self) -> Result<String, String>;
    fn download_to_path(&mut self, url: &str, dest_part_path: &Path) -> Result<u64, String>;
    fn sha256_hex_file(&mut self, path: &Path) -> Result<String, String>;

    /// Called after the download finishes and before the package is verified.
    fn on_verifying(&mut self) {}
}

/// Validates a trusted GitHub HTTPS URL without userinfo tricks.
pub fn is_trusted_github_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return false;
    }
    let Some(prefix) = trimmed.get(..8) else {
        return false;
    };
    if trimmed.len() <= 8 || !prefix.eq_ignore_ascii_case("https://") {
        return false;
    }
    let rest = &trimmed[8..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if port.is_some_and(|p| p != "443")
        || host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
    {
        return false;
    }
    let host_lower = host.to_ascii_lowercase();
    TRUSTED_HOSTS
        .iter()
        .any(|&trusted| host_lower == trusted || host_lower.ends_with(&format!(".{trusted}")))
}

pub fn auto_check_interval_secs(freq: UpdateCheckFrequency) -> Option<u64> {
    match freq {
        UpdateCheckFrequency::Daily => Some(24 * 60 * 60),
        UpdateCheckFrequency::Weekly => Some(7 * 24 * 60 * 60),
        UpdateCheckFrequency::OnStartup | UpdateCheckFrequency::Never => None,
    }
}

pub fn delay_until_next_auto_check_secs(
    settings: &UpdateSettings,
    now_unix_secs: i64,
    has_checked_on_startup: bool,
    current_version: &str,
) -> Option<u64> {
    match settings.frequency {
        UpdateCheckFrequency::Never => None,
        UpdateCheckFrequency::OnStartup => (!has_checked_on_startup).then_some(0),
        UpdateCheckFrequency::Daily | UpdateCheckFrequency::Weekly => {
            let interval = auto_check_interval_secs(settings.frequency)?;
            let Some(last) = settings.last_update_check_utc else {
                return Some(0);
            };
            if !current_version.trim().is_empty() {
                let prev = settings
                    .last_update_check_version
                    .as_deref()
                    .and_then(ReleaseVersion::parse);
                let curr = ReleaseVersion::parse(current_version);
                if prev.is_none() || curr.is_none() || prev != curr {
                    return Some(0);
                }
            }
            if last > now_unix_secs {
                return Some(0);
            }
            let elapsed =
                u64::try_from(i128::from(now_unix_secs) - i128::from(last)).unwrap_or(u64::MAX);
            Some(interval.saturating_sub(elapsed))
        }
    }
}

/// Computes the next scheduler delay after a check attempt, applying the
/// 15-minute retry delay when a scheduled check fails while due.
pub fn next_retry_delay_secs(
    settings: &UpdateSettings,
    now_unix_secs: i64,
    has_checked_on_startup: bool,
    current_version: &str,
) -> Option<u64> {
    let next = delay_until_next_auto_check_secs(
        settings,
        now_unix_secs,
        has_checked_on_startup,
        current_version,
    )?;
    Some(if next > 0 {
        next
    } else {
        FAILED_CHECK_RETRY_DELAY_SECS
    })
}

/// Disk-space precheck formula from `UpdateCheckService.cs`:
/// `max(asset_size.unwrap_or(64 MiB), 16 MiB) + 32 MiB`.
pub const fn required_download_bytes(asset_size_bytes: Option<u64>) -> u64 {
    const MIB: u64 = 1024 * 1024;
    let base = match asset_size_bytes {
        Some(s) => s,
        None => 64 * MIB,
    };
    let clamped = if base < 16 * MIB { 16 * MIB } else { base };
    clamped.saturating_add(32 * MIB)
}

pub fn parse_release_json(json: &str, current_version_text: &str) -> ParsedRelease {
    let root: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => {
            return ParsedRelease::Malformed(
                "Received invalid release metadata from GitHub.".into(),
            );
        }
    };
    if root.get("draft").and_then(Value::as_bool) == Some(true)
        || root.get("prerelease").and_then(Value::as_bool) == Some(true)
    {
        return ParsedRelease::UpToDate;
    }
    let Some(tag_name) = root
        .get("tag_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return ParsedRelease::Malformed("Release metadata is missing a version tag.".into());
    };
    let (Some(latest), Some(current)) = (
        ReleaseVersion::parse(tag_name),
        ReleaseVersion::parse(current_version_text),
    ) else {
        return ParsedRelease::Malformed("Could not parse the release version.".into());
    };
    if latest <= current {
        return ParsedRelease::UpToDate;
    }

    let html_url = root
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|u| is_trusted_github_url(u))
        .unwrap_or(RELEASES_URL)
        .to_string();
    let published_at = root
        .get("published_at")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let release_notes = root
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let Some(assets) = root.get("assets").and_then(Value::as_array) else {
        return ParsedRelease::NoCompatibleAsset;
    };
    let Some((asset_name, download_url, asset_size_bytes, expected_sha256)) =
        select_compatible_asset(assets)
    else {
        return ParsedRelease::NoCompatibleAsset;
    };
    ParsedRelease::UpdateAvailable(UpdateReleaseInfo {
        version: latest,
        tag_name: tag_name.to_string(),
        published_at,
        html_url,
        release_notes,
        asset_name,
        download_url,
        asset_size_bytes,
        expected_sha256,
    })
}

pub fn select_compatible_asset(
    assets: &[Value],
) -> Option<(String, String, Option<u64>, Option<String>)> {
    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !name.eq_ignore_ascii_case("PreySense.exe") {
            continue;
        }
        let Some(url) = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .filter(|u| is_trusted_github_url(u))
        else {
            continue;
        };
        let size = asset.get("size").and_then(Value::as_u64).filter(|&s| s > 0);
        let sha = asset.get("digest").and_then(Value::as_str).and_then(|d| {
            if d.get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("sha256:"))
            {
                let hex = d[7..].trim().to_ascii_lowercase();
                is_valid_sha256_hex(&hex).then_some(hex)
            } else {
                None
            }
        });
        return Some((name.to_string(), url.to_string(), size, sha));
    }
    None
}

/// Validates downloaded PE file existence, minimum length, optional exact size,
/// `MZ` header signature, and exact SHA-256 digest before promotion.
pub fn verify_downloaded_package(
    path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256_hex: &str,
    computed_sha256_hex: &str,
) -> Result<(), String> {
    if !is_valid_sha256_hex(expected_sha256_hex) {
        return Err("Release did not provide a valid SHA-256 digest.".to_string());
    }
    let meta =
        fs::metadata(path).map_err(|_| "Downloaded package could not be found.".to_string())?;
    if !meta.is_file() || meta.len() < MIN_EXECUTABLE_BYTES {
        return Err("Downloaded package is incomplete or corrupted.".to_string());
    }
    if let Some(expected) = expected_size_bytes
        && meta.len() != expected
    {
        return Err("Downloaded package size does not match the release.".to_string());
    }
    let mut file =
        File::open(path).map_err(|_| "Could not read downloaded package.".to_string())?;
    let mut header = [0u8; 2];
    file.read_exact(&mut header)
        .map_err(|_| "Downloaded file is not a valid Windows executable.".to_string())?;
    if &header != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable.".to_string());
    }
    if !computed_sha256_hex.eq_ignore_ascii_case(expected_sha256_hex) {
        return Err("Downloaded package SHA-256 digest mismatch.".to_string());
    }
    Ok(())
}

/// Verifies a downloaded package using the built-in streaming FIPS 180-4 SHA-256.
pub fn verify_downloaded_package_sha256(
    path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256_hex: &str,
) -> Result<String, String> {
    if !is_valid_sha256_hex(expected_sha256_hex) {
        return Err("Release did not provide a valid SHA-256 digest.".to_string());
    }
    let actual = sha256_hex_file(path)?;
    verify_downloaded_package(path, expected_size_bytes, expected_sha256_hex, &actual)?;
    Ok(actual)
}

/// Builds the portable self-replacement PowerShell script matching
/// `UpdateCheckService.BuildPortableReplaceScript` (string builder only —
/// never executes PowerShell).
pub fn build_portable_replace_script(
    pid: u32,
    source_exe: &str,
    target_exe: &str,
    digest: &str,
    inline: bool,
) -> String {
    // PowerShell treats typographic single quotes as string delimiters too.
    let esc = |s: &str| {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                out.push(c);
            }
            out.push(c);
        }
        out
    };
    let authorize = if inline {
        "if ([Console]::ReadLine() -ne 'install') { exit 2 }"
    } else {
        ""
    };
    let report_error = if inline {
        "Add-Type -AssemblyName System.Windows.Forms\n[void][Windows.Forms.MessageBox]::Show($failure, 'PreySense update failed')"
    } else {
        "[Console]::Error.WriteLine($failure)"
    };
    let owner_expr = if inline {
        "[Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')"
    } else {
        "$identity.User"
    };
    format!(
        r#"$ErrorActionPreference = 'Stop'
$parent = Get-Process -Id {pid} -ErrorAction SilentlyContinue
{authorize}
$source = '{src}'
$target = '{tgt}'
$expected = '{dig}'
if ($null -ne $parent) {{ $parent.WaitForExit() }}
$directory = Join-Path ([IO.Path]::GetDirectoryName($target)) ('.preysense-update-' + [Guid]::NewGuid().ToString('N'))
$staged = Join-Path $directory 'candidate.exe'
$rollback = $staged + '.rollback'
$verified = $null
$originalAccess = $null
$accessSection = [Security.AccessControl.AccessControlSections]::Access
try {{
    $originalAccess = [IO.File]::GetAccessControl($target, $accessSection).GetSecurityDescriptorSddlForm($accessSection)
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    $owner = {owner_expr}
    $acl.SetOwner($owner)
    $rule = [Security.AccessControl.FileSystemAccessRule]::new($owner, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
    $acl.AddAccessRule($rule)
    [void][IO.Directory]::CreateDirectory($directory, $acl)
    [IO.File]::Copy($source, $staged)
    $share = [IO.FileShare]::Read -bor [IO.FileShare]::Delete
    $verified = [IO.File]::Open($staged, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {{ $actual = [BitConverter]::ToString($sha.ComputeHash($verified)).Replace('-', '') }}
    finally {{ $sha.Dispose() }}
    if ($actual -ne $expected) {{ throw 'Staged update checksum verification failed.' }}
    $verified.Dispose()
    $verified = $null
    [IO.File]::Replace($staged, $target, $rollback)
    $installed = [IO.File]::Open($target, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {{
        $sha = [Security.Cryptography.SHA256]::Create()
        try {{ $actual = [BitConverter]::ToString($sha.ComputeHash($installed)).Replace('-', '') }}
        finally {{ $sha.Dispose() }}
        if ($actual -ne $expected) {{ throw 'Installed update checksum verification failed.' }}
        $installedAccess = New-Object Security.AccessControl.FileSecurity
        $installedAccess.SetSecurityDescriptorSddlForm($originalAccess, $accessSection)
        [IO.File]::SetAccessControl($target, $installedAccess)
        Start-Process -FilePath $target -WorkingDirectory ([IO.Path]::GetDirectoryName($target))
    }} finally {{ $installed.Dispose() }}
    Remove-Item -LiteralPath $rollback -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $source -Force -ErrorAction SilentlyContinue
}} catch {{
    $failure = $_.Exception.Message
    try {{
        if ([IO.File]::Exists($rollback)) {{
            [IO.File]::Replace($rollback, $target, [NullString]::Value)
            $restoredAccess = New-Object Security.AccessControl.FileSecurity
            $restoredAccess.SetSecurityDescriptorSddlForm($originalAccess, $accessSection)
            [IO.File]::SetAccessControl($target, $restoredAccess)
        }}
        Start-Process -FilePath $target -WorkingDirectory ([IO.Path]::GetDirectoryName($target))
    }} catch {{ $failure += [Environment]::NewLine + $_.Exception.Message }}
    {report_error}
    exit 1
}} finally {{
    if ($null -ne $verified) {{ $verified.Dispose() }}
    Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
    if ([IO.Directory]::Exists($directory) -and -not [IO.File]::Exists($rollback)) {{ [IO.Directory]::Delete($directory, $false) }}
}}"#,
        src = esc(source_exe),
        tgt = esc(target_exe),
        dig = esc(digest)
    )
}

#[derive(Debug)]
pub struct UpdateCoordinator {
    state: UpdateState,
    available: Option<UpdatePackageSpec>,
    available_release: Option<UpdateReleaseInfo>,
    downloaded_path: Option<PathBuf>,
    progress: DownloadProgressTracker,
    last_error: Option<String>,
    has_checked_on_startup: bool,
    experimental_build: bool,
    cancelled: AtomicBool,
}

impl Default for UpdateCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateCoordinator {
    pub const fn new() -> Self {
        Self {
            state: UpdateState::Idle,
            available: None,
            available_release: None,
            downloaded_path: None,
            progress: DownloadProgressTracker::new(None),
            last_error: None,
            has_checked_on_startup: false,
            experimental_build: false,
            cancelled: AtomicBool::new(false),
        }
    }

    pub const fn state(&self) -> UpdateState {
        self.state
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn downloaded_path(&self) -> Option<&Path> {
        self.downloaded_path.as_deref()
    }

    pub fn available_release(&self) -> Option<&UpdateReleaseInfo> {
        self.available_release.as_ref()
    }

    pub fn progress(&self) -> &DownloadProgressTracker {
        &self.progress
    }

    pub const fn has_checked_on_startup(&self) -> bool {
        self.has_checked_on_startup
    }

    pub fn set_experimental_build(&mut self, enabled: bool) {
        self.experimental_build = enabled;
    }

    pub fn is_update_available(&self) -> bool {
        (self.available.is_some() || self.available_release.is_some())
            && matches!(
                self.state,
                UpdateState::UpdateAvailable
                    | UpdateState::Downloading
                    | UpdateState::Verifying
                    | UpdateState::ReadyToInstall
            )
    }

    pub fn set_available(&mut self, pkg: UpdatePackageSpec) {
        self.available = Some(pkg);
        self.available_release = None;
        self.downloaded_path = None;
        self.last_error = None;
        self.state = UpdateState::UpdateAvailable;
    }

    pub fn cancel_current_operation(&self) {
        if self.state != UpdateState::Installing {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }

    pub fn reset_cancellation(&self) {
        self.cancelled.store(false, Ordering::SeqCst);
    }

    /// Marks the currently available release as skipped in `settings`.
    pub fn dismiss_available_update(&self, settings: &mut UpdateSettings) -> Option<String> {
        let ver = self
            .available_release
            .as_ref()
            .map(|r| r.version.format_display())
            .or_else(|| {
                self.available
                    .as_ref()
                    .and_then(|p| ReleaseVersion::parse(&p.version_tag))
                    .map(|v| v.format_display())
            })?;
        settings.skipped_update_version = Some(ver.clone());
        Some(ver)
    }

    /// Executes an immediate or background update check (`CheckNowAsync`).
    pub fn check_now<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        current_version: &str,
        settings: &mut UpdateSettings,
        now_unix_secs: i64,
        user_initiated: bool,
    ) -> UpdateState {
        self.check_now_cancellable(
            transport,
            current_version,
            settings,
            now_unix_secs,
            user_initiated,
            None,
        )
    }

    /// [`Self::check_now`] that also honors an external cancellation flag.
    pub fn check_now_cancellable<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        current_version: &str,
        settings: &mut UpdateSettings,
        now_unix_secs: i64,
        user_initiated: bool,
        external_cancel: Option<&AtomicBool>,
    ) -> UpdateState {
        if self.experimental_build {
            return self.fail_state("Updates are disabled in this experimental build.");
        }
        if self.state == UpdateState::Installing {
            return self.state;
        }
        let is_cancelled = |flag: &AtomicBool| {
            flag.load(Ordering::SeqCst) || external_cancel.is_some_and(|f| f.load(Ordering::SeqCst))
        };
        if is_cancelled(&self.cancelled) {
            self.state = UpdateState::Cancelled;
            return self.state;
        }

        self.last_error = None;
        self.state = UpdateState::Checking;
        let json = match transport.fetch_latest_release_json() {
            Ok(j) => j,
            Err(err) => {
                if is_cancelled(&self.cancelled) {
                    self.state = UpdateState::Cancelled;
                    return self.state;
                }
                return self.fail_state(&err);
            }
        };
        if is_cancelled(&self.cancelled) {
            self.state = UpdateState::Cancelled;
            return self.state;
        }

        let parsed = parse_release_json(&json, current_version);
        if matches!(
            parsed,
            ParsedRelease::UpToDate | ParsedRelease::UpdateAvailable(_)
        ) {
            self.downloaded_path = None;
        }
        match parsed {
            ParsedRelease::Malformed(err) => self.fail_state(&err),
            ParsedRelease::NoCompatibleAsset => {
                self.fail_state("No compatible PreySense.exe release package was found.")
            }
            ParsedRelease::UpToDate => {
                settings.last_update_check_utc = Some(now_unix_secs);
                settings.last_update_check_version = Some(current_version.to_string());
                self.available = None;
                self.available_release = None;
                self.state = UpdateState::UpToDate;
                self.state
            }
            ParsedRelease::UpdateAvailable(info) => {
                settings.last_update_check_utc = Some(now_unix_secs);
                settings.last_update_check_version = Some(current_version.to_string());

                if !user_initiated
                    && let Some(skipped) = settings
                        .skipped_update_version
                        .as_deref()
                        .and_then(ReleaseVersion::parse)
                    && info.version <= skipped
                {
                    self.available = None;
                    self.available_release = None;
                    self.state = UpdateState::UpToDate;
                    return self.state;
                }

                self.available = info.to_package_spec();
                self.available_release = Some(info);
                self.state = UpdateState::UpdateAvailable;
                self.state
            }
        }
    }

    /// Automatic check flow enforcing schedule delay, `SkippedUpdateVersion`,
    /// 15-minute failed-retry delay, and game-session indicator-only behavior.
    pub fn check_on_startup<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        current_version: &str,
        settings: &mut UpdateSettings,
        now_unix_secs: i64,
        is_game_session_active: bool,
    ) -> StartupCheckOutcome {
        self.check_on_startup_cancellable(
            transport,
            current_version,
            settings,
            now_unix_secs,
            is_game_session_active,
            None,
        )
    }

    /// Automatic check flow with optional external cancellation flag for clean shutdown/abort.
    pub fn check_on_startup_cancellable<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        current_version: &str,
        settings: &mut UpdateSettings,
        now_unix_secs: i64,
        is_game_session_active: bool,
        external_cancel: Option<&AtomicBool>,
    ) -> StartupCheckOutcome {
        let Some(delay) = delay_until_next_auto_check_secs(
            settings,
            now_unix_secs,
            self.has_checked_on_startup,
            current_version,
        ) else {
            return StartupCheckOutcome::SkippedSchedule;
        };
        if delay > 0 {
            return StartupCheckOutcome::SkippedSchedule;
        }

        let state = self.check_now_cancellable(
            transport,
            current_version,
            settings,
            now_unix_secs,
            false,
            external_cancel,
        );
        if settings.frequency == UpdateCheckFrequency::OnStartup
            && matches!(state, UpdateState::UpToDate | UpdateState::UpdateAvailable)
        {
            self.has_checked_on_startup = true;
        }

        match state {
            UpdateState::Cancelled => StartupCheckOutcome::Cancelled,
            UpdateState::Failed => StartupCheckOutcome::Failed {
                retry_after_secs: FAILED_CHECK_RETRY_DELAY_SECS,
                error: self.last_error.clone().unwrap_or_default(),
            },
            UpdateState::UpdateAvailable => {
                let Some(release) = self.available_release.as_ref() else {
                    return StartupCheckOutcome::UpToDate;
                };
                if let Some(skipped) = settings
                    .skipped_update_version
                    .as_deref()
                    .and_then(ReleaseVersion::parse)
                    && release.version <= skipped
                {
                    return StartupCheckOutcome::SkippedVersion {
                        tag_name: release.tag_name.clone(),
                    };
                }
                if is_game_session_active {
                    StartupCheckOutcome::IndicatorOnlyGameSession {
                        tag_name: release.tag_name.clone(),
                    }
                } else {
                    StartupCheckOutcome::UpdateAvailableIndicator {
                        tag_name: release.tag_name.clone(),
                    }
                }
            }
            _ => StartupCheckOutcome::UpToDate,
        }
    }

    pub fn download_and_verify<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        update_dir: &Path,
        safe_file_name: &str,
    ) -> Result<PathBuf, String> {
        self.download_and_verify_with_options(transport, update_dir, safe_file_name, None, false)
    }

    /// Downloads, checks free disk space, tracks progress/ETA, handles
    /// cancellation with `.part` cleanup, and verifies `MZ` + size + SHA-256.
    /// When `use_inline_sha256` is true, computes SHA-256 directly using the
    /// built-in FIPS 180-4 implementation instead of calling `transport.sha256_hex_file`.
    pub fn download_and_verify_with_options<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        update_dir: &Path,
        safe_file_name: &str,
        available_free_bytes: Option<u64>,
        use_inline_sha256: bool,
    ) -> Result<PathBuf, String> {
        self.download_and_verify_cancellable(
            transport,
            update_dir,
            safe_file_name,
            available_free_bytes,
            use_inline_sha256,
            None,
        )
    }

    /// Downloads, checks free disk space, tracks progress/ETA, handles
    /// internal or external cancellation with `.part` cleanup, and verifies
    /// `MZ` + size + SHA-256.
    pub fn download_and_verify_cancellable<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        update_dir: &Path,
        safe_file_name: &str,
        available_free_bytes: Option<u64>,
        use_inline_sha256: bool,
        external_cancel: Option<&AtomicBool>,
    ) -> Result<PathBuf, String> {
        let is_cancelled = || {
            self.cancelled.load(Ordering::SeqCst)
                || external_cancel.is_some_and(|f| f.load(Ordering::SeqCst))
        };
        if self.state == UpdateState::Installing {
            return Err("Installation is already in progress.".into());
        }
        let Some(pkg) = self.available.clone() else {
            if let Some(release) = self.available_release.as_ref() {
                let msg = if is_trusted_github_url(&release.download_url) {
                    "The GitHub release did not provide a valid SHA-256 digest."
                } else {
                    "Release download URL is not from a trusted GitHub HTTPS host."
                };
                return self.fail(msg);
            }
            return self.fail("No compatible release package was found.");
        };
        if safe_file_name.is_empty()
            || safe_file_name.contains(['/', '\\', ':'])
            || safe_file_name == "."
            || safe_file_name == ".."
        {
            return self.fail("Invalid update package file name.");
        }
        if !is_trusted_github_url(&pkg.download_url) {
            return self.fail("Release download URL is not from a trusted GitHub HTTPS host.");
        }
        if !is_valid_sha256_hex(&pkg.expected_sha256_hex) {
            return self.fail("The GitHub release did not provide a valid SHA-256 digest.");
        }
        if let Some(free) = available_free_bytes {
            let needed = required_download_bytes(pkg.expected_size_bytes);
            if free < needed {
                return self.fail("Insufficient free disk space to download the update.");
            }
        }

        if let Err(e) = fs::create_dir_all(update_dir) {
            return self.fail(&format!("Failed to create update directory: {e}"));
        }
        let final_path = update_dir.join(safe_file_name);
        let part_path = update_dir.join(format!("{safe_file_name}.part"));
        self.downloaded_path = None;
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&final_path);

        self.progress = DownloadProgressTracker::new(pkg.expected_size_bytes);
        self.last_error = None;
        self.state = UpdateState::Downloading;

        if is_cancelled() {
            let _ = fs::remove_file(&part_path);
            self.state = UpdateState::Cancelled;
            return Err("Update download was cancelled.".into());
        }

        if let Err(err) = transport.download_to_path(&pkg.download_url, &part_path) {
            let _ = fs::remove_file(&part_path);
            if is_cancelled() {
                self.state = UpdateState::Cancelled;
                return Err("Update download was cancelled.".into());
            }
            return self.fail(&err);
        }

        if is_cancelled() {
            let _ = fs::remove_file(&part_path);
            self.state = UpdateState::Cancelled;
            return Err("Update download was cancelled.".into());
        }

        self.state = UpdateState::Verifying;
        transport.on_verifying();
        let digest = if use_inline_sha256 {
            match sha256_hex_file(&part_path) {
                Ok(d) => d,
                Err(err) => {
                    let _ = fs::remove_file(&part_path);
                    return self.fail(&err);
                }
            }
        } else {
            match transport.sha256_hex_file(&part_path) {
                Ok(d) => d,
                Err(err) => {
                    let _ = fs::remove_file(&part_path);
                    return self.fail(&err);
                }
            }
        };

        if let Err(err) = verify_downloaded_package(
            &part_path,
            pkg.expected_size_bytes,
            &pkg.expected_sha256_hex,
            &digest,
        ) {
            let _ = fs::remove_file(&part_path);
            return self.fail(&err);
        }

        if let Err(err) = fs::rename(&part_path, &final_path) {
            let _ = fs::remove_file(&part_path);
            return self.fail(&format!("Failed to finalize update package: {err}"));
        }

        let final_size = fs::metadata(&final_path).map_or(0, |m| m.len());
        self.progress.mark_complete(final_size);
        self.downloaded_path = Some(final_path.clone());
        self.last_error = None;
        self.state = UpdateState::ReadyToInstall;
        Ok(final_path)
    }

    /// Validates all install preconditions and delegates execution to the
    /// injected `launch` and `prepare_shutdown` callbacks (zero live spawning).
    pub fn try_install_and_restart<L, S>(
        &mut self,
        preconditions: &InstallPreconditions,
        mut launch: L,
        mut prepare_shutdown: S,
    ) -> Result<(), String>
    where
        L: FnMut(&Path, &Path, &str) -> Result<(), String>,
        S: FnMut() -> bool,
    {
        self.prepare_install(preconditions, &mut launch)?;
        if !prepare_shutdown() {
            self.state = UpdateState::ReadyToInstall;
            return Err("Unable to prepare PreySense for shutdown.".into());
        }
        self.last_error = None;
        self.state = UpdateState::Installing;
        Ok(())
    }

    /// Re-verifies the package, checks install preconditions, and launches the
    /// installer while leaving the state at [`UpdateState::ReadyToInstall`].
    /// Call [`Self::mark_installing`] once shutdown is committed.
    pub fn prepare_install<L>(
        &mut self,
        preconditions: &InstallPreconditions,
        launch: L,
    ) -> Result<(), String>
    where
        L: FnMut(&Path, &Path, &str) -> Result<(), String>,
    {
        self.prepare_install_with_flush(preconditions, || preconditions.config_flushed, launch)
    }

    /// [`Self::prepare_install`] that flushes configuration only after the
    /// package has been re-verified.
    pub fn prepare_install_with_flush<F, L>(
        &mut self,
        preconditions: &InstallPreconditions,
        flush_config: F,
        mut launch: L,
    ) -> Result<(), String>
    where
        F: FnOnce() -> bool,
        L: FnMut(&Path, &Path, &str) -> Result<(), String>,
    {
        if self.state != UpdateState::ReadyToInstall {
            return Err("The downloaded update package is missing or not verified.".into());
        }
        let Some(pkg) = self.available.as_ref() else {
            return Err("The downloaded update package is missing or not verified.".into());
        };
        let Some(downloaded) = self.downloaded_path.clone() else {
            return Err("The downloaded update package is missing or not verified.".into());
        };
        if !downloaded.is_file() {
            return Err("The downloaded update package is missing or not verified.".into());
        }
        if preconditions.is_game_session_active {
            return Err(
                "A game session is currently active. Close the game before installing the update."
                    .into(),
            );
        }
        if !preconditions.current_exe_path.is_file() {
            return Err("Could not determine the current PreySense executable path.".into());
        }
        verify_downloaded_package_sha256(
            &downloaded,
            pkg.expected_size_bytes,
            &pkg.expected_sha256_hex,
        )?;
        if !flush_config() {
            return Err(
                "Could not save configuration before updating. Installation was cancelled.".into(),
            );
        }
        if !preconditions.shutdown_ready {
            return Err("Unable to prepare PreySense for shutdown.".into());
        }

        if let Err(err) = launch(
            &downloaded,
            &preconditions.current_exe_path,
            &pkg.expected_sha256_hex,
        ) {
            if err == ELEVATION_CANCELLED_ERROR {
                return Err(err);
            }
            self.last_error = Some(err.clone());
            self.state = UpdateState::Failed;
            return Err(err);
        }
        Ok(())
    }

    /// Records that a verified package is being installed after the caller
    /// has launched the installer and committed to shutting down.
    pub fn mark_installing(&mut self) -> bool {
        if self.state != UpdateState::ReadyToInstall || self.downloaded_path.is_none() {
            return false;
        }
        self.last_error = None;
        self.state = UpdateState::Installing;
        true
    }

    /// Moves the coordinator into [`UpdateState::Failed`] with `msg`.
    pub fn fail_with(&mut self, msg: &str) -> UpdateState {
        if self.state == UpdateState::Installing {
            return self.state;
        }
        self.fail_state(msg)
    }

    /// Marks an interrupted operation as cancelled unless installation started.
    pub fn mark_cancelled(&mut self) -> UpdateState {
        if self.state != UpdateState::Installing {
            self.last_error = None;
            self.state = UpdateState::Cancelled;
        }
        self.state
    }

    /// Records a completed On Startup check that joined an in-flight manual check.
    pub fn mark_startup_checked(&mut self) {
        self.has_checked_on_startup = true;
    }

    fn fail<R>(&mut self, msg: &str) -> Result<R, String> {
        self.last_error = Some(msg.to_string());
        self.state = UpdateState::Failed;
        Err(msg.to_string())
    }

    fn fail_state(&mut self, msg: &str) -> UpdateState {
        self.last_error = Some(msg.to_string());
        self.state = UpdateState::Failed;
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    struct FakeTransport {
        release_json: String,
        payload: Vec<u8>,
        digest: String,
        cancel_on_download: Option<Arc<AtomicBool>>,
    }

    impl FakeTransport {
        fn new(payload: Vec<u8>, digest: String) -> Self {
            Self {
                release_json: "{}".into(),
                payload,
                digest,
                cancel_on_download: None,
            }
        }
    }

    impl UpdateTransport for FakeTransport {
        fn fetch_latest_release_json(&mut self) -> Result<String, String> {
            Ok(self.release_json.clone())
        }
        fn download_to_path(&mut self, _url: &str, dest: &Path) -> Result<u64, String> {
            fs::write(dest, &self.payload).map_err(|e| e.to_string())?;
            if let Some(ref flag) = self.cancel_on_download {
                flag.store(true, Ordering::SeqCst);
            }
            Ok(self.payload.len() as u64)
        }
        fn sha256_hex_file(&mut self, _path: &Path) -> Result<String, String> {
            Ok(self.digest.clone())
        }
    }

    #[test]
    fn sha256_matches_nist_fips_180_4_vectors() {
        assert_eq!(
            sha256_hex_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn rejects_bad_digest_and_promotes_valid_pe_package() {
        let dir = std::env::temp_dir().join("preysense_update_unit_test");
        let _ = fs::remove_dir_all(&dir);
        let mut payload = vec![0u8; 8192];
        payload[0] = b'M';
        payload[1] = b'Z';
        let good_sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        let mut coord = UpdateCoordinator::new();
        coord.set_available(UpdatePackageSpec {
            version_tag: "v3.4.8.6".into(),
            download_url: "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.8.6/PreySense.exe".into(),
            expected_size_bytes: Some(8192),
            expected_sha256_hex: good_sha.into(),
        });

        let mut bad = FakeTransport::new(
            payload.clone(),
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".into(),
        );
        assert!(
            coord
                .download_and_verify(&mut bad, &dir, "PreySense.exe")
                .is_err()
        );
        assert_eq!(coord.state(), UpdateState::Failed);
        assert!(!dir.join("PreySense.exe.part").exists());

        let mut good = FakeTransport::new(payload, good_sha.into());
        let final_path = coord
            .download_and_verify(&mut good, &dir, "PreySense.exe")
            .expect("should verify and promote");
        assert_eq!(coord.state(), UpdateState::ReadyToInstall);
        assert!(final_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verifies_mz_size_inline_sha256_disk_space_and_cancellation_cleanup() {
        let dir = std::env::temp_dir().join("preysense_update_parity_test");
        let _ = fs::remove_dir_all(&dir);
        let mut payload = vec![0x41u8; 8192];
        payload[0] = b'M';
        payload[1] = b'Z';
        let real_sha = sha256_hex_bytes(&payload);

        let mut coord = UpdateCoordinator::new();
        coord.set_available(UpdatePackageSpec {
            version_tag: "v3.4.9".into(),
            download_url:
                "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.9/PreySense.exe"
                    .into(),
            expected_size_bytes: Some(payload.len() as u64),
            expected_sha256_hex: real_sha.clone(),
        });

        // Disk-space precheck rejects insufficient free bytes.
        let mut transport = FakeTransport::new(payload.clone(), "unused".into());
        assert!(
            coord
                .download_and_verify_with_options(
                    &mut transport,
                    &dir,
                    "PreySense-3.4.9.exe",
                    Some(1024),
                    true,
                )
                .is_err()
        );
        assert_eq!(coord.state(), UpdateState::Failed);

        // Non-MZ payload rejected even with matching SHA-256.
        let bad_pe = vec![0x00u8; 8192];
        let bad_pe_sha = sha256_hex_bytes(&bad_pe);
        coord.set_available(UpdatePackageSpec {
            version_tag: "v3.4.9".into(),
            download_url:
                "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.9/PreySense.exe"
                    .into(),
            expected_size_bytes: Some(bad_pe.len() as u64),
            expected_sha256_hex: bad_pe_sha,
        });
        let mut bad_pe_transport = FakeTransport::new(bad_pe, "unused".into());
        assert!(
            coord
                .download_and_verify_with_options(
                    &mut bad_pe_transport,
                    &dir,
                    "PreySense-3.4.9.exe",
                    Some(512 * 1024 * 1024),
                    true,
                )
                .is_err()
        );
        assert!(!dir.join("PreySense-3.4.9.exe.part").exists());

        // Size mismatch rejected.
        coord.set_available(UpdatePackageSpec {
            version_tag: "v3.4.9".into(),
            download_url:
                "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.9/PreySense.exe"
                    .into(),
            expected_size_bytes: Some(9000),
            expected_sha256_hex: real_sha.clone(),
        });
        assert!(
            coord
                .download_and_verify_with_options(
                    &mut transport,
                    &dir,
                    "PreySense-3.4.9.exe",
                    Some(512 * 1024 * 1024),
                    true,
                )
                .is_err()
        );

        // Cancellation cleans up `.part` file and reports Cancelled.
        coord.set_available(UpdatePackageSpec {
            version_tag: "v3.4.9".into(),
            download_url:
                "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.9/PreySense.exe"
                    .into(),
            expected_size_bytes: Some(payload.len() as u64),
            expected_sha256_hex: real_sha.clone(),
        });
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let mut cancelling = FakeTransport::new(payload.clone(), real_sha.clone());
        cancelling.cancel_on_download = Some(Arc::clone(&cancel_flag));
        assert!(
            coord
                .download_and_verify_cancellable(
                    &mut cancelling,
                    &dir,
                    "PreySense-3.4.9.exe",
                    Some(512 * 1024 * 1024),
                    true,
                    Some(&cancel_flag),
                )
                .is_err()
        );
        assert_eq!(coord.state(), UpdateState::Cancelled);
        assert!(!dir.join("PreySense-3.4.9.exe.part").exists());

        // Clean inline SHA-256 verification and install policy gate.
        coord.reset_cancellation();
        let final_path = coord
            .download_and_verify_with_options(
                &mut transport,
                &dir,
                "PreySense-3.4.9.exe",
                Some(512 * 1024 * 1024),
                true,
            )
            .expect("inline SHA-256 should succeed");
        assert!(final_path.exists());
        assert_eq!(coord.progress().bytes_received, payload.len() as u64);

        let game_pre = InstallPreconditions {
            is_game_session_active: true,
            current_exe_path: final_path.clone(),
            config_flushed: true,
            shutdown_ready: true,
        };
        assert!(
            coord
                .try_install_and_restart(&game_pre, |_, _, _| Ok(()), || true)
                .is_err()
        );
        let ready_pre = InstallPreconditions {
            is_game_session_active: false,
            current_exe_path: final_path,
            config_flushed: true,
            shutdown_ready: true,
        };
        let mut launched = false;
        coord
            .try_install_and_restart(
                &ready_pre,
                |_, _, _| {
                    launched = true;
                    Ok(())
                },
                || true,
            )
            .expect("install policy should pass");
        assert!(launched);
        assert_eq!(coord.state(), UpdateState::Installing);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_schedule_history_is_due_and_missing_digest_fails_closed() {
        let mut settings = UpdateSettings::default();
        assert_eq!(
            delay_until_next_auto_check_secs(&settings, 1_000, false, "4.0.0"),
            Some(0)
        );
        settings.last_update_check_utc = Some(900);
        assert_eq!(
            delay_until_next_auto_check_secs(&settings, 1_000, false, "4.0.0"),
            Some(0)
        );
        assert_eq!(
            delay_until_next_auto_check_secs(&settings, 1_000, false, ""),
            Some(86_300)
        );
        assert!(!is_trusted_github_url("ééééé"));
        assert!(!is_trusted_github_url("https://github.com:8443/x"));
        assert!(ReleaseVersion::parse("1.+2.3").is_none());

        let mut transport = FakeTransport::new(Vec::new(), String::new());
        transport.release_json = r#"{"tag_name":"v4.0.1","assets":[{"name":"PreySense.exe",
            "browser_download_url":"https://github.com/hammadzaigham/PreySense/releases/download/v4.0.1/PreySense.exe",
            "digest":"€€€"}]}"#
            .into();
        let mut coord = UpdateCoordinator::new();
        assert_eq!(
            coord.check_now(&mut transport, "4.0.0", &mut settings, 1_000, true),
            UpdateState::UpdateAvailable
        );
        assert!(coord.is_update_available());
        let dir = std::env::temp_dir().join("preysense_update_missing_digest");
        let err = coord
            .download_and_verify(&mut transport, &dir, "PreySense-4.0.1.exe")
            .unwrap_err();
        assert!(err.contains("SHA-256"));
        assert_eq!(coord.state(), UpdateState::Failed);
    }

    #[test]
    fn startup_check_respects_skipped_version_retry_delay_and_game_session() {
        let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let release_json = format!(
            r#"{{
                "tag_name": "v3.4.8.6",
                "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.6",
                "body": "Fixes",
                "assets": [{{
                    "name": "PreySense.exe",
                    "size": 8192000,
                    "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.8.6/PreySense.exe",
                    "digest": "sha256:{sha}"
                }}]
            }}"#
        );
        let mut transport = FakeTransport {
            release_json,
            payload: Vec::new(),
            digest: sha.into(),
            cancel_on_download: None,
        };
        let mut settings = UpdateSettings {
            frequency: UpdateCheckFrequency::OnStartup,
            ..Default::default()
        };
        let mut coord = UpdateCoordinator::new();

        // Active game session -> indicator only.
        assert_eq!(
            coord.check_on_startup(&mut transport, "3.4.8.5", &mut settings, 1_000, true),
            StartupCheckOutcome::IndicatorOnlyGameSession {
                tag_name: "v3.4.8.6".into()
            }
        );
        assert!(coord.has_checked_on_startup());

        // Subsequent OnStartup check is skipped.
        assert_eq!(
            coord.check_on_startup(&mut transport, "3.4.8.5", &mut settings, 2_000, false),
            StartupCheckOutcome::SkippedSchedule
        );

        // Dismiss skips the version on daily check.
        assert_eq!(
            coord.dismiss_available_update(&mut settings),
            Some("3.4.8.6".into())
        );
        settings.frequency = UpdateCheckFrequency::Daily;
        settings.last_update_check_utc = Some(0);
        assert_eq!(
            coord.check_on_startup(&mut transport, "3.4.8.5", &mut settings, 100_000, false),
            StartupCheckOutcome::UpToDate
        );

        // Failed check yields 15-minute retry delay.
        struct FailTransport;
        impl UpdateTransport for FailTransport {
            fn fetch_latest_release_json(&mut self) -> Result<String, String> {
                Err("offline".into())
            }
            fn download_to_path(&mut self, _u: &str, _p: &Path) -> Result<u64, String> {
                Err("offline".into())
            }
            fn sha256_hex_file(&mut self, _p: &Path) -> Result<String, String> {
                Err("offline".into())
            }
        }
        assert_eq!(
            coord.check_on_startup(&mut FailTransport, "3.4.8.5", &mut settings, 200_000, false),
            StartupCheckOutcome::Failed {
                retry_after_secs: FAILED_CHECK_RETRY_DELAY_SECS,
                error: "offline".into()
            }
        );
        assert_eq!(
            next_retry_delay_secs(&settings, 200_000, true, "3.4.8.5"),
            Some(FAILED_CHECK_RETRY_DELAY_SECS)
        );

        // Progress tracker computes throughput and ETA.
        let mut tracker = DownloadProgressTracker::new(Some(1_000_000));
        assert!(!tracker.record(50_000, 50));
        assert!(tracker.record(500_000, 1_000));
        assert!(tracker.bytes_per_second > 400_000.0);
        assert!(tracker.estimated_remaining_secs.is_some());

        // Replace script quotes single quotes safely.
        let script = build_portable_replace_script(
            42,
            "C:\\a'b\\new.exe",
            "C:\\app\\PreySense.exe",
            sha,
            true,
        );
        assert!(script.contains("C:\\a''b\\new.exe"));
        assert!(script.contains("if ([Console]::ReadLine() -ne 'install')"));
    }
}
