use tracing::{info, warn};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIDevice1, IDXGIDevice3, IDXGIFactory1, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromRect};
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::Interface;
use wisp_core::{Rect, ScaleMode};

use crate::error::WallpaperError;
use crate::layout::compute_scale_rects;
use crate::shader::ShaderConverter;

/// `D3D11_VIDEO_PROCESSOR_COLOR_SPACE` bitfield layout:
/// `Usage[0] | RGB_Range[1] | YCbCr_Matrix[2] | YCbCr_xvYCC[3] | Nominal_Range[4..=5]`.
const CS_YCBCR_BT709: u32 = 1 << 2;
const CS_NOMINAL_RANGE_16_235: u32 = 1 << 4;
/// Full-range (0-255) RGB output for the BGRA8 swap chain.
const CS_RGB_FULL_RANGE: u32 = 0;

/// RAII lock guard bracketing D3D11 GPU access through `IMFDXGIDeviceManager::LockDevice`/`UnlockDevice`.
struct DxgiDeviceLock {
    manager: IMFDXGIDeviceManager,
    handle: HANDLE,
    _device: ID3D11Device,
}

impl DxgiDeviceLock {
    fn acquire(manager: &IMFDXGIDeviceManager, handle: HANDLE) -> Result<Self, WallpaperError> {
        let mut raw_device: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: Acquires exclusive D3D11 device lock shared with Media Foundation DXVA decoder.
        unsafe {
            manager
                .LockDevice(handle, &ID3D11Device::IID, &raw mut raw_device, true)
                .map_err(|e| WallpaperError::win("IMFDXGIDeviceManager::LockDevice", e))?;
        }
        if raw_device.is_null() {
            return Err(WallpaperError::HardwareDecodeUnavailable(
                "LockDevice returned null ID3D11Device".into(),
            ));
        }
        // SAFETY: LockDevice returned a newly AddRef'd ID3D11Device COM pointer.
        let device = unsafe { ID3D11Device::from_raw(raw_device) };
        Ok(Self {
            manager: manager.clone(),
            handle,
            _device: device,
        })
    }
}

impl Drop for DxgiDeviceLock {
    fn drop(&mut self) {
        // SAFETY: Matches successful LockDevice on `self.handle`.
        let _ = unsafe { self.manager.UnlockDevice(self.handle, false) };
    }
}

/// Fixed-function `NV12 -> BGRA8` conversion + scaling state, rebuilt only when the video size changes.
struct VideoProcessorState {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// View over swap chain buffer 0 (the D3D11 runtime renames it to the current back buffer).
    output_view: ID3D11VideoProcessorOutputView,
    video_size: (u32, u32),
    scale: Option<ScaleMode>,
    /// DXVA texture array the cached input views belong to.
    input_texture: Option<ID3D11Texture2D>,
    /// One cached input view per DXVA array slice: no per-frame view creation.
    input_views: Vec<Option<ID3D11VideoProcessorInputView>>,
}

impl VideoProcessorState {
    fn input_view(
        &mut self,
        video_device: &ID3D11VideoDevice,
        texture: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<ID3D11VideoProcessorInputView, WallpaperError> {
        if self
            .input_texture
            .as_ref()
            .is_none_or(|t| t.as_raw() != texture.as_raw())
        {
            self.input_views.clear();
            self.input_texture = Some(texture.clone());
        }

        let idx = slice as usize;
        if let Some(Some(view)) = self.input_views.get(idx) {
            return Ok(view.clone());
        }

        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: slice,
                },
            },
        };
        let mut view: Option<ID3D11VideoProcessorInputView> = None;
        // SAFETY: Creates a view over one slice of the DXVA NV12 array; cached until the array changes.
        unsafe {
            video_device
                .CreateVideoProcessorInputView(
                    texture,
                    &self.enumerator,
                    &raw const desc,
                    Some(&raw mut view),
                )
                .map_err(|e| WallpaperError::win("CreateVideoProcessorInputView", e))?;
        }
        let view = view.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable("input view returned null".into())
        })?;
        if self.input_views.len() <= idx {
            self.input_views.resize(idx + 1, None);
        }
        self.input_views[idx] = Some(view.clone());
        Ok(view)
    }
}

