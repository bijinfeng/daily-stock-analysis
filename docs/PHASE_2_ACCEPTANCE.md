# 阶段 2 验收报告

## 状态

阶段 2“第一条垂直链 + 16 个行情源（另含 3 个上游内置回退源）”已完成并通过验收。垂直链为：
`PluginHost` 注册 → `MarketRegistry` 优先级/降级/缓存 → SQLite `stock_daily` 回退
→ `/api/v1/stocks/{code}/quote|history` → TSX 数据中心页。

## 已通过项

| 验收项 | 证据 |
| --- | --- |
| 16 个行情源独立插件 | 16 个目标源 + `market.sina`/`market.eastmoney`/`market.stooq` 3 个上游内置回退源，共 19 个 `plugins/market-*` 插件 + `market-core`；`register_providers` 按 Cargo feature 编译期装配 |
| 插件契约 | 每个源 `PluginManifest` 声明 `requires("market-core@^0.1")`、`provides("market.provider")`、capability 与 config schema |
| 能力边界 | `MarketDataProvider::supports` 按市场/操作裁剪：Sina/Finnhub/AlphaVantage/Miaoxiang 仅 Quote，HiThink 仅 A 股 History，TwInstitutional 仅台湾 Quote，Baostock/Pytdx/TickPlus/TickFlow/AkShare 限定 A 股与 ETF |
| fallback + 健康度 | `MarketRegistry::lookup_quote/lookup_history`：超时、错误、空结果逐源记录健康度并降级；不支持的源不消耗超时预算 |
| 缓存与 SQLite 回退 | 全源禁用后 `history` 从 `stock_daily` 缓存返回；启动时自动 migrate 并挂载 `SqliteHistoryStore` |
| 宿主状态同步 | `PluginHost::on_enabled_change` 监听器把 `set_enabled` 同步到 `MarketRegistry`，可禁用后重新启用 |
| 裁剪发行 | `dsa-server` 的 `lite`（1 源）/`standard`（15 源，默认）/`full`（19 源，加 Longbridge/Baostock/Pytdx/Futu） |
| API 契约 | `GET /api/v1/stocks/{code}/quote`、`GET /api/v1/stocks/{code}/history?period=daily&days=N`；非法周期/days 返回 422，未知路由 404，禁用全部源返回 503 |
| 内嵌服务 | 桌面可进程内 `bind_local` 绑定 `127.0.0.1:0`；健康检查带桌面证明头；Ctrl+C 逆序停止 16 个已启动插件 |
| Rust 自动化 | `cargo +1.97.0 test --workspace`：110 项通过、0 失败（65 个测试二进制）；`ext/dsa-native` 3 项通过 |
| 界面 | `nsh check` 通过；`nsh test` 14 项通过、0 失败；`nsh build` 通过（141.6 KB JS + 395.0 KB bytecode） |
| 真实网络 smoke | `DSA_LISTEN_ADDR=127.0.0.1:18089 ./target/debug/dsa-server`：`/api/health` 200、`/api/plugins` 16 个插件状态（`market-core` + 15 个 standard 源）、`quote` 返回贵州茅台 1528.00/-0.23%、`history` 返回日线、`ui/manifest` 200 |

## 垂直链界面验收

数据中心页（`src/data-page.tsx`）已替换原占位页：

- 统一 API client（`src/api.ts`）：`host.params.apiBase` → `process.env.DSA_API_BASE` → 默认 `http://127.0.0.1:8000`；`ApiError` 统一解析 `{error,message}`。
- 组件全部来自 `nsh-ui`（`Field`/`FieldLabel`/`FieldError`/`Input`/`Select`/`Button`/`Badge`/`Alert`/`Empty`/`Skeleton`/`Table`），图标来自 `nsh-icon-lucide`，颜色使用 `theme.json` 语义 token 与红涨绿跌。
- 状态覆盖：`Skeleton` 加载、错误 `Alert` + 重试、空数据 `Empty`、合法/非法代码校验；负数百分比符号与方向色正确（`-1.06%` 绿跌）。
- 真实 Web 宿主截图（Playwright + Chrome，本地行情数据桩）：
  `screenshots/data-1440x900-light.png`、`data-1280x820-light.png`、`data-960x720-light.png`、`data-1440x900-dark.png`。
  四个视口均验证出现“贵州茅台 / 1728.00 / -1.06% / 历史日线”，未发现文本重叠或表格溢出。

## 逐源矩阵

