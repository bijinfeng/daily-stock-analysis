# 前后端接口契约（TSX ⇄ Rust Axum）

本文件是界面插件与 Rust 插件并行开发的唯一接口依据。界面只通过
`src/api.ts` 里的统一 `request()` 访问服务端，不直接 `fetch`，不读写本地
SQLite。字段名沿用各 Rust API crate 的 `serde` 序列化结果（多数为
`snake_case`；`/api/auth/status` 与 `/api/plugins` 为 `camelCase`）。

## 通用约定

- Base URL：`DSA_API_BASE`（或 `host.params.apiBase`），默认 `http://127.0.0.1:8000`。
- 认证：cookie `dsa_session`；浏览器端 `fetch` 使用 `credentials: "same-origin"`
  （同源）或 `"include"`（跨端口开发）。
- 成功响应：`200`/`201` + JSON。
- 错误响应：统一 `{ "error": "<code>", "message": "<可读信息>" }`；
  `validation_error`、`unsupported_alert_type`、`service_unavailable`、
  `unauthorized`、`not_found`、`unprocessable` 为常见 code。
- 通知渠道 `configured`：pushover 需同时配置 token 与 user(chat_id)，pushplus/serverchan3 需配置 token；仅默认 URL 不算已配置。
- 插件禁用语义：服务端返回 `503` + `{"error":"service_unavailable"}`。
  页面必须把 503 渲染为「该功能插件已禁用」降级态，而不是崩溃或空表。
- 分页：`page` (>=1), `page_size`/`limit` (1..=100)，响应包含
  `{ items, total, page, page_size }`。
- `Alert` 接口的字段为 snake_case；`plugins` 上报为 camelCase。

## 系统 / 宿主

| 方法 | 路径 | 说明 | 响应要点 |
| --- | --- | --- | --- |
| GET | `/api/health` | 健康检查，公开 | `{status,timestamp,version,uptime_seconds}` |
| GET | `/api/auth/status` | 登录状态，公开 | `{authEnabled,loggedIn,passwordSet,passwordChangeable,setupState}` |
| POST | `/api/auth/login` | `{password}`，公开 | `{ok,authEnabled}` + `Set-Cookie` |
| GET | `/api/auth/settings`（同 `/api/v1/auth/settings`） | 认证设置状态，公开 | `{authEnabled,passwordSet,passwordChangeable,setupState}` |
| POST | `/api/auth/settings`（同 `/api/v1/auth/settings`） | 认证设置，公开 | body `{authEnabled?,password?,passwordConfirm?,currentPassword?}`；开启认证且尚未设置密码时用 `{password,passwordConfirm}` 设置初始密码并返回 200 + `Set-Cookie`；已存在密码时修改设置必须提供正确 `currentPassword`；错误 code：`current_required`、`invalid_password`、`password_mismatch`、`password_required`、`password_already_set` |
| POST | `/api/auth/change-password`（同 `/api/v1/auth/change-password`） | 修改密码，需已登录 | body `{currentPassword,newPassword,newPasswordConfirm}`（亦接受 snake_case `current_password` 等）；成功 204；错误 code：`current_required`、`invalid_password`、`password_mismatch`、`not_changeable` |
| POST | `/api/auth/logout` | 退出，公开 | `{ok}` |
| GET | `/api/v1/plugins` | 插件宿主报告 | `{statuses:[PluginStatus],startup_order}` |
| GET | `/api/v1/ui/manifest` | 页面/导航贡献 | `{navigation:[...],pages:[...]}` |

`PluginStatus`：`{id,name,version,state,enabled,capabilities,requires,provides}`。
`state` 为 `registered|disabled|initialized|running|stopped|failed`（失败带信息）。
插件中心启用/禁用目前只读展示；写操作接口尚未提供（阶段 5 接入）。

## 行情（阶段 2 已通）

