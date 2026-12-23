use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use crate::actions::command_exists;
use crate::interaction::ResolvedMenuNode;
use crate::model::{ItemType, Language, MenuConfig, MenuItemConfig};

/// Resolves a configured menu tree into runtime nodes, expanding dynamic menus (Chinese defaults).
pub fn resolve_menu(menu: &MenuConfig) -> ResolvedMenuNode {
    resolve_menu_with_lang(menu, Language::Zh)
}

/// Resolves a configured menu tree using `lang` for built-in dynamic menu labels.
pub fn resolve_menu_with_lang(menu: &MenuConfig, lang: Language) -> ResolvedMenuNode {
    let mut root = ResolvedMenuNode {
        id: "/".to_string(),
        name: menu.name.clone(),
        icon: menu.icon.clone(),
        item_type: ItemType::CustomMenu,
        data: String::new(),
        angle: 0.0,
        show_label: true,
        children: menu
            .children
            .iter()
            .map(|c| resolve_item_with_lang(c, lang))
            .collect(),
    };
    root.normalize();
    root
}

pub fn resolve_item(item: &MenuItemConfig) -> ResolvedMenuNode {
    resolve_item_with_lang(item, Language::Zh)
}

pub fn resolve_item_with_lang(item: &MenuItemConfig, lang: Language) -> ResolvedMenuNode {
    let children = match item.item_type {
        ItemType::CustomMenu => item
            .children
            .iter()
            .map(|c| resolve_item_with_lang(c, lang))
            .collect(),
        ItemType::AppCategories => build_app_categories_menu(lang),
        ItemType::RunningApps => scan_running_apps_menu(lang),
        ItemType::System => build_system_menu_for(lang),
        _ => Vec::new(),
    };

    ResolvedMenuNode {
        id: String::new(),
        name: item.name.clone(),
        icon: item.icon.clone(),
        item_type: item.item_type.clone(),
        data: item.data.clone(),
        angle: -1.0,
        show_label: item.show_label,
        children,
    }
}

fn leaf(name: impl Into<String>, icon: impl Into<String>, item_type: ItemType, data: impl Into<String>) -> ResolvedMenuNode {
    ResolvedMenuNode {
        id: String::new(),
        name: name.into(),
        icon: icon.into(),
        item_type,
        data: data.into(),
        angle: -1.0,
        show_label: true,
        children: Vec::new(),
    }
}

/// Metadata for an installed runnable application (Linux `.desktop`, macOS `.app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub name: String,
    pub icon: String,
    pub exec: String,
    pub terminal: bool,
    pub categories: String,
}

impl DesktopApp {
    /// Returns the shell command to launch this app, wrapping `Terminal=true`
    /// CLI entries inside an available terminal emulator.
    pub fn launch_command(&self) -> String {
        if !self.terminal {
            return self.exec.clone();
        }
        #[cfg(target_os = "linux")]
        {
            let escaped = self.exec.replace('\'', "'\\''");
            for term in ["alacritty", "kitty", "foot", "wezterm", "xterm"] {
                if command_exists(term) {
                    return match term {
                        "wezterm" => format!("{term} start -- sh -c '{escaped}'"),
                        _ => format!("{term} -e sh -c '{escaped}'"),
                    };
                }
            }
        }
        self.exec.clone()
    }
}

/// Lists all runnable desktop applications installed on this machine, sorted by name.
pub fn list_installed_apps() -> Vec<DesktopApp> {
    #[cfg(target_os = "linux")]
    {
        refresh_linux_apps_cache().apps
    }
    #[cfg(target_os = "macos")]
    {
        let mut apps = Vec::new();
        if let Ok(entries) = fs::read_dir("/Applications") {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("app") {
                    let name = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let exec = format!("open -a {:?}", path.to_string_lossy());
                    apps.push(DesktopApp {
                        name,
                        icon: "tb-app-window-#65a".to_string(),
                        exec,
                        terminal: false,
                        categories: String::new(),
                    });
                }
            }
        }
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps
    }
    #[cfg(target_os = "windows")]
    {
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct AppsCache {
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
    icon_map: HashMap<String, String>,
    apps: Vec<DesktopApp>,
}

/// Collects unique Linux `.desktop` application directories, covering system,
/// user local, Flatpak, Snap, and XDG data directory overrides.
#[cfg(target_os = "linux")]
fn collect_linux_app_dirs(
    home: Option<&std::ffi::OsStr>,
    xdg_data_home: Option<&std::ffi::OsStr>,
    xdg_data_dirs: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };

    if let Some(data_home) = xdg_data_home.filter(|s| !s.is_empty()) {
        push_unique(PathBuf::from(data_home).join("applications"));
    }
    if let Some(home) = home.filter(|s| !s.is_empty()) {
        let h = PathBuf::from(home);
        push_unique(h.join(".local/share/applications"));
        push_unique(h.join(".local/share/flatpak/exports/share/applications"));
    }

    for base in [
        "/usr/local/share/applications",
        "/usr/share/applications",
        "/var/lib/flatpak/exports/share/applications",
        "/var/lib/snapd/desktop/applications",
    ] {
        push_unique(PathBuf::from(base));
    }

    if let Some(extra) = xdg_data_dirs.filter(|s| !s.is_empty()) {
        for raw in std::env::split_paths(extra) {
            if !raw.as_os_str().is_empty() {
                push_unique(raw.join("applications"));
            }
        }
    }

    dirs
}

