# ProfilePulse

面向 Windows 的轻量级外设自动切换配置工具。通过内置 WebView2 浏览器抓取外设网页驱动发出的 WebHID 控制指令，由常驻系统托盘的 Rust 后端通过原生 `hidapi` 离线回放，并随前台程序切换自动生效。

## 目录结构

```text
profilepulse/
├── src/                         # React + TypeScript + Tailwind CSS 前端界面
├── src-tauri/                   # Rust 核心引擎、Win32 监听、HID 回放、Windows 服务支持
├── .github/workflows/           # Windows 便携版构建工作流
└── README.md
```

## 快速使用（绿色免安装）

1. 从 [GitHub Releases](https://github.com/qqqianye/ProfilePulse/releases/latest) 下载 `ProfilePulse.exe`，双击运行。Windows 10/11 需已安装 WebView2 Runtime。
2. 打开「设备与动作」→「抓包录制动作」，输入外设网页驱动网址，连接设备后按提示录制切换动作并保存，同时可在每个设备卡片上设置默认回退配置。
3. 打开「应用规则」，为常用程序绑定对应的外设动作。
4. 关闭或最小化主窗口后程序仅保留轻量托盘进程在后台运行，点击托盘图标可随时重新打开设置界面。

## 主要功能

- **前台程序感知**：基于 Windows `SetWinEventHook`（进程外回调，不注入 DLL）监听前台窗口变化，支持管理员权限程序和 UWP 商店应用。
- **Alt+Tab 与瞬态窗口保护**：自动识别 `Alt+Tab` 任务切换界面及忽略列表中的系统进程，长时间停留也不会误触发回退默认配置。
- **网页驱动抓包与去噪**：打开外设网页驱动时固定跟随 Windows 系统代理；录制过程自动过滤心跳/电量轮询噪声、截取 300ms 有效指令，并支持二次对比验证与实时原始报文手动选用。
- **多连接方式与无线休眠补切**：同一设备支持绑定多个 `VID/PID/UsagePage/Usage` 匹配器（如 2.4G 接收器与有线模式共用动作）；无线外设休眠导致发送失败时，按需监听唤醒并在重连后自动补发。
- **Windows 快速切换用户**：仅当前本地控制台会话可通过程序向外设发送 HID 报文。切走时取消待补发任务，切回后按当前规则重新同步，保留手动暂停状态。远程桌面会话暂停发送。
- **Windows 服务支持**：可在「系统设置」中一键注册或卸载 `ProfilePulseService` 系统服务，实现开机高权限自动启动。注册服务时会将程序复制部署至受管理员权限保护的 `%ProgramFiles%\ProfilePulse\ProfilePulse.exe`；更新版本时先从托盘退出旧版本，再运行新版本并点击注册即可覆盖更新（旧版仍在运行时启动新版会弹窗提示），卸载服务时会同步尝试清理该部署文件。也支持命令行管理：
  - `ProfilePulse.exe --install-service`（需管理员权限）
  - `ProfilePulse.exe --uninstall-service`（需管理员权限）
- **统一日志与导出**：所有关键运行状态、切换记录与错误信息统一写入 `%APPDATA%\ProfilePulse\logs\profilepulse.log`（限制单文件最大 1MB，最多保留 1 个），可在「系统设置」中一键导出到指定位置。

## 配置与录制

- 手动输入 VID、PID、UsagePage、Usage 和 Report ID 时统一按十六进制读取，可省略 `0x` 前缀。例如 `10` 表示 `0x10`（十进制 16）。
- 配置保存在 `%APPDATA%\ProfilePulse\config.json`。导入会替换当前配置，已有可读取配置会先备份为同目录的 `config.json.before-import.bak`。删除设备或动作后，失去全部绑定的规则自动停用。
- 抓包只保留首包所属 HID 接口的有效报文。复录时检查接口、报文内容和相邻报文间隔，间隔相差超过 10 ms 会提示。保存同名动作需要确认覆盖。
- 单包延迟上限 5000 ms，动作总延迟上限 10000 ms，回退延迟上限 5000 ms。设备页测试仅尝试发送一次，总览重试会按当前规则处理待补发动作。

## 从源码构建

### 环境要求

- Node.js 20+
- Rust 1.97+（发布流程使用 stable MSVC 工具链，需安装 Visual Studio C++ 桌面开发工具与 Windows SDK）
- Windows 10/11（需已安装 WebView2 Runtime，Win11 默认内置）

### 本地开发与打包

```bash
npm ci
npm run build
cargo build --locked --release --manifest-path src-tauri/Cargo.toml --features custom-protocol
```

MSVC 编译完成后，可执行文件位于 `src-tauri/target/release/profilepulse.exe`，重命名为 `ProfilePulse.exe` 即可直接运行。单文件发布与服务安装使用 MSVC 版本。若使用 Windows GNU 工具链进行本地调试，请保留同目录的 `WebView2Loader.dll`。

### 运行单元测试

```bash
cargo test --manifest-path src-tauri/Cargo.toml
```