| 方法 | 路径 | 响应要点 |
| --- | --- | --- |
| GET | `/api/v1/stocks/{code}/quote` | `StockQuote`（`stock_code,stock_name,current_price,change,change_percent,open,high,low,prev_close,volume,amount,update_time`） |
| GET | `/api/v1/stocks/{code}/history?period=daily&days=N` | `StockHistory`（`stock_code,stock_name,period,price_adjustment,ohlc_synthesized,data:[KLineBar]`） |
| GET | `/api/v1/data/overview` | 数据中心总览：`generated_at,providers:[{id,enabled,healthy,latency_ms,last_error}],provider_order,cache:{hits,misses},datasets:[{name,rows,...}],capabilities:{realtime_quote,daily_history,intraday,fundamentals,news,portfolio,screening,backtest}`；`providers`/`datasets` 来自真实 `MarketRegistry` 与 SQLite 统计 |
| GET | `/api/v1/data/capabilities` | 与 `/api/v1/data/overview` 同一响应（含 `capabilities` 与真实 `providers`/`datasets`） |

`update_time`：优先使用行情源返回的时间戳；源未提供（空串/`0`/`nan`）时回退为服务端抓取时间（`%Y-%m-%d %H:%M:%S` 本地时间），不再返回空串。
`price_adjustment`：按实际提供数据的行情源映射为 `qfq`（前复权，如 efinance/akshare/baostock/tencent/eastmoney/tickflow/futu/longbridge/yfinance）或 `none`（不复权，如 hithink/tushare/pytdx 等），不再返回 `unknown`。

## 分析 / 历史 / 市场情绪（`analysis-core`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/v1/history` | 分页历史报告：`?stock_code&report_type&start_date&end_date&page&limit` |
| GET | `/api/v1/history/{record_id}` | 报告详情（`AnalysisReport`） |
| GET | `/api/v1/history/{record_id}/markdown` | `{content}` Markdown |
| GET | `/api/v1/history/{record_id}/diagnostics` | 诊断数据 |
| GET | `/api/v1/history/comparison/{stock_code}` | 历史对比 |
| GET | `/api/v1/history/stocks` | 某股票历史列表 |
| GET | `/api/v1/history/daily` | 日报历史 |
| DELETE | `/api/v1/history` | body `{record_ids:[...]}` → 从 `analysis_history` 删除并返回 `{deleted,record_ids}`；空列表或非正整数 id 422，缺失 id 返回 `{deleted:0}` |
| DELETE | `/api/v1/history/by-code/{stock_code}` | 按股票删除并返回 `{deleted,stock_code}`；空 code 422，无记录返回 `{deleted:0}` |
| GET | `/api/v1/market-sentiment/snapshots` | 情绪快照列表 |
| POST | `/api/v1/market-sentiment/snapshots` | 创建快照 |
| GET | `/api/v1/market-sentiment/snapshots/{trade_date}` | 指定日快照 |
| GET | `/api/v1/market-sentiment/trend` | 情绪趋势；`sessions` 显式提供时按其计算，否则从 `stock_daily` 去重交易日推导（不足时按工作日回退）；`end_date` 必须为交易日且具备完整窗口，否则 422 |
| POST | `/api/v1/market-sentiment/narratives` | 创建叙事 |
| GET | `/api/v1/history/{record_id}/share-image-html` | 报告分享页 HTML（`text/html`），记录不存在 404 |
| GET | `/api/v1/history/{record_id}/share-image` | 报告分享图 SVG（`image/svg+xml`），记录不存在 404 |
| GET | `/api/v1/history/{record_id}/export?format=markdown\|json` | 报告导出下载（`Content-Disposition: attachment`） |
| POST | `/api/v1/analysis/analyze` | `{stock_code\|stock_codes\|symbols, report_type?, language?}` → 确定性分析报告并落库 `analysis_history`（返回 `task_id/record_id/report` 及报告字段）；配置 LLM provider 时附加叙事，否则降级为确定性报告；空输入 422 |
| POST | `/api/v1/analysis/market-review` | `{region?, trade_date?, language?}` → 市场复盘报告并落库（`report_type=market_review`）；LLM 可选 |
| GET | `/api/v1/analysis/tasks` | 分析/复盘任务列表（`dsa_jobs`，`?limit&status`） |
| GET | `/api/v1/analysis/status/{task_id}` | 任务状态 `{status,progress,message,error,result,flow}`，不存在 404 |
| GET | `/api/v1/analysis/tasks/{task_id}/flow` | 任务流程步骤 |
| GET | `/api/v1/analysis/tasks/stream` | 任务列表 SSE 快照（`data: {"type":"tasks",...}`） |
| GET | `/api/v1/market-sentiment/tasks/{task_id}` | 市场复盘/情绪任务状态 |
| GET | `/api/v1/history/{record_id}/flow` | 从已存储历史记录/诊断重建运行步骤 `{record_id,id,stock_code,status,steps:[{name,step,status,detail}],diagnostics}`；缺记录 404 |
| POST | `/api/v1/market-sentiment/snapshots` | 未提供 `closed`/`breadth` 输入时从 SQLite `stock_daily` 最新 session 推导广度计数（无数据 422） |
| POST | `/api/v1/market-sentiment/narratives` | 有启用且已配置的 LLM provider 时生成叙事；否则从字段/文本或已存快照生成确定性叙事，不返回 503 |

