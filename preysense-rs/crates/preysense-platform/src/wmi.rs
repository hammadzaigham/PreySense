//! Native COM `IWbemLocator` / `IWbemServices` WMI client infrastructure
//! (zero PowerShell / `System.Management`), mockable session trait, Acer ACPI
//! power-source event decoding, and LCD Overdrive WMI helper.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use preysense_contracts::PowerSourceKind;
use preysense_defs::wmi as wmi_defs;
use thiserror::Error;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
use windows::Win32::System::Variant::{
    VT_ARRAY, VT_BOOL, VT_BSTR, VT_I4, VT_I8, VT_NULL, VT_UI1, VT_UI4, VT_UI8,
};
use windows::Win32::System::Wmi::{
    IWbemCallResult, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_CONNECT_USE_MAX_WAIT,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_NONSYSTEM_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_FALSE,
    WBEM_S_TIMEDOUT, WbemLocator,
};
use windows_core::{BSTR, HRESULT, Interface, PCWSTR};

use crate::com::{ComGuard, OwnedVariant};
use crate::win32::to_wide_null;

/// Error returned by native COM/WMI operations or mocked WMI sessions.
#[derive(Debug, Error)]
pub enum WmiError {
    #[error("COM initialization failed: {0}")]
    ComInit(String),
    #[error("WMI connection to '{namespace}' failed: {message}")]
    Connect { namespace: String, message: String },
    #[error("WMI operation '{operation}' failed: {message}")]
    Operation {
        operation: &'static str,
        message: String,
    },
    #[error("WMI object '{0}' not found")]
    NotFound(String),
    #[error("WMI invalid argument: {0}")]
    InvalidArgument(String),
}

/// Owned, thread-safe value representation extracted from a WMI `VARIANT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WmiValue {
    Null,
    Bool(bool),
    U8(u8),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    String(String),
    ByteArray(Vec<u8>),
}

impl WmiValue {
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Self::U8(v) => Some(v as u64),
            Self::U32(v) => Some(v as u64),
            Self::U64(v) => Some(v),
            Self::I32(v) if v >= 0 => Some(v as u64),
            Self::I64(v) if v >= 0 => Some(v as u64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::ByteArray(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    fn to_variant(&self) -> Result<OwnedVariant, WmiError> {
        match self {
            Self::Null => Ok(OwnedVariant::default()),
            Self::Bool(v) => Ok(OwnedVariant::from_bool(*v)),
            Self::U8(v) => Ok(OwnedVariant::from_u32(*v as u32)),
            Self::I32(v) => Ok(OwnedVariant::from_i32(*v)),
            Self::U32(v) => Ok(OwnedVariant::from_u32(*v)),
            Self::I64(v) => Ok(OwnedVariant::from_i64(*v)),
            Self::U64(v) => Ok(OwnedVariant::from_u64(*v)),
            Self::String(s) => Ok(OwnedVariant::from_bstr(s)),
            Self::ByteArray(bytes) => OwnedVariant::from_bytes(bytes).map_err(|e| {
                WmiError::InvalidArgument(format!("SAFEARRAY conversion failed: {e}"))
            }),
        }
    }

    fn from_variant(variant: &OwnedVariant) -> Self {
        let vt = variant.vt();
        if vt == 0 || vt == VT_NULL.0 {
            Self::Null
        } else if vt == VT_BOOL.0 {
            variant.to_bool().map_or(Self::Null, Self::Bool)
        } else if vt == VT_I4.0 {
            variant.to_i32().map_or(Self::Null, Self::I32)
        } else if vt == VT_I8.0 {
            variant.to_i64().map_or(Self::Null, Self::I64)
        } else if vt == VT_UI4.0 {
            variant.to_u32().map_or(Self::Null, Self::U32)
        } else if vt == VT_UI8.0 {
            variant.to_u64().map_or(Self::Null, Self::U64)
        } else if vt == VT_BSTR.0 {
            variant.to_string_value().map_or(Self::Null, Self::String)
        } else if vt == (VT_ARRAY | VT_UI1).0 {
            variant.to_bytes().map_or(Self::Null, Self::ByteArray)
        } else if let Some(v) = variant.to_u64() {
            Self::U64(v)
        } else {
            Self::Null
        }
    }
}

/// Snapshot of a WMI object's properties (safe to inspect without live COM proxies).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WmiObject {
    pub path: Option<String>,
    pub properties: BTreeMap<String, WmiValue>,
}

impl WmiObject {
    pub fn get(&self, name: &str) -> Option<&WmiValue> {
        self.properties.get(name)
    }

