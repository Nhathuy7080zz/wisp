use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{
    ERROR_NOT_FOUND, FreeLibrary, HMODULE, HWND, INVALID_HANDLE_VALUE,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, OpenEventW, SYNCHRONIZATION_ACCESS_RIGHTS, SetEvent,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::{GUID, HRESULT, PCSTR, PCWSTR};
use wisp_core::tap_ipc::{
    TAP_CLSID_DATA1, TAP_CLSID_DATA2, TAP_CLSID_DATA3, TAP_CLSID_DATA4, TAP_MAGIC, TAP_SHM_NAME,
    TAP_SIGNAL_EVENT_NAME, TAP_VERSION, TapControlBlock, tap_alive_event_name,
};
use wisp_core::win32::{OwnedHandle, wide_null};

const CLSID_WISP_TASKBAR_TAP: GUID = GUID::from_values(
    TAP_CLSID_DATA1,
    TAP_CLSID_DATA2,
    TAP_CLSID_DATA3,
    TAP_CLSID_DATA4,
);

type InitializeXamlDiagnosticsExFn = unsafe extern "system" fn(
    endpoint_name: PCWSTR,
    pid: u32,
    dll_xaml_diagnostics: PCWSTR,
    tap_dll_name: PCWSTR,
    tap_clsid: GUID,
    initialization_data: PCWSTR,
) -> HRESULT;

struct OwnedHmodule(HMODULE);
impl Drop for OwnedHmodule {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Releases module loaded by LoadLibraryExW.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
}

/// Manages shared-memory IPC and `Windows.UI.Xaml.dll!InitializeXamlDiagnosticsEx` injection
/// of `wisp_tap.dll` into `explorer.exe` for native Windows 11 22H2/24H2+ XAML taskbar styling.
pub struct TapHost {
    _mapping: OwnedHandle,
    signal_event: OwnedHandle,
    view: *mut TapControlBlock,
    attached_explorer_pid: Option<u32>,
    last_flags: Option<(bool, bool)>,
}

impl TapHost {
    /// Creates the shared-memory control block and signal event for `wisp_tap.dll`.
    #[must_use]
    pub fn create() -> Option<Self> {
        let shm_name = wide_null(TAP_SHM_NAME);
        let size = std::mem::size_of::<TapControlBlock>() as u32;
        // SAFETY: Creates a pagefile-backed named shared-memory section in the current user session.
        let raw_map = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size,
                PCWSTR(shm_name.as_ptr()),
            )
        }
        .ok()?;
        let mapping = OwnedHandle::new(raw_map)?;

        // SAFETY: Maps `sizeof(TapControlBlock)` bytes read/write.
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

        let event_name = wide_null(TAP_SIGNAL_EVENT_NAME);
        // SAFETY: Creates an auto-reset named event signaled whenever taskbar flags change.
        let raw_evt =
            unsafe { CreateEventW(None, false, false, PCWSTR(event_name.as_ptr())) }.ok()?;
        let Some(signal_event) = OwnedHandle::new(raw_evt) else {
            // SAFETY: Unmaps view before returning None.
            let _ = unsafe { UnmapViewOfFile(addr) };
            return None;
        };

        let view = addr.Value.cast::<TapControlBlock>();
        // SAFETY: GetCurrentProcessId is safe; initializes our newly mapped `TapControlBlock`.
        let pid = unsafe { GetCurrentProcessId() };
        // SAFETY: `view` is a valid, mapped, properly aligned `TapControlBlock` owned by this host.
        unsafe {
            (*view).magic = TAP_MAGIC;
            (*view).version = TAP_VERSION;
            (*view).daemon_pid.store(pid, Ordering::Release);
            (*view).hide_background_fill.store(0, Ordering::Release);
            (*view).hide_background_stroke.store(0, Ordering::Release);
            (*view).generation.store(0, Ordering::Release);
            (*view).active_elements.store(0, Ordering::Release);
            (*view).shutdown_requested.store(0, Ordering::Release);
            (*view).applied_generation.store(0, Ordering::Release);
            (*view).hidden_elements.store(0, Ordering::Release);
            (*view).last_error.store(0, Ordering::Release);
        }

        Some(Self {
            _mapping: mapping,
            signal_event,
            view,
            attached_explorer_pid: None,
            last_flags: None,
        })
    }

    /// Ensures `wisp_tap.dll` is attached to the `explorer.exe` process owning `taskbar_hwnd`.
    pub fn ensure_attached(&mut self, taskbar_hwnd: HWND) {
        if taskbar_hwnd.0.is_null() {
            return;
        }
        let mut explorer_pid: u32 = 0;
        // SAFETY: Queries the process ID owning `Shell_TrayWnd`.
        unsafe { GetWindowThreadProcessId(taskbar_hwnd, Some(&raw mut explorer_pid)) };
        if explorer_pid == 0 || self.attached_explorer_pid == Some(explorer_pid) {
            return;
        }

        // A TAP left by an earlier wisp run is still loaded in this explorer and follows the
        // shared control block. Initializing XAML diagnostics in that explorer again can crash
        // it, so reuse the TAP instead.
        if tap_is_alive(explorer_pid) {
            self.attached_explorer_pid = Some(explorer_pid);
            info!(
                explorer_pid,
                "reusing wisp_tap.dll already loaded in explorer"
            );
            self.signal();
            return;
        }

        // A TAP of another wisp version is pinned in this explorer (for example right after an
        // upgrade). Loading a second one would initialize XAML diagnostics there again, so leave
        // the XAML background alone until explorer restarts.
        if explorer_has_wisp_tap(explorer_pid) {
            self.attached_explorer_pid = Some(explorer_pid);
            warn!(
                explorer_pid,
                "explorer holds wisp_tap.dll from another wisp version; taskbar background \
                 effects return after explorer restarts (sign out and back in)"
            );
            return;
        }

        let Some(dll_path) = resolve_tap_dll_path() else {
            debug!("wisp_tap.dll not found alongside executable; running in Win32 WCA-only mode");
            return;
        };

        // Ensure shutdown flag is cleared before attaching to a (re)started explorer.exe.
        // SAFETY: `self.view` is valid for the lifetime of `self`.
        unsafe {
            (*self.view).shutdown_requested.store(0, Ordering::Release);
        }

        match invoke_xaml_diagnostics(explorer_pid, &dll_path) {
            Ok(endpoint) => {
                self.attached_explorer_pid = Some(explorer_pid);
                info!(
                    explorer_pid,
                    endpoint,
                    dll = %dll_path.display(),
                    "attached wisp_tap.dll to Windows 11 XAML taskbar via InitializeXamlDiagnosticsEx"
                );
                // Re-signal current desired visibility so newly attached TAP applies immediately.
                self.signal();
            }
            Err(reason) => {
                debug!(
                    explorer_pid,
                    reason,
                    "InitializeXamlDiagnosticsEx did not attach (normal on Win10 or sandboxed session); falling back to WCA"
                );
            }
        }
    }

    /// Updates desired XAML `BackgroundFill` and `BackgroundStroke` suppression and signals `wisp_tap.dll`.
    pub fn set_xaml_suppression(&mut self, hide_fill: bool, hide_stroke: bool) {
        let next = (hide_fill, hide_stroke);
        if self.last_flags == Some(next) {
            return;
        }
        // SAFETY: `self.view` is valid and uses atomic stores synchronized with `signal_event`.
        unsafe {
            (*self.view)
                .hide_background_fill
                .store(u32::from(hide_fill), Ordering::Release);
            (*self.view)
                .hide_background_stroke
                .store(u32::from(hide_stroke), Ordering::Release);
            (*self.view).generation.fetch_add(1, Ordering::AcqRel);
        }
        self.last_flags = Some(next);
        self.signal();
    }

    /// Makes the next `set_xaml_suppression` resend its flags after `TaskbarCreated` and similar
    /// shell changes. The attached explorer PID is kept: a restarted explorer has a new PID that
    /// `ensure_attached` picks up, and injecting twice into the same explorer can crash it.
    pub fn forget_sent_flags(&mut self) {
        self.last_flags = None;
    }

    fn signal(&self) {
        // SAFETY: Signals our valid named Win32 event handle.
        let _ = unsafe { SetEvent(self.signal_event.raw()) };
    }
}

