//! Visual menu and theme editor for HaloMenu built with `eframe`/`egui`.

mod style;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use halomenu_core::{
    AppConfig, ColorMode, DesktopApp, EasingMode, InputEvent, IpcCommand, ItemType, Language,
    MenuItemConfig, MouseButton, Point, Rgba, detect_icon_for_command, list_installed_apps,
    load_config, menus, preset_by_name, presets, save_config,
};
use halomenu_platform::send_daemon_command;
use halomenu_render::{
    EMBEDDED_ICON_NAMES, HaloRenderer, find_cjk_font_bytes, parse_badge_suffix,
};

use crate::style::{PreviewBackdrop, paint_polar_guides, paint_preview_backdrop, sync_egui_theme};

const ADD_SLOT_MARKER: &str = "__halomenu_editor_add__";

const FLYPIE_BADGE_COLORS: &[(&str, &str, &str)] = &[
    ("靛蓝", "Indigo", "#6b7aff"),
    ("琥珀橙", "Amber", "#d46a3e"),
    ("金黄", "Gold", "#da3"),
    ("草绿", "Green", "#6b5"),
    ("紫罗兰", "Violet", "#65a"),
    ("青蓝", "Cyan", "#3ab"),
    ("绯红", "Crimson", "#a33"),
    ("玫瑰", "Rose", "#b68"),
];

#[inline]
fn tr(lang: Language, zh: &'static str, en: &'static str) -> &'static str {
    if lang.is_en() { en } else { zh }
}

