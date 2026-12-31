# Daily Stock Analysis (Rust + NSH)

本仓库是 `ZhuLinsen/daily_stock_analysis` 的 Rust/NSH 重写工作区。当前交付到
**阶段 0（基线冻结）**、**阶段 1（插件宿主与基础设施）** 与 **阶段 2（第一条行情垂直链
+ 16 个行情源）**，界面保留已确认的 TSX 工作台预览，并通过混合模式接入 Rust 契约。

## 当前结构

- `crates/dsa-plugin-api`：manifest、capability、config schema、Plugin trait 与错误
- `crates/dsa-plugin-host`：注册、依赖拓扑、循环检测、生命周期、禁用和失败隔离
- `crates/dsa-service-*`：config、storage、jobs、events、http、security、api
- `crates/dsa-ui-api`：UI Registry（导航/页面/槽位贡献）
- `plugins/market-core`：行情 provider 契约、优先级/超时/健康度 fallback、缓存与 SQLite 历史
- `plugins/market-*`：16 个目标行情源 + Sina/Eastmoney/Stooq 3 个回退源，各自独立插件
- `server/`：Axum + Tokio 服务端；桌面端可进程内绑定 `127.0.0.1:0`
- `ext/dsa-native/`：NSH 混合模式 Rust 桥接（不链接 Tokio/SQLite/fs）
- `App.tsx` / `src/`：TSX 界面（`nsh-ui` + `nsh-icon-lucide`）；数据中心页已接真实行情 API
- `docs/`：基线、功能矩阵、阶段验收和设计文档

## 验证

```sh
# 一次性：cargo install --locked just
just verify            # cargo test --workspace + ext/dsa-native + nsh check/test
just audit             # 对照基线打印缺口，写 docs/acceptance/report.json
just test-contracts    # 只跑路由/表/目录的运行时契约门禁
just test-rust-full    # 含 Longbridge/Baostock/Pytdx/Futu 的 full 构建测试（需要 PROTOC）
```

日常开发与验收只需要 Rust `1.97.0`、`nsh` 和 `just`，不再需要 Python 或 Node：
基线导出、缺口审计、LLM provider 生成都在 `cargo xtask` 里。只有重新冻结上游
golden fixture 时才需要 `python3` 与上游 checkout，见
[`docs/ACCEPTANCE_WORKFLOW.md`](docs/ACCEPTANCE_WORKFLOW.md)。

> 首次 `nsh test` 会编译测试宿主（`nsh-base`/`nsh-ui` 等）；内存约 11 GB 的机器
> 并行编译会被 OOM 终止，用 `CARGO_BUILD_JOBS=2` 可稳定完成，之后增量约 5 秒。

服务端（默认 `standard` feature，含 15 个行情源，无需 `protoc`）：

```sh
cargo +1.97.0 run -p dsa-server
# GET http://127.0.0.1:8000/api/health
# GET http://127.0.0.1:8000/api/v1/stocks/600519/quote
# GET http://127.0.0.1:8000/api/v1/stocks/600519/history?period=daily&days=30
```

完整 19 源构建（Longbridge/Baostock/Pytdx/Futu）：

```sh
PROTOC=/tmp/protoc/bin/protoc cargo +1.97.0 run -p dsa-server --features full
```

数据库备份/恢复命令（需设置 `DSA_DATABASE_PATH`）：

```sh
DSA_DATABASE_PATH=/path/to/app.sqlite cargo run -p dsa-server -- --backup-db /path/to/backup.sqlite
DSA_DATABASE_PATH=/path/to/app.sqlite cargo run -p dsa-server -- --restore-db /path/to/backup.sqlite
```

常用环境变量：

- `DSA_LISTEN_ADDR`（默认 `127.0.0.1:8000`）、`DSA_DATABASE_PATH`（未设置时内存库）
- `LOG_DIR`（设置后除 stdout 外写入该目录的按天滚动文件 `dsa-server.log.<YYYY-MM-DD>`；目录不可写时回退 stdout 并告警）
- `DSA_DATABASE_BACKUP_DIR`（待执行迁移前的在线备份目录，默认 `<DSA_DATABASE_PATH 所在目录>/backups`，文件名 `pre-migrate-<时间戳>.sqlite`；迁移失败自动从该备份恢复并退出）
- `DSA_DESKTOP_TOKEN`（桌面壳启动令牌：`/api/health` 的 HMAC 证明使用它，并作为 `dsa_desktop_session` cookie 值授权受保护接口）
- `AGENT_ORCHESTRATOR_MODE`（多角色编排默认角色，逗号分隔；默认 `bull,bear,judge`）、`MCP_SERVERS`（只读 MCP stdio 服务器 JSON 列表，暴露 `tools/list`/`tools/call`）
- `DSA_MARKET_PROVIDER_ORDER`（逗号分隔 provider 顺序）、`DSA_MARKET_QUOTE_TTL_SECONDS`、`DSA_MARKET_HISTORY_TTL_SECONDS`
- 各源 Key：`TUSHARE_TOKEN`、`TICKPLUS_API_KEY`、`TICKFLOW_API_KEY`、`FINNHUB_API_KEY`、`ALPHAVANTAGE_API_KEY`、`HITHINK_FINANCE_API_KEY`、`MX_APIKEY`、`LONGBRIDGE_APP_KEY/SECRET/ACCESS_TOKEN`
- 前端：`DSA_API_BASE`（或 `host.params.apiBase`），默认 `http://127.0.0.1:8000`

界面本地预览（`DSA_API_BASE` 指向服务端）：

```sh
nsh run App.tsx --target web
```

## 进度与验收

- [阶段 0 基线](./docs/PHASE_0_BASELINE.md)
- [功能对照矩阵](./docs/FEATURE_MATRIX.md)
- [阶段 1 验收报告](./docs/PHASE_1_ACCEPTANCE.md)
- [阶段 2 验收报告](./docs/PHASE_2_ACCEPTANCE.md)
- [发布与自动更新（GitHub Releases / GHCR / 差分更新 / 桌面端连接服务端）](./docs/RELEASE.md)
- [部署与裁剪发行（Docker / 镜像）](./docs/DEPLOY.md)
- [插件架构](./docs/PLUGIN_ARCHITECTURE.md)
- [Rust 迁移调研](./docs/RUST_MIGRATION_RESEARCH.md)

当前里程碑不宣称完成全量原版功能。143 条去重路由中的大部分业务接口、
analysis/screening/portfolio/backtest/alert/decision-signals 等领域插件、完整 12 页面、
桌面打包和导入向导在后续阶段继续实施。

