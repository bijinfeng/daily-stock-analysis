# 全页面真实渲染验收

> 本文件保留修复前审查结论。用户随后授权修复，最新处置与最终回归结果见[问题修复记录](2027-01-01-ui-fixes.md)。同名截图在复验中可能已更新，不能当作修复前原图。

日期：2027-01-01，Asia/Shanghai。来源：本线程用户于 00:22:54 明确允许新增全页验收用例及浅深截图。**本轮交付验收资产与问题证据，未修复业务源码/主题，不能将审查完成写成产品全通过。**

## 一、结论

已覆盖12个注册路由入口及404恢复页，系统设置10子页；新增152张实际AppKit截图（业务62、设置48、研究与辅助42），由视觉复核成员逐张读取检查，主线程另行查看关键反例并复跑门禁。

本轮还复跑既有提醒页测试，其8张截图不计入新增152张。

- **自动化确认3类缺陷**：agent 390pt布局失效（浅深2失败）、holdings 1050pt操作列不可达（浅深2失败）、报告长行截断（1失败）。合计5个正常失败，不使用expected-failure掩盖。
- **图像确认补充问题**：信号详情关键价位省略、持仓止损风险提示不一致、1050pt权益币种省略、深色设置危险按钮文字辨识偏弱，以及市场情绪输入占位说明截断。
- **排除/未复现的原风险**：新建信号960×640弹窗的提交/取消可达；所测设置切页组合未遗留旧滚动位置；960pt用量表六列对齐及所测Tabs末项可达。
- 并非全状态/全交互/全设备验收：分支覆盖深度、模拟数据与长页边界详见后文。

## 二、基线与安全边界

- 桌面主题保持xs24/sm28/md28/lg32，不放大正常紧凑控件。
- 使用 `nsh test --target macos --headless` 的真实AppKit屏幕外渲染，没有占用前台焦点；不是默认headless只测布局。
- 主入口为实际 `App.tsx`。内部gallery/404由独立Bootstrap设置URL后导入真实App；它们不是从可见导航进入，所以不能据此证明入口发现性。
- 浅/深、1280×820与960×640主矩阵；额外agent390×820、holdings1050×640。390测试仍是macOS渲染器窄视口，不是iOS真机。
- 所有应用请求由白名单mock响应，服务地址固定为测试地址；没有真实网络fallback。
- 未提交真实规则、交易、提醒、配置或数据导入，未真实调用LLM、调度、安装更新。mock POST仅用于选股检查/运行和参数回测；fixture中的报价、风险、时间均为合成测试数据，不代表真实账户或当前行情。
- 业务已有改动、主题及用户skill均保留；本轮只新增Visual*测试/支持、截图与本报告及分组报告。

## 三、页面覆盖矩阵

主状态“四组合”=浅/深 × 1280×820/960×640。截图采集成功只代表内容存在和图片保存，不自动等于视觉或几何通过。

| 路由 | 实际渲染范围 | 结果与边界 |
| --- | --- | --- |
| home | 四组合；决策信号/分析任务额外浅色标准窗；长Markdown诊断 | 长行截断FAIL |
| agent | 聊天、已存会话、策略、研究草稿均四组合；390浅深额外诊断 | 桌面所测布局可用；390输入16pt且发送被裁切FAIL；未发送LLM问题 |
| screener | 策略库四组合；硬过滤、运行结果、历史展开额外浅色标准窗 | 采集通过；960历史末项可达；未覆盖其他分支的深色/小窗 |
| holdings | 持仓/风险、交易流水、CSV导入各四组合；1050及滚动前后诊断 | 1050操作列FAIL；960/1280滚动后操作可见；未执行导入/交易写入 |
| signals | 有数据列表、详情、新建表单各四组合 | 960底部动作通过；详情入场金额尾数视觉省略；未有效提交或改状态 |
| backtest | 参数、mock参数回测结果、建议后验与展开行各四组合 | 采集通过；不代表长结果每一列/底部全部可达 |
| alerts | 本轮复跑既有规则空态、表单、下拉、最小窗浅深测试 | 2/2通过；触发历史/通知记录本轮没有新增完整状态矩阵 |
| data | 行情四组合；概览/情报/情绪额外浅色标准窗 | 所测末Tab可达；情绪日期占位说明截断 |
| usage | 有数据模型表四组合；960六列几何诊断 | 六列表头/值同行、最右边919<960；不推广到更窄宽度/大字号 |
| settings | 10子页各四组合；4种滚动切换组合 | 40主图+8滚动图；45/45通过；深色危险按钮视觉问题另记 |
| login | 常规登录四组合；首次设置浅色标准窗 | 可见区域未发现异常大控件；未提交凭据 |
| gallery | 基础四组合；表单/数据反馈/弹层触发区浅色标准窗 | 显式多尺寸为设计演示，不判为异常；额外弹层图未打开全部overlay |
| 404 | 四组合，真实App+URL bootstrap | 页面可见；未验证从任意错误导航进入的全过程 |

