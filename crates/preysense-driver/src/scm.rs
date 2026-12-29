//! Byte-for-byte `PreySenseDriver.sys` extraction with FIPS SHA-256 verification
//! via Windows CNG (`BCrypt`), hardened SCM path validation, and strict
//! `ExternalAttached` vs `PreySenseOwned` service lifecycle management.
//!
//! Ported from `PreySense.Core/Hardware/PreySenseDriverExtractor.cs` and
//! `PreySenseDriverService.cs`.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use preysense_defs::assets::{DRIVER_SHA256_HEX, PREYSENSE_DRIVER_SYS};
use preysense_platform::windows::Win32::Foundation::{
    CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use preysense_platform::windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};
use preysense_platform::windows::Win32::System::Threading::{
    CreateMutexW, ReleaseMutex, WaitForSingleObject,
};
use preysense_platform::windows_core::PCWSTR;

use crate::driver_abi::{
    DEFAULT_SERVICE_NAME, DriverService, DriverServiceOwnership, SharedDeviceOps,
    normalize_service_and_device_name, try_driver_lock,
};

/// Default display name registered with Windows SCM.
pub const DEFAULT_DISPLAY_NAME: &str = "PreySense Driver";
/// Default driver file name under `%ProgramData%\PreySense\Drivers`.
pub const DEFAULT_DRIVER_FILE_NAME: &str = "PreySenseDriver.sys";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Computes a lowercase hexadecimal SHA-256 digest using Windows CNG (`BCrypt`),
/// which uses the OS FIPS 140-3 validated cryptographic provider.
pub fn sha256_hex_fips(data: &[u8]) -> Result<String, String> {
    struct AlgGuard(BCRYPT_ALG_HANDLE);
    impl Drop for AlgGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was opened by BCryptOpenAlgorithmProvider.
                let _ = unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
            }
        }
    }
    struct HashGuard(BCRYPT_HASH_HANDLE);
    impl Drop for HashGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created by BCryptCreateHash.
                let _ = unsafe { BCryptDestroyHash(self.0) };
            }
        }
    }

    let mut alg = BCRYPT_ALG_HANDLE::default();
    // SAFETY: Opening the OS-provided SHA-256 CNG algorithm provider with default flags.
    let status = unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    };
    if status.is_err() {
        return Err(format!(
            "BCryptOpenAlgorithmProvider(SHA256) failed: {status:?}"
        ));
    }
    let alg = AlgGuard(alg);

    let mut hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: `alg.0` is valid and CNG allocates the hash object internally when pbHashObject is None.
    let status = unsafe { BCryptCreateHash(alg.0, &mut hash, None, None, 0) };
    if status.is_err() {
        return Err(format!("BCryptCreateHash failed: {status:?}"));
    }
    let hash = HashGuard(hash);

    if !data.is_empty() {
        // SAFETY: `hash.0` is valid and `data` is readable for `data.len()` bytes.
        let status = unsafe { BCryptHashData(hash.0, data, 0) };
        if status.is_err() {
            return Err(format!("BCryptHashData failed: {status:?}"));
        }
    }

    let mut digest = [0u8; 32];
    // SAFETY: `hash.0` is valid and `digest` is exactly 32 bytes (SHA-256 output size).
    let status = unsafe { BCryptFinishHash(hash.0, &mut digest, 0) };
    if status.is_err() {
        return Err(format!("BCryptFinishHash failed: {status:?}"));
    }

    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Constant-time case-insensitive equality check for SHA-256 hex digests.
