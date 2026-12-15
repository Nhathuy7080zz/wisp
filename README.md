# wisp

[Tiếng Việt](README.vi.md)

wisp is a small tray app for Windows 11. It plays a video as your wallpaper, restyles the taskbar, and lets you change the volume by scrolling over the taskbar. It is written in Rust on top of the Win32 APIs, so no browser engine runs in the background.

## Features

- Video wallpapers, decoded on the GPU and drawn behind your desktop icons at the file's own resolution and frame rate. The audio track is never opened, so a wallpaper can't make a sound.
- Automatic pause. When you start a fullscreen or borderless game, lock the PC or the display turns off, the wallpaper stops decoding and CPU and GPU use drop to zero until you're back. You can also pause whenever windows fill the screen (one maximized window, or several snapped side by side), or for specific apps.
- A taskbar look for each situation: Clear, Blur, Acrylic, Opaque or the Windows default, set separately for the desktop, normal windows, maximized windows, Start, Search, Task View and battery saver. Taskbar auto-hide keeps working.
- A rounded, floating taskbar with margins, a dock mode that shrinks it to its icons, and full width again while a window is maximized.
- Scroll over the taskbar to change the volume. The mouse hook is removed while you play, so it can't add input lag.
- Optional shell tweaks, all off by default: auto-hide the taskbar only while a window is maximized, hide it completely, move the icons to the left, or show seconds on the clock. wisp records what it changed and puts everything back when it exits.
- English and Vietnamese. wisp follows your Windows display language, and you can pick one in Settings.

## Install

