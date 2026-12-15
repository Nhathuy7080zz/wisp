//! Lightweight Windows 11 XAML Diagnostics TAP (`wisp_tap.dll`).
//!
//! Loaded into `explorer.exe` via Microsoft's documented `Windows.UI.Xaml.dll!InitializeXamlDiagnosticsEx`
//! API (the same official XAML diagnostics mechanism used by `TranslucentTB`'s `ExplorerTAP`).
//!
//! Responsibilities (strictly scoped, zero memory offsets):
//! - Watches `Taskbar.TaskbarFrame`'s `BackgroundFill` and `BackgroundStroke` elements via
//!   `IVisualTreeService2` / `IVisualTreeServiceCallback2`.
//! - Sets their `Opacity` to `0.0` when `wisp.exe` enables Clear/Blur/Acrylic/Opaque taskbar
//!   styles so Win32 `SetWindowCompositionAttribute` shines through cleanly.
//! - Restores stock XAML properties (`ClearProperty`) immediately when `Normal`/disabled is chosen,
//!   when `wisp.exe` exits, OR if `wisp.exe` terminates unexpectedly (monitored via `OpenProcess` handle).
//! - Stays loaded and advised for the life of `explorer.exe` (`InitializeXamlDiagnosticsEx` pins the
//!   DLL anyway) and serves the next `wisp.exe` run through the same shared memory, so XAML
//!   diagnostics is initialized only once per explorer. Initializing it again in an explorer that
//!   already hosts a TAP can crash explorer (`Windows.UI.Xaml.dll`, stowed exception 0xC000027B).

pub mod xamlom;

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::System::{DispatcherQueue, DispatcherQueueHandler};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_NOINTERFACE, E_POINTER, ERROR_ALREADY_EXISTS, ERROR_NOT_FOUND,
    GetLastError, HANDLE, S_FALSE, S_OK, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows::Win32::System::Memory::{
    FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, OpenEventW, OpenProcess,
    SYNCHRONIZATION_ACCESS_RIGHTS, WaitForMultipleObjects,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR};
use wisp_core::tap_ipc::{
    TAP_CLSID_DATA1, TAP_CLSID_DATA2, TAP_CLSID_DATA3, TAP_CLSID_DATA4, TAP_MAGIC, TAP_SHM_NAME,
    TAP_SIGNAL_EVENT_NAME, TAP_VERSION, TapControlBlock, tap_alive_event_name,
};
use wisp_core::win32::{OwnedHandle, wide_null};

use crate::xamlom::{
    IID_IVISUAL_TREE_SERVICE_CALLBACK, IID_IVISUAL_TREE_SERVICE_CALLBACK2, InstanceHandle,
    ParentChildRelation, VisualElement, VisualElementState, VisualMutationType, VisualTreeService2,
    bstr_ptr_to_string,
};

const CLSID_WISP_TASKBAR_TAP: GUID = GUID::from_values(
    TAP_CLSID_DATA1,
    TAP_CLSID_DATA2,
    TAP_CLSID_DATA3,
    TAP_CLSID_DATA4,
);

const IID_IUNKNOWN: GUID = IUnknown::IID;
const IID_ICLASS_FACTORY: GUID = GUID::from_u128(0x0000_0001_0000_0000_C000_0000_0000_0046);
const IID_IOBJECT_WITH_SITE: GUID = GUID::from_u128(0xFC48_01A3_2BA9_11CF_A229_00AA_003D_7352);

static ACTIVE_COM_OBJECTS: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Fill,
    Stroke,
}

/// XAML type of the taskbar root; only backgrounds below it are styled, so the identically named
/// `BackgroundFill`/`BackgroundStroke` of the thumbnail hover flyout (`Taskbar.FlyoutFrame`) are left alone.
const TASKBAR_FRAME_TYPE: &str = "Taskbar.TaskbarFrame";