fn preset_display_name(lang: Language, name: &str) -> &str {
    match halomenu_core::theme::canonical_preset_name(name) {
        "Dark" => tr(lang, "深色", "Dark"),
        "Custom" => tr(lang, "自定义", "Custom"),
        other => other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconPickerTab {
    BuiltIn,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Item,
    Theme,
    Behavior,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathDialogMode {
    Import,
    Export,
}

const MAX_UNDO_STEPS: usize = 50;
const SLIDER_NUM_IDS: &[&str] = &[
    "rst_global_scale",
    "rst_wedge_inner_radius",
    "rst_wedge_width",
    "rst_child_size",
    "rst_child_offset",
    "rst_trace_thickness",
    "rst_font_size",
    "rst_label_font_size",
    "rst_easing_duration_ms",
    "rst_min_stroke_length",
    "rst_selection_timeout_ms",
];

pub fn run_editor() -> Result<(), eframe::Error> {
    let config = load_config().unwrap_or_else(|_| halomenu_core::default_config());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("HaloMenu Editor")
            .with_inner_size([1160.0, 720.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "halomenu-editor",
        options,
        Box::new(move |cc| {
            setup_cjk_fonts(&cc.egui_ctx);
            sync_egui_theme(&cc.egui_ctx, PreviewBackdrop::LightDesktop);
            Ok(Box::new(EditorApp::new(config)))
        }),
    )
}

/// Launches a compact Qt6 / Breeze-styled confirmation modal (pure Rust / egui).
pub fn run_confirm_dialog(label: String, command: String) -> Result<(), eframe::Error> {
    let language = load_config().map(|c| c.language).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("HaloMenu Confirm")
            .with_inner_size([276.0, 156.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top(),
        ..Default::default()
    };

    eframe::run_native(
        "halomenu-confirm",
        options,
        Box::new(move |cc| {
            setup_cjk_fonts(&cc.egui_ctx);
            sync_egui_theme(&cc.egui_ctx, PreviewBackdrop::LightDesktop);
            for theme in [egui::Theme::Light, egui::Theme::Dark] {
                cc.egui_ctx.style_mut_of(theme, |s| {
                    s.visuals.widgets.inactive.expansion = 0.0;
                    s.visuals.widgets.hovered.expansion = 0.0;
                    s.visuals.widgets.active.expansion = 0.0;
                    s.visuals.widgets.open.expansion = 0.0;
                });
            }
            Ok(Box::new(ConfirmDialog {
                label,
                command,
                language,
            }))
        }),
    )
}

struct ConfirmDialog {
    label: String,
    command: String,
    language: Language,
}

fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    egui::Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

#[allow(clippy::too_many_arguments)]
fn animated_dialog_button(
    ui: &mut egui::Ui,
    id: egui::Id,
    size: egui::Vec2,
    text: &str,
    base_bg: egui::Color32,
    hover_bg: egui::Color32,
    active_bg: egui::Color32,
    base_stroke: egui::Stroke,
    hover_stroke: egui::Stroke,
    text_color: egui::Color32,
    hover_text_color: egui::Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let ctx = ui.ctx();
    let hover_t = ctx.animate_bool(id.with("hover"), resp.hovered());
    let down_t = ctx.animate_bool(id.with("down"), resp.is_pointer_button_down_on());
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = lerp_color(lerp_color(base_bg, hover_bg, hover_t), active_bg, down_t);
    let stroke_col = lerp_color(base_stroke.color, hover_stroke.color, hover_t);
    let stroke = egui::Stroke::new(base_stroke.width, stroke_col);
    let fg = lerp_color(text_color, hover_text_color, hover_t);
    // Subtle Qt6 Breeze raised bottom bevel beneath the button.
    let bevel = rect.translate(egui::vec2(0.0, 1.0));
    ui.painter().rect_filled(
        bevel,
        egui::CornerRadius::same(4),
        egui::Color32::from_rgba_unmultiplied(0, 0, 0, (18.0 * (1.0 - down_t)).round() as u8),
    );
    ui.painter()
        .rect(rect, egui::CornerRadius::same(4), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center() + egui::vec2(0.0, down_t * 0.5),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(13.5),
        fg,
    );
    resp
}

impl eframe::App for ConfirmDialog {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (enter, esc) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if esc {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let visuals = ui.visuals().clone();
        let is_dark = visuals.dark_mode;
        let lower_label = self.label.to_lowercase();
        let is_destructive = self.label.contains("电源")
            || self.label.contains("关机")
            || self.label.contains("重启")
            || lower_label.contains("power")
            || lower_label.contains("shut")
            || lower_label.contains("reboot")
            || lower_label.contains("restart");

        let mut confirm = enter;
        let mut cancel = false;

        // Deeper neutral gray header matching 图一 (`HaloMenu Editor` titlebar) + Qt6 Breeze body.
        let (win_bg, win_border, title_bg, title_line, title_fg, inner_bg, inner_border) =
            if is_dark {
                (
                    egui::Color32::from_rgb(42, 46, 50),
                    egui::Color32::from_rgb(77, 84, 92),
                    egui::Color32::from_rgb(38, 42, 46),
                    egui::Color32::from_rgb(62, 68, 76),
                    egui::Color32::from_rgb(235, 238, 242),
                    egui::Color32::from_rgb(35, 38, 41),
                    egui::Color32::from_rgb(66, 72, 79),
                )
            } else {
                (
                    egui::Color32::from_rgb(239, 240, 241),
                    egui::Color32::from_rgb(176, 181, 188),
                    egui::Color32::from_rgb(220, 223, 227),
                    egui::Color32::from_rgb(194, 198, 205),
                    egui::Color32::from_rgb(35, 38, 41),
                    egui::Color32::from_rgb(245, 246, 247),
                    egui::Color32::from_rgb(209, 213, 216),
                )
            };

        let btn_bg = if is_dark {
            egui::Color32::from_rgb(49, 54, 59)
        } else {
            egui::Color32::from_rgb(249, 250, 251)
        };
        let btn_hover = if is_dark {
            egui::Color32::from_rgb(56, 74, 88)
        } else {
            egui::Color32::from_rgb(232, 244, 252)
        };
        let btn_active = if is_dark {
            egui::Color32::from_rgb(42, 92, 128)
        } else {
            egui::Color32::from_rgb(205, 232, 249)
        };
        let btn_stroke = egui::Stroke::new(
            1.0,
            if is_dark {
                egui::Color32::from_rgb(80, 88, 96)
            } else {
                egui::Color32::from_rgb(189, 195, 199)
            },
        );
        let cancel_hover_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(61, 174, 233));

        let (ok_hover_bg, ok_active_bg, ok_hover_stroke, ok_text, ok_hover_text) = if is_destructive
        {
            (
                egui::Color32::from_rgb(218, 68, 83),
                egui::Color32::from_rgb(190, 50, 64),
                egui::Stroke::new(1.0, egui::Color32::from_rgb(190, 50, 64)),
                if is_dark {
                    egui::Color32::from_rgb(244, 120, 130)
                } else {
                    egui::Color32::from_rgb(204, 50, 66)
                },
                egui::Color32::WHITE,
            )
        } else {
            (
                egui::Color32::from_rgb(45, 142, 206),
                egui::Color32::from_rgb(33, 116, 172),
                egui::Stroke::new(1.0, egui::Color32::from_rgb(33, 116, 172)),
                if is_dark {
                    egui::Color32::from_rgb(112, 192, 240)
                } else {
                    egui::Color32::from_rgb(34, 118, 178)
                },
                egui::Color32::WHITE,
            )
        };
        let cancel_fg = if is_dark {
            egui::Color32::from_rgb(235, 238, 242)
        } else {
            egui::Color32::from_rgb(35, 38, 41)
        };

        let outer_rect = ui.max_rect().shrink(1.0);
        let title_h = 30.0;
        // Window background & crisp Breeze border.
        ui.painter().rect(
            outer_rect,
            egui::CornerRadius::same(6),
            win_bg,
            egui::Stroke::new(1.0, win_border),
            egui::StrokeKind::Inside,
        );

        // Full-width Breeze blue titlebar with rounded top corners only.
        let title_rect = egui::Rect::from_min_size(
            outer_rect.min,
            egui::vec2(outer_rect.width(), title_h),
        );
        ui.painter().rect_filled(
            title_rect,
            egui::CornerRadius {
                nw: 6,
                ne: 6,
                sw: 0,
                se: 0,
            },
            title_bg,
        );
        ui.painter().line_segment(
            [
                egui::pos2(title_rect.min.x, title_rect.max.y),
                egui::pos2(title_rect.max.x, title_rect.max.y),
            ],
            egui::Stroke::new(1.0, title_line),
        );

        let close_rect = egui::Rect::from_center_size(
            egui::pos2(title_rect.max.x - 15.0, title_rect.center().y),
            egui::vec2(20.0, 20.0),
        );
        let drag_rect = egui::Rect::from_min_max(
            title_rect.min,
            egui::pos2(close_rect.min.x - 2.0, title_rect.max.y),
        );
        let drag_resp = ui.interact(
            drag_rect,
            ui.scope_id().with("confirm_drag"),
            egui::Sense::drag(),
        );
        if drag_resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let title = if self.language.is_en() {
            format!("Execute \"{}\"?", self.label)
        } else {
            format!("是否执行「{}」", self.label)
        };
        ui.painter().text(
            title_rect.center(),
            egui::Align2::CENTER_CENTER,
            title,
            egui::FontId::proportional(13.5),
            title_fg,
        );

        // Circular close button matching 图一 (`HaloMenu Editor` titlebar).
        let close_resp = ui.interact(
            close_rect,
            ui.scope_id().with("confirm_close"),
            egui::Sense::click(),
        );
        let close_hover = ctx.animate_bool(
            ui.scope_id().with("confirm_close_hover"),
            close_resp.hovered(),
        );
        if close_resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let (circ_idle, circ_hot, x_idle, x_hot) = if is_dark {
            (
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 48),
                egui::Color32::from_rgb(208, 214, 222),
                egui::Color32::WHITE,
            )
        } else {
            (
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 20),
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 40),
                egui::Color32::from_rgb(56, 60, 66),
                egui::Color32::from_rgb(20, 22, 26),
            )
        };
        ui.painter().circle_filled(
            close_rect.center(),
            9.5,
            lerp_color(circ_idle, circ_hot, close_hover),
        );
        let c = close_rect.center();
        let r = 3.3;
        let x_stroke = egui::Stroke::new(1.3, lerp_color(x_idle, x_hot, close_hover));
        ui.painter().line_segment(
            [egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)],
            x_stroke,
        );
        ui.painter().line_segment(
            [egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)],
            x_stroke,
        );
        if close_resp.clicked() {
            cancel = true;
        }

        // Body with authentic inner Qt6 group box frame around the two raised buttons.
        let body_frame = egui::Frame::new()
            .fill(egui::Color32::TRANSPARENT)
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: (title_h as i8) + 10,
                bottom: 10,
            });
        egui::CentralPanel::default()
            .frame(body_frame)
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(inner_bg)
                    .stroke(egui::Stroke::new(1.0, inner_border))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let btn_size = egui::vec2(ui.available_width(), 32.0);
                        let confirm_resp = animated_dialog_button(
                            ui,
                            ui.scope_id().with("confirm_btn_ok"),
                            btn_size,
                            tr(self.language, "确认", "Confirm"),
                            btn_bg,
                            ok_hover_bg,
                            ok_active_bg,
                            btn_stroke,
                            ok_hover_stroke,
                            ok_text,
                            ok_hover_text,
                        );
                        if confirm_resp.clicked() {
                            confirm = true;
                        }

                        ui.add_space(8.0);

                        let cancel_resp = animated_dialog_button(
                            ui,
                            ui.scope_id().with("confirm_btn_cancel"),
                            btn_size,
                            tr(self.language, "取消", "Cancel"),
                            btn_bg,
                            btn_hover,
                            btn_active,
                            btn_stroke,
                            cancel_hover_stroke,
                            cancel_fg,
                            cancel_fg,
                        );
                        if cancel_resp.clicked() {
                            cancel = true;
                        }
                    });
            });

        if confirm {
            let _ = halomenu_core::actions::execute_action(
                &ItemType::Command,
                &self.command,
                true,
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if cancel {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn setup_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some((bytes, index, family)) = find_cjk_font_bytes() {
        tracing::info!(family, index, "为 egui 编辑器加载系统中文字体");
        let mut font_data = egui::FontData::from_owned(bytes);
        font_data.index = index;
        fonts
            .font_data
            .insert("cjk_system".to_owned(), Arc::new(font_data));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "cjk_system".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("cjk_system".to_owned());
    } else {
        tracing::warn!("未能定位系统 CJK 字体文件，中文显示可能受限");
    }
    ctx.set_fonts(fonts);
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WheelMenuTarget {
    Center,
    Child(usize),
}

#[derive(Debug, Clone)]
struct WheelContextMenu {
    pos: egui::Pos2,
    path: Vec<usize>,
    target: WheelMenuTarget,
    last_rect: Option<egui::Rect>,
}

struct EditorApp {
    config: AppConfig,
    saved_config: AppConfig,
    committed_config: AppConfig,
    undo_stack: Vec<AppConfig>,
    redo_stack: Vec<AppConfig>,
    undo_debounce_deadline: Option<Instant>,
    /// Indices from root menu into nested submenus being edited.
    nav_path: Vec<usize>,
    /// Selected item index in the current container (`None` = container itself).
    selected_item: Option<usize>,
    tab: InspectorTab,
    backdrop: PreviewBackdrop,
    show_polar_guides: bool,
    dirty: bool,
    autostart_enabled: bool,
    config_io_status: Option<(String, bool)>,
    path_dialog: Option<PathDialogMode>,
    path_dialog_input: String,
    renderer: HaloRenderer,
    preview_tex: Option<egui::TextureHandle>,
    preview_pixmap: Option<tiny_skia::Pixmap>,
    preview_dirty: bool,
    preview_follow_nav: bool,
    preview_frame_dirty: bool,
    preview_session: Option<halomenu_core::MenuSession>,
    preview_stage_size: (u32, u32),
    preview_last_pos: Option<Point>,
    /// When `Some(path)`, shows the "add new action / submenu" picker for that editable `CustomMenu` path.
    pending_add_path: Option<Vec<usize>>,
    /// Right-click context menu opened directly on an editable item on the radial wheel.
    context_menu: Option<WheelContextMenu>,
    icon_picker_open: bool,
    icon_picker_tab: IconPickerTab,
    icon_picker_search: String,
    icon_picker_page: usize,
    system_icon_names: Option<Vec<String>>,
    app_picker_open: bool,
    app_picker_search: String,
    app_picker_focus_search: bool,
    installed_apps: Option<Vec<DesktopApp>>,
    icon_thumbs: HashMap<(String, u32, bool), Option<egui::TextureHandle>>,
}

impl EditorApp {
    fn new(mut config: AppConfig) -> Self {
        config.menus.truncate(1);
        if config.menus.is_empty() {
            config = halomenu_core::default_config();
        }
        let initial_sel = config
            .menus
            .first()
            .and_then(|m| (!m.children.is_empty()).then_some(0));
        let mut renderer = HaloRenderer::new();
        renderer.set_language(config.language);
        let saved_config = config.clone();
        let committed_config = config.clone();
        Self {
            config,
            saved_config,
            committed_config,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_debounce_deadline: None,
            nav_path: Vec::new(),
            selected_item: initial_sel,
            tab: InspectorTab::Item,
            backdrop: PreviewBackdrop::LightDesktop,
            show_polar_guides: true,
            dirty: false,
            autostart_enabled: halomenu_core::actions::is_autostart_enabled(),
            config_io_status: None,
            path_dialog: None,
            path_dialog_input: default_backup_path(),
            renderer,
            preview_tex: None,
            preview_pixmap: None,
            preview_dirty: true,
            preview_follow_nav: true,
            preview_frame_dirty: true,
            preview_session: None,
            preview_stage_size: (0, 0),
            preview_last_pos: None,
            pending_add_path: None,
            context_menu: None,
            icon_picker_open: false,
            icon_picker_tab: IconPickerTab::BuiltIn,
            icon_picker_search: String::new(),
            icon_picker_page: 0,
            system_icon_names: None,
            app_picker_open: false,
            app_picker_search: String::new(),
            app_picker_focus_search: false,
            installed_apps: None,
            icon_thumbs: HashMap::new(),
        }
    }

    fn load_icon_thumb(
        &mut self,
        ctx: &egui::Context,
        icon_name: &str,
        size_px: u32,
    ) -> Option<egui::TextureHandle> {
        let trimmed = icon_name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
        let ppp = ctx.pixels_per_point().max(1.0);
        let phys_px = ((size_px as f32 * ppp).round() as u32).clamp(16, 128);
        let key = (trimmed.to_string(), phys_px, is_dark);
        if let Some(cached) = self.icon_thumbs.get(&key) {
            return cached.clone();
        }
        let tint = if is_dark {
            Rgba::rgb8(236, 240, 248)
        } else {
            Rgba::rgb8(40, 44, 54)
        };
        let handle = self
            .renderer
            .render_icon_rgba(trimmed, phys_px, tint)
            .map(|rgba| {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [phys_px as usize, phys_px as usize],
                    &rgba,
                );
                ctx.load_texture(
                    format!("thumb_{trimmed}_{phys_px}_{is_dark}"),
                    img,
                    egui::TextureOptions::LINEAR,
                )
            });
        self.icon_thumbs.insert(key, handle.clone());
        handle
    }

    fn current_children_mut(&mut self) -> Option<&mut Vec<MenuItemConfig>> {
        let path = self.nav_path.clone();
        self.editable_children_at_mut(&path)
    }

    fn current_children(&self) -> Option<&[MenuItemConfig]> {
        self.editable_children_at(&self.nav_path)
    }

    fn mark_dirty(&mut self) {
        self.dirty = self.config != self.saved_config;
        self.preview_dirty = true;
        if self.config != self.committed_config {
            self.undo_debounce_deadline = Some(Instant::now() + Duration::from_millis(450));
        }
    }

    fn push_undo_snapshot(&mut self, snap: AppConfig) {
        if self.undo_stack.last().is_some_and(|last| *last == snap) {
            return;
        }
        self.undo_stack.push(snap);
        if self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
    }

    fn flush_undo_burst(&mut self, force: bool, now: Instant) {
        let ready = force || self.undo_debounce_deadline.is_some_and(|d| now >= d);
        if !ready {
            return;
        }
        if self.config != self.committed_config {
            let prev = self.committed_config.clone();
            self.push_undo_snapshot(prev);
            self.redo_stack.clear();
            self.committed_config = self.config.clone();
        }
        self.undo_debounce_deadline = None;
    }

    fn apply_config_snapshot(&mut self, ctx: Option<&egui::Context>, mut next: AppConfig) {
        next.menus.truncate(1);
        if next.menus.is_empty() {
            return;
        }
        self.config = next;
        self.committed_config = self.config.clone();
        self.undo_debounce_deadline = None;
        self.renderer.set_language(self.config.language);
        self.dirty = self.config != self.saved_config;
        self.context_menu = None;
        self.pending_add_path = None;

        // Clamp nav_path and selected_item so undo/redo never points to a deleted node.
        while !self.nav_path.is_empty() && !self.is_editable_custom_path(&self.nav_path) {
            self.nav_path.pop();
        }
        if let Some(sel) = self.selected_item {
            let len = self.current_children().map_or(0, |c| c.len());
            if len == 0 {
                self.selected_item = None;
            } else if sel >= len {
                self.selected_item = Some(len - 1);
            }
        }
        if let Some(ctx) = ctx {
            ctx.data_mut(|d| {
                for id in SLIDER_NUM_IDS {
                    d.remove_temp::<String>(egui::Id::unique((*id, "num_buf")));
                }
            });
        }
        self.preview_follow_nav = true;
        self.preview_dirty = true;
    }

    fn undo(&mut self, ctx: Option<&egui::Context>) {
        self.flush_undo_burst(true, Instant::now());
        let Some(prev) = self.undo_stack.pop() else {
            return;
        };
        let current = self.config.clone();
        self.redo_stack.push(current);
        if self.redo_stack.len() > MAX_UNDO_STEPS {
            self.redo_stack.remove(0);
        }
        self.apply_config_snapshot(ctx, prev);
    }

    fn redo(&mut self, ctx: Option<&egui::Context>) {
        self.flush_undo_burst(true, Instant::now());
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        let current = self.config.clone();
        self.push_undo_snapshot(current);
        self.apply_config_snapshot(ctx, next);
    }

    fn export_config_to_path(&mut self, path: &Path) {
        let lang = self.config.language;
        let mut export_cfg = self.config.clone();
        export_cfg.active_preset =
            halomenu_core::theme::canonical_preset_name(&export_cfg.active_preset).to_string();
        export_cfg.theme.name =
            halomenu_core::theme::canonical_preset_name(&export_cfg.theme.name).to_string();
        match halomenu_core::model::save_config_to(path, &export_cfg) {
            Ok(()) => {
                let msg = if lang.is_en() {
                    format!("Exported to {}", path.display())
                } else {
                    format!("已导出至 {}", path.display())
                };
                self.config_io_status = Some((msg, false));
            }
            Err(e) => {
                let msg = if lang.is_en() {
                    format!("Export failed: {e}")
                } else {
                    format!("导出失败：{e}")
                };
                self.config_io_status = Some((msg, true));
            }
        }
    }

    fn import_config_from_path(&mut self, ctx: Option<&egui::Context>, path: &Path) {
        let lang = self.config.language;
        let parsed = match halomenu_core::model::load_config_from(path) {
            Ok(c) => c,
            Err(e) => {
                let msg = if lang.is_en() {
                    format!("Import failed: {e}")
                } else {
                    format!("导入失败：{e}")
                };
                self.config_io_status = Some((msg, true));
                return;
            }
        };
        if parsed.menus.is_empty() {
            let msg = tr(
                lang,
                "配置文件不包含任何菜单，已取消导入。",
                "Config contains no menus — import cancelled.",
            )
            .to_string();
            self.config_io_status = Some((msg, true));
            return;
        }
        self.flush_undo_burst(true, Instant::now());
        let prev = self.config.clone();
        self.push_undo_snapshot(prev);
        self.redo_stack.clear();
        self.nav_path.clear();
        self.selected_item = parsed
            .menus
            .first()
            .and_then(|m| (!m.children.is_empty()).then_some(0));
        self.apply_config_snapshot(ctx, parsed);
        let new_lang = self.config.language;
        let msg = tr(
            new_lang,
            "已导入配置，请点击「保存并热重载」生效",
            "Config imported — click Save & reload to apply",
        )
        .to_string();
        self.config_io_status = Some((msg, false));
    }

    fn save_and_reload(&mut self) {
        self.config.active_preset =
            halomenu_core::theme::canonical_preset_name(&self.config.active_preset).to_string();
        self.config.theme.name =
            halomenu_core::theme::canonical_preset_name(&self.config.theme.name).to_string();
        match save_config(&self.config) {
            Ok(path) => {
                self.saved_config = self.config.clone();
                self.dirty = false;
                let reloaded = matches!(
                    send_daemon_command(&IpcCommand::ReloadConfig),
                    Ok(resp) if resp.ok
                );
                tracing::info!(path = %path.display(), reloaded, "已保存 HaloMenu 配置");
            }
            Err(e) => {
                tracing::warn!(error = %e, "保存 HaloMenu 配置失败");
            }
        }
    }

    fn current_preview_path(&self) -> Vec<usize> {
        self.preview_session
            .as_ref()
            .map(|s| s.path_indices())
            .unwrap_or_default()
    }

    fn ensure_preview_session(&mut self, w_px: u32, h_px: u32) {
        let w = w_px.clamp(280, 1400);
        let h = h_px.clamp(260, 1000);
        let resized = self.preview_stage_size != (w, h);
        if !self.preview_dirty && self.preview_session.is_some() && !resized {
            return;
        }
        let Some(menu_cfg) = self.config.menus.first() else {
            return;
        };

        let wf = w as f64;
        let hf = h as f64;
        let min_side = w.min(h) as f32;
        let mut preview_menu_cfg = menu_cfg.clone();
        append_editor_add_slots(&mut preview_menu_cfg.children, self.config.language);
        let full_root = menus::resolve_menu_with_lang(&preview_menu_cfg, self.config.language);
        self.renderer.set_language(self.config.language);
        let mut preview_theme = self.config.theme.clone();
        preview_theme.global_scale = (min_side / 460.0).clamp(0.58, 1.15);
        // Keep the preview wheel transparent so the Light/Dark backdrop shines through.
        preview_theme.background_color = preview_theme.background_color.with_alpha(0.0);

        let mut preview_gesture = self.config.gesture.clone();
        preview_gesture.min_stroke_length =
            preview_gesture.min_stroke_length.min((min_side as f64) * 0.36);

        let mut preview_behavior = self.config.behavior.clone();
        preview_behavior.display_timeout_ms = 0;
        // Editor wheel is click-only so dragging/hovering never triggers accidental navigation.
        preview_behavior.hover_mode = false;

        let now = Instant::now();
        let mut session = halomenu_core::MenuSession::new(
            full_root,
            Point::new(wf * 0.5, hf * 0.5),
            (wf, hf),
            preview_theme,
            preview_gesture,
            preview_behavior,
            true,
            now,
        );
        let prev_path = self.current_preview_path();
        let target_path = if self.preview_follow_nav {
            self.nav_path.clone()
        } else if prev_path.starts_with(&self.nav_path) {
            prev_path
        } else {
            self.nav_path.clone()
        };
        for &idx in &target_path {
            if let Some(child) = session.active_node().children.get(idx)
                && child.is_submenu()
            {
                let off = halomenu_core::geometry::deg_to_offset(child.angle, 120.0);
                let target = Point::new(wf * 0.5 + off.x, hf * 0.5 + off.y);
                let _ = session.handle_event(InputEvent::PointerMove {
                    pos: target,
                    mods: Default::default(),
                    now,
                });
                let _ = session.handle_event(InputEvent::ButtonUp {
                    button: MouseButton::Left,
                    pos: target,
                    mods: Default::default(),
                    now,
                });
            }
        }
        if let Some(pos) = self.preview_last_pos {
            let _ = session.handle_event(InputEvent::PointerMove {
                pos,
                mods: Default::default(),
                now,
            });
        }

        self.preview_session = Some(session);
        self.preview_stage_size = (w, h);
        self.preview_dirty = false;
        self.preview_follow_nav = false;
        self.preview_frame_dirty = true;
    }

    fn process_preview_commands(
        &mut self,
        cmds: Vec<halomenu_core::SessionCommand>,
    ) {
        use halomenu_core::SessionCommand;
        for cmd in cmds {
            match cmd {
                SessionCommand::ExecuteAction { .. }
                | SessionCommand::Redraw
                | SessionCommand::HoverChanged { .. }
                | SessionCommand::Reveal
                | SessionCommand::Cancel => {
                    self.preview_frame_dirty = true;
                }
            }
        }
    }

    fn is_editable_custom_path(&self, path: &[usize]) -> bool {
        self.editable_children_at(path).is_some()
    }

    fn deepest_editable_ancestor(&self, path: &[usize]) -> Option<(Vec<usize>, usize)> {
        for depth in (1..=path.len()).rev() {
            let parent = &path[..depth - 1];
            let child_idx = path[depth - 1];
            if self
                .editable_children_at(parent)
                .is_some_and(|c| child_idx < c.len())
            {
                return Some((parent.to_vec(), child_idx));
            }
        }
        None
    }

    fn add_item_at_path(&mut self, path: Vec<usize>) {
        self.flush_undo_burst(true, Instant::now());
        let lang = self.config.language;
        self.nav_path = path;
        if let Some(list) = self.current_children_mut() {
            let new_item = MenuItemConfig::action(
                tr(lang, "新动作", "New action"),
                "application-x-executable-symbolic-#48c",
                ItemType::Command,
                "",
            )
            .with_label(true);
            list.push(new_item);
            self.selected_item = Some(list.len() - 1);
            self.tab = InspectorTab::Item;
            self.mark_dirty();
            self.flush_undo_burst(true, Instant::now());
        }
    }

    fn render_preview_frame(&mut self, ctx: &egui::Context, now: Instant) {
        let Some(session) = self.preview_session.as_ref() else {
            return;
        };
        let (w, h) = self.preview_stage_size;
        if w == 0 || h == 0 {
            return;
        }
        let ppp = ctx.pixels_per_point().max(1.0);
        let phys_w = (w as f32 * ppp).round().max(1.0) as u32;
        let phys_h = (h as f32 * ppp).round().max(1.0) as u32;
        let needs_alloc = self
            .preview_pixmap
            .as_ref()
            .is_none_or(|p| p.width() != phys_w || p.height() != phys_h);
        if needs_alloc {
            self.preview_pixmap = tiny_skia::Pixmap::new(phys_w, phys_h);
        }
        if let Some(pixmap) = self.preview_pixmap.as_mut() {
            self.renderer
                .render_session_at(pixmap, session, ppp, 1.0, now, true);
            let mut straight = vec![0u8; (phys_w * phys_h * 4) as usize];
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
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [phys_w as usize, phys_h as usize],
                &straight,
            );
            if let Some(tex) = self.preview_tex.as_mut() {
                tex.set(image, egui::TextureOptions::LINEAR);
            } else {
                self.preview_tex = Some(ctx.load_texture(
                    "halomenu_preview",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        self.preview_frame_dirty = false;
    }

    fn editable_children_at(&self, path: &[usize]) -> Option<&[MenuItemConfig]> {
        let menu = self.config.menus.first()?;
        let mut list = menu.children.as_slice();
        for &idx in path {
            let item = list.get(idx)?;
            if item.item_type != ItemType::CustomMenu {
                return None;
            }
            list = item.children.as_slice();
        }
        Some(list)
    }

    fn editable_children_at_mut(&mut self, path: &[usize]) -> Option<&mut Vec<MenuItemConfig>> {
        let menu = self.config.menus.first_mut()?;
        let mut list = &mut menu.children;
        for &idx in path {
            let item = list.get_mut(idx)?;
            if item.item_type != ItemType::CustomMenu {
                return None;
            }
            list = &mut item.children;
        }
        Some(list)
    }

    fn step_back_preview(&mut self) {
        self.context_menu = None;
        let preview_depth = self
            .preview_session
            .as_ref()
            .map(|s| s.path_depth())
            .unwrap_or(0);
        if preview_depth > self.nav_path.len() {
            self.preview_follow_nav = true;
            self.preview_dirty = true;
        } else if self.nav_path.pop().is_some() {
            self.selected_item = None;
            self.preview_follow_nav = true;
            self.preview_dirty = true;
        }
    }

    fn submenu_item_mut(&mut self, path: &[usize]) -> Option<&mut MenuItemConfig> {
        if path.is_empty() {
            return None;
        }
        let menu = self.config.menus.first_mut()?;
        let mut list = &mut menu.children;
        for (depth, &idx) in path.iter().enumerate() {
            if depth + 1 == path.len() {
                return list.get_mut(idx);
            }
            let item = list.get_mut(idx)?;
            if item.item_type != ItemType::CustomMenu {
                return None;
            }
            list = &mut item.children;
        }
        None
    }

    fn container_name_icon(&self, path: &[usize]) -> Option<(String, String)> {
        let menu = self.config.menus.first()?;
        if path.is_empty() {
            return Some((menu.name.clone(), menu.icon.clone()));
        }
        let mut list = menu.children.as_slice();
        for (depth, &idx) in path.iter().enumerate() {
            let item = list.get(idx)?;
            if item.item_type != ItemType::CustomMenu {
                return None;
            }
            if depth + 1 == path.len() {
                return Some((item.name.clone(), item.icon.clone()));
            }
            list = item.children.as_slice();
        }
        None
    }

    fn container_name_icon_mut(&mut self, path: &[usize]) -> Option<(&mut String, &mut String)> {
        let menu = self.config.menus.first_mut()?;
        if path.is_empty() {
            return Some((&mut menu.name, &mut menu.icon));
        }
        let mut list = &mut menu.children;
        for (depth, &idx) in path.iter().enumerate() {
            let item = list.get_mut(idx)?;
            if item.item_type != ItemType::CustomMenu {
                return None;
            }
            if depth + 1 == path.len() {
                return Some((&mut item.name, &mut item.icon));
            }
            list = &mut item.children;
        }
        None
    }

    fn draw_wheel_context_menu(&mut self, ctx: &egui::Context, skip_outside_dismiss: bool) {
        let Some(menu) = self.context_menu.clone() else {
            return;
        };

        let mut close_menu = false;
        let mut do_edit = false;
        let mut do_pick_icon = false;
        let mut do_step_back = false;
        let mut do_move: Option<isize> = None;
        let mut do_delete = false;

        let delete_col = match self.backdrop {
            PreviewBackdrop::LightDesktop => egui::Color32::from_rgb(190, 48, 48),
            PreviewBackdrop::DarkDesktop => egui::Color32::from_rgb(248, 113, 113),
        };

        let lang = self.config.language;
        let area_resp = match &menu.target {
            WheelMenuTarget::Center => {
                let Some((name, _)) = self.container_name_icon(&menu.path) else {
                    self.context_menu = None;
                    return;
                };
                let is_root = menu.path.is_empty();
                egui::Area::new(egui::Id::unique("wheel_context_menu"))
                    .fixed_pos(menu.pos)
                    .constrain_to(ctx.content_rect())
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_min_width(176.0);
                            ui.vertical(|ui| {
                                let center_title = if lang.is_en() {
                                    format!("{name} (Center)")
                                } else {
                                    format!("{name}（中心）")
                                };
                                ui.strong(center_title);
                                ui.weak(if is_root {
                                    tr(lang, "主菜单中心图标", "Root center icon")
                                } else {
                                    tr(lang, "子菜单中心图标", "Submenu center icon")
                                });
                                ui.separator();
                                if ui
                                    .button(tr(lang, "编辑中心名称与图标", "Edit center name & icon"))
                                    .clicked()
                                {
                                    do_edit = true;
                                    close_menu = true;
                                }
                                if ui
                                    .button(tr(lang, "更换中心图标…", "Change center icon…"))
                                    .clicked()
                                {
                                    do_edit = true;
                                    do_pick_icon = true;
                                    close_menu = true;
                                }
                                if !is_root {
                                    ui.separator();
                                    if ui.button(tr(lang, "上一级", "Back")).clicked() {
                                        do_step_back = true;
                                        close_menu = true;
                                    }
                                }
                            });
                        });
                    })
            }
            WheelMenuTarget::Child(item_index) => {
                let item_index = *item_index;
                let Some(total_len) = self
                    .editable_children_at(&menu.path)
                    .filter(|list| item_index < list.len())
                    .map(|list| list.len())
                else {
                    self.context_menu = None;
                    return;
                };
                egui::Area::new(egui::Id::unique("wheel_context_menu"))
                    .fixed_pos(menu.pos)
                    .constrain_to(ctx.content_rect())
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_min_width(116.0);
                            ui.vertical_centered_justified(|ui| {
                                if ui
                                    .add_enabled(
                                        total_len >= 2,
                                        egui::Button::new(tr(lang, "逆时针换位", "Move CCW")),
                                    )
                                    .clicked()
                                {
                                    do_move = Some(-1);
                                    close_menu = true;
                                }
                                if ui
                                    .add_enabled(
                                        total_len >= 2,
                                        egui::Button::new(tr(lang, "顺时针换位", "Move CW")),
                                    )
                                    .clicked()
                                {
                                    do_move = Some(1);
                                    close_menu = true;
                                }
                                if ui
                                    .button(
                                        egui::RichText::new(tr(lang, "删除此项", "Delete item"))
                                            .color(delete_col),
                                    )
                                    .clicked()
                                {
                                    do_delete = true;
                                    close_menu = true;
                                }
                            });
                        });
                    })
            }
        };

        let menu_rect = area_resp.response.rect;
        if let Some(cm) = self.context_menu.as_mut() {
            cm.last_rect = Some(menu_rect);
        }

        if !skip_outside_dismiss && !close_menu {
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            let click_outside = ctx.input(|i| {
                let pressed = i.pointer.primary_pressed() || i.pointer.secondary_pressed();
                pressed
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !menu_rect.contains(p))
            });
            if esc || click_outside {
                close_menu = true;
            }
        }

        match menu.target {
            WheelMenuTarget::Center => {
                if do_step_back {
                    self.step_back_preview();
                } else if do_edit {
                    self.nav_path = menu.path;
                    self.selected_item = None;
                    self.tab = InspectorTab::Item;
                    if do_pick_icon {
                        self.icon_picker_open = true;
                    }
                }
            }
            WheelMenuTarget::Child(item_index) => {
                if let Some(delta) = do_move {
                    self.flush_undo_burst(true, Instant::now());
                    if let Some(list) = self.editable_children_at_mut(&menu.path)
                        && list.len() >= 2
                    {
                        let target = cyclic_neighbor(item_index, list.len(), delta);
                        if target != item_index {
                            list.swap(item_index, target);
                            self.nav_path = menu.path;
                            self.selected_item = Some(target);
                            self.mark_dirty();
                            self.flush_undo_burst(true, Instant::now());
                        }
                    }
                } else if do_delete {
                    self.flush_undo_burst(true, Instant::now());
                    let next_sel = self
                        .editable_children_at_mut(&menu.path)
                        .filter(|list| item_index < list.len())
                        .map(|list| {
                            list.remove(item_index);
                            if list.is_empty() {
                                None
                            } else {
                                Some(item_index.min(list.len() - 1))
                            }
                        });
                    if let Some(sel) = next_sel {
                        self.nav_path = menu.path;
                        self.selected_item = sel;
                        self.mark_dirty();
                        self.flush_undo_burst(true, Instant::now());
                    }
                }
            }
        }

        if close_menu {
            self.context_menu = None;
        }
    }

    fn draw_inspector_panel(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
        let mut lang_changed = false;
        ui.horizontal(|ui| {
            if ui
                .button(tr(lang, "💾 保存并热重载", "💾 Save & reload"))
                .clicked()
            {
                self.save_and_reload();
            }
            let (status_col, status_text) = if self.dirty {
                let col = if is_dark {
                    egui::Color32::from_rgb(245, 190, 80)
                } else {
                    egui::Color32::from_rgb(190, 115, 0)
                };
                (col, tr(lang, "● 未保存", "● Unsaved"))
            } else {
                let col = if is_dark {
                    egui::Color32::from_rgb(92, 214, 130)
                } else {
                    egui::Color32::from_rgb(26, 138, 64)
                };
                (col, tr(lang, "● 已保存", "● Saved"))
            };
            ui.colored_label(status_col, status_text);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                lang_changed = draw_language_toggle(ui, &mut self.config.language, is_dark);
            });
        });
        if lang_changed {
            self.mark_dirty();
        }
        let lang = self.config.language;
        ui.add_space(4.0);
        let mut reset_defaults = false;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, InspectorTab::Item, tr(lang, "菜单项", "Items"));
            ui.selectable_value(&mut self.tab, InspectorTab::Theme, tr(lang, "主题预设", "Theme"));
            ui.selectable_value(
                &mut self.tab,
                InspectorTab::Behavior,
                tr(lang, "手势行为", "Behavior"),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr(lang, "恢复默认", "Reset")).clicked() {
                    reset_defaults = true;
                }
            });
        });
        if reset_defaults {
            self.flush_undo_burst(true, Instant::now());
            let keep_lang = self.config.language;
            self.config = halomenu_core::default_config();
            self.config.language = keep_lang;
            self.nav_path.clear();
            self.selected_item = self
                .config
                .menus
                .first()
                .and_then(|m| (!m.children.is_empty()).then_some(0));
            self.context_menu = None;
            self.pending_add_path = None;
            self.preview_follow_nav = true;
            self.mark_dirty();
            self.flush_undo_burst(true, Instant::now());
        }
        ui.separator();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match self.tab {
                InspectorTab::Item => self.draw_item_inspector(ctx, ui),
                InspectorTab::Theme => self.draw_theme_inspector(ui),
                InspectorTab::Behavior => self.draw_behavior_inspector(ui),
            });
    }

    fn draw_item_inspector(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let Some(sel_idx) = self.selected_item else {
            let path = self.nav_path.clone();
            let Some((_, cur_icon)) = self.container_name_icon(&path) else {
                ui.label(tr(
                    lang,
                    "请在中间圆盘上点击或右键选择一个菜单项进行编辑。",
                    "Click or right-click an item on the wheel to edit it.",
                ));
                return;
            };
            let is_root = path.is_empty();
            let icon_thumb = self.load_icon_thumb(ctx, &cur_icon, 32);
            let mut changed = false;
            let mut open_picker = false;
            let mut left_custom_menu = false;

            ui.strong(if is_root {
                tr(lang, "主菜单中心图标", "Root center icon")
            } else {
                tr(lang, "当前子菜单中心图标", "Current submenu center icon")
            });
            ui.add_space(6.0);

            if is_root {
                if let Some((name, icon)) = self.container_name_icon_mut(&path) {
                    ui.label(tr(lang, "名称", "Name"));
                    changed |= ui.text_edit_singleline(name).changed();
                    draw_icon_edit_row(ui, lang, icon_thumb.as_ref(), icon, &mut changed, &mut open_picker);
                }
            } else if let Some(item) = self.submenu_item_mut(&path) {
                ui.label(tr(lang, "名称", "Name"));
                changed |= ui.text_edit_singleline(&mut item.name).changed();
                draw_icon_edit_row(
                    ui,
                    lang,
                    icon_thumb.as_ref(),
                    &mut item.icon,
                    &mut changed,
                    &mut open_picker,
                );

                ui.add_space(6.0);
                ui.label(tr(lang, "类型", "Type"));
                egui::ComboBox::from_id_salt("submenu_type_combo")
                    .selected_text(item.item_type.display_name_for(lang))
                    .show_ui(ui, |ui| {
                        for t in ItemType::all() {
                            if ui
                                .selectable_value(
                                    &mut item.item_type,
                                    t.clone(),
                                    t.display_name_for(lang),
                                )
                                .changed()
                            {
                                changed = true;
                                if item.item_type != ItemType::CustomMenu {
                                    left_custom_menu = true;
                                }
                            }
                        }
                    });

                ui.add_space(4.0);
                changed |= ui
                    .checkbox(&mut item.show_label, tr(lang, "显示名称", "Show label"))
                    .changed();
            }

            if open_picker {
                self.icon_picker_open = true;
            }
            if left_custom_menu {
                let popped = self.nav_path.pop();
                self.selected_item = popped;
                self.context_menu = None;
                self.preview_follow_nav = true;
            }
            if changed {
                self.mark_dirty();
            }
            return;
        };

        let mut changed = false;
        let mut type_changed = false;
        let mut enter_submenu = false;
        let mut open_picker = false;
        let mut open_app_picker = false;
        let cur_icon_name = self
            .current_children()
            .and_then(|c| c.get(sel_idx))
            .map(|it| it.icon.clone())
            .unwrap_or_default();
        let icon_thumb = self.load_icon_thumb(ctx, &cur_icon_name, 32);

        if let Some(list) = self.current_children_mut()
            && let Some(item) = list.get_mut(sel_idx)
        {
            ui.label(tr(lang, "名称", "Name"));
            changed |= ui.text_edit_singleline(&mut item.name).changed();
            draw_icon_edit_row(
                ui,
                lang,
                icon_thumb.as_ref(),
                &mut item.icon,
                &mut changed,
                &mut open_picker,
            );

            ui.add_space(6.0);
            ui.label(tr(lang, "类型", "Type"));
            egui::ComboBox::from_id_salt("item_type_combo")
                .selected_text(item.item_type.display_name_for(lang))
                .show_ui(ui, |ui| {
                    for t in ItemType::all() {
                        if ui
                            .selectable_value(
                                &mut item.item_type,
                                t.clone(),
                                t.display_name_for(lang),
                            )
                            .changed()
                        {
                            changed = true;
                            type_changed = true;
                        }
                    }
                });

            if !item.item_type.is_submenu_type() {
                ui.add_space(6.0);
                if item.item_type == ItemType::RunApp {
                    ui.label(tr(lang, "目标程序", "Application"));
                    let has_app = !item.data.trim().is_empty();
                    let visuals = ui.visuals().clone();
                    let card_resp = egui::Frame::new()
                        .fill(visuals.widgets.inactive.weak_bg_fill)
                        .stroke(egui::Stroke::new(
                            1.0,
                            visuals.widgets.inactive.bg_stroke.color,
                        ))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if has_app {
                                    draw_icon_thumb_or_placeholder(ui, icon_thumb.as_ref(), 26.0);
                                    ui.vertical(|ui| {
                                        let display_name = if item.name.trim().is_empty() {
                                            tr(lang, "未命名程序", "Untitled app")
                                        } else {
                                            item.name.trim()
                                        };
                                        ui.strong(display_name);
                                        let short_cmd: String =
                                            item.data.trim().chars().take(28).collect();
                                        let suffix = if item.data.trim().chars().count() > 28 {
                                            "…"
                                        } else {
                                            ""
                                        };
                                        ui.weak(format!("{short_cmd}{suffix}"));
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.weak(tr(lang, "更换 ▾", "Change ▾"));
                                        },
                                    );
                                } else {
                                    ui.label(tr(lang, "选择要运行的程序…", "Choose an app…"));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.weak(tr(lang, "列表 ▾", "Browse ▾"));
                                        },
                                    );
                                }
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if card_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if card_resp.clicked() {
                        open_app_picker = true;
                    }

                    ui.add_space(6.0);
                    ui.label(tr(
                        lang,
                        "启动命令（可按需微调参数）",
                        "Launch command (editable)",
                    ));
                    if ui.text_edit_singleline(&mut item.data).changed() {
                        changed = true;
                        maybe_auto_detect_icon(item);
                    }
                } else {
                    ui.label(tr(
                        lang,
                        "命令参数 (sh -c / cmd /C)",
                        "Command (sh -c / cmd /C)",
                    ));
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button(tr(lang, "指令 ▾", "Presets ▾"), |ui| {
                                ui.set_min_width(136.0);
                                const CMD_PRESETS: &[(&str, &str, &str, &str)] = &[
                                    (
                                        "上一个工作栏",
                                        "Previous workspace",
                                        "hm workspace prev",
                                        "tb-arrow-big-up-#6b5",
                                    ),
                                    (
                                        "下一个工作栏",
                                        "Next workspace",
                                        "hm workspace next",
                                        "tb-arrow-big-down-#6b5",
                                    ),
                                    (
                                        "关闭当前窗口",
                                        "Close window",
                                        "hm close-window",
                                        "tb-x-#a33",
                                    ),
                                ];
                                for &(zh, en, cmd, icon) in CMD_PRESETS {
                                    let active = item.data.trim() == cmd;
                                    if ui.selectable_label(active, tr(lang, zh, en)).clicked() {
                                        item.data = cmd.to_string();
                                        if item.icon.trim().is_empty()
                                            || item.icon
                                                == "application-x-executable-symbolic-#48c"
                                        {
                                            item.icon = icon.to_string();
                                        }
                                        changed = true;
                                        ui.close();
                                    }
                                }
                            });
                            if ui
                                .add_sized(
                                    [ui.available_width().max(80.0), 24.0],
                                    egui::TextEdit::singleline(&mut item.data),
                                )
                                .changed()
                            {
                                changed = true;
                                maybe_auto_detect_icon(item);
                            }
                        });
                    });
                }
            } else if item.item_type == ItemType::CustomMenu {
                ui.add_space(6.0);
                if ui
                    .button(tr(lang, "进入编辑此子菜单", "Open & edit submenu"))
                    .clicked()
                {
                    enter_submenu = true;
                }
            } else if item.item_type == ItemType::AppCategories {
                ui.add_space(6.0);
                ui.weak(tr(
                    lang,
                    "自动扫描已安装程序并按类别分组；无法识别分类的程序统一归入「其他」。",
                    "Automatically scans installed apps and groups them by category; unmatched apps go into Other.",
                ));
            }

            ui.add_space(4.0);
            changed |= ui
                .checkbox(&mut item.show_label, tr(lang, "显示名称", "Show label"))
                .changed();
        } else {
            ui.label(tr(
                lang,
                "当前层级没有可编辑的菜单项。",
                "No editable items at this level.",
            ));
        }

        if open_picker {
            self.icon_picker_open = true;
        }
        if open_app_picker {
            self.app_picker_open = true;
            self.app_picker_focus_search = true;
            if self.installed_apps.is_none() {
                self.installed_apps = Some(list_installed_apps());
            }
        }
        if changed {
            if type_changed {
                let mut item_path = self.nav_path.clone();
                item_path.push(sel_idx);
                if self.current_preview_path().starts_with(&item_path) {
                    self.preview_follow_nav = true;
                }
            }
            self.mark_dirty();
        }
        if enter_submenu {
            self.nav_path.push(sel_idx);
            self.selected_item = None;
            self.context_menu = None;
            self.preview_follow_nav = true;
            self.preview_dirty = true;
        }
    }

    fn draw_theme_inspector(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        ui.label(tr(lang, "主题预设", "Theme preset"));
        ui.horizontal_wrapped(|ui| {
            for p in presets() {
                let active = halomenu_core::theme::canonical_preset_name(&self.config.active_preset)
                    == halomenu_core::theme::canonical_preset_name(&p.name);
                if ui
                    .selectable_label(active, preset_display_name(lang, &p.name))
                    .clicked()
                    && let Some(chosen) = preset_by_name(&p.name)
                {
                    self.config.active_preset = chosen.name.clone();
                    self.config.theme = chosen;
                    self.mark_dirty();
                }
            }
            let is_custom = halomenu_core::theme::canonical_preset_name(&self.config.active_preset)
                == "Custom";
            if ui
                .selectable_label(is_custom, tr(lang, "自定义", "Custom"))
                .clicked()
            {
                self.config.active_preset = "Custom".to_string();
                self.config.theme.name = "Custom".to_string();
                self.mark_dirty();
            }
        });
        ui.separator();

        let t = &mut self.config.theme;
        let def = halomenu_core::Theme::default();
        let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
        let mut changed = false;

        changed |= edit_rgba(ui, tr(lang, "背景遮罩", "Backdrop dim"), &mut t.background_color);
        changed |= edit_rgba(ui, tr(lang, "扇区底色", "Wedge color"), &mut t.wedge_color);
        changed |= edit_rgba(ui, tr(lang, "扇区悬停", "Wedge hover"), &mut t.wedge_color_hover);
        changed |= edit_rgba(ui, tr(lang, "中心徽章", "Center badge"), &mut t.center_color);
        changed |= edit_rgba(ui, tr(lang, "子项徽章", "Child badge"), &mut t.child_color);
        changed |= edit_rgba(ui, tr(lang, "文字颜色", "Text color"), &mut t.text_color);
        changed |= edit_rgba(ui, tr(lang, "轨迹颜色", "Trace color"), &mut t.trace_color);

        ui.separator();

        changed |= reset_f32_slider_row(
            ui,
            "rst_global_scale",
            &mut t.global_scale,
            0.6..=1.8,
            def.global_scale,
            tr(lang, "全局缩放", "Global scale"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_wedge_inner_radius",
            &mut t.wedge_inner_radius,
            30.0..=110.0,
            def.wedge_inner_radius,
            tr(lang, "内环半径", "Inner radius"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_wedge_width",
            &mut t.wedge_width,
            100.0..=400.0,
            def.wedge_width,
            tr(lang, "扇区宽度", "Wedge width"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_child_size",
            &mut t.child_size,
            36.0..=96.0,
            def.child_size,
            tr(lang, "子项直径", "Child size"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_child_offset",
            &mut t.child_offset,
            70.0..=200.0,
            def.child_offset,
            tr(lang, "子项半径偏移", "Child offset"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_trace_thickness",
            &mut t.trace_thickness,
            2.0..=18.0,
            def.trace_thickness,
            tr(lang, "轨迹线宽", "Trace width"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_font_size",
            &mut t.font_size,
            9.0..=24.0,
            def.font_size,
            tr(lang, "中心字号", "Center font size"),
            lang,
            is_dark,
        );
        changed |= reset_f32_slider_row(
            ui,
            "rst_label_font_size",
            &mut t.label_font_size,
            8.0..=18.0,
            def.label_font_size,
            tr(lang, "标签字号", "Label font size"),
            lang,
            is_dark,
        );

        changed |= reset_u64_slider_row(
            ui,
            "rst_easing_duration_ms",
            &mut t.easing_duration_ms,
            0..=600,
            def.easing_duration_ms,
            tr(lang, "动画时长 (ms)", "Duration (ms)"),
            lang,
            is_dark,
        );

        let (c, r) = reset_row(
            ui,
            "rst_easing_mode",
            t.easing_mode == def.easing_mode,
            tr(lang, "缓动曲线", "Easing curve"),
            lang,
            is_dark,
            |ui| {
                let mut changed = false;
                egui::ComboBox::from_id_salt("combo_easing_mode")
                    .selected_text(format!("{:?}", t.easing_mode))
                    .show_ui(ui, |ui| {
                        for m in EasingMode::all() {
                            changed |= ui
                                .selectable_value(&mut t.easing_mode, *m, format!("{m:?}"))
                                .changed();
                        }
                    });
                changed
            },
        );
        if r {
            t.easing_mode = def.easing_mode;
            changed = true;
        } else {
            changed |= c;
        }

        let (c, r) = reset_row(
            ui,
            "rst_child_color_mode_hover",
            t.child_color_mode_hover == def.child_color_mode_hover,
            tr(lang, "子项悬停取色", "Hover color mode"),
            lang,
            is_dark,
            |ui| {
                let mut changed = false;
                egui::ComboBox::from_id_salt("combo_child_hover_mode")
                    .selected_text(format!("{:?}", t.child_color_mode_hover))
                    .show_ui(ui, |ui| {
                        for m in [ColorMode::Fixed, ColorMode::Auto, ColorMode::Parent] {
                            changed |= ui
                                .selectable_value(&mut t.child_color_mode_hover, m, format!("{m:?}"))
                                .changed();
                        }
                    });
                changed
            },
        );
        if r {
            t.child_color_mode_hover = def.child_color_mode_hover;
            changed = true;
        } else {
            changed |= c;
        }

        if changed {
            self.config.active_preset = "Custom".to_string();
            self.config.theme.name = "Custom".to_string();
            self.mark_dirty();
        }
    }

    fn draw_behavior_inspector(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
        let def_g = halomenu_core::GestureSettings::default();
        let g = &mut self.config.gesture;
        let b = &mut self.config.behavior;
        let mut changed = false;

        ui.heading(tr(lang, "手势阈值", "Gesture thresholds"));
        g.min_stroke_angle = 22.0;
        g.jitter_threshold = 8.0;
        changed |= reset_f64_slider_row(
            ui,
            "rst_min_stroke_length",
            &mut g.min_stroke_length,
            40.0..=480.0,
            def_g.min_stroke_length,
            tr(lang, "最小划动距离 (px)", "Min stroke length (px)"),
            lang,
            is_dark,
        );
        changed |= reset_u64_slider_row(
            ui,
            "rst_selection_timeout_ms",
            &mut g.selection_timeout_ms,
            0..=500,
            def_g.selection_timeout_ms,
            tr(lang, "停顿触发延迟 (ms)", "Selection delay (ms)"),
            lang,
            is_dark,
        );

        ui.separator();
        ui.heading(tr(lang, "行为选项", "Behavior"));
        b.display_timeout_ms = 0;
        b.desktop_rmb_hold_ms = 0;

        #[cfg(target_os = "linux")]
        {
            let mut next_autostart = self.autostart_enabled;
            let resp = ui.checkbox(
                &mut next_autostart,
                tr(lang, "开机自启", "Launch at login"),
            );
            if resp.changed() {
                match halomenu_core::actions::set_autostart_enabled(next_autostart) {
                    Ok(_) => {
                        self.autostart_enabled = next_autostart;
                        let msg = if next_autostart {
                            tr(lang, "已开启开机自启", "Autostart enabled")
                        } else {
                            tr(lang, "已关闭开机自启", "Autostart disabled")
                        };
                        self.config_io_status = Some((msg.to_string(), false));
                    }
                    Err(e) => {
                        let msg = if lang.is_en() {
                            format!("Autostart failed: {e}")
                        } else {
                            format!("设置开机自启失败：{e}")
                        };
                        self.config_io_status = Some((msg, true));
                    }
                }
            }
        }

        changed |= ui
            .checkbox(&mut b.hover_mode, tr(lang, "悬停自动触发", "Hover to trigger"))
            .changed();
        changed |= ui
            .checkbox(
                &mut b.notify_on_error,
                tr(lang, "动作失败/受限发送通知", "Notify on failed/unsupported action"),
            )
            .changed();
        changed |= ui
            .checkbox(
                &mut b.desktop_rmb_long_press,
                tr(
                    lang,
                    "桌面为空长按鼠标右键即可弹出",
                    "Right-click hold on empty desktop to open",
                ),
            )
            .changed();

        if changed {
            self.mark_dirty();
        }

        ui.separator();
        ui.heading(tr(lang, "配置备份", "Backup & Restore"));
        ui.add_space(2.0);
        let mut trigger_import = false;
        let mut trigger_export = false;
        ui.horizontal(|ui| {
            if ui
                .button(tr(lang, "导入配置…", "Import JSON…"))
                .clicked()
            {
                trigger_import = true;
            }
            if ui
                .button(tr(lang, "导出配置…", "Export JSON…"))
                .clicked()
            {
                trigger_export = true;
            }
        });
        if let Some((msg, is_err)) = &self.config_io_status {
            let col = if *is_err {
                if is_dark {
                    egui::Color32::from_rgb(248, 118, 118)
                } else {
                    egui::Color32::from_rgb(190, 48, 48)
                }
            } else if is_dark {
                egui::Color32::from_rgb(92, 214, 130)
            } else {
                egui::Color32::from_rgb(26, 138, 64)
            };
            ui.add_space(2.0);
            ui.colored_label(col, msg);
        }
        if trigger_import {
            let default_p = default_backup_path();
            match try_native_file_dialog(PathDialogMode::Import, &default_p, lang) {
                Ok(Some(path)) => self.import_config_from_path(Some(ui.ctx()), &path),
                Ok(None) => {}
                Err(()) => {
                    self.path_dialog_input = default_p;
                    self.path_dialog = Some(PathDialogMode::Import);
                }
            }
        } else if trigger_export {
            let default_p = default_backup_path();
            match try_native_file_dialog(PathDialogMode::Export, &default_p, lang) {
                Ok(Some(path)) => self.export_config_to_path(&path),
                Ok(None) => {}
                Err(()) => {
                    self.path_dialog_input = default_p;
                    self.path_dialog = Some(PathDialogMode::Export);
                }
            }
        }
    }
}

/// Draws a crisp clockwise `↻` vector reset icon button placed right after each value box.
/// Gray & inactive when at default; shows animated hover/press pill (matching 图三/图四) when modified.
fn reset_arrow_button(
    ui: &mut egui::Ui,
    id: &'static str,
    is_default: bool,
    lang: Language,
    is_dark: bool,
) -> bool {
    let sense = if is_default {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), sense);
    let ctx = ui.ctx();
    let hovered = resp.hovered() && !is_default;
    let down = resp.is_pointer_button_down_on() && !is_default;
    if hovered {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let hover_t = ctx.animate_bool(egui::Id::unique((id, "hover")), hovered);
    let down_t = ctx.animate_bool(egui::Id::unique((id, "down")), down);

    if hover_t > 0.01 || down_t > 0.01 {
        let (base_fill, active_fill, base_stroke) = if is_dark {
            (
                egui::Color32::from_rgba_unmultiplied(64, 70, 86, 0),
                egui::Color32::from_rgba_unmultiplied(78, 86, 106, 220),
                egui::Color32::from_rgba_unmultiplied(128, 138, 162, 165),
            )
        } else {
            (
                egui::Color32::from_rgba_unmultiplied(216, 219, 226, 0),
                egui::Color32::from_rgba_unmultiplied(206, 210, 218, 220),
                egui::Color32::from_rgba_unmultiplied(120, 126, 138, 155),
            )
        };
        let fill = lerp_color(
            lerp_color(base_fill, active_fill, hover_t * 0.85),
            active_fill,
            down_t,
        );
        let stroke_col = egui::Color32::from_rgba_unmultiplied(
            base_stroke.r(),
            base_stroke.g(),
            base_stroke.b(),
            (base_stroke.a() as f32 * hover_t.max(down_t)).round() as u8,
        );
        ui.painter().rect(
            rect,
            egui::CornerRadius::same(5),
            fill,
            egui::Stroke::new(1.0, stroke_col),
            egui::StrokeKind::Inside,
        );
    }

    let col = if is_default {
        if is_dark {
            egui::Color32::from_rgba_unmultiplied(168, 176, 192, 72)
        } else {
            egui::Color32::from_rgba_unmultiplied(110, 116, 128, 82)
        }
    } else {
        let idle = if is_dark {
            egui::Color32::from_rgb(196, 204, 220)
        } else {
            egui::Color32::from_rgb(76, 82, 94)
        };
        let hot = if is_dark {
            egui::Color32::from_rgb(245, 248, 255)
        } else {
            egui::Color32::from_rgb(24, 28, 36)
        };
        lerp_color(idle, hot, hover_t)
    };

    draw_cached_ui_icon(
        ctx,
        ui.painter(),
        "ui_tabler_reset_icon_tex",
        halomenu_render::UiIcon::Reset,
        rect.center(),
        14.0,
        col,
    );

    if !is_default {
        resp.on_hover_text(tr(lang, "恢复默认", "Reset to default"))
            .clicked()
    } else {
        false
    }
}

fn reset_row(
    ui: &mut egui::Ui,
    id: &'static str,
    is_default: bool,
    label: &str,
    lang: Language,
    is_dark: bool,
    add_widget: impl FnOnce(&mut egui::Ui) -> bool,
) -> (bool, bool) {
    let mut changed = false;
    let mut reset = false;
    ui.horizontal(|ui| {
        changed = add_widget(ui);
        reset = reset_arrow_button(ui, id, is_default, lang, is_dark);
        ui.label(label);
    });
    if reset {
        ui.data_mut(|d| d.remove_temp::<String>(egui::Id::unique((id, "num_buf"))));
    }
    (changed, reset)
}

fn format_num(val: f64, decimals: usize) -> String {
    format!("{val:.decimals$}")
}

/// Slider paired with a fixed-width numeric input that immediately clamps values
/// exceeding `max` (e.g. repeatedly typing `9` snaps straight to `max`).
fn clamped_slider_f64(
    ui: &mut egui::Ui,
    id: &'static str,
    val: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    decimals: usize,
) -> bool {
    let min = *range.start();
    let max = *range.end();
    let mut changed = false;

    let slider_resp = ui.add(
        egui::Slider::new(val, range)
            .show_value(false)
            .clamping(egui::SliderClamping::Always),
    );
    if slider_resp.changed() {
        if decimals == 0 {
            *val = val.round().clamp(min, max);
        }
        changed = true;
    }

    let buf_id = egui::Id::unique((id, "num_buf"));
    let edit_id = egui::Id::unique((id, "num_edit"));
    let is_focused = ui.memory(|m| m.has_focus(edit_id));
    let mut buf = if slider_resp.changed() || !is_focused {
        format_num(*val, decimals)
    } else {
        ui.data_mut(|d| {
            d.get_temp::<String>(buf_id)
                .unwrap_or_else(|| format_num(*val, decimals))
        })
    };

    // Drop typed digits/dots BEFORE TextEdit renders when already at `max` with no
    // active text selection, preventing any `480` <-> `4809` single-frame flicker.
    if is_focused && (*val - max).abs() <= 1e-6 {
        let has_selection = egui::TextEdit::load_state(ui.ctx(), edit_id)
            .and_then(|s| s.cursor.char_range())
            .is_some_and(|r| r.primary.index != r.secondary.index);
        if !has_selection {
            let max_str = format_num(max, decimals);
            if buf == max_str {
                ui.ctx().input_mut(|i| {
                    i.events.retain(|ev| match ev {
                        egui::Event::Text(text) => !text
                            .chars()
                            .all(|c| c.is_ascii_digit() || c == '.'),
                        _ => true,
                    });
                });
            }
        }
    }

    let edit_resp = ui.add_sized(
        [52.0, 22.0],
        egui::TextEdit::singleline(&mut buf)
            .id(edit_id)
            .align(egui::Align2::CENTER_CENTER),
    );

    let enter_pressed = edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if edit_resp.changed() {
        // Keep only digits and (when allowed) a single decimal point.
        let mut seen_dot = false;
        buf.retain(|ch| {
            if ch.is_ascii_digit() {
                true
            } else if decimals > 0 && ch == '.' && !seen_dot {
                seen_dot = true;
                true
            } else {
                false
            }
        });
        if let Ok(parsed) = buf.parse::<f64>() {
            if parsed > max {
                let prev = *val;
                *val = max;
                buf = format_num(max, decimals);
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                    let end = egui::text::CCursor::new(buf.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), edit_id);
                }
                if (prev - max).abs() > 1e-6 {
                    changed = true;
                }
            } else if parsed >= min {
                let next = if decimals == 0 {
                    parsed.round().clamp(min, max)
                } else {
                    parsed
                };
                if (*val - next).abs() > 1e-6 {
                    *val = next;
                    changed = true;
                }
            }
        }
    }

    if edit_resp.lost_focus() || enter_pressed {
        if let Ok(parsed) = buf.parse::<f64>() {
            let clamped = parsed.clamp(min, max);
            let next = if decimals == 0 {
                clamped.round()
            } else {
                clamped
            };
            if (*val - next).abs() > 1e-6 {
                *val = next;
                changed = true;
            }
        }
        ui.data_mut(|d| d.remove_temp::<String>(buf_id));
    } else if edit_resp.has_focus() {
        ui.data_mut(|d| d.insert_temp(buf_id, buf));
    } else {
        ui.data_mut(|d| d.remove_temp::<String>(buf_id));
    }

    changed
}

#[allow(clippy::too_many_arguments)]
fn reset_f32_slider_row(
    ui: &mut egui::Ui,
    id: &'static str,
    val: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default_val: f32,
    label: &str,
    lang: Language,
    is_dark: bool,
) -> bool {
    let decimals = if (*range.end() - *range.start()) <= 2.0 {
        2
    } else if matches!(
        id,
        "rst_wedge_inner_radius" | "rst_wedge_width" | "rst_child_offset"
    ) {
        0
    } else {
        1
    };
    let is_default = (*val - default_val).abs() < 1e-3;
    let (changed, reset) = reset_row(ui, id, is_default, label, lang, is_dark, |ui| {
        let mut f = *val as f64;
        let drange = (*range.start() as f64)..=(*range.end() as f64);
        let c = clamped_slider_f64(ui, id, &mut f, drange, decimals);
        if c {
            *val = f as f32;
        }
        c
    });
    if reset {
        *val = default_val;
        true
    } else {
        changed
    }
}

#[allow(clippy::too_many_arguments)]
fn reset_f64_slider_row(
    ui: &mut egui::Ui,
    id: &'static str,
    val: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    default_val: f64,
    label: &str,
    lang: Language,
    is_dark: bool,
) -> bool {
    let is_default = (*val - default_val).abs() < 1e-3;
    let (changed, reset) = reset_row(ui, id, is_default, label, lang, is_dark, |ui| {
        clamped_slider_f64(ui, id, val, range, 0)
    });
    if reset {
        *val = default_val;
        true
    } else {
        changed
    }
}

#[allow(clippy::too_many_arguments)]
fn reset_u64_slider_row(
    ui: &mut egui::Ui,
    id: &'static str,
    val: &mut u64,
    range: std::ops::RangeInclusive<u64>,
    default_val: u64,
    label: &str,
    lang: Language,
    is_dark: bool,
) -> bool {
    let is_default = *val == default_val;
    let (changed, reset) = reset_row(ui, id, is_default, label, lang, is_dark, |ui| {
        let mut f = *val as f64;
        let drange = (*range.start() as f64)..=(*range.end() as f64);
        let c = clamped_slider_f64(ui, id, &mut f, drange, 0);
        if c {
            *val = f.round() as u64;
        }
        c
    });
    if reset {
        *val = default_val;
        true
    } else {
        changed
    }
}

/// Shared smooth-sliding 2-option segmented capsule toggle matching the editor card style.
fn draw_segmented_toggle(
    ui: &mut egui::Ui,
    id_prefix: &'static str,
    width: f32,
    left_label: &str,
    right_label: &str,
    is_right_active: bool,
    is_dark: bool,
) -> Option<bool> {
    let total_size = egui::vec2(width, 24.0);
    let (track_rect, _) = ui.allocate_exact_size(total_size, egui::Sense::hover());
    let half_w = total_size.x * 0.5;
    let left_rect = egui::Rect::from_min_size(track_rect.min, egui::vec2(half_w, total_size.y));
    let right_rect = egui::Rect::from_min_size(
        egui::pos2(track_rect.min.x + half_w, track_rect.min.y),
        egui::vec2(half_w, total_size.y),
    );

    let left_resp = ui.interact(
        left_rect,
        egui::Id::unique((id_prefix, "left")),
        egui::Sense::click(),
    );
    let right_resp = ui.interact(
        right_rect,
        egui::Id::unique((id_prefix, "right")),
        egui::Sense::click(),
    );
    if left_resp.hovered() || right_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let mut next_right = None;
    if left_resp.clicked() && is_right_active {
        next_right = Some(false);
    } else if right_resp.clicked() && !is_right_active {
        next_right = Some(true);
    }

    let slide_t = ui
        .ctx()
        .animate_bool(egui::Id::unique((id_prefix, "slide")), is_right_active);

    let (track_bg, track_border, pill_bg, pill_border, active_fg, inactive_fg, hover_fg) =
        if is_dark {
            (
                egui::Color32::from_rgb(30, 33, 41),
                egui::Color32::from_rgb(56, 61, 74),
                egui::Color32::from_rgb(62, 68, 84),
                egui::Color32::from_rgb(88, 96, 118),
                egui::Color32::from_rgb(242, 244, 248),
                egui::Color32::from_rgb(154, 160, 174),
                egui::Color32::from_rgb(206, 212, 224),
            )
        } else {
            (
                egui::Color32::from_rgb(232, 234, 238),
                egui::Color32::from_rgb(212, 216, 224),
                egui::Color32::from_rgb(255, 255, 255),
                egui::Color32::from_rgb(206, 210, 218),
                egui::Color32::from_rgb(28, 32, 42),
                egui::Color32::from_rgb(112, 118, 130),
                egui::Color32::from_rgb(60, 66, 78),
            )
        };

    let painter = ui.painter();
    painter.rect(
        track_rect,
        egui::CornerRadius::same(7),
        track_bg,
        egui::Stroke::new(1.0, track_border),
        egui::StrokeKind::Inside,
    );

    let pad = 2.0;
    let pill_w = half_w - pad;
    let pill_x = track_rect.min.x + pad + (half_w - pad) * slide_t;
    let pill_rect = egui::Rect::from_min_max(
        egui::pos2(pill_x, track_rect.min.y + pad),
        egui::pos2(pill_x + pill_w, track_rect.max.y - pad),
    );
    painter.rect(
        pill_rect,
        egui::CornerRadius::same(5),
        pill_bg,
        egui::Stroke::new(1.0, pill_border),
        egui::StrokeKind::Inside,
    );

    let left_col = if !is_right_active {
        active_fg
    } else if left_resp.hovered() {
        hover_fg
    } else {
        inactive_fg
    };
    let right_col = if is_right_active {
        active_fg
    } else if right_resp.hovered() {
        hover_fg
    } else {
        inactive_fg
    };
    let font = egui::FontId::proportional(12.0);
    painter.text(
        left_rect.center(),
        egui::Align2::CENTER_CENTER,
        left_label,
        font.clone(),
        left_col,
    );
    painter.text(
        right_rect.center(),
        egui::Align2::CENTER_CENTER,
        right_label,
        font,
        right_col,
    );

    next_right
}

fn draw_language_toggle(ui: &mut egui::Ui, lang: &mut Language, is_dark: bool) -> bool {
    if let Some(is_en) = draw_segmented_toggle(
        ui,
        "lang_seg",
        82.0,
        "中文",
        "EN",
        *lang == Language::En,
        is_dark,
    ) {
        *lang = if is_en { Language::En } else { Language::Zh };
        return true;
    }
    false
}

fn draw_icon_thumb_or_placeholder(
    ui: &mut egui::Ui,
    thumb: Option<&egui::TextureHandle>,
    side: f32,
) {
    if let Some(tex) = thumb {
        ui.add(egui::Image::new(tex).fit_to_exact_size(egui::vec2(side, side)));
    } else {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(5),
            egui::Stroke::new(1.0, egui::Color32::from_gray(140)),
            egui::StrokeKind::Inside,
        );
    }
}

fn draw_icon_edit_row(
    ui: &mut egui::Ui,
    lang: Language,
    thumb: Option<&egui::TextureHandle>,
    icon: &mut String,
    changed: &mut bool,
    open_picker: &mut bool,
) {
    ui.add_space(6.0);
    ui.label(tr(
        lang,
        "图标（主题名 / 名-#rrggbb / 路径 / Emoji）",
        "Icon (theme name / name-#rrggbb / path / emoji)",
    ));
    ui.horizontal(|ui| {
        draw_icon_thumb_or_placeholder(ui, thumb, 26.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr(lang, "选择图标", "Pick icon")).clicked() {
                *open_picker = true;
            }
            if ui
                .add_sized(
                    [ui.available_width().max(80.0), 24.0],
                    egui::TextEdit::singleline(icon),
                )
                .changed()
            {
                *changed = true;
            }
        });
    });
}

