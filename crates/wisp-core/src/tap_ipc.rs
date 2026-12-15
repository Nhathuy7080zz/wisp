use std::sync::atomic::AtomicU32;

/// Shared COM CLSID for `wisp_tap.dll`'s XAML Diagnostics TAP object (`{7F4B2C91-5E8A-4D3F-B1C2-9A6E3F0D8142}`).
pub const TAP_CLSID_DATA1: u32 = 0x7F4B_2C91;
pub const TAP_CLSID_DATA2: u16 = 0x5E8A;
pub const TAP_CLSID_DATA3: u16 = 0x4D3F;
pub const TAP_CLSID_DATA4: [u8; 8] = [0xB1, 0xC2, 0x9A, 0x6E, 0x3F, 0x0D, 0x81, 0x42];

// The names carry `TAP_VERSION`, so a TAP of another version left in explorer never reads or
// follows this version's control block.
pub const TAP_SHM_NAME: &str = "Local\\WispTapControl_v5";
pub const TAP_SIGNAL_EVENT_NAME: &str = "Local\\WispTapSignal_v5";
pub const TAP_MAGIC: u32 = 0x5749_5350; // "WISP"
pub const TAP_VERSION: u32 = 5;

/// Name of the event a live `wisp_tap.dll` holds open inside `explorer_pid` for that explorer's
/// whole life. `InitializeXamlDiagnosticsEx` pins the TAP in explorer, and initializing XAML
/// diagnostics there a second time can crash explorer, so `wisp.exe` reuses a TAP that holds
/// this event instead of injecting again. An explorer that holds a TAP of another version gets the
/// new one only after it restarts.
#[must_use]
pub fn tap_alive_event_name(explorer_pid: u32) -> String {
    format!("Local\\WispTapAlive_v{TAP_VERSION}_{explorer_pid}")
}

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
    /// `generation` the TAP last applied on the taskbar's XAML thread.
    pub applied_generation: AtomicU32,
    /// Taskbar background elements the TAP currently keeps hidden.
    pub hidden_elements: AtomicU32,
    /// HRESULT of the TAP's last failed XAML call, 0 while none has failed.
    pub last_error: AtomicU32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alive_event_name_is_per_explorer_and_per_protocol_version() {
        assert_eq!(tap_alive_event_name(4242), "Local\\WispTapAlive_v5_4242");
        assert_ne!(tap_alive_event_name(1), tap_alive_event_name(2));
    }

    #[test]
    fn ipc_names_carry_the_protocol_version() {
        let suffix = format!("_v{TAP_VERSION}");
        assert!(TAP_SHM_NAME.ends_with(&suffix));
        assert!(TAP_SIGNAL_EVENT_NAME.ends_with(&suffix));
    }

    #[test]
    fn tap_control_block_has_stable_c_layout() {
        assert_eq!(std::mem::size_of::<TapControlBlock>(), 44);
        assert_eq!(std::mem::align_of::<TapControlBlock>(), 4);
    }
}
