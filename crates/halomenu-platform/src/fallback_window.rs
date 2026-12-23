use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use halomenu_core::{
    AppConfig, InputEvent, IpcCommand, IpcResponse, MenuSession, Modifiers, MouseButton, Point,
    SessionCommand, actions, ipc, load_config, menus,
};
use halomenu_render::{CommitVisual, HaloRenderer};
use softbuffer::{Context, Surface};
use tracing::{info, warn};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton as WinitButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

use crate::{DisplayBackend, PlatformError, handle_status_response, spawn_prefs_editor};

#[derive(Debug)]
enum UserEvent {
    Ipc(IpcCommand),
}

struct ClosingState {
    leaf: halomenu_core::ResolvedMenuNode,
    leaf_pos: Point,
    start: Instant,
    duration_ms: u64,
}

struct FallbackApp {
    config: Arc<Mutex<AppConfig>>,
    renderer: HaloRenderer,
    window: Option<Arc<Window>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    session: Option<MenuSession>,
    closing: Option<ClosingState>,
    mods: Modifiers,
    pointer_pos: Point,
    initial_open: bool,
    closing_exit: bool,
    shared_visible: Arc<std::sync::atomic::AtomicBool>,
    pixmap: Option<tiny_skia::Pixmap>,
}

impl FallbackApp {
    #[allow(clippy::too_many_arguments)]
    fn open_menu(
        &mut self,
        event_loop: &ActiveEventLoop,
        menu: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        centered: bool,
        preview: bool,
        hold_mod: bool,
    ) {
        let cfg = self.config.lock().unwrap().clone();
        let Some(menu_cfg) = cfg.find_menu(menu.as_deref()) else {
            warn!("未找到菜单: {:?}", menu);
            return;
        };

        let monitor_size = event_loop
            .primary_monitor()
            .map(|m| {
                let scale = m.scale_factor();
                let s = m.size();
                (s.width as f64 / scale, s.height as f64 / scale)
            })
            .unwrap_or((1280.0, 800.0));

        let origin = if centered || menu_cfg.centered {
            Point::new(monitor_size.0 * 0.5, monitor_size.1 * 0.5)
        } else if let (Some(ox), Some(oy)) = (x, y) {
            Point::new(ox, oy)
        } else {
            Point::new(monitor_size.0 * 0.5, monitor_size.1 * 0.5)
        };

        let root = menus::resolve_menu_with_lang(menu_cfg, cfg.language);
        self.renderer.set_language(cfg.language);
        let now = Instant::now();
        let mut session = MenuSession::new(
            root,
            origin,
            monitor_size,
            cfg.theme,
            cfg.gesture,
            cfg.behavior,
            preview,
            now,
        );
        session.set_hold_modifier(hold_mod);
        self.session = Some(session);
        self.renderer.reset_animations();
        self.shared_visible
            .store(true, std::sync::atomic::Ordering::SeqCst);

        if self.window.is_none() {
            let attrs = WindowAttributes::default()
                .with_title("HaloMenu")
                .with_transparent(true)
                .with_decorations(false)
                .with_window_level(WindowLevel::AlwaysOnTop)
                .with_inner_size(LogicalSize::new(monitor_size.0, monitor_size.1));
            match event_loop.create_window(attrs) {
                Ok(win) => {
                    let win = Arc::new(win);
                    let ctx = Context::new(win.clone()).ok();
                    self.surface = ctx.and_then(|c| Surface::new(&c, win.clone()).ok());
                    win.request_redraw();
                    self.window = Some(win);
                }
                Err(e) => {
                    warn!("创建降级透明窗口失败: {e}");
                }
            }
        } else if let Some(win) = &self.window {
            win.set_visible(true);
            win.request_redraw();
        }
    }

    fn close_menu(&mut self) {
        self.session = None;
        self.closing = None;
        self.shared_visible
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.mods.button_left = false;
        self.mods.button_right = false;
        self.mods.button_middle = false;
        self.surface = None;
        self.window = None;
    }