fn maybe_auto_detect_icon(item: &mut MenuItemConfig) {
    if (item.icon.trim().is_empty() || item.icon == "application-x-executable-symbolic-#48c")
        && let Some(detected) = detect_icon_for_command(&item.data)
    {
        item.icon = detected;
    }
}

fn edit_rgba(ui: &mut egui::Ui, label: &str, color: &mut Rgba) -> bool {
    let mut arr = [
        color.r.clamp(0.0, 1.0),
        color.g.clamp(0.0, 1.0),
        color.b.clamp(0.0, 1.0),
        color.a.clamp(0.0, 1.0),
    ];
    let mut changed = false;
    ui.horizontal(|ui| {
        if ui.color_edit_button_rgba_unmultiplied(&mut arr).changed() {
            *color = Rgba::new(arr[0], arr[1], arr[2], arr[3]);
            changed = true;
        }
        ui.label(label);
    });
    changed
}

impl eframe::App for EditorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        egui::Panel::right("right_panel")
            .resizable(false)
            .exact_size(340.0)
            .show(ui, |ui| {
                self.draw_inspector_panel(&ctx, ui);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let avail = ui.available_size();
            let (stage_rect, stage_resp) =
                ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
            paint_preview_backdrop(ui.painter(), stage_rect, self.backdrop);
            if self.show_polar_guides {
                paint_polar_guides(ui.painter(), stage_rect, self.backdrop);
            }

            let lang = self.config.language;
            let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
            let pill_bg = if is_dark {
                egui::Color32::from_rgba_unmultiplied(30, 32, 40, 215)
            } else {
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 220)
            };
            let pill_stroke = if is_dark {
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 28)
            } else {
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 22)
            };

            // Flush debounced edit bursts once the user stops typing/dragging.
            let now = Instant::now();
            if !ctx.input(|i| i.pointer.primary_down()) {
                self.flush_undo_burst(false, now);
            }
            if let Some(deadline) = self.undo_debounce_deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(now));
            }

            // Global Undo/Redo keyboard shortcuts (ignored while editing text fields).
            if !ctx.egui_wants_keyboard_input() {
                let (want_undo_key, want_redo_key) = ctx.input(|i| {
                    let ctrl = i.modifiers.command || i.modifiers.ctrl;
                    let undo = ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::Z);
                    let redo = (ctrl && i.modifiers.shift && i.key_pressed(egui::Key::Z))
                        || (ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::Y));
                    (undo, redo)
                });
                if want_undo_key {
                    self.undo(Some(&ctx));
                } else if want_redo_key {
                    self.redo(Some(&ctx));
                }
            }

            let can_undo =
                !self.undo_stack.is_empty() || self.config != self.committed_config;
            let can_redo = !self.redo_stack.is_empty();
            let mut want_undo = false;
            let mut want_redo = false;

            // Matching translucent Undo/Redo pill aligned flush at top-left of the preview canvas.
            let undo_resp = egui::Area::new(egui::Id::unique("canvas_floating_undo"))
                .fixed_pos(egui::pos2(stage_rect.min.x + 10.0, stage_rect.min.y + 10.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(pill_bg)
                        .stroke(egui::Stroke::new(1.0, pill_stroke))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if draw_pill_symbol_button(
                                    ui,
                                    "pill_btn_undo",
                                    false,
                                    can_undo,
                                    is_dark,
                                    tr(lang, "撤销 (Ctrl+Z)", "Undo (Ctrl+Z)"),
                                ) {
                                    want_undo = true;
                                }
                                ui.separator();
                                if draw_pill_symbol_button(
                                    ui,
                                    "pill_btn_redo",
                                    true,
                                    can_redo,
                                    is_dark,
                                    tr(lang, "重做 (Ctrl+Shift+Z)", "Redo (Ctrl+Shift+Z)"),
                                ) {
                                    want_redo = true;
                                }
                            });
                        });
                });
            let undo_pill_rect = undo_resp.response.rect;
            if want_undo {
                self.undo(Some(&ctx));
            } else if want_redo {
                self.redo(Some(&ctx));
            }

            // Translucent floating pill anchored at top-right of the preview canvas.
            let controls_resp = egui::Area::new(egui::Id::unique("canvas_floating_controls"))
                .pivot(egui::Align2::RIGHT_TOP)
                .fixed_pos(egui::pos2(stage_rect.max.x - 10.0, stage_rect.min.y + 10.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(pill_bg)
                        .stroke(egui::Stroke::new(1.0, pill_stroke))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if let Some(dark) = draw_segmented_toggle(
                                    ui,
                                    "backdrop_seg",
                                    86.0,
                                    PreviewBackdrop::LightDesktop.label_for(lang),
                                    PreviewBackdrop::DarkDesktop.label_for(lang),
                                    is_dark,
                                    is_dark,
                                ) {
                                    self.backdrop = if dark {
                                        PreviewBackdrop::DarkDesktop
                                    } else {
                                        PreviewBackdrop::LightDesktop
                                    };
                                    sync_egui_theme(&ctx, self.backdrop);
                                }
                                ui.separator();
                                ui.checkbox(
                                    &mut self.show_polar_guides,
                                    tr(lang, "角度辅助环", "Polar guides"),
                                );
                            });
                        });
                });
            let controls_pill_rect = controls_resp.response.rect;
            let ptr_over_nav_bar = ui
                .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()))
                .is_some_and(|p| controls_pill_rect.contains(p) || undo_pill_rect.contains(p));

            let now = Instant::now();
            let stage_w = stage_rect.width().round().max(280.0) as u32;
            let stage_h = stage_rect.height().round().max(260.0) as u32;
            self.ensure_preview_session(stage_w, stage_h);

            // Locate the fixed editor-only dashed '+' slot on the wheel ring BEFORE handling
            // wheel clicks so clicking '+' never leaks into the wheel session.
            let add_btn_geom = self.preview_session.as_ref().and_then(|session| {
                let active_path = session.path_indices();
                if !self.is_editable_custom_path(&active_path) {
                    return None;
                }
                let slot = session
                    .active_node()
                    .children
                    .iter()
                    .find(|c| c.data == ADD_SLOT_MARKER)?;
                let theme = session.theme();
                let s = theme.global_scale;
                let center = stage_rect.min
                    + egui::vec2(
                        session.active_center().x as f32,
                        session.active_center().y as f32,
                    );
                let off = halomenu_core::geometry::deg_to_offset(
                    slot.angle,
                    (theme.child_offset * s) as f64,
                );
                let pos = center + egui::vec2(off.x as f32, off.y as f32);
                let radius = (theme.child_size * 0.5 * s).clamp(18.0, 30.0);
                Some((pos, radius, active_path, true))
            });
            let ptr_over_add_btn = add_btn_geom.as_ref().is_some_and(|(pos, radius, _, _)| {
                ui.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()))
                    .is_some_and(|p| p.distance(*pos) <= *radius + 2.0)
            });

            // Handle interactive pointer events inside the preview canvas (no real app launches).
            let mut cmds = Vec::new();
            let dialog_open = self.pending_add_path.is_some()
                || self.icon_picker_open
                || self.app_picker_open
                || self.path_dialog.is_some();
            let menu_last_rect = self.context_menu.as_ref().and_then(|m| m.last_rect);
            let modal_open =
                dialog_open || self.context_menu.is_some() || ptr_over_add_btn || ptr_over_nav_bar;
            let primary_down = !modal_open && ui.input(|i| i.pointer.primary_down());
            let primary_pressed = !modal_open
                && stage_resp.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_pressed());
            let primary_released = !modal_open && ui.input(|i| i.pointer.primary_released());
            let secondary_clicked = !dialog_open
                && ui.input(|i| i.pointer.secondary_clicked())
                && ui.input(|i| {
                    i.pointer.interact_pos().is_some_and(|p| {
                        stage_rect.contains(p) && menu_last_rect.is_none_or(|r| !r.contains(p))
                    })
                });
            // Keep editor preview strictly click-only (never pass button_left into gesture state).
            let mods = halomenu_core::Modifiers::default();

            if !modal_open
                && let Some(pointer_pos) = stage_resp.hover_pos().or_else(|| {
                    if primary_down || primary_released {
                        ui.input(|i| i.pointer.interact_pos())
                            .filter(|p| stage_rect.contains(*p))
                    } else {
                        None
                    }
                })
            {
                let local = pointer_pos - stage_rect.min;
                let p = Point::new(local.x as f64, local.y as f64);

                if primary_pressed
                    && let Some(session) = self.preview_session.as_mut()
                {
                    cmds.extend(session.handle_event(InputEvent::ButtonDown {
                        button: MouseButton::Left,
                        pos: p,
                        mods,
                        now,
                    }));
                }

                if self.preview_last_pos.is_none_or(|prev| prev.dist(p) > 0.5) {
                    self.preview_last_pos = Some(p);
                    if let Some(session) = self.preview_session.as_mut() {
                        cmds.extend(session.handle_event(InputEvent::PointerMove {
                            pos: p,
                            mods,
                            now,
                        }));
                    }
                }

                if primary_released
                    && let Some(session) = self.preview_session.as_mut()
                {
                    let prev_path = session.path_indices();
                    let clicked_target = session.hover();
                    cmds.extend(session.handle_event(InputEvent::ButtonUp {
                        button: MouseButton::Left,
                        pos: p,
                        mods: Default::default(),
                        now,
                    }));
                    let new_path = session.path_indices();
                    if new_path != prev_path {
                        if self.is_editable_custom_path(&new_path) {
                            self.nav_path = new_path;
                            self.selected_item = None;
                            self.tab = InspectorTab::Item;
                            self.context_menu = None;
                        } else if let Some((parent_path, child_idx)) =
                            self.deepest_editable_ancestor(&new_path)
                        {
                            // Entered a dynamic submenu (e.g. `系统设置` / `应用列表` / nested category):
                            // keep the inspector focused on the editable submenu item itself.
                            self.nav_path = parent_path;
                            self.selected_item = Some(child_idx);
                            self.tab = InspectorTab::Item;
                            self.context_menu = None;
                        }
                    } else if new_path == prev_path && self.is_editable_custom_path(&prev_path) {
                        match clicked_target {
                            halomenu_core::HoverTarget::Child(idx)
                                if self
                                    .editable_children_at(&prev_path)
                                    .is_some_and(|c| idx < c.len()) =>
                            {
                                self.nav_path = prev_path;
                                self.selected_item = Some(idx);
                                self.tab = InspectorTab::Item;
                            }
                            halomenu_core::HoverTarget::Center => {
                                self.nav_path = prev_path;
                                self.selected_item = None;
                                self.tab = InspectorTab::Item;
                            }
                            _ => {}
                        }
                    }
                }
            } else if !modal_open && self.preview_last_pos.is_some() && !primary_down {
                self.preview_last_pos = None;
                let center = Point::new(stage_w as f64 * 0.5, stage_h as f64 * 0.5);
                if let Some(session) = self.preview_session.as_mut() {
                    cmds.extend(session.handle_event(InputEvent::PointerMove {
                        pos: center,
                        mods: Default::default(),
                        now,
                    }));
                }
            }

            // Right-clicking an editable wheel item opens the integrated context menu
            // (edit / enter submenu / move up / move down / delete). Right-clicking empty
            // space steps back one level.
            let mut context_menu_opened_this_frame = false;
            if secondary_clicked
                && let Some(ptr_pos) = ui
                    .input(|i| i.pointer.interact_pos())
                    .filter(|p| stage_rect.contains(*p))
            {
                let local = ptr_pos - stage_rect.min;
                let p = Point::new(local.x as f64, local.y as f64);
                let mut hit_target = None;
                let mut cur_path = Vec::new();
                if let Some(session) = self.preview_session.as_mut() {
                    cmds.extend(session.handle_event(InputEvent::PointerMove {
                        pos: p,
                        mods: Default::default(),
                        now,
                    }));
                    hit_target = Some(session.hover());
                    cur_path = session.path_indices();
                }

                match hit_target {
                    Some(halomenu_core::HoverTarget::Center) => {
                        if self.is_editable_custom_path(&cur_path) {
                            self.nav_path = cur_path.clone();
                            self.selected_item = None;
                            self.tab = InspectorTab::Item;
                            self.context_menu = Some(WheelContextMenu {
                                pos: ptr_pos,
                                path: cur_path,
                                target: WheelMenuTarget::Center,
                                last_rect: None,
                            });
                            context_menu_opened_this_frame = true;
                        } else {
                            self.context_menu = None;
                            self.step_back_preview();
                        }
                    }
                    Some(halomenu_core::HoverTarget::Child(idx)) => {
                        if let Some(list) = self.editable_children_at(&cur_path) {
                            if idx < list.len() {
                                self.nav_path = cur_path.clone();
                                self.selected_item = Some(idx);
                                self.tab = InspectorTab::Item;
                                self.context_menu = Some(WheelContextMenu {
                                    pos: ptr_pos,
                                    path: cur_path,
                                    target: WheelMenuTarget::Child(idx),
                                    last_rect: None,
                                });
                                context_menu_opened_this_frame = true;
                            } else {
                                self.context_menu = None;
                            }
                        } else {
                            self.context_menu = None;
                        }
                    }
                    _ => {
                        self.context_menu = None;
                        self.step_back_preview();
                    }
                }
            }

            // Advance Marking-Mode pause timer inside the preview session.
            if let Some(session) = self.preview_session.as_mut()
                && session.next_deadline().is_some_and(|d| now >= d)
            {
                cmds.extend(session.handle_event(InputEvent::Tick { now }));
            }

            if !cmds.is_empty() {
                self.process_preview_commands(cmds);
            }

            // Also sync nav_path & selected_item if a Marking-Mode drag entered any submenu.
            if let Some(session) = self.preview_session.as_ref() {
                let path = session.path_indices();
                if path != self.nav_path {
                    if self.is_editable_custom_path(&path) {
                        self.nav_path = path;
                        self.selected_item = None;
                        self.tab = InspectorTab::Item;
                    } else if let Some((parent_path, child_idx)) =
                        self.deepest_editable_ancestor(&path)
                        && (self.nav_path != parent_path || self.selected_item != Some(child_idx))
                    {
                        self.nav_path = parent_path;
                        self.selected_item = Some(child_idx);
                        self.tab = InspectorTab::Item;
                    }
                }
            }

            let ppp = ctx.pixels_per_point().max(1.0);
            let phys_w = (self.preview_stage_size.0 as f32 * ppp).round().max(1.0) as u32;
            let phys_h = (self.preview_stage_size.1 as f32 * ppp).round().max(1.0) as u32;
            let phys_mismatch = self
                .preview_pixmap
                .as_ref()
                .is_none_or(|p| p.width() != phys_w || p.height() != phys_h);
            let animating = self.renderer.is_animating(now);
            if self.preview_frame_dirty || self.preview_tex.is_none() || phys_mismatch || animating
            {
                self.render_preview_frame(&ctx, now);
            }

            if let Some(tex) = &self.preview_tex {
                ui.painter().image(
                    tex.id(),
                    stage_rect,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }

            // Editor-only dashed-circle '+' slot rendered directly over its fixed ring position.
            let mut add_menu_opened_this_frame = false;
            if !self.icon_picker_open
                && !self.app_picker_open
                && self.context_menu.is_none()
                && let Some((pos, radius, target_path, _)) = add_btn_geom.clone()
            {
                let btn_rect = egui::Rect::from_center_size(pos, egui::Vec2::splat(radius * 2.0));
                let resp = ui
                    .interact(
                        btn_rect,
                        egui::Id::unique("editor_floating_add_btn"),
                        egui::Sense::click(),
                    )
                    .on_hover_text(tr(
                        lang,
                        "添加新动作（位置固定，不参与换位）",
                        "Add a new action (fixed slot)",
                    ));
                let hovered = resp.hovered() || self.pending_add_path.is_some();
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
                paint_dashed_add_button(
                    ui.painter(),
                    pos,
                    radius,
                    hovered,
                    is_dark,
                    None,
                );
                if resp.clicked() {
                    if self.pending_add_path.is_some() {
                        self.pending_add_path = None;
                    } else {
                        self.pending_add_path = Some(target_path);
                        add_menu_opened_this_frame = true;
                    }
                }
            }

            if self.context_menu.is_some() {
                self.draw_wheel_context_menu(&ctx, context_menu_opened_this_frame);
            }

            // Keep animating smoothly while transitions or gesture timers are active.
            if self.renderer.is_animating(now) {
                ctx.request_repaint();
            } else if let Some(deadline) = self
                .preview_session
                .as_ref()
                .and_then(|s| s.next_deadline())
            {
                let wait = deadline.saturating_duration_since(now);
                ctx.request_repaint_after(wait);
            }

            // Compact vertical popup menu anchored directly below the dashed '+' circle.
            if let Some(target_path) = self.pending_add_path.clone() {
                let popup_w = 112.0;
                let anchor_pos = add_btn_geom
                    .as_ref()
                    .map_or(stage_rect.center(), |(pos, radius, _, _)| {
                        egui::pos2(pos.x - popup_w * 0.5, pos.y + radius + 8.0)
                    });

                let mut add_action = false;
                let mut cancel = false;
                let area_resp = egui::Area::new(egui::Id::unique("add_item_popup"))
                    .fixed_pos(anchor_pos)
                    .constrain_to(ctx.content_rect())
                    .order(egui::Order::Foreground)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_min_width(popup_w);
                            ui.vertical_centered_justified(|ui| {
                                if ui.button(tr(lang, "新动作", "New action")).clicked() {
                                    add_action = true;
                                }
                                if ui.button(tr(lang, "取消", "Cancel")).clicked() {
                                    cancel = true;
                                }
                            });
                        });
                    });

                let popup_rect = area_resp.response.rect;
                let over_add_btn = add_btn_geom
                    .as_ref()
                    .is_some_and(|(pos, radius, _, _)| {
                        ctx.input(|i| i.pointer.interact_pos())
                            .is_some_and(|p| p.distance(*pos) <= *radius + 2.0)
                    });
                if !add_menu_opened_this_frame && !cancel && !add_action {
                    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                    let click_outside = ctx.input(|i| {
                        (i.pointer.primary_pressed() || i.pointer.secondary_pressed())
                            && i.pointer
                                .interact_pos()
                                .is_some_and(|p| !popup_rect.contains(p))
                    });
                    if esc || (click_outside && !over_add_btn) {
                        cancel = true;
                    }
                }

                if cancel {
                    self.pending_add_path = None;
                } else if add_action {
                    self.pending_add_path = None;
                    self.add_item_at_path(target_path);
                }
            }

            if self.icon_picker_open {
                self.draw_icon_picker_window(&ctx);
            }
            if self.app_picker_open {
                self.draw_app_picker_window(&ctx);
            }
            if self.path_dialog.is_some() {
                self.draw_path_dialog_window(&ctx);
            }
        });
    }
}

