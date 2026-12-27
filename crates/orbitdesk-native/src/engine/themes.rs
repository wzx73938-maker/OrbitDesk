use crate::schema::ThemeId;
use tiny_skia::Color;

/// Visual color palette for an OrbitDesk theme, matching `src/shared/themes.ts` 1:1.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_light: bool,
    /// Straight RGBA `[r, g, b, a]` for rope/branch/orbit base stroke.
    pub rope_stroke: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for focused/hovered highlight stroke.
    pub rope_highlight: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for soft outer glow halo.
    pub rope_glow: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for frosted glass tile fill.
    pub glass_fill: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for hovered glass tile fill.
    pub glass_fill_hover: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for glass tile border.
    pub glass_border: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for 1px top rim specular highlight.
    pub glass_rim: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for primary UI / icon fallback text color.
    pub text_color: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for primary accent (pins, handles, badges).
    pub accent_primary: [u8; 4],
    /// Straight RGBA `[r, g, b, a]` for cool secondary accent (app/url glyphs).
    pub accent_cool: [u8; 4],
    /// Linear RGB `[0..1]` for Black Hole inner plasma.
    pub bh_inner: [f32; 3],
    /// Linear RGB `[0..1]` for Black Hole outer plasma.
    pub bh_outer: [f32; 3],
    /// Linear RGB `[0..1]` for Black Hole photon ring.
    pub bh_photon: [f32; 3],
}

impl ThemePalette {
    #[inline]
    pub fn skia_color(rgba: [u8; 4]) -> Color {
        Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
    }

    #[inline]
    pub fn skia_color_scaled_alpha(rgba: [u8; 4], alpha_mul: f32) -> Color {
        let a = ((rgba[3] as f32) * alpha_mul.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
        Color::from_rgba8(rgba[0], rgba[1], rgba[2], a)
    }

    #[inline]
    pub fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
        let u = t.clamp(0.0, 1.0);
        let inv = 1.0 - u;
        [
            (a[0] as f32 * inv + b[0] as f32 * u).round().clamp(0.0, 255.0) as u8,
            (a[1] as f32 * inv + b[1] as f32 * u).round().clamp(0.0, 255.0) as u8,
            (a[2] as f32 * inv + b[2] as f32 * u).round().clamp(0.0, 255.0) as u8,
            (a[3] as f32 * inv + b[3] as f32 * u).round().clamp(0.0, 255.0) as u8,
        ]
    }
}

/// Returns the exact palette for each of the 4 OrbitDesk themes.
pub fn theme_palette(id: &ThemeId) -> ThemePalette {
    match id {
        ThemeId::DeepSpace => ThemePalette {
            is_light: false,
            // rgba(235, 240, 255, 0.36)
            rope_stroke: [235, 240, 255, 92],
            // rgba(245, 166, 35, 0.85)
            rope_highlight: [245, 166, 35, 217],
            // rgba(245, 166, 35, 0.32)
            rope_glow: [245, 166, 35, 82],
            glass_fill: [18, 22, 34, 186],
            glass_fill_hover: [30, 36, 54, 218],
            glass_border: [235, 240, 255, 48],
            glass_rim: [255, 255, 255, 84],
            text_color: [241, 245, 255, 242],
            accent_primary: [245, 166, 35, 255],
            accent_cool: [96, 165, 250, 255],
            bh_inner: [0.98, 0.66, 0.16],
            bh_outer: [0.78, 0.24, 0.11],
            bh_photon: [1.0, 0.95, 0.86],
        },
        ThemeId::ZenPaper => ThemePalette {
            is_light: true,
            // rgba(39, 39, 42, 0.52)
            rope_stroke: [39, 39, 42, 133],
            // rgba(185, 74, 62, 0.78)
            rope_highlight: [185, 74, 62, 199],
            // rgba(24, 24, 27, 0.16)
            rope_glow: [24, 24, 27, 41],
            glass_fill: [250, 248, 244, 212],
            glass_fill_hover: [255, 253, 249, 238],
            glass_border: [39, 39, 42, 54],
            glass_rim: [255, 255, 255, 190],
            text_color: [28, 28, 32, 242],
            accent_primary: [185, 74, 62, 255],
            accent_cool: [71, 85, 105, 255],
            bh_inner: [0.72, 0.29, 0.24],
            bh_outer: [0.24, 0.24, 0.27],
            bh_photon: [0.96, 0.92, 0.88],
        },
        ThemeId::BiolumCanopy => ThemePalette {
            is_light: false,
            // rgba(110, 231, 183, 0.45)
            rope_stroke: [110, 231, 183, 115],
            // rgba(163, 230, 53, 0.88)
            rope_highlight: [163, 230, 53, 224],
            // rgba(45, 212, 191, 0.34)
            rope_glow: [45, 212, 191, 87],
            glass_fill: [11, 30, 28, 188],
            glass_fill_hover: [18, 46, 42, 222],
            glass_border: [110, 231, 183, 56],
            glass_rim: [190, 255, 230, 92],
            text_color: [232, 253, 245, 242],
            accent_primary: [45, 212, 191, 255],
            accent_cool: [163, 230, 53, 255],
            bh_inner: [0.18, 0.83, 0.75],
            bh_outer: [0.06, 0.42, 0.40],
            bh_photon: [0.85, 1.0, 0.95],
        },
        ThemeId::CyberAurora => ThemePalette {
            is_light: false,
            // rgba(196, 181, 253, 0.44)
            rope_stroke: [196, 181, 253, 112],
            // rgba(56, 189, 248, 0.90)
            rope_highlight: [56, 189, 248, 230],
            // rgba(232, 121, 249, 0.35)
            rope_glow: [232, 121, 249, 89],
            glass_fill: [22, 18, 42, 188],
            glass_fill_hover: [34, 28, 66, 224],
            glass_border: [196, 181, 253, 62],
            glass_rim: [224, 242, 254, 102],
            text_color: [243, 240, 255, 245],
            accent_primary: [56, 189, 248, 255],
            accent_cool: [232, 121, 249, 255],
            bh_inner: [0.22, 0.74, 0.97],
            bh_outer: [0.72, 0.28, 0.92],
            bh_photon: [0.94, 0.98, 1.0],
        },
    }
}