pub fn hex_digest_eq(actual: &str, expected: &str) -> bool {
    let a = actual.as_bytes();
    let b = expected.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

/// Normalizes a driver binary path from SCM/registry: strips quotes and `\??\` NT prefix,
/// trims whitespace, and converts `/` to `\`.
pub fn normalize_driver_path(path: &str) -> String {
    let s = path.trim().trim_matches('"');
    let s = if s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(r"\??\")) {
        &s[4..]
    } else {
        s
    };
    let s = s.trim_matches('"').replace('/', "\\");
    if s.is_empty() {
        return String::new();
    }
    if let Ok(full) = fs::canonicalize(&s) {
        let displayed = full.to_string_lossy();
        return displayed
            .strip_prefix(r"\\?\")
            .unwrap_or(&displayed)
            .to_string();
    }
    s
}

/// Hardened validation for kernel driver binary paths registered with SCM.
///
/// Requires:
/// - non-empty, no NUL bytes, no embedded quotes or control chars
/// - absolute local Windows drive path (`X:\...`)
/// - no `..` parent traversal segments
/// - `.sys` extension (case-insensitive)
pub fn validate_service_binary_path(path: &str) -> Result<String, String> {
    if path.contains('\0') {
        return Err("Driver path must not contain NUL bytes.".to_string());
    }
    let normalized = normalize_driver_path(path);
    if normalized.is_empty() {
        return Err("Driver path is empty.".to_string());
    }
    if normalized.chars().any(|c| c == '"' || c.is_control()) {
        return Err(format!(
            "Driver path contains disallowed characters: '{normalized}'."
        ));
    }
    let bytes = normalized.as_bytes();
    let is_local_drive =
        bytes.len() >= 4 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if !is_local_drive {
        return Err(format!(
            "Driver path must be an absolute local drive path: '{normalized}'."
        ));
    }
    if normalized.split('\\').any(|seg| seg == "..") {
        return Err(format!(
            "Driver path must not contain traversal segments: '{normalized}'."
        ));
    }
    let lower = normalized.to_ascii_lowercase();
    if !lower.ends_with(".sys") {
        return Err(format!(
            "Driver path must target a .sys image: '{normalized}'."
        ));
    }
    Ok(normalized)
}

fn driver_paths_equal(left: &str, right: &str) -> bool {
    let l = normalize_driver_path(left);
    let r = normalize_driver_path(right);
    !l.is_empty() && l.eq_ignore_ascii_case(&r)
}

fn is_missing_driver_binary_error(detail: &str) -> bool {
    let upper = detail.to_ascii_uppercase();
    upper.contains("ERROR_FILE_NOT_FOUND") || upper.contains("WIN32 ERROR 2")
}

/// Abstraction for extracting and integrity-checking the embedded `PreySenseDriver.sys`.
pub trait DriverExtractor: Send + Sync + fmt::Debug {
    fn driver_file_path(&self) -> &Path;
    fn ensure_driver_extracted(&self) -> Result<PathBuf, String>;
}

/// Default extractor embedding `preysense_defs::assets::PREYSENSE_DRIVER_SYS` byte-for-byte
/// and verifying FIPS SHA-256 against `DRIVER_SHA256_HEX` BEFORE writing to disk or registering.
#[derive(Debug, Clone)]
pub struct EmbeddedDriverExtractor {
    target_directory: PathBuf,
    driver_file_path: PathBuf,
    bytes: &'static [u8],
    expected_sha256_hex: &'static str,
}

impl EmbeddedDriverExtractor {
    /// Creates an extractor targeting `%ProgramData%\PreySense\Drivers\PreySenseDriver.sys`.
    pub fn default_location() -> Result<Self, String> {
        let program_data = std::env::var_os("ProgramData")
            .or_else(|| std::env::var_os("ALLUSERSPROFILE"))
            .ok_or_else(|| "The system driver storage directory is unavailable.".to_string())?;
        let target_dir = PathBuf::from(program_data)
            .join("PreySense")
            .join("Drivers");
        Ok(Self::new(target_dir, DEFAULT_DRIVER_FILE_NAME))
    }

    pub fn new(target_directory: PathBuf, file_name: &str) -> Self {
        let safe_name = if file_name.trim().is_empty() {
            DEFAULT_DRIVER_FILE_NAME
        } else {
            file_name.trim()
        };
        let driver_file_path = target_directory.join(safe_name);
        Self {
            target_directory,
            driver_file_path,
            bytes: PREYSENSE_DRIVER_SYS,
            expected_sha256_hex: DRIVER_SHA256_HEX,
        }
    }

    /// Constructor allowing negative-path verification tests with synthetic bytes/expected hash.
    pub fn with_bytes_and_hash(
        target_directory: PathBuf,
        file_name: &str,
        bytes: &'static [u8],
        expected_sha256_hex: &'static str,
    ) -> Self {
        let driver_file_path = target_directory.join(file_name);
        Self {
            target_directory,
            driver_file_path,
            bytes,
            expected_sha256_hex,
        }
    }

    fn verify_payload_integrity(&self) -> Result<String, String> {
        if self.bytes.is_empty() {
            return Err("Embedded driver payload is empty.".to_string());
        }
        let actual = sha256_hex_fips(self.bytes)?;
        if !hex_digest_eq(&actual, self.expected_sha256_hex) {
            return Err(format!(
                "Embedded driver SHA-256 verification failed: expected {}, got {actual}.",
                self.expected_sha256_hex
            ));
        }
        Ok(actual)
    }
}

impl DriverExtractor for EmbeddedDriverExtractor {
    fn driver_file_path(&self) -> &Path {
        &self.driver_file_path
    }

    fn ensure_driver_extracted(&self) -> Result<PathBuf, String> {
        let verified_sha = self.verify_payload_integrity()?;
        let path_str = self.driver_file_path.to_string_lossy();
        validate_service_binary_path(&path_str)?;

        fs::create_dir_all(&self.target_directory).map_err(|e| {
            format!(
                "Failed to create driver directory '{}': {e}",
                self.target_directory.display()
            )
        })?;

        if self.driver_file_path.exists()
            && let Ok(existing) = fs::read(&self.driver_file_path)
            && existing.len() == self.bytes.len()
            && let Ok(existing_sha) = sha256_hex_fips(&existing)
            && hex_digest_eq(&existing_sha, &verified_sha)
        {
            return Ok(self.driver_file_path.clone());
        }

        // Write to a sibling temporary file, verify FIPS SHA-256 on disk, then atomically replace.
        let tmp_name = format!(
            "{}.{}.tmp",
            self.driver_file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(DEFAULT_DRIVER_FILE_NAME),
            std::process::id()
        );
        let tmp_path = self.target_directory.join(tmp_name);
        fs::write(&tmp_path, self.bytes)
            .map_err(|e| format!("Failed to write driver to '{}': {e}", tmp_path.display()))?;

        let written = fs::read(&tmp_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!(
                "Failed to re-read staged driver '{}': {e}",
                tmp_path.display()
            )
        })?;
        let written_sha = sha256_hex_fips(&written).inspect_err(|_| {
            let _ = fs::remove_file(&tmp_path);
        })?;
        if !hex_digest_eq(&written_sha, &verified_sha) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "Staged driver SHA-256 mismatch: expected {verified_sha}, got {written_sha}."
            ));
        }

        fs::rename(&tmp_path, &self.driver_file_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!(
                "Failed to move verified driver into '{}': {e}",
                self.driver_file_path.display()
            )
        })?;

        Ok(self.driver_file_path.clone())
    }
}

