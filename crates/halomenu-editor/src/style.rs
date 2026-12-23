//! Preview studio backdrop and polar compass guide painting (preserved from 图一).

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};
use halomenu_core::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewBackdrop {
    LightDesktop,
    DarkDesktop,
}

impl PreviewBackdrop {
    pub fn label_for(self, lang: Language) -> &'static str {
        match (self, lang) {
            (PreviewBackdrop::LightDesktop, Language::Zh) => "浅色",
            (PreviewBackdrop::LightDesktop, Language::En) => "Light",
            (PreviewBackdrop::DarkDesktop, Language::Zh) => "深色",
            (PreviewBackdrop::DarkDesktop, Language::En) => "Dark",
        }
    }
}

/// Synchronizes egui's built-in Light/Dark theme with the selected preview backdrop.
pub fn sync_egui_theme(ctx: &egui::Context, mode: PreviewBackdrop) {
    match mode {
        PreviewBackdrop::LightDesktop => ctx.set_theme(egui::Theme::Light),
        PreviewBackdrop::DarkDesktop => ctx.set_theme(egui::Theme::Dark),
    }
}

/// Draws the backdrop surface behind the live HaloMenu preview wheel,
/// strictly clipped inside `rect` so soft radial glows never bleed past the corners.
pub fn paint_preview_backdrop(painter: &egui::Painter, rect: Rect, mode: PreviewBackdrop) {
    let radius = CornerRadius::same(12);
    let clipped = painter.with_clip_rect(rect);

    match mode {
        PreviewBackdrop::LightDesktop => {
            clipped.rect_filled(rect, radius, Color32::from_rgb(0xE4, 0xE8, 0xF0));
            let c = rect.center();
            clipped.circle_filled(
                Pos2::new(c.x - rect.width() * 0.22, c.y - rect.height() * 0.2),
                rect.width() * 0.42,
                Color32::from_rgba_unmultiplied(0xB8, 0xCC, 0xF2, 0x45),
            );
            clipped.circle_filled(
                Pos2::new(c.x + rect.width() * 0.24, c.y + rect.height() * 0.22),
                rect.width() * 0.38,
                Color32::from_rgba_unmultiplied(0xD8, 0xC6, 0xEE, 0x35),
            );
            let step = 24.0;
            let dot = Color32::from_rgba_unmultiplied(30, 40, 60, 18);
            let mut y = rect.min.y + 16.0;
            while y < rect.max.y - 12.0 {
                let mut x = rect.min.x + 16.0;
                while x < rect.max.x - 12.0 {
                    clipped.circle_filled(Pos2::new(x, y), 1.0, dot);
                    x += step;
                }
                y += step;
            }
        }
        PreviewBackdrop::DarkDesktop => {
            clipped.rect_filled(rect, radius, Color32::from_rgb(0x13, 0x16, 0x22));
            let c = rect.center();
            clipped.circle_filled(
                Pos2::new(c.x - rect.width() * 0.22, c.y - rect.height() * 0.18),
                rect.width() * 0.42,
                Color32::from_rgba_unmultiplied(0x3B, 0x3F, 0x7A, 0x24),
            );
            clipped.circle_filled(
                Pos2::new(c.x + rect.width() * 0.25, c.y + rect.height() * 0.22),
                rect.width() * 0.38,
                Color32::from_rgba_unmultiplied(0x1F, 0x62, 0x78, 0x1E),
            );
            let step = 24.0;
            let dot = Color32::from_rgba_unmultiplied(255, 255, 255, 11);
            let mut y = rect.min.y + 16.0;
            while y < rect.max.y - 12.0 {
                let mut x = rect.min.x + 16.0;
                while x < rect.max.x - 12.0 {
                    clipped.circle_filled(Pos2::new(x, y), 1.0, dot);
                    x += step;
                }
                y += step;
            }
        }
    }

    let border_col = match mode {
        PreviewBackdrop::LightDesktop => Color32::from_rgb(0xC6, 0xCC, 0xD8),
        PreviewBackdrop::DarkDesktop => Color32::from_rgb(0x3A, 0x40, 0x52),
    };

    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, border_col),
        StrokeKind::Inside,
    );
}

/// Paints a crisp polar compass overlay (8 rays + degree labels) inside the preview rect.
pub fn paint_polar_guides(painter: &egui::Painter, rect: Rect, backdrop: PreviewBackdrop) {
    let center = rect.center();
    let max_r = rect.width().min(rect.height()) * 0.44;
    let (line_col, text_col) = match backdrop {
        PreviewBackdrop::LightDesktop => (
            Color32::from_rgba_unmultiplied(40, 50, 75, 42),
            Color32::from_rgba_unmultiplied(45, 55, 80, 145),
        ),
        _ => (
            Color32::from_rgba_unmultiplied(180, 196, 230, 34),
            Color32::from_rgba_unmultiplied(185, 200, 235, 130),
        ),
    };
    let stroke = Stroke::new(1.0, line_col);
    let clipped = painter.with_clip_rect(rect);
    clipped.circle_stroke(center, max_r * 0.56, stroke);
    clipped.circle_stroke(center, max_r * 0.90, stroke);
    for deg in (0..360).step_by(45) {
        let rad = ((deg as f32) - 90.0).to_radians();
        let dir = Vec2::new(rad.cos(), rad.sin());
        clipped.line_segment([center + dir * (max_r * 0.24), center + dir * (max_r * 0.94)], stroke);
        let label_pos = center + dir * (max_r * 1.01);
        clipped.text(
            label_pos,
            egui::Align2::CENTER_CENTER,
            format!("{deg}°"),
            FontId::new(10.0, FontFamily::Proportional),
            text_col,
        );
    }
}
