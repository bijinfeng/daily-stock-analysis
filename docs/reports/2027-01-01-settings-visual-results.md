# 设置独立视觉验收结果

日期：2027-01-01。真实入口 `App.tsx`，macOS AppKit offscreen 渲染。

## 复现与真实结果

```sh
nsh test VisualSettingsPages.test.tsx --target macos --headless
```

最终：**45 tests: 45 passed, 0 failed (2m 3s)**。40个主状态采集、1个独立关键内容裁切检查、4个共享Scroll切换诊断。无 test.fails / skip / 类型忽略 / any。

交付：`VisualSettingsPages.test.tsx`；截图目录 `screenshots/full-ui-2027-01-01/settings/`。实际核验 **48张PNG：40张主状态+8张滚动证据**，PNG头部尺寸仅1280×820、960×640。主图命名 `{子页ID}-{light|dark}-{1280x820|960x640}.png`，下表每格对应实际保存文件，不是计划覆盖。

## 覆盖矩阵 10×4

✓ = 两项页面关键内容存在断言通过、截图保存成功（返回PNG字节>1000）、主内容锚点未裁切、请求审计通过。图像美观及完整视觉阅读由主线程统一完成，本报告不以几何通过代替肉眼验收。

| 子页ID / 关键内容 | 浅1280×820 | 深1280×820 | 浅960×640 | 深960×640 |
| --- | --- | --- | --- | --- |
| overview / 1时1分0秒、当前密码表单 | ✓ | ✓ | ✓ | ✓ |
| plugins / 系统统一管理说明、搜索插件 | ✓ | ✓ | ✓ | ✓ |
| system-config / llm.model、配置值输入 | ✓ | ✓ | ✓ | ✓ |
| system-ops / 系统诊断、整体正常 | ✓ | ✓ | ✓ | ✓ |
| appearance / 本机偏好、外观Select | ✓ | ✓ | ✓ | ✓ |
| server / 当前生效地址、服务模式 | ✓ | ✓ | ✓ | ✓ |
| notifications / 企业微信机器人、邮件 | ✓ | ✓ | ✓ | ✓ |
| integrations / GPT-4o mini、LLM服务 | ✓ | ✓ | ✓ | ✓ |
| legacy-import / 旧版工作区路径、扫描→校验→确认导入提示 | ✓ | ✓ | ✓ | ✓ |
| about / Daily Stock Analysis、MIT License | ✓ | ✓ | ✓ | ✓ |

宽端按label对应的 `role:tab[中文名称]` 进入；窄端先通过既有“打开导航”进入系统设置，再逐项点击 `label:设置分组` 与对应 `role:option`，并非仅宽端缩窗截图。每个主状态单独打开真实App，避免跨页位置污染采集。

## 隔离与数据

固定storage：`[SERVER_BASE_KEY] = http://127.0.0.1:8000`、`dsa.appearance.v1 = light/dark`、中文语言。复用AlertsVisual的open/截图结构，并复制App.test必要只读fixture至独立文件。显式mock auth双路由、health、plugins、history、watchlist、analysis tasks、alerts、system config/schema、doctor、scheduler status、notify channels、agent status/models。插件为运行中腾讯行情，配置为正常v1及schema，通知为已配置/未配置渠道，模型为OpenAI主模型。

无network live或通配兜底；每次采集及滚动测试审计请求：必须GET且URL已在mock表中。没有点击配置保存、发送通知、确认导入、立即运行、更新下载/安装或服务切换按钮。未安装、升级或提交；未修改业务源码、主题、App.test、其他测试或用户skill。App自身启动路径仍会调用内置updater检查接口，本轮没有触发更新动作，也没有用modules替换真实AppKit不支持的接口；未对内置native updater做独立调用审计。

## 共享Scroll诊断与证据

图像采集与缺陷断言分离：40张主图完成后执行普通断言。为可靠产生长内容，滚动诊断使用12项只读配置mock，不更改主截图fixture。

- **宽端浅/深均通过**：配置Tab y=207 → app.scroll450后 y=-243、clipped=true，证明实际发生450pt滚动。随后使用源码已存在的“全局搜索”输入“系统运维”并提交；同一settings路由通过openSettingsSection切换，不离开重建整个页面。系统诊断标题回到基线 y=197、clipped=false。截图：`scroll-config-{light|dark}-1280x820.png`、`scroll-switched-{light|dark}-1280x820.png`。
- **窄端浅/深均通过**：设置分组Select y=140 → app.scroll80后 y=60，保持Select可操作；通过真实设置分组选项切到系统运维。系统诊断标题回到基线 y=265、clipped=false。截图：`scroll-config-{light|dark}-960x640.png`、`scroll-switched-{light|dark}-960x640.png`。
- 本次两条路径均**未复现旧scroll遗留**，不推广到所有切换组合或所有滚动距离。
- 独立主内容锚点检查覆盖40个记录，输出 `CLIPPING []`。只证明所选主要内容锚点，不证明页面所有后续控件无裁切。

## 过程中失败与定位

1. 最小概览首跑因截图目录/路径拼接及首页alerts缺失mock失败；仅修独立测试，补齐后最小单页1/1通过。
2. 首轮扩展20/42通过：960窗口没有常驻侧栏，直接点系统设置不可达；查现有chrome后改为“打开导航”。最初配置过短未实际滚动、AppKit按键未切Tab，未将其误报为业务缺陷；改走12项长配置及源码既有全局搜索。随后42/42通过。
3. 加入独立裁切诊断首轮40/45通过：`LLM 服务`有多个匹配，layout单元素查询歧义导致4个采集测试失败及记录数不足。改用同页已断言存在的唯一模型文本 `GPT-4o mini` 作布局锚点，不降低clipped=false判据；最终45/45通过，所有主图已重新采集。
4. 运行期间有既存signal-in-effect/component-body开发警告（App、nsh-ui、设置请求revision effect），未修改业务或依赖消警。未发现经本轮断言证实的业务缺陷。

## 未验证

- 主线程尚需统一视觉阅读40张主图；本代理按要求未Read图片。
- 非锚点的全部布局裁切、所有底部动作可达性、长文本/更大数据量、多语言、所有跨页滚动组合。
- 插件空列表、配置展开字段说明、旧导入扫描/校验预览等可选额外状态未覆盖；主覆盖优先全部10页完成。
- 配置/密码写入、通知真实投递、导入apply、调度、服务启动与切换、更新网络/下载安装均未做功能验收。
- 真机移动端、软键盘、屏幕阅读器、1050断点、端到端真实服务器未验证；未运行全套其他测试或全项目独立lint/typecheck。本用例已由nsh实际编译执行。
