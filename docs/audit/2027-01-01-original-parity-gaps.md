# 原版行为对账与剩余差距（2027-01-01）

> **执行结论：已生成剩余差距清单，不能接受为完整等价验收。** 本报告合并六域 reader 结果与一次独立 verifier 的纠正结果，逐项列出 148 个原版 METHOD+PATH、63 个目录条目、36 个 ORM 表，以及页面、入口、Bot 与迁移边界。条目齐全不表示语义全部核完；静态证据不表示测试、运行或部署通过。独立复核只覆盖下文明确标记的主张，其他 reader 结论均保留“未独立复核”。

## 1. 冻结范围、方法与交付边界

| 对象 | 冻结值 / 约束 |
|---|---|
| 原版 U | `ZhuLinsen/daily_stock_analysis@8f94b807d926e3dad33c87e2d8608a53c8243ac1` |
| 当前 C | `77c63fe17e9924ba53fce9f20507e080eba19b5c`，审计开始时成功 fetch 的 `origin/main`；审计期间其他线程后续提交不自动纳入本报告，修复后需另行关闭条目 |
| 工作目录 R | 仓库根目录（下文当前实现路径均相对此处） |
| 分支 | `docs/original-parity-gaps`；由固定当前版本创建隔离 worktree |
| 本次写入 | 仅本文件；未改业务代码、配置或 `docs/FEATURE_INVENTORY.md` |
| 范围数量 | 12 原版页面模块＝10 业务页面＋Login＋NotFound；140 v1＋8 应用层＝148 路由；20 Agent YAML＋12 screening YAML＋16 provider＋15 sender＝63 目录条目；36 ORM 表（另有非 ORM ledger 表/触发器） |

### 1.1 实际完成的访问与命令，不外推为源码全文审读

主线程方法记录证明已执行：

- 原 checkout 的 `git rev-parse --git-dir --git-common-dir --show-superproject-working-tree`；普通 checkout，非 submodule。
- `git fetch origin main`、`git rev-parse origin/main` 成功，得到 C。
- 原生 `EnterWorktree(name="docs/original-parity-gaps")`，随后 `git branch -m docs/original-parity-gaps`；`git rev-parse HEAD origin/main` 均为 C，起点 `git status --short` 无输出。
- 在新空临时目录执行 `git clone --bare --filter=blob:none https://github.com/ZhuLinsen/daily_stock_analysis.git /tmp/dsa-original-parity.dW0QbS/upstream.git`，最终 exit 0。
- `git --git-dir=/tmp/dsa-original-parity.dW0QbS/upstream.git show -s --format=fuller 8f94b807d926e3dad33c87e2d8608a53c8243ac1` 成功，主题为 `fix: evaluate portfolio price freshness using market trading calendars (#2917)`；提交日期 2026-12-27。
- `git --git-dir=... ls-tree -r --name-only <U的SHA> > /tmp/dsa-original-parity.dW0QbS/upstream-files.txt` 成功。该树清单及 baseline JSON 仅作导航。

原版源码已成功获取，未记录仓库整体网络访问失败；raw-source分析、本地原始文本、AST、直接源码坐标和合成导入复验方法见下文及第9节。

六域 reader 的原版业务源码阅读方法是固定 SHA 的 raw-source WebFetch analysis：

`https://raw.githubusercontent.com/ZhuLinsen/daily_stock_analysis/8f94b807d926e3dad33c87e2d8608a53c8243ac1/<path>`

这是工具对原始源码的分析摘要，**不能表述为这些服务已直接完整通读**。首次 usage 全文请求受引用限制仅返回 4 行，后改为函数/路由分析。正确 raw 文件可成功获取；少数错误猜测路径 404 后已纠正。主线程恢复 shell 后又用 `git archive` 提取 U 的762个源文件，在隔离模式下对391个Python文件仅做AST机械解析，直接核对148路由、36 ORM表、声明符号/坐标和32份策略资源，并直接Read关键原文。**机械解析全文件不等于全部金融语义已审读**。原版引用统一为 **U＋文件＋符号**；第10节声明坐标来自实际原文，其他 reader 推算行号仍不升级为已校准。当前引用为 Read 返回的实际文件:行。路径中的 `dsa-service-` 等占位符按工具原样保留，不猜测替换。

没有执行上游代码、安装依赖、启动服务、浏览器/E2E、真实供应商/Bot/通知调用；没有打开真实 `.env`、凭据或数据库。

### 1.2 状态、复核与意图规则

表内缩写均严格对应以下五类：

- **等**＝已等价静态证据：仅限明示子行为，不等于整路由/工作流通过。
- **差**＝部分实现或语义差异。
- **缺**＝缺失：在已核调用链内缺少核心能力；不表示全仓不存在相似代码。
- **调**＝重写有意调整：必须有明确架构文档或实现注释；不表示原版用户操作已被替代。
- **未**＝无法确认：尾部未读、跨层未追完或工具摘要不足。

**核**＝该行限定主张获独立 verifier 支持；**读**＝reader 证据，未独立复核。核标签本身只表示静态控制流复核；**另已用合成文件数据库实际复现 ST-P0-01、ST-P0-02 的 intelligence 父子表反例**，具体输入、失败结果和范围见第9节，不外推为全量迁移或其他问题均已实测。P0：关键操作阻断/静默错误结果/核心数据风险；P1：重要兼容与行为缺口；P2：呈现与非阻断差异。复核未覆盖的 P0 一律标“候选P0、未独立复核”。

`docs/RUST_MIGRATION_RESEARCH.md:13–26` 明确 Rust/NSH、Axum/Tokio、去除 Electron/Python、编译期插件的架构替换意图；同文也明确桌面行为需重建和算法一致性风险。只能据此归类技术边界，不能推定丢失操作都是有意删除。`docs/FRONTEND_BACKEND_CONTRACT.md:14–21,73` 声明新错误信封/分页/SVG，不证明原版契约等价。旧 README 的143、baseline的“登录＋11工作区”不采用。

## 2. 优先处理：独立确认的静态 P0 / P1

下表每行给出原版符号、当前坐标、影响与下一任务；完整输入/返回边界见后面的逐项矩阵。**不是所有 reader P0/P1 均已独立复核。**

本节当前路径若省略目录：`analysis-api`、`agent-api`、`market-api`、`backtest-api`、`portfolio-api`、`alert-api`、`system-api`、`llm-api`、`api` 均位于 `crates/dsa-service-<名称>/`；`usage-core`、`market-*`、`notify-*`、`bot-*` 均位于 `plugins/<名称>/`。以下行号来自对应 reader/verifier 的 Read 记录，本次未重新读取源文件。

| ID / 级别 | U文件＋符号 | C文件:行（相对R） | 独立确认的差距 / 用户影响 / 下一任务 |
|---|---|---|---|
| F01 P0 | `api/v1/endpoints/analysis.py` 分析提交、market review、tasks stream | `crates/dsa-service-analysis-api/src/lib.rs:1051–1117,1289–1540`；同目录 `portfolio_jobs.rs:330–494` | HTTP handler 等待任务完成，async单任务原202/重复409、批量202及重复/拒绝明细未保留；review原后台202/锁也不同；SSE只一次快照+done。**队列、持久jobs、supervisor、超时和重启恢复确实存在**，不是“异步对象不存在”。恢复接受/轮询/实时事件契约，mock耗时任务验证即时202、单任务409、批量明细、后续进度。 |
| F02 P0 | 同上，代码解析/请求校验 | 同文件 `1031–1117` | 当前trim/去重、20静默截断；原版50按解析/规范化/去重前非空原始输入计数，且有规范化/拒绝项。补原输入解析和上限错误，不静默丢项。 |
| F03 P0 | `src/services/agent_chat_session_service.py:prepare_session_turn/commit_user_turn` | `crates/dsa-service-agent-api/src/lib.rs:475–552` | generation冲突前已INSERT用户消息，检查到的两步无事务；失败留消息。先校验并事务提交，stale generation fixture要求零副作用。未证明原版commit-time全部并发原子性。 |
| F04 P0 | `src/services/import_parser.py:parse_import_from_bytes/parse_import_from_text`；`src/services/image_stock_extractor.py:extract_stock_codes_from_image/_call_litellm_vision`；`src/services/stock_profile_service.py:get_profile` | `crates/dsa-service-market-api/src/lib.rs:257–386,398–658` | 股票导入仅ASCII/UTF8 lossy；合法图片无条件503；profile变缓存聚合且主要响应字段不同。分别补编码/xlsx/名称、mock vision、profile编排及schema fixture。portfolio导入的xlsx不能抵扣股票列表入口。 |
| F05 P0/P1 | `api/v1/endpoints/history.py` 按code删除；`api/v1/schemas/stocks.py:StockHistoryResponse` | `analysis-api/src/lib.rs:342–359`；`market-api/src/lib.rs:626–658`（均在上述crates前缀） | 删历史仅精确code，无别名/万条批删；复权披露为qfq/none而非forward/backward/unadjusted/unknown。补候选删除fixture；复权用provider metadata，枚举差异本身不能推出每源数值都错。 |
| F06 P0/P1 | `src/services/backtest_service.py:_try_fill_daily_data/get_recent_evaluations/get_summary`；原 `BacktestPage.tsx` | `crates/dsa-service-backtest-api/src/lib.rs:17–31,98–151`；`plugins/backtest-core/src/service.rs:161–322`；`src/pages/backtest-page.tsx:972–1106` | results忽略phase，performance忽略date/phase；页面performance/run未同传日期；缺bars只本地insufficient，不按原版尝试补拉。统一applied filters并mock补拉。**phase是结果/汇总检索参数，不是原run输入。** |
| F07 P0 | `api/v1/endpoints/market_sentiment.py:trigger_snapshot/trigger_narrative/get_trend` | `crates/dsa-service-analysis-api/src/lib.rs:419–838` | query日期＋后台202改JSON同步预览/保存；原enable/snapshot/锁/closed-session门禁不保留。局部stock_daily可令expected=received并填写固定收盘时刻；日期不足用weekday。恢复真实日历、覆盖质量和实际观测时间；空/跨市场缓存、节假日fixture。原供应商全部覆盖guard未独立核完。 |
| F08 P0 | `src/services/portfolio_service.py:_record_trade_in_session/validate_position_timeline_in_session` | `plugins/portfolio-core/src/service.rs:457–551,1336–1380` | 卖出只验证至插入日，未来卖出不入不变量。买100→未来卖100→中间回填卖100可静态通过前缀而破坏后续回放。事务暂存后回放至date.max；未执行反例，不外推删除/拆股原版保护。 |
| F09 P0 | 同文件 `_replay_account/_convert_amount` | 同当前文件 `1017–1170` | 累计realized/fee/tax按snapshot as_of FX重估，原版按事件日。补跨日FX黄金样本；余额现值仍可用估值日。无需复制原缺FX的1:1回退。 |
| F10 P0 | `src/services/alert_service.py:build_runtime_payloads/_evaluate_rule` | `plugins/alert-core/src/service.rs:488–579`；`crates/dsa-service-alert-api/src/lib.rs:206–279`；`server/src/alert_worker.rs:1–95,212–281` | 非single_symbol创建后在test/生产共同skipped，未接批量/组合/市场evaluator。实现前禁用或明确拒绝，随后mock持仓/自选/情绪输入逐scope验收。 |
| F11 P0 | `src/services/system_config_service.py:update`；`src/auth.py` 凭据持久化；`system_config.py:_allow_env_backup_access` | `crates/dsa-service-system-api/src/lib.rs:388–637`；`api/src/lib.rs:324–631`；`server/src/lib.rs:425–579` | reload回显请求值但无registry重建；认证开关/改密只内存；auth disabled放行raw备份，少原独立gate。建effective-config/真实应用结果、重启保持、独立备份权限矩阵。未读取任何真实秘密；不涉及密码算法研究。 |
| F12 P0 | `src/services/runtime_scheduler.py:run_now` | `server/src/lib.rs:567–575`；`server/src/alert_worker.rs:225–235`；`system-api/src/lib.rs:1103–1143` | 原日分析scheduler被接为interval alert worker。拆分分析/提醒，验收run-now→分析报告而非只有提醒评估。 |
| F13 P0 | `src/services/screening/pipeline.py:_screen_with_config`；`src/services/screening_funnel_service.py:analyze_screening_candidates` | `plugins/screening-core/src/lib.rs:97–286`；`crates/dsa-service-screening-api/src/lib.rs:143–194,534–611,715–799` | 无rows正常请求为空成功；daily filters移除后无enrich/recheck；analyze-top只INSERT pending，无enqueue/spawn且缺恢复task_type；US hard_cap未执行。supplied-snapshot是明确实现取舍，但不等价。mock snapshot/daily和真实supervisor链路验收。 |
| F14 P0 | `data_provider/{tw_institutional,tushare,yfinance}_fetcher.py` 对应normalize/get方法 | `plugins/market-tw-institutional/src/lib.rs:35–122`；`market-tushare/src/lib.rs:130–254`；`market-yfinance/src/lib.rs:65–229` | 法人signed股数写price且abs改变方向；Tushare非HK量/额少×100/×1000、排序前prev_close；Yahoo只close复权。分离DTO、统一单位/整套OHLC，固定供应商fixture。法人流在所有部署必入价格fallback未独立证明。 |
| F15 P0/P1 | 原 `futu/tencent/tickflow/tickplus_fetcher.py` | 对应market插件 `src/lib.rs`：Futu245–289、Tencent35–229、TickFlow90–249、TickPlus35–202 | Futu HK复权不同；后三者volume转换/调整选择有差异。七源复核含F14三源，不外推其余九源。feature启用和vendor symbol字段实际含义仍待fixture。 |
| F16 P0 | 原 `src/notification_sender/{dingtalk,telegram,pushplus,pushover,wechat}_sender.py` 业务回执；`src/notification_sender/email_sender.py:send_to_email` | `plugins/notify-core/src/channels.rs:87–111,189–274,328–346`；`notify-email/src/lib.rs:18–51` | 共享HTTP任意2xx成功，五渠道原有body成功字段；Email为HTTP JSON非SMTP。逐渠道200业务失败mock，SMTP模拟服务器/MIME测试。不能称15渠道端到端逐一独立证实。 |
| F17 P0/P1 | 原 `bot/platforms/feishu_stream.py`；`bot/commands/{chat,analyze}.py` | `plugins/bot-feishu-stream/src/lib.rs:430–494`；`bot-core/src/session.rs:1–145`；`server/src/bot.rs:20–149` | Feishu生产protobuf未解码；群会话键缺user_id；analyze只读报告。补binary协议fixture、用户/房间隔离、任务提交。**未证明跨用户历史已进入模型提示词或发生泄露。** |
| F18 P0 | `src/storage.py:ConversationMessage/IntelligenceItem/SkillOpinionOutcomeRecord` | `crates/dsa-service-storage/src/lib.rs:354–402,558,664`；`plugins/import-core/src/lib.rs:615–649,1763–1798,2095–2142` | 原消息无session父表，预检却要求源计划父表；按字母序child先于parent、立即FK启用。有效旧库可被拒绝/回滚。合成原DDL有消息及两组父子记录，拓扑排序/显式生成sessions，不关闭FK。 |
| F19 P1 | `api/v1/endpoints/portfolio.py:list_trades/list_cash_ledger/list_corporate_actions`；`apps/dsa-web/src/App.tsx` 路由；`api/v1/endpoints/usage.py` 北京时间窗口；`api/v1/schemas/system_config.py` 及 `api/v1/endpoints/system_config.py` 配置测试契约。usage辅助函数已直接核为`_date_range/_build_summary_payload`；部分system schema类名仍待精确核验。 | `portfolio-api/src/lib.rs:198–293`；`src/routes.ts:23–37`、`src/router.ts:18–74`；`usage-core/src/lib.rs:86–295`；`system-api/src/lib.rs:763–975`、`llm-api/src/lib.rs:141–355`（crates路径同上） | 交易分页后筛、现金/行动忽略筛选；旧URL无alias且丢query/hash；usage日期标签UTC截断；draft/timeout/能力测试等字段不消费。分别做两页筛选、原URL、北京时间零点、草稿mock验收。 |
| F20 P1 | 原storage/import契约（新legacy入口无直接原对等API） | `plugins/import-core/src/lib.rs:1908–1919,2191–2315` | 只复制共有列无loss report；whole-apply分kind非统一事务。提供逐列损失与部分完成/恢复契约，测试kind顺序和后续失败。 |

**另有已披露的能力替代**：当前 `plugins/analysis-core/src/pipeline.rs:104–235` 使用deterministic，缺缓存会明确说明无日线，仍生成并保存completed报告（`analysis-api/src/lib.rs:1166–1228`）。可确认产物/分析能力与原路径不同；不能描述成隐瞒其性质，也未独立重读完整原AnalysisService以列尽内部缺项。应先定义简版报告与原分析报告的可用性、来源、回测准入边界，再做golden对账。

