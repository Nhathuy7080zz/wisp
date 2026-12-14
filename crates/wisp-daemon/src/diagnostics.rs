use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources, GetProcessHandleCount,
};

/// Snapshot of OS handle and GUI resource counts for the current process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceSnapshot {
    pub kernel_handles: u32,
    pub gdi_objects: u32,
    pub user_objects: u32,
}

impl ResourceSnapshot {
    #[must_use]
    pub fn capture() -> Self {
        // SAFETY: GetCurrentProcess returns the pseudo-handle for this process.
        let proc = unsafe { GetCurrentProcess() };
        let mut kernel_handles: u32 = 0;
        // SAFETY: Writes process handle count into `kernel_handles`.
        let _ = unsafe { GetProcessHandleCount(proc, &raw mut kernel_handles) };
        // SAFETY: Queries GDI & User object counts for this process.
        let gdi_objects = unsafe { GetGuiResources(proc, GR_GDIOBJECTS) };
        let user_objects = unsafe { GetGuiResources(proc, GR_USEROBJECTS) };
        Self {
            kernel_handles,
            gdi_objects,
            user_objects,
        }
    }
}
