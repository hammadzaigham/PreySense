//! Native Windows UI Automation COM providers implemented directly against
//! `windows::Win32::UI::Accessibility::*_Vtbl` with zero macro crate-name
//! requirements, exposing accessible names, control types, bounds, keyboard
//! focus, patterns (`Value`, `Toggle`, `RangeValue`, `Invoke`, `SelectionItem`),
//! and stable `AutomationId`s.
//!
//! Every COM vtable entrypoint is guarded by `std::panic::catch_unwind`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use preysense_platform::windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_POINTER, HWND, LPARAM, LRESULT, S_OK, WPARAM,
};
use preysense_platform::windows::Win32::System::Com::SAFEARRAY;
use preysense_platform::windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayDestroy, SafeArrayUnaccessData,
};
use preysense_platform::windows::Win32::System::Variant::{VARIANT, VT_I4};
use preysense_platform::windows::Win32::UI::Accessibility::{
    IInvokeProvider, IInvokeProvider_Vtbl, IRangeValueProvider, IRangeValueProvider_Vtbl,
    IRawElementProviderFragment, IRawElementProviderFragment_Vtbl, IRawElementProviderFragmentRoot,
    IRawElementProviderFragmentRoot_Vtbl, IRawElementProviderSimple,
    IRawElementProviderSimple_Vtbl, ISelectionItemProvider, ISelectionItemProvider_Vtbl,
    IToggleProvider, IToggleProvider_Vtbl, IValueProvider, IValueProvider_Vtbl, NavigateDirection,
    NavigateDirection_FirstChild, NavigateDirection_LastChild, NavigateDirection_NextSibling,
    NavigateDirection_Parent, NavigateDirection_PreviousSibling, ProviderOptions,
    ProviderOptions_ServerSideProvider, ToggleState,
    ToggleState_Off, ToggleState_On, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
    UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
    UIA_CustomControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
    UIA_HasKeyboardFocusPropertyId, UIA_HelpTextPropertyId, UIA_ImageControlTypeId,
    UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId,
    UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_ListItemControlTypeId,
    UIA_NamePropertyId, UIA_PATTERN_ID, UIA_PROPERTY_ID, UIA_ProgressBarControlTypeId,
    UIA_RangeValuePatternId, UIA_ScrollBarControlTypeId, UIA_SelectionItemPatternId,
    UIA_SliderControlTypeId, UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
    UIA_TogglePatternId, UIA_ValuePatternId, UIA_WindowControlTypeId, UiaHostProviderFromHwnd,
    UiaRect, UiaReturnRawElementProvider, UiaRootObjectId,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::WM_GETOBJECT;
use preysense_platform::windows_core::{
    BOOL, BSTR, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR,
};

use crate::dpi::PxRect;

/// Semantic UIA control type mapped to Win32 `UIA_*ControlTypeId` constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiaControlKind {
    Window,
    Button,
    CheckBox,
    ComboBox,
    ListItem,
    Tab,
    TabItem,
    Slider,
    Edit,
    PasswordEdit,
    Text,
    Group,
    ProgressBar,
    Image,
    ScrollBar,
    Custom,
}

impl UiaControlKind {
    pub fn to_uia_id(self) -> i32 {
        match self {
            Self::Window => UIA_WindowControlTypeId.0,
            Self::Button => UIA_ButtonControlTypeId.0,
            Self::CheckBox => UIA_CheckBoxControlTypeId.0,
            Self::ComboBox => UIA_ComboBoxControlTypeId.0,
            Self::ListItem => UIA_ListItemControlTypeId.0,
            Self::Tab => UIA_TabControlTypeId.0,
            Self::TabItem => UIA_TabItemControlTypeId.0,
            Self::Slider => UIA_SliderControlTypeId.0,
            Self::Edit | Self::PasswordEdit => UIA_EditControlTypeId.0,
            Self::Text => UIA_TextControlTypeId.0,
            Self::Group => UIA_GroupControlTypeId.0,
            Self::ProgressBar => UIA_ProgressBarControlTypeId.0,
            Self::Image => UIA_ImageControlTypeId.0,
            Self::ScrollBar => UIA_ScrollBarControlTypeId.0,
            Self::Custom => UIA_CustomControlTypeId.0,
        }
    }
}

/// Range metadata exposed through `IRangeValueProvider`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiaRangeState {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub small_change: f64,
    pub large_change: f64,
}

/// Snapshot of one accessible element's state (decoupled from mutable UI controls
/// so UIA reads never block or mutate hardware).
#[derive(Debug, Clone)]
pub struct UiaNodeSnapshot {
    pub id: u64,
    pub parent_id: Option<u64>,
    pub child_ids: Vec<u64>,
    pub automation_id: String,
    pub name: String,
    pub help_text: String,
    pub control_type: UiaControlKind,
    /// Bounding rectangle in physical screen coordinates.
    pub bounds_screen_px: PxRect,
    pub is_enabled: bool,
    pub is_offscreen: bool,
    pub is_keyboard_focusable: bool,
    pub has_keyboard_focus: bool,
    pub value: Option<String>,
    pub is_read_only: bool,
    pub toggle_state: Option<bool>,
    pub range_value: Option<UiaRangeState>,
    pub is_selected: Option<bool>,
}

impl UiaNodeSnapshot {
    pub fn is_password(&self) -> bool {
        self.control_type == UiaControlKind::PasswordEdit
    }

    pub fn supports_pattern(&self, pattern_id: UIA_PATTERN_ID) -> bool {
        if pattern_id == UIA_InvokePatternId {
            matches!(
                self.control_type,
                UiaControlKind::Button | UiaControlKind::ComboBox
            )
        } else if pattern_id == UIA_TogglePatternId {
            self.toggle_state.is_some()
        } else if pattern_id == UIA_RangeValuePatternId {
            self.range_value.is_some()
        } else if pattern_id == UIA_ValuePatternId {
            self.value.is_some() && !self.is_password()
        } else if pattern_id == UIA_SelectionItemPatternId {
            self.is_selected.is_some()
        } else {
            false
        }
    }

    pub fn runtime_id(&self) -> [i32; 3] {
        [
            42, // UiaAppendRuntimeId
            (self.id & 0xFFFF_FFFF) as i32,
            ((self.id >> 32) & 0xFFFF_FFFF) as i32,
        ]
    }
}

/// Actions raised by assistive technology (Narrator / NVDA / UIA test harnesses).
#[derive(Debug, Clone, PartialEq)]
pub enum UiaAction {
    Invoke(u64),
    Toggle(u64),
    SetValue(u64, String),
    SetRangeValue(u64, f64),
    Select(u64),
    SetFocus(u64),
}

type ActionCallback = Arc<dyn Fn(UiaAction) + Send + Sync>;

/// Shared thread-safe tree store queried by UIA COM providers.
/// Stores the Win32 `HWND` as `isize` so the store is cleanly `Send + Sync`.
pub struct UiaTreeStore {
    hwnd_raw: isize,
    root_id: u64,
    nodes: HashMap<u64, UiaNodeSnapshot>,
    focused_id: Option<u64>,
    on_action: Option<ActionCallback>,
}