impl Drop for TapHost {
    fn drop(&mut self) {
        if !self.view.is_null() {
            // SAFETY: Instructs `wisp_tap.dll` to ClearProperty on BackgroundFill/Stroke and unadvise.
            unsafe {
                (*self.view)
                    .hide_background_fill
                    .store(0, Ordering::Release);
                (*self.view)
                    .hide_background_stroke
                    .store(0, Ordering::Release);
                (*self.view).shutdown_requested.store(1, Ordering::Release);
            }
            self.signal();
            if self.attached_explorer_pid.is_some() {
                // Give explorer's XAML thread a brief moment to run ClearProperty before unmapping SHM.
                std::thread::sleep(Duration::from_millis(40));
            }
            // SAFETY: Unmaps the shared-memory view created in `TapHost::create`.
            let _ = unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.view.cast(),
                })
            };
            self.view = std::ptr::null_mut();
        }
    }
}

/// Whether a `wisp_tap.dll` of this protocol version is loaded and serving `explorer_pid`.
fn tap_is_alive(explorer_pid: u32) -> bool {
    let name = wide_null(&tap_alive_event_name(explorer_pid));
    // SAFETY: Only probes for the named event the TAP holds; the handle is closed on drop.
    unsafe {
        OpenEventW(
            SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), // SYNCHRONIZE
            false,
            PCWSTR(name.as_ptr()),
        )
    }
    .ok()
    .and_then(OwnedHandle::new)
    .is_some()
}