/// Pure classifier deciding whether a XAML element is a taskbar background fill/stroke target.
#[must_use]
pub fn classify_taskbar_element(
    name: &str,
    element_type: &str,
    has_taskbar_frame_ancestor: bool,
) -> Option<TargetKind> {
    let kind = if name == "BackgroundFill" {
        TargetKind::Fill
    } else if name == "BackgroundStroke" {
        TargetKind::Stroke
    } else {
        return None;
    };

    let is_shape_or_panel = element_type.ends_with("Rectangle")
        || element_type.ends_with("Border")
        || element_type.ends_with("Grid");
    if !is_shape_or_panel {
        return None;
    }

    if !has_taskbar_frame_ancestor {
        return None;
    }

    Some(kind)
}

/// RAII view of the shared-memory `TapControlBlock` created by `wisp.exe`.
struct MappedTapControl {
    _mapping: OwnedHandle,
    view: *const TapControlBlock,
}

// SAFETY: `TapControlBlock` contains immutable header fields plus atomic u32s safe across threads.
unsafe impl Send for MappedTapControl {}
// SAFETY: Shared references access only immutable header fields and atomic operations.
unsafe impl Sync for MappedTapControl {}

impl MappedTapControl {
    fn open() -> Option<Self> {
        let shm_name = wide_null(TAP_SHM_NAME);
        // SAFETY: Opens existing named file mapping created by `wisp.exe` in this user session.
        let raw_map =
            unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(shm_name.as_ptr())) }
                .ok()?;
        let mapping = OwnedHandle::new(raw_map)?;

        // SAFETY: Maps `sizeof(TapControlBlock)` bytes from our valid file mapping.
        let addr = unsafe {
            MapViewOfFile(
                mapping.raw(),
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                std::mem::size_of::<TapControlBlock>(),
            )
        };
        if addr.Value.is_null() {
            return None;
        }

        let ptr = addr.Value.cast::<TapControlBlock>();
        // SAFETY: Mapped region has exact size and alignment of `TapControlBlock`.
        let (magic, version) = unsafe { ((*ptr).magic, (*ptr).version) };
        if magic != TAP_MAGIC || version != TAP_VERSION {
            // SAFETY: Unmaps mismatched view before failing.
            let _ = unsafe { UnmapViewOfFile(addr) };
            return None;
        }

        Some(Self {
            _mapping: mapping,
            view: ptr,
        })
    }

    fn block(&self) -> &TapControlBlock {
        // SAFETY: `self.view` remains mapped and valid for the lifetime of `self`.
        unsafe { &*self.view }
    }
}

impl Drop for MappedTapControl {
    fn drop(&mut self) {
        if !self.view.is_null() {
            // SAFETY: Unmaps view opened by `MapViewOfFile` in `open`.
            let _ = unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.view.cast_mut().cast(),
                })
            };
            self.view = std::ptr::null();
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TrackedElement {
    handle: InstanceHandle,
    opacity_prop_index: u32,
    kind: TargetKind,
    /// XAML accepted our `Opacity = 0` for this element.
    hidden: bool,
}

struct TapSharedState {
    vts: Option<VisualTreeService2>,
    zero_double_handle: Option<InstanceHandle>,
    control: Option<MappedTapControl>,
    /// Maps child `InstanceHandle` -> `(parent_handle, element_type)` for safe ancestor verification.
    tree_nodes: HashMap<InstanceHandle, (InstanceHandle, String)>,
    tracked: Vec<TrackedElement>,
    watcher: Option<JoinHandle<()>>,
    /// Dispatcher of the taskbar's XAML thread. `IVisualTreeService::SetProperty` only succeeds
    /// on that thread (it returns `E_FAIL` from the watcher thread), so every write after the
    /// initial tree replay is queued here.
    ui_dispatcher: Option<DispatcherQueue>,
    /// Held while this TAP serves the explorer, so `wisp.exe` can tell it is already loaded.
    alive: Option<OwnedHandle>,
}

impl TapSharedState {
    fn new() -> Self {
        Self {
            vts: None,
            zero_double_handle: None,
            control: None,
            tree_nodes: HashMap::new(),
            tracked: Vec::new(),
            watcher: None,
            ui_dispatcher: None,
            alive: None,
        }
    }

    fn has_taskbar_frame_ancestor(&self, mut handle: InstanceHandle) -> bool {
        let mut hops = 0usize;
        while handle != 0 && hops < 32 {
            let Some((parent, ty)) = self.tree_nodes.get(&handle) else {
                break;
            };
            if ty == TASKBAR_FRAME_TYPE {
                return true;
            }
            handle = *parent;
            hops += 1;
        }
        false
    }

