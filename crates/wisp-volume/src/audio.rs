use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender, bounded};
use tracing::{debug, warn};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance};
use wisp_core::VolumeConfig;
use wisp_core::win32::ComGuard;

use crate::error::VolumeError;
use crate::logic::apply_volume_steps;

#[derive(Debug, Clone)]
pub enum VolumeCommand {
    AdjustSteps { steps: i32, pt_x: i32, pt_y: i32 },
    WheelMiss { pt_x: i32, pt_y: i32, delta: i16 },
    UpdateConfig(VolumeConfig),
    Shutdown,
}

/// Dedicated Core Audio worker thread.
/// Owns COM (`COINIT_MULTITHREADED`) and `IMMDeviceEnumerator` / `IAudioEndpointVolume` so the
/// low-level mouse hook callback NEVER touches COM or blocks on audio IPC.
pub struct AudioWorker {
    tx: Sender<VolumeCommand>,
    thread: Option<JoinHandle<()>>,
}

impl AudioWorker {
    pub fn start(initial_config: VolumeConfig) -> Result<Self, VolumeError> {
        let (tx, rx) = bounded::<VolumeCommand>(64);
        let handle = thread::Builder::new()
            .name("wisp-volume-audio".to_string())
            .spawn(move || run_audio_worker(initial_config, &rx))?;

        Ok(Self {
            tx,
            thread: Some(handle),
        })
    }

    #[must_use]
    pub fn sender(&self) -> Sender<VolumeCommand> {
        self.tx.clone()
    }

    pub fn update_config(&self, config: VolumeConfig) {
        let _ = self.tx.try_send(VolumeCommand::UpdateConfig(config));
    }
}

impl Drop for AudioWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(VolumeCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_audio_worker(mut config: VolumeConfig, rx: &Receiver<VolumeCommand>) {
    let _com = match ComGuard::init(COINIT_MULTITHREADED) {
        Ok(guard) => guard,
        Err(err) => {
            warn!("Core Audio worker CoInitializeEx failed: {err}");
            return;
        }
    };

    let mut endpoint: Option<IAudioEndpointVolume> = None;

    for cmd in rx {
        match cmd {
            VolumeCommand::Shutdown => break,
            VolumeCommand::UpdateConfig(new_cfg) => {
                config = new_cfg;
            }
            VolumeCommand::AdjustSteps { steps, pt_x, pt_y } => {
                if steps == 0 || !config.enabled {
                    continue;
                }
                debug!(
                    pt_x,
                    pt_y, steps, "taskbar wheel hit matched; applying Core Audio step"
                );
                if !adjust_with_retry(&mut endpoint, steps, &config) {
                    warn!("Core Audio volume adjustment failed (no default render endpoint?)");
                }
            }
            VolumeCommand::WheelMiss { pt_x, pt_y, delta } => {
                debug!(
                    pt_x,
                    pt_y, delta, "wheel event outside cached taskbar RECTs (passed through)"
                );
            }
        }
    }

    drop(endpoint);
    debug!("Core Audio worker thread stopped cleanly");
}

fn acquire_default_endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    // SAFETY: COM is initialized on this thread via `ComGuard`; MMDeviceEnumerator is a standard system CLSID.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
    // SAFETY: Queries the user's current default multimedia audio render device.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }?;
    // SAFETY: Activates `IAudioEndpointVolume` on the retrieved IMMDevice.
    let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }?;
    Ok(volume)
}

fn adjust_once(
    endpoint: &IAudioEndpointVolume,
    steps: i32,
    config: &VolumeConfig,
) -> windows::core::Result<()> {
    // SAFETY: Valid COM interface pointer on this MTA thread.
    let current = unsafe { endpoint.GetMasterVolumeLevelScalar() }?;
    let muted = unsafe { endpoint.GetMute() }?.as_bool();
    let (next, should_unmute) = apply_volume_steps(
        current,
        steps,
        config.step_percent,
        muted,
        config.unmute_on_scroll_up,
    );

    // SAFETY: `next` is clamped to [0.0, 1.0]; null event-context GUID uses default GUID_NULL.
    unsafe { endpoint.SetMasterVolumeLevelScalar(next, std::ptr::null()) }?;
    if should_unmute {
        // SAFETY: Clears mute state when user scrolls volume up.
        unsafe { endpoint.SetMute(false, std::ptr::null()) }?;
    }
    debug!(
        steps,
        volume_pct = (next * 100.0).round(),
        "adjusted master volume via taskbar scroll"
    );
    Ok(())
}

fn adjust_with_retry(
    slot: &mut Option<IAudioEndpointVolume>,
    steps: i32,
    config: &VolumeConfig,
) -> bool {
    if slot.is_none() {
        *slot = acquire_default_endpoint().ok();
    }
    if let Some(ep) = slot.as_ref()
        && adjust_once(ep, steps, config).is_ok()
    {
        return true;
    }

    // Endpoint may have been invalidated by default-device switch; re-acquire once and retry.
    *slot = acquire_default_endpoint().ok();
    slot.as_ref()
        .is_some_and(|ep| adjust_once(ep, steps, config).is_ok())
}