/// Cross-process mutex guard serializing driver SCM registration.
struct RegistrationMutex {
    handle: HANDLE,
}

impl RegistrationMutex {
    fn acquire(service_name: &str) -> Result<Self, String> {
        let global_name = format!(r"Global\PreySense_DriverService_{service_name}");
        let local_name = format!(r"PreySense_DriverService_{service_name}");
        let handle = Self::create(&global_name)
            .or_else(|_| Self::create(&local_name))
            .map_err(|()| "Could not acquire the driver registration mutex.".to_string())?;

        // SAFETY: `handle` is a valid mutex handle owned by `Self`. Wait up to 5 seconds.
        let wait = unsafe { WaitForSingleObject(handle, 5_000) };
        if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
            let error = if wait == WAIT_TIMEOUT {
                "Timed out waiting for driver registration.".to_string()
            } else {
                format!(
                    "Driver registration wait failed: {}",
                    std::io::Error::last_os_error()
                )
            };
            // SAFETY: Releasing mutex handle without acquiring ownership.
            let _ = unsafe { CloseHandle(handle) };
            return Err(error);
        }
        Ok(Self { handle })
    }

    fn create(name: &str) -> Result<HANDLE, ()> {
        let wide = to_wide_null(name);
        // SAFETY: Creating a named OS mutex with NUL-terminated name.
        unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }.map_err(|_| ())
    }
}