/// Whether any `wisp_tap*.dll` is loaded in `explorer_pid`.
fn explorer_has_wisp_tap(explorer_pid: u32) -> bool {
    // A module snapshot can fail transiently (ERROR_BAD_LENGTH) while explorer loads modules.
    let snapshot = (0..3).find_map(|_| {
        // SAFETY: Snapshots the module list of explorer, which runs as the same user; the handle
        // is closed on drop.
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, explorer_pid) }
            .ok()
            .and_then(OwnedHandle::new)
    });
    let Some(snapshot) = snapshot else {
        return false;
    };
    let mut entry = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `snapshot` is a live module snapshot and `entry.dwSize` is initialized.
    let mut found = unsafe { Module32FirstW(snapshot.raw(), &raw mut entry) }.is_ok();
    while found {
        let len = entry
            .szModule
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szModule.len());
        if String::from_utf16_lossy(&entry.szModule[..len])
            .to_ascii_lowercase()
            .starts_with("wisp_tap")
        {
            return true;
        }
        // SAFETY: Same snapshot and entry as above.
        found = unsafe { Module32NextW(snapshot.raw(), &raw mut entry) }.is_ok();
    }
    false
}

fn resolve_tap_dll_path() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let candidate = exe_dir.join("wisp_tap.dll");
    if !candidate.exists() {
        return None;
    }
    Some(stage_versioned_copy(&candidate).unwrap_or(candidate))
}

/// `explorer.exe` keeps an injected DLL loaded for its whole lifetime and the loader reuses a
/// module that is already loaded from the same path, so an upgraded `wisp_tap.dll` at the old
/// path would silently keep running the old code until explorer restarts. Injecting a copy whose
/// name carries a hash of its contents makes every new build load as a new module.
fn stage_versioned_copy(source: &std::path::Path) -> Option<PathBuf> {
    let bytes = std::fs::read(source).ok()?;
    // FNV-1a 64: stable across runs, enough to tell builds apart.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let dir = wisp_core::config::WispConfig::state_dir().join("tap");
    let target = dir.join(format!("wisp_tap-{hash:016x}.dll"));
    if !target.exists() {
        std::fs::create_dir_all(&dir).ok()?;
        // Older copies still loaded in explorer fail to delete; they go on a later run.
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let partial = target.with_extension("tmp");
        std::fs::write(&partial, &bytes).ok()?;
        std::fs::rename(&partial, &target).ok()?;
    }
    Some(target)
}

fn invoke_xaml_diagnostics(
    explorer_pid: u32,
    dll_path: &std::path::Path,
) -> Result<String, String> {
    let wux_name = wide_null("Windows.UI.Xaml.dll");
    // SAFETY: Loads Windows.UI.Xaml.dll strictly from System32 to prevent DLL search-order hijacking.
    let raw_mod = unsafe {
        LoadLibraryExW(
            PCWSTR(wux_name.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .map_err(|e| format!("LoadLibraryExW(Windows.UI.Xaml.dll) failed: {e}"))?;
    let module = OwnedHmodule(raw_mod);

    // SAFETY: Resolves documented `InitializeXamlDiagnosticsEx` export from `Windows.UI.Xaml.dll`.
    let proc = unsafe {
        GetProcAddress(
            module.0,
            PCSTR(c"InitializeXamlDiagnosticsEx".as_ptr().cast()),
        )
    }
    .ok_or_else(|| "InitializeXamlDiagnosticsEx export not found".to_string())?;

    // SAFETY: Export matches Microsoft SDK `xamlom.h::InitializeXamlDiagnosticsEx` ABI signature.
    let ixde: InitializeXamlDiagnosticsExFn = unsafe { std::mem::transmute(proc) };

    let empty = wide_null("");
    let dll_wide = wide_null(&dll_path.to_string_lossy());
    let hr_not_found = ERROR_NOT_FOUND.to_hresult();

    let mut last_hr = hr_not_found;
    for i in 1..=100 {
        let ep_name = format!("VisualDiagConnection{i}");
        let ep_wide = wide_null(&ep_name);
        // SAFETY: Calls Microsoft's documented XAML Diagnostics attachment API.
        let hr = unsafe {
            ixde(
                PCWSTR(ep_wide.as_ptr()),
                explorer_pid,
                PCWSTR(empty.as_ptr()),
                PCWSTR(dll_wide.as_ptr()),
                CLSID_WISP_TASKBAR_TAP,
                PCWSTR(empty.as_ptr()),
            )
        };
        if hr.is_ok() {
            return Ok(ep_name);
        }
        last_hr = hr;
        if hr != hr_not_found {
            warn!(
                endpoint = %ep_name,
                hr = format!("0x{:08X}", hr.0 as u32),
                "InitializeXamlDiagnosticsEx returned non-NOT_FOUND HRESULT"
            );
            break;
        }
    }

    Err(format!(
        "InitializeXamlDiagnosticsEx failed (last HRESULT=0x{:08X})",
        last_hr.0 as u32
    ))
}