impl core::fmt::Debug for UiaTreeStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("UiaTreeStore")
            .field("root_id", &self.root_id)
            .field("node_count", &self.nodes.len())
            .field("focused_id", &self.focused_id)
            .finish()
    }
}

impl UiaTreeStore {
    pub fn new(hwnd: HWND, root_id: u64) -> Self {
        Self {
            hwnd_raw: hwnd.0 as isize,
            root_id,
            nodes: HashMap::new(),
            focused_id: None,
            on_action: None,
        }
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.hwnd_raw as *mut c_void)
    }

    pub fn set_action_handler(&mut self, handler: impl Fn(UiaAction) + Send + Sync + 'static) {
        self.on_action = Some(Arc::new(handler));
    }

    pub fn set_hwnd(&mut self, hwnd: HWND) {
        self.hwnd_raw = hwnd.0 as isize;
    }

    pub fn set_root(&mut self, root_id: u64) {
        self.root_id = root_id;
    }

    pub fn upsert(&mut self, node: UiaNodeSnapshot) {
        self.nodes.insert(node.id, node);
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.focused_id = None;
    }

    /// A move without a resize need not trigger a paint or a new UIA tree.
    pub(crate) fn move_to(&mut self, left: i32, top: i32) {
        let Some(root) = self.nodes.get(&self.root_id) else {
            return;
        };
        let dx = left - root.bounds_screen_px.left;
        let dy = top - root.bounds_screen_px.top;
        if dx == 0 && dy == 0 {
            return;
        }
        for node in self.nodes.values_mut() {
            let rect = &mut node.bounds_screen_px;
            rect.left += dx;
            rect.right += dx;
            rect.top += dy;
            rect.bottom += dy;
        }
    }

    pub fn set_focus(&mut self, id: Option<u64>) {
        self.focused_id = id;
    }

    pub fn get(&self, id: u64) -> Option<&UiaNodeSnapshot> {
        self.nodes.get(&id)
    }

    /// Validates that the UIA tree reachable from `root_id` has no missing children,
    /// no duplicate sibling IDs, no cycles, and consistent `parent_id` back-links.
    pub fn validate_integrity(&self) -> Result<(), String> {
        use std::collections::HashSet;
        if !self.nodes.contains_key(&self.root_id) {
            return Err(format!("missing root node {}", self.root_id));
        }
        let mut seen = HashSet::new();
        let mut stack = vec![(self.root_id, None::<u64>)];
        while let Some((id, expected_parent)) = stack.pop() {
            if !seen.insert(id) {
                return Err(format!("duplicate/cycle node id {id}"));
            }
            let node = self
                .nodes
                .get(&id)
                .ok_or_else(|| format!("missing child node {id}"))?;
            if node.parent_id != expected_parent {
                return Err(format!(
                    "node {id} ({}) parent_id {:?} != expected {:?}",
                    node.automation_id, node.parent_id, expected_parent
                ));
            }
            let mut local = HashSet::new();
            for &cid in &node.child_ids {
                if !local.insert(cid) {
                    return Err(format!(
                        "node {id} ({}) has duplicate child id {cid}",
                        node.automation_id
                    ));
                }
                stack.push((cid, Some(id)));
            }
        }
        Ok(())
    }

    pub fn hit_test_screen(&self, x: f64, y: f64) -> Option<u64> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        self.hit_test_inner(self.root_id, x as i32, y as i32)
    }

    fn hit_test_inner(&self, id: u64, x: i32, y: i32) -> Option<u64> {
        let node = self.nodes.get(&id)?;
        let r = node.bounds_screen_px;
        if node.is_offscreen || x < r.left || x >= r.right || y < r.top || y >= r.bottom {
            return None;
        }
        for &cid in node.child_ids.iter().rev() {
            if let Some(hit) = self.hit_test_inner(cid, x, y) {
                return Some(hit);
            }
        }
        Some(id)
    }

    pub fn navigate(&self, id: u64, direction: NavigateDirection) -> Option<u64> {
        let node = self.nodes.get(&id)?;
        if direction == NavigateDirection_Parent {
            node.parent_id
        } else if direction == NavigateDirection_FirstChild {
            node.child_ids.first().copied()
        } else if direction == NavigateDirection_LastChild {
            node.child_ids.last().copied()
        } else if direction == NavigateDirection_NextSibling {
            let parent = self.nodes.get(&node.parent_id?)?;
            let idx = parent.child_ids.iter().position(|&c| c == id)?;
            parent.child_ids.get(idx + 1).copied()
        } else if direction == NavigateDirection_PreviousSibling {
            let parent = self.nodes.get(&node.parent_id?)?;
            let idx = parent.child_ids.iter().position(|&c| c == id)?;
            if idx > 0 {
                parent.child_ids.get(idx - 1).copied()
            } else {
                None
            }
        } else {
            None
        }
    }

    fn take_action_handler(&self) -> Option<ActionCallback> {
        self.on_action.clone()
    }
}

fn dispatch_action(store: &Mutex<UiaTreeStore>, action: UiaAction) {
    let cb = store.lock().ok().and_then(|g| g.take_action_handler());
    if let Some(cb) = cb {
        let _ = catch_unwind(AssertUnwindSafe(|| cb(action)));
    }
}

fn guard_hr(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

/// # Safety
/// `out` must be null or a valid writable slot for `T`.
unsafe fn write_out<T>(out: *mut T, value: T) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: Checked non-null; caller guarantees `out` is aligned and writable.
    unsafe { core::ptr::write(out, value) };
    S_OK
}

fn clear_out_ptr(out: *mut *mut c_void) {
    if !out.is_null() {
        // SAFETY: Checked non-null COM out-pointer slot.
        unsafe { *out = core::ptr::null_mut() };
    }
}

fn property_variant(node: &UiaNodeSnapshot, property_id: UIA_PROPERTY_ID) -> VARIANT {
    if property_id == UIA_AutomationIdPropertyId {
        VARIANT::from(node.automation_id.as_str())
    } else if property_id == UIA_NamePropertyId {
        VARIANT::from(node.name.as_str())
    } else if property_id == UIA_HelpTextPropertyId {
        VARIANT::from(node.help_text.as_str())
    } else if property_id == UIA_ControlTypePropertyId {
        VARIANT::from(node.control_type.to_uia_id())
    } else if property_id == UIA_IsEnabledPropertyId {
        VARIANT::from(node.is_enabled)
    } else if property_id == UIA_IsOffscreenPropertyId {
        VARIANT::from(node.is_offscreen)
    } else if property_id == UIA_IsKeyboardFocusablePropertyId {
        VARIANT::from(node.is_keyboard_focusable)
    } else if property_id == UIA_HasKeyboardFocusPropertyId {
        VARIANT::from(node.has_keyboard_focus)
    } else if property_id == UIA_IsPasswordPropertyId {
        VARIANT::from(node.is_password())
    } else {
        VARIANT::default()
    }
}

fn to_uia_rect(px: PxRect) -> UiaRect {
    UiaRect {
        left: px.left as f64,
        top: px.top as f64,
        width: px.width() as f64,
        height: px.height() as f64,
    }
}