impl Drop for RegistrationMutex {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is owned by `self` and locked on the current thread.
            let _ = unsafe { ReleaseMutex(self.handle) };
            // SAFETY: `self.handle` is uniquely owned by `self` and closed once during Drop.
            let _ = unsafe { CloseHandle(self.handle) };
        }
    }
}

type PathExistsFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Debug)]
struct ServiceState {
    ownership: DriverServiceOwnership,
    disposed: bool,
}

/// Safe Rust port of `PreySenseDriverService`.
///
/// Enforces:
/// - SHA-256 verification before SCM service creation or start
/// - Hardened driver binary path validation
/// - Strict ownership (`ExternalAttached` vs `PreySenseOwned`): never stops/deletes external services
/// - Repair of missing/stale/moved `ImagePath` registrations
/// - Retry once on `ERROR_FILE_NOT_FOUND` after verified re-extraction
/// - Explicit `shutdown()` backed by RAII `Drop`
pub struct PreySenseDriverService {
    service_name: String,
    device_path: String,
    ops: SharedDeviceOps,
    extractor: Arc<dyn DriverExtractor>,
    path_exists: PathExistsFn,
    use_os_mutex: bool,
    state: Mutex<ServiceState>,
}

impl fmt::Debug for PreySenseDriverService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = try_driver_lock(&self.state).ok();
        f.debug_struct("PreySenseDriverService")
            .field("service_name", &self.service_name)
            .field("device_path", &self.device_path)
            .field("ownership", &st.as_ref().map(|s| s.ownership))
            .field("disposed", &st.as_ref().map(|s| s.disposed))
            .finish()
    }
}

impl PreySenseDriverService {
    pub fn new(
        service_name: &str,
        ops: SharedDeviceOps,
        extractor: Arc<dyn DriverExtractor>,
    ) -> Result<Self, String> {
        let effective = if service_name.trim().is_empty() {
            DEFAULT_SERVICE_NAME
        } else {
            service_name
        };
        let (service_name, device_path) =
            normalize_service_and_device_name(effective).map_err(|e| e.to_string())?;
        Ok(Self {
            service_name,
            device_path,
            ops,
            extractor,
            path_exists: Arc::new(|p| Path::new(p).exists()),
            use_os_mutex: true,
            state: Mutex::new(ServiceState {
                ownership: DriverServiceOwnership::Unknown,
                disposed: false,
            }),
        })
    }

    /// Test-friendly constructor injecting a deterministic `path_exists` predicate and disabling
    /// the global OS named mutex so parallel unit tests remain isolated.
    pub fn with_test_hooks(
        service_name: &str,
        ops: SharedDeviceOps,
        extractor: Arc<dyn DriverExtractor>,
        path_exists: PathExistsFn,
    ) -> Result<Self, String> {
        let mut svc = Self::new(service_name, ops, extractor)?;
        svc.path_exists = path_exists;
        svc.use_os_mutex = false;
        Ok(svc)
    }

    fn register_service_at(&self, extracted_path: &str) -> Result<(), String> {
        let validated = validate_service_binary_path(extracted_path)?;
        let mut ops = try_driver_lock(&self.ops)?;
        let result = if ops.service_exists(&self.service_name) {
            ops.try_change_service_binary_path(&self.service_name, &validated)
        } else {
            ops.try_create_service(&self.service_name, DEFAULT_DISPLAY_NAME, &validated)
        };
        result.map_err(|err| {
            format!(
                "Failed to register driver service '{}' at '{validated}': {err}",
                self.service_name
            )
        })
    }

