# Rust + NSH 迁移调研

## 1. 结论与范围

本轮只调研，不迁移运行时代码。调研对象是上游仓库
`ZhuLinsen/daily_stock_analysis`，本机快照 commit 为
`8f94b807d926e3dad33c87e2d8608a53c8243ac1`（2026-12-27）。

核心结论：

1. 这个项目不是只需要替换前端，而是一个包含行情抓取、分析流水线、策略、
   组合、回测、Agent、通知、调度、Web API 和桌面包的全栈系统。
2. 可以用 Rust 重写，但应采用“纯 Rust NSH UI + 精简插件宿主 + 独立
   Axum/Tokio 服务端”的结构。NSH Web 的 Rust 代码运行在浏览器的
   WebAssembly 中，不能承载 SQLite、Tokio 后台线程、文件系统和原生调度器。
3. 桌面端可以去掉 Electron、Chromium、Python/PyInstaller、PyMiniRacer/V8 和
   wkhtmltopdf，显著减小安装包。代价是原 Electron 壳中的应用层逻辑（动态端口、
   健康检查、日志诊断、更新前备份 SQLite、失败恢复、分享图片）要在 Rust 中重建。
4. 最大风险不是 Rust 语法，而是金融数据源和分析结果的一致性：Baostock、
   Futu、飞书/钉钉/企微长连接 Bot 没有可依赖的官方 Rust SDK；TA-Lib、
   exchange-calendars、AkShare/efinance 的行为也不能不加验证地替换。
5. 目标架构采用插件优先：Core 只做插件宿主和基础设施，业务能力由可选插件提供。
   完整契约和 NSH 扩展边界见 [PLUGIN_ARCHITECTURE.md](./PLUGIN_ARCHITECTURE.md)。
6. MVP 使用编译期 Rust 插件，可按发行集编译裁剪并独立启用/禁用。NSH `.nshpkg`
   运行时扩展只支持 TSX/JS，纯 Rust root 无法直接使用；运行时插件作为独立演进
   阶段，不阻塞纯 Rust 主迁移。

环境基线：

- NSH `0.11.1`
- Rust `1.98.1`，Cargo `1.102.0`（huacnlee/cargo）
- Node `26.13.1`
- Linux GTK `4.24.1`
- 已安装目标：`x86_64-unknown-linux-gnu`
- 尚未安装 `wasm32-unknown-unknown`，Web Rust 构建前需要补齐

项目当前仍是安装 NSH skill 后建立的 TSX 设计基础，`nsh.json` 没有
`"rust"` 和 `"root"`。真正开始迁移时，应切换到纯 Rust NSH 模式，而不是混合模式：

```json
{
  "rust": ".",
  "root": "App"
}
```

纯 Rust NSH 模式不打包 QuickJS；UI 状态使用 `signal`、`Memo`、`effect`、
`#[component]`，组件直接使用官方 `nsh-ui`（`use nsh_ui::…`）和
`nsh-icon-lucide`，项目自己的 `ui/` 只保留产品组合、领域组件和组件库缺失的
少量控件。

## 2. 原项目工具与规模盘点

### 2.1 代码规模

按当前上游快照统计：

| 区域 | 规模 | 说明 |
| --- | ---: | --- |
| Python 应用目录 | 390 文件 / 255,646 行 | `api/`、`bot/`、`data_provider/`、`src/` |
| Python 非测试目录总量 | 412 文件 / 265,606 行 | 再加 `scripts/`、`evals/`、`.github/` |
| Python 测试 | 399 文件 | 位于 `tests/` |
| Web 前端 | 337 个 `.ts/.tsx` / 135,832 行 | `apps/dsa-web/src` |
| 桌面壳 | 11,697 行 `.js` | Electron 主进程、preload、脚本和测试 |
| API 路由声明 | 约 148 个 | 16 个 endpoint 模块 |
| SQLite 表 | 36 个 | 由 SQLAlchemy 模型声明 |
| 筛选策略 | 20 个 YAML | `strategies/*.yaml` |

主要 Python 第三方库的使用面：

- `pandas`：201 处导入，是数据层事实上的公共数据结构
- `requests`：99 处，`httpx`：30 处
- `fastapi`：95 处，`sqlalchemy`：65 处
- `numpy`、`TA-Lib`、`pydantic`、`exchange-calendars`、`schedule`

### 2.2 Python 后端

Web/API：

- FastAPI、Uvicorn、Starlette、Pydantic
- 16 个 endpoint 模块：analysis、history、stocks、data、portfolio、backtest、
  alerts、decision_signals、screening、intelligence、market_sentiment、
  agent、usage、system_config、auth、health
- SSE 任务进度、Agent 流式事件、认证中间件、错误处理和安全防护

存储与任务：

- SQLAlchemy 2 + SQLite，WAL、busy timeout、写重试、触发器、在线备份
- `TaskQueue`：线程池、队列、取消、事件订阅
- `RuntimeSchedulerService`：`schedule`、线程、`multiprocessing`/子进程隔离、
  超时、全局分析锁、SQLite 计划任务原子认领
