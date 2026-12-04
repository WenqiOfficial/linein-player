# 发布维护

根 `Cargo.toml` 的 `[workspace.package]` 保存应用版本。三个 crate 继承该值。修改版本后运行 `cargo check --workspace` 更新 `Cargo.lock`，在 `CHANGELOG.md` 加上对应版本标题和面向用户的亮点。

## 发布步骤

1. 把版本更新合入 `master`，确认 Windows x64 CI 通过。
2. 可在 Actions 的 **Release** 手动运行打包演练。下载 `linein-player-windows-x64` 产物，检查 ZIP、校验文件和发行说明。
3. 从已经进入 `master` 的提交创建同版本标签并推送，例如 `git tag -a v0.1.0 -m 'LineIn Player v0.1.0'`、`git push origin refs/tags/v0.1.0`。`0.2.0-rc.1` 对应 `v0.2.0-rc.1`。
4. 标签工作流重新验证该提交，打包后创建 GitHub Release 草稿。ZIP 和校验文件在 GitHub 上核对摘要后，草稿自动发布。候选版标记为预发布。
5. 在 Releases 下载对应 ZIP，核对 `SHA256SUMS.txt`、解压启动，再检查「设置 → 常规」显示的版本。WASAPI 物理端点、托盘、失焦和 VST 原生编辑器的真机用例见[验收记录](gui-audio-roadmap.md)。

## 发行说明

脚本从已发布版本选取当前提交的祖先标签作为比较基线。稳定版与上一稳定版比较，候选版优先与同版本的上一候选版比较。第一个发布从仓库初始提交开始。

按 `feat`、`fix`、`perf` 和其他变更归类。关联到已合并 PR 的记录优先使用 PR 标题，并按 PR 编号去重。PR 正文可另加一行 `发版说明：用户可见的变化`。直接提交使用标题和短 SHA。上传失败可重跑标签工作流继续处理草稿。

## 预览图

在交互式 Windows 桌面运行原生截图测试，产物写入 `target/acceptance/bus-ports`。可按需将 `LINEIN_TEST_GAIN` 指向本地 AGain VST3，让宽窗图包含实际效果卡。选用宽窗、紧凑线路页和设备选择器三张截图，复查示例名称及布局后更新 `docs/screenshots/`。

```powershell
cargo test --locked -p linein-gui native_workspace_frames -- --ignored --nocapture
```