    fn service_registration_needs_repair(&self, extracted_path: &str) -> Result<bool, String> {
        let ops = try_driver_lock(&self.ops)?;
        if !ops.service_exists(&self.service_name) {
            return Ok(true);
        }
        let Some(registered_path) = ops.query_service_binary_path(&self.service_name) else {
            return Ok(true);
        };
        drop(ops);
        Ok(registered_path.trim().is_empty()
            || !driver_paths_equal(&registered_path, extracted_path)
            || !(self.path_exists)(&normalize_driver_path(&registered_path)))
    }

    fn verify_on_disk_before_start(&self, path: &Path) -> Result<String, String> {
        let path_str = path.to_string_lossy();
        let validated = validate_service_binary_path(&path_str)?;
        // In production (use_os_mutex=true), require the extracted driver binary to exist
        // on disk and pass FIPS SHA-256 verification right before SCM registration/start.
        if self.use_os_mutex && !path.exists() {
            return Err(format!(
                "Driver binary '{validated}' is missing prior to integrity verification."
            ));
        }
        if path.exists() {
            let bytes = fs::read(path).map_err(|e| {
                format!("Failed to read driver binary '{validated}' for integrity check: {e}")
            })?;
            let actual = sha256_hex_fips(&bytes)?;
            if !hex_digest_eq(&actual, DRIVER_SHA256_HEX) {
                return Err(format!(
                    "Driver binary integrity check failed for '{validated}': expected {DRIVER_SHA256_HEX}, got {actual}."
                ));
            }
        }
        Ok(validated)
    }
}

impl DriverService for PreySenseDriverService {
    fn service_name(&self) -> &str {
        &self.service_name
    }

    fn device_path(&self) -> &str {
        &self.device_path
    }

    fn service_ownership(&self) -> DriverServiceOwnership {
        try_driver_lock(&self.state)
            .map(|st| st.ownership)
            .unwrap_or_default()
    }

    fn is_running(&self) -> bool {
        try_driver_lock(&self.ops).is_ok_and(|ops| ops.is_service_running(&self.service_name).0)
    }

    fn ensure_service_running(&self) -> Result<(), String> {
        let mut st = try_driver_lock(&self.state)?;
        if st.disposed {
            return Err("PreySenseDriverService has been shut down.".to_string());
        }

        if try_driver_lock(&self.ops)?
            .is_service_running(&self.service_name)
            .0
        {
            if st.ownership == DriverServiceOwnership::Unknown {
                st.ownership = DriverServiceOwnership::ExternalAttached;
            }
            return Ok(());
        }

        // The previous run, if any, is no longer confirmed. Never carry its
        // ownership across a restart by another process.
        st.ownership = DriverServiceOwnership::Unknown;
        let _os_guard = if self.use_os_mutex {
            Some(RegistrationMutex::acquire(&self.service_name)?)
        } else {
            None
        };

        // Re-check after acquiring cross-process mutex.
        if try_driver_lock(&self.ops)?
            .is_service_running(&self.service_name)
            .0
        {
            if st.ownership == DriverServiceOwnership::Unknown {
                st.ownership = DriverServiceOwnership::ExternalAttached;
            }
            return Ok(());
        }

        let extracted = self
            .extractor
            .ensure_driver_extracted()
            .map_err(|e| format!("Failed to extract bundled driver: {e}"))?;
        let extracted_str = self.verify_on_disk_before_start(&extracted)?;

        if self.service_registration_needs_repair(&extracted_str)? {
            self.register_service_at(&extracted_str)?;
        }

        let start_result = try_driver_lock(&self.ops)?.start_with_ownership(&self.service_name);
        st.ownership = match start_result {
            Ok(ownership) => ownership,
            Err(start_err) if is_missing_driver_binary_error(&start_err) => {
                let re_extracted = self.extractor.ensure_driver_extracted().map_err(|e| {
                    format!("Failed to re-extract bundled driver after ERROR_FILE_NOT_FOUND: {e}")
                })?;
                let re_str = self.verify_on_disk_before_start(&re_extracted)?;
                self.register_service_at(&re_str)?;

                try_driver_lock(&self.ops)?
                    .start_with_ownership(&self.service_name)
                    .map_err(|retry_err| {
                        format!(
                            "Failed to start driver service '{}' after repairing the ImagePath: {retry_err} Expected driver binary at '{re_str}'.",
                            self.service_name
                        )
                    })?
            }
            Err(start_err) => {
                return Err(format!(
                    "Failed to start driver service '{}': {start_err}",
                    self.service_name
                ));
            }
        };
        Ok(())
    }

