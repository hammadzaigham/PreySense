//! Update-check policy, trusted GitHub HTTPS validation, semver comparison,
//! schedule delay calculation, and GitHub release JSON parsing
//! matching `PreySense.Frontend/Services/UpdateCheckService.cs`.

use preysense_contracts::UpdateCheckFrequency;
use serde_json::Value;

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
    TRUSTED_HOSTS
        .iter()
        .any(|&trusted| host_lower == trusted || host_lower.ends_with(&format!(".{trusted}")))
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
            let last = last_check_unix_secs?;
            let prev = last_check_version.and_then(ReleaseVersion::parse)?;
            let curr = ReleaseVersion::parse(current_version)?;
            if prev != curr || last > now_unix_secs {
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
    }
}