    fn handle_session_commands(&mut self, cmds: Vec<SessionCommand>) {
        let notify_err = self.config.lock().unwrap().behavior.notify_on_error;
        let lang = self.config.lock().unwrap().language;
        let mut should_close = false;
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
                    info!(name, via_gesture, "触发动作");
                    commit_trigger = Some((id, self.pointer_pos));
                    let _ = std::thread::spawn(move || {
                        let _ = actions::execute_action_with_lang(&item_type, &data, notify_err, lang);
                    });
                }
                SessionCommand::Cancel => {
                    should_close = true;
                }
                SessionCommand::Reveal | SessionCommand::Redraw | SessionCommand::HoverChanged { .. } => {
                    if let Some(win) = &self.window {
                        win.request_redraw();
                    }
                }
            }
        }
        if let Some((leaf_id, leaf_pos)) = commit_trigger
            && let Some(session) = self.session.as_ref()
            && let Some(leaf_node) = session
                .active_node()
                .children
                .iter()
                .find(|c| c.id == leaf_id)
                .cloned()
        {
            self.closing = Some(ClosingState {
                leaf: leaf_node,
                leaf_pos,
                start: Instant::now(),
                duration_ms: session.theme().easing_duration_ms.max(240),
            });
            self.shared_visible
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if let Some(win) = &self.window {
                win.request_redraw();
            }
            return;
        }
        if should_close {
            self.close_menu();
        }
    }

    fn render_frame(&mut self) {
        let (Some(win), Some(surface), Some(session)) =
            (self.window.as_ref(), self.surface.as_mut(), self.session.as_ref())
        else {
            return;
        };

        let size = win.inner_size();
        let w = size.width.max(1);
        let h = size.height.max(1);
        let scale = win.scale_factor() as f32;

        let needs_alloc = self
            .pixmap
            .as_ref()
            .is_none_or(|p| p.width() != w || p.height() != h);
        if needs_alloc {
            self.pixmap = tiny_skia::Pixmap::new(w, h);
        }
        let Some(pixmap) = self.pixmap.as_mut() else {
            return;
        };

        let now = Instant::now();
        let (commit_visual, closing_done) = if let Some(cs) = self.closing.as_ref() {
            let progress =
                (cs.start.elapsed().as_secs_f32() * 1000.0 / cs.duration_ms.max(1) as f32)
                    .clamp(0.0, 1.0);
            (
                Some(CommitVisual {
                    leaf: Some(cs.leaf.clone()),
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
            session,
            scale,
            1.0,
            now,
            true,
            commit_visual.as_ref(),
        );
        if is_closing || self.renderer.is_animating(now) {
            win.request_redraw();
        }

        let Ok(nz_w) = NonZeroU32::try_from(w) else {
            return;
        };
        let Ok(nz_h) = NonZeroU32::try_from(h) else {
            return;
        };
        if surface.resize(nz_w, nz_h).is_ok()
            && let Ok(mut buf) = surface.buffer_mut()
        {
            for (dst, src) in buf.iter_mut().zip(pixmap.data().as_chunks::<4>().0.iter()) {
                // softbuffer uses 0xAARRGGBB on desktop platforms (premultiplied on Wayland/macOS).
                let r = src[0] as u32;
                let g = src[1] as u32;
                let b = src[2] as u32;
                let a = src[3] as u32;
                *dst = (a << 24) | (r << 16) | (g << 8) | b;
            }
            let _ = buf.present();
        }
    }
}

impl ApplicationHandler<UserEvent> for FallbackApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.initial_open {
            self.initial_open = false;
            self.open_menu(event_loop, None, None, None, false, false, false);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Ipc(cmd) => match cmd {
                IpcCommand::Open {
                    menu,
                    x,
                    y,
                    centered,
                    preview,
                    hold_mod,
                } => self.open_menu(event_loop, menu, x, y, centered, preview, hold_mod),
                IpcCommand::Toggle { menu } => {
                    if self.session.is_some() {
                        self.close_menu();
                    } else {
                        self.open_menu(event_loop, menu, None, None, false, false, false);
                    }
                }
                IpcCommand::Close => self.close_menu(),
                IpcCommand::ReloadConfig => {
                    if let Ok(fresh) = load_config() {
                        *self.config.lock().unwrap() = fresh.clone();
                        if let Some(session) = self.session.as_mut()
                            && let Some(menu_cfg) = fresh.find_menu(None)
                        {
                            let root = menus::resolve_menu_with_lang(menu_cfg, fresh.language);
                            self.renderer.set_language(fresh.language);
                            session.update_config(root, fresh.theme, fresh.gesture, fresh.behavior);
                            if let Some(win) = &self.window {
                                win.request_redraw();
                            }
                        }
                    }
                }
                IpcCommand::OpenPrefs => spawn_prefs_editor(),
                IpcCommand::Status => {}
                IpcCommand::Stop => {
                    self.closing_exit = true;
                    event_loop.exit();
                }
            },
        }
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        let scale = self
            .window
            .as_ref()
            .map(|w| w.scale_factor())
            .unwrap_or(1.0);

        match event {
            WindowEvent::RedrawRequested => self.render_frame(),
            WindowEvent::CloseRequested => self.close_menu(),
            WindowEvent::Resized(size) => {
                if let Some(s) = self.session.as_mut() {
                    s.set_bounds(size.width as f64 / scale, size.height as f64 / scale);
                }
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let st: ModifiersState = m.state();
                let had_mod = self.mods.any_modifier_key();
                self.mods.ctrl = st.control_key();
                self.mods.shift = st.shift_key();
                self.mods.alt = st.alt_key();
                self.mods.super_key = st.super_key();
                if had_mod && !self.mods.any_modifier_key()
                    && let Some(s) = self.session.as_mut()
                {
                    let cmds = s.handle_event(InputEvent::ModifierReleased {
                        pos: self.pointer_pos,
                        mods: self.mods,
                        now,
                    });
                    self.handle_session_commands(cmds);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer_pos = Point::new(position.x / scale, position.y / scale);
                if let Some(s) = self.session.as_mut() {
                    let cmds = s.handle_event(InputEvent::PointerMove {
                        pos: self.pointer_pos,
                        mods: self.mods,
                        now,
                    });
                    self.handle_session_commands(cmds);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let btn = match button {
                    WinitButton::Left => MouseButton::Left,
                    WinitButton::Right => MouseButton::Right,
                    WinitButton::Middle => MouseButton::Middle,
                    _ => return,
                };
                match state {
                    ElementState::Pressed => match btn {
                        MouseButton::Left => self.mods.button_left = true,
                        MouseButton::Right => self.mods.button_right = true,
                        MouseButton::Middle => self.mods.button_middle = true,
                    },
                    ElementState::Released => match btn {
                        MouseButton::Left => self.mods.button_left = false,
                        MouseButton::Right => self.mods.button_right = false,
                        MouseButton::Middle => self.mods.button_middle = false,
                    },
                }
                if let Some(s) = self.session.as_mut() {
                    let ev = match state {
                        ElementState::Pressed => InputEvent::ButtonDown {
                            button: btn,
                            pos: self.pointer_pos,
                            mods: self.mods,
                            now,
                        },
                        ElementState::Released => InputEvent::ButtonUp {
                            button: btn,
                            pos: self.pointer_pos,
                            mods: self.mods,
                            now,
                        },
                    };
                    let cmds = s.handle_event(ev);
                    self.handle_session_commands(cmds);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed
                    && event.logical_key == Key::Named(NamedKey::Escape)
                    && let Some(s) = self.session.as_mut()
                {
                    let cmds = s.handle_event(InputEvent::KeyEscape);
                    self.handle_session_commands(cmds);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.closing_exit {
            return;
        }
        if let Some(s) = self.session.as_mut() {
            let now = Instant::now();
            let cmds = s.handle_event(InputEvent::Tick { now });
            if !cmds.is_empty() {
                self.handle_session_commands(cmds);
            }
            if let Some(deadline) = self.session.as_ref().and_then(|s| s.next_deadline()) {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                return;
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(500),
        ));
    }
}

pub fn run_daemon(config: Arc<Mutex<AppConfig>>, initial_open: bool) -> Result<(), PlatformError> {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| PlatformError::Window(e.to_string()))?;
    let proxy: EventLoopProxy<UserEvent> = event_loop.create_proxy();
    let shared_visible = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let vis_for_ipc = shared_visible.clone();

    let _ipc = ipc::spawn_server(move |cmd| match &cmd {
        IpcCommand::Status => {
            handle_status_response(
                vis_for_ipc.load(std::sync::atomic::Ordering::SeqCst),
                DisplayBackend::FallbackWindow,
            )
        }
        _ => {
            let ok = proxy.send_event(UserEvent::Ipc(cmd.clone())).is_ok();
            if ok {
                IpcResponse::ok("指令已发送", vis_for_ipc.load(std::sync::atomic::Ordering::SeqCst), DisplayBackend::FallbackWindow.as_str())
            } else {
                IpcResponse::err("主循环已关闭")
            }
        }
    })?;

    let mut app = FallbackApp {
        config,
        renderer: HaloRenderer::new(),
        window: None,
        surface: None,
        session: None,
        closing: None,
        mods: Modifiers::default(),
        pointer_pos: Point::default(),
        initial_open,
        closing_exit: false,
        shared_visible,
        pixmap: None,
    };

    event_loop
        .run_app(&mut app)
        .map_err(|e| PlatformError::Window(e.to_string()))?;
    Ok(())
}
