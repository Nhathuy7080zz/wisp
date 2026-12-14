use std::path::PathBuf;
use std::time::{Duration, Instant};

use wisp_core::{MonitorInfo, Rect, ScaleMode, WallpaperConfig};

/// Resolved wallpaper assignment for a single physical display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorWallpaperAssignment {
    pub monitor: MonitorInfo,
    pub video_path: PathBuf,
    pub scale: ScaleMode,
    pub max_fps: u32,
}

/// Normalized `[0.0, 1.0]` video source rectangle matching Media Foundation's `MFVideoNormalizedRect`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalizedRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Maps a monitor's virtual-screen bounds into coordinates relative to the desktop host window
/// (`Progman` or `WorkerW`), whose client origin corresponds to `(SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN)`.
#[must_use]
pub const fn compute_monitor_relative_rect(
    monitor_bounds: Rect,
    virtual_origin: (i32, i32),
) -> Rect {
    monitor_bounds.relative_to(virtual_origin.0, virtual_origin.1)
}

/// Computes `(source_rect, dest_rect)` for `ID3D11VideoContext::VideoProcessorBlt` scaling.
#[must_use]
pub fn compute_scale_rects(
    video_w: u32,
    video_h: u32,
    target_w: u32,
    target_h: u32,
    mode: ScaleMode,
) -> (Rect, Rect) {
    let vw = video_w.max(1) as i32;
    let vh = video_h.max(1) as i32;
    let tw = target_w.max(1) as i32;
    let th = target_h.max(1) as i32;

    let full_src = Rect::new(0, 0, vw, vh);
    let full_dst = Rect::new(0, 0, tw, th);

    match mode {
        ScaleMode::Stretch => (full_src, full_dst),
        ScaleMode::Fill => {
            let video_aspect = f64::from(vw) / f64::from(vh);
            let target_aspect = f64::from(tw) / f64::from(th);

            if (video_aspect - target_aspect).abs() < 1e-4 {
                return (full_src, full_dst);
            }

            if video_aspect > target_aspect {
                // Video is wider than target: crop left/right symmetrically.
                let crop_w = ((f64::from(vh) * target_aspect).round() as i32).clamp(1, vw);
                let left = (vw - crop_w) / 2;
                (Rect::new(left, 0, left + crop_w, vh), full_dst)
            } else {
                // Video is taller than target: crop top/bottom symmetrically.
                let crop_h = ((f64::from(vw) / target_aspect).round() as i32).clamp(1, vh);
                let top = (vh - crop_h) / 2;
                (Rect::new(0, top, vw, top + crop_h), full_dst)
            }
        }
        ScaleMode::Center => {
            // 1:1 pixel mapping centered on target: crop symmetrically if video > target,
            // or place centered inside target if video < target.
            let (src_l, src_r, dst_l, dst_r) = if vw >= tw {
                let left = (vw - tw) / 2;
                (left, left + tw, 0, tw)
            } else {
                let left = (tw - vw) / 2;
                (0, vw, left, left + vw)
            };
            let (src_t, src_b, dst_t, dst_b) = if vh >= th {
                let top = (vh - th) / 2;
                (top, top + th, 0, th)
            } else {
                let top = (th - vh) / 2;
                (0, vh, top, top + vh)
            };
            (
                Rect::new(src_l, src_t, src_r, src_b),
                Rect::new(dst_l, dst_t, dst_r, dst_b),
            )
        }
        ScaleMode::Fit => {
            let video_aspect = f64::from(vw) / f64::from(vh);
            let target_aspect = f64::from(tw) / f64::from(th);

            if (video_aspect - target_aspect).abs() < 1e-4 {
                return (full_src, full_dst);
            }

            if video_aspect > target_aspect {
                // Letterbox top/bottom.
                let fit_h = ((f64::from(tw) / video_aspect).round() as i32).clamp(1, th);
                let top = (th - fit_h) / 2;
                (full_src, Rect::new(0, top, tw, top + fit_h))
            } else {
                // Pillarbox left/right.
                let fit_w = ((f64::from(th) * video_aspect).round() as i32).clamp(1, tw);
                let left = (tw - fit_w) / 2;
                (full_src, Rect::new(left, 0, left + fit_w, th))
            }
        }
    }
}

