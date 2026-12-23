//! Pure-Rust 2D software renderer for HaloMenu.
//!
//! Uses `tiny-skia` for anti-aliased vector rendering, `resvg` for SVG icons,
//! and `cosmic-text` with system font discovery for crisp CJK and Emoji text.

pub mod anim;
pub mod canvas;
pub mod icons;
pub mod text;

pub use anim::{AnimSnapshot, MenuAnimator};
pub use canvas::{CommitVisual, HaloRenderer};
pub use icons::{EMBEDDED_ICON_NAMES, IconCache, UiIcon, parse_badge_suffix, render_ui_icon_rgba};
pub use text::{TextRenderer, find_cjk_font_bytes};
