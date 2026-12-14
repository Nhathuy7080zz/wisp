//! Asynchronous 1-time Media Foundation + WIC PNG thumbnail generator & disk cache for `wisp-ui`.
//!
//! Strict invariants:
//! - Audio streams are disabled (`ALL_STREAMS = false`, `FIRST_VIDEO_STREAM = true`) so `wisp-ui.exe`
//!   never initializes audio or appears in Windows Volume Mixer.
//! - Each video is decoded ONCE to a `320x180` PNG in `%LOCALAPPDATA%\wisp\thumbnails\<hash>.png`
//!   and never re-decoded on subsequent launches.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{GENERIC_WRITE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapEncoder, IWICBitmapFrameEncode, IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Video,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{GUID, PCWSTR};
use wisp_core::WispConfig;
use wisp_core::win32::{ComGuard, wide_null};

pub const THUMB_WIDTH: u32 = 320;
pub const THUMB_HEIGHT: u32 = 180;

/// Returns the deterministic disk cache path for a video's thumbnail PNG.
#[must_use]
pub fn thumbnail_cache_path(video_path: &Path) -> PathBuf {
    let hash = fnv1a_64(video_path.to_string_lossy().to_ascii_lowercase().as_bytes());
    WispConfig::state_dir()
        .join("thumbnails")
        .join(format!("{hash:016x}.png"))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Saves a top-down 32bpp `BGRA` pixel buffer as a PNG using Windows Imaging Component (WIC).
pub fn save_bgra_png(path: &Path, width: u32, height: u32, bgra: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
    }
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() < expected {
        return Err("BGRA buffer smaller than width*height*4".to_string());
    }

    // SAFETY: Creates standard WIC imaging factory on a COM-initialized thread.
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("CoCreateInstance(WICImagingFactory): {e}"))?;

    let wide_path = wide_null(&path.to_string_lossy());
    // SAFETY: Creates WIC stream targeting `path` with write access.
    let stream = unsafe { factory.CreateStream() }.map_err(|e| format!("CreateStream: {e}"))?;
    unsafe { stream.InitializeFromFilename(PCWSTR(wide_path.as_ptr()), GENERIC_WRITE.0) }
        .map_err(|e| format!("InitializeFromFilename: {e}"))?;

    // SAFETY: Creates PNG encoder bound to `stream`.
    let encoder: IWICBitmapEncoder =
        unsafe { factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()) }
            .map_err(|e| format!("CreateEncoder(PNG): {e}"))?;
    unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache) }
        .map_err(|e| format!("encoder.Initialize: {e}"))?;

    let mut frame: Option<IWICBitmapFrameEncode> = None;
    // SAFETY: Creates single PNG frame without extra property bag options.
    unsafe { encoder.CreateNewFrame(&raw mut frame, std::ptr::null_mut()) }
        .map_err(|e| format!("CreateNewFrame: {e}"))?;
    let frame = frame.ok_or_else(|| "CreateNewFrame returned null".to_string())?;

    let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
    let stride = width * 4;
    // SAFETY: Writes `height` scanlines of 32bpp BGRA pixels and commits the PNG cleanly.
    unsafe {
        frame
            .Initialize(None)
            .map_err(|e| format!("frame.Initialize: {e}"))?;
        frame
            .SetSize(width, height)
            .map_err(|e| format!("frame.SetSize: {e}"))?;
        frame
            .SetPixelFormat(&raw mut pixel_format)
            .map_err(|e| format!("frame.SetPixelFormat: {e}"))?;
        frame
            .WritePixels(height, stride, &bgra[..expected])
            .map_err(|e| format!("frame.WritePixels: {e}"))?;
        frame.Commit().map_err(|e| format!("frame.Commit: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("encoder.Commit: {e}"))?;
    }
    Ok(())
}

/// Background worker extracting 1-time video thumbnails without blocking UI rendering.
pub struct ThumbnailWorker {
    tx: Option<mpsc::Sender<PathBuf>>,
    queued: Arc<Mutex<HashSet<PathBuf>>>,
    thread: Option<JoinHandle<()>>,
}

impl ThumbnailWorker {
    pub fn start(notify_hwnd: HWND, notify_msg: u32) -> Self {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let queued = Arc::new(Mutex::new(HashSet::new()));
        let hwnd_raw = notify_hwnd.0 as usize;

        let handle = thread::Builder::new()
            .name("wisp-ui-thumbs".to_string())
            .spawn(move || {
                run_thumb_worker(&rx, hwnd_raw, notify_msg);
            })
            .ok();

        Self {
            tx: Some(tx),
            queued,
            thread: handle,
        }
    }

    /// Enqueues a video for 1-time thumbnail generation if its PNG cache file does not yet exist.
    pub fn ensure_thumbnail(&self, video_path: &Path) {
        if !video_path.exists() {
            return;
        }
        let cache = thumbnail_cache_path(video_path);
        if cache.exists() {
            return;
        }
        if let Ok(mut set) = self.queued.lock()
            && !set.insert(video_path.to_path_buf())
        {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(video_path.to_path_buf());
        }
    }
}

impl Drop for ThumbnailWorker {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_thumb_worker(rx: &mpsc::Receiver<PathBuf>, notify_hwnd_raw: usize, notify_msg: u32) {
    let Ok(_com) = ComGuard::init(COINIT_MULTITHREADED) else {
        return;
    };
    // SAFETY: Balanced with MFShutdown below before thread exit.
    if unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.is_err() {
        return;
    }

    while let Ok(video_path) = rx.recv() {
        let cache = thumbnail_cache_path(&video_path);
        if cache.exists() {
            continue;
        }
        if extract_video_thumbnail(&video_path, &cache).is_ok() && notify_hwnd_raw != 0 {
            let hwnd = HWND(notify_hwnd_raw as *mut core::ffi::c_void);
            // SAFETY: PostMessageW is thread-safe and notifies the UI thread to repaint.
            let _ = unsafe { PostMessageW(Some(hwnd), notify_msg, WPARAM(0), LPARAM(0)) };
        }
    }

    // SAFETY: Matches MFStartup above.
    let _ = unsafe { MFShutdown() };
}

fn extract_video_thumbnail(video_path: &Path, out_png: &Path) -> Result<(), String> {
    let mut attrs: Option<IMFAttributes> = None;
    // SAFETY: Creates MF attributes with software RGB32 conversion ONLY for single-frame thumbnails.
    unsafe { MFCreateAttributes(&raw mut attrs, 1) }
        .map_err(|e| format!("MFCreateAttributes: {e}"))?;
    let attrs = attrs.ok_or_else(|| "null IMFAttributes".to_string())?;
    unsafe { attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) }
        .map_err(|e| format!("SetUINT32(VIDEO_PROCESSING): {e}"))?;

    let wide_url = wide_null(&video_path.to_string_lossy());
    // SAFETY: Opens temporary IMFSourceReader for single keyframe extraction.
    let reader: IMFSourceReader =
        unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide_url.as_ptr()), Some(&attrs)) }
            .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;

    // Strict audio ban: never select audio streams even for thumbnailing.
    let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
    let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    // SAFETY: Disables all streams and selects ONLY first video stream.
    unsafe {
        reader
            .SetStreamSelection(all_streams, false)
            .map_err(|e| format!("SetStreamSelection(ALL): {e}"))?;
        reader
            .SetStreamSelection(first_video, true)
            .map_err(|e| format!("SetStreamSelection(VIDEO): {e}"))?;
    }

    // Request RGB32 output for direct WIC PNG encoding.
    // SAFETY: Creates RGB32 video media type.
    let out_type: IMFMediaType =
        unsafe { MFCreateMediaType() }.map_err(|e| format!("MFCreateMediaType: {e}"))?;
    unsafe {
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("SetGUID(MAJOR): {e}"))?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| format!("SetGUID(RGB32): {e}"))?;
        reader
            .SetCurrentMediaType(first_video, None, &out_type)
            .map_err(|e| format!("SetCurrentMediaType(RGB32): {e}"))?;
    }

    // Try seeking to 1.0 second to avoid pure-black intro frames; ignore error on ultra-short clips.
    let seek_pos = PROPVARIANT::from(10_000_000_i64);
    // SAFETY: Best-effort seek to 1s.
    let _ = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &raw const seek_pos) };

    let mut sample: Option<IMFSample> = None;
    for _ in 0..8 {
        let mut flags: u32 = 0;
        let mut ts: i64 = 0;
        let mut next_sample: Option<IMFSample> = None;
        // SAFETY: Reads one video sample.
        if unsafe {
            reader.ReadSample(
                first_video,
                0,
                None,
                Some(&raw mut flags),
                Some(&raw mut ts),
                Some(&raw mut next_sample),
            )
        }
        .is_err()
        {
            break;
        }
        if next_sample.is_some() {
            sample = next_sample;
            break;
        }
    }

    // Fallback to frame 0 if seeking to 1s hit EOF on a <1s clip.
    if sample.is_none() {
        let zero = PROPVARIANT::from(0_i64);
        // SAFETY: Rewinds to 0 and reads first frame.
        let _ = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &raw const zero) };
        let mut flags: u32 = 0;
        let mut ts: i64 = 0;
        let _ = unsafe {
            reader.ReadSample(
                first_video,
                0,
                None,
                Some(&raw mut flags),
                Some(&raw mut ts),
                Some(&raw mut sample),
            )
        };
    }

    let sample = sample.ok_or_else(|| "no video frame decoded".to_string())?;
    // SAFETY: Queries actual decoded frame dimensions from current media type.
    let cur_type = unsafe { reader.GetCurrentMediaType(first_video) }
        .map_err(|e| format!("GetCurrentMediaType: {e}"))?;
    let packed = unsafe { cur_type.GetUINT64(&MF_MT_FRAME_SIZE) }
        .map_err(|e| format!("GetUINT64(FRAME_SIZE): {e}"))?;
    let src_w = ((packed >> 32) as u32).max(1);
    let src_h = ((packed & 0xFFFF_FFFF) as u32).max(1);

    // SAFETY: Locks contiguous RGB32 buffer briefly, copies scaled thumbnail, and immediately unlocks.
    let buf: IMFMediaBuffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|e| format!("ConvertToContiguousBuffer: {e}"))?;
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut max_len: u32 = 0;
    let mut cur_len: u32 = 0;
    unsafe { buf.Lock(&raw mut ptr, Some(&raw mut max_len), Some(&raw mut cur_len)) }
        .map_err(|e| format!("IMFMediaBuffer::Lock: {e}"))?;

    let expected_src = (src_w as usize) * (src_h as usize) * 4;
    let scaled = if !ptr.is_null() && (cur_len as usize) >= expected_src {
        // SAFETY: `ptr` is valid for `cur_len` bytes while locked.
        let raw_slice = unsafe { std::slice::from_raw_parts(ptr, expected_src) };
        resize_cover_bgra(raw_slice, src_w, src_h, THUMB_WIDTH, THUMB_HEIGHT)
    } else {
        // SAFETY: Unlocks buffer before returning error.
        let _ = unsafe { buf.Unlock() };
        return Err("RGB32 buffer too small".to_string());
    };
    // SAFETY: Matches successful IMFMediaBuffer::Lock above.
    let _ = unsafe { buf.Unlock() };

    save_bgra_png(out_png, THUMB_WIDTH, THUMB_HEIGHT, &scaled)
}

