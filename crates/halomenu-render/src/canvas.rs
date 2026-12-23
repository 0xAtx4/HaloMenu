use std::f32::consts::PI;
use std::time::Instant;

use halomenu_core::{
    ColorMode, HoverTarget, Language, MenuSession, Point, ResolvedMenuNode, Rgba, Theme,
    auto_color, deg_to_offset,
};
use tiny_skia::{
    FillRule, FilterQuality, GradientStop, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint,
    RadialGradient,
    SpreadMode, Stroke, Transform,
};

use crate::anim::{AnimSnapshot, MenuAnimator};
use crate::icons::{IconCache, parse_badge_suffix};
use crate::text::TextRenderer;

/// Optional confirmation state rendered while a committed leaf badge lingers
/// and the rest of the ring collapses & fades out (Fly-Pie closing choreography).
#[derive(Debug, Clone)]
pub struct CommitVisual {
    /// Selected leaf badge when executing an action (`None` = smooth cancel collapse).
    pub leaf: Option<ResolvedMenuNode>,
    pub leaf_pos: Point,
    /// `0.0` (just released) -> `1.0` (ring collapsed & scene faded out).
    pub progress: f32,
}

/// Pure-Rust 2D software renderer that paints a `MenuSession` onto a
/// premultiplied RGBA8 `tiny_skia::Pixmap` with Fly-Pie-style choreography:
/// - Smooth open radial bloom (`EaseOutBack`)
/// - Full ancestor breadcrumb trace with **collapsing sibling rings**
/// - Dragged child badge tracking the cursor with thick straight trace line
/// - Smooth commit collapse & lingering selected leaf confirmation
pub struct HaloRenderer {
    text: TextRenderer,
    icons: IconCache,
    animator: MenuAnimator,
    shadow_sprite: Option<Pixmap>,
    language: Language,
}