- 历史报告、回测/后验评估、组合 FIFO lots/现金流水/公司行为/汇率/快照

分析能力：

- `StockAnalysisPipeline`
- 市场复盘、市场情绪、热点/新闻、行业和主题
- Decision Signals、反馈、后验统计、策略共识
- 20 个 YAML 策略的 Screening 引擎
- 多种报告模板、Markdown 报告、邮件卡片、分享图片

Agent 与 MCP：

- 多角色 Agent：technical、risk、intel、portfolio、decision
- 工具注册表、skill/strategy agent、deliberation、memory、SSE 事件
- Python `mcp` 的只读 stdio 服务

### 2.3 Web 前端 `apps/dsa-web`

- React 19、React Router 7、TypeScript 5.9、Vite 7
- Tailwind CSS 4、Zustand 5
- axios、react-markdown、remark-gfm、Recharts 3、lucide-react、next-themes
- Vitest、Testing Library、Playwright、ESLint

React 页面共 12 个：Home、Chat、Portfolio、Decision Signals、
Stock Screening、Data Center、Backtest、Alerts、Token Usage、Settings、
Login、NotFound。

页面之外还有 Shell/Sidebar、Command Palette、主题和中英文切换、
桌面更新提示、股票自动补全、Markdown 报告、任务 SSE、Run Flow 图、
分享图片以及大量设置和表单组件。

### 2.4 桌面端 `apps/dsa-desktop`

- Electron 31、electron-builder 24、electron-updater 6
- 启动 PyInstaller 冻结的 Python/FastAPI 后端
- 在 `8000-8100` 中动态选择本地端口
- 健康检查、启动失败页、日志目录、启动诊断复制
- 更新前 SQLite 在线备份、校验、恢复、失败时阻止继续写入
- 基于 BrowserWindow 截图的分享图片流程
- macOS/Windows 签名和安装包脚本

### 2.5 其他发布面

- 官网：Astro 7、Starlight、Tailwind 4、Wrangler
- Docker：多阶段构建，Node 构建 React，Python 3.11 bookworm 运行服务
- Compose：`analyzer` 和 `server` 共享 SQLite volume
- 部署：GitHub Actions 每日任务、Railway、systemd、本地 CLI

## 3. 推荐的目标架构

### 3.1 纯 Rust NSH + 原生服务端 + 插件宿主

```text
  desktop (native) ──▶┌────────────────────────────────────┐
  web (WASM) ────────▶│ NSH shell + UI plugin crates        │
                      │ pages / components / ui-api         │
                      └────────────────┬───────────────────┘
                                       │ HTTP / SSE / WebSocket
                      ┌────────────────▼───────────────────┐
                      │ dsa-plugin-host (axum + tokio)      │
                      │ lifecycle / config / jobs / events  │
                      │ storage / auth / API / UI registry  │
                      └──────┬───────────────┬─────────────┘
                             │               │
            ┌────────────────▼──────┐ ┌──────▼─────────────────┐
            │ market-core kernel    │ │ market providers       │
            │ provider contract     │ │ tushare / tencent /... │
            └────────────────┬──────┘ └──────┬─────────────────┘
                             │               │
            ┌────────────────▼───────────────▼─────────────────┐
            │ domain plugins: analysis / screening / portfolio │
            │ backtest / agent / alerts / reports              │
            └────────────────┬─────────────────────────────────┘
                             │
            ┌────────────────▼─────────────────────────────────┐
            │ LLM / search / notification kernels + adapters   │
            └──────────────────────────────────────────────────┘
```

NSH UI 不依赖 `tokio`、`sqlx`、`polars`、`reqwest` 等服务端 crate，只依赖轻量的
共享 DTO/模型和可跨原生/Web 的 API 客户端。服务端 crate 不依赖任何 NSH UI
crate。这样可以保证 WASM 构建不会误带入文件系统、线程和重型计算依赖。

插件架构的详细契约、权限、生命周期和 NSH 扩展边界见
[PLUGIN_ARCHITECTURE.md](./PLUGIN_ARCHITECTURE.md)。workspace 应围绕宿主和插件
组织，而不是围绕一个大型单体领域 crate：

```text
Cargo.toml
nsh.json
src/                          # NSH Rust UI：Shell、导航、通用 UI、composition root
crates/
  dsa-plugin-api/             # manifest、Plugin trait、capability、错误、版本
  dsa-plugin-host/            # 生命周期、registry、job/event/API/UI 组装
  dsa-service-{config,storage,jobs,events,http,security,api}/
  dsa-ui-api/                 # NSH 页面/导航/槽位贡献契约
  dsa-ui-kit/                 # NSH 组件封装和 theme token
plugins/
  market-core/                # 领域 kernel：provider trait、fallback、缓存
  market-tushare/             # provider 插件
  market-tencent/
  llm-core/
  llm-openai/
  notify-core/
  notify-feishu/
  analysis-core/
  screening/
  portfolio/
  backtest/
  alerts/
  agent/
  reports/
  ui-history/                 # 可选 UI 插件
  ui-portfolio/
```

