# Changelog

All notable changes to **OrbitDesk（桌面引力场）** are documented in this file.

## 未发布

### 构建与测试

- 修复 Windows 回收站集成测试在图标缓存为空时误将 `--cache-icons` 传给 Rust 测试程序的问题。测试现在会预先缓存桌面图标。两项回收站测试已在 Windows 11 虚拟机中通过，应用运行逻辑未改动。
- 修复隔离桌面测试仍按旧临时目录结构校验、导致合法会话无法启动的问题。回归测试同时检查错误路径会被拒绝。
- 安装脚本、隔离测试和性能测试统一使用 x64 发布目录。打包时若新目录中的程序不完整，脚本会报告缺失文件并停止，避免误用旧程序。
- 控制中心的库目标仅生成 `rlib`，不再生成 Windows 桌面程序用不到的 `staticlib` 和 `cdylib`，减少重复构建的磁盘占用。
- 修复 Rust 测试临时文件遗留在系统临时目录的问题。测试脚本统一隔离临时路径，结束后恢复环境变量，保留失败桌面会话的恢复记录。
- 新增回归检查，覆盖临时目录隔离、清理及环境变量恢复，并在模拟命令失败时验证这些行为。

## [0.2.2] — 2026-12-27

- 首次提取图标交给短时进程，缓存命中时直接复用。动画绘制只读取所需的主题与显示选项，静置后回收空闲堆页。
- 修复发布包中的控制中心依赖本地开发服务器的问题。打包时检查是否内嵌设置页脚本，缺失时中止构建。

- 黑洞按文件核对回收结果。取消、回调失败、缺少回执及无法完整计算目录大小的情况不会记录为成功。未确认时请到原位置和系统回收站核实。
- 白洞按回收对象、原路径和文件身份校验还原，旧记录或匹配不唯一时改用系统回收站。清空前明确提示会永久清空所有驱动器的回收站。
- 主程序与守护进程核对会话、进程身份及启动时间。控制中心隐藏图标前还要确认主画布可见。恢复失败保留待处理状态，紧急恢复失败返回非零退出码。
- 主程序和设置端加锁合并配置。不同字段可并存，冲突的布局会拒绝写入。扫描不完整时保留已有条目。
- 安装和卸载检查目标目录的文件占用。控制中心只向身份核验通过的主程序请求正常退出。
- 更新 QA 脚本，分别报告通过、失败及跳过。交互式测试仅限一次性 Windows 用户会话。
- 修复 Windows 回调只返回回收文件物理路径时无法确认回收的问题。展开短路径后，按路径和文件身份查找系统回收站记录。原生清空确认框默认选中“否”。
- Windows x64 原生主程序和守护进程静态链接 C 运行库。压力测试等待控制中心窗口实际出现，并检查正常关闭和退出码。
- 控制中心在 WebView 初始化完成后再显示。压力测试按标题识别控制中心，避免向启动时的无标题窗口发出关闭请求。
- 修复 Windows 11 切换任务栏自动隐藏时挂件仍停留在原工作区的问题。工作区变更后重新计算画布和黑洞位置。
- 竖屏或高缩放下，编辑工具栏宽度不足时改为两行，确保“磁吸”和“完成”可见并能点击。切回宽屏后自动恢复单行。

## [0.2.1] — 2026-12-26 (Comprehensive Optimization & Production Release)
### Added
- **Single-Instance Mutual Exclusion**: Named Win32 mutex guards in both `orbitdesk.exe` and `orbitdesk-settings.exe` prevent duplicate overlays/tray icons and focus/wake the active instance automatically (`--restore-all` bypasses lock cleanly).
- **External Drag-and-Drop onto Anchors**: Registered secondary COM OLE `IDropTarget` (`ProjectLink` mode) on `OrbitDesk Canvas` allowing external files/shortcuts dropped onto any Rope/Branch/Orbit to mount as read-only projections without moving source files.
- **System Health Checkup Card**: Added live 4-card health diagnostics in Control Center Tab 4 with one-click native host launcher (`launch_native_host`), plus `Esc` confirmation cancel and search quick-clear.
- **6-Gate Master QA Runner**: Added `qa/run-all-qa.ps1` unifying unit tests, frontend build, zero-deletion audit, single-instance gate, crash-watchdog gate, and soak/handle-leak testing (`-FullSoak` for 200 cycles).

