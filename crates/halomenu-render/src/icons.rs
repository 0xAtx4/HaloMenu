use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use halomenu_core::Rgba;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

/// Decoded icon entry with precomputed average dominant color.
#[derive(Clone)]
pub struct CachedIcon {
    pub pixmap: Pixmap,
    pub average_color: Rgba,
}

/// Resolves, rasterizes, and caches icons (freedesktop theme names, SVG/PNG
/// file paths, `data:image/...;base64,...`, Fly-Pie `-#rrggbb` colored badges).
pub struct IconCache {
    cache: HashMap<(String, u32), Option<CachedIcon>>,
    path_index: HashMap<String, PathBuf>,
    lower_index: HashMap<String, PathBuf>,
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IconCache {
    pub fn new() -> Self {
        let icon_dirs = collect_icon_dirs();
        let path_index = build_quick_icon_index(&icon_dirs);
        let mut lower_index = HashMap::with_capacity(path_index.len());
        for (k, v) in &path_index {
            lower_index
                .entry(k.to_ascii_lowercase())
                .or_insert_with(|| v.clone());
        }
        Self {
            cache: HashMap::new(),
            path_index,
            lower_index,
        }
    }

    pub fn average_color(&mut self, name: &str) -> Rgba {
        if let Some(badge) = parse_badge_suffix(name).1 {
            return badge;
        }
        if let Some(icon) = self.get(name, 24, Rgba::rgb8(230, 230, 230)) {
            return icon.average_color;
        }
        Rgba::rgb8(100, 140, 200)
    }

    pub fn get(&mut self, raw_name: &str, size_px: u32, tint: Rgba) -> Option<CachedIcon> {
        let size = size_px.clamp(8, 256);
        let key = (raw_name.to_string(), size);
        if let Some(entry) = self.cache.get(&key) {
            return entry.clone();
        }
        let loaded = self.load_uncached(raw_name, size, tint);
        self.cache.insert(key, loaded.clone());
        loaded
    }

    fn load_uncached(&self, raw_name: &str, size: u32, tint: Rgba) -> Option<CachedIcon> {
        let (base_name, badge_color) = parse_badge_suffix(raw_name);
        if base_name.is_empty() {
            return None;
        }
        let content_scale = if badge_color.is_some() { 0.64 } else { 1.0 };

        // Handle data URI base64 images.
        let inner = if let Some(b64_part) = base_name.strip_prefix("data:image/") {
            let (mime_rest, payload) = b64_part.split_once(',')?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(payload.trim())
                .ok()?;
            let is_svg = mime_rest.contains("svg");
            if is_svg {
                rasterize_svg_scaled(&bytes, size, content_scale, None)?
            } else {
                decode_raster_bytes(&bytes, size, content_scale)?
            }
        } else if let Some(embedded) = lookup_embedded_svg(base_name) {
            let icon_tint = if badge_color.is_some() {
                Some(Rgba::rgb8(245, 245, 248))
            } else {
                Some(tint)
            };
            rasterize_svg_scaled(embedded, size, content_scale, icon_tint)?
        } else if Path::new(base_name).is_file() {
            let bytes = std::fs::read(base_name).ok()?;
            if base_name.ends_with(".svg") || base_name.ends_with(".svgz") {
                let symbolic_tint = base_name.contains("-symbolic").then_some(tint);
                rasterize_svg_scaled(&bytes, size, content_scale, symbolic_tint)?
            } else {
                decode_raster_bytes(&bytes, size, content_scale)?
            }
        } else {
            let path = self.lookup_theme_icon(base_name)?;
            let bytes = std::fs::read(&path).ok()?;
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext.eq_ignore_ascii_case("svg") {
                let is_symbolic = base_name.contains("-symbolic")
                    || path.to_string_lossy().contains("-symbolic");
                let icon_tint = if is_symbolic {
                    Some(if badge_color.is_some() {
                        Rgba::rgb8(242, 242, 245)
                    } else {
                        tint
                    })
                } else {
                    None
                };
                rasterize_svg_scaled(&bytes, size, content_scale, icon_tint)?
            } else {
                decode_raster_bytes(&bytes, size, content_scale)?
            }
        };

        let result = if let Some(bg) = badge_color {
            compose_badge_circle(&inner, bg, size)?
        } else {
            inner
        };

        let average_color = badge_color.unwrap_or_else(|| compute_average_color(&result));
        Some(CachedIcon {
            pixmap: result,
            average_color,
        })
    }

    pub fn available_icon_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.path_index.keys().cloned().collect();
        names.sort();
        names
    }

