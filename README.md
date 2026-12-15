# LineIn Player

Windows 桌面音频监听与 VST 效果宿主。麦克风、线路输入和 WASAPI 桌面回环可混入同一条立体声总线，经过效果链和总音量后，同时送往耳机、扬声器或虚拟音频端点。

[![Windows x64 CI](https://github.com/WenqiOfficial/linein-player/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/WenqiOfficial/linein-player/actions/workflows/ci.yml)
[下载 Windows x64 便携版](https://github.com/WenqiOfficial/linein-player/releases/latest) · [版本记录](CHANGELOG.md)

![宽窗调音台，显示输入、VST 效果链、输出和总线](docs/screenshots/workspace.png)

## 开始监听

从发布页下载 Windows x64 ZIP，解压后运行 `linein-gui.exe`。

1. 点「添加输入」，搜索并选择麦克风或桌面回环。选择「跟随系统」会跟随 Windows 默认端点，选择具体设备会固定到该端点。
2. 点「添加输出」，选监听耳机。点「监听」启动，灯亮时再点一次即可停止。输入、输出都收到设备回调后，顶部显示「监听中」。
3. 输入轨可以静音、独奏。总静音控制全部输出。滚轮滚动列表，拖动推子改变增益，双击推子回到 `0 dB`。键盘用 `Tab` 选中推子，左右方向键每次调整 `0.1 dB`。

宽窗并排显示输入、效果链和输出，窄窗可切到「线路」页。滚出视口的设备线路汇总到对应的上边缘或下边缘。总线用两根并行线表示效果链发送和返回。

线路沿信号方向由暗到亮，插口和线路随电平同步变色，接通和断开时用 300 毫秒过渡。在「设置 → 常规 → 界面动画」中，「偏少」保留颜色渐变，「丰富」额外显示恒速光点。光点用 300 毫秒渐显，信号结束约两秒后用 300 毫秒渐隐。

左键或右键点击音量、声像和混合比例的数字即可输入，`Enter` 确认，`Esc` 取消。总音量和启停按钮始终可见。设备离线时可从原轨道重试或换设备，移除后可撤销。「轨道详情」可查看完整名称、声道对、设备实际采样率、回调帧数和队列计数。

<details>
<summary>紧凑线路页与设备选择器</summary>

![窄窗线路页，显示设备、总线和效果链连接](docs/screenshots/wiring.png)

![新建输入时的设备搜索和选择](docs/screenshots/picker.png)

</details>

## 音频与效果

- 支持 Windows WASAPI 共享模式。默认使用设备混音格式，可逐轨指定采样率、设备缓冲及声道对。单声道输入居中，输出到单声道时折叠左右声道。
- 内部总线使用 F32 立体声帧。跨采样率使用带抗混叠滤波的流式重采样，选取一个活动输出作为时钟参考，其余独立设备按队列水位补偿漂移。
- 效果链支持与程序位数匹配的 VST2 DLL、VST3 模块与目录包。可扫描系统或自定义目录、打开插件原生编辑器、调干湿比、切旁路、调整顺序。VST3 主总线支持协商为单声道或立体声，内部可按插件能力使用 F32 或 F64 处理。
- 「效果链预设」保存机架及可恢复的插件状态。载入失败时界面标出失败槽位，当前机架继续工作。会话中的缺失插件保留位置与已保存状态，可原位重试。
- 设置中的 `256 帧 / 48 kHz` 对应每块 `5.33 ms`。设备缓冲、重采样、插件和驱动都会影响实际监听延迟。物理往返延迟仍待接线测量。

## 保存与退出

会话默认存于 `%APPDATA%\linein-player\config.json`，效果链预设存于同目录的 `presets`。设备断开时仍可保存轨道和参数。设置采用同目录临时文件替换，遇到无法解析的旧配置会先保留恢复副本。

启用「关闭窗口时保留在托盘」后，点托盘图标可返回主窗口。托盘菜单可切换总静音或退出。「设置 → 常规 → 退出应用」会等待待写配置落盘。

「设置 → 常规」显示当前版本和实际使用的图形后端，可调整动画、启动监听和关闭窗口时的托盘行为。「音频」显示当前格式，选择采样率和处理块后可预览每块时长，点「应用格式」生效，点「还原」放弃本次选择。「插件目录」可切换系统目录扫描、管理自定义目录和重新扫描。

## 图形兼容与调试

Windows 默认使用 Direct3D 12。图形后端初始化返回错误时，程序会尝试使用 OpenGL。遇到显示兼容问题，可在 PowerShell 中用 `--opengl` 直接以 OpenGL 启动，仅本次生效。

```powershell
.\linein-gui.exe --opengl
.\linein-gui.exe --debug
.\linein-gui.exe --opengl --debug
```

`--debug` 将日志追加到 `linein-gui.exe` 同目录的 `linein-debug.log`。日志时间为 UTC，包含图形后端和显卡名称、窗口焦点与大小变化、界面更新间隔，以及运行错误和崩溃信息。

## 编译与验证

使用 Windows x64、Rustup、MSVC 和 Windows SDK。Rust 版本由 `rust-toolchain.toml` 固定，依赖按 `Cargo.lock` 安装。

```powershell
cargo build --release --workspace --locked
.\target\release\linein-gui.exe
```

```powershell
cargo test --workspace --locked
```

| Crate | 职责 |
| --- | --- |
| `linein-core` | 端点识别与恢复、WASAPI 流、声道映射、时钟、混音和重采样 |
| `vst-host` | 插件扫描、VST2/VST3 宿主、实时效果链、状态与原生编辑器 |
| `linein-gui` | egui 工作区、设备与效果选择器、会话持久化、托盘和设置 |

本机已开流验证 WO Mic → Fosi SK02 / ToDesk 双输出、Voicemeeter 六声道回环，并运行 Steinberg AGain 和 iZotope Insight 2。真机采样格式、漂移仿真、水位、插件实测、复现命令及外部联测条件详见[改进与验收记录](docs/gui-audio-roadmap.md)。

维护者可参阅[发布流程](docs/releasing.md)。
