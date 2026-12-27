# Puff Windows 原生语音客户端

[迭代记录](CHANGELOG.md) · [兼容性计划](COMPATIBILITY.md) · [Windows x64 便携版](prebuilt/windows-x64/) · [设计预览](Puff-preview.html)

本目录是独立的 Rust 原生语音客户端。Windows x64 桌面窗口使用 Win32、Direct2D 和 DirectWrite，与控制台模式共用 REST、WebSocket、Opus 和 mediasoup UDP 语音内核。运行时不需要浏览器、WebView、Node 或 Go。Apple Silicon macOS 可用于命令行回归测试。

## Windows x64

v0.8.0 增加接收端积压控制，见 [弱网回放测试](BENCHMARK.md)。实时通话默认开启本地智能语音增强（RNNoise、人声检测、柔和衰减、自动增益和限幅），设置或通话中可关闭。命令行入房可加 `--no-rnnoise`，通话中输入 `n` 切换。可在设置中独立选择外放回声消除，或使用命令行 `--aec`。

见 [Windows 使用和验证说明](WINDOWS.md)。双击 puff.exe 打开窗口，--tray 启动到托盘，--cli 使用原交互菜单。自动入房始终静音。直接在命令行传入用户和邀请码时保留原有的开麦默认值。

Windows 原生编译可使用安装了 Visual Studio C++ 桌面工具、Windows SDK、CMake、NASM 和 Rust x64 MSVC 的 Developer PowerShell，在本目录运行以下命令。

```powershell
.\build-windows.ps1
```

脚本会测试、构建并运行 --help 检查。程序生成在 target/x86_64-pc-windows-msvc/release/puff.exe。prebuilt 根目录的旧程序为原 GNU 版控制台快照，不包含 GUI。若 Opus 卡在 MSBuild，可在当前 PowerShell 设置 `$env:CARGO_BUILD_JOBS='1'` 和 `$env:MSBUILDDISABLENODEREUSE='1'` 再试。

两项独立的 Windows 集成测试需要可交互的桌面、本机回环网络和测试凭据存储。测试使用专用凭据名、临时注册表项和模拟 HTTP 响应，不写入实际的开机启动项。请在普通 Windows 用户环境运行。

```powershell
cargo test --release --locked --target x86_64-pc-windows-msvc desktop:: -- --ignored --test-threads=1
```

## 通用命令行

在本目录运行下面的命令，把 alice 和 K7PV 换成已有用户名和四位邀请码。密码在终端隐藏输入。默认连接 https://dandelions.fun。默认入房即开麦。加上 `--muted` 可静音加入，建议佩戴耳机。首次使用可能需要给终端授予麦克风权限。

```sh
./target/release/puff alice K7PV
```

- 输入 `m` 并回车切换静音。静音期间输入设备仍打开，客户端丢弃采集样本，向编码器送入零值。切换时清空采集队列。
- 输入 `v 75` 并回车将本地播放音量设为 75%。范围 0–150%，默认 100%，不改变对方听到的声音。
- 输入 `q` 并回车，或按 Ctrl+C 离开。结束时尝试注销本次登录。
- `ready` 代表收发媒体连接就绪。每五秒打印本次连接的收发帧数、补偿帧数和解码失败次数。两端请使用不同账号。
- 可以用 `PUFF_URL` 指定 HTTPS 服务地址。仅回环地址允许 HTTP。自动化测试用 `PUFF_PASSWORD`，日常使用建议交互输入。
- `--probe input.pcm output.pcm` 用循环输入文件代替麦克风，将解码混音结果写入新文件。两者均为 48 kHz 单声道有符号 16 位小端 PCM。只用于隔离测试房间，普通模式不保存音频。

## macOS 编译

本机验证工具链为 Rust 1.96、Xcode Command Line Tools 和 Homebrew Opus。audiopus_sys 0.2.2 的 OPUS_LIB_DIR 要填安装前缀，它会自行拼接 lib。切换 Opus 路径前如有旧构建缓存，可先执行 `cargo clean --release -p audiopus_sys`。

```sh
export OPUS_LIB_DIR="$(brew --prefix opus)"
cargo build --release --locked
cargo test --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
```