fn default_backup_path() -> String {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        PathBuf::from(home)
            .join("halomenu-config.json")
            .to_string_lossy()
            .into_owned()
    } else {
        "halomenu-config.json".to_string()
    }
}

/// Uses the host OS's native file picker if available without pulling extra GUI crates.
/// Returns `Err(())` when no native tool is installed so the editor falls back to a path dialog.
fn try_native_file_dialog(
    mode: PathDialogMode,
    default_path: &str,
    lang: Language,
) -> Result<Option<PathBuf>, ()> {
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        let title = match mode {
            PathDialogMode::Import => tr(lang, "导入 HaloMenu 配置", "Import HaloMenu Config"),
            PathDialogMode::Export => tr(lang, "导出 HaloMenu 配置", "Export HaloMenu Config"),
        };
        if halomenu_core::actions::command_exists("zenity") {
            let mut cmd = Command::new("zenity");
            cmd.args([
                "--file-selection",
                "--title",
                title,
                "--file-filter=JSON | *.json",
                "--filename",
                default_path,
            ]);
            if mode == PathDialogMode::Export {
                cmd.args(["--save", "--confirm-overwrite"]);
            }
            if let Ok(out) = cmd.output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                return Ok(None);
            }
        }
        if halomenu_core::actions::command_exists("kdialog") {
            let mut cmd = Command::new("kdialog");
            match mode {
                PathDialogMode::Import => {
                    cmd.args(["--getopenfilename", default_path, "*.json | JSON"]);
                }
                PathDialogMode::Export => {
                    cmd.args(["--getsavefilename", default_path, "*.json | JSON"]);
                }
            }
            cmd.args(["--title", title]);
            if let Ok(out) = cmd.output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                return Ok(None);
            }
        }
        Err(())
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (mode, default_path, lang);
        Err(())
    }
    #[cfg(target_os = "windows")]
    {
        let _ = (mode, default_path, lang);
        Err(())
    }
}

