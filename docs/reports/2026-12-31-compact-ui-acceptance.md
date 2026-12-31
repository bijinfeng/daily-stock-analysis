# 紧凑主题视觉与触屏验收

验收日期：2026-12-31，Asia/Shanghai。范围：已批准的紧凑控件尺寸、真实提醒页及新建提醒表单；不代表全应用所有页面均已验收。

## 桌面真实渲染：已完成

命令：`nsh test AlertsVisual.test.tsx --target macos --headless`

结果：浅色、深色 2 项通过。这里的 `--target macos --headless` 使用真实 AppKit 开发宿主在屏幕外渲染，不是没有绘制能力的默认 headless 布局引擎；未抢占用户前台。页面入口为实际 `App.tsx`，接口使用模拟响应，没有发送创建规则的 POST 请求。

### 几何与交互证据

- 1280×820：右上角默认“新建规则”与空状态 `sm` 同名按钮，外框均为 28pt，未裁切。
- 实际弹窗：规则名称 Input、提醒目标 Input、阈值 Input、提醒类型 Select 均为 28pt。
- 表单规则名称、提醒类型、提醒目标的左边界严格相等；方向 Select 与阈值 Input 的 y 坐标严格相等。
- 能输入草稿，打开下拉列表，选择“涨跌幅”后显示对应提示，Escape 先关闭下拉列表、再关闭对话框。
- 960×640：真实页面重新布局，主操作按钮未裁切；浅深主题截图均已人工查看。
- 截图检查包含主页面、表单、下拉列表、最小窗口。表单的初始焦点外环清晰可见。

### 视觉验收发现并修复的问题

共享 Select 原有 `contentStyle.maxWidth: 360` 使 462pt 宽的触发框打开只有 360pt 宽的弹层，不符合“桌面 Select 弹层至少与触发框等宽”的指南。

先加入外框测量回归并复现：`expected 360 to be greater than or equal to 462`。列表内部宽度为 358pt，不能将它与包含边框的触发器直接混比；测试根据布局树寻找列表第一个更宽的弹层祖先，测量外框。

修复：仅去掉共享组件的 360pt 最大宽度，保留 300pt 高度限制和调用方样式；弹层几何回归在浅深主题均通过，并重新生成截图。

### 可复现截图

均位于 `screenshots/`：

- `compact-alerts-light.png` / `compact-alerts-dark.png`
- `compact-alert-form-light.png` / `compact-alert-form-dark.png`
- `compact-alert-type-popup-light.png` / `compact-alert-type-popup-dark.png`
- `compact-alerts-min-light.png` / `compact-alerts-min-dark.png`

## 触屏平台模拟：本地检查通过，非真机验收

命令：`nsh test TouchControls.test.tsx CompactControls.test.tsx`（默认无界面模拟）

- iOS、Android 分别覆盖 default / md / sm / xs，共 8 项；加桌面浅深 2 项，**10 passed / 0 failed**。
- 修正前 2 passed / 8 failed：触屏 default/md/sm/xs 实测外框为 44/44/40/36pt；Android 在距 Button 中心 23.75pt 的 48dp 目标内点击未触发。
- 通过共享主题将触屏阶梯调整为 xs/sm/md **48pt**、lg 派生 56pt；桌面阶梯保持 xs24/sm28/md28/lg32。
- `NumberInput` 在 phone/tablet 使用左右布局，共享层给两个步进按钮 48×48 的最小目标，保留调用方类和原字段交互；桌面布局不变。
- 实测两平台、四种尺寸的 Button、Input、Select 触发框、NumberInput 外框均 **262×48**。数字字段 **158×48**，左右步进按钮各 **48×48**。
- 使用不接收事件的坐标探针经过真实命中路由：Button 中心上下 **±23.75** 均命中，**±24.25** 均不命中；Select 中心上下 ±23.75 均打开。每个步进按钮四角内侧及四边中点内侧共 8 个坐标均能正确加减。
- 能编辑本地字段、切换 Input/NumberInput 焦点；能选择 Option two、保存选择，重新打开后用返回关闭。全程无业务网络请求，未提交任何提醒规则。

### 触屏仍未验证的边界

- 这是 NSH 的 iOS/Android 平台模拟，不是 UIKit/Android 原生视图、模拟器或物理设备。没有进行真机触摸、软键盘遮挡/输入体验、系统辅助技术或真实字体渲染验收。
- 探针验证了 Button、Select 和 NumberInput 步进按钮的坐标命中；当前驱动无法通过坐标命中原生文本字段，Input/NumberInput 字段的编辑与焦点只是交互验证，**不是原生字段命中区域验收**。
- 触屏 xs 按钮文字仍为 12pt；未扩展修复范围，不将本轮几何验收称为完整无障碍验收。

## 官方清单的覆盖边界

| 检查组 | 本次覆盖 |
| --- | --- |
| 圆角 | 页面、弹窗、选择弹层浅深截图检查；未对全应用逐控件审计 |
| 字体 | 本次页面/表单可读，未做放大字体/全部长文案矩阵 |
| 间距与对齐 | 本次页面截图、字段左边界和同行控制框坐标断言 |
| 色彩与表面 | 浅深主页面、弹窗、列表已看；未做数值化 WCAG 对比度审计 |
| Hover / Pressed | 未完整逐状态验收，不标为全通过 |
| ui 层与组件几何 | 共享主题和实际表单控件验证；修复弹层宽度限制 |
| Focus / 其他状态 | 截图可见初始焦点，Escape 分层关闭；禁用/加载/错误尚未逐项覆盖 |
| 动效与减弱动态效果 | 本次不是动效改造，未完成逐行动效清单与减弱动态效果实测 |
| 无障碍与键盘 | 控件按可访问名称定位、输入与 Escape 已测；未做完整键盘路径或屏幕阅读器验收 |
| 平台 | 桌面真实 macOS 渲染；移动平台结果见触屏章节，不等同于真机 |
| 内容状态 | 提醒空状态及新建表单；不代表有数据/错误/权限状态全部通过 |

本报告不将未检查项称为通过，也不将移动平台模拟称为真实设备触屏体验验收。
