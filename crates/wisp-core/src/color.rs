use crate::error::ConfigError;

/// RGBA color with 8-bit channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RgbaColor {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbaColor {
    pub const TRANSPARENT: Self = Self {
        a: 0,
        r: 0,
        g: 0,
        b: 0,
    };

    #[must_use]
    pub const fn new(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self { a, r, g, b }
    }

    /// Parses `#RRGGBB` (opaque alpha `0xFF`) or `#AARRGGBB`.
    pub fn parse_hex(input: &str) -> Result<Self, ConfigError> {
        let trimmed = input.trim();
        let hex = trimmed
            .strip_prefix('#')
            .ok_or_else(|| ConfigError::InvalidColor {
                value: input.to_string(),
            })?;

        match hex.len() {
            6 => {
                let r = parse_byte(&hex[0..2], input)?;
                let g = parse_byte(&hex[2..4], input)?;
                let b = parse_byte(&hex[4..6], input)?;
                Ok(Self { a: 0xFF, r, g, b })
            }
            8 => {
                let a = parse_byte(&hex[0..2], input)?;
                let r = parse_byte(&hex[2..4], input)?;
                let g = parse_byte(&hex[4..6], input)?;
                let b = parse_byte(&hex[6..8], input)?;
                Ok(Self { a, r, g, b })
            }
            _ => Err(ConfigError::InvalidColor {
                value: input.to_string(),
            }),
        }
    }

    /// Packs into Win32 `ACCENT_POLICY.GradientColor` (`0xAABBGGRR`).
    #[must_use]
    pub const fn to_win32_abgr(self) -> u32 {
        ((self.a as u32) << 24) | ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }

    /// Packs into Win32 `COLORREF` (`0x00BBGGRR`).
    #[must_use]
    pub const fn to_colorref(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }

    #[must_use]
    pub fn to_hex_argb(self) -> String {
        format!("#{:02X}{:02X}{:02X}{:02X}", self.a, self.r, self.g, self.b)
    }
}

fn parse_byte(slice: &str, original: &str) -> Result<u8, ConfigError> {
    u8::from_str_radix(slice, 16).map_err(|_| ConfigError::InvalidColor {
        value: original.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rrggbb_as_opaque() {
        let color = RgbaColor::parse_hex("#123456").unwrap();
        assert_eq!(color, RgbaColor::new(0xFF, 0x12, 0x34, 0x56));
        assert_eq!(color.to_win32_abgr(), 0xFF56_3412);
        assert_eq!(color.to_colorref(), 0x0056_3412);
    }

    #[test]
    fn parses_aarrggbb_correctly() {
        let color = RgbaColor::parse_hex("#661234AB").unwrap();
        assert_eq!(color, RgbaColor::new(0x66, 0x12, 0x34, 0xAB));
        assert_eq!(color.to_win32_abgr(), 0x66AB_3412);
        assert_eq!(color.to_hex_argb(), "#661234AB");
    }

    #[test]
    fn rejects_malformed_hex() {
        assert!(RgbaColor::parse_hex("123456").is_err());
        assert!(RgbaColor::parse_hex("#12345").is_err());
        assert!(RgbaColor::parse_hex("#GGGGGG").is_err());
        assert!(RgbaColor::parse_hex("#123456789").is_err());
    }
}