    fn stop_service_if_owned(&self) -> Result<(), String> {
        let mut st = try_driver_lock(&self.state)?;
        self.stop_owned(&mut st)
    }

    fn shutdown(&self) -> Result<(), String> {
        let mut st = try_driver_lock(&self.state)?;
        if !st.disposed {
            self.stop_owned(&mut st)?;
            st.disposed = true;
        }
        Ok(())
    }
}

impl PreySenseDriverService {
    fn stop_owned(&self, st: &mut ServiceState) -> Result<(), String> {
        if st.ownership == DriverServiceOwnership::PreySenseOwned {
            try_driver_lock(&self.ops)?.try_stop_service(&self.service_name)?;
            // A subsequent external restart is a new ownership epoch.
            st.ownership = DriverServiceOwnership::Unknown;
        }
        Ok(())
    }
}

impl Drop for PreySenseDriverService {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_abi::{DriverBackend, FakeDriverDeviceOps};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct MockExtractor {
        path: PathBuf,
        fail_msg: Option<String>,
        calls: AtomicUsize,
    }

    impl MockExtractor {
        fn new(path: &str) -> Self {
            Self {
                path: PathBuf::from(path),
                fail_msg: None,
                calls: AtomicUsize::new(0),
            }
        }
    }

    impl DriverExtractor for MockExtractor {
        fn driver_file_path(&self) -> &Path {
            &self.path
        }

