# 共享控件最终修复说明

以 `2027-01-01-ui-fixes.md` 为最终集成结果；保留桌面24/28/28/32、触屏48。

## Motion inventory

- Tabs、展开按钮：沿用库反馈；selected/expanded为语义状态，关闭动效也可辨。
- 导航Sheet：库开闭与焦点返回，正式SheetHeader/SheetTitle，不新加整页滑动。
- 按钮disabled：静态中性前景/背景，disabled不响应hover/press；不靠降低整体透明度制造不可读文字。

## 修复

- TabsTrigger去掉外层Text；`split`保留selected/labelClass响应性，避免解构props造成一次性颜色快照；库本身仍拥有实际tab选择状态。
- 原生树role与Tab/方向键/Enter、选中后颜色更新均有断言。测试中的click不一定给headless键盘焦点，先Tab进入再使用正式left/right键。
- 导航使用SheetHeader/SheetTitle和bg-overlay；数据源详情按钮同时有expandable/expanded。
- 危险按钮颜色在浅深主题成对定义。disabled使用button-presentation-disabled=1、opacity=1及独立中性色，不沿用暗红半透明填充。
- 对比度测试使用实际span/view解析色，先将alpha背景合成到实际主题surface再算sRGB相对亮度；初始深色约3.03:1确实失败，修复后启用/禁用浅深均>=4.5。

## 最终验证

- `nsh test SharedUiFixes.test.tsx`：5/5布局与语义回归通过，包括iOS平台模拟48目标。
- `nsh test SharedUiFixes.test.tsx --target macos --headless --filter 'semantics and contrast' --filter 'tab label colors'`：4/4真实AppKit回归通过。iOS模拟用例不强塞到macOS实际target。
- 全项目最终默认338/338，check/build通过；截图见 `screenshots/fixes-2027-01-01/shared/`。

没有把全套默认布局通过当作原生截图通过，也没有凭此宣称VoiceOver或真实移动设备已验收。