    pub fn get_u64(&self, name: &str) -> Option<u64> {
        self.properties.get(name).and_then(WmiValue::as_u64)
    }

    pub fn get_bytes(&self, name: &str) -> Option<&[u8]> {
        self.properties.get(name).and_then(WmiValue::as_bytes)
    }

    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.properties.get(name).and_then(WmiValue::as_str)
    }
}

/// Mockable WMI session trait consumed by higher-level hardware adapters.
pub trait WmiSession {
    fn namespace(&self) -> &str;
    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError>;
    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError>;
    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError>;
}

const WMI_TIMEOUT: Duration = Duration::from_secs(5);

fn check_status(operation: &'static str, hr: HRESULT) -> Result<(), WmiError> {
    if hr.0 == WBEM_S_TIMEDOUT.0 {
        return Err(WmiError::Operation {
            operation,
            message: "WMI wait timed out".into(),
        });
    }
    hr.ok().map_err(|e| WmiError::Operation {
        operation,
        message: e.to_string(),
    })
}

fn query_has_row(hr: HRESULT, returned: u32) -> Result<bool, WmiError> {
    check_status("IEnumWbemClassObject::Next", hr)?;
    match (hr.0, returned) {
        (0, 1) => Ok(true),
        (status, 0) if status == WBEM_S_FALSE.0 => Ok(false),
        _ => Err(WmiError::Operation {
            operation: "IEnumWbemClassObject::Next",
            message: format!("Unexpected status {hr:?} with {returned} rows"),
        }),
    }
}

/// Native COM WMI client holding a reusable `IWbemServices` proxy.
/// Intended to live on a single dedicated MTA worker thread.
pub struct NativeWmiClient {
    namespace: String,
    // Retain a timed-out call until its provider finishes. Do not issue
    // competing operations on this session while it is still in flight.
    pending: Option<IWbemCallResult>,
    services: IWbemServices,
    // Declared last so `services` is released before `CoUninitialize` runs on drop.
    _com: ComGuard,
}

impl std::fmt::Debug for NativeWmiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeWmiClient")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

impl NativeWmiClient {
    /// Connects to the given WMI namespace (e.g., `root\wmi` or `root\cimv2`).
    pub fn connect(namespace: &str) -> Result<Self, WmiError> {
        let com = ComGuard::init_mta().map_err(|e| WmiError::ComInit(e.to_string()))?;

        // SAFETY: `WbemLocator` is the documented in-proc CLSID for WMI client connections.
        let locator: IWbemLocator = unsafe {
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
        }
        .map_err(|e| WmiError::Connect {
            namespace: namespace.to_string(),
            message: format!("CoCreateInstance(WbemLocator): {e}"),
        })?;

        let ns_bstr = BSTR::from(namespace);
        // SAFETY: Valid `IWbemLocator` and `BSTR` namespace string.
        let services = unsafe {
            locator.ConnectServer(
                &ns_bstr,
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &BSTR::new(),
                None,
            )
        }
        .map_err(|e| WmiError::Connect {
            namespace: namespace.to_string(),
            message: format!("ConnectServer: {e}"),
        })?;

        // SAFETY: Configures standard NTLM impersonation blanket on the returned proxy.
        unsafe {
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
        }
        .map_err(|e| WmiError::Connect {
            namespace: namespace.to_string(),
            message: format!("CoSetProxyBlanket: {e}"),
        })?;

        Ok(Self {
            pending: None,
            _com: com,
            namespace: namespace.to_string(),
            services,
        })
    }

    pub fn connect_acer_wmi() -> Result<Self, WmiError> {
        Self::connect(wmi_defs::NAMESPACE)
    }

    fn extract_properties(obj: &IWbemClassObject) -> Result<WmiObject, WmiError> {
        let mut properties = BTreeMap::new();
        // SAFETY: Enumerates non-system properties on a valid `IWbemClassObject`.
        unsafe {
            obj.BeginEnumeration(WBEM_FLAG_NONSYSTEM_ONLY.0)
                .map_err(|e| WmiError::Operation {
                    operation: "BeginEnumeration",
                    message: e.to_string(),
                })?;
            loop {
                let mut name = BSTR::new();
                let mut val = windows::Win32::System::Variant::VARIANT::default();
                let mut cim_type = 0i32;
                let mut flavor = 0i32;
                let hr = obj.Next(0, &mut name, &mut val, &mut cim_type, &mut flavor);
                if let Err(e) = hr {
                    let _ = obj.EndEnumeration();
                    return Err(WmiError::Operation {
                        operation: "IWbemClassObject::Next",
                        message: e.to_string(),
                    });
                }
                if name.is_empty() {
                    break;
                }
                let prop_name = String::from_utf16_lossy(&name);
                let owned_val = OwnedVariant::from_raw(val);
                properties.insert(prop_name, WmiValue::from_variant(&owned_val));
            }
            obj.EndEnumeration().map_err(|e| WmiError::Operation {
                operation: "EndEnumeration",
                message: e.to_string(),
            })?;
        }
        Ok(WmiObject {
            path: None,
            properties,
        })
    }

