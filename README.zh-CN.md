<p align="center">
  <img src="assets/halomenu.svg" width="96" alt="HaloMenu Logo" />
</p>

<h1 align="center">HaloMenu</h1>

<p align="center">v0.1.0</p>

<p align="center">
  📖 <strong>Language / 语言:</strong> <a href="README.md">English</a> | <a href="README.zh-CN.md"><strong>中文</strong></a>
</p>

**HaloMenu** 是参考 GNOME Shell 扩展 [Fly-Pie](https://github.com/Schneegans/Fly-Pie) 并使用纯 Rust 重建的环形标记菜单（Radial Marking Menu）。

它不依赖 GNOME Shell，已在 **Arch Linux + `niri`** 实测通过；其他 Linux 发行版与桌面环境默认支持（Wayland `wlr-layer-shell` 或 X11 / 透明置顶窗降级后端），尚未逐一实测，需自行测试。

---

## 核心特性

### 交互与触发方式
- **空白桌面 / 画布为空**：长按鼠标右键并拖拽即可唤出菜单，松手即运行目标动作；松手取消时立即释放输入并播放平滑收起淡出动画。
- **有程序正在运行**：按住 **`Ctrl`（默认）** / `Shift` / `Alt` / `Super`，再按住鼠标右键即可唤出并使用。
- **双模式手势**：同时支持 **Point-and-Click**（点击扇区进入子菜单或执行动作、点击中心/父扇区返回、`Esc` 取消）与 **Marking-Mode**（按住划动，默认划动阈值 `320 px`，经拐角判定或停顿超时钻入子菜单，松手提交叶节点）；每级菜单中心坐标严格锁死在弹出/钻入位置，祖先圆环原地收缩不飘移。
- **防误触确认弹窗**：`锁定屏幕`、`休眠挂起`、`重启系统`、`关闭电源` 触发时会先收起菜单，再弹出纯 Rust 绘制的 Qt6 / Breeze 风格圆角确认卡片（`Esc` 取消 / `Enter` 确认）。

### 进程隔离
- 通过 `Command` 启动的程序统一将 `stdin`/`stdout`/`stderr` 重定向至 `/dev/null`，并脱离当前进程组（Unix `process_group(0)` / Windows `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`）。
- HaloMenu 退出、重启或异常崩溃均不会影响已经通过它打开的应用程序。

### 主题与渲染
- **主题预设**：内置 `深色`（`Dark`）预设并支持 `自定义`（`Custom`）；修改任意颜色、尺寸或动画滑块即自动切换为自定义。所有菜单项始终按圆周自动均匀排布，孙级小圆点统一跟随主题色 `grandchild_color`。
- **高锐度纯软件渲染**：基于 `tiny-skia` + `resvg` + `cosmic-text` 实现纯 Rust 软件光栅化，规避 NVIDIA 驱动下透明 EGL/Vulkan Layer-Shell 的黑屏与闪烁；原生支持 `wp_fractional_scale_v1` + `wp_viewporter`（`1.25x` / `1.5x` 分数缩放清晰锐利）。
- **精选图标库与缓存优化**：内置 84 个常用 **Tabler Icons v3.61.0** SVG 图标（兼容旧别名），支持彩色圆底与 `无底色` 透明圆框；自动识别程序图标，无法匹配时渲染单字/大写字母圆形徽章。图标按尺寸分桶缓存，配合预缓存阴影精灵图、三重缓冲 `SlotPool` 与自适应空闲定时器，兼顾低功耗与流畅动画。

### 应用列表与自动分类
- **跨发行版自动扫描**：自动扫描系统、Flatpak、Snap 及 `XDG_DATA_DIRS` 中的 `.desktop` 文件与多尺寸图标（覆盖 `scalable`、`512x512`、`256x256`、`128x128` 等目录及 `/usr/share/pixmaps`，高清优先且支持大小写无关回退）。
- **自动分组与分页**：按 **10 个常见类别**（通讯、网络、开发、终端、办公、影音、图形、游戏、系统、工具）+「**其他**」自动分配；无法识别归类的程序会统一归拢到「其他」，每环最多 10 项并自动分页。新安装程序或部署到其他电脑时同样可自动完成分类。
- **丰富菜单类型**：
  - `AppCategories`：自动分类应用列表。
  - `CustomMenu`：自定义子菜单（如收藏夹等由用户自行配置）。
  - `RunApp`：可视化程序选择器（类似 `Super+D`），自动填入名称、原始图标与启动命令，终端程序自动包裹终端启动。
  - `RunningApps`：跨合成器扫描运行中的窗口（支持 Niri / Hyprland / Sway / i3 / X11 `wmctrl`）。
  - `Command`：执行自定义命令行指令。
  - `System`：系统设置及锁屏/休眠/重启/关机确认动作。

### 可视化菜单与主题编辑器
- 通过 `hm prefs` 打开双栏可视化编辑器，支持菜单项增删改与点击式预览、主题与手势滑块调节、中英双语切换、撤销/重做、JSON 配置导入/导出、Linux 通用开机自启开关以及保存后热重载。

---

## Workspace 结构

```text
HaloMenu/
├── Cargo.toml
├── LICENSE
├── README.md
├── README.zh-CN.md
├── assets/
│   ├── halomenu.svg        # 应用矢量图标
│   ├── halomenu.png        # 512x512 透明 PNG 图标
│   └── icons/tabler/       # 精选 Tabler Icons v3.61.0 SVG 与许可证
└── crates/
    ├── halomenu-core/      # 数据模型、主题预设、极坐标几何、交互状态机、程序/窗口扫描、IPC 协议
    ├── halomenu-render/    # tiny-skia + resvg + cosmic-text 2D 软件渲染与图标/字体缓存
    ├── halomenu-platform/  # Wayland wlr-layer-shell + wl_shm 后端与 winit/softbuffer 降级后端
    ├── halomenu-editor/    # eframe/egui 可视化菜单与主题编辑器
    └── halomenu/           # CLI 与常驻守护进程二进制 (`hm`)
```

---

## 构建与运行

### 环境依赖

已测试环境为 **Arch Linux + `niri`**（Rust stable 及 `wayland`、`libxkbcommon`、`mesa`、`noto-fonts-cjk`、`gcc`、`pkg-config`）。其他 Linux 发行版默认支持，但尚未做过实测，如需使用请自行测试并安装对应的 Wayland / `xkbcommon`。

### 编译与测试

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
```

生成的可执行文件位于 `target/release/hm`（如需兼容旧配置，可自行创建 `halomenu -> hm` 软链接）。

### CLI 与项目内指令

项目内所有 CLI 子命令与菜单动作指令均已统一缩写为 **`hm`**：

```bash
# 守护进程与菜单控制
hm daemon                              # 启动常驻守护进程
hm open --menu main                    # 弹出菜单（支持 -x/-y/--centered/--preview/--hold-mod）
hm toggle                              # 切换显示 / 隐藏
hm close                               # 关闭当前菜单
hm reload                              # 热重载配置
hm status                              # 查看显示后端、配置路径与运行状态
hm list                                # 列出已配置菜单与内置预设
hm stop                                # 停止守护进程

# 编辑器与通用桌面动作（自动适配 Niri / Hyprland / Sway / i3 / KDE / X11）
hm prefs                               # 打开可视化菜单与主题编辑器
hm confirm 关闭电源 hm system poweroff   # 弹出确认卡片后再执行命令
hm workspace prev                      # 切换到上一个工作栏
hm workspace next                      # 切换到下一个工作栏
hm close-window                        # 关闭当前聚焦窗口
hm system lock                         # 锁定屏幕（亦支持 suspend / reboot / poweroff）

# 离屏渲染预览 PNG
hm render-preview preview.png --preset Dark --hover 1 --scale 1.25
```

---

## 致谢

HaloMenu 的环形扇区布局理念、Marking-Mode 手势判定模型与配色灵感源自 Simon Schneegans 的开源项目 **[Fly-Pie](https://github.com/Schneegans/Fly-Pie)**（MIT License）。内置图标精选自 **[Tabler Icons v3.61.0](https://github.com/tabler/tabler-icons)**（Copyright (c) 2020-2026 Paweł Kuna，MIT License，见 `assets/icons/tabler/LICENSE`）。