    fn ensure_zero_handle(&mut self) -> Option<InstanceHandle> {
        if let Some(h) = self.zero_double_handle {
            return Some(h);
        }
        let vts = self.vts.as_ref()?;
        match vts.create_instance("Double", "0") {
            Ok(h) => {
                self.zero_double_handle = Some(h);
                Some(h)
            }
            Err(hr) => {
                self.record_error(hr);
                None
            }
        }
    }

    fn record_error(&self, hr: HRESULT) {
        if let Some(c) = &self.control {
            c.block().last_error.store(hr.0 as u32, Ordering::Release);
        }
    }

    fn desired_flags(&self) -> (bool, bool) {
        self.control.as_ref().map_or((false, false), |c| {
            let blk = c.block();
            if blk.shutdown_requested.load(Ordering::Acquire) != 0 {
                (false, false)
            } else {
                (
                    blk.hide_background_fill.load(Ordering::Acquire) != 0,
                    blk.hide_background_stroke.load(Ordering::Acquire) != 0,
                )
            }
        })
    }

    /// Publishes how many elements are tracked and hidden, for `wisp.exe` and diagnostics.
    fn sync_counters(&self) {
        if let Some(c) = &self.control {
            let blk = c.block();
            blk.active_elements
                .store(self.tracked.len() as u32, Ordering::Release);
            let hidden = self.tracked.iter().filter(|e| e.hidden).count();
            blk.hidden_elements.store(hidden as u32, Ordering::Release);
        }
    }

    fn current_generation(&self) -> u32 {
        self.control
            .as_ref()
            .map_or(0, |c| c.block().generation.load(Ordering::Acquire))
    }

    fn store_applied_generation(&self, generation: u32) {
        if let Some(c) = &self.control {
            c.block()
                .applied_generation
                .store(generation, Ordering::Release);
        }
    }

    /// Applies the wanted opacity to one element; returns whether it is now hidden.
    fn apply_element(&mut self, elem: TrackedElement, hide_fill: bool, hide_stroke: bool) -> bool {
        let should_hide = match elem.kind {
            TargetKind::Fill => hide_fill,
            TargetKind::Stroke => hide_stroke,
        };
        if should_hide {
            // The cached `Double 0` handle stops resolving (ERROR_NOT_FOUND) once the elements
            // that used it were restored, e.g. by the previous wisp run: create a fresh value and
            // try once more.
            for attempt in 0..2 {
                let Some(zero) = self.ensure_zero_handle() else {
                    return false;
                };
                let Some(vts) = self.vts.as_ref() else {
                    return false;
                };
                let hr = vts.set_property(elem.handle, zero, elem.opacity_prop_index);
                if hr.is_ok() {
                    return true;
                }
                if attempt == 0 && hr == ERROR_NOT_FOUND.to_hresult() {
                    self.zero_double_handle = None;
                    continue;
                }
                self.record_error(hr);
                return false;
            }
        } else if let Some(vts) = self.vts.as_ref() {
            let _ = vts.clear_property(elem.handle, elem.opacity_prop_index);
        }
        false
    }

    fn apply_all(&mut self) {
        let generation = self.current_generation();
        let (hide_fill, hide_stroke) = self.desired_flags();
        for i in 0..self.tracked.len() {
            let elem = self.tracked[i];
            self.tracked[i].hidden = self.apply_element(elem, hide_fill, hide_stroke);
        }
        self.sync_counters();
        self.store_applied_generation(generation);
    }

    fn restore_all(&mut self) {
        let generation = self.current_generation();
        if let Some(vts) = self.vts.as_ref() {
            for elem in &self.tracked {
                let _ = vts.clear_property(elem.handle, elem.opacity_prop_index);
            }
        }
        for elem in &mut self.tracked {
            elem.hidden = false;
        }
        self.sync_counters();
        self.store_applied_generation(generation);
    }
}

// ============================================================================
// Raw COM Object: `TapComObject` implementing `IObjectWithSite` + `IVisualTreeServiceCallback2`
// ============================================================================