Core 不承载股票业务模型。领域 kernel 也作为插件存在；每个行情源、LLM、搜索
provider、通知渠道、策略和页面都是可选插件。MVP 使用显式注册的编译期 Rust 插件，
由 Cargo feature 裁剪；不使用不稳定的 Rust 动态库 ABI。

### 3.2 插件运行模型

- **编译期 Rust 插件**：workspace crate 在 composition root 显式注册，随宿主链接。
  可单独启用/禁用和裁剪，修改 Rust 代码需要发布新应用。
- **NSH UI 插件**：纯 Rust 页面 crate 在编译期注册 `UiRegistry`。官方 Rust
  `nshm` 是构建期模块，不是用户运行时安装包。
- **运行时插件**：先只考虑服务端无界面能力，使用 WASM Component 或独立进程，贡献
  API、job、provider 和事件；它们不能在运行时注入原生 NSH 页面。
- **NSH `.nshpkg` 扩展限制**：官方扩展只承载 TSX/JS，不能携带 Rust；纯 Rust NSH
  root 也没有 Rust 侧 `Extensions.activate(api)`。如果未来要运行时安装 UI 扩展，
  必须单独决定是否接受 QuickJS 和混合模式。
- **不使用动态库插件**：无稳定 Rust ABI、无隔离、无法可靠卸载，也无法承载 NSH
  `impl IntoElement`。

插件必须声明 manifest、版本/API、能力、依赖、配置 schema 和贡献点。Core 只提供
插件宿主、配置、存储、任务、事件、网络、认证/审计、API/UI registry；禁用某个插件
时，宿主和其他插件仍必须能运行。各领域的 kernel 放在插件层，例如
`market-core` 定义 `MarketDataProvider`，行情源插件只实现 adapter。

### 3.3 目标运行方式

桌面：

- NSH Rust 原生应用直接渲染 UI，不再启动 Electron/BrowserWindow。
- 首期建议把服务端插件宿主作为 native 模块进程内启动在 `127.0.0.1` 的随机端口；
  它复用同一套 Axum router、宿主服务和已启用插件，UI 通过本地 HTTP/SSE/WS 调用。
- 若后续需要进程隔离或崩溃恢复，再把同一个二进制以子命令形式作为 sidecar
  启动。NSH 当前打包文档没有明确验证“附带额外服务端二进制”的流程，这一项需要
  在桌面打包冲刺中做原型。
- 本地绑定必须是 loopback，并保留随机端口、会话 cookie/本地令牌和健康证明，
  避免同机其他进程直接调用高权限 API。

Web：

- 浏览器只加载 NSH 打包出的 Rust WASM/JS 静态资源。
- 服务端独立部署 Axum/Tokio + SQLite；浏览器通过同源反向代理或明确配置的 API
  origin 访问。
- 认证继续使用 HttpOnly cookie，同时补齐 CORS/CSRF/SameSite 策略。

## 4. Python 工具到 Rust 的替换清单

下面是候选方案。除 NSH 自身 API 已在本机 crate 源码核对过外，第三方 crate 的
版本和 API 要在真正引入前锁定并做编译/行为验证；本环境的 crates.io 元数据查询
被 403，不能把候选 crate 当成已确认依赖。

### 4.1 运行时、Web API 与基础设施

| 原项目 | Rust 方案 | 备注 |
| --- | --- | --- |
| FastAPI / Starlette | `axum` + `tower` + `tower-http` | 路由、middleware、extractors |
| Uvicorn | `tokio` + `axum::serve` | 原生服务端运行 |
| Pydantic | `serde` + `serde_json` + `validator`/`garde` | 保留既有 JSON 字段名 |
| python-dotenv | `dotenvy` + `serde` | 先兼容现有 `.env` 变量名 |
| PyYAML | `serde_yaml_ng` | 兼容 20 个策略和 Agent skill YAML |
| requests / httpx | `reqwest`（rustls、socks、stream、multipart） | 原生服务端网络 |
| SSE | 服务端 Axum SSE；客户端 `eventsource-stream` 或自研解析 | UI 的 Web 流式方式需 spike |
| WebSocket | Axum WS 服务端；`tokio-tungstenite` 客户端 | 用于任务和长连接 Bot |
| tenacity | `backoff` / `tower::retry` / 显式指数退避 | 记录重试原因和次数 |
| logging | `tracing` + `tracing-subscriber` + `tracing-appender` | 替换日志脱敏规则要单测 |
| schedule | `tokio` timer + `tokio-cron-scheduler` 或自研 | 必须保留 SQLite 原子认领 |
| 线程池/进程任务 | `tokio` task + `Semaphore` + cancellation + `spawn_blocking` | CPU 任务不阻塞异步线程 |
| 子进程/本地 CLI | `tokio::process::Command` | 本地 LLM CLI、诊断命令 |
| fastapi-guard | `tower-governor` + 自研 IP allowlist middleware | 限流窗口、代理头信任需测试 |

认证可保留兼容性：