fn draw_cached_ui_icon(
    ctx: &egui::Context,
    painter: &egui::Painter,
    id_key: &'static str,
    icon: halomenu_render::UiIcon,
    center: egui::Pos2,
    size: f32,
    tint: egui::Color32,
) {
    let tex_id = egui::Id::unique(id_key);
    let tex: Option<egui::TextureHandle> = ctx
        .data(|d| d.get_temp::<egui::TextureHandle>(tex_id))
        .or_else(|| {
            let sz = 48u32;
            let rgba = halomenu_render::render_ui_icon_rgba(icon, sz)?;
            let img = egui::ColorImage::from_rgba_unmultiplied([sz as usize, sz as usize], &rgba);
            let handle = ctx.load_texture(id_key, img, egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(tex_id, handle.clone()));
            Some(handle)
        });
    if let Some(t) = tex {
        let ir = egui::Rect::from_center_size(center, egui::vec2(size, size));
        painter.image(
            t.id(),
            ir,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            tint,
        );
    }
}

/// Crisp hover-animated Tabler Icons Undo/Redo button (`is_redo = false` -> `arrow-back-up`,
/// `true` -> `arrow-forward-up`).
fn draw_pill_symbol_button(
    ui: &mut egui::Ui,
    id: &'static str,
    is_redo: bool,
    enabled: bool,
    is_dark: bool,
    tooltip: &str,
) -> bool {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 24.0), sense);
    let ctx = ui.ctx();
    let hovered = enabled && resp.hovered();
    let down = enabled && resp.is_pointer_button_down_on();
    if hovered {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let hover_t = ctx.animate_bool(egui::Id::unique((id, "hover")), hovered);
    let down_t = ctx.animate_bool(egui::Id::unique((id, "down")), down);
    if hover_t > 0.01 || down_t > 0.01 {
        let (base_fill, active_fill, stroke_rgb) = if is_dark {
            (
                egui::Color32::from_rgba_unmultiplied(64, 70, 86, 0),
                egui::Color32::from_rgba_unmultiplied(78, 86, 106, 220),
                (128, 138, 162, 160),
            )
        } else {
            (
                egui::Color32::from_rgba_unmultiplied(216, 219, 226, 0),
                egui::Color32::from_rgba_unmultiplied(206, 210, 218, 220),
                (120, 126, 138, 150),
            )
        };
        let fill = lerp_color(
            lerp_color(base_fill, active_fill, hover_t * 0.85),
            active_fill,
            down_t,
        );
        let stroke_col = egui::Color32::from_rgba_unmultiplied(
            stroke_rgb.0,
            stroke_rgb.1,
            stroke_rgb.2,
            (stroke_rgb.3 as f32 * hover_t.max(down_t)).round() as u8,
        );
        ui.painter().rect(
            rect,
            egui::CornerRadius::same(5),
            fill,
            egui::Stroke::new(1.0, stroke_col),
            egui::StrokeKind::Inside,
        );
    }

    let fg = if !enabled {
        if is_dark {
            egui::Color32::from_rgba_unmultiplied(168, 176, 192, 72)
        } else {
            egui::Color32::from_rgba_unmultiplied(110, 116, 128, 82)
        }
    } else {
        let idle = if is_dark {
            egui::Color32::from_rgb(206, 214, 228)
        } else {
            egui::Color32::from_rgb(64, 70, 82)
        };
        let hot = if is_dark {
            egui::Color32::from_rgb(245, 248, 255)
        } else {
            egui::Color32::from_rgb(24, 28, 36)
        };
        lerp_color(idle, hot, hover_t)
    };
    let (icon, id_key) = if is_redo {
        (halomenu_render::UiIcon::Redo, "ui_tabler_redo_icon_tex")
    } else {
        (halomenu_render::UiIcon::Undo, "ui_tabler_undo_icon_tex")
    };
    draw_cached_ui_icon(ctx, ui.painter(), id_key, icon, rect.center(), 16.0, fg);

    if enabled {
        resp.on_hover_text(tooltip).clicked()
    } else {
        false
    }
}