fn alloc_safearray_i32(values: &[i32]) -> Result<*mut SAFEARRAY, HRESULT> {
    // SAFETY: Creates a 1-D `VT_I4` SAFEARRAY and copies `values` inside balanced access/unaccess.
    unsafe {
        let sa = SafeArrayCreateVector(VT_I4, 0, values.len() as u32);
        if sa.is_null() {
            return Err(E_FAIL);
        }
        if !values.is_empty() {
            let mut data: *mut c_void = core::ptr::null_mut();
            if let Err(e) = SafeArrayAccessData(sa, &mut data) {
                let _ = SafeArrayDestroy(sa);
                return Err(e.code());
            }
            if data.is_null() {
                let _ = SafeArrayUnaccessData(sa);
                let _ = SafeArrayDestroy(sa);
                return Err(E_FAIL);
            }
            core::ptr::copy_nonoverlapping(values.as_ptr(), data.cast::<i32>(), values.len());
            let _ = SafeArrayUnaccessData(sa);
        }
        Ok(sa)
    }
}

// ============================================================================
// Root COM Object (`IRawElementProviderSimple`, `Fragment`, `FragmentRoot`)
// ============================================================================

#[repr(C)]
struct UiaRootComObject {
    vtable_simple: *const IRawElementProviderSimple_Vtbl,
    vtable_fragment: *const IRawElementProviderFragment_Vtbl,
    vtable_root: *const IRawElementProviderFragmentRoot_Vtbl,
    ref_count: AtomicU32,
    store: Arc<Mutex<UiaTreeStore>>,
}

impl UiaRootComObject {
    /// # Safety
    /// `this` must point to slot `SLOT` inside a live `UiaRootComObject`.
    unsafe fn from_slot<const SLOT: usize>(this: *mut c_void) -> *const Self {
        // SAFETY: All vtable pointers are consecutive `*const Vtbl` fields at the head of `#[repr(C)]`.
        unsafe { this.cast::<*const ()>().sub(SLOT).cast::<Self>() }
    }

    /// # Safety
    /// `obj` must point to a live `UiaRootComObject`.
    unsafe fn add_ref(obj: *const Self) -> u32 {
        // SAFETY: `obj` stays alive for the duration of the caller's strong reference.
        unsafe { (*obj).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    /// # Safety
    /// Caller relinquishes one strong COM reference to `obj`.
    unsafe fn release(obj: *const Self) -> u32 {
        // SAFETY: `obj` was allocated via `Box::into_raw` and remains live until ref_count hits 0.
        let prev = unsafe { (*obj).ref_count.fetch_sub(1, Ordering::Release) };
        if prev == 1 {
            core::sync::atomic::fence(Ordering::Acquire);
            // SAFETY: Final reference released; reclaim heap allocation once without prior `&'static`.
            unsafe { drop(Box::from_raw(obj.cast_mut())) };
        }
        prev.saturating_sub(1)
    }

    /// # Safety
    /// `obj`, `iid`, and `out` must be valid COM pointers.
    unsafe fn query_interface(
        obj: *const Self,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if iid.is_null() || out.is_null() {
            return E_POINTER;
        }
        // SAFETY: `iid` is verified non-null.
        let req = unsafe { *iid };
        let base = obj.cast::<*const ()>();
        let slot = if req == IUnknown::IID || req == IRawElementProviderSimple::IID {
            Some(0usize)
        } else if req == IRawElementProviderFragment::IID {
            Some(1usize)
        } else if req == IRawElementProviderFragmentRoot::IID {
            Some(2usize)
        } else {
            None
        };
        match slot {
            Some(s) => {
                // SAFETY: `obj` is live while caller holds a COM reference.
                unsafe { Self::add_ref(obj) };
                // SAFETY: Slots 0..=2 correspond to consecutive vtable pointers in `#[repr(C)]`.
                unsafe { *out = base.add(s).cast_mut().cast() };
                S_OK
            }
            None => {
                clear_out_ptr(out);
                E_NOINTERFACE
            }
        }
    }
}

const fn root_unknown_vtbl<const SLOT: usize>() -> IUnknown_Vtbl {
    unsafe extern "system" fn qi<const SLOT: usize>(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        // SAFETY: COM dispatches `this` matching `SLOT` while caller holds a live reference.
        guard_hr(|| unsafe {
            let obj = UiaRootComObject::from_slot::<SLOT>(this);
            UiaRootComObject::query_interface(obj, iid, out)
        })
    }
    unsafe extern "system" fn add_ref<const SLOT: usize>(this: *mut c_void) -> u32 {
        // SAFETY: COM dispatches `this` matching `SLOT` while caller holds a live reference.
        catch_unwind(AssertUnwindSafe(|| unsafe {
            let obj = UiaRootComObject::from_slot::<SLOT>(this);
            UiaRootComObject::add_ref(obj)
        }))
        .unwrap_or(1)
    }
    unsafe extern "system" fn release<const SLOT: usize>(this: *mut c_void) -> u32 {
        // SAFETY: COM transfers one live reference to `Release`.
        catch_unwind(AssertUnwindSafe(|| unsafe {
            let obj = UiaRootComObject::from_slot::<SLOT>(this);
            UiaRootComObject::release(obj)
        }))
        .unwrap_or(0)
    }
    IUnknown_Vtbl {
        QueryInterface: qi::<SLOT>,
        AddRef: add_ref::<SLOT>,
        Release: release::<SLOT>,
    }
}

static ROOT_SIMPLE_VTBL: IRawElementProviderSimple_Vtbl = {
    unsafe extern "system" fn options(_this: *mut c_void, out: *mut ProviderOptions) -> HRESULT {
        // SAFETY: Bounds and ElementProviderFromPoint use physical screen coordinates.
        guard_hr(|| unsafe { write_out(out, ProviderOptions_ServerSideProvider) })
    }
    unsafe extern "system" fn get_pattern(
        _this: *mut c_void,
        _pid: UIA_PATTERN_ID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        guard_hr(|| {
            clear_out_ptr(out);
            S_OK
        })
    }
    unsafe extern "system" fn get_prop(
        this: *mut c_void,
        pid: UIA_PROPERTY_ID,
        out: *mut VARIANT,
    ) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 0.
            let obj = unsafe { &*UiaRootComObject::from_slot::<0>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let val = guard
                .get(guard.root_id)
                .map_or_else(VARIANT::default, |n| property_variant(n, pid));
            // SAFETY: Transfers owned `VARIANT` into validated out-pointer.
            unsafe { write_out(out, val) }
        })
    }
    unsafe extern "system" fn host_provider(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 0.
            let obj = unsafe { &*UiaRootComObject::from_slot::<0>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let hwnd = guard.hwnd();
            if hwnd.is_invalid() {
                clear_out_ptr(out);
                return S_OK;
            }
            // SAFETY: `hwnd` is checked non-null/valid before querying host provider.
            match unsafe { UiaHostProviderFromHwnd(hwnd) } {
                // SAFETY: Transfers owned COM pointer into validated out-slot.
                Ok(host) => unsafe { write_out(out, host.into_raw()) },
                Err(e) => e.code(),
            }
        })
    }
    IRawElementProviderSimple_Vtbl {
        base__: root_unknown_vtbl::<0>(),
        ProviderOptions: options,
        GetPatternProvider: get_pattern,
        GetPropertyValue: get_prop,
        HostRawElementProvider: host_provider,
    }
};

