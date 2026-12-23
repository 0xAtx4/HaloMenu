use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::theme::Theme;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("无法确定配置目录")]
    NoConfigDir,
    #[error("读取配置文件失败 ({path}): {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("写入配置文件失败 ({path}): {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("解析配置文件失败: {0}")]
    Parse(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Zh,
    En,
}

impl Language {
    pub fn is_en(self) -> bool {
        matches!(self, Language::En)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemType {
    CustomMenu,
    Command,
    RunApp,
    AppCategories,
    RunningApps,
    System,
}

impl ItemType {
    pub fn is_submenu_type(&self) -> bool {
        matches!(
            self,
            ItemType::CustomMenu
                | ItemType::AppCategories
                | ItemType::RunningApps
                | ItemType::System
        )
    }

    pub fn display_name_for(&self, lang: Language) -> &'static str {
        match (self, lang) {
            (ItemType::CustomMenu, Language::Zh) => "自定义子菜单",
            (ItemType::CustomMenu, Language::En) => "Custom submenu",
            (ItemType::Command, Language::Zh) => "运行命令",
            (ItemType::Command, Language::En) => "Command",
            (ItemType::RunApp, Language::Zh) => "运行程序",
            (ItemType::RunApp, Language::En) => "Launch app",
            (ItemType::AppCategories, Language::Zh) => "自动分类",
            (ItemType::AppCategories, Language::En) => "Auto categories",
            (ItemType::RunningApps, Language::Zh) => "运行中的窗口",
            (ItemType::RunningApps, Language::En) => "Running windows",
            (ItemType::System, Language::Zh) => "系统设置",
            (ItemType::System, Language::En) => "System",
        }
    }

    pub fn all() -> &'static [ItemType] {
        &[
            ItemType::CustomMenu,
            ItemType::Command,
            ItemType::RunApp,
            ItemType::AppCategories,
            ItemType::RunningApps,
            ItemType::System,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuItemConfig {
    pub name: String,
    pub icon: String,
    pub item_type: ItemType,
    /// Action payload (command string, etc.)
    #[serde(default)]
    pub data: String,
    #[serde(default)]
    pub show_label: bool,
    #[serde(default)]
    pub children: Vec<MenuItemConfig>,
}

impl MenuItemConfig {
    pub fn submenu(name: impl Into<String>, icon: impl Into<String>, children: Vec<Self>) -> Self {
        Self {
            name: name.into(),
            icon: icon.into(),
            item_type: ItemType::CustomMenu,
            data: String::new(),
            show_label: false,
            children,
        }
    }

    pub fn action(
        name: impl Into<String>,
        icon: impl Into<String>,
        item_type: ItemType,
        data: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            icon: icon.into(),
            item_type,
            data: data.into(),
            show_label: false,
            children: Vec::new(),
        }
    }

    pub fn dynamic_menu(name: impl Into<String>, icon: impl Into<String>, item_type: ItemType) -> Self {
        Self {
            name: name.into(),
            icon: icon.into(),
            item_type,
            data: String::new(),
            show_label: false,
            children: Vec::new(),
        }
    }

    pub fn with_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuConfig {
    pub id: String,
    pub name: String,
    pub icon: String,
    #[serde(default)]
    pub shortcut: String,
    #[serde(default)]
    pub centered: bool,
    #[serde(default)]
    pub children: Vec<MenuItemConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GestureSettings {
    /// Minimum stroke length (logical px) before corner or pause selection triggers.
    pub min_stroke_length: f64,
    /// Minimum turn angle (degrees) between S->E and E->M to register a corner.
    pub min_stroke_angle: f64,
    /// Movements shorter than this (logical px) are ignored as jitter.
    pub jitter_threshold: f64,
    /// Milliseconds stationary after crossing min_stroke_length to select a submenu.
    /// Set to 0 for instant selection.
    pub selection_timeout_ms: u64,
}

impl Default for GestureSettings {
    fn default() -> Self {
        Self {
            min_stroke_length: 320.0,
            min_stroke_angle: 22.0,
            jitter_threshold: 8.0,
            selection_timeout_ms: 0,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_rmb_hold_ms() -> u64 {
    200
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviorSettings {
    /// Delay (ms) before revealing the menu visuals for blind mark-ahead usage.
    pub display_timeout_ms: u64,
    /// If true, moving the pointer alone selects items without holding a button.
    pub hover_mode: bool,
    /// Name of the active menu when invoking `hm open` without `--menu`.
    pub default_menu_id: String,
    /// Show desktop notification when an action fails or is unsupported.
    pub notify_on_error: bool,
    pub show_labels_on_children: bool,
    /// Enable empty-desktop right-click long-press trigger via Wayland Background layer.
    #[serde(default = "default_true")]
    pub desktop_rmb_long_press: bool,
    /// Duration (ms) to hold right mouse button on empty desktop before opening.
    #[serde(default = "default_rmb_hold_ms")]
    pub desktop_rmb_hold_ms: u64,
}

impl Default for BehaviorSettings {
    fn default() -> Self {
        Self {
            display_timeout_ms: 0,
            hover_mode: false,
            default_menu_id: "main".to_string(),
            notify_on_error: true,
            show_labels_on_children: true,
            desktop_rmb_long_press: true,
            desktop_rmb_hold_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub version: u32,
    #[serde(default)]
    pub language: Language,
    pub active_preset: String,
    pub theme: Theme,
    pub gesture: GestureSettings,
    pub behavior: BehaviorSettings,
    pub menus: Vec<MenuConfig>,
}

impl AppConfig {
    pub fn find_menu(&self, query: Option<&str>) -> Option<&MenuConfig> {
        let key = query.unwrap_or(&self.behavior.default_menu_id);
        self.menus
            .iter()
            .find(|m| m.id == key || m.name == key)
            .or_else(|| {
                if query.is_none() {
                    self.menus.first()
                } else {
                    None
                }
            })
    }
}

pub fn default_config() -> AppConfig {
    let default_theme = crate::theme::preset_by_name("Dark").expect("dark preset must exist");

    let main_menu = MenuConfig {
        id: "main".to_string(),
        name: String::new(),
        icon: "tb-layout-grid-#6b7aff".to_string(),
        shortcut: "Mod+Space".to_string(),
        centered: false,
        children: vec![
            MenuItemConfig::action(
                "",
                "tb-arrow-big-up-#6b5",
                ItemType::Command,
                "hm workspace prev",
            )
            .with_label(true),
            MenuItemConfig::submenu("", "tb-star-#da3", Vec::new()).with_label(true),
            MenuItemConfig::action(
                "",
                "tb-x-#a33",
                ItemType::Command,
                "hm close-window",
            )
            .with_label(true),
            MenuItemConfig::action(
                "",
                "tb-arrow-big-down-#6b5",
                ItemType::Command,
                "hm workspace next",
            )
            .with_label(true),
            MenuItemConfig::dynamic_menu("", "tb-settings-#3ab", ItemType::System).with_label(true),
            MenuItemConfig::dynamic_menu("", "tb-apps-#d46a3e", ItemType::AppCategories)
                .with_label(true),
        ],
    };

    AppConfig {
        version: 1,
        language: Language::Zh,
        active_preset: "Dark".to_string(),
        theme: default_theme,
        gesture: GestureSettings::default(),
        behavior: BehaviorSettings {
            show_labels_on_children: false,
            ..BehaviorSettings::default()
        },
        menus: vec![main_menu],
    }
}

pub fn config_dir_path() -> Result<PathBuf, ConfigError> {
    let dirs = ProjectDirs::from("io", "halomenu", "HaloMenu").ok_or(ConfigError::NoConfigDir)?;
    Ok(dirs.config_dir().to_path_buf())
}

pub fn config_file_path() -> Result<PathBuf, ConfigError> {
    Ok(config_dir_path()?.join("config.json"))
}

pub fn load_config() -> Result<AppConfig, ConfigError> {
    let path = config_file_path()?;
    load_config_from(&path)
}

pub fn load_config_from(path: &Path) -> Result<AppConfig, ConfigError> {
    if !path.exists() {
        let cfg = default_config();
        let _ = save_config_to(path, &cfg);
        return Ok(cfg);
    }
    let text = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let cfg: AppConfig = serde_json::from_str(&text).map_err(|e| {
        tracing::error!(
            path = %path.display(),
            error = %e,
            "配置文件解析失败（若为旧版配置格式，请手动备份或移走该文件后重试以自动生成新配置）"
        );
        ConfigError::Parse(e)
    })?;
    Ok(cfg)
}

pub fn save_config(cfg: &AppConfig) -> Result<PathBuf, ConfigError> {
    let path = config_file_path()?;
    save_config_to(&path, cfg)?;
    Ok(path)
}

pub fn save_config_to(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let json = serde_json::to_string_pretty(cfg)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|source| ConfigError::Write {
        path: tmp.clone(),
        source,
    })?;
    fs::rename(&tmp, path).map_err(|source| ConfigError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrip() {
        let cfg = default_config();
        let json = serde_json::to_string_pretty(&cfg).unwrap();
        let decoded: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, decoded);
        assert!(decoded.find_menu(None).is_some());
        assert!(decoded.find_menu(Some("main")).is_some());
    }

    #[test]
    fn save_and_load_temp_config() {
        let dir = std::env::temp_dir().join(format!("halomenu_cfg_test_{}", std::process::id()));
        let file = dir.join("config.json");
        let cfg = default_config();
        save_config_to(&file, &cfg).unwrap();
        let loaded = load_config_from(&file).unwrap();
        assert_eq!(loaded.menus.len(), 1);
        assert_eq!(loaded.menus[0].children.len(), 6);
        assert!(
            loaded.menus[0]
                .children
                .iter()
                .any(|c| c.item_type == ItemType::AppCategories)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_root_items_auto_distribute_when_adding_next() {
        let mut cfg = default_config();
        let children = &mut cfg.menus[0].children;
        children.push(MenuItemConfig::action(
            "新动作",
            "tb-apps-#6b7aff",
            ItemType::Command,
            "true",
        ));
        let raw = vec![-1.0; children.len()];
        let computed = crate::geometry::compute_item_angles(&raw, None);
        assert_eq!(computed.len(), 7);
        let step = 360.0 / 7.0;
        for (i, &angle) in computed.iter().enumerate() {
            let expected = i as f64 * step;
            assert!((angle - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn language_defaults_to_zh_and_roundtrips() {
        let mut cfg = default_config();
        assert_eq!(cfg.language, Language::Zh);
        let mut value = serde_json::to_value(&cfg).unwrap();
        value.as_object_mut().unwrap().remove("language");
        let legacy: AppConfig = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.language, Language::Zh);

        cfg.language = Language::En;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"language\":\"en\""));
        let decoded: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.language, Language::En);
    }
}
