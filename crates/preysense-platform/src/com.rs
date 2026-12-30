//! RAII COM apartment guard and safe `BSTR` / `VARIANT` wrappers.

use std::marker::PhantomData;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayDestroy, SafeArrayGetLBound,
    SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_ARRAY, VT_BOOL, VT_BSTR, VT_I1, VT_I2,
    VT_I4, VT_I8, VT_UI1, VT_UI2, VT_UI4, VariantToBoolean, VariantToInt32, VariantToInt64,
    VariantToStringAlloc, VariantToUInt32, VariantToUInt64,
};
use windows_core::{BSTR, HRESULT};

/// Requested COM apartment threading model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComApartmentKind {
    MultiThreaded,
    ApartmentThreaded,
}

/// RAII guard for a thread's COM apartment initialization.
/// Calls `CoUninitialize` on drop **only** if this guard returned `S_OK` or `S_FALSE`
/// (never when `RPC_E_CHANGED_MODE` indicates another apartment already owns the thread).
pub struct ComGuard {
    kind: ComApartmentKind,
    owns_init: bool,
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for ComGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComGuard")
            .field("kind", &self.kind)
            .field("owns_init", &self.owns_init)
            .finish()
    }
}

impl ComGuard {
    /// Initializes COM on the current thread with the requested apartment model.
    pub fn initialize(kind: ComApartmentKind) -> windows_core::Result<Self> {
        let coinit = match kind {
            ComApartmentKind::MultiThreaded => COINIT_MULTITHREADED,
            ComApartmentKind::ApartmentThreaded => COINIT_APARTMENTTHREADED,
        };
        // SAFETY: `CoInitializeEx` with null reserved pointer is always valid on a thread.
        let hr: HRESULT = unsafe { CoInitializeEx(None, coinit) };
        if hr.is_ok() {
            Ok(Self {
                kind,
                owns_init: true,
                _not_send: PhantomData,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                kind,
                owns_init: false,
                _not_send: PhantomData,
            })
        } else {
            Err(windows_core::Error::from_hresult(hr))
        }
    }

    pub fn init_mta() -> windows_core::Result<Self> {
        Self::initialize(ComApartmentKind::MultiThreaded)
    }

    pub fn init_sta() -> windows_core::Result<Self> {
        Self::initialize(ComApartmentKind::ApartmentThreaded)
    }

    pub const fn kind(&self) -> ComApartmentKind {
        self.kind
    }

    /// True if this guard must balance `CoUninitialize` when dropped.
    pub const fn owns_init(&self) -> bool {
        self.owns_init
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owns_init {
            // SAFETY: Paired with a succeeding `CoInitializeEx` on this exact thread (`!Send`).
            unsafe {
                CoUninitialize();
            }
            self.owns_init = false;
        }
    }
}

/// Safe owned wrapper around a COM `BSTR` string.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OwnedBstr(BSTR);

impl OwnedBstr {
    pub fn new(value: &str) -> Self {
        Self(BSTR::from(value))
    }

    pub fn from_raw(bstr: BSTR) -> Self {
        Self(bstr)
    }

    pub fn as_bstr(&self) -> &BSTR {
        &self.0
    }

    pub fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Safe owned wrapper around a COM `VARIANT` with typed constructors and extractors.
/// Underlying `VARIANT` implements `Drop` via `VariantClear` in `windows-rs`.
#[derive(Clone, Default)]
pub struct OwnedVariant(VARIANT);

impl std::fmt::Debug for OwnedVariant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedVariant")
            .field("vt", &self.vt())
            .finish()
    }
}

impl OwnedVariant {
    pub fn from_raw(variant: VARIANT) -> Self {
        Self(variant)
    }

    pub fn as_raw(&self) -> &VARIANT {
        &self.0
    }

    pub fn into_raw(self) -> VARIANT {
        self.0
    }

    pub fn vt(&self) -> u16 {
        // SAFETY: `Anonymous.Anonymous.vt` is the active tag field of every `VARIANT`.
        unsafe { self.0.Anonymous.Anonymous.vt.0 }
    }

    pub fn from_bool(value: bool) -> Self {
        Self(VARIANT::from(value))
    }