static ROOT_FRAGMENT_VTBL: IRawElementProviderFragment_Vtbl = {
    unsafe extern "system" fn navigate(
        this: *mut c_void,
        dir: NavigateDirection,
        out: *mut *mut c_void,
    ) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaRootComObject::from_slot::<1>(this) };
            let target = {
                let Ok(guard) = obj.store.lock() else {
                    return E_FAIL;
                };
                if dir == NavigateDirection_Parent {
                    None
                } else {
                    guard.navigate(guard.root_id, dir)
                }
            };
            let ptr = target
                .map(|id| make_element_provider(Arc::clone(&obj.store), id).into_raw())
                .unwrap_or(core::ptr::null_mut());
            // SAFETY: Writes nullable AddRef'd child pointer into validated out-slot.
            unsafe { write_out(out, ptr) }
        })
    }
    unsafe extern "system" fn runtime_id(this: *mut c_void, out: *mut *mut SAFEARRAY) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaRootComObject::from_slot::<1>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let rid = guard
                .get(guard.root_id)
                .map_or([42, 0, 0], UiaNodeSnapshot::runtime_id);
            match alloc_safearray_i32(&rid) {
                // SAFETY: Transfers owned SAFEARRAY pointer into validated out-slot.
                Ok(sa) => unsafe { write_out(out, sa) },
                Err(hr) => hr,
            }
        })
    }
    unsafe extern "system" fn bounds(this: *mut c_void, out: *mut UiaRect) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaRootComObject::from_slot::<1>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let r = guard
                .get(guard.root_id)
                .map_or(PxRect::new(0, 0, 0, 0), |n| n.bounds_screen_px);
            // SAFETY: Writes `UiaRect` into validated out-slot.
            unsafe { write_out(out, to_uia_rect(r)) }
        })
    }
    unsafe extern "system" fn embedded(_this: *mut c_void, out: *mut *mut SAFEARRAY) -> HRESULT {
        // SAFETY: No embedded fragment roots; write null pointer.
        guard_hr(|| unsafe { write_out(out, core::ptr::null_mut()) })
    }
    unsafe extern "system" fn set_focus(this: *mut c_void) -> HRESULT {
        guard_hr(|| {
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaRootComObject::from_slot::<1>(this) };
            let id = {
                let Ok(mut guard) = obj.store.lock() else {
                    return E_FAIL;
                };
                let id = guard.root_id;
                guard.set_focus(Some(id));
                id
            };
            dispatch_action(&obj.store, UiaAction::SetFocus(id));
            S_OK
        })
    }
    unsafe extern "system" fn frag_root(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        // SAFETY: Valid COM `this` at slot 1; forwards QueryInterface to slot 2.
        guard_hr(|| unsafe {
            let obj = UiaRootComObject::from_slot::<1>(this);
            UiaRootComObject::query_interface(obj, &IRawElementProviderFragmentRoot::IID, out)
        })
    }
    IRawElementProviderFragment_Vtbl {
        base__: root_unknown_vtbl::<1>(),
        Navigate: navigate,
        GetRuntimeId: runtime_id,
        BoundingRectangle: bounds,
        GetEmbeddedFragmentRoots: embedded,
        SetFocus: set_focus,
        FragmentRoot: frag_root,
    }
};

static ROOT_FRAGROOT_VTBL: IRawElementProviderFragmentRoot_Vtbl = {
    unsafe extern "system" fn from_point(
        this: *mut c_void,
        x: f64,
        y: f64,
        out: *mut *mut c_void,
    ) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 2.
            let obj = unsafe { &*UiaRootComObject::from_slot::<2>(this) };
            let hit = obj.store.lock().ok().and_then(|g| g.hit_test_screen(x, y));
            let ptr = hit
                .map(|id| make_element_provider(Arc::clone(&obj.store), id).into_raw())
                .unwrap_or(core::ptr::null_mut());
            // SAFETY: Writes nullable AddRef'd child pointer into validated out-slot.
            unsafe { write_out(out, ptr) }
        })
    }
    unsafe extern "system" fn get_focus(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 2.
            let obj = unsafe { &*UiaRootComObject::from_slot::<2>(this) };
            let focused = obj.store.lock().ok().and_then(|g| g.focused_id);
            let ptr = focused
                .map(|id| make_element_provider(Arc::clone(&obj.store), id).into_raw())
                .unwrap_or(core::ptr::null_mut());
            // SAFETY: Writes nullable AddRef'd child pointer into validated out-slot.
            unsafe { write_out(out, ptr) }
        })
    }
    IRawElementProviderFragmentRoot_Vtbl {
        base__: root_unknown_vtbl::<2>(),
        ElementProviderFromPoint: from_point,
        GetFocus: get_focus,
    }
};

// ============================================================================
// Child Element COM Object (`Simple`, `Fragment`, `Value`, `Toggle`,
// `RangeValue`, `Invoke`, `SelectionItem`)
// ============================================================================

#[repr(C)]
struct UiaElementComObject {
    vtable_simple: *const IRawElementProviderSimple_Vtbl, // 0
    vtable_fragment: *const IRawElementProviderFragment_Vtbl, // 1
    vtable_value: *const IValueProvider_Vtbl,             // 2
    vtable_toggle: *const IToggleProvider_Vtbl,           // 3
    vtable_range: *const IRangeValueProvider_Vtbl,        // 4
    vtable_invoke: *const IInvokeProvider_Vtbl,           // 5
    vtable_select: *const ISelectionItemProvider_Vtbl,    // 6
    ref_count: AtomicU32,
    store: Arc<Mutex<UiaTreeStore>>,
    node_id: u64,
}

impl UiaElementComObject {
    /// # Safety
    /// `this` must point to slot `SLOT` inside a live `UiaElementComObject`.
    unsafe fn from_slot<const SLOT: usize>(this: *mut c_void) -> *const Self {
        // SAFETY: All vtable pointers are consecutive `*const Vtbl` fields at head of `#[repr(C)]`.
        unsafe { this.cast::<*const ()>().sub(SLOT).cast::<Self>() }
    }