## 资讯 / 搜索 / 舆情（`search-core` + `dsa-service-intelligence-api`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/v1/intelligence/search?q=&limit=` | 通过 SearchRegistry 搜索，返回 `{query,provider,count,results:[{title,url,snippet,source,published_at,provider}]}`；空 `q` 400，未挂载 registry 503 |
| GET | `/api/v1/intelligence/sentiment/{stock_code}` | 优先经 `sentiment` provider 查询个股舆情，返回 `{stock_code,provider,count,score,items:[...]}`；未挂载 registry 503 |

## 决策信号（`decision-signals-core`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET/POST | `/api/v1/decision-signals` | 列表（`stock_code,market,action,market_phase,decision_profile,source_type,status,...`）/ 创建 |
| GET | `/api/v1/decision-signals/{signal_id}` | 详情 |
| PATCH | `/api/v1/decision-signals/{signal_id}/status` | `{status,metadata?}` |
| GET | `/api/v1/decision-signals/latest/{stock_code}` | 最新有效信号 |
| GET | `/api/v1/decision-signals/stocks/{stock_code}/review` | 复盘记忆 |
| GET | `/api/v1/decision-signals/{signal_id}/outcomes` | 该信号的后验结果 |
| GET/PUT | `/api/v1/decision-signals/{signal_id}/feedback` | 反馈读取/写入 |
| GET | `/api/v1/decision-signals/outcomes` | 后验列表 |
| POST | `/api/v1/decision-signals/outcomes/run` | 运行后验评估 |
| GET | `/api/v1/decision-signals/outcomes/stats` | 统计汇总 |
| POST | `/api/v1/decision-signals/reassess` | 重评估 |

`SignalItem` 字段：`id, stock_code, stock_name, market, source_type, action,
action_label, confidence, score, horizon, entry_low, entry_high, stop_loss,
target_price, invalidation, reason, risk_summary, catalyst_summary, plan_quality,
status, expires_at, created_at, updated_at`。

## 智能选股（`screening-core`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/v1/screening/strategies` | `{strategies:[StrategyInfo]}`；当前内置 12 个策略（10 个 A 股、2 个美股） |
| POST | `/api/v1/screening/screen/check` | `{strategy?,market,snapshot}` → `ScreeningCheckResult`（逐条硬过滤） |
| POST | `/api/v1/screening/screen` | `{strategy,market,max_results?,variant_seed?,rows:[...],post_analyzers?,risk_enabled?,portfolio_diversity_enabled?}` → `ScreeningResult` 并落库 |
| GET | `/api/v1/screening/history?limit=N` | `{runs:[{run_id,strategy,market,snapshot_count,after_filter_count,candidate_count,created_at}]}` |
| GET | `/api/v1/screening/history/{run_id}` | `ScreeningRunDetail`（含 `result`） |
| GET | `/api/v1/screening/views` | `{views:[{id,name,strategy,market,params,created_at,updated_at}]}`（`screening_saved_views`） |
| POST | `/api/v1/screening/views` | `{name,strategy?,market?,params}` → 保存视图；空 `name` 或空 `params` 返回 422 `unprocessable`；同名（trim 后）已存在返回 409 `screening_view_exists`（中文 `message`，如「已存在同名视图：…」） |
| DELETE | `/api/v1/screening/views/{id}` | `{deleted:1}`；不存在返回 404 `screening_view_not_found` |

