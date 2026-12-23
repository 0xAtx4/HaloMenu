use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

use calloop::EventLoop;
use calloop::channel::{self, Event as ChannelEvent};
use calloop::timer::{TimeoutAction, Timer};
use calloop_wayland_source::WaylandSource;
use halomenu_core::{
    AppConfig, InputEvent, IpcCommand, IpcResponse, MenuSession, Modifiers, MouseButton, Point,
    SessionCommand, actions, ipc, load_config, menus,
};
use halomenu_render::{CommitVisual, HaloRenderer};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers as WlModifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{
    delegate_registry, registry_handlers,
};
use tracing::{debug, info, warn};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{
    wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport,
    wp_viewporter::WpViewporter,
};

use crate::{DisplayBackend, PlatformError, handle_status_response, spawn_prefs_editor};

/// Probes whether the active Wayland compositor advertises `zwlr_layer_shell_v1`.
pub fn is_layer_shell_available() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, _queue)) = registry_queue_init::<ProbeState>(&conn) else {
        return false;
    };
    globals
        .contents()
        .with_list(|list| list.iter().any(|g| g.interface == "zwlr_layer_shell_v1"))
}

struct ProbeState;
impl Dispatch<wayland_client::protocol::wl_registry::WlRegistry, wayland_client::globals::GlobalListContents> for ProbeState {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_registry::WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &wayland_client::globals::GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

struct PendingRmb {
    pos: Point,
    deadline: Instant,
}

/// Invisible 1x1 transparent `Layer::Background` click-catcher stretched over
/// empty desktop wallpaper via `wp_viewporter`. Sits strictly below all app
/// windows and panels (`waybar` is on `Bottom`), so app right-clicks are never
/// intercepted. When long-pressing RMB on empty canvas, opens HaloMenu right at
/// the cursor and forwards the compositor's implicit pointer grab (`Motion` +
/// `Release(Right)`) directly into the active overlay session.
struct DesktopCatcher {
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    logical_w: u32,
    logical_h: u32,
    pending_rmb: Option<PendingRmb>,
    grabbing_overlay: bool,
}

struct ClosingState {
    /// Selected leaf node on action commit (`None` on smooth cancel collapse).
    leaf: Option<halomenu_core::ResolvedMenuNode>,
    leaf_pos: Point,
    start: Instant,
    duration_ms: u64,
}

struct ActiveOverlay {
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional_scale: Option<WpFractionalScaleV1>,
    logical_w: u32,
    logical_h: u32,
    scale_120: u32,
    integer_scale: i32,
    configured: bool,
    awaiting_pointer_anchor: bool,
    explicit_origin: Option<Point>,
    frame_pending: bool,
    dirty: bool,
    closing: Option<ClosingState>,
    session: MenuSession,
    pixmap: Option<tiny_skia::Pixmap>,
}

struct WaylandApp {
    registry_state: RegistryState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    seat_state: SeatState,
    output_state: OutputState,
    viewporter: Option<WpViewporter>,
    fractional_mgr: Option<WpFractionalScaleManagerV1>,
    qh: QueueHandle<Self>,