### 设置10子页

overview概览、plugins插件、system-config系统配置、system-ops系统运维、appearance外观、server服务器连接、notifications通知渠道、integrations LLM与数据源、legacy-import旧数据导入、about关于，全部有四组合主图。

未执行真实通知、保存/导入/服务切换/更新。配置说明展开、插件空态、旧数据扫描/校验预览等可选状态未纳入本轮完整矩阵。

## 四、证实的问题与最小建议

### P1：390pt策略问股主任务不可用

- 源码位置：`src/pages/agent-page.tsx:968`，280pt固定左栏且不可收缩。
- 实测聊天区仅60pt，输入框 `(325,619,16,28)`，发送框 `(333,619,84,28)`，右边417>390且clipped=true。
- 浅深严格可见性断言正常FAIL；960/1280对照通过。
- 图：[agent390深色](../../screenshots/full-ui-2027-01-01/business/agent-breakpoint-dark-390x820.png)。
- 建议：只在窄端把会话/策略侧栏放入可关闭Sheet或折叠区，给主对话空间；桌面密度不变。

### P1：1050pt持仓表操作列不可达

- 源码：`src/pages/holdings-page.tsx:778–806`，固定列872pt、外层overflow-hidden，无横向Scroll。
- 1050pt侧栏出现，表可用776pt；“分析持仓600519”在纵向滚动前后均layout=null。960/1280滚动后可见，对照排除“初始位于屏外”误判。
- 图：[1050滚动后](../../screenshots/full-ui-2027-01-01/business/holdings-operation-light-1050x640.png)。
- 建议：表格自己的横向滚动/最小内容宽度，或窄端精简列并保留操作入口；不把所有列压成不可读。

### P2：报告长行不可完整阅读

- 源码：`src/workspace.tsx:992–995`，纵向Scroll内每行truncate，没有横向读取路径。
- 544字符原文在960窗只有886×16单行，截图明确省略号；正文不换行的门禁FAIL。clipped=false不代表字符无省略。
- 图：[Markdown反例](../../screenshots/full-ui-2027-01-01/research/home-markdown-long-line-960x640.png)。
- 建议：正文使用语义Markdown阅读组件；代码/表格允许横向滚动，普通长文本换行，避免逐行truncate。

### P2：信号详情关键价格尾数省略

- 图：`business/signals-detail-{light,dark}-{1280x820,960x640}.png`。
- “交易计划”入场上限显示为“1,720.…”，背景列表同一fixture的“1,700.00 — 1,720.00”完整；属于字段内省略，不是滚动尾部。
- 建议：入场区间独占一行或重分列，允许换行，不能截断决策关键数字。

### P2：止损风险的展示信号冲突

- 图：`business/holdings-operation-{light,dark}-1280x820.png`及960/1050同组。
- 同页出现绿色“1项接近/跌破”、绿色“止损正常”以及“止损接近：600519”。fixture存在接近项但未必触发止损，不能据此判定后端计算错；可以确认当前“正常”表述容易掩盖临界风险。
- 建议：明确区分正常/接近/触发的文案和语义色；复核fixture及接口契约再决定状态逻辑。

### P3：局部可读性与说明问题

