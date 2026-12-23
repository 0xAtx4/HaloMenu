use std::collections::HashMap;
use std::path::PathBuf;

use cosmic_text::{
    Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Wrap,
};
use halomenu_core::Rgba;
use tiny_skia::{Pixmap, PixmapPaint, Transform};

/// Discovers a CJK-capable system font file for UI frameworks like `egui`
/// that need raw font bytes. Returns `(font_bytes, ttc_face_index)`.
pub fn find_cjk_font_bytes() -> Option<(Vec<u8>, u32, String)> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();

    let preferred = [
        "Noto Sans CJK SC",
        "Source Han Sans SC",
        "WenQuanYi Zen Hei",
        "PingFang SC",
        "Hiragino Sans GB",
        "Microsoft YaHei",
        "Noto Sans CJK JP",
        "Noto Sans CJK TC",
    ];

    for family in preferred {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight: fontdb::Weight::NORMAL,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        if let Some(id) = db.query(&query)
            && let Some(face) = db.face(id)
            && let fontdb::Source::File(path) = &face.source
            && let Ok(bytes) = std::fs::read(path)
        {
            return Some((bytes, face.index, family.to_string()));
        }
    }

    // Fallback: direct well-known Arch/Linux/macOS/Windows paths.
    let candidates: &[(&str, u32, &str)] = &[
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2, "Noto Sans CJK SC"),
        ("/usr/share/fonts/adobe-source-han-sans/SourceHanSansSC-Regular.otf", 0, "Source Han Sans SC"),
        ("/System/Library/Fonts/PingFang.ttc", 0, "PingFang SC"),
        (r"C:\Windows\Fonts\msyh.ttc", 0, "Microsoft YaHei"),
    ];
    for &(p, idx, name) in candidates {
        let path = PathBuf::from(p);
        if path.is_file()
            && let Ok(bytes) = std::fs::read(&path)
        {
            return Some((bytes, idx, name.to_string()));
        }
    }

    None
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct LabelCacheKey {
    text: String,
    max_width_px: u32,
    font_size_tenth: u32,
    font_family: String,
    color: [u8; 4],
}