## 3. 页面、入口与用户旅程

U页面均位于 `apps/dsa-web/src/pages/`；路由证据为U `apps/dsa-web/src/App.tsx` 的lazy imports和routes。C为Read坐标。除特别标核外，本表整页旅程均**未独立复核**。

| # / U模块与入口 | 原版主要旅程 | C证据与剩余差距 | 状态 |
|---|---|---|---|
| 1 HomePage `/` | watchlist批50提交、accepted/duplicate/rejected；名称/指数/skills；强刷；历史日期/分页/趋势；任务更新；区域复盘 | `src/workspace.tsx:510–1011` 有提交/任务/行情/Markdown；历史limit5、手刷任务、region固定cn。720–724“查看报告”handoff到Agent而非原报告drawer（`App.tsx`）。核只覆盖后端异步/输入差异 | 差 P1 读 |
| 2 ChatPage `/chat` | 会话CRUD、最多3 skills、报告追问上下文、流事件、复制/导出/通知 | `src/pages/agent-page.tsx:584–637,724–928,1438–1463`；恢复仅第1 skill，请求至多1，导出页面预览；会话/流进度有子实现。旧URL/上下文丢失为核 | 差 P1 读 |
| 3 PortfolioPage `/portfolio` | 账户/聚合只读/成本偏好；交易、现金、公司行动；CSV/dry-run；FX/风险/持仓分析/信号 | `src/pages/holdings-page.tsx:1107–1362,1368–1803,1809–2055` 已有现金/行动确认、未知写结果保护、导入预览、FX/风险/分析。不能再称这些完全缺失；偏好/逐仓信号/导入闭环未核；财务问题见F08/09 | 差 P1；整页未 |
| 4 DecisionSignalsPage `/decision-signals` | latest、30/90/180天timeline、source_report_id URL、calibration、outcomes/feedback、状态确认、reassess preview后显式persist | `src/pages/signals-page.tsx:600–772,1121–1319` 有列表详情/反馈/状态/guard预览；未重现上述latest/timeline/来源URL/calibration，余段未全读不判全缺 | 差 P1 读 |
| 5 StockScreeningPage `/screening` | 无需rows自动取数→后台任务轮询；历史恢复、排序风险、最多3项比较、因子证据/热点、分析跳转 | `src/pages/screener-page.tsx:438–466,1123–1217,1336–1407` 要求JSON rows；示例明确标示例；有历史/top-N/watchlist。自动主旅程缺口为核，其余逐项未验收 | 差/缺原自动路径 P0/P1 |
| 6 DataCenterPage `/data` | 只读数据诊断：市场/dataset状态、last_success/error/warning、场景优先级及来源 | `src/data-page.tsx:379–486` 为健康/时延/能力/SQLite行数，非相同数据质量/场景路由结构 | 差 P2 读 |
| 7 BacktestPage `/backtest` | 日期/窗口/phase筛选、运行、分页、总体/个股统计、详情报告链接 | `src/pages/backtest-page.tsx:972–1106` 统计/run不共用列表日期。核；原run不收phase | 差 P0/P1 核 |
| 8 AlertsPage `/alerts` | 规则/触发/通知、新建/启停/删除/测试、DB/env来源提示；原页面无编辑入口 | `src/pages/alerts-page.tsx:534–674` 有新增编辑；原RuleForm未读，不据scope自动推断前端全缺。后端非single运行缺口为核 | 差/未 P1 读 |
| 9 TokenUsagePage `/usage` | 默认month、最近50、model/call-type聚合、失效请求保护 | `src/pages/usage-page.tsx:41,173–187` 默认today/20、summary+dashboard两请求；聚合有子实现，失败耦合未测 | 差 P2 读 |
| 10 SettingsPage 设置入口 | schema/mask/版本、LLM channels、多时点调度、离开保护、受控raw备份、readiness、草稿通知测试 | `src/pages/settings-page.tsx:869–1315,1373–1432` 有保存/确认；导出明确所有值隐藏不可恢复，是有意安全调整但无原备份替代；reload/调度见F11/12 | 差；UI导出调 P1 读 |
| 11 LoginPage `/login` | 首设确认、登录、恢复pathname/search/hash | `src/pages/login-page.tsx:231–317` 首设+确认+min6后登录；仅RouteId恢复（`App.tsx:43,64–69,117–124`） | 差 P1 读；URL核 |
| 12 NotFoundPage 兜底 | 不存在提示、返回首页 | C App未知路由分支存在，完整组件未读；不算第11业务工作区 | 未 P2 读 |

### 3.1 URL、CLI、桌面与部署入口

- **核/P1 URL**：U `/chat,/screening,/decision-signals` 对应C `/agent,/screener,/signals`，`src/routes.ts:23–37` 未见alias；`src/router.ts:18–21,39–74` 不保留query/hash。以原版实际生成的报告追问/回测链接做fixture，认证后恢复完整定位而非仅RouteId。
- **读/P1 CLI兼容缺失**：U `main.py:parse_arguments/main/run_full_analysis` 的stocks、portfolio、workers、dry-run、force、通知、doctor、schedule、多时点、market-review、backtest、ETF rotation、serve/serve-only等不能由C `server/src/main.rs:8–55`（仅backup-db/restore-db/help）承接。原 `src/scheduler.py` 多时点去重/默认18:00/动态失败保留/30秒循环；交易日过滤在main，不能错归scheduler。当前确有scheduler，问题是任务域替换。CLI全flags未独立复核。
- **调＋未/P1 桌面**：U `apps/dsa-desktop/preload.js:25–91` 的更新状态/检查/安装/release/share-image/startup/retry/logs/脱敏诊断/portfolio偏好，以及main.js启动/迁移/备份/退出流程；C `src/embedded-server.ts:78–155`、`ext/dsa-native/src/embedded.rs:55–117,143–169`、`src/updater.ts:17–78` 改进程内loopback ephemeral server＋NSH updater。架构意图明确；委托NSH不证明更新前备份、旧目录迁移、诊断、偏好和退出保护等价，需读完整生命周期并隔离故障测试。
- **调＋差/P1/P2 静态部署**：原单server可供Web，C nginx与API分离。`deploy/nginx.conf:10–25` 只显式代理`/api/`，`/stocks.index.json`与`/health`结果取决于静态产物/try_files，**不能断言总返回HTML**。未检查构建产物；index在Axum GET自动支持HEAD，不存在“无HEAD”缺陷。

### 3.2 四平台与transport边界

“四平台”按DingTalk、Feishu、WeCom、Discord枚举，**不把transport文件数当平台覆盖**。U `bot/platforms/__init__.py` 注册DingTalk webhook，可选DingTalk stream/Feishu/WeCom；Discord文件存在但注册/启动入口未确认。DingTalk webhook完整wiring仍未读，不能宣称所有四平台生产可用。

| 平台 | U语义/入口 | C证据与状态 | 复核边界 / 下一任务 |
|---|---|---|---|
| DingTalk（webhook＋stream） | `bot/platforms/__init__.py` 注册webhook；`dingtalk_stream.py` SDK gateway、群/私聊/session webhook、按markdown回复 | `plugins/bot-dingtalk/src/lib.rs:178–218,286–291,322–332` 有gateway/ticket、text回复、session webhook更新。差/未 P1 | webhook实际路由、签收、stream ACK/重连未全读且未独立复核；补两transport分别收→执行→回复fixture，不能只验stream |
| Feishu stream | `feishu_stream.py` lark SDK、事件、按chat＋user排队、card分页/fallback | `plugins/bot-feishu-stream/src/lib.rs:449–475` 生产protobuf未解码；284–289/324–349仅text。缺 P0 核（codec） | 二进制、心跳/ACK/重组/重连fixture；cards为读/P1未独立复核 |
| WeCom AI Bot | `wecom_aibot.py` callback req_id、chat缺省user、FIFO/去重、auth ready、4096 UTF8块、ACK/额度 | `plugins/bot-wecom-aibot/src/lib.rs:147–201,232–245,268–370` 有订阅/ping/pong；未保留同ACK/分块/额度，reply_to/message_id与req_id疑有差 | 差 P1 读，未独立复核；原始帧/缺chat/长文/超时mock，未声称已复现拒收 |
| Discord | `discord.py` HTTP slash interactions、defer/edit/followups；在已读注册/app/server未确认接入 | `plugins/bot-discord/src/lib.rs:181–191,249–354` Gateway MESSAGE_CREATE、whitelist、2000字符截断 | 差＋未 P1 读；原版可达性与新adapter意图均待确认，不将文件存在等同原用户入口 |

公共Bot：`bot-core/src/session.rs:19–22,88–117` 会话为platform＋chat_id，原chat含user；身份/存储隔离差异**核**，尚无模型历史泄露证据。`bot-core/src/connection.rs:12–65` 收帧分支await完整dispatch，长调用下心跳/ACK饥饿仅待测风险。

| 原版11命令 | U符号/操作 | C判定（`plugins/bot-core/src/dispatcher.rs:11–39,117–160`；`server/src/bot.rs`） |
|---|---|---|
| help | `help.py` 动态目录、alias/prefix、管理员提示 | 固定短文本，差P2 读 |
| status | `status.py` 配置/模型/搜索/通知 | 仅源数/Agent/平台数，差P2 读 |
| analyze | `analyze.py:submit_analysis` 新分析/brief/full/确认与交付 | 只`analysis.detail`，差P1 核 |
| market | `market.py` 锁/后台复盘/交易日/通知 | 缺P1 读；原“行情”alias变quote有冲突 |
| batch | `batch.py` watchlist/正数数量/后台批量 | 缺P1 读 |
| ask | `ask.py` 最多5股/skills/并发预算/组合overlay | 缺P1 读，自由chat不能抵扣 |
| chat | `chat.py` 显式命令/Agent gate/用户群隔离 | 显式命令缺P1读；身份差异核 |
| research | `research.py` 30k token/180秒/股票或主题 | 缺P1 读，前端research不是Bot wiring |
| strategies | `strategies.py` 活跃技能/来源/分类/默认 | 缺P1 读 |
| history | `history.py` 用户归属、列表/详情/clear、10/50 | 缺P1 读，存消息不等于用户操作 |
| watchlist | `watchlist.py` list/add/remove、管理员mutation | 缺P1 读；恢复必须含授权 |

原`bot/dispatcher.py`用户10次/60秒和NL mention/金融意图/长度gate与C自由文本直接chat不同（读/P1）；当前去重/持久化与新增quote不抵扣旧命令。未逐一独立复核全部命令深层语义。

## 4. 148 个原版 METHOD+PATH 语义矩阵

### 4.1 读表约定与准确计数

每行一个唯一原版METHOD+PATH；分组前缀＋相对路径构成完整路径，`∅`为前缀本身。应用层显式GET/HEAD分开；互斥分支GET `/`只计一次。140 v1＝auth5＋agent11＋alerts10＋analysis6＋backtest4＋data2＋decision-signals13＋health1＋history12＋intelligence9＋market-sentiment6＋portfolio20＋screening13＋stocks8＋system18＋usage2；另应用层8。**core52＋business58＋config38＝148**；portfolio不是21、screening不是14、stocks不是9。

汇编期间先由 reviewer 手工计数：core＝6＋12＋11＋8＋4＋2＋1＋8＝52，business＝20＋10＋13＋9＋6＝58，config＝5＋18＋13＋2＝38；目录＝20＋12＋16＋15＝63，ORM表编号1–36。shell恢复后，主线程从U原始文本AST重新解析显式路由和mount前缀，得148个唯一METHOD+PATH，与提交的baseline集合完全一致；`xtask check-baseline`亦成功。第10节列出本地原文声明坐标。**这些机械核验确认范围/定位，不替代逐项语义与运行验收。**

U每组默认文件为`api/v1/endpoints/<模块>.py`，行内给handler/服务符号；均引用U固定SHA而非本地验证行号。C简称均相对R：

- `CA`＝`crates/dsa-service-analysis-api/src/lib.rs`；`CG` agent-api；`CM` market-api；`CB` backtest-api；`CX` api；`CY` system-api；`CS` screening-api；`CU` usage-api；`CL` llm-api，均同crates前缀。
- `CP` portfolio-api；`CE` alert-api；`CD` decision-signals-api；`CI` intelligence-api，均同crates前缀。
- `PS`＝`plugins/portfolio-core/src/service.rs`；`AS`＝`plugins/alert-core/src/service.rs`；`DS`＝`plugins/decision-signals/src/service.rs`；`BS`＝`plugins/backtest-core/src/service.rs`；`HS`＝`plugins/analysis-core/src/history.rs`。
- p20/p50表示page默认1≥1、page_size默认20/50且1..100（表中例外明示）。原版请求校验通常422，业务异常通常500；U `api/middlewares/error_handler.py`会将含error/message的HTTPException detail直接展开，**不能一概说原版固定嵌套detail**。C统一错误信封/插件未装配503是架构边界，不等于正常启用行为等价。矩阵保留关键参数/默认/返回/错误，不声称穷尽所有schema。

### 4.2 Core：52 行

#### Analysis（6），前缀 `/api/v1/analysis`