    fn finish_call(
        &mut self,
        operation: &'static str,
        wait_ms: i32,
    ) -> Result<Option<IWbemClassObject>, WmiError> {
        let call = self.pending.as_ref().ok_or_else(|| WmiError::Operation {
            operation,
            message: "Missing WMI completion object".into(),
        })?;
        let mut result = None::<IWbemClassObject>;
        // SAFETY: Preserve the positive WBEM_S_TIMEDOUT HRESULT that the projected
        // method discards. The COM out pointer owns one reference on success.
        let hr = unsafe {
            (call.vtable().GetResultObject)(call.as_raw(), wait_ms, (&raw mut result).cast())
        };
        if hr.0 != WBEM_S_TIMEDOUT.0 {
            self.pending = None;
        }
        check_status(operation, hr)?;
        Ok(result)
    }

    fn check_pending(&mut self) -> Result<(), WmiError> {
        if self.pending.is_some() {
            self.finish_call("Previous WMI operation", 0)?;
        }
        Ok(())
    }

    fn get_raw_object(&mut self, object_path: &str) -> Result<IWbemClassObject, WmiError> {
        let path_bstr = BSTR::from(object_path);
        self.check_pending()?;
        // SAFETY: Semisynchronous GetObject writes a completion proxy into an empty slot.
        unsafe {
            self.services.GetObject(
                &path_bstr,
                WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
                None,
                Some(&mut self.pending),
            )
        }
        .map_err(|e| WmiError::Operation {
            operation: "GetObject",
            message: format!("{object_path}: {e}"),
        })?;
        self.finish_call("GetObject", WMI_TIMEOUT.as_millis() as i32)?
            .ok_or_else(|| WmiError::NotFound(object_path.to_string()))
    }
}

impl WmiSession for NativeWmiClient {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        let obj = self.get_raw_object(object_path)?;
        let mut extracted = Self::extract_properties(&obj)?;
        extracted.path = Some(object_path.to_string());
        Ok(extracted)
    }

    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        self.check_pending()?;
        let started = Instant::now();
        let lang = BSTR::from("WQL");
        let query = BSTR::from(wql);
        // SAFETY: Forward-only + return-immediately avoids server-side buffering bloat in WmiPrvSE.exe.
        let enumerator = unsafe {
            self.services.ExecQuery(
                &lang,
                &query,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }
        .map_err(|e| WmiError::Operation {
            operation: "ExecQuery",
            message: format!("{wql}: {e}"),
        })?;

        let mut results = Vec::new();
        loop {
            let mut batch: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            let wait = WMI_TIMEOUT.saturating_sub(started.elapsed()).as_millis() as i32;
            if wait == 0 {
                return Err(WmiError::Operation {
                    operation: "ExecQuery",
                    message: "WMI query timed out".into(),
                });
            }
            // SAFETY: Single-element output slice, bounded by the remaining query budget.
            let hr = unsafe { enumerator.Next(wait, &mut batch, &mut returned) };
            if !query_has_row(hr, returned)? {
                break;
            }
            let obj = batch[0].take().ok_or_else(|| WmiError::Operation {
                operation: "ExecQuery",
                message: "WMI returned an empty row".into(),
            })?;
            results.push(Self::extract_properties(&obj)?);
        }
        Ok(results)
    }

    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        let class_name = object_path.split('.').next().unwrap_or(object_path);
        let class_obj = self.get_raw_object(class_name)?;
        let method_bstr = BSTR::from(method_name);

        let mut in_sig: Option<IWbemClassObject> = None;
        // SAFETY: `GetMethod` retrieves the input signature class object for `method_name`.
        unsafe { class_obj.GetMethod(&method_bstr, 0, &mut in_sig, std::ptr::null_mut()) }
            .map_err(|e| WmiError::Operation {
                operation: "GetMethod",
                message: format!("{class_name}.{method_name}: {e}"),
            })?;

        let in_instance = if let Some(sig) = in_sig {
            // SAFETY: Instantiates input parameter object from its signature.
            let inst = unsafe { sig.SpawnInstance(0) }.map_err(|e| WmiError::Operation {
                operation: "SpawnInstance",
                message: e.to_string(),
            })?;
            for (name, value) in inputs {
                let name_wide = to_wide_null(name);
                let variant = value.to_variant()?;
                // SAFETY: `name_wide` is null-terminated; `variant` is owned for the call duration.
                unsafe { inst.Put(PCWSTR(name_wide.as_ptr()), 0, variant.as_raw(), 0) }.map_err(
                    |e| WmiError::Operation {
                        operation: "Put",
                        message: format!("{method_name}({name}): {e}"),
                    },
                )?;
            }
            Some(inst)
        } else {
            None
        };

        let path_bstr = BSTR::from(object_path);
        // SAFETY: The input instance lives through dispatch and the empty slot
        // receives the semisynchronous completion proxy.
        unsafe {
            self.services.ExecMethod(
                &path_bstr,
                &method_bstr,
                WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
                in_instance.as_ref(),
                None,
                Some(&mut self.pending),
            )
        }
        .map_err(|e| WmiError::Operation {
            operation: "ExecMethod",
            message: format!("{object_path}.{method_name}: {e}"),
        })?;

        match self.finish_call("ExecMethod", WMI_TIMEOUT.as_millis() as i32)? {
            Some(out) => {
                let mut extracted = Self::extract_properties(&out)?;
                extracted.path = Some(format!("{object_path}.{method_name}"));
                Ok(extracted)
            }
            None => Ok(WmiObject::default()),
        }
    }
}

