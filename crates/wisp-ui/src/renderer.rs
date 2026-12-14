//! Direct2D + DirectWrite + WIC rendering engine for `wisp-ui`.
//!
//! Renders all 6 Windows 11 Fluent / Mica dark-mode screens identically onto both the live
//! `ID2D1HwndRenderTarget` (Mica translucent shell) and offscreen `IWICBitmap` targets for
//! visual QA (`--capture-screens`).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{GENERIC_READ, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap,
    ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapCacheOnDemand, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Interface, PCWSTR};
use wisp_core::win32::wide_null;
use wisp_core::{RgbaColor, ScaleMode, TaskbarAlignment, TaskbarStyle, UiLanguage};

use crate::app::{
    DipRect, HitRegion, ProcessListTarget, SHAPE_MARGIN_SLIDER_MAX, SHAPE_RADIUS_SLIDER_MAX,
    SliderKind, UiAction, UiState,
};
use crate::i18n::{
    Screen, TaskbarContext, alignment_label, context_label, nav_label, scale_label,
    screen_subtitle, style_label, t,
};
use crate::theme::{
    ACCENT, ACCENT_HOVER, ACCENT_SUBTLE, BG_CARD, BG_CARD_HOVER, BG_INPUT, BG_NAV_ACTIVE,
    BG_NAV_RAIL, BG_SHELL_MICA, BG_SHELL_OPAQUE, BG_SUBTLE, BG_SUBTLE_HOVER, BORDER_ACCENT,
    BORDER_HAIRLINE, BORDER_STRONG, CARD_GAP, CARD_RADIUS, CONTENT_PAD_X, CONTENT_PAD_Y,
    CTRL_RADIUS, DANGER, DANGER_BG, NAV_WIDTH, SUCCESS, SUCCESS_BG, TASKBAR_SWATCHES, TEXT_MUTED,
    TEXT_ON_ACCENT, TEXT_PRIMARY, TEXT_SECONDARY, WARNING, WARNING_BG, rgb, rgba,
};
use crate::thumbnails::{save_bgra_png, thumbnail_cache_path};

pub struct Typography {
    pub brand: IDWriteTextFormat,
    pub page_title: IDWriteTextFormat,
    pub section: IDWriteTextFormat,
    pub label: IDWriteTextFormat,
    pub label_center: IDWriteTextFormat,
    pub body: IDWriteTextFormat,
    pub body_wrap: IDWriteTextFormat,
    pub micro: IDWriteTextFormat,
    pub micro_center: IDWriteTextFormat,
    pub mono: IDWriteTextFormat,
    pub mono_lg: IDWriteTextFormat,
    pub mono_right: IDWriteTextFormat,
}