- PBKDF2-HMAC-SHA256 -> `pbkdf2` / `hmac` / `sha2` / `subtle`
- 可读取原 `.session_secret` 和 PBKDF2 密码 hash，避免强制用户重置密码
- HMAC session cookie 用 `hmac`、`sha2`、`cookie`/`axum-extra`
- 登录失败限流先保留内存实现，后续再做分布式存储

### 4.2 数据存储与分析

| 原项目 | Rust 方案 | 风险与策略 |
| --- | --- | --- |
| SQLAlchemy 2 + SQLite | `sqlx` SQLite | 第一版沿用旧表结构，新增 Rust migration 记录 |
| SQLite 在线备份 | `rusqlite` backup API 或 SQLite `VACUUM INTO` | 更新备份/恢复必须有完整性校验 |
| pandas | `polars` + 自定义 time-series 类型 | 只放服务端；先把核心 pipeline 迁完再处理边缘报表 |
| numpy | `ndarray` / `statrs` / 普通 f64 数组 | 数值边界和 NaN 语义要测试 |
| TA-Lib | `ta-rs`、`talib` 绑定或自行实现所需指标 | 先做 Wilder RSI 等 golden test，不能假设数值完全一致 |
| exchange-calendars | 自建交易日历 + 节假日数据表 | Rust 生态覆盖不足，不能盲用通用 crate |
| openpyxl | `calamine` 读取；导出用 `rust_xlsxwriter` | 保留合并单元格和日期格式 fixture |
| pypinyin | `pinyin` | 股票名称到代码的排序/匹配结果要回归 |
| json-repair | `json-repair` 或更保守的解析器 | 处理 LLM 输出，但不能默默接受错误数据 |
| Jinja2 | `minijinja` | 报告和邮件模板逐页对比 |
| markdown2 | 报告 HTML 可用 `pulldown-cmark`/`comrak`；NSH 内用 `nsh_base::TextView` 的 Markdown | 两个场景不要强行共用 DOM 实现 |
| newspaper3k + lxml | `reqwest` + `scraper`/`html5ever` + `readability`（需验证） | 新闻正文提取要先建站点 fixture |
| py_mini_racer | 删除 V8，改直接 HTTP/JSON 协议或 Rust 解码 | 这是桌面减重的关键；不能为了替换而保留 JS 引擎 |
| imgkit / wkhtmltoimage | 报告 view model -> SVG -> `resvg`/`usvg`/`tiny-skia` 栅格化 | 中文字体要随包提供或明确依赖系统字体 |

### 4.3 行情、财务和新闻数据源

原项目的数据源按 fallback 优先级组合。每个数据源应是独立插件，由 `market-core`
提供统一的 provider 注册、fallback、缓存和健康度；接口放在领域 contract/kernel，
不塞进插件宿主：

```rust
pub trait MarketDataProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> DataCapabilities;
    async fn quote(&self, code: &MarketCode) -> Result<Quote, ProviderError>;
    async fn history(&self, req: HistoryRequest) -> Result<PriceSeries, ProviderError>;
}
```

每个 adapter 插件返回统一类型、数据质量标记和可诊断错误；fallback 顺序、缓存和
源健康状态由 `market-core` 负责。关闭 Baostock 或 Futu 插件不会阻止其他 provider
和整个应用启动。

| 数据源 | Rust 迁移策略 | 备注 |
| --- | --- | --- |
| efinance / AkShare | `reqwest` 直接实现东财/Sina 等 HTTP adapter | 不移植 Python 爬虫包；逐接口验证，允许阶段性降级 |
| Tencent 行情 | 直接 HTTP client | 原项目已有 Tencent fetcher，优先直连 |
| Tushare | `reqwest` POST JSON 协议 | 保留 token 和限频配置 |
| pytdx | `rustdx` / `rustdx-complete` / `rust-tdx` 候选 | 必须校验二进制协议字段和复权数据 |
| Baostock | 暂无可信 Rust crate；先保留为缺口 | 可用 Tushare/TickFlow/Longbridge 替代，或第二阶段自研协议 |
| yfinance | `yahoo-finance` / `yfinance-rs` 候选，或直接 Yahoo chart API | 抓取接口变动频繁，必须有 fixture 和 fallback |
| Longbridge | 优先验证 `longbridge` Rust crate，或直接实现受支持的 HTTP/协议 adapter | 优先保留 OAuth token 缓存；引入前核对发布方和维护状态 |
| TickFlow | `tickflow` Rust crate | 核对原项目用到的 batch quote/klines/universes |
| Futu | 无官方 Rust SDK；非官方 `futu-rs` 等风险高 | 原项目主要只读持仓导入；首期用 IBKR Flex + CSV 替代，OpenD 协议后置 |
| AlphaVantage、Finnhub、HiThink、Miaoxiang、TickPlus、TWSE/TPEX | 直接 `reqwest` JSON adapter | 都是 HTTP 协议，重点是字段和错误码 |
| IBKR Flex | `reqwest` + `quick-xml` | 原项目本来也是 XML/HTTP |
| fxmacrodata public client | 先调研公开 HTTP 协议 | Python wheel 无 Rust 对应，属于可选工具 |

