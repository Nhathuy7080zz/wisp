use wisp_core::Rect;

/// Standard Windows mouse wheel detent delta.
pub const WHEEL_DELTA: i32 = 120;

/// Checks whether screen cursor `(x, y)` lies inside any cached taskbar rectangle.
#[must_use]
pub fn is_point_over_any_rect(x: i32, y: i32, rects: &[Rect]) -> bool {
    rects.iter().any(|r| r.contains_point(x, y))
}

/// Pure accumulator for standard (`±120`) and high-resolution (`±30`, `±60`) mouse wheels.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WheelAccumulator {
    remainder: i32,
}

impl WheelAccumulator {
    #[must_use]
    pub const fn new() -> Self {
        Self { remainder: 0 }
    }

    /// Feeds raw Win32 `WM_MOUSEWHEEL` delta (`i16`) and returns whole notch steps (`+` up, `-` down).
    pub fn push_delta(&mut self, delta: i16) -> i32 {
        let total = self.remainder.saturating_add(i32::from(delta));
        let steps = total / WHEEL_DELTA;
        self.remainder = total % WHEEL_DELTA;
        steps
    }

    pub fn reset(&mut self) {
        self.remainder = 0;
    }
}

/// Computes the next scalar master volume (`[0.0, 1.0]`) and whether to clear mute.
#[must_use]
pub fn apply_volume_steps(
    current_scalar: f32,
    steps: i32,
    step_percent: f32,
    currently_muted: bool,
    unmute_on_scroll_up: bool,
) -> (f32, bool) {
    let clamped_current = current_scalar.clamp(0.0, 1.0);
    let step_scalar = (step_percent / 100.0).clamp(0.001, 0.5);
    let next = (clamped_current + (steps as f32) * step_scalar).clamp(0.0, 1.0);
    // Round to 4 decimals to prevent ugly IEEE-754 drift (e.g. 0.02 + 0.02 = 0.040000003).
    let next_clean = (next * 10_000.0).round() / 10_000.0;
    let should_unmute = currently_muted && unmute_on_scroll_up && steps > 0;
    (next_clean, should_unmute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_tests_multi_monitor_cached_taskbars() {
        let rects = vec![
            Rect::new(0, 1032, 1920, 1080),
            Rect::new(-1920, 1032, 0, 1080),
        ];
        assert!(is_point_over_any_rect(500, 1050, &rects));
        assert!(is_point_over_any_rect(-900, 1079, &rects));
        assert!(!is_point_over_any_rect(500, 1031, &rects));
        assert!(!is_point_over_any_rect(1920, 1050, &rects));
    }

    #[test]
    fn wheel_accumulator_handles_standard_and_high_res_wheels() {
        let mut acc = WheelAccumulator::new();
        assert_eq!(acc.push_delta(120), 1);
        assert_eq!(acc.push_delta(-240), -2);

        // High-res wheel emitting 40 per micro-tick: 3 ticks = 120 = 1 step.
        assert_eq!(acc.push_delta(40), 0);
        assert_eq!(acc.push_delta(40), 0);
        assert_eq!(acc.push_delta(40), 1);
        assert_eq!(acc.push_delta(-60), 0);
        assert_eq!(acc.push_delta(-60), -1);
    }

    #[test]
    fn volume_step_math_clamps_and_unmutes_properly() {
        let (vol, unmute) = apply_volume_steps(0.50, 1, 2.0, false, true);
        assert!((vol - 0.52).abs() < 1e-4);
        assert!(!unmute);

        let (vol_max, _) = apply_volume_steps(0.99, 5, 2.0, false, true);
        assert!((vol_max - 1.0).abs() < 1e-4);

        let (vol_min, _) = apply_volume_steps(0.01, -5, 2.0, false, true);
        assert!((vol_min - 0.0).abs() < 1e-4);

        let (vol_up_muted, unmute_up) = apply_volume_steps(0.30, 1, 2.0, true, true);
        assert!((vol_up_muted - 0.32).abs() < 1e-4);
        assert!(unmute_up);

        let (_, unmute_down) = apply_volume_steps(0.30, -1, 2.0, true, true);
        assert!(!unmute_down);

        let (_, unmute_disabled) = apply_volume_steps(0.30, 1, 2.0, true, false);
        assert!(!unmute_disabled);
    }
}