#[repr(C)]
struct IObjectWithSiteVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    set_site: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    get_site: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IVisualTreeServiceCallback2Vtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    on_visual_tree_change: unsafe extern "system" fn(
        *mut c_void,
        ParentChildRelation,
        VisualElement,
        VisualMutationType,
    ) -> HRESULT,
    on_element_state_changed: unsafe extern "system" fn(
        *mut c_void,
        InstanceHandle,
        VisualElementState,
        PCWSTR,
    ) -> HRESULT,
}

#[repr(C)]
struct TapComObject {
    site_vtbl: *const IObjectWithSiteVtbl,
    callback_vtbl: *const IVisualTreeServiceCallback2Vtbl,
    ref_count: AtomicU32,
    site_raw: Mutex<Option<IUnknown>>,
    state: Arc<Mutex<TapSharedState>>,
}

static SITE_VTBL: IObjectWithSiteVtbl = IObjectWithSiteVtbl {
    query_interface: site_query_interface,
    add_ref: site_add_ref,
    release: site_release,
    set_site: tap_set_site,
    get_site: tap_get_site,
};

static CALLBACK_VTBL: IVisualTreeServiceCallback2Vtbl = IVisualTreeServiceCallback2Vtbl {
    query_interface: cb_query_interface,
    add_ref: cb_add_ref,
    release: cb_release,
    on_visual_tree_change: tap_on_visual_tree_change,
    on_element_state_changed: tap_on_element_state_changed,
};

impl TapComObject {
    fn new_boxed() -> *mut Self {
        ACTIVE_COM_OBJECTS.fetch_add(1, Ordering::AcqRel);
        Box::into_raw(Box::new(Self {
            site_vtbl: &raw const SITE_VTBL,
            callback_vtbl: &raw const CALLBACK_VTBL,
            ref_count: AtomicU32::new(1),
            site_raw: Mutex::new(None),
            state: Arc::new(Mutex::new(TapSharedState::new())),
        }))
    }

    fn callback_ptr(this: *mut Self) -> *mut c_void {
        // SAFETY: Points to the `callback_vtbl` sub-object inside `TapComObject`.
        unsafe { (&raw mut (*this).callback_vtbl).cast() }
    }

    unsafe fn from_callback_ptr(cb_this: *mut c_void) -> *mut Self {
        let offset = std::mem::offset_of!(Self, callback_vtbl);
        // SAFETY: `cb_this` points to `TapComObject::callback_vtbl`, so subtracting its field offset
        // recovers the properly aligned owning `*mut TapComObject`.
        #[allow(clippy::cast_ptr_alignment)]
        unsafe {
            cb_this.cast::<u8>().sub(offset).cast::<Self>()
        }
    }

    unsafe fn query_interface_impl(
        this: *mut Self,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        // SAFETY: `ppv` is verified non-null.
        unsafe { *ppv = std::ptr::null_mut() };
        if riid.is_null() {
            return E_NOINTERFACE;
        }
        // SAFETY: `riid` is verified non-null.
        let iid = unsafe { *riid };
        if iid == IID_IUNKNOWN || iid == IID_IOBJECT_WITH_SITE {
            // SAFETY: Adds one COM reference and returns primary `IObjectWithSite` interface pointer.
            unsafe {
                (*this).ref_count.fetch_add(1, Ordering::Relaxed);
                *ppv = this.cast();
            }
            S_OK
        } else if iid == IID_IVISUAL_TREE_SERVICE_CALLBACK
            || iid == IID_IVISUAL_TREE_SERVICE_CALLBACK2
        {
            // SAFETY: Adds one COM reference and returns `IVisualTreeServiceCallback2` sub-object pointer.
            unsafe {
                (*this).ref_count.fetch_add(1, Ordering::Relaxed);
                *ppv = Self::callback_ptr(this);
            }
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    unsafe fn add_ref_impl(this: *mut Self) -> u32 {
        // SAFETY: Valid COM object pointer.
        unsafe { (*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe fn release_impl(this: *mut Self) -> u32 {
        // SAFETY: Valid COM object pointer; destroys `Box` when refcount reaches 0.
        let prev = unsafe { (*this).ref_count.fetch_sub(1, Ordering::AcqRel) };
        let remaining = prev.saturating_sub(1);
        if remaining == 0 {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                // SAFETY: Last COM reference released; uniquely reclaim allocation.
                let boxed = unsafe { Box::from_raw(this) };
                if let Ok(mut st) = boxed.state.lock() {
                    st.restore_all();
                    st.vts = None;
                }
                drop(boxed);
                ACTIVE_COM_OBJECTS.fetch_sub(1, Ordering::AcqRel);
            }));
        }
        remaining
    }
}

unsafe extern "system" fn site_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: `this` is a valid `*mut TapComObject`.
    unsafe { TapComObject::query_interface_impl(this.cast(), riid, ppv) }
}

unsafe extern "system" fn site_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a valid `*mut TapComObject`.
    unsafe { TapComObject::add_ref_impl(this.cast()) }
}