/// Pure-Rust shaped text renderer backed by `cosmic-text` + system fonts,
/// with a lightweight bitmap cache so high-FPS dragging stays smooth.
pub struct TextRenderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
    preferred_cjk_family: Option<String>,
    label_cache: HashMap<LabelCacheKey, Option<Pixmap>>,
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    pub fn new() -> Self {
        let font_system = FontSystem::new();
        let preferred_cjk_family = detect_cjk_family(font_system.db());
        tracing::info!(?preferred_cjk_family, "初始化 cosmic-text 字体系统");
        Self {
            font_system,
            swash_cache: SwashCache::new(),
            preferred_cjk_family,
            label_cache: HashMap::new(),
        }
    }

    /// Draws centered, wrapped text onto a premultiplied-alpha `tiny_skia::Pixmap`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        center_x: f32,
        center_y: f32,
        max_width: f32,
        font_family: &str,
        font_size_px: f32,
        color: Rgba,
        opacity: f32,
    ) {
        if text.is_empty() || font_size_px <= 1.0 || opacity <= 0.005 {
            return;
        }

        let key = LabelCacheKey {
            text: text.to_string(),
            max_width_px: max_width.ceil().max(1.0) as u32,
            font_size_tenth: (font_size_px * 10.0).round() as u32,
            font_family: font_family.to_string(),
            color: color.to_u8_array(),
        };

        if !self.label_cache.contains_key(&key) {
            if self.label_cache.len() > 256 {
                self.label_cache.clear();
            }
            let rendered = self.rasterize_label(text, max_width, font_family, font_size_px, color);
            self.label_cache.insert(key.clone(), rendered);
        }

        if let Some(Some(label_pm)) = self.label_cache.get(&key) {
            let tx = (center_x - label_pm.width() as f32 * 0.5).round();
            let ty = (center_y - label_pm.height() as f32 * 0.5).round();
            let paint = PixmapPaint {
                opacity: opacity.clamp(0.0, 1.0),
                ..Default::default()
            };
            pixmap.draw_pixmap(
                0,
                0,
                label_pm.as_ref(),
                &paint,
                Transform::from_translate(tx, ty),
                None,
            );
        }
    }

    fn rasterize_label(
        &mut self,
        text: &str,
        max_width: f32,
        font_family: &str,
        font_size_px: f32,
        color: Rgba,
    ) -> Option<Pixmap> {
        let line_height = (font_size_px * 1.28).ceil();
        let metrics = Metrics::new(font_size_px, line_height);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);

        let wrap_w = max_width.max(font_size_px * 1.5);
        buffer.set_size(Some(wrap_w), None);
        buffer.set_wrap(Wrap::WordOrGlyph);

        let [r, g, b, a] = color.to_u8_array();
        let cos_color = Color::rgba(r, g, b, a);

        let has_non_ascii = !text.is_ascii();
        let chosen_family = if has_non_ascii {
            if let Some(cjk) = &self.preferred_cjk_family {
                Family::Name(cjk.as_str())
            } else if !font_family.is_empty() {
                Family::Name(font_family)
            } else {
                Family::SansSerif
            }
        } else if !font_family.is_empty() && font_exists(self.font_system.db(), font_family) {
            Family::Name(font_family)
        } else {
            Family::SansSerif
        };

        let attrs = Attrs::new().family(chosen_family).color(cos_color);
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(Align::Center));
        buffer.shape_until_scroll(&mut self.font_system, false);

        let runs: Vec<_> = buffer.layout_runs().collect();
        if runs.is_empty() {
            return None;
        }
        let pad = 2.0f32;
        let pm_w = (wrap_w + pad * 2.0).ceil().max(1.0) as u32;
        let pm_h = (runs.len() as f32 * line_height + pad * 2.0).ceil().max(1.0) as u32;
        let mut pm = Pixmap::new(pm_w, pm_h)?;

        let pw = pm.width() as i32;
        let ph = pm.height() as i32;
        let pixels = pm.data_mut();

        for run in &runs {
            for glyph in run.glyphs.iter() {
                let phys = glyph.physical((pad, pad + run.line_y), 1.0);
                let glyph_color = glyph.color_opt.unwrap_or(cos_color);
                let gx = phys.x;
                let gy = phys.y;

                self.swash_cache.with_pixels(
                    &mut self.font_system,
                    phys.cache_key,
                    glyph_color,
                    |off_x, off_y, col| {
                        let px = gx + off_x;
                        let py = gy + off_y;
                        if px < 0 || py < 0 || px >= pw || py >= ph {
                            return;
                        }
                        let ca = col.a();
                        if ca == 0 {
                            return;
                        }
                        let src_a = ca as f32 / 255.0;
                        let src_r = (col.r() as f32 / 255.0) * src_a;
                        let src_g = (col.g() as f32 / 255.0) * src_a;
                        let src_b = (col.b() as f32 / 255.0) * src_a;

                        let idx = ((py * pw + px) * 4) as usize;
                        let dst_r = pixels[idx] as f32 / 255.0;
                        let dst_g = pixels[idx + 1] as f32 / 255.0;
                        let dst_b = pixels[idx + 2] as f32 / 255.0;
                        let dst_a = pixels[idx + 3] as f32 / 255.0;

                        let inv = 1.0 - src_a;
                        pixels[idx] = ((src_r + dst_r * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
                        pixels[idx + 1] =
                            ((src_g + dst_g * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
                        pixels[idx + 2] =
                            ((src_b + dst_b * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
                        pixels[idx + 3] =
                            ((src_a + dst_a * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
                    },
                );
            }
        }
        Some(pm)
    }
}

fn font_exists(db: &fontdb::Database, family: &str) -> bool {
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        ..Default::default()
    };
    db.query(&query).is_some()
}

fn detect_cjk_family(db: &fontdb::Database) -> Option<String> {
    for family in [
        "Noto Sans CJK SC",
        "Source Han Sans SC",
        "WenQuanYi Zen Hei",
        "PingFang SC",
        "Hiragino Sans GB",
        "Microsoft YaHei",
        "Noto Sans CJK TC",
        "Noto Sans CJK JP",
    ] {
        if font_exists(db, family) {
            return Some(family.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_cjk_text_without_empty_pixels() {
        let mut renderer = TextRenderer::new();
        let mut pixmap = Pixmap::new(240, 80).unwrap();
        renderer.draw_centered(
            &mut pixmap,
            "常用工具 HaloMenu",
            120.0,
            40.0,
            220.0,
            "Noto Sans CJK SC",
            18.0,
            Rgba::rgb8(255, 255, 255),
            1.0,
        );
        let non_zero_alpha = pixmap.data().as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert!(non_zero_alpha > 50, "expected rendered CJK glyphs, got {non_zero_alpha} pixels");
    }
}