/// Scans `.desktop` metadata for both runnable app listing and window-to-icon mapping,
/// cached in memory and invalidated whenever any watched application directory's `mtime` changes.
#[cfg(target_os = "linux")]
fn refresh_linux_apps_cache() -> AppsCache {
    static CACHE: OnceLock<Mutex<Option<AppsCache>>> = OnceLock::new();

    let dirs = collect_linux_app_dirs(
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("XDG_DATA_DIRS").as_deref(),
    );

    let stamps: Vec<(PathBuf, Option<SystemTime>)> = dirs
        .iter()
        .map(|d| {
            let mtime = fs::metadata(d).and_then(|m| m.modified()).ok();
            (d.clone(), mtime)
        })
        .collect();

    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some(cached) = guard.as_ref()
        && cached.stamps == stamps
    {
        return cached.clone();
    }

    let mut icon_map: HashMap<String, String> = HashMap::new();
    let mut apps: Vec<DesktopApp> = Vec::new();
    let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();

    for dir in &dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            index_desktop_icon(&path, &content, &mut icon_map);
            if let Some(app) = parse_desktop_app(&content) {
                let key = app.name.to_lowercase();
                if seen_names.insert(key) {
                    apps.push(app);
                }
            }
        }
    }

    apps.sort_by_key(|a| a.name.to_lowercase());

    let cache = AppsCache {
        stamps,
        icon_map,
        apps,
    };
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(cache.clone());
    }
    cache
}

#[cfg(target_os = "linux")]
fn parse_desktop_app(content: &str) -> Option<DesktopApp> {
    let mut in_main = false;
    let mut name: Option<String> = None;
    let mut name_zh: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut categories = String::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut terminal = false;
    let mut is_app = false;

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Type" => is_app = v == "Application",
            "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            "Terminal" => terminal = v.eq_ignore_ascii_case("true"),
            "Name" => name = Some(v.to_string()),
            "Name[zh_CN]" => name_zh = Some(v.to_string()),
            "Exec" => exec = Some(strip_desktop_field_codes(v)),
            "Icon" => icon = Some(v.to_string()),
            "Categories" => categories = v.to_string(),
            _ => {}
        }
    }

    if !is_app || no_display || hidden {
        return None;
    }
    let display_name = name_zh.filter(|s| !s.is_empty()).or(name)?;
    let cmd = exec?;
    if cmd.is_empty() {
        return None;
    }
    let icon_name = icon
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "tb-app-window-#65a".to_string());
    Some(DesktopApp {
        name: display_name,
        icon: icon_name,
        exec: cmd,
        terminal,
        categories,
    })
}

#[cfg(target_os = "linux")]
fn strip_desktop_field_codes(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|tok| {
            !matches!(
                *tok,
                "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%i" | "%c" | "%k" | "%v" | "%m"
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(target_os = "linux")]
fn index_desktop_icon(path: &std::path::Path, content: &str, map: &mut HashMap<String, String>) {
    let mut in_main = false;
    let mut icon: Option<&str> = None;
    let mut wm_class: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut exec_bin: Option<String> = None;

    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_main = t == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some(v) = t.strip_prefix("Icon=") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                icon = Some(trimmed);
            }
        } else if let Some(v) = t.strip_prefix("StartupWMClass=") {
            wm_class = Some(v.trim());
        } else if let Some(v) = t.strip_prefix("Name=") {
            name = Some(v.trim());
        } else if let Some(v) = t.strip_prefix("Exec=")
            && let Some(first) = v.split_whitespace().next()
        {
            let clean = first.trim_matches('"');
            if let Some(base) = clean.rsplit('/').next() {
                exec_bin = Some(base.to_lowercase());
            }
        }
    }

    let Some(icon_val) = icon else {
        return;
    };
    let mut insert = |k: String| {
        if !k.is_empty() {
            map.entry(k).or_insert_with(|| icon_val.to_string());
        }
    };
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        insert(stem.to_lowercase());
    }
    if let Some(wm) = wm_class {
        insert(wm.to_lowercase());
    }
    if let Some(n) = name {
        insert(n.to_lowercase());
    }
    if let Some(bin) = exec_bin {
        insert(bin);
    }
}