/// Decodes Acer `APGeEvent` power-source transition payload bytes (`[0x08, code, ...]`).
pub fn try_parse_acer_power_event(detail: &[u8]) -> Option<PowerSourceKind> {
    if detail.len() < 2 || detail[0] != 0x08 {
        return None;
    }
    match detail[1] {
        0 => Some(PowerSourceKind::Battery),
        1 | 4 => Some(PowerSourceKind::Ac),
        _ => None,
    }
}

/// Acer internal-panel LCD Overdrive control (`GetGamingProfile` / `SetGamingProfile`).
/// Rejects unsupported sentinel bytes (e.g. `0xFF`); never addresses external monitors.
pub struct LcdOverdriveControl<F> {
    send: F,
}

impl<F> std::fmt::Debug for LcdOverdriveControl<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LcdOverdriveControl")
            .finish_non_exhaustive()
    }
}

impl<F> LcdOverdriveControl<F>
where
    F: FnMut(&str, u64) -> Option<u64>,
{
    pub const GET_PROFILE_METHOD: &'static str = "GetGamingProfile";
    pub const SET_PROFILE_METHOD: &'static str = wmi_defs::METHOD_SET_PROFILE;
    pub const SELECTION: u64 = 0x10;
    pub const ENABLED_BIT: u64 = 1u64 << 48;

    pub fn new(send: F) -> Self {
        Self { send }
    }

    /// Reads internal-panel overdrive state from profile selector byte 6 (`output >> 48`).
    /// Returns `None` when unsupported (`> 1`, e.g. `0xFF`) or when the WMI call fails.
    pub fn try_get(&mut self) -> Option<bool> {
        let output = (self.send)(Self::GET_PROFILE_METHOD, 0)?;
        let state = (output >> 48) & 0xFF;
        if state > 1 {
            return None;
        }
        Some(state == 1)
    }

    /// Sets internal-panel overdrive state, skipping redundant writes and verifying readback.
    pub fn set(&mut self, enabled: bool) -> bool {
        let Some(current) = self.try_get() else {
            return false;
        };
        if current == enabled {
            return true;
        }
        let arg = Self::SELECTION | if enabled { Self::ENABLED_BIT } else { 0 };
        if (self.send)(Self::SET_PROFILE_METHOD, arg).is_none() {
            return false;
        }
        self.try_get() == Some(enabled)
    }
}

/// Recorded WMI method call captured by `MockWmiSession`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedWmiCall {
    pub object_path: String,
    pub method_name: String,
    pub inputs: Vec<(String, WmiValue)>,
}

/// Deterministic mock WMI session for unit testing without `WmiPrvSE.exe`.
#[derive(Debug, Default)]
pub struct MockWmiSession {
    pub namespace: String,
    pub objects: BTreeMap<String, WmiObject>,
    pub query_results: BTreeMap<String, Vec<WmiObject>>,
    pub method_responses: BTreeMap<(String, String), WmiObject>,
    pub recorded_calls: Vec<RecordedWmiCall>,
}

impl MockWmiSession {
    pub fn new(namespace: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
            ..Default::default()
        }
    }
}

