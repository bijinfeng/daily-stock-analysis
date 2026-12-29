# 验收流程（可重复、可执行）

目标：把"原版功能是否都实现了"从口头对照变成一组可重复运行的命令与测试。
所有判定都在 Rust 测试或 `xtask` 里，`justfile` 只做命令编排；日常开发与
验收只需要 `cargo`（固定 `+1.97.0`）、`nsh`、`just`，不需要 Python 或 Node。

## 1. 工具与依赖

| 工具 | 用途 | 获取方式 |
| --- | --- | --- |
| Rust `1.97.0` | 编译、`cargo test`、`cargo run -p xtask` | rustup toolchain install 1.97.0 |
| `just` | 任务入口（`just verify` 等） | `cargo install --locked just` |
| `nsh` 0.11.1 | TSX 检查/测试/构建 | NSH 官方安装方式 |
| `protoc` | 仅 `full` feature（Longbridge/Baostock/Pytdx/Futu） | 可选，`PROTOC=...` 传入；默认 `standard` 不需要 |
| `python3` | 仅"重新冻结上游 golden"时用于运行上游 oracle | 可选，`just verify` 不调用 |

上游 checkout（固定 commit `8f94b807d926e3dad33c87e2d8608a53c8243ac1`）只在
重新生成基线时使用，不参与日常测试。

## 2. 四层门禁

| 层 | 载体 | 判定内容 | 命令 |
| --- | --- | --- | --- |
| 1. 静态审计（提示） | `xtask audit` | 源码级扫描对照基线，列出全部缺口，写 `docs/acceptance/report.json` | `just audit` / `just audit-strict` |
| 2. 运行时契约（硬门禁） | `server/tests/route_inventory.rs`、`crates/dsa-service-storage/tests/table_inventory.rs`、`server/tests/catalog_inventory.rs` | 真实 Router 逐条探测 148 条路由；执行迁移后核对 36 张表；核对行情源/通知渠道/策略/Bot 在真实装配里注册 | `just test-contracts` |
| 3. 数值 golden（硬门禁） | `plugins/*/tests/*golden*.rs`、`plugins/*/tests/fixtures/*.json` | 对照上游 Python 引擎冻结的期望值（误差/边界在 fixture 的说明里） | `just test-rust` |
| 4. 界面与产物（硬门禁） | `nsh check`、`nsh test`、`nsh build`、`just build-server*` | 页面交互、组件契约、WASM/服务端产物可构建 | `just test-ui`、`just build-web`、`just build-server` |

`just verify` = 第 2、3、4 层（第 1 层是提示层，不阻断）。
第 2 层的每个测试在缺口存在时都会**失败并打印缺项清单**，不会静默通过。

## 3. 判定规则（为什么不是 grep）

**路由**：`dsa-service-api` 的 fallback 固定返回 `404` +
`{"error":"not_found","message":"API endpoint not found"}`。`route_inventory`
对每条基线 `(METHOD, PATH)` 用 `tower::ServiceExt::oneshot` 发请求：

- 收到该 fallback，或 `405 Method Not Allowed`（路径在、方法没挂）→ 记为缺失；
- 任何其他状态（200/400/401/422/500/503，或 handler 自己的 404）→ 已挂载；
- 路径参数按样例值填充，`:path` 用多段值；请求超时（如 SSE 未立即应答）视为已挂载。

**豁免**：`WEB_ONLY` 列表只含 4 条 Web 静态包路由（`/`、
`/assets/{asset_path:path}` 的 GET/HEAD、`/{full_path:path}`），每条带原因，
且测试会断言豁免条数与基线中对应项一一匹配，基线变化时不会悄悄失效。

**表**：只认 `DATABASE::migrate()` 后 `sqlite_master` 里真实存在的表，
不扫描 `CREATE TABLE` 文本。

