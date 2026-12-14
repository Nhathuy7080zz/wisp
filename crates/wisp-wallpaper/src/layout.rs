use std::path::PathBuf;
use std::time::{Duration, Instant};

use wisp_core::{MonitorInfo, Rect, ScaleMode, WallpaperConfig};

/// Resolved wallpaper assignment for a single physical display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorWallpaperAssignment {
    pub monitor: MonitorInfo,
    pub video_path: PathBuf,
    pub scale: ScaleMode,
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
                });
            }
        } else if !config.video_path.trim().is_empty() {
            out.push(MonitorWallpaperAssignment {
                monitor: monitor.clone(),
                video_path: PathBuf::from(config.video_path.trim()),
                scale: config.scale,
            });
        }
    }
    out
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
}