`StrategyInfo`：`name,display_name,description,version,category,tags,market_scope,
analysis_skills,requires_daily_features,data_requirements,required_snapshot_fields,
required_daily_fields,active_filters,factor_weights,profile_keys,style`。
`ScreeningResult`：`strategy,market,strategy_version,strategy_category,
effective_factor_weights,snapshot_count,after_filter_count,picks,run_id,llm_ranked,
ranking_mode,degradation,snapshot_source,source_errors,...`。
`Pick`：`rank,code,name,final_score,screen_score,llm_score,ranking_reason,
risk_summary,price,change_pct,amount,industry,factor_scores,risk_level,risk_flags,
portfolio_flags,...`。
错误码：`screening_invalid_strategy`、`screening_invalid_market`、
`screening_invalid_snapshot`、`screening_invalid_request`、`screening_not_found`、
`screening_view_not_found`、`screening_view_exists`、`unprocessable`；
插件禁用返回 `503 service_unavailable`。
界面封装在 `src/api.ts`：`fetchScreeningStrategies`、`checkScreeningHardFilters`、
`runScreening`、`fetchScreeningHistory`、`fetchScreeningRun`。

## 组合（`portfolio-core`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET/POST | `/api/v1/portfolio/accounts` | 账户列表（`{accounts}`）/ 创建 |
| PUT/DELETE | `/api/v1/portfolio/accounts/{id}` | 修改 / 停用 |
| GET/POST | `/api/v1/portfolio/trades` | 流水分页（`account_id,side,symbol,date_from,date_to,page,page_size`）/ 录入 |
| DELETE | `/api/v1/portfolio/trades/{id}` | 删除 |
| GET/POST | `/api/v1/portfolio/cash-ledger` | 现金流水 |
| DELETE | `/api/v1/portfolio/cash-ledger/{id}` | 删除 |
| GET/POST | `/api/v1/portfolio/corporate-actions` | 公司行动 |
| DELETE | `/api/v1/portfolio/corporate-actions/{id}` | 删除 |
| GET | `/api/v1/portfolio/snapshot?account_id&as_of&cost_method=fifo|avg` | `PortfolioSnapshot`：`total_equity,total_cash,total_market_value,realized_pnl,unrealized_pnl,positions:[Position],accounts:[AccountSnapshot]` |
| GET | `/api/v1/portfolio/risk?account_id&as_of&...` | `RiskReport`：`thresholds,concentration,drawdown,stop_loss` |
| GET | `/api/v1/portfolio/imports/csv/brokers` | 可导入券商列表 |
| POST | `/api/v1/portfolio/imports/csv/parse` | multipart：`broker,file,account_id,dry_run` |
| POST | `/api/v1/portfolio/imports/csv/commit` | multipart 提交导入 |
| POST | `/api/v1/portfolio/imports/csv/parse-json` | `{broker,content_base64}`：UTF-8 CSV 的 Base64，返回 `CsvParseResult` |
| POST | `/api/v1/portfolio/imports/csv/commit-json` | `{broker,content_base64,account_id,dry_run}`：提交导入，返回 `CsvCommitResult`（按 `dedup_hash` 去重） |
| GET | `/api/v1/portfolio/imports/formats` | `{formats:[{format,brokers?,description,available}]}`；当前 `csv`、`flex`、`xlsx`、`text` 可用，`image` 标记为 `available:false`（离线无 OCR 引擎） |
| POST | `/api/v1/portfolio/imports/flex/parse-json` | `{content_base64}`：IBKR Flex Query XML 或 IBKR Activity Statement CSV 的 Base64，返回 `CsvParseResult` 同形结果 |
| POST | `/api/v1/portfolio/imports/flex/commit-json` | `{content_base64,account_id,dry_run}`：提交 Flex 导入，返回 `CsvCommitResult` 同形结果（`dedup_hash` / `trade_uid` 去重） |
| POST | `/api/v1/portfolio/imports/xlsx/parse-json` | `{content_base64,broker?}`：Excel `.xlsx` 首个工作表（日期/代码/方向/数量/价格表头，支持共享字符串与 Excel 序列日期），返回 `CsvParseResult` 同形结果 |
| POST | `/api/v1/portfolio/imports/xlsx/commit-json` | `{content_base64,broker?,account_id,dry_run}`：提交 XLSX 导入，返回 `CsvCommitResult` 同形结果 |
| POST | `/api/v1/portfolio/imports/text/parse-json` | `{content,content_base64?,broker?}`：粘贴文本/剪贴板（如 `600519 买入 100 1500.00 2025-01-02`，也支持 `代码:... 数量:...` 与表头行），返回 `CsvParseResult` 同形结果 |
| POST | `/api/v1/portfolio/imports/text/commit-json` | `{content,content_base64?,broker?,account_id,dry_run}`：提交文本导入，返回 `CsvCommitResult` 同形结果 |

