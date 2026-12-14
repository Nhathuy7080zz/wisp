use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::PCWSTR;
use wisp_core::ipc::win32_pipe::{read_message, write_message};
use wisp_core::ipc::{IpcRequest, IpcResponse, PIPE_NAME};
use wisp_core::win32::{OwnedHandle, wide_null};

/// Queued IPC request handed from the Named Pipe server thread to the controller UI thread.
pub struct PendingIpcRequest {
    pub request: IpcRequest,
    pub reply_tx: mpsc::SyncSender<IpcResponse>,
}

/// Dedicated Named Pipe IPC server (`\\.\pipe\wisp-daemon-v1`) enabling instant bidirectional
/// communication with `wisp-ui.exe` with 0% CPU while idle.
pub struct IpcServer {
    stop: Arc<AtomicBool>,
    queue: Arc<Mutex<VecDeque<PendingIpcRequest>>>,
    thread: Option<JoinHandle<()>>,
}

impl IpcServer {
    pub fn start(controller_hwnd: HWND, wake_msg: u32) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(Mutex::new(VecDeque::new()));

        let stop_clone = Arc::clone(&stop);
        let queue_clone = Arc::clone(&queue);
        let hwnd_raw = controller_hwnd.0 as usize;

        let handle = thread::Builder::new()
            .name("wisp-ipc-server".to_string())
            .spawn(move || {
                run_ipc_server(hwnd_raw, wake_msg, &stop_clone, &queue_clone);
            })?;

        Ok(Self {
            stop,
            queue,
            thread: Some(handle),
        })
    }

    /// Pops the next queued IPC request on the controller thread.
    #[must_use]
    pub fn pop_request(&self) -> Option<PendingIpcRequest> {
        self.queue.lock().ok()?.pop_front()
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Perform a dummy client connect so a blocked `ConnectNamedPipe` wakes and exits cleanly.
        let wide_name = wide_null(PIPE_NAME);
        // SAFETY: Best-effort self-connect to unblock ConnectNamedPipe during shutdown.
        if let Ok(raw) = unsafe {
            CreateFileW(
                PCWSTR(wide_name.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        } {
            drop(OwnedHandle::new(raw));
        }

        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        info!("IPC Named Pipe server stopped cleanly");
    }
}

fn run_ipc_server(
    controller_hwnd_raw: usize,
    wake_msg: u32,
    stop: &AtomicBool,
    queue: &Arc<Mutex<VecDeque<PendingIpcRequest>>>,
) {
    let wide_name = wide_null(PIPE_NAME);
    info!(pipe = PIPE_NAME, "starting Named Pipe IPC server");

    while !stop.load(Ordering::Acquire) {
        // SAFETY: Creates a local duplex Named Pipe instance with 64 KiB I/O buffers.
        let raw_pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide_name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                65_536,
                65_536,
                0,
                None,
            )
        };

        let Some(pipe) = OwnedHandle::new(raw_pipe) else {
            warn!("CreateNamedPipeW returned invalid handle; retrying shortly");
            std::thread::sleep(std::time::Duration::from_millis(250));
            continue;
        };

        // SAFETY: Blocks with 0% CPU until `wisp-ui.exe` connects (or shutdown dummy connect arrives).
        let connected = unsafe { ConnectNamedPipe(pipe.raw(), None) };
        let is_connected = match connected {
            Ok(()) => true,
            Err(err) => err.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };

        if stop.load(Ordering::Acquire) {
            // SAFETY: Cleanly disconnects pipe before drop.
            let _ = unsafe { DisconnectNamedPipe(pipe.raw()) };
            break;
        }

        if !is_connected {
            continue;
        }

        match read_message::<IpcRequest>(pipe.raw()) {
            Ok(IpcRequest::Ping) => {
                let _ = write_message(pipe.raw(), &IpcResponse::Ok);
            }
            Ok(request) => {
                let (reply_tx, reply_rx) = mpsc::sync_channel::<IpcResponse>(1);
                if let Ok(mut guard) = queue.lock() {
                    guard.push_back(PendingIpcRequest { request, reply_tx });
                }
                let hwnd = HWND(controller_hwnd_raw as *mut core::ffi::c_void);
                // SAFETY: PostMessageW is thread-safe and wakes the controller loop immediately.
                let _ = unsafe { PostMessageW(Some(hwnd), wake_msg, WPARAM(0), LPARAM(0)) };

                let response = reply_rx
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap_or_else(|_| IpcResponse::Error {
                        message: "daemon controller timed out handling IPC request".to_string(),
                    });
                let _ = write_message(pipe.raw(), &response);
            }
            Err(err) => {
                debug!("IPC client disconnected or sent malformed frame: {err}");
            }
        }

        // SAFETY: Cleanly disconnects client before closing this pipe handle.
        let _ = unsafe { DisconnectNamedPipe(pipe.raw()) };
    }
}
