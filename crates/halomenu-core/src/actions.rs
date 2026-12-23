use std::process::{Command, Stdio};

use tracing::{info, warn};

use crate::model::ItemType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    Success(String),
    Unsupported(String),
    Failed(String),
}

pub fn execute_action(item_type: &ItemType, data: &str, notify_on_error: bool) -> ActionOutcome {
    execute_action_with_lang(item_type, data, notify_on_error, crate::model::Language::Zh)
}

pub fn execute_action_with_lang(
    item_type: &ItemType,
    data: &str,
    notify_on_error: bool,
    lang: crate::model::Language,
) -> ActionOutcome {
    info!(?item_type, data, "执行 HaloMenu 动作");

    let outcome = match item_type {
        ItemType::Command | ItemType::RunApp => run_shell_command(data, lang),
        other => ActionOutcome::Unsupported(if lang.is_en() {
            format!("Container type {:?} cannot be executed directly", other)
        } else {
            format!("菜单容器类型 {:?} 不能直接执行", other)
        }),
    };

    if notify_on_error {
        match &outcome {
            ActionOutcome::Unsupported(msg) => {
                warn!("{msg}");
                let title = if lang.is_en() {
                    "HaloMenu Notice"
                } else {
                    "HaloMenu 提示"
                };
                notify_user(title, msg);
            }
            ActionOutcome::Failed(msg) => {
                warn!("{msg}");
                let title = if lang.is_en() {
                    "HaloMenu Action Failed"
                } else {
                    "HaloMenu 执行失败"
                };
                notify_user(title, msg);
            }
            ActionOutcome::Success(_) => {}
        }
    }

    outcome
}

fn strip_deleted_suffix(path: &str) -> String {
    path.strip_suffix(" (deleted)").unwrap_or(path).to_string()
}

fn split_simple_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_token = true;
            }
            None if ch.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            None => {
                cur.push(ch);
                in_token = true;
            }
        }
    }
    if in_token {
        args.push(cur);
    }
    args
}

pub fn notify_user(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = notify_rust::Notification::new()
            .summary(title)
            .body(body)
            .appname("HaloMenu")
            .show();
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (title, body);
    }
}

pub fn command_exists(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return true;
        }
        #[cfg(target_os = "windows")]
        {
            let exe = dir.join(format!("{bin}.exe"));
            if exe.is_file() {
                return true;
            }
        }
    }
    false
}

fn detach_command(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd
}

fn run_shell_command(cmd: &str, lang: crate::model::Language) -> ActionOutcome {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return ActionOutcome::Failed(if lang.is_en() {
            "Command is empty".to_string()
        } else {
            "命令为空".to_string()
        });
    }

    // Resolve bare `hm ...` / `halomenu ...` commands (such as `hm prefs`,
    // `hm workspace prev`, `hm close-window`) via the currently running executable
    // so internal shorthand works even when `halomenu` is not in PATH.
    // Strip Linux's " (deleted)" suffix so rebuilding while the daemon runs stays valid.
    let is_self_cmd = trimmed == "hm"
        || trimmed.starts_with("hm ")
        || trimmed == "halomenu"
        || trimmed.starts_with("halomenu ");
    let use_self = trimmed == "hm"
        || trimmed.starts_with("hm ")
        || !command_exists("halomenu");
    if is_self_cmd
        && use_self
        && let Ok(exe) = std::env::current_exe()
    {
        let clean_exe = strip_deleted_suffix(&exe.to_string_lossy());
        let owned_args = split_simple_args(trimmed);
        let args: Vec<&str> = owned_args.iter().skip(1).map(String::as_str).collect();
        return spawn_args(&clean_exe, &args);
    }

    #[cfg(unix)]
    let res = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(trimmed);
        detach_command(&mut c).spawn()
    };

    #[cfg(windows)]
    let res = {
        let mut c = Command::new("cmd");
        c.args(["/C", trimmed]);
        detach_command(&mut c).spawn()
    };

    match res {
        Ok(_) => ActionOutcome::Success(if lang.is_en() {
            format!("Launched command: {trimmed}")
        } else {
            format!("已启动命令: {trimmed}")
        }),
        Err(e) => ActionOutcome::Failed(if lang.is_en() {
            format!("Failed to launch command ({trimmed}): {e}")
        } else {
            format!("启动命令失败 ({trimmed}): {e}")
        }),
    }
}

