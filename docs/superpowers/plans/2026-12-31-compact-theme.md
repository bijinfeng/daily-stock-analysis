# 紧凑主题最小修复计划（2026-12-31）

承接 `DESIGN.md` 中用户于 2026-12-31 确认的紧凑主题规范：

- [x] 在 `theme.json` 设置 control-height 28、xs 24、sm 28、text-control 14；触屏验收后将独立 touch 阶梯修正为 48/48/48/56，`touch-target` 48。
- [x] 删除共享控件对默认 md 的 `h-11` 覆盖，保留焦点、占位文案和宽度行为。
- [x] 添加默认/尺寸 bounds 回归测试。
- [x] 项目 `rust-toolchain.toml` 固定本机已有 1.97.1：`rustc 1.97.1 (8bab26f4f 2026-07-14)`，active 为 `1.97.1-aarch64-apple-darwin`，项目文件覆盖生效；未改全局默认。
- [x] `nsh check` 通过：Rust/MSRV 阻塞解除；最小补齐 vendor accessibility 角色表中本地类型要求的 `splitter`，无类型错误。仍报告 19 条 Rust warnings 及三个库缺少 API record 的提示，未扩展清理。
- [x] `nsh test CompactControls.test.tsx` 通过：light/dark 共 2 项，2 passed / 0 failed。修复含冒号文本需 `text:` 前缀的选择器，fixture 改用本地 `ViewProps["onLayout"]` 和 `JSX.Element`，不再使用 `any`。
- [x] 精确 headless macOS bounds（light/dark 相同，无取整或放宽断言）：默认 Button/Input/Select/NumberInput 均 28pt；Button sm 28pt、xs 24pt。未发现外框尺寸偏差，无需再改主题或共享控件。
- [x] `AlertsVisual.test.tsx --target macos --headless`：真实 AppKit 屏幕外渲染浅深 2/2 通过，两个新建规则按钮均为 28pt，表单控件 28pt 且对齐，已查看浅深主题、下拉弹层、960×640 最小窗口截图。修复 Select 360pt 弹层宽度上限，增加宽度回归。
- [x] `TouchControls.test.tsx`：iOS/Android 平台模拟 8 项通过（非真机）。Button/Input/Select/NumberInput 四个尺寸均 48pt；Button/Select ±23.75 命中、±24.25 不命中，步进按钮 48×48 且八处边界点命中。移除 expected-failure 缺口标记。
- [x] `nsh test TouchControls.test.tsx CompactControls.test.tsx`：10 passed / 0 failed；`nsh check` 通过。真实设备触摸与原生字段坐标命中未验证，详见验收报告。