`Account`：`id,name,broker,market,base_currency,is_active,...`。
`Position`：`symbol,market,currency,quantity,avg_cost,total_cost,last_price,
market_value_base,unrealized_pnl_base,unrealized_pnl_pct,price_stale,price_available`。
`Trade`：`id,account_id,symbol,market,currency,trade_date,side,quantity,price,fee,tax,note`。

## 回测（`backtest-core`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| POST | `/api/v1/backtest/run` | `RunRequest`，返回 `{processed,saved,completed,insufficient,errors,message,diagnostics}` |
| GET | `/api/v1/backtest/results?code&eval_window_days&analysis_date_from&analysis_date_to&page&limit` | `{total,page,limit,items:[ResultItem]}` |
| GET | `/api/v1/backtest/performance?eval_window_days&engine_version` | 整体汇总（`Summary` 字段平铺） |
| GET | `/api/v1/backtest/performance/{code}` | 个股汇总 |
| GET | `/api/v1/backtest/strategies` | `{strategies:[{id,label,description}]}` |
| POST | `/api/v1/backtest/parameterized` | `{bars:[...],params}` 参数回测 |

参数回测结果中的 `warnings` 为中文提示（如窗口结束时仍有持仓：「窗口结束时仍有持仓，已按最后一个收盘价平仓结算。」）。

`Summary`：`scope,eval_window_days,engine_version,total_evaluations,completed_count,
insufficient_count,long_count,cash_count,win_count,loss_count,neutral_count,
direction_accuracy_pct,win_rate_pct,avg_stock_return_pct,avg_simulated_return_pct,
stop_loss_trigger_rate,take_profit_trigger_rate`。
`ResultItem` 含 `code,stock_name,analysis_date,outcome,actual_return_pct,
simulated_return_pct,hit_stop_loss,hit_take_profit` 等。

## 提醒（`alert-core`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET/POST | `/api/v1/alerts/rules` | 规则分页 / 创建 |
| GET/PATCH/DELETE | `/api/v1/alerts/rules/{id}` | 详情 / 修改 / 删除 |
| POST | `/api/v1/alerts/rules/{id}/enable` \| `/disable` | 启停（返回完整规则，`enabled` 字段） |
| POST | `/api/v1/alerts/rules/{id}/test` | 试算；空 body 时走行情，或接受 `TestContext` |
| GET | `/api/v1/alerts/triggers` | 触发历史分页 |
| GET | `/api/v1/alerts/notifications` | 通知尝试分页 |

