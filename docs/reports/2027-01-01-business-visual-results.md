# 四业务页原生视觉验收

## 环境与边界

入口 `App.tsx`，新增测试 `VisualBusinessPages.test.tsx`。所有运行均为 `--target macos --headless` 的 AppKit 原生离屏渲染；未使用不带 target 的 engine 图片。网络为白名单 mock（未列出的请求失败），`SERVER_BASE_KEY` 固定 `http://127.0.0.1:8000`。无真实写操作、LLM、交易、导入、反馈或信号创建。唯一 POST 是 mock 参数回测，记录完整 request：3 根日线，ma_cross，initial_cash=100000，position_pct=1。

仅新增本测试、本独立摘要和 business 截图；未改业务源码、theme、依赖、已有测试或主报告。仓库已有其他人的改动保留。

## 采集结果（不等于几何通过）

- 4 路由、13 分支、浅深 × 1280×820/960×640 = 52 张主截图。
- agent 额外浅深 390×820、holdings 额外浅深 1050×640 = 4 张断点截图。
- 持仓操作滚动后浅深 × 1280/1050/960 = 6 张诊断截图。
- 目标合计 62 张独立 PNG；实际核对 62 张，全部 PNG 签名有效且文件非空。
- 深色分片：28/28 PASS（测试运行 1m10s，命令 90.329s，exit 0）。浅色分片复验：28/28 PASS（测试运行1m9s，命令102.737s，exit 0）。采集最终合计56/56 PASS；诊断单列，不称全通过。
- 初次最小单页因目录不存在 FAIL，建立允许的输出目录后 1/1 PASS。首轮完整组在120s上限终止（exit124），其中导入选择器写成“导入”导致2个采集失败；仅修测试选择器为真实“CSV 导入”，无业务改动。第二次大组也超120s；改为主题分片，不再尝试超限整组。

覆盖分支：agent 新聊天、已保存会话（mock 两条消息）、切换策略、研究草稿；holdings 有数据持仓/风险、交易流水、CSV 导入；signals 有数据列表、含命中后验的详情、未提交的新建表单；backtest 参数、mock POST 后完整结果、建议后验及展开行。

## 可复现命令（每条120s上限）

```sh
nsh test VisualBusinessPages.test.tsx --target macos --headless --filter 'capture light'
nsh test VisualBusinessPages.test.tsx --target macos --headless --filter 'capture dark'
nsh test VisualBusinessPages.test.tsx --target macos --headless --filter diagnostic
```

用户指定的无过滤命令 `nsh test VisualBusinessPages.test.tsx --target macos --headless` 已实际尝试，但整组超过120s，不能称其完整通过。以上分片保留同一测试文件和真实 AppKit target，完整执行所有72个用例（56采集+16诊断）。

## 严格几何诊断：12 PASS / 4 FAIL

命令 `nsh test VisualBusinessPages.test.tsx --target macos --headless --filter diagnostic`：exit 1，16 tests，12 passed，4 failed，测试38.5s/命令70.157s。没有 skip、test.fails 或放宽裁切判断。

### 真缺陷 1：agent 390px 主区不可用（浅深各 FAIL）

- 左栏 Scroll `(16,160,280,616)`；主聊天 Scroll `(313,216,60,390)`。
- 输入框 `(325,619,16,28)`；发送按钮 `(333,619,84,28)`，右边417 > 390，`clipped=true`。
- 切换研究标签 layout 为 null。严格发送按钮可见性断言 FAIL；日志另记录输入仅16pt。
- 对照1280：输入 `(557,671,590,28)`，发送 `(1159,671,84,28)`；960：输入 `(333,491,494,28)`，发送 `(839,491,84,28)`，均 PASS。

### 真缺陷 2：holdings 1050px 侧栏断点吞掉操作列（浅深各 FAIL）

- 侧栏存在；内容 Scroll `(224,48,826,564)`；表框滚动后 `(249,454,776,76)`。
- 固定列宽合计872pt，大于可用776pt。右侧“分析持仓 600519”layout 在滚动前后均 null；严格可达性 FAIL。
- layoutTree 仅侧栏纵向及页面纵向 Scroll；业务 Table 外层 `overflow-hidden`，未配置横向 Scroll，故纵向滚动不能恢复缺失操作列。
- 1280：分析按钮从 `(1053,756,40,24)` 移到 `(1053,496,40,24)`，PASS。
- 960：侧栏折叠，表宽910，按钮从 `(829,756,40,24,clipped=true)` 移到 `(829,496,40,24,clipped=false)`，PASS，证实存在有效纵向滚动路径而非直接把初始屏外当缺陷。

### signals 960×640 新建弹窗：关键底部动作 PASS

- 取消 `(577,549,62,28)`，提交 `(647,549,88,28)`，均在640高度内，`clipped=false`。
- 取消实点后对话框消失；提交实点只触发本地空表单校验，无任何非GET请求。
- 弹窗 label 的根框 `(0,0,960,640)` 报 `clipped=true`，不能等同底部动作不可达；本轮只判已测的两个动作通过，不宣称所有表单几何均正常。

## 未覆盖

研究结果/发问流式LLM输出未发送；研究仅切换与草稿，已存聊天来自mock GET。CSV解析/提交、交易新增/删除、信号有效提交/反馈/状态写入、真实服务器/移动真机/屏幕阅读器未覆盖。截图为各窗口可视区域及指定滚动后的补充，不是超长整页拼接；未逐张人工看图，交主线程统一审图。backtest长结果/详情可能需要滚动，截图采集成功不代表其中每个表格单元均通过独立几何断言。

## 截图实际清单