unsafe extern "system" fn site_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a valid `*mut TapComObject`.
    unsafe { TapComObject::release_impl(this.cast()) }
}

unsafe extern "system" fn cb_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: Adjusts secondary vtable pointer back to `*mut TapComObject`.
    let base = unsafe { TapComObject::from_callback_ptr(this) };
    unsafe { TapComObject::query_interface_impl(base, riid, ppv) }
}

unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: Adjusts secondary vtable pointer back to `*mut TapComObject`.
    let base = unsafe { TapComObject::from_callback_ptr(this) };
    unsafe { TapComObject::add_ref_impl(base) }
}

unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    // SAFETY: Adjusts secondary vtable pointer back to `*mut TapComObject`.
    let base = unsafe { TapComObject::from_callback_ptr(this) };
    unsafe { TapComObject::release_impl(base) }
}

unsafe extern "system" fn tap_set_site(this: *mut c_void, p_unk_site: *mut c_void) -> HRESULT {
    let res = catch_unwind(AssertUnwindSafe(|| {
        let obj = this.cast::<TapComObject>();
        // SAFETY: `obj` is a valid `TapComObject`.
        let obj_ref = unsafe { &*obj };
        let cb_ptr = TapComObject::callback_ptr(obj);

        if p_unk_site.is_null() {
            if let Ok(mut st) = obj_ref.state.lock() {
                st.restore_all();
                if let Some(vts) = st.vts.as_ref() {
                    // SAFETY: `cb_ptr` is the exact `IVisualTreeServiceCallback2` sub-object advised in `SetSite`.
                    let _ = unsafe { vts.unadvise(cb_ptr) };
                }
                st.vts = None;
                st.tracked.clear();
                st.sync_counters();
                st.alive = None;
            }
            if let Ok(mut slot) = obj_ref.site_raw.lock() {
                *slot = None;
            }
            return S_OK;
        }

        // Borrow `p_unk_site` and AddRef a retained `IUnknown` clone.
        // SAFETY: `p_unk_site` is a valid COM IUnknown pointer provided by Windows.UI.Xaml.dll.
        let borrowed = unsafe { IUnknown::from_raw_borrowed(&p_unk_site) };
        let Some(site_unk) = borrowed.cloned() else {
            return E_POINTER;
        };

        let Some(vts) = VisualTreeService2::from_unknown(&site_unk) else {
            return E_NOINTERFACE;
        };

        // One TAP per explorer: if another instance (this module or an older staged copy of the
        // same protocol version) already serves this explorer, stay inert and leave it in charge.
        let Some(alive) = claim_alive_event() else {
            return S_OK;
        };

        if let Ok(mut slot) = obj_ref.site_raw.lock() {
            *slot = Some(site_unk);
        }

        let control = MappedTapControl::open();

        let advise_vts = vts.clone();
        if let Ok(mut st) = obj_ref.state.lock() {
            st.vts = Some(vts);
            st.control = control;
        }

        // Subscribe to live XAML visual tree notifications inside `explorer.exe`.
        // SAFETY: `cb_ptr` is our valid `IVisualTreeServiceCallback2` COM interface pointer.
        let hr = unsafe { advise_vts.advise(cb_ptr) };
        if hr.is_err() {
            return hr;
        }
        if let Ok(mut st) = obj_ref.state.lock() {
            st.alive = Some(alive);
        }

        // Spawn 0%-idle-CPU watcher thread monitoring the signal event & daemon process exit.
        let state_arc = Arc::clone(&obj_ref.state);
        // Retain a COM ref for the watcher thread, which runs for the life of explorer.
        // SAFETY: Balanced with `TapComObject::release_impl` at watcher thread exit.
        unsafe { TapComObject::add_ref_impl(obj) };
        let obj_raw_usize = obj as usize;

        let watcher = thread::Builder::new()
            .name("wisp-tap-sync".to_string())
            .spawn(move || {
                run_tap_watcher(&state_arc);
                // SAFETY: Releases the COM reference retained for this watcher thread.
                unsafe {
                    TapComObject::release_impl(obj_raw_usize as *mut TapComObject);
                }
            })
            .ok();

        if let Ok(mut st) = obj_ref.state.lock() {
            st.watcher = watcher;
        }

        S_OK
    }));

    res.unwrap_or(S_OK)
}