`AlertRule`：`id,name,target_scope,target,alert_type,parameters,severity,enabled,
source,cooldown_policy,notification_policy,last_triggered_at,cooldown_active,created_at,updated_at`。
`AlertTrigger`：`id,rule_id,target,observed_value,threshold,reason,data_source,
data_timestamp,triggered_at,status,diagnostics`。
`AlertNotification`：`id,trigger_id,channel,attempt,success,error_code,retryable,latency_ms,created_at`。

## 系统配置 / 旧数据导入（`import-core` + `dsa-service-system-api`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/v1/system/config` | 当前系统配置（密钥字段脱敏为 `***`，返回 `config_version`） |
| PUT | `/api/v1/system/config` | 更新配置（`config_version` 乐观锁冲突返回 409） |
| GET | `/api/v1/system/config/schema` | 配置字段 schema |
| POST | `/api/v1/system/config/validate` | 校验配置值 |
| GET | `/api/v1/system/config/export` | 导出 `.env` 文本（`{config_version,content,exported_at}`） |
| POST | `/api/v1/system/config/import` | 导入 `.env` 文本（版本冲突 409，校验失败 400） |
| GET | `/api/v1/system/config/legacy-import/scan?path=` | 只读扫描旧数据目录，返回 `{source_path,exists,items:[{kind,path,found,summary,details?}]}`；`kind` 为 `env\|database\|strategies\|oauth`；目录不存在返回 200 且 `exists:false` |
| POST | `/api/v1/system/config/legacy-import/validate` | body `{path?,kinds?}` → `{valid,issues:[string],will_import:{env_keys,database_tables,strategies,oauth,database_path,details}}`；只读校验，不写入 |
| POST | `/api/v1/system/config/legacy-import/apply` | body `{path?,kinds?,confirm:true}` → `{imported:{env_keys,database,strategies,oauth_tokens},skipped:[string],backup_path}`；`confirm` 非 `true` 返回 422 `unprocessable` |

- 旧目录默认值：`DSA_LEGACY_IMPORT_DIR`，否则 `$HOME/.daily_stock_analysis`；传入 `path` 时以传入值为准，源目录全程只读。
- 扫描项：`.env`（或 `config/.env`）、`*.db/*.sqlite`（识别 `analysis_history`、`stock_daily` 等已知表）、`strategies/` 下 `*.yaml/*.yml`、`token*/oauth*` JSON 文件。
- `apply` 先做数据库身份预检（仅当选择 `database` 且找到旧库）：在备份和任何 kind 写入前，按目标主键、唯一键、已声明外键以及投资组合隐式 `account_id`/`source_trade_id` 引用核对源/目标身份；不同身份不会被 `INSERT OR IGNORE` 静默吞掉，也不做隐式 ID 重映射。通过后备份当前数据库与系统配置到 `<当前 DB 所在目录>/backups/legacy-import-<时间戳>/`（`database.sqlite` + `system_config.json`；内存库落系统临时目录），再导入：env 键（`DSA_` 前缀去除并小写，按 schema 转换布尔/数字）写入系统配置；SQLite 对公共表按公共列合并（同主键且身份相同、或唯一键相同且身份相同的行跳过/去重；相异则拒绝）；OAuth token 存 `legacy_oauth_tokens`（配置接口脱敏）；策略 YAML 校验通过后写入 `agent_custom_strategies`（同名不覆盖并计入 `skipped`，无效文件跳过并给出中文原因）；源文件不动。
- 身份字段：按目标列亲和性与默认值补齐源行后，同主键记录比较全部目标非主键列；`portfolio_accounts` 的 `is_active`/`updated_at` 与 `portfolio_trades` 的 `note`/`created_at` 属于生命周期/附注元数据，不参与身份比较。唯一键（含 `WHERE col IS NOT NULL` 的受支持部分唯一索引）按同一补齐后的值判重；同一自然唯一键对应不同主键或同一导入批次内的重复源行，只允许身份完全相同的去重，且子表若引用被跳过的源主键会因无法证明映射而拒绝。数据库合并在写入事务内再次预检并整体回滚，冲突不产生部分写入。
- 校验/扫描/应用返回的 issues 与 skipped 均为中文可读信息；策略文件校验规则与自定义策略接口一致（`name` 非空且无空白，需有 `description` 或 `analysis_prompt`）。
- 错误形状：`{error,message}`；缺失路径 404 `legacy_import_path_not_found`，路径非目录 400 `invalid_legacy_import_path`，未知 kind 400 `invalid_import_kind`，`confirm` 缺失或校验失败 422 `unprocessable`；数据库身份冲突 409 `legacy_import_identity_conflict`，响应另含 `conflicts:[{table,key,kind,fields?,referenced_table?,referenced_key?}]`，`kind` 为 `same_primary_key_different_identity\|same_unique_key_different_identity\|reference_identity_mismatch\|unresolved_reference\|unexpected_constraint_conflict`。

