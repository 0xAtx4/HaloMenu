use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn rgba8(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }

    pub fn with_alpha(mut self, a: f32) -> Self {
        self.a = a.clamp(0.0, 1.0);
        self
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    pub fn to_u8_array(self) -> [u8; 4] {
        [
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.a.clamp(0.0, 1.0) * 255.0).round() as u8,
        ]
    }

    /// Parse `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(r,g,b)`, `rgba(r,g,b,a)`.
    pub fn parse_css(s: &str) -> Option<Self> {
        let s = s.trim();
        if let Some(hex) = s.strip_prefix('#') {
            return match hex.len() {
                3 => {
                    let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                    let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                    let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                    Some(Self::rgb8(r, g, b))
                }
                6 => {
                    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                    Some(Self::rgb8(r, g, b))
                }
                8 => {
                    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                    let a = u8::from_str_radix(&hex[6..8], 16).ok()? as f32 / 255.0;
                    Some(Self::rgba8(r, g, b, a))
                }
                _ => None,
            };
        }
        if let Some(inner) = s.strip_prefix("rgba(").and_then(|v| v.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.len() == 4 {
                let r = parts[0].parse::<f32>().ok()?.clamp(0.0, 255.0) / 255.0;
                let g = parts[1].parse::<f32>().ok()?.clamp(0.0, 255.0) / 255.0;
                let b = parts[2].parse::<f32>().ok()?.clamp(0.0, 255.0) / 255.0;
                let a = parts[3].parse::<f32>().ok()?.clamp(0.0, 1.0);
                return Some(Self::new(r, g, b, a));
            }
        }
        if let Some(inner) = s.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.len() == 3 {
                let r = parts[0].parse::<f32>().ok()?.clamp(0.0, 255.0) / 255.0;
                let g = parts[1].parse::<f32>().ok()?.clamp(0.0, 255.0) / 255.0;
                let b = parts[2].parse::<f32>().ok()?.clamp(0.0, 255.0) / 255.0;
                return Some(Self::new(r, g, b, 1.0));
            }
        }
        None
    }

    pub fn to_hsl(self) -> (f32, f32, f32) {
        let max = self.r.max(self.g).max(self.b);
        let min = self.r.min(self.g).min(self.b);
        let l = (max + min) * 0.5;
        let d = max - min;
        if d.abs() < 1e-6 {
            return (0.0, 0.0, l);
        }
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let mut h = if (max - self.r).abs() < 1e-6 {
            (self.g - self.b) / d + if self.g < self.b { 6.0 } else { 0.0 }
        } else if (max - self.g).abs() < 1e-6 {
            (self.b - self.r) / d + 2.0
        } else {
            (self.r - self.g) / d + 4.0
        };
        h *= 60.0;
        (h, s, l)
    }

    pub fn from_hsl(h: f32, s: f32, l: f32, a: f32) -> Self {
        let h = h.rem_euclid(360.0) / 360.0;
        let s = s.clamp(0.0, 1.0);
        let l = l.clamp(0.0, 1.0);
        if s.abs() < 1e-6 {
            return Self::new(l, l, l, a);
        }
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        let hue_to_rgb = |t: f32| {
            let t = t.rem_euclid(1.0);
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        Self::new(
            hue_to_rgb(h + 1.0 / 3.0),
            hue_to_rgb(h),
            hue_to_rgb(h - 1.0 / 3.0),
            a.clamp(0.0, 1.0),
        )
    }
}