impl EditorApp {
    fn draw_path_dialog_window(&mut self, ctx: &egui::Context) {
        let Some(mode) = self.path_dialog else {
            return;
        };
        let lang = self.config.language;
        let title = match mode {
            PathDialogMode::Import => tr(lang, "导入配置 (JSON)", "Import Config (JSON)"),
            PathDialogMode::Export => tr(lang, "导出配置 (JSON)", "Export Config (JSON)"),
        };
        let action_label = match mode {
            PathDialogMode::Import => tr(lang, "导入", "Import"),
            PathDialogMode::Export => tr(lang, "导出", "Export"),
        };

        let mut open = true;
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new(title)
            .id(egui::Id::unique("config_path_dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(tr(lang, "文件路径 (.json)", "File path (.json)"));
                let resp = ui.add_sized(
                    [ui.available_width(), 26.0],
                    egui::TextEdit::singleline(&mut self.path_dialog_input),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(action_label).clicked() {
                            submit = true;
                        }
                        if ui.button(tr(lang, "取消", "Cancel")).clicked() {
                            cancel = true;
                        }
                    });
                });
            });

        if submit {
            let trimmed = self.path_dialog_input.trim();
            if !trimmed.is_empty() {
                let path = PathBuf::from(trimmed);
                match mode {
                    PathDialogMode::Import => self.import_config_from_path(Some(ctx), &path),
                    PathDialogMode::Export => self.export_config_to_path(&path),
                }
            }
            self.path_dialog = None;
        } else if !open || cancel {
            self.path_dialog = None;
        }
    }

    fn draw_app_picker_window(&mut self, ctx: &egui::Context) {
        let Some(sel_idx) = self.selected_item else {
            self.app_picker_open = false;
            return;
        };
        let Some(current_cmd) = self
            .current_children()
            .and_then(|c| c.get(sel_idx))
            .map(|it| it.data.trim().to_string())
        else {
            self.app_picker_open = false;
            return;
        };

        if self.installed_apps.is_none() {
            self.installed_apps = Some(list_installed_apps());
        }

        let query = self.app_picker_search.trim().to_lowercase();
        let filtered: Vec<DesktopApp> = self
            .installed_apps
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|app| {
                if query.is_empty() {
                    return true;
                }
                app.name.to_lowercase().contains(&query)
                    || app.exec.to_lowercase().contains(&query)
                    || app.categories.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let mut chosen: Option<DesktopApp> = None;
        let mut want_refresh = false;
        let mut close_now = false;
        let mut open = self.app_picker_open;
        let focus_search = self.app_picker_focus_search;
        self.app_picker_focus_search = false;

        let mut row_thumbs: Vec<Option<egui::TextureHandle>> = Vec::with_capacity(filtered.len());
        for app in &filtered {
            row_thumbs.push(self.load_icon_thumb(ctx, &app.icon, 28));
        }

        let lang = self.config.language;
        let win_title = tr(lang, "选择程序", "Choose Application");
        egui::Window::new(win_title)
            .id(egui::Id::unique("app_picker_window"))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(396.0);

                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(lang, "刷新", "Refresh")).clicked() {
                            want_refresh = true;
                        }
                        let resp = ui.add_sized(
                            [ui.available_width().max(120.0), 26.0],
                            egui::TextEdit::singleline(&mut self.app_picker_search).hint_text(tr(
                                lang,
                                "搜索程序名称或命令…",
                                "Search app name or command…",
                            )),
                        );
                        if focus_search {
                            resp.request_focus();
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            chosen = filtered.first().cloned();
                            if chosen.is_some() {
                                close_now = true;
                            }
                        }
                    });
                });

                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close_now = true;
                }

                ui.add_space(4.0);
                let count_text = if lang.is_en() {
                    format!("{} apps found (click to select)", filtered.len())
                } else {
                    format!("共 {} 个可运行程序（点击即选中）", filtered.len())
                };
                ui.weak(count_text);
                ui.separator();

                if filtered.is_empty() {
                    ui.add_space(16.0);
                    ui.weak(tr(lang, "未找到匹配的程序。", "No matching apps found."));
                    ui.add_space(16.0);
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("run_app_picker_scroll")
                        .max_height(360.0)
                        .show(ui, |ui| {
                            let visuals = ui.visuals().clone();
                            for (app, thumb) in filtered.iter().zip(row_thumbs.iter()) {
                                let launch = app.launch_command();
                                let is_selected = !current_cmd.is_empty()
                                    && (current_cmd == launch || current_cmd == app.exec);
                                let bg = if is_selected {
                                    visuals.selection.bg_fill.gamma_multiply(0.35)
                                } else {
                                    egui::Color32::TRANSPARENT
                                };
                                let stroke = if is_selected {
                                    visuals.selection.stroke
                                } else {
                                    egui::Stroke::NONE
                                };
                                let row = egui::Frame::new()
                                    .fill(bg)
                                    .stroke(stroke)
                                    .corner_radius(egui::CornerRadius::same(6))
                                    .inner_margin(egui::Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            if let Some(tex) = thumb {
                                                ui.add(
                                                    egui::Image::new(tex)
                                                        .fit_to_exact_size(egui::vec2(26.0, 26.0)),
                                                );
                                            } else {
                                                let (rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(26.0, 26.0),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().rect_stroke(
                                                    rect,
                                                    egui::CornerRadius::same(5),
                                                    egui::Stroke::new(
                                                        1.0,
                                                        egui::Color32::from_gray(140),
                                                    ),
                                                    egui::StrokeKind::Inside,
                                                );
                                            }
                                            ui.vertical(|ui| {
                                                let title = if app.terminal {
                                                    if lang.is_en() {
                                                        format!("{} (Terminal)", app.name)
                                                    } else {
                                                        format!("{}（终端）", app.name)
                                                    }
                                                } else {
                                                    app.name.clone()
                                                };
                                                ui.strong(title);
                                                let short_exec: String =
                                                    app.exec.chars().take(42).collect();
                                                let suffix = if app.exec.chars().count() > 42 {
                                                    "…"
                                                } else {
                                                    ""
                                                };
                                                ui.weak(format!("{short_exec}{suffix}"));
                                            });
                                        });
                                    })
                                    .response
                                    .interact(egui::Sense::click());
                                if row.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    ui.painter().rect_stroke(
                                        row.rect,
                                        egui::CornerRadius::same(6),
                                        egui::Stroke::new(
                                            1.0,
                                            visuals.widgets.hovered.bg_stroke.color,
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                if row.clicked() {
                                    chosen = Some(app.clone());
                                    close_now = true;
                                }
                            }
                        });
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(lang, "取消", "Cancel")).clicked() {
                            close_now = true;
                        }
                    });
                });
            });

        if want_refresh {
            self.installed_apps = Some(list_installed_apps());
        }
        if let Some(app) = chosen {
            let launch_cmd = app.launch_command();
            if let Some(list) = self.current_children_mut()
                && let Some(item) = list.get_mut(sel_idx)
            {
                item.name = app.name;
                item.icon = app.icon;
                item.data = launch_cmd;
                self.mark_dirty();
            }
        }
        if !open || close_now {
            self.app_picker_open = false;
        }
    }

    fn draw_icon_picker_window(&mut self, ctx: &egui::Context) {
        let sel_idx = self.selected_item;
        let current_icon = match sel_idx {
            Some(idx) => self
                .current_children()
                .and_then(|c| c.get(idx))
                .map(|it| it.icon.clone()),
            None => self
                .container_name_icon(&self.nav_path)
                .map(|(_, icon)| icon),
        };
        let Some(current_icon) = current_icon else {
            self.icon_picker_open = false;
            return;
        };

        let is_dark = matches!(self.backdrop, PreviewBackdrop::DarkDesktop);
        let (base_name, badge_rgba) = parse_badge_suffix(&current_icon);
        let base_owned = base_name.to_string();
        let active_badge_hex = current_icon
            .rsplit_once("-#")
            .map(|(_, hex)| format!("#{hex}"));

        let mut new_icon: Option<String> = None;
        let mut close_now = false;
        let mut open = self.icon_picker_open;

        let lang = self.config.language;
        egui::Window::new(tr(lang, "选择图标", "Choose Icon"))
            .id(egui::Id::unique("icon_picker_window"))
            .collapsible(false)
            .resizable(false)
            .default_width(390.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(366.0);

                // Preview header + live search.
                ui.horizontal(|ui| {
                    if let Some(tex) = self.load_icon_thumb(ctx, &current_icon, 44) {
                        ui.add(egui::Image::new(&tex).fit_to_exact_size(egui::vec2(38.0, 38.0)));
                    } else {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
                        ui.painter().rect_stroke(
                            r,
                            egui::CornerRadius::same(8),
                            egui::Stroke::new(1.0, egui::Color32::from_gray(130)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(&current_icon).monospace().size(11.5));
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.icon_picker_search)
                                    .hint_text(tr(
                                        lang,
                                        "搜索图标名称，如 star / lock / terminal / firefox",
                                        "Search icons, e.g. star / lock / terminal / firefox",
                                    ))
                                    .desired_width(ui.available_width()),
                            )
                            .changed()
                        {
                            self.icon_picker_page = 0;
                        }
                    });
                });

                ui.add_space(6.0);

                // Fly-Pie circular badge color row.
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr(lang, "圆形底色：", "Badge color:"));
                    for &(zh_label, en_label, hex) in FLYPIE_BADGE_COLORS {
                        let label = tr(lang, zh_label, en_label);
                        let col = Rgba::parse_css(hex)
                            .map_or(egui::Color32::from_rgb(107, 122, 255), |c| {
                                let [r, g, b, _] = c.to_u8_array();
                                egui::Color32::from_rgb(r, g, b)
                            });
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                        ui.painter().circle_filled(rect.center(), 8.0, col);
                        let is_active = active_badge_hex
                            .as_deref()
                            .is_some_and(|h| h.eq_ignore_ascii_case(hex));
                        if is_active {
                            let ring = if is_dark { egui::Color32::WHITE } else { egui::Color32::BLACK };
                            ui.painter().circle_stroke(rect.center(), 9.5, egui::Stroke::new(1.6, ring));
                        }
                        if resp.on_hover_text(format!("{label} ({hex})")).clicked() {
                            new_icon = Some(replace_icon_badge(&base_owned, Some(hex)));
                        }
                    }

                    // Custom RGB badge picker.
                    let mut rgb = badge_rgba.map_or([107, 122, 255], |c| {
                        let [r, g, b, _] = c.to_u8_array();
                        [r, g, b]
                    });
                    if ui
                        .color_edit_button_srgb(&mut rgb)
                        .on_hover_text(tr(lang, "自定义底色", "Custom color"))
                        .changed()
                    {
                        let hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                        new_icon = Some(replace_icon_badge(&base_owned, Some(&hex)));
                    }

                    if ui
                        .selectable_label(badge_rgba.is_none(), tr(lang, "无底色", "No badge"))
                        .on_hover_text(tr(
                            lang,
                            "透明圆框（隐藏外围深色圆形底框）",
                            "Transparent ring (hide outer dark circle)",
                        ))
                        .clicked()
                    {
                        new_icon = Some(replace_icon_badge(&base_owned, None));
                    }
                });

                ui.separator();

                ui.horizontal(|ui| {
                    let builtin_label = if lang.is_en() {
                        format!("Tabler ({})", EMBEDDED_ICON_NAMES.len())
                    } else {
                        format!("Tabler 图标 ({})", EMBEDDED_ICON_NAMES.len())
                    };
                    if ui
                        .selectable_value(
                            &mut self.icon_picker_tab,
                            IconPickerTab::BuiltIn,
                            builtin_label,
                        )
                        .clicked()
                    {
                        self.icon_picker_page = 0;
                    }
                    if ui
                        .selectable_value(
                            &mut self.icon_picker_tab,
                            IconPickerTab::System,
                            tr(lang, "系统图标", "System icons"),
                        )
                        .clicked()
                    {
                        self.icon_picker_page = 0;
                    }
                });
                ui.add_space(4.0);

                const PAGE_SIZE: usize = 84;
                let query = self.icon_picker_search.trim().to_lowercase();
                let all_matches: Vec<(String, bool)> = match self.icon_picker_tab {
                    IconPickerTab::BuiltIn => EMBEDDED_ICON_NAMES
                        .iter()
                        .filter(|n| query.is_empty() || n.to_lowercase().contains(&query))
                        .map(|n| ((*n).to_string(), true))
                        .collect(),
                    IconPickerTab::System => {
                        if self.system_icon_names.is_none() {
                            self.system_icon_names = Some(self.renderer.system_icon_names());
                        }
                        self.system_icon_names
                            .as_deref()
                            .unwrap_or(&[])
                            .iter()
                            .filter(|n| query.is_empty() || n.to_lowercase().contains(&query))
                            .map(|n| {
                                let is_sym = n.contains("-symbolic");
                                (n.clone(), is_sym)
                            })
                            .collect()
                    }
                };
                let total_matches = all_matches.len();
                let total_pages = total_matches.div_ceil(PAGE_SIZE).max(1);
                if self.icon_picker_page >= total_pages {
                    self.icon_picker_page = total_pages - 1;
                }
                let start = self.icon_picker_page * PAGE_SIZE;
                let end = (start + PAGE_SIZE).min(total_matches);
                let candidates = &all_matches[start..end];

                egui::ScrollArea::vertical()
                    .id_salt("icon_picker_grid_scroll")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        if candidates.is_empty() {
                            ui.weak(tr(lang, "未找到匹配的图标", "No matching icons"));
                            return;
                        }
                        let cols = 7;
                        let cell = 44.0;
                        let accent = egui::Color32::from_rgb(76, 142, 232);
                        let hover_bg = if is_dark {
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 14)
                        };
                        let active_bg = if is_dark {
                            egui::Color32::from_rgba_unmultiplied(76, 142, 232, 48)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(76, 142, 232, 34)
                        };

                        egui::Grid::new("icon_picker_grid")
                            .spacing([6.0, 6.0])
                            .show(ui, |ui| {
                                for (i, (stem, is_symbolic)) in candidates.iter().enumerate() {
                                    // Preview built-in & symbolic icons with the active badge color.
                                    let preview_spec = if *is_symbolic {
                                        replace_icon_badge(stem, active_badge_hex.as_deref())
                                    } else {
                                        stem.clone()
                                    };
                                    let tex = self.load_icon_thumb(ctx, &preview_spec, 36);
                                    let (rect, resp) =
                                        ui.allocate_exact_size(egui::vec2(cell, cell), egui::Sense::click());
                                    let selected = base_owned == *stem;
                                    if selected {
                                        ui.painter().rect_filled(rect, egui::CornerRadius::same(7), active_bg);
                                        ui.painter().rect_stroke(
                                            rect,
                                            egui::CornerRadius::same(7),
                                            egui::Stroke::new(1.5, accent),
                                            egui::StrokeKind::Inside,
                                        );
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(rect, egui::CornerRadius::same(7), hover_bg);
                                    }
                                    if let Some(t) = tex {
                                        let ir = egui::Rect::from_center_size(rect.center(), egui::vec2(30.0, 30.0));
                                        ui.painter().image(
                                            t.id(),
                                            ir,
                                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                                            egui::Color32::WHITE,
                                        );
                                    }
                                    let tip = resp.on_hover_text(stem);
                                    if tip.clicked() {
                                        new_icon = Some(preview_spec);
                                    }
                                    if tip.double_clicked() {
                                        close_now = true;
                                    }
                                    if (i + 1) % cols == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(self.icon_picker_page > 0, |ui| {
                        if ui.small_button(tr(lang, "上一页", "Prev")).clicked() {
                            self.icon_picker_page = self.icon_picker_page.saturating_sub(1);
                        }
                    });
                    let page_text = if lang.is_en() {
                        format!(
                            "Page {}/{} ({} total)",
                            self.icon_picker_page + 1,
                            total_pages,
                            total_matches
                        )
                    } else {
                        format!(
                            "第 {}/{} 页（共 {} 项）",
                            self.icon_picker_page + 1,
                            total_pages,
                            total_matches
                        )
                    };
                    ui.weak(page_text);
                    ui.add_enabled_ui(self.icon_picker_page + 1 < total_pages, |ui| {
                        if ui.small_button(tr(lang, "下一页", "Next")).clicked() {
                            self.icon_picker_page += 1;
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(lang, "完成", "Done")).clicked() {
                            close_now = true;
                        }
                    });
                });
            });

        if let Some(updated) = new_icon {
            match sel_idx {
                Some(idx) => {
                    if let Some(list) = self.current_children_mut()
                        && let Some(item) = list.get_mut(idx)
                    {
                        item.icon = updated;
                        self.mark_dirty();
                    }
                }
                None => {
                    let path = self.nav_path.clone();
                    if let Some((_, icon)) = self.container_name_icon_mut(&path) {
                        *icon = updated;
                        self.mark_dirty();
                    }
                }
            }
        }
        if !open || close_now {
            self.icon_picker_open = false;
        }
    }
}

