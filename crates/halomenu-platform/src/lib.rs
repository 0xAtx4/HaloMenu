//! Platform display backends and runtime probing for HaloMenu.
//!
//! - On Wayland compositors advertising `zwlr_layer_shell_v1` (niri, Hyprland, Sway, ...),
//!   uses a pure-Rust `wl_shm` Layer-Shell transparent overlay with fractional-scale support.
//! - On X11, GNOME/KDE Wayland, Windows, and macOS, falls back to a frameless
//!   transparent always-on-top window via `winit` + `softbuffer`.

pub mod fallback_window;

#[cfg(target_os = "linux")]
pub mod wayland_layer;

use std::sync::{Arc, Mutex};

use halomenu_core::{AppConfig, IpcCommand, IpcResponse, ipc};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Wayland 后端错误: {0}")]
    Wayland(String),
    #[error("降级窗口后端错误: {0}")]
    Window(String),
    #[error("IPC 启动失败: {0}")]
    Ipc(#[from] halomenu_core::ipc::IpcError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayBackend {
    WaylandLayerShell,
    FallbackWindow,
}

impl DisplayBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            DisplayBackend::WaylandLayerShell => "wayland-layer-shell",
            DisplayBackend::FallbackWindow => "winit-softbuffer",
        }
    }
}

/// Probes the current environment at runtime to select the best display backend.
pub fn detect_backend() -> DisplayBackend {
    #[cfg(target_os = "linux")]
    {
        if wayland_layer::is_layer_shell_available() {
            return DisplayBackend::WaylandLayerShell;
        }
    }
    DisplayBackend::FallbackWindow
}

/// Runs the resident HaloMenu daemon using the best available display backend.
pub fn run_daemon(config: Arc<Mutex<AppConfig>>, initial_open: bool) -> Result<(), PlatformError> {
    let backend = detect_backend();
    tracing::info!(backend = backend.as_str(), "启动 HaloMenu 守护进程");

    #[cfg(target_os = "linux")]
    if backend == DisplayBackend::WaylandLayerShell {
        return wayland_layer::run_daemon(config, initial_open);
    }

    fallback_window::run_daemon(config, initial_open)
}

/// Helper to spawn the local prefs editor detached from the daemon.
pub fn spawn_prefs_editor() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("prefs").spawn();
    }
}

pub fn handle_status_response(visible: bool, backend: DisplayBackend) -> IpcResponse {
    IpcResponse::ok("HaloMenu 守护进程运行中", visible, backend.as_str())
}

pub fn send_daemon_command(cmd: &IpcCommand) -> Result<IpcResponse, PlatformError> {
    Ok(ipc::send_command(cmd)?)
}