    /// # Safety
    /// `obj` must point to a live `UiaElementComObject`.
    unsafe fn add_ref(obj: *const Self) -> u32 {
        // SAFETY: `obj` stays alive for the duration of the caller's strong reference.
        unsafe { (*obj).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    /// # Safety
    /// Caller relinquishes one strong COM reference to `obj`.
    unsafe fn release(obj: *const Self) -> u32 {
        // SAFETY: `obj` was allocated via `Box::into_raw` and remains live until ref_count hits 0.
        let prev = unsafe { (*obj).ref_count.fetch_sub(1, Ordering::Release) };
        if prev == 1 {
            core::sync::atomic::fence(Ordering::Acquire);
            // SAFETY: Final reference released; reclaim heap allocation once without prior `&'static`.
            unsafe { drop(Box::from_raw(obj.cast_mut())) };
        }
        prev.saturating_sub(1)
    }

    /// # Safety
    /// `obj`, `iid`, and `out` must be valid COM pointers.
    unsafe fn query_interface(
        obj: *const Self,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if iid.is_null() || out.is_null() {
            return E_POINTER;
        }
        // SAFETY: `iid` is verified non-null.
        let req = unsafe { *iid };
        let base = obj.cast::<*const ()>();
        let slot: Option<usize> = if req == IUnknown::IID || req == IRawElementProviderSimple::IID {
            Some(0)
        } else if req == IRawElementProviderFragment::IID {
            Some(1)
        } else if req == IValueProvider::IID {
            Some(2)
        } else if req == IToggleProvider::IID {
            Some(3)
        } else if req == IRangeValueProvider::IID {
            Some(4)
        } else if req == IInvokeProvider::IID {
            Some(5)
        } else if req == ISelectionItemProvider::IID {
            Some(6)
        } else {
            None
        };
        match slot {
            Some(s) => {
                // SAFETY: `obj` is live while caller holds a COM reference.
                unsafe { Self::add_ref(obj) };
                // SAFETY: Slots 0..=6 correspond to consecutive vtable pointers in `#[repr(C)]`.
                unsafe { *out = base.add(s).cast_mut().cast() };
                S_OK
            }
            None => {
                clear_out_ptr(out);
                E_NOINTERFACE
            }
        }
    }
}

const fn elem_unknown_vtbl<const SLOT: usize>() -> IUnknown_Vtbl {
    unsafe extern "system" fn qi<const SLOT: usize>(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        // SAFETY: COM dispatches `this` matching `SLOT` while caller holds a live reference.
        guard_hr(|| unsafe {
            let obj = UiaElementComObject::from_slot::<SLOT>(this);
            UiaElementComObject::query_interface(obj, iid, out)
        })
    }
    unsafe extern "system" fn add_ref<const SLOT: usize>(this: *mut c_void) -> u32 {
        // SAFETY: COM dispatches `this` matching `SLOT` while caller holds a live reference.
        catch_unwind(AssertUnwindSafe(|| unsafe {
            let obj = UiaElementComObject::from_slot::<SLOT>(this);
            UiaElementComObject::add_ref(obj)
        }))
        .unwrap_or(1)
    }
    unsafe extern "system" fn release<const SLOT: usize>(this: *mut c_void) -> u32 {
        // SAFETY: COM transfers one live reference to `Release`.
        catch_unwind(AssertUnwindSafe(|| unsafe {
            let obj = UiaElementComObject::from_slot::<SLOT>(this);
            UiaElementComObject::release(obj)
        }))
        .unwrap_or(0)
    }
    IUnknown_Vtbl {
        QueryInterface: qi::<SLOT>,
        AddRef: add_ref::<SLOT>,
        Release: release::<SLOT>,
    }
}

static ELEM_SIMPLE_VTBL: IRawElementProviderSimple_Vtbl = {
    unsafe extern "system" fn options(_this: *mut c_void, out: *mut ProviderOptions) -> HRESULT {
        // SAFETY: Child bounds use the same screen coordinates as the root.
        guard_hr(|| unsafe { write_out(out, ProviderOptions_ServerSideProvider) })
    }
    unsafe extern "system" fn get_pattern(
        this: *mut c_void,
        pid: UIA_PATTERN_ID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 0.
            let obj_ptr = unsafe { UiaElementComObject::from_slot::<0>(this) };
            // SAFETY: `obj_ptr` remains live while the caller holds a COM reference on `this`.
            let obj = unsafe { &*obj_ptr };
            let supported = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id).map(|n| n.supports_pattern(pid)))
                .unwrap_or(false);
            if !supported {
                clear_out_ptr(out);
                return S_OK;
            }
            let iid = if pid == UIA_InvokePatternId {
                IInvokeProvider::IID
            } else if pid == UIA_TogglePatternId {
                IToggleProvider::IID
            } else if pid == UIA_RangeValuePatternId {
                IRangeValueProvider::IID
            } else if pid == UIA_ValuePatternId {
                IValueProvider::IID
            } else if pid == UIA_SelectionItemPatternId {
                ISelectionItemProvider::IID
            } else {
                clear_out_ptr(out);
                return S_OK;
            };
            // SAFETY: Dispatches to local `query_interface` with validated `out`.
            unsafe { UiaElementComObject::query_interface(obj_ptr, &iid, out) }
        })
    }
    unsafe extern "system" fn get_prop(
        this: *mut c_void,
        pid: UIA_PROPERTY_ID,
        out: *mut VARIANT,
    ) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 0.
            let obj = unsafe { &*UiaElementComObject::from_slot::<0>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let val = guard
                .get(obj.node_id)
                .map_or_else(VARIANT::default, |n| property_variant(n, pid));
            // SAFETY: Writes owned `VARIANT` into validated out-slot.
            unsafe { write_out(out, val) }
        })
    }
    unsafe extern "system" fn host_provider(_this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        guard_hr(|| {
            clear_out_ptr(out);
            S_OK
        })
    }
    IRawElementProviderSimple_Vtbl {
        base__: elem_unknown_vtbl::<0>(),
        ProviderOptions: options,
        GetPatternProvider: get_pattern,
        GetPropertyValue: get_prop,
        HostRawElementProvider: host_provider,
    }
};

static ELEM_FRAGMENT_VTBL: IRawElementProviderFragment_Vtbl = {
    unsafe extern "system" fn navigate(
        this: *mut c_void,
        dir: NavigateDirection,
        out: *mut *mut c_void,
    ) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaElementComObject::from_slot::<1>(this) };
            let target = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.navigate(obj.node_id, dir));
            let ptr = target
                .map(|id| make_element_provider(Arc::clone(&obj.store), id).into_raw())
                .unwrap_or(core::ptr::null_mut());
            // SAFETY: Writes nullable AddRef'd child pointer into validated out-slot.
            unsafe { write_out(out, ptr) }
        })
    }
    unsafe extern "system" fn runtime_id(this: *mut c_void, out: *mut *mut SAFEARRAY) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaElementComObject::from_slot::<1>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let rid = guard
                .get(obj.node_id)
                .map_or([42, obj.node_id as i32, 0], UiaNodeSnapshot::runtime_id);
            match alloc_safearray_i32(&rid) {
                // SAFETY: Transfers owned SAFEARRAY pointer into validated out-slot.
                Ok(sa) => unsafe { write_out(out, sa) },
                Err(hr) => hr,
            }
        })
    }
    unsafe extern "system" fn bounds(this: *mut c_void, out: *mut UiaRect) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaElementComObject::from_slot::<1>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let r = guard
                .get(obj.node_id)
                .map_or(PxRect::new(0, 0, 0, 0), |n| n.bounds_screen_px);
            // SAFETY: Writes `UiaRect` into validated out-slot.
            unsafe { write_out(out, to_uia_rect(r)) }
        })
    }
    unsafe extern "system" fn embedded(_this: *mut c_void, out: *mut *mut SAFEARRAY) -> HRESULT {
        // SAFETY: No embedded fragment roots; write null pointer.
        guard_hr(|| unsafe { write_out(out, core::ptr::null_mut()) })
    }
    unsafe extern "system" fn set_focus(this: *mut c_void) -> HRESULT {
        guard_hr(|| {
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaElementComObject::from_slot::<1>(this) };
            {
                let Ok(mut guard) = obj.store.lock() else {
                    return E_FAIL;
                };
                guard.set_focus(Some(obj.node_id));
            }
            dispatch_action(&obj.store, UiaAction::SetFocus(obj.node_id));
            S_OK
        })
    }
    unsafe extern "system" fn frag_root(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 1.
            let obj = unsafe { &*UiaElementComObject::from_slot::<1>(this) };
            let root = make_root_provider(Arc::clone(&obj.store));
            let Ok(fr) = root.cast::<IRawElementProviderFragmentRoot>() else {
                return E_FAIL;
            };
            // SAFETY: Transfers owned fragment-root pointer into validated out-slot.
            unsafe { write_out(out, fr.into_raw()) }
        })
    }
    IRawElementProviderFragment_Vtbl {
        base__: elem_unknown_vtbl::<1>(),
        Navigate: navigate,
        GetRuntimeId: runtime_id,
        BoundingRectangle: bounds,
        GetEmbeddedFragmentRoots: embedded,
        SetFocus: set_focus,
        FragmentRoot: frag_root,
    }
};