Download the latest `wisp-<version>-setup.exe` from [Releases](https://github.com/Nhathuy7080zz/wisp/releases) and run it. It installs for your account only, into `%LOCALAPPDATA%\Programs\wisp`, so it never asks for administrator rights. wisp needs Windows 10 1903 or later and is developed and tested on Windows 11. The installer isn't code-signed yet, so SmartScreen may warn you: choose More info, then Run anyway.

To have wisp start when you sign in, turn on **Start with Windows** in Settings.

To remove wisp, uninstall it from Settings > Apps. The uninstaller stops wisp, puts the taskbar back and deletes the program, your settings (`%APPDATA%\wisp`), logs and caches (`%LOCALAPPDATA%\wisp`) and the registry entries wisp created. Explorer keeps one small wisp file loaded until it restarts, so the uninstaller offers to restart Explorer; if you say no, the file is deleted the next time you sign in.

### Build from source

You need the Rust MSVC toolchain.

```powershell
git clone https://github.com/Nhathuy7080zz/wisp.git
cd wisp
cargo build --release --workspace
.\target\release\wisp.exe
```

Keep `wisp.exe`, `wisp-ui.exe` and `wisp_tap.dll` in the same folder. To build the installer too, install [Inno Setup 7](https://jrsoftware.org/isinfo.php) and run the command below; the installer is written to `target\installer\`.

```powershell
& "C:\Program Files\Inno Setup 7\ISCC.exe" installer\wisp.iss
```

## Using wisp

wisp sits in the notification area.

| On the tray icon | What happens |
|---|---|
| Click | Pause or resume |
| Double-click | Open Settings, or bring it to the front if it's already open |
| Right-click | Menu: pause, Settings, reload config, exit |

Hover the icon to see whether wisp is running or paused, and why. The icon turns grey while wisp is paused.

Settings is a separate program, `wisp-ui.exe`. It only runs while its window is open, and closing the window gives all of its memory back. Add videos on the **Wallpapers** page or drop them onto the window. MP4, MKV, WebM and MOV files work if Windows can play them; HEVC, VP9 and AV1 need the matching codec extension from the Microsoft Store.

## Configuration

Settings saves everything to `wisp.toml`, and wisp applies a change as soon as the file is saved. You can edit the file by hand too: [`wisp.example.toml`](wisp.example.toml) lists every option with a comment. wisp looks for `wisp.toml` next to `wisp.exe` first, then at `%APPDATA%\wisp\wisp.toml`. Use `--config <path>` to point it somewhere else.

```toml
[general]
language = "auto"   # auto (follow Windows) | vi | en

[logging]
enabled = false     # write %LOCALAPPDATA%\wisp\wisp.log
level = "info"
```

## Logs and troubleshooting

Logging is off by default. wisp writes no log file and spends nothing on logging. When you need a log, set `enabled = true` under `[logging]`, or start wisp with a flag:

```powershell
.\wisp.exe --log      # log at the level set in wisp.toml
.\wisp.exe --debug    # log everything, at debug level
```

The log is written to `%LOCALAPPDATA%\wisp\wisp.log` and starts over at 2 MB. A few other options help when something goes wrong:

| Option | What it does |
|---|---|
| `--check-config` | Check `wisp.toml` for mistakes and exit |
| `--restore` | Undo shell tweaks left behind, for example after a crash, and exit |
| `--smoke-test` | Start every part of wisp once and exit |
| `--soak-test` | Pause and resume 25 times and check that no handles leak |

## Resource use

Measured on Windows 11 build 26300 with an Intel Arc iGPU, with the desktop visible:

| Situation | wisp.exe |
|---|---|
| Paused (game, lock screen, display off) | 0% CPU, no GPU engine above 0.05%, mouse hook removed |
| 1080p60 HEVC wallpaper | 0.2% CPU, about 12% of the video decoder, 5.5% 3D |
| 4K48 H.264 wallpaper | about 38% of the video decoder, 6.5% 3D |

After 25 pause/resume cycles, kernel, GDI and USER handle counts are where they started.

## Known limitations

- Decode cost depends on the video. A 4K file costs about three times as much as a 1080p one, and a very short clip with a single keyframe makes the decoder's load climb and fall once per loop. wisp won't lower the resolution or frame rate to hide this, so use a 1080p or 30 fps file if you want the lightest load.
- In dock mode with Blur, Acrylic, Opaque or a tinted Clear style, Windows paints the backdrop across the whole taskbar area, so the gap between the icons and the tray stays tinted. The default style and an untinted Clear style leave a clean gap.
- After you update wisp, the taskbar may keep its own background until Explorer restarts, for example the next time you sign in. Explorer keeps the previous version's `wisp_tap.dll` loaded, and loading a second one into the same Explorer can crash it, so wisp waits.

## How it works

- Wallpaper: Media Foundation decodes each frame into memory on the graphics card that drives the monitor. One shader pass converts it for a flip-model swap chain shown through DirectComposition, and a high-resolution timer paces frames to their timestamps.
- Taskbar: wisp reacts to window events, so it uses no CPU while nothing changes, and sets the backdrop with `SetWindowCompositionAttribute`. On Windows 11, a small DLL (`wisp_tap.dll`) uses Microsoft's XAML Diagnostics API to clear the taskbar's own background, and restores it when wisp exits or crashes.
- Volume: a low-level mouse hook that only compares the cursor with the taskbar's position and passes the change to a Core Audio thread.

The code is split into crates under [`crates/`](crates/).

## Acknowledgements

wisp is an independent Rust project built on ideas from these four projects, and the credit for those ideas belongs to their authors. For the complete, mature version of a feature, use the original.

- [Lively Wallpaper](https://github.com/lively-community/lively): video wallpapers behind the desktop icons, paused automatically when a game or fullscreen app is in front.
- [TranslucentTB](https://github.com/translucenttb/translucenttb): a different taskbar look for each desktop state, and using XAML Diagnostics to restyle the Windows 11 taskbar.
- [Windhawk](https://github.com/ramensoftware/windhawk): its taskbar mods, scroll-to-change-volume among them, and the rule that every tweak is opt-in and can be undone.
- [RoundedTB](https://github.com/RoundedTB/RoundedTB): rounded corners and margins, dock mode, a separate tray, and a full-width taskbar while a window is maximized.

## License

AGPL-3.0. See [LICENSE](LICENSE).
