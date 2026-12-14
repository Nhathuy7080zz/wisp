//! Low-overhead taskbar scroll-to-volume engine (`WH_MOUSE_LL` + Core Audio worker).
//!
//! Architecture invariants:
//! - `WH_MOUSE_LL` callback ONLY inspects `WM_MOUSEWHEEL`, exits immediately for `WM_MOUSEMOVE`.
//! - Taskbar bounding `RECT`s are cached and refreshed only on display/DPI/shell topology events.
//! - Zero COM calls inside the hook callback; deltas are dispatched asynchronously to a dedicated
//!   Core Audio worker thread (`IMMDeviceEnumerator` + `IAudioEndpointVolume`).
//! - Automatically calls `UnhookWindowsHookEx` when `wisp-pause` reports fullscreen/game pause.

pub mod audio;
pub mod error;
pub mod hook;
pub mod logic;

pub use error::VolumeError;
pub use hook::VolumeEngine;
pub use logic::{WHEEL_DELTA, WheelAccumulator, apply_volume_steps, is_point_over_any_rect};
