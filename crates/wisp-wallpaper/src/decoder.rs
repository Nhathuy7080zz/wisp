use std::path::Path;

use tracing::{debug, info, warn};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample,
    IMFSourceReader, MF_LOW_LATENCY, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_D3D_MANAGER, MF_SOURCE_READER_D3D11_BIND_FLAGS, MF_SOURCE_READER_DISABLE_DXVA,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_STREAMTICK, MF_VERSION, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Video, MFSTARTUP_LITE, MFShutdown,
    MFStartup, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, Interface, PCWSTR};
use wisp_core::win32::wide_null;

use crate::error::WallpaperError;

/// RAII guard for Windows Media Foundation (`MFStartup` / `MFShutdown`).
pub struct MfGuard;

impl MfGuard {
    pub fn startup() -> Result<Self, WallpaperError> {
        // SAFETY: MFStartup initializes Media Foundation for this process (ref-counted by MF).
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
            .map_err(|e| WallpaperError::win("MFStartup", e))?;
        Ok(Self)
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        // SAFETY: Balanced with `MFStartup` above.
        let _ = unsafe { MFShutdown() };
    }
}

/// Output of reading one video sample from the hardware-accelerated `IMFSourceReader`.
pub enum DecodedFrame {
    /// Zero-copy GPU-resident `NV12` texture owned by DXVA/MF until `sample` is dropped.
    GpuFrame {
        texture: ID3D11Texture2D,
        subresource_index: u32,
        pts_100ns: i64,
        sample: IMFSample,
    },
    /// Stream reached EOF and cleanly rewound + flushed back to timestamp `0`.
    LoopRestarted,
    /// Non-frame metadata/tick event; caller should read the next sample immediately.
    Skip,
}

/// Hardware video-only zero-copy decoder using Media Foundation `IMFSourceReader` + `IMFDXGIDeviceManager`.
///
/// **Audio Ban Guarantee:** Immediately disables ALL streams (`MF_SOURCE_READER_ALL_STREAMS = false`)
/// and enables ONLY `MF_SOURCE_READER_FIRST_VIDEO_STREAM = true`. Zero audio decoders or WASAPI
/// renderers are ever initialized.
pub struct ZeroCopyVideoDecoder {
    reader: IMFSourceReader,
    video_width: u32,
    video_height: u32,
    frame_duration_100ns: i64,
}

