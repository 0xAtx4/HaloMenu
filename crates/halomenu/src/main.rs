use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use halomenu_core::{
    IpcCommand, config_file_path, ipc_socket_path, load_config,
};
use halomenu_platform::{detect_backend, run_daemon, send_daemon_command};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "hm",
    version,
    about = "HaloMenu — 跨平台环形标记菜单（参考 Fly-Pie 设计，Rust 重写）"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// 启动常驻守护进程并监听本地 IPC
    Daemon {
        /// 启动后立即弹出一次菜单
        #[arg(long)]
        open: bool,
    },
    /// 弹出环形菜单（若守护进程未运行，将直接报错提示）
    Open {
        /// 菜单 ID 或名称
        #[arg(short, long)]
        menu: Option<String>,
        /// 指定逻辑 X 坐标
        #[arg(short)]
        x: Option<f64>,
        /// 指定逻辑 Y 坐标
        #[arg(short)]
        y: Option<f64>,
        /// 居中弹出
        #[arg(long)]
        centered: bool,
        /// 预览模式
        #[arg(long)]
        preview: bool,
        /// 修饰键按住模式：松开修饰键时触发当前叶节点或关闭菜单（适合 Alt+Q 等组合键）
        #[arg(long)]
        hold_mod: bool,
    },
    /// 切换菜单显示/隐藏
    Toggle {
        /// 菜单 ID 或名称
        #[arg(short, long)]
        menu: Option<String>,
    },
    /// 关闭当前弹出的菜单
    Close,
    /// 打开可视化菜单与主题编辑器
    Prefs,
    /// 弹出确认对话框后再执行命令（用于锁屏、休眠、重启、关机等防误触）
    Confirm {
        /// 操作显示名称（如 锁定屏幕 / 关闭电源）
        label: String,
        /// 用户确认后执行的命令及参数
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<String>,
    },
    /// 关闭当前聚焦窗口（自动适配 Niri / Hyprland / Sway / i3 / KDE / X11）
    CloseWindow,
    /// 执行通用系统动作：lock / suspend / reboot / poweroff
    System {
        /// 动作名称：lock / suspend / reboot / poweroff
        action: String,
    },
    /// 切换上一个/下一个工作栏（自动适配 Niri / Hyprland / Sway / i3 / KDE / X11）
    Workspace {
        /// 方向：prev 或 next
        direction: String,
    },
    /// 通知守护进程热重载配置
    Reload,
    /// 查询守护进程状态与显示后端信息
    Status,
    /// 停止运行中的守护进程
    Stop,
    /// 列出已配置的菜单与主题预设
    List,
    /// 将指定菜单与主题离屏渲染为 PNG（用于预览与视觉回归检查）
    RenderPreview {
        /// 输出 PNG 路径
        output: std::path::PathBuf,
        /// 指定预设名称（默认：深色）
        #[arg(short, long)]
        preset: Option<String>,
        /// 模拟悬停的子项索引
        #[arg(long)]
        hover: Option<usize>,
        /// 画布边长（逻辑像素）
        #[arg(long, default_value_t = 640)]
        size: u32,
        /// DPI 缩放倍率
        #[arg(long, default_value_t = 1.25)]
        scale: f32,
    },
}

fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();
    match cli.command.unwrap_or(Commands::Toggle { menu: None }) {
        Commands::Daemon { open } => {
            let cfg = load_config().context("加载 HaloMenu 配置失败")?;
            let shared = Arc::new(Mutex::new(cfg));
            run_daemon(shared, open).context("运行 HaloMenu 守护进程失败")?;
        }
        Commands::Open {
            menu,
            x,
            y,
            centered,
            preview,
            hold_mod,
        } => {
            let resp = send_daemon_command(&IpcCommand::Open {
                menu,
                x,
                y,
                centered,
                preview,
                hold_mod,
            })
            .context("无法连接 HaloMenu 守护进程，请先运行 `hm daemon`")?;
            println!("{}", resp.message);
        }
        Commands::Toggle { menu } => {
            let resp = send_daemon_command(&IpcCommand::Toggle { menu })
                .context("无法连接 HaloMenu 守护进程，请先运行 `hm daemon`")?;
            println!("{}", resp.message);
        }
        Commands::Close => {
            let resp = send_daemon_command(&IpcCommand::Close)
                .context("无法连接 HaloMenu 守护进程")?;
            println!("{}", resp.message);
        }
        Commands::Prefs => {
            halomenu_editor::run_editor()
                .map_err(|e| anyhow::anyhow!("启动可视化编辑器失败: {e}"))?;
        }
        Commands::Confirm { label, command } => {
            let cmd = command.join(" ");
            halomenu_editor::run_confirm_dialog(label, cmd)
                .map_err(|e| anyhow::anyhow!("启动确认对话框失败: {e}"))?;
        }
        Commands::CloseWindow => {
            match halomenu_core::actions::close_window() {
                halomenu_core::actions::ActionOutcome::Success(_) => {}
                halomenu_core::actions::ActionOutcome::Unsupported(msg)
                | halomenu_core::actions::ActionOutcome::Failed(msg) => {
                    anyhow::bail!("{msg}");
                }
            }
        }
        Commands::System { action } => {
            match halomenu_core::actions::run_system_action(&action) {
                halomenu_core::actions::ActionOutcome::Success(_) => {}
                halomenu_core::actions::ActionOutcome::Unsupported(msg)
                | halomenu_core::actions::ActionOutcome::Failed(msg) => {
                    anyhow::bail!("{msg}");
                }
            }
        }
        Commands::Workspace { direction } => {
            let next = match direction.trim().to_ascii_lowercase().as_str() {
                "next" | "down" | "right" => true,
                "prev" | "previous" | "up" | "left" => false,
                other => anyhow::bail!("不支持的工作栏方向: {other}（请使用 prev 或 next）"),
            };
            match halomenu_core::actions::switch_workspace(next) {
                halomenu_core::actions::ActionOutcome::Success(_) => {}
                halomenu_core::actions::ActionOutcome::Unsupported(msg)
                | halomenu_core::actions::ActionOutcome::Failed(msg) => {
                    anyhow::bail!("{msg}");
                }
            }
        }
        Commands::Reload => {
            let resp = send_daemon_command(&IpcCommand::ReloadConfig)
                .context("无法连接 HaloMenu 守护进程")?;
            println!("{}", resp.message);
        }
        Commands::Status => {
            let backend = detect_backend();
            let cfg_path = config_file_path()?;
            println!("探测显示后端: {}", backend.as_str());
            println!("配置文件路径: {}", cfg_path.display());
            println!("IPC 套接字:   {}", ipc_socket_path().display());
            match send_daemon_command(&IpcCommand::Status) {
                Ok(resp) => {
                    println!(
                        "守护进程状态: 运行中 (backend={}, visible={})",
                        resp.backend, resp.visible
                    );
                }
                Err(_) => {
                    println!("守护进程状态: 未运行");
                }
            }
        }
        Commands::Stop => {
            let resp = send_daemon_command(&IpcCommand::Stop)
                .context("无法连接 HaloMenu 守护进程")?;
            println!("{}", resp.message);
        }
        Commands::List => {
            let cfg = load_config().context("加载配置失败")?;
            println!("已配置菜单 ({}):", cfg.menus.len());
            for m in &cfg.menus {
                println!("  - {} (id={}, 子项数={})", m.name, m.id, m.children.len());
            }
            println!("\n内置主题预设 ({}):", halomenu_core::presets().len());
            for p in halomenu_core::presets() {
                let mark = if p.name == cfg.active_preset { " *" } else { "" };
                println!("  - {}{mark}", p.name);
            }
        }
        Commands::RenderPreview {
            output,
            preset,
            hover,
            size,
            scale,
        } => {
            use std::time::Instant;
            let mut cfg = load_config().unwrap_or_else(|_| halomenu_core::default_config());
            if let Some(p_name) = preset.as_deref()
                && let Some(theme) = halomenu_core::preset_by_name(p_name)
            {
                cfg.theme = theme;
            }
            let menu_cfg = cfg
                .find_menu(None)
                .context("配置中没有可用菜单")?;
            let root = halomenu_core::menus::resolve_menu_with_lang(menu_cfg, cfg.language);
            let logical = size as f64;
            let mut session = halomenu_core::MenuSession::new(
                root,
                halomenu_core::Point::new(logical * 0.5, logical * 0.5),
                (logical, logical),
                cfg.theme,
                cfg.gesture,
                cfg.behavior,
                false,
                Instant::now(),
            );
            if let Some(idx) = hover
                && let Some(child) = session.active_node().children.get(idx)
            {
                let off = halomenu_core::deg_to_offset(child.angle, 120.0);
                let target = halomenu_core::Point::new(logical * 0.5 + off.x, logical * 0.5 + off.y);
                let _ = session.handle_event(halomenu_core::InputEvent::PointerMove {
                    pos: target,
                    mods: Default::default(),
                    now: Instant::now(),
                });
            }
            let pw = (logical * scale as f64).round() as u32;
            let ph = (logical * scale as f64).round() as u32;
            let mut pixmap = tiny_skia::Pixmap::new(pw, ph).context("分配画布失败")?;
            let mut renderer = halomenu_render::HaloRenderer::new();
            renderer.set_language(cfg.language);
            renderer.render_session_at(&mut pixmap, &session, scale, 1.0, Instant::now(), false);

            // Composite over dark desktop-like background so translucent layers read clearly.
            let mut rgba = vec![0u8; (pw * ph * 4) as usize];
            for (dst, src) in rgba
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(pixmap.data().as_chunks::<4>().0.iter())
            {
                let sa = src[3] as f32 / 255.0;
                let inv = 1.0 - sa;
                dst[0] = ((src[0] as f32 + 30.0 * inv).clamp(0.0, 255.0)).round() as u8;
                dst[1] = ((src[1] as f32 + 34.0 * inv).clamp(0.0, 255.0)).round() as u8;
                dst[2] = ((src[2] as f32 + 46.0 * inv).clamp(0.0, 255.0)).round() as u8;
                dst[3] = 255;
            }
            let img = image::RgbaImage::from_raw(pw, ph, rgba).context("转换 PNG 像素失败")?;
            img.save(&output).context("保存 PNG 预览失败")?;
            println!("已输出预览: {} ({}x{})", output.display(), pw, ph);
        }
    }
    Ok(())
}