fn replace_icon_badge(base_name: &str, hex: Option<&str>) -> String {
    let base = base_name.trim();
    match hex {
        Some(h) if !base.is_empty() => format!("{base}-{h}"),
        Some(h) => format!("tb-apps-{h}"),
        None => base.to_string(),
    }
}

fn paint_dashed_add_button(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    hovered: bool,
    is_dark: bool,
    caption: Option<&str>,
) {
    let (fill, ring_col, plus_col, caption_col) = if is_dark {
        if hovered {
            (
                egui::Color32::from_rgba_unmultiplied(72, 132, 232, 72),
                egui::Color32::from_rgba_unmultiplied(245, 248, 255, 235),
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 250),
                egui::Color32::from_rgba_unmultiplied(220, 228, 242, 220),
            )
        } else {
            (
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                egui::Color32::from_rgba_unmultiplied(220, 228, 242, 165),
                egui::Color32::from_rgba_unmultiplied(235, 240, 250, 220),
                egui::Color32::from_rgba_unmultiplied(190, 200, 220, 180),
            )
        }
    } else if hovered {
        (
            egui::Color32::from_rgba_unmultiplied(64, 120, 224, 38),
            egui::Color32::from_rgba_unmultiplied(54, 108, 210, 220),
            egui::Color32::from_rgba_unmultiplied(44, 96, 198, 245),
            egui::Color32::from_rgba_unmultiplied(54, 72, 104, 220),
        )
    } else {
        (
            egui::Color32::from_rgba_unmultiplied(100, 118, 152, 28),
            egui::Color32::from_rgba_unmultiplied(96, 114, 146, 175),
            egui::Color32::from_rgba_unmultiplied(72, 88, 118, 225),
            egui::Color32::from_rgba_unmultiplied(88, 104, 132, 185),
        )
    };

    painter.circle_filled(center, radius, fill);

    let segments = 12usize;
    let step = std::f32::consts::TAU / segments as f32;
    let arc_span = step * 0.54;
    let stroke = egui::Stroke::new(if hovered { 1.8 } else { 1.5 }, ring_col);
    for i in 0..segments {
        let a0 = i as f32 * step;
        let pts: Vec<egui::Pos2> = (0..=6)
            .map(|k| {
                let a = a0 + arc_span * (k as f32 / 6.0);
                egui::pos2(center.x + a.cos() * radius, center.y + a.sin() * radius)
            })
            .collect();
        painter.add(egui::Shape::line(pts, stroke));
    }

    let arm = radius * 0.36;
    let plus_stroke = egui::Stroke::new(if hovered { 2.3 } else { 1.9 }, plus_col);
    painter.line_segment(
        [egui::pos2(center.x - arm, center.y), egui::pos2(center.x + arm, center.y)],
        plus_stroke,
    );
    painter.line_segment(
        [egui::pos2(center.x, center.y - arm), egui::pos2(center.x, center.y + arm)],
        plus_stroke,
    );

    if let Some(text) = caption {
        painter.text(
            egui::pos2(center.x, center.y + radius + 12.0),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(11.5),
            caption_col,
        );
    }
}

