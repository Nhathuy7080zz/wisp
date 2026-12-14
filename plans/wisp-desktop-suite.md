# Blueprint: `wisp` — Ultra-Lightweight Rust Windows Desktop Customization Suite

> **Objective:** Build `wisp`, a pure-Rust (`windows-rs`) Windows 10/11 desktop customization suite combining hardware video-only live wallpapers (`lively`-inspired), event-driven taskbar appearance (`translucenttb`-inspired), zero-latency taskbar scroll-to-volume, absolute game/fullscreen/lock-screen pausing, opt-in safe shell tweaks (`windhawk`-inspired without DLL injection), and an on-demand separate-process Settings UI — verified with TDD, Clippy, release benchmarks, and pushed phase-by-phase to `https://github.com/Nhathuy7080zz/wisp.git`.

---

## 0. Preflight & Research Summary (`/search-first`)

### Environment Verified
- **OS:** Windows 11 Build `26300` (24H2+ Raised Desktop Compositor with `WS_EX_NOREDIRECTIONBITMAP` on `Progman`).
- **Toolchain:** `rustc 1.100.1`, `cargo 1.100.1`, `clippy 0.1.100`, `rustfmt 1.11.0`, `git 2.56.1` (MSVC target).
- **GitHub CLI (`gh`):** Not installed → Blueprint executes in **Direct Git Mode** (commits on `main`, verified locally, pushed to `origin/main` after each phase gate).
- **Remote Repository:** `https://github.com/Nhathuy7080zz/wisp.git` (existing initial commit `987e55e` containing GPL-3.0 `LICENSE` on `main`).