unsafe extern "system" fn tap_get_site(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is verified non-null.
    unsafe { *ppv = std::ptr::null_mut() };
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    let obj = this.cast::<TapComObject>();
    // SAFETY: `obj` is a valid `TapComObject`.
    let Ok(slot) = (unsafe { &*obj }).site_raw.lock() else {
        return E_NOINTERFACE;
    };
    let Some(site) = slot.as_ref() else {
        return E_NOINTERFACE;
    };
    // SAFETY: Delegates QueryInterface directly to stored site `IUnknown`.
    unsafe { site.query(riid, ppv) }
}

unsafe extern "system" fn tap_on_visual_tree_change(
    this: *mut c_void,
    relation: ParentChildRelation,
    element: VisualElement,
    mutation_type: VisualMutationType,
) -> HRESULT {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Adjusts secondary callback vtable pointer back to `*mut TapComObject`.
        let obj = unsafe { TapComObject::from_callback_ptr(this) };
        let obj_ref = unsafe { &*obj };

        let Ok(mut st) = obj_ref.state.lock() else {
            return;
        };
        if st.ui_dispatcher.is_none() {
            // Tree notifications arrive on the XAML thread that owns the taskbar elements.
            st.ui_dispatcher = DispatcherQueue::GetForCurrentThread().ok();
        }

        match mutation_type {
            VisualMutationType::Add => {
                // SAFETY: `element.name` and `element.element_type` are valid BSTRs or null.
                let name = unsafe { bstr_ptr_to_string(element.name) };
                let ty = unsafe { bstr_ptr_to_string(element.element_type) };

                st.tree_nodes
                    .insert(element.handle, (relation.parent, ty.clone()));

                let has_frame = st.has_taskbar_frame_ancestor(relation.parent);
                if let Some(kind) = classify_taskbar_element(&name, &ty, has_frame)
                    && !st.tracked.iter().any(|e| e.handle == element.handle)
                {
                    // Build 26300 rejects the bare "Opacity" name with E_INVALIDARG; the
                    // owner-qualified name resolves on every build.
                    let opacity_wide = wide_null("UIElement.Opacity");
                    let prop_idx = st
                        .vts
                        .as_ref()
                        .and_then(|vts| vts.get_property_index(element.handle, &opacity_wide).ok());
                    if let Some(opacity_prop_index) = prop_idx {
                        let mut tracked = TrackedElement {
                            handle: element.handle,
                            opacity_prop_index,
                            kind,
                            hidden: false,
                        };
                        let (hide_fill, hide_stroke) = st.desired_flags();
                        tracked.hidden = st.apply_element(tracked, hide_fill, hide_stroke);
                        st.tracked.push(tracked);
                        st.sync_counters();
                    }
                }
            }
            VisualMutationType::Remove => {
                st.tree_nodes.remove(&element.handle);
                let prev_len = st.tracked.len();
                st.tracked.retain(|e| e.handle != element.handle);
                if st.tracked.len() != prev_len {
                    st.sync_counters();
                }
            }
        }
    }));

    S_OK
}

unsafe extern "system" fn tap_on_element_state_changed(
    _this: *mut c_void,
    _element: InstanceHandle,
    _element_state: VisualElementState,
    _context: PCWSTR,
) -> HRESULT {
    S_OK
}

