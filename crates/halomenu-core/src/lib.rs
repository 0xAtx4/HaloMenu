//! Pure cross-platform core for HaloMenu.
//!
//! Contains the persistent menu/theme data model, polar layout geometry,
//! Point-and-Click + Marking-Mode interaction state machine, action executor,
//! dynamic menu providers, and local IPC protocol.

pub mod actions;
pub mod geometry;
pub mod interaction;
pub mod ipc;
pub mod menus;
pub mod model;
pub mod theme;

pub use geometry::{
    Point, WedgeHit, clamp_to_bounds, compute_item_angles, compute_separator_angles,
    deg_to_offset,
};
pub use interaction::{
    HoverTarget, InputEvent, MenuSession, Modifiers, MouseButton, ResolvedMenuNode,
    SessionCommand,
};
pub use ipc::{IpcCommand, IpcResponse, ipc_socket_path};
pub use menus::{DesktopApp, detect_icon_for_command, list_installed_apps};
pub use model::{
    AppConfig, BehaviorSettings, GestureSettings, ItemType, Language, MenuConfig, MenuItemConfig,
    config_file_path, default_config, load_config, save_config,
};
pub use theme::{ColorMode, EasingMode, Rgba, Theme, auto_color, preset_by_name, presets};