/// Resolves per-monitor video assignments from `WallpaperConfig` and active monitors.
#[must_use]
pub fn resolve_monitor_assignments(
    monitors: &[MonitorInfo],
    config: &WallpaperConfig,
) -> Vec<MonitorWallpaperAssignment> {
    if !config.enabled {
        return Vec::new();
    }

    let mut out = Vec::new();
    for monitor in monitors {
        if let Some(override_cfg) = config
            .monitors
            .iter()
            .find(|m| m.monitor_index == monitor.index)
        {
            if !override_cfg.video_path.trim().is_empty() {
                out.push(MonitorWallpaperAssignment {
                    monitor: monitor.clone(),
                    video_path: PathBuf::from(override_cfg.video_path.trim()),
                    scale: override_cfg.scale,
                    max_fps: config.max_fps,
                });
            }
        } else if !config.video_path.trim().is_empty() {
            out.push(MonitorWallpaperAssignment {
                monitor: monitor.clone(),
                video_path: PathBuf::from(config.video_path.trim()),
                scale: config.scale,
                max_fps: config.max_fps,
            });
        }
    }
    out
}

/// Converts `(video_w, video_h, target_w, target_h, mode)` into `(NormalizedRect, Rect)`
/// suitable for `IMFMediaEngineEx::UpdateVideoStream`.
#[must_use]
pub fn compute_normalized_video_rects(
    video_w: u32,
    video_h: u32,
    target_w: u32,
    target_h: u32,
    mode: ScaleMode,
) -> (NormalizedRect, Rect) {
    let vw = video_w.max(1) as f32;
    let vh = video_h.max(1) as f32;
    let (src, dst) = compute_scale_rects(video_w, video_h, target_w, target_h, mode);
    let norm = NormalizedRect {
        left: (src.left as f32 / vw).clamp(0.0, 1.0),
        top: (src.top as f32 / vh).clamp(0.0, 1.0),
        right: (src.right as f32 / vw).clamp(0.0, 1.0),
        bottom: (src.bottom as f32 / vh).clamp(0.0, 1.0),
    };
    (norm, dst)
}

/// Computes how long to wait before presenting a decoded video sample whose Media Foundation
/// presentation timestamp is `sample_pts_100ns` (in 100-nanosecond ticks).
#[must_use]
pub fn compute_frame_delay(
    sample_pts_100ns: i64,
    start_pts_100ns: i64,
    playback_origin: Instant,
    now: Instant,
) -> Option<Duration> {
    let delta_100ns = sample_pts_100ns.saturating_sub(start_pts_100ns);
    if delta_100ns <= 0 {
        return None;
    }
    let target_offset = Duration::from_nanos((delta_100ns as u64).saturating_mul(100));
    let elapsed = now.saturating_duration_since(playback_origin);
    target_offset.checked_sub(elapsed)
}

/// Monotonic PTS presentation clock that prevents uncapped spin-loops even when a video container
/// omits or repeats timestamps, and re-anchors cleanly after pauses or long stalls.
#[derive(Debug, Clone)]
pub struct PresentationClock {
    origin: Instant,
    first_pts_100ns: Option<i64>,
    last_effective_pts_100ns: Option<i64>,
}