/// Creates this explorer's alive event. Returns `None` when it already exists, meaning another
/// TAP instance already serves this explorer.
fn claim_alive_event() -> Option<OwnedHandle> {
    // SAFETY: GetCurrentProcessId has no preconditions; this code runs inside explorer.exe.
    let name = wide_null(&tap_alive_event_name(unsafe { GetCurrentProcessId() }));
    // SAFETY: Creates (or opens) a named manual-reset event in this session; `name` is NUL-terminated.
    let raw = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) }.ok()?;
    // SAFETY: Read right after CreateEventW, which reports an existing event this way.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let handle = OwnedHandle::new(raw)?;
    (!already_exists).then_some(handle)
}

fn open_daemon_process(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Opens the daemon process with SYNCHRONIZE only, to notice when it exits or crashes.
    unsafe {
        OpenProcess(
            windows::Win32::System::Threading::PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .ok()
    .and_then(OwnedHandle::new)
}

/// Follows whichever `wisp.exe` currently owns the control block, for the life of explorer.
/// When that wisp exits (or crashes) the taskbar gets its stock look back and the TAP keeps
/// watching, so the next wisp run is served without initializing XAML diagnostics again.
fn run_tap_watcher(state: &Arc<Mutex<TapSharedState>>) {
    let event_name = wide_null(TAP_SIGNAL_EVENT_NAME);
    // SAFETY: Opens existing named signal event created by `wisp.exe`. Holding it keeps the event
    // alive, so the next wisp run opens this same event.
    let signal_event = unsafe {
        OpenEventW(
            SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), // SYNCHRONIZE
            false,
            PCWSTR(event_name.as_ptr()),
        )
    }
    .ok()
    .and_then(OwnedHandle::new);
    let Some(sig) = signal_event else {
        return;
    };

    let mut followed_pid = 0u32;
    let mut daemon_proc: Option<OwnedHandle> = None;
    loop {
        let daemon_pid = state.lock().map_or(0, |st| {
            st.control
                .as_ref()
                .map_or(0, |c| c.block().daemon_pid.load(Ordering::Acquire))
        });
        // A dead daemon keeps its PID in the block until the next wisp run writes its own, so
        // only open a PID once; that also never waits on an unrelated process that reused it.
        if daemon_pid != followed_pid {
            followed_pid = daemon_pid;
            daemon_proc = open_daemon_process(daemon_pid);
        }

        let mut wait_handles: [HANDLE; 2] = [sig.raw(), HANDLE::default()];
        let count = if let Some(proc_h) = &daemon_proc {
            wait_handles[1] = proc_h.raw();
            2
        } else {
            1
        };
        // SAFETY: Blocks with 0% CPU until `wisp.exe` signals a state change or exits.
        let wait_res = unsafe { WaitForMultipleObjects(&wait_handles[..count], false, INFINITE) };
        if wait_res == WAIT_FAILED {
            break;
        }
        if count == 2 && wait_res.0 == WAIT_OBJECT_0.0 + 1 {
            daemon_proc = None;
        }

        let Ok(dispatcher) = state.lock().map(|st| st.ui_dispatcher.clone()) else {
            break;
        };
        // Without a running daemon the taskbar keeps its stock look; `apply_all` itself honours
        // the daemon's shutdown request and its Normal style.
        let job: fn(&mut TapSharedState) = if daemon_proc.is_some() {
            TapSharedState::apply_all
        } else {
            TapSharedState::restore_all
        };
        run_on_ui_thread(state, dispatcher.as_ref(), job, None);
    }

    let dispatcher = state.lock().ok().and_then(|st| st.ui_dispatcher.clone());
    run_on_ui_thread(
        state,
        dispatcher.as_ref(),
        TapSharedState::restore_all,
        Some(Duration::from_secs(2)),
    );
}

/// Runs `job` against the shared state on the taskbar XAML thread, or inline when no dispatcher
/// was captured (no tree notification ever arrived, so there is nothing thread-bound to touch).
/// With `wait`, blocks up to that long for the job to finish and reports whether it did.
fn run_on_ui_thread(
    state: &Arc<Mutex<TapSharedState>>,
    dispatcher: Option<&DispatcherQueue>,
    job: impl Fn(&mut TapSharedState) + Send + Sync + 'static,
    wait: Option<Duration>,
) -> bool {
    let Some(dispatcher) = dispatcher else {
        if let Ok(mut st) = state.lock() {
            job(&mut st);
        }
        return true;
    };
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
    let state = Arc::clone(state);
    let handler = DispatcherQueueHandler::new(move || {
        if let Ok(mut st) = state.lock() {
            job(&mut st);
        }
        let _ = done_tx.try_send(());
        Ok(())
    });
    if !dispatcher.TryEnqueue(&handler).unwrap_or(false) {
        return false;
    }
    wait.is_none_or(|timeout| done_rx.recv_timeout(timeout).is_ok())
}

// ============================================================================
// COM Class Factory & DLL Entry Exports (`DllGetClassObject` / `DllCanUnloadNow`)
// ============================================================================

#[repr(C)]
struct IClassFactoryVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    create_instance: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
}