impl Default for HaloRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl HaloRenderer {
    pub fn new() -> Self {
        Self {
            text: TextRenderer::new(),
            icons: IconCache::new(),
            animator: MenuAnimator::new(),
            shadow_sprite: build_shadow_sprite(64),
            language: Language::Zh,
        }
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.animator.set_language(lang);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_icon_scaled(
        &mut self,
        pixmap: &mut Pixmap,
        icon_name: &str,
        cx: f32,
        cy: f32,
        target_px: f32,
        tint: Rgba,
        opacity: f32,
    ) -> bool {
        let clamped_target = target_px.max(8.0);
        let bucket = icon_bucket_px(clamped_target);
        let Some(icon) = self.icons.get(icon_name, bucket, tint) else {
            return false;
        };
        let iw = icon.pixmap.width() as f32;
        let ih = icon.pixmap.height() as f32;
        let scale = clamped_target / iw.max(ih).max(1.0);
        let tx = cx - iw * scale * 0.5;
        let ty = cy - ih * scale * 0.5;
        let paint = PixmapPaint {
            opacity: opacity.clamp(0.0, 1.0),
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        pixmap.draw_pixmap(
            0,
            0,
            icon.pixmap.as_ref(),
            &paint,
            Transform::from_scale(scale, scale).post_translate(tx, ty),
            None,
        );
        true
    }

    fn draw_shadow_cached(
        &self,
        pixmap: &mut Pixmap,
        cx: f32,
        cy: f32,
        outer_r: f32,
        opacity: f32,
    ) {
        if opacity <= 0.01 || outer_r <= 0.5 {
            return;
        }
        if let Some(sprite) = self.shadow_sprite.as_ref() {
            let diam = outer_r * 2.0;
            let scale = diam / sprite.width() as f32;
            let paint = PixmapPaint {
                opacity: opacity.clamp(0.0, 1.0),
                quality: FilterQuality::Bilinear,
                ..Default::default()
            };
            pixmap.draw_pixmap(
                0,
                0,
                sprite.as_ref(),
                &paint,
                Transform::from_scale(scale, scale).post_translate(cx - outer_r, cy - outer_r),
                None,
            );
        } else {
            draw_shadow_circle(pixmap, cx, cy, outer_r, opacity);
        }
    }

    pub fn reset_animations(&mut self) {
        self.animator.reset();
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        self.animator.is_animating(now)
    }

    pub fn system_icon_names(&self) -> Vec<String> {
        self.icons.available_icon_names()
    }

    /// Rasterizes an icon (embedded SVG, theme icon, path, or `-#rrggbb` badge)
    /// into straight RGBA8 bytes suitable for UI thumbnails in the editor.
    pub fn render_icon_rgba(&mut self, name: &str, size_px: u32, tint: Rgba) -> Option<Vec<u8>> {
        let icon = self.icons.get(name, size_px, tint)?;
        let len = (icon.pixmap.width() * icon.pixmap.height() * 4) as usize;
        let mut straight = vec![0u8; len];
        for (dst, src) in straight
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(icon.pixmap.data().as_chunks::<4>().0.iter())
        {
            let a = src[3];
            if a == 0 {
                dst.copy_from_slice(&[0, 0, 0, 0]);
            } else {
                let af = a as f32 / 255.0;
                dst[0] = ((src[0] as f32 / af).min(255.0)).round() as u8;
                dst[1] = ((src[1] as f32 / af).min(255.0)).round() as u8;
                dst[2] = ((src[2] as f32 / af).min(255.0)).round() as u8;
                dst[3] = a;
            }
        }
        Some(straight)
    }

    pub fn render_session_at(
        &mut self,
        pixmap: &mut Pixmap,
        session: &MenuSession,
        dpi_scale: f32,
        alpha_factor: f32,
        now: Instant,
        animated: bool,
    ) {
        self.render_session_with_commit(
            pixmap,
            session,
            dpi_scale,
            alpha_factor,
            now,
            animated,
            None,
        );
    }

    /// Renders `session` with optional Fly-Pie commit/closing collapse choreography.
    #[allow(clippy::too_many_arguments)]
    pub fn render_session_with_commit(
        &mut self,
        pixmap: &mut Pixmap,
        session: &MenuSession,
        dpi_scale: f32,
        alpha_factor: f32,
        now: Instant,
        animated: bool,
        commit: Option<&CommitVisual>,
    ) {
        if !session.is_revealed() || alpha_factor <= 0.005 {
            pixmap.fill(tiny_skia::Color::TRANSPARENT);
            return;
        }

        let theme = session.theme().clone();
        let s = theme.global_scale * dpi_scale;
        let commit_t = commit.map(|c| c.progress.clamp(0.0, 1.0)).unwrap_or(0.0);

        // During commit confirmation: rings collapse quickly (0.0 -> 0.55) while
        // the selected leaf and trace linger clearly and fade cleanly (0.45 -> 1.0).
        let ring_collapse = if commit.is_some() {
            (commit_t / 0.55).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let scene_fade = if commit.is_some() {
            1.0 - ((commit_t - 0.35) / 0.65).clamp(0.0, 1.0)
        } else {
            1.0
        };

        let snap = if animated {
            self.animator
                .sample(session, now, alpha_factor * scene_fade, ring_collapse)
        } else {
            let child_count = session.active_node().children.len();
            let depth = session.path_depth();
            let hovered = match session.hover() {
                HoverTarget::Child(i) => Some(i),
                _ => None,
            };
            AnimSnapshot {
                open_alpha: (alpha_factor * scene_fade).clamp(0.0, 1.0),
                bloom: 1.0,
                center: session.active_center(),
                child_hover: (0..child_count)
                    .map(|i| if hovered == Some(i) { 1.0 } else { 0.0 })
                    .collect(),
                ancestor_collapse: vec![1.0; depth],
                center_hover: if matches!(session.hover(), HoverTarget::Center) {
                    1.0
                } else {
                    0.0
                },
                active_wedge: session.hovered_wedge_range().map(|(a, b)| (a, b, 1.0)),
                fading_wedge: None,
                label_alpha: 1.0,
                commit_collapse: ring_collapse,
            }
        };

        let alpha = snap.open_alpha.clamp(0.0, 1.0);
        if alpha <= 0.005 {
            pixmap.fill(tiny_skia::Color::TRANSPARENT);
            return;
        }

        // 1. Single-pass clear + subtle dimming backdrop (saves a full 9.2 MB software blend!).
        let fill_color = if !session.preview_mode() {
            let bg = theme
                .background_color
                .with_alpha(theme.background_color.a * alpha * (1.0 - ring_collapse * 0.5));
            if bg.a > 0.002 {
                let a = bg.a.clamp(0.0, 1.0);
                tiny_skia::Color::from_rgba(
                    bg.r.clamp(0.0, 1.0) * a,
                    bg.g.clamp(0.0, 1.0) * a,
                    bg.b.clamp(0.0, 1.0) * a,
                    a,
                )
                .unwrap_or(tiny_skia::Color::TRANSPARENT)
            } else {
                tiny_skia::Color::TRANSPARENT
            }
        } else {
            tiny_skia::Color::TRANSPARENT
        };
        pixmap.fill(fill_color);

        let cx = (snap.center.x as f32) * dpi_scale;
        let cy = (snap.center.y as f32) * dpi_scale;
        let bloom_pos = 0.50 + 0.50 * snap.bloom;
        let bloom_size = (0.68 + 0.32 * snap.bloom).max(0.1);

        // 2. Selection wedges behind the active ring (fade out quickly on commit).
        let wedge_alpha = alpha * (1.0 - ring_collapse);
        if wedge_alpha > 0.01 {
            self.draw_wedges(pixmap, &theme, cx, cy, s, wedge_alpha, &snap);
        }

        // 3. Full trace chain connecting ALL ancestor nodes & the active ring.
        // On desktop overlays, ancestor centers remain strictly locked at their anchors.
        let trace = session.idealized_trace_points();
        let (shift_x, shift_y) = if session.preview_mode() {
            (
                snap.center.x - session.active_center().x,
                snap.center.y - session.active_center().y,
            )
        } else {
            (0.0, 0.0)
        };
        let shifted_trace: Vec<(f32, f32)> = trace
            .iter()
            .map(|p| {
                (
                    (p.x + shift_x) as f32 * dpi_scale,
                    (p.y + shift_y) as f32 * dpi_scale,
                )
            })
            .collect();

        // Draw straight solid dark trace lines between consecutive breadcrumb nodes.
        for pair in shifted_trace.windows(2) {
            draw_line(
                pixmap,
                pair[0].0,
                pair[0].1,
                pair[1].0,
                pair[1].1,
                theme.trace_thickness * s,
                theme.trace_color.with_alpha(theme.trace_color.a * alpha),
            );
        }

        // Draw active drag line OR commit line from active center to the leaf!
        if let Some(c) = commit
            && c.leaf.is_some()
        {
            draw_line(
                pixmap,
                cx,
                cy,
                c.leaf_pos.x as f32 * dpi_scale,
                c.leaf_pos.y as f32 * dpi_scale,
                theme.trace_thickness * s,
                theme.trace_color.with_alpha(theme.trace_color.a * alpha),
            );
        } else if session.dragged_child().is_some() {
            let ptr = session.pointer_pos();
            draw_line(
                pixmap,
                cx,
                cy,
                ptr.x as f32 * dpi_scale,
                ptr.y as f32 * dpi_scale,
                theme.trace_thickness * s,
                theme.trace_color.with_alpha(theme.trace_color.a * alpha),
            );
        }

        // 4. Render EVERY ancestor node with its **collapsed sibling ring** (Fly-Pie signature look!).
        let path_indices = session.path_indices();
        for k in 0..path_indices.len() {
            if let Some(&(ax, ay)) = shifted_trace.get(k) {
                let anc_node = session.root().at_path(&path_indices[..k]);
                let next_child_idx = path_indices[k];
                let col_t = snap
                    .ancestor_collapse
                    .get(k)
                    .copied()
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                let is_direct_parent_hovered =
                    commit.is_none() && k + 1 == path_indices.len() && matches!(session.hover(), HoverTarget::Parent);
                self.draw_collapsed_ancestor(
                    pixmap,
                    anc_node,
                    next_child_idx,
                    ax,
                    ay,
                    s,
                    &theme,
                    col_t,
                    is_direct_parent_hovered,
                    alpha,
                );
            }
        }

        // 5. Render the active ring (smoothly collapsing inward during commit confirmation!).
        let active = session.active_node();
        let active_collapse = snap.commit_collapse;
        let active_ring_pos = lerp(bloom_pos, 0.24, active_collapse);
        let active_ring_size = lerp(bloom_size, 0.42, active_collapse);
        let active_ring_alpha = alpha * lerp(1.0, 0.62, active_collapse);
        let show_labels = active_collapse < 0.25 && commit.is_none();

        let hovered_child = if commit.is_none() {
            match session.hover() {
                HoverTarget::Child(i) => Some(i),
                _ => None,
            }
        } else {
            None
        };
        let dragged_child = if commit.is_none() {
            session.dragged_child()
        } else {
            None
        };

        // Defer child label pills until after the center badge so labels never clip under it.
        let mut deferred_labels: Vec<(String, f32, f32, f32, f32, f32)> = Vec::new();

        for (idx, child) in active.children.iter().enumerate() {
            if hovered_child == Some(idx) || dragged_child == Some(idx) {
                continue;
            }
            let h_t = if commit.is_some() {
                0.0
            } else {
                snap.child_hover.get(idx).copied().unwrap_or(0.0)
            };
            if let Some(lbl) = self.draw_child_node(
                pixmap,
                child,
                cx,
                cy,
                s,
                &theme,
                h_t,
                active_ring_pos,
                active_ring_size,
                None,
                active_ring_alpha,
                show_labels,
                active_collapse < 0.5,
            ) {
                deferred_labels.push(lbl);
            }
        }

        // Hovered / dragged child on top of active ring (stays directly under cursor!).
        if let Some(idx) = hovered_child
            && let Some(child) = active.children.get(idx)
        {
            let h_t = snap.child_hover.get(idx).copied().unwrap_or(1.0);
            let custom_pos = if dragged_child == Some(idx) {
                let ptr = session.pointer_pos();
                Some((ptr.x as f32 * dpi_scale, ptr.y as f32 * dpi_scale))
            } else {
                None
            };
            if let Some(lbl) = self.draw_child_node(
                pixmap,
                child,
                cx,
                cy,
                s,
                &theme,
                h_t,
                active_ring_pos,
                active_ring_size,
                custom_pos,
                alpha,
                custom_pos.is_none() && show_labels,
                true,
            ) {
                deferred_labels.push(lbl);
            }
        }

        // 6. Active center badge (collapses slightly during commit, displays hovered item name).
        let center_label = if commit.is_some() {
            None
        } else {
            match session.hover() {
                HoverTarget::Child(idx) => active.children.get(idx).map(|c| c.name.as_str()),
                HoverTarget::Parent => Some(if self.language.is_en() {
                    "Back"
                } else {
                    "返回"
                }),
                HoverTarget::Center => None,
            }
        };
        let center_scale = lerp(bloom_size, 0.58, active_collapse);
        self.draw_center_node(
            pixmap,
            active,
            cx,
            cy,
            s,
            &theme,
            snap.center_hover,
            center_scale,
            center_label,
            snap.label_alpha,
            alpha,
            active_collapse > 0.15,
        );

        // 6.5. Draw child label pills above the center badge so mixed CJK/ASCII names never clip.
        let font_px = theme.label_font_size * s;
        for (name, lx, ly, text_w, h_t, lbl_alpha) in deferred_labels {
            draw_rounded_rect(
                pixmap,
                lx - text_w * 0.5,
                ly - font_px * 0.78,
                text_w,
                font_px * 1.56,
                font_px * 0.65,
                Rgba::rgba8(18, 18, 22, lerp(0.72, 0.90, h_t) * lbl_alpha),
            );
            self.text.draw_centered(
                pixmap,
                &name,
                lx,
                ly,
                text_w + 10.0 * s,
                &theme.font_family,
                font_px,
                Rgba::rgb8(242, 242, 246),
                lbl_alpha,
            );
        }

        // 7. Committed leaf badge lingers prominently at the release coordinate!
        if let Some(c) = commit
            && let Some(leaf) = c.leaf.as_ref()
        {
            let lx = c.leaf_pos.x as f32 * dpi_scale;
            let ly = c.leaf_pos.y as f32 * dpi_scale;
            let pop = 1.0 + (1.0 - (commit_t * 2.0).clamp(0.0, 1.0)) * 0.14;
            let leaf_size = theme.child_size_hover * 1.18 * s * pop;
            let radius = leaf_size * 0.5;
            let has_badge = parse_badge_suffix(&leaf.icon).1.is_some();
            if has_badge {
                self.draw_shadow_cached(pixmap, lx, ly + 2.0 * s, radius + 4.0 * s, 0.34 * alpha);
                draw_filled_circle(
                    pixmap,
                    lx,
                    ly,
                    radius,
                    Rgba::rgba8(44, 46, 56, 0.94 * alpha),
                    Some(theme.center_border_color.with_alpha(0.85 * alpha)),
                    2.0 * s,
                );
            }
            if !self.draw_icon_scaled(
                pixmap,
                &leaf.icon,
                lx,
                ly,
                (leaf_size * 0.72).max(12.0),
                theme.text_color,
                alpha,
            ) {
                self.draw_fallback_icon(leaf, pixmap, lx, ly, leaf_size, &theme, alpha);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_collapsed_ancestor(
        &mut self,
        pixmap: &mut Pixmap,
        node: &ResolvedMenuNode,
        active_branch_idx: usize,
        ax: f32,
        ay: f32,
        s: f32,
        theme: &Theme,
        collapse_t: f32,
        hovered_back: bool,
        alpha: f32,
    ) {
        let t = collapse_t.clamp(0.0, 1.0);
        // Collapsed sibling ring tucked cleanly around the ancestor node (exact Fly-Pie look!).
        let ring_r = lerp(theme.child_offset, theme.child_size * 0.56, t) * s;
        let sibling_size = lerp(theme.child_size, theme.child_size * 0.42, t) * s;
        let sibling_alpha = lerp(0.95, 0.52, t) * alpha;

        for (idx, child) in node.children.iter().enumerate() {
            if idx == active_branch_idx {
                continue;
            }
            let off = deg_to_offset(child.angle, ring_r as f64);
            let sx = ax + off.x as f32;
            let sy = ay + off.y as f32;
            if parse_badge_suffix(&child.icon).1.is_some() {
                draw_filled_circle(
                    pixmap,
                    sx,
                    sy,
                    sibling_size * 0.5,
                    theme.child_color.with_alpha(0.88 * sibling_alpha),
                    Some(theme.child_border_color.with_alpha(0.6 * sibling_alpha)),
                    (1.0 * s).max(0.6),
                );
            }
            let _ = self.draw_icon_scaled(
                pixmap,
                &child.icon,
                sx,
                sy,
                (sibling_size * 0.68).max(8.0),
                theme.text_color,
                sibling_alpha,
            );
        }

        // Ancestor node badge itself centered over its collapsed ring.
        let badge_size = lerp(
            theme.center_size * 0.90,
            if hovered_back {
                theme.child_size_hover * 0.95
            } else {
                theme.child_size * 0.86
            },
            t,
        ) * s;
        let br = badge_size * 0.5;
        let fill = if hovered_back {
            theme.child_color_hover
        } else {
            theme.center_color
        };
        if parse_badge_suffix(&node.icon).1.is_some() {
            self.draw_shadow_cached(pixmap, ax, ay + 2.0 * s, br + 3.0 * s, 0.30 * alpha);
            draw_filled_circle(
                pixmap,
                ax,
                ay,
                br,
                fill.with_alpha(0.95 * alpha),
                Some(theme.center_border_color.with_alpha(0.85 * alpha)),
                (if hovered_back { 2.2 } else { 1.6 }) * s,
            );
        }
        let icon_px = (badge_size * 0.72).round().max(10.0) as u32;
        if let Some(icon) = self.icons.get(&node.icon, icon_px, theme.text_color) {
            let ix = ax - icon.pixmap.width() as f32 * 0.5;
            let iy = ay - icon.pixmap.height() as f32 * 0.5;
            let paint = PixmapPaint {
                opacity: alpha,
                quality: FilterQuality::Bilinear,
                ..Default::default()
            };
            pixmap.draw_pixmap(
                0,
                0,
                icon.pixmap.as_ref(),
                &paint,
                Transform::from_translate(ix, iy),
                None,
            );
        } else {
            self.draw_fallback_icon(node, pixmap, ax, ay, badge_size, theme, alpha);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_wedges(
        &self,
        pixmap: &mut Pixmap,
        theme: &Theme,
        cx: f32,
        cy: f32,
        s: f32,
        alpha: f32,
        snap: &AnimSnapshot,
    ) {
        let inner = theme.wedge_inner_radius * s;
        let outer = (theme.wedge_inner_radius + theme.wedge_width) * s;

        if let Some(circle) = make_circle(cx, cy, outer) {
            let inner_t = (inner / outer).clamp(0.0, 0.95);
            let wc = theme.wedge_color.with_alpha(theme.wedge_color.a * alpha);
            let stops = vec![
                GradientStop::new(0.0, to_skia_color(wc.with_alpha(0.0))),
                GradientStop::new(inner_t, to_skia_color(wc)),
                GradientStop::new(1.0, to_skia_color(wc.with_alpha(0.0))),
            ];
            if let Some(grad) = RadialGradient::new(
                tiny_skia::Point::from_xy(cx, cy),
                0.0,
                tiny_skia::Point::from_xy(cx, cy),
                outer,
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let paint = Paint {
                    shader: grad,
                    anti_alias: true,
                    ..Default::default()
                };
                pixmap.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        for sector_opt in [snap.fading_wedge, snap.active_wedge] {
            if let Some((start_deg, end_deg, w_alpha)) = sector_opt
                && w_alpha > 0.01
                && let Some(sector) = make_annular_sector(
                    cx,
                    cy,
                    inner,
                    outer,
                    start_deg as f32,
                    end_deg as f32,
                )
            {
                let hc = theme
                    .wedge_color_hover
                    .with_alpha(theme.wedge_color_hover.a * alpha * w_alpha);
                let stops = vec![
                    GradientStop::new(0.0, to_skia_color(hc.with_alpha(0.0))),
                    GradientStop::new((inner / outer).clamp(0.0, 0.95), to_skia_color(hc)),
                    GradientStop::new(1.0, to_skia_color(hc.with_alpha(0.0))),
                ];
                if let Some(grad) = RadialGradient::new(
                    tiny_skia::Point::from_xy(cx, cy),
                    0.0,
                    tiny_skia::Point::from_xy(cx, cy),
                    outer,
                    stops,
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    let paint = Paint {
                        shader: grad,
                        anti_alias: true,
                        ..Default::default()
                    };
                    pixmap.fill_path(&sector, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_child_node(
        &mut self,
        pixmap: &mut Pixmap,
        node: &ResolvedMenuNode,
        origin_x: f32,
        origin_y: f32,
        s: f32,
        theme: &Theme,
        hover_t: f32,
        bloom_pos: f32,
        bloom_size: f32,
        override_pos: Option<(f32, f32)>,
        alpha: f32,
        show_label: bool,
        show_grandchildren: bool,
    ) -> Option<(String, f32, f32, f32, f32, f32)> {
        let h = hover_t.clamp(0.0, 1.0);
        let (x, y) = if let Some(p) = override_pos {
            p
        } else {
            let offset_r =
                lerp(theme.child_offset, theme.child_offset_hover, h) * s * bloom_pos;
            let off = deg_to_offset(node.angle, offset_r as f64);
            (origin_x + off.x as f32, origin_y + off.y as f32)
        };

        let size = lerp(theme.child_size, theme.child_size_hover, h) * s * bloom_size;
        let radius = size * 0.5;

        // Editor-only placeholder slot: reserve angular space without drawing a fallback badge.
        if node.data == "__halomenu_editor_add__" {
            return None;
        }

        if show_grandchildren && !node.children.is_empty() {
            let dot_size =
                lerp(theme.grandchild_size, theme.grandchild_size_hover, h) * s * bloom_size;
            let dot_offset =
                lerp(theme.grandchild_offset, theme.grandchild_offset_hover, h) * s * bloom_size;
            let dot_color = theme
                .grandchild_color
                .lerp(theme.grandchild_color_hover, h)
                .with_alpha(alpha);
            for gc in node.children.iter().take(12) {
                let d = deg_to_offset(gc.angle, dot_offset as f64);
                draw_filled_circle(
                    pixmap,
                    x + d.x as f32,
                    y + d.y as f32,
                    dot_size * 0.5,
                    dot_color,
                    None,
                    0.0,
                );
            }
        }

        let normal_fill = match theme.child_color_mode {
            ColorMode::Fixed | ColorMode::Parent => theme.child_color,
            ColorMode::Auto => {
                let avg = self.icons.average_color(&node.icon);
                auto_color(avg, theme.child_auto_luminance, theme.child_auto_saturation, 0.94)
            }
        };
        let hover_fill = match theme.child_color_mode_hover {
            ColorMode::Fixed | ColorMode::Parent => theme.child_color_hover,
            ColorMode::Auto => {
                let avg = self.icons.average_color(&node.icon);
                auto_color(
                    avg,
                    theme.child_auto_luminance_hover,
                    theme.child_auto_saturation_hover,
                    0.96,
                )
            }
        };
        let fill = normal_fill
            .lerp(hover_fill, h)
            .with_alpha(lerp(normal_fill.a, hover_fill.a, h) * alpha);

        if parse_badge_suffix(&node.icon).1.is_some() {
            self.draw_shadow_cached(pixmap, x, y + 2.0 * s, radius + 3.0 * s, 0.30 * alpha);
            draw_filled_circle(
                pixmap,
                x,
                y,
                radius,
                fill,
                Some(theme.child_border_color.with_alpha(theme.child_border_color.a * alpha)),
                lerp(1.4, 2.2, h) * s,
            );
        }

        let icon_scale = lerp(theme.child_icon_scale, theme.child_icon_scale_hover, h);
        if !self.draw_icon_scaled(
            pixmap,
            &node.icon,
            x,
            y,
            (size * icon_scale).max(10.0),
            theme.text_color,
            alpha,
        ) {
            self.draw_fallback_icon(node, pixmap, x, y, size, theme, alpha);
        }

        if show_label && node.show_label && !node.name.is_empty() {
            // Place labels above upper-half icons so they never collide with the center badge.
            let label_y = if y < origin_y - 8.0 * s {
                y - radius - 11.0 * s
            } else {
                y + radius + 11.0 * s
            };
            let font_px = theme.label_font_size * s;
            let text_w = estimate_label_width(&node.name, font_px, s);
            Some((node.name.clone(), x, label_y, text_w, h, alpha))
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_center_node(
        &mut self,
        pixmap: &mut Pixmap,
        active: &ResolvedMenuNode,
        cx: f32,
        cy: f32,
        s: f32,
        theme: &Theme,
        center_hover_t: f32,
        bloom_size: f32,
        label_override: Option<&str>,
        label_alpha: f32,
        alpha: f32,
        force_icon: bool,
    ) {
        let ch = center_hover_t.clamp(0.0, 1.0);
        let size = lerp(theme.center_size, theme.center_size_hover, ch) * s * bloom_size;
        let radius = size * 0.5;
        let fill = if label_override.is_some() && !force_icon {
            theme
                .center_color
                .lerp(Rgba::rgba8(32, 34, 42, 0.96), label_alpha * 0.65)
        } else {
            theme.center_color.lerp(theme.center_color_hover, ch)
        };

        if parse_badge_suffix(&active.icon).1.is_some() {
            self.draw_shadow_cached(pixmap, cx, cy + 3.0 * s, radius + 5.0 * s, 0.34 * alpha);
            draw_filled_circle(
                pixmap,
                cx,
                cy,
                radius,
                fill.with_alpha(fill.a * alpha),
                Some(theme.center_border_color.with_alpha(theme.center_border_color.a * alpha)),
                2.0 * s,
            );
        }

        let icon_opacity = if label_override.is_some() && !force_icon {
            (theme.center_icon_opacity * (1.0 - label_alpha * 0.78)).max(0.14) * alpha
        } else {
            lerp(theme.center_icon_opacity, theme.center_icon_opacity_hover, ch).max(if force_icon {
                0.92
            } else {
                0.25
            }) * alpha
        };
        if !self.draw_icon_scaled(
            pixmap,
            &active.icon,
            cx,
            cy,
            (size * theme.center_icon_scale_hover).max(12.0),
            theme.text_color,
            icon_opacity,
        ) && label_override.is_none()
        {
            self.text.draw_centered(
                pixmap,
                &active.name,
                cx,
                cy,
                size * 0.84,
                &theme.font_family,
                theme.font_size * s,
                theme.text_color,
                alpha,
            );
        }

        if let Some(label) = label_override {
            draw_filled_circle(
                pixmap,
                cx,
                cy,
                radius * 0.86,
                Rgba::rgba8(22, 24, 30, 0.58 * label_alpha.clamp(0.0, 1.0) * alpha),
                None,
                0.0,
            );
            self.text.draw_centered(
                pixmap,
                label,
                cx,
                cy,
                size * 0.86,
                &theme.font_family,
                theme.font_size * s,
                theme.text_color,
                alpha * label_alpha.clamp(0.0, 1.0),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_fallback_icon(
        &mut self,
        node: &ResolvedMenuNode,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        size: f32,
        theme: &Theme,
        alpha: f32,
    ) {
        let (base_icon, badge_col) = crate::icons::parse_badge_suffix(&node.icon);
        let radius = size * 0.40;
        let bg = badge_col.unwrap_or_else(|| fallback_monogram_color(&node.name));
        self.draw_shadow_cached(pixmap, x, y + 1.5, radius + 2.5, 0.26 * alpha);
        draw_filled_circle(
            pixmap,
            x,
            y,
            radius,
            bg.with_alpha(0.96 * alpha),
            Some(Rgba::rgba8(255, 255, 255, 0.18 * alpha)),
            (size * 0.03).max(1.0),
        );
        let is_short_symbol = !base_icon.is_empty()
            && base_icon.chars().count() <= 2
            && base_icon.chars().any(|c| !c.is_ascii_alphanumeric());
        let fallback_glyph = if is_short_symbol {
            base_icon.to_string()
        } else {
            node.name
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "●".to_string())
        };
        self.text.draw_centered(
            pixmap,
            &fallback_glyph,
            x,
            y,
            size * 0.68,
            &theme.font_family,
            (size * 0.38).max(11.0),
            Rgba::rgb8(248, 249, 252),
            alpha,
        );
    }
}

/// Generates a deterministic, soft high-contrast badge color from a node name
/// so any app or window lacking an icon remains legible on light and dark backdrops.
fn fallback_monogram_color(name: &str) -> Rgba {
    let mut hash: u32 = 2166136261;
    for b in name.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let hue = (hash % 360) as f32;
    Rgba::from_hsl(hue, 0.42, 0.42, 0.96)
}

/// Snaps requested icon size into canonical cache buckets so bloom/hover/collapse
/// animations achieve near-100% cache hit rate instead of re-rasterizing SVGs every frame.
fn icon_bucket_px(target: f32) -> u32 {
    const BUCKETS: &[u32] = &[24, 32, 48, 64, 96, 128, 192, 256];
    let need = target.ceil() as u32;
    for &b in BUCKETS {
        if b >= need {
            return b;
        }
    }
    256
}

fn build_shadow_sprite(size: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size, size)?;
    let r = size as f32 * 0.5;
    draw_shadow_circle(&mut pm, r, r, r, 1.0);
    Some(pm)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Estimates pill background width accurately for mixed ASCII and CJK labels.
fn estimate_label_width(name: &str, font_px: f32, s: f32) -> f32 {
    let visual_units: f32 = name
        .chars()
        .take(18)
        .map(|c| {
            if c.is_ascii() {
                if c.is_whitespace() { 0.35 } else { 0.60 }
            } else {
                1.05
            }
        })
        .sum();
    (visual_units * font_px + 14.0 * s).max(28.0 * s)
}

fn to_skia_color(c: Rgba) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(
        c.r.clamp(0.0, 1.0),
        c.g.clamp(0.0, 1.0),
        c.b.clamp(0.0, 1.0),
        c.a.clamp(0.0, 1.0),
    )
    .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

fn make_circle(cx: f32, cy: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r.max(0.5));
    pb.finish()
}

fn make_annular_sector(
    cx: f32,
    cy: f32,
    inner_r: f32,
    outer_r: f32,
    start_deg_cw: f32,
    end_deg_cw: f32,
) -> Option<tiny_skia::Path> {
    let sweep = (end_deg_cw - start_deg_cw).max(0.0);
    if sweep >= 359.5 {
        return make_circle(cx, cy, outer_r);
    }
    let steps = ((sweep / 4.0).ceil() as usize).max(6);
    let mut pb = PathBuilder::new();

    for i in 0..=steps {
        let deg = start_deg_cw + sweep * (i as f32 / steps as f32);
        let rad = deg * PI / 180.0;
        let x = cx + rad.sin() * outer_r;
        let y = cy - rad.cos() * outer_r;
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    for i in (0..=steps).rev() {
        let deg = start_deg_cw + sweep * (i as f32 / steps as f32);
        let rad = deg * PI / 180.0;
        let x = cx + rad.sin() * inner_r;
        let y = cy - rad.cos() * inner_r;
        pb.line_to(x, y);
    }
    pb.close();
    pb.finish()
}

fn draw_shadow_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, outer_r: f32, opacity: f32) {
    if opacity <= 0.01 {
        return;
    }
    if let Some(path) = make_circle(cx, cy, outer_r)
        && let Some(grad) = RadialGradient::new(
            tiny_skia::Point::from_xy(cx, cy),
            0.0,
            tiny_skia::Point::from_xy(cx, cy),
            outer_r,
            vec![
                GradientStop::new(0.0, tiny_skia::Color::from_rgba(0.0, 0.0, 0.0, opacity).unwrap()),
                GradientStop::new(
                    0.75,
                    tiny_skia::Color::from_rgba(0.0, 0.0, 0.0, opacity * 0.45).unwrap(),
                ),
                GradientStop::new(1.0, tiny_skia::Color::TRANSPARENT),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )
    {
        let paint = Paint {
            shader: grad,
            anti_alias: true,
            ..Default::default()
        };
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_filled_circle(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    r: f32,
    fill: Rgba,
    border: Option<Rgba>,
    border_width: f32,
) {
    let Some(path) = make_circle(cx, cy, r) else {
        return;
    };
    let mut paint = Paint::default();
    let [fr, fg, fb, fa] = fill.to_u8_array();
    paint.set_color_rgba8(fr, fg, fb, fa);
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);

    if let Some(bc) = border
        && border_width > 0.2
    {
        let mut bp = Paint::default();
        let [br, bg, bb, ba] = bc.to_u8_array();
        bp.set_color_rgba8(br, bg, bb, ba);
        bp.anti_alias = true;
        let stroke = Stroke {
            width: border_width,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &bp, &stroke, Transform::identity(), None);
    }
}

fn draw_line(
    pixmap: &mut Pixmap,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: f32,
    color: Rgba,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    let [r, g, b, a] = color.to_u8_array();
    paint.set_color_rgba8(r, g, b, a);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: width.max(1.0),
        line_cap: LineCap::Round,
        ..Default::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn draw_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Rgba,
) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        let [cr, cg, cb, ca] = color.to_u8_array();
        paint.set_color_rgba8(cr, cg, cb, ca);
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use halomenu_core::default_config;

    #[test]
    fn estimate_label_width_treats_ascii_narrower_than_cjk() {
        let w_ascii = estimate_label_width("HaloMenu", 12.0, 1.0);
        let w_cjk = estimate_label_width("系统操作控制中心", 12.0, 1.0);
        assert!(w_ascii < w_cjk);
        let w_mixed = estimate_label_width("HaloMenu 设置", 12.0, 1.0);
        assert!(w_mixed > w_ascii && w_mixed < 140.0);
    }

    #[test]
    fn renders_default_menu_to_pixmap() {
        let cfg = default_config();
        let root = halomenu_core::menus::resolve_menu(&cfg.menus[0]);
        let session = MenuSession::new(
            root,
            Point::new(400.0, 300.0),
            (800.0, 600.0),
            cfg.theme,
            cfg.gesture,
            cfg.behavior,
            false,
            Instant::now(),
        );
        let mut renderer = HaloRenderer::new();
        let mut pixmap = Pixmap::new(800, 600).unwrap();
        renderer.render_session_at(&mut pixmap, &session, 1.0, 1.0, Instant::now(), false);
        let painted = pixmap.data().as_chunks::<4>().0.iter().filter(|p| p[3] > 20).count();
        assert!(painted > 10_000, "expected radial menu pixels, got {painted}");
    }

    #[test]
    fn animator_interpolates_open_bloom_and_hover() {
        let cfg = default_config();
        let root = halomenu_core::menus::resolve_menu(&cfg.menus[0]);
        let t0 = Instant::now();
        let mut session = MenuSession::new(
            root,
            Point::new(400.0, 300.0),
            (800.0, 600.0),
            cfg.theme,
            cfg.gesture,
            cfg.behavior,
            false,
            t0,
        );
        let mut anim = MenuAnimator::new();
        let s0 = anim.sample(&session, t0, 1.0, 0.0);
        assert!(s0.bloom < 0.05);
        assert!(anim.is_animating(t0 + std::time::Duration::from_millis(50)));

        let s_mid = anim.sample(&session, t0 + std::time::Duration::from_millis(120), 1.0, 0.0);
        assert!(s_mid.bloom > s0.bloom && s_mid.open_alpha > 0.4);

        let _ = session.handle_event(halomenu_core::InputEvent::PointerMove {
            pos: Point::new(400.0, 180.0),
            mods: Default::default(),
            now: t0 + std::time::Duration::from_millis(260),
        });
        let _ = anim.sample(&session, t0 + std::time::Duration::from_millis(300), 1.0, 0.0);
        let s_h1 = anim.sample(&session, t0 + std::time::Duration::from_millis(350), 1.0, 0.0);
        assert!(s_h1.child_hover[0] > 0.0 && s_h1.child_hover[0] < 1.0);
        let s_h2 = anim.sample(&session, t0 + std::time::Duration::from_millis(600), 1.0, 0.0);
        assert!((s_h2.child_hover[0] - 1.0).abs() < 0.01);
        assert!(!anim.is_animating(t0 + std::time::Duration::from_millis(600)));
    }
}