/// Opaque, monitor-sized GPU presenter for hardware-decoded `NV12` frames.
///
/// Pipeline per new video frame: DXVA `NV12` slice -> one convert + scale pass -> `BGRA8`
/// `FLIP_DISCARD` back buffer sized exactly to the monitor -> `Present(0, 0)`. The pass is a single
/// 3D fullscreen triangle sampling the DXVA planes ([`ShaderConverter`]); if the decoder array is not
/// shader-readable it falls back to a fixed-function `VideoProcessorBlt`. DWM therefore composes a
/// 1:1 opaque surface (`DXGI_ALPHA_MODE_IGNORE`) and never converts or rescales `YUV` itself.
pub struct D3D11Presenter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dxgi_manager: IMFDXGIDeviceManager,
    dxgi_device_handle: HANDLE,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    shader: Option<ShaderConverter>,
    vp: Option<VideoProcessorState>,
    swap_chain: IDXGISwapChain1,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    target_width: u32,
    target_height: u32,
}

impl D3D11Presenter {
    /// Creates the D3D11 device on the adapter that scans out `monitor_bounds` (no cross-adapter
    /// copies on hybrid GPUs), the `IMFDXGIDeviceManager`, a monitor-sized `BGRA8` `FLIP_DISCARD`
    /// composition swap chain, and the `DirectComposition` tree on the already-parented host `hwnd`.
    pub fn new(
        hwnd: HWND,
        monitor_bounds: Rect,
        target_width: u32,
        target_height: u32,
    ) -> Result<Self, WallpaperError> {
        let width = target_width.max(1);
        let height = target_height.max(1);

        let adapter = find_adapter_for_monitor(monitor_bounds);
        let driver_type = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            warn!("no DXGI adapter output matches wallpaper monitor; using default adapter");
            D3D_DRIVER_TYPE_HARDWARE
        };

        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;

