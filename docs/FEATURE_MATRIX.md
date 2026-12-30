# 原版功能 → 插件 → API → 页面 → 验收矩阵

图例：`[x]` 已实现并有自动化证据；`[~]` 已有骨架/契约但未覆盖全部原版能力；
`[ ]` 尚未实现；`[gap]` 明确记录的可接受缺口。

| 原版功能域 | 目标插件 | API 前缀 | 页面 | 当前状态 | 验收入口 |
| --- | --- | --- | --- | --- | --- |
| 插件宿主 / 生命周期 / 依赖拓扑 | `dsa-plugin-host` | `/api/plugins` | 插件中心（宿主页） | `[x]` 注册、拓扑、循环、禁用、失败隔离、逆序停止 | `cargo test -p dsa-plugin-host` |
| 配置 schema / 脱敏 | `dsa-service-config` | `/api/v1/system/config*` | 系统设置 | `[~]` schema 校验、环境覆盖、脱敏已完成；配置 CRUD 待接 | `cargo test -p dsa-service-config` |
| SQLite 迁移 / 备份 / 完整性 | `dsa-service-storage` + `server` | `/api/v1/data/overview` | 数据中心 | `[x]` migration ledger（版本 1-12，唯一且幂等）、WAL、busy timeout、在线备份/恢复；启动时先 `integrity_check`，有待执行迁移则在线备份到 `DSA_DATABASE_BACKUP_DIR`（默认 `db_dir/backups/pre-migrate-<ts>.sqlite`），迁移失败自动恢复备份并阻止启动；`dsa-server --backup-db <dest>` / `--restore-db <src>` 支持手工备份恢复；36/36 上游表由 `table_inventory` 硬门禁验证（含 `screening_saved_views`、`agent_custom_strategies`） | `cargo test -p dsa-service-storage -p dsa-server`、`cargo test -p dsa-service-storage --test table_inventory` |
| 日志目录 / 脱敏 | `server` (`logging`) | — | — | `[x]` `LOG_DIR` 设置时 stdout + 按天滚动文件（自动建目录，不可写回退 stdout）；启动环境摘要对 token/secret/key/password/credential 值脱敏 | `cargo test -p dsa-server logging` |
| 任务队列 / 取消 / 超时 / 重试 / 进度 | `dsa-service-jobs` | `/api/v1/analysis/tasks*` | 今日概览 / 任务 | `[~]` 内存队列核心语义完成；已通过 `api_state` 注入 `ApiState` 并驱动分析/复盘任务，任务记录持久化到 `dsa_jobs`，任务列表/状态/flow/SSE 快照已接通；后台 worker 认领与实时推送待做 | `cargo test -p dsa-service-jobs -p dsa-service-analysis-api` |
| 事件总线 | `dsa-service-events` | — | — | `[x]` 版本化事件、topic 通配符 | `cargo test -p dsa-service-events` |
| 出站 HTTP / 限频 / fixture | `dsa-service-http` | — | — | `[x]` 策略、token bucket、fixture transport | `cargo test -p dsa-service-http` |
| 认证 / 会话 / PBKDF2 / 限流 | `dsa-service-security` | `/api/v1/auth/*` | 登录 / 系统设置 | `[x]` Python 兼容哈希与会话格式、cookie 中间件 | `cargo test -p dsa-service-security -p dsa-service-api` |
| 行情源 16 个 | `market-core` + `market-*` | `/api/v1/stocks/*/quote`、`/api/v1/stocks/*/history` | 今日概览 / 数据中心 | `[x]` 16 个源均为独立插件，含限频/fallback/健康度/能力边界；`lite`/`standard`/`full` 三档裁剪；真实网络与 fixture 均已验证 | `cargo test --workspace`、`docs/PHASE_2_ACCEPTANCE.md` |
| 新闻 / 搜索 / 舆情 | `search-core` + `search-*` + `dsa-service-intelligence-api` | `/api/v1/intelligence/*` | 数据中心 | `[x]` `search-core` 与 7 个 provider 插件（serpapi/tavily/bocha/brave/minimax/searxng/sentiment）接入 server standard；资讯源 CRUD/模板/默认源/测试/抓取/条目列表已实现；新增 `GET /api/v1/intelligence/search?q=&limit=` 返回 `{query,provider,count,results}`，`GET /api/v1/intelligence/sentiment/{stock_code}` 经 search registry 返回 `{stock_code,provider,count,score,items}`；无 registry 时 503 service_unavailable | `cargo test -p search-core -p dsa-service-intelligence-api` |
| LLM 全 provider | `llm-core` + `llm-*` | `/api/v1/agent/models`、`/system/config/llm/*` | 策略问股 / 系统设置 | `[x]` `llm-core` 与 22 个 provider 插件（`plugins/llm-*`，由 `xtask gen-llm-providers` 生成）接入 server standard；协议适配、多 Key 轮询、降级、流式、用量事件；`/api/v1/agent/models`、`/system/config/llm/test-channel`、`/system/config/llm/discover-models` 已接；未用真实 API key 做端到端验证 | `cargo test -p llm-core -p xtask -p dsa-server` |
| Agent 策略问股 / 20 策略 / MCP | `agent-core`（Rig + AG-UI 1.0 + A2UI 1.0） | `/api/v1/agent/*`（AG-UI SSE） | 策略问股 | `[x]` `agent-core` 已落地：Rig 自有 provider 客户端（OpenAI/Anthropic/Gemini/DeepSeek/Moonshot/MiniMax/ZAI/OpenRouter/Ollama）、20 个内置策略包 preamble、只读工具（list_strategies/lookup_strategy/lookup_cached_quote）、AG-UI 1.0 真实 SSE 流、A2UI 1.0 surface、会话持久化与导出（markdown/json）、未配置 provider 时 503；Batch 4 新增：自定义策略 YAML CRUD（`agent_custom_strategies` 表，选中即入 preamble）、后台执行 `agent/runs`（tokio 任务 + `agent_runs` 状态/内容持久化）、多角色编排 `agent/orchestrate`（bull/bear/judge 顺序 + synthesis，预算受限）、只读 MCP 客户端（`MCP_SERVERS` stdio，仅 tools/list + tools/call，rmcp 3.x（lock 3.17.1），含真实 stdio mock server 测试）；前端已接入流式消费（`src/api.ts` streamRun、`agent-page` 流式渲染与 A2UI surface，`nsh test` 71/71）；剩余：未用真实 API key 做端到端验证 | `cargo test -p agent-core`、`cargo test -p dsa-service-agent-api`、`cargo test -p dsa-service-storage`、`cargo test -p dsa-server` |
| 分析流水线 | `analysis-core` | `/api/v1/analysis/*`、`/api/v1/history/*`、`/api/v1/market-sentiment/*` | 今日概览 / 报告 | `[~]` 确定性报告构建、Markdown、历史查询/对比、市场情绪快照/趋势/叙事、决策动作归一已有 golden；`/api/v1/analysis/analyze` 与 `/market-review` 已实现（SQLite 确定性报告并落库，LLM 可选增强，无 provider 降级不 503）；任务端点经 `dsa-service-jobs` + `dsa_jobs` 持久化；分享图 HTML/SVG、markdown/json 导出已实现；新增 ETF 轮动、跨资产、基本面确定性模块；`/history/{record_id}/flow` 由已存储记录/诊断确定性重建步骤（缺记录 404）；快照在未提供输入时从 SQLite `stock_daily` 最新 session 推导广度计数（无数据 422）；叙事无 LLM provider 时生成确定性摘要（不再 503）；剩余缺口：LLM 叙事未用真实 API key 端到端验证、任务在请求内同步执行（无后台 worker）、`/history` 删除仍为占位 | `cargo test -p analysis-core -p dsa-service-analysis-api -p dsa-service-jobs` |
| 决策信号 | `decision-signals-core` | `/api/v1/decision-signals/*` | 决策信号 | `[x]` 信号 CRUD、评分/动作策略、guardrail、生命周期、后验结果与统计、复盘记忆、重评估已接入 server；golden 与边界用例通过（28/28） | `cargo test -p decision-signals-core` |
| 智能选股 12 策略包 | `screening-core` | `/api/v1/screening/*` | 智能选股 | `[~]` 12 个内置策略包（10 A 股 + 2 美股）、硬过滤/因子/风控/组合/scorecard/选择变体/持久化 golden 对齐；API 5 条路由、界面 4 个视图与 5 个界面测试完成；新增选股保存视图 `screening_saved_views`（`GET/POST/DELETE /api/v1/screening/views`，空 name/params 返回 422）；另有 20 个 Agent 分析策略在阶段 4，与选股策略包不是同一组 | `cargo test -p screening-core --test golden`、`cargo test -p dsa-service-screening-api`、`nsh test`、`screenshots/screener-*.png` |
| 组合 FIFO / 导入 / 风控 | `portfolio-core` | `/api/v1/portfolio/*` | 真实持仓 | `[~]` 账户/交易/现金/公司行动 CRUD、FIFO+AVG 重放、同日事件顺序、拆股分红、快照、基础风险、华泰/中信/招商 CSV 解析与去重导入；新增 IBKR Flex Query XML/Activity CSV、Excel `.xlsx`（共享字符串 + 序列日期）、粘贴文本/剪贴板解析与提交（`/api/v1/portfolio/imports/{formats,flex/*,xlsx/*,text/*}`，同一 `CsvParseResult`/`CsvCommitResult` 形状与 `dedup_hash` 去重）；图片 OCR 离线无引擎，`formats` 中标记 `available:false` 并在文档说明；界面含持仓与风险、交易流水分页/删除、CSV 解析与导入、3 个对话框与 5 个界面测试；FX 在线刷新、180 日回撤序列、持仓分析任务、watchlist 待补 | `cargo test -p portfolio-core -p dsa-service-portfolio-api`、`nsh test`、`screenshots/holdings-*.png` |
| 回测 | `backtest-core` | `/api/v1/backtest/*` | 历史回测 | `[x]` 参数化回测（MA 交叉/买入持有/RSI 均值回归）、结果分页、整体/个股绩效汇总、策略目录，golden 与 API 契约通过 | `cargo test -p backtest-core -p dsa-service-backtest-api` |
| 告警 | `alert-core` | `/api/v1/alerts/*` | 提醒 | `[~]` 规则 CRUD/启停/PATCH 语义、价格/涨跌/成交量/技术指标/组合/市场类型、dry-run、触发与通知历史、同日去重、冷却与 worker 评估器；worker 已接入 server 进程内调度器（`scheduler_enabled` 开关、`run-now` 真实执行并返回 stats） | `cargo test -p alert-core -p dsa-service-alert-api -p dsa-server` |
| 通知 16 渠道 | `notify-core` + `notify-*` | `/api/v1/notify/channels`、`/api/v1/notify/test`、`/api/v1/system/config/notification/test-channel` | 系统设置 | `[x]` notify-core 与 16 个 notify-* 插件（含 wecom-aibot）接入 server standard；渠道列表、发送测试与系统设置测试通道可用 | `cargo test -p notify-core -p dsa-service-notify-api -p dsa-server` |
| Bot 长连接 4 平台 | `bot-core` + `bot-*` | — | 系统设置 | `[x]` `bot-core` 含 dispatcher 与会话模型，4 个平台插件（feishu-stream/dingtalk/wecom-aibot/discord）接入 server standard；`server/src/bot.rs` 仅对已启用且已配置平台启动长连接，`/quote`、`/analyze` 与自由文本对话桥接到行情/分析/agent 服务 | `cargo test -p bot-core -p dsa-server` |
| Token 用量 / doctor | `usage-core` / `system-core` | `/api/v1/usage/summary`、`/api/v1/usage/dashboard`、`/api/v1/system/doctor` | Token 用量 / 系统设置 | `[~]` usage-core 记录 LLM 调用并提供汇总/仪表盘，doctor 返回存储完整性与插件/配置诊断；Token 用量页面已接入 `/summary` 与 `/dashboard`（今日/本月/全部、汇总卡片、按模型/按调用类型、最近调用、空态/错误/503），系统设置通知/LLM 与数据源/旧数据导入面板接入真实 API | `cargo test -p usage-core -p dsa-service-usage-api -p dsa-service-system-api`、`nsh test` |
| UI 页面 12 个 | `dsa-ui-api` + UI 插件 | `/api/ui/manifest` | 全部 | `[x]` 12 个路由页面全部落地（11 个导航入口 + 登录）：今日概览、策略问股、智能选股、真实持仓、决策信号、历史回测、提醒、数据中心、Token 用量、系统设置、登录、组件画廊；数据页接真实 API（含空/错误/503 降级与流式 Agent/A2UI），系统设置含通知、LLM/数据源、旧数据导入向导，今日概览保留本地示例快捷操作，组件画廊为设计系统验收页；`nsh check` 通过、`nsh test` 71/71 通过 | `nsh check && nsh test`、`screenshots/*.png` |
| 路由系统（导航/地址同步/深链） | `src/routes.ts` + `src/router.ts` | — | 全部页面 | `[x]` 采用 NSH 官方 gallery 写法：路由表 + `route` signal + `UrlScheme` 同步地址、后退/前进、深链与未知路径回落；Web 页面标题随路由变化尚未做，见 `docs/UI_REDESIGN.md` 11.1 | `nsh check && nsh test`、`nsh test --target web` |
| 旧数据导入向导 | `import-core` | `/api/v1/system/config/legacy-import/{scan,validate,apply}` | 系统设置 | `[x]` 只读扫描旧目录 `.env`/SQLite/策略 YAML/OAuth token；校验不落盘；apply 需 `confirm=true`，先备份当前 DB 与系统配置再导入（env 键入系统配置、SQLite 公共列 `INSERT OR IGNORE` 合并、OAuth token 存 `legacy_oauth_tokens` 脱敏配置；无自定义策略存储时策略文件明确 skipped）；默认目录 `DSA_LEGACY_IMPORT_DIR` 或 `~/.daily_stock_analysis` | `cargo test -p import-core -p dsa-service-system-api` |
| 桌面 / Web / Docker / 裁剪 | `server` + 打包脚本 | `/api/health` | — | `[x]` 进程内 Axum + 随机 loopback 端口 + 148 路由基线；`lite`/`standard`/`full` 三档 feature 可编译；`nsh package --target web` 产出静态站点；多阶段 `Dockerfile`（非 root、`/data` 卷、`/api/health` 健康检查）与 `docker-compose.yml`（api + nginx 静态包/反代）；`just build-server-lite` / `build-server` / `build-server-full` / `package-web` / `docker-build` / `docker-up`；详见 `docs/DEPLOY.md` | `just build-server-lite`、`just build-server`、`nsh package --target web`、`docker build`、`cargo test -p dsa-server` |
| 桌面安全令牌 / 健康挑战 | `dsa-service-api` + `server` | `/api/health` | — | `[x]` loopback 绑定、HMAC 健康证明头、常量时间令牌比较；`DSA_DESKTOP_TOKEN` 生成 `DesktopProof`，`dsa_desktop_session` cookie 经常量时间校验授权受保护路由与 `auth/status` 登录态 | `cargo test -p dsa-service-api -p dsa-server` |
| 导入/导出配置 | `system-core` | `/api/v1/system/config/export|import` | 系统设置 | `[x]` 导出 `.env` 文本 + `config_version`；导入支持版本冲突检测、类型校验与密钥脱敏 | `cargo test -p dsa-service-system-api` |

## 当前阶段的验收底线

阶段 1 / 阶段 2 必须保持：

- 禁用任一行情插件不影响宿主启动；
- 插件初始化失败不拖垮其他插件；
- 依赖循环在启动前被拒绝；
- 认证开启时受保护 API 返回统一 JSON 错误，登录后 cookie 可访问；
- SQLite 迁移幂等、备份可恢复且经过 `integrity_check`；
- 16 个行情源均可作为独立插件注册、启停与降级，禁用后历史数据可从 SQLite 缓存回退；
- `GET /api/v1/stocks/{code}/quote` 与 `GET /api/v1/stocks/{code}/history?period=daily&days=N` 契约与 fixture 对齐，非法参数返回 422；
- 插件宿主 `set_enabled` 的启用/禁用状态与 `MarketRegistry` 自动同步；
- 数据中心页覆盖加载、错误重试、空数据、切换区间与窄窗口布局；
- 界面 `nsh check` / `nsh test` 全通过，且至少一项界面测试验证 Rust 契约输出。

