use std::sync::atomic::AtomicU32;

/// Shared COM CLSID for `wisp_tap.dll`'s XAML Diagnostics TAP object (`{7F4B2C91-5E8A-4D3F-B1C2-9A6E3F0D8142}`).
pub const TAP_CLSID_DATA1: u32 = 0x7F4B_2C91;
pub const TAP_CLSID_DATA2: u16 = 0x5E8A;
pub const TAP_CLSID_DATA3: u16 = 0x4D3F;
pub const TAP_CLSID_DATA4: [u8; 8] = [0xB1, 0xC2, 0x9A, 0x6E, 0x3F, 0x0D, 0x81, 0x42];

pub const TAP_SHM_NAME: &str = "Local\\WispTapControl_v1";
pub const TAP_SIGNAL_EVENT_NAME: &str = "Local\\WispTapSignal_v1";
pub const TAP_MAGIC: u32 = 0x5749_5350; // "WISP"
pub const TAP_VERSION: u32 = 1;

/// Lock-free shared-memory control block synchronized between `wisp.exe` and `wisp_tap.dll`
/// (loaded inside `explorer.exe` via Microsoft's `InitializeXamlDiagnosticsEx` API).
#[repr(C)]
pub struct TapControlBlock {
    pub magic: u32,
    pub version: u32,
    pub daemon_pid: AtomicU32,
    pub hide_background_fill: AtomicU32,
    pub hide_background_stroke: AtomicU32,
    pub generation: AtomicU32,
    pub active_elements: AtomicU32,
    pub shutdown_requested: AtomicU32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_control_block_has_stable_c_layout() {
        assert_eq!(std::mem::size_of::<TapControlBlock>(), 32);
        assert_eq!(std::mem::align_of::<TapControlBlock>(), 4);
    }
}