    fn lookup_theme_icon(&self, name: &str) -> Option<PathBuf> {
        let try_key = |k: &str| {
            self.path_index
                .get(k)
                .or_else(|| self.lower_index.get(&k.to_ascii_lowercase()))
                .cloned()
        };
        if let Some(p) = try_key(name) {
            return Some(p);
        }
        if let Some(stripped) = name.strip_suffix("-symbolic")
            && let Some(p) = try_key(stripped)
        {
            return Some(p);
        }
        // Try appending -symbolic if base name exists as symbolic icon.
        try_key(&format!("{name}-symbolic"))
    }
}

/// Splits Fly-Pie style `icon-name-#rrggbb` or `icon-name-#rgb` suffix.
pub fn parse_badge_suffix(name: &str) -> (&str, Option<Rgba>) {
    if let Some((prefix, hex)) = name.rsplit_once("-#") {
        let candidate = format!("#{hex}");
        if let Some(col) = Rgba::parse_css(&candidate) {
            return (prefix, Some(col));
        }
    }
    (name, None)
}

fn compose_badge_circle(inner: &Pixmap, bg: Rgba, size: u32) -> Option<Pixmap> {
    let mut out = Pixmap::new(size, size)?;
    let s = size as f32;
    let cx = s * 0.5;
    let cy = s * 0.5;
    let r = s * 0.46;

    // Draw background circle.
    let path = {
        let mut pb = tiny_skia::PathBuilder::new();
        pb.push_circle(cx, cy, r);
        pb.finish()?
    };
    let mut paint = tiny_skia::Paint::default();
    let [cr, cg, cb, ca] = bg.to_u8_array();
    paint.set_color_rgba8(cr, cg, cb, ca);
    paint.anti_alias = true;
    out.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);

    // Subtle glossy rim.
    let mut stroke_paint = tiny_skia::Paint::default();
    stroke_paint.set_color_rgba8(255, 255, 255, 45);
    stroke_paint.anti_alias = true;
    let stroke = tiny_skia::Stroke {
        width: (s * 0.03).max(1.0),
        ..Default::default()
    };
    out.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);

    // Draw inner icon already rasterized at final target scale (zero nearest-neighbor downscale).
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    out.draw_pixmap(0, 0, inner.as_ref(), &paint, Transform::identity(), None);
    Some(out)
}

include!(concat!(env!("OUT_DIR"), "/tabler_icons.rs"));