static ELEM_VALUE_VTBL: IValueProvider_Vtbl = {
    unsafe extern "system" fn set_value(this: *mut c_void, val: PCWSTR) -> HRESULT {
        guard_hr(|| {
            if val.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 2; `val` is a UIA-supplied wide string pointer.
            let obj = unsafe { &*UiaElementComObject::from_slot::<2>(this) };
            // SAFETY: `val` is checked non-null and reads until NUL terminator.
            let text = unsafe { val.to_string().unwrap_or_default() };
            let blocked = {
                let Ok(guard) = obj.store.lock() else {
                    return E_FAIL;
                };
                guard
                    .get(obj.node_id)
                    .is_some_and(|n| n.is_password() || n.is_read_only)
            };
            if blocked {
                return E_FAIL;
            }
            dispatch_action(&obj.store, UiaAction::SetValue(obj.node_id, text));
            S_OK
        })
    }
    unsafe extern "system" fn get_value(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 2.
            let obj = unsafe { &*UiaElementComObject::from_slot::<2>(this) };
            let Ok(guard) = obj.store.lock() else {
                return E_FAIL;
            };
            let s = match guard.get(obj.node_id) {
                Some(n) if !n.is_password() => n.value.as_deref().unwrap_or(""),
                // Never expose password plaintext through UI Automation.
                _ => "",
            };
            // SAFETY: Transfers owned BSTR pointer into validated out-slot.
            unsafe { write_out(out, BSTR::from(s).into_raw().cast_mut().cast()) }
        })
    }
    unsafe extern "system" fn is_ro(this: *mut c_void, out: *mut BOOL) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 2.
            let obj = unsafe { &*UiaElementComObject::from_slot::<2>(this) };
            let ro = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id).map(|n| n.is_read_only))
                .unwrap_or(false);
            // SAFETY: Writes `BOOL` into validated out-slot.
            unsafe { write_out(out, BOOL::from(ro)) }
        })
    }
    IValueProvider_Vtbl {
        base__: elem_unknown_vtbl::<2>(),
        SetValue: set_value,
        Value: get_value,
        IsReadOnly: is_ro,
    }
};

static ELEM_TOGGLE_VTBL: IToggleProvider_Vtbl = {
    unsafe extern "system" fn toggle(this: *mut c_void) -> HRESULT {
        guard_hr(|| {
            // SAFETY: Valid COM `this` at slot 3.
            let obj = unsafe { &*UiaElementComObject::from_slot::<3>(this) };
            dispatch_action(&obj.store, UiaAction::Toggle(obj.node_id));
            S_OK
        })
    }
    unsafe extern "system" fn toggle_state(this: *mut c_void, out: *mut ToggleState) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 3.
            let obj = unsafe { &*UiaElementComObject::from_slot::<3>(this) };
            let on = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.toggle_state)
                .unwrap_or(false);
            // SAFETY: Writes `ToggleState` into validated out-slot.
            unsafe { write_out(out, if on { ToggleState_On } else { ToggleState_Off }) }
        })
    }
    IToggleProvider_Vtbl {
        base__: elem_unknown_vtbl::<3>(),
        Toggle: toggle,
        ToggleState: toggle_state,
    }
};

static ELEM_RANGE_VTBL: IRangeValueProvider_Vtbl = {
    unsafe extern "system" fn set_val(this: *mut c_void, val: f64) -> HRESULT {
        guard_hr(|| {
            if !val.is_finite() {
                return E_INVALIDARG;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let (range, is_ro) = {
                let Ok(guard) = obj.store.lock() else {
                    return E_FAIL;
                };
                match guard.get(obj.node_id) {
                    Some(n) => (n.range_value, n.is_read_only),
                    None => (None, false),
                }
            };
            if is_ro {
                return E_FAIL;
            }
            let Some(range) = range else {
                return E_FAIL;
            };
            if !range.min.is_finite() || !range.max.is_finite() || range.min > range.max {
                return E_FAIL;
            }
            dispatch_action(
                &obj.store,
                UiaAction::SetRangeValue(obj.node_id, val.clamp(range.min, range.max)),
            );
            S_OK
        })
    }
    unsafe extern "system" fn get_val(this: *mut c_void, out: *mut f64) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let v = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.range_value)
                .map_or(0.0, |r| r.value);
            // SAFETY: Writes `f64` into validated out-slot.
            unsafe { write_out(out, v) }
        })
    }
    unsafe extern "system" fn is_ro(this: *mut c_void, out: *mut BOOL) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let ro = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id).map(|n| n.is_read_only))
                .unwrap_or(false);
            // SAFETY: Writes `BOOL` into validated out-slot.
            unsafe { write_out(out, BOOL::from(ro)) }
        })
    }
    unsafe extern "system" fn max_val(this: *mut c_void, out: *mut f64) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let v = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.range_value)
                .map_or(100.0, |r| r.max);
            // SAFETY: Writes `f64` into validated out-slot.
            unsafe { write_out(out, v) }
        })
    }
    unsafe extern "system" fn min_val(this: *mut c_void, out: *mut f64) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let v = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.range_value)
                .map_or(0.0, |r| r.min);
            // SAFETY: Writes `f64` into validated out-slot.
            unsafe { write_out(out, v) }
        })
    }
    unsafe extern "system" fn large_chg(this: *mut c_void, out: *mut f64) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let v = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.range_value)
                .map_or(5.0, |r| r.large_change);
            // SAFETY: Writes `f64` into validated out-slot.
            unsafe { write_out(out, v) }
        })
    }
    unsafe extern "system" fn small_chg(this: *mut c_void, out: *mut f64) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 4.
            let obj = unsafe { &*UiaElementComObject::from_slot::<4>(this) };
            let v = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.range_value)
                .map_or(1.0, |r| r.small_change);
            // SAFETY: Writes `f64` into validated out-slot.
            unsafe { write_out(out, v) }
        })
    }
    IRangeValueProvider_Vtbl {
        base__: elem_unknown_vtbl::<4>(),
        SetValue: set_val,
        Value: get_val,
        IsReadOnly: is_ro,
        Maximum: max_val,
        Minimum: min_val,
        LargeChange: large_chg,
        SmallChange: small_chg,
    }
};

