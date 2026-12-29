//! Windows DPAPI (`CurrentUser`) string protection + Base64 encoding for
//! `Games.SteamGridDbApiKeyProtected`, matching C# `DpapiStringProtector`.
//!
//! Plaintext secrets are wrapped in `SecretString` which masks `Debug` output
//! and wipes its backing buffer via volatile writes on `Drop`.

use std::fmt;
use std::ptr;
use std::slice;
use std::sync::atomic::{Ordering, compiler_fence};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use preysense_platform::windows::Win32::Foundation::{HLOCAL, LocalFree};
use preysense_platform::windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use thiserror::Error;

/// Errors raised during DPAPI protect/unprotect operations.
#[derive(Debug, Error)]
pub enum DpapiError {
    #[error("cannot protect or unprotect an empty value")]
    EmptyInput,
    #[error("protected credential is not valid Base64: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("decrypted credential is not valid UTF-8")]
    InvalidUtf8,
    #[error("input length exceeds Win32 CRYPT_INTEGER_BLOB capacity")]
    InputTooLarge,
    #[error("Windows DPAPI call failed: {0}")]
    Win32(#[from] preysense_platform::windows_core::Error),
    #[error("protected credential round-trip verification failed")]
    VerificationFailed,
}

/// Zeroes every byte in `buf` using volatile writes so the compiler cannot elide clearing.
pub fn wipe_bytes(buf: &mut [u8]) {
    for byte in buf {
        // SAFETY: `byte` is a valid, aligned, uniquely borrowed mutable reference inside `buf`.
        unsafe { ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Secret string wrapper that redacts `Debug` output and zeroes memory on drop.
#[derive(Clone)]
pub struct SecretString {
    inner: Vec<u8>,
}

impl SecretString {
    pub fn new(mut value: String) -> Self {
        let bytes = value.as_bytes().to_vec();
        wipe_string(&mut value);
        Self { inner: bytes }
    }

    pub fn from_utf8_bytes(mut bytes: Vec<u8>) -> Result<Self, DpapiError> {
        if std::str::from_utf8(&bytes).is_err() {
            wipe_bytes(&mut bytes);
            return Err(DpapiError::InvalidUtf8);
        }
        Ok(Self { inner: bytes })
    }

    pub fn as_str(&self) -> &str {
        // SAFETY: Constructors only accept valid UTF-8 bytes (`String` or validated `Vec<u8>`),
        // and `inner` is never mutated until `Drop`.
        unsafe { std::str::from_utf8_unchecked(&self.inner) }
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn clear(&mut self) {
        wipe_bytes(&mut self.inner);
        self.inner.clear();
    }
}

impl PartialEq for SecretString {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl Eq for SecretString {}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        wipe_bytes(&mut self.inner);
    }
}

/// Zeroes a `String`'s backing bytes with volatile writes and resets length to 0.
fn wipe_string(value: &mut String) {
    // SAFETY: Overwriting every byte with 0x00 leaves valid UTF-8 (NUL bytes), and `clear()`
    // immediately resets the length to 0 before returning.
    unsafe {
        wipe_bytes(value.as_bytes_mut());
    }
    value.clear();
}

struct LocalAllocBlobGuard {
    blob: CRYPT_INTEGER_BLOB,
    wipe_on_drop: bool,
}

impl LocalAllocBlobGuard {
    fn as_slice(&self) -> &[u8] {
        if self.blob.pbData.is_null() || self.blob.cbData == 0 {
            return &[];
        }
        // SAFETY: DPAPI guarantees `pbData` points to `cbData` initialized bytes allocated via
        // `LocalAlloc` until we call `LocalFree`.
        unsafe { slice::from_raw_parts(self.blob.pbData, self.blob.cbData as usize) }
    }
}

impl Drop for LocalAllocBlobGuard {
    fn drop(&mut self) {
        if self.blob.pbData.is_null() {
            return;
        }
        if self.wipe_on_drop && self.blob.cbData > 0 {
            // SAFETY: `pbData` is a writable `LocalAlloc` buffer of length `cbData`.
            let buf =
                unsafe { slice::from_raw_parts_mut(self.blob.pbData, self.blob.cbData as usize) };
            wipe_bytes(buf);
        }
        // SAFETY: `pbData` was returned by `CryptProtectData` / `CryptUnprotectData` and must be
        // released once with `LocalFree`.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.blob.pbData.cast()))) };
        self.blob.pbData = ptr::null_mut();
        self.blob.cbData = 0;
    }
}

/// Protects `plaintext` with Windows DPAPI (`CurrentUser`, null entropy, no UI)
/// and returns a standard Base64 string interoperable with C# `DpapiStringProtector`.
pub fn protect_to_base64(plaintext: &str) -> Result<String, DpapiError> {
    if plaintext.is_empty() {
        return Err(DpapiError::EmptyInput);
    }
    let plain_bytes = plaintext.as_bytes();
    let cb_data = u32::try_from(plain_bytes.len()).map_err(|_| DpapiError::InputTooLarge)?;

    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: plain_bytes.as_ptr().cast_mut(),
    };
    let mut output_blob = CRYPT_INTEGER_BLOB::default();

    // SAFETY: `input_blob` points to valid bytes for the duration of this call; null entropy and
    // `CRYPTPROTECT_UI_FORBIDDEN` match `CurrentUser` non-interactive protection. `output_blob` is
    // immediately owned by `LocalAllocBlobGuard`.
    unsafe {
        CryptProtectData(
            &input_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output_blob,
        )?;
    }

    let guard = LocalAllocBlobGuard {
        blob: output_blob,
        wipe_on_drop: false,
    };
    Ok(BASE64_STANDARD.encode(guard.as_slice()))
}

/// Unprotects a Base64 DPAPI (`CurrentUser`) blob into a zeroizing `SecretString`.
pub fn unprotect_from_base64(protected_base64: &str) -> Result<SecretString, DpapiError> {
    let trimmed = protected_base64.trim();
    if trimmed.is_empty() {
        return Err(DpapiError::EmptyInput);
    }
    let mut protected_bytes = BASE64_STANDARD.decode(trimmed)?;
    let cb_data = match u32::try_from(protected_bytes.len()) {
        Ok(len) => len,
        Err(_) => {
            wipe_bytes(&mut protected_bytes);
            return Err(DpapiError::InputTooLarge);
        }
    };

    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: protected_bytes.as_mut_ptr(),
    };
    let mut output_blob = CRYPT_INTEGER_BLOB::default();

    // SAFETY: `input_blob` references valid decoded ciphertext bytes for this call, and
    // `output_blob` is immediately wrapped in `LocalAllocBlobGuard` which zeroes and frees it.
    let status = unsafe {
        CryptUnprotectData(
            &input_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output_blob,
        )
    };
    wipe_bytes(&mut protected_bytes);
    status?;

    let guard = LocalAllocBlobGuard {
        blob: output_blob,
        wipe_on_drop: true,
    };
    SecretString::from_utf8_bytes(guard.as_slice().to_vec())
}

/// In-memory cache pairing a Base64 DPAPI blob with its zeroizing decrypted `SecretString`.
///
/// Cache invalidation immediately wipes the previous plaintext buffer.
#[derive(Debug, Default)]
pub struct CredentialCache {
    cached_protected: Option<String>,
    cached_plaintext: Option<SecretString>,
}

impl CredentialCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the decrypted credential for `protected`, using the cache when unchanged.
    ///
    /// Invalidates the cache immediately when `protected` becomes `None` or blank.
    pub fn read(&mut self, protected: Option<&str>) -> Result<Option<&str>, DpapiError> {
        let Some(blob) = protected.map(str::trim).filter(|s| !s.is_empty()) else {
            self.invalidate();
            return Ok(None);
        };

        if self.cached_protected.as_deref() == Some(blob)
            && let Some(ref secret) = self.cached_plaintext
        {
            return Ok(Some(secret.as_str()));
        }

        self.invalidate();
        let plain = unprotect_from_base64(blob)?;
        self.cached_protected = Some(blob.to_owned());
        self.cached_plaintext = Some(plain);
        Ok(self.cached_plaintext.as_ref().map(SecretString::as_str))
    }

    /// Seals `plaintext` into a DPAPI Base64 blob (reusing `existing_protected` when it already
    /// decrypts to the same trimmed secret) and verifies round-trip integrity.
    pub fn seal_plaintext(
        &mut self,
        plaintext: &str,
        existing_protected: Option<&str>,
    ) -> Result<String, DpapiError> {
        let trimmed = plaintext.trim();
        if trimmed.is_empty() {
            self.invalidate();
            return Err(DpapiError::EmptyInput);
        }

        if let Some(existing) = existing_protected.map(str::trim).filter(|s| !s.is_empty()) {
            if self.cached_protected.as_deref() == Some(existing)
                && self
                    .cached_plaintext
                    .as_ref()
                    .is_some_and(|s| s.as_str() == trimmed)
            {
                return Ok(existing.to_owned());
            }
            if let Ok(decrypted) = unprotect_from_base64(existing) {
                let matches = decrypted.as_str() == trimmed;
                self.cached_protected = Some(existing.to_owned());
                self.cached_plaintext = Some(decrypted);
                if matches {
                    return Ok(existing.to_owned());
                }
            }
        }

        let protected = protect_to_base64(trimmed)?;
        let round_trip = unprotect_from_base64(&protected)?;
        if round_trip.as_str() != trimmed {
            return Err(DpapiError::VerificationFailed);
        }

        self.cached_protected = Some(protected.clone());
        self.cached_plaintext = Some(round_trip);
        Ok(protected)
    }

    /// Clears the cached blob and immediately wipes the decrypted secret from memory.
    pub fn invalidate(&mut self) {
        self.cached_protected = None;
        if let Some(mut secret) = self.cached_plaintext.take() {
            secret.clear();
        }
    }
}

impl Drop for CredentialCache {
    fn drop(&mut self) {
        self.invalidate();
    }
}
