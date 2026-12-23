<p align="center">
  <img src="assets/halomenu.svg" width="96" alt="HaloMenu Logo" />
</p>

<h1 align="center">HaloMenu</h1>

<p align="center">v0.1.0</p>

<p align="center">
  📖 <strong>Language / 语言:</strong> <a href="README.md"><strong>English</strong></a> | <a href="README.zh-CN.md">中文</a>
</p>

**HaloMenu** is a radial marking menu rebuilt from scratch in pure Rust, inspired by the GNOME Shell extension [Fly-Pie](https://github.com/Schneegans/Fly-Pie).

It does not depend on GNOME Shell and has been tested on **Arch Linux + `niri`**. Other Linux distributions and desktop environments are supported by default (via the Wayland `wlr-layer-shell` backend or the X11 / transparent always-on-top fallback window), though they have not been individually tested yet.

---

## Key Features

### Interaction & Triggers
- **Empty desktop / canvas**: Press and hold the right mouse button and drag to open the menu, then release to run the selected action. Releasing to cancel immediately frees input and plays a smooth collapse/fade-out animation.
- **When an app window is active**: Hold **`Ctrl` (default)** / `Shift` / `Alt` / `Super`, then press and hold the right mouse button to invoke and use the menu.
- **Dual-mode gestures**: Supports both **Point-and-Click** (click a wedge to enter a submenu or run an action, click the center/parent wedge to go back, `Esc` to cancel) and **Marking-Mode** (press and swipe; default stroke threshold `320 px`; drills into submenus via corner detection or dwell timeout, executes leaf actions on release). Each menu level locks its center strictly at the open/drill position so ancestor rings shrink in place without drifting.
- **Confirmation dialog**: `Lock Screen`, `Suspend`, `Reboot`, and `Power Off` first close the menu and then open a pure-Rust Qt6 / Breeze-styled rounded confirmation card (`Esc` to cancel / `Enter` to confirm).

### Process Isolation
- Applications launched via `Command` have `stdin`/`stdout`/`stderr` redirected to `/dev/null` and are detached from the parent process group (Unix `process_group(0)` / Windows `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`).
- Exiting, restarting, or crashing HaloMenu never affects applications already launched through it.

### Theme & Rendering
- **Theme presets**: Includes the `Dark` preset and a `Custom` mode — adjusting any color, size, or animation slider switches automatically to `Custom`. All menu items are always evenly distributed around the circle, and grandchild indicator dots follow `grandchild_color`.
- **Crisp software rendering**: Uses `tiny-skia` + `resvg` + `cosmic-text` for pure-Rust software rasterization, avoiding black screens and flickering seen with transparent EGL/Vulkan layer-shell surfaces on NVIDIA drivers. Natively supports `wp_fractional_scale_v1` + `wp_viewporter` for sharp `1.25x` / `1.5x` fractional scaling.
- **Curated icons & caching**: Embeds 84 curated **Tabler Icons v3.61.0** SVGs (with legacy alias support), supporting colored circular badges and transparent borderless icons (`None` background). Automatically resolves application icons and falls back to a tinted single-character/uppercase letter badge when unavailable. Size-bucketed icon caching, pre-cached shadow sprites, triple-buffered `SlotPool`, and adaptive idle timers keep animations smooth with low power usage.

### App List & Auto-Categorization
- **Cross-distro scanning**: Automatically scans `.desktop` entries and multi-size icons across system paths, Flatpak, Snap, and `XDG_DATA_DIRS` (covering `scalable`, `512x512`, `256x256`, `128x128`, etc. plus `/usr/share/pixmaps`, preferring high resolution with case-insensitive fallback).
- **Auto-grouping & pagination**: Automatically sorts installed apps into **10 common categories** (Chat, Internet, Development, Terminal, Office, Media, Graphics, Games, System, Utilities) plus **Other**. Unrecognized apps are grouped under `Other`, with up to 10 items per ring and automatic pagination. Newly installed apps or deployments on other machines are categorized automatically.
- **Menu & action types**:
  - `AppCategories`: Auto-categorized application launcher.
  - `CustomMenu`: Custom submenus (e.g., user-managed favorites).
  - `RunApp`: Visual app picker (similar to `Super+D`) that auto-fills name, native icon, and launch command, wrapping terminal apps automatically.
  - `RunningApps`: Cross-compositor window switcher (supports Niri / Hyprland / Sway / i3 / X11 `wmctrl`).
  - `Command`: Runs custom shell commands.
  - `System`: System settings and confirmed lock/suspend/reboot/power-off actions.

### Visual Menu & Theme Editor
- Launch the two-pane visual editor with `hm prefs` to add/edit/remove menu items with click-to-preview, adjust theme and gesture sliders, switch between Chinese and English, undo/redo edits, import/export JSON configs, toggle Linux autostart, and hot-reload on save.

---

## Workspace Structure

```text
HaloMenu/
├── Cargo.toml
├── LICENSE
├── README.md
├── README.zh-CN.md
├── assets/
│   ├── halomenu.svg        # Vector app icon
│   ├── halomenu.png        # 512x512 transparent PNG icon
│   └── icons/tabler/       # Curated Tabler Icons v3.61.0 SVGs and license
└── crates/
    ├── halomenu-core/      # Data model, theme presets, polar geometry, state machine, app/window scanning, IPC
    ├── halomenu-render/    # tiny-skia + resvg + cosmic-text 2D software renderer & icon/font caches
    ├── halomenu-platform/  # Wayland wlr-layer-shell + wl_shm backend & winit/softbuffer fallback
    ├── halomenu-editor/    # eframe/egui visual menu & theme editor
    └── halomenu/           # CLI & daemon binary (`hm`)
```

---

## Build & Run

### Requirements

Tested on **Arch Linux + `niri`** (Rust stable, `wayland`, `libxkbcommon`, `mesa`, `noto-fonts-cjk`, `gcc`, `pkg-config`). Other Linux distributions are supported by default, though untested — please install the corresponding Wayland / `xkbcommon` packages and test on your own environment.

### Build & Test

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
```

The compiled binary is written to `target/release/hm` (create a `halomenu -> hm` symlink if you need compatibility with legacy configs).

### CLI & In-Project Commands

All CLI subcommands and menu action commands inside this project use the short alias **`hm`**:

```bash
# Daemon & menu control
hm daemon                                  # Start the background daemon
hm open --menu main                        # Open a menu (supports -x/-y/--centered/--preview/--hold-mod)
hm toggle                                  # Toggle visibility
hm close                                   # Close the active menu
hm reload                                  # Hot-reload configuration
hm status                                  # Show display backend, config path, and running status
hm list                                    # List configured menus and built-in presets
hm stop                                    # Stop the daemon

# Editor & portable desktop actions (Niri / Hyprland / Sway / i3 / KDE / X11)
hm prefs                                   # Open the visual menu & theme editor
hm confirm "Power Off" hm system poweroff  # Show confirmation dialog before running command
hm workspace prev                          # Switch to the previous workspace
hm workspace next                          # Switch to the next workspace
hm close-window                            # Close the currently focused window
hm system lock                             # Lock the screen (also suspend / reboot / poweroff)

# Offscreen preview PNG
hm render-preview preview.png --preset Dark --hover 1 --scale 1.25
```

---

## Acknowledgments

HaloMenu's radial sector layout, marking-mode gesture model, and palette inspiration come from Simon Schneegans's open-source project **[Fly-Pie](https://github.com/Schneegans/Fly-Pie)** (MIT License). Embedded icons are curated from **[Tabler Icons v3.61.0](https://github.com/tabler/tabler-icons)** (Copyright (c) 2020-2026 Paweł Kuna, MIT License — see `assets/icons/tabler/LICENSE`).
