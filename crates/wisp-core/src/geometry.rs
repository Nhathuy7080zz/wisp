use serde::{Deserialize, Serialize};

/// Axis-aligned integer screen rectangle matching Win32 `RECT` semantics (`[left, right)` x `[top, bottom)`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[must_use]
    pub const fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    #[must_use]
    pub const fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    #[must_use]
    pub const fn area(self) -> i64 {
        if self.is_empty() {
            0
        } else {
            (self.width() as i64) * (self.height() as i64)
        }
    }

    /// Returns `true` if `(x, y)` lies inside `[left, right)` x `[top, bottom)`.
    #[must_use]
    pub const fn contains_point(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// Returns `true` if `self` covers `target` within `tolerance_px` pixels on each edge.
    /// Used to detect both exact fullscreen and borderless fullscreen windows.
    #[must_use]
    pub const fn covers_within_tolerance(self, target: Self, tolerance_px: i32) -> bool {
        if self.is_empty() || target.is_empty() {
            return false;
        }
        let tol = if tolerance_px < 0 { 0 } else { tolerance_px };
        self.left <= target.left.saturating_add(tol)
            && self.top <= target.top.saturating_add(tol)
            && self.right >= target.right.saturating_sub(tol)
            && self.bottom >= target.bottom.saturating_sub(tol)
    }

    /// Computes intersection area with another rectangle.
    #[must_use]
    pub fn intersection_area(self, other: Self) -> i64 {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        Self::new(left, top, right, bottom).area()
    }

    /// Translates `self` into coordinates relative to `(origin_x, origin_y)`.
    #[must_use]
    pub const fn relative_to(self, origin_x: i32, origin_y: i32) -> Self {
        Self {
            left: self.left.saturating_sub(origin_x),
            top: self.top.saturating_sub(origin_y),
            right: self.right.saturating_sub(origin_x),
            bottom: self.bottom.saturating_sub(origin_y),
        }
    }
}

/// Returns `true` when a taskbar rectangle overlaps its host monitor by more than an 8px strip
/// in both dimensions — distinguishing a revealed taskbar from a 1–2px Auto-Hide peek strip.
#[must_use]
pub fn is_taskbar_revealed(taskbar_rect: Rect, monitor_rect: Rect) -> bool {
    if taskbar_rect.is_empty() || monitor_rect.is_empty() {
        return false;
    }
    let left = taskbar_rect.left.max(monitor_rect.left);
    let top = taskbar_rect.top.max(monitor_rect.top);
    let right = taskbar_rect.right.min(monitor_rect.right);
    let bottom = taskbar_rect.bottom.min(monitor_rect.bottom);
    (right - left) > 8 && (bottom - top) > 8
}

/// Snapshot of a physical display monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub is_primary: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_point_handles_negative_multimonitor_coords() {
        let left_taskbar = Rect::new(-1920, 1032, 0, 1080);
        assert!(left_taskbar.contains_point(-1920, 1032));
        assert!(left_taskbar.contains_point(-1, 1079));
        assert!(!left_taskbar.contains_point(0, 1050));
        assert!(!left_taskbar.contains_point(-500, 1031));
    }

    #[test]
    fn covers_within_tolerance_detects_borderless_fullscreen() {
        let monitor = Rect::new(0, 0, 2560, 1440);
        let exact = Rect::new(0, 0, 2560, 1440);
        let near_edge = Rect::new(1, 1, 2559, 1439);
        let windowed = Rect::new(10, 10, 2550, 1430);
        let oversized = Rect::new(-8, -8, 2568, 1448);

        assert!(exact.covers_within_tolerance(monitor, 2));
        assert!(near_edge.covers_within_tolerance(monitor, 2));
        assert!(!windowed.covers_within_tolerance(monitor, 2));
        assert!(oversized.covers_within_tolerance(monitor, 2));
    }

    #[test]
    fn relative_to_maps_virtual_desktop_origin() {
        let right_monitor = Rect::new(0, 0, 1920, 1080);
        let left_monitor = Rect::new(-1920, 0, 0, 1080);
        assert_eq!(
            left_monitor.relative_to(-1920, 0),
            Rect::new(0, 0, 1920, 1080)
        );
        assert_eq!(
            right_monitor.relative_to(-1920, 0),
            Rect::new(1920, 0, 3840, 1080)
        );
    }

    #[test]
    fn empty_rect_never_covers() {
        let monitor = Rect::new(0, 0, 1920, 1080);
        let empty = Rect::new(0, 0, 0, 0);
        assert!(empty.is_empty());
        assert!(!empty.covers_within_tolerance(monitor, 10));
    }

    #[test]
    fn taskbar_revealed_distinguishes_autohide_peek_on_all_edges() {
        let monitor = Rect::new(0, 0, 1920, 1080);
        // Bottom edge (Windows 11 default): revealed vs 2px Auto-Hide peek strip.
        assert!(is_taskbar_revealed(Rect::new(0, 1032, 1920, 1080), monitor));
        assert!(!is_taskbar_revealed(
            Rect::new(0, 1078, 1920, 1110),
            monitor
        ));

        // Top, left, right edges revealed vs collapsed.
        assert!(is_taskbar_revealed(Rect::new(0, 0, 1920, 48), monitor));
        assert!(!is_taskbar_revealed(Rect::new(0, -46, 1920, 2), monitor));
        assert!(is_taskbar_revealed(Rect::new(0, 0, 60, 1080), monitor));
        assert!(!is_taskbar_revealed(Rect::new(-58, 0, 2, 1080), monitor));
        assert!(is_taskbar_revealed(Rect::new(1860, 0, 1920, 1080), monitor));
        assert!(!is_taskbar_revealed(
            Rect::new(1918, 0, 1978, 1080),
            monitor
        ));

        // Multi-monitor with negative X coordinates.
        let left_mon = Rect::new(-1920, 0, 0, 1080);
        assert!(is_taskbar_revealed(
            Rect::new(-1920, 1032, 0, 1080),
            left_mon
        ));
        assert!(!is_taskbar_revealed(
            Rect::new(-1920, 1078, 0, 1110),
            left_mon
        ));
    }
}
