//! Style tokens, defined once so every renderer agrees.

use crate::scene::Color;

pub const BG: Color = Color::hex(0x0b0d10);
pub const GLOW_TEAL: Color = Color::hexa(0x1f9d8a, 0.55);
pub const GLOW_PURPLE: Color = Color::hexa(0x6d4aff, 0.38);
pub const GLOW_WARM: Color = Color::hexa(0xc2410c, 0.20);

pub const GLASS_CHROME: Color = Color::hexa(0x12161c, 0.55);
pub const GLASS_SIDE: Color = Color::hexa(0x12161c, 0.50);
pub const GLASS_LIST: Color = Color::hexa(0x0b0e12, 0.62);
pub const EDGE: Color = Color::hexa(0xffffff, 0.07);
pub const HIGHLIGHT: Color = Color::hexa(0xffffff, 0.10);

pub const TEXT: Color = Color::hex(0xe6e9ef);
pub const TEXT_DIM: Color = Color::hex(0x8b93a1);
pub const TEXT_FAINT: Color = Color::hex(0x5f6775);
pub const ACCENT: Color = Color::hex(0x5eead4);
pub const PURPLE: Color = Color::hex(0xa78bfa);
pub const AMBER: Color = Color::hex(0xf5b452);

/// Letter spacing for uppercase mono labels, in em.
pub const LABEL_TRACKING: f32 = 0.14;

pub const TITLE_H: f32 = 40.0;
pub const TOOL_H: f32 = 48.0;
pub const SIDEBAR_W: f32 = 228.0;
pub const PREVIEW_W: f32 = 290.0;
pub const LIST_HEAD_H: f32 = 58.0;
pub const COL_HEAD_H: f32 = 30.0;
pub const ROW_H: f32 = 32.0;
pub const STATUS_H: f32 = 30.0;
pub const LIST_PAD_BOTTOM: f32 = 12.0;
pub const CAPTION_BTN_W: f32 = 46.0;

/// Opacity of the background layers. `GLASS` lets DWM's live acrylic show through; `OPAQUE`
/// is the fallback when transparency effects are off or the backdrop isn't available.
#[derive(Clone, Copy)]
pub struct Tints {
    pub base: f32,
    pub glow: f32,
    pub chrome: f32,
    pub side: f32,
    pub list: f32,
}

impl Tints {
    pub const GLASS: Self = Self { base: 0.38, glow: 0.75, chrome: 0.30, side: 0.28, list: 0.42 };
    pub const OPAQUE: Self = Self { base: 1.0, glow: 1.0, chrome: 0.55, side: 0.50, list: 0.62 };
}