| METHOD PATH | U关键输入/默认→结果/错误；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/analyze` | 提交：report_type=detailed(simple/detailed/full/brief)、async=false、force=false、phase=auto、notify=true、zh/en/ko、skills/strategies；原始非空输入>50/空/拒绝400；同步200，async单202/重复409，批202及明细 | CA1031–1329；codes仅trim/去重、截20；仅codes/report_type/language主要消费，ko回zh；await jobs→200 completed；错误422/500。deterministic性质有披露 | 差P0 核（异步/输入）；完整分析链未 |
| POST `/market-review` | `market_review`：可空body，region配置或cn，严格区域；send_notification/notify=true；锁冲突409；后台202 task/trace/region | CA1332–1423；任意region、忽略通知、同步200 report/record，无同锁409 | 差P0 核 |
| GET `/tasks` | list：status CSV多值，limit20 1..100；全局pending/processing/total＋丰富task字段 | CA1425–1450,968–1022；limit50 clamp1..200，status整串比较，过滤后total，无全局计数/阶段来源等 | 差P1 核（筛选/契约） |
| GET `/tasks/stream` | SSE connected、补pending、订阅生命周期/进度/终态、30秒心跳 | CA1525–1540；一次tasks+done关闭；无订阅/心跳 | 缺P0 核 |
| GET `/tasks/{task_id}/flow` | `get_task_flow`→RunFlowSnapshot summary/lanes/nodes/edges/events；无404/DB500 | CA1495–1523；task/status/steps/flow，非rich graph | 差P1 核 |
| GET `/status/{task_id}` | `get_task_status`：六态含取消状态、嵌套分析/复盘payload、region/phase/skills；内存再DB；404/500。**无取消endpoint** | CA1452–1493；仅jobs简化result/flow，缺原复盘/丰富report字段；队列/恢复存在 | 差P0/P1 核（结构差）；原重建全链未 |

#### History（12），前缀 `/api/v1/history`

| METHOD PATH | U关键输入/默认→结果/错误；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `∅` | list：code/type/from/to，page1、limit20 1..100；别名候选/日期过滤；HistoryListResponse | CA70–99,HS78–158；简化normalize分组，日期坏值忽略；指数/跨市场候选不全 | 差P1 读 |
| DELETE `/by-code/{stock_code}` | delete_by_code：别名候选，空400，万条批删，零进度500，无匹配deleted0 | CA342–359；仅`code=?`，空422，无候选/批删 | 差/缺别名P0 核 |
| DELETE `∅` | body record_ids必需；去None/去重排序；空400；deleted | CA361–386；Vec<i64>，空/≤0为422，SQL单次删；级联未核 | 差P1 读 |
| GET `/stocks` | start/end、limit200 1..500；取min(3limit,500)、规范化分组最高ID；非法日期500 | CA1645–1668,HS390–489；粗normalize、日期422；同核心latest/count版式 | 差P1 读 |
| GET `/daily` | date可空、language默认zh无enum，page1/limit20 1..100；日内每资产latest/count、is_latest | CA1597–1635,HS492–625；语言限定zh/en/ko，简化别名；日期422 | 差P1 读 |
| GET `/{record_id}` | detail：整数ID或query_id；完整AnalysisReport重建context/fundamental/board/news/candlestick/consensus；404/500 | CA101–111；`analysis-core/src/service.rs:246–287`只基础meta/summary/价格/raw/news后builder；完整builder未读 | 差P1 读；字段精确范围未 |
| GET `/{record_id}/diagnostics` | `resolve_and_get_diagnostics`→RunDiagnosticSummary；404/500；service尾部未全 | CA125–135；service124–137即时从raw/context构造；原持久化含义未证 | 未P1 读 |
| GET `/{record_id}/flow` | `resolve_and_get_run_flow`→RunFlowSnapshot；404/500；持久JSON | CA137–220；completed/steps/diagnostics推断，无lanes/nodes/edges/events | 差P1 读 |
| GET `/{record_id}/news` | limit20 1..100；未知ID200空（service摘要）；异常500 | CA228–243,HS629–680；先查history，未知404，raw/context数组 | 差P1 读；原service尾部限制 |
| GET `/{record_id}/share-image-html` | loader detail+markdown；无404、生成500、HTML默认15000字上限413；禁缓存/CSP/品牌/candlestick净化 | CA245–259；render_share_html，无同上限/安全头/品牌路径；render全文未读 | 差P1 读 |
| GET `/{record_id}/share-image` | PNG attachment、禁缓存；404/500，renderer不可用503 | CA261–275；SVG MIME，无attachment/cache/同503；新文档声明SVG不证明旧兼容 | 差P1 读；格式声明调不等价 |
| GET `/{record_id}/markdown` | `get_markdown_report`：复盘优先已存原文，其他重建；404/专用generation_failed500 | CA113–123；service71–75总重渲染当前report；错误统一 | 差P1 读 |

新增comparison/export不计原版12；原HistoryService尾10,356字符未覆盖，涉及诊断/渲染/持久化的精确边界仍未。

#### Agent（11），前缀 `/api/v1/agent`

| METHOD PATH | U关键输入/默认→结果/错误；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/models` | get_models：backend deployments，配置错200空；deployment/provider/source/base/primary/fallback | CL64–90,358–369；registry缺503，模型扩展信封未逐字段原核 | 差P1 读 |
| GET `/status` | get_status：backend/available/experimental/version/error；配置不等于HTTP失败 | CL93–126；agent-core或llm-core，registry缺503 | 差P1 读 |
| GET `/skills` | skill manager user-invocable＋default_skill_id；可配置来源 | CG81–97；嵌入packs20/default bull_trend，不读同manager | 差P1 读 |
| GET `/strategies` | legacy skills派生、无category、OpenAPI隐藏 | CG99–116；内置＋SQLite自定义、category/source；扩展不抵扣原 | 差P1 读 |
| POST `/chat` | message/session/context/skills别名；generation1..36、request_id1..64；后端不可用400、冲突409、异常500；active stock/澄清状态 | CG398,458–563,617–649；**有request_id字段但执行未消费**；先写user再验generation；active_stock null；不可用503、run错200 false。skills省略保留，显式空数组不同 | 差P0 核（落库顺序）；原request_id幂等未证 |
| GET `/chat/sessions` | limit50无bounds、user_id；sessions标题/计数/时间；service含归属过滤 | CG216–252；limit clamp1..200，trim后前缀LIKE，缺原精确附加过滤 | 差P1 读 |
| GET `/chat/sessions/{session_id}` | limit100、负数全量；任意message dict＋public state/active stock/version/generation | CG254–338；忽略limit固定200、消息三字段、不存在404 | 差P1 读 |
| DELETE `/chat/sessions/{session_id}` | delete_session→deleted整数；存储关联语义未读全 | CG340–364；依次删msg/state/session、无整体事务；200 deleted0 | 差P1 读 |
| POST `/chat/send` | content1..50000、title未使用；无渠道/抑制/全失败200 false＋error；send_with_results | CG710–770；trim空400、无长度上限、title覆盖，dedupe=false，attempts数字；suppression精确码未核 | 差P1 读 |
| POST `/research` | question/stock可选；ResearchAgent子问题、30k/180秒、sources/token_usage；不可用400/异常500 | CG772–823；单次run、sources[]、预算未同实现，不可用503/run错200 false | 差P1 读 |
| POST `/chat/stream` | ChatRequest；data-only accepted/thinking/stage/tool/generation/done/error；300秒idle；准备冲突为SSE error | CG651–708；AG-UI/A2UI RUN_*/TEXT_*/ACTIVITY事件；准备错误HTTP；缺同idle；request_id未消费 | 调（协议）＋差P1；协议/落库核，其余读 |

原request_id非流未使用、流用于事件关联，**未证明原幂等保证**。原session commit-time并发、SkillAgent/Research内部、当前全部金融工具能力仍有未核；新增runs/orchestrate/策略管理/export不计11。

#### Stocks（8），前缀 `/api/v1/stocks`

