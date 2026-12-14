use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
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
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIDevice1, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};
use windows::core::Interface;
use wisp_core::ScaleMode;

use crate::error::WallpaperError;
use crate::layout::compute_scale_rects;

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

/// Low-overhead zero-copy GPU presenter:
/// - `DXGI_SWAP_EFFECT_FLIP_DISCARD` + `SetMaximumFrameLatency(1)` + `Present(0, 0)` (paced by
///   high-resolution waitable timer, zero redundant backbuffer copies or double `VSync` stalls).
/// - `D3D11_VIDEO_USAGE_OPTIMAL_SPEED` with `AutoProcessingMode = false` so GPU drivers skip
///   heavy 3D/Compute post-processing filters (deinterlace/denoise/sharpen).
/// - Caches the swapchain backbuffer `ID3D11VideoProcessorOutputView` and source/dest rects across
///   frames to eliminate per-frame view creation and pipeline state churn.
pub struct D3D11Presenter {
    _device: ID3D11Device,
    _context: ID3D11DeviceContext,
    dxgi_manager: IMFDXGIDeviceManager,
    dxgi_device_handle: HANDLE,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    vp_enumerator: Option<ID3D11VideoProcessorEnumerator>,
    vp: Option<ID3D11VideoProcessor>,
    cached_output_view: Option<ID3D11VideoProcessorOutputView>,
    configured_video_size: (u32, u32),
    configured_scale: Option<ScaleMode>,
    swap_chain: IDXGISwapChain1,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    target_width: u32,
    target_height: u32,
}