        fn ensure_driver_extracted(&self) -> Result<PathBuf, String> {
            self.calls.fetch_add(1, Ordering::AcqRel);
            if let Some(msg) = &self.fail_msg {
                Err(msg.clone())
            } else {
                Ok(self.path.clone())
            }
        }
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "preysense_scm_test_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn fips_sha256_verifies_embedded_driver_byte_for_byte() {
        let actual = sha256_hex_fips(PREYSENSE_DRIVER_SYS).unwrap();
        assert!(hex_digest_eq(&actual, DRIVER_SHA256_HEX));
        assert_eq!(PREYSENSE_DRIVER_SYS.len(), 50_216);
        // Empty input SHA-256 known answer test.
        assert_eq!(
            sha256_hex_fips(&[]).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn extractor_verifies_sha256_and_rejects_tampered_payload() {
        let dir = temp_test_dir("extract");
        let extractor = EmbeddedDriverExtractor::new(dir.clone(), DEFAULT_DRIVER_FILE_NAME);
        let first = extractor.ensure_driver_extracted().unwrap();
        assert!(first.exists());
        assert_eq!(fs::metadata(&first).unwrap().len(), 50_216);
        let second = extractor.ensure_driver_extracted().unwrap();
        assert_eq!(first, second);

        // Tampered payload fails BEFORE creating/writing the file.
        let bad_dir = temp_test_dir("tampered");
        let bad = EmbeddedDriverExtractor::with_bytes_and_hash(
            bad_dir.clone(),
            "Bad.sys",
            b"not-a-valid-driver",
            DRIVER_SHA256_HEX,
        );
        let err = bad.ensure_driver_extracted().unwrap_err();
        assert!(err.contains("SHA-256 verification failed"));
        assert!(!bad_dir.join("Bad.sys").exists());

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(bad_dir);
    }

    #[test]
    fn path_validation_strips_nt_prefix_and_rejects_unsafe_paths() {
        assert_eq!(
            normalize_driver_path(r"\??\C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys"),
            normalize_driver_path(r#""C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys""#)
        );
        assert!(
            validate_service_binary_path(r"C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys")
                .is_ok()
        );
        assert!(validate_service_binary_path(r"C:\Drivers\..\evil.sys").is_err());
        assert!(validate_service_binary_path(r"\\server\share\drv.sys").is_err());
        assert!(validate_service_binary_path(r"C:\Drivers\evil.exe").is_err());
        assert!(validate_service_binary_path(r"relative\PreySenseDriver.sys").is_err());
        // Multi-byte UTF-8 prefix crossing byte offset 4 must never panic.
        assert_eq!(normalize_driver_path("ééé"), "ééé");
    }

    #[test]
    fn production_service_rejects_missing_driver_binary_before_start() {
        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_stopped()));
        let ext = Arc::new(MockExtractor::new(
            r"C:\ProgramData\PreySense\Drivers\Missing_DoesNotExist_PreySenseDriver.sys",
        ));
        let svc = PreySenseDriverService::new(DEFAULT_SERVICE_NAME, ops.clone(), ext).unwrap();
        let err = svc.verify_on_disk_before_start(Path::new(
            r"C:\ProgramData\PreySense\Drivers\Missing_DoesNotExist_PreySenseDriver.sys",
        ));
        assert!(
            err.unwrap_err()
                .contains("missing prior to integrity verification")
        );
        assert_eq!(ops.lock().unwrap().start_service_call_count, 0);
    }

    #[test]
    fn service_registers_and_starts_when_missing_and_stops_on_shutdown() {
        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_stopped()));
        let ext = Arc::new(MockExtractor::new(
            r"C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys",
        ));
        let svc = PreySenseDriverService::with_test_hooks(
            DEFAULT_SERVICE_NAME,
            ops.clone(),
            ext.clone(),
            Arc::new(|_| true),
        )
        .unwrap();

        svc.ensure_service_running().unwrap();
        assert_eq!(ext.calls.load(Ordering::Acquire), 1);
        assert_eq!(
            svc.service_ownership(),
            DriverServiceOwnership::PreySenseOwned
        );
        {
            let g = ops.lock().unwrap();
            assert_eq!(g.create_service_call_count, 1);
            assert_eq!(g.start_service_call_count, 1);
        }