| METHOD PATH | U关键输入/默认→结果/错误；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/extract-from-image` | file、include_raw=false；MIME/magic、5MiB、filename；vision base64，items/codes/raw；400具体错误/500 | CM338–386；仅基础MIME/长度，合法请求503；无vision/raw query | 缺P0 核 |
| POST `/parse-import` | JSON text或multipart；文件2MiB/文本100KiB；UTF8-sig/UTF16/GBK、xlsx首sheet/CSV header/name、items重复保留/codes去重；400分支 | CM252–336；ASCII token/UTF8 lossy、无xlsx/name/编码/文本上限；items去重/confidence1而原medium | 缺核心P0 核 |
| GET `/watchlist` | config snapshot；冲突409，其他500；WatchlistResponse完整schema未读 | CM204–209；SQLite config兜底，stock_codes/message，无同409路径 | 差/未P1 读 |
| POST `/watchlist/add` | alias校验400、match key去重、编辑配置冲突409 | CM211–235；校验去重保存、失败500，无同409；helper未全核 | 差P1 读 |
| POST `/watchlist/remove` | alias校验400、match key移除、配置409 | CM237–250；load/retain/save，无409 | 差P1 读 |
| GET `/{stock_code}/profile` | history_days60 1..365；canonical/market/as_of＋quote/history/research/intelligence/portfolio/monitors/evidence_quality；400/500 | CM388–573；stock_code/name/generated_at、cache close/analysis/news/alerts/data_quality，主字段/实时编排不同 | 差/核心替代P0 核 |
| GET `/{stock_code}/quote` | realtime quote；无结果404、异常500；current_price默认0，其余可空 | CM575–624；registry＋freshness；缺provider/history503、其余502，不用404；Quote完整字段未核 | 差P1 读 |
| GET `/{stock_code}/history` | period=daily，schema weekly/monthly但service仅daily；days30 1..365；价量清洗、name、metadata adjustment四枚举/ohlc_synthesized；422/500 | CM626–659,50–73；同daily-only，name null，首bar source硬编码qfq/none、synthesized false；provider错502/503 | 差P0/P1 核（披露）；数值按源核 |

#### Backtest（4），前缀 `/api/v1/backtest`

| METHOD PATH | U关键输入/默认→结果/错误；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/run` | body{}有效；code/force=false/window可选1..120/min_age可选0..365/date范围/limit200 1..2000；反向日期400；默认config window10/min_age14；不足bars尝试refill；RunStats | CB89–96,186–197；BS161–321；无refill，日期错422，额外engine/neutral；仅本地存insufficient。**无原phase run参数** | 差P0 核 |
| GET `/results` | code/window/date/**analysis_phase**、page1/limit20 1..200；反向日期400；phase分类、total/items/丰富action/context | CB98–121；BS323–418；无phase，clamp分页、日期422，report/name时间null | 差P0/P1 核（filter） |
| GET `/performance` | window/date/phase；scope overall，空404，反向日期400；metrics/diagnostics/quant | CB123–133；BS420–447；仅window/version，忽略date/phase，空零200 | 差P0 核 |
| GET `/performance/{code}` | 同上scope stock；空404含code | CB135–151；仅window/version，stock空404，仍忽略date/phase | 差P0/P1 核 |

新增strategies/parameterized不计原4。

#### Data（2）及v1 Health（1）

| METHOD PATH（完整） | U关键输入/默认→结果/错误；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/api/v1/data/overview` | `DataCapabilityService.get_overview`；无参数；as_of/providers/datasets/priorities/warnings，配置/健康/质量/覆盖/调度；500 | CM85–157；symbol=600519；generated_at/provider健康/7表行数/capability布尔；缺同场景/质量结构 | 差P1 读；完整registry未 |
| GET `/api/v1/data/capabilities` | 同 `_overview_response`、同schema/500 | CM665同handler，仍不同结构 | 差P1 读 |
| GET `/api/v1/health` | status ok＋本地ISO timestamp，不探DB/外部；desktop proof可选在app | CX634–655,727–730；UTC RFC3339＋version/uptimeSeconds；proof兼容未核 | 差P2 读；核心存活子实现 |

#### 应用层（8，条件注册契约），U `api/app.py`

| METHOD PATH（完整） | U关键语义；符号 | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/` | root：入口存在返回no-cache文档，否则部署说明 | CX716–718,759–762无首页；nginx＋`.nsh/out`另部署 | 调（架构）P1/P2 读 |
| GET `/health` | health：与v1同handler/desktop proof | CX728公开；nginx仅/api代理，顶层结果依产物/try_files | 差P2 读；部署条件核 |
| GET `/api/health` | 同health | CX727–730；nginx命中/api；新schema | 差P2 读 |
| GET `/stocks.index.json` | stock_index：远程cache/packaged候选、新鲜索引、重验证；无索引404 | CX657–702,731由stock_daily distinct code造索引、无同名称元数据/刷新；nginx无显式proxy，产物未检 | 差P1 核（条件性）；无HEAD缺陷 |
| HEAD `/stocks.index.json` | 同索引，无body | Axum `get(stock_index)`自动HEAD并去body；同数据源/部署差异 | HEAD机制等 核；整体差P1 |
| GET `/assets/{asset_path:path}` | containment/StaticFiles；缺JS/CSS保持媒体类型404 | server无此静态路由，nginx供资源；`server/tests/route_inventory.rs:36–53` WEB_ONLY豁免 | 调P2 读；MIME/404未 |
| HEAD `/assets/{asset_path:path}` | 同资源，无body | 同nginx边界，未验产物/响应 | 调＋未P2 读 |
| GET `/{full_path:path}` | SPA回退，静态文件或入口；未知/api专门JSON404，入口禁缓存 | CX fallback JSON404/未登录401；nginx try_files SPA，/api转API | 调P2 读；特殊路径结果依产物 |

### 4.3 Business：58 行

#### Portfolio（20），前缀 `/api/v1/portfolio`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/accounts` | create_account：name1..64，market=cn/base=CNY、broker/owner可空≤64；Account含scope；400/500 | CP146–152,PS297–322；长度有差，Account无scope | 差P1 读 |
| GET `/accounts` | include_inactive=false→accounts；500 | CP154–162,PS347–369有active筛选，缺scope | 差P2 读 |
| PUT `/accounts/{account_id}` | patch name/broker/market/base/owner/active；404/400/500 | CP164–173,PS372–446；null清空反序列化未证、无scope | 差P1 读 |
| DELETE `/accounts/{account_id}` | deactivate非删历史，deleted1/缺404 | CP175–188,PS448–455 soft delete/404 | 等（仅此子行为）P2 读 |
| POST `/trades` | account/symbol/date/side/qty/price、fee/tax/currency/UID→id+scope；超卖/UID/busy409；暂存后全timeline验证 | CP190–196,PS457–549；只前缀查再insert，冲突400、仅id | 差P0 核（future invariant）；scope读 |
| GET `/trades` | account/date_from/to/symbol/side+p20→匹配total/page | CP198–226,PS651–692；SQL分页后retain，total不匹配 | 差P1 核 |
| DELETE `/trades/{trade_id}` | deleted+scope，404/busy409 | CP229–238,PS630–634直接删/404，无scope/busy；不推断原删除未来保护 | 差P1 读 |
| POST `/cash-ledger` | account/date/in或out/正finite amount/currency/note→id+scope；400/409 | CP240–246,PS551–580；finite/方向有，缺scope/busy | 差P1 读 |
| GET `/cash-ledger` | account/date_from/to/direction+p20 | CP248–257,PS694–735；仅account/paging，忽略日期/方向 | 差P1 核 |
| DELETE `/cash-ledger/{entry_id}` | deleted+scope；404/409 | CP259–268,PS636–640；缺scope/busy | 差P1 读 |
| POST `/corporate-actions` | account/symbol/date/type；dividend≥0、split>0 finite；id+scope；400/409 | CP270–278,PS582–628；finite有，仅id；删除/拆股保护两版未证 | 差P1 读 |
| GET `/corporate-actions` | account/date_from/to/symbol/type+p20 | CP280–289,PS737–783仅account/paging | 差P1 核 |
| DELETE `/corporate-actions/{action_id}` | deleted+scope；404/409 | CP291–304,PS642–649；缺scope/busy | 差P1 读 |
| GET `/snapshot` | account/as_of可空、cost=fifo、include_realtime=true；回放/缓存positions,lots,snapshot | CP359–378,PS785–850,1017–1167；fifo/avg/live有，realized等用as_of FX；缺价/FX null、混币aggregate null有明确安全意图；cache writer未穷尽 | 差P0 核（FX）；调（null） |
| POST `/positions/{symbol}/analysis` | body account/phase/force；持仓/歧义400或404；重复409/接受202，notify/portfolio context | CP864–932；持仓/账户检查、portfolio_jobs submit存在；context/notify/force全语义未核 | 差P1 读 |
| POST `/imports/csv/parse` | multipart broker/file→records/counts/errors；400/500 | CP467–482；`portfolio-core/src/import.rs:231–347`三broker/UTF8/GBK存在；GB18030/日期/行错误待golden | 差P1 读 |
| GET `/imports/csv/brokers` | list_csv_brokers→brokers[] | CP560–565；import83–126,201–221；华泰/中信/招商及alias集合对应；完整item未证 | 等（仅支持集）P2 读 |
| POST `/imports/csv/commit` | multipart account/broker/file/dry_run=false；逐行提交/UID去重/失败计数，非整批原子；scope | CP503–529；import1325–1434逐行/dry-run已有；缺scope，受历史卖出不变量影响，hash兼容未证 | 差 候选P0 **未独立复核**（reader确认commit调用链受F08风险影响；F08的record_trade问题已独立确认）；其他CSV契约仍为读 |
| POST `/fx/refresh` | account/as_of可空→refresh；400/500 | CP738–818；registry/config enable/观测日落库、updated_stale等；原内部服务未读足 | 未P1 读；非缺路由 |
| GET `/risk` | account/as_of/cost=fifo/include_realtime=true；concentration/sector/drawdown/stop_loss/defensive signals | CP380–403,PS895–1014；缺sector/signals、无include_realtime、阈值来源有差 | 差P1 读 |

#### Alerts（10），前缀 `/api/v1/alerts`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/rules` | rule create→persisted；unsupported400/500 | CE125–132,AS280–299；可建多scope但非single运行skipped | 差P0 核（运行域） |
| GET `/rules` | enabled/type/scope/target/source+p20，items/total/rule_sources | CE134–152,AS424–486；legacy_effective=configured，repo精确过滤未全核 | 差P1 读 |
| GET `/rules/{rule_id}` | rule/cooldown，缺404 | CE154–161,AS301–367；DB/404有，cooldown全部策略未证 | 等（持久取单/404）P2 读 |
| PATCH `/rules/{rule_id}` | exclude_unset，null传service验证，400/404；停用坏legacy捷径 | CE163–171,AS369–400；区分unset/null但总normalize，与捷径不同 | 差P1 读 |
| DELETE `/rules/{rule_id}` | deleted1/缺404 | CE173–180,AS402–409 | 等（删除/404）P2 读 |
| POST `/rules/{rule_id}/enable` | flag持久变更，404/500 | CE182–197,AS411–422 | 等（flag/404）P2 读 |
| POST `/rules/{rule_id}/disable` | 同disable | CE182–189,199–204,AS411–422 | 等（flag/404）P2 读 |
| POST `/rules/{rule_id}/test` | 无行情body、真实数据dry-run、不写trigger/notification；批量展开/组合/市场 | CE206–220,AS488–579；额外TestContext可用，只single，其他skipped | 差P0 核 |
| GET `/triggers` | rule/target/status+p20；measure/threshold/source/diagnostic/analysis summary | CE290–306,AS753起；DB筛选存在，提取/分析链尾未全读 | 差/未P1 读 |
| GET `/notifications` | trigger/channel/success+p20；attempt/retry/error/latency | CE308–324,AS731–750；worker181–191 latency None；重试全策略未证 | 差P1 读 |

#### Decision signals（13），前缀 `/api/v1/decision-signals`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `∅` | create_signal exclude_unset；dedupe/renew/opposing invalidation；400/500 | CD122–132,DS73–240事务/expire/store实存；身份/profile逐条件未比 | 差P1 读 |
| GET `∅` | market/code/action/phase/profile/source/report/trace/trigger/status、4时间边界、holding_only=false/account+p20；lazy expire/窄gate历史回填 | CD136–184,DS275–435；主要filter有，无报告历史回填；持仓cache/active writer未穷尽 | 差P1 读；cache结论未 |
| POST `/outcomes/run` | signal_id>0/horizons/force=false/filters/limit100 1..500；幂等upsert/counters；404/400 | CD264–271；outcomes102–198,338–447已有upsert，limit clamp，resolver未深核 | 差P1 读 |
| GET `/outcomes` | signal_id>0/horizon/engine/status/outcome+p20，默认当前engine | CD235–261；API未检>0，service列表未全读 | 未P1 读 |
| GET `/outcomes/stats` | repeated horizons/statuses、engine；排archive/profile_calibration | CD275–302收CSV字符串；get_stats/calibration未全读 | 差P1 读 |
| GET `/stocks/{stock_code}/review` | horizon可选，只读review，弱样本仅观察；400/500 | CD323–334；DS常量19–27有，聚合quality未全读 | 未P1 读 |
| POST `/reassess` | report/profile/persist；缺404/类型400/guardrail400附reason/warnings | CD358–383；reassess30–250有提取/policy/persist；双方policy未全比 | 差/未P1 读 |
| GET `/latest/{stock_code}` | market可空、limit1 1..100；lazy expire后active | CD209–231,DS437–482；核心对应，代码alias/total未golden | 等（限定核心）P2 读 |
| GET `/{signal_id}` | lazy expire/item，缺404/存储500 | CD187–194,DS247–273；≤0额外400，终态待测 | 差P2 读 |
| GET `/{signal_id}/outcomes` | 当前engine，缺signal404 | CD305–315委托；对应service未读全 | 未P1 读 |
| GET `/{signal_id}/feedback` | 无feedback为null，缺signal404 | CD336–343委托；service未读 | 未P1 读 |
| PUT `/{signal_id}/feedback` | feedback必填、reason≤64/note≤1000/source=api；latest upsert；400/404 | CD345–356委托；校验/替换持久未完整读 | 未P1 读 |
| PATCH `/{signal_id}/status` | terminal不可active；metadata省略保留/null清空/object替换且保留profile；400/404/500 | CD196–207,DS488–543有三态分支，HTTP反序列化区未读完整 | 差/未P1 读 |

#### Intelligence（9），前缀 `/api/v1/intelligence`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/sources` | create_source：scope/symbol/sector需value；persist；400/500 | CI197–269,301–334,420–429；缺scope_value约束，长度拒绝而非截取，新增search | 差P1 读 |
| GET `/sources` | enabled/type/scope/market+p50；items/total/page | CI354–418；SQL先过滤分页，但page越界clamp | 差P2 读 |
| GET `/sources/templates` | type/market可空；配置NewsNow base等；500 | CI451–471,68–108；固定公共base，新增search | 差P1 读 |
| POST `/sources/templates/{template_id}` | 可空body override exclude_none，缺404/其余400 | CI492–530；空/404已有，override默认细节未全核 | 差P2 读 |
| POST `/sources/defaults` | 可空body enabled=false，skip已有→created_count/items | CI538–586；disabled/skip有，9项vs8家族/config边界差 | 差P2 读 |
| POST `/sources/test` | required source body，下载样本不存储；400/500 | CI902–926；真实transport/search、上游错502/503，共享HTTP策略未全核 | 差P1 读 |
| POST `/sources/{source_id}/fetch` | int id/dry_run=false；disabled400/缺404；dry-run不写清理/status；否则upsert/retention | CI1029–1104,934–970；INSERT OR IGNORE不更新、原始日期、固定30天retention | 差P1 读 |
| POST `/sources/fetch-enabled` | 无参数，逐源容错，整体ok=true | CI1106–1174；缺search registry可整批503，RSS也不执行；重复/日期同上 | 差P1 读 |
| GET `/items` | scope/value/market/query/days≥1+p50 | CI1207–1284；days≤0忽略、日期原始串字典比较；epoch/RFC2822未normalize | 差P1 读 |

#### Market sentiment（6），前缀 `/api/v1/market-sentiment`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| POST `/snapshots` | optional query trade_date，仅latest closed、日历；后台202、冲突409/日期422/日历503 | CA552–577；必需JSON date/previous/pools或局部cache，persist=false，同步200/保存201 | 差P0 核 |
| GET `/tasks/{task_id}` | 仅snapshot/narrative类型，其他404，completed才result | CA1586→1452–1492通用task无kind guard | 差P1 读（当前路径核，原guard未独立重提） |
| POST `/narratives` | query date；enable403、缺snapshot404、共享锁409；后台202 | CA768–838；JSON同步预览/保存、persist=false、无snapshot也可确定性占位 | 差P0 核 |
| GET `/snapshots` | end可空→latestclosed、limit30 1..120；未来422/日历503 | CA586–603；默认UTC今天，仅日期格式 | 差P1 核（closed门禁） |
| GET `/snapshots/{trade_date}` | future422/缺404，附narrative | CA605–616；有narrative，缺latestclosed约束 | 差P1 核（门禁） |
| GET `/trend` | end_date必填、limit30仅10/30/60；真实session、missing/different_definition | CA627–714；不足日期回weekday、额外sessions，不验证真实日历 | 差P0 核 |

### 4.4 Config：38 行

#### Auth（5），前缀 `/api/v1/auth`

占位符路径按现有工具证据原样保留；不得据此猜测秘密内容。此域只核功能持久化/访问边界，不研究密码算法。

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/status` | authEnabled/loggedIn/passwordSet/passwordChangeable/setupState；关闭时loggedIn/passwordSet=false | CX404–422；disabled loggedIn=true，可能保留passwordSet | 差P2 读 |
| POST `/settings` | update_settings：authEnabled必填、password/confirm/current；持久化、轮换cookie；400/401/429/500 | CX462–583；开关可省，仅内存，部分401/429分支缺 | 差P0 核（持久化）；其余读 |
| POST `/login` | password默认空/确认可选；首设/已有；disabled400、required/mismatch400、错误401、rate429；200 cookie | CX425–450；首设不通、disabled成功、handler未用rate_limit | 差P1 读，原全setup/rate未独立复核 |
| POST `/change-password` | current/new/confirm；成功204，参数/不允许400；有效会话 | CX585–631；确认/204有但仅内存 | 差P0 核（持久化） |
| POST `/logout` | 无body，服务端session轮换，204删cookie/失败500 | CX453–460；200 JSON仅清caller cookie，公开 | 差P1 核（撤销语义） |

#### System config（18），前缀 `/api/v1/system`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/scheduler/status` | schedule_times/next/last/success/error/warning/skip | CY1068–1088；interval提醒scheduler，非日分析 | 差P0 核 |
| POST `/scheduler/run-now` | 无body，后台分析接受，忙409 scheduler_busy/reason | CY1103–1142；await alert worker | 差P0 核 |
| GET `/config` | include_schema=true；version/mask_token/items/llm_yaml_active/providers/updated_at；500 | CY388–405；DB map、有类型value，缺原结构/有效运行来源 | 差P1 读；有效配置差核 |
| GET `/config/setup/status` | is_complete/ready_for_smoke/missing/next/checks | CY977–1003；configured/llm_ready/notify_ready/auth/watchlist/steps新结构 | 差P1 读 |
| GET `/config/generation-backends/status` | primary/fallback IDs及各backend能力 | CY758–760；单llm_status | 差P1 读 |
| POST `/config/generation-backends/status/preview` | items=[]/mask，纯草稿不落盘，400 validation/500 | CY770–809；有key/url即available启发式，不是连接证明 | 差P1 核（启发式）；原深层未 |
| POST `/config/generation-backends/smoke-test` | backend可空、mode=json(text/json)、draft/mask、timeout1..3600；success/mode/message/status | CY812–902；只现registry ping，忽略draft/mode/timeout，无同mode/status | 差P1 核 |
| GET `/config/agent-backends/status` | backend/available/experimental/version/error | CY753–755通用LLM，不检查同Agent backend | 差P1 读 |
| POST `/config/agent-backends/status/preview` | draft/mask，不落盘，AgentBackendStatus | CY770–803共用key/url启发式 | 差P1 核（启发式）；原深层未 |
| PUT `/config` | version必填/items≥1/string value/mask/reload=true；计数/updated/warnings；校验400/版本409/500 | CY417–509；version可空/items空/typed value、非整体load-save事务、reloaded回显请求 | 差P0 核（字段/reload）；竞态执行未 |
| GET `/config/export` | 独立admin/desktop gate，web auth disabled也403；raw env/version/updated；401/403/500 | CY553–561；无独立gate、重建env、exported_at | 差P0 核 |
| POST `/config/import` | version/content必填/reload=true，同gate；invalid/validation400、版本409 | CY563–637；optional version，简parser跳坏行、reload回显、无gate | 差P0 核（gate/reload）；parser读 |
| POST `/config/validate` | items≥1；issues含key/code/message/severity/expected/actual | CY518–536,339–362；默认空、仅少数类型检查、key/message | 差P1 读 |
| POST `/config/llm/test-channel` | protocol/openai、surface/chat_completions、timeout20、capability_checks/saved-secret/extra_headers；结构结果 | CL141–258,362–365；**路由存在**，缺saved/header/surface/checks，忽略timeout、capability_results={} | 差P1 核（接收/转发差）；原执行正确性未 |
| POST `/config/notification/test-channel` | 15值channel枚举、draft/mask、title1..80/content1..1000、timeout20 1..120；attempts数组 | CY904–974；忽略draft/timeout，未知channel可能默认全发，attempts数字 | 差P1 核 |
| POST `/config/llm/discover-models` | protocol/base/key/models、timeout20/saved-secret/headers；IDs/diagnostic | CL282–355,366–369；路由有，缺saved/header/timeout | 差P1 核 |
| GET `/config/schema` | schema_version/categories，type/control/options/docs等 | CY511–515；version/fields新schema | 差P1 读 |
| GET `/doctor` | run_doctor_diagnostics离线脱敏；500；原doctor service未读 | CY1006–1065 storage/llm/notify/watchlist另一组检查 | 未P2 读 |

#### Screening（13），前缀 `/api/v1/screening`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/status` | enabled/available/engine/strategy/source health/diagnostic | CS231–259固定enabled/available=true，未读enable配置 | 差P1 读 |
| GET `/strategies` | enabled/available guard；enabled/strategies/count/metadata | CS68–75仅strategies，compiled12有不代表pipeline | 差P1 读 |
| GET `/hotspots` | provider≤32/top12 1..50/refresh=false/details=false；cache/live/fallback | CS435–467近期picks派生，忽略refresh/details、stale=false/source_errors=[] | 差P1 读 |
| GET `/hotspots/{topic:path}` | topic可slash、provider/refresh/search=false | CS478–531 wildcard有，query全忽略，历史picks | 差P1 读 |
| POST `/screen/check` | market cn/us/strategy可空/snapshot必填dict；422；全部checks真才pass | CS78–140；snapshot默认null、400；默认策略/全通过/supplied_snapshot子行为有 | 差P2 读；逐filter未 |
| POST `/screen/tasks` | market=cn/strategy默认/max20 1..100/seed≤128，无rows；真实后台202/进度 | CS534–611；同步rows评估后写completed再202 | 调（supplied snapshot）＋差P0 核 |
| GET `/screen/tasks/{task_id}` | kind限定screening_screen，专用404、completed dict才result/error脱敏 | CS614–646；kind/404有，实际仅同步完成行/error null | 差P1 读 |
| POST `/screen` | 同四字段无rows，在线snapshot/daily/enrich/recheck/排名/保存 | CS143–194；core117–270只rows、daily过滤移除且无回补 | 调＋差/缺自动路径P0 核 |
| GET `/history` | limit20 1..100/strategy≤64/market≤16；条件历史/count | CS59–62,197–217/core387–398；仅limit，无strategy/market、count差 | 差P1 读 |
| GET `/history/{run_id}` | 持久详情，缺404 | CS220–228/core426–459；DB详情有，完整metadata未逐字段 | 差/未P1 读 |
| GET `/source-history` | limit100 1..100；真实来源/fallback/error聚合 | CS285–350；框架有但source=request/errors空，clamp | 差P1 读 |
| POST `/runs/{run_id}/promote-watchlist` | 可无body/top10 1..30；added字符串[]/already_present/total；404/409/500 | CS657–712；去重有，added对象[]/skipped/count，无原config版本冲突 | 差P1 读 |
| POST `/runs/{run_id}/analyze-top` | 可无body/top5 1..10/report=detailed四值；真实queue submit/skills/submitted/duplicates/failed | CS715–787；仅SQL pending，无enqueue/spawn/skills/恢复task_type | 差P0 核 |

#### Usage（2），前缀 `/api/v1/usage`

| METHOD PATH | U关键输入/默认→结果/错误；handler | C坐标与语义 | 状态/复核 |
|---|---|---|---|
| GET `/summary` | period=month，精确today/month/all否则month；北京时间窗口/日期；tokens/calls/model/type | CU46–53；usage-core182–251；主要聚合有，UTC后截日期标签可前一天，额外trim/lowercase | 差P1 核（日期标签）；非统计窗口全错 |
| GET `/dashboard` | 同period；limit50 1..200越界422；summary/recent ISO | CU56–65；core254–295；clamp limit，新provider/latency/status，日期同上 | 差P1 核（日期）；其他读 |

## 5. 63 个目录条目：逐项状态、证据及不确定性

### 5.1 Agent YAML（20）

U路径=`strategies/<id>.yaml`；C路径=`plugins/agent-strategies/strategies/<id>.yaml`。主线程已直接校准 `plugins/agent-core/src/lib.rs`：44–63是20个嵌入资源，67–80是`StrategyPack`字段，82–89是反序列化加载，770–803是选包和preamble消费点。reader与verifier此前混用了资源/结构体坐标，此处以实际Read为准。32份YAML已逐份读字节并比较：20份Agent资源均不同，原`instructions/required_tools/core_rules/aliases/market_regimes`结构未原样保留；当前loader仅反序列化声明字段，preamble消费description/analysis_prompt。这里只确认资源与字段消费差异，不据此声明完整金融工具能力绝对缺失。共通C只解析metadata/description/analysis_prompt，不消费YAML entry/exit/risk等；未选固定bull_trend，内置工具与原required_tools不相同，外部MCP能否补齐未核。U共通`src/agent/skills/{base,skill_agent,router,defaults}.py`负责instructions、tools及路由；独立复核确认共享加载差异和A01，**A02–A20逐项均未独立复核**。以下每项整体为差P1，不能用同名文件算等价；原工具/公式全链未验收。

| # / id | U instructions关键语义 | C YAML实际读到的差异/坐标 | 状态/不确定性 |
|---|---|---|---|
| A01 bull_trend | MA5≥10≥20/MA20升、回踩量价、结构止损、+12/+8/+10/-12 | :15–29 MA5>10>20>60、ADX>25、固定6%；执行只概括prompt | 差P1 核（部分规则/共享链） |
| A02 bollinger_squeeze | 带宽<8%/约60日25分位、位置≥.75/VWAP20、量比5≥1.5或OBV、2ATR | :14–28 20分位/量1.8/固定5%，原组合确认未消费 | 差P1 读，逐规则未独立复核 |
| A03 bottom_volume | 30日/20日跌>15%、量>5均3倍/量比>3、仓20–30% | :14–28 一年低位/20均2倍/MACD/RSI | 差P1 读 |
| A04 box_oscillation | 60–120日、支阻5%、支撑下3%、窄箱<5%避开、两日确认 | :14–28 40日/箱宽10–25%/箱高70%止盈/4%止损 | 差P1 读 |
| A05 chan_theory | 60日/三段重叠/三个中枢、MACD面积、日周仓位 | :15–29 简化买卖点、6/18/25%参数且loader不读 | 差P1 读 |
| A06 dragon_head | 板块排名/换手>5/量比>1.5/超板块>2/偏离7与10 | :14–28 首二板/封单/接力替代 | 差P1 读 |
| A07 emotion_cycle | 个股换手分档、20/60日与一年、底顶五清单/3或5项分档 | :14–28 全市场涨停/炸板/空间板 | 差P1 读 |
| A08 event_driven | 日期真实性/传导/已定价/兑现验证、证据不清降置信 | :14–28 首日缺口等新条件，分类分值未消费 | 差P1 读 |
| A09 expectation_repricing | 证据传言分离、预期锚/估值/量价、四类结论 | :14–28 连续上调/估值分位/机构关注 | 差P1 读 |
| A10 growth_quality | 收入/利润/现金流/ROE方向一致、估值与减速、四类结论 | :15–30 新增长20%、ROE12%、现金流.8、PEG1.5且未消费 | 差P1 读 |
| A11 hot_theme | 阶段/受益相关性/广度/消息质量、直接间接弱相关 | :14–28 涨停封板/两日资金流出，原证据输出未保留 | 差P1 读 |
| A12 ma_golden_cross | 近3日5上穿10、10/20更强、量比>1.2/偏离<5 | :16–31 双交叉/量1.5/涨1–7 | 差P1 读 |
| A13 momentum_quality | ROC20/60、Sharpe60≥1、MDD≥-15/波动≤45、VWAP/OBV/MFI/N/A | :15–30 60日市场前20%/ROE/MA60，风险调整动量缺 | 差P1 读；非同名screen策略 |
| A14 one_yang_three_yin | 首阳>2%、三日不破开盘/量<.8、第5日过首阳收盘 | :14–29 首阳>3%、不破最低、第4日过第三高 | 差P1 读 |
| A15 rsi_mean_reversion | ADX≥28空头否决、RSI6/MFI/J组合、BOLL或VWAP、2ATR/禁摊平 | :14–28 RSI14或6/MA20两标准差，无同否决组合 | 差P1 读 |
| A16 shrink_pullback | 5>10>20、距5为1%或10为2%、量<5均70%、筹码50–80 | :14–28 上涨段量60%/MA10或20/8日退出 | 差P1 读 |
| A17 turtle_donchian | 排当日前20高/≥21根、入场-2ATR不可下移、波动>5减半、前10低 | :13–27 有20/10和2ATR概念，样本/窗口/止损约束未保留 | 差P1 读 |
| A18 vcp_breakout | MA20/60、振幅比<.70理想.55、高点距-12%、量.85/1.5 | :15–30 MA20/50、定性收缩 | 差P1 读 |
| A19 volume_breakout | 量>5均2/量比2、日幅顶部30%、偏离<5、阻力下3% | :15–30 20均2/涨2–9/横8日/5%止损 | 差P1 读 |
| A20 wave_theory | 120日、二浪38.2–61.8%、三浪1.618–2.618、非最短/不重叠、级别置信度 | :13–27 部分概念，无同样本/比例/输出约束 | 差P1 读 |

下一任务：先补可消费instructions/元数据/工具/路由契约，再用固定工具返回和prompt/输出golden逐策略核验，不从YAML风险字段存在推断执行生效；没有上述交易规则变更的意图批准证据。

### 5.2 Screening YAML（12）

U=`src/services/screening/strategies/<id>.yaml`；C=`plugins/screening-core/assets/strategies/<id>.yaml`。reader先核到以下参数子集相符；主线程随后直接读取双方12份资源并逐字节比较，**12份YAML全部字节相同，资源本身已有等价静态证据**。这不证明读取/过滤/排名/取数执行链等价，整体仍差。共通C core117–270无snapshot取数、无daily补全重检、固定llm_ranked/daily_enriched=false，先截output_count再overlay；US不执行行业cap。U `src/services/screening/pipeline.py:_screen_with_config`先扩shortlist再LLM/deep/remote/variant。除S11与共享链外均未独立逐项复核，filter/scorer/risk公式未比较。本表P0仅指F13已独立确认的共享在线取数／日线准入缺口；每个YAML的具体参数、公式和排名语义，除S11明示范围外均未独立复核。

| # / id | 参数子集与C YAML坐标 | 整体状态/证据债 |
|---|---|---|
| S01 balanced_alpha | :19–74；amount≥1亿/MV≥50亿/PE0–80/PB0–8/涨-4–8.5/价3–220；权重22/18/20/15/12/5/5/3 | 差P0（共享路径核）／P1（逐策略读，未独立复核）；参数等子证据、无在线链 |
| S02 blue_chip_income | :19–85；amount1.2亿/MV300亿/PE22/PB3.2/换.4/量.6/涨-3–4/价3–180；30/26/18/12/6/5/3 | 差P0（共享路径核）／P1（逐策略读，未独立复核）；两端无明确股息硬筛，不能称已验分红筛选 |
| S03 capital_heat | :19–73；amount3亿/换2/量1.5/涨1–9.5/价3–220；32/28/16/10/10/4 | 差P0（共享路径核）／P1（逐策略读，未独立复核）；题材上下文未接 |
| S04 dual_low | :19–77；amount.5亿/PE15/PB2/MV50–3000亿/价3–80/涨±4.5；34/20/14/10/10/6/6 | 差P0（共享路径核）／P1（逐策略读，未独立复核） |
| S05 low_volatility_quality | :19–92；ROC60 -10–35/signal55/range28/vol32/MDD-8/ATR4.5；stability30% | 差P0；daily剥离共享问题核，逐YAML读 |
| S06 momentum_quality | :19–75；amount2亿/MV80亿/PE60/PB8/涨-3.5–7.5/价4–220；28/15/18/15/12/4/6/2 | 差P0（共享路径核）／P1（逐策略读，未独立复核） |
| S07 oversold_reversal | :19–73；amount.8亿/换1/涨-8至-1/PE80/PB8/价3–180；40/20/18/16/6 | 差P0（共享路径核）／P1（逐策略读，未独立复核） |
| S08 quality_value | :19–74；amount.8亿/PE25/PB4/MV100–8000亿/涨-3.5–5/价3–180；32/24/18/8/8/4/6 | 差P0（共享路径核）／P1（逐策略读，未独立复核） |
| S09 shrink_pullback | :19–75；MA多头/价>MA20/signal65/量比20≤1.5/回踩-2–8/vol45/MDD-12/ATR6.5 | 差P0；daily共享核，逐YAML读 |
| S10 us_liquid_momentum | :17–47；USD价5/额2500万/涨-5–12/量.5；50/30/20，原完成交易日样本池 | 差P0（共享路径核）／P1（逐策略读，未独立复核）；无原样本池/日期保证 |
| S11 us_momentum_quality | :19–60；USD额2000万/MV20亿/价5/涨-6–10；34/8/20/18/16/4；hard_cap2 | 差P0/P1 核（参数/cap共享）；公式/源fallback未 |
| S12 volume_breakout | :19–77；额1亿/换3/量2/涨2–9.9；MA20/signal60/MACD/breakout-1/range35/volume20≥1.3/body.5/consolidation8 | 差P0；daily共享核，逐YAML读 |

### 5.3 Provider（16）

U=`data_provider/<name>_fetcher.py`，C=`plugins/market-<name>/src/lib.rs`（Taiwan插件为market-tw-institutional）。原补充信息provider不必是价格源；共同quote/history port不覆盖全部原能力。**独立核7项，其他9项仅reader**。

文件名采用小写源标识：`akshare, alphavantage, baostock, efinance, finnhub, futu, hithink, longbridge, miaoxiang, pytdx, tencent, tickflow, tickplus, tushare, tw_institutional, yfinance`。上游为 `data_provider/<标识>_fetcher.py`；当前为 `plugins/market-<标识>/src/lib.rs`，仅 `tw_institutional` 的插件目录改用 `market-tw-institutional`。

| # / 源 | U方法/关键语义 | C坐标与差距 | 状态/复核/下一任务 |
|---|---|---|---|
| M01 AkShare | `_fetch_raw_data/get_realtime_quote` CN股/ETF/指数/HK，EM→Sina→Tencent、统计/板块/筹码 | :168–205,219–264六位CN、历史EM→Sina/quote Sina，无同HK/补充port | 差P1 读；分市场/回退fixture，长源仅摘要 |
| M02 AlphaVantage | `_fetch_raw_data/_normalize_data` US daily compact/日期、未复权amount=V×C | :124–133 history未实现、仅quote | 缺历史P1 读；补daily/限额 |
| M03 Baostock | `_fetch_raw_data/get_chip_distribution` qfq2/日期/筹码估算、不US/HK/BSE | :208–235,332–376 qfq2子对应，交易所推断仅60/68、日线构quote | 差P1 读；ETF/交易所/能力隔离 |
| M04 eFinance | `_fetch_stock_data/_fetch_etf_data/get_main_indices` CN股ETF qfq/指数ETF实时/统计 | :32–43,168–191泛kline，9开头market1、其余HK推断 | 差P1 读；BSE/ETF/指数fixture |
| M05 Finnhub | `_fetch_raw_data/_normalize_data/get_realtime_quote` US candles UTC/amount=V×C | :68,108–117 history未实现、quote时间epoch字符串 | 缺/差P1 读；history/时间 |
| M06 Futu | `_fetch_raw_data` HK NONE，CN/US前复权；另基础/日历/财务/行动/资金 | :250–280全市场Forward，feature关闭不可用 | 差P0/P1 核（HK）；feature/其他能力未 |
| M07 HiThink | `_thscode/_fetch_historical_window` SH/SZ/BJ股票排ETF、不复权/分窗/交易日完整 | :111–121,157–162只六位、BJ推SZ/ETF可入，无同完整性 | 差P1 读；市场/日期fixture |
| M08 Longbridge | `_to_longbridge_symbol/_get_ctx` US/HK至少4位、OAuth优先再legacy、前复权 | :26–47,99–136,189–249仅三key、00700→700.HK、最近N根 | 差P1 读；OAuth/代码/日期 |
| M09 Miaoxiang | `get_chip_distribution/get_capital_flow` 股筹/资金单位归一；明确无daily | :40–43,127–205变自然语言价格查询，无原补充方法 | 缺原能力/差P1 读；独立port |
| M10 Pytdx | `_fetch_raw_data/_normalize_data/get_realtime_quote` 未复权/≤800/日期/五档 | :141–160,207–276,439–450有800和非BSE六位、仅最近N、无五档/时间 | 差P1 读；协议数值golden未 |
| M11 Tencent | `_lots_to_shares/_fetch_raw_data/get_market_stats` 非STAR量×100/日期覆盖/统计时点 | :55,119–132,195–213量原样/prev_close缺/身份市场推断差 | 差P0/P1 核（单位）；首字段symbol含义需fixture，不称实测错误 |
| M12 TickFlow | `_cn_lots_to_shares/_normalize_adjust` CN量×100/五调整默认none/冷却预取 | :63–75,132,181,227–244量不转/固定forward/BJ映射差 | 差P0/P1 核（单位/调整）；其他读 |
| M13 TickPlus | `_symbol/_normalize_data/_load_quotes` 排指数/ETF、量×100、fullfactor→fullquotes | :80,108,182–198量不转/无adjust、ETF识别不一/仅fullquotes | 差P0/P1 核；市场全形式未 |
| M14 Tushare | `_normalize_data/_fetch_raw_data` CN量×100/额×1000、HK/ETF独立API | :137–192,240–249统一daily、原量额、排序前prev_close | 差P0 核；倒序/市场fixture |
| M15 Taiwan institutional | `get_institutional_net/_build_record` signed shares/字段名/TPEx日期 | :32–71,103–125股数写price/abs改号/位置列/UTC今日 | 差P0 核（DTO/符号）；全部fallback接入未 |
| M16 yfinance | `_fetch_raw_data/_normalize_data/get_realtime_quote` auto_adjust整OHLC、amount=V×C、Stooq/intraday | :68–134,152–229仅close adj/amount None/日线quote，无同内部fallback | 差P0/P1 核（混口径）；独立Stooq不证明同链 |

原DataFetcherManager全路由、当前symbol.rs所有形式、真实SDK/账户权限、基础/筹码/板块/日历替代尚未全核。行情错误码/新鲜度不能由插件存在推定。

### 5.4 Sender（15）

U=`src/notification_sender/<id>_sender.py`；C=`plugins/notify-<id>/src/lib.rs`。reader读了15 wrapper，共用`notify-core/src/channels.rs:189–274,328–346`；Message仅title/content/markdown/idempotency/tags，无图片/文件载荷；`service.rs:184–216`**有通用重试**，不能写完全无重试。独立只核共享2xx缺陷、Email wrapper与原五渠道业务判断；其余payload/auth/media/长度差异未独立逐渠道复核。

sender文件标识采用小写及下划线：例如 `custom_webhook`、`wecom_aibot`。对应当前插件目录分别是 `notify-custom-webhook`、`notify-wecom-aibot`，不能将上游下划线标识原样代入插件目录；其余显示名称按对应小写文件标识定位。

| # / sender | U符号/关键语义 | C具体差异/坐标 | 状态/复核/不确定性 |
|---|---|---|---|
| N01 AstrBot | `_send_astrbot` Markdown→HTML、生产时钟、排序JSON序列化 | shared260,291–298原文本/默认timestamp0、序列化不同 | 差P1 读；仅功能性互操作fixture，未分析密码算法 |
| N02 custom_webhook | payload/template/image方法；目的地适配/模板/Bearer/PNG/限额 | shared261–267固定JSON，无模板/媒体/目的地分支 | 差/缺子能力P1 读 |
| N03 DingTalk | `send_to_dingtalk/_split_chunks_by_wire_bytes` 签名/表格/20KB/errcode0 | shared172–183,197–200相似payload，但无分片/表格，2xx即成功 | 差P0/P1；业务回执核，其余读 |
| N04 Discord | `send_to_discord` webhook或Bot/2000/429 Retry-After | shared224–227 webhook text，无Bot header/分片/专用限流 | 差P1 读 |
| N05 Email | `send_to_email/_send_email_with_inline_image` SMTP SSL/STARTTLS、MIME/组收件/CID | wrapper18–27,50–51；shared268–273,328–346 HTTP JSON | 缺SMTP P0 核；附件细节未执行 |
| N06 Feishu | webhook/App/签名、V2→V1/text安全fallback、20/30K分页/file/业务码 | shared201–207单简卡，无同App/分页/file/签名，2xx成功 | 差 候选P0/P1 **未独立复核** |
| N07 Gotify | `resolve_gotify_message_endpoint/send_to_gotify` base→/message、X-Gotify-Key/表格、2xx | shared231–235,280–284主体相似，额外Bearer、无endpoint归一/表格；配置完整性差 | 差P1 读 |
| N08 ntfy | endpoint拆server/topic、Bearer、3900 UTF8字节块 | shared236–241,280–284单独topic/额外X-Gotify-Key、无分片 | 差P1 读 |
| N09 Pushover | form/plain/1024/status1 | shared242–248 JSON/rawMarkdown/priority0，无分片 | 差P0/P1；业务回执核，其余读 |
| N10 PushPlus | topic/ViewModel HTML→Markdown/20KB/code200 | shared249–254固定Markdown，无topic/HTML/分片 | 差P0/P1；业务回执核，其余读 |
| N11 ServerChan3 | Max/v3/Turbo URL、short64/code或errno | shared255–259类似字段，无short/body判断；旧key路由的server配置未读 | 差 候选P0/P1 **未独立复核**；URL全链未 |
| N12 Slack | Bot优先/Bearer/blocks50/section3000/39KB/image upload；webhook body=ok | shared228–230只text，无同Bot/blocks/media/分片 | 差 候选P0/P1 **未独立复核** |
| N13 Telegram | HTML/Markdown降级/4096 UTF16/topic/photo/ok/Retry-After | shared212–223固定Markdown、thread_id字符串、无分片/photo/parse降级 | 差P0/P1；业务回执核，其余读 |
| N14 Wechat | text/markdown 2000/4000字节、2MiB PNG、errcode0 | shared193–196仅Markdown，无text/media/限额 | 差P0/P1；业务回执核，其余读 |
| N15 Wecom AIBot | `send_to_wecom_aibot_chat` chat_id/auth-ready客户端/进程间交接/约4096块 | wrapper18–33,56–57为HTTP WecomMarkdown，无原主动客户端生命周期 | 缺原推送链 候选P0/P1 **未独立复核** |

下一任务：按渠道分别做transport、payload、响应业务码、重试/分片/媒体fixture；不能把HTTP gateway覆盖原SMTP或AIBot生命周期，也不应把15名字当15条生产链已验。

## 6. 36 个 ORM 表及导入边界

U均为`src/storage.py:<ORM符号>`，固定U；六域初审采用分页摘要覆盖233,413字符，随后主线程从本地原始文本AST补齐全部36个ORM声明的精确行范围（表中U坐标）。该坐标是机械定位，不等于每列CRUD均经直接通读。C DDL统一`crates/dsa-service-storage/src/lib.rs`。**没有逐表CRUD/default/序列化验收**；“列集/键对应”不扩张为业务等价。除ST两项及共有列/分kind机制外，下表多为reader、未独立复核。

| # / 表（U ORM） | C DDL行 | schema / 值 / 导入边界及状态 |
|---|---|---|
| 1 schema_migrations（DatabaseSchemaMigration，U:100–107） | 718–745 | 调P2：String64 PK＋description/DateTime改INTEGER version/name/epoch；导入排除，不混迁移账本 |
| 2 database_instance_meta（DatabaseInstanceMeta，U:110–120） | 423–430 | 差P1：列名保留但导入排除；原ledger scope/revision/祖先/旋转不由建表证明 |
| 3 stock_daily_close_gap（StockDailyCloseGap，U:123–129） | 431–435 | 等（仅code/date复合键/列）P2；Date→TEXT，记录读写/codec未 |
| 4 stock_daily（StockDaily，U:132–222） | 73–95,628–632 | 差P1：数值/source/provenance/canonical及唯一键有，丢created_at/updated_at、增fetched_at；清洗/未收盘过滤/upsert计数未 |
| 5 news_intel（NewsIntel，U:225–270） | 436–464 | 未P2：字段/URL唯一相近；时间default/更新/嵌套事务/取消未 |
| 6 intelligence_sources（IntelligenceSource，U:273–295） | 346–352 | 差P0 核（ST父子顺序）；name unique有，时间/enabled写值未逐项 |
| 7 intelligence_items（IntelligenceItem，U:298–329） | 353–361 | 差P0 核（child先insert）；FK/scoped unique/sentinel有，原旧URL-only/NULL scope修复不由导入执行 |
| 8 fundamental_snapshot（FundamentalSnapshot，U:332–354） | 465–475 | 未P2：payload/source_chain/coverage有；JSON及写错0/读错None语义未 |
| 9 screening_runs（ScreeningRun，U:357–380） | 337–345 | 未P2：run unique/字段大体有；upsert/warning去重/UTC/JSON fallback未 |
| 10 analysis_history（AnalysisHistory，U:383–444） | 100–107 | 未P1：列集有；原删除signals/outcomes/feedback/backtest/skill闭包单事务，C闭包未全核 |
| 11 market_sentiment_snapshots（MarketSentimentSnapshot，U:447–455） | 362–365 | 差P2：market/date PK/payload有，created_at原NOT NULL UTC default而C可NULL；immutable需服务证据 |
| 12 market_sentiment_narratives（MarketSentimentNarrative，U:458–470） | 366–369 | 差P2：键/payload有，created_at null/default/onupdate差，更新服务未全 |
| 13 backtest_results（BacktestResult，U:473–538） | 108–123 | 差P1：analysis_history_id FK缺，engine默认v1→v1.2；导入不转换，不直接将版本差判bug |
| 14 backtest_summaries（BacktestSummary，U:541–593） | 124–136 | 未P2：主字段/unique有；NULL code unique/computed_at/default/JSON未 |
| 15 portfolio_accounts（PortfolioAccount，U:596–613） | 175–186 | 差P1：导入同ID身份不比is_active/updated_at但比created_at；旧时间格式合并未证 |
| 16 portfolio_trades（PortfolioTrade，U:616–641） | 187–206 | 差P1：双unique有、新cascade；导入保留ID/拒绝错引；note/created不作身份；两边Float/REAL非Decimal |
| 17 portfolio_cash_ledger（PortfolioCashLedger，U:644–668） | 207–219 | 差P1：非NULL source_uid partial unique有、增cascade；日期/default/amount解释未逐列 |
| 18 portfolio_corporate_actions（PortfolioCorporateAction，U:671–690） | 220–233 | 差P1：列有/增cascade；NULL金额/事件枚举/回放须业务fixture |
| 19 portfolio_positions（PortfolioPosition，U:720–749） | 234–250 | 差P1：unique含cost_method有；account显式FK缺、导入补隐式；部分market/currency default缺 |
| 20 portfolio_position_lots（PortfolioPositionLot，U:752–771） | 251–264 | 差P1：account/source_trade FK缺、导入补隐式并拒不同ID自然键父；无ID映射 |
| 21 portfolio_daily_snapshots（PortfolioDailySnapshot，U:774–803） | 265–283 | 差P1：列/unique有、account FK缺而导入补；payload/stale/FX重算未 |
| 22 portfolio_fx_rates（PortfolioFxRate，U:806–827） | 284–294 | 未P1：pair/date unique/rate/source/stale有；日期/default/精度/重放未全 |
| 23 conversation_messages（ConversationMessage，U:830–840） | 393–408 | 差P0 核：新增sessions FK，原无父表导致ST-P0-01；增metadata_json，created_at可NULL→NOT NULL |
| 24 conversation_session_states（ConversationSessionState，U:843–862） | 476–490 | 未P1：version/generation/accepted anchor列有；CAS/accepted-turn并发不由DDL证明 |
| 25 conversation_summaries（ConversationSummary，U:874–886） | 491–503 | 未P1：字段/unique有；generation、范围前进/source anchor检查未核 |
| 26 agent_provider_turns（AgentProviderTurn，U:889–911） | 504–528 | 未P1：列有；accepted/anchor、must_roundtrip bucket裁剪、坏JSON降级未核 |
| 27 llm_usage（LLMUsage，U:914–984） | 374–392,619–625 | 调＋差P1：usage-core1–6明确裁剪telemetry，基础tokens有、新session/latency/status/error；导入时间codec未证 |
| 28 alert_rules（AlertRuleRecord，U:1060–1081） | 141–150 | 未P2：主字段/文本policy有；JSON/enabled/cooldown/notification解释未逐列 |
| 29 alert_triggers（AlertTriggerRecord，U:1084–1107） | 151–157 | 未P2：字段有；原rule_id也无FK，不误列新增缺陷；时间/diagnostic未 |
| 30 alert_notifications（AlertNotificationRecord，U:1110–1132） | 158–164 | 未P2：attempt/success/retryable有；原trigger也无FK；重试/清理未 |
| 31 alert_cooldowns（AlertCooldownRecord，U:1135–1154） | 165–170 | 未P2：unique(rule,target,severity)有；NULL rule unique/策略解释未 |
| 32 decision_signals（DecisionSignalRecord，U:1157–1248） | 299–314 | 差P1：字段大体有；原profile-aware索引/metadata迁移反填，导入不反填；查询生命周期另核 |
| 33 decision_signal_outcomes（DecisionSignalOutcomeRecord，U:1251–1289） | 315–327 | 未P1：unique/列有；原signal本来也无FK；date/holding/eval统计解释未 |
| 34 decision_signal_feedback（DecisionSignalFeedbackRecord，U:1292–1304） | 328–332 | 未P2：signal唯一/列有、原也无FK；反馈枚举/upsert未全 |
| 35 skill_opinion_samples（SkillOpinionSampleRecord，U:1307–1348） | 529–555 | 差P0 核（子先父导入）；sample unique/analysis FK有，immutable未核 |
| 36 skill_opinion_outcomes（SkillOpinionOutcomeRecord，U:1351–1425） | 556–592 | 差P0 核：立即cascade FK、horizon/status/outcome/check有；ST顺序阻断；日期/评估未核 |

**36之外**：U `DatabaseManager._rebuild_sqlite_ledger_revision` 用原生SQL建`portfolio_ledger_revision`及变更触发器；不在ORM `__tablename__`计数。C已读schema未见对应；ledger scope/指纹/缓存隔离不能仅对36表下结论。全仓其他writer/trigger未穷尽，特别不能断言持仓缓存绝无writer。

### 6.1 Legacy import已有保护与剩余风险

C `plugins/import-core/src/lib.rs`：只读源库621–623、integrity_check633–667；apply confirm2170–2182；排除内部迁移/runtime/meta51–56,1904–1906；PK/unique身份冲突1935–2047；隐式portfolio引用58–69,1763–1895；备份前与database事务内二次预检2191–2198/2095–2101；绑定值/引用列名2111–2126。C storage863–881在线备份/完整性，785–837启动migration备份/失败恢复。**这些保护实存，不建议关闭FK或简单INSERT OR IGNORE绕过。**

- ST-P0-01/02：见F18，独立确认；须生成sessions及依赖拓扑计划。
- ST-P1-03：1908–1919只共有列，316–321只报告表/行，无丢列清单，独立确认机制；全部telemetry损失尚未独立穷尽。`KNOWN_TABLES`12仅识别预览，不是实际36表白名单。
- ST-P1-04：2095–2142仅database事务，2206–2315其他kind先后单独写/config最后；backup不是自动跨kind回滚，独立确认。
- ST-P1-05：1390–1462,1646–1659为affinity转换，1515–1554用SQL default，不等于SQLAlchemy client default。Date/naive/microsecond/JSON/enum codec **未独立确认完整兼容**。usage读时只RFC3339或无微秒格式（usage-core113–127），查询先执行；不能据此声称已复现漏计。
- inspection871–885只选首个有已知表数据库，不合并多库；即使只选database也先inspect目录其他env/strategy/OAuth候选，本次未对真实目录调用。全部源表未见统一读取事务，源并发写一致性未测。
- 原portfolio CSV是逐行commit、dry-run非完整回放；C亦有三broker/alias、hash/fee/tax/真实写。不是原整批原子而C不原子；GB18030、pandas日期推断与C枚举日期/非法数处理仍需golden。股票列表导入是另一路径，不能混同。

## 7. 下一轮可执行任务与合成验收

不要求真实用户数据库、凭据或在线业务调用；先固定合成schema、mock transport/clock/provider，后另行授权隔离平台联调。每项交付应包含请求fixture、输出/错误golden、失败后状态不变量和明确未支持边界。

| 顺序 / 任务 | 最小验收（不得只验路由挂载） |
|---|---|
| T01 财务/行情事实正确性（F07–09、F14/15） | 历史买100/未来卖100/中间回填卖100在事务内拒绝且零写；USD利润/fee跨日FX按事件确认；signed institution不进入price DTO；倒序Tushare单位/prev_close；拆股分红整OHLC；单股/跨市场缓存/节假日/未收盘必须partial/unavailable而非完整观测 |
| T02 后台任务/事件（F01/12/13） | mock慢任务的202先于完成；单股重复409、批量明细；多状态tasks、SSE连接/补发/进度/终态/心跳；review/sentiment锁及状态schema；analyze-top→enqueue→执行→report落库→可打开；重启终态与真实task_type；分析scheduler和提醒worker分域 |
| T03 配置/认证/备份（F11/F19） | effective-config保存后实际使用新mock registry；逐字段applied/restart/failed而非reload回声；首设/修改/开关重启保持；logout旧会话撤销；disabled-web/enabled-invalid/enabled-valid/desktop-valid-invalid备份gate；草稿测试不污染已存配置、unknown channel不全发、timeout/attempts/能力结果真实 |
| T04 原输入和产物合同（F02–06） | 原始51条即使可去重也按原上限拒绝；指数/别名/非法/rejected；UTF16/GBK/UTF8 BOM/xlsx/CSV header/name/重复/容量；mock vision错误/raw；profile原字段；别名历史混合集批删；news未知语义和PNG/SVG明确版本决策；backtest date/phase结果与汇总同样本、缺bars补拉 |
| T05 导入（F18/20） | 原36表形状、消息及两组父子有数据→空文件库（foreign_keys=ON）；已存在目标/重复导入/身份冲突；每列imported/dropped/defaulted；不同kinds顺序及后续NOT NULL/FK/配置保存失败；naive微秒/时区/Date/NULL/JSON非有限数/enum边界；无真实库 |
| T06 通知与Bot（F16/17） | 五渠道HTTP200业务失败进入失败/重试；SMTP模拟/MIME；每sender长度/媒体/授权分支；Feishu binary/ACK/心跳/重连；同群两用户/同用户两群/私群隔离；Bot analyze新任务而非旧报告；DingTalk webhook与stream分别wiring、WeCom req_id/ACK/分块；Discord先确认入口 |
| T07 剩余覆盖债（非已确认修复清单） | 其余Agent19/选股11独立逐项prompt/tool/公式；其余provider9与sender逐渠道；所有36表值与CRUD闭包；Home/Chat/Portfolio等整页旅程、旧URL及认证redirect、CLI兼容、桌面迁移/备份/更新失败/退出；未支持操作须显式说明，不以新增功能抵扣 |

## 8. 实际源码阅读清单与未覆盖边界

本节汇总**reader/verifier报告中实际读取**的文件，不代表本次汇编重新读源。`全`在U只表示工具报告其输入/分析范围完整，仍是摘要；C表示Read全文件。报告未给精确分页时明记“范围未记录”，不补造。导航单列，不能当语义证据。

### 8.1 U固定SHA raw分析清单

| 域 | 实际文件 / 分页范围 |
|---|---|
| Core路由/schema | `api/v1/router.py`、`api/app.py`；`api/v1/endpoints/{analysis,history,agent,stocks,backtest,data,health,auth}.py`；`api/v1/schemas/{analysis,backtest,stocks,data_capability,run_flow}.py`。reader称实读，逐文件字符分页未记录；未因此声称全部schema序列化已核 |
| Core服务 | `src/services/{stock_service,agent_chat_session_service,stock_profile_service,data_capability_service,backtest_service,import_parser,image_stock_extractor}.py`，定向/函数分析，精确分页未记录；`history_service.py`仅字符0–100000/110356，末10356未覆盖；data_capability仅方法相对坐标，不当绝对行 |
| Business端点/schema | `api/v1/endpoints/{portfolio,alerts,decision_signals,intelligence,market_sentiment}.py`（工具报告分别676/265/573/170/206行范围）；`api/v1/router.py`五mount定向；`api/v1/schemas/{portfolio,decision_signals}.py`约束分析 |
| Business服务/repo | `src/services/{portfolio_service,portfolio_import_service,portfolio_risk_service,alert_service,decision_signal_service,decision_signal_outcome_service,intelligence_service,market_sentiment}.py`；`src/repositories/intelligence_repo.py`。重复定向replay/FX/write timeline/cache、dispatch、backfill、fetch/date/upsert；绝对行号多数未得，不能视为所有被调用repo/evaluator已读 |
| Config | `api/v1/endpoints/{auth,system_config,screening,usage}.py`全分析；screening/usage二次复核；`api/v1/schemas/{system_config,usage}.py`；`api/v1/router.py`,`api/app.py`,`api/middlewares/{auth,error_handler}.py`全分析 |
| Config大服务 | `src/services/system_config_service.py`字符0–200000，余116207未读；`screening_service.py`0–100000，余83602未读；`screening_funnel_service.py`、`screening/pipeline.py`、`runtime_scheduler.py`全符号分析；`src/auth.py`仅功能凭据持久化/状态/会话，不分析算法安全性 |
| UI/入口 | `apps/dsa-web/src/App.tsx` imports/routes；`pages/{HomePage,ChatPage,PortfolioPage,DecisionSignalsPage,StockScreeningPage,DataCenterPage,BacktestPage,AlertsPage,TokenUsagePage,SettingsPage,LoginPage,NotFoundPage}.tsx`的报告所列handlers/旅程；精确每页分页未记录，**StockScreeningPage尾约19899字符未覆盖**；原hooks/store/AlertRuleForm/量化子组件未读全。`main.py` parse/main/full-flow、`src/scheduler.py`；`apps/dsa-desktop/{preload.js,main.js}`生命周期定向，未提供全文分页 |
| Bot | `bot/commands/__init__.py`及`{help,status,analyze,market,batch,ask,chat,research,strategies,history,watchlist}.py`；`bot/dispatcher.py`；`bot/platforms/{__init__,dingtalk_stream,feishu_stream,wecom_aibot,discord}.py`。**DingTalk webhook完整实现/wiring未读；Discord实际入口未确认** |
| Catalog YAML | `strategies/`20个A01–A20 `.yaml`；`src/services/screening/strategies/`12个S01–S12 `.yaml`，逐文件分析（名称已在第5节全列），不是只ls-tree |
| Catalog共通 | `strategies/README.md`、`src/agent/strategies/router.py`、`src/agent/skills/{router,defaults,base,skill_agent}.py`、`src/agent/tool_surface.py`、`src/services/screening/{pipeline,dsa}.py`、`api/v1/endpoints/screening.py` |
| Provider/Sender | 第5节16个`data_provider/*_fetcher.py`与15个`src/notification_sender/*_sender.py`均逐文件分析；AkShare首0–100000后offset100000补2324字符尾（手工测试入口），其余精确分页未记录；长文件行号未可靠取得 |
| Storage | `src/storage.py`共233413字符，offset0/100000/200000；`tests/test_storage.py`共106093，offset0/100000；另`portfolio_import_service.py`和`import_parser.py`导入定向；GitHub blob plain尝试未取得可靠行号，不当独立源码坐标 |
| Verifier追加 | 仅其报告列出的核心提交/股票/回测、portfolio/alert/sentiment、config/筛选、7源/共享通知/Email、A01/共享Agent/S11、Feishu/session/analyze、storage导入符号；仍采用固定raw分析。独立核Axum GET自动HEAD文档（0.8.9），未外推其他路由能力 |

错误路径记录：`src/screening/service.py`、`src/services/runtime_scheduler_service.py` raw为404，改为上表正确路径；这些不是原源码事实，也不表示上游整体不可访问。

### 8.2 C通过Read的文件与精确范围

以下相对R；相同文件跨域范围取已报告并集，但不将未记录范围补成全读。

| 域 | 文件与实际范围 |
|---|---|
| 主线程/意图/CI | `.git`指针、`.gitignore`、`.github/workflows/ci.yml`；`Cargo.toml`主线程节选/其他域全；`README.md:1–92`、`docs/RUST_MIGRATION_RESEARCH.md:1–140`、`docs/FRONTEND_BACKEND_CONTRACT.md:1–110`；`docs/PHASE_0_BASELINE.md`全（范围/意图，不当实现等价） |
| Core reader | `justfile`,`docker-compose.yml`,`deploy/nginx.conf`,`App.tsx`,`server/src/{main,lib}.rs`,`server/tests/route_inventory.rs`；`crates/dsa-service-api/src/lib.rs`及`{analysis,agent,market,backtest,llm}-api/src/lib.rs`、`analysis-api/src/portfolio_jobs.rs`、`jobs/src/lib.rs`；`plugins/analysis-core/src/{service,history,pipeline}.rs`、`plugins/backtest-core/src/service.rs`。该reader未列逐文件分页，不把这份清单当未给区段全覆盖证明；`report.rs/action.rs/diagnostics.rs/render_share_*`完整内容未读 |
| Business API | `crates/dsa-service-portfolio-api/src/lib.rs:1–1684`；alert-api1–612；decision-signals-api1–464；intelligence-api1–1810；analysis-api1–150,400–899,1100–1669（其他域另有补读） |
| Business core | `plugins/{portfolio-core,alert-core,decision-signals}/src/lib.rs`全（模块导航）；portfolio-core/service1–1455,1500–1604（1456–1499未读）；ledger1–360；import1–240,270–449,720–989,1240–1489；alert-core/service1–260,280–779（261–279/后半辅助未全）；server/alert_worker1–220；decision-signals/service1–709、outcomes1–260,330–679（261–329未读）、reassess1–250、models220–339；analysis-core/sentiment1–280,460–729（281–459及后段未全） |
| Config完整 | `crates/dsa-service-{api,system-api,screening-api,usage-api,config,llm-api}/src/lib.rs`全；`plugins/{screening-core,usage-core,llm-openai}/src/lib.rs`全；`server/src/{main,llm}.rs`全；`server/Cargo.toml`全导航 |
| Config节选 | `server/src/lib.rs:1–260,350–1049`；analysis-api1–190,500–1249；portfolio_jobs1–524；jobs1–290；server/alert_worker1–180,220–419（结合business为1–419范围但不冒称更多尾部） |
| UI | `src/{routes.ts,router.ts}`；`App.tsx`；`src/workspace.tsx:510–1011`；`src/pages/agent-page.tsx:584–637,724–928,1438–1463`；holdings-page1107–1362,1368–1803,1809–2055；signals-page600–772,1121–1319；screener-page438–468,1123–1217,1336–1407；`src/data-page.tsx:379–486`；backtest-page972–1106；alerts-page125–128,534–674；usage-page41,173–187；`src/pages/settings-page.tsx:869–1315,1373–1432`；login-page231–317。仅这些报告所列区段，不声称组件全文 |
| Desktop/Bot | `src/embedded-server.ts:78–155`、`ext/dsa-native/src/embedded.rs:55–117,143–169`、`src/updater.ts:17–78`；`server/src/bot.rs:20–149`；`plugins/bot-core/src/{session,dispatcher}.rs:1–145/1–167`、connection12–65、ws33–63；bot-dingtalk178–218,286–291,322–332；bot-feishu-stream284–289,324–349,430–494；bot-wecom-aibot147–201,232–245,268–370；bot-discord181–191,249–354（各均src/lib.rs）；全文件分页未记录处不补造 |
| Catalog | `plugins/agent-core/src/lib.rs`、screening-core/lib及strategy.rs全报告；screening-api1–600（其他域全）；market-core/lib1–400,600–949（401–599未读）；notify-core/lib及channels全报告、service1–330；A20/S12全部YAML；M16全部adapter src/lib.rs；N15全部wrapper（多数1–65，Email/Telegram/AIBot全）。独立补读strategy198–245、Agent44–63/765–924；七源精确复核范围见第2节 |
| Storage/import | `crates/dsa-service-storage/src/lib.rs`全（DDL、14 migrations、连接/备份/测试）；`plugins/import-core/src/lib.rs`全分页至3589；usage-core1–300（config域全）；portfolio-core/lib全导航；portfolio-core/import1–1259,1320–1791；storage reader未读1260–1319，但business reader的1240–1489覆盖了该区段，合并清单不将其再列为全审计未读尾债 |

### 8.3 仅导航/非行为证据与最终未核项

- `docs/baseline/api-routes.json`：主/core开头节选，business1–100，config全，仅导航/计数；`docs/baseline/tables.json`仅36表名交叉导航。
- `/tmp/dsa-original-parity.dW0QbS/upstream-files.txt`各域读过1–180、1–250/780–1109/1350–1499、1–560/920–1419、1–588/730–959/1000–1499等区段；是ls-tree路径导航，不是行为审读。
- 本次汇编使用各域审读结果与独立复核结果；源码阅读范围及证据限制分别列于第8.1、8.2节。
- 初审摘要未完成的语义区段：HistoryService末10356、SystemConfigService末116207、ScreeningService末83602、StockScreeningPage末约19899字符。后续本地导出/AST覆盖文件，不等于这些区段已完成语义通读；工具摘要无法替代逐字校准。路由及ORM声明绝对坐标已在第6/10节补齐，其他服务内部行号/语义仍需继续核验。
- 未核完整原repositories/window resolver/evaluator、策略公式/风险否决/记忆/权重学习、全部持仓cache writer/active account、通知pipeline/HTTP安全策略、C share/report builder与watchlist helper、全桌面NSH生命周期。Fraction/f64差异不是已发生金额错误证据；原monetary ORM本就Float，不应写原有Decimal能力。
- route inventory的WEB_ONLY豁免、现有测试源码、同名schema/插件/表、单测断言数量均不能替代运行/合同/迁移/用户旅程验收。

## 9. 主线程补充复验与交付边界

本文件完成的是**冻结版本下、带证据边界与复核区分的剩余差距报告**，不是业务修复、完整等价签收或发布成功报告。以下是六域审读后新增的实际检查，不把新增机械覆盖冒充全部服务语义复核。

### 9.1 本地原始文本、声明与资源核验

- 成功补取冻结对象：`git --git-dir=/tmp/dsa-original-parity.dW0QbS/upstream.git fetch --depth=1 --filter=blob:limit=5m origin 8f94b807d926e3dad33c87e2d8608a53c8243ac1`。
- 在另一个新空目录 `/tmp/dsa-original-source.QEubhW` 安全提取762个普通源文件。提取工具在不同目录 `/tmp/dsa-parity-tools.5p7IaE/verify_sources.py`，以`python3 -I`执行；只提取指定source roots的`.py/.ts/.tsx/.yaml/.yml/.js/.json`普通文件，拒绝路径穿越和symlink，未提取真实数据库、环境或凭据文件。没有执行上游模块。
- source roots：`api/`、`src/`、`strategies/`、`data_provider/`、`bot/`、`apps/dsa-web/src/`、`apps/dsa-desktop/{main,preload}.js`、`main.py`。391个Python文件由`ast.parse`机械读取；完整机械文件清单在该临时目录`AST_READ_PYTHON_PATHS.json`，不是391文件的逐功能验收清单。
- 从实际router mount、endpoint decorators、应用层GET/HEAD和互斥root解析出148个唯一METHOD+PATH，与提交baseline集合一致，无双方独有项；36个ORM声明得到精确原文坐标，第6/10节已使用。`ORIGINAL_ROUTES_WITH_LINES.json`、`ORIGINAL_TABLES_WITH_LINES.json`、`ORIGINAL_SYMBOLS_WITH_LINES.json`是临时定位结果，不提交原版源码。
- 全部32份策略资源实际读字节比较：20份Agent YAML均不同；12份Screening YAML全部字节相同。资源相同不证明共享执行链相同；资源不同也不单独证明所有模型输出均不同。临时比较结果为`/tmp/dsa-parity-tools.5p7IaE/strategy-resource-comparison.json`。
- 主线程直接Read原版：`api/v1/endpoints/usage.py:1–101`、`bot/platforms/__init__.py:1–109`全文；`src/storage.py:273–332,830–863,1351–1390`；`api/v1/endpoints/analysis.py:802–868`；`strategies/bull_trend.yaml:1–50`。直接复核C：`plugins/import-core/src/lib.rs:1–330,615–639,1760–1849,1896–1924,2095–2144,2160–2244,2370–2439`、storage DDL346–410/连接650–674、Agent44–107/765–824、analysis-api1520–1543、当前bull_trend YAML、`xtask/src/{main,baseline}.rs`相关入口。源码树内的Discord符号检索只找到类定义、DingTalk注册表与消费点，仍不是运行时可达性证明。
- `cargo run --manifest-path xtask/Cargo.toml -- check-baseline /tmp/dsa-original-source.QEubhW`实际exit0，输出`baseline matches upstream checkout`。它证明冻结清单可再生成，不证明业务语义等价。

### 9.2 两个导入P0已用合成数据库实际复现

临时Rust harness：`/tmp/dsa-parity-tools.5p7IaE/import-repro`；命令为`CARGO_BUILD_JOBS=2 cargo run --offline --manifest-path /tmp/dsa-parity-tools.5p7IaE/import-repro/Cargo.toml`，实际exit0。只编译/调用当前`import_core::apply`与`Database::open(...).migrate()`，source/target均由tempfile新建，`foreign_keys=1`，没有读取真实旧目录、用户数据库、env或OAuth，没有执行原版代码或对外请求。

| 用例 | 人工合成source形状 | 实际结果（bug复现通过，不是导入通过） |
|---|---|---|
| ST-P0-01 | 空`stock_daily`供识别；1条原版形状`conversation_messages`，普通session_id，没有`conversation_sessions` | `IdentityConflict(UnresolvedReference)`指向`conversation_sessions`；target用户数据保持0行 |
| ST-P0-02 | 另一个新库；空`stock_daily`，1条`intelligence_sources`及1条引用其id的`intelligence_items` | SQLite `FOREIGN KEY constraint failed`，扩展码787；target父子均0行，database事务回滚 |

最小输入（两个case使用不同新库；下面URL/消息均为合成值）：

```sql
CREATE TABLE stock_daily(id INTEGER PRIMARY KEY, code TEXT NOT NULL, date TEXT NOT NULL, close REAL);
-- case 1
CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, created_at TEXT);
INSERT INTO conversation_messages VALUES(1,'synthetic-session','user','synthetic-message','2026-12-27 12:00:00');
-- case 2：在另一个新库中创建stock_daily后执行
CREATE TABLE intelligence_sources(id INTEGER PRIMARY KEY, name TEXT NOT NULL, url TEXT NOT NULL);
INSERT INTO intelligence_sources VALUES(1,'synthetic-source','https://example.invalid/synthetic');
CREATE TABLE intelligence_items(id INTEGER PRIMARY KEY, source_id INTEGER, title TEXT NOT NULL, url TEXT NOT NULL);
INSERT INTO intelligence_items VALUES(1,1,'synthetic-item','https://example.invalid/item');
```

两例均在空的、已迁移的文件target上调用`apply(&db, &legacy_dir, Some(&["database".into()]), true)`。这是两个最小形状的实际反例，**不是原版36表整库端到端验收**；skill_opinion父子顺序仍只有静态证据。其余P0不因这两个反例自动升级为实测。

### 9.3 已执行检查与发布门禁

- `CARGO_BUILD_JOBS=2 cargo test`：exit0；232组结果累计690 passed、0 failed、0 ignored（含零用例doc-test组）。
- `cargo test --manifest-path xtask/Cargo.toml`：2 passed，0 failed。
- `CARGO_BUILD_JOBS=2 cargo test --manifest-path server/Cargo.toml --test route_inventory --test catalog_inventory`：route1、catalog6 passed；`cargo test --manifest-path crates/dsa-service-storage/Cargo.toml --test table_inventory`：2 passed。存在现有unused/dead-code warnings，未改业务代码消除。上述定向用例可能也在workspace执行中，不将它们相加冒充不同测试数。
- `nsh check`：exit0，无类型错误；有17条构建warnings及组件库缺API record的提示。`CARGO_BUILD_JOBS=2 nsh test`：exit0，489 passed、0 failed；包含layout-only输出和signal调试warnings，**没有据此声称真实渲染/浏览器E2E已验收**。
- 文档集合脚本实际核对第4节148行且148唯一，与直接解析U的集合完全一致（缺项/多项均空）；A20/S12/M16/N15、36 ORM、12页面均符合逐行数量；已将36个ORM原文行范围和148个路由声明坐标写入文档。仅目录/路由/表存在性及既有测试通过，**不抵扣本文的行为差距**。
- 最终`git diff --cached --check`无错误，暂存范围核为仅本文件；不提交临时工具、原版源码、合成数据库或构建产生的锁文件变动。UI构建自动更新的`ext/dsa-native/Cargo.lock`已先检查diff再恢复为原值。PR/CI/merge结果以实际交付记录为准，本报告不预先宣称已发布或已合并。
- 已读`.github/workflows/ci.yml`：PR到main触发Rust tests（workspace/server/xtask）与UI checks/tests（nsh check/test）。文档变更不豁免CI，不使用管理员绕过或跳过必需门禁。
- 不能宣称“全部P0已实测”“148接口语义全部通过”“原版完整源码已逐功能直接通读”“所有表CRUD等价”或“运行等价”。下一轮先以第7节合成fixture关闭确认差距，再补未覆盖源码与用户操作验收。

## 10. 本地原文路由声明坐标（148个唯一METHOD+PATH）

以下定位由U固定提交的实际原始文本经AST机械生成；`符号行`为函数声明，`装饰器行`为注册位置。它只为第4节提供可复现的原版文件/符号/行证据，不再次计算语义通过率，也不把新声明表计入148条语义矩阵。所有文件均相对原版仓库根。

| METHOD＋完整PATH | U文件 | 符号：声明行（装饰器行） |
|---|---|---|
| POST `/api/v1/agent/chat` | `api/v1/endpoints/agent.py` | `agent_chat`:279（278） |
| POST `/api/v1/agent/chat/send` | `api/v1/endpoints/agent.py` | `send_chat_to_notification`:395（394） |
| GET `/api/v1/agent/chat/sessions` | `api/v1/endpoints/agent.py` | `list_chat_sessions`:335（334） |
| DELETE `/api/v1/agent/chat/sessions/{session_id}` | `api/v1/endpoints/agent.py` | `delete_chat_session`:378（377） |
| GET `/api/v1/agent/chat/sessions/{session_id}` | `api/v1/endpoints/agent.py` | `get_chat_session_messages`:355（354） |
| POST `/api/v1/agent/chat/stream` | `api/v1/endpoints/agent.py` | `agent_chat_stream`:552（551） |
| GET `/api/v1/agent/models` | `api/v1/endpoints/agent.py` | `get_agent_models`:194（193） |
| POST `/api/v1/agent/research` | `api/v1/endpoints/agent.py` | `agent_research`:490（489） |
| GET `/api/v1/agent/skills` | `api/v1/endpoints/agent.py` | `get_skills`:259（258） |
| GET `/api/v1/agent/status` | `api/v1/endpoints/agent.py` | `get_agent_status`:209（208） |
| GET `/api/v1/agent/strategies` | `api/v1/endpoints/agent.py` | `get_strategies`:267（266） |
| GET `/api/v1/alerts/notifications` | `api/v1/endpoints/alerts.py` | `list_notifications`:246（240） |
| GET `/api/v1/alerts/rules` | `api/v1/endpoints/alerts.py` | `list_rules`:82（76） |
| POST `/api/v1/alerts/rules` | `api/v1/endpoints/alerts.py` | `create_rule`:64（58） |
| DELETE `/api/v1/alerts/rules/{rule_id}` | `api/v1/endpoints/alerts.py` | `delete_rule`:152（146） |
| GET `/api/v1/alerts/rules/{rule_id}` | `api/v1/endpoints/alerts.py` | `get_rule`:115（109） |
| PATCH `/api/v1/alerts/rules/{rule_id}` | `api/v1/endpoints/alerts.py` | `update_rule`:131（125） |
| POST `/api/v1/alerts/rules/{rule_id}/disable` | `api/v1/endpoints/alerts.py` | `disable_rule`:186（180） |
| POST `/api/v1/alerts/rules/{rule_id}/enable` | `api/v1/endpoints/alerts.py` | `enable_rule`:170（164） |
| POST `/api/v1/alerts/rules/{rule_id}/test` | `api/v1/endpoints/alerts.py` | `test_rule`:202（196） |
| GET `/api/v1/alerts/triggers` | `api/v1/endpoints/alerts.py` | `list_triggers`:218（212） |
| POST `/api/v1/analysis/analyze` | `api/v1/endpoints/analysis.py` | `trigger_analysis`:347（331） |
| POST `/api/v1/analysis/market-review` | `api/v1/endpoints/analysis.py` | `trigger_market_review`:669（657） |
| GET `/api/v1/analysis/status/{task_id}` | `api/v1/endpoints/analysis.py` | `get_analysis_status`:1194（1184） |
| GET `/api/v1/analysis/tasks` | `api/v1/endpoints/analysis.py` | `get_task_list`:735（726） |
| GET `/api/v1/analysis/tasks/stream` | `api/v1/endpoints/analysis.py` | `task_stream`:810（802） |
| GET `/api/v1/analysis/tasks/{task_id}/flow` | `api/v1/endpoints/analysis.py` | `get_task_run_flow`:922（911） |
| GET `/` | `api/app.py` | `root`:449（448） |
| GET `/api/health` | `api/app.py` | `health_check`:467（460） |
| GET `/assets/{asset_path:path}` | `api/app.py` | `serve_asset`:541（536） |
| HEAD `/assets/{asset_path:path}` | `api/app.py` | `serve_asset`:541（536） |
| GET `/health` | `api/app.py` | `health_check`:467（453） |
| GET `/stocks.index.json` | `api/app.py` | `serve_stock_index`:504（499） |
| HEAD `/stocks.index.json` | `api/app.py` | `serve_stock_index`:504（499） |
| GET `/{full_path:path}` | `api/app.py` | `serve_spa`:560（559） |
| POST `/api/v1/auth/change-password` | `api/v1/endpoints/auth.py` | `auth_change_password`:437（432） |
| POST `/api/v1/auth/login` | `api/v1/endpoints/auth.py` | `auth_login`:368（363） |
| POST `/api/v1/auth/logout` | `api/v1/endpoints/auth.py` | `auth_logout`:474（469） |
| POST `/api/v1/auth/settings` | `api/v1/endpoints/auth.py` | `auth_update_settings`:209（196） |
| GET `/api/v1/auth/status` | `api/v1/endpoints/auth.py` | `auth_status`:191（186） |
| GET `/api/v1/backtest/performance` | `api/v1/endpoints/backtest.py` | `get_overall_performance`:154（143） |
| GET `/api/v1/backtest/performance/{code}` | `api/v1/endpoints/backtest.py` | `get_stock_performance`:204（193） |
| GET `/api/v1/backtest/results` | `api/v1/endpoints/backtest.py` | `get_backtest_results`:99（88） |
| POST `/api/v1/backtest/run` | `api/v1/endpoints/backtest.py` | `run_backtest`:56（45） |
| GET `/api/v1/data/capabilities` | `api/v1/endpoints/data.py` | `get_data_capabilities`:64（57） |
| GET `/api/v1/data/overview` | `api/v1/endpoints/data.py` | `get_data_overview`:46（39） |
| GET `/api/v1/decision-signals` | `api/v1/endpoints/decision_signals.py` | `list_signals`:153（134） |
| POST `/api/v1/decision-signals` | `api/v1/endpoints/decision_signals.py` | `create_signal`:121（102） |
| GET `/api/v1/decision-signals/latest/{stock_code}` | `api/v1/endpoints/decision_signals.py` | `get_latest_active`:409（396） |
| GET `/api/v1/decision-signals/outcomes` | `api/v1/endpoints/decision_signals.py` | `list_outcomes`:266（253） |
| POST `/api/v1/decision-signals/outcomes/run` | `api/v1/endpoints/decision_signals.py` | `run_outcomes`:229（211） |
| GET `/api/v1/decision-signals/outcomes/stats` | `api/v1/endpoints/decision_signals.py` | `get_outcome_stats`:307（294） |
| POST `/api/v1/decision-signals/reassess` | `api/v1/endpoints/decision_signals.py` | `reassess_signal`:374（357） |
| GET `/api/v1/decision-signals/stocks/{stock_code}/review` | `api/v1/endpoints/decision_signals.py` | `get_stock_review`:344（327） |
| GET `/api/v1/decision-signals/{signal_id}` | `api/v1/endpoints/decision_signals.py` | `get_signal`:444（431） |
| GET `/api/v1/decision-signals/{signal_id}/feedback` | `api/v1/endpoints/decision_signals.py` | `get_feedback`:492（479） |
| PUT `/api/v1/decision-signals/{signal_id}/feedback` | `api/v1/endpoints/decision_signals.py` | `put_feedback`:516（502） |
| GET `/api/v1/decision-signals/{signal_id}/outcomes` | `api/v1/endpoints/decision_signals.py` | `list_signal_outcomes`:469（456） |
| PATCH `/api/v1/decision-signals/{signal_id}/status` | `api/v1/endpoints/decision_signals.py` | `update_status`:554（536） |
| GET `/api/v1/health` | `api/v1/endpoints/health.py` | `health_check`:22（21） |
| DELETE `/api/v1/history` | `api/v1/endpoints/history.py` | `delete_history_records`:385（374） |
| GET `/api/v1/history` | `api/v1/endpoints/history.py` | `get_history_list`:237（227） |
| DELETE `/api/v1/history/by-code/{stock_code}` | `api/v1/endpoints/history.py` | `delete_history_by_code`:333（321） |
| GET `/api/v1/history/daily` | `api/v1/endpoints/history.py` | `get_daily_history`:541（525） |
| GET `/api/v1/history/stocks` | `api/v1/endpoints/history.py` | `get_stock_bar`:429（419） |
| GET `/api/v1/history/{record_id}` | `api/v1/endpoints/history.py` | `get_history_detail`:591（580） |
| GET `/api/v1/history/{record_id}/diagnostics` | `api/v1/endpoints/history.py` | `get_history_diagnostics`:779（768） |
| GET `/api/v1/history/{record_id}/flow` | `api/v1/endpoints/history.py` | `get_history_run_flow`:822（811） |
| GET `/api/v1/history/{record_id}/markdown` | `api/v1/endpoints/history.py` | `get_history_markdown`:1023（1012） |
| GET `/api/v1/history/{record_id}/news` | `api/v1/endpoints/history.py` | `get_history_news`:864（854） |
| GET `/api/v1/history/{record_id}/share-image` | `api/v1/endpoints/history.py` | `get_history_share_image`:978（966） |
| GET `/api/v1/history/{record_id}/share-image-html` | `api/v1/endpoints/history.py` | `get_history_share_image_html`:924（912） |
| GET `/api/v1/intelligence/items` | `api/v1/endpoints/intelligence.py` | `list_items`:155（154） |
| GET `/api/v1/intelligence/sources` | `api/v1/endpoints/intelligence.py` | `list_sources`:59（58） |
| POST `/api/v1/intelligence/sources` | `api/v1/endpoints/intelligence.py` | `create_source`:49（48） |
| POST `/api/v1/intelligence/sources/defaults` | `api/v1/endpoints/intelligence.py` | `create_default_sources`:110（109） |
| POST `/api/v1/intelligence/sources/fetch-enabled` | `api/v1/endpoints/intelligence.py` | `fetch_enabled_sources`:147（146） |
| GET `/api/v1/intelligence/sources/templates` | `api/v1/endpoints/intelligence.py` | `list_source_templates`:77（76） |
| POST `/api/v1/intelligence/sources/templates/{template_id}` | `api/v1/endpoints/intelligence.py` | `create_source_from_template`:91（90） |
| POST `/api/v1/intelligence/sources/test` | `api/v1/endpoints/intelligence.py` | `test_source_payload`:124（123） |
| POST `/api/v1/intelligence/sources/{source_id}/fetch` | `api/v1/endpoints/intelligence.py` | `fetch_source`:134（133） |
| POST `/api/v1/market-sentiment/narratives` | `api/v1/endpoints/market_sentiment.py` | `trigger_narrative`:113（106） |
| GET `/api/v1/market-sentiment/snapshots` | `api/v1/endpoints/market_sentiment.py` | `get_snapshots`:151（150） |
| POST `/api/v1/market-sentiment/snapshots` | `api/v1/endpoints/market_sentiment.py` | `trigger_snapshot`:53（49） |
| GET `/api/v1/market-sentiment/snapshots/{trade_date}` | `api/v1/endpoints/market_sentiment.py` | `get_snapshot`:162（158） |
| GET `/api/v1/market-sentiment/tasks/{task_id}` | `api/v1/endpoints/market_sentiment.py` | `get_snapshot_task`:94（93） |
| GET `/api/v1/market-sentiment/trend` | `api/v1/endpoints/market_sentiment.py` | `get_trend`:173（172） |
| GET `/api/v1/portfolio/accounts` | `api/v1/endpoints/portfolio.py` | `list_accounts`:105（99） |
| POST `/api/v1/portfolio/accounts` | `api/v1/endpoints/portfolio.py` | `create_account`:82（76） |
| DELETE `/api/v1/portfolio/accounts/{account_id}` | `api/v1/endpoints/portfolio.py` | `delete_account`:150（145） |
| PUT `/api/v1/portfolio/accounts/{account_id}` | `api/v1/endpoints/portfolio.py` | `update_account`:122（116） |
| GET `/api/v1/portfolio/cash-ledger` | `api/v1/endpoints/portfolio.py` | `list_cash_ledger`:285（279） |
| POST `/api/v1/portfolio/cash-ledger` | `api/v1/endpoints/portfolio.py` | `create_cash_ledger`:259（253） |
| DELETE `/api/v1/portfolio/cash-ledger/{entry_id}` | `api/v1/endpoints/portfolio.py` | `delete_cash_ledger`:316（310） |
| GET `/api/v1/portfolio/corporate-actions` | `api/v1/endpoints/portfolio.py` | `list_corporate_actions`:366（360） |
| POST `/api/v1/portfolio/corporate-actions` | `api/v1/endpoints/portfolio.py` | `create_corporate_action`:337（331） |
| DELETE `/api/v1/portfolio/corporate-actions/{action_id}` | `api/v1/endpoints/portfolio.py` | `delete_corporate_action`:399（393） |
| POST `/api/v1/portfolio/fx/refresh` | `api/v1/endpoints/portfolio.py` | `refresh_fx_rates`:635（629） |
| GET `/api/v1/portfolio/imports/csv/brokers` | `api/v1/endpoints/portfolio.py` | `list_csv_brokers`:592（586） |
| POST `/api/v1/portfolio/imports/csv/commit` | `api/v1/endpoints/portfolio.py` | `commit_csv_import`:606（600） |
| POST `/api/v1/portfolio/imports/csv/parse` | `api/v1/endpoints/portfolio.py` | `parse_csv_import`:564（558） |
| POST `/api/v1/portfolio/positions/{symbol}/analysis` | `api/v1/endpoints/portfolio.py` | `analyze_position`:451（444） |
| GET `/api/v1/portfolio/risk` | `api/v1/endpoints/portfolio.py` | `get_risk_report`:655（649） |
| GET `/api/v1/portfolio/snapshot` | `api/v1/endpoints/portfolio.py` | `get_snapshot`:420（414） |
| GET `/api/v1/portfolio/trades` | `api/v1/endpoints/portfolio.py` | `list_trades`:205（199） |
| POST `/api/v1/portfolio/trades` | `api/v1/endpoints/portfolio.py` | `create_trade`:169（163） |
| DELETE `/api/v1/portfolio/trades/{trade_id}` | `api/v1/endpoints/portfolio.py` | `delete_trade`:238（232） |
| GET `/api/v1/screening/history` | `api/v1/endpoints/screening.py` | `screening_history`:322（321） |
| GET `/api/v1/screening/history/{run_id}` | `api/v1/endpoints/screening.py` | `screening_history_detail`:337（336） |
| GET `/api/v1/screening/hotspots` | `api/v1/endpoints/screening.py` | `screening_hotspots`:156（155） |
| GET `/api/v1/screening/hotspots/{topic:path}` | `api/v1/endpoints/screening.py` | `screening_hotspot_detail`:178（177） |
| POST `/api/v1/screening/runs/{run_id}/analyze-top` | `api/v1/endpoints/screening.py` | `analyze_screening_run_top`:393（392） |
| POST `/api/v1/screening/runs/{run_id}/promote-watchlist` | `api/v1/endpoints/screening.py` | `promote_screening_run_to_watchlist`:364（363） |
| POST `/api/v1/screening/screen` | `api/v1/endpoints/screening.py` | `screening_screen`:307（306） |
| POST `/api/v1/screening/screen/check` | `api/v1/endpoints/screening.py` | `screening_check`:200（199） |
| POST `/api/v1/screening/screen/tasks` | `api/v1/endpoints/screening.py` | `screening_start_screen_task`:227（226） |
| GET `/api/v1/screening/screen/tasks/{task_id}` | `api/v1/endpoints/screening.py` | `screening_screen_task_status`:289（288） |
| GET `/api/v1/screening/source-history` | `api/v1/endpoints/screening.py` | `screening_source_history`:346（345） |
| GET `/api/v1/screening/status` | `api/v1/endpoints/screening.py` | `screening_status`:143（142） |
| GET `/api/v1/screening/strategies` | `api/v1/endpoints/screening.py` | `screening_strategies`:148（147） |
| POST `/api/v1/stocks/extract-from-image` | `api/v1/endpoints/stocks.py` | `extract_from_image`:87（76） |
| POST `/api/v1/stocks/parse-import` | `api/v1/endpoints/stocks.py` | `parse_import`:164（153） |
| GET `/api/v1/stocks/watchlist` | `api/v1/endpoints/stocks.py` | `get_watchlist`:282（271） |
| POST `/api/v1/stocks/watchlist/add` | `api/v1/endpoints/stocks.py` | `add_to_watchlist`:310（298） |
| POST `/api/v1/stocks/watchlist/remove` | `api/v1/endpoints/stocks.py` | `remove_from_watchlist`:348（336） |
| GET `/api/v1/stocks/{stock_code}/history` | `api/v1/endpoints/stocks.py` | `get_stock_history`:490（479） |
| GET `/api/v1/stocks/{stock_code}/profile` | `api/v1/endpoints/stocks.py` | `get_stock_profile`:386（376） |
| GET `/api/v1/stocks/{stock_code}/quote` | `api/v1/endpoints/stocks.py` | `get_stock_quote`:421（410） |
| GET `/api/v1/system/config` | `api/v1/endpoints/system_config.py` | `get_system_config`:165（150） |
| PUT `/api/v1/system/config` | `api/v1/endpoints/system_config.py` | `update_system_config`:396（384） |
| GET `/api/v1/system/config/agent-backends/status` | `api/v1/endpoints/system_config.py` | `get_agent_backend_status`:346（340） |
| POST `/api/v1/system/config/agent-backends/status/preview` | `api/v1/endpoints/system_config.py` | `preview_agent_backend_status`:365（359） |
| GET `/api/v1/system/config/export` | `api/v1/endpoints/system_config.py` | `export_system_config`:450（438） |
| POST `/api/v1/system/config/generation-backends/smoke-test` | `api/v1/endpoints/system_config.py` | `test_generation_backend`:298（286） |
| GET `/api/v1/system/config/generation-backends/status` | `api/v1/endpoints/system_config.py` | `get_generation_backend_status`:226（213） |
| POST `/api/v1/system/config/generation-backends/status/preview` | `api/v1/endpoints/system_config.py` | `preview_generation_backend_status`:255（244） |
| POST `/api/v1/system/config/import` | `api/v1/endpoints/system_config.py` | `import_system_config`:501（475） |
| POST `/api/v1/system/config/llm/discover-models` | `api/v1/endpoints/system_config.py` | `discover_llm_channel_models`:691（681） |
| POST `/api/v1/system/config/llm/test-channel` | `api/v1/endpoints/system_config.py` | `test_llm_channel`:596（586） |
| POST `/api/v1/system/config/notification/test-channel` | `api/v1/endpoints/system_config.py` | `test_notification_channel`:647（637） |
| GET `/api/v1/system/config/schema` | `api/v1/endpoints/system_config.py` | `get_system_config_schema`:739（729） |
| GET `/api/v1/system/config/setup/status` | `api/v1/endpoints/system_config.py` | `get_setup_status`:195（184） |
| POST `/api/v1/system/config/validate` | `api/v1/endpoints/system_config.py` | `validate_system_config`:567（557） |
| GET `/api/v1/system/doctor` | `api/v1/endpoints/system_config.py` | `get_system_doctor_report`:766（757） |
| POST `/api/v1/system/scheduler/run-now` | `api/v1/endpoints/system_config.py` | `run_scheduler_now`:72（67） |
| GET `/api/v1/system/scheduler/status` | `api/v1/endpoints/system_config.py` | `get_scheduler_status`:60（55） |
| GET `/api/v1/usage/dashboard` | `api/v1/endpoints/usage.py` | `get_usage_dashboard`:89（83） |
| GET `/api/v1/usage/summary` | `api/v1/endpoints/usage.py` | `get_usage_summary`:73（67） |