**目录**：用 `register_builtin_plugins_with` 构建真实组合根，从
`PluginHost` 报告、`NotifyService::available_channels()`、
`ScreeningService::strategy_infos()` 取运行时结果与 `catalog.json` 对比。
上游 `custom` 对应 Rust `custom_webhook`，别名写死在测试里。

## 4. 基线再生成

```sh
# 需要上游 checkout（固定 commit）
cargo +1.97.0 run -p xtask -- check-baseline /path/to/upstream   # 校验是否漂移
cargo +1.97.0 run -p xtask -- export-baseline /path/to/upstream docs/baseline
```

`xtask check-baseline` 重解析上游并逐字段对比提交的 JSON；漂移则以非零退出，
避免基线被手改。`xtask export-baseline` 只做机械提取（路由装饰器、
`__tablename__`、`NotificationChannel` 枚举、`_FIELD_DEFINITIONS` 键、
fetcher/策略/Bot 文件名），不包含任何手工清单。

`xtask gen-llm-providers` 从 Rust 的内置 provider 表重新生成 `plugins/llm-*`；
`cargo test -p xtask` 会断言仓库中的 provider crate 与生成器输出一致。

## 5. 缺口处理流程

1. `just audit` 看全量缺口（提示层）；`just test-contracts` 看硬门禁结论。
2. 缺口必须在 `docs/FEATURE_MATRIX.md` 有归属（哪个插件/阶段负责）。
3. 新实现补上后重跑 `just test-contracts`，对应断言从失败转通过；不得通过
   修改基线、放宽 `WEB_ONLY` 或删除断言来"变绿"。
4. 确属不可接受缺口（例如平台无可行协议）必须在矩阵标 `[gap]` 并写明原因，
   由用户确认后才能在测试里显式豁免，且豁免条目要带原因字符串。
5. 数值行为以 fixture 为准：新增 golden 用例先由上游 oracle 生成，再写 Rust
   对照测试，两者都在仓库里可追溯。

## 6. 阶段验收清单

每个阶段结束时必须：

- `just audit` 输出与本阶段声明一致（没有未声明的隐藏缺口）；
- `just test-contracts` 中属于本阶段的项全部通过；
- `just test-rust` 全通过（含 golden）；
- `just test-native` 与 `just test-ui` 全通过；
- 在 `docs/PHASE_N_ACCEPTANCE.md` 记录：通过项、失败项、剩余风险、复现命令。

最终验收 = `just verify` 全绿 + 矩阵逐项打勾 + 人工界面截图检查
（1440×900、1280×820、960×720 与深色模式）。

## 7. 当前已知缺口（由门禁自动列出，勿手工维护）

以 `docs/acceptance/report.json` 与 `just test-contracts` 的失败输出为准。
截至本次整理，硬门禁暴露的缺口类别：

- 路由：56 条未挂载（agent/chat、intelligence、system config、screening 任务、
  watchlist、market-sentiment 部分等）；
- 表：9 张未建（agent_provider_turns、conversation_session_states/summaries、
  database_instance_meta、fundamental_snapshot、news_intel、
  skill_opinion_*、stock_daily_close_gap）；
- 目录：通知缺 `wecom_aibot`；Agent 策略 20 个均未落盘；Bot 4 个插件未建；
- 行情源：`standard` 只有 15 个，`baostock/futu/longbridge/pytdx` 仅在 `full`；
  `catalog_inventory` 在默认 feature 下把"缺这 4 个"视为 feature 裁剪而非缺口，
  `just test-rust-full`（带 `full`）则要求 16 个全部注册。

## 8. 与旧流程的差异

- 删除 `scripts/audit-gaps.py`、`scripts/export-baseline.py`、
  `scripts/gen_llm_providers.mjs`：逻辑已迁入 `xtask`（Rust）。
- `scripts/generate_backtest_golden.py` 与
  `plugins/screening-core/tools/generate_golden.py` 移到 `xtask/oracles/`，
  只能通过 `just upstream-golden <screening|backtest>` 显式调用。
- 日常命令不再需要 Python 或 Node。