        svc.shutdown().unwrap();
        let g = ops.lock().unwrap();
        assert_eq!(g.stop_service_call_count, 1);
        assert_eq!(g.delete_service_call_count, 0);
    }

    #[test]
    fn stop_is_retryable_when_busy_and_never_claims_an_external_restart() {
        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_stopped()));
        let svc = PreySenseDriverService::with_test_hooks(
            DEFAULT_SERVICE_NAME,
            ops.clone(),
            Arc::new(MockExtractor::new(r"C:\Drivers\Test.sys")),
            Arc::new(|_| true),
        )
        .unwrap();
        svc.ensure_service_running().unwrap();
        let busy = ops.lock().unwrap();
        assert!(svc.shutdown().is_err());
        assert_eq!(busy.stop_service_call_count, 0);
        drop(busy);
        svc.stop_service_if_owned().unwrap();
        ops.lock().unwrap().service_is_running = true;
        svc.ensure_service_running().unwrap();
        assert_eq!(
            svc.service_ownership(),
            DriverServiceOwnership::ExternalAttached
        );
        svc.shutdown().unwrap();
        drop(svc);
        let state = ops.lock().unwrap();
        assert_eq!(state.stop_service_call_count, 1);
        assert!(state.service_is_running);
    }

    #[test]
    fn service_reuses_external_running_service_without_extract_stop_or_delete() {
        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_running()));
        let ext = Arc::new(MockExtractor::new(
            r"C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys",
        ));
        {
            let svc = PreySenseDriverService::with_test_hooks(
                DEFAULT_SERVICE_NAME,
                ops.clone(),
                ext.clone(),
                Arc::new(|_| true),
            )
            .unwrap();
            svc.ensure_service_running().unwrap();
            assert_eq!(
                svc.service_ownership(),
                DriverServiceOwnership::ExternalAttached
            );
            assert_eq!(ext.calls.load(Ordering::Acquire), 0);
        }

        let g = ops.lock().unwrap();
        assert_eq!(g.create_service_call_count, 0);
        assert_eq!(g.start_service_call_count, 0);
        assert_eq!(g.stop_service_call_count, 0);
        assert_eq!(g.delete_service_call_count, 0);
    }

    #[test]
    fn service_repairs_stale_image_path_and_retries_after_file_not_found() {
        let mut fake = FakeDriverDeviceOps::new_stopped();
        fake.service_exists = true;
        fake.service_binary_path = Some(r"C:\OldPath\OldDriver.sys".to_string());
        fake.fail_first_start_with_file_not_found = true;

        let ops = Arc::new(Mutex::new(fake));
        let ext = Arc::new(MockExtractor::new(r"C:\NewPath\PreySenseDriver.sys"));
        let svc = PreySenseDriverService::with_test_hooks(
            DEFAULT_SERVICE_NAME,
            ops.clone(),
            ext.clone(),
            Arc::new(|_| true),
        )
        .unwrap();

        svc.ensure_service_running().unwrap();
        assert_eq!(ext.calls.load(Ordering::Acquire), 2);
        let g = ops.lock().unwrap();
        assert_eq!(g.delete_service_call_count, 0);
        assert_eq!(g.create_service_call_count, 0);
        assert!(g.change_service_call_count >= 2);
        assert_eq!(g.start_service_call_count, 2);
        assert_eq!(
            g.service_binary_path.as_deref(),
            Some(r"C:\NewPath\PreySenseDriver.sys")
        );
    }

    #[test]
    fn backend_with_service_blocks_tampered_on_disk_binary_and_coordinates_shutdown() {
        // Tampered file on disk must fail SHA-256 verification before CreateService/StartService!
        let dir = temp_test_dir("disk_tamper");
        let sys_path = dir.join(DEFAULT_DRIVER_FILE_NAME);
        fs::write(&sys_path, b"corrupted-driver-bytes").unwrap();

        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_stopped()));
        let ext = Arc::new(MockExtractor::new(&sys_path.to_string_lossy()));
        let svc = Arc::new(
            PreySenseDriverService::with_test_hooks(
                DEFAULT_SERVICE_NAME,
                ops.clone(),
                ext,
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        let err = svc.ensure_service_running().unwrap_err();
        assert!(err.contains("integrity check failed"));
        assert_eq!(ops.lock().unwrap().create_service_call_count, 0);
        assert_eq!(ops.lock().unwrap().start_service_call_count, 0);
        let _ = fs::remove_dir_all(dir);

        // Happy path coordinated shutdown.
        let ops2 = Arc::new(Mutex::new(FakeDriverDeviceOps::new_stopped()));
        let ext2 = Arc::new(MockExtractor::new(
            r"C:\ProgramData\PreySense\Drivers\PreySenseDriver.sys",
        ));
        let svc2: Arc<dyn DriverService> = Arc::new(
            PreySenseDriverService::with_test_hooks(
                DEFAULT_SERVICE_NAME,
                ops2.clone(),
                ext2,
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        {
            let backend =
                DriverBackend::new(DEFAULT_SERVICE_NAME, ops2.clone(), Some(svc2)).unwrap();
            backend.initialize(true).unwrap();
            assert_eq!(
                backend.service_ownership(),
                DriverServiceOwnership::PreySenseOwned
            );
        }
        assert_eq!(ops2.lock().unwrap().stop_service_call_count, 1);
    }
}