/// Center-crops (`Fill`) and resizes a 32bpp `RGB32`/`BGRA` image cleanly to `(dst_w, dst_h)` with `alpha = 255`.
fn resize_cover_bgra(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let src_aspect = f64::from(src_w) / f64::from(src_h);
    let dst_aspect = f64::from(dst_w) / f64::from(dst_h);

    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
        let cw = (f64::from(src_h) * dst_aspect)
            .round()
            .clamp(1.0, f64::from(src_w));
        ((f64::from(src_w) - cw) * 0.5, 0.0, cw, f64::from(src_h))
    } else {
        let ch = (f64::from(src_w) / dst_aspect)
            .round()
            .clamp(1.0, f64::from(src_h));
        (0.0, (f64::from(src_h) - ch) * 0.5, f64::from(src_w), ch)
    };

    for dy in 0..dst_h {
        let sy = (crop_y + (f64::from(dy) + 0.5) * crop_h / f64::from(dst_h))
            .clamp(0.0, f64::from(src_h - 1)) as u32;
        for dx in 0..dst_w {
            let sx = (crop_x + (f64::from(dx) + 0.5) * crop_w / f64::from(dst_w))
                .clamp(0.0, f64::from(src_w - 1)) as u32;
            let s_idx = ((sy * src_w + sx) as usize) * 4;
            let d_idx = ((dy * dst_w + dx) as usize) * 4;
            out[d_idx] = src[s_idx];
            out[d_idx + 1] = src[s_idx + 1];
            out[d_idx + 2] = src[s_idx + 2];
            out[d_idx + 3] = 255;
        }
    }
    out
}

/// Discovers supported video files inside a directory (non-recursive + 1 level deep, sorted).
#[must_use]
pub fn scan_video_folder(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && is_supported_video(&p) {
            out.push(p);
        }
    }
    out.sort();
    out
}

#[must_use]
pub fn is_supported_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("mp4")
                || ext.eq_ignore_ascii_case("mkv")
                || ext.eq_ignore_ascii_case("webm")
                || ext.eq_ignore_ascii_case("mov")
                || ext.eq_ignore_ascii_case("avi")
        })
}