    pub fn from_u8(value: u8) -> Self {
        let mut v = VARIANT::default();
        v.Anonymous = VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI1,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { bVal: value },
            }),
        };
        Self(v)
    }

    pub fn from_i16(value: i16) -> Self {
        let mut v = VARIANT::default();
        v.Anonymous = VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I2,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { iVal: value },
            }),
        };
        Self(v)
    }

    pub fn from_i32(value: i32) -> Self {
        Self(VARIANT::from(value))
    }

    pub fn from_i64(value: i64) -> Self {
        Self(VARIANT::from(value))
    }

    pub fn from_u32(value: u32) -> Self {
        Self(VARIANT::from(value))
    }

    pub fn from_u64(value: u64) -> Self {
        Self(VARIANT::from(value))
    }

    pub fn from_bstr(value: &str) -> Self {
        Self(VARIANT::from(BSTR::from(value)))
    }

    /// Constructs a `VT_ARRAY | VT_UI1` `VARIANT` containing a copy of `bytes`.
    pub fn from_bytes(bytes: &[u8]) -> windows_core::Result<Self> {
        let len = i32::try_from(bytes.len()).map_err(|_| {
            windows_core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG)
        })? as u32;
        // SAFETY: Creates a 1-D vector of `VT_UI1` elements owned by the returned `VARIANT`.
        let psa = unsafe { SafeArrayCreateVector(VT_UI1, 0, len) };
        if psa.is_null() {
            return Err(windows_core::Error::from_hresult(
                windows::Win32::Foundation::E_OUTOFMEMORY,
            ));
        }

        if !bytes.is_empty() {
            let mut data_ptr = std::ptr::null_mut();
            // SAFETY: `psa` is a valid non-null SAFEARRAY pointer just created above.
            let lock_res = unsafe { SafeArrayAccessData(psa, &mut data_ptr) };
            if let Err(err) = lock_res {
                // SAFETY: `psa` has not been transferred to a `VARIANT` yet, so free it here.
                unsafe {
                    let _ = SafeArrayDestroy(psa);
                }
                return Err(err);
            }
            if data_ptr.is_null() {
                // SAFETY: Balance lock and destroy the untransferred SAFEARRAY.
                unsafe {
                    let _ = SafeArrayUnaccessData(psa);
                    let _ = SafeArrayDestroy(psa);
                }
                return Err(windows_core::Error::from_hresult(
                    windows::Win32::Foundation::E_FAIL,
                ));
            }
            // SAFETY: `data_ptr` holds `bytes.len()` writable bytes inside the locked SAFEARRAY.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data_ptr.cast::<u8>(), bytes.len());
                let _ = SafeArrayUnaccessData(psa);
            }
        }

        // Transfers ownership of `psa` into the `VARIANT` (freed on drop by `VariantClear`).
        let mut v = VARIANT::default();
        let inner = VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_ARRAY | VT_UI1,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { parray: psa },
            }),
        };
        v.Anonymous = inner;
        Ok(Self(v))
    }

    pub fn to_bool(&self) -> Option<bool> {
        if self.vt() == VT_BOOL.0 {
            // SAFETY: `self.0` is a valid initialized `VARIANT`.
            unsafe { VariantToBoolean(&self.0).ok().map(|b| b.as_bool()) }
        } else {
            None
        }
    }

    pub fn to_i32(&self) -> Option<i32> {
        let vt = self.vt();
        if vt == VT_I1.0 || vt == VT_I2.0 || vt == VT_I4.0 {
            // SAFETY: `self.0` is a valid initialized `VARIANT`.
            unsafe { VariantToInt32(&self.0).ok() }
        } else {
            None
        }
    }

    pub fn to_i64(&self) -> Option<i64> {
        if self.vt() == VT_I8.0 {
            // SAFETY: `self.0` is a valid initialized `VARIANT`.
            unsafe { VariantToInt64(&self.0).ok() }
        } else {
            None
        }
    }

    pub fn to_u8(&self) -> Option<u8> {
        if self.vt() == VT_UI1.0 {
            // SAFETY: `self.0` is a valid initialized `VARIANT`.
            unsafe { VariantToUInt32(&self.0).ok().and_then(|v| u8::try_from(v).ok()) }
        } else {
            None
        }
    }

    pub fn to_u32(&self) -> Option<u32> {
        let vt = self.vt();
        if vt == VT_UI1.0 || vt == VT_UI2.0 || vt == VT_UI4.0 {
            // SAFETY: `self.0` is a valid initialized `VARIANT`.
            unsafe { VariantToUInt32(&self.0).ok() }
        } else {
            None
        }
    }

    pub fn to_u64(&self) -> Option<u64> {
        // WMI often coerces integer out-params across UI4/UI8.
        // SAFETY: `self.0` is a valid initialized `VARIANT`.
        unsafe { VariantToUInt64(&self.0).ok() }
    }

    pub fn to_string_value(&self) -> Option<String> {
        if self.vt() == VT_BSTR.0 {
            // SAFETY: `VariantToStringAlloc` returns a CoTaskMem-allocated PWSTR wrapped in cleanup.
            let pwstr = unsafe { VariantToStringAlloc(&self.0).ok()? };
            // SAFETY: `pwstr` is valid and null-terminated until freed.
            let text = unsafe { pwstr.to_string().ok() };
            // SAFETY: Free memory allocated by `VariantToStringAlloc`.
            unsafe {
                windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast()));
            }
            text
        } else {
            None
        }
    }

    /// Reads a `VT_ARRAY | VT_UI1` `VARIANT` safely into a `Vec<u8>`.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        if self.vt() != (VT_ARRAY | VT_UI1).0 {
            return None;
        }
        // SAFETY: `vt` confirmed `VT_ARRAY | VT_UI1`, so `parray` is the active union member.
        let psa = unsafe { self.0.Anonymous.Anonymous.Anonymous.parray };
        if psa.is_null() {
            return Some(Vec::new());
        }
        // SAFETY: `psa` is a non-null SAFEARRAY pointer owned by `self`.
        unsafe {
            let lbound = SafeArrayGetLBound(psa, 1).ok()?;
            let ubound = SafeArrayGetUBound(psa, 1).ok()?;
            if ubound < lbound {
                return Some(Vec::new());
            }
            let count = usize::try_from(i64::from(ubound) - i64::from(lbound) + 1).ok()?;
            if count == 0 {
                return Some(Vec::new());
            }
            let mut data_ptr = std::ptr::null_mut();
            SafeArrayAccessData(psa, &mut data_ptr).ok()?;
            if data_ptr.is_null() {
                let _ = SafeArrayUnaccessData(psa);
                return None;
            }
            let mut out = vec![0u8; count];
            std::ptr::copy_nonoverlapping(data_ptr.cast::<u8>(), out.as_mut_ptr(), count);
            let _ = SafeArrayUnaccessData(psa);
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_guard_and_bstr_round_trip() {
        let g1 = ComGuard::init_mta().expect("MTA init should succeed or report changed mode");
        let b = OwnedBstr::new("root\\wmi");
        assert_eq!(b.to_string_lossy(), "root\\wmi");
        assert!(!b.is_empty());
        drop(g1);
    }

    #[test]
    fn variant_primitives_and_byte_array_round_trip() {
        let vb = OwnedVariant::from_bool(true);
        assert_eq!(vb.to_bool(), Some(true));

        let vi = OwnedVariant::from_i32(-42);
        assert_eq!(vi.to_i32(), Some(-42));

        let vu = OwnedVariant::from_u64(0x1234_5678_9ABC_DEF0);
        assert_eq!(vu.to_u64(), Some(0x1234_5678_9ABC_DEF0));

        let vs = OwnedVariant::from_bstr("AcerGamingFunction");
        assert_eq!(vs.to_string_value().as_deref(), Some("AcerGamingFunction"));

        let payload = [0x01u8, 0x02, 0x03, 0xFF, 0x00, 0x85];
        let va = OwnedVariant::from_bytes(&payload).expect("byte SAFEARRAY");
        assert_eq!(va.to_bytes().as_deref(), Some(&payload[..]));
    }
}