- `screenshots/full-ui-2027-01-01/business/agent-breakpoint-dark-390x820.png` — 390×820px，94087 bytes
- `screenshots/full-ui-2027-01-01/business/agent-breakpoint-light-390x820.png` — 390×820px，94247 bytes
- `screenshots/full-ui-2027-01-01/business/agent-chat-dark-1280x820.png` — 1280×820px，180071 bytes
- `screenshots/full-ui-2027-01-01/business/agent-chat-dark-960x640.png` — 960×640px，128055 bytes
- `screenshots/full-ui-2027-01-01/business/agent-chat-light-1280x820.png` — 1280×820px，181048 bytes
- `screenshots/full-ui-2027-01-01/business/agent-chat-light-960x640.png` — 960×640px，129359 bytes
- `screenshots/full-ui-2027-01-01/business/agent-research-dark-1280x820.png` — 1280×820px，176491 bytes
- `screenshots/full-ui-2027-01-01/business/agent-research-dark-960x640.png` — 960×640px，124439 bytes
- `screenshots/full-ui-2027-01-01/business/agent-research-light-1280x820.png` — 1280×820px，176531 bytes
- `screenshots/full-ui-2027-01-01/business/agent-research-light-960x640.png` — 960×640px，124607 bytes
- `screenshots/full-ui-2027-01-01/business/agent-session-dark-1280x820.png` — 1280×820px，175335 bytes
- `screenshots/full-ui-2027-01-01/business/agent-session-dark-960x640.png` — 960×640px，123046 bytes
- `screenshots/full-ui-2027-01-01/business/agent-session-light-1280x820.png` — 1280×820px，177170 bytes
- `screenshots/full-ui-2027-01-01/business/agent-session-light-960x640.png` — 960×640px，124809 bytes
- `screenshots/full-ui-2027-01-01/business/agent-strategy-dark-1280x820.png` — 1280×820px，179335 bytes
- `screenshots/full-ui-2027-01-01/business/agent-strategy-dark-960x640.png` — 960×640px，126844 bytes
- `screenshots/full-ui-2027-01-01/business/agent-strategy-light-1280x820.png` — 1280×820px，180052 bytes
- `screenshots/full-ui-2027-01-01/business/agent-strategy-light-960x640.png` — 960×640px，127780 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-parameters-dark-1280x820.png` — 1280×820px，152763 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-parameters-dark-960x640.png` — 960×640px，84062 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-parameters-light-1280x820.png` — 1280×820px，154763 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-parameters-light-960x640.png` — 960×640px，86255 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-posterior-dark-1280x820.png` — 1280×820px，194643 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-posterior-dark-960x640.png` — 960×640px，105502 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-posterior-light-1280x820.png` — 1280×820px，194107 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-posterior-light-960x640.png` — 960×640px，105435 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-result-dark-1280x820.png` — 1280×820px，191438 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-result-dark-960x640.png` — 960×640px，101892 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-result-light-1280x820.png` — 1280×820px，194484 bytes
- `screenshots/full-ui-2027-01-01/business/backtest-result-light-960x640.png` — 960×640px，106868 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-breakpoint-dark-1050x640.png` — 1050×640px，153498 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-breakpoint-light-1050x640.png` — 1050×640px，153329 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-import-dark-1280x820.png` — 1280×820px，154758 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-import-dark-960x640.png` — 960×640px，88891 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-import-light-1280x820.png` — 1280×820px，156211 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-import-light-960x640.png` — 960×640px，91218 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-operation-dark-1050x640.png` — 1050×640px，149259 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-operation-dark-1280x820.png` — 1280×820px，175300 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-operation-dark-960x640.png` — 960×640px，111018 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-operation-light-1050x640.png` — 1050×640px，147436 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-operation-light-1280x820.png` — 1280×820px，172853 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-operation-light-960x640.png` — 960×640px，109216 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-positions-dark-1280x820.png` — 1280×820px，192000 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-positions-dark-960x640.png` — 960×640px，114304 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-positions-light-1280x820.png` — 1280×820px，190539 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-positions-light-960x640.png` — 960×640px，113916 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-trades-dark-1280x820.png` — 1280×820px，126469 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-trades-dark-960x640.png` — 960×640px，77628 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-trades-light-1280x820.png` — 1280×820px，126877 bytes
- `screenshots/full-ui-2027-01-01/business/holdings-trades-light-960x640.png` — 960×640px，78420 bytes
- `screenshots/full-ui-2027-01-01/business/signals-create-dark-1280x820.png` — 1280×820px，177355 bytes
- `screenshots/full-ui-2027-01-01/business/signals-create-dark-960x640.png` — 960×640px，122197 bytes
- `screenshots/full-ui-2027-01-01/business/signals-create-light-1280x820.png` — 1280×820px，219774 bytes
- `screenshots/full-ui-2027-01-01/business/signals-create-light-960x640.png` — 960×640px，156688 bytes
- `screenshots/full-ui-2027-01-01/business/signals-detail-dark-1280x820.png` — 1280×820px，189907 bytes
- `screenshots/full-ui-2027-01-01/business/signals-detail-dark-960x640.png` — 960×640px，113095 bytes
- `screenshots/full-ui-2027-01-01/business/signals-detail-light-1280x820.png` — 1280×820px，216290 bytes
- `screenshots/full-ui-2027-01-01/business/signals-detail-light-960x640.png` — 960×640px，130145 bytes
- `screenshots/full-ui-2027-01-01/business/signals-list-dark-1280x820.png` — 1280×820px，162087 bytes
- `screenshots/full-ui-2027-01-01/business/signals-list-dark-960x640.png` — 960×640px，101536 bytes
- `screenshots/full-ui-2027-01-01/business/signals-list-light-1280x820.png` — 1280×820px，162296 bytes
- `screenshots/full-ui-2027-01-01/business/signals-list-light-960x640.png` — 960×640px，99942 bytes