/// Fly-Pie's auto-color adaptation algorithm: preserves hue while mapping
/// luminance and saturation to match theme settings.
pub fn auto_color(avg: Rgba, luminance: f32, saturation: f32, opacity: f32) -> Rgba {
    let (h, mut s, mut l) = avg.to_hsl();
    l = 0.5 + l * 0.5;
    let l_fac = luminance * 2.0 - 1.0;
    l = if l_fac > 0.0 {
        l * (1.0 - l_fac) + l_fac
    } else {
        l * (l_fac + 1.0)
    };
    if s > 0.1 {
        let s_fac = saturation * 2.0 - 1.0;
        s = if s_fac > 0.0 {
            s * (1.0 - s_fac) + s_fac
        } else {
            s * (s_fac + 1.0)
        };
    }
    Rgba::from_hsl(h, s, l, opacity)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorMode {
    Fixed,
    Auto,
    Parent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EasingMode {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    EaseInQuad,
    EaseOutQuad,
    EaseInOutQuad,
    EaseOutBack,
}

impl EasingMode {
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            EasingMode::Linear => t,
            EasingMode::Ease | EasingMode::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            EasingMode::EaseIn => t * t * t,
            EasingMode::EaseOut => 1.0 - (1.0 - t).powi(3),
            EasingMode::EaseInQuad => t * t,
            EasingMode::EaseOutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            EasingMode::EaseInOutQuad => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
                }
            }
            EasingMode::EaseOutBack => {
                const C1: f32 = 1.70158;
                const C3: f32 = C1 + 1.0;
                1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
            }
        }
    }

    pub fn all() -> &'static [EasingMode] {
        &[
            EasingMode::Linear,
            EasingMode::Ease,
            EasingMode::EaseIn,
            EasingMode::EaseOut,
            EasingMode::EaseInOut,
            EasingMode::EaseInQuad,
            EasingMode::EaseOutQuad,
            EasingMode::EaseInOutQuad,
            EasingMode::EaseOutBack,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub global_scale: f32,
    pub easing_duration_ms: u64,
    pub easing_mode: EasingMode,
    pub background_color: Rgba,
    pub text_color: Rgba,
    pub font_family: String,
    pub font_size: f32,
    pub label_font_size: f32,

    // Wedges
    pub wedge_width: f32,
    pub wedge_inner_radius: f32,
    pub wedge_color: Rgba,
    pub wedge_color_hover: Rgba,

    // Center badge
    pub center_color_mode: ColorMode,
    pub center_color_mode_hover: ColorMode,
    pub center_color: Rgba,
    pub center_color_hover: Rgba,
    pub center_border_color: Rgba,
    pub center_size: f32,
    pub center_size_hover: f32,
    pub center_icon_scale: f32,
    pub center_icon_scale_hover: f32,
    pub center_icon_opacity: f32,
    pub center_icon_opacity_hover: f32,

    // Child badges
    pub child_color_mode: ColorMode,
    pub child_color_mode_hover: ColorMode,
    pub child_color: Rgba,
    pub child_color_hover: Rgba,
    pub child_border_color: Rgba,
    pub child_auto_saturation: f32,
    pub child_auto_saturation_hover: f32,
    pub child_auto_luminance: f32,
    pub child_auto_luminance_hover: f32,
    pub child_size: f32,
    pub child_size_hover: f32,
    pub child_offset: f32,
    pub child_offset_hover: f32,
    pub child_icon_scale: f32,
    pub child_icon_scale_hover: f32,
    pub child_draw_above: bool,

    // Grandchild preview dots
    pub grandchild_color_mode: ColorMode,
    pub grandchild_color: Rgba,
    pub grandchild_color_hover: Rgba,
    pub grandchild_size: f32,
    pub grandchild_size_hover: f32,
    pub grandchild_offset: f32,
    pub grandchild_offset_hover: f32,

    // Trace
    pub trace_min_length: f32,
    pub trace_thickness: f32,
    pub trace_color: Rgba,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            name: "Dark".to_string(),
            global_scale: 1.0,
            easing_duration_ms: 210,
            easing_mode: EasingMode::EaseOut,
            background_color: Rgba::rgba8(0, 0, 0, 0.06),
            text_color: Rgba::rgb8(238, 238, 242),
            font_family: "Noto Sans CJK SC".to_string(),
            font_size: 13.0,
            label_font_size: 10.0,
            wedge_width: 220.0,
            wedge_inner_radius: 48.0,
            wedge_color: Rgba::rgba8(0, 0, 0, 0.05),
            wedge_color_hover: Rgba::rgba8(255, 255, 255, 0.05),
            center_color_mode: ColorMode::Fixed,
            center_color_mode_hover: ColorMode::Fixed,
            center_color: Rgba::rgba8(48, 48, 54, 0.94),
            center_color_hover: Rgba::rgba8(54, 54, 62, 0.96),
            center_border_color: Rgba::rgba8(30, 30, 34, 0.92),
            center_size: 98.0,
            center_size_hover: 102.0,
            center_icon_scale: 0.82,
            center_icon_scale_hover: 0.88,
            center_icon_opacity: 0.95,
            center_icon_opacity_hover: 1.0,
            child_color_mode: ColorMode::Fixed,
            child_color_mode_hover: ColorMode::Auto,
            child_color: Rgba::rgba8(46, 46, 52, 0.92),
            child_color_hover: Rgba::rgba8(90, 120, 180, 0.96),
            child_border_color: Rgba::rgba8(24, 24, 28, 0.88),
            child_auto_saturation: 0.35,
            child_auto_saturation_hover: 0.85,
            child_auto_luminance: 0.24,
            child_auto_luminance_hover: 0.36,
            child_size: 52.0,
            child_size_hover: 58.0,
            child_offset: 84.0,
            child_offset_hover: 92.0,
            child_icon_scale: 0.86,
            child_icon_scale_hover: 0.90,
            child_draw_above: false,
            grandchild_color_mode: ColorMode::Fixed,
            grandchild_color: Rgba::rgba8(38, 38, 44, 0.88),
            grandchild_color_hover: Rgba::rgba8(52, 52, 60, 0.95),
            grandchild_size: 16.0,
            grandchild_size_hover: 19.0,
            grandchild_offset: 25.0,
            grandchild_offset_hover: 29.0,
            trace_min_length: 315.0,
            trace_thickness: 6.0,
            trace_color: Rgba::rgba8(34, 34, 38, 0.92),
        }
    }
}