## Agent 策略问股（`agent-core` + `dsa-service-agent-api`）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/v1/agent/strategies` | `{strategies:[{id,name,description,category,source:"builtin"\|"custom"}],default_strategy_id}`，含自定义策略 |
| POST | `/api/v1/agent/strategies` | body `{name,yaml}`（也接受 `content`）；校验 YAML、`name` 必须一致、需有 `description` 或 `analysis_prompt`；与内置/已有自定义重名 409；成功 201 `{id,name,description,category,source:"custom"}` |
| DELETE | `/api/v1/agent/strategies/{name}` | 自定义策略删除 200 `{deleted:1}`；内置策略 400 `builtin_strategy`；不存在 404 |
| GET | `/api/v1/agent/chat/sessions/{session_id}/export?format=markdown\|json` | 默认 markdown（`text/markdown`，含标题与各条消息）；json 返回 `{session_id,title,messages:[{role,content,created_at}]}`；会话不存在 404；非法 format 400 |
| POST | `/api/v1/agent/runs` | body `{message,session_id?,skills?}` → 202 `{run_id,session_id,status:"running"}`；后台 tokio 任务消费 AG-UI 流并持久化消息与 `agent_runs` 状态；无 provider 503 |
| GET | `/api/v1/agent/runs/{run_id}` | `{run_id,session_id,status:queued\|running\|succeeded\|failed,content,error,created_at,finished_at}`；不存在 404 |
| GET | `/api/v1/agent/runs?session_id=&limit=` | `{runs:[...]}` 按开始时间倒序 |
| POST | `/api/v1/agent/orchestrate` | body `{message,session_id?,skills?,roles?:[{name,instruction?}]}`；默认 bull/bear/judge（可用 `AGENT_ORCHESTRATOR_MODE` 逗号角色列表覆盖），顺序执行各角色再综合；返回 `{synthesis,rounds:[{role,content,error?}],session_id}` 并持久化到会话消息；无 provider 503 |

- 自定义策略 YAML 结构同内置策略（`name/display_name/description/analysis_prompt/category/version`），选中该 id 时 preamble 使用自定义内容。
- `GET /api/v1/agent/status` 在挂载 `AgentService` 时返回其真实可用性（无可用 LLM provider 时 `available:false,error_code:"llm_not_configured"`）；未挂载 agent-core 时回退到 llm-core 注册表状态。
- Agent 每次运行/流式回复通过 `UsageSink` 记录一条 `call_type="agent"` 的用量事件（provider/model/tokens/latency/status），可在 `/api/v1/usage/summary` 与用量看板 `recent_calls` 中看到。
- 只读 MCP：环境变量 `MCP_SERVERS` 为 JSON 数组（`{name?,command|cmd,args?,env?}` / `["cmd","arg"...]` / 命令字符串）；agent 仅暴露 `mcp_list_tools`（tools/list）与 `mcp_call_tool`（tools/call）两个只读工具。

## 阶段 4/5 接口状态

`/api/v1/llm/*`、`/api/v1/agent/*`、`/api/v1/usage/*`、`/api/v1/system/*`、`/api/v1/intelligence/*`、`/api/v1/data/*` 与认证改密/设置路由均已接入 server；字段以各 API crate 的序列化结果和 `docs/baseline/api-routes.json` 为准。