impl WmiSession for MockWmiSession {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        self.objects
            .get(object_path)
            .cloned()
            .ok_or_else(|| WmiError::NotFound(object_path.to_string()))
    }

    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        Ok(self.query_results.get(wql).cloned().unwrap_or_default())
    }

    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        self.recorded_calls.push(RecordedWmiCall {
            object_path: object_path.to_string(),
            method_name: method_name.to_string(),
            inputs: inputs
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect(),
        });
        let key = (object_path.to_string(), method_name.to_string());
        self.method_responses
            .get(&key)
            .cloned()
            .ok_or_else(|| WmiError::NotFound(format!("{object_path}.{method_name}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_timeout_and_failure_cannot_masquerade_as_end_of_data() {
        assert!(query_has_row(HRESULT(0), 1).unwrap());
        assert!(!query_has_row(HRESULT(WBEM_S_FALSE.0), 0).unwrap());
        for count in [0, 1] {
            assert!(query_has_row(HRESULT(WBEM_S_TIMEDOUT.0), count).is_err());
            assert!(query_has_row(windows::Win32::Foundation::E_FAIL, count).is_err());
        }
        assert!(query_has_row(HRESULT(0), 0).is_err());
    }

    #[test]
    fn acer_power_event_matches_oracle() {
        assert_eq!(
            try_parse_acer_power_event(&[0x08, 0x00]),
            Some(PowerSourceKind::Battery)
        );
        assert_eq!(
            try_parse_acer_power_event(&[0x08, 0x01]),
            Some(PowerSourceKind::Ac)
        );
        assert_eq!(
            try_parse_acer_power_event(&[0x08, 0x04]),
            Some(PowerSourceKind::Ac)
        );
        assert_eq!(try_parse_acer_power_event(&[0x08, 0x02]), None);
        assert_eq!(try_parse_acer_power_event(&[0x07, 0x01]), None);
        assert_eq!(try_parse_acer_power_event(&[0x08]), None);
    }

    #[test]
    fn lcd_overdrive_skips_noop_rejects_ff_and_verifies_readback() {
        let state = std::cell::Cell::new(0xFFu64 << 48);
        let writes = std::cell::Cell::new(0usize);
        {
            let mut ctrl = LcdOverdriveControl::new(|method, _arg| {
                if method == LcdOverdriveControl::<fn(&str, u64) -> Option<u64>>::GET_PROFILE_METHOD
                {
                    Some(state.get())
                } else {
                    writes.set(writes.get() + 1);
                    Some(0)
                }
            });
            assert_eq!(ctrl.try_get(), None);
            assert!(!ctrl.set(true));
            assert_eq!(writes.get(), 0);
        }

        state.set(0);
        let mut ctrl = LcdOverdriveControl::new(|method, arg| {
            if method == "GetGamingProfile" {
                Some(state.get())
            } else {
                writes.set(writes.get() + 1);
                state.set(arg & (1u64 << 48));
                Some(0)
            }
        });
        assert_eq!(ctrl.try_get(), Some(false));
        assert!(ctrl.set(false));
        assert_eq!(writes.get(), 0);
        assert!(ctrl.set(true));
        assert_eq!(writes.get(), 1);
        assert_eq!(ctrl.try_get(), Some(true));
    }

    #[test]
    fn mock_wmi_session_records_method_calls() {
        let mut session = MockWmiSession::new(wmi_defs::NAMESPACE);
        let mut out = WmiObject::default();
        out.properties
            .insert("gmOutput".into(), WmiValue::U64(0x0001_0000));
        session.method_responses.insert(
            (
                "AcerGamingFunction.InstanceName='ACPI\\PNP0C14\\0'".into(),
                wmi_defs::METHOD_GET_MISC_SETTING.into(),
            ),
            out,
        );
        let res = session
            .exec_method(
                "AcerGamingFunction.InstanceName='ACPI\\PNP0C14\\0'",
                wmi_defs::METHOD_GET_MISC_SETTING,
                &[("gmInput", WmiValue::U32(0x0A))],
            )
            .expect("mock method");
        assert_eq!(res.get_u64("gmOutput"), Some(0x0001_0000));
        assert_eq!(session.recorded_calls.len(), 1);
    }

    #[test]
    fn wmi_value_i64_preserves_signed_variant_type() {
        let v = WmiValue::I64(-123_456_789_012)
            .to_variant()
            .expect("i64 variant");
        assert_eq!(v.vt(), VT_I8.0);
        assert_eq!(WmiValue::from_variant(&v), WmiValue::I64(-123_456_789_012));
    }
}