fn cyclic_neighbor(idx: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (idx as isize + delta).rem_euclid(len as isize) as usize
}

/// Appends the editor-only fixed dashed '+' slot to every editable `CustomMenu`
/// container inside the cloned preview config **before** `resolve_menu()` computes angles.
/// Never saved to disk or shown on the runtime desktop popup.
fn append_editor_add_slots(children: &mut Vec<MenuItemConfig>, lang: Language) {
    for child in children.iter_mut() {
        if child.item_type == ItemType::CustomMenu {
            append_editor_add_slots(&mut child.children, lang);
        }
    }
    children.push(MenuItemConfig::action(
        tr(lang, "添加新项", "Add item"),
        "",
        ItemType::Command,
        ADD_SLOT_MARKER,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyclic_neighbor_wraps_around_fixed_add_slot() {
        // 5 real items [0..=4] plus fixed '+' at visual slot 5:
        // moving last item (4) clockwise (+1) swaps with first item (0), skipping '+'.
        assert_eq!(cyclic_neighbor(4, 5, 1), 0);
        // moving first item (0) counter-clockwise (-1) swaps with last item (4), skipping '+'.
        assert_eq!(cyclic_neighbor(0, 5, -1), 4);
        assert_eq!(cyclic_neighbor(2, 5, 1), 3);
        assert_eq!(cyclic_neighbor(2, 5, -1), 1);
    }

    #[test]
    fn editor_preview_angles_match_runtime_resolve() {
        let cfg = halomenu_core::default_config();
        let menu = &cfg.menus[0];
        let root_a = menus::resolve_menu(menu);
        let root_b = menus::resolve_menu(menu);
        assert_eq!(root_a.children.len(), root_b.children.len());
        let step = 360.0 / root_a.children.len() as f64;
        for (i, child) in root_a.children.iter().enumerate() {
            let expected = i as f64 * step;
            assert!(
                (child.angle - expected).abs() < 1e-6,
                "index {i}: expected {expected}, got {}",
                child.angle
            );
        }
    }

    #[test]
    fn narrow_resize_preserves_open_dynamic_submenu() {
        let cfg = halomenu_core::default_config();
        let sys_idx = cfg
            .menus[0]
            .children
            .iter()
            .position(|c| c.item_type == ItemType::System)
            .expect("default config should include System submenu");

        let mut app = EditorApp::new(cfg);
        app.ensure_preview_session(540, 820);
        let now = Instant::now();

        // Simulate clicking/opening the dynamic System submenu while nav_path stays [].
        let (target, _) = {
            let s = app.preview_session.as_ref().unwrap();
            let angle = s.active_node().children[sys_idx].angle;
            let off = halomenu_core::geometry::deg_to_offset(angle, 120.0);
            let c = s.active_center();
            (Point::new(c.x + off.x, c.y + off.y), angle)
        };
        {
            let s = app.preview_session.as_mut().unwrap();
            let _ = s.handle_event(InputEvent::PointerMove {
                pos: target,
                mods: Default::default(),
                now,
            });
            let _ = s.handle_event(InputEvent::ButtonUp {
                button: MouseButton::Left,
                pos: target,
                mods: Default::default(),
                now,
            });
        }
        assert_eq!(app.current_preview_path(), vec![sys_idx]);
        assert!(app.nav_path.is_empty());

        // Toolbar wrapping changes stage height on narrow windows -> triggers rebuild.
        app.ensure_preview_session(540, 790);
        assert_eq!(app.current_preview_path(), vec![sys_idx]);

        // Editing metadata of the selected System item should also keep it open.
        app.mark_dirty();
        app.ensure_preview_session(540, 790);
        assert_eq!(app.current_preview_path(), vec![sys_idx]);

        // Explicitly stepping back returns to the root menu.
        app.step_back_preview();
        app.ensure_preview_session(540, 820);
        assert!(app.current_preview_path().is_empty());
    }

    #[test]
    fn switching_open_submenu_type_keeps_item_editable() {
        let cfg = halomenu_core::default_config();
        let app_idx = cfg
            .menus[0]
            .children
            .iter()
            .position(|c| c.item_type == ItemType::AppCategories)
            .expect("default config should include AppCategories submenu");

        let mut app = EditorApp::new(cfg);
        app.ensure_preview_session(540, 820);
        let now = Instant::now();
        // Open the dynamic AppCategories submenu while keeping nav_path=[] and selected_item=Some(app_idx).
        let target = {
            let s = app.preview_session.as_ref().unwrap();
            let angle = s.active_node().children[app_idx].angle;
            let off = halomenu_core::geometry::deg_to_offset(angle, 120.0);
            let c = s.active_center();
            Point::new(c.x + off.x, c.y + off.y)
        };
        {
            let s = app.preview_session.as_mut().unwrap();
            let _ = s.handle_event(InputEvent::PointerMove {
                pos: target,
                mods: Default::default(),
                now,
            });
            let _ = s.handle_event(InputEvent::ButtonUp {
                button: MouseButton::Left,
                pos: target,
                mods: Default::default(),
                now,
            });
        }
        assert_eq!(app.current_preview_path(), vec![app_idx]);
        app.selected_item = Some(app_idx);

        // Simulate switching item_type from AppCategories -> CustomMenu in the inspector.
        app.config.menus[0].children[app_idx].item_type = ItemType::CustomMenu;
        app.preview_follow_nav = true;
        app.mark_dirty();
        app.ensure_preview_session(540, 820);
        assert!(app.nav_path.is_empty());
        assert_eq!(app.selected_item, Some(app_idx));
        assert!(app.current_preview_path().is_empty());
    }

    #[test]
    fn undo_redo_restores_config_and_dirty_state() {
        let mut app = EditorApp::new(halomenu_core::default_config());
        let orig_scale = app.config.theme.global_scale;
        assert!(!app.dirty);
        assert!(app.undo_stack.is_empty());

        app.config.theme.global_scale = 1.45;
        app.mark_dirty();
        assert!(app.dirty);

        // Undo flushes pending edit burst and reverts back to clean saved state.
        app.undo(None);
        assert!((app.config.theme.global_scale - orig_scale).abs() < 1e-6);
        assert!(!app.dirty);
        assert_eq!(app.redo_stack.len(), 1);

        // Redo re-applies the edit and flips dirty back to true.
        app.redo(None);
        assert!((app.config.theme.global_scale - 1.45).abs() < 1e-6);
        assert!(app.dirty);
    }

    #[test]
    fn import_export_json_roundtrip_and_rejects_empty_menus() {
        let dir = std::env::temp_dir().join(format!("halomenu_io_test_{}", std::process::id()));
        let good_path = dir.join("backup.json");
        let bad_path = dir.join("empty.json");

        let mut app = EditorApp::new(halomenu_core::default_config());
        app.config.theme.child_size = 64.0;
        app.export_config_to_path(&good_path);
        assert!(good_path.is_file());

        // Import into a fresh editor should load child_size=64.0 and be undoable.
        let mut other = EditorApp::new(halomenu_core::default_config());
        other.import_config_from_path(None, &good_path);
        assert!((other.config.theme.child_size - 64.0).abs() < 1e-6);
        assert!(other.dirty);
        other.undo(None);
        assert!((other.config.theme.child_size - 52.0).abs() < 1e-6);

        // Empty menus JSON must be rejected without clobbering config.
        let mut bad_cfg = halomenu_core::default_config();
        bad_cfg.menus.clear();
        halomenu_core::model::save_config_to(&bad_path, &bad_cfg).unwrap();
        other.import_config_from_path(None, &bad_path);
        assert_eq!(other.config.menus.len(), 1);
        assert!(matches!(other.config_io_status, Some((_, true))));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