fn spawn_args(bin: &str, args: &[&str]) -> ActionOutcome {
    let mut c = Command::new(bin);
    c.args(args);
    match detach_command(&mut c).spawn() {
        Ok(_) => ActionOutcome::Success(format!("已执行: {bin} {}", args.join(" "))),
        Err(e) => ActionOutcome::Failed(format!("执行 {bin} 失败: {e}")),
    }
}

/// Closes the currently focused window using whichever compositor / desktop
/// environment is active on Linux.
pub fn close_window() -> ActionOutcome {
    #[cfg(target_os = "linux")]
    {
        let niri_sock = std::env::var_os("NIRI_SOCKET").is_some();
        let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
        let sway = std::env::var_os("SWAYSOCK").is_some();
        let i3 = std::env::var_os("I3SOCK").is_some();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let has_display = std::env::var_os("DISPLAY").is_some();

        if let Some((bin, args)) = select_linux_close_window_cmd(
            niri_sock,
            hypr,
            sway,
            i3,
            &desktop,
            has_display,
            command_exists,
        ) {
            return spawn_args(bin, &args);
        }
        ActionOutcome::Unsupported("未检测到受支持的关闭窗口工具".to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        ActionOutcome::Unsupported("当前平台暂不支持通用关闭窗口指令".to_string())
    }
}

#[cfg(target_os = "linux")]
fn select_linux_close_window_cmd(
    niri_sock: bool,
    hypr: bool,
    sway: bool,
    i3: bool,
    desktop: &str,
    has_display: bool,
    has_bin: fn(&str) -> bool,
) -> Option<(&'static str, Vec<&'static str>)> {
    if niri_sock && has_bin("niri") {
        return Some(("niri", vec!["msg", "action", "close-window"]));
    }
    if hypr && has_bin("hyprctl") {
        return Some(("hyprctl", vec!["dispatch", "killactive"]));
    }
    if sway && has_bin("swaymsg") {
        return Some(("swaymsg", vec!["kill"]));
    }
    if i3 && has_bin("i3-msg") {
        return Some(("i3-msg", vec!["kill"]));
    }
    if desktop.to_ascii_uppercase().contains("KDE") {
        if has_bin("qdbus6") {
            return Some((
                "qdbus6",
                vec![
                    "org.kde.kglobalaccel",
                    "/component/kwin",
                    "org.kde.kglobalaccel.Component.invokeShortcut",
                    "Window Close",
                ],
            ));
        }
        if has_bin("qdbus") {
            return Some((
                "qdbus",
                vec![
                    "org.kde.kglobalaccel",
                    "/component/kwin",
                    "org.kde.kglobalaccel.Component.invokeShortcut",
                    "Window Close",
                ],
            ));
        }
    }
    if has_display && has_bin("xdotool") {
        return Some(("xdotool", vec!["getactivewindow", "windowclose"]));
    }
    if has_display && has_bin("wmctrl") {
        return Some(("wmctrl", vec!["-c", ":ACTIVE:"]));
    }
    if has_bin("niri") {
        return Some(("niri", vec!["msg", "action", "close-window"]));
    }
    None
}

/// Runs a portable Linux system power/lock action (`lock` / `suspend` / `reboot` / `poweroff`).
pub fn run_system_action(action: &str) -> ActionOutcome {
    #[cfg(target_os = "linux")]
    {
        let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        if let Some((bin, args)) =
            select_linux_system_cmd(action, hypr, &desktop, command_exists)
        {
            return spawn_args(bin, &args);
        }
        ActionOutcome::Unsupported(format!("未检测到受支持的系统命令: {action}"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        ActionOutcome::Unsupported(format!("当前平台暂不支持系统动作: {action}"))
    }
}

#[cfg(target_os = "linux")]
fn select_linux_system_cmd(
    action: &str,
    hypr: bool,
    desktop: &str,
    has_bin: fn(&str) -> bool,
) -> Option<(&'static str, Vec<&'static str>)> {
    match action.trim().to_ascii_lowercase().as_str() {
        "lock" => {
            if hypr && has_bin("hyprlock") {
                return Some(("hyprlock", vec![]));
            }
            for locker in ["swaylock", "gtklock", "i3lock"] {
                if has_bin(locker) {
                    return Some((locker, vec![]));
                }
            }
            if desktop.to_ascii_uppercase().contains("KDE") {
                if has_bin("qdbus6") {
                    return Some(("qdbus6", vec!["org.freedesktop.ScreenSaver", "/ScreenSaver", "Lock"]));
                }
                if has_bin("qdbus") {
                    return Some(("qdbus", vec!["org.freedesktop.ScreenSaver", "/ScreenSaver", "Lock"]));
                }
            }
            if has_bin("loginctl") {
                return Some(("loginctl", vec!["lock-session"]));
            }
            if has_bin("xdg-screensaver") {
                return Some(("xdg-screensaver", vec!["lock"]));
            }
            None
        }
        "suspend" | "reboot" | "poweroff" => {
            let act = match action.trim().to_ascii_lowercase().as_str() {
                "suspend" => "suspend",
                "reboot" => "reboot",
                _ => "poweroff",
            };
            if has_bin("systemctl") {
                Some(("systemctl", vec![act]))
            } else if has_bin("loginctl") {
                Some(("loginctl", vec![act]))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Switches to the previous (`next = false`) or next (`next = true`) workspace
/// using whichever compositor / desktop environment is active on Linux.
pub fn switch_workspace(next: bool) -> ActionOutcome {
    #[cfg(target_os = "linux")]
    {
        let niri_sock = std::env::var_os("NIRI_SOCKET").is_some();
        let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
        let sway = std::env::var_os("SWAYSOCK").is_some();
        let i3 = std::env::var_os("I3SOCK").is_some();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let has_display = std::env::var_os("DISPLAY").is_some();

        if let Some((bin, args)) = select_linux_workspace_cmd(
            next,
            niri_sock,
            hypr,
            sway,
            i3,
            &desktop,
            has_display,
            command_exists,
        ) {
            return spawn_args(bin, &args);
        }
        ActionOutcome::Unsupported("未检测到受支持的桌面/合成器工作区切换工具".to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = next;
        ActionOutcome::Unsupported("当前平台暂不支持通用工作区切换指令".to_string())
    }
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn select_linux_workspace_cmd(
    next: bool,
    niri_sock: bool,
    hypr: bool,
    sway: bool,
    i3: bool,
    desktop: &str,
    has_display: bool,
    has_bin: fn(&str) -> bool,
) -> Option<(&'static str, Vec<&'static str>)> {
    if niri_sock && has_bin("niri") {
        let act = if next {
            "focus-workspace-down"
        } else {
            "focus-workspace-up"
        };
        return Some(("niri", vec!["msg", "action", act]));
    }
    if hypr && has_bin("hyprctl") {
        let target = if next { "e+1" } else { "e-1" };
        return Some(("hyprctl", vec!["dispatch", "workspace", target]));
    }
    if sway && has_bin("swaymsg") {
        let target = if next { "next" } else { "prev" };
        return Some(("swaymsg", vec!["workspace", target]));
    }
    if i3 && has_bin("i3-msg") {
        let target = if next { "next" } else { "prev" };
        return Some(("i3-msg", vec!["workspace", target]));
    }
    let desktop_upper = desktop.to_ascii_uppercase();
    if desktop_upper.contains("KDE") {
        let method = if next {
            "nextDesktop"
        } else {
            "previousDesktop"
        };
        if has_bin("qdbus6") {
            return Some(("qdbus6", vec!["org.kde.KWin", "/KWin", method]));
        }
        if has_bin("qdbus") {
            return Some(("qdbus", vec!["org.kde.KWin", "/KWin", method]));
        }
    }
    if has_display && has_bin("wmctrl") {
        let script = if next {
            "cur=$(wmctrl -d | awk '$2 == \"*\" {print $1}'); wmctrl -s $((cur + 1))"
        } else {
            "cur=$(wmctrl -d | awk '$2 == \"*\" {print $1}'); wmctrl -s $((cur > 0 ? cur - 1 : 0))"
        };
        return Some(("sh", vec!["-c", script]));
    }
    if has_display && has_bin("xdotool") {
        let key = if next {
            "ctrl+alt+Down"
        } else {
            "ctrl+alt+Up"
        };
        return Some(("xdotool", vec!["key", key]));
    }
    if has_bin("niri") {
        let act = if next {
            "focus-workspace-down"
        } else {
            "focus-workspace-up"
        };
        return Some(("niri", vec!["msg", "action", act]));
    }
    None
}

/// Returns the XDG autostart `.desktop` path on Linux (`None` on Windows/macOS).
#[cfg(target_os = "linux")]
pub fn autostart_desktop_path() -> Option<std::path::PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(xdg).join("autostart/halomenu.desktop"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| std::path::PathBuf::from(home).join(".config/autostart/halomenu.desktop"))
}

#[cfg(not(target_os = "linux"))]
pub fn autostart_desktop_path() -> Option<std::path::PathBuf> {
    None
}

/// Checks whether Linux XDG autostart is currently enabled for HaloMenu.
pub fn is_autostart_enabled() -> bool {
    autostart_desktop_path().is_some_and(|p| p.is_file())
}

#[cfg(target_os = "linux")]
fn build_autostart_desktop_entry(exe_path: &str) -> String {
    let clean = strip_deleted_suffix(exe_path.trim());
    let exec_bin = if clean.contains(char::is_whitespace) {
        format!("\"{clean}\"")
    } else {
        clean
    };
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Name=HaloMenu\n\
Comment=Radial marking menu daemon\n\
Exec={exec_bin} daemon\n\
Icon=halomenu\n\
Terminal=false\n\
Categories=Utility;\n\
X-GNOME-Autostart-enabled=true\n"
    )
}

/// Enables or disables Linux XDG autostart by writing/removing `halomenu.desktop`.
/// Windows and macOS are intentionally unsupported for now.
pub fn set_autostart_enabled(enabled: bool) -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(target_os = "linux")]
    {
        let Some(path) = autostart_desktop_path() else {
            return Err("无法确定 XDG 配置目录".to_string());
        };
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("无法获取当前程序路径: {e}"))?;
            let content = build_autostart_desktop_entry(&exe.to_string_lossy());
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("创建 autostart 目录失败: {e}"))?;
            }
            std::fs::write(&path, content)
                .map_err(|e| format!("写入开机自启文件失败: {e}"))?;
            Ok(Some(path))
        } else {
            if path.exists() {
                std::fs::remove_file(&path)
                    .map_err(|e| format!("移除开机自启文件失败: {e}"))?;
            }
            Ok(Some(path))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = enabled;
        Err("当前平台暂不支持开机自启配置".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_command_returns_failed() {
        let res = execute_action(&ItemType::Command, "   ", false);
        assert!(matches!(res, ActionOutcome::Failed(_)));
    }

    #[test]
    fn strip_deleted_suffix_cleans_linux_replaced_exe() {
        assert_eq!(
            strip_deleted_suffix("/home/user/halomenu (deleted)"),
            "/home/user/halomenu"
        );
        assert_eq!(
            strip_deleted_suffix("/home/user/halomenu"),
            "/home/user/halomenu"
        );
    }

    #[cfg(unix)]
    #[test]
    fn detached_child_uses_separate_process_group() {
        let mut c = Command::new("sh");
        c.args(["-c", "ps -o pgid= -p $$"]);
        detach_command(&mut c);
        let out = c.stdout(Stdio::piped()).output().unwrap();
        let child_pgid: u32 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap();
        let self_out = Command::new("ps")
            .args(["-o", "pgid=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        let self_pgid: u32 = String::from_utf8_lossy(&self_out.stdout)
            .trim()
            .parse()
            .unwrap();
        assert_ne!(child_pgid, self_pgid);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn select_linux_workspace_cmd_picks_active_compositor() {
        let all_yes = |_: &str| true;
        let only_wmctrl = |b: &str| b == "wmctrl";
        let only_qdbus6 = |b: &str| b == "qdbus6";

        assert_eq!(
            select_linux_workspace_cmd(false, true, false, false, false, "", false, all_yes),
            Some(("niri", vec!["msg", "action", "focus-workspace-up"]))
        );
        assert_eq!(
            select_linux_workspace_cmd(true, false, true, false, false, "", false, all_yes),
            Some(("hyprctl", vec!["dispatch", "workspace", "e+1"]))
        );
        assert_eq!(
            select_linux_workspace_cmd(false, false, false, true, false, "", false, all_yes),
            Some(("swaymsg", vec!["workspace", "prev"]))
        );
        assert_eq!(
            select_linux_workspace_cmd(true, false, false, false, false, "KDE", false, only_qdbus6),
            Some(("qdbus6", vec!["org.kde.KWin", "/KWin", "nextDesktop"]))
        );
        let x11 = select_linux_workspace_cmd(
            true,
            false,
            false,
            false,
            false,
            "XFCE",
            true,
            only_wmctrl,
        );
        assert_eq!(x11.map(|(b, _)| b), Some("sh"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn select_linux_close_and_system_cmds_pick_portable_tools() {
        let all_yes = |_: &str| true;
        let only_loginctl = |b: &str| b == "loginctl";
        let only_wmctrl = |b: &str| b == "wmctrl";

        assert_eq!(
            select_linux_close_window_cmd(true, false, false, false, "", false, all_yes),
            Some(("niri", vec!["msg", "action", "close-window"]))
        );
        assert_eq!(
            select_linux_close_window_cmd(false, true, false, false, "", false, all_yes),
            Some(("hyprctl", vec!["dispatch", "killactive"]))
        );
        assert_eq!(
            select_linux_close_window_cmd(false, false, false, false, "XFCE", true, only_wmctrl),
            Some(("wmctrl", vec!["-c", ":ACTIVE:"]))
        );
        assert_eq!(
            select_linux_system_cmd("lock", true, "", all_yes),
            Some(("hyprlock", vec![]))
        );
        assert_eq!(
            select_linux_system_cmd("lock", false, "", only_loginctl),
            Some(("loginctl", vec!["lock-session"]))
        );
        assert_eq!(
            select_linux_system_cmd("poweroff", false, "", only_loginctl),
            Some(("loginctl", vec!["poweroff"]))
        );
        assert_eq!(
            select_linux_system_cmd("suspend", false, "", all_yes),
            Some(("systemctl", vec!["suspend"]))
        );
    }

    #[test]
    fn split_simple_args_preserves_quoted_labels() {
        assert_eq!(
            split_simple_args("hm confirm \"Lock Screen\" hm system lock"),
            vec!["hm", "confirm", "Lock Screen", "hm", "system", "lock"]
        );
        assert_eq!(
            split_simple_args("hm confirm 锁定屏幕 hm system lock"),
            vec!["hm", "confirm", "锁定屏幕", "hm", "system", "lock"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn autostart_desktop_entry_cleans_deleted_and_quotes_spaces() {
        let plain = build_autostart_desktop_entry("/home/u/HaloMenu/target/release/hm (deleted)");
        assert!(plain.contains("Exec=/home/u/HaloMenu/target/release/hm daemon\n"));
        assert!(plain.contains("X-GNOME-Autostart-enabled=true\n"));

        let spaced = build_autostart_desktop_entry("/home/my user/bin/hm");
        assert!(spaced.contains("Exec=\"/home/my user/bin/hm\" daemon\n"));
    }
}
