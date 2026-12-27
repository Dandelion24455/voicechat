# Puff Windows 原生客户端迭代记录

原始快照来自 Dandelion24455/code 的 `f307e6c`，目录为 `client-native/`。后续桌面开发在同一工作区完成，以下按开发阶段整理，中间界面方案没有独立的 Git 提交。

v0.1.0 至 v0.4.0 是按里程碑补记的版本，旧 EXE 与旧提交保留原样。v0.5.0 起使用 Cargo 版本号构建并验证。

## v0.6.1 · 通话默认降噪

- 桌面端及命令行实时通话默认开启 RNNoise。旧配置首次升级时统一开启一次，之后保存手动选择。入房静音、设备恢复和音量设置不变。
- 命令行 `--no-rnnoise` 可关闭。文件探针默认原声，保留 `--rnnoise` 做对照。

## v0.6.0 · RNNoise 发送端降噪

- 静态集成 Xiph RNNoise v0.1.1 和内置模型。原声默认，设置页和通话中均可切换，桌面版保存选择。CLI 和文件探针支持 `--rnnoise`，控制台通话中用 `n` 切换。
- 在计算发送电平和 Opus 编码前处理两段 10 ms 样本。静音、设备恢复或模式变化都会清除旧状态，恢复后仍需主动开麦。
- 24 项常规测试、2 项 Windows 隔离测试、1 项本地合成中文语音测试通过。测试数据与限制见 [BENCHMARK.md](BENCHMARK.md)。

## v0.5.0 · Windows x64 兼容性与稳定性

- 设置页、命令行 `--version` 和 Windows 文件属性统一读取 Cargo 包版本。

- 使用通用 x86-64 目标和静态 CRT，构建时检查运行库依赖。暂缓早期 Win10 DPI 回退。
- 新增 U8、I32、I64 设备格式和最高 192 kHz 的默认格式回退。修复低采样率转换起始样本偏差。
- 后台监测输入和输出回调，异常时静音、清空缓存并重试。恢复后需主动开麦。退出可中断重试等待。
- 18 项单测覆盖音频转换、设备故障、退避和取消等逻辑。实际设备热插拔与多系统通话待验证。

## v0.4.0 · 橙黑界面

- 界面从多主题试验收敛到网页端橙黑配色（#FF7910、#1A1A1A），保留系统字体、斜体 Puff、加粗标题和房间名。预览 HTML 仅用于设计对照。
- MSVC 发布构建、Clippy、14 项单测和 2 项隔离集成测试通过。模拟账号和房间，覆盖 96、120、144、192 DPI 离屏绘制。新版 GUI 尚未重做真人双向通话、真实开机自启和多系统验证。

## v0.3.0 · Windows x64 原生桌面版

- 使用 Rust、Win32、Direct2D 和 DirectWrite 实现登录、注册、房间列表、创建房间、邀请码加入、成员状态、音量、静音和设备设置。保留 `--cli` 与 `--tray`。
- 默认勾选自动登录，使用 Windows 凭据管理器。开机启动和自动加入上次房间分别设置，初始均关闭。自动入房始终静音。暂未实现临时游客。

## v0.2.0 · Windows 控制台验证

- 验证了原 GNU 快照和本机 MSVC 构建的耳麦提示音与采集。实测入房静音时可听，解除静音后对方能听见。性能采样条件见 [BENCHMARK.md](BENCHMARK.md)。

## v0.1.0 · 最初版本

- 使用 CPAL、Opus 和 str0m 对接现有 mediasoup 服务。保留原 GNU 控制台快照和测试程序于 `prebuilt/`，它们不含桌面界面。

## 实现入口

- `src/desktop/mod.rs` 管理页面与交互，`shell.rs` 处理窗口、托盘和输入，`view.rs`、`paint.rs`、`theme.rs` 负责布局、绘制和颜色。
- `src/desktop/store.rs` 保存偏好和凭据，`worker.rs` 通过 Request 和 Event 在 UI 线程与 Tokio 工作线程间传递请求和结果。
- `src/api.rs` 负责 HTTPS 与双 WebSocket，`src/main.rs` 管理通话、重连和 Opus 发送，`src/rtc.rs` 处理 WebRTC 传输和解码，`src/audio.rs` 处理采集、重采样、混音和播放。

构建和使用见 [WINDOWS.md](WINDOWS.md)。下一阶段见 [Windows 兼容性计划](COMPATIBILITY.md)。