### Reference Architecture Decisions (`/search-first`)
| Domain | Reference Repo | Decision | Technical Mechanism |
|---|---|---|---|
| Desktop Layering | `lively-community/lively` | **Build Custom** (informed by Lively v2.2+ 24H2 fix) | Detect `Progman` (`WS_EX_NOREDIRECTIONBITMAP`). On Win11 24H2+ Raised Desktop: send `0x052C`, parent `WS_EX_LAYERED \| WS_EX_NOREDIRECTIONBITMAP` host window to `Progman`, `SetWindowPos` right below `SHELLDLL_DefView`. On Win10/Win11 <=23H2: parent to sibling `WorkerW` behind `SHELLDLL_DefView`. Auto-recover on `TaskbarCreated` & `WM_DISPLAYCHANGE`. |
| Video Decode & Render | Media Foundation + D3D11 + DirectComposition | **Build Custom** on `windows` crate | `IMFSourceReader` + `IMFDXGIDeviceManager` (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`, `MF_SOURCE_READER_D3D_MANAGER`), `NV12` GPU texture via `IMFDXGIBuffer` → `ID3D11VideoContext::VideoProcessorBlt` → `IDXGISwapChain1` (`CreateSwapChainForComposition`) → `IDCompositionVisual`. **Strict Audio Ban:** `SetStreamSelection(ALL_STREAMS, false)` then `SetStreamSelection(FIRST_VIDEO_STREAM, true)`. Zero WASAPI/Audio init. |
| Taskbar Appearance | `translucenttb/translucenttb` | **Build Custom** on `windows` crate | Event-driven `SetWinEventHook` + `TaskbarCreated` + `WM_POWERBROADCAST`. Dynamically resolve `SetWindowCompositionAttribute` from `user32.dll` (`ACCENT_POLICY`: Disabled/Gradient/TransparentGradient/BlurBehind/AcrylicBlurBehind) per monitor & window state. |
| Scroll-to-Volume | Windows Core Audio + `WH_MOUSE_LL` | **Build Custom** on `windows` crate | `WH_MOUSE_LL` checks `wParam == WM_MOUSEWHEEL` first, ignores `WM_MOUSEMOVE` immediately, checks cached taskbar `RECT`s (`try_read`), dispatches delta via bounded `crossbeam_channel::try_send` to Core Audio worker (`IMMDeviceEnumerator` + `IAudioEndpointVolume`). Unhooked completely (`UnhookWindowsHookEx`) when `wisp-pause` reports game/fullscreen. |
| Safe Shell Tweaks | `ramensoftware/windhawk` (safe subset) | **Build Custom** (opt-in, zero DLL injection) | Documented APIs only: `SHAppBarMessage(ABM_SETSTATE)` smart auto-hide, clean `ShowWindow` taskbar toggle, and opt-in HKCU `Explorer\Advanced` (`TaskbarAl`, `ShowSecondsInSystemClock`) with guaranteed snapshot-and-restore on disable/exit. |
| Settings UI | On-demand process | **Build Custom** (native Win32 via `windows`) | Separate `wisp-ui.exe` binary using pure Win32 controls (zero WebView/Chromium/Electron), reads/writes `wisp.toml`, exits to 0 MB RAM. |

### Pinned Crate Stack (`Cargo.toml` workspace dependencies)
- `windows = "0.101"` (strictly scoped Win32/COM feature flags per crate)
- `windows-core = "0.101"`
- `serde = { version = "1.0", features = ["derive"] }`
- `toml = "1.2"`
- `thiserror = "2.0"` (library crates)
- `anyhow = "1.0"` (binary crates)
- `tracing = "0.1"` + `tracing-subscriber = { version = "0.3", features = ["env-filter", "fmt"] }`
- `notify = "9.0"` (hot-reload watcher for `wisp.toml`)
- `crossbeam-channel = "0.5"` (lock-free/bounded channels for `wisp-volume`, pause events, daemon commands)

---

## 1. Workspace Layout & Dependency Graph

```text
wisp/
├── Cargo.toml                  # Cargo workspace manifest
├── .gitignore                  # Rust, logs, heavy test videos
├── wisp.example.toml           # Documented default configuration
├── plans/
│   └── wisp-desktop-suite.md   # This Blueprint
├── crates/
│   ├── wisp-core/              # Shared config (wisp.toml), pure geometry, RAII Win32/COM guards
│   ├── wisp-pause/             # Phase 2: Game/Fullscreen/Borderless/LockScreen pause engine
│   ├── wisp-taskbar/           # Phase 3: Event-driven TranslucentTB appearance engine
│   ├── wisp-volume/            # Phase 3: WH_MOUSE_LL + cached RECT + Core Audio worker
│   ├── wisp-wallpaper/         # Phase 4: Win10/11 24H2+ host + MF D3D11 zero-copy video-only
│   ├── wisp-tweaks/            # Phase 5: Opt-in safe shell tweaks with full restore
│   ├── wisp-daemon/            # Phase 1+: Main `wisp.exe` entry point, tray, hot-reload, orchestrator
│   └── wisp-ui/                # Phase 6: Standalone `wisp-ui.exe` native Win32 Settings editor
```

### Phase Dependency DAG
```mermaid
flowchart TD
    P1["Phase 1: Workspace + wisp-core + wisp-daemon (Tray, Config, Lifecycle)"]
    P2["Phase 2: wisp-pause (State Machine + WinEvent/WTS/QUNS)"]
    P3A["Phase 3a: wisp-taskbar (Event-Driven Appearance)"]
    P3B["Phase 3b: wisp-volume (WH_MOUSE_LL + Core Audio)"]
    P4["Phase 4: wisp-wallpaper (Win10/11 24H2+ MF D3D11 DComp Video-Only)"]
    P5["Phase 5: wisp-tweaks (Opt-In Safe Tweaks + Leak/Perf Audit)"]
    P6["Phase 6: wisp-ui (Separate Process Settings) + README + Benchmarks"]

    P1 --> P2
    P2 --> P3A
    P2 --> P3B
    P2 --> P4
    P3A --> P5
    P3B --> P5
    P4 --> P5
    P5 --> P6
```

*Parallelism note:* `wisp-taskbar`, `wisp-volume`, and `wisp-wallpaper` are decoupled sibling crates depending only on `wisp-core` and `wisp-pause` events. `wisp-core` gates Win32 RAII helpers behind a `win32` feature flag so pure config/geometry tests and `wisp-ui` remain minimal.

---

## 1.5 Adversarial Review Resolutions (Applied Before Phase 1)
1. **Dedicated Hook Message-Pump Threads (`wisp-volume`, `wisp-pause`, `wisp-taskbar`):** `WH_MOUSE_LL` and `SetWinEventHook` each run on dedicated `GetMessageW` threads isolated from tray popup menus and blocking queries. Suspending/resuming `WH_MOUSE_LL` dispatches `PostThreadMessageW` to the owning hook thread to call `UnhookWindowsHookEx`/`SetWindowsHookExW` on the exact thread that installed it, paired with an `AtomicBool` fast-path skip.
2. **Win11 24H2+ `Progman` Host & DirectComposition Ordering (`wisp-wallpaper`):** Locate `Progman`/`SHELLDLL_DefView`/`WorkerW` first; create the host window directly as `WS_CHILD | WS_VISIBLE` with `WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT` (no `WS_EX_LAYERED` on DComp swapchain host); bind `IDCompositionDevice::CreateTargetForHwnd(hwnd, true)` strictly *after* parenting; re-assert Z-order beneath `SHELLDLL_DefView` on `EVENT_OBJECT_REORDER` / `TaskbarCreated`.
3. **Media Foundation Zero-Copy Loop & Surface Hygiene (`wisp-wallpaper`):** Explicitly set `MF_SOURCE_READER_DISABLE_DXVA = 0`; call `Flush(FIRST_VIDEO_STREAM)` alongside `SetCurrentPosition(0)` on loop; handle `NULL` samples (`ENDOFSTREAM`/`STREAMTICK`) and `MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED`; bracket GPU processor calls with `IMFDXGIDeviceManager::LockDevice`/`UnlockDevice`; drop `ID3D11VideoProcessorInputView` and `IMFSample` immediately after `VideoProcessorBlt` + `Present` so DXVA decoder pool surfaces are never starved.
4. **Win11 24H2 Out-of-Process Taskbar Discipline (`wisp-taskbar`):** Stay 100% out-of-process (zero `explorer.exe` injection). Apply `SetWindowCompositionAttribute` (with full `AccentFlags`), `DwmSetWindowAttribute(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE)`, handle async `Shell_SecondaryTrayWnd` creation via `EVENT_OBJECT_CREATE`, and restore with `DWMWA_COLOR_DEFAULT` + `ACCENT_DISABLED` + `WM_THEMECHANGED`/`WM_DWMCOMPOSITIONCHANGED`. Document Win11 24H2 XAML `BackgroundFill` behavior transparently.
5. **Crash-Safe Tweaks & Atomic Hot-Reload (`wisp-tweaks`, `wisp-daemon`, `wisp-ui`):** Persist pre-tweak state to `%LOCALAPPDATA%\wisp\restore.json` and support `wisp.exe --restore`; broadcast `WM_SETTINGCHANGE("TraySettings")`; preserve `ABS_ALWAYSONTOP` when restoring `ABM_SETSTATE`; hide/restore both `Shell_TrayWnd` and `Shell_SecondaryTrayWnd`; watch `wisp.toml`'s parent directory with ~150 ms debounce so atomic saves always trigger hot-reload; pass `OFN_NOCHANGEDIR` in `wisp-ui`.

---

## 2. Global Invariants (Enforced After Every Phase)

1. **Verification Gate:** Every phase MUST pass before commit & push:
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - `cargo build --release --workspace`
2. **Unsafe Hygiene:** Every `unsafe` block has a concise `// SAFETY:` comment explaining the upheld Win32/COM invariant. Every OS resource (`HWND`, `HANDLE`, `HWINEVENTHOOK`, `HHOOK`, `HICON`, `HMENU`, `HDEVNOTIFY`, `CoInitializeEx`, `MFStartup`) is owned by a `Drop` RAII wrapper.
3. **Zero Polling & Zero Audio Leak:** No sleep/poll loops for window monitoring; `wisp-wallpaper` NEVER selects or initializes audio streams or WASAPI.
4. **Zero COM in `WH_MOUSE_LL`:** `wisp-volume` hook callback ONLY checks `WM_MOUSEWHEEL`, inspects cached `RECT`s, and calls non-blocking `try_send`.
5. **Clean Restoration:** Exiting `wisp.exe` or restarting `explorer.exe` (`TaskbarCreated`) restores taskbar appearance, tweaks, and static desktop wallpaper cleanly with no handle leaks.

---

## 3. Phase-by-Phase Construction Steps

### Phase 1: Workspace Skeleton, `wisp-core` Config/RAII, and `wisp-daemon` Shell
- **Context Brief:** Initialize `.gitignore`, workspace `Cargo.toml`, `wisp.example.toml`, `wisp-core` (typed `WispConfig` with serde defaults & validation, pure `Rect`/`MonitorBounds` geometry, RAII wrappers: `ComGuard`, `OwnedHandle`, `OwnedHwnd`, `OwnedHicon`, `OwnedHmenu`, `WinEventHookGuard`, `WindowsHookGuard`), and `wisp-daemon` (`wisp.exe` single-instance mutex, `tracing` logger, hidden message-only/top-level controller window listening for `TaskbarCreated`, `WM_DISPLAYCHANGE`, `WM_POWERBROADCAST`, `WM_WTSSESSION_CHANGE`, System Tray icon via `Shell_NotifyIconW` with context menu [Pause/Resume, Reload Config, Open Settings, Exit], and `notify`-based hot-reload of `wisp.toml`).
- **TDD Targets:** `wisp.toml` parsing (defaults, partial overrides, invalid values rejected cleanly, round-trip serialization, color `#AARRGGBB` / `#RRGGBB` parser to Win32 `ABGR` `u32`).
- **Commit:** `feat(core): scaffold wisp workspace, config parser, RAII wrappers, and tray daemon`
- **Exit Criteria:** Workspace compiles cleanly in release; unit tests for config & geometry pass; `wisp.exe` starts, logs cleanly, supports `--check-config` / `--smoke-test` headless verification mode, and exits cleanly with zero leaked handles.
- **Rollback:** `git revert HEAD` cleanly removes Phase 1 scaffolding while preserving initial `LICENSE`.

### Phase 2: `wisp-pause` — Absolute Game, Fullscreen, Borderless & Lock-Screen Pause Engine
- **Context Brief:** Build `wisp-pause` crate with a pure, deterministic state machine (`PauseEvaluator`) separated from Win32 event collection (`PauseMonitor`).
  - Pure logic: evaluates `ForegroundWindowInfo`, `MonitorRect`, `UserNotificationState` (`QUNS_RUNNING_D3D_FULL_SCREEN`, `QUNS_BUSY`, `QUNS_PRESENTATION_MODE`), `SessionState` (Locked/Unlocked, Display Off/On), manual override, and `PauseConfig` (`always_pause_processes`, `ignore_processes`, `borderless_tolerance_px`, `pause_on_battery_saver`).
  - Shell exclusion list: never treats `Progman`, `WorkerW`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `NotifyIconOverflowWindow`, or `Windows.UI.Core.CoreWindow` desktop host as fullscreen blockers.
  - Win32 layer: `SetWinEventHook` (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_LOCATIONCHANGE`, `EVENT_OBJECT_DESTROY`, `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`), `WTSRegisterSessionNotification`, `RegisterPowerSettingNotification(GUID_CONSOLE_DISPLAY_STATE)`, and `SHQueryUserNotificationState` evaluated reactively on events (zero polling!).
  - Wire into `wisp-daemon` so pause state transitions broadcast to all engines and update tray tooltip.
- **TDD Targets:** Fullscreen exclusive, Borderless fullscreen (exact & within tolerance), multi-monitor fullscreen, ignored shell windows, custom process allow/deny rules, lock screen, display off, manual pause override, and hysteresis/transition deduplication.
- **Commit:** `feat(pause): add event-driven fullscreen, borderless, and lock-screen pause engine`
- **Exit Criteria:** All unit tests green; zero polling loops; `wisp-daemon` receives live `PauseDecision` updates.
- **Rollback:** Revert Phase 2 commit; daemon reverts to manual pause stub.

### Phase 3: `wisp-taskbar` (TranslucentTB Engine) + `wisp-volume` (Scroll-to-Volume)
- **Context Brief:**
  - **`wisp-taskbar`:**
    - Pure `TaskbarStateResolver`: resolves per-monitor `TaskbarState` (`Desktop`, `NormalWindow`, `MaximizedWindow`, `StartOpened`, `SearchOpened`, `TaskViewOpened`, `BatterySaver`) to `(AccentState, color_abgr, accent_flags)` with precedence rules.
    - Win32 engine: enumerates `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd`, attaches `SetWinEventHook` (foreground, location change, cloak/uncloak, minimize, create/destroy), detects Start/Search/Task View (`Windows.UI.Core.CoreWindow` / `SearchHost.exe` / `StartMenuExperienceHost.exe` / `XamlExplorerHostIslandWindow`), applies `SetWindowCompositionAttribute` (resolved via `GetProcAddress` on `user32.dll`), re-applies on `TaskbarCreated` and `WM_DISPLAYCHANGE`, and restores default taskbar appearance on `Drop`.
  - **`wisp-volume`:**
    - Pure geometry & volume math: point-in-cached-rects hit testing (`is_point_over_taskbar`), wheel delta (`i16`, multiples of `WHEEL_DELTA = 120`, supporting high-resolution mice via fractional accumulator) to scalar volume delta with clamping `[0.0, 1.0]`.
    - Win32 `WH_MOUSE_LL`: ultra-thin callback that checks `nCode >= 0 && wParam == WM_MOUSEWHEEL`, exits immediately for `WM_MOUSEMOVE` & other events, checks cached taskbar `RECT`s (`try_read`), posts step delta via `crossbeam_channel::try_send`, returns `1` to consume scroll only on taskbar.
    - Core Audio worker thread: owns COM (`COINIT_MULTITHREADED`), `IMMDeviceEnumerator` + `IAudioEndpointVolume`, auto-recovers on default audio device change.
    - **Gaming Safety:** `wisp-daemon` calls `volume_engine.set_paused(true)` → `UnhookWindowsHookEx` immediately on game/fullscreen pause, and re-hooks on resume!
- **TDD Targets:** Taskbar state precedence & multi-monitor isolation, ABGR packing, taskbar rect hit-testing (including negative multi-monitor coordinates), high-res wheel delta accumulation, volume clamping & unmute logic.
- **Commit:** `feat(taskbar,volume): add event-driven taskbar appearance and Core Audio scroll-to-volume`
- **Exit Criteria:** Both crates verified via unit tests, clippy, release build; mouse hook provably unhooks during pause state.
- **Rollback:** Revert Phase 3 commit; disable taskbar/volume wiring in daemon.

### Phase 4: `wisp-wallpaper` — Win10/11 24H2+ Zero-Copy Hardware Video-Only Engine
- **Context Brief:**
  - **Desktop Host (`host.rs`):**
    - Pure layout calculator: converts monitor `RECT`s to desktop-host-relative coordinates (`x - virtual_left`, `y - virtual_top`), supports multi-monitor independent video assignment + scaling mode (`Fill`, `Fit`, `Stretch`) computing exact source/destination rects (`VideoProcessorSetStreamSourceRect` / `VideoProcessorSetStreamDestRect`).
    - Win32 attachment: supports BOTH **Win11 24H2+ Raised Desktop** (`Progman` with `WS_EX_NOREDIRECTIONBITMAP` → `SetParent(hwnd, progman)` + `SetWindowPos(hwnd, shell_def_view, ...)` with `WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP`) and **Win10/Win11 <=23H2** (`Progman` `0x052C` → sibling `WorkerW` behind `SHELLDLL_DefView`).
    - Recovery on `TaskbarCreated` & `WM_DISPLAYCHANGE`; clean wallpaper repaint on `Drop`.
  - **Hardware Video-Only Decoder (`decoder.rs`):**
    - RAII `MfGuard` (`MFStartup(MF_VERSION, MFSTARTUP_LITE)` / `MFShutdown`).
    - `D3D11CreateDevice` with `D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT`, `ID3D11Multithread::SetMultithreadProtected(true)`.
    - `MFCreateDXGIDeviceManager` + `ResetDevice(&d3d_device, reset_token)`.
    - `IMFAttributes`: `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 1`, `MF_SOURCE_READER_D3D_MANAGER = dxgi_manager`, `MF_LOW_LATENCY = 0`.
    - **STRICT AUDIO BAN:**
      ```rust
      reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
      reader.SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)?;
      ```
    - Negotiates `MFVideoFormat_NV12` output subtype; extracts `ID3D11Texture2D` + `subresource_index` directly from `IMFDXGIBuffer` (zero CPU readback!).
    - Loops seamlessly via `SetCurrentPosition(GUID_NULL, PROPVARIANT(0))` on `MF_SOURCE_READERF_ENDOFSTREAM`.
  - **D3D11 Video Processor + DirectComposition Presenter (`renderer.rs`):**
    - `IDXGIFactory2::CreateSwapChainForComposition` (`DXGI_FORMAT_B8G8R8A8_UNORM`, `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`, `DXGI_ALPHA_MODE_IGNORE`, 2 buffers).
    - `DCompositionCreateDevice` → `CreateTargetForHwnd(hwnd, true)` → `CreateVisual` → `SetContent(swap_chain)` → `Commit()`.
    - `ID3D11VideoDevice` + `ID3D11VideoContext::VideoProcessorBlt` converts GPU `NV12` → swapchain backbuffer `BGRA8` directly on GPU with aspect-ratio scaling and presents at video frame timestamp pacing (`wait_until` accurate presentation clock).
  - **True Pause Integration:**
    - When `wisp-pause` signals `Paused`, the render thread blocks on a `Condvar` (zero `ReadSample`, zero `VideoProcessorBlt`, zero `Present`, `FPS = 0`, 0% CPU & 0% GPU). On `Resume`, resets pacing clock cleanly and resumes without burst catch-up frames.
- **TDD Targets:** Multi-monitor virtual desktop coordinate mapping, aspect-ratio source/dest rect calculation (`Fill`, `Fit`, `Stretch`), frame pacing/loop timestamp math, and pause/resume state synchronization.
- **Commit:** `feat(wallpaper): add zero-copy D3D11/DirectComposition hardware video-only engine`
- **Exit Criteria:** Compiles cleanly, all tests pass, verified on live Windows 11 Build 26300 with a synthesized test MP4 (generated locally for verification, excluded from git) confirming: hardware GPU decode, 0 audio sessions in Volume Mixer, 0% CPU/GPU when paused, clean desktop restore on exit.
- **Rollback:** Revert Phase 4 commit; daemon runs taskbar/volume/pause without wallpaper.

### Phase 5: `wisp-tweaks` (Opt-In Safe Shell Tweaks) & Stability/Leak Hardening
- **Context Brief:**
  - Implement `wisp-tweaks` (disabled by default: `tweaks.enabled = false`):
    - Safe `SHAppBarMessage` (`ABM_GETSTATE` / `ABM_SETSTATE`) smart auto-hide (e.g., auto-hide when any non-desktop window is maximized or always when enabled), capturing initial `ABS_AUTOHIDE` state and restoring it cleanly on disable/exit.
    - Opt-in taskbar visibility toggle (`hide_taskbar`) with guaranteed `SW_SHOW` restore on `Drop`.
    - Opt-in HKCU `Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced` tweaks (`taskbar_alignment`: Left/Center via `TaskbarAl`, `show_seconds_in_clock` via `ShowSecondsInSystemClock`) with snapshot of original registry value/existence and guaranteed restore on disable/exit (no memory patching, no DLL injection).
  - Hardening pass across all crates:
    - Audit every `unsafe` block and `// SAFETY:` comment.
    - Add handle-leak stress test (20+ Pause/Resume & Desktop/Fullscreen cycles measuring `GetProcessHandleCount` + `GetGuiResources(GR_GDIOBJECTS / GR_USEROBJECTS)` delta = 0).
    - Verify `explorer.exe` recovery path (`TaskbarCreated`).
- **TDD Targets:** Tweak state diffing & restoration plan logic, registry value snapshot/rollback state machine, handle count stability test across 20+ cycles.
- **Commit:** `feat(tweaks): add opt-in safe taskbar tweaks and handle-leak verification`
- **Exit Criteria:** `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, handle-leak soak check passes with zero net handle growth.
- **Rollback:** Revert Phase 5 commit.

### Phase 6: `wisp-ui` (Separate-Process Settings UI), Benchmarks, & Documentation
- **Context Brief:**
  - Build `wisp-ui` (`wisp-ui.exe`): pure Win32 native Settings dialog/window (`windows-rs`, zero browser/WebView) supporting:
    - Wallpaper file picker (`GetOpenFileNameW`) + scale mode (`Fill`/`Fit`/`Stretch`) + enable toggle
    - Taskbar appearance presets (`Clear`, `Blur`, `Acrylic`, `Opaque`, `Normal`) + tint color hex
    - Scroll-to-volume enable toggle + step percent slider/input
    - Pause rules (fullscreen/borderless, lock screen, battery saver, process list)
    - Safe Tweaks opt-in toggles
    - "Save & Apply" writes `wisp.toml` atomically (temp file + rename) → `wisp.exe` hot-reloads immediately; closing `wisp-ui.exe` terminates its process (100% RAM freed).
  - Wire `wisp-daemon` tray "Settings..." menu item to spawn sibling `wisp-ui.exe --config <path>`.
  - Run release measurements on Windows 11 Build 26300 (CPU %, Working Set MB, Video Decode activity, Volume Mixer absence check, Pause 0% CPU/GPU check, 20-cycle handle stability) and record real observed results in `README.md`.
- **Commit:** `feat(ui): add on-demand native Win32 settings process, benchmarks, and README`
- **Exit Criteria:** Full acceptance criteria met, clean git tree, all commits pushed to `origin/main`.
- **Rollback:** Revert Phase 6 commit (`wisp.exe` daemon remains fully functional via `wisp.toml`).

---

## 4. Plan Mutation Protocol
If a Win32 API quirk (e.g., `windows = "0.101"` signature differences or Win11 Build 26300 compositor behavior) requires an adjustment during execution, update this file under an explicit `## Amendments` section with the rationale and verification outcome before proceeding.