| 源 | 实现方式 | 单元/fixture 测试 | capability |
| --- | --- | ---: | --- |
| `market.tencent` | HTTP `qt.gtimg.cn` / `web.ifzq.gtimg.cn` | 3 | `network.http:qt.gtimg.cn` |
| `market.sina` | HTTP `hq.sinajs.cn`（仅 Quote） | 2 | `network.http:hq.sinajs.cn` |
| `market.eastmoney` | HTTP `push2.eastmoney.com` | 3 | `network.http:push2.eastmoney.com` |
| `market.efinance` | HTTP Eastmoney push2 | 3 | `network.http:push2.eastmoney.com` |
| `market.stooq` | HTTP CSV `stooq.com` | 3 | `network.http:stooq.com` |
| `market.akshare` | HTTP 直连新浪/东财 | 3 | `network.http:finance.sina.com.cn` 等 |
| `market.yfinance` | HTTP Yahoo chart | 2 | `network.http:query1.finance.yahoo.com` |
| `market.tushare` | HTTP `api.tushare.pro` | 4 | `network.http:api.tushare.pro` |
| `market.finnhub` | HTTP `finnhub.io`（仅 Quote） | 2 | `network.http:finnhub.io` |
| `market.alphavantage` | HTTP（仅 Quote） | 2 | `network.http:www.alphavantage.co` |
| `market.tickplus` | HTTP `api.tickplus.org` | 3 | `network.http:api.tickplus.org` |
| `market.tickflow` | HTTP `api.tickflow.org`（需 Key） | 3 | `network.http:api.tickflow.org` |
| `market.hithink` | HTTP `fuyao.aicubes.cn`（A 股 History） | 4 | `network.http:fuyao.aicubes.cn` |
| `market.miaoxiang` | HTTP `mkapi2.dfcfs.com`（仅 Quote） | 3 | `network.http:mkapi2.dfcfs.com` |
| `market.tw_institutional` | HTTP TWSE/TPEx（台湾 Quote） | 3 | `network.http:www.twse.com.tw` 等 |
| `market.longbridge` | 官方 Rust SDK `longbridge`（`full`） | 2 | `network.http:openapi.longbridge.cn` 等 |
| `market.baostock` | 二进制 TCP 协议直连（`full`） | 6 | `network.sockets:public-api.baostock.com:10030` |
| `market.pytdx` | 二进制 TCP 协议直连（`full`） | 6 | `network.sockets:115.238.56.198:7709` 等 |
| `market.futu` | protobuf TCP OpenD（`full`） | 3 | `network.sockets:127.0.0.1:11111` |

> `standard`（默认）包含上表除 Longbridge、Baostock、Pytdx、Futu 之外的 15 个源（`lite` 只含 Tencent）；
> `full` 才引入需要 `protoc` 或系统 TCP 的 4 个源，保证默认构建不依赖 `protoc`。

## 清理与差异说明

- 删除空的 `plugins/market-http` 目录。
- 上游 `tickplus_fetcher.py` 实际接受 SH/SZ/BJ 三个交易所（仅排除指数），
  因此 Rust 端保留北交所支持并补充 `920748.BJ` 测试；交接时“排除北交所”的
  假设与源码不符，已在代码注释中记录。
- 上游 `baostock` 明确排除北交所，Rust 端以 `supports_a_share` 对齐。
- `dsa-server` 默认日志曾把 `standard` 误报为 `lite`，已修正 feature 判定。

## 复现命令

```sh
PROTOC=/tmp/protoc/bin/protoc cargo +1.97.0 test --workspace
cargo +1.97.0 test --manifest-path ext/dsa-native/Cargo.toml
nsh check
CARGO_BUILD_JOBS=2 nsh test App.test.tsx
nsh build
PROTOC=/tmp/protoc/bin/protoc cargo +1.97.0 build -p dsa-server
DSA_LISTEN_ADDR=127.0.0.1:18089 ./target/debug/dsa-server
```

> 说明：首次 `nsh test` 需要编译测试宿主（`nsh-base`/`nsh-ui` 等），机器内存约
> 11 GB 时并行编译会被 OOM 终止，使用 `CARGO_BUILD_JOBS=2` 可稳定完成，之后增量运行约 5 秒。

## 环境备注

- 必须使用 `cargo +1.97.0`；默认 stable 工具链异常。
- `full` 构建需 `PROTOC=/tmp/protoc/bin/protoc`。
- 默认构建 `cargo fmt --check` 存在格式差异，尚未执行自动格式化以避免大范围机械改动。

## 剩余风险与下一阶段

1. `quote` 的真实网络 smoke 只验证了 Tencent 一条路径；其余 18 个插件的真实凭据/协议
   回归仍依赖各源 Key 与网络可达性，单元与 fixture 已覆盖。
2. 任务队列、调度器、analysis/screening/portfolio/backtest 等业务域在阶段 3 实施。
3. 上游 143 条去重路由当前仅接入 health/auth/plugins/ui manifest/stocks 垂直链。
4. `DSA_ADMIN_AUTH_ENABLED=true` 时登录会话与桌面令牌门禁仍待阶段 1 的后续接线。
5. 业务页面（除数据中心外）仍为静态入口，阶段 5 接入 UiRegistry 驱动渲染。