不应把“找不到官方 Rust SDK”的源伪装成已经可迁移。每个源都应有：

- 原项目请求样本和响应 fixture
- 字段映射 golden test
- 失败、限频、空数据和部分字段缺失测试
- 源健康度和降级行为

### 4.4 LLM、搜索与 Agent

原项目已经用原生 HTTPX + SSE 自己实现多 provider transport，因此没有必要把
LiteLLM 搬进 Rust。建议建立 `llm-core` 插件作为契约和路由 kernel，再把每个
provider 做成可选 adapter 插件：

- provider trait / transport 抽象
- OpenAI Chat/Responses、Anthropic、Gemini 等 wire protocol
- Azure/Vertex/Bedrock 的认证适配
- 多 Key 路由、限流、降级、流式、用量记录
- `reqwest` + SSE parser；Bedrock/Vertex 可评估官方 SDK 或纯签名实现
- token 估算用 `tiktoken`/`tiktoken-rs`，保留原项目 CJK fallback
- 本地 CLI 用 `tokio::process::Command`

搜索 API 无需专用 SDK：SerpAPI、Tavily、Bocha、Brave、MiniMax、SearXNG 都做成
`search-core` 下的 `reqwest` adapter 插件，保留查询超时、缓存和证据来源结构。

Agent 的 YAML、`SKILL.md`、工具 schema、trajectory 和 SSE 事件协议先按原格式
读取，不要同时重写提示词和协议。引入 `rmcp` 或自研 JSON-RPC stdio 前，确认只读
工具列表和资源 URI 的兼容性。

### 4.5 通知与 Bot

HTTP/webhook 类渠道作为独立 notification-channel 插件，由 `notify-core` 统一
模板、重试、去重和静默时段：

企业微信、飞书、Telegram、Discord webhook、Slack、钉钉、自定义 Webhook、
AstrBot、Gotify、Ntfy、Pushover、Pushplus、ServerChan3。

- 通用 HTTP：`reqwest`
- SMTP：`lettre`
- Discord bot：`serenity` / `poise`
- 飞书/DingTalk/WeCom WebSocket 长连接：没有官方 Rust SDK，使用
  `tokio-tungstenite` 按协议实现，或第一阶段只保留 webhook/HTTP
- 原项目的消息截断、Markdown 适配、静默时段、去重、失败重试和诊断文案属于行为
  契约，不能只替换发送函数

### 4.6 UI 与交互

完整的重设计方案、参考案例拆解、页面布局和组件复用规则见
[UI_REDESIGN.md](./UI_REDESIGN.md)。这次不沿用旧 React 页面，也不从零重造
按钮、菜单、表格和图表控件：