impl ZeroCopyVideoDecoder {
    pub fn open(
        video_path: &Path,
        dxgi_manager: &IMFDXGIDeviceManager,
    ) -> Result<Self, WallpaperError> {
        if !video_path.exists() {
            return Err(WallpaperError::VideoNotFound(
                video_path.display().to_string(),
            ));
        }

        // 1. Configure SourceReader attributes for 100% GPU DXVA hardware decoding.
        let mut attrs: Option<IMFAttributes> = None;
        // SAFETY: Allocates an IMFAttributes store with capacity 5.
        unsafe { MFCreateAttributes(&raw mut attrs, 5) }
            .map_err(|e| WallpaperError::win("MFCreateAttributes", e))?;
        let attrs = attrs.ok_or_else(|| {
            WallpaperError::HardwareDecodeUnavailable("MFCreateAttributes returned null".into())
        })?;

        // SAFETY: Binds IMFDXGIDeviceManager and explicitly enables hardware MFTs & DXVA.
        // Keep MF_LOW_LATENCY = 0 so DXVA H.264/HEVC pipelining stays active (prevents 2x VDBox load).
        unsafe {
            attrs
                .SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, dxgi_manager)
                .map_err(|e| WallpaperError::win("SetUnknown(MF_SOURCE_READER_D3D_MANAGER)", e))?;
            attrs
                .SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)
                .map_err(|e| {
                    WallpaperError::win("SetUINT32(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS)", e)
                })?;
            attrs
                .SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 0)
                .map_err(|e| WallpaperError::win("SetUINT32(MF_SOURCE_READER_DISABLE_DXVA)", e))?;
            attrs
                .SetUINT32(&MF_LOW_LATENCY, 0)
                .map_err(|e| WallpaperError::win("SetUINT32(MF_LOW_LATENCY)", e))?;
            // Best-effort: shader-readable DXVA arrays let the presenter convert + scale on the 3D
            // engine in one pass. Drivers that ignore it fall back to VideoProcessorBlt.
            let _ = attrs.SetUINT32(
                &MF_SOURCE_READER_D3D11_BIND_FLAGS,
                (D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            );
        }

        let wide_path = wide_null(&video_path.to_string_lossy());
        // SAFETY: Creates an IMFSourceReader bound to our DXGI Device Manager.
        let reader =
            unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide_path.as_ptr()), Some(&attrs)) }
                .map_err(|e| WallpaperError::win("MFCreateSourceReaderFromURL", e))?;

        // 2. STRICT AUDIO BAN: deselect ALL streams first, then select ONLY the first video stream.
        let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        // SAFETY: Guarantees Media Foundation never instantiates audio decoders or WASAPI sessions.
        unsafe {
            reader
                .SetStreamSelection(all_streams, false)
                .map_err(|e| WallpaperError::win("SetStreamSelection(ALL, false)", e))?;
            reader
                .SetStreamSelection(first_video, true)
                .map_err(|e| WallpaperError::win("SetStreamSelection(FIRST_VIDEO, true)", e))?;
        }

        // 3. Negotiate NV12 output format for zero-copy DXVA GPU texture delivery.
        // SAFETY: Creates and configures video media type requesting NV12 GPU frames.
        let out_type: IMFMediaType = unsafe { MFCreateMediaType() }
            .map_err(|e| WallpaperError::win("MFCreateMediaType", e))?;
        unsafe {
            out_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| WallpaperError::win("SetGUID(MF_MT_MAJOR_TYPE)", e))?;
            out_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| WallpaperError::win("SetGUID(MF_MT_SUBTYPE, NV12)", e))?;
            reader
                .SetCurrentMediaType(first_video, None, &out_type)
                .map_err(|e| WallpaperError::win("SetCurrentMediaType(NV12)", e))?;
        }

        let mut decoder = Self {
            reader,
            video_width: 1920,
            video_height: 1080,
            frame_duration_100ns: 333_333,
        };
        decoder.refresh_media_type()?;

        info!(
            path = %video_path.display(),
            width = decoder.video_width,
            height = decoder.video_height,
            frame_ms = decoder.frame_duration_100ns as f64 / 10_000.0,
            "opened zero-copy hardware video-only stream (audio disabled)"
        );
        Ok(decoder)
    }

    #[must_use]
    pub const fn video_size(&self) -> (u32, u32) {
        (self.video_width, self.video_height)
    }

    #[must_use]
    pub const fn frame_duration_100ns(&self) -> i64 {
        self.frame_duration_100ns
    }

    /// Reads the next GPU-decoded `NV12` frame without copying pixels to CPU RAM.
    pub fn read_next_frame(&mut self) -> Result<DecodedFrame, WallpaperError> {
        let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut flags: u32 = 0;
        let mut timestamp: i64 = 0;
        let mut sample: Option<IMFSample> = None;

        // SAFETY: Synchronously pulls one decoded GPU sample from the first video stream.
        unsafe {
            self.reader
                .ReadSample(
                    first_video,
                    0,
                    None,
                    Some(&raw mut flags),
                    Some(&raw mut timestamp),
                    Some(&raw mut sample),
                )
                .map_err(|e| WallpaperError::win("IMFSourceReader::ReadSample", e))?;
        }

        if (flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
            debug!("MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED received; refreshing video metrics");
            self.refresh_media_type()?;
        }

        if (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            self.rewind_to_start()?;
            return Ok(DecodedFrame::LoopRestarted);
        }

        if (flags & (MF_SOURCE_READERF_STREAMTICK.0 as u32)) != 0 {
            return Ok(DecodedFrame::Skip);
        }

        let Some(sample) = sample else {
            return Ok(DecodedFrame::Skip);
        };

        // Zero-copy extraction: retrieve underlying IMFDXGIBuffer -> ID3D11Texture2D directly on GPU.
        // SAFETY: Valid IMFSample returned by ReadSample; never calls IMFMediaBuffer::Lock (no CPU readback).
        let media_buf: IMFMediaBuffer = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|e| WallpaperError::win("IMFSample::ConvertToContiguousBuffer", e))?;
        let dxgi_buf: IMFDXGIBuffer = media_buf.cast().map_err(|e| {
            WallpaperError::HardwareDecodeUnavailable(format!(
                "decoded buffer is not an IMFDXGIBuffer (refusing CPU software frame): {e}"
            ))
        })?;

        let mut raw_tex: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: Requests ID3D11Texture2D COM pointer directly from GPU-backed IMFDXGIBuffer.
        unsafe { dxgi_buf.GetResource(&ID3D11Texture2D::IID, &raw mut raw_tex) }
            .map_err(|e| WallpaperError::win("IMFDXGIBuffer::GetResource", e))?;
        if raw_tex.is_null() {
            return Err(WallpaperError::HardwareDecodeUnavailable(
                "IMFDXGIBuffer::GetResource returned null texture".into(),
            ));
        }
        // SAFETY: `GetResource` returned a newly AddRef'd ID3D11Texture2D COM pointer.
        let texture = unsafe { ID3D11Texture2D::from_raw(raw_tex) };
        // SAFETY: Queries DXVA texture array subresource index.
        let subresource_index = unsafe { dxgi_buf.GetSubresourceIndex() }
            .map_err(|e| WallpaperError::win("IMFDXGIBuffer::GetSubresourceIndex", e))?;

        Ok(DecodedFrame::GpuFrame {
            texture,
            subresource_index,
            pts_100ns: timestamp,
            sample,
        })
    }

    /// Seeks cleanly to a 100ns timestamp and flushes the decoder pipeline.
    pub fn seek_to_100ns(&self, pts_100ns: i64) -> Result<(), WallpaperError> {
        let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let pos = PROPVARIANT::from(pts_100ns.max(0));
        // SAFETY: Seeks to `pts_100ns` (100ns units) and flushes queued samples cleanly.
        unsafe {
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &raw const pos)
                .map_err(|e| WallpaperError::win("SetCurrentPosition", e))?;
            self.reader
                .Flush(first_video)
                .map_err(|e| WallpaperError::win("Flush(FIRST_VIDEO)", e))?;
        }
        Ok(())
    }

    fn rewind_to_start(&self) -> Result<(), WallpaperError> {
        self.seek_to_100ns(0)?;
        debug!("looped video stream cleanly back to 0");
        Ok(())
    }

    fn refresh_media_type(&mut self) -> Result<(), WallpaperError> {
        let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        // SAFETY: Queries current negotiated video media type for dimensions & frame rate.
        let current = unsafe { self.reader.GetCurrentMediaType(first_video) }
            .map_err(|e| WallpaperError::win("GetCurrentMediaType", e))?;

        if let Ok(packed_size) = unsafe { current.GetUINT64(&MF_MT_FRAME_SIZE) } {
            let width = (packed_size >> 32) as u32;
            let height = (packed_size & 0xFFFF_FFFF) as u32;
            if width > 0 && height > 0 {
                self.video_width = width;
                self.video_height = height;
            }
        } else {
            warn!("MF_MT_FRAME_SIZE unavailable on current media type");
        }

        // SAFETY: Queries packed rational frame rate (num/den) from current video media type.
        if let Ok(packed_fps) = unsafe { current.GetUINT64(&MF_MT_FRAME_RATE) } {
            let num = packed_fps >> 32;
            let den = packed_fps & 0xFFFF_FFFF;
            if num > 0 && den > 0 {
                self.frame_duration_100ns = ((10_000_000u64 * den) / num).max(10_000) as i64;
            }
        }
        Ok(())
    }
}
