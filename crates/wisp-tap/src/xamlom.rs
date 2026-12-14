//! Exact ABI bindings for Windows SDK `xamlom.h` XAML Diagnostics COM interfaces.
//! Verified against Windows SDK `10.0.26100.0\um\xamlom.h`.

use std::ffi::c_void;

use windows::core::{BSTR, GUID, HRESULT, IUnknown, Interface, PCWSTR};

pub type InstanceHandle = u64;

#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualMutationType {
    Add = 0,
    Remove = 1,
}

#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualElementState {
    ErrorResolved = 0,
    ErrorResourceNotFound = 1,
    ErrorInvalidResource = 2,
}

/// Mirrors `xamlom.h::SourceInfo`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SourceInfo {
    pub file_name: *mut u16,
    pub line_number: u32,
    pub column_number: u32,
    pub char_position: u32,
    pub hash: *mut u16,
}

/// Mirrors `xamlom.h::ParentChildRelation`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParentChildRelation {
    pub parent: InstanceHandle,
    pub child: InstanceHandle,
    pub child_index: u32,
}

/// Mirrors `xamlom.h::VisualElement`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VisualElement {
    pub handle: InstanceHandle,
    pub src_info: SourceInfo,
    pub element_type: *mut u16,
    pub name: *mut u16,
    pub num_children: u32,
}

/// Converts a raw `BSTR` pointer (`*const u16`) into a Rust `String` without freeing it.
///
/// # Safety
/// `raw` must be either null or a valid Windows `BSTR` pointer.
#[must_use]
pub unsafe fn bstr_ptr_to_string(raw: *const u16) -> String {
    if raw.is_null() {
        return String::new();
    }
    // SAFETY: A valid BSTR stores its byte length in the 4 bytes immediately preceding the UTF-16 buffer.
    let byte_len =
        unsafe { std::ptr::read_unaligned(raw.cast::<u8>().sub(4).cast::<u32>()) } as usize;
    let char_len = byte_len / 2;
    // SAFETY: `raw` points to `char_len` valid UTF-16 code units.
    let slice = unsafe { std::slice::from_raw_parts(raw, char_len) };
    String::from_utf16_lossy(slice)
}

/// `IVisualTreeServiceCallback` (`AA7A8931-80E4-4FEC-8F3B-553F87B4966E`).
pub const IID_IVISUAL_TREE_SERVICE_CALLBACK: GUID =
    GUID::from_u128(0xAA7A_8931_80E4_4FEC_8F3B_553F_87B4_966E);

/// `IVisualTreeServiceCallback2` (`BAD9EB88-AE77-4397-B948-5FA2DB0A19EA`).
pub const IID_IVISUAL_TREE_SERVICE_CALLBACK2: GUID =
    GUID::from_u128(0xBAD9_EB88_AE77_4397_B948_5FA2_DB0A_19EA);

/// `IVisualTreeService` (`A593B11A-D17F-48BB-8F66-83910731C8A5`).
pub const IID_IVISUAL_TREE_SERVICE: GUID =
    GUID::from_u128(0xA593_B11A_D17F_48BB_8F66_8391_0731_C8A5);

/// `IVisualTreeService2` (`130F5136-EC43-4F61-89C7-9801A36D2E95`).
pub const IID_IVISUAL_TREE_SERVICE2: GUID =
    GUID::from_u128(0x130F_5136_EC43_4F61_89C7_9801_A36D_2E95);

/// Raw vtable mirroring `IVisualTreeService` + `IVisualTreeService2` from `xamlom.h`.
#[repr(C)]
pub struct IVisualTreeService2Vtbl {
    pub query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
    // IVisualTreeService (slots 3..=14)
    pub advise_visual_tree_change: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    pub unadvise_visual_tree_change: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    pub get_enums: unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> HRESULT,
    pub create_instance:
        unsafe extern "system" fn(*mut c_void, *mut u16, *mut u16, *mut InstanceHandle) -> HRESULT,
    pub get_property_values_chain: unsafe extern "system" fn(
        *mut c_void,
        InstanceHandle,
        *mut u32,
        *mut *mut c_void,
        *mut u32,
        *mut *mut c_void,
    ) -> HRESULT,
    pub set_property:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, InstanceHandle, u32) -> HRESULT,
    pub clear_property: unsafe extern "system" fn(*mut c_void, InstanceHandle, u32) -> HRESULT,
    pub get_collection_count:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, *mut u32) -> HRESULT,
    pub get_collection_elements: unsafe extern "system" fn(
        *mut c_void,
        InstanceHandle,
        u32,
        *mut u32,
        *mut *mut c_void,
    ) -> HRESULT,
    pub add_child:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, InstanceHandle, u32) -> HRESULT,
    pub remove_child: unsafe extern "system" fn(*mut c_void, InstanceHandle, u32) -> HRESULT,
    pub clear_children: unsafe extern "system" fn(*mut c_void, InstanceHandle) -> HRESULT,
    // IVisualTreeService2 (slots 15..=18)
    pub get_property_index:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, PCWSTR, *mut u32) -> HRESULT,
    pub get_property:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, u32, *mut InstanceHandle) -> HRESULT,
    pub replace_resource:
        unsafe extern "system" fn(*mut c_void, InstanceHandle, InstanceHandle) -> HRESULT,
    pub render_target_bitmap: unsafe extern "system" fn(
        *mut c_void,
        InstanceHandle,
        i32,
        u32,
        u32,
        *mut *mut c_void,
    ) -> HRESULT,
}

