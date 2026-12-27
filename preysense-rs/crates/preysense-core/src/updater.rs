//! Update lifecycle coordinator and downloaded-package verifier matching
//! `PreySense.Frontend/Services/UpdateCheckService.cs`.
//! Transport is injected so unit tests never access the network.

use std::fs;
use std::path::{Path, PathBuf};

pub const MIN_EXECUTABLE_BYTES: u64 = 4096;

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

pub trait UpdateTransport {
    fn fetch_latest_release_json(&mut self) -> Result<String, String>;
    fn download_to_path(&mut self, url: &str, dest_part_path: &Path) -> Result<u64, String>;
    fn sha256_hex_file(&mut self, path: &Path) -> Result<String, String>;
}

/// Validates downloaded PE file existence, minimum length, optional exact size,
/// `MZ` header signature, and exact SHA-256 digest before promotion.
pub fn verify_downloaded_package(
    path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256_hex: &str,
    computed_sha256_hex: &str,
) -> Result<(), String> {
    if expected_sha256_hex.len() != 64
        || !expected_sha256_hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Release did not provide a valid SHA-256 digest.".to_string());
    }
    let meta =
        fs::metadata(path).map_err(|_| "Downloaded package could not be found.".to_string())?;
    if meta.len() < MIN_EXECUTABLE_BYTES {
        return Err("Downloaded package is incomplete or corrupted.".to_string());
    }
    if let Some(expected) = expected_size_bytes
        && meta.len() != expected
    {
        return Err("Downloaded package size does not match the release.".to_string());
    }
    let bytes = fs::read(path).map_err(|_| "Could not read downloaded package.".to_string())?;
    if bytes.len() < 2 || bytes[0] != b'M' || bytes[1] != b'Z' {
        return Err("Downloaded file is not a valid Windows executable.".to_string());
    }
    if !computed_sha256_hex.eq_ignore_ascii_case(expected_sha256_hex) {
        return Err("Downloaded package SHA-256 digest mismatch.".to_string());
    }
    Ok(())
}

#[derive(Debug)]
pub struct UpdateCoordinator {
    state: UpdateState,
    available: Option<UpdatePackageSpec>,
    downloaded_path: Option<PathBuf>,
    last_error: Option<String>,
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
            downloaded_path: None,
            last_error: None,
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

    pub fn is_update_available(&self) -> bool {
        self.available.is_some()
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
        self.last_error = None;
        self.state = UpdateState::UpdateAvailable;
    }

    pub fn download_and_verify<T: UpdateTransport>(
        &mut self,
        transport: &mut T,
        update_dir: &Path,
        safe_file_name: &str,
    ) -> Result<PathBuf, String> {
        let Some(pkg) = self.available.clone() else {
            return self.fail("No compatible release package was found.");
        };
        if !pkg
            .download_url
            .to_ascii_lowercase()
            .starts_with("https://")
        {
            return self.fail("Release download URL must use HTTPS.");
        }
        fs::create_dir_all(update_dir)
            .map_err(|e| format!("Failed to create update directory: {e}"))?;
        let final_path = update_dir.join(safe_file_name);
        let part_path = update_dir.join(format!("{safe_file_name}.part"));
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&final_path);

        self.state = UpdateState::Downloading;
        if let Err(err) = transport.download_to_path(&pkg.download_url, &part_path) {
            let _ = fs::remove_file(&part_path);
            return self.fail(&err);
        }

        self.state = UpdateState::Verifying;
        let digest = match transport.sha256_hex_file(&part_path) {
            Ok(d) => d,
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                return self.fail(&err);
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

        self.downloaded_path = Some(final_path.clone());
        self.last_error = None;
        self.state = UpdateState::ReadyToInstall;
        Ok(final_path)
    }

    fn fail<R>(&mut self, msg: &str) -> Result<R, String> {
        self.last_error = Some(msg.to_string());
        self.state = UpdateState::Failed;
        Err(msg.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeTransport {
        payload: Vec<u8>,
        digest: String,
    }

    impl UpdateTransport for FakeTransport {
        fn fetch_latest_release_json(&mut self) -> Result<String, String> {
            Ok("{}".into())
        }
        fn download_to_path(&mut self, _url: &str, dest: &Path) -> Result<u64, String> {
            fs::write(dest, &self.payload).map_err(|e| e.to_string())?;
            Ok(self.payload.len() as u64)
        }
        fn sha256_hex_file(&mut self, _path: &Path) -> Result<String, String> {
            Ok(self.digest.clone())
        }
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

        let mut bad = FakeTransport {
            payload: payload.clone(),
            digest: "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".into(),
        };
        assert!(
            coord
                .download_and_verify(&mut bad, &dir, "PreySense.exe")
                .is_err()
        );
        assert_eq!(coord.state(), UpdateState::Failed);
        assert!(!dir.join("PreySense.exe.part").exists());

        let mut good = FakeTransport {
            payload,
            digest: good_sha.into(),
        };
        let final_path = coord
            .download_and_verify(&mut good, &dir, "PreySense.exe")
            .expect("should verify and promote");
        assert_eq!(coord.state(), UpdateState::ReadyToInstall);
        assert!(final_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