fn lookup_embedded_svg(name: &str) -> Option<&'static [u8]> {
    if let Some(svg) = lookup_tabler_svg(name) {
        return Some(svg);
    }
    // Compatibility fallback for older configs using `ph-*` or `flypie-*` icon identifiers.
    let key = name.strip_suffix("-fill").unwrap_or(name);
    let alias = match key {
        "ph-app-window" | "flypie-menu-running-apps-symbolic" => "tb-app-window",
        "ph-archive" => "tb-archive",
        "ph-arrow-fat-down" => "tb-arrow-big-down",
        "ph-arrow-fat-left" | "flypie-go-left-symbolic" => "tb-arrow-big-left",
        "ph-arrow-fat-right" | "flypie-go-right-symbolic" => "tb-arrow-big-right",
        "ph-arrow-fat-up" => "tb-arrow-big-up",
        "ph-arrows-clockwise" | "flypie-menu-system-logout-symbolic" => "tb-refresh",
        "ph-arrows-out-cardinal" => "tb-arrows-move",
        "ph-battery-high" => "tb-battery-4",
        "ph-bell" => "tb-bell",
        "ph-bluetooth" => "tb-bluetooth",
        "ph-bookmark-simple" => "tb-bookmark",
        "ph-browsers" => "tb-browser",
        "ph-bug" => "tb-bug",
        "ph-calculator" => "tb-calculator",
        "ph-calendar" => "tb-calendar",
        "ph-camera" => "tb-camera",
        "ph-caret-left" => "tb-caret-left",
        "ph-caret-right" => "tb-caret-right",
        "ph-chat-circle-dots" => "tb-message-circle",
        "ph-circles-four" => "tb-category",
        "ph-clipboard-text" => "tb-clipboard-text",
        "ph-clock" => "tb-clock",
        "ph-code" => "tb-code",
        "ph-command" => "tb-command",
        "ph-compass" => "tb-compass",
        "ph-copy" => "tb-copy",
        "ph-corners-out" | "flypie-window-maximize-symbolic" => "tb-arrows-maximize",
        "ph-cpu" => "tb-cpu",
        "ph-cursor-click" => "tb-pointer",
        "ph-database" => "tb-database",
        "ph-dots-three-circle" => "tb-dots-circle-horizontal",
        "ph-download-simple" => "tb-download",
        "ph-envelope" => "tb-mail",
        "ph-file" => "tb-file",
        "ph-file-text" => "tb-file-text",
        "ph-fire" => "tb-flame",
        "ph-folder" => "tb-folder",
        "ph-folder-open" => "tb-folder-open",
        "ph-game-controller" => "tb-device-gamepad-2",
        "ph-gear-six" | "flypie-menu-system-symbolic" => "tb-settings",
        "ph-git-branch" => "tb-git-branch",
        "ph-globe" => "tb-globe",
        "ph-grid-four" => "tb-layout-grid",
        "ph-hammer" => "tb-hammer",
        "ph-hard-drive" => "tb-server",
        "ph-heart" => "tb-heart",
        "ph-house" | "flypie-home-symbolic" => "tb-home",
        "ph-image" => "tb-photo",
        "ph-keyboard" => "tb-keyboard",
        "ph-lightning" => "tb-bolt",
        "ph-list" => "tb-list",
        "ph-lock" | "flypie-menu-system-lock-symbolic" => "tb-lock",
        "ph-magnifying-glass" => "tb-search",
        "ph-microphone" => "tb-microphone",
        "ph-minus" => "tb-minus",
        "ph-monitor" => "tb-device-desktop",
        "ph-moon" | "flypie-menu-system-suspend-symbolic" => "tb-moon",
        "ph-music-note" => "tb-music",
        "ph-note-pencil" => "tb-edit",
        "ph-pause" => "tb-player-pause",
        "ph-play" => "tb-player-play",
        "ph-plus" => "tb-plus",
        "ph-power" | "flypie-menu-system-poweroff-symbolic" => "tb-power",
        "ph-push-pin" => "tb-pin",
        "ph-rocket-launch" => "tb-rocket",
        "ph-shield-check" => "tb-shield-check",
        "ph-sign-out" => "tb-logout",
        "ph-skip-back" => "tb-player-skip-back",
        "ph-skip-forward" => "tb-player-skip-forward",
        "ph-sliders-horizontal" | "flypie-menu-system-settings-symbolic" => {
            "tb-adjustments-horizontal"
        }
        "ph-sparkle" => "tb-sparkles",
        "ph-speaker-high" => "tb-volume-4",
        "ph-speaker-slash" => "tb-volume-off",
        "ph-squares-four" | "flypie-symbolic" => "tb-apps",
        "ph-star" | "flypie-menu-favorites-symbolic" => "tb-star",
        "ph-sun" => "tb-sun",
        "ph-terminal" | "ph-terminal-window" | "flypie-terminal-symbolic" => "tb-terminal-2",
        "ph-trash" => "tb-trash",
        "ph-upload-simple" => "tb-upload",
        "ph-wifi-high" => "tb-wifi",
        "ph-wrench" => "tb-tool",
        "ph-x" | "flypie-window-close-symbolic" => "tb-x",
        _ => return None,
    };
    lookup_tabler_svg(alias)
}

fn rasterize_svg_scaled(
    data: &[u8],
    size: u32,
    content_scale: f32,
    symbolic_tint: Option<Rgba>,
) -> Option<Pixmap> {
    let opt = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_data(data, &opt, &resolvers).ok()?;
    let mut pixmap = Pixmap::new(size, size)?;
    let svg_size = tree.size();
    let fit = (size as f32 / svg_size.width().max(1.0))
        .min(size as f32 / svg_size.height().max(1.0));
    let scale = fit * content_scale;
    let tx = (size as f32 - svg_size.width() * scale) * 0.5;
    let ty = (size as f32 - svg_size.height() * scale) * 0.5;
    let xf = Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, xf, &mut pixmap.as_mut());

    if let Some(tint) = symbolic_tint {
        tint_pixmap(&mut pixmap, tint);
    }
    Some(pixmap)
}