impl PresentationClock {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            origin: now,
            first_pts_100ns: None,
            last_effective_pts_100ns: None,
        }
    }

    /// Resets the clock (called after Pause -> Resume or EOS loop rewind).
    pub fn reset(&mut self, now: Instant) {
        self.origin = now;
        self.first_pts_100ns = None;
        self.last_effective_pts_100ns = None;
    }

    /// Returns the exact duration to wait before presenting the next frame.
    /// Guarantees strictly monotonic pacing using `fallback_frame_duration_100ns` whenever container
    /// timestamps stall or repeat, and re-anchors if playback fell >250 ms behind wall clock.
    pub fn delay_for_sample(
        &mut self,
        sample_pts_100ns: i64,
        fallback_frame_duration_100ns: i64,
        now: Instant,
    ) -> Option<Duration> {
        let step = fallback_frame_duration_100ns.max(10_000); // >= 1 ms safety floor

        let effective_pts = match self.last_effective_pts_100ns {
            None => {
                self.origin = now;
                self.first_pts_100ns = Some(sample_pts_100ns);
                self.last_effective_pts_100ns = Some(sample_pts_100ns);
                return None; // Present the very first frame immediately
            }
            Some(prev) => {
                // If container PTS failed to advance (0, duplicate, or out-of-order), synthesize monotonic PTS.
                let next = if sample_pts_100ns > prev {
                    sample_pts_100ns
                } else {
                    prev.saturating_add(step)
                };
                self.last_effective_pts_100ns = Some(next);
                next
            }
        };

        let start_pts = self.first_pts_100ns.unwrap_or(effective_pts);
        let delta_100ns = effective_pts.saturating_sub(start_pts).max(0) as u64;
        let target_offset = Duration::from_nanos(delta_100ns.saturating_mul(100));
        let elapsed = now.saturating_duration_since(self.origin);

        if let Some(remaining) = target_offset.checked_sub(elapsed) {
            // Clamp pathological gaps (e.g. corrupted PTS jump) to 1 second max.
            Some(remaining.min(Duration::from_secs(1)))
        } else {
            // If we fell behind by >250ms (system hiccup), re-anchor origin so we don't burst frames.
            if elapsed.saturating_sub(target_offset) > Duration::from_millis(250) {
                self.origin = now;
                self.first_pts_100ns = Some(effective_pts);
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisp_core::MonitorWallpaperConfig;

    #[test]
    fn maps_negative_virtual_desktop_coords_correctly() {
        let left = Rect::new(-1920, 0, 0, 1080);
        let right = Rect::new(0, 0, 2560, 1440);
        assert_eq!(
            compute_monitor_relative_rect(left, (-1920, 0)),
            Rect::new(0, 0, 1920, 1080)
        );
        assert_eq!(
            compute_monitor_relative_rect(right, (-1920, 0)),
            Rect::new(1920, 0, 4480, 1440)
        );
    }

    #[test]
    fn scale_fill_crops_ultrawide_video_on_16_9_screen() {
        // 3440x1440 video onto 1920x1080 screen -> crop horizontal symmetrically to 2560x1440.
        let (src, dst) = compute_scale_rects(3440, 1440, 1920, 1080, ScaleMode::Fill);
        assert_eq!(dst, Rect::new(0, 0, 1920, 1080));
        assert_eq!(src.height(), 1440);
        assert_eq!(src.width(), 2560);
        assert_eq!(src.left, 440);
    }

    #[test]
    fn scale_fit_letterboxes_wider_video() {
        // 1920x800 video onto 1920x1080 screen -> dest height 800, centered top=140.
        let (src, dst) = compute_scale_rects(1920, 800, 1920, 1080, ScaleMode::Fit);
        assert_eq!(src, Rect::new(0, 0, 1920, 800));
        assert_eq!(dst, Rect::new(0, 140, 1920, 940));
    }

    #[test]
    fn scale_stretch_uses_full_rects() {
        let (src, dst) = compute_scale_rects(1280, 720, 2560, 1080, ScaleMode::Stretch);
        assert_eq!(src, Rect::new(0, 0, 1280, 720));
        assert_eq!(dst, Rect::new(0, 0, 2560, 1080));
    }

    #[test]
    fn scale_center_handles_smaller_and_larger_videos() {
        // Smaller video 1280x720 centered on 1920x1080 -> dst (320, 180, 1600, 900).
        let (src, dst) = compute_scale_rects(1280, 720, 1920, 1080, ScaleMode::Center);
        assert_eq!(src, Rect::new(0, 0, 1280, 720));
        assert_eq!(dst, Rect::new(320, 180, 1600, 900));

        // Larger video 3840x2160 centered on 1920x1080 -> src (960, 540, 2880, 1620), full dst.
        let (src2, dst2) = compute_scale_rects(3840, 2160, 1920, 1080, ScaleMode::Center);
        assert_eq!(src2, Rect::new(960, 540, 2880, 1620));
        assert_eq!(dst2, Rect::new(0, 0, 1920, 1080));

        let (norm, dst_norm) =
            compute_normalized_video_rects(3840, 2160, 1920, 1080, ScaleMode::Center);
        assert!((norm.left - 0.25).abs() < 1e-4);
        assert!((norm.top - 0.25).abs() < 1e-4);
        assert!((norm.right - 0.75).abs() < 1e-4);
        assert!((norm.bottom - 0.75).abs() < 1e-4);
        assert_eq!(dst_norm, Rect::new(0, 0, 1920, 1080));
    }

    #[test]
    fn resolves_per_monitor_overrides_and_defaults() {
        let monitors = vec![
            MonitorInfo {
                index: 0,
                name: "DISPLAY1".to_string(),
                bounds: Rect::new(0, 0, 1920, 1080),
                work_area: Rect::new(0, 0, 1920, 1032),
                is_primary: true,
            },
            MonitorInfo {
                index: 1,
                name: "DISPLAY2".to_string(),
                bounds: Rect::new(1920, 0, 3840, 1080),
                work_area: Rect::new(1920, 0, 3840, 1032),
                is_primary: false,
            },
        ];
        let cfg = WallpaperConfig {
            enabled: true,
            video_path: "C:\\default.mp4".to_string(),
            scale: ScaleMode::Fill,
            max_fps: 0,
            library_folders: Vec::new(),
            library_files: Vec::new(),
            monitors: vec![MonitorWallpaperConfig {
                monitor_index: 1,
                video_path: "C:\\second.mp4".to_string(),
                scale: ScaleMode::Fit,
            }],
        };

        let assigned = resolve_monitor_assignments(&monitors, &cfg);
        assert_eq!(assigned.len(), 2);
        assert_eq!(assigned[0].video_path, PathBuf::from("C:\\default.mp4"));
        assert_eq!(assigned[0].scale, ScaleMode::Fill);
        assert_eq!(assigned[1].video_path, PathBuf::from("C:\\second.mp4"));
        assert_eq!(assigned[1].scale, ScaleMode::Fit);
    }

    #[test]
    fn computes_100ns_frame_pacing_delay() {
        let origin = Instant::now();
        let now = origin + Duration::from_millis(10);
        // 33.33ms = 333_333 ticks of 100ns -> expect ~23.33ms remaining.
        let delay = compute_frame_delay(333_333, 0, origin, now).unwrap();
        assert!(delay >= Duration::from_millis(23) && delay <= Duration::from_millis(24));

        // Frame already past due -> None.
        let past = origin + Duration::from_millis(50);
        assert_eq!(compute_frame_delay(333_333, 0, origin, past), None);
    }

    #[test]
    fn presentation_clock_prevents_uncapped_spin_on_duplicate_or_zero_pts() {
        let t0 = Instant::now();
        let mut clock = PresentationClock::new(t0);
        let dur_30fps = 333_333; // 33.333ms

        // Frame 0 presents immediately.
        assert_eq!(clock.delay_for_sample(0, dur_30fps, t0), None);

        // Frame 1 also has broken PTS=0 -> clock synthesizes +33.333ms delay instead of spinning!
        let d1 = clock
            .delay_for_sample(0, dur_30fps, t0 + Duration::from_millis(2))
            .unwrap();
        assert!(d1 >= Duration::from_millis(31) && d1 <= Duration::from_millis(32));

        // Frame 2 with valid PTS=666_666 at t0 + 35ms -> ~31.6ms delay.
        let d2 = clock
            .delay_for_sample(666_666, dur_30fps, t0 + Duration::from_millis(35))
            .unwrap();
        assert!(d2 >= Duration::from_millis(31) && d2 <= Duration::from_millis(32));
    }

    #[test]
    fn presentation_clock_reanchors_after_long_stall() {
        let t0 = Instant::now();
        let mut clock = PresentationClock::new(t0);
        let dur_30fps = 333_333;

        assert_eq!(clock.delay_for_sample(0, dur_30fps, t0), None);
        // Simulate 1-second system stall -> presents immediately AND re-anchors origin.
        let t_stall = t0 + Duration::from_secs(1);
        assert_eq!(clock.delay_for_sample(333_333, dur_30fps, t_stall), None);

        // Next frame (+33.3ms PTS) must wait ~33ms instead of bursting!
        let d_next = clock
            .delay_for_sample(666_666, dur_30fps, t_stall + Duration::from_millis(1))
            .unwrap();
        assert!(d_next >= Duration::from_millis(31) && d_next <= Duration::from_millis(33));
    }
}