        // SAFETY: Creates a hardware D3D11 device on the monitor's own adapter (or the default one).
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                driver_type,
                HMODULE::default(),
                flags,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )
            .map_err(|e| WallpaperError::win("D3D11CreateDevice", e))?;
        }

        let device = device.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable(
                "D3D11CreateDevice returned null device".into(),
            )
        })?;
        let context = context.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable(
                "D3D11CreateDevice returned null context".into(),
            )
        })?;

        // Enable multithread protection for Media Foundation DXVA device sharing.
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            // SAFETY: Enables internal D3D11 critical section for cross-thread DXVA decode.
            let _ = unsafe { mt.SetMultithreadProtected(true) };
        }

        // Keep GPU frame latency queue minimal (1) so driver never queues redundant frames.
        if let Ok(dxgi_dev1) = device.cast::<IDXGIDevice1>() {
            // SAFETY: Sets DXGI maximum frame latency to 1.
            let _ = unsafe { dxgi_dev1.SetMaximumFrameLatency(1) };
        }

        let mut reset_token: u32 = 0;
        let mut dxgi_manager: Option<IMFDXGIDeviceManager> = None;
        // SAFETY: Creates IMFDXGIDeviceManager and binds our D3D11 hardware device to it.
        unsafe {
            MFCreateDXGIDeviceManager(&raw mut reset_token, &raw mut dxgi_manager)
                .map_err(|e| WallpaperError::win("MFCreateDXGIDeviceManager", e))?;
        }
        let dxgi_manager = dxgi_manager.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable(
                "MFCreateDXGIDeviceManager returned null".into(),
            )
        })?;
        // SAFETY: Registers our hardware D3D11 device with IMFDXGIDeviceManager using `reset_token`.
        unsafe {
            dxgi_manager
                .ResetDevice(&device, reset_token)
                .map_err(|e| WallpaperError::win("IMFDXGIDeviceManager::ResetDevice", e))?;
        }
        // SAFETY: Opens a DXGI device handle closed cleanly on Drop via CloseDeviceHandle.
        let dxgi_device_handle = unsafe { dxgi_manager.OpenDeviceHandle() }
            .map_err(|e| WallpaperError::win("IMFDXGIDeviceManager::OpenDeviceHandle", e))?;

        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| WallpaperError::win("cast IDXGIDevice", e))?;
        // SAFETY: Queries parent adapter & IDXGIFactory2 from our hardware device.
        let device_adapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| WallpaperError::win("IDXGIDevice::GetAdapter", e))?;
        let factory: IDXGIFactory2 = unsafe { device_adapter.GetParent() }
            .map_err(|e| WallpaperError::win("IDXGIAdapter::GetParent(IDXGIFactory2)", e))?;
        info!(
            adapter = adapter_name(&device_adapter),
            width, height, "wallpaper D3D11 device created on monitor adapter"
        );

        let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            // FLIP_DISCARD lets DWM skip preserving prior backbuffer contents between flips.
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            // Opaque: DWM never alpha-blends the wallpaper layer.
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        // SAFETY: Creates a monitor-sized composition swap chain on our hardware device.
        let swap_chain =
            unsafe { factory.CreateSwapChainForComposition(&device, &raw const swap_desc, None) }
                .map_err(|e| WallpaperError::win("CreateSwapChainForComposition", e))?;

        // Bind DirectComposition strictly AFTER `hwnd` is created & parented to Progman/WorkerW.
        // SAFETY: Initializes DirectComposition visual tree targeting `hwnd`.
        let dcomp_device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(&dxgi_device) }
                .map_err(|e| WallpaperError::win("DCompositionCreateDevice", e))?;
        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| WallpaperError::win("IDCompositionDevice::CreateTargetForHwnd", e))?;
        let dcomp_visual = unsafe { dcomp_device.CreateVisual() }
            .map_err(|e| WallpaperError::win("IDCompositionDevice::CreateVisual", e))?;
        // SAFETY: Attaches swap chain to visual, roots visual on target HWND, and commits once.
        // The visual tree never changes per frame, so this is the only Commit() during playback.
        unsafe {
            dcomp_visual
                .SetContent(&swap_chain)
                .map_err(|e| WallpaperError::win("IDCompositionVisual::SetContent", e))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| WallpaperError::win("IDCompositionTarget::SetRoot", e))?;
            dcomp_device
                .Commit()
                .map_err(|e| WallpaperError::win("IDCompositionDevice::Commit", e))?;
        }

        let shader = match ShaderConverter::new(&device, &swap_chain, (width, height)) {
            Ok(shader) => Some(shader),
            Err(err) => {
                warn!("3D NV12 converter unavailable ({err}); using VideoProcessorBlt");
                None
            }
        };

        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|e| WallpaperError::win("cast ID3D11VideoDevice", e))?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .map_err(|e| WallpaperError::win("cast ID3D11VideoContext", e))?;

        Ok(Self {
            device,
            context,
            dxgi_manager,
            dxgi_device_handle,
            video_device,
            video_context,
            shader,
            vp: None,
            swap_chain,
            _dcomp_device: dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
            target_width: width,
            target_height: height,
        })
    }

    #[must_use]
    pub const fn dxgi_manager(&self) -> &IMFDXGIDeviceManager {
        &self.dxgi_manager
    }

    /// Drops the video processor and every cached reference to the DXVA texture array (called
    /// before dropping `ZeroCopyVideoDecoder` during long pauses). The swap chain keeps showing
    /// the last presented frame.
    pub fn release_decoder_refs(&mut self) {
        self.vp = None;
        if let Some(shader) = &mut self.shader {
            shader.release_source();
        }
    }

    /// Trims DXGI driver memory and evicts cold process working-set pages.
    pub fn trim_memory(&self) {
        if let Ok(dxgi3) = self.device.cast::<IDXGIDevice3>() {
            // SAFETY: Releases temporary D3D11/DXGI driver allocations cleanly.
            unsafe { dxgi3.Trim() };
        }
        // SAFETY: Advises Windows memory manager to trim idle pages cleanly.
        unsafe {
            let _ = SetProcessWorkingSetSizeEx(
                GetCurrentProcess(),
                usize::MAX,
                usize::MAX,
                SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
            );
        }
    }

    /// Converts + scales one GPU-resident `NV12` DXVA slice into the monitor-sized back buffer
    /// in a single GPU pass, then flips it.
    pub fn present_nv12_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        subresource_index: u32,
        video_size: (u32, u32),
        scale: ScaleMode,
    ) -> Result<(), WallpaperError> {
        let size = (video_size.0.max(1), video_size.1.max(1));
        let lock = DxgiDeviceLock::acquire(&self.dxgi_manager, self.dxgi_device_handle)?;
        let converted = match self.shader.as_mut() {
            Some(shader) if ShaderConverter::can_sample(texture) => shader.draw(
                &self.device,
                &self.context,
                texture,
                subresource_index,
                size,
                scale,
            ),
            _ => self.blt_video_processor(texture, subresource_index, size, scale),
        };
        drop(lock);
        converted?;

        // Present(0, 0): the PTS waitable timer already paced this frame; one flip per decoded frame.
        // SAFETY: Presents the FLIP_DISCARD composition swap chain to DirectComposition.
        unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)) }
            .ok()
            .map_err(|e| WallpaperError::win("IDXGISwapChain1::Present", e))?;
        Ok(())
    }

    /// Fallback: fixed-function `VideoProcessorBlt` convert + scale (caller holds the device lock).
    fn blt_video_processor(
        &mut self,
        texture: &ID3D11Texture2D,
        subresource_index: u32,
        size: (u32, u32),
        scale: ScaleMode,
    ) -> Result<(), WallpaperError> {
        if self.vp.as_ref().is_none_or(|vp| vp.video_size != size) {
            self.vp = None;
            self.vp = Some(self.create_video_processor(size)?);
        }
        let Some(vp) = self.vp.as_mut() else {
            return Err(WallpaperError::HardwareDecodeUnavailable(
                "video processor not initialized".into(),
            ));
        };

        if vp.scale != Some(scale) {
            let (src, dst) =
                compute_scale_rects(size.0, size.1, self.target_width, self.target_height, scale);
            let src_rect = rect_to_win32(src);
            let dst_rect = rect_to_win32(dst);
            // SAFETY: Updates source/destination rects only when the scale geometry changes.
            unsafe {
                self.video_context.VideoProcessorSetStreamSourceRect(
                    &vp.processor,
                    0,
                    true,
                    Some(&raw const src_rect),
                );
                self.video_context.VideoProcessorSetStreamDestRect(
                    &vp.processor,
                    0,
                    true,
                    Some(&raw const dst_rect),
                );
            }
            vp.scale = Some(scale);
        }

        let input_view = vp.input_view(&self.video_device, texture, subresource_index)?;
        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(input_view)),
            ..Default::default()
        }];

        // SAFETY: Fixed-function GPU NV12->BGRA8 convert + scale with zero CPU readback.
        let blt_res = unsafe {
            self.video_context
                .VideoProcessorBlt(&vp.processor, &vp.output_view, 0, &streams)
        };
        // SAFETY: Releases only this call's AddRef'd clone; the cache keeps its own reference.
        unsafe {
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurface);
        }
        blt_res.map_err(|e| WallpaperError::win("ID3D11VideoContext::VideoProcessorBlt", e))
    }

    fn create_video_processor(
        &self,
        video_size: (u32, u32),
    ) -> Result<VideoProcessorState, WallpaperError> {
        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputWidth: video_size.0,
            InputHeight: video_size.1,
            OutputWidth: self.target_width,
            OutputHeight: self.target_height,
            // OPTIMAL_SPEED selects the lowest-power fixed-function scaler path.
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            ..Default::default()
        };

        // SAFETY: Creates the GPU video processor enumerator & processor for NV12->BGRA8 scaling.
        let enumerator = unsafe {
            self.video_device
                .CreateVideoProcessorEnumerator(&raw const content_desc)
        }
        .map_err(|e| WallpaperError::win("CreateVideoProcessorEnumerator", e))?;
        let processor = unsafe { self.video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|e| WallpaperError::win("CreateVideoProcessor", e))?;

        let input_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: if video_size.1 >= 720 {
                CS_YCBCR_BT709 | CS_NOMINAL_RANGE_16_235
            } else {
                CS_NOMINAL_RANGE_16_235
            },
        };
        let output_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: CS_RGB_FULL_RANGE,
        };
        // SAFETY: Disables driver auto-processing filters (denoise/edge-enhance/deinterlace shaders),
        // declares progressive input, normal output rate and Rec.709/601 studio -> full RGB colors.
        unsafe {
            self.video_context
                .VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            self.video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            self.video_context.VideoProcessorSetStreamOutputRate(
                &processor,
                0,
                D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL,
                false,
                None,
            );
            self.video_context.VideoProcessorSetStreamColorSpace(
                &processor,
                0,
                &raw const input_cs,
            );
            self.video_context
                .VideoProcessorSetOutputColorSpace(&processor, &raw const output_cs);
        }

        // SAFETY: Buffer 0 is the persistent logical back buffer for D3D11 flip-model swap chains.
        let backbuffer: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0) }
            .map_err(|e| WallpaperError::win("IDXGISwapChain1::GetBuffer(0)", e))?;
        let output_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view: Option<ID3D11VideoProcessorOutputView> = None;
        // SAFETY: Creates the cached output view over back buffer 0.
        unsafe {
            self.video_device
                .CreateVideoProcessorOutputView(
                    &backbuffer,
                    &enumerator,
                    &raw const output_desc,
                    Some(&raw mut output_view),
                )
                .map_err(|e| WallpaperError::win("CreateVideoProcessorOutputView", e))?;
        }
        let output_view = output_view.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable("output view returned null".into())
        })?;

        info!(
            video_w = video_size.0,
            video_h = video_size.1,
            out_w = self.target_width,
            out_h = self.target_height,
            "initialized fixed-function NV12->BGRA8 video processor"
        );
        Ok(VideoProcessorState {
            enumerator,
            processor,
            output_view,
            video_size,
            scale: None,
            input_texture: None,
            input_views: Vec::new(),
        })
    }
}

