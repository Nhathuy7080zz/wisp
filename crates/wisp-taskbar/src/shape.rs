//! RoundedTB-style taskbar shapes: rounded corners, click-through margins and a dock-style
//! "dynamic" mode, applied as a window region on `Shell_TrayWnd` / `Shell_SecondaryTrayWnd`.
//!
//! The region only clips explorer's window; nothing is injected. Dynamic mode measures the
//! Start/app buttons and the tray through UI Automation (Win11 draws them in XAML, so the
//! legacy `MSTaskListWClass` rect no longer matches the icons).

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRoundRectRgn, DeleteObject, HGDIOBJ, HRGN, RGN_OR, SetWindowRgn,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition,
    TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId,
    UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
};
use wisp_core::TaskbarShapeConfig;

/// Gap kept around the measured buttons inside a dynamic-mode island (logical px).
const ISLAND_PADDING: u32 = 4;
/// The tray's overflow chevron is not exposed to UI Automation; reserve its width (logical px).
const TRAY_CHEVRON_LEAD: u32 = 24;
/// Below this height (physical px) a shape would make the bar unusable, so the full bar is kept.
const MIN_SHAPE_HEIGHT: i32 = 8;

/// One rounded rectangle of the region, in window-relative physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub radius: i32,
}

/// Horizontal extent `[start, end)` in window-relative physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: i32,
    pub end: i32,
}

/// What dynamic mode needs to know about a taskbar's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DynamicLayout {
    pub apps: Option<Span>,
    pub tray: Option<Span>,
}

/// Computes the region for a `width` x `height` taskbar window at `scale` (DPI / 96).
/// An empty result means "no region": the full, stock-shaped bar.
#[must_use]
pub fn compute_shape(
    width: i32,
    height: i32,
    scale: f32,
    cfg: &TaskbarShapeConfig,
    layout: Option<DynamicLayout>,
) -> Vec<RoundRect> {
    let px = |logical: u32| (logical as f32 * scale).round() as i32;
    let m = cfg.margin;
    let (left, top) = (px(m.left), px(m.top));
    let (right, bottom) = (width - px(m.right), height - px(m.bottom));
    if bottom - top < MIN_SHAPE_HEIGHT || right - left < MIN_SHAPE_HEIGHT {
        return Vec::new();
    }
    let radius = px(cfg.corner_radius).min((bottom - top) / 2);
    let island = |start: i32, end: i32| RoundRect {
        left: start.clamp(left, right),
        top,
        right: end.clamp(left, right),
        bottom,
        radius,
    };

    let apps = layout.filter(|_| cfg.dynamic).and_then(|l| l.apps);
    let Some(apps) = apps else {
        return vec![island(left, right)];
    };

    let pad = px(ISLAND_PADDING);
    let mut apps_island = island(apps.start - pad, apps.end + pad);
    let tray = layout
        .and_then(|l| l.tray)
        .filter(|_| cfg.show_tray)
        .map(|t| island(t.start - px(TRAY_CHEVRON_LEAD), right));

    match tray {
        // Centered icons with a long list can run into the tray: one island, no seam.
        Some(t) if apps_island.right >= t.left => {
            apps_island.left = apps_island.left.min(t.left);
            apps_island.right = t.right;
            vec![apps_island]
        }
        Some(t) => vec![apps_island, t],
        None => vec![apps_island],
    }
}

/// Owned GDI region, deleted on drop unless handed to the window manager.
struct OwnedRgn(HRGN);

impl OwnedRgn {
    fn round_rect(r: RoundRect) -> Option<Self> {
        let diameter = r.radius * 2;
        // SAFETY: Plain GDI allocation; the result is owned by `Self` and freed in `Drop`.
        let rgn = unsafe {
            CreateRoundRectRgn(r.left, r.top, r.right + 1, r.bottom + 1, diameter, diameter)
        };
        (!rgn.is_invalid()).then_some(Self(rgn))
    }

    fn into_raw(self) -> HRGN {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }
}

impl Drop for OwnedRgn {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a region we created and still own.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

/// Sets `rects` as the taskbar's window region, or removes the region when `rects` is empty.
#[must_use]
pub fn apply_region(hwnd: HWND, rects: &[RoundRect]) -> bool {
    let Some((first, rest)) = rects.split_first() else {
        // SAFETY: A null region restores the window's full shape.
        return unsafe { SetWindowRgn(hwnd, None, true) } != 0;
    };
    let Some(combined) = OwnedRgn::round_rect(*first) else {
        return false;
    };
    for r in rest {
        let Some(part) = OwnedRgn::round_rect(*r) else {
            return false;
        };
        // SAFETY: Both regions are valid; the destination may alias a source for RGN_OR.
        unsafe { CombineRgn(Some(combined.0), Some(combined.0), Some(part.0), RGN_OR) };
    }
    // SAFETY: On success the system owns the region, so ownership is released only then.
    if unsafe { SetWindowRgn(hwnd, Some(combined.0), true) } != 0 {
        let _ = combined.into_raw();
        true
    } else {
        false
    }
}

/// Reusable UI Automation objects for measuring taskbar buttons.
pub struct TaskbarProbe {
    automation: IUIAutomation,
    buttons: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
}

impl TaskbarProbe {
    /// Requires COM to be initialized on the calling thread.
    #[must_use]
    pub fn new() -> Option<Self> {
        // SAFETY: Standard in-proc COM activation of the UI Automation client.
        let automation: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let button_type = VARIANT::from(UIA_ButtonControlTypeId.0);
        // SAFETY: `automation` is a live IUIAutomation; arguments are valid for the call.
        let buttons =
            unsafe { automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &button_type) }
                .ok()?;
        // SAFETY: As above; the cache request lets one cross-process call return every rect.
        let cache = unsafe { automation.CreateCacheRequest() }.ok()?;
        // SAFETY: `cache` is a live cache request.
        unsafe {
            cache.AddProperty(UIA_ClassNamePropertyId).ok()?;
            cache.AddProperty(UIA_BoundingRectanglePropertyId).ok()?;
        }
        Some(Self {
            automation,
            buttons,
            cache,
        })
    }

