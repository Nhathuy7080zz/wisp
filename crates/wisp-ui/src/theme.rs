//! Windows 11 Fluent / Mica dark-mode design tokens matching `.impeccable/surfaces/wisp-ui.md`.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

#[must_use]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

#[must_use]
pub const fn rgb(r: u8, g: u8, b: u8) -> D2D1_COLOR_F {
    rgba(r, g, b, 1.0)
}

// Layout geometry (DIPs)
pub const INITIAL_WIDTH: i32 = 1120;
pub const INITIAL_HEIGHT: i32 = 720;
pub const MIN_WIDTH: i32 = 920;
pub const MIN_HEIGHT: i32 = 600;
pub const NAV_WIDTH: f32 = 224.0;
pub const CONTENT_PAD_X: f32 = 28.0;
pub const CONTENT_PAD_Y: f32 = 24.0;
pub const CARD_RADIUS: f32 = 8.0;
pub const CTRL_RADIUS: f32 = 6.0;
pub const CARD_GAP: f32 = 12.0;

// Surfaces (tuned so Windows 11 Mica shows subtly through the window shell while cards stay crisp)
pub const BG_SHELL_MICA: D2D1_COLOR_F = rgba(16, 19, 24, 0.72);
pub const BG_SHELL_OPAQUE: D2D1_COLOR_F = rgb(18, 21, 27);
pub const BG_NAV_RAIL: D2D1_COLOR_F = rgba(19, 23, 30, 0.78);
pub const BG_CARD: D2D1_COLOR_F = rgba(28, 33, 43, 0.90);
pub const BG_CARD_HOVER: D2D1_COLOR_F = rgba(36, 42, 54, 0.94);
pub const BG_SUBTLE: D2D1_COLOR_F = rgba(255, 255, 255, 0.045);
pub const BG_SUBTLE_HOVER: D2D1_COLOR_F = rgba(255, 255, 255, 0.08);
pub const BG_NAV_ACTIVE: D2D1_COLOR_F = rgba(56, 189, 248, 0.13);
pub const BG_INPUT: D2D1_COLOR_F = rgba(15, 18, 24, 0.94);

// Hairline Borders
pub const BORDER_HAIRLINE: D2D1_COLOR_F = rgba(255, 255, 255, 0.08);
pub const BORDER_STRONG: D2D1_COLOR_F = rgba(255, 255, 255, 0.16);
pub const BORDER_ACCENT: D2D1_COLOR_F = rgba(56, 189, 248, 0.55);

// Typography colors
pub const TEXT_PRIMARY: D2D1_COLOR_F = rgb(243, 245, 249);
pub const TEXT_SECONDARY: D2D1_COLOR_F = rgb(156, 165, 181);
pub const TEXT_MUTED: D2D1_COLOR_F = rgb(107, 116, 134);
pub const TEXT_ON_ACCENT: D2D1_COLOR_F = rgb(10, 17, 26);

// Restrained Sky-Cyan Accent
pub const ACCENT: D2D1_COLOR_F = rgb(56, 189, 248);
pub const ACCENT_HOVER: D2D1_COLOR_F = rgb(125, 211, 252);
pub const ACCENT_SUBTLE: D2D1_COLOR_F = rgba(56, 189, 248, 0.16);

// Semantic Status
pub const SUCCESS: D2D1_COLOR_F = rgb(52, 211, 153);
pub const SUCCESS_BG: D2D1_COLOR_F = rgba(52, 211, 153, 0.14);
pub const WARNING: D2D1_COLOR_F = rgb(251, 191, 36);
pub const WARNING_BG: D2D1_COLOR_F = rgba(251, 191, 36, 0.14);
pub const DANGER: D2D1_COLOR_F = rgb(248, 113, 113);
pub const DANGER_BG: D2D1_COLOR_F = rgba(248, 113, 113, 0.14);

// Curated Taskbar Tint Swatches (RRGGBB hex)
pub const TASKBAR_SWATCHES: &[(&str, [u8; 3])] = &[
    ("000000", [0x00, 0x00, 0x00]),
    ("121218", [0x12, 0x12, 0x18]),
    ("181C24", [0x18, 0x1C, 0x24]),
    ("0F172A", [0x0F, 0x17, 0x2A]),
    ("0C2233", [0x0C, 0x22, 0x33]),
    ("132A2E", [0x13, 0x2A, 0x2E]),
    ("1E1B2E", [0x1E, 0x1B, 0x2E]),
    ("261A22", [0x26, 0x1A, 0x22]),
    ("242424", [0x24, 0x24, 0x24]),
    ("F3F5F9", [0xF3, 0xF5, 0xF9]),
];
