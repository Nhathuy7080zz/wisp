# `wisp`

> Ultra-lightweight Windows 10/11 desktop customization suite written in pure **Rust** (`windows-rs`).

`wisp` combines the best architectural ideas of [Lively Wallpaper](https://github.com/lively-community/lively), [TranslucentTB](https://github.com/translucenttb/translucenttb), and safe taskbar customizations inspired by [Windhawk](https://github.com/ramensoftware/windhawk) into a single, native, zero-bloat Rust workspace — **no Electron, no Chromium, no WebView2, no CPU software decoding, and no console window on release builds**.

---

## Key Capabilities

| Module (`crate`) | Responsibility | Core Win32 / COM Mechanism |
|---|---|---|
| **`wisp-daemon`** (`wisp.exe`) | Console-free (`windows_subsystem = "windows"`), `PerMonitorV2` DPI-aware single-instance tray daemon, hot-reload (`wisp.toml`), file logging (`%LOCALAPPDATA%\wisp\wisp.log`), shell lifecycle (`TaskbarCreated`, `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, `WM_POWERBROADCAST`, `WM_WTSSESSION_CHANGE`) | `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`, `Shell_NotifyIconW`, `notify` debounced watcher |
| **`wisp-wallpaper`** | **Video-only 100% GPU zero-copy** live wallpaper supporting multi-monitor setups and both **Windows 11 24H2+ Raised Desktop** (`Progman` + `WS_EX_NOREDIRECTIONBITMAP` + `SHELLDLL_DefView`) & classic `WorkerW` | `IMFSourceReader` + `IMFDXGIDeviceManager` (DXVA `NV12`, shader-readable) → one NV12→BGRA pixel-shader pass with bilinear scaling (`VideoProcessorBlt` fallback) into a monitor-sized opaque BGRA8 `DXGI_SWAP_EFFECT_FLIP_DISCARD` swap chain on the adapter that drives the monitor → `DirectComposition` (one `Commit` at start) + `CreateWaitableTimerExW(HIGH_RESOLUTION)` PTS pacing |
| **`wisp-taskbar` + `wisp-tap`** (`wisp_tap.dll`) | Event-driven taskbar appearance (`Clear`, `Blur`, `Acrylic`, `Opaque`, `Normal`) per monitor & window state (Desktop, Normal, Maximized, Start, Search, Task View, Battery Saver) with **0% idle CPU**, full **Windows 11 22H2/24H2+** XAML support, plus RoundedTB-style shapes (rounded corners, click-through margins, dock-style dynamic mode, fill on maximize) | Dedicated `SetWinEventHook` thread + `SetWindowCompositionAttribute` + `DWMWA_BORDER_COLOR` + `Windows.UI.Xaml.dll!InitializeXamlDiagnosticsEx` (`IVisualTreeService2` TAP clearing `BackgroundFill`/`BackgroundStroke` opacity with automatic restore on exit/crash) + `SetWindowRgn` round-rect regions sized from UI Automation button bounds |
| **`wisp-volume`** | Taskbar scroll-to-volume with zero mouse-movement latency, exact `PerMonitorV2` physical pixel hit-testing, and automatic gaming unhook | Dedicated OS `GetMessageW` thread + ultra-thin `WH_MOUSE_LL` (immediately skips `WM_MOUSEMOVE`, reads cached physical taskbar `RECT`s, zero COM/I/O in hook) → async bounded channel → Core Audio worker (`IMMDeviceEnumerator` + `IAudioEndpointVolume`); calls `UnhookWindowsHookEx` when paused |
| **`wisp-pause`** | Absolute auto-pause for Fullscreen Exclusive, Borderless Fullscreen, Lock Screen, Display Off, Battery Saver, and custom process rules | `SetWinEventHook` + `WTSRegisterSessionNotification` + `RegisterPowerSettingNotification(GUID_CONSOLE_DISPLAY_STATE)` + `SHQueryUserNotificationState` |
| **`wisp-tweaks`** | Strictly opt-in safe shell tweaks (disabled by default): smart auto-hide (`SHAppBarMessage`), hide taskbar across all monitors, optional alignment (`TaskbarAl`) & clock seconds (`ShowSecondsInSystemClock`) | Documented Win32/Shell/HKCU APIs only, crash-safe `%LOCALAPPDATA%\wisp\restore.toml` journal + `wisp --restore` |
| **`wisp-ui`** (`wisp-ui.exe`) | Console-free, `PerMonitorV2` DPI-aware on-demand separate-process native Win32 Settings UI | Pure Win32 controls (`windows-rs`), atomic `wisp.toml` save, frees **100% RAM** when closed |
| **`wisp-core`** | Shared `wisp.toml` config schema/validator, `TapControlBlock` IPC layout, color/geometry math, and RAII Win32/COM handle guards | `serde`, `toml`, `thiserror`, feature-gated `win32` RAII wrappers |

---

## Strict Architectural Guarantees

1. **Zero-Audio Wallpaper Policy (Never in Windows Volume Mixer):**
   `wisp-wallpaper` explicitly calls:
   ```rust
   reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
   reader.SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)?;
   ```
   Audio streams are never selected or decoded, and WASAPI is never opened for wallpaper playback.

2. **Ultra-Low-GPU Zero-Copy Hardware Video Decode & Exact PTS Pacing:**
   - `IMFSourceReader` decodes via DXVA into GPU `NV12` textures (`IMFDXGIBuffer::GetResource`, zero CPU readback).
   - The device is created on the DXGI adapter whose output drives the monitor (no cross-adapter copies on hybrid laptops).
   - Each new frame is converted once, by a pixel shader that samples the decoder's `NV12` planes directly, into a monitor-sized opaque `BGRA8` swap chain (`DXGI_ALPHA_MODE_IGNORE`, `FLIP_DISCARD`, `Present(0, 0)`). DWM then composes a plain opaque surface instead of converting and scaling a 4K `NV12` buffer itself every frame.
   - Presents happen only when a new frame is due, paced to the frame PTS by a sub-millisecond `CreateWaitableTimerExW(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)` timer.

3. **True Zero-Overhead Game Pause (`FPS = 0` & Unhooked Mouse):**
   When `wisp-pause` detects Fullscreen Exclusive, Borderless Fullscreen, Lock Screen, Display Off, or a configured game process:
   - `wisp-wallpaper` blocks on a Win32 Event (`WaitForSingleObject`) — zero `ReadSample`, zero GPU convert pass, zero `Present` (`FPS = 0`, 0% CPU/GPU).
   - `wisp-volume` executes `UnhookWindowsHookEx` on its owning hook thread so zero low-level mouse hook remains installed during gameplay.

4. **Windows 11 22H2/24H2+ XAML Taskbar Compatibility & Clean Restore:**
   - Keep `wisp_tap.dll` in the same directory as `wisp.exe`.
   - `wisp-taskbar` attaches `wisp_tap.dll` to `explorer.exe` using Microsoft's documented XAML Diagnostics API (`InitializeXamlDiagnosticsEx` + `IVisualTreeService2`) — zero fragile memory offsets.
   - `wisp.exe` injects a copy named after the DLL's content hash (`%LOCALAPPDATA%\wisp\tap\`), so an upgraded TAP is loaded even though explorer keeps older copies mapped until it restarts.
   - Every property write is queued to the taskbar's XAML thread through its `DispatcherQueue`; only `BackgroundFill`/`BackgroundStroke` below `Taskbar.TaskbarFrame` are touched (the thumbnail hover flyout keeps its background).
   - `wisp_tap.dll` monitors `wisp.exe`'s process handle (`OpenProcess(PROCESS_SYNCHRONIZE)`); whether `wisp.exe` exits cleanly or terminates unexpectedly, `wisp_tap.dll` immediately calls `ClearProperty` to restore `BackgroundFill`/`BackgroundStroke` and unadvise cleanly.

---

## Quick Start

### Prerequisites
- Windows 10 (1903+) or Windows 11 (including 22H2/23H2/24H2+ Build 26100/26300+)
- Rust toolchain (Edition 2024, MSVC target)

### Build & Run
```powershell
cargo build --release --workspace
Copy-Item wisp.example.toml wisp.toml
# Ensure wisp.exe, wisp-ui.exe, and wisp_tap.dll remain in the same directory:
Start-Process .\target\release\wisp.exe -ArgumentList "--config","wisp.toml"
```
Diagnostics are written automatically to **`%LOCALAPPDATA%\wisp\wisp.log`** (auto-rotated at 2 MB).

### CLI Options
```text
wisp.exe [--config <PATH>] [--check-config] [--smoke-test] [--soak-test] [--restore]
wisp-ui.exe [--config <PATH>] [--smoke-test]
```

---

## Measured Release Verification (Windows 11 Build 26300)

Verified with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo build --release --workspace`:

| Metric | Measured Result |
|---|---|
| PE Subsystem (`wisp.exe`, `wisp-ui.exe`) | **`WINDOWS_GUI` (`2`)** — zero console window on launch |
| Release artifacts | `wisp.exe`, `wisp-ui.exe`, `wisp_tap.dll` |
| Workspace unit tests | **63 / 63 passed** (0 warnings under `clippy::pedantic -D warnings`) |
| Idle CPU | **0.0%** |
| Running, 1080p60 HEVC wallpaper, desktop visible | `wisp.exe` CPU 0.2%, ~20 MB working set, GPU Video Decode ~12% + 3D ~5.5%; `dwm.exe` < 0.1% |
| Running, 4K48 H.264 wallpaper, desktop visible | `wisp.exe` GPU Video Decode ~37% (decoder cost of the file itself) + 3D ~5.5%; `dwm.exe` 3D < 3% |
| Paused (fullscreen / borderless game) | `wisp.exe` CPU 0.00%, no GPU engine above 0.05%, mouse hook removed |

## Known Limitations

- **Video decode cost follows the source file.** A 4K H.264 file keeps the GPU's video-decode engine around 37% busy on an Intel Arc iGPU; a 1080p source costs about a third of that. Use a 1080p (or 30 fps) video for the lowest load.
- **Dynamic (dock) taskbar islands with a DWM backdrop.** With the `Blur`, `Acrylic`, `Opaque` or a tinted `Clear` style, Windows paints the backdrop across the bounding box of the taskbar's region, so the gap between the app island and the tray island stays tinted. The islands are cut cleanly with the `Normal` style and an untinted `Clear` style.
| 25-cycle Pause ↔ Resume Soak (`--soak-test`) | **+0 Kernel Handles, +0 GDI Objects, +0 User Objects** |

---

## License

Licensed under the **GNU General Public License v3.0** — see [`LICENSE`](LICENSE).