#[repr(C)]
struct TapClassFactory {
    vtbl: *const IClassFactoryVtbl,
}

// SAFETY: Static immutable vtable pointer with zero mutable state.
unsafe impl Sync for TapClassFactory {}

static CLASS_FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
    query_interface: cf_query_interface,
    add_ref: cf_add_ref,
    release: cf_release,
    create_instance: cf_create_instance,
    lock_server: cf_lock_server,
};

static CLASS_FACTORY_SINGLETON: TapClassFactory = TapClassFactory {
    vtbl: &raw const CLASS_FACTORY_VTBL,
};

unsafe extern "system" fn cf_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is verified non-null.
    unsafe { *ppv = std::ptr::null_mut() };
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    // SAFETY: `riid` is verified non-null.
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_ICLASS_FACTORY {
        // SAFETY: Returns static singleton factory pointer.
        unsafe { *ppv = this };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cf_add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn cf_release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn cf_create_instance(
    _this: *mut c_void,
    p_unk_outer: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if !p_unk_outer.is_null() {
        // Aggregation not supported (CLASS_E_NOAGGREGATION).
        return HRESULT(-2_147_221_232_i32);
    }
    let obj = TapComObject::new_boxed();
    // SAFETY: Queries the requested interface from the newly constructed `TapComObject`, then drops initial ref.
    let hr = unsafe { TapComObject::query_interface_impl(obj, riid, ppv) };
    unsafe {
        TapComObject::release_impl(obj);
    }
    hr
}

unsafe extern "system" fn cf_lock_server(_this: *mut c_void, _lock: i32) -> HRESULT {
    S_OK
}

/// COM DLL entry point invoked by `Windows.UI.Xaml.dll!InitializeXamlDiagnosticsEx`.
///
/// # Safety
/// `rclsid`, `riid`, and `ppv` must follow the standard Windows COM `DllGetClassObject` contract.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is verified non-null.
    unsafe { *ppv = std::ptr::null_mut() };
    if rclsid.is_null() {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    // SAFETY: `rclsid` is verified non-null.
    if unsafe { *rclsid } != CLSID_WISP_TASKBAR_TAP {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory_ptr = (&raw const CLASS_FACTORY_SINGLETON).cast_mut().cast();
    // SAFETY: Queries `IClassFactory` / `IUnknown` on our static singleton factory.
    unsafe { cf_query_interface(factory_ptr, riid, ppv) }
}

/// COM DLL unload check.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ACTIVE_COM_OBJECTS.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_win11_taskbar_xaml_background_elements_safely() {
        assert_eq!(
            classify_taskbar_element("BackgroundFill", "Windows.UI.Xaml.Shapes.Rectangle", true),
            Some(TargetKind::Fill)
        );
        assert_eq!(
            classify_taskbar_element("BackgroundStroke", "Windows.UI.Xaml.Shapes.Rectangle", true),
            Some(TargetKind::Stroke)
        );
        // Rejects the hover-flyout background (not below `Taskbar.TaskbarFrame`).
        assert_eq!(
            classify_taskbar_element("BackgroundFill", "Windows.UI.Xaml.Shapes.Rectangle", false),
            None
        );
        // Rejects unrelated element names inside TaskbarFrame (icons, buttons, clock).
        assert_eq!(
            classify_taskbar_element("SystemTrayIcon", "Windows.UI.Xaml.Controls.Grid", true),
            None
        );
    }
}