static ELEM_INVOKE_VTBL: IInvokeProvider_Vtbl = {
    unsafe extern "system" fn invoke(this: *mut c_void) -> HRESULT {
        guard_hr(|| {
            // SAFETY: Valid COM `this` at slot 5.
            let obj = unsafe { &*UiaElementComObject::from_slot::<5>(this) };
            dispatch_action(&obj.store, UiaAction::Invoke(obj.node_id));
            S_OK
        })
    }
    IInvokeProvider_Vtbl {
        base__: elem_unknown_vtbl::<5>(),
        Invoke: invoke,
    }
};

static ELEM_SELECT_VTBL: ISelectionItemProvider_Vtbl = {
    unsafe extern "system" fn select(this: *mut c_void) -> HRESULT {
        guard_hr(|| {
            // SAFETY: Valid COM `this` at slot 6.
            let obj = unsafe { &*UiaElementComObject::from_slot::<6>(this) };
            dispatch_action(&obj.store, UiaAction::Select(obj.node_id));
            S_OK
        })
    }
    unsafe extern "system" fn noop(_this: *mut c_void) -> HRESULT {
        S_OK
    }
    unsafe extern "system" fn is_selected(this: *mut c_void, out: *mut BOOL) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 6.
            let obj = unsafe { &*UiaElementComObject::from_slot::<6>(this) };
            let sel = obj
                .store
                .lock()
                .ok()
                .and_then(|g| g.get(obj.node_id)?.is_selected)
                .unwrap_or(false);
            // SAFETY: Writes `BOOL` into validated out-slot.
            unsafe { write_out(out, BOOL::from(sel)) }
        })
    }
    unsafe extern "system" fn container(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        guard_hr(|| {
            if out.is_null() {
                return E_POINTER;
            }
            // SAFETY: Valid COM `this` at slot 6.
            let obj = unsafe { &*UiaElementComObject::from_slot::<6>(this) };
            let root = make_root_provider(Arc::clone(&obj.store));
            // SAFETY: Transfers owned root provider pointer into validated out-slot.
            unsafe { write_out(out, root.into_raw()) }
        })
    }
    ISelectionItemProvider_Vtbl {
        base__: elem_unknown_vtbl::<6>(),
        Select: select,
        AddToSelection: select,
        RemoveFromSelection: noop,
        IsSelected: is_selected,
        SelectionContainer: container,
    }
};

/// Creates a live COM `IRawElementProviderSimple` for the root window.
pub fn make_root_provider(store: Arc<Mutex<UiaTreeStore>>) -> IRawElementProviderSimple {
    let boxed = Box::new(UiaRootComObject {
        vtable_simple: &ROOT_SIMPLE_VTBL,
        vtable_fragment: &ROOT_FRAGMENT_VTBL,
        vtable_root: &ROOT_FRAGROOT_VTBL,
        ref_count: AtomicU32::new(1),
        store,
    });
    let raw = Box::into_raw(boxed).cast::<c_void>();
    // SAFETY: `raw` points to slot 0 (`vtable_simple`) with initial refcount 1.
    unsafe { IRawElementProviderSimple::from_raw(raw) }
}

/// Creates a live COM `IRawElementProviderFragment` for a child node.
pub fn make_element_provider(
    store: Arc<Mutex<UiaTreeStore>>,
    node_id: u64,
) -> IRawElementProviderFragment {
    let boxed = Box::new(UiaElementComObject {
        vtable_simple: &ELEM_SIMPLE_VTBL,
        vtable_fragment: &ELEM_FRAGMENT_VTBL,
        vtable_value: &ELEM_VALUE_VTBL,
        vtable_toggle: &ELEM_TOGGLE_VTBL,
        vtable_range: &ELEM_RANGE_VTBL,
        vtable_invoke: &ELEM_INVOKE_VTBL,
        vtable_select: &ELEM_SELECT_VTBL,
        ref_count: AtomicU32::new(1),
        store,
        node_id,
    });
    // SAFETY: Slot 1 holds `vtable_fragment` on `#[repr(C)] UiaElementComObject` with refcount 1.
    let raw = unsafe {
        Box::into_raw(boxed)
            .cast::<*const ()>()
            .add(1)
            .cast::<c_void>()
    };
    // SAFETY: Transfers ownership of the AddRef'd slot-1 pointer into `IRawElementProviderFragment`.
    unsafe { IRawElementProviderFragment::from_raw(raw) }
}