- 组件库使用官方 [`nsh-ui`](https://github.com/native-shell/nsh-ui) `0.2.0`：
  `Button`、`Field`、`Select`、`Combobox`、`Dialog`、`AlertDialog`、`Sheet`、
  `DropdownMenu`、`Command`、`Tabs`、`DataTable`、`Table`、`Card`、`Toast`、
  `ResizablePanelGroup` 等。它就是应用的 `ui` 层，不再复制组件或另造按钮。
- 图标使用官方 [`nsh-icon`](https://github.com/native-shell/nsh-icon) 的
  `nsh-icon-lucide` `0.2.6`：`icon(Lucide::…)` / `labeled_icon(...)`。只编译
  实际用到的图标，不把 emoji 或文字符号当图标。
- 已安装项目级 skill：`.agents/skills/nsh-ui/`（含 55 个组件/主题参考）和
  `.agents/skills/nsh-icon/`；新 UI 实现按这两个 skill 和 `nsh` skill 的规范。
- 主题通过 `theme.json` 的 seed / semantic / component token 驱动，不通过复制
  组件源码改外观；项目的 8px 圆角上限与 44px 触屏目标通过 token 固定。
- 主参考是 Longbridge Pro 的金融终端工作区；次参考是 Nex 的工具栏与标签页、
  Eta 的 Agent 任务与审批、VeloFiles 的完整桌面工作台和组件接入方式。

NSH Rust UI 可以直接利用：

- `nsh_ui` 的完整视觉组件（底层行为来自 `nsh_base`）
- `nsh_base::plot`：折线、面积、柱状、饼图、刻度、tooltip 和动画
- `canvas`：需要自定义图表或海报时使用
- `TextView`：Markdown 报告查看
- `nsh_base`：仅用于 `nsh-ui` 没有对应组件的缺口控件，不重复其已有控件

项目自己的 `components/` 层只保留组件库没有的产品组合、领域组件和少量缺口控件，
例如页面头、工具栏、空状态、行情行、K 线面板、报告查看器。
原 `src/ui/*.tsx` 迁移脚手架已删除；页面统一使用 `nsh-ui` / `nsh_ui`，
公共组合放在 `src/components/`。
现有 `DESIGN.md`、`theme.json`、`locales/app.yml` 与 `assets/icon.svg` 应作为 Rust
UI 的设计基础：保留语义 token、应用图标和文案资产，但按
[UI_REDESIGN.md](./UI_REDESIGN.md) 重构页面布局、组件组合和视觉层级。
旧的自绘 `assets/icons/*` 目录已删除，界面图标统一改用 `nsh-icon-lucide`。

UI 也按插件组织：Shell、登录、插件中心和 `ui-kit` 属于宿主；Home、History、
Portfolio、Screening、Backtest、Alerts、Data Center、Usage、Settings、Chat
是可裁剪的 UI 插件。UI 插件通过 `UiRegistry` 贡献导航项、页面和槽位，不直接修改
Shell；禁用插件时入口随之消失。UI 插件只依赖 DTO contract 和 API client，不能
引入服务端 crate。

迁移边界：

- React Router、Zustand、axios、Recharts、react-markdown 等 TSX 代码不直接
  翻译成 Rust 语法，而是按页面重新组织。
- 12 个页面分别落在 `src/pages/`，公共 shell、导航、状态和 API client 分层。
- Web 状态以 signal/global 为主；服务端数据不复制进多个局部 signal，所有请求走
  统一 client。
- 主题用 `theme.json` token；不在页面写原始色值。
- 中英文继续沿用现有 locale 文案，改为 NSH Rust 的 i18n API 前先核对当前版本。

UI 中两个需要先做技术验证的点：

1. `nsh_core::fetch` 返回完整响应体，不是流式响应。原项目任务进度和 Agent
   流式输出依赖 SSE；Web 端是否用 `web-sys::EventSource`、浏览器 Fetch stream，
   还是先降级为轮询，必须在实现 Chat/Run Flow 前做 spike。
2. 原项目的 Recharts 页面包含双轴、热力/时间线、响应式图表；NSH plot 的能力
   需要逐个图表对照，不能保证每个组件一一对应。

### 4.7 Electron 能力的 Rust/NSH 替换

| Electron 能力 | Rust/NSH 方案 | 状态 |
| --- | --- | --- |
| BrowserWindow + preload | NSH native 窗口和 Rust 组件 | 当前 Rust UI 文档支持；需做桌面原型验证 |
| 启动 Python/FastAPI | 同进程 native Axum 模块或 sidecar | 需做桌面打包原型 |
| 端口 8000-8100 | `TcpListener::bind(127.0.0.1:0)` 后读取实际端口 | 通用 Rust 能力 |
| 健康检查和证明 | `reqwest`/引擎 fetch + 随机健康 proof | 可移植，保留原测试 |
| 日志目录和诊断复制 | `tracing-appender` + 平台路径 + cloneboard/NSH clipboard | 可移植 |
| electron-updater | 官方 `nsh-updater` crate + 签名 manifest | 更新 install 已有；备份逻辑需自管 |
| 更新前 SQLite 备份/恢复 | `dsa-service-storage` 的在线备份、完整性检查、原子替换 | 需单独实现和测试 |
| 分享图片 | 服务端报告 SVG -> `resvg` PNG；UI 预览 | 替换 BrowserWindow 截图 |
| 升级安装目录/数据目录 | npm appId 与 NSH id 不同，需要迁移或导入 | 关键兼容问题 |

关于更新：已核对本机 NSH 源码，`nsh-updater` 提供签名清单校验、下载校验、
安装和重启；它明确不负责应用自己的 SQLite 备份和业务回滚。原 Electron
`main.js` 中约 11,000 行的启动、恢复、端口冲突和诊断逻辑不能因为换成 NSH
而全部删除，必须有选择地迁入 Rust 桌面模块。

## 5. 数据、配置和协议兼容策略

### 5.1 SQLite

- 不把 SQLAlchemy 的 ORM 结构照搬成 Rust 结构体；先把现有 schema 作为外部契约。
- 宿主 storage service 使用 `sqlx` 或 `rusqlite` 的 SQLite 驱动，直接读取旧数据库
  副本；插件只能通过带 namespace 的 repository/migration handle 访问。
- 先确认 36 张表的列、索引、触发器、WAL 和 `schema_migrations` 记录；迁移记录
  使用独立表，避免误判旧版本。
- 新版本首次启动必须做 integrity check、schema 版本核对和备份。
- 所有写入路径保持 `BEGIN IMMEDIATE`/事务、busy timeout、写重试和幂等键。
- 计划任务的原子认领必须继续放在 SQLite 中，不能只依赖进程内定时器。

### 5.2 配置与密钥

- 先兼容 `.env` 全部已有变量名，不要求用户一次性重写配置。
- 密钥不进日志；保留原项目的 URL/token 脱敏规则并补测试。
- 原子更新配置文件，避免容器 bind mount 下 `rename` 失败。
- OAuth token 缓存、Longbridge token 目录和 `.session_secret` 先流式迁移。

### 5.3 策略、Agent 和通知

- 20 个 `strategies/*.yaml`、Agent skill/strategy YAML、`SKILL.md` 保留原文件。
- 先移植解析器、校验器和数据模型，再移植规则执行；不要把策略内容硬编码进 Rust。
- JSON 字段、日期格式、空值、错误 code、SSE/WS 事件名按 API contract test 对齐。
- 现有 Web 的 camelCase 输出规则要明确由服务端统一，避免 Rust 和前端各自猜字段。

### 5.4 认证与数据目录

- 若要保持旧用户无感升级，应兼容 PBKDF2 hash 和 HMAC session cookie 格式。
- 每次修改高风险设置仍要求重新校验密码，保留原项目的 CSRF/session 防护。
- Electron 和 NSH 的 app id/数据目录不同。发布前必须确定：
  - 沿用旧数据目录并做首次启动导入，或
  - 提供一次性迁移向导，复制配置、SQLite、日志和 token，不原地破坏原数据。
- 当前 `nsh.json` 中的 `com.example.dailystockanalysis` 是占位值，正式发布前必须
  改成稳定 id；否则签名、数据目录和更新身份都会受影响。（历史记录：阶段 6 已改为
  `com.dailystockanalysis.app`。）

## 6. 分阶段迁移路线

### 阶段 0：基线冻结与兼容测试

在动 Rust 代码前，先把“行为”变成可重复的测试：

- 固定上游 commit，导出 API 路由表和 representative JSON fixtures。
- 保存测试用 SQLite 数据库副本、36 张表 schema、触发器和索引。
- 为价格/复权/指标/筛选/组合/回测/报告建立 golden fixtures。
- 记录 SSE 事件、通知 payload、LLM provider 请求和 fallback 顺序。
- 确定桌面/Web 的首发范围和“可暂不支持的 provider/Bot”清单。

### 阶段 1：插件宿主、契约与存储

- 初始化 Cargo workspace、`dsa-plugin-api`、`dsa-plugin-host`、各类 service 接口和
  `dsa-ui-api`。
- 实现插件 manifest、生命周期、依赖排序、capability、状态机、配置 schema、fake
  plugin 契约测试和 plugin-center。
- 实现配置加载、日志、SQLite 连接、migration、备份和旧库兼容读取。
- Core 暂不写任何股票业务逻辑。
- Axum 建立 `/api/health`、认证、错误格式、基础 middleware 和 OpenAPI/fixture
  测试。
- 先只读迁移历史、用户配置和股票基础数据，验证旧数据库可启动。

### 阶段 2：行情插件垂直切片和分析 kernel

- 先用 `market-core` + `market-tushare` + `history` + `ui-history` 打通第一条端到端
  插件链，验证注册、fallback、SQLite migration、API route、UI 导航和禁用/失败状态。
- 再把 Tencent、Longbridge、TickFlow 等实现为独立 adapter 插件。
- 建立 `analysis-core`、`screening-core` 等领域 kernel；移植技术指标、交易日历、
  20 个策略数据包和 golden test。
- 逐步移植组合 FIFO/现金流水/公司行为和回测；不要同时改业务规则。
- 明确 Baostock、Futu 是首期缺口还是后置工作包，不阻塞整体骨架。

### 阶段 3：业务插件、LLM、Agent 与通知

- 以插件迁入 history、portfolio、alerts、screening、backtest、decision signals、
  usage；宿主只挂载路由、认证和公共协议，不写业务 endpoint。
- 迁移任务队列、取消、SQLite 原子认领、调度器、SSE/WS。
- 以 `llm-core`、`search-core`、`agent-core` 插件迁移 provider transport、用量、
  tools/skills/strategy、流式事件和 MCP 只读入口；每个 provider 独立开关。
- HTTP webhook 通知先行，长连接 Bot 和后端专用 SDK 单列风险项。

### 阶段 4：纯 Rust NSH UI 插件化

- 把 `nsh.json` 切到纯 Rust 模式，建立 `Cargo.toml` 和 `src/lib.rs` 的最小 Shell。
- 建立 `UiRegistry`、导航、路由、插件状态/错误页；Shell 不直接 import 业务页面。
- 复用现有 `DESIGN.md`、`theme.json`、icons、locales。
- Login 和插件中心是宿主系统插件；先以 `ui-home`、`ui-history`、`ui-report` 完成
  第一条插件 UI 链，再做 Portfolio、Screening、Backtest、Alerts、Data Center、
  Usage、Settings、Chat 的 UI 插件。
- 先接 Rust API fixtures，再接真实服务；Web 端先解决认证、CORS、SSE 和 WASM
  构建。
- 每个页面用 `cargo test`/NSH headless 做交互测试，再做 light/dark 和桌面/移动
  截图验证。

### 阶段 5：桌面打包、更新与切换

- NSH 原生窗口替代 Electron；确定内嵌服务端还是 sidecar。
- 移除 Python/PyInstaller、PyMiniRacer/V8、wkhtmltopdf/Chromium 相关依赖。
- 重建动态端口、健康证明、启动诊断、日志、更新前备份和恢复。
- 增加 Electron -> NSH 的数据目录迁移/导入。
- 浏览器 Web 部署走静态 NSH bundle + 独立 Rust API；Docker 改成 Rust 多阶段
  构建（UI WASM -> server -> runtime）。
- 最后再删除旧 TSX 和 Python 参考实现，保留 golden test 直到迁移验收结束。

### 阶段 6：运行时第三方插件（可选）

- 插件契约稳定后，评估 Wasmtime Component Model/WASI 宿主或 stdio JSON-RPC 进程
  插件。
- 先只支持服务端无界面 provider/channel/job/API，不承诺运行时注入原生 NSH 页面。
- 补齐签名、权限、资源配额、升级、回滚和崩溃隔离测试后再开放第三方安装。
- 若产品确实需要运行时 UI 扩展，再单独评估 NSH `.nshpkg` 的 QuickJS 成本和同 VM
  信任模型，不把它作为纯 Rust 主包的隐含依赖。

## 7. 风险登记与验证优先级

按“必须先验证”的程度排序：

1. Web WASM 的运行时边界
   - UI 不能直接使用 `tokio`、`sqlx`、`std::fs`、`background`/`blocking`。
   - `nsh_core::fetch` 是整包响应；SSE/WS 的 Web 方案要先用一个小原型验证。
2. 桌面包是否容易携带服务端
   - 内嵌 Axum 与 sidecar 两种方案都要验证打包、启动、退出、升级和崩溃恢复。
3. 插件契约与裁剪
   - 插件是否有足够稳定的 manifest/capability/service/UI 边界；关闭任意插件后宿主
     和其他插件能否正常运行。
   - 编译期插件不是安全沙箱；第三方运行时插件必须另做 WASM/进程隔离。
   - NSH `.nshpkg` 扩展没有 Rust，且纯 Rust root 不能激活扩展；运行时 Rust UI
     插件目前没有 NSH 官方路径。
4. 金融数据源
   - Baostock 无可靠 Rust crate；Futu 无官方 Rust SDK；AkShare/efinance 接口
     易变；pytdx 需要协议级回归。
5. 分析与指标一致性
   - TA-Lib 数值、交易日历、时区/复权、pandas 的 groupby/resample/NaN 行为、
     FIFO 组合计算是最容易“编译通过但结果不同”的部分。
6. Agent 和通知行为
   - LLM 多 provider 的 SSE、重试、降级、用量统计；长连接 Bot 缺少 Rust 官方 SDK。
7. UI 数据密集页面
   - NSH plot/data_table 对原 Recharts 页面的覆盖、长报告性能、Web/桌面交互差异。
8. 升级和用户数据
   - Electron 到 NSH 的 app id、安装目录、数据目录和 updater 清单不是天然兼容。
9. 依赖版本和供应链
   - crates.io 元数据在当前环境不可查询；引入每个第三方 crate 前要在 CI 锁定版本、
     审查 license、做 fixture 测试。

## 8. 下一步建议

正式重写前先做一个短而纵向的 Rust/NSH 原型，验证五个最高风险假设：

1. `dsa-plugin-api` + `dsa-plugin-host` 能加载 fake plugin，支持禁用、失败和 fake
   UI contribution。
2. 宿主 storage service 能读取旧 SQLite 的只读副本，并验证插件 namespace migration。
3. Axum 宿主提供 `/api/health`、登录、一个插件历史报告接口和一个 SSE 进度接口。
4. 纯 Rust NSH 桌面应用能显示 Shell、登录页、插件状态页和一个历史页插件，不启动
   任何 JS VM 或 Python。
5. 同一个 Rust UI 可以打包到 Web；浏览器能完成登录、调用 API 和接收 SSE，
   并测量 WASM/静态资源的实际体积。

这个原型通过后，再冻结 crate 列表、拆分服务端业务模块，并按阶段 1 到 5 推进。
不建议先从 12 个 TSX 页面开始翻译，也不建议在未验证 SQLite/SSE/桌面打包之前一次性
重写全部后端。

## 9. 调研来源

- 上游项目：<https://github.com/ZhuLinsen/daily_stock_analysis>
- 本地参考快照：`/tmp/opencode/daily_stock_analysis_upstream`，commit
  `8f94b807d926e3dad33c87e2d8608a53c8243ac1`
- NSH 官方文档：<https://nsh.dev/zh-CN/docs/>
- NSH 扩展包、签名包和 nshm 能力边界：
  <https://nsh.dev/docs/extensions.md>、<https://nsh.dev/docs/nshpkg.md>、
  <https://nsh.dev/docs/nshm.md>
- NSH Rust 开发与项目结构（本机已安装的项目级 skill）：
  `.agents/skills/nsh/references/rust.md`
- NSH Rust UI 与测试：`.agents/skills/nsh/references/rust-ui.md`、
  `.agents/skills/nsh/references/rust-testing.md`
- NSH 平台、Web、打包与更新（本机 skill 与 NSH 0.11.1 crate 源码）：
  `.agents/skills/nsh/references/tooling.md`、
  `/tmp/opencode/nsh-docs/web.md`
- 原项目依赖与部署清单：`requirements.txt`、`pyproject.toml`、
  `apps/dsa-web/package.json`、`apps/dsa-desktop/package.json`、
  `docker/Dockerfile`、`docker/docker-compose.yml`
