# OrbitDesk 工程交接与架构维护文档（Handover Guide）

> **当前版本 v0.2.2**。本次修复详见 [更新日志](../CHANGELOG.md)。下方架构图中的体积和性能数据沿用 v0.2.1 历史测量。
> 主程序与控制中心共享 `crates/shared/config_store.rs` 和 `session_guard.rs`。回收、扫描与系统恢复逻辑共用原生端 Windows 实现。
> **目标读者**：项目后续研发、架构师、测试工程师、macOS 跨平台移植负责人  
> **适用仓库**：[OrbitDesk](https://github.com/wzx73938-maker/OrbitDesk)

---

## 回收站集成测试

仅在可丢弃的 Windows 虚拟机内运行。测试会把临时文件和目录送入真实系统回收站并还原，检查同名版本、占位保护、历史记录和清空确认框的默认按钮。测试只选择“否”。这两项默认跳过，需在虚拟机内进入 `crates/orbitdesk-native` 后显式启用。

```powershell
$env:ORBITDESK_DISPOSABLE_GUEST = '1'
cargo test --locked --offline --test windows_recycle -- --ignored --test-threads=1
Remove-Item Env:ORBITDESK_DISPOSABLE_GUEST
```

## 一、三进程物理隔离总体架构

为了突破 Chromium WebView2 的 `~300 MB` 提交内存下限与 Windows DX12 驱动 `~127 MB` UMD 常驻下限，OrbitDesk 采用 **纯 Rust 原生桌面引擎 + 独立看门狗 + 物理隔离按需设置端** 的三二进制架构：

```mermaid
flowchart TB
    subgraph Resident["日常常驻进程 (仅 2 个进程 · ~5 MB Private · 0 WebView2 · 0 dGPU)"]
        HOST["orbitdesk.exe (1.50 MB)<br/>crates/orbitdesk-native<br/>纯 Rust tiny-skia + 解析式黑洞 + UpdateLayeredWindow<br/>原生托盘/菜单 + OLE 拖放 + 0-FPS 休眠释放 DIB"]
        GUARD["orbitdesk-guard.exe (0.44 MB)<br/>OpenProcess + WaitForSingleObject<br/>0% CPU 阻塞监听, 强杀/崩溃 <2s 还原桌面与任务栏"]
    end

    subgraph Ephemeral["按需瞬态进程 (平时 0 进程 · 关闭即彻底销毁)"]
        SETTINGS["orbitdesk-settings.exe (3.62 MB)<br/>src-tauri (Tauri v2 + React 19)<br/>4 页签控制中心 + 系统健康体检 + 审计日志查看"]
    end

    subgraph SharedContract["跨进程原子文件契约 (双进程防冲突 PID+Seq 临时写 + sync_all + .bak 回滚)"]
        CFG["%APPDATA%\\OrbitDesk\\orbitdesk.config.json"]
        SG["%LOCALAPPDATA%\\OrbitDesk\\state\\session-guard.json"]
        CACHE["%LOCALAPPDATA%\\OrbitDesk\\icon-cache\\*_64.png"]
        AUDIT["%LOCALAPPDATA%\\OrbitDesk\\logs\\blackhole-audit.jsonl"]
        LOG["%LOCALAPPDATA%\\OrbitDesk\\logs\\orbitdesk.log (<1 MB 滚动)"]
    end

    HOST -- "启动伴生 (--pid)" --> GUARD
    HOST -- "用户点击托盘/菜单按需拉起" --> SETTINGS
    SETTINGS -- "WM_CLOSE 优雅通知 / 配置保存" --> HOST
    HOST <--> CFG
    SETTINGS <--> CFG
    HOST --> SG
    GUARD -. "父进程异常退出时读取并恢复" .-> SG
    HOST --> CACHE
    SETTINGS -- "orbiticon:// 读取" --> CACHE
    HOST --> AUDIT
    SETTINGS -- "只读展示" --> AUDIT
    HOST --> LOG
```

### 关键架构选型备忘（为何放弃常驻 WebView2 与 `wgpu` DX12）
1. **为何放弃常驻 WebView2**：Phase 3.5 实测即便调用 `ICoreWebView2_3::TrySuspend()` + `K32EmptyWorkingSet`，Chromium 多进程仍会保留 `~313 MB` Private Bytes 与 1 个 GPU 进程；因此将 WebView2 物理剥离至按需启动的 `orbitdesk-settings.exe`。
2. **为何放弃常驻 `wgpu` DX12**：Phase 4-M1 实机闸门压测发现，在 Windows 11 25H2 下初始化 `wgpu` DX12 会加载 `d3d12core.dll` / Intel UMD 并提交 `~160 MB` Private Bytes，且即便销毁 `wgpu::Device`/`Instance`，驱动 DLL 仍会在进程内永久滞留 `~127 MB`；而纯 Rust `tiny-skia` + 解析式 CPU 黑洞引擎在 `320×320` 分辨率下单帧仅 `2.6–5.0 ms`（≈198 FPS）、零 GPU 驱动加载，配合直写单 DIB 与休眠缓冲释放将常驻私有内存压至 **`4.55 – 5.09 MB`**、活跃峰值仅 **`11.27 – 11.91 MB`**。

---

## 二、仓库目录结构与模块职责

```text
OrbitDesk/
├── README.md                                  # 项目主说明与用户使用指南
├── CHANGELOG.md                               # 版本与阶段演进日志
├── docs/
│   └── HANDOVER.md                            # 本文档：工程交接、红线与 macOS 移植指南
├── crates/orbitdesk-native/                   # 【核心】纯 Rust 零 WebView2 桌面主宿主工程
│   ├── Cargo.toml                             # 双目标: orbitdesk + orbitdesk-guard
│   └── src/
│       ├── main.rs / lib.rs                   # 启动入口: Panic Hook -> --restore-all -> 单实例 Mutex -> 看门狗 -> Win32 宿主
│       ├── logging.rs                         # <1 MB (512KB×2) 原子滚动日志 + 崩溃优先复原桌面 Panic Hook
│       ├── schema.rs                          # 跨平台版本化配置 Schema (v1, 与 src/shared/schema.ts 1:1 对齐)
│       ├── state.rs                           # SSOT 配置加载/损坏回滚、只读桌面 Diff 同步、一键智能分类、拖入挂载
│       ├── engine/                            # 100% 纯 Rust 跨平台物理与渲染引擎 (零 Win32 依赖!)
│       │   ├── mod.rs                         # DesktopScene & BlackHoleScene 公共契约 + 引擎单元测试
│       │   ├── themes.rs                      # 4 套主题精准调色板 (DeepSpace / ZenPaper / BiolumCanopy / CyberAurora)
│       │   ├── fisheye.rs                     # 闭式 Abramowitz-Stegun erf 鱼眼 + 70ms 意图防抖 + 施密特迟滞
│       │   ├── rope.rs                        # 120Hz Verlet 吊绳 + 二级单摆 + 紧凑态/分页 + 0-FPS 动能休眠
│       │   ├── branch.rs                      # 120Hz 有机树枝 + 双向力矩波 + 花蕾紧凑悬停绽放
│       │   ├── orbit.rs                       # 2.5D 倾斜双环开普勒星轨 + 静止星图 + 悬停时间膨胀静止
│       │   ├── blackhole.rs                   # 解析式 CPU 黑洞 + 多普勒多色频移 + 视界快路径 + 星尘/吞噬/白洞粒子
│       │   └── canvas_renderer.rs             # tiny-skia PixmapMut 直写渲染 + 175% DPI 像素对齐 + 280ms 启动光环 + 空间编辑
│       ├── platform/                          # 跨平台 OS 适配层 (PlatformAdapter Trait 边界)
│       │   ├── mod.rs                         # PlatformAdapter Trait、PID+Seq 原子写 + sync_all + 3 次重试替换
│       │   ├── windows/                       # Windows 10/11 (含 25H2 Build 26200) 完整实现
│       │   │   ├── mod.rs                     # WindowsPlatformAdapter 聚合器
│       │   │   ├── single_instance.rs         # RAII Local\OrbitDesk_NativeHost_SingleInstance_v1 互斥锁与唤醒
│       │   │   ├── monitors.rs                # PerMonitorV2 物理显示器枚举、进程内存诊断、K32EmptyWorkingSet
│       │   │   ├── icons.rs                   # OneDrive 安全只读扫描、长路径/云占位防护、64×64 去预乘 PNG 缓存
│       │   │   ├── recycle_bin.rs             # 5 重前置安全闸门 + IFileOperation + ProgressSink E_ABORT + undelete
│       │   │   ├── desktop_icons.rs           # IFolderView2 FWF_NOICONS 无损显隐 + SysListView32 兜底
│       │   │   ├── system_bar.rs              # Tier 1 零注入自动隐藏/最大化联动 + Tier 2 冲突检测与回滚
│       │   │   └── power_monitor.rs           # 全屏/锁屏/非桌面前景与最大化窗口感知
│       │   └── macos/
│       │       └── mod.rs                     # macOS 桩实现与 Cocoa / NSFileManager / NSWorkspace 接口映射
│       ├── ui/                                # Windows 原生分层窗体与交互层
│       │   ├── app.rs                         # 双分层窗消息循环、WM_DISPLAYCHANGE/DPICHANGED/POWERBROADCAST、热重载与休眠
│       │   ├── layered_window.rs              # Direct-Into-DIB 单缓冲 UpdateLayeredWindow + Win+D 钉固 + 双 OLE IDropTarget
│       │   ├── text_overlay.rs                # 零打包字体 GDI 微软雅黑 Gamma 抗锯齿胶囊与 HUD 合成器
│       │   └── tray_and_menus.rs              # 原生托盘图标、NIF_INFO 中文气泡、三级原生右键菜单、控制中心拉起
│       └── bin/
│           └── orbitdesk-guard.rs             # 0.44 MB 外部防崩溃看门狗二进制
├── src-tauri/                                 # 【按需控制中心】Tauri v2 设置窗 (orbitdesk-settings.exe)
│   ├── Cargo.toml                             # 单目标: orbitdesk-settings (identifier: com.orbitdesk.desktop)
│   ├── tauri.conf.json                        # 仅配置 settings.html 单窗体
│   ├── nsis/
│   │   ├── orbitdesk-phase4.nsi               # 三合一 NSIS 安装/卸载脚本
│   │   └── hooks.nsh                          # 检查文件占用及自启项归属
│   └── src/                                   # 精简设置端后端 (单实例 Mutex、orbiticon://、WM_CLOSE 优雅退出宿主)
├── src/                                       # React 19 + TypeScript 前端 (控制中心 UI + 共享 Schema)
│   ├── shared/                                # schema.ts / themes.ts / ipc.ts
│   ├── store/useOrbitStore.ts                 # Zustand 状态同步
│   └── windows/settings/SettingsApp.tsx       # 4 页签控制中心 + 系统健康体检卡片
├── scripts/
│   ├── build-phase4-installer.ps1             # 一键构建全量 3 个 Release 二进制与 NSIS 安装包
│   └── start-dev.ps1                          # 前端/控制中心热重载辅助脚本
└── qa/
    ├── run-all-qa.ps1                         # 默认执行前四项，隔离会话可执行全部九项
    ├── audit-no-perm-delete.ps1               # 全仓静态红线审计 (扫描全部 44 个 .rs 文件)
    ├── test-crash-recovery.ps1                # --restore-all 与 orbitdesk-guard 强杀恢复实测
    ├── test-soak-200cycles.ps1                # 200 轮连续唤醒/交互/休眠与 GDI/USER/Handle 零泄漏压测
    └── bench-phase4-4scenarios.ps1            # 四场景 + 设置页开关隔离实机内存/CPU/GPU 基准测试
```

---

## 三、绝对不可破坏的 6 条工程红线（Do-Not-Break Invariants）

后续任何迭代修改提交前，必须确保以下 6 条底线 100% 成立：

1. **零物理删除铁律**：
   - 全仓禁止出现 `DeleteFileW/A`、`RemoveDirectoryW/A`、`fs::remove_file`、`fs::remove_dir(_all)`（任何临时文件替换统一走 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`）。
   - 黑洞删除必须经过 `recycle_bin.rs` 的 5 重前置闸门 + `IFileOperationProgressSink::PreDeleteItem` 的 `E_ABORT` 熔断，并执行 `qa/audit-no-perm-delete.ps1` 放行。
2. **只读桌面投影与零丢失**：
   - 严禁移动、重命名或修改用户原生 `Desktop` / `Public Desktop` 目录中的文件；OLE 拖放回传 `DROPEFFECT_NONE` 防止资源管理器移动源文件。
   - 首次启动不自动隐藏图标。恢复失败须保留未完成标记并报告。升级、卸载前先正常退出。
3. **主进程物理零 WebView2 / 零 DX12**：
   - `crates/orbitdesk-native/Cargo.toml` 严禁引入 `tauri`、`wry`、`webview2-com` 或 `wgpu` 等会拉起浏览器子进程或 DX12 UMD 驱动的依赖；所有复杂配置 UI 统一收敛到按需拉起、关闭即销毁的 `orbitdesk-settings.exe`。
4. **单缓冲直写 DIB + 休眠缓冲释放**：
   - `canvas_surface` 必须保持 `render_and_present` 直接在单一 32 位 DIB 上以 `PixmapMut::from_bytes` 原地渲染，禁止重新引入额外的全屏堆 `Pixmap` 副本；进入深休眠必须调用 `release_sleep_buffers()` 保持 `≤ 6 MB` Private Bytes。
5. **100% RAII 句柄与零 Panic**：
   - 新增任何 GDI/USER/COM/Kernel 句柄必须使用 `OwnedDc`、`SelectedGdiObj`、`OwnedGdiObj`、`OwnedIcon`、`OwnedMenu`、`OwnedHandle` 等 RAII 包装，且任何非测试代码中禁止引入裸 `.unwrap()` / `.expect()`。
6. **双进程配置原子一致性**：
   - `crates/orbitdesk-native/src/schema.rs`、`src-tauri/src/schema.rs` 与 `src/shared/schema.ts` 三处结构必须保持字段与 `serde` 命名 1:1 同步，新字段一律带 `#[serde(default)]` 确保老版本配置无缝平滑升级。

---

## 四、开发、构建与 6 门禁发布验收流程

### 环境要求
- Windows 10/11 x64（建议 Win11 22H2–25H2）
- `rustc` / `cargo`（MSVC 工具链，当前验证版本 `1.101.0`）+ Visual Studio C++ 链接器
- `Node.js` ≥ 20 + `npm` / `pnpm`
- `NSIS`（`makensis.exe`，优先自动发现 `%LOCALAPPDATA%\tauri\NSIS*\makensis.exe`）

### 标准发布流水线

```powershell
# 1. 全量构建 3 个 Release 二进制与统一 NSIS 安装包
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-phase4-installer.ps1 -Version '0.2.2'

# 日常检查，默认不操作 Explorer
powershell -NoProfile -ExecutionPolicy Bypass -File .\qa\test-qa-gates.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\qa\run-all-qa.ps1 -SafeOnly

# 仅限一次性 Windows 用户会话。需有桌面快捷方式、原生图标可见、任务栏未自动隐藏
# 会切换桌面图标和任务栏状态，移动鼠标并强制结束测试主程序
powershell -NoProfile -ExecutionPolicy Bypass -File .\qa\run-all-qa.ps1 -IsolatedSession -FullSoak
```

默认检查原生单测、TypeScript 与 Vite、指定 API 静态扫描和控制中心单测。静态检查只覆盖列出的模式。
隔离会话另行构建两端 Release，并实测单实例、Explorer 崩溃恢复和交互压力。省略 -FullSoak 时运行 40 轮。
失败、未执行和通过分开统计。隔离会话中跳过任何一项也会返回非零退出码。

---

## 五、macOS 跨平台移植接手路线图

核心物理与渲染引擎（`crates/orbitdesk-native/src/engine/`）、配置状态与智能分类（`state.rs`）及 4 页签控制中心（`src/` + `src-tauri/`）均已 100% 平台无关。后续切入 macOS 仅需补齐以下两层，**无需修改任何前端或核心引擎代码**：

1. **补齐 `crates/orbitdesk-native/src/platform/macos/mod.rs`（实现 `PlatformAdapter` Trait）**：
   - `list_monitors`：`NSScreen.screens` + `visibleFrame` + `backingScaleFactor`
   - `scan_desktop_entries` / `desktop_watch_dirs`：`~/Desktop`（过滤 `.DS_Store` / `.localized`）
   - `ensure_icon_cached`：`NSWorkspace.sharedWorkspace.iconForFile:` → `CGImage` 64×64 PNG
   - `launch_item`：`NSWorkspace.sharedWorkspace.openURL:`
   - `move_to_trash` / `restore_recent_trash` / `open_trash_folder` / `empty_trash`：`NSFileManager.trashItemAtURL:resultingItemURL:error:`（绝不使用 `removeItemAtURL`！）+ AppleScript/Finder 放回
   - `set_native_desktop_icons_hidden`：`defaults write com.apple.finder CreateDesktop -bool false && killall Finder`（配合退出与看门狗强还原）
   - `set_launch_at_startup`：`~/Library/LaunchAgents/com.orbitdesk.desktop.plist` 或 `SMAppService`
2. **新增 `crates/orbitdesk-native/src/ui_macos/`（薄原生窗口宿主）**：
   - 使用 `NSWindow`（`NSWindowStyleMaskBorderless`, `isOpaque = false`, `backgroundColor = .clear`, `level = kCGDesktopIconWindowLevel + 1`, `collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle]`）
   - 将 `DesktopScene::step_and_render` 与 `BlackHoleScene::render_into` 输出的 Premultiplied RGBA 字节流直接提交给 `CALayer.contents`（`CGImage`）
   - 接入 `NSDraggingDestination`（外部文件拖入黑洞/挂件）、`NSStatusBar` 系统状态栏图标、`NSMenu` 原生右键菜单与 `CoreText` 悬停中文胶囊。

---

## 六、已知边界与 V1.x 后续演进建议

1. **多显示器独立挂件层**：当前 `orbitdesk.exe` 默认锚定主显示器工作区（`primary_monitor()`），且配置 Schema 已预留每锚点 `monitorId` 与归一化坐标；后续可在 `ui/app.rs` 中为每块启用的副屏按需创建独立 `LayeredSurface` 窗口即可扩展全多屏引力场。
2. **代码签名与分发渠道**：对外公开发布建议为 `orbitdesk.exe`、`orbitdesk-guard.exe`、`orbitdesk-settings.exe` 及 NSIS 安装包配置 Authenticode 代码签名（EV/OV 或 Azure Trusted Signing）以消除 Windows SmartScreen 首次运行提示，并提交 WinGet Manifest。
3. **可选增强微创新**：按需扩展 WASAPI 极轻音频低频呼吸响应（默认关闭）与昼夜节律主题自动切换。