/// Attempts to detect a real icon name for a shell command string (e.g.
/// `firefox --private-window`, `/usr/bin/code .`, `env FOO=1 alacritty`).
/// Returns `None` when no matching desktop entry icon is known.
pub fn detect_icon_for_command(cmd: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let bin = extract_command_binary(cmd)?;
        let icon_map = refresh_linux_apps_cache().icon_map;
        lookup_app_icon_in_map(&bin, &icon_map)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cmd;
        None
    }
}

#[cfg(target_os = "linux")]
fn extract_command_binary(cmd: &str) -> Option<String> {
    for tok in cmd.split_whitespace() {
        if tok == "env" || tok == "nohup" || tok == "setsid" {
            continue;
        }
        // Skip leading KEY=VALUE environment assignments.
        if tok.contains('=') && !tok.starts_with('/') && !tok.starts_with('-') {
            continue;
        }
        let clean = tok.trim_matches(|c| c == '"' || c == '\'');
        let base = clean.rsplit('/').next().unwrap_or(clean).to_lowercase();
        if !base.is_empty() {
            return Some(base);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn lookup_app_icon_in_map(app_id: &str, icon_map: &HashMap<String, String>) -> Option<String> {
    let lower = app_id.trim().to_lowercase();
    if lower == "halomenu" || lower.starts_with("halomenu-") {
        return Some("tb-apps-#6b7aff".to_string());
    }
    if let Some(found) = icon_map.get(&lower) {
        return Some(found.clone());
    }
    for suffix in ["-app", "-desktop", ".desktop"] {
        if let Some(stripped) = lower.strip_suffix(suffix)
            && let Some(found) = icon_map.get(stripped)
        {
            return Some(found.clone());
        }
    }
    if let Some(last_seg) = lower.rsplit('.').next()
        && let Some(found) = icon_map.get(last_seg)
    {
        return Some(found.clone());
    }
    None
}

#[cfg(target_os = "linux")]
fn resolve_app_icon(app_id: &str, icon_map: &HashMap<String, String>) -> String {
    lookup_app_icon_in_map(app_id, icon_map).unwrap_or_else(|| app_id.to_string())
}

const APP_CATEGORIES: &[(&str, &str, &str)] = &[
    ("通讯", "Chat", "tb-message-circle-#3ab"),
    ("网络", "Internet", "tb-globe-#48c"),
    ("开发", "Development", "tb-code-#a33"),
    ("终端", "Terminal", "tb-terminal-2-#5b8"),
    ("办公", "Office", "tb-file-text-#d84"),
    ("影音", "Media", "tb-player-play-#c66"),
    ("图形", "Graphics", "tb-photo-#a6c"),
    ("游戏", "Games", "tb-device-gamepad-2-#95c"),
    ("系统", "System", "tb-settings-#59a"),
    ("工具", "Utilities", "tb-tool-#69b"),
    ("其他", "Other", "tb-dots-circle-horizontal-#789"),
];

const MAX_APPS_PER_RING: usize = 10;

fn is_known_chat_app(app: &DesktopApp) -> bool {
    let name = app.name.to_lowercase();
    let exec_bin = app
        .exec
        .split_whitespace()
        .next()
        .and_then(|s| s.trim_matches('"').rsplit('/').next())
        .unwrap_or("")
        .to_lowercase();
    const KEYWORDS: &[&str] = &[
        "qq",
        "wechat",
        "weixin",
        "telegram",
        "discord",
        "slack",
        "element",
        "teams",
        "feishu",
        "lark",
        "dingtalk",
        "signal",
        "thunderbird",
        "微信",
    ];
    KEYWORDS
        .iter()
        .any(|kw| name == *kw || name.contains(kw) || exec_bin.contains(kw))
}

/// Maps an installed application to an index in `APP_CATEGORIES`.
/// Any unrecognized or uncategorized app falls back to the last bucket (`其他`).
fn categorize_app(app: &DesktopApp) -> usize {
    let cats: Vec<String> = app
        .categories
        .split(';')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let has = |targets: &[&str]| cats.iter().any(|c| targets.contains(&c.as_str()));

    if has(&[
        "instantmessaging",
        "chat",
        "email",
        "telephony",
        "videoconference",
        "ircclient",
        "feed",
    ]) || is_known_chat_app(app)
    {
        return 0; // 通讯
    }
    if has(&["terminalemulator"]) {
        return 3; // 终端
    }
    if has(&[
        "development",
        "ide",
        "debugger",
        "revisioncontrol",
        "building",
        "texteditor",
        "webdevelopment",
    ]) {
        return 2; // 开发
    }
    if has(&[
        "game",
        "actiongame",
        "adventuregame",
        "arcadegame",
        "boardgame",
        "cardgame",
        "emulator",
        "kidsgame",
        "logicgame",
        "roleplaying",
        "simulation",
        "sportsgame",
        "strategygame",
    ]) {
        return 7; // 游戏
    }
    if has(&[
        "audiovideo",
        "audio",
        "video",
        "music",
        "player",
        "recorder",
        "mixer",
        "sequencer",
        "tv",
        "discburning",
    ]) {
        return 5; // 影音
    }
    if has(&[
        "graphics",
        "2dgraphics",
        "3dgraphics",
        "rastergraphics",
        "vectorgraphics",
        "photography",
        "scanning",
        "ocr",
    ]) {
        return 6; // 图形
    }
    if has(&[
        "office",
        "wordprocessor",
        "spreadsheet",
        "presentation",
        "calendar",
        "contactmanagement",
        "dictionary",
        "finance",
        "projectmanagement",
        "publishing",
        "viewer",
    ]) {
        return 4; // 办公
    }
    if has(&[
        "webbrowser",
        "network",
        "filetransfer",
        "p2p",
        "remoteaccess",
        "news",
    ]) {
        return 1; // 网络
    }
    if has(&[
        "system",
        "settings",
        "hardwaresettings",
        "desktopsettings",
        "packagemanager",
        "monitor",
        "security",
        "filemanager",
        "filesystem",
        "core",
        "x-xfce-settingsdialog",
    ]) {
        return 8; // 系统
    }
    if has(&[
        "utility",
        "archiving",
        "compression",
        "calculator",
        "clock",
        "accessibility",
        "filetools",
        "education",
        "science",
        "engineering",
        "maps",
    ]) {
        return 9; // 工具
    }

    APP_CATEGORIES.len() - 1 // 其他
}

fn build_paged_app_nodes(apps: &[DesktopApp], lang: Language) -> Vec<ResolvedMenuNode> {
    if apps.len() <= MAX_APPS_PER_RING {
        return apps
            .iter()
            .map(|app| leaf(&app.name, &app.icon, ItemType::RunApp, app.launch_command()))
            .collect();
    }
    let page_size = MAX_APPS_PER_RING - 1;
    let mut nodes: Vec<ResolvedMenuNode> = apps[..page_size]
        .iter()
        .map(|app| leaf(&app.name, &app.icon, ItemType::RunApp, app.launch_command()))
        .collect();
    let more_label = if lang.is_en() { "More…" } else { "更多…" };
    nodes.push(ResolvedMenuNode {
        id: String::new(),
        name: more_label.to_string(),
        icon: "tb-dots-circle-horizontal-#789".to_string(),
        item_type: ItemType::CustomMenu,
        data: String::new(),
        angle: -1.0,
        show_label: true,
        children: build_paged_app_nodes(&apps[page_size..], lang),
    });
    nodes
}

#[cfg(test)]
fn build_app_categories_menu_from(apps: &[DesktopApp]) -> Vec<ResolvedMenuNode> {
    build_app_categories_menu_from_for(apps, Language::Zh)
}

fn build_app_categories_menu_from_for(apps: &[DesktopApp], lang: Language) -> Vec<ResolvedMenuNode> {
    if apps.is_empty() {
        let empty = if lang.is_en() {
            "No installed apps"
        } else {
            "暂无已安装程序"
        };
        return vec![leaf(
            empty,
            "tb-app-window-#65a",
            ItemType::Command,
            "true",
        )];
    }

    let mut buckets: Vec<Vec<DesktopApp>> = vec![Vec::new(); APP_CATEGORIES.len()];
    for app in apps {
        buckets[categorize_app(app)].push(app.clone());
    }

    let mut categories = Vec::new();
    for (idx, (zh_name, en_name, cat_icon)) in APP_CATEGORIES.iter().enumerate() {
        if buckets[idx].is_empty() {
            continue;
        }
        buckets[idx].sort_by_key(|a| a.name.to_lowercase());
        let cat_name = if lang.is_en() { *en_name } else { *zh_name };
        categories.push(ResolvedMenuNode {
            id: String::new(),
            name: cat_name.to_string(),
            icon: (*cat_icon).to_string(),
            item_type: ItemType::CustomMenu,
            data: String::new(),
            angle: -1.0,
            show_label: true,
            children: build_paged_app_nodes(&buckets[idx], lang),
        });
    }
    categories
}

fn build_app_categories_menu(lang: Language) -> Vec<ResolvedMenuNode> {
    let apps = list_installed_apps();
    build_app_categories_menu_from_for(&apps, lang)
}

fn scan_running_apps_menu(lang: Language) -> Vec<ResolvedMenuNode> {
    #[cfg(target_os = "linux")]
    {
        let icon_map = refresh_linux_apps_cache().icon_map;
        let mut items = if std::env::var_os("NIRI_SOCKET").is_some() {
            scan_niri_windows(&icon_map)
        } else if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            scan_hyprland_windows(&icon_map)
        } else if std::env::var_os("SWAYSOCK").is_some() {
            scan_sway_i3_windows("swaymsg", &icon_map)
        } else if std::env::var_os("I3SOCK").is_some() {
            scan_sway_i3_windows("i3-msg", &icon_map)
        } else if std::env::var_os("DISPLAY").is_some() {
            scan_wmctrl_windows(&icon_map)
        } else {
            Vec::new()
        };
        if !items.is_empty() {
            if lang.is_en() {
                for node in &mut items {
                    if node.name == "\u{0}untitled" {
                        node.name = "Window".to_string();
                    }
                }
            } else {
                for node in &mut items {
                    if node.name == "\u{0}untitled" {
                        node.name = "窗口".to_string();
                    }
                }
            }
            return items;
        }
    }

    let empty = if lang.is_en() {
        "No windows found"
    } else {
        "暂无可枚举窗口"
    };
    vec![leaf(
        empty,
        "tb-app-window-#65a",
        ItemType::Command,
        "true",
    )]
}

#[cfg(target_os = "linux")]
fn make_window_leaf(
    title: &str,
    app_id: &str,
    focus_cmd: String,
    icon_map: &HashMap<String, String>,
) -> ResolvedMenuNode {
    let icon = resolve_app_icon(app_id, icon_map);
    let clean_title = if title.trim().is_empty() {
        "\u{0}untitled"
    } else {
        title.trim()
    };
    let short_title: String = if clean_title == "\u{0}untitled" {
        clean_title.to_string()
    } else {
        clean_title.chars().take(16).collect()
    };
    leaf(short_title, icon, ItemType::Command, focus_cmd)
}

#[cfg(target_os = "linux")]
fn scan_niri_windows(icon_map: &HashMap<String, String>) -> Vec<ResolvedMenuNode> {
    let Ok(out) = Command::new("niri").args(["msg", "--json", "windows"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(windows) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) else {
        return Vec::new();
    };
    windows
        .iter()
        .take(10)
        .map(|win| {
            let id = win.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
            let title = win.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let app_id = win.get("app_id").and_then(|v| v.as_str()).unwrap_or("window");
            make_window_leaf(
                title,
                app_id,
                format!("niri msg action focus-window --id {id}"),
                icon_map,
            )
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn scan_hyprland_windows(icon_map: &HashMap<String, String>) -> Vec<ResolvedMenuNode> {
    let Ok(out) = Command::new("hyprctl").args(["-j", "clients"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(clients) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) else {
        return Vec::new();
    };
    clients
        .iter()
        .filter_map(|c| {
            let addr = c.get("address").and_then(|v| v.as_str())?;
            let title = c.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let app_id = c
                .get("class")
                .or_else(|| c.get("initialClass"))
                .and_then(|v| v.as_str())
                .unwrap_or("window");
            Some(make_window_leaf(
                title,
                app_id,
                format!("hyprctl dispatch focuswindow address:{addr}"),
                icon_map,
            ))
        })
        .take(10)
        .collect()
}

#[cfg(target_os = "linux")]
fn collect_i3_tree_windows(
    node: &serde_json::Value,
    bin: &str,
    icon_map: &HashMap<String, String>,
    out: &mut Vec<ResolvedMenuNode>,
) {
    if out.len() >= 10 {
        return;
    }
    let is_window = node.get("window").is_some_and(|v| !v.is_null())
        || (node.get("app_id").is_some_and(|v| v.is_string())
            && node.get("type").and_then(|v| v.as_str()) == Some("con"));
    if is_window
        && let Some(id) = node.get("id").and_then(|v| v.as_u64())
    {
        let title = node.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let app_id = node
            .get("app_id")
            .and_then(|v| v.as_str())
            .or_else(|| {
                node.get("window_properties")
                    .and_then(|p| p.get("class"))
                    .and_then(|v| v.as_str())
            })
            .unwrap_or("window");
        out.push(make_window_leaf(
            title,
            app_id,
            format!("{bin} '[con_id={id}] focus'"),
            icon_map,
        ));
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
            for child in children {
                collect_i3_tree_windows(child, bin, icon_map, out);
                if out.len() >= 10 {
                    return;
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn scan_sway_i3_windows(bin: &str, icon_map: &HashMap<String, String>) -> Vec<ResolvedMenuNode> {
    let Ok(out) = Command::new(bin).args(["-t", "get_tree"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    collect_i3_tree_windows(&root, bin, icon_map, &mut items);
    items
}

#[cfg(target_os = "linux")]
fn scan_wmctrl_windows(icon_map: &HashMap<String, String>) -> Vec<ResolvedMenuNode> {
    let Ok(out) = Command::new("wmctrl").arg("-lx").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_wmctrl_output(&String::from_utf8_lossy(&out.stdout), icon_map)
}

#[cfg(target_os = "linux")]
fn parse_wmctrl_output(text: &str, icon_map: &HashMap<String, String>) -> Vec<ResolvedMenuNode> {
    let mut items = Vec::new();
    for line in text.lines() {
        if items.len() >= 10 {
            break;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let win_id = parts[0];
        let wm_class = parts[2].split('.').next_back().unwrap_or(parts[2]);
        let title = parts[4..].join(" ");
        items.push(make_window_leaf(
            &title,
            wm_class,
            format!("wmctrl -ia {win_id}"),
            icon_map,
        ));
    }
    items
}

#[cfg(test)]
fn build_system_menu() -> Vec<ResolvedMenuNode> {
    build_system_menu_for(Language::Zh)
}

fn build_system_menu_for(lang: Language) -> Vec<ResolvedMenuNode> {
    let en = lang.is_en();
    #[cfg(target_os = "linux")]
    {
        let settings = if en { "HaloMenu Settings" } else { "HaloMenu 设置" };
        let suspend = if en { "Suspend" } else { "休眠挂起" };
        let reboot = if en { "Reboot" } else { "重启系统" };
        let poweroff = if en { "Power Off" } else { "关闭电源" };
        let lock = if en { "Lock Screen" } else { "锁定屏幕" };
        let confirm_cmd = |lbl: &str, action: &str| {
            if lbl.contains(' ') {
                format!("hm confirm \"{lbl}\" hm system {action}")
            } else {
                format!("hm confirm {lbl} hm system {action}")
            }
        };
        vec![
            leaf(
                settings,
                "tb-adjustments-horizontal-#3ab",
                ItemType::Command,
                "hm prefs",
            ),
            leaf(
                suspend,
                "tb-moon-#69b",
                ItemType::Command,
                confirm_cmd(suspend, "suspend"),
            ),
            leaf(
                reboot,
                "tb-refresh-#c73",
                ItemType::Command,
                confirm_cmd(reboot, "reboot"),
            ),
            leaf(
                poweroff,
                "tb-power-#a33",
                ItemType::Command,
                confirm_cmd(poweroff, "poweroff"),
            ),
            leaf(
                lock,
                "tb-lock-#69b",
                ItemType::Command,
                confirm_cmd(lock, "lock"),
            ),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        let lock = if en { "Lock Screen" } else { "锁屏" };
        let settings = if en { "HaloMenu Settings" } else { "HaloMenu 设置" };
        vec![
            leaf(
                lock,
                "🔒",
                ItemType::Command,
                format!("hm confirm {lock} pmset displaysleepnow"),
            ),
            leaf(settings, "⚙", ItemType::Command, "hm prefs"),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let lock = if en { "Lock Screen" } else { "锁屏" };
        let settings = if en { "HaloMenu Settings" } else { "HaloMenu 设置" };
        vec![
            leaf(
                lock,
                "🔒",
                ItemType::Command,
                format!("hm confirm {lock} rundll32.exe user32.dll,LockWorkStation"),
            ),
            leaf(settings, "⚙", ItemType::Command, "hm prefs"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_menu_not_empty() {
        let sys = build_system_menu();
        assert!(sys.len() >= 2);
        #[cfg(target_os = "linux")]
        for name in ["锁定屏幕", "休眠挂起", "重启系统", "关闭电源"] {
            let item = sys.iter().find(|n| n.name == name).expect("missing system item");
            assert!(item.is_leaf_action(), "{name} should be a leaf action");
            assert!(
                item.data.starts_with("hm confirm "),
                "{name} should launch confirm dialog"
            );
        }
    }

    #[test]
    fn english_dynamic_menus_localize_and_quote_spaces() {
        let sys_en = build_system_menu_for(Language::En);
        #[cfg(target_os = "linux")]
        {
            let lock = sys_en
                .iter()
                .find(|n| n.name == "Lock Screen")
                .expect("missing Lock Screen");
            assert_eq!(lock.data, "hm confirm \"Lock Screen\" hm system lock");
            let power = sys_en
                .iter()
                .find(|n| n.name == "Power Off")
                .expect("missing Power Off");
            assert_eq!(power.data, "hm confirm \"Power Off\" hm system poweroff");
        }
        let empty_cats = build_app_categories_menu_from_for(&[], Language::En);
        assert_eq!(empty_cats[0].name, "No installed apps");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_desktop_app_handles_zh_field_codes_and_hidden() {
        let entry = r#"
[Desktop Entry]
Type=Application
Name=Terminal
Name[zh_CN]=终端
Exec=alacritty %u
Icon=Alacritty
Categories=System;TerminalEmulator;
Terminal=false
"#;
        let app = parse_desktop_app(entry).unwrap();
        assert_eq!(app.name, "终端");
        assert_eq!(app.icon, "Alacritty");
        assert_eq!(app.exec, "alacritty");
        assert!(!app.terminal);

        let hidden = "[Desktop Entry]\nType=Application\nName=Hidden\nExec=foo\nNoDisplay=true\n";
        assert!(parse_desktop_app(hidden).is_none());

        let cli = "[Desktop Entry]\nType=Application\nName=Btop\nExec=btop\nTerminal=true\n";
        let cli_app = parse_desktop_app(cli).unwrap();
        assert!(cli_app.terminal);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resolve_app_icon_strips_wayland_app_suffix_and_reverse_dns() {
        let mut map = HashMap::new();
        map.insert("antigravity".to_string(), "antigravity".to_string());
        map.insert("nautilus".to_string(), "org.gnome.Nautilus".to_string());
        assert_eq!(resolve_app_icon("antigravity-app", &map), "antigravity");
        assert_eq!(
            resolve_app_icon("org.gnome.Nautilus", &map),
            "org.gnome.Nautilus"
        );
        assert_eq!(resolve_app_icon("unknown-win", &map), "unknown-win");
        assert_eq!(
            resolve_app_icon("halomenu-editor", &map),
            "tb-apps-#6b7aff"
        );
        assert_eq!(resolve_app_icon("halomenu", &map), "tb-apps-#6b7aff");
        assert_eq!(
            extract_command_binary("env FOO=1 /usr/bin/firefox --private-window"),
            Some("firefox".to_string())
        );
        assert_eq!(
            extract_command_binary("nohup alacritty -e htop"),
            Some("alacritty".to_string())
        );
        assert_eq!(lookup_app_icon_in_map("unknown-win", &map), None);
    }

    #[test]
    fn categorize_and_group_apps_handles_heuristics_fallback_and_paging() {
        let mk = |name: &str, exec: &str, categories: &str| DesktopApp {
            name: name.to_string(),
            icon: "app".to_string(),
            exec: exec.to_string(),
            terminal: false,
            categories: categories.to_string(),
        };
        let apps = vec![
            mk("QQ", "linuxqq", "Network;"),
            mk("微信 Universal", "wechat", "Network;InstantMessaging;Chat;"),
            mk("Firefox", "firefox", "GNOME;GTK;Network;WebBrowser;"),
            mk("Bettbox", "bettbox", "Network;"),
            mk("Visual Studio Code", "code", "TextEditor;Development;IDE;"),
            mk("Alacritty", "alacritty", "System;TerminalEmulator;"),
            mk(
                "PulseAudio 音量控制",
                "pavucontrol",
                "Qt;AudioVideo;Audio;Settings;DesktopSettings;",
            ),
            mk("Fcitx 5 配置", "fcitx5-configtool", "Settings;"),
            mk("Ark", "ark", "Utility;Archiving;Compression;"),
            mk("神秘程序XX", "mystery", ""),
            mk("未知分类YY", "unknown-bin", "CustomVendorOnly;"),
        ];

        let tree = build_app_categories_menu_from(&apps);
        let find = |cat: &str| {
            tree.iter()
                .find(|n| n.name == cat)
                .map(|n| n.children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>())
        };

        assert_eq!(find("通讯"), Some(vec!["QQ", "微信 Universal"]));
        assert_eq!(find("网络"), Some(vec!["Bettbox", "Firefox"]));
        assert_eq!(find("开发"), Some(vec!["Visual Studio Code"]));
        assert_eq!(find("终端"), Some(vec!["Alacritty"]));
        assert_eq!(find("影音"), Some(vec!["PulseAudio 音量控制"]));
        assert_eq!(find("系统"), Some(vec!["Fcitx 5 配置"]));
        assert_eq!(find("工具"), Some(vec!["Ark"]));
        assert_eq!(find("其他"), Some(vec!["未知分类YY", "神秘程序XX"]));
        // Empty categories are omitted so the wheel stays tidy.
        assert!(find("办公").is_none());
        assert!(find("游戏").is_none());
        assert!(find("图形").is_none());

        // Categories with > 10 apps paginate cleanly into a trailing "更多…" submenu.
        let many: Vec<DesktopApp> = (0..13)
            .map(|i| mk(&format!("Tool{i:02}"), "true", "Utility;"))
            .collect();
        let paged = build_app_categories_menu_from(&many);
        assert_eq!(paged.len(), 1);
        assert_eq!(paged[0].name, "工具");
        assert_eq!(paged[0].children.len(), MAX_APPS_PER_RING);
        assert_eq!(paged[0].children.last().unwrap().name, "更多…");
        assert_eq!(paged[0].children.last().unwrap().children.len(), 4);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collect_linux_app_dirs_includes_flatpak_snap_and_dedups() {
        let dirs = collect_linux_app_dirs(
            Some(std::ffi::OsStr::new("/home/demo")),
            Some(std::ffi::OsStr::new("/home/demo/.local/share")),
            Some(std::ffi::OsStr::new(
                "/usr/share:/opt/custom/share:/var/lib/flatpak/exports/share",
            )),
        );
        assert!(dirs.contains(&PathBuf::from("/home/demo/.local/share/applications")));
        assert!(dirs.contains(&PathBuf::from(
            "/home/demo/.local/share/flatpak/exports/share/applications"
        )));
        assert!(dirs.contains(&PathBuf::from("/var/lib/flatpak/exports/share/applications")));
        assert!(dirs.contains(&PathBuf::from("/var/lib/snapd/desktop/applications")));
        assert!(dirs.contains(&PathBuf::from("/opt/custom/share/applications")));
        // Deduplicated: /usr/share/applications and flatpak system dir appear only once.
        assert_eq!(
            dirs.iter()
                .filter(|d| *d == &PathBuf::from("/usr/share/applications"))
                .count(),
            1
        );
        assert_eq!(
            dirs.iter()
                .filter(|d| *d == &PathBuf::from("/var/lib/flatpak/exports/share/applications"))
                .count(),
            1
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_sway_and_wmctrl_windows_work_without_niri() {
        let mut icon_map = HashMap::new();
        icon_map.insert("firefox".to_string(), "firefox".to_string());

        let wmctrl = "0x02a00003  0 firefox.firefox myhost Mozilla Firefox\n";
        let x11 = parse_wmctrl_output(wmctrl, &icon_map);
        assert_eq!(x11.len(), 1);
        assert_eq!(x11[0].icon, "firefox");
        assert_eq!(x11[0].data, "wmctrl -ia 0x02a00003");

        let sway_tree = serde_json::json!({
            "type": "root",
            "nodes": [{
                "type": "con",
                "id": 42,
                "name": "Browser",
                "app_id": "firefox"
            }]
        });
        let mut sway_out = Vec::new();
        collect_i3_tree_windows(&sway_tree, "swaymsg", &icon_map, &mut sway_out);
        assert_eq!(sway_out.len(), 1);
        assert_eq!(sway_out[0].icon, "firefox");
        assert_eq!(sway_out[0].data, "swaymsg '[con_id=42] focus'");
    }
}
