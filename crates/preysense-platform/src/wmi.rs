//! Native COM `IWbemLocator` / `IWbemServices` WMI client infrastructure
//! (zero PowerShell / `System.Management`), mockable session trait, Acer ACPI
//! power-source event decoding, and LCD Overdrive WMI helper.

use std::collections::{BTreeMap, HashMap};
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
    VT_ARRAY, VT_BOOL, VT_BSTR, VT_I1, VT_I2, VT_I4, VT_I8, VT_NULL, VT_UI1, VT_UI2, VT_UI4,
    VT_UI8,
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
    #[error("WMI operation '{operation}' timed out and may still be in flight")]
    Stalled { operation: &'static str },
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
            // CIM_UINT64 commonly arrives as VT_BSTR, including on Acer providers.
            Self::String(ref s) => {
                let s = s.trim();
                match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    Some(hex) => u64::from_str_radix(hex, 16).ok(),
                    None => s.parse().ok(),
                }
            }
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
        } else if vt == VT_I1.0 || vt == VT_I2.0 || vt == VT_I4.0 {
            variant.to_i32().map_or(Self::Null, Self::I32)
        } else if vt == VT_I8.0 {
            variant.to_i64().map_or(Self::Null, Self::I64)
        } else if vt == VT_UI1.0 {
            variant.to_u8().map_or(Self::Null, Self::U8)
        } else if vt == VT_UI2.0 || vt == VT_UI4.0 {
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

/// Build a relative object path from a trusted class and a raw provider key.
/// Uses CIM/WMI double-quoted `__RELPATH` syntax (`Class.InstanceName="ACPI\\..."`)
/// because Windows WMI does not unescape `\\` inside single-quoted literals.
pub fn instance_path(class: &str, instance_name: &str) -> Result<String, WmiError> {
    if instance_name.trim().is_empty() || instance_name.chars().any(char::is_control) {
        return Err(WmiError::InvalidArgument("Invalid WMI InstanceName".into()));
    }
    let escaped = instance_name.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("{class}.InstanceName=\"{escaped}\""))
}

pub const WMI_TIMEOUT: Duration = Duration::from_secs(5);

