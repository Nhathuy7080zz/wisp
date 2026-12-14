# `wisp`

> Ultra-lightweight Windows 10/11 desktop customization suite written in pure **Rust** (`windows-rs`).

`wisp` combines the best architectural ideas of [Lively Wallpaper](https://github.com/lively-community/lively), [TranslucentTB](https://github.com/translucenttb/translucenttb), and safe taskbar customizations inspired by [Windhawk](https://github.com/ramensoftware/windhawk) into a single, native, zero-bloat Rust workspace — **no Electron, no Chromium, no WebView2, no CPU software decoding, and no `explorer.exe` DLL injection**.

---

## Key Capabilities

| Module (`crate`) | Responsibility | Core Win32 / COM Mechanism |
|---|---|---|
| **`wisp-daemon`** (`wisp.exe`) | Single-instance tray daemon, hot-reload (`wisp.toml`), shell lifecycle (`TaskbarCreated`, `WM_DISPLAYCHANGE`, `WM_POWERBROADCAST`, `WM_WTSSESSION_CHANGE`) | `Shell_NotifyIconW`, `notify` parent-dir debounced watcher |
| **`wisp-wallpaper`** | **Video-only 100% GPU zero-copy** live wallpaper supporting multi-monitor setups and both **Windows 11 24H2+ Raised Desktop** (`Progman` + `WS_EX_NOREDIRECTIONBITMAP` + `SHELLDLL_DefView`) & classic `WorkerW` | `IMFSourceReader` + `IMFDXGIDeviceManager` (`NV12`) → `ID3D11VideoContext::VideoProcessorBlt` → `IDXGISwapChain1` (`CreateSwapChainForComposition`) → `DirectComposition` |
| **`wisp-taskbar`** | Event-driven taskbar appearance (`Clear`, `Blur`, `Acrylic`, `Opaque`, `Normal`) per monitor & window state (Desktop, Normal, Maximized, Start, Search, Task View, Battery Saver) with **0% idle CPU** | Dedicated `SetWinEventHook` thread + `SetWindowCompositionAttribute` + `DWMWA_BORDER_COLOR` |
| **`wisp-volume`** | Taskbar scroll-to-volume with zero mouse-movement latency and automatic gaming unhook | Ultra-thin `WH_MOUSE_LL` (immediately skips `WM_MOUSEMOVE`, reads cached taskbar `RECT`s, zero COM in hook) → async bounded channel → Core Audio worker (`IMMDeviceEnumerator` + `IAudioEndpointVolume`); calls `UnhookWindowsHookEx` when paused |
| **`wisp-pause`** | Absolute auto-pause for Fullscreen Exclusive, Borderless Fullscreen, Lock Screen, Display Off, Battery Saver, and custom process rules | `SetWinEventHook` + `WTSRegisterSessionNotification` + `RegisterPowerSettingNotification(GUID_CONSOLE_DISPLAY_STATE)` + `SHQueryUserNotificationState` |
| **`wisp-tweaks`** | Strictly opt-in safe shell tweaks (disabled by default): smart auto-hide (`SHAppBarMessage`), hide taskbar across all monitors, optional alignment (`TaskbarAl`) & clock seconds (`ShowSecondsInSystemClock`) | Documented Win32/Shell/HKCU APIs only, crash-safe `%LOCALAPPDATA%\wisp\restore.toml` journal + `wisp --restore` |
| **`wisp-ui`** (`wisp-ui.exe`) | On-demand separate-process native Win32 Settings UI | Pure Win32 controls (`windows-rs`), atomic `wisp.toml` save, frees **100% RAM** when closed |
| **`wisp-core`** | Shared `wisp.toml` config schema/validator, color/geometry math, and RAII Win32/COM handle guards | `serde`, `toml`, `thiserror`, feature-gated `win32` RAII wrappers |

---

## Strict Architectural Guarantees

1. **Zero-Audio Wallpaper Policy (Never in Windows Volume Mixer):**
   `wisp-wallpaper` explicitly calls:
   ```rust
   reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
   reader.SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)?;
   ```
   Audio streams are never selected or decoded, and WASAPI is never opened for wallpaper playback — not a "decode-and-mute" workaround.

2. **Zero-Copy Hardware Video Decode:**
   `IMFSourceReader` is bound to `IMFDXGIDeviceManager` with `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 1` and `MF_SOURCE_READER_DISABLE_DXVA = 0`. Decoded `NV12` GPU textures are extracted directly via `IMFDXGIBuffer::GetResource` (never calling `IMFMediaBuffer::Lock`), converted/scaled on GPU via `ID3D11VideoContext::VideoProcessorBlt`, and presented to a `DirectComposition` swap chain.

3. **True Zero-Overhead Game Pause (`FPS = 0` & Unhooked Mouse):**
   When `wisp-pause` detects Fullscreen Exclusive, Borderless Fullscreen, Lock Screen, Display Off, or a configured game process:
   - `wisp-wallpaper` blocks on a `Condvar` — zero `ReadSample`, zero GPU `VideoProcessorBlt`, zero `Present` (`FPS = 0`).
   - `wisp-volume` executes `UnhookWindowsHookEx` on its owning hook thread so zero low-level mouse hook remains installed during gameplay.

4. **Safe Out-of-Process Design (`explorer.exe` Crash Safety):**
   `wisp` never injects DLLs or patches `explorer.exe` memory offsets. Note that on Windows 11 24H2+ XAML taskbars, out-of-process `SetWindowCompositionAttribute` can be partially overlaid by `explorer.exe`'s XAML `BackgroundFill` during shell repaints; `wisp-taskbar` re-applies reactively via `SetWinEventHook` while guaranteeing zero risk of crashing `explorer.exe`, and cleanly restores stock appearance on exit or `TaskbarCreated`.

---

## Quick Start

### Prerequisites
- Windows 10 (1903+) or Windows 11 (including 24H2+ Build 26100/26300+)
- Rust toolchain (Edition 2024, MSVC target)

### Build & Run
```powershell
cargo build --release --workspace
Copy-Item wisp.example.toml wisp.toml
.\target\release\wisp.exe --config wisp.toml
```

### CLI Options
```text
wisp.exe [--config <PATH>] [--check-config] [--smoke-test] [--soak-test] [--restore]
wisp-ui.exe [--config <PATH>] [--smoke-test]
```
- `--check-config`: Validate `wisp.toml` and exit.
- `--smoke-test`: Initialize all engines and shut down cleanly.
- `--soak-test`: Execute 25 Pause ↔ Resume cycles and assert zero Kernel/GDI/User handle leaks.
- `--restore`: Restore any persisted shell tweaks from `%LOCALAPPDATA%\wisp\restore.toml` after an unexpected termination.

---

## Configuration (`wisp.toml`)

See [`wisp.example.toml`](wisp.example.toml) for a fully documented configuration template. `wisp.exe` watches the parent directory of `wisp.toml` with a 150 ms debounce, so both in-place edits and atomic saves from `wisp-ui.exe` hot-reload automatically.

---

## Measured Release Verification (Windows 11 Build 26300)

Verified with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo build --release --workspace`:

| Metric | Measured Result |
|---|---|
| `wisp.exe` release binary size | **1,554.5 KB** (~1.52 MB) |
| `wisp-ui.exe` release binary size | **535.0 KB** (~0.52 MB, 0 MB RAM when closed) |
| Workspace unit tests | **42 / 42 passed** (0 warnings under `clippy::pedantic -D warnings`) |
| Idle Working Set / Private Bytes | **14.47 MB** Working Set / **2.67 MB** Private Bytes |
| Idle CPU (3 s observation window) | **0.0%** |
| 25-cycle Pause ↔ Resume Soak (`--soak-test`) | Kernel Handles `247 → 247 (+0)`, GDI `7 → 7 (+0)`, User `28 → 28 (+0)` |

---

## License

Licensed under the **GNU General Public License v3.0** — see [`LICENSE`](LICENSE).