/// Handles Win32 `WM_GETOBJECT` for UI Automation clients.
/// Returns `Some(LRESULT)` when handled; `None` lets `DefWindowProcW` run.
pub fn handle_wm_getobject(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    store: &Arc<Mutex<UiaTreeStore>>,
) -> Option<LRESULT> {
    if msg != WM_GETOBJECT || lparam.0 != UiaRootObjectId as isize {
        return None;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let provider = make_root_provider(Arc::clone(store));
        // SAFETY: `hwnd` is live and `provider` implements `IRawElementProviderSimple`.
        Some(unsafe { UiaReturnRawElementProvider(hwnd, wparam, lparam, &provider) })
    }));
    result.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_store() -> Arc<Mutex<UiaTreeStore>> {
        let mut store = UiaTreeStore::new(HWND::default(), 1);
        store.upsert(UiaNodeSnapshot {
            id: 1,
            parent_id: None,
            child_ids: vec![2, 3, 4],
            automation_id: "PreySense.Dashboard".into(),
            name: "PreySense".into(),
            help_text: String::new(),
            control_type: UiaControlKind::Window,
            bounds_screen_px: PxRect::new(0, 0, 500, 600),
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: true,
            has_keyboard_focus: true,
            value: None,
            is_read_only: false,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        });
        store.upsert(UiaNodeSnapshot {
            id: 2,
            parent_id: Some(1),
            child_ids: vec![],
            automation_id: "BtnClose".into(),
            name: "Close".into(),
            help_text: String::new(),
            control_type: UiaControlKind::Button,
            bounds_screen_px: PxRect::new(464, 0, 500, 32),
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
            value: None,
            is_read_only: false,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        });
        store.upsert(UiaNodeSnapshot {
            id: 3,
            parent_id: Some(1),
            child_ids: vec![],
            automation_id: "SliderPl1".into(),
            name: "PL1 Power Limit".into(),
            help_text: String::new(),
            control_type: UiaControlKind::Slider,
            bounds_screen_px: PxRect::new(20, 100, 480, 130),
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
            value: None,
            is_read_only: false,
            toggle_state: None,
            range_value: Some(UiaRangeState {
                value: 80.0,
                min: 5.0,
                max: 250.0,
                small_change: 1.0,
                large_change: 5.0,
            }),
            is_selected: None,
        });
        store.upsert(UiaNodeSnapshot {
            id: 4,
            parent_id: Some(1),
            child_ids: vec![],
            automation_id: "SteamGridDbKey".into(),
            name: "SteamGridDB API Key".into(),
            help_text: String::new(),
            control_type: UiaControlKind::PasswordEdit,
            bounds_screen_px: PxRect::new(20, 200, 480, 230),
            is_enabled: true,
            is_offscreen: false,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
            value: Some("secret-token".into()),
            is_read_only: false,
            toggle_state: None,
            range_value: None,
            is_selected: None,
        });
        Arc::new(Mutex::new(store))
    }

    #[test]
    fn move_repositions_uia_hits_without_rebuilding_the_tree() {
        let store = sample_store();
        let mut g = store.lock().unwrap();
        g.move_to(-1000, 200);
        assert_eq!(g.hit_test_screen(470.0, 10.0), None);
        assert_eq!(g.hit_test_screen(-530.0, 210.0), Some(2));
        g.move_to(45, 80);
        assert_eq!(g.hit_test_screen(145.0, 195.0), Some(3));
    }

    #[test]
    fn uia_tree_navigation_and_screen_hit_testing() {
        let store = sample_store();
        let g = store.lock().unwrap();
        assert_eq!(g.navigate(1, NavigateDirection_FirstChild), Some(2));
        assert_eq!(g.navigate(1, NavigateDirection_LastChild), Some(4));
        assert_eq!(g.navigate(2, NavigateDirection_NextSibling), Some(3));
        assert_eq!(g.navigate(3, NavigateDirection_PreviousSibling), Some(2));
        assert_eq!(g.navigate(2, NavigateDirection_Parent), Some(1));
        assert_eq!(g.hit_test_screen(470.0, 10.0), Some(2));
        assert_eq!(g.hit_test_screen(100.0, 115.0), Some(3));
        assert_eq!(g.hit_test_screen(10.0, 10.0), Some(1));
        assert_eq!(g.hit_test_screen(900.0, 900.0), None);
    }

    #[test]
    fn real_com_vtables_query_navigate_and_mask_password() {
        let store = sample_store();
        let events = Arc::new(Mutex::new(Vec::<UiaAction>::new()));
        {
            let events_cb = Arc::clone(&events);
            store
                .lock()
                .unwrap()
                .set_action_handler(move |act| events_cb.lock().unwrap().push(act));
        }

        let root_simple = make_root_provider(Arc::clone(&store));
        let root_frag: IRawElementProviderFragmentRoot = root_simple.cast().unwrap();
        // SAFETY: Exercising our live in-process UIA COM provider vtables.
        unsafe {
            assert_eq!(root_simple.ProviderOptions().unwrap(), ProviderOptions_ServerSideProvider);
            let name = root_simple.GetPropertyValue(UIA_NamePropertyId).unwrap();
            assert_eq!(name.to_string(), "PreySense");
            let child = root_frag.ElementProviderFromPoint(100.0, 115.0).unwrap();
            let child_simple: IRawElementProviderSimple = child.cast().unwrap();
            assert_eq!(child_simple.ProviderOptions().unwrap(), ProviderOptions_ServerSideProvider);
            let auto_id = child_simple
                .GetPropertyValue(UIA_AutomationIdPropertyId)
                .unwrap();
            assert_eq!(auto_id.to_string(), "SliderPl1");
            let range: IRangeValueProvider = child_simple.cast().unwrap();
            assert_eq!(range.Value().unwrap(), 80.0);
            assert_eq!(range.Minimum().unwrap(), 5.0);
            assert_eq!(range.Maximum().unwrap(), 250.0);
            range.SetValue(500.0).unwrap(); // clamps to max 250.0

            let btn = root_frag.ElementProviderFromPoint(470.0, 10.0).unwrap();
            let inv: IInvokeProvider = btn.cast().unwrap();
            inv.Invoke().unwrap();

            let pw = root_frag.ElementProviderFromPoint(100.0, 215.0).unwrap();
            let pw_val: IValueProvider = pw.cast().unwrap();
            assert_eq!(pw_val.Value().unwrap().display().to_string(), "");
            let pw_simple: IRawElementProviderSimple = pw.cast().unwrap();
            let is_pw = pw_simple
                .GetPropertyValue(UIA_IsPasswordPropertyId)
                .unwrap();
            assert!(bool::try_from(&is_pw).unwrap());
        }

        let recorded = events.lock().unwrap();
        assert_eq!(
            *recorded,
            vec![UiaAction::SetRangeValue(3, 250.0), UiaAction::Invoke(2)]
        );
    }

    #[test]
    fn uia_rejects_nan_range_null_out_and_allows_reentrant_store_lock() {
        let store = sample_store();
        let store_for_cb = Arc::clone(&store);
        store.lock().unwrap().set_action_handler(move |act| {
            // Re-acquiring the store lock inside the action handler must not deadlock.
            if let UiaAction::Invoke(id) = act {
                let mut g = store_for_cb.lock().unwrap();
                g.set_focus(Some(id));
            }
        });

        let root_simple = make_root_provider(Arc::clone(&store));
        let root_frag: IRawElementProviderFragmentRoot = root_simple.cast().unwrap();
        // SAFETY: Exercising null out-pointers, NaN range value, and re-entrant Invoke.
        unsafe {
            let slider = root_frag.ElementProviderFromPoint(100.0, 115.0).unwrap();
            let range: IRangeValueProvider = slider.cast().unwrap();
            assert_eq!(range.SetValue(f64::NAN), Err(E_INVALIDARG.into()));

            // Read-only range providers must reject SetValue.
            store
                .lock()
                .unwrap()
                .nodes
                .get_mut(&3)
                .unwrap()
                .is_read_only = true;
            assert_eq!(range.SetValue(50.0), Err(E_FAIL.into()));
            store
                .lock()
                .unwrap()
                .nodes
                .get_mut(&3)
                .unwrap()
                .is_read_only = false;

            let btn = root_frag.ElementProviderFromPoint(470.0, 10.0).unwrap();
            let inv: IInvokeProvider = btn.cast().unwrap();
            inv.Invoke().unwrap();

            let pw = root_frag.ElementProviderFromPoint(100.0, 215.0).unwrap();
            let pw_val: IValueProvider = pw.cast().unwrap();
            assert_eq!(pw_val.SetValue(PCWSTR::null()), Err(E_POINTER.into()));

            let raw_pw_val = pw_val.as_raw();
            let vtbl = *(raw_pw_val as *const *const IValueProvider_Vtbl);
            assert_eq!(
                ((*vtbl).Value)(raw_pw_val, core::ptr::null_mut()),
                E_POINTER
            );
        }
        assert_eq!(store.lock().unwrap().focused_id, Some(2));
        assert_eq!(store.lock().unwrap().hit_test_screen(f64::NAN, 10.0), None);
    }
}