fn check_status(operation: &'static str, hr: HRESULT) -> Result<(), WmiError> {
    if hr.0 == WBEM_S_TIMEDOUT.0 {
        return Err(WmiError::Stalled { operation });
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

struct CachedWmiMethod {
    method_bstr: BSTR,
    in_sig: Option<IWbemClassObject>,
    params: HashMap<String, (Vec<u16>, i32)>,
}

const MAX_WMI_CACHE_ENTRIES: usize = 64;

/// Native COM WMI client holding a reusable `IWbemServices` proxy.
/// Intended to live on a single dedicated MTA worker thread.
pub struct NativeWmiClient {
    namespace: String,
    // Retain a timed-out call until its provider finishes. Do not issue
    // competing operations on this session while it is still in flight.
    pending: Option<IWbemCallResult>,
    services: IWbemServices,
    class_cache: HashMap<String, IWbemClassObject>,
    method_cache: HashMap<(String, String), CachedWmiMethod>,
    path_bstr_cache: HashMap<String, BSTR>,
    // Declared last so COM proxies are released before `CoUninitialize` runs on drop.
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
            class_cache: HashMap::new(),
            method_cache: HashMap::new(),
            path_bstr_cache: HashMap::new(),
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
    fn invalidate_caches(&mut self) {
        self.class_cache.clear();
        self.method_cache.clear();
        self.path_bstr_cache.clear();
    }

    fn cached_path_bstr(&mut self, object_path: &str) -> BSTR {
        if let Some(bstr) = self.path_bstr_cache.get(object_path) {
            return bstr.clone();
        }
        let bstr = BSTR::from(object_path);
        if self.path_bstr_cache.len() >= MAX_WMI_CACHE_ENTRIES {
            self.path_bstr_cache.clear();
        }
        self.path_bstr_cache
            .insert(object_path.to_string(), bstr.clone());
        bstr
    }

    fn get_cached_class_object(&mut self, class_name: &str) -> Result<IWbemClassObject, WmiError> {
        if let Some(obj) = self.class_cache.get(class_name) {
            return Ok(obj.clone());
        }
        let obj = self.get_raw_object(class_name)?;
        if self.class_cache.len() >= MAX_WMI_CACHE_ENTRIES {
            self.class_cache.clear();
        }
        self.class_cache.insert(class_name.to_string(), obj.clone());
        Ok(obj)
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
                return Err(WmiError::Stalled {
                    operation: "ExecQuery",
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
        let key = (class_name.to_string(), method_name.to_string());
        if !self.method_cache.contains_key(&key) {
            let class_obj = self.get_cached_class_object(class_name)?;
            let method_bstr = BSTR::from(method_name);
            let mut in_sig: Option<IWbemClassObject> = None;
            // SAFETY: `GetMethod` retrieves the input signature class object for `method_name`.
            unsafe { class_obj.GetMethod(&method_bstr, 0, &mut in_sig, std::ptr::null_mut()) }
                .map_err(|e| {
                    self.invalidate_caches();
                    WmiError::Operation {
                        operation: "GetMethod",
                        message: format!("{class_name}.{method_name}: {e}"),
                    }
                })?;
            if self.method_cache.len() >= MAX_WMI_CACHE_ENTRIES {
                self.method_cache.clear();
            }
            self.method_cache.insert(
                key.clone(),
                CachedWmiMethod {
                    method_bstr,
                    in_sig,
                    params: HashMap::new(),
                },
            );
        }

        let (method_bstr, in_instance) = {
            let entry = self
                .method_cache
                .get_mut(&key)
                .expect("method cache entry inserted above");
            let method_bstr = entry.method_bstr.clone();
            let in_instance = if let Some(ref sig) = entry.in_sig {
                // SAFETY: Instantiates a clean input parameter object from its cached signature.
                let inst = unsafe { sig.SpawnInstance(0) }.map_err(|e| WmiError::Operation {
                    operation: "SpawnInstance",
                    message: e.to_string(),
                })?;
                for (name, value) in inputs {
                    let (name_wide, cim_type) = match entry.params.get(*name) {
                        Some(cached) => cached,
                        None => {
                            let name_wide = to_wide_null(name);
                            let mut cim_type = 0i32;
                            // SAFETY: Queries the parameter's CIMTYPE from the method input signature.
                            unsafe {
                                sig.Get(
                                    PCWSTR(name_wide.as_ptr()),
                                    0,
                                    std::ptr::null_mut(),
                                    Some(&mut cim_type),
                                    None,
                                )
                            }
                            .map_err(|e| WmiError::Operation {
                                operation: "Get",
                                message: format!("{method_name}({name}): {e}"),
                            })?;
                            entry
                                .params
                                .entry((*name).to_string())
                                .or_insert((name_wide, cim_type))
                        }
                    };
                    let variant = encode_variant_for_cimtype(value, *cim_type)?;
                    // SAFETY: `name_wide` is null-terminated; `variant` is owned for the call duration.
                    unsafe { inst.Put(PCWSTR(name_wide.as_ptr()), 0, variant.as_raw(), 0) }
                        .map_err(|e| WmiError::Operation {
                            operation: "Put",
                            message: format!("{method_name}({name}): {e}"),
                        })?;
                }
                Some(inst)
            } else {
                None
            };
            (method_bstr, in_instance)
        };

        let path_bstr = self.cached_path_bstr(object_path);
        // SAFETY: The input instance lives through dispatch and the empty slot
        // receives the semisynchronous completion proxy.
        let dispatch_res = unsafe {
            self.services.ExecMethod(
                &path_bstr,
                &method_bstr,
                WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
                in_instance.as_ref(),
                None,
                Some(&mut self.pending),
            )
        };
        if let Err(e) = dispatch_res {
            self.invalidate_caches();
            return Err(WmiError::Operation {
                operation: "ExecMethod",
                message: format!("{object_path}.{method_name}: {e}"),
            });
        }

        match self.finish_call("ExecMethod", WMI_TIMEOUT.as_millis() as i32) {
            Ok(Some(out)) => {
                let mut extracted = Self::extract_properties(&out)?;
                extracted.path = Some(format!("{object_path}.{method_name}"));
                Ok(extracted)
            }
            Ok(None) => Ok(WmiObject::default()),
            Err(err) => {
                if matches!(
                    err,
                    WmiError::Operation { .. } | WmiError::Stalled { .. } | WmiError::NotFound(_)
                ) {
                    self.invalidate_caches();
                }
                Err(err)
            }
        }
    }
}

/// Converts a `WmiValue` to the exact Automation `VARIANT` type mandated by
/// `IWbemClassObject::Put` for the parameter's WMI `CIMTYPE` bitmask.
///
/// In COM/WMI:
/// - `CIM_UINT32` (19) expects `VT_I4` (passing `VT_UI8` yields `0x80041005` `WBEM_E_TYPE_MISMATCH`).
/// - `CIM_UINT64` (21) and `CIM_SINT64` (20) expect decimal `VT_BSTR`.
/// - `CIM_UINT8` (17) expects `VT_UI1`.
/// - `CIM_SINT8` (16) and `CIM_SINT16` (2) expect `VT_I2`.
/// - `CIM_UINT16` (18) and `CIM_SINT32` (3) expect `VT_I4`.
fn encode_variant_for_cimtype(value: &WmiValue, cim_type: i32) -> Result<OwnedVariant, WmiError> {
    const CIM_FLAG_ARRAY: i32 = 0x2000;
    const CIM_SINT16: i32 = 2;
    const CIM_SINT32: i32 = 3;
    const CIM_STRING: i32 = 8;
    const CIM_BOOLEAN: i32 = 11;
    const CIM_SINT8: i32 = 16;
    const CIM_UINT8: i32 = 17;
    const CIM_UINT16: i32 = 18;
    const CIM_UINT32: i32 = 19;
    const CIM_SINT64: i32 = 20;
    const CIM_UINT64: i32 = 21;

    if (cim_type & CIM_FLAG_ARRAY) != 0 || matches!(value, WmiValue::Null) {
        return value.to_variant();
    }

    match cim_type {
        CIM_UINT8 => {
            let n = value
                .as_u64()
                .and_then(|v| u8::try_from(v).ok())
                .ok_or_else(|| {
                    WmiError::InvalidArgument(format!("Value {value:?} out of range for CIM_UINT8"))
                })?;
            Ok(OwnedVariant::from_u8(n))
        }
        CIM_SINT8 => {
            let n = match *value {
                WmiValue::I32(v) => i8::try_from(v).ok(),
                WmiValue::I64(v) => i8::try_from(v).ok(),
                _ => value.as_u64().and_then(|v| i8::try_from(v).ok()),
            }
            .ok_or_else(|| {
                WmiError::InvalidArgument(format!("Value {value:?} out of range for CIM_SINT8"))
            })?;
            Ok(OwnedVariant::from_i16(i16::from(n)))
        }
        CIM_SINT16 => {
            let n = match *value {
                WmiValue::I32(v) => i16::try_from(v).ok(),
                WmiValue::I64(v) => i16::try_from(v).ok(),
                _ => value.as_u64().and_then(|v| i16::try_from(v).ok()),
            }
            .ok_or_else(|| {
                WmiError::InvalidArgument(format!("Value {value:?} out of range for CIM_SINT16"))
            })?;
            Ok(OwnedVariant::from_i16(n))
        }
        CIM_UINT16 => {
            let n = value
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| {
                    WmiError::InvalidArgument(format!(
                        "Value {value:?} out of range for CIM_UINT16"
                    ))
                })?;
            Ok(OwnedVariant::from_i32(i32::from(n)))
        }
        CIM_SINT32 => {
            let n = match *value {
                WmiValue::I32(v) => Some(v),
                WmiValue::I64(v) => i32::try_from(v).ok(),
                _ => value.as_u64().and_then(|v| i32::try_from(v).ok()),
            }
            .ok_or_else(|| {
                WmiError::InvalidArgument(format!("Value {value:?} out of range for CIM_SINT32"))
            })?;
            Ok(OwnedVariant::from_i32(n))
        }
        CIM_UINT32 => {
            let n = value
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| {
                    WmiError::InvalidArgument(format!(
                        "Value {value:?} out of range for CIM_UINT32"
                    ))
                })?;
            // WMI stores unsigned 32-bit integers in VT_I4 (bit-preserving for >= 0x8000_0000).
            Ok(OwnedVariant::from_i32(n as i32))
        }
        CIM_SINT64 => {
            let text = match value {
                WmiValue::I32(v) => v.to_string(),
                WmiValue::I64(v) => v.to_string(),
                WmiValue::U8(v) => v.to_string(),
                WmiValue::U32(v) => v.to_string(),
                WmiValue::U64(v) => i64::try_from(*v).map(|n| n.to_string()).map_err(|_| {
                    WmiError::InvalidArgument(format!(
                        "Value {value:?} out of range for CIM_SINT64"
                    ))
                })?,
                WmiValue::String(s) => s.trim().to_owned(),
                _ => {
                    return Err(WmiError::InvalidArgument(format!(
                        "Value {value:?} incompatible with CIM_SINT64"
                    )));
                }
            };
            Ok(OwnedVariant::from_bstr(&text))
        }
        CIM_UINT64 => {
            let n = value.as_u64().ok_or_else(|| {
                WmiError::InvalidArgument(format!("Value {value:?} incompatible with CIM_UINT64"))
            })?;
            Ok(OwnedVariant::from_bstr(&n.to_string()))
        }
        CIM_BOOLEAN => match value {
            WmiValue::Bool(b) => Ok(OwnedVariant::from_bool(*b)),
            _ => value.to_variant(),
        },
        CIM_STRING => match value {
            WmiValue::String(s) => Ok(OwnedVariant::from_bstr(s)),
            _ => value.to_variant(),
        },
        _ => value.to_variant(),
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

    /// Reads internal-panel overdrive state from profile selector byte 6 (`output >> 48`)
    /// after verifying WMI status byte 0 (`(output & 0xFF) == 0`).
    /// Returns `None` when status is non-zero, unsupported (`> 1`, e.g. `0xFF`), or the WMI call fails.
    pub fn try_get(&mut self) -> Option<bool> {
        let output = (self.send)(Self::GET_PROFILE_METHOD, 0)?;
        if (output & 0xFF) != 0 {
            return None;
        }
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

/// `APGeAction` function selector for USB Power-Off Charging (`GetFunction` / `SetFunction`).
pub const APGE_USB_CHARGING_FUNCTION: u64 = 0x04;

/// `AcerGamingFunction.GetGamingMiscSetting` selector for GPU mode capability probe.
pub const WMI_MISC_GPU_MODE_CAPABILITY: u32 = 0x09;

/// Decodes `APGeAction.GetFunction(0x04)` USB Power-Off Charging response.
///
/// Requires WMI status byte `(output & 0xFF) == 0`.
/// State byte `(output >> 8) & 0xFF`:
/// - `0x1F`: USB power-off charging disabled -> `Some(0)`
/// - `0x0F`: enabled with cutoff byte `(output >> 16) & 0xFF` in `{10, 20, 30}` -> `Some(limit)`
pub const fn decode_usb_charging_cutoff(output: u64) -> Option<u8> {
    if (output & 0xFF) != 0 {
        return None;
    }
    let state = ((output >> 8) & 0xFF) as u8;
    let limit = ((output >> 16) & 0xFF) as u8;
    match state {
        0x1F => Some(0),
        0x0F if matches!(limit, 10 | 20 | 30) => Some(limit),
        _ => None,
    }
}

/// Encodes a validated USB Power-Off Charging cutoff percentage (`0`, `10`, `20`, or `30`)
/// into the `APGeAction.SetFunction` (`0x04`) `uiInput` argument.
pub const fn try_encode_usb_charging_cutoff(percent: u8) -> Option<u64> {
    match percent {
        0 => Some(0x0A_1F04),
        10 => Some(0x0A_0F04),
        20 => Some(0x14_0F04),
        30 => Some(0x1E_0F04),
        _ => None,
    }
}

/// Encodes a USB Power-Off Charging cutoff percentage into the `APGeAction.SetFunction` (`0x04`)
/// `uiInput` argument (`0 => 0x0A1F04`, `10 => 0x0A0F04`, `20 => 0x140F04`, `30 => 0x1E0F04`).
/// Unrecognized percentages safely fall back to disabled (`0x0A1F04`) so speculative thresholds
/// are never sent to firmware.
pub const fn encode_usb_charging_cutoff(percent: u8) -> u64 {
    match try_encode_usb_charging_cutoff(percent) {
        Some(encoded) => encoded,
        None => 0x0A_1F04,
    }
}

/// Decoded GPU mode switching capability from `AcerGamingFunction.GetGamingMiscSetting(0x09)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuModeCapability {
    /// Firmware reports no switchable GPU modes (`cap == 0` or single-mode `cap == 1`).
    Unsupported,
    /// 2-mode legacy BIOS MUX (`cap in {0x02, 0x03}`): `[Optimus, Discrete]`.
    LegacyMux,
    /// 3-mode NVIDIA DDS (`cap in 0x04..=0x07`): `[Automatic, Optimus, Discrete]`.
    DynamicDisplaySwitch,
}

impl GpuModeCapability {
    pub const fn mode_count(self) -> u8 {
        match self {
            Self::Unsupported => 0,
            Self::LegacyMux => 2,
            Self::DynamicDisplaySwitch => 3,
        }
    }

    pub const fn supports_dds(self) -> bool {
        matches!(self, Self::DynamicDisplaySwitch)
    }

    pub const fn supports_mux(self) -> bool {
        matches!(self, Self::LegacyMux | Self::DynamicDisplaySwitch)
    }
}

/// Decodes `AcerGamingFunction.GetGamingMiscSetting(0x09)` GPU mode capability output.
///
/// Requires status byte `(output & 0xFF) == 0`; `cap = (output >> 8) & 0xFF`:
/// - `0x04..=0x07` (`cap & 0x04 != 0`, 3-bit capability mask): 3-mode DDS
/// - `0x02 | 0x03`: 2-mode legacy MUX
/// - `0x00 | 0x01`: unsupported
/// - `>= 0x08` (e.g. `0xFF` sentinel) or non-zero status: `None`
pub const fn decode_gpu_mode_capability(output: u64) -> Option<GpuModeCapability> {
    if (output & 0xFF) != 0 {
        return None;
    }
    let cap = ((output >> 8) & 0xFF) as u8;
    match cap {
        0x00 | 0x01 => Some(GpuModeCapability::Unsupported),
        0x02 | 0x03 => Some(GpuModeCapability::LegacyMux),
        0x04..=0x07 => Some(GpuModeCapability::DynamicDisplaySwitch),
        _ => None,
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
    fn bstr_uint64_accepts_decimal_and_hex_without_truncating_invalid_values() {
        for (text, expected) in [
            (" 18446744073709551615 ", Some(u64::MAX)),
            (" 0x0f04\t", Some(0xf04)),
            ("0XFF", Some(255)),
            ("0x", None),
            ("", None),
            ("-1", None),
            ("not a number", None),
            ("18446744073709551616", None),
            ("0x10000000000000000", None),
        ] {
            let value = WmiValue::from_variant(&OwnedVariant::from_bstr(text));
            assert_eq!(value.as_u64(), expected, "{text:?}");
        }
    }

    #[test]
    fn instance_keys_are_escaped_once_and_empty_or_control_keys_are_rejected() {
        assert_eq!(
            instance_path("AcerGamingFunction", r#"ACPI\A'B"C\1_0"#).unwrap(),
            r#"AcerGamingFunction.InstanceName="ACPI\\A'B\"C\\1_0""#
        );
        for key in ["", "  ", "A\0B", "A\nB"] {
            assert!(instance_path("APGeAction", key).is_err());
        }
    }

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
                r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#.into(),
                wmi_defs::METHOD_GET_MISC_SETTING.into(),
            ),
            out,
        );
        let res = session
            .exec_method(
                r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#,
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

    #[test]
    fn lcd_overdrive_rejects_nonzero_status_byte_even_when_byte6_is_valid() {
        let writes = std::cell::Cell::new(0usize);
        for raw in [
            0x0000_0000_0000_0001u64, // status=1, byte6=0
            0x0001_0000_0000_0001u64, // status=1, byte6=1
            0x0001_0000_0000_00FFu64, // status=0xFF, byte6=1
        ] {
            let mut ctrl = LcdOverdriveControl::new(|method, _arg| {
                if method == "GetGamingProfile" {
                    Some(raw)
                } else {
                    writes.set(writes.get() + 1);
                    Some(0)
                }
            });
            assert_eq!(ctrl.try_get(), None, "raw=0x{raw:016X} must be rejected");
            assert!(!ctrl.set(true));
            assert!(!ctrl.set(false));
        }
        assert_eq!(writes.get(), 0);
    }

    #[test]
    fn usb_charging_cutoff_encode_decode_matches_predatorsense_52109() {
        assert_eq!(encode_usb_charging_cutoff(0), 0x0A_1F04);
        assert_eq!(encode_usb_charging_cutoff(10), 0x0A_0F04);
        assert_eq!(encode_usb_charging_cutoff(20), 0x14_0F04);
        assert_eq!(encode_usb_charging_cutoff(30), 0x1E_0F04);
        assert_eq!(encode_usb_charging_cutoff(15), 0x0A_1F04);
        assert_eq!(encode_usb_charging_cutoff(99), 0x0A_1F04);

        assert_eq!(try_encode_usb_charging_cutoff(0), Some(0x0A_1F04));
        assert_eq!(try_encode_usb_charging_cutoff(10), Some(0x0A_0F04));
        assert_eq!(try_encode_usb_charging_cutoff(20), Some(0x14_0F04));
        assert_eq!(try_encode_usb_charging_cutoff(30), Some(0x1E_0F04));
        assert_eq!(try_encode_usb_charging_cutoff(15), None);

        // Status 0 responses matching AcerCCAgent.exe:0x140364c80.
        assert_eq!(decode_usb_charging_cutoff(0x0A_1F00), Some(0));
        assert_eq!(decode_usb_charging_cutoff(0x14_1F00), Some(0));
        assert_eq!(decode_usb_charging_cutoff(0x00_1F00), Some(0));
        assert_eq!(decode_usb_charging_cutoff(0x0A_0F00), Some(10));
        assert_eq!(decode_usb_charging_cutoff(0x14_0F00), Some(20));
        assert_eq!(decode_usb_charging_cutoff(0x1E_0F00), Some(30));

        // Round-trip via clearing selector byte 0x04 -> status 0x00.
        for pct in [0u8, 10, 20, 30] {
            let reply = encode_usb_charging_cutoff(pct) & !0xFF;
            assert_eq!(decode_usb_charging_cutoff(reply), Some(pct));
        }

        // Non-zero status byte, unknown state byte, or out-of-set limit rejected.
        assert_eq!(decode_usb_charging_cutoff(0x0A_0F01), None);
        assert_eq!(decode_usb_charging_cutoff(0x0A_1F04), None);
        assert_eq!(decode_usb_charging_cutoff(0x0A_0000), None);
        assert_eq!(decode_usb_charging_cutoff(0x0A_FF00), None);
        assert_eq!(decode_usb_charging_cutoff(0x00_0F00), None);
        assert_eq!(decode_usb_charging_cutoff(0x0F_0F00), None);
        assert_eq!(decode_usb_charging_cutoff(0x32_0F00), None);
    }

    #[test]
    fn gpu_mode_capability_decodes_misc_setting_0x09() {
        assert_eq!(
            decode_gpu_mode_capability(0x0000),
            Some(GpuModeCapability::Unsupported)
        );
        assert_eq!(
            decode_gpu_mode_capability(0x0100),
            Some(GpuModeCapability::Unsupported)
        );
        assert_eq!(
            decode_gpu_mode_capability(0x0200),
            Some(GpuModeCapability::LegacyMux)
        );
        assert_eq!(
            decode_gpu_mode_capability(0x0300),
            Some(GpuModeCapability::LegacyMux)
        );
        for cap in [0x04u64, 0x05, 0x06, 0x07] {
            let decoded = decode_gpu_mode_capability(cap << 8);
            assert_eq!(decoded, Some(GpuModeCapability::DynamicDisplaySwitch));
            let c = decoded.unwrap();
            assert!(c.supports_dds());
            assert!(c.supports_mux());
            assert_eq!(c.mode_count(), 3);
        }
        assert_eq!(GpuModeCapability::LegacyMux.mode_count(), 2);
        assert!(!GpuModeCapability::LegacyMux.supports_dds());
        assert!(GpuModeCapability::LegacyMux.supports_mux());
        assert_eq!(GpuModeCapability::Unsupported.mode_count(), 0);
        assert!(!GpuModeCapability::Unsupported.supports_mux());

        // Non-zero WMI status byte or sentinel/out-of-range capability bytes rejected.
        assert_eq!(decode_gpu_mode_capability(0x0701), None);
        assert_eq!(decode_gpu_mode_capability(0x03FF), None);
        assert_eq!(decode_gpu_mode_capability(0xFF00), None);
        assert_eq!(decode_gpu_mode_capability(0x0800), None);
    }

    #[test]
    fn encodes_wmi_inputs_for_exact_cim_variant_types() {
        let u32_var = encode_variant_for_cimtype(&WmiValue::U64(0x04), 19).expect("CIM_UINT32");
        assert_eq!(u32_var.vt(), VT_I4.0);
        assert_eq!(u32_var.to_i32(), Some(4));

        // High-bit uint32 preserves bit pattern inside VT_I4.
        let hi_var =
            encode_variant_for_cimtype(&WmiValue::U64(0x8000_0001), 19).expect("CIM_UINT32 hi");
        assert_eq!(hi_var.vt(), VT_I4.0);
        assert_eq!(hi_var.to_i32(), Some(0x8000_0001u32 as i32));

        assert!(encode_variant_for_cimtype(&WmiValue::U64(u64::from(u32::MAX) + 1), 19).is_err());

        let u64_var = encode_variant_for_cimtype(&WmiValue::U64(0x0A1F04), 21).expect("CIM_UINT64");
        assert_eq!(u64_var.vt(), VT_BSTR.0);
        assert_eq!(u64_var.to_string_value().as_deref(), Some("663300"));

        let s64_var = encode_variant_for_cimtype(&WmiValue::I64(-42), 20).expect("CIM_SINT64");
        assert_eq!(s64_var.vt(), VT_BSTR.0);
        assert_eq!(s64_var.to_string_value().as_deref(), Some("-42"));

        let u8_var = encode_variant_for_cimtype(&WmiValue::U64(7), 17).expect("CIM_UINT8");
        assert_eq!(u8_var.vt(), VT_UI1.0);

        let arr_var = encode_variant_for_cimtype(&WmiValue::ByteArray(vec![1, 2, 3]), 0x2000 | 17)
            .expect("CIM_UINT8 array");
        assert_eq!(arr_var.vt(), (VT_ARRAY | VT_UI1).0);
        assert_eq!(arr_var.to_bytes().as_deref(), Some(&[1, 2, 3][..]));
    }
}
