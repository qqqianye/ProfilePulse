# ProfilePulse

面向 Windows 的轻量级外设自动切换配置工具。通过内置 WebView2 浏览器抓取外设网页驱动发出的 WebHID 控制指令，由常驻系统托盘的 Rust 后端通过原生 `hidapi` 离线回放，并随前台程序切换自动生效。

## 目录结构

```text
profilepulse/
├── release/                     # 绿色便携版可执行文件（直接双击运行，无需安装）
│   ├── ProfilePulse.exe
│   └── WebView2Loader.dll
├── src/                         # React + TypeScript + Tailwind CSS 前端界面
├── src-tauri/                   # Rust 核心引擎、Win32 监听、HID 回放、Windows 服务支持
├── .github/workflows/           # Windows 便携版构建工作流
└── README.md
```

## 快速使用（绿色免安装）

1. 解压后进入 `release/` 目录，直接双击 `ProfilePulse.exe` 运行（需确保 `WebView2Loader.dll` 与 `ProfilePulse.exe` 在同一目录）。
2. 打开「设备与动作」→「抓包录制动作」，输入外设网页驱动网址，连接设备后按提示录制切换动作并保存。
3. 打开「自动规则」，为常用程序绑定对应的外设动作，并配置未命中规则时的默认配置。
4. 关闭或最小化主窗口后程序仅保留轻量托盘进程在后台运行，点击托盘图标可随时重新打开设置界面。

## 主要功能

- **前台程序感知**：基于 Windows `SetWinEventHook`（进程外回调，不注入 DLL）监听前台窗口变化，支持管理员权限程序和 UWP 商店应用。
- **Alt+Tab 与瞬态窗口保护**：自动识别 `Alt+Tab` 任务切换界面及忽略列表中的系统进程，长时间停留也不会误触发回退默认配置。
- **网页驱动抓包与去噪**：打开外设网页驱动时固定跟随 Windows 系统代理；录制过程自动过滤心跳/电量轮询噪声、截取 300ms 有效指令，并支持二次对比验证与实时原始报文手动选用。
- **多连接方式与无线休眠补切**：同一设备支持绑定多个 `VID/PID/UsagePage/Usage` 匹配器（如 2.4G 接收器与有线模式共用动作）；无线外设休眠导致发送失败时，按需监听唤醒并在重连后自动补发。
- **Windows 服务支持**：可在「系统设置」中一键注册或卸载 `ProfilePulseService` 系统服务，实现开机高权限自动启动；也支持命令行管理：
  - `ProfilePulse.exe --install-service`（需管理员权限）
  - `ProfilePulse.exe --uninstall-service`（需管理员权限）
- **统一日志与导出**：所有关键运行状态、切换记录与错误信息统一写入 `%APPDATA%\ProfilePulse\logs\profilepulse.log`（限制单文件最大 1MB，最多保留 1 个），可在「状态总览」或「系统设置」中一键导出到指定位置。

## 从源码构建

### 环境要求

- Node.js 20+
- Rust 1.80+
- Windows 10/11（需已安装 WebView2 Runtime，Win11 默认内置）

### 本地开发与打包

```bash
npm install
npm run build
cargo build --release --manifest-path src-tauri/Cargo.toml --features custom-protocol
```

在 Windows（MSVC 工具链）或 GitHub Actions 上编译时，`WebView2LoaderStatic.lib` 会自动静态合并进 `ProfilePulse.exe`，单文件即可直接运行，无需附带 `WebView2Loader.dll`；若在 Linux 上使用 MinGW 交叉编译，则需要与 `WebView2Loader.dll` 同目录放置。

### 运行单元测试

```bash
cargo test --manifest-path src-tauri/Cargo.toml
```
