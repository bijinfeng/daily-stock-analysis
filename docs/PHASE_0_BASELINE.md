# 阶段 0 基线冻结

## 1. 冻结范围

- 上游仓库：`https://github.com/ZhuLinsen/daily_stock_analysis`
- 固定 commit：`8f94b807d926e3dad33c87e2d8608a53c8243ac1`
- 冻结日期：2026-12-28
- 实现目标：Rust 核心 + TSX 界面（NSH 混合模式）+ 编译期 Rust 插件

## 2. 可枚举基线

通过 AST 扫描上游 `api/`、`src/storage.py`、`strategies/` 和
`data_provider/` 得到以下数量：

| 类别 | 数量 | 说明 |
| --- | ---: | --- |
| v1 endpoint 装饰器路由 | 140 | `api/v1/endpoints/*.py` |
| 应用级 HTTP 路由 | 8 | `api/app.py`：`/`、`/health`、`/api/health`、`/stocks.index.json`（GET+HEAD）、`/assets/{asset_path:path}`（GET+HEAD）、SPA 回退 |
| 合计去重路由 | 148 | 含 `/api/v1/*`、桌面健康挑战路由、静态索引/资源与 SPA 回退 |
| SQLite 表 | 36 | 来自 `src/storage.py` 的 `__tablename__` |
| 趋势/选股策略 YAML | 20 | `strategies/*.yaml` |
| 行情源 fetcher | 17 个文件 / 16 个目标源 | `cross_asset_fetcher.py` 为跨资产能力，不计入 16 个行情源 |
| 通知 sender | 15 | `src/notification_sender/*_sender.py` |
| Bot 平台 | 4 | 飞书、钉钉、企微 aibot、Discord |
| 目标界面页面 | 12 | 登录 + 11 个导航工作区页面；当前静态预览已建 11 个工作区入口 |

> 基线由 `cargo xtask export-baseline <upstream>` 机械生成，`cargo xtask
> check-baseline <upstream>` 会在提交的 JSON 与上游重解析结果不一致时失败。
> 早期 Python AST 脚本漏掉了 `@app.api_route(methods=[...])` 装饰器和
> `f"/{_STOCK_INDEX_FILENAME}"` 这类 f-string 路径，只枚举出 143 条；Rust
> 扫描补全后与计划中的 148 条一致，没有手工补录。

## 3. 路由清单（按模块）

| 模块 | 数量 | 前缀 |
| --- | ---: | --- |
| agent | 11 | `/api/v1/agent` |
| alerts | 10 | `/api/v1/alerts` |
| analysis | 6 | `/api/v1/analysis` |
| auth | 5 | `/api/v1/auth` |
| backtest | 4 | `/api/v1/backtest` |
| data | 2 | `/api/v1/data` |
| decision_signals | 13 | `/api/v1/decision-signals` |
| health | 1 | `/api/v1/health` |
| history | 12 | `/api/v1/history` |
| intelligence | 9 | `/api/v1/intelligence` |
| market_sentiment | 6 | `/api/v1/market-sentiment` |
| portfolio | 20 | `/api/v1/portfolio` |
| screening | 13 | `/api/v1/screening` |
| stocks | 8 | `/api/v1/stocks` |
| system_config | 18 | `/api/v1/system` |
| usage | 2 | `/api/v1/usage` |
| app | 8 | 根路径、健康检查、`stocks.index.json`、`/assets/*`、SPA 回退 |

按方法统计：GET 81、POST 52、DELETE 8、PUT 3、PATCH 2、HEAD 2。

其中 4 条只属于 Web 静态包（`/`、`/assets/{asset_path:path}` 的 GET/HEAD、
`/{full_path:path}`），由 `just build-web` 的产物提供；`server/tests/route_inventory.rs`
里以同名 `WEB_ONLY` 列表显式豁免，其余 144 条必须由 Axum 服务端真实挂载。

完整 `METHOD + PATH + handler` 清单保存在
[`baseline/api-routes.json`](./baseline/api-routes.json)。

## 4. 数据库表清单（36）

`schema_migrations`、`database_instance_meta`、`stock_daily_close_gap`、
`stock_daily`、`news_intel`、`intelligence_sources`、`intelligence_items`、
`fundamental_snapshot`、`screening_runs`、`analysis_history`、
`market_sentiment_snapshots`、`market_sentiment_narratives`、
`backtest_results`、`backtest_summaries`、`portfolio_accounts`、
`portfolio_trades`、`portfolio_cash_ledger`、`portfolio_corporate_actions`、
`portfolio_positions`、`portfolio_position_lots`、`portfolio_daily_snapshots`、
`portfolio_fx_rates`、`conversation_messages`、
`conversation_session_states`、`conversation_summaries`、
`agent_provider_turns`、`llm_usage`、`alert_rules`、`alert_triggers`、
`alert_notifications`、`alert_cooldowns`、`decision_signals`,
`decision_signal_outcomes`、`decision_signal_feedback`、
`skill_opinion_samples`、`skill_opinion_outcomes`。

完整机器可读清单：
[`baseline/tables.json`](./baseline/tables.json)。

## 5. 功能目录

### 5.1 行情数据源（16）

`tencent`、`tushare`、`akshare`、`efinance`、`baostock`、`yfinance`、
`pytdx`、`longbridge`、`tickflow`、`tickplus`、`finnhub`、`alphavantage`、
`hithink`、`miaoxiang`、`tw_institutional`、`futu`。

### 5.2 策略（20）

`ma_golden_cross`、`chan_theory`、`wave_theory`、`bull_trend`、
`hot_theme`、`event_driven`、`growth_quality`、`expectation_repricing`、
`bollinger_squeeze`、`bottom_volume`、`box_oscillation`、`dragon_head`、
`emotion_cycle`、`momentum_quality`、`one_yang_three_yin`、
`rsi_mean_reversion`、`shrink_pullback`、`turtle_donchian`、
`vcp_breakout`、`volume_breakout`。

### 5.3 通知渠道（15）

`wecom`、`wechat`、`feishu`、`dingtalk`、`telegram`、`discord`、`slack`、
`email`、`custom webhook`、`astrbot`、`gotify`、`ntfy`、`pushover`、
`pushplus`、`serverchan3`。

### 5.4 认证兼容样本

- PBKDF2-HMAC-SHA256，`100000` 次，凭据采用 `base64(salt):base64(hash)`。
- 会话 cookie 名 `dsa_session`，格式 `nonce.timestamp.hmac_sha256_hex`。
- 默认会话有效期 24 小时；密码最少 6 位；登录失败限流阈值 5 次/15 分钟。

这些规则已落在 `crates/dsa-service-security` 的单元测试中。

## 6. 冻结产物的位置

- [`docs/baseline/api-routes.json`](./baseline/api-routes.json)
- [`docs/baseline/tables.json`](./baseline/tables.json)
- [`docs/FEATURE_MATRIX.md`](./FEATURE_MATRIX.md)
- [`docs/PHASE_1_ACCEPTANCE.md`](./PHASE_1_ACCEPTANCE.md)