    config: Arc<Mutex<AppConfig>>,
    renderer: HaloRenderer,
    pool: SlotPool,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    overlay: Option<ActiveOverlay>,
    catcher: Option<DesktopCatcher>,
    mods: Modifiers,
    pointer_pos: Point,
    exit: bool,
    shared_visible: Arc<AtomicBool>,
}

impl WaylandApp {
    fn sync_desktop_catcher(&mut self) {
        let enabled = self
            .config
            .lock()
            .unwrap()
            .behavior
            .desktop_rmb_long_press;
        if enabled && self.catcher.is_none() {
            let wl_surface = self.compositor.create_surface(&self.qh);
            let layer = self.layer_shell.create_layer_surface(
                &self.qh,
                wl_surface.clone(),
                Layer::Background,
                Some("halomenu-desktop-catcher"),
                None,
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.set_size(0, 0);
            let viewport = self
                .viewporter
                .as_ref()
                .map(|vp| vp.get_viewport(&wl_surface, &self.qh, ()));
            layer.commit();
            self.catcher = Some(DesktopCatcher {
                layer,
                viewport,
                logical_w: 1,
                logical_h: 1,
                pending_rmb: None,
                grabbing_overlay: false,
            });
            info!("已启用空白桌面 Layer::Background 长按右键捕获层");
        } else if !enabled && let Some(c) = self.catcher.take() {
            if let Some(vp) = c.viewport {
                vp.destroy();
            }
            drop(c.layer);
            info!("已关闭空白桌面长按右键捕获层");
        }
    }

    fn draw_catcher(&mut self) {
        let Some(c) = self.catcher.as_ref() else {
            return;
        };
        let (buf_w, buf_h) = if c.viewport.is_some() {
            (1i32, 1i32)
        } else {
            (c.logical_w.max(1) as i32, c.logical_h.max(1) as i32)
        };
        let stride = buf_w * 4;
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            buf_w,
            buf_h,
            stride,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        canvas.fill(0);
        let surface = c.layer.wl_surface();
        if let Some(vp) = &c.viewport {
            vp.set_destination(c.logical_w.max(1) as i32, c.logical_h.max(1) as i32);
            surface.set_buffer_scale(1);
        }
        surface.damage_buffer(0, 0, buf_w, buf_h);
        if buffer.attach_to(surface).is_ok() {
            c.layer.commit();
        }
    }

    fn open_menu(
        &mut self,
        menu: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        centered: bool,
        preview: bool,
        hold_mod: bool,
    ) {
        self.open_menu_inner(menu, x, y, centered, preview, hold_mod, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_menu_inner(
        &mut self,
        menu: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        centered: bool,
        preview: bool,
        hold_mod: bool,
        hold_rmb: bool,
    ) {
        // Close existing overlay cleanly before opening a new one.
        if self.overlay.is_some() {
            self.close_menu();
        }

        let cfg = self.config.lock().unwrap().clone();
        let Some(menu_cfg) = cfg.find_menu(menu.as_deref()) else {
            warn!(?menu, "未找到指定菜单");
            return;
        };

        let root = menus::resolve_menu_with_lang(menu_cfg, cfg.language);
        self.renderer.set_language(cfg.language);
        let menu_id = menu_cfg.id.clone();
        let init_w = 1280.0;
        let init_h = 800.0;
        let is_centered = centered || menu_cfg.centered || preview;
        let explicit_origin = if is_centered {
            None
        } else {
            match (x, y) {
                (Some(ox), Some(oy)) => Some(Point::new(ox, oy)),
                _ => None,
            }
        };
        let awaiting_pointer_anchor = !is_centered && explicit_origin.is_none();

        let origin = explicit_origin.unwrap_or(Point::new(init_w * 0.5, init_h * 0.5));
        let now = Instant::now();
        let mut session = MenuSession::new(
            root,
            origin,
            (init_w, init_h),
            cfg.theme,
            cfg.gesture,
            cfg.behavior,
            preview,
            now,
        );
        session.set_hold_modifier(hold_mod);
        session.set_hold_rmb(hold_rmb);

        let wl_surface = self.compositor.create_surface(&self.qh);
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl_surface.clone(),
            Layer::Overlay,
            Some("halomenu"),
            None,
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.set_size(0, 0);

        let viewport = self
            .viewporter
            .as_ref()
            .map(|vp| vp.get_viewport(&wl_surface, &self.qh, ()));
        let fractional_scale = self
            .fractional_mgr
            .as_ref()
            .map(|fm| fm.get_fractional_scale(&wl_surface, &self.qh, ()));

        layer.commit();
        self.renderer.reset_animations();

        self.overlay = Some(ActiveOverlay {
            layer,
            viewport,
            fractional_scale,
            logical_w: init_w as u32,
            logical_h: init_h as u32,
            scale_120: 120,
            integer_scale: 1,
            configured: false,
            awaiting_pointer_anchor,
            explicit_origin,
            frame_pending: false,
            dirty: true,
            closing: None,
            session,
            pixmap: None,
        });
        self.shared_visible.store(true, Ordering::SeqCst);
        info!(menu = menu_id, awaiting_pointer_anchor, "弹出 HaloMenu Layer-Shell 覆盖层");
    }

    fn close_menu(&mut self) {
        if let Some(ov) = self.overlay.take() {
            if let Some(fs) = ov.fractional_scale {
                fs.destroy();
            }
            if let Some(vp) = ov.viewport {
                vp.destroy();
            }
            drop(ov.layer);
            debug!("关闭 HaloMenu Layer-Shell 覆盖层");
        }
        self.mods.button_left = false;
        self.mods.button_right = false;
        self.mods.button_middle = false;
        if let Some(c) = self.catcher.as_mut() {
            c.grabbing_overlay = false;
        }
        self.shared_visible.store(false, Ordering::SeqCst);
    }

    fn handle_session_commands(&mut self, cmds: Vec<SessionCommand>) {
        let notify_err = self.config.lock().unwrap().behavior.notify_on_error;
        let lang = self.config.lock().unwrap().language;
        let mut should_close = false;
        let mut need_redraw = false;
        let mut commit_trigger: Option<(String, Point)> = None;

        for cmd in cmds {
            match cmd {
                SessionCommand::ExecuteAction {
                    id,
                    name,
                    item_type,
                    data,
                    via_gesture,
                } => {
                    info!(name, ?item_type, via_gesture, "HaloMenu 触发动作");
                    commit_trigger = Some((id, self.pointer_pos));
                    let _ = std::thread::spawn(move || {
                        let _ = actions::execute_action_with_lang(&item_type, &data, notify_err, lang);
                    });
                }
                SessionCommand::Cancel => {
                    should_close = true;
                }
                SessionCommand::Reveal | SessionCommand::Redraw | SessionCommand::HoverChanged { .. } => {
                    need_redraw = true;
                }
            }
        }

        if let Some((leaf_id, leaf_pos)) = commit_trigger
            && let Some(ov) = self.overlay.as_mut()
            && let Some(leaf_node) = ov
                .session
                .active_node()
                .children
                .iter()
                .find(|c| c.id == leaf_id)
                .cloned()
        {
            // Release keyboard & pointer focus immediately so user clicks pass right
            // through into the newly opened window while the confirmation animates out.
            ov.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            if let Ok(empty_region) = Region::new(&self.compositor) {
                ov.layer.wl_surface().set_input_region(Some(empty_region.wl_region()));
            }
            ov.closing = Some(ClosingState {
                leaf: Some(leaf_node),
                leaf_pos,
                start: Instant::now(),
                duration_ms: ov.session.theme().easing_duration_ms.max(240),
            });
            self.shared_visible.store(false, Ordering::SeqCst);
            self.request_redraw();
            return;
        }

        if should_close {
            if let Some(ov) = self.overlay.as_mut()
                && ov.configured
                && !ov.awaiting_pointer_anchor
                && ov.closing.is_none()
            {
                // Release keyboard & pointer focus immediately while smoothly collapsing out.
                ov.layer
                    .set_keyboard_interactivity(KeyboardInteractivity::None);
                if let Ok(empty_region) = Region::new(&self.compositor) {
                    ov.layer
                        .wl_surface()
                        .set_input_region(Some(empty_region.wl_region()));
                }
                ov.closing = Some(ClosingState {
                    leaf: None,
                    leaf_pos: self.pointer_pos,
                    start: Instant::now(),
                    duration_ms: ov.session.theme().easing_duration_ms.clamp(160, 210),
                });
                self.shared_visible.store(false, Ordering::SeqCst);
                self.request_redraw();
            } else {
                self.close_menu();
            }
        } else if need_redraw {
            self.request_redraw();
        }
    }

    /// Marks the overlay dirty and renders immediately only if no compositor
    /// `wl_surface.frame` callback is currently in flight (prevents flooding
    /// `wl_shm_pool` during high-polling-rate mouse drags).
    fn request_redraw(&mut self) {
        if let Some(ov) = self.overlay.as_mut() {
            ov.dirty = true;
            if ov.configured && !ov.frame_pending {
                self.draw_overlay();
            }
        }
    }

    fn draw_overlay(&mut self) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        if !ov.configured {
            return;
        }
        ov.dirty = false;

        let scale_f = if ov.fractional_scale.is_some() && ov.viewport.is_some() {
            (ov.scale_120 as f32 / 120.0).max(1.0)
        } else {
            ov.integer_scale.max(1) as f32
        };

        let buf_w = ((ov.logical_w as f32 * scale_f).round() as u32).max(1);
        let buf_h = ((ov.logical_h as f32 * scale_f).round() as u32).max(1);

        let alpha = if ov.awaiting_pointer_anchor { 0.0 } else { 1.0 };

        // While awaiting the initial pointer anchor, attach a tiny 1x1 transparent buffer
        // instead of allocating, clearing, swizzling, and uploading a 9.2 MB blank frame.
        if ov.awaiting_pointer_anchor && ov.viewport.is_some() {
            if let Ok((buffer, canvas)) = self.pool.create_buffer(1, 1, 4, wl_shm::Format::Argb8888)
            {
                canvas.fill(0);
                let surface = ov.layer.wl_surface();
                if let Some(vp) = &ov.viewport {
                    vp.set_destination(ov.logical_w as i32, ov.logical_h as i32);
                    surface.set_buffer_scale(1);
                }
                surface.damage_buffer(0, 0, 1, 1);
                if buffer.attach_to(surface).is_ok() {
                    ov.layer.commit();
                }
            }
            return;
        }

        let needs_alloc = ov
            .pixmap
            .as_ref()
            .is_none_or(|p| p.width() != buf_w || p.height() != buf_h);
        if needs_alloc {
            ov.pixmap = tiny_skia::Pixmap::new(buf_w, buf_h);
        }
        let Some(pixmap) = ov.pixmap.as_mut() else {
            return;
        };

        let now = Instant::now();
        let (commit_visual, closing_done) = if let Some(cs) = ov.closing.as_ref() {
            let progress =
                (cs.start.elapsed().as_secs_f32() * 1000.0 / cs.duration_ms.max(1) as f32)
                    .clamp(0.0, 1.0);
            (
                Some(CommitVisual {
                    leaf: cs.leaf.clone(),
                    leaf_pos: cs.leaf_pos,
                    progress,
                }),
                progress >= 1.0,
            )
        } else {
            (None, false)
        };

        if closing_done {
            self.close_menu();
            return;
        }

        let is_closing = commit_visual.is_some();
        self.renderer.render_session_with_commit(
            pixmap,
            &ov.session,
            scale_f,
            alpha,
            now,
            true,
            commit_visual.as_ref(),
        );
        let animating =
            !ov.awaiting_pointer_anchor && (is_closing || self.renderer.is_animating(now));

        let stride = (buf_w * 4) as i32;
        let (buffer, canvas) = match self.pool.create_buffer(
            buf_w as i32,
            buf_h as i32,
            stride,
            wl_shm::Format::Argb8888,
        ) {
            Ok(pair) => pair,
            Err(e) => {
                warn!(error = %e, buf_w, buf_h, "分配 wl_shm 缓冲区失败");
                return;
            }
        };

        // tiny-skia Pixmap is premultiplied RGBA8; wl_shm ARGB8888 on little-endian is BGRA8.
        // Word-at-a-time conversion lets LLVM auto-vectorize cleanly across 2M+ pixels.
        for (dst, src) in canvas
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pixmap.data().as_chunks::<4>().0.iter())
        {
            let px = u32::from_ne_bytes(*src);
            let bgra = (px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16);
            *dst = bgra.to_ne_bytes();
        }

        let surface = ov.layer.wl_surface();
        if let Some(vp) = &ov.viewport {
            vp.set_destination(ov.logical_w as i32, ov.logical_h as i32);
            surface.set_buffer_scale(1);
        } else {
            surface.set_buffer_scale(ov.integer_scale.max(1));
        }

        surface.damage_buffer(0, 0, buf_w as i32, buf_h as i32);
        match buffer.attach_to(surface) {
            Ok(()) => {
                // Always register a frame callback on every commit so dragging and animations
                // stay cleanly paced to the compositor's vsync refresh rate.
                if !ov.frame_pending {
                    surface.frame(&self.qh, FrameCallbackData(surface.clone()));
                    ov.frame_pending = true;
                }
                if animating {
                    ov.dirty = true;
                }
                ov.layer.commit();
            }
            Err(e) => {
                warn!(error = %e, "attach wl_buffer 失败");
            }
        }
    }

    fn handle_ipc(&mut self, cmd: IpcCommand) {
        match cmd {
            IpcCommand::Open {
                menu,
                x,
                y,
                centered,
                preview,
                hold_mod,
            } => self.open_menu(menu, x, y, centered, preview, hold_mod),
            IpcCommand::Toggle { menu } => {
                if self.overlay.is_some() {
                    self.close_menu();
                } else {
                    self.open_menu(menu, None, None, false, false, false);
                }
            }
            IpcCommand::Close => self.close_menu(),
            IpcCommand::ReloadConfig => {
                if let Ok(fresh) = load_config() {
                    *self.config.lock().unwrap() = fresh.clone();
                    self.sync_desktop_catcher();
                    if let Some(ov) = self.overlay.as_mut()
                        && let Some(menu_cfg) = fresh.find_menu(None)
                    {
                        let root = menus::resolve_menu_with_lang(menu_cfg, fresh.language);
                        self.renderer.set_language(fresh.language);
                        ov.session
                            .update_config(root, fresh.theme, fresh.gesture, fresh.behavior);
                        self.request_redraw();
                    }
                }
                info!("已热重载配置");
            }
            IpcCommand::OpenPrefs => spawn_prefs_editor(),
            IpcCommand::Status => {}
            IpcCommand::Stop => {
                self.close_menu();
                if let Some(c) = self.catcher.take() {
                    if let Some(vp) = c.viewport {
                        vp.destroy();
                    }
                    drop(c.layer);
                }
                self.exit = true;
            }
        }
    }
}

impl CompositorHandler for WaylandApp {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if let Some(ov) = self.overlay.as_mut()
            && ov.layer.wl_surface() == surface
        {
            ov.integer_scale = new_factor.max(1);
            self.request_redraw();
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        if let Some(ov) = self.overlay.as_mut()
            && ov.layer.wl_surface() == surface
        {
            ov.frame_pending = false;
            if ov.dirty {
                self.draw_overlay();
            }
        }
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for WaylandApp {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for WaylandApp {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        if self
            .catcher
            .as_ref()
            .is_some_and(|c| c.layer.wl_surface() == layer.wl_surface())
        {
            self.catcher = None;
            return;
        }
        self.close_menu();
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if let Some(c) = self.catcher.as_mut()
            && c.layer.wl_surface() == layer.wl_surface()
        {
            c.logical_w = configure.new_size.0.max(1);
            c.logical_h = configure.new_size.1.max(1);
            self.draw_catcher();
            return;
        }
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        if ov.layer.wl_surface() != layer.wl_surface() {
            return;
        }
        let w = configure.new_size.0.max(1);
        let h = configure.new_size.1.max(1);
        let first_configure = !ov.configured;
        ov.logical_w = w;
        ov.logical_h = h;
        ov.configured = true;
        ov.session.set_bounds(w as f64, h as f64);
        if first_configure
            && ov.session.path_depth() == 0
            && let Some(explicit) = ov.explicit_origin
        {
            ov.session.relocate_origin(explicit);
        }
        self.request_redraw();
    }
}

impl SeatHandler for WaylandApp {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(kb) = self.keyboard.take()
        {
            kb.release();
        }
        if capability == Capability::Pointer
            && let Some(pt) = self.pointer.take()
        {
            pt.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for WaylandApp {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if event.keysym == Keysym::Escape
            && let Some(ov) = self.overlay.as_mut()
        {
            let cmds = ov.session.handle_event(InputEvent::KeyEscape);
            self.handle_session_commands(cmds);
        }
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: WlModifiers,
        _: RawModifiers,
        _: u32,
    ) {
        let had = self.mods.any_modifier_key();
        self.mods.ctrl = modifiers.ctrl;
        self.mods.shift = modifiers.shift;
        self.mods.alt = modifiers.alt;
        self.mods.super_key = modifiers.logo;
        if had
            && !self.mods.any_modifier_key()
            && let Some(ov) = self.overlay.as_mut()
        {
            let cmds = ov.session.handle_event(InputEvent::ModifierReleased {
                pos: self.pointer_pos,
                mods: self.mods,
                now: Instant::now(),
            });
            self.handle_session_commands(cmds);
        }
    }
}

impl PointerHandler for WaylandApp {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let now = Instant::now();
        let mut all_cmds = Vec::new();

        for event in events {
            let is_catcher = self
                .catcher
                .as_ref()
                .is_some_and(|c| c.layer.wl_surface() == &event.surface);
            if is_catcher {
                let pos = Point::new(event.position.0, event.position.1);
                self.pointer_pos = pos;
                let grabbing = self.catcher.as_ref().is_some_and(|c| c.grabbing_overlay);
                if grabbing {
                    match event.kind {
                        PointerEventKind::Motion { .. } => {
                            if let Some(ov) = self.overlay.as_mut()
                                && ov.closing.is_none()
                            {
                                all_cmds.extend(ov.session.handle_event(InputEvent::PointerMove {
                                    pos,
                                    mods: self.mods,
                                    now,
                                }));
                            }
                        }
                        PointerEventKind::Release { button: 273, .. } => {
                            self.mods.button_right = false;
                            if let Some(c) = self.catcher.as_mut() {
                                c.grabbing_overlay = false;
                            }
                            if let Some(ov) = self.overlay.as_mut()
                                && ov.closing.is_none()
                            {
                                all_cmds.extend(ov.session.handle_event(InputEvent::ButtonUp {
                                    button: MouseButton::Right,
                                    pos,
                                    mods: self.mods,
                                    now,
                                }));
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                match event.kind {
                    PointerEventKind::Press { button: 273, .. } => {
                        self.mods.button_right = true;
                        let hold_ms = self.config.lock().unwrap().behavior.desktop_rmb_hold_ms;
                        if hold_ms == 0 {
                            self.open_menu_inner(
                                None,
                                Some(pos.x),
                                Some(pos.y),
                                false,
                                false,
                                false,
                                true,
                            );
                            self.mods.button_right = true;
                            if let Some(c) = self.catcher.as_mut() {
                                c.pending_rmb = None;
                                c.grabbing_overlay = true;
                            }
                            info!(x = pos.x, y = pos.y, "空白桌面右键即时触发 HaloMenu");
                        } else if let Some(c) = self.catcher.as_mut() {
                            c.pending_rmb = Some(PendingRmb {
                                pos,
                                deadline: now + Duration::from_millis(hold_ms),
                            });
                        }
                    }
                    PointerEventKind::Motion { .. } => {
                        if let Some(c) = self.catcher.as_mut()
                            && let Some(pending) = c.pending_rmb.as_ref()
                            && pending.pos.dist(pos) > 12.0
                        {
                            c.pending_rmb = None;
                        }
                    }
                    PointerEventKind::Release { button: 273, .. } => {
                        self.mods.button_right = false;
                        if let Some(c) = self.catcher.as_mut() {
                            c.pending_rmb = None;
                        }
                    }
                    _ => {}
                }
                continue;
            }

            let matches_surface = self
                .overlay
                .as_ref()
                .is_some_and(|ov| ov.closing.is_none() && ov.layer.wl_surface() == &event.surface);
            if !matches_surface {
                continue;
            }

            let pos = Point::new(event.position.0, event.position.1);
            self.pointer_pos = pos;

            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some(ov) = self.overlay.as_mut()
                        && ov.awaiting_pointer_anchor
                    {
                        ov.awaiting_pointer_anchor = false;
                        ov.session.relocate_origin(pos);
                        all_cmds.push(SessionCommand::Redraw);
                    }
                }
                PointerEventKind::Motion { .. } => {
                    if let Some(ov) = self.overlay.as_mut() {
                        if ov.awaiting_pointer_anchor {
                            ov.awaiting_pointer_anchor = false;
                            ov.session.relocate_origin(pos);
                            all_cmds.push(SessionCommand::Redraw);
                        } else {
                            all_cmds.extend(ov.session.handle_event(InputEvent::PointerMove {
                                pos,
                                mods: self.mods,
                                now,
                            }));
                        }
                    }
                }
                PointerEventKind::Press { button, .. } => {
                    let btn = match button {
                        272 => MouseButton::Left,
                        273 => MouseButton::Right,
                        274 => MouseButton::Middle,
                        _ => continue,
                    };
                    match btn {
                        MouseButton::Left => self.mods.button_left = true,
                        MouseButton::Right => self.mods.button_right = true,
                        MouseButton::Middle => self.mods.button_middle = true,
                    }
                    if let Some(ov) = self.overlay.as_mut() {
                        all_cmds.extend(ov.session.handle_event(InputEvent::ButtonDown {
                            button: btn,
                            pos,
                            mods: self.mods,
                            now,
                        }));
                    }
                }
                PointerEventKind::Release { button, .. } => {
                    let btn = match button {
                        272 => MouseButton::Left,
                        273 => MouseButton::Right,
                        274 => MouseButton::Middle,
                        _ => continue,
                    };
                    match btn {
                        MouseButton::Left => self.mods.button_left = false,
                        MouseButton::Right => self.mods.button_right = false,
                        MouseButton::Middle => self.mods.button_middle = false,
                    }
                    if let Some(ov) = self.overlay.as_mut() {
                        all_cmds.extend(ov.session.handle_event(InputEvent::ButtonUp {
                            button: btn,
                            pos,
                            mods: self.mods,
                            now,
                        }));
                    }
                }
                _ => {}
            }
        }

        if !all_cmds.is_empty() {
            self.handle_session_commands(all_cmds);
        }
    }
}

impl ShmHandler for WaylandApp {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<WpViewporter, ()> for WaylandApp {
    fn event(_: &mut Self, _: &WpViewporter, _: wayland_protocols::wp::viewporter::client::wp_viewporter::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WpViewport, ()> for WaylandApp {
    fn event(_: &mut Self, _: &WpViewport, _: wayland_protocols::wp::viewporter::client::wp_viewport::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WpFractionalScaleManagerV1, ()> for WaylandApp {
    fn event(_: &mut Self, _: &WpFractionalScaleManagerV1, _: wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WpFractionalScaleV1, ()> for WaylandApp {
    fn event(
        state: &mut Self,
        proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(ov) = state.overlay.as_mut()
            && ov.fractional_scale.as_ref() == Some(proxy)
            && ov.scale_120 != scale
        {
            ov.scale_120 = scale;
            debug!(scale_factor = scale as f32 / 120.0, "收到 Wayland 分数缩放比例");
            state.request_redraw();
        }
    }
}

delegate_registry!(WaylandApp);
impl ProvidesRegistryState for WaylandApp {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(WaylandApp);

pub fn run_daemon(config: Arc<Mutex<AppConfig>>, initial_open: bool) -> Result<(), PlatformError> {
    let conn = Connection::connect_to_env().map_err(|e| PlatformError::Wayland(e.to_string()))?;
    let (globals, event_queue) =
        registry_queue_init::<WaylandApp>(&conn).map_err(|e| PlatformError::Wayland(e.to_string()))?;
    let qh = event_queue.handle();

    let compositor =
        CompositorState::bind(&globals, &qh).map_err(|e| PlatformError::Wayland(e.to_string()))?;
    let layer_shell =
        LayerShell::bind(&globals, &qh).map_err(|e| PlatformError::Wayland(e.to_string()))?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| PlatformError::Wayland(e.to_string()))?;
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional_mgr = globals
        .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    // Triple-buffered pool avoids synchronous mmap resizes when the compositor briefly
    // holds two frames under heavy CPU/GPU load.
    let pool = SlotPool::new(1920 * 1200 * 4 * 3, &shm)
        .map_err(|e| PlatformError::Wayland(e.to_string()))?;

    let mut event_loop: EventLoop<'static, WaylandApp> =
        EventLoop::try_new().map_err(|e| PlatformError::Wayland(e.to_string()))?;
    let handle = event_loop.handle();

    // Wayland event source.
    WaylandSource::new(conn, event_queue)
        .insert(handle.clone())
        .map_err(|e| PlatformError::Wayland(e.to_string()))?;

    // IPC channel bridge.
    let (tx, rx) = channel::channel::<IpcCommand>();
    handle
        .insert_source(rx, |ev, _, app: &mut WaylandApp| {
            if let ChannelEvent::Msg(cmd) = ev {
                app.handle_ipc(cmd);
            }
        })
        .map_err(|e| PlatformError::Wayland(e.to_string()))?;

    // Periodic timer for gesture pause-timeout ticks and reveal timeout.
    handle
        .insert_source(Timer::from_duration(Duration::from_millis(20)), |_, _, app: &mut WaylandApp| {
            let now = Instant::now();
            // Check empty-desktop long-press right-click timer.
            let fire_desktop_rmb = app
                .catcher
                .as_mut()
                .and_then(|c| {
                    if let Some(p) = c.pending_rmb.as_ref()
                        && now >= p.deadline
                    {
                        let pos = p.pos;
                        c.pending_rmb = None;
                        Some(pos)
                    } else {
                        None
                    }
                });
            if let Some(pos) = fire_desktop_rmb {
                app.open_menu_inner(None, Some(pos.x), Some(pos.y), false, false, false, true);
                app.mods.button_right = true;
                if let Some(c) = app.catcher.as_mut() {
                    c.grabbing_overlay = true;
                }
                info!(x = pos.x, y = pos.y, "空白桌面长按右键触发 HaloMenu");
            }

            if let Some(ov) = app.overlay.as_mut() {
                if ov.closing.is_some() {
                    if ov
                        .closing
                        .as_ref()
                        .is_some_and(|cs| cs.start.elapsed().as_millis() >= cs.duration_ms as u128)
                    {
                        app.close_menu();
                    }
                } else {
                    let cmds = ov.session.handle_event(InputEvent::Tick { now });
                    if !cmds.is_empty() {
                        app.handle_session_commands(cmds);
                    }
                }
            }
            let wait = if app.overlay.is_some()
                || app.catcher.as_ref().is_some_and(|c| c.pending_rmb.is_some())
            {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(250)
            };
            TimeoutAction::ToDuration(wait)
        })
        .map_err(|e| PlatformError::Wayland(e.to_string()))?;

    let shared_visible = Arc::new(AtomicBool::new(false));
    let vis_for_ipc = shared_visible.clone();
    let _ipc = ipc::spawn_server(move |cmd| match &cmd {
        IpcCommand::Status => handle_status_response(
            vis_for_ipc.load(Ordering::SeqCst),
            DisplayBackend::WaylandLayerShell,
        ),
        _ => {
            let ok = tx.send(cmd.clone()).is_ok();
            if ok {
                IpcResponse::ok(
                    "指令已投递",
                    vis_for_ipc.load(Ordering::SeqCst),
                    DisplayBackend::WaylandLayerShell.as_str(),
                )
            } else {
                IpcResponse::err("守护进程事件循环已关闭")
            }
        }
    })?;

    let mut app = WaylandApp {
        registry_state: RegistryState::new(&globals),
        compositor,
        layer_shell,
        shm,
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        viewporter,
        fractional_mgr,
        qh,
        config,
        renderer: HaloRenderer::new(),
        pool,
        keyboard: None,
        pointer: None,
        overlay: None,
        catcher: None,
        mods: Modifiers::default(),
        pointer_pos: Point::default(),
        exit: false,
        shared_visible,
    };

    app.sync_desktop_catcher();
    if initial_open {
        app.open_menu(None, None, None, false, false, false);
    }

    info!(
        viewporter = app.viewporter.is_some(),
        fractional_scale = app.fractional_mgr.is_some(),
        "HaloMenu Wayland Layer-Shell 事件循环已启动"
    );

    while !app.exit {
        event_loop
            .dispatch(Some(Duration::from_millis(250)), &mut app)
            .map_err(|e| PlatformError::Wayland(e.to_string()))?;
    }

    Ok(())
}
