# OrbitDesk · 桌面引力场

把常用文件、文件夹和快捷方式挂到桌面的吊绳、树枝或星轨上。鼠标悬停时图标放大，单击打开原文件。你可以按用途重新分组，文件在磁盘上的位置保持不变。

[下载安装版](https://github.com/wzx73938-maker/OrbitDesk/releases/download/v0.2.2/OrbitDesk_0.2.2_x64-setup.exe) · [下载便携版](https://github.com/wzx73938-maker/OrbitDesk/releases/download/v0.2.2/OrbitDesk_0.2.2_x64-portable.zip) · [版本说明与 SHA-256](https://github.com/wzx73938-maker/OrbitDesk/releases/tag/v0.2.2) · [更新日志](CHANGELOG.md)

![OrbitDesk 原生渲染示例，左侧为吊绳，中间为星轨，右侧为黑洞回收站](docs/images/cover.png)

*封面使用原生引擎和示例条目渲染。实际运行时，挂件叠加在你的 Windows 桌面上，图标来自本机。*

## 第一次使用

适用于 Windows x64。控制中心需要 Microsoft Edge WebView2 运行时。v0.2.2 的安装包和程序未签名，请核对下载来源和校验值。

1. **启动。** 安装版从开始菜单打开 OrbitDesk。便携版先完整解压，把三个程序放在同一目录，再双击 `orbitdesk.exe`。
2. **试用挂件。** 首次启动保留 Windows 原生桌面图标。先点击挂件里的一个快捷方式，确认它能打开。想增加条目时，把文件拖到吊绳、树枝或星轨上。
3. **调整位置。** 按 `Alt + Shift + E` 进入空间编辑模式，拖动锚点调整布局。按住 `Alt` 可暂时关闭吸附。再次按快捷键退出编辑。
4. **按需隐藏原生图标。** 左键点击托盘图标，进入「桌面与安全」。确认主程序、守护进程和挂件就绪后再隐藏。随时可按 `Ctrl + Alt + Shift + D` 暂停并显示原生桌面，再按一次恢复。

> **注意拖放目标。** 拖到挂件只会添加入口。拖到黑洞会请求把原文件移入 Windows 回收站。清空系统回收站会永久清除所有驱动器中的回收站内容，包括其他程序删除的文件。

## 控制中心

在「挂件空间」选择现有挂件，或新建吊绳、树枝、星轨。下图用 7 个示例条目展示吊绳设置。可以先选「标准重力」，再调整垂坠弧度和悬停放大倍率。桌面较挤时可开启紧凑收纳。

![用示例数据打开控制中心的挂件空间，显示智能分类、挂件管理、物理手感与放大倍率](docs/images/settings.png)

| 想做什么 | 操作 |
| --- | --- |
| 浏览更多图标 | 鼠标悬停在挂件上，用滚轮翻页 |
| 给常用入口分组 | 在「挂件空间」选择一键智能分类，或手动调整分组 |
| 调整黑洞位置 | 按住 `Alt`，用鼠标左键拖动黑洞 |
| 找回误拖的文件 | 右键黑洞尝试「白洞还原」。旧记录、目标位置被占用或无法确认身份时，请打开系统回收站核实 |
| 调整任务栏和动效 | 打开「任务栏美化」或「主题与性能」 |
| 退出或升级 | 从托盘安全退出，确认原生桌面已恢复后再安装新版本 |

**扩展桌面**下，挂件与黑洞跟随主显示器。控制中心可以移到副屏。切换主屏、调整缩放或更改任务栏自动隐藏后，挂件会依据主屏工作区重新布局。

## 恢复与排查

如果原生图标没有恢复，请从开始菜单选择「OrbitDesk → 恢复原生桌面」，或在程序所在目录运行以下命令。

```powershell
.\orbitdesk.exe --restore-all
```

命令会显示原生图标，并尝试恢复记录中的任务栏状态。若退出码非零，请核对桌面和任务栏设置，保留日志以便排查。这个命令不负责恢复已回收的文件。

| 本机数据 | 位置 |
| --- | --- |
| 布局、设置和备份 | `%APPDATA%\OrbitDesk\` |
| 图标缓存 | `%LOCALAPPDATA%\OrbitDesk\icon-cache\` |
| 运行日志与回收记录 | `%LOCALAPPDATA%\OrbitDesk\logs\` |

配置和日志可能包含本机路径，提交问题前请先脱敏。

## 内存与进程

桌面由 Rust 和 Win32 绘制。正常使用时，`orbitdesk.exe` 负责挂件，`orbitdesk-guard.exe` 负责异常恢复。首次提取图标时会短暂启动一个同名工作进程，完成后退出。只有打开控制中心时才需要 `orbitdesk-settings.exe` 和 WebView2。

在同一台 Windows 11 x64 电脑上，用隔离桌面和 78 个桌面条目对比本次优化前后的构建。分辨率为 2560 × 1600，缩放 175%。启动后等待 10 秒，再做两组各 20 次悬停与离开，每组后静置 10 秒。下表是最后一次采样的主程序与守护进程合计私有字节数，按 MiB 换算。

| 启动条件 | 优化前 | v0.2.2 发布包 |
| --- | ---: | ---: |
| 需要首次提取图标 | 9.63 MiB | 4.50 MiB |
| 已有图标缓存 | 4.34 MiB | 4.50 MiB |

这次优化主要减少首次提取图标后的常驻内存。已有缓存时，本次采样增加约 0.16 MiB。数据不含控制中心和已退出的图标进程，也不代表运行峰值。图标数量、显示缩放和系统环境都会影响结果。

## 从源码构建

使用 Windows x64、Rust MSVC 工具链、Visual Studio C++ 生成工具、Windows SDK、Node.js、pnpm 和 NSIS。请从仓库根目录运行。首次构建需要下载依赖。

```powershell
pnpm install --frozen-lockfile
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-phase4-installer.ps1 -Version 0.2.2
```

安装包输出到 `dist-installer\`。构建脚本先生成前端资源，再启用 `tauri/custom-protocol` 把页面嵌入控制中心。直接用默认参数运行 Cargo 构建设置端会依赖本地开发服务器。

安装脚本和隔离测试都使用各自 Rust 工程下的 `target\x86_64-pc-windows-msvc\release\`，可复用同一套 x64 编译结果。打包时指定 `-SkipBuild` 会直接使用现有程序，请先确认三个程序来自同一版本。只有两个工程都没有这个目录时，脚本才会读取旧的 `target\release\`。

### 开发时的磁盘占用

控制中心只生成供 Rust 程序链接的 `rlib`，省去额外的静态库和动态库。这个改动影响后续构建，已有的编译缓存仍会保留。两个 Rust 工程的缓存分别位于 `crates/orbitdesk-native/target/` 和 `src-tauri/target/`，清理后首次构建会重新编译依赖。

### 测试

Rust 依赖就绪后，可运行以下检查。安全模式运行两个 Rust 库的测试、前端构建和删除接口扫描，会列出跳过的交互项。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\qa\test-qa-gates.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\qa\run-all-qa.ps1 -SafeOnly
```

`run-all-qa.ps1` 为 Rust 测试和隔离桌面测试分别创建临时目录。每项结束后，脚本会恢复原来的 `TEMP` 和 `TMP` 并清理目录。如果桌面测试失败且仍有 `session-guard.json`，脚本会保留该目录并打印路径，方便排查桌面恢复问题。

仅在一次性 Windows 环境中使用 `-IsolatedSession -FullSoak` 或回收站集成测试。它们会操作桌面、移动鼠标、终止测试进程或回收测试文件。更多细节见[架构与测试说明](docs/HANDOVER.md)。

### Windows 11 回归结果（开发版）

在 Windows 11 企业评估版虚拟机中，升级、卸载、崩溃恢复和两项回收站集成测试均通过。回收站测试现在会在初始化前缓存桌面图标，避免 Rust 测试程序误收主程序专用的 `--cache-icons` 参数。

| 场景 | 鼠标交互 | 第 200 轮静置私有内存 | 活动私有内存采样峰值 |
| --- | ---: | ---: | ---: |
| 单屏 | 200 轮 | 3.40 MiB | 5.60 MiB |
| 虚拟双屏 | 200 轮 | 3.50 MiB | 6.03 MiB |

数据仅包含主程序和守护进程，不含控制中心及 WebView2。两轮测试中，GDI 和 USER 对象数从首次到末次采样均未增长。

虚拟双屏覆盖主屏互换、副屏位于左侧或上方、断开和重连。断开副屏时，Windows 可能将控制中心最小化，本轮还原窗口后确认它回到主屏。实体双屏尚未验证。