## 结构和边界

| 文件 | 职责 |
|---|---|
| src/cli.rs | 解析设备选择、检查模式和入房参数 |
| src/desktop/ | Win32 消息、托盘、绘制、设置、凭据、登录和语音工作线程 |
| src/win.rs | Windows 交互菜单、全局热键、进程 CPU 和工作集采样 |
| src/api.rs | 登录、按邀请码入房、取得媒体令牌、连接两条信令通道、注销 |
| src/main.rs | 处理信令、心跳、自动重连、命令和会话退出，按 20 ms 周期编码 Opus |
| src/rtc.rs | 使用 str0m Direct API 对接 mediasoup 提供的 ICE、DTLS 和 RTP 参数，独立收发传输、按 SSRC 订阅、解码与短时丢包补偿 |
| src/denoise/echo.rs、dynamics.rs | SpeexDSP 回声消除、人声检测、增益与限幅 |
| src/denoise.rs | 发送端 RNNoise、静音与模式切换时的状态管理 |
| src/audio.rs | CPAL 默认设备、重采样、静音、限长缓冲区、音量与混音、文件测试模式 |

客户端使用 48 kHz 单声道 Opus、32 kbit/s、编码复杂度 5。以现有 SFU 的 UDP 候选为目标，依赖服务器提供可达的媒体地址。设备优先使用 48 kHz，其次选择 44.1 kHz，必要时回退到设备的 8–96 kHz 默认格式。支持线性重采样以及 f32、i16、u16 样本格式。采集和每路播放队列各自最多缓存 100 ms，超限丢弃最早的样本。

- 任一信令连接断开、心跳超时或 ICE 断开时，清空旧队列，重新申请媒体令牌并重建两条信令连接与收发传输。保留静音和音量，重试期间仍可输入命令。房间信令单独中断也会短暂中断声音。
- 依次等待 1、2、4、8、15、15、15、15 秒。媒体就绪并持续 30 秒后重置重试次数。命令行遇到认证过期需要重新登录。GUI 在开启自动登录且有本机凭据时，会在房间请求收到 401 时尝试重新登录。
- 接收端仅在 RTP 序号与时间戳均符合丢失 1–3 个 20 ms 包时尝试补偿。优先用后续 Opus 包携带的冗余信息补上一帧，其余由解码器估算。concealed 表示补偿帧数，不能用来判断原始语音是否完整恢复。
- 尚无 TCP 媒体回退。建议使用耳机。

## 本地互通测试

测试工具独立于原生二进制。需要 macOS arm64、Node 22+、Go、Python 3、Edge、ffmpeg、系统语音 Samantha 和 Daniel。Python 环境需要 playwright、numpy、scipy、psutil。测试使用本地临时数据，不读取项目 .env。服务副本继承原始监听方式，API 和媒体服务可能监听全部网卡，请在可信网络运行。

```sh
bash tests/prepare-macos.sh
python3 tests/lab.py --seconds 30 --five --reconnect
```

准备脚本在 .lab 内构建相同 React 源码的本地版本，显式设置 VITE_API_URL 为回环地址。测试使用原版 Go API、mediasoup、独立 PostgreSQL 和 Redis，端口 18480–18485、UDP 48500–48599。每次测试创建全新数据库和测试账号，结束后停止子进程、清除临时库和接收音频。准备好的组件留在 .lab 供复测。

浏览器仅替换 getUserMedia 的音频输入并从远端 MediaStream 采样。网页和原生端分别循环发送不同的合成报点。测试比较解码音频与两条参考音频的 10 ms RMS 包络，要求最佳整句相关系数大于 0.65，且超过错误参考至少 0.15。测试还检查网页收到的静音与恢复结果。该验证不代表语音主观清晰度、口到耳延迟或真人麦克风效果。

加上 `--reconnect` 后，测试通过回环 TCP 代理切断第一个原生端的两条信令连接，拒绝第一次重连后恢复转发。检查网页旧音轨消失、新音轨出现、静音状态保持，以及解除静音后两个方向的语音包络。该步骤没有注入 UDP 丢包。