impl Drop for D3D11Presenter {
    fn drop(&mut self) {
        self.vp = None;
        self.shader = None;
        if !self.dxgi_device_handle.is_invalid() {
            // SAFETY: Closes device handle obtained from `IMFDXGIDeviceManager::OpenDeviceHandle`.
            let _ = unsafe { self.dxgi_manager.CloseDeviceHandle(self.dxgi_device_handle) };
        }
    }
}

/// Returns the DXGI adapter whose output scans out the monitor covering `monitor_bounds`, so decode,
/// conversion and DWM composition all stay on one GPU (no cross-adapter copies on hybrid laptops).
fn find_adapter_for_monitor(monitor_bounds: Rect) -> Option<IDXGIAdapter> {
    let rect = rect_to_win32(monitor_bounds);
    // SAFETY: MonitorFromRect is a pure query on a stack RECT.
    let hmon = unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONEAREST) };
    if hmon.0.is_null() {
        return None;
    }
    // SAFETY: Creates a DXGI 1.1 factory used only for adapter/output enumeration.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    for adapter_idx in 0u32.. {
        // SAFETY: EnumAdapters1 returns DXGI_ERROR_NOT_FOUND past the last adapter.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(adapter_idx) }) else {
            break;
        };
        for output_idx in 0u32.. {
            // SAFETY: EnumOutputs returns DXGI_ERROR_NOT_FOUND past the last output.
            let Ok(output) = (unsafe { adapter.EnumOutputs(output_idx) }) else {
                break;
            };
            // SAFETY: GetDesc fills a plain DXGI_OUTPUT_DESC value.
            if unsafe { output.GetDesc() }.is_ok_and(|desc| desc.Monitor == hmon) {
                return adapter.cast().ok();
            }
        }
    }
    None
}

fn adapter_name(adapter: &IDXGIAdapter) -> String {
    // SAFETY: GetDesc fills a plain DXGI_ADAPTER_DESC value.
    unsafe { adapter.GetDesc() }.map_or_else(
        |_| String::new(),
        |desc| {
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            String::from_utf16_lossy(&desc.Description[..end])
        },
    )
}

fn rect_to_win32(r: Rect) -> RECT {
    RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}