- 1050pt权益卡显示“192,800.00…”，币种不可见；建议金额与币种独立保留。
- 深色设置概览“关闭登录保护”黑字配暗红底，视觉辨识弱于邻近操作；未测WCAG数值，不虚称量化违规。建议复核destructive前景/背景状态token。
- 市场情绪“交易日期YYYY-MM-DD（留空用上方截止日期…”占位被截断；建议完整规则放在FieldDescription，而不是只放placeholder。

## 五、已排除或未复现的源码风险

1. 新建signal 960×640：取消 `(577,549,62,28)`、提交 `(647,549,88,28)`均clipped=false，实点取消/空表单本地校验通过。仅排除所测底部动作不可达，未证明手机/大字号同样成立。
2. 设置Scroll：宽端实际滚动450pt、窄端80pt，切换系统运维后标题恢复原始y（宽197/窄265）；这4个组合未复现遗留，不删除可能存在于其他组合的风险记录。
3. 960pt用量表：六列表头y389、六列数据y426，最右边919<960；未复现换行错列。
4. 960pt的home/data/screener/gallery最后Tab可达且能切换。未推广到390pt。

## 六、执行结果与复现

| 测试组 | 实际结果 | 说明 |
| --- | --- | --- |
| 业务图像采集light/dark分片 | 28/28 + 28/28 PASS | 全组超过早期120s上限后改分片；不把超时称为通过 |
| 业务严格诊断 | 12 PASS / 4 FAIL | 主线程复跑一致，浅深两类缺陷 |
| 设置全组 | 45 PASS / 0 FAIL | 主线程复跑2m8s，exit0 |
| 研究辅助全组 | 31 PASS / 1 FAIL | 主线程复跑59.8s，exit1；长行真实失败 |
| 既有提醒真实渲染 | 2 PASS / 0 FAIL | 本轮复跑9.6s |
| `nsh check` | 无类型错误 | 仍有19条Rust warnings、3个库API record提示 |

新增三文件用例合计149项，144通过、5失败。此合计不包含提醒与此前Compact/Touch组件fixture，也不等于全产品功能数。没有skip/test.fails或调整业务以求通过。

```sh
nsh test VisualBusinessPages.test.tsx --target macos --headless --filter 'capture light'
nsh test VisualBusinessPages.test.tsx --target macos --headless --filter 'capture dark'
nsh test VisualBusinessPages.test.tsx --target macos --headless --filter diagnostic
nsh test VisualSettingsPages.test.tsx --target macos --headless
nsh test VisualResearchPages.test.tsx --target macos --headless
nsh test AlertsVisual.test.tsx --target macos --headless
nsh check
```

预期以上业务诊断与研究组当前exit1；失败是审查交付的一部分，未修前不能作为绿色CI门禁。

## 七、交付与视觉阅读覆盖

- 新测试：`VisualBusinessPages.test.tsx`、`VisualSettingsPages.test.tsx`、`VisualResearchPages.test.tsx`及其同前缀fixture/support/URL bootstrap。
- 新截图：`screenshots/full-ui-2027-01-01/`，152张；business62、settings48、research42。
- 视觉复核：业务62/62、设置48/48、研究42/42实际读取；主线程另看6张关键反例，不宣称每张均由主线程个人看过。
- 分组报告：[业务](2027-01-01-business-visual-results.md)、[设置](2027-01-01-settings-visual-results.md)、[研究辅助](2027-01-01-research-visual-results.md)，含具体用例、截图清单和边界。

## 八、剩余验收边界

截图是可视区域，不是所有长页完整拼图；滚动尾部与所有错误/加载/权限/大数据状态没有穷尽。非主分支不全具有四组合（研究部分尤其只有浅色标准窗口）。真实移动设备、原生软件键盘、字体缩放、多语言、屏幕阅读器、完整焦点/快捷键、hover/pressed与减弱动态效果矩阵均未完成。本轮不将“全入口已审查”写成“全页面全状态全平台通过”。

动态schema控件映射等上一轮源码问题仍保留，但当前配置fixture主要为string，不能以本轮截图通过排除这些实现问题。窄导航出现库内无标题dialog可访问性debug警告，定位未完成，不单凭warning宣布已修或确定缺陷归属。
