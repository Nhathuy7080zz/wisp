//! Native Windows 11 `IFileOpenDialog` file/folder pickers and `ShellExecuteW` folder/log openers.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;
use wisp_core::win32::wide_null;

/// Opens a native Windows file picker filtered to hardware-decodable video containers.
pub fn pick_video_file(owner: HWND) -> Option<PathBuf> {
    // SAFETY: Creates standard Shell FileOpenDialog COM object on the STA UI thread.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let name_video = wide_null("Video Files (*.mp4;*.mkv;*.webm;*.mov)");
    let spec_video = wide_null("*.mp4;*.mkv;*.webm;*.mov");
    let name_all = wide_null("All Files (*.*)");
    let spec_all = wide_null("*.*");
    let filters = [
        COMDLG_FILTERSPEC {
            pszName: PCWSTR(name_video.as_ptr()),
            pszSpec: PCWSTR(spec_video.as_ptr()),
        },
        COMDLG_FILTERSPEC {
            pszName: PCWSTR(name_all.as_ptr()),
            pszSpec: PCWSTR(spec_all.as_ptr()),
        },
    ];

    // SAFETY: Configures dialog options and displays modal picker owned by `owner`.
    unsafe {
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        }
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetFileTypeIndex(1);
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw_path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let result = raw_path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw_path.0.cast()));
        result
    }
}

/// Opens a native Windows folder picker (`FOS_PICKFOLDERS`) for adding wallpaper directories.
pub fn pick_folder(owner: HWND) -> Option<PathBuf> {
    // SAFETY: Creates standard Shell FileOpenDialog COM object on the STA UI thread.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    // SAFETY: Sets FOS_PICKFOLDERS and shows modal folder picker owned by `owner`.
    unsafe {
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PICKFOLDERS);
        }
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw_path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let result = raw_path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw_path.0.cast()));
        result
    }
}

/// Opens a file or folder cleanly using the Windows Shell (`ShellExecuteW`).
pub fn open_in_shell(path: &Path) {
    let verb = wide_null("open");
    let target = wide_null(&path.to_string_lossy());
    // SAFETY: Delegates opening folder/file to Windows Shell without spawning a console window.
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}