/// Normalizes legacy Chinese/alias preset names into canonical English JSON values.
pub fn canonical_preset_name(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("dark")
        || trimmed.eq_ignore_ascii_case("default")
        || trimmed == "深色"
        || trimmed == "黑色"
    {
        return "Dark";
    }
    if trimmed.eq_ignore_ascii_case("custom") || trimmed == "自定义" {
        return "Custom";
    }
    trimmed
}

/// Returns the built-in theme presets (`Dark`).
pub fn presets() -> Vec<Theme> {
    vec![Theme::default()]
}

pub fn preset_by_name(name: &str) -> Option<Theme> {
    let trimmed = canonical_preset_name(name);
    if trimmed == "Dark" {
        return Some(Theme::default());
    }
    presets()
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_color_parsing() {
        assert_eq!(Rgba::parse_css("#fff"), Some(Rgba::rgb8(255, 255, 255)));
        assert_eq!(Rgba::parse_css("#BDC5E6"), Some(Rgba::rgb8(0xBD, 0xC5, 0xE6)));
        let rgba = Rgba::parse_css("rgba(10, 20, 30, 0.5)").unwrap();
        assert_eq!(rgba.to_u8_array()[0], 10);
        assert!((rgba.a - 0.5).abs() < 1e-4);
        assert!(Rgba::parse_css("not-a-color").is_none());
    }

    #[test]
    fn hsl_roundtrip() {
        let c = Rgba::rgb8(64, 160, 220);
        let (h, s, l) = c.to_hsl();
        let back = Rgba::from_hsl(h, s, l, 1.0);
        assert!((c.r - back.r).abs() < 0.01);
        assert!((c.g - back.g).abs() < 0.01);
        assert!((c.b - back.b).abs() < 0.01);
    }

    #[test]
    fn dark_preset_available() {
        let all = presets();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "Dark");
        assert!(preset_by_name("Dark").is_some());
        assert!(preset_by_name("深色").is_some());
        assert!(preset_by_name("黑色").is_some());
        assert!(preset_by_name("Default").is_some());
        assert_eq!(canonical_preset_name("深色"), "Dark");
        assert_eq!(canonical_preset_name("自定义"), "Custom");
        assert!(preset_by_name("浅色").is_none());
    }

    #[test]
    fn easing_endpoints() {
        for mode in EasingMode::all() {
            assert!((mode.apply(0.0) - 0.0).abs() < 1e-5);
            assert!((mode.apply(1.0) - 1.0).abs() < 1e-5);
        }
    }
}