/// Built-in Tabler Icons v3.61.0 (MIT) monochrome outline icons for editor UI controls.
/// Kept separate from the 84-icon radial picker catalog so the single-page grid stays intact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiIcon {
    /// `restore.svg` without center dot (round-cap counter-clockwise `↺`).
    Reset,
    /// `arrow-back-up.svg` (Undo).
    Undo,
    /// `arrow-forward-up.svg` (Redo).
    Redo,
}

const TABLER_RESET_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.06 13a9 9 0 1 0 .49 -4.087"/><path d="M3 4.001v5h5"/></svg>"##;
const TABLER_UNDO_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 14l-4 -4l4 -4"/><path d="M5 10h11a4 4 0 1 1 0 8h-1"/></svg>"##;
const TABLER_REDO_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 14l4 -4l-4 -4"/><path d="M19 10h-11a4 4 0 1 0 0 8h1"/></svg>"##;

/// Rasterizes a pure-white Tabler UI icon into straight RGBA8 bytes for smooth egui tinting.
pub fn render_ui_icon_rgba(icon: UiIcon, size: u32) -> Option<Vec<u8>> {
    let svg = match icon {
        UiIcon::Reset => TABLER_RESET_SVG,
        UiIcon::Undo => TABLER_UNDO_SVG,
        UiIcon::Redo => TABLER_REDO_SVG,
    };
    let pixmap = rasterize_svg_scaled(svg, size.max(16), 0.92, None)?;
    let mut straight = vec![0u8; (pixmap.width() * pixmap.height() * 4) as usize];
    for (dst, src) in straight
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(pixmap.data().as_chunks::<4>().0.iter())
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

fn tint_pixmap(pixmap: &mut Pixmap, tint: Rgba) {
    let [tr, tg, tb, _] = tint.to_u8_array();
    for px in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 {
            let af = a as f32 / 255.0;
            px[0] = (tr as f32 * af).round() as u8;
            px[1] = (tg as f32 * af).round() as u8;
            px[2] = (tb as f32 * af).round() as u8;
        }
    }
}

fn decode_raster_bytes(data: &[u8], size: u32, content_scale: f32) -> Option<Pixmap> {
    let img = image::load_from_memory(data).ok()?;
    let target = (size as f32 * content_scale).round().max(8.0) as u32;
    let resized = img.resize(target, target, image::imageops::FilterType::Lanczos3);
    let rgba = resized.to_rgba8();
    let mut pixmap = Pixmap::new(size, size)?;
    let ox = (size.saturating_sub(rgba.width())) / 2;
    let oy = (size.saturating_sub(rgba.height())) / 2;
    let out = pixmap.data_mut();
    for (x, y, p) in rgba.enumerate_pixels() {
        let dx = ox + x;
        let dy = oy + y;
        if dx < size && dy < size {
            let idx = ((dy * size + dx) * 4) as usize;
            let a = p[3] as f32 / 255.0;
            // Convert straight RGBA to premultiplied RGBA8.
            out[idx] = (p[0] as f32 * a).round() as u8;
            out[idx + 1] = (p[1] as f32 * a).round() as u8;
            out[idx + 2] = (p[2] as f32 * a).round() as u8;
            out[idx + 3] = p[3];
        }
    }
    Some(pixmap)
}

fn compute_average_color(pixmap: &Pixmap) -> Rgba {
    let mut r_total = 0.0f32;
    let mut g_total = 0.0f32;
    let mut b_total = 0.0f32;
    let mut total = 0.0f32;

    for px in pixmap.data().as_chunks::<4>().0 {
        let a = px[3] as f32 / 255.0;
        if a < 0.05 {
            continue;
        }
        let r = (px[0] as f32 / 255.0) / a;
        let g = (px[1] as f32 / 255.0) / a;
        let b = (px[2] as f32 / 255.0) / a;
        let sat = r.max(g).max(b) - r.min(g).min(b);
        let weight = 0.1 + 0.9 * a * sat;
        r_total += r * weight;
        g_total += g * weight;
        b_total += b * weight;
        total += weight;
    }

    if total <= 1e-4 {
        Rgba::rgb8(110, 140, 190)
    } else {
        Rgba::new(r_total / total, g_total / total, b_total / total, 1.0)
    }
}