/// Safe RAII handle around a COM `IVisualTreeService2` pointer (`Release` on `Drop`).
pub struct VisualTreeService2 {
    raw: *mut c_void,
}

// SAFETY: `IVisualTreeService2` is designed by Microsoft XAML Diagnostics to be called across
// threads (internally marshals operations to the XAML UI dispatcher).
unsafe impl Send for VisualTreeService2 {}
// SAFETY: Methods only pass the immutable COM pointer to thread-safe XAML Diagnostics calls.
unsafe impl Sync for VisualTreeService2 {}

impl VisualTreeService2 {
    /// Queries `IVisualTreeService2` from an arbitrary `IUnknown` site provided by `Windows.UI.Xaml.dll`.
    #[must_use]
    pub fn from_unknown(site: &IUnknown) -> Option<Self> {
        let mut out: *mut c_void = std::ptr::null_mut();
        // SAFETY: `site` is a valid COM IUnknown; QueryInterface AddRefs `out` on success.
        let hr = unsafe { site.query(&IID_IVISUAL_TREE_SERVICE2, &raw mut out) };
        if hr.is_ok() && !out.is_null() {
            Some(Self { raw: out })
        } else {
            None
        }
    }

    fn vtbl(&self) -> &IVisualTreeService2Vtbl {
        // SAFETY: Valid COM object pointer starts with a pointer to its vtable.
        unsafe { &*(*(self.raw.cast::<*const IVisualTreeService2Vtbl>())) }
    }

    /// # Safety
    /// `callback` must be a valid COM `IVisualTreeServiceCallback` pointer.
    pub unsafe fn advise(&self, callback: *mut c_void) -> HRESULT {
        // SAFETY: Calls slot 3 (`AdviseVisualTreeChange`) on our valid `IVisualTreeService2`.
        unsafe { (self.vtbl().advise_visual_tree_change)(self.raw, callback) }
    }

    /// # Safety
    /// `callback` must match a previously advised `IVisualTreeServiceCallback` pointer.
    pub unsafe fn unadvise(&self, callback: *mut c_void) -> HRESULT {
        // SAFETY: Calls slot 4 (`UnadviseVisualTreeChange`) on our valid `IVisualTreeService2`.
        unsafe { (self.vtbl().unadvise_visual_tree_change)(self.raw, callback) }
    }

    pub fn create_instance(&self, type_name: &str, value: &str) -> Result<InstanceHandle, HRESULT> {
        let bstr_type = BSTR::from(type_name);
        let bstr_val = BSTR::from(value);
        let mut handle: InstanceHandle = 0;
        // SAFETY: Passes valid BSTR pointers (`into_raw` avoided — borrows via `as_ptr`).
        let hr = unsafe {
            (self.vtbl().create_instance)(
                self.raw,
                bstr_type.as_ptr().cast_mut(),
                bstr_val.as_ptr().cast_mut(),
                &raw mut handle,
            )
        };
        if hr.is_ok() { Ok(handle) } else { Err(hr) }
    }

    pub fn get_property_index(
        &self,
        object: InstanceHandle,
        property_name_wide: &[u16],
    ) -> Result<u32, HRESULT> {
        let mut index: u32 = 0;
        // SAFETY: `property_name_wide` is NUL-terminated UTF-16.
        let hr = unsafe {
            (self.vtbl().get_property_index)(
                self.raw,
                object,
                PCWSTR(property_name_wide.as_ptr()),
                &raw mut index,
            )
        };
        if hr.is_ok() { Ok(index) } else { Err(hr) }
    }

    pub fn set_property(
        &self,
        object: InstanceHandle,
        value: InstanceHandle,
        property_index: u32,
    ) -> HRESULT {
        // SAFETY: Invokes `IVisualTreeService::SetProperty` (slot 8).
        unsafe { (self.vtbl().set_property)(self.raw, object, value, property_index) }
    }

    pub fn clear_property(&self, object: InstanceHandle, property_index: u32) -> HRESULT {
        // SAFETY: Invokes `IVisualTreeService::ClearProperty` (slot 9).
        unsafe { (self.vtbl().clear_property)(self.raw, object, property_index) }
    }
}

impl Clone for VisualTreeService2 {
    fn clone(&self) -> Self {
        // SAFETY: Calls COM `IUnknown::AddRef` (slot 1) on our valid COM interface pointer.
        unsafe {
            (self.vtbl().add_ref)(self.raw);
        }
        Self { raw: self.raw }
    }
}

impl Drop for VisualTreeService2 {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: Balanced with the AddRef from QueryInterface/Clone.
            unsafe {
                (self.vtbl().release)(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xamlom_structs_match_x64_windows_sdk_abi_sizes() {
        assert_eq!(std::mem::size_of::<SourceInfo>(), 32);
        assert_eq!(std::mem::size_of::<ParentChildRelation>(), 24);
        assert_eq!(std::mem::size_of::<VisualElement>(), 64);
    }
}
