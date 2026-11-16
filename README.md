# LineIn Player (极轻量 Rust 音频路由播放器 & VST 效果宿主)

![Rust](https://img.shields.io/badge/Language-Rust-orange.svg)
![Platform](https://img.shields.io/badge/Platform-Windows-blue.svg)
![Size](https://img.shields.io/badge/Binary_Size-5.15MB-brightgreen.svg)
![Latency](https://img.shields.io/badge/Latency-~5.3ms-success.svg)

**LineIn Player** 是一款专为 Windows 平台打造的超低延迟、极低资源占用的音频流路由与效果处理宿主工具。

它可以从物理麦克风、线路输入（Line-In）或输出回环（WASAPI Loopback 捕捉系统/应用声音）捕获音频，经由 VST2 / VST3 效果机架串联处理，并分发到物理监听输出（如耳机）以及虚拟声卡输入端（如 VB-CABLE，作为直播或语音通讯软件的虚拟麦克风）。

---

## ✨ 核心特性

- **极低开销与极轻体积**：单一可执行文件打包（仅约 5.15 MB），内存占用约 20MB，启动迅速。
- **矩阵式多路输入与回环**：
  - 支持添加任意数量的物理输入源（麦克风、声卡 Line-In、USB 数字音频输入）。
  - 支持 **WASAPI Loopback 回环捕获**（直接捕获指定扬声器或应用程序的伴奏/游戏声音）。
  - 各输入轨具备独立的音量推子、声相（Pan）旋钮与实时立体声 VU 电平表。
- **双格式 VST 效果机架 (Effect Rack)**：
  - **同时支持 VST2 (`.dll`) 与 VST3 (`.vst3`)** 插件。
  - 串联机架链（顺序处理）：支持自由添加多个效果器（如降噪门限 -> 均衡 EQ -> 动态压缩 -> 空间混响）。
  - 支持单插件一键 **Bypass 旁路**、上下调序与**干湿比 (Wet/Dry)** 平滑调节。
  - **支持唤出插件原生 Windows GUI 界面**：在独立的 Win32 线程窗口中渲染插件界面，调参顺滑且不阻塞音频主线程。
- **多路分发与虚拟麦克风输出**：
  - 主输出可定向到虚拟音频线缆（如 VB-CABLE Input），在 Discord、腾讯会议、OBS 等软件中选择对应虚拟麦克风即可输出处理后的声音。
  - 支持独立添加物理监听设备（如耳机返听），各输出轨独立控制音量与电平监视。
- **自适应重采样与防爆音**：
  - 内部以 48,000Hz 32-bit Float 为主时钟，遇到 44.1kHz、96kHz 或 192kHz 设备时自动线性插值重采样，无缝对齐。
  - 无锁原子环形缓冲区 (`rtrb`) 实现音频硬件回调与处理线程解耦，避免音频毛刺与卡顿。
- **系统托盘与自动持久化**：
  - 点击关闭或最小化按钮可常驻系统托盘静默运行。
  - 自动记忆上次退出时的完整路由和推子状态；配置文件默认存放于 `%APPDATA%\linein-player\config.json`。
  - 支持一键导出/载入场景预设（如“游戏开黑”、“伴奏直播”、“乐器返听”）。

---

## 🏗 工程架构 (Cargo Workspace)

```
linein-player/
├── crates/
│   ├── linein-core/        # 核心音频引擎 (WASAPI 捕获、Loopback、重采样、无锁队列、混音与电平表)
│   ├── vst-host/           # VST2/VST3 动态加载、COM 接口绑定、效果机架与原生 Win32 编辑器窗口托管
│   └── linein-gui/         # 基于 egui + tray-icon 的暗色音频工作站界面与独立主程序入口
├── target/release/
│   └── linein-gui.exe      # 单一便携式二进制成品 (5.15MB)
└── Cargo.toml              # 顶层 Workspace 配置文件
```

---

## 🚀 编译与运行

### 环境要求
- Windows 10 / 11 (x64)
- Rust 1.75+ (MSVC 工具链)

### 构建命令
```bash
# 构建全功能 Release 单文件
cargo build --release -p linein-gui

# 产物位置：
# target/release/linein-gui.exe
```

---

## 📖 使用指南

1. **选择输入源**：
   - 在左侧“输入与捕获源”面板，从下拉菜单中选择你的硬件麦克风或桌面回环设备，点击“➕ 添加”。
   - 可在轨条上实时调节音量增益、左右声相并观察电平跳动。
2. **加载 VST 效果器**：
   - 在中间“VST 效果机架”面板，点击“➕ 载入 VST 插件”。
   - 选择系统中的 `.dll` (VST2) 或 `.vst3` (VST3) 文件。
   - 点击“🎛 打开界面”即可唤出插件自带的原生控制面板调节参数，关闭窗口后插件在后台持续处理音频。
3. **分配输出端（虚拟麦克风 & 监听）**：
   - 在右侧“输出与虚拟麦克风”面板，添加目标设备：
     - 若需要将声音送入语音软件：添加 `CABLE Input (VB-Audio Virtual Cable)`。
     - 若需要实时听取自己的返听：添加 `耳机 (如 Realtek Audio / USB DAC)`。
4. **控制与托盘**：
   - 界面底部可直接控制总音量与总静音。
   - 点击右上角“📌 最小化到托盘”，窗口隐藏并常驻右下角通知区域。
   - 场景预设在关闭时会自动保存，再次打开即刻恢复。
