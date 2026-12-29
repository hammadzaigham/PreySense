//! Update-check policy, trusted GitHub HTTPS validation, semver comparison,
//! schedule delay calculation, and GitHub release JSON parsing
//! matching `PreySense.Frontend/Services/UpdateCheckService.cs`.

use preysense_contracts::UpdateCheckFrequency;
use preysense_core::updater as core_updater;
use preysense_i18n::{Locale, StringKey};
use serde_json::Value;

/// Delay before the first automatic check after launch (`App.xaml.cs`).
pub const STARTUP_CHECK_DELAY_SECS: u64 = 5;

pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/hammadzaigham/PreySense/releases/latest";
pub const RELEASES_URL: &str = "https://github.com/hammadzaigham/PreySense/releases";
pub const FAILED_CHECK_RETRY_DELAY_SECS: u64 = 15 * 60;

const TRUSTED_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedRelease {
    UpToDate,
    UpdateAvailable(UpdateReleaseInfo),
    Malformed(String),
    NoCompatibleAsset,
}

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
    if let Some(p) = port
        && p != "443"
    {
        return false;
    }
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.contains(':')
    {
        return false;
    }
    let host_lower = host.to_ascii_lowercase();
    TRUSTED_HOSTS.iter().any(|&trusted| {
        host_lower == trusted
            || host_lower
                .strip_suffix(trusted)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

pub fn is_valid_sha256_hex(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn auto_check_interval_secs(freq: UpdateCheckFrequency) -> Option<u64> {
    match freq {
        UpdateCheckFrequency::Daily => Some(24 * 60 * 60),
        UpdateCheckFrequency::Weekly => Some(7 * 24 * 60 * 60),
        UpdateCheckFrequency::OnStartup | UpdateCheckFrequency::Never => None,
    }
}

pub fn delay_until_next_auto_check_secs(
    freq: UpdateCheckFrequency,
    last_check_unix_secs: Option<i64>,
    last_check_version: Option<&str>,
    now_unix_secs: i64,
    has_checked_on_startup: bool,
    current_version: &str,
) -> Option<u64> {
    match freq {
        UpdateCheckFrequency::Never => None,
        UpdateCheckFrequency::OnStartup => {
            if has_checked_on_startup {
                None
            } else {
                Some(0)
            }
        }
        UpdateCheckFrequency::Daily | UpdateCheckFrequency::Weekly => {
            let interval = auto_check_interval_secs(freq)?;
            let Some(last) = last_check_unix_secs else {
                return Some(0);
            };
            if !current_version.trim().is_empty() {
                let prev = last_check_version.and_then(ReleaseVersion::parse);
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
            if elapsed >= interval {
                Some(0)
            } else {
                Some(interval - elapsed)
            }
        }
    }
}

pub fn parse_release_json(json: &str, current_version_text: &str) -> ParsedRelease {
    let root: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => {
            return ParsedRelease::Malformed(
                "Received invalid release metadata from GitHub.".to_string(),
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
        return ParsedRelease::Malformed("Release metadata is missing a version tag.".to_string());
    };
    let (Some(latest), Some(current)) = (
        ReleaseVersion::parse(tag_name),
        ReleaseVersion::parse(current_version_text),
    ) else {
        return ParsedRelease::Malformed("Could not parse the release version.".to_string());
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
    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !name.eq_ignore_ascii_case("PreySense.exe") {
            continue;
        }
        let Some(download_url) = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .filter(|u| is_trusted_github_url(u))
        else {
            continue;
        };
        let asset_size_bytes = asset.get("size").and_then(Value::as_u64).filter(|&s| s > 0);
        let expected_sha256 = asset.get("digest").and_then(Value::as_str).and_then(|d| {
            if d.get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("sha256:"))
            {
                let hex = d[7..].trim().to_ascii_lowercase();
                is_valid_sha256_hex(&hex).then_some(hex)
            } else {
                None
            }
        });
        return ParsedRelease::UpdateAvailable(UpdateReleaseInfo {
            version: latest,
            tag_name: tag_name.to_string(),
            published_at,
            html_url,
            release_notes,
            asset_name: name.to_string(),
            download_url: download_url.to_string(),
            asset_size_bytes,
            expected_sha256,
        });
    }
    ParsedRelease::NoCompatibleAsset
}

impl From<&core_updater::UpdateReleaseInfo> for UpdateReleaseInfo {
    fn from(rel: &core_updater::UpdateReleaseInfo) -> Self {
        Self {
            version: ReleaseVersion {
                major: rel.version.major,
                minor: rel.version.minor,
                patch: rel.version.patch,
                revision: rel.version.revision,
            },
            tag_name: rel.tag_name.clone(),
            published_at: rel.published_at.clone(),
            html_url: rel.html_url.clone(),
            release_notes: rel.release_notes.clone(),
            asset_name: rel.asset_name.clone(),
            download_url: rel.download_url.clone(),
            asset_size_bytes: rel.asset_size_bytes,
            expected_sha256: rel.expected_sha256.clone(),
        }
    }
}

/// Version label shown in the update window (`UpdateCheckService.DisplayVersion`).
pub fn display_version(version: &str) -> String {
    let version = version.trim().trim_start_matches(['v', 'V']);
    if cfg!(feature = "experimental") {
        format!("v{version} (Experimental)")
    } else {
        format!("v{version}")
    }
}

/// User-facing update failure, localized when the snapshot is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateError {
    RateLimit,
    Server(u32),
    Offline,
    Generic,
    Malformed,
    NoAsset,
    UntrustedUrl,
    DiskSpace,
    DownloadFailed(u32),
    Interrupted,
    DownloadGeneric,
    VerifyFailed,
    NotReady,
    GameActive,
    TargetExe,
    ConfigFlush,
    Shutdown,
    ElevationCancelled,
    InstallLaunch,
    Experimental,
}

impl UpdateError {
    pub fn localize(self, locale: Locale) -> String {
        let key = match self {
            Self::Server(code) => {
                return preysense_i18n::format_key(
                    locale,
                    StringKey::Update_Error_Server_0,
                    &[&code.to_string()],
                );
            }
            Self::DownloadFailed(code) => {
                return preysense_i18n::format_key(
                    locale,
                    StringKey::Update_Error_DownloadFailed_0,
                    &[&code.to_string()],
                );
            }
            Self::Experimental => {
                return "Updates are disabled in this experimental build.".to_owned();
            }
            Self::RateLimit => StringKey::Update_Error_RateLimit,
            Self::Offline => StringKey::Update_Error_Offline,
            Self::Generic => StringKey::Update_Error_Generic,
            Self::Malformed => StringKey::Update_Error_Malformed,
            Self::NoAsset => StringKey::Update_Error_NoAsset,
            Self::UntrustedUrl => StringKey::Update_Error_UntrustedUrl,
            Self::DiskSpace => StringKey::Update_Error_DiskSpace,
            Self::Interrupted => StringKey::Update_Error_Interrupted,
            Self::DownloadGeneric => StringKey::Update_Error_DownloadGeneric,
            Self::VerifyFailed => StringKey::Update_Error_VerifyFailed,
            Self::NotReady => StringKey::Update_Error_NotReady,
            Self::GameActive => StringKey::Update_Error_GameActive,
            Self::TargetExe => StringKey::Update_Error_TargetExe,
            Self::ConfigFlush => StringKey::Update_Error_ConfigFlush,
            Self::Shutdown => StringKey::Update_Error_Shutdown,
            Self::ElevationCancelled => StringKey::Update_Error_ElevationCancelled,
            Self::InstallLaunch => StringKey::Update_Error_InstallLaunch,
        };
        preysense_i18n::get(locale, key).to_owned()
    }

    /// Maps a diagnostic from `preysense_core::updater` to a user-facing failure.
    pub fn from_core(message: &str, fallback: Self) -> Self {
        match message {
            "Updates are disabled in this experimental build." => Self::Experimental,
            "Received invalid release metadata from GitHub."
            | "Release metadata is missing a version tag."
            | "Could not parse the release version." => Self::Malformed,
            "No compatible PreySense.exe release package was found."
            | "No compatible release package was found." => Self::NoAsset,
            "Release download URL is not from a trusted GitHub HTTPS host." => Self::UntrustedUrl,
            "Insufficient free disk space to download the update." => Self::DiskSpace,
            "The downloaded update package is missing or not verified." => Self::NotReady,
            "A game session is currently active. Close the game before installing the update." => {
                Self::GameActive
            }
            "Could not determine the current PreySense executable path." => Self::TargetExe,
            "Could not save configuration before updating. Installation was cancelled." => {
                Self::ConfigFlush
            }
            "Unable to prepare PreySense for shutdown." => Self::Shutdown,
            core_updater::ELEVATION_CANCELLED_ERROR => Self::ElevationCancelled,
            m if m.contains("SHA-256")
                || m.starts_with("Downloaded package")
                || m.starts_with("Downloaded file")
                || m.starts_with("Could not read downloaded package") =>
            {
                Self::VerifyFailed
            }
            _ => fallback,
        }
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Converts days since 1970-01-01 to a `(year, month, day)` Gregorian date.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

/// Parses an ISO 8601 / RFC 3339 timestamp such as C# `DateTimeOffset` JSON
/// (`2026-12-01T12:00:00.1234567+00:00`) into Unix seconds.
pub fn parse_timestamp(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let b = s.as_bytes();
    let num = |start: usize, len: usize| -> Option<i64> {
        let part = b.get(start..start + len)?;
        part.iter().try_fold(0i64, |acc, &c| {
            c.is_ascii_digit().then(|| acc * 10 + i64::from(c - b'0'))
        })
    };
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if civil_from_days(days) != (year, month as u32, day as u32) {
        return None;
    }
    let mut idx = 19;
    if matches!(b.get(idx), Some(b'.' | b',')) {
        idx += 1;
        let start = idx;
        while b.get(idx).is_some_and(u8::is_ascii_digit) {
            idx += 1;
        }
        if idx == start {
            return None;
        }
    }
    let offset = match b.get(idx) {
        None => 0,
        Some(b'Z' | b'z') if idx + 1 == b.len() => 0,
        Some(&sign @ (b'+' | b'-')) => {
            let oh = num(idx + 1, 2)?;
            let om = match b.len() - idx {
                3 => 0,
                5 => num(idx + 3, 2)?,
                6 if b[idx + 3] == b':' => num(idx + 4, 2)?,
                _ => return None,
            };
            if oh > 23 || om > 59 {
                return None;
            }
            let total = oh * 3_600 + om * 60;
            if sign == b'-' { -total } else { total }
        }
        _ => return None,
    };
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second - offset)
}

/// Formats Unix seconds as a UTC `DateTimeOffset`-compatible timestamp.
pub fn format_timestamp(unix_secs: i64) -> String {
    let (year, month, day) = civil_from_days(unix_secs.div_euclid(86_400));
    let secs = unix_secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        secs / 3_600,
        (secs % 3_600) / 60,
        secs % 60
    )
}

/// Reads the update settings stored in `General`.
pub fn read_update_settings(
    general: &preysense_config::schema::GeneralPreferences,
) -> core_updater::UpdateSettings {
    core_updater::UpdateSettings {
        frequency: general.update_check_frequency,
        last_update_check_utc: general
            .last_update_check_utc
            .as_option()
            .and_then(|raw| parse_timestamp(raw)),
        last_update_check_version: general.last_update_check_version.as_option().cloned(),
        skipped_update_version: general.skipped_update_version.as_option().cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_trusted_github_https_urls_and_rejects_userinfo_tricks() {
        assert!(is_trusted_github_url(
            "https://github.com/hammadzaigham/PreySense/releases"
        ));
        assert!(is_trusted_github_url(
            "https://objects.githubusercontent.com/abc"
        ));
        assert!(!is_trusted_github_url("http://github.com/foo"));
        assert!(!is_trusted_github_url(
            "https://github.com.evil.example/foo"
        ));
        assert!(!is_trusted_github_url(
            "https://github.com@evil.example/foo"
        ));
        assert!(!is_trusted_github_url(
            r"https://evil.example\.github.com/PreySense.exe"
        ));
        assert!(!is_trusted_github_url(
            "https://evil.example\t.github.com/PreySense.exe"
        ));
        assert!(!is_trusted_github_url("https://github.com:8443/foo"));
        assert!(is_trusted_github_url("https://github.com:443/foo"));
        assert!(!is_trusted_github_url("https://.github.com/foo"));
        assert!(!is_trusted_github_url("ééééé"));
        assert!(ReleaseVersion::parse("v+3.4.5").is_none());
        assert_eq!(
            delay_until_next_auto_check_secs(
                UpdateCheckFrequency::Daily,
                Some(i64::MIN),
                Some("3.4.8.5"),
                2000,
                false,
                "3.4.8.5"
            ),
            Some(0)
        );
    }

    #[test]
    fn parses_release_json_and_compares_4part_versions() {
        let json = r#"{
            "tag_name": "v3.4.8.6",
            "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.6",
            "body": "Bug fixes",
            "assets": [{
                "name": "PreySense.exe",
                "size": 8192000,
                "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.8.6/PreySense.exe",
                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            }]
        }"#;
        let parsed = parse_release_json(json, "3.4.8.5");
        let ParsedRelease::UpdateAvailable(info) = parsed else {
            panic!("expected UpdateAvailable, got {parsed:?}");
        };
        assert_eq!(info.version.format_display(), "3.4.8.6");
        assert!(info.expected_sha256.is_some());
        assert_eq!(parse_release_json(json, "3.4.8.6"), ParsedRelease::UpToDate);

        let multibyte_digest = r#"{
            "tag_name": "v3.4.8.6",
            "assets": [{
                "name": "PreySense.exe",
                "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.8.6/PreySense.exe",
                "digest": "€€€"
            }]
        }"#;
        let ParsedRelease::UpdateAvailable(info_mb) =
            parse_release_json(multibyte_digest, "3.4.8.5")
        else {
            panic!("expected UpdateAvailable");
        };
        assert!(info_mb.expected_sha256.is_none());
    }

    #[test]
    fn computes_schedule_delays() {
        assert_eq!(
            delay_until_next_auto_check_secs(
                UpdateCheckFrequency::Daily,
                Some(1000),
                Some("3.4.8.5"),
                2000,
                false,
                "3.4.8.5"
            ),
            Some(85_400)
        );
        assert_eq!(
            delay_until_next_auto_check_secs(
                UpdateCheckFrequency::OnStartup,
                None,
                None,
                2000,
                true,
                "3.4.8.5"
            ),
            None
        );
        for (last, version) in [
            (None, None),
            (Some(1000), None),
            (Some(1000), Some("3.4.8")),
        ] {
            assert_eq!(
                delay_until_next_auto_check_secs(
                    UpdateCheckFrequency::Weekly,
                    last,
                    version,
                    2000,
                    false,
                    "3.4.8.5"
                ),
                Some(0)
            );
        }
    }

    #[test]
    fn round_trips_update_check_timestamps() {
        let ts = parse_timestamp("2026-12-01T12:00:00Z").unwrap();
        assert_eq!(ts, 1_796_126_400);
        assert_eq!(
            parse_timestamp("2026-12-01T12:00:00.1234567+00:00"),
            Some(ts)
        );
        assert_eq!(parse_timestamp("2026-12-01T06:00:00-06:00"), Some(ts));
        assert_eq!(parse_timestamp(&format_timestamp(ts)), Some(ts));
        assert_eq!(format_timestamp(0), "1970-01-01T00:00:00+00:00");
        for bad in [
            "",
            "2026-02-30T00:00:00Z",
            "2026-12-01T25:00:00Z",
            "éééééééééééééééééééé",
        ] {
            assert_eq!(parse_timestamp(bad), None);
        }

        let general = preysense_config::schema::GeneralPreferences {
            last_update_check_utc: preysense_config::schema::SparseField::Value(format_timestamp(ts)),
            ..Default::default()
        };
        assert_eq!(
            read_update_settings(&general).last_update_check_utc,
            Some(ts)
        );
    }

    #[test]
    fn maps_core_failures_to_localized_errors() {
        assert_eq!(
            UpdateError::from_core(
                "Downloaded package SHA-256 digest mismatch.",
                UpdateError::Generic
            ),
            UpdateError::VerifyFailed
        );
        assert_eq!(
            UpdateError::from_core("something else", UpdateError::DownloadGeneric),
            UpdateError::DownloadGeneric
        );
        assert!(
            UpdateError::Server(503)
                .localize(Locale::EnUs)
                .contains("503")
        );
        for locale in Locale::ALL {
            assert!(!UpdateError::Offline.localize(locale).is_empty());
        }
    }
}