### Improved
- **Black Hole Cinematic Visuals & Speed**: Added multi-hue relativistic Doppler shift, 10 twinkling orbiting micro-stardust glints, C1-smooth idle-to-hover energy ramp, and inner pure-black core fast-path (~25–30% faster rendering).
- **Physics Morphology Craft**: Added braided specular thread & metallic dual-ring anchor pins (Rope), luminous sap veins & dewdrop glints (Branch), miniature Schwarzschild core & relativistic time-dilation phase arc (Orbit), and hovered/pressed Edit HUD buttons with magnetic snap cross-lock dots.
- **Instant Wake on External Config Reload**: Reduced config watcher debounce to 35ms (`<80ms` live visual sync out of deep sleep) with zero idle wakeups; upgraded Settings graceful exit to post `WM_CLOSE` (zero ghost tray icons).

---

## [0.2.0] — 2026-12-26 (Phase 4 & Phase 4.5: Pure-Rust Native Engine & Hardening)
### Architecture Milestone
- **Pure-Rust Zero-WebView2 Desktop Engine (`crates/orbitdesk-native`)**: Migrated desktop widgets & Black Hole to pure-Rust `tiny-skia` + analytic CPU Black Hole + `UpdateLayeredWindow` after M1 PoC revealed `wgpu` DX12 UMD retains ~127 MB Private Bytes post-drop.
- **Physically Isolated On-Demand Control Center (`orbitdesk-settings.exe`)**: Decoupled Tauri v2 + React 4-tab Settings into an independent process that exits to **0 WebView2 processes** on close.
- **Direct-Into-DIB Compact Canvas & Sleep Buffer Release**: Eliminated duplicate 15.5 MB heap Pixmaps via `PixmapMut::from_bytes` directly into a single compact DIB; releases DIBs/scratch buffers on deep sleep while DWM keeps widgets visibly composited — achieving **`4.55 MB` idle Private Bytes**, **`11.27 MB` active peak**, **`0%` CPU**, **`0` dGPU PIDs**, and **0 GDI/USER/Handle leaks across 200 soak cycles**.

### Hardening & UX Polish
- Collision-free dual-process atomic config writes (`<file>.<pid>.<seq>.tmp` + `sync_all()` + 3-retry `MoveFileExW`) with `.bak.json` automatic corruption rollback.
- Full Win32 lifecycle coverage: `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, `WM_POWERBROADCAST`, `TaskbarCreated` tray auto-rebuild.
- Global `std::panic::set_hook` restoring native desktop icons & taskbar before writing `<1 MB` rolling log (`orbitdesk.log`); eliminated all non-test `.unwrap()`/`.expect()` panics; 100% RAII GDI/COM/Kernel handle audit.
- Edge-case resilience for long paths (`>260`), Unicode/Emoji names, OneDrive cloud-only placeholders (non-hydrating cache lookup), and Public Desktop permission messages via native tray balloons.
- **70ms Hover Intent Debounce** + **280ms Elastic Launch Click Feedback** + **175% DPI physical pixel snapping** and Gamma-calibrated GDI Chinese label pills.
- Unified 3-binary Windows NSIS Installer (`OrbitDesk_0.2.0_x64-setup.exe`) with pre-uninstall `--restore-all` and startup key cleanup.

---

## [0.1.0] — 2026-12-26 (Phase 1–3.5: Research, MVP & Full Multi-Morphology Foundation)
- Completed Phase 1 open-source research (`TranslucentTB`, `Lively`, `Rainmeter`, Shadertoy black holes), Gravitational Minimalism design system (4 themes), and `PlatformAdapter` (Windows + macOS) contract.
- Built Phase 2 MVP: Win11 25H2 `HWND_BOTTOM` + `Win+D` survival, 5-check Zero Permanent Deletion Recycle Bin + White Hole Undo, `orbitdesk-guard.exe` crash watchdog, Read-Only Desktop Projection + Offline Diff Sync, Verlet Rope & closed-form `erf` Fisheye.
- Added Phase 3 Organic Branch, 2.5D Gravity Orbit (with hover time dilation), Spatial Edit Mode (`Alt+Shift+E` + magnetic snap guides), High-Density Smart Classifier (77+ desktop items), Tier 1/2 Taskbar Engine, and 4-tab Control Center.
- Executed Phase 3.5 WebView2 memory benchmarks establishing the Chromium commit-charge floor (~313 MB) that directly motivated Phase 4's pure-Rust native architecture.
