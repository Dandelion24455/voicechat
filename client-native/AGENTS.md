# Puff Windows 原生客户端交接

当前维护 Windows x64 原生 GUI 和共用语音核心，保留 --cli。请使用中文，保持服务端、部署、网页和原桌面客户端不变。先读 CHANGELOG.md、WINDOWS.md、COMPATIBILITY.md。使用 build-windows.ps1 验证源码，prebuilt/windows-x64/puff.exe 为当前桌面快照。不要提交本机账号、密码、录音或 target 构建目录。

## 当前进度 · v0.9.1

Windows x64 MSVC 已构建。36 项常规测试、3 项隔离 Windows 测试、1 项合成语音测试及 Clippy 通过。使用专用凭据、临时注册表和回环模拟服务验证旧密码清理、首次登录、重建客户端恢复会话、续期、注销、撤销后拒绝恢复、重新登录和无续期凭据的回退。注册不保存长期会话。未使用真实账号或连接生产环境，真实服务端联调待验证。

## 当前进度 · v0.9.0

请在 Windows 验证旧凭据清理、首次登录、重启自动登录、切换账号和撤销后的重新登录。需要配套新版服务端。预览包为 GNU 交叉编译，正式构建仍用 MSVC。

## 当前进度 · v0.8.0

以 CHANGELOG.md 和 BENCHMARK.md 顶部为准。已实现默认语音增强、独立可选 AEC、接收队列积压控制。下一步优先验证两台机器的端到端延迟、游戏满载、长周期抖动和多人双讲。接收端见 src/audio/playout.rs，合成弱网测试见 src/rtc.rs。下方早期路线保留作为历史背景。

## 下一轮 · 游戏通话降噪

继续音质工作时先读 [AUDIO_QUALITY.md](AUDIO_QUALITY.md)。从 v0.5.0 的发送端原声基线和键盘声对照测试开始，再验证原生 RNNoise。保留设备恢复后的手动开麦规则。文中指标均为待验证目标。

## 版本与提交

用户已要求每次客户端重大修改完成并验证后直接推送到 Dandelion24455/voicechat 的 main 分支。只提交本次客户端相关变更，保留其他工作，禁止强推。若远端有新提交，先核对并整合。客户端专用提交使用 [skip ci] 避免触发旧桌面端构建。推送后核对远端提交。
重大迭代递增次版本号，修复递增补丁号。以 Cargo.toml 为准，同步 Cargo.lock、CHANGELOG.md、Windows 便携版和 SHA256SUMS.txt。运行构建脚本和隔离集成测试，说明未覆盖的实测范围。

## 历史交接记录（仅供原 GNU 控制台快照参考）

## 首次在 Windows 验证

1. 先看 WINDOWS.md、BENCHMARK.md，确认系统和 CPU 架构。新解压时可以在此目录用 Get-FileHash 和 SHA256SUMS.txt 核对文件。prebuilt 是跨平台构建的未签名 x64 GNU 版本，尚未在 Windows 实机执行。
2. 不需要先装 Rust。先在此目录用 PowerShell 执行下列本地检查，逐条检查退出码。测试程序内含 9 个测试，运行它只验证打包时的代码。设备列表仅用于本机诊断。

    .\prebuilt\puff-tests.exe
    .\prebuilt\puff-native.exe --help
    .\prebuilt\puff-native.exe --devices

3. 耳麦自检需要用户戴好耳机、同意使用麦克风并能听提示音。可双击 prebuilt 下的 puff-native.exe 选 2，或执行 .\prebuilt\puff-native.exe --check-audio。自检不登录、不保存录音。测试提示音是否可听由用户确认。列出设备和自检均不需要线上账号。
4. 实际通话使用用户自己的现有账号和房间。由用户在终端输入密码，勿在聊天中索要密码、令牌或持久化凭据。程序默认连 https://dandelions.fun。双击交互模式默认静音入房。两端用不同账号。测试双方声音、静音和恢复、前台游戏中可选的 Ctrl+Alt+M、短时断网重连。游戏空闲和运行时分别记录稳定通话至少 60 秒的 cpu_one_core、working_set 和帧数变化。进程计数不能推断游戏帧率、1% low 或口到耳延迟。未实际测量前不要报告这些结果。
5. 开发时检查 Rust stable MSVC x64、Visual Studio C++ 构建工具、Windows SDK、CMake、NASM。项目根目录即 Cargo.toml 所在位置。原生编译见 build-windows.ps1，产物位于 target/x86_64-pc-windows-msvc/release。修改源码后用新产物复测。预编译文件不会自动更新。请保留已有变更并记录复现步骤。

## 文件与已验证范围

- src/main.rs 维护房间与媒体 WebSocket、心跳、重连和命令。src/api.rs 对接现有 REST 和 WebSocket。src/rtc.rs 使用 str0m 连接 mediasoup 并处理 Opus 和短丢包。
- src/audio.rs 负责 CPAL 采集、重采样、播放和自检。src/cli.rs 解析参数。src/win.rs 包含 Windows 控制台交互、全局静音键与进程数据采样。
- Mac 已通过 9 项单测、本地合成语音与网页双向互通、断线重连和五人测试。Windows 目标仅通过交叉编译、Clippy 与静态检查。Windows 原生 MSVC 脚本尚未实机验证。
- tests 目录内的 macOS 实验脚本依赖同仓库其他目录。Windows 的本地检查无需启动这些服务。