impl Typography {
    pub fn create(dwrite: &IDWriteFactory) -> Result<Self> {
        let make = |family: &str,
                    size: f32,
                    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
                    h_align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
                    v_align: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
                    wrap: bool|
         -> Result<IDWriteTextFormat> {
            let fam = wide_null(family);
            let loc = wide_null("en-US");
            // SAFETY: Creates DirectWrite text format with valid UTF-16 family and locale names.
            let fmt: IDWriteTextFormat = unsafe {
                dwrite.CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(loc.as_ptr()),
                )
            }
            .context("IDWriteFactory::CreateTextFormat")?;

            // SAFETY: Configures alignment, wrapping, and character trimming cleanly.
            unsafe {
                let _ = fmt.SetTextAlignment(h_align);
                let _ = fmt.SetParagraphAlignment(v_align);
                let _ = fmt.SetWordWrapping(if wrap {
                    DWRITE_WORD_WRAPPING_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                });
                if !wrap {
                    let trim = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
                        let _ = fmt.SetTrimming(&raw const trim, &ellipsis);
                    }
                }
            }
            Ok(fmt)
        };

        let ui = "Segoe UI";
        let mono = "Consolas";
        Ok(Self {
            brand: make(
                ui,
                19.0,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            page_title: make(
                ui,
                22.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?,
            section: make(
                ui,
                13.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            label: make(
                ui,
                13.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            label_center: make(
                ui,
                12.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body: make(
                ui,
                12.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body_wrap: make(
                ui,
                12.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?,
            micro: make(
                ui,
                11.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            micro_center: make(
                ui,
                11.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            mono: make(
                mono,
                12.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            mono_lg: make(
                mono,
                19.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            mono_right: make(
                mono,
                12.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
        })
    }
}

pub struct UiRenderer {
    d2d_factory: ID2D1Factory,
    wic_factory: IWICImagingFactory,
    typo: Typography,
    hwnd_target: Option<ID2D1HwndRenderTarget>,
    thumb_bitmaps: HashMap<String, ID2D1Bitmap>,
}

impl UiRenderer {
    pub fn new() -> Result<Self> {
        // SAFETY: Creates single-threaded Direct2D factory on the UI STA thread.
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory")?;
        // SAFETY: Creates shared DirectWrite factory.
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory")?;
        // SAFETY: Creates WIC imaging factory for loading cached PNG thumbnails and saving screenshots.
        let wic_factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .context("CoCreateInstance(WICImagingFactory)")?;

        let typo = Typography::create(&dwrite_factory)?;
        Ok(Self {
            d2d_factory,
            wic_factory,
            typo,
            hwnd_target: None,
            thumb_bitmaps: HashMap::new(),
        })
    }

    pub fn clear_thumbnail_cache(&mut self) {
        self.thumb_bitmaps.clear();
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32) {
        if let Some(rt) = &self.hwnd_target {
            let size = D2D_SIZE_U {
                width: width_px.max(1),
                height: height_px.max(1),
            };
            // SAFETY: Resizes live HWND render target to match WM_SIZE physical pixels.
            let _ = unsafe { rt.Resize(&raw const size) };
        }
    }

    /// Renders the live interactive window frame onto `hwnd` (with Windows 11 Mica translucency).
    pub fn render_hwnd(
        &mut self,
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        dpi: f32,
        state: &mut UiState,
    ) -> Result<()> {
        if self.hwnd_target.is_none() {
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: width_px.max(1),
                    height: height_px.max(1),
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            // SAFETY: Creates premultiplied-alpha D2D HWND render target over Windows 11 Mica backdrop.
            let target = unsafe {
                self.d2d_factory
                    .CreateHwndRenderTarget(&raw const rt_props, &raw const hwnd_props)
            }
            .context("CreateHwndRenderTarget")?;
            self.hwnd_target = Some(target);
        }

        let Some(hwnd_rt) = self.hwnd_target.clone() else {
            return Ok(());
        };
        // SAFETY: Synchronizes DIP scaling with monitor DPI.
        unsafe { hwnd_rt.SetDpi(dpi, dpi) };
        let rt: ID2D1RenderTarget = hwnd_rt.cast()?;
        let width_dip = width_px as f32 * 96.0 / dpi.max(96.0);
        let height_dip = height_px as f32 * 96.0 / dpi.max(96.0);

        let res = self.draw_frame(&rt, width_dip, height_dip, true, state);
        if res.is_err() {
            // Recreate device-dependent resources cleanly on D2DERR_RECREATE_TARGET.
            self.hwnd_target = None;
            self.thumb_bitmaps.clear();
        }
        res
    }

    /// Captures all 6 screens offscreen at `width x height` into PNG files for Impeccable visual QA.
    pub fn capture_all_screens(
        &mut self,
        out_dir: &Path,
        width: u32,
        height: u32,
        state: &mut UiState,
    ) -> Result<()> {
        std::fs::create_dir_all(out_dir)?;

        let names = [
            (Screen::Dashboard, "01-dashboard.png"),
            (Screen::Wallpapers, "02-wallpapers.png"),
            (Screen::Taskbar, "03-taskbar.png"),
            (Screen::VolumeTweaks, "04-volume-tweaks.png"),
            (Screen::PauseRules, "05-pause-gaming.png"),
            (Screen::System, "06-system.png"),
        ];

        for (screen, file_name) in names {
            state.screen = screen;
            state.scroll_y = 0.0;
            state.hovered_index = None;
            self.thumb_bitmaps.clear();

            // SAFETY: Allocates offscreen 32bpp PBGRA WIC bitmap for deterministic PNG export.
            let wic_bmp = unsafe {
                self.wic_factory.CreateBitmap(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnDemand,
                )
            }
            .context("IWICImagingFactory::CreateBitmap")?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            // SAFETY: Binds Direct2D software/WIC render target to `wic_bmp`.
            let rt = unsafe {
                self.d2d_factory
                    .CreateWicBitmapRenderTarget(&wic_bmp, &raw const rt_props)
            }
            .context("CreateWicBitmapRenderTarget")?;

            self.draw_frame(&rt, width as f32, height as f32, false, state)?;

            let stride = width * 4;
            let mut pixels = vec![0u8; (stride * height) as usize];
            // SAFETY: Copies rendered PBGRA pixels out of `wic_bmp` into `pixels`.
            unsafe { wic_bmp.CopyPixels(std::ptr::null(), stride, &mut pixels) }
                .context("IWICBitmap::CopyPixels")?;
            // Force opaque alpha for clean PNG viewing.
            for chunk in pixels.as_chunks_mut::<4>().0 {
                chunk[3] = 255;
            }
            save_bgra_png(&out_dir.join(file_name), width, height, &pixels)
                .map_err(|e| anyhow::anyhow!("save_bgra_png({file_name}): {e}"))?;
        }
        self.thumb_bitmaps.clear();
        Ok(())
    }

    fn load_thumb_bitmap(
        &mut self,
        rt: &ID2D1RenderTarget,
        video_path: &str,
    ) -> Option<ID2D1Bitmap> {
        if let Some(bmp) = self.thumb_bitmaps.get(video_path) {
            return Some(bmp.clone());
        }
        let cache = thumbnail_cache_path(Path::new(video_path));
        if !cache.exists() {
            return None;
        }
        let wide = wide_null(&cache.to_string_lossy());
        // SAFETY: Decodes cached PNG via WIC and converts to 32bpp PBGRA for Direct2D.
        let decoder = unsafe {
            self.wic_factory.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
        }
        .ok()?;
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let converter = unsafe { self.wic_factory.CreateFormatConverter() }.ok()?;
        unsafe {
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            let bmp = rt.CreateBitmapFromWicBitmap(&converter, None).ok()?;
            self.thumb_bitmaps
                .insert(video_path.to_string(), bmp.clone());
            Some(bmp)
        }
    }

    fn draw_frame(
        &mut self,
        rt: &ID2D1RenderTarget,
        width: f32,
        height: f32,
        use_mica_shell: bool,
        state: &mut UiState,
    ) -> Result<()> {
        let hovered_action = state
            .hovered_index
            .and_then(|idx| state.hits.get(idx).map(|h| h.action.clone()));
        let mut hits: Vec<HitRegion> = Vec::with_capacity(64);

        // Pre-load thumbnails for Wallpapers screen before BeginDraw borrows `self`.
        let thumb_paths: Vec<String> = if state.screen == Screen::Wallpapers {
            state.library_videos()
        } else {
            Vec::new()
        };
        for p in &thumb_paths {
            let _ = self.load_thumb_bitmap(rt, p);
        }

        // SAFETY: Standard BeginDraw / EndDraw frame bracket on valid ID2D1RenderTarget.
        unsafe { rt.BeginDraw() };

        let shell_bg = if use_mica_shell {
            BG_SHELL_MICA
        } else {
            BG_SHELL_OPAQUE
        };
        // SAFETY: Clears canvas cleanly with premultiplied Mica tint or opaque dark surface.
        unsafe { rt.Clear(Some(&raw const shell_bg)) };

        // 1. Left Navigation Rail
        draw_nav_rail(
            rt,
            &self.typo,
            height,
            state,
            hovered_action.as_ref(),
            &mut hits,
        );

        // 2. Scrollable Main Content Viewport
        let content_x = NAV_WIDTH + CONTENT_PAD_X;
        let content_w = (width - NAV_WIDTH - CONTENT_PAD_X * 2.0).max(400.0);
        let clip_rect = D2D_RECT_F {
            left: NAV_WIDTH,
            top: 0.0,
            right: width,
            bottom: height,
        };
        // SAFETY: Clips main content pane to area right of navigation rail.
        unsafe { rt.PushAxisAlignedClip(&raw const clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };

        let start_y = CONTENT_PAD_Y - state.scroll_y;
        let mut y = draw_page_header(rt, &self.typo, content_x, start_y, content_w, state);

        y = match state.screen {
            Screen::Dashboard => draw_dashboard(
                rt,
                &self.typo,
                content_x,
                y,
                content_w,
                state,
                hovered_action.as_ref(),
                &mut hits,
            ),
            Screen::Wallpapers => draw_wallpapers(
                rt,
                &self.typo,
                &self.thumb_bitmaps,
                content_x,
                y,
                content_w,
                state,
                hovered_action.as_ref(),
                &mut hits,
            ),
            Screen::Taskbar => draw_taskbar_studio(
                rt,
                &self.typo,
                content_x,
                y,
                content_w,
                state,
                hovered_action.as_ref(),
                &mut hits,
            ),
            Screen::VolumeTweaks => draw_volume_tweaks(
                rt,
                &self.typo,
                content_x,
                y,
                content_w,
                state,
                hovered_action.as_ref(),
                &mut hits,
            ),
            Screen::PauseRules => draw_pause_rules(
                rt,
                &self.typo,
                content_x,
                y,
                content_w,
                state,
                hovered_action.as_ref(),
                &mut hits,
            ),
            Screen::System => draw_system(
                rt,
                &self.typo,
                content_x,
                y,
                content_w,
                state,
                hovered_action.as_ref(),
                &mut hits,
            ),
        };

        let total_content_h = (y + state.scroll_y) + 28.0;
        state.max_scroll_y = (total_content_h - height).max(0.0);
        if state.scroll_y > state.max_scroll_y {
            state.scroll_y = state.max_scroll_y;
        }

        // Subtle scrollbar thumb when scrollable
        if state.max_scroll_y > 1.0 {
            let track_h = height - 16.0;
            let thumb_h = ((height / total_content_h) * track_h).clamp(32.0, track_h);
            let thumb_y = 8.0 + (state.scroll_y / state.max_scroll_y) * (track_h - thumb_h);
            fill_rounded(
                rt,
                DipRect::xywh(width - 8.0, thumb_y, 4.0, thumb_h),
                2.0,
                rgba(255, 255, 255, 0.20),
            );
        }

        // SAFETY: Balanced with PushAxisAlignedClip above.
        unsafe { rt.PopAxisAlignedClip() };

        // 3. Transient Toast Feedback (bottom-right)
        if let Some((toast_msg, is_err)) = state.active_toast() {
            let toast_w = 290.0_f32.min(content_w);
            let toast_rect = DipRect::xywh(width - toast_w - 22.0, height - 48.0, toast_w, 34.0);
            fill_rounded(rt, toast_rect, 8.0, rgb(24, 30, 40));
            stroke_rounded(
                rt,
                toast_rect,
                8.0,
                if is_err { DANGER } else { BORDER_ACCENT },
                1.0,
            );
            fill_circle(
                rt,
                toast_rect.left + 16.0,
                toast_rect.top + 17.0,
                4.0,
                if is_err { DANGER } else { SUCCESS },
            );
            draw_text(
                rt,
                toast_msg,
                &self.typo.body,
                DipRect::new(
                    toast_rect.left + 28.0,
                    toast_rect.top,
                    toast_rect.right - 12.0,
                    toast_rect.bottom,
                ),
                TEXT_PRIMARY,
            );
        }

        // SAFETY: Commits Direct2D frame.
        unsafe { rt.EndDraw(None, None) }.context("ID2D1RenderTarget::EndDraw")?;

        state.hits = hits;
        Ok(())
    }
}

// ---------- Navigation Rail & Header ----------

fn draw_nav_rail(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    height: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) {
    let rail = DipRect::xywh(0.0, 0.0, NAV_WIDTH, height);
    fill_rect(rt, rail, BG_NAV_RAIL);
    draw_line(
        rt,
        NAV_WIDTH - 0.5,
        0.0,
        NAV_WIDTH - 0.5,
        height,
        BORDER_HAIRLINE,
        1.0,
    );

    // Brand mark + version
    fill_rounded(
        rt,
        DipRect::xywh(18.0, 20.0, 28.0, 28.0),
        7.0,
        ACCENT_SUBTLE,
    );
    stroke_rounded(
        rt,
        DipRect::xywh(18.0, 20.0, 28.0, 28.0),
        7.0,
        BORDER_ACCENT,
        1.0,
    );
    // Minimal wisp wave glyph inside mark
    draw_line(rt, 24.0, 35.0, 30.0, 28.0, ACCENT, 2.0);
    draw_line(rt, 30.0, 28.0, 34.0, 38.0, ACCENT, 2.0);
    draw_line(rt, 34.0, 38.0, 40.0, 30.0, ACCENT_HOVER, 2.0);

    draw_text(
        rt,
        "wisp",
        &typo.brand,
        DipRect::xywh(56.0, 18.0, 80.0, 24.0),
        TEXT_PRIMARY,
    );
    draw_text(
        rt,
        concat!("v", env!("CARGO_PKG_VERSION")),
        &typo.mono,
        DipRect::xywh(56.0, 37.0, 90.0, 16.0),
        TEXT_MUTED,
    );

    // 6 Screen Navigation Items
    let lang = state.lang();
    let mut y = 76.0;
    for screen in Screen::ALL {
        let rect = DipRect::xywh(12.0, y, NAV_WIDTH - 24.0, 38.0);
        let action = UiAction::SelectScreen(screen);
        let active = state.screen == screen;
        let is_hover = hovered == Some(&action);

        if active {
            fill_rounded(rt, rect, CTRL_RADIUS, BG_NAV_ACTIVE);
            fill_rounded(
                rt,
                DipRect::xywh(rect.left + 2.0, rect.top + 9.0, 3.0, 20.0),
                1.5,
                ACCENT,
            );
        } else if is_hover {
            fill_rounded(rt, rect, CTRL_RADIUS, BG_SUBTLE_HOVER);
        }

        // Small geometric icon indicator
        let dot_color = if active { ACCENT } else { TEXT_MUTED };
        draw_nav_icon(rt, screen, rect.left + 18.0, rect.top + 19.0, dot_color);

        draw_text(
            rt,
            nav_label(lang, screen),
            &typo.label,
            DipRect::new(rect.left + 36.0, rect.top, rect.right - 10.0, rect.bottom),
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
        );

        hits.push(HitRegion { rect, action });
        y += 42.0;
    }

    // Bottom Daemon Connection Pill
    let footer = DipRect::xywh(14.0, height - 48.0, NAV_WIDTH - 28.0, 32.0);
    fill_rounded(rt, footer, CTRL_RADIUS, BG_SUBTLE);
    stroke_rounded(rt, footer, CTRL_RADIUS, BORDER_HAIRLINE, 1.0);
    let conn_color = if state.daemon_connected {
        SUCCESS
    } else {
        WARNING
    };
    fill_circle(rt, footer.left + 14.0, footer.top + 16.0, 4.0, conn_color);
    let conn_label = if state.daemon_connected {
        t(lang, "daemon_connected")
    } else {
        t(lang, "daemon_offline")
    };
    draw_text(
        rt,
        conn_label,
        &typo.micro,
        DipRect::new(
            footer.left + 25.0,
            footer.top,
            footer.right - 8.0,
            footer.bottom,
        ),
        TEXT_SECONDARY,
    );
}

fn draw_nav_icon(rt: &ID2D1RenderTarget, screen: Screen, cx: f32, cy: f32, color: D2D1_COLOR_F) {
    match screen {
        Screen::Dashboard => {
            stroke_rounded(
                rt,
                DipRect::xywh(cx - 6.0, cy - 6.0, 5.0, 5.0),
                1.0,
                color,
                1.3,
            );
            stroke_rounded(
                rt,
                DipRect::xywh(cx + 1.0, cy - 6.0, 5.0, 5.0),
                1.0,
                color,
                1.3,
            );
            stroke_rounded(
                rt,
                DipRect::xywh(cx - 6.0, cy + 1.0, 5.0, 5.0),
                1.0,
                color,
                1.3,
            );
            stroke_rounded(
                rt,
                DipRect::xywh(cx + 1.0, cy + 1.0, 5.0, 5.0),
                1.0,
                color,
                1.3,
            );
        }
        Screen::Wallpapers => {
            stroke_rounded(
                rt,
                DipRect::xywh(cx - 7.0, cy - 5.0, 14.0, 10.0),
                2.0,
                color,
                1.4,
            );
            draw_line(rt, cx - 2.0, cy - 2.0, cx + 3.0, cy, color, 1.4);
            draw_line(rt, cx + 3.0, cy, cx - 2.0, cy + 2.0, color, 1.4);
        }
        Screen::Taskbar => {
            stroke_rounded(
                rt,
                DipRect::xywh(cx - 7.0, cy - 5.0, 14.0, 10.0),
                2.0,
                color,
                1.4,
            );
            draw_line(rt, cx - 6.0, cy + 2.0, cx + 6.0, cy + 2.0, color, 1.6);
        }
        Screen::VolumeTweaks => {
            draw_line(rt, cx - 6.0, cy - 3.0, cx + 6.0, cy - 3.0, color, 1.4);
            fill_circle(rt, cx - 1.0, cy - 3.0, 2.3, color);
            draw_line(rt, cx - 6.0, cy + 3.0, cx + 6.0, cy + 3.0, color, 1.4);
            fill_circle(rt, cx + 3.0, cy + 3.0, 2.3, color);
        }
        Screen::PauseRules => {
            fill_rounded(rt, DipRect::xywh(cx - 4.5, cy - 5.5, 3.0, 11.0), 1.0, color);
            fill_rounded(rt, DipRect::xywh(cx + 1.5, cy - 5.5, 3.0, 11.0), 1.0, color);
        }
        Screen::System => {
            stroke_rounded(
                rt,
                DipRect::xywh(cx - 5.5, cy - 5.5, 11.0, 11.0),
                5.5,
                color,
                1.5,
            );
            fill_circle(rt, cx, cy, 2.0, color);
        }
    }
}

fn draw_page_header(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    y: f32,
    w: f32,
    state: &UiState,
) -> f32 {
    let lang = state.lang();
    draw_text(
        rt,
        nav_label(lang, state.screen),
        &typo.page_title,
        DipRect::xywh(x, y, w, 30.0),
        TEXT_PRIMARY,
    );
    draw_text(
        rt,
        screen_subtitle(lang, state.screen),
        &typo.body,
        DipRect::xywh(x, y + 30.0, w, 20.0),
        TEXT_SECONDARY,
    );
    y + 64.0
}

// ---------- Screen 1: Dashboard ----------

#[allow(clippy::too_many_arguments)]
fn draw_dashboard(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();
    let paused = state.status.as_ref().is_some_and(|s| s.paused);
    let reason = state
        .status
        .as_ref()
        .and_then(|s| s.pause_reason.as_deref());

    // 1. Hero Status Card
    let hero = DipRect::xywh(x, y, w, 92.0);
    draw_card(rt, hero, false);

    let (pill_bg, status_dot, title) = if paused {
        (WARNING_BG, WARNING, t(lang, "status_paused"))
    } else {
        (SUCCESS_BG, SUCCESS, t(lang, "status_running"))
    };

    fill_rounded(
        rt,
        DipRect::xywh(hero.left + 18.0, hero.top + 18.0, 10.0, 56.0),
        5.0,
        pill_bg,
    );
    fill_circle(rt, hero.left + 23.0, hero.top + 46.0, 4.5, status_dot);

    draw_text(
        rt,
        title,
        &typo.section,
        DipRect::xywh(hero.left + 40.0, hero.top + 18.0, w - 210.0, 22.0),
        TEXT_PRIMARY,
    );
    let sub_text = match (paused, reason) {
        (true, Some(r)) => format!("{} {r}", t(lang, "pause_reason_prefix")),
        _ => t(lang, "active_desc").to_string(),
    };
    draw_text(
        rt,
        &sub_text,
        &typo.body,
        DipRect::xywh(hero.left + 40.0, hero.top + 42.0, w - 210.0, 20.0),
        TEXT_SECONDARY,
    );
    if let Some(st) = &state.status {
        let meta = format!(
            "PID {}  •  {}s uptime  •  v{}",
            st.pid, st.uptime_secs, st.version
        );
        draw_text(
            rt,
            &meta,
            &typo.mono,
            DipRect::xywh(hero.left + 40.0, hero.top + 64.0, w - 210.0, 16.0),
            TEXT_MUTED,
        );
    }

    let cta_rect = DipRect::xywh(hero.right - 140.0, hero.top + 28.0, 122.0, 36.0);
    let cta_action = UiAction::TogglePause;
    let cta_label = if paused {
        t(lang, "btn_resume")
    } else {
        t(lang, "btn_pause")
    };
    draw_primary_button(rt, typo, cta_rect, cta_label, hovered == Some(&cta_action));
    hits.push(HitRegion {
        rect: cta_rect,
        action: cta_action,
    });
    y += 108.0;

    // 2. Telemetry Strip (5 tabular monospace cards)
    draw_text(
        rt,
        t(lang, "sec_telemetry"),
        &typo.section,
        DipRect::xywh(x, y, w, 24.0),
        TEXT_PRIMARY,
    );
    y += 30.0;

    let (cpu_s, ram_s, fps_s, ah_s, hook_s, ah_ok, hook_on) = if let Some(st) = &state.status {
        (
            format!("{:.1}%", st.cpu_percent),
            format!("{:.1} MB", st.working_set_mb),
            format!("{:.1}", st.current_fps),
            if st.taskbar_autohide {
                t(lang, "state_on")
            } else {
                t(lang, "state_off")
            }
            .to_string(),
            if st.volume_hook_installed {
                t(lang, "state_attached")
            } else {
                t(lang, "state_unhooked")
            }
            .to_string(),
            st.taskbar_autohide,
            st.volume_hook_installed,
        )
    } else {
        (
            "—".to_string(),
            "—".to_string(),
            "—".to_string(),
            "—".to_string(),
            "—".to_string(),
            false,
            false,
        )
    };

    let metrics = [
        (t(lang, "metric_cpu"), cpu_s, TEXT_PRIMARY),
        (t(lang, "metric_ram"), ram_s, TEXT_PRIMARY),
        (t(lang, "metric_fps"), fps_s, ACCENT),
        (
            t(lang, "metric_autohide"),
            ah_s,
            if ah_ok { SUCCESS } else { TEXT_SECONDARY },
        ),
        (
            t(lang, "metric_hook"),
            hook_s,
            if hook_on { SUCCESS } else { WARNING },
        ),
    ];

    let cols = 5.0;
    let gap = 10.0;
    let tile_w = (w - gap * (cols - 1.0)) / cols;
    for (i, (label, val, val_color)) in metrics.iter().enumerate() {
        let r = DipRect::xywh(x + i as f32 * (tile_w + gap), y, tile_w, 74.0);
        draw_card(rt, r, false);
        draw_text(
            rt,
            label,
            &typo.micro,
            DipRect::xywh(r.left + 14.0, r.top + 12.0, r.width() - 24.0, 16.0),
            TEXT_SECONDARY,
        );
        draw_text(
            rt,
            val,
            &typo.mono_lg,
            DipRect::xywh(r.left + 14.0, r.top + 34.0, r.width() - 24.0, 28.0),
            *val_color,
        );
    }
    y += 92.0;

    // 3. Quick Module Controls (2x2 Grid)
    draw_text(
        rt,
        t(lang, "sec_modules"),
        &typo.section,
        DipRect::xywh(x, y, w, 24.0),
        TEXT_PRIMARY,
    );
    y += 30.0;

    let modules = [
        (
            t(lang, "mod_wallpaper"),
            t(lang, "mod_wallpaper_desc"),
            state.config.wallpaper.enabled,
            UiAction::ToggleWallpaper,
        ),
        (
            t(lang, "mod_taskbar"),
            t(lang, "mod_taskbar_desc"),
            state.config.taskbar.enabled,
            UiAction::ToggleTaskbar,
        ),
        (
            t(lang, "mod_volume"),
            t(lang, "mod_volume_desc"),
            state.config.volume.enabled,
            UiAction::ToggleVolume,
        ),
        (
            t(lang, "mod_tweaks"),
            t(lang, "mod_tweaks_desc"),
            state.config.tweaks.enabled,
            UiAction::ToggleTweaks,
        ),
    ];

    let mod_w = (w - CARD_GAP) * 0.5;
    let mod_h = 74.0;
    for (idx, (title_m, desc_m, enabled, action)) in modules.into_iter().enumerate() {
        let col = (idx % 2) as f32;
        let row = (idx / 2) as f32;
        let r = DipRect::xywh(
            x + col * (mod_w + CARD_GAP),
            y + row * (mod_h + CARD_GAP),
            mod_w,
            mod_h,
        );
        let is_hover = hovered == Some(&action);
        draw_card(rt, r, is_hover);
        draw_text(
            rt,
            title_m,
            &typo.label,
            DipRect::xywh(r.left + 16.0, r.top + 16.0, r.width() - 80.0, 20.0),
            TEXT_PRIMARY,
        );
        draw_text(
            rt,
            desc_m,
            &typo.body,
            DipRect::xywh(r.left + 16.0, r.top + 39.0, r.width() - 80.0, 18.0),
            TEXT_SECONDARY,
        );
        draw_toggle(rt, r.right - 58.0, r.top + 26.0, enabled, true);
        hits.push(HitRegion { rect: r, action });
    }
    y + 2.0 * (mod_h + CARD_GAP)
}

// ---------- Screen 2: Wallpapers ----------

#[allow(clippy::too_many_arguments)]
fn draw_wallpapers(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    thumbs: &HashMap<String, ID2D1Bitmap>,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();

    // 1. Multi-monitor selector strip
    draw_text(
        rt,
        t(lang, "wp_monitors"),
        &typo.section,
        DipRect::xywh(x, y, w, 22.0),
        TEXT_PRIMARY,
    );
    y += 28.0;

    let mut mx = x;
    let all_rect = DipRect::xywh(mx, y, 134.0, 32.0);
    let all_act = UiAction::SelectMonitor(None);
    draw_pill_button(
        rt,
        typo,
        all_rect,
        t(lang, "wp_all_monitors"),
        state.selected_monitor.is_none(),
        hovered == Some(&all_act),
    );
    hits.push(HitRegion {
        rect: all_rect,
        action: all_act,
    });
    mx += 142.0;

    if let Some(st) = &state.status {
        for mon in &st.monitors {
            let label = format!("Monitor {} ({}×{})", mon.index + 1, mon.width, mon.height);
            let mw = 172.0;
            if mx + mw > x + w {
                break;
            }
            let r = DipRect::xywh(mx, y, mw, 32.0);
            let act = UiAction::SelectMonitor(Some(mon.index));
            draw_pill_button(
                rt,
                typo,
                r,
                &label,
                state.selected_monitor == Some(mon.index),
                hovered == Some(&act),
            );
            hits.push(HitRegion {
                rect: r,
                action: act,
            });
            mx += mw + 8.0;
        }
    }

    if let Some(mon_idx) = state.selected_monitor
        && state
            .config
            .wallpaper
            .monitors
            .iter()
            .any(|m| m.monitor_index == mon_idx)
    {
        let clr_rect = DipRect::xywh(x + w - 108.0, y, 108.0, 32.0);
        let clr_act = UiAction::ClearMonitorOverride(mon_idx);
        draw_secondary_button(
            rt,
            typo,
            clr_rect,
            t(lang, "wp_clear_override"),
            hovered == Some(&clr_act),
        );
        hits.push(HitRegion {
            rect: clr_rect,
            action: clr_act,
        });
    }
    y += 44.0;

    // 2. Controls Bar (ScaleMode + FPS Limit + Add Video/Folder actions)
    let ctrl_card = DipRect::xywh(x, y, w, 104.0);
    draw_card(rt, ctrl_card, false);

    // Row 1 inside card: Scale Mode + Add buttons
    draw_text(
        rt,
        t(lang, "wp_scale_mode"),
        &typo.body,
        DipRect::xywh(ctrl_card.left + 16.0, ctrl_card.top + 14.0, 130.0, 28.0),
        TEXT_SECONDARY,
    );
    let active_scale = state.active_scale_for_selection();
    let scales = [
        ScaleMode::Fill,
        ScaleMode::Fit,
        ScaleMode::Center,
        ScaleMode::Stretch,
    ];
    let mut sx = ctrl_card.left + 146.0;
    for sc in scales {
        let r = DipRect::xywh(sx, ctrl_card.top + 14.0, 74.0, 28.0);
        let act = UiAction::SetScaleMode(sc);
        draw_pill_button(
            rt,
            typo,
            r,
            scale_label(sc),
            active_scale == sc,
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: r,
            action: act,
        });
        sx += 80.0;
    }

    // Add Video / Add Folder buttons on right
    let add_folder_r = DipRect::xywh(ctrl_card.right - 134.0, ctrl_card.top + 14.0, 118.0, 30.0);
    let add_folder_act = UiAction::AddVideoFolder;
    draw_secondary_button(
        rt,
        typo,
        add_folder_r,
        t(lang, "wp_add_folder"),
        hovered == Some(&add_folder_act),
    );
    hits.push(HitRegion {
        rect: add_folder_r,
        action: add_folder_act,
    });

    let add_vid_r = DipRect::xywh(add_folder_r.left - 126.0, ctrl_card.top + 14.0, 118.0, 30.0);
    let add_vid_act = UiAction::AddVideoFile;
    draw_primary_button(
        rt,
        typo,
        add_vid_r,
        t(lang, "wp_add_video"),
        hovered == Some(&add_vid_act),
    );
    hits.push(HitRegion {
        rect: add_vid_r,
        action: add_vid_act,
    });

    // Row 2 inside card: FPS Limit
    draw_text(
        rt,
        t(lang, "wp_fps_limit"),
        &typo.body,
        DipRect::xywh(ctrl_card.left + 16.0, ctrl_card.top + 58.0, 130.0, 28.0),
        TEXT_SECONDARY,
    );
    let fps_choices = [
        (0u32, t(lang, "wp_fps_native")),
        (30, "30 FPS"),
        (45, "45 FPS"),
        (60, "60 FPS"),
    ];
    let mut fx = ctrl_card.left + 146.0;
    for (fps_val, fps_lbl) in fps_choices {
        let r = DipRect::xywh(fx, ctrl_card.top + 58.0, 74.0, 28.0);
        let act = UiAction::SetMaxFps(fps_val);
        draw_pill_button(
            rt,
            typo,
            r,
            fps_lbl,
            state.config.wallpaper.max_fps == fps_val,
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: r,
            action: act,
        });
        fx += 80.0;
    }

    draw_text(
        rt,
        t(lang, "wp_drop_hint"),
        &typo.micro,
        DipRect::new(
            fx + 10.0,
            ctrl_card.top + 58.0,
            ctrl_card.right - 16.0,
            ctrl_card.top + 86.0,
        ),
        TEXT_MUTED,
    );
    y += 118.0;

    // 3. Cached 16:9 Thumbnail Grid
    let videos = state.library_videos();
    let active_video = state.active_wallpaper_for_selection();

    if videos.is_empty() {
        let empty = DipRect::xywh(x, y, w, 150.0);
        draw_card(rt, empty, false);
        draw_text(
            rt,
            t(lang, "wp_empty_title"),
            &typo.section,
            DipRect::xywh(
                empty.left + 20.0,
                empty.top + 44.0,
                empty.width() - 40.0,
                24.0,
            ),
            TEXT_PRIMARY,
        );
        draw_text(
            rt,
            t(lang, "wp_empty_sub"),
            &typo.body_wrap,
            DipRect::xywh(
                empty.left + 20.0,
                empty.top + 74.0,
                empty.width() - 40.0,
                44.0,
            ),
            TEXT_SECONDARY,
        );
        return y + 164.0;
    }

    let cols = 3usize;
    let col_w = (w - CARD_GAP * (cols as f32 - 1.0)) / cols as f32;
    let thumb_h = (col_w * 9.0 / 16.0).round();
    let card_h = thumb_h + 38.0;

    for (i, path_str) in videos.iter().enumerate() {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        let card = DipRect::xywh(
            x + col * (col_w + CARD_GAP),
            y + row * (card_h + CARD_GAP),
            col_w,
            card_h,
        );
        let is_active =
            state.config.wallpaper.enabled && active_video.eq_ignore_ascii_case(path_str);
        let sel_act = UiAction::SelectWallpaper(path_str.clone());
        let rm_act = UiAction::RemoveWallpaper(path_str.clone());
        let is_hover = hovered == Some(&sel_act);

        draw_card(rt, card, is_hover);
        let img_rect = DipRect::xywh(
            card.left + 4.0,
            card.top + 4.0,
            card.width() - 8.0,
            thumb_h - 4.0,
        );

        if let Some(bmp) = thumbs.get(path_str) {
            let d2d_dest = to_d2d_rect(img_rect);
            // SAFETY: Draws cached WIC/D2D thumbnail bitmap scaled smoothly into 16:9 card slot.
            unsafe {
                rt.DrawBitmap(
                    bmp,
                    Some(&raw const d2d_dest),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            stroke_rounded(rt, img_rect, 4.0, BORDER_HAIRLINE, 1.0);
        } else {
            // Subtle dark placeholder while background MF thumbnailer decodes first frame
            fill_rounded(rt, img_rect, 4.0, rgb(20, 25, 34));
            draw_text(rt, "MP4 / GPU", &typo.micro_center, img_rect, TEXT_MUTED);
        }

        if is_active {
            stroke_rounded(rt, card, CARD_RADIUS, ACCENT, 2.0);
            let badge = DipRect::xywh(card.left + 10.0, card.top + 10.0, 74.0, 22.0);
            fill_rounded(rt, badge, 11.0, ACCENT);
            draw_text(
                rt,
                t(lang, "wp_active_badge"),
                &typo.micro_center,
                badge,
                TEXT_ON_ACCENT,
            );
        }

        // Subtle remove button (top-right)
        let rm_rect = DipRect::xywh(card.right - 30.0, card.top + 8.0, 22.0, 22.0);
        fill_rounded(
            rt,
            rm_rect,
            11.0,
            if hovered == Some(&rm_act) {
                DANGER
            } else {
                rgba(12, 15, 20, 0.78)
            },
        );
        draw_text(
            rt,
            "×",
            &typo.label_center,
            rm_rect,
            if hovered == Some(&rm_act) {
                TEXT_ON_ACCENT
            } else {
                TEXT_PRIMARY
            },
        );

        // Filename footer
        let file_name = Path::new(path_str)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path_str);
        draw_text(
            rt,
            file_name,
            &typo.body,
            DipRect::xywh(
                card.left + 12.0,
                card.top + thumb_h + 2.0,
                card.width() - 24.0,
                34.0,
            ),
            TEXT_PRIMARY,
        );

        // Push remove hit FIRST so top-right `×` wins over card selection!
        hits.push(HitRegion {
            rect: rm_rect,
            action: rm_act,
        });
        hits.push(HitRegion {
            rect: card,
            action: sel_act,
        });
    }

    let rows = videos.len().div_ceil(cols) as f32;
    y + rows * (card_h + CARD_GAP)
}

// ---------- Screen 3: Taskbar Studio ----------

#[allow(clippy::too_many_arguments)]
fn draw_taskbar_studio(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();

    // 1. Enable + Hide Border switches (2-column row)
    let half_w = (w - CARD_GAP) * 0.5;
    let r_en = DipRect::xywh(x, y, half_w, 68.0);
    let act_en = UiAction::ToggleTaskbar;
    draw_toggle_card(
        rt,
        typo,
        r_en,
        t(lang, "tb_enable"),
        t(lang, "tb_enable_sub"),
        state.config.taskbar.enabled,
        true,
        hovered == Some(&act_en),
    );
    hits.push(HitRegion {
        rect: r_en,
        action: act_en,
    });

    let r_bd = DipRect::xywh(x + half_w + CARD_GAP, y, half_w, 68.0);
    let act_bd = UiAction::ToggleHideBorder;
    draw_toggle_card(
        rt,
        typo,
        r_bd,
        t(lang, "tb_hide_border"),
        t(lang, "tb_hide_border_sub"),
        state.config.taskbar.hide_border,
        state.config.taskbar.enabled,
        hovered == Some(&act_bd),
    );
    hits.push(HitRegion {
        rect: r_bd,
        action: act_bd,
    });
    y += 80.0;

    // Auto-Hide compatibility indicator banner
    let autohide_on = state.status.as_ref().is_some_and(|s| s.taskbar_autohide);
    let banner = DipRect::xywh(x, y, w, 34.0);
    fill_rounded(
        rt,
        banner,
        CTRL_RADIUS,
        if autohide_on { SUCCESS_BG } else { BG_SUBTLE },
    );
    stroke_rounded(
        rt,
        banner,
        CTRL_RADIUS,
        if autohide_on {
            rgba(52, 211, 153, 0.35)
        } else {
            BORDER_HAIRLINE
        },
        1.0,
    );
    fill_circle(
        rt,
        banner.left + 16.0,
        banner.top + 17.0,
        4.0,
        if autohide_on { SUCCESS } else { ACCENT },
    );
    draw_text(
        rt,
        if autohide_on {
            t(lang, "tb_autohide_ok")
        } else {
            t(lang, "tb_autohide_std")
        },
        &typo.body,
        DipRect::new(
            banner.left + 28.0,
            banner.top,
            banner.right - 12.0,
            banner.bottom,
        ),
        TEXT_PRIMARY,
    );
    y += 46.0;

    // 2. Context Selector Tabs (7 states)
    draw_text(
        rt,
        t(lang, "tb_context"),
        &typo.section,
        DipRect::xywh(x, y, w, 22.0),
        TEXT_PRIMARY,
    );
    y += 28.0;

    let tab_gap = 6.0;
    let tab_w =
        (w - tab_gap * (TaskbarContext::ALL.len() as f32 - 1.0)) / TaskbarContext::ALL.len() as f32;
    for (i, ctx) in TaskbarContext::ALL.iter().enumerate() {
        let r = DipRect::xywh(x + i as f32 * (tab_w + tab_gap), y, tab_w, 32.0);
        let act = UiAction::SelectTaskbarContext(*ctx);
        draw_pill_button(
            rt,
            typo,
            r,
            context_label(lang, *ctx),
            state.selected_tb_context == *ctx,
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: r,
            action: act,
        });
    }
    y += 44.0;

    // 3. Live Visual Taskbar Preview
    let appearance = state.taskbar_appearance(state.selected_tb_context);
    let parsed = appearance
        .parsed_color()
        .unwrap_or_else(|_| RgbaColor::new(0x18, 0x18, 0x20, 0x88));

    let prev_card = DipRect::xywh(x, y, w, 108.0);
    draw_card(rt, prev_card, false);
    draw_text(
        rt,
        t(lang, "tb_preview"),
        &typo.micro,
        DipRect::xywh(prev_card.left + 16.0, prev_card.top + 10.0, 200.0, 16.0),
        TEXT_SECONDARY,
    );

    // Simulated desktop viewport inside preview card
    let desk = DipRect::xywh(
        prev_card.left + 16.0,
        prev_card.top + 30.0,
        prev_card.width() - 32.0,
        64.0,
    );
    fill_rounded(rt, desk, 6.0, rgb(17, 29, 44));
    // Subtle scenic bands so Clear/Acrylic/Blur transparency is visibly clear
    fill_rounded(
        rt,
        DipRect::xywh(desk.left + 24.0, desk.top + 8.0, 180.0, 48.0),
        24.0,
        rgba(56, 189, 248, 0.25),
    );
    fill_rounded(
        rt,
        DipRect::xywh(desk.left + 260.0, desk.top + 14.0, 240.0, 42.0),
        20.0,
        rgba(52, 211, 153, 0.20),
    );
    fill_rounded(
        rt,
        DipRect::xywh(desk.right - 220.0, desk.top + 6.0, 180.0, 50.0),
        24.0,
        rgba(99, 102, 241, 0.22),
    );

    let tb_bar = DipRect::xywh(desk.left, desk.bottom - 34.0, desk.width(), 34.0);
    let tb_fill = match appearance.style {
        TaskbarStyle::Clear => rgba(parsed.r, parsed.g, parsed.b, 0.04),
        TaskbarStyle::Normal => rgba(26, 30, 38, 0.85),
        TaskbarStyle::Opaque => rgb(parsed.r, parsed.g, parsed.b),
        TaskbarStyle::Blur => rgba(
            parsed.r,
            parsed.g,
            parsed.b,
            (f32::from(parsed.a) / 255.0).max(0.18),
        ),
        TaskbarStyle::Acrylic => rgba(
            parsed.r,
            parsed.g,
            parsed.b,
            (f32::from(parsed.a) / 255.0).max(0.24),
        ),
    };
    fill_rect(rt, tb_bar, tb_fill);
    if !state.config.taskbar.hide_border {
        draw_line(
            rt,
            tb_bar.left,
            tb_bar.top,
            tb_bar.right,
            tb_bar.top,
            BORDER_STRONG,
            1.0,
        );
    }

    // Centered minimal Win11 taskbar icon placeholders + clock
    let center_x = tb_bar.left + tb_bar.width() * 0.5;
    for k in -2..=2 {
        let ix = center_x + k as f32 * 26.0 - 8.0;
        let ic = if k == -2 {
            ACCENT
        } else {
            rgba(240, 244, 250, 0.72)
        };
        fill_rounded(rt, DipRect::xywh(ix, tb_bar.top + 9.0, 16.0, 16.0), 4.0, ic);
    }
    draw_text(
        rt,
        "21:45",
        &typo.mono_right,
        DipRect::xywh(tb_bar.right - 76.0, tb_bar.top, 64.0, 34.0),
        TEXT_PRIMARY,
    );
    stroke_rounded(rt, desk, 6.0, BORDER_HAIRLINE, 1.0);
    y += 120.0;

    // 4. Backdrop Style + Color & Opacity Card
    let style_card = DipRect::xywh(x, y, w, 178.0);
    draw_card(rt, style_card, false);

    draw_text(
        rt,
        t(lang, "tb_style"),
        &typo.label,
        DipRect::xywh(style_card.left + 16.0, style_card.top + 14.0, 260.0, 20.0),
        TEXT_PRIMARY,
    );

    let styles = [
        TaskbarStyle::Clear,
        TaskbarStyle::Blur,
        TaskbarStyle::Acrylic,
        TaskbarStyle::Opaque,
        TaskbarStyle::Normal,
    ];
    let st_w = (style_card.width() - 32.0 - 4.0 * 8.0) / 5.0;
    for (i, st) in styles.iter().enumerate() {
        let r = DipRect::xywh(
            style_card.left + 16.0 + i as f32 * (st_w + 8.0),
            style_card.top + 42.0,
            st_w,
            32.0,
        );
        let act = UiAction::SetTaskbarStyle(*st);
        draw_pill_button(
            rt,
            typo,
            r,
            style_label(*st),
            appearance.style == *st,
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: r,
            action: act,
        });
    }

    // Swatches + Hex badge
    draw_text(
        rt,
        t(lang, "tb_color_tint"),
        &typo.label,
        DipRect::xywh(style_card.left + 16.0, style_card.top + 88.0, 260.0, 20.0),
        TEXT_PRIMARY,
    );
    draw_text(
        rt,
        &appearance.color,
        &typo.mono_right,
        DipRect::xywh(style_card.right - 130.0, style_card.top + 88.0, 114.0, 20.0),
        ACCENT,
    );

    let mut sw_x = style_card.left + 16.0;
    for &(hex_rgb, [r8, g8, b8]) in TASKBAR_SWATCHES {
        let sw_rect = DipRect::xywh(sw_x, style_card.top + 114.0, 26.0, 26.0);
        let act = UiAction::SetTaskbarSwatch(hex_rgb.to_string());
        let selected = parsed.r == r8 && parsed.g == g8 && parsed.b == b8;
        fill_rounded(rt, sw_rect, 6.0, rgb(r8, g8, b8));
        stroke_rounded(
            rt,
            sw_rect,
            6.0,
            if selected {
                ACCENT
            } else if hovered == Some(&act) {
                BORDER_STRONG
            } else {
                BORDER_HAIRLINE
            },
            if selected { 2.0 } else { 1.0 },
        );
        hits.push(HitRegion {
            rect: sw_rect,
            action: act,
        });
        sw_x += 34.0;
    }

    // Opacity slider on right side of swatches
    let op_ratio = f32::from(parsed.a) / 255.0;
    let op_pct = (op_ratio * 100.0).round() as u32;
    let slider_x = sw_x + 16.0;
    let slider_w = (style_card.right - 84.0 - slider_x).max(120.0);
    let track_r = DipRect::xywh(slider_x, style_card.top + 117.0, slider_w, 20.0);
    draw_slider(rt, track_r, op_ratio, true);
    hits.push(HitRegion {
        rect: track_r,
        action: UiAction::Slider(SliderKind::TaskbarOpacity),
    });
    draw_text(
        rt,
        &format!("{op_pct}%"),
        &typo.mono_right,
        DipRect::xywh(style_card.right - 74.0, style_card.top + 115.0, 58.0, 24.0),
        TEXT_PRIMARY,
    );
    y += 190.0;

    draw_taskbar_shape(rt, typo, x, y, w, state, hovered, hits)
}

/// RoundedTB-style shape controls (Taskbar Studio, below the backdrop card).
#[allow(clippy::too_many_arguments)]
fn draw_taskbar_shape(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();
    let shape = state.config.taskbar.shape;
    let tb_on = state.config.taskbar.enabled;
    let shape_on = tb_on && shape.enabled;

    draw_text(
        rt,
        t(lang, "tb_shape_section"),
        &typo.section,
        DipRect::xywh(x, y, w, 22.0),
        TEXT_PRIMARY,
    );
    y += 28.0;

    let half_w = (w - CARD_GAP) * 0.5;
    let toggles = [
        (
            UiAction::ToggleShape,
            "tb_shape",
            "tb_shape_sub",
            shape.enabled,
            tb_on,
        ),
        (
            UiAction::ToggleShapeDynamic,
            "tb_shape_dynamic",
            "tb_shape_dynamic_sub",
            shape.dynamic,
            shape_on,
        ),
        (
            UiAction::ToggleShapeTray,
            "tb_shape_tray",
            "tb_shape_tray_sub",
            shape.show_tray,
            shape_on && shape.dynamic,
        ),
        (
            UiAction::ToggleShapeFillMaximized,
            "tb_shape_fill",
            "tb_shape_fill_sub",
            shape.fill_on_maximize,
            shape_on,
        ),
    ];
    for (i, (action, title, sub, checked, enabled)) in toggles.into_iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let r = DipRect::xywh(x + col * (half_w + CARD_GAP), y + row * 76.0, half_w, 68.0);
        draw_toggle_card(
            rt,
            typo,
            r,
            t(lang, title),
            t(lang, sub),
            checked,
            enabled,
            hovered == Some(&action),
        );
        hits.push(HitRegion { rect: r, action });
    }
    y += 152.0;

    let sliders = [
        (
            SliderKind::ShapeRadius,
            "tb_shape_radius",
            shape.corner_radius,
            SHAPE_RADIUS_SLIDER_MAX,
        ),
        (
            SliderKind::ShapeMargin,
            "tb_shape_margin",
            shape.margin.left,
            SHAPE_MARGIN_SLIDER_MAX,
        ),
    ];
    for (kind, label, value, max) in sliders {
        let card = DipRect::xywh(x, y, w, 58.0);
        draw_card(rt, card, false);
        draw_text(
            rt,
            t(lang, label),
            &typo.label,
            DipRect::xywh(card.left + 16.0, card.top + 17.0, 260.0, 24.0),
            if shape_on { TEXT_PRIMARY } else { TEXT_MUTED },
        );
        let track = DipRect::xywh(
            card.left + 290.0,
            card.top + 19.0,
            (card.width() - 388.0).max(120.0),
            20.0,
        );
        draw_slider(
            rt,
            track,
            (value as f32 / max as f32).clamp(0.0, 1.0),
            shape_on,
        );
        if shape_on {
            hits.push(HitRegion {
                rect: track,
                action: UiAction::Slider(kind),
            });
        }
        draw_text(
            rt,
            &format!("{value} px"),
            &typo.mono_right,
            DipRect::xywh(card.right - 84.0, card.top + 17.0, 68.0, 24.0),
            ACCENT,
        );
        y += 66.0;
    }

    y + 12.0
}

// ---------- Screen 4: Volume & Shell Tweaks ----------

#[allow(clippy::too_many_arguments)]
fn draw_volume_tweaks(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();

    // Section 1: Scroll-to-Volume
    draw_text(
        rt,
        t(lang, "vol_section"),
        &typo.section,
        DipRect::xywh(x, y, w, 24.0),
        TEXT_PRIMARY,
    );
    y += 30.0;

    let vol_en_r = DipRect::xywh(x, y, w, 62.0);
    let vol_en_act = UiAction::ToggleVolume;
    draw_toggle_card(
        rt,
        typo,
        vol_en_r,
        t(lang, "vol_enable"),
        t(lang, "vol_enable_sub"),
        state.config.volume.enabled,
        true,
        hovered == Some(&vol_en_act),
    );
    hits.push(HitRegion {
        rect: vol_en_r,
        action: vol_en_act,
    });
    y += 70.0;

    // Step % slider card
    let step_card = DipRect::xywh(x, y, w, 58.0);
    draw_card(rt, step_card, false);
    draw_text(
        rt,
        t(lang, "vol_step"),
        &typo.label,
        DipRect::xywh(step_card.left + 16.0, step_card.top + 17.0, 260.0, 24.0),
        TEXT_PRIMARY,
    );
    let step_ratio = ((state.config.volume.step_percent - 1.0) / 9.0).clamp(0.0, 1.0);
    let step_track = DipRect::xywh(
        step_card.left + 290.0,
        step_card.top + 19.0,
        (step_card.width() - 388.0).max(120.0),
        20.0,
    );
    draw_slider(rt, step_track, step_ratio, state.config.volume.enabled);
    hits.push(HitRegion {
        rect: step_track,
        action: UiAction::Slider(SliderKind::VolumeStep),
    });
    draw_text(
        rt,
        &format!("{:.1}%", state.config.volume.step_percent),
        &typo.mono_right,
        DipRect::xywh(step_card.right - 84.0, step_card.top + 17.0, 68.0, 24.0),
        ACCENT,
    );
    y += 66.0;

    // Unmute + Unhook 2-column row
    let half_w = (w - CARD_GAP) * 0.5;
    let unmute_r = DipRect::xywh(x, y, half_w, 64.0);
    let unmute_act = UiAction::ToggleVolumeUnmute;
    draw_toggle_card(
        rt,
        typo,
        unmute_r,
        t(lang, "vol_unmute"),
        t(lang, "vol_unmute_sub"),
        state.config.volume.unmute_on_scroll_up,
        state.config.volume.enabled,
        hovered == Some(&unmute_act),
    );
    hits.push(HitRegion {
        rect: unmute_r,
        action: unmute_act,
    });

    let unhook_r = DipRect::xywh(x + half_w + CARD_GAP, y, half_w, 64.0);
    let unhook_act = UiAction::ToggleVolumeUnhook;
    draw_toggle_card(
        rt,
        typo,
        unhook_r,
        t(lang, "vol_unhook"),
        t(lang, "vol_unhook_sub"),
        state.config.volume.unhook_when_paused,
        state.config.volume.enabled,
        hovered == Some(&unhook_act),
    );
    hits.push(HitRegion {
        rect: unhook_r,
        action: unhook_act,
    });
    y += 80.0;

    // Section 2: Opt-in Safe Shell Tweaks
    draw_text(
        rt,
        t(lang, "tw_section"),
        &typo.section,
        DipRect::xywh(x, y, w, 24.0),
        TEXT_PRIMARY,
    );
    y += 28.0;

    let tw_master_r = DipRect::xywh(x, y, w, 62.0);
    let tw_master_act = UiAction::ToggleTweaks;
    draw_toggle_card(
        rt,
        typo,
        tw_master_r,
        t(lang, "tw_enable"),
        t(lang, "tw_enable_sub"),
        state.config.tweaks.enabled,
        true,
        hovered == Some(&tw_master_act),
    );
    hits.push(HitRegion {
        rect: tw_master_r,
        action: tw_master_act,
    });
    y += 70.0;

    let tw_on = state.config.tweaks.enabled;
    let smart_r = DipRect::xywh(x, y, w, 60.0);
    let smart_act = UiAction::ToggleSmartAutohide;
    draw_toggle_card(
        rt,
        typo,
        smart_r,
        t(lang, "tw_smart_ah"),
        t(lang, "tw_smart_ah_sub"),
        state.config.tweaks.smart_autohide,
        tw_on,
        hovered == Some(&smart_act),
    );
    hits.push(HitRegion {
        rect: smart_r,
        action: smart_act,
    });
    y += 68.0;

    let hide_r = DipRect::xywh(x, y, w, 60.0);
    let hide_act = UiAction::ToggleHideTaskbar;
    draw_toggle_card(
        rt,
        typo,
        hide_r,
        t(lang, "tw_hide_tb"),
        t(lang, "tw_hide_tb_sub"),
        state.config.tweaks.hide_taskbar,
        tw_on,
        hovered == Some(&hide_act),
    );
    hits.push(HitRegion {
        rect: hide_r,
        action: hide_act,
    });
    y += 68.0;

    // Taskbar alignment tri-state card
    let align_r = DipRect::xywh(x, y, w, 62.0);
    draw_card(rt, align_r, false);
    draw_text(
        rt,
        t(lang, "tw_align"),
        &typo.label,
        DipRect::xywh(align_r.left + 16.0, align_r.top + 11.0, w - 280.0, 20.0),
        if tw_on { TEXT_PRIMARY } else { TEXT_MUTED },
    );
    draw_text(
        rt,
        t(lang, "tw_align_sub"),
        &typo.body,
        DipRect::xywh(align_r.left + 16.0, align_r.top + 33.0, w - 280.0, 18.0),
        if tw_on { TEXT_SECONDARY } else { TEXT_MUTED },
    );
    let aligns = [
        None,
        Some(TaskbarAlignment::Left),
        Some(TaskbarAlignment::Center),
    ];
    for (i, al) in aligns.iter().enumerate() {
        let br = DipRect::xywh(
            align_r.right - 252.0 + i as f32 * 80.0,
            align_r.top + 16.0,
            74.0,
            30.0,
        );
        let act = UiAction::SetTaskbarAlignment(*al);
        draw_pill_button(
            rt,
            typo,
            br,
            alignment_label(lang, *al),
            state.config.tweaks.taskbar_alignment == *al,
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: br,
            action: act,
        });
    }
    y += 70.0;

    // Clock seconds tri-state card
    let sec_r = DipRect::xywh(x, y, w, 62.0);
    draw_card(rt, sec_r, false);
    draw_text(
        rt,
        t(lang, "tw_seconds"),
        &typo.label,
        DipRect::xywh(sec_r.left + 16.0, sec_r.top + 11.0, w - 280.0, 20.0),
        if tw_on { TEXT_PRIMARY } else { TEXT_MUTED },
    );
    draw_text(
        rt,
        t(lang, "tw_seconds_sub"),
        &typo.body,
        DipRect::xywh(sec_r.left + 16.0, sec_r.top + 33.0, w - 280.0, 18.0),
        if tw_on { TEXT_SECONDARY } else { TEXT_MUTED },
    );
    let sec_opts = [
        (None, t(lang, "tri_system")),
        (Some(true), t(lang, "state_on")),
        (Some(false), t(lang, "state_off")),
    ];
    for (i, (val, lbl)) in sec_opts.iter().enumerate() {
        let br = DipRect::xywh(
            sec_r.right - 252.0 + i as f32 * 80.0,
            sec_r.top + 16.0,
            74.0,
            30.0,
        );
        let act = UiAction::SetShowSeconds(*val);
        draw_pill_button(
            rt,
            typo,
            br,
            lbl,
            state.config.tweaks.show_seconds_in_clock == *val,
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: br,
            action: act,
        });
    }

    y + 72.0
}

// ---------- Screen 5: Pause & Gaming Rules ----------

#[allow(clippy::too_many_arguments)]
fn draw_pause_rules(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();

    let master_r = DipRect::xywh(x, y, w, 66.0);
    let master_act = UiAction::TogglePauseMaster;
    draw_toggle_card(
        rt,
        typo,
        master_r,
        t(lang, "pr_enable"),
        t(lang, "pr_enable_sub"),
        state.config.pause.enabled,
        true,
        hovered == Some(&master_act),
    );
    hits.push(HitRegion {
        rect: master_r,
        action: master_act,
    });
    y += 80.0;

    draw_text(
        rt,
        t(lang, "pr_triggers"),
        &typo.section,
        DipRect::xywh(x, y, w, 24.0),
        TEXT_PRIMARY,
    );
    y += 30.0;

    let p_on = state.config.pause.enabled;
    let triggers = [
        (
            t(lang, "pr_fullscreen"),
            state.config.pause.pause_on_fullscreen,
            UiAction::TogglePauseFullscreen,
        ),
        (
            t(lang, "pr_borderless"),
            state.config.pause.pause_on_borderless,
            UiAction::TogglePauseBorderless,
        ),
        (
            t(lang, "pr_maximized"),
            state.config.pause.pause_on_maximized,
            UiAction::TogglePauseMaximized,
        ),
        (
            t(lang, "pr_lock"),
            state.config.pause.pause_on_lock_screen,
            UiAction::TogglePauseLock,
        ),
        (
            t(lang, "pr_display_off"),
            state.config.pause.pause_on_display_off,
            UiAction::TogglePauseDisplayOff,
        ),
        (
            t(lang, "pr_battery"),
            state.config.pause.pause_on_battery_saver,
            UiAction::TogglePauseBattery,
        ),
    ];

    let half_w = (w - CARD_GAP) * 0.5;
    let row_h = 54.0;
    for (idx, (lbl, val, act)) in triggers.into_iter().enumerate() {
        let col = (idx % 2) as f32;
        let row = (idx / 2) as f32;
        let r = DipRect::xywh(
            x + col * (half_w + CARD_GAP),
            y + row * (row_h + 10.0),
            half_w,
            row_h,
        );
        draw_card(rt, r, hovered == Some(&act));
        draw_text(
            rt,
            lbl,
            &typo.label,
            DipRect::xywh(r.left + 16.0, r.top, r.width() - 78.0, r.height()),
            if p_on { TEXT_PRIMARY } else { TEXT_MUTED },
        );
        draw_toggle(rt, r.right - 58.0, r.top + 16.0, val, p_on);
        hits.push(HitRegion {
            rect: r,
            action: act,
        });
    }
    y += 3.0 * (row_h + 10.0) + 6.0;

    // Borderless tolerance slider card
    let tol_card = DipRect::xywh(x, y, w, 60.0);
    draw_card(rt, tol_card, false);
    draw_text(
        rt,
        t(lang, "pr_tolerance"),
        &typo.label,
        DipRect::xywh(tol_card.left + 16.0, tol_card.top + 18.0, 260.0, 24.0),
        TEXT_PRIMARY,
    );
    let tol_ratio = (state.config.pause.borderless_tolerance_px as f32 / 16.0).clamp(0.0, 1.0);
    let tol_track = DipRect::xywh(
        tol_card.left + 290.0,
        tol_card.top + 20.0,
        (tol_card.width() - 388.0).max(120.0),
        20.0,
    );
    draw_slider(rt, tol_track, tol_ratio, p_on);
    hits.push(HitRegion {
        rect: tol_track,
        action: UiAction::Slider(SliderKind::BorderlessTolerance),
    });
    draw_text(
        rt,
        &format!("{} px", state.config.pause.borderless_tolerance_px),
        &typo.mono_right,
        DipRect::xywh(tol_card.right - 84.0, tol_card.top + 18.0, 68.0, 24.0),
        ACCENT,
    );
    y += 72.0;

    // Always Pause & Ignore process chip cards
    y = draw_process_chip_card(
        rt,
        typo,
        x,
        y,
        w,
        t(lang, "pr_always_list"),
        &state.config.pause.always_pause_processes,
        ProcessListTarget::AlwaysPause,
        state,
        hovered,
        hits,
    );
    y = draw_process_chip_card(
        rt,
        typo,
        x,
        y,
        w,
        t(lang, "pr_ignore_list"),
        &state.config.pause.ignore_processes,
        ProcessListTarget::Ignore,
        state,
        hovered,
        hits,
    );
    y
}

#[allow(clippy::too_many_arguments)]
fn draw_process_chip_card(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    items: &[String],
    target: ProcessListTarget,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();
    // Estimate rows of chips cleanly
    let mut cx = x + 16.0;
    let mut rows = 1usize;
    let max_x = x + w - 16.0;
    for item in items {
        let chip_w = ((item.len() as f32) * 7.6 + 44.0).clamp(96.0, 260.0);
        if cx + chip_w > max_x && cx > x + 16.0 {
            rows += 1;
            cx = x + 16.0;
        }
        cx += chip_w + 8.0;
    }
    let card_h = 52.0 + rows as f32 * 36.0 + 10.0;
    let card = DipRect::xywh(x, y, w, card_h);
    draw_card(rt, card, false);

    draw_text(
        rt,
        title,
        &typo.label,
        DipRect::xywh(card.left + 16.0, card.top + 14.0, w - 210.0, 24.0),
        TEXT_PRIMARY,
    );

    let add_r = DipRect::xywh(card.right - 168.0, card.top + 11.0, 152.0, 28.0);
    let add_act = UiAction::StartAddProcess(target);
    draw_secondary_button(
        rt,
        typo,
        add_r,
        t(lang, "pr_add_proc"),
        hovered == Some(&add_act),
    );
    hits.push(HitRegion {
        rect: add_r,
        action: add_act,
    });

    if state.editing_process_list == Some(target) {
        draw_text(
            rt,
            t(lang, "pr_input_hint"),
            &typo.micro,
            DipRect::xywh(card.left + 16.0, card.top + 38.0, w - 32.0, 16.0),
            ACCENT,
        );
    }

    let mut chip_x = card.left + 16.0;
    let mut chip_y = card.top + 52.0;
    for (idx, item) in items.iter().enumerate() {
        let chip_w = ((item.len() as f32) * 7.6 + 44.0).clamp(96.0, 260.0);
        if chip_x + chip_w > max_x && chip_x > card.left + 16.0 {
            chip_x = card.left + 16.0;
            chip_y += 36.0;
        }
        let chip = DipRect::xywh(chip_x, chip_y, chip_w, 28.0);
        let rm_act = UiAction::RemoveProcess(target, idx);
        let is_hover = hovered == Some(&rm_act);
        fill_rounded(rt, chip, 14.0, if is_hover { DANGER_BG } else { BG_SUBTLE });
        stroke_rounded(
            rt,
            chip,
            14.0,
            if is_hover { DANGER } else { BORDER_HAIRLINE },
            1.0,
        );
        draw_text(
            rt,
            item,
            &typo.mono,
            DipRect::new(chip.left + 12.0, chip.top, chip.right - 26.0, chip.bottom),
            TEXT_PRIMARY,
        );
        draw_text(
            rt,
            "×",
            &typo.label_center,
            DipRect::new(chip.right - 24.0, chip.top, chip.right - 4.0, chip.bottom),
            if is_hover { DANGER } else { TEXT_SECONDARY },
        );
        hits.push(HitRegion {
            rect: chip,
            action: rm_act,
        });
        chip_x += chip_w + 8.0;
    }

    y + card_h + CARD_GAP
}

// ---------- Screen 6: System ----------

#[allow(clippy::too_many_arguments)]
fn draw_system(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    x: f32,
    mut y: f32,
    w: f32,
    state: &UiState,
    hovered: Option<&UiAction>,
    hits: &mut Vec<HitRegion>,
) -> f32 {
    let lang = state.lang();

    // 1. Start with Windows toggle
    let start_r = DipRect::xywh(x, y, w, 68.0);
    let start_act = UiAction::ToggleStartWithWindows;
    draw_toggle_card(
        rt,
        typo,
        start_r,
        t(lang, "sys_startup"),
        t(lang, "sys_startup_sub"),
        state.config.general.start_with_windows,
        true,
        hovered == Some(&start_act),
    );
    hits.push(HitRegion {
        rect: start_r,
        action: start_act,
    });
    y += 78.0;

    // 2. Language switcher card
    let lang_r = DipRect::xywh(x, y, w, 68.0);
    draw_card(rt, lang_r, false);
    draw_text(
        rt,
        t(lang, "sys_language"),
        &typo.label,
        DipRect::xywh(lang_r.left + 16.0, lang_r.top + 13.0, w - 250.0, 20.0),
        TEXT_PRIMARY,
    );
    draw_text(
        rt,
        t(lang, "sys_language_sub"),
        &typo.body,
        DipRect::xywh(lang_r.left + 16.0, lang_r.top + 36.0, w - 250.0, 18.0),
        TEXT_SECONDARY,
    );
    let vi_r = DipRect::xywh(lang_r.right - 214.0, lang_r.top + 19.0, 98.0, 30.0);
    let vi_act = UiAction::SetLanguage(UiLanguage::Vi);
    draw_pill_button(
        rt,
        typo,
        vi_r,
        "Tiếng Việt",
        lang == UiLanguage::Vi,
        hovered == Some(&vi_act),
    );
    hits.push(HitRegion {
        rect: vi_r,
        action: vi_act,
    });

    let en_r = DipRect::xywh(lang_r.right - 108.0, lang_r.top + 19.0, 92.0, 30.0);
    let en_act = UiAction::SetLanguage(UiLanguage::En);
    draw_pill_button(
        rt,
        typo,
        en_r,
        "English",
        lang == UiLanguage::En,
        hovered == Some(&en_act),
    );
    hits.push(HitRegion {
        rect: en_r,
        action: en_act,
    });
    y += 78.0;

    // 3. Log Level selector
    let log_r = DipRect::xywh(x, y, w, 62.0);
    draw_card(rt, log_r, false);
    draw_text(
        rt,
        t(lang, "sys_log_level"),
        &typo.label,
        DipRect::xywh(log_r.left + 16.0, log_r.top + 19.0, 260.0, 24.0),
        TEXT_PRIMARY,
    );
    let levels = ["error", "warn", "info", "debug"];
    for (i, lvl) in levels.iter().enumerate() {
        let br = DipRect::xywh(
            log_r.right - 316.0 + i as f32 * 76.0,
            log_r.top + 16.0,
            68.0,
            30.0,
        );
        let act = UiAction::SetLogLevel((*lvl).to_string());
        draw_pill_button(
            rt,
            typo,
            br,
            lvl,
            state.config.general.log_level.eq_ignore_ascii_case(lvl),
            hovered == Some(&act),
        );
        hits.push(HitRegion {
            rect: br,
            action: act,
        });
    }
    y += 78.0;

    // 4. Maintenance & Daemon Controls (2x2 button grid)
    draw_text(
        rt,
        t(lang, "sys_actions"),
        &typo.section,
        DipRect::xywh(x, y, w, 24.0),
        TEXT_PRIMARY,
    );
    y += 30.0;

    let half_w = (w - CARD_GAP) * 0.5;
    let actions = [
        (t(lang, "btn_open_cfg"), UiAction::OpenConfigFolder, false),
        (t(lang, "btn_open_log"), UiAction::OpenLogFile, false),
        (t(lang, "btn_reset"), UiAction::ResetDefaults, true),
        (t(lang, "btn_restart"), UiAction::RestartDaemon, false),
    ];
    for (idx, (lbl, act, is_danger)) in actions.into_iter().enumerate() {
        let col = (idx % 2) as f32;
        let row = (idx / 2) as f32;
        let br = DipRect::xywh(x + col * (half_w + CARD_GAP), y + row * 48.0, half_w, 38.0);
        let is_hover = hovered == Some(&act);
        if is_danger {
            fill_rounded(
                rt,
                br,
                CTRL_RADIUS,
                if is_hover {
                    rgba(248, 113, 113, 0.24)
                } else {
                    DANGER_BG
                },
            );
            stroke_rounded(rt, br, CTRL_RADIUS, rgba(248, 113, 113, 0.45), 1.0);
            draw_text(rt, lbl, &typo.label_center, br, DANGER);
        } else {
            draw_secondary_button(rt, typo, br, lbl, is_hover);
        }
        hits.push(HitRegion {
            rect: br,
            action: act,
        });
    }
    y += 108.0;

    // 5. Architecture & Config Path Summary Card
    let arch = DipRect::xywh(x, y, w, 108.0);
    draw_card(rt, arch, false);
    draw_text(
        rt,
        t(lang, "sys_arch_title"),
        &typo.label,
        DipRect::xywh(arch.left + 16.0, arch.top + 14.0, w - 32.0, 20.0),
        ACCENT,
    );
    draw_text(
        rt,
        t(lang, "sys_arch_body"),
        &typo.body_wrap,
        DipRect::xywh(arch.left + 16.0, arch.top + 38.0, w - 32.0, 34.0),
        TEXT_SECONDARY,
    );
    let path_line = format!("Config: {}", state.config_path.display());
    draw_text(
        rt,
        &path_line,
        &typo.mono,
        DipRect::xywh(arch.left + 16.0, arch.top + 78.0, w - 32.0, 18.0),
        TEXT_MUTED,
    );
    y + 120.0
}

// ---------- Reusable Direct2D Fluent Primitives ----------

fn draw_card(rt: &ID2D1RenderTarget, rect: DipRect, hovered: bool) {
    fill_rounded(
        rt,
        rect,
        CARD_RADIUS,
        if hovered { BG_CARD_HOVER } else { BG_CARD },
    );
    stroke_rounded(
        rt,
        rect,
        CARD_RADIUS,
        if hovered {
            BORDER_STRONG
        } else {
            BORDER_HAIRLINE
        },
        1.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_card(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    rect: DipRect,
    title: &str,
    subtitle: &str,
    checked: bool,
    enabled: bool,
    hovered: bool,
) {
    draw_card(rt, rect, hovered && enabled);
    draw_text(
        rt,
        title,
        &typo.label,
        DipRect::xywh(rect.left + 16.0, rect.top + 13.0, rect.width() - 82.0, 20.0),
        if enabled { TEXT_PRIMARY } else { TEXT_MUTED },
    );
    draw_text(
        rt,
        subtitle,
        &typo.body,
        DipRect::xywh(rect.left + 16.0, rect.top + 36.0, rect.width() - 82.0, 18.0),
        if enabled { TEXT_SECONDARY } else { TEXT_MUTED },
    );
    draw_toggle(
        rt,
        rect.right - 58.0,
        rect.top + (rect.height() - 22.0) * 0.5,
        checked,
        enabled,
    );
}

fn draw_toggle(rt: &ID2D1RenderTarget, x: f32, y: f32, checked: bool, enabled: bool) {
    let track = DipRect::xywh(x, y, 42.0, 22.0);
    let fill = if !enabled {
        rgba(255, 255, 255, 0.06)
    } else if checked {
        ACCENT
    } else {
        BG_INPUT
    };
    fill_rounded(rt, track, 11.0, fill);
    if !checked || !enabled {
        stroke_rounded(rt, track, 11.0, BORDER_STRONG, 1.0);
    }
    let knob_cx = if checked { x + 31.0 } else { x + 11.0 };
    let knob_color = if !enabled {
        TEXT_MUTED
    } else if checked {
        TEXT_ON_ACCENT
    } else {
        TEXT_SECONDARY
    };
    fill_circle(rt, knob_cx, y + 11.0, 7.0, knob_color);
}

fn draw_primary_button(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    rect: DipRect,
    label: &str,
    hovered: bool,
) {
    fill_rounded(
        rt,
        rect,
        CTRL_RADIUS,
        if hovered { ACCENT_HOVER } else { ACCENT },
    );
    draw_text(rt, label, &typo.label_center, rect, TEXT_ON_ACCENT);
}

fn draw_secondary_button(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    rect: DipRect,
    label: &str,
    hovered: bool,
) {
    fill_rounded(
        rt,
        rect,
        CTRL_RADIUS,
        if hovered { BG_SUBTLE_HOVER } else { BG_SUBTLE },
    );
    stroke_rounded(
        rt,
        rect,
        CTRL_RADIUS,
        if hovered {
            BORDER_STRONG
        } else {
            BORDER_HAIRLINE
        },
        1.0,
    );
    draw_text(rt, label, &typo.label_center, rect, TEXT_PRIMARY);
}

fn draw_pill_button(
    rt: &ID2D1RenderTarget,
    typo: &Typography,
    rect: DipRect,
    label: &str,
    selected: bool,
    hovered: bool,
) {
    let fill = if selected {
        ACCENT_SUBTLE
    } else if hovered {
        BG_SUBTLE_HOVER
    } else {
        BG_SUBTLE
    };
    let border = if selected {
        BORDER_ACCENT
    } else if hovered {
        BORDER_STRONG
    } else {
        BORDER_HAIRLINE
    };
    fill_rounded(rt, rect, CTRL_RADIUS, fill);
    stroke_rounded(rt, rect, CTRL_RADIUS, border, 1.0);
    draw_text(
        rt,
        label,
        &typo.label_center,
        rect,
        if selected {
            ACCENT_HOVER
        } else {
            TEXT_SECONDARY
        },
    );
}

fn draw_slider(rt: &ID2D1RenderTarget, rect: DipRect, ratio: f32, enabled: bool) {
    let r = ratio.clamp(0.0, 1.0);
    let cy = rect.top + rect.height() * 0.5;
    let bar = DipRect::xywh(rect.left, cy - 2.5, rect.width(), 5.0);
    fill_rounded(rt, bar, 2.5, rgba(255, 255, 255, 0.14));

    let fill_w = (rect.width() * r).max(4.0);
    fill_rounded(
        rt,
        DipRect::xywh(rect.left, cy - 2.5, fill_w, 5.0),
        2.5,
        if enabled { ACCENT } else { TEXT_MUTED },
    );

    let thumb_x = rect.left + rect.width() * r;
    fill_circle(
        rt,
        thumb_x,
        cy,
        8.0,
        if enabled { TEXT_PRIMARY } else { TEXT_MUTED },
    );
    fill_circle(rt, thumb_x, cy, 4.0, if enabled { ACCENT } else { BG_CARD });
}

fn to_d2d_rect(r: DipRect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn make_brush(rt: &ID2D1RenderTarget, color: D2D1_COLOR_F) -> Option<ID2D1SolidColorBrush> {
    // SAFETY: Creates lightweight solid-color brush on active ID2D1RenderTarget.
    unsafe { rt.CreateSolidColorBrush(&raw const color, None) }.ok()
}

fn fill_rect(rt: &ID2D1RenderTarget, rect: DipRect, color: D2D1_COLOR_F) {
    if let Some(brush) = make_brush(rt, color) {
        let r = to_d2d_rect(rect);
        // SAFETY: Valid rect and solid brush bound to `rt`.
        unsafe { rt.FillRectangle(&raw const r, &brush) };
    }
}

fn fill_rounded(rt: &ID2D1RenderTarget, rect: DipRect, radius: f32, color: D2D1_COLOR_F) {
    if let Some(brush) = make_brush(rt, color) {
        let rr = D2D1_ROUNDED_RECT {
            rect: to_d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Valid rounded rect and brush bound to `rt`.
        unsafe { rt.FillRoundedRectangle(&raw const rr, &brush) };
    }
}

fn stroke_rounded(
    rt: &ID2D1RenderTarget,
    rect: DipRect,
    radius: f32,
    color: D2D1_COLOR_F,
    width: f32,
) {
    if let Some(brush) = make_brush(rt, color) {
        let rr = D2D1_ROUNDED_RECT {
            rect: to_d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Valid rounded rect and brush bound to `rt`.
        unsafe { rt.DrawRoundedRectangle(&raw const rr, &brush, width, None) };
    }
}

fn fill_circle(rt: &ID2D1RenderTarget, cx: f32, cy: f32, radius: f32, color: D2D1_COLOR_F) {
    if let Some(brush) = make_brush(rt, color) {
        let ell = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Valid ellipse and brush bound to `rt`.
        unsafe { rt.FillEllipse(&raw const ell, &brush) };
    }
}

fn draw_line(
    rt: &ID2D1RenderTarget,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: D2D1_COLOR_F,
    width: f32,
) {
    if let Some(brush) = make_brush(rt, color) {
        // SAFETY: Draws crisp 1D segment on `rt`.
        unsafe {
            rt.DrawLine(
                Vector2 { x: x0, y: y0 },
                Vector2 { x: x1, y: y1 },
                &brush,
                width,
                None,
            );
        }
    }
}

fn draw_text(
    rt: &ID2D1RenderTarget,
    text: &str,
    format: &IDWriteTextFormat,
    rect: DipRect,
    color: D2D1_COLOR_F,
) {
    if text.is_empty() {
        return;
    }
    if let Some(brush) = make_brush(rt, color) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let d2d_rect = to_d2d_rect(rect);
        // SAFETY: Draws UTF-16 slice clipped to `d2d_rect` using DirectWrite.
        unsafe {
            rt.DrawText(
                &wide,
                format,
                &raw const d2d_rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}