    /// Measures the app-button and tray extents of `hwnd`, relative to `window` (its screen rect).
    #[must_use]
    pub fn measure(&self, hwnd: HWND, window: RECT) -> Option<DynamicLayout> {
        // SAFETY: All COM objects are live; `hwnd` is only used as an identifier by UIA.
        let found = unsafe {
            let root = self.automation.ElementFromHandle(hwnd).ok()?;
            root.FindAllBuildCache(TreeScope_Descendants, &self.buttons, &self.cache)
                .ok()?
        };
        let mut layout = DynamicLayout::default();
        // SAFETY: `found` is a live element array.
        let count = unsafe { found.Length() }.unwrap_or(0);
        for i in 0..count {
            // SAFETY: `i` is within `0..Length()`; cached properties were requested above.
            let Some((class, rect)) = (unsafe {
                found.GetElement(i).ok().and_then(|el| {
                    Some((
                        el.CachedClassName().ok()?,
                        el.CachedBoundingRectangle().ok()?,
                    ))
                })
            }) else {
                continue;
            };
            if rect.right <= rect.left {
                continue;
            }
            let span = Span {
                start: rect.left - window.left,
                end: rect.right - window.left,
            };
            let slot = if String::from_utf16_lossy(&class).starts_with("SystemTray.") {
                &mut layout.tray
            } else {
                &mut layout.apps
            };
            *slot = Some(slot.map_or(span, |s| Span {
                start: s.start.min(span.start),
                end: s.end.max(span.end),
            }));
        }
        Some(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisp_core::ShapeMargins;

    fn cfg(dynamic: bool, show_tray: bool) -> TaskbarShapeConfig {
        TaskbarShapeConfig {
            enabled: true,
            corner_radius: 8,
            margin: ShapeMargins::uniform(3),
            dynamic,
            show_tray,
            fill_on_maximize: true,
        }
    }

    const LAYOUT: DynamicLayout = DynamicLayout {
        apps: Some(Span { start: 0, end: 190 }),
        tray: Some(Span {
            start: 1727,
            end: 1920,
        }),
    };

    #[test]
    fn floating_bar_insets_margins_and_caps_radius() {
        let rects = compute_shape(1920, 32, 1.0, &cfg(false, true), None);
        assert_eq!(
            rects,
            vec![RoundRect {
                left: 3,
                top: 3,
                right: 1917,
                bottom: 29,
                radius: 8
            }]
        );
        let mut round = cfg(false, true);
        round.corner_radius = 32;
        assert_eq!(compute_shape(1920, 32, 1.0, &round, None)[0].radius, 13);
    }

    #[test]
    fn margins_scale_with_dpi() {
        let rects = compute_shape(2880, 48, 1.5, &cfg(false, true), None);
        assert_eq!((rects[0].left, rects[0].top, rects[0].radius), (5, 5, 12));
    }

    #[test]
    fn dynamic_mode_splits_apps_and_tray_islands() {
        let rects = compute_shape(1920, 32, 1.0, &cfg(true, true), Some(LAYOUT));
        assert_eq!(rects.len(), 2);
        assert_eq!((rects[0].left, rects[0].right), (3, 194));
        assert_eq!((rects[1].left, rects[1].right), (1703, 1917));

        let no_tray = compute_shape(1920, 32, 1.0, &cfg(true, false), Some(LAYOUT));
        assert_eq!(no_tray.len(), 1);
        assert_eq!(no_tray[0].right, 194);
    }

    #[test]
    fn dynamic_islands_merge_when_apps_reach_the_tray() {
        let crowded = DynamicLayout {
            apps: Some(Span {
                start: 400,
                end: 1710,
            }),
            ..LAYOUT
        };
        let rects = compute_shape(1920, 32, 1.0, &cfg(true, true), Some(crowded));
        assert_eq!(rects.len(), 1);
        assert_eq!((rects[0].left, rects[0].right), (396, 1917));
    }

    #[test]
    fn falls_back_to_floating_bar_without_measurement_or_dynamic() {
        let unmeasured = compute_shape(1920, 32, 1.0, &cfg(true, true), None);
        assert_eq!((unmeasured[0].left, unmeasured[0].right), (3, 1917));
        let static_mode = compute_shape(1920, 32, 1.0, &cfg(false, true), Some(LAYOUT));
        assert_eq!(static_mode.len(), 1);
    }

    #[test]
    fn degenerate_sizes_keep_the_stock_bar() {
        let mut thick = cfg(false, true);
        thick.margin = ShapeMargins::uniform(14);
        assert_eq!(compute_shape(1920, 32, 1.0, &thick, None), Vec::new());
    }
}
