# 阶段 3-6 验收报告

## 状态

阶段 3（业务插件 / LLM / Agent / 通知）、阶段 4（纯 Rust NSH UI）、阶段 5（桌面 / Web / Docker 打包与运行时）已交付；阶段 6（运行时第三方插件）为可选项，未实现运行时插件宿主。最终门禁全绿，`xtask audit` 报告已刷新。

## 阶段 3：业务插件、LLM、Agent 与通知

| 交付项 | 证据 |
| --- | --- |
| 业务 API 插件 | `crates/dsa-service-{analysis,intelligence,screening,portfolio,decision-signals,backtest,alert,notify,usage,llm,agent,system,import}-api`；`server/src/lib.rs` 统一挂载 |
| 存储迁移 | `crates/dsa-service-storage/src/lib.rs` 版本 1-12；36/36 上游表由 `table_inventory` 验证；新增 `screening_saved_views`（v11）与 `agent_custom_strategies` / `agent_runs.content`（v12） |
| 分析流水线 | `plugins/analysis-core`、`plugins/analysis-*`；确定性报告、市场情绪、ETF 轮动、跨资产、基本面、分享图与导出；`/api/v1/analysis/*`、`/api/v1/history/*` |
| 选股 / 组合 / 回测 | 12 个选股策略包 + 保存视图；组合 FIFO/风控 + CSV/Flex/xlsx/粘贴文本导入；参数化回测 golden |
| 通知 / Bot / 搜索 | 16 渠道 `notify-*` 插件；4 个 Bot 插件与 `server/src/bot.rs` 桥接；`search-core` + 7 个 provider 与搜索/舆情端点 |
| LLM | `llm-core` + 22 个 `llm-*` provider 插件（`xtask gen-llm-providers` 生成），接入 server standard；`/api/v1/agent/models`、`/system/config/llm/*` |
| Agent | `agent-core`（Rig、AG-UI 1.0、A2UI 1.0、20 策略、只读工具、会话持久化/导出）；自定义策略 YAML CRUD、后台 `agent/runs`、多角色 `agent/orchestrate`、只读 MCP（`MCP_SERVERS`，`mcp_list_tools`/`mcp_call_tool`） |
| 任务队列 / 导入向导 | `dsa-service-jobs` + `dsa_jobs`；`import-core` 只读扫描/校验/确认后 apply（备份当前 DB 与配置） |

## 阶段 4：纯 Rust NSH UI

- `src/` 12 个路由页面：今日概览、策略问股、智能选股、真实持仓、决策信号、历史回测、提醒、数据中心、Token 用量、系统设置、登录、组件画廊；`src/api.ts` 统一 API client。
- 前端接入：Agent 流式 `streamRun` + A2UI surface、自定义策略/导出/后台运行/编排、选股保存视图、组合 Flex/xlsx/text 导入向导、旧数据导入向导。
- 验收证据：`nsh check` 通过；`nsh test` 71/71 通过；`App.test.tsx` 含流式、503 降级、导入向导、保存视图等用例；`screenshots/*.png` 多视口明暗截图。
- 原计划“UI 运行时插件 / `.nshpkg`”未启用：当前 UI 为编译期 Rust 页面 + `UiRegistry` 契约，页面通过路由表装配。

## 阶段 5：桌面 / Web / Docker 打包与运行时

- 服务端运行时：`server/src/logging.rs` 的 `LOG_DIR` 按天滚动日志与启动摘要脱敏；启动前 `integrity_check`、待迁移在线备份、失败自动恢复；`--backup-db` / `--restore-db`；桌面 `DSA_DESKTOP_TOKEN` + `dsa_desktop_session` cookie 门禁。
- 打包产物：`Dockerfile`（多阶段、非 root、`/data` 卷、`/api/health` 健康检查）、`docker-compose.yml`（api + nginx 静态包/反代）、`justfile` 的 `build-server-lite` / `build-server` / `build-server-full` / `package-web` / `docker-build` / `docker-up`；`nsh package --target web` 产出静态站点。
- 发布元数据：`nsh.json` app id 已改为 `com.dailystockanalysis.app`；更新清单与 UI 截图已提交；`docs/DEPLOY.md`、`docs/RELEASE.md` 记录部署/发布步骤。
- 旧 TSX/Python 参考实现已移除，golden fixtures 保留用于回归。

## 阶段 6：运行时第三方插件（可选）

未实现 Wasmtime/WASI 或 stdio JSON-RPC 运行时插件宿主。当前仅支持编译期插件与只读 MCP 客户端（`MCP_SERVERS`，仅暴露 tools/list + tools/call）；不承诺运行时注入原生 NSH 页面或第三方安装/签名/回滚。该阶段原计划标注为可选，不影响主包交付。

## 已知缺口与风险

- 组合图片 OCR 离线无引擎：`/api/v1/portfolio/imports/formats` 中 `available:false`，其余 CSV/Flex/xlsx/text 可用。
- `config_fields` 审计 91/202 命中：仅源码大小写不敏感扫描的提示信息，非门禁。
- Docker 镜像构建未在本环境验证（镜像 registry 访问受限）；`Dockerfile`/`docker-compose.yml` 已提交，`just docker-build` 需在可访问 registry 的环境执行。
- 无真实 API key 端到端验证：LLM / Agent / 搜索 / Bot 测试使用 MockCompletionModel、fixture 与无凭据 503 路径。
- 分析任务仍在请求内同步执行，无后台 worker 认领/实时推送（`/api/v1/history` 删除已实现）。
- 桌面/Web 真机切换与 Electron 数据迁移仅文档与导入向导覆盖，未做真实安装包升级演练。
- 路由审计 143/148：剩余 5 条为 Web 静态包路由，`route_inventory` 显式豁免。

## 最终验证命令与结果（2026-12-30）

```sh
cargo run -p xtask -- audit
# 写出 docs/acceptance/report.json：
# routes 143/148（5 条 Web 静态路由豁免）、tables 36/36、
# agent_strategies 20/20、market_sources 16/16、screening_strategies 12/12、
# notify_channels 15/15（custom 别名）、bot_platforms 4/4、
# config_fields 91/202（仅提示）

cargo test
# 508 passed, 0 failed（226 个测试套件 / 测试二进制）

(cd server && cargo test)
# 41 passed, 0 failed（34 + 6 + 1）

(cd xtask && cargo test)
# 2 passed, 0 failed

nsh check && nsh test
# check 通过（仅告警）；71 tests: 71 passed, 0 failed
```

## 复现说明

- 工具链：Rust 1.101 workspace edition 2024；`full` feature 需 `PROTOC` 可用。
- 静态审计是提示层，硬门禁为 `server/tests/route_inventory.rs`、`server/tests/catalog_inventory.rs`、`crates/dsa-service-storage/tests/table_inventory.rs` 与各领域 golden 测试。
- 详细功能状态见 `docs/FEATURE_MATRIX.md`，接口契约见 `docs/FRONTEND_BACKEND_CONTRACT.md`。