fn collect_icon_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "linux")]
    {
        let roots = [
            PathBuf::from("/usr/share/icons/Adwaita/symbolic"),
            PathBuf::from("/usr/share/icons/AdwaitaLegacy/48x48"),
            PathBuf::from("/usr/share/icons/Adwaita/scalable"),
            PathBuf::from("/usr/share/icons/breeze-dark/apps/48"),
            PathBuf::from("/usr/share/icons/breeze/apps/48"),
            PathBuf::from("/usr/share/icons/breeze-dark/devices/64"),
            PathBuf::from("/usr/share/icons/breeze/devices/64"),
            PathBuf::from("/usr/share/icons/breeze/preferences/32"),
            PathBuf::from("/usr/share/icons/hicolor/scalable/apps"),
            PathBuf::from("/usr/share/icons/hicolor/scalable/devices"),
            PathBuf::from("/usr/share/icons/hicolor/256x256/apps"),
            PathBuf::from("/usr/share/icons/hicolor/512x512/apps"),
            PathBuf::from("/usr/share/icons/hicolor/128x128/apps"),
            PathBuf::from("/usr/share/icons/hicolor/1024x1024/apps"),
            PathBuf::from("/usr/share/icons/hicolor/96x96/apps"),
            PathBuf::from("/usr/share/icons/hicolor/64x64/apps"),
            PathBuf::from("/usr/share/icons/hicolor/48x48/apps"),
            PathBuf::from("/usr/share/icons/hicolor/32x32/apps"),
            PathBuf::from("/usr/share/icons/hicolor/256x256/devices"),
            PathBuf::from("/usr/share/icons/hicolor/128x128/devices"),
            PathBuf::from("/usr/share/icons/hicolor/64x64/devices"),
            PathBuf::from("/usr/share/icons/hicolor/48x48/devices"),
            PathBuf::from("/usr/share/icons/hicolor/32x32/devices"),
            PathBuf::from("/usr/share/pixmaps"),
            PathBuf::from("/var/lib/flatpak/exports/share/icons"),
            PathBuf::from("/var/lib/snapd/desktop/icons"),
        ];
        for r in roots {
            if r.is_dir() && !dirs.contains(&r) {
                dirs.push(r);
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            for rel in [
                ".local/share/icons",
                ".local/share/flatpak/exports/share/icons",
            ] {
                let local = h.join(rel);
                if local.is_dir() && !dirs.contains(&local) {
                    dirs.push(local);
                }
            }
        }
        if let Some(extra) = std::env::var_os("XDG_DATA_DIRS") {
            for raw in std::env::split_paths(&extra) {
                let icon_dir = raw.join("icons");
                if icon_dir.is_dir() && !dirs.contains(&icon_dir) {
                    dirs.push(icon_dir);
                }
            }
        }
    }
    dirs
}

fn build_quick_icon_index(dirs: &[PathBuf]) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for dir in dirs {
        walk_icon_dir(dir, 0, &mut map);
    }
    map
}

fn walk_icon_dir(dir: &Path, depth: usize, map: &mut HashMap<String, PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_icon_dir(&path, depth + 1, map);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && matches!(ext, "svg" | "png")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            map.entry(stem.to_string()).or_insert(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_badge_suffix_variants() {
        let (name, col) = parse_badge_suffix("utilities-terminal-symbolic-#3a7");
        assert_eq!(name, "utilities-terminal-symbolic");
        assert!(col.is_some());

        let (plain, no_col) = parse_badge_suffix("firefox");
        assert_eq!(plain, "firefox");
        assert!(no_col.is_none());
    }

    #[test]
    fn tabler_filled_outline_and_legacy_aliases_render() {
        let mut cache = IconCache::new();
        let tint = Rgba::rgb8(245, 245, 248);
        for name in [
            "tb-star-#da3",
            "tb-power-#a33",
            "ph-squares-four-#6b7aff",
            "flypie-window-close-symbolic",
        ] {
            let icon = cache.get(name, 48, tint).expect(name);
            assert!(
                icon.pixmap.data().as_chunks::<4>().0.iter().any(|p| p[3] > 0),
                "{name} rendered empty pixmap"
            );
        }
        assert_eq!(EMBEDDED_ICON_NAMES.len(), 84);
    }
}
