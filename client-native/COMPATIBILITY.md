# Windows 兼容性计划（分阶段验证）

目标为 Windows 10 1507 起及 Windows 11 的全部 x64 桌面版本，包括 LTSC。优先用 Intel 九代酷睿和 AMD Ryzen 3000 及更新平台测试，不设 CPU 型号限制。暂不承诺 32 位、ARM64 原生版和 Windows 7/8。

## 本轮结果

- 按当前范围暂缓早期 Windows 10 DPI 兼容。当前仍需新版 DPI 接口。
- Windows x64 固定通用 CPU 基线，静态链接 CRT，构建脚本检查 DLL 依赖。未在全新系统实测。
- 扩展音频格式，加入设备故障检测和恢复，模拟错误和重试已通过。物理拔插、默认设备切换、蓝牙及睡眠唤醒仍需实测。

## 上一版风险

检查对象为橙黑桌面版 MSVC x64 发布程序，SHA-256 为 `DD80A940914C211F65B1D1A2B7D7948F9D2E67AE4C4B10F2C28555B79814AA5C`。

1. EXE 静态导入 [SetProcessDpiAwarenessContext](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setprocessdpiawarenesscontext) 和 [GetDpiForSystem](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-getdpiforsystem)，分别要求 Windows 10 1703 和 1607。旧系统可能在启动时失败。
2. 上一版依赖 VCRUNTIME140.dll，干净系统可能缺少该运行库。
3. 本次 Opus 构建预设 SSE、SSE2，未强制 SSE4.1 和 AVX。仍需验证完整发布程序及其他依赖。

## 验证顺序

- [x] 静态链接 MSVC 运行库，复核 EXE 导入表和 Opus 编译选项。
- [ ] 优先在干净的 Windows 10 1507、1607、1809、21H2、22H2 和 Windows 11 21H2、23H2、24H2 及后续版本验证，再补齐其余版本。记录系统构建号、CPU、音频设备、驱动、程序哈希和结果。
- [ ] 测试注册登录、托盘、自启、自动入房静音、快捷键、网页登录互通、重连和休眠唤醒。
- [ ] 真机验证板载、USB、蓝牙、2.4G 和外置声卡。覆盖设备支持的 44.1/48/96/192 kHz、不同输入输出格式、热插拔、默认设备变化、独占与权限拒绝。
- [ ] 验证多显示器缩放、核显、独显、远程桌面及图形异常回退。测量待机、四人通话和游戏并行负载，观察 24 小时资源变化。

自动化测试和静态检查不能代替目标系统的实际启动及通话测试。尚未完成全版本认证。