impl D3D11Presenter {
    /// Creates D3D11 hardware device, `IMFDXGIDeviceManager`, `FLIP_DISCARD` composition swap chain,
    /// and `DirectComposition` visual tree bound to an already-parented desktop host `HWND`.
    pub fn new(hwnd: HWND, target_width: u32, target_height: u32) -> Result<Self, WallpaperError> {
        let width = target_width.max(1);
        let height = target_height.max(1);

        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;

        // SAFETY: Creates hardware D3D11 device with BGRA & Video Processor support.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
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
        let adapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| WallpaperError::win("IDXGIDevice::GetAdapter", e))?;
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent() }
            .map_err(|e| WallpaperError::win("IDXGIAdapter::GetParent(IDXGIFactory2)", e))?;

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
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        // SAFETY: Creates a composition swap chain for DirectComposition zero-copy presentation.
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
        // SAFETY: Creates DirectComposition root visual bound to `swap_chain`.
        let dcomp_visual = unsafe { dcomp_device.CreateVisual() }
            .map_err(|e| WallpaperError::win("IDCompositionDevice::CreateVisual", e))?;
        // SAFETY: Attaches swap chain to visual, roots visual on target HWND, and commits visual tree.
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

        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|e| WallpaperError::win("cast ID3D11VideoDevice", e))?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .map_err(|e| WallpaperError::win("cast ID3D11VideoContext", e))?;

        Ok(Self {
            _device: device,
            _context: context,
            dxgi_manager,
            dxgi_device_handle,
            video_device,
            video_context,
            vp_enumerator: None,
            vp: None,
            cached_output_view: None,
            configured_video_size: (0, 0),
            configured_scale: None,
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

    /// Blits a GPU-resident `NV12` texture directly to the cached swap chain backbuffer (`BGRA8`)
    /// on GPU using `ID3D11VideoContext::VideoProcessorBlt` (optimal speed, auto-processing off)
    /// and flips immediately via `Present(0, 0)`.
    pub fn present_nv12_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        subresource_index: u32,
        video_size: (u32, u32),
        scale: ScaleMode,
    ) -> Result<(), WallpaperError> {
        let lock = DxgiDeviceLock::acquire(&self.dxgi_manager, self.dxgi_device_handle)?;
        self.ensure_video_processor(video_size, scale)?;

        let (Some(vp_enum), Some(vp), Some(output_view)) = (
            self.vp_enumerator.as_ref(),
            self.vp.as_ref(),
            self.cached_output_view.as_ref(),
        ) else {
            return Err(WallpaperError::HardwareDecodeUnavailable(
                "video processor or output view not initialized".into(),
            ));
        };

        let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: subresource_index,
                },
            },
        };
        let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
        // SAFETY: Creates lightweight view over the DXVA NV12 surface; released right after Blt
        // so the hardware decoder surface pool is never starved.
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(
                    texture,
                    vp_enum,
                    &raw const input_desc,
                    Some(&raw mut input_view),
                )
                .map_err(|e| WallpaperError::win("CreateVideoProcessorInputView", e))?;
        }
        let input_view = input_view.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable("input view returned null".into())
        })?;

        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(input_view)),
            ..Default::default()
        }];

        // SAFETY: Executes GPU hardware NV12->BGRA8 conversion + scaling with zero CPU copy.
        let blt_res = unsafe {
            self.video_context
                .VideoProcessorBlt(vp, output_view, 0, &streams)
        };

        // SAFETY: Deterministically drop the owned `ID3D11VideoProcessorInputView` inside ManuallyDrop
        // so its COM refcount reaches 0 immediately and DXVA decode surfaces return to the pool.
        unsafe {
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurface);
        }
        drop(lock);

        blt_res.map_err(|e| WallpaperError::win("ID3D11VideoContext::VideoProcessorBlt", e))?;

        // Present(0, 0): our high-resolution waitable timer already paced to exact video PTS, so
        // SyncInterval=0 avoids extra VSync double-stalling and DWM compositor churn on high-Hz monitors.
        // SAFETY: Presents the FLIP_DISCARD composition swap chain to DirectComposition.
        unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)) }
            .ok()
            .map_err(|e| WallpaperError::win("IDXGISwapChain1::Present", e))?;

        Ok(())
    }

    fn ensure_video_processor(
        &mut self,
        video_size: (u32, u32),
        scale: ScaleMode,
    ) -> Result<(), WallpaperError> {
        let size = (video_size.0.max(1), video_size.1.max(1));
        let needs_rebuild = self.vp.is_none()
            || self.cached_output_view.is_none()
            || self.configured_video_size != size;

        if needs_rebuild {
            self.cached_output_view = None;
            self.vp = None;
            self.vp_enumerator = None;

            let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputWidth: size.0,
                InputHeight: size.1,
                OutputWidth: self.target_width,
                OutputHeight: self.target_height,
                // OPTIMAL_SPEED instructs GPU drivers to use the lowest-power fixed-function path.
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                ..Default::default()
            };

            // SAFETY: Creates GPU video processor enumerator & processor for NV12->BGRA8 scaling.
            let vp_enum = unsafe {
                self.video_device
                    .CreateVideoProcessorEnumerator(&raw const content_desc)
            }
            .map_err(|e| WallpaperError::win("CreateVideoProcessorEnumerator", e))?;

            // SAFETY: Creates GPU ID3D11VideoProcessor from the validated enumerator.
            let vp = unsafe { self.video_device.CreateVideoProcessor(&vp_enum, 0) }
                .map_err(|e| WallpaperError::win("CreateVideoProcessor", e))?;

            // Disable driver auto-processing filters (denoise, edge enhancement, deinterlace)
            // which otherwise execute costly shaders on the GPU 3D engine (>20% 3D load).
            // SAFETY: Configures stream 0 for lightweight progressive pass-through scaling.
            unsafe {
                self.video_context
                    .VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
                self.video_context.VideoProcessorSetStreamFrameFormat(
                    &vp,
                    0,
                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                );
                self.video_context.VideoProcessorSetStreamOutputRate(
                    &vp,
                    0,
                    D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL,
                    false,
                    None,
                );
            }

            // Cache swapchain backbuffer 0 output view across frames (valid for FLIP_DISCARD).
            // SAFETY: Buffer 0 is the persistent logical backbuffer for flip-model swap chains.
            let backbuffer: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0) }
                .map_err(|e| WallpaperError::win("IDXGISwapChain1::GetBuffer(0)", e))?;
            let output_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut output_view: Option<ID3D11VideoProcessorOutputView> = None;
            // SAFETY: Creates cached output view for backbuffer 0, reused on every frame.
            unsafe {
                self.video_device
                    .CreateVideoProcessorOutputView(
                        &backbuffer,
                        &vp_enum,
                        &raw const output_desc,
                        Some(&raw mut output_view),
                    )
                    .map_err(|e| WallpaperError::win("CreateVideoProcessorOutputView", e))?;
            }
            let output_view = output_view.ok_or_else(|| {
                WallpaperError::HardwareDecodeUnavailable("output view returned null".into())
            })?;

            self.vp_enumerator = Some(vp_enum);
            self.vp = Some(vp);
            self.cached_output_view = Some(output_view);
            self.configured_video_size = size;
            self.configured_scale = None;
        }

        if self.configured_scale != Some(scale)
            && let Some(vp) = self.vp.as_ref()
        {
            let (src, dst) =
                compute_scale_rects(size.0, size.1, self.target_width, self.target_height, scale);
            let src_rect = RECT {
                left: src.left,
                top: src.top,
                right: src.right,
                bottom: src.bottom,
            };
            let dst_rect = RECT {
                left: dst.left,
                top: dst.top,
                right: dst.right,
                bottom: dst.bottom,
            };
            // SAFETY: Updates source/destination crop & aspect rects only when geometry changes.
            unsafe {
                self.video_context.VideoProcessorSetStreamSourceRect(
                    vp,
                    0,
                    true,
                    Some(&raw const src_rect),
                );
                self.video_context.VideoProcessorSetStreamDestRect(
                    vp,
                    0,
                    true,
                    Some(&raw const dst_rect),
                );
            }
            self.configured_scale = Some(scale);
        }

        Ok(())
    }
}

impl Drop for D3D11Presenter {
    fn drop(&mut self) {
        self.cached_output_view = None;
        self.vp = None;
        self.vp_enumerator = None;
        if !self.dxgi_device_handle.is_invalid() {
            // SAFETY: Closes device handle obtained from `IMFDXGIDeviceManager::OpenDeviceHandle`.
            let _ = unsafe { self.dxgi_manager.CloseDeviceHandle(self.dxgi_device_handle) };
        }
    }
}
