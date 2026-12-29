# 插件架构设计

## 1. 目标

目标是重构为“精简宿主 + 可选功能插件”：

- 核心只包含插件运行时、基础设施服务和最小应用外壳。
- 行情、财务、新闻、分析、筛选、策略、组合、回测、告警、Agent、LLM、搜索、
  通知、报告及对应页面都以插件提供。
- 默认发行版可按需裁剪。缺少某个行情源、LLM 或通知渠道时，其余功能仍可启动。
- 插件可以独立启用、禁用、配置、诊断、迁移数据、升级和发布，而不是仅在目录层面
  按业务文件拆分。
- MVP 优先纯 Rust、无 JS VM、可做桌面减重。运行时安装第三方 Rust 插件单列演进
  阶段，不阻塞主迁移。

“核心精简”指宿主的信任边界和稳定契约精简，不意味着认证、权限、审计、存储、调度
和 UI 外壳也能随意卸载。这些服务必须由宿主控制，否则插件可以绕过系统约束。

## 2. NSH 扩展能力的边界

根据 NSH 0.11.1 官方文档和本机 crate 源码，需要区分三种机制。

### 2.1 Rust nshm 是构建期模块

Rust `nshm` 是普通 Rust crate，由 `nsh add` 写入 `nsh.json`/`nsh.lock`，构建时
链接到应用中，可向 Rust 和 TSX 提供组件、模块和类。它不是用户运行时安装、卸载的
插件；修改 Rust 代码必须重新构建应用。

### 2.2 NSH `.nshpkg` 扩展包只承载 TSX/JS

NSH 扩展包支持签名、运行时安装、升级、卸载、失败试用回滚，入口是 TSX 模块：

```tsx
export default function activate(api: HostApi) {
  api.addTool({ id: "word-count", page: WordCount });
}
```

宿主必须在 TSX 侧调用 `Extensions.activate(api)`。官方限制是：

- `.nshpkg` 只包含 JS/TSX、字节码、source map 和资源，不包含 Rust 或新的 Rust
  nshm。
- 扩展不能带自己的 `"rust"` 或 `"root"`，只能调用宿主已链接的
  `#[native_module]`。
- 扩展与宿主在同一个 VM 中运行，不是安全隔离，官方将其视为与宿主同等可信。
- 扩展共享宿主 reactive graph、上下文、组件和存储；运行时升级/卸载依赖其返回
  cleanup 函数。

更关键的是：**纯 Rust NSH root 不包含 QuickJS，也没有 Rust 侧
`Extensions.activate(api)` API。** Rust 应用可以增加 TSX 入口并从 TSX 激活扩展，
但这样会重新携带 QuickJS，不再是全平台无 JS VM 的纯 Rust 包。

因此，NSH 签名扩展包不能作为本项目“纯 Rust 插件架构”的基础。若未来需要可运行时
安装的 UI 扩展，必须另行接受 QuickJS 体积和同 VM 信任模型，作为独立产品分支。

### 2.3 Rust 插件宿主必须由项目设计

NSH 不提供 Rust 运行时插件 ABI。本项目将插件分为：

1. **MVP：编译期 Rust 插件**。workspace crate 通过稳定契约接入，最终链接进同一
   二进制；可以独立启用/禁用、配置和裁剪，但修改 Rust 需要重新构建。
2. **后续：服务端运行时插件**。以 WASM Component 或独立进程提供 API、任务、
   provider/channel 等无界面能力。
3. **可选分支：NSH TSX UI 扩展包**。若接受 QuickJS，可使用官方 `.nshpkg` 运行时
   安装 UI 扩展，并让 TSX 调用宿主 Rust `#[native_module]` 导出的能力。

## 3. 插件形态对比

| 形态 | Rust | 运行时安装 | 无 JS VM | 可贡献原生 NSH 页面 | 隔离 | 建议阶段 |
| --- | --- | --- | --- | --- | --- | --- |
| 编译期 Rust 插件 crate | 是 | 否，随宿主构建 | 是 | 是，编译期注册 | 同宿主信任 | MVP |
| 官方 Rust nshm | 是 | 否，属于构建依赖 | 是 | 是，编译期注册 | 同宿主信任 | 官方 UI 插件 |
| 服务端 WASM Component | 是 | 是 | 是 | 否，只提供 API/数据 | Wasm 沙箱与配额 | 第二阶段 |
| 独立进程 JSON-RPC 插件 | 任意 | 是 | 是 | 否，只提供 API/数据 | OS 进程隔离 | 第二阶段 |
| NSH `.nshpkg` 扩展 | 否，仅 TSX/JS | 是，官方签名/回滚 | 否，带 QuickJS | 是，TSX 页面 | 同 VM，非安全边界 | 可选分支 |
| 动态库 `libloading` | 是 | 技术上可 | 是 | 不适用 | 无稳定 ABI | 不采用 |

### 3.1 为什么不用 `libloading`

Rust 没有稳定 ABI，trait object、`Future`、泛型和 NSH `IntoElement` 跨动态库传递会
带来 ABI、分配器和 panic 策略不一致；卸载动态库还可能留下函数指针、任务和信号
引用。这个方案既不稳定，也不能可靠贡献 NSH UI，第一版明确拒绝。

### 3.2 运行时插件边界

WASM/进程插件适合无界面能力：行情 HTTP adapter、通知发送器、搜索 provider、
策略执行器等。它们可以声明 manifest、配置 schema、能力，并向宿主注册 API route、
job、事件订阅和 kernel extension。

它们不能在运行时向纯 Rust NSH 窗口注入 `impl IntoElement`。自定义页面后续只有两种
路径：作为编译期 UI 插件随应用构建，或用 NSH TSX 扩展包，前提是接受 QuickJS。

## 4. 总体架构

### 4.1 精简宿主 Core

Core 只包含插件宿主和通用基础设施：

```text
core/
  plugin-api/          插件 trait、manifest、capability、错误、版本
  plugin-host/         注册、依赖排序、生命周期、状态机
  service-config/      schema 配置、环境变量兼容、secret 引用
  service-storage/     SQLite pool、migration ledger、命名空间与事务
  service-jobs/        队列、取消、超时、重试、调度、持久化认领
  service-events/      版本化事件、订阅、限流
  service-http/        outbound HTTP、超时、代理、egress 策略
  service-security/    认证、授权、CSRF、审计、敏感信息脱敏
  service-api/         Axum 挂载、鉴权、错误协议、SSE/WS 基础设施
  ui-api/              页面/导航/槽位接口、状态与权限
  ui-kit/              NSH 组件封装和 theme token
  app-shell/           窗口、登录、设置、插件中心、错误状态
```

Core 只认识 `PluginId`、`PluginManifest`、`Capability`、`Service`、`Job`、
`Event`、`Route`、`Contribution` 等通用概念，不认识 `StockCode`、Tushare、持仓、
RSI、LLM provider 等金融概念。

Core 不应：

- 直接实现某个行情源、LLM、通知渠道或策略。
- 提供所有插件共享的巨大 `AppState`。
- 把所有内部数据库表暴露给插件。
- 允许插件启动不受宿主管理的永久线程。
- 把具体插件依赖写进 Core。

依赖方向只能是插件 -> Core。领域 kernel 必须是插件或 contract crate。

### 4.2 领域 Kernel 插件

为了保持 Core 精简，领域扩展点由 kernel 插件定义，其他插件向它注册实现。例如：

```text
market-contract       行情 DTO 和 MarketDataProvider trait
market-core           缓存、限频、fallback、数据质量、源健康度、provider registry
market-tushare        注册一个 MarketDataProvider
market-tencent        注册一个 MarketDataProvider
screening-core        依赖 market-core 的 provider registry
report-core           依赖分析结果的事件和报告 contract
```

同理可建立：

- `llm-core` 定义 `LlmProvider`、路由、降级和 usage；每个 provider 是插件。
- `search-core` 定义搜索请求、证据和缓存；各搜索 provider 是插件。
- `notify-core` 定义渠道注册、模板、重试、去重和静默时段；每渠道一个插件。
- `analysis-core` 定义分析步骤和结果协议；指标、筛选、策略包分别接入。
- 定时任务由宿主调度，具体任务由插件贡献。

Kernel 自身也是插件，遵循生命周期、配置和权限规则。只有当某个概念已经成为所有
插件都需要的基础设施时，才进入宿主 Core。

### 4.3 依赖方向

```text
                       ┌───────────────────────────────┐
                       │ dsa-plugin-api                │
                       │ manifest / lifecycle / caps   │
                       └───────────────┬───────────────┘
                                       │
                       ┌───────────────▼───────────────┐
                       │ dsa-plugin-host               │
                       │ services / registries / jobs  │
                       └───────┬───────────────┬───────┘
                               │               │
                  ┌────────────▼────┐   ┌──────▼────────────┐
                  │ market-core     │   │ notify-core       │
                  │ provider trait  │   │ channel trait     │
                  └───┬─────────┬───┘   └───┬──────────┬────┘
                      │         │           │          │
               ┌──────▼───┐ ┌───▼──────┐ ┌──▼─────┐ ┌──▼─────┐
               │ tushare  │ │ tencent  │ │ feishu │ │ email  │
               └──────────┘ └──────────┘ └────────┘ └────────┘
```

插件之间优先依赖 contract crate、宿主事件或 service handle，不直接依赖另一个插件的
实现 crate。只有明确需要同步强类型调用时才直接依赖 contract。

## 5. 插件 Manifest

每个插件提供不可变 manifest。编译期插件用 Rust 构造，运行时插件从包中读取同一
schema：

```toml
id = "market.tushare"
version = "0.1.0"
api = "1.0"
name = "Tushare"
description = "Tushare Pro market data provider"
requires = ["market-core@^0.1"]
provides = ["market.provider"]

capabilities = [
  "network.http:api.tushare.pro",
  "secret.read:tushare_token",
  "storage.own",
  "jobs.register",
  "events.publish:market.*",
]

config_schema = "schemas/tushare.schema.json"
default_enabled = false
```

- `id`：稳定 id；API、存储、日志和能力命名空间都使用它。
- `version`：插件自身 SemVer。
- `api`：插件 API 主次版本；major 变化表示不兼容。
- `requires`：其他插件/服务及版本范围。
- `provides`：贡献的能力和服务，用于依赖解析和能力检查。
- `capabilities`：宿主服务访问声明，默认拒绝。
- `config_schema`：设置页自动生成、校验和升级的基础。
- `default_enabled`：未配置时是否启用；外部 provider 默认可不启用。

## 6. Rust 插件契约

概念 trait 如下，具体异步 trait、错误和 NSH UI 类型在初始化 workspace 时定稿：

```rust
pub trait Plugin: Send + Sync + 'static {
    fn manifest(&self) -> &PluginManifest;

    fn init(&self, ctx: &mut PluginInitContext) -> Result<(), PluginError>;
    fn start(&self, ctx: PluginContext) -> BoxFuture<'static, Result<(), PluginError>>;
    fn stop(&self, ctx: PluginContext) -> BoxFuture<'static, Result<(), PluginError>>;
}
```

插件不是任意注册全局函数，而是通过 typed service 和 contribution registry 接入：

```rust
pub trait PluginInitContext {
    fn config(&mut self) -> &mut ConfigHandle;
    fn storage(&mut self) -> &mut StorageHandle;
    fn jobs(&mut self) -> &mut JobRegistry;
    fn events(&mut self) -> &mut EventBus;
    fn http(&mut self) -> &mut HttpClient;
    fn secrets(&mut self) -> &mut SecretHandle;
    fn routes(&mut self) -> &mut RouteRegistry;
    fn ui(&mut self) -> &mut UiRegistry;
}
```

真实 API 使用受限 handle/borrow，不暴露宿主内部结构。每个 handle 只能操作当前插件
被授权的范围和命名空间。

### 6.1 生命周期

1. 读取配置和插件状态，创建数据库连接和日志。
2. 收集编译期插件及后续运行时插件 manifest。
3. 校验 id、版本、API、依赖、能力和配置 schema。
4. 拓扑排序依赖，检测循环和缺失依赖。
5. 调用 `init` 注册 route、job、事件订阅、UI contribution 和 service。
6. 按依赖顺序 `start`，记录 running/degraded/failed。
7. 启动 HTTP/SSE/WS 和 UI；关闭时逆序 `stop`。

局部失败策略：

- 配置无效、依赖缺失或 `init` 失败：该插件 `failed`/`incompatible`，依赖者
  `disabled`，宿主继续运行。
- 异步 job/task panic：TaskSupervisor 捕获、记录并按策略重试。
- 编译期插件 native panic 仍可能终止进程；需要 PanicHook、诊断和重启策略，不能
  宣称它具备进程隔离。

### 6.2 依赖与扩展点

硬依赖用 `requires`，软依赖用事件。禁止循环依赖；可选 provider 不得成为其他插件的
硬依赖。

每个领域 kernel 拥有自己的注册表。例如 `market-core` 定义：

```rust
pub trait MarketDataProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> DataCapabilities;
    fn fetch_history<'a>(
        &'a self,
        req: HistoryRequest,
    ) -> BoxFuture<'a, Result<PriceSeries, ProviderError>>;
}
```

Provider 插件注册 `MarketDataProvider`，上层按配置、能力和健康度调用。Core 不需要
知道 provider 数量，也不需要为每个 provider 编写 `match`。

## 7. 宿主服务与边界

### 7.1 存储

宿主拥有唯一 SQLite pool 和 migration 机制，插件不能任意打开数据库文件。

- 每个插件有独立 migration ledger 和稳定 namespace。
- 跨插件不共享写事务；跨域一致性使用命令和事件/outbox。
- 只有 storage service 执行 SQL 和完整性检查，插件获取 repository handle。
- 旧项目 36 张表先按现有 schema 兼容读取；迁移到插件命名空间由迁移脚本负责。
- 运行时第三方插件第一版仅提供受控 KV/结构化存储 host function，不开放任意 SQL。

### 7.2 配置与密钥

- 每个插件使用 JSON Schema 定义设置，设置页根据 schema 生成。
- 配置值、secret 引用、插件状态分开存储；明文 secret 不进入日志。
- 旧 `.env` 变量由 `legacy-config` adapter 读取并映射到插件配置。
- 插件升级可有独立配置 migration。
- 只有宿主密钥服务能解密 secret；插件拿到受限值或签名请求 handle。

### 7.3 网络

插件使用宿主 `service-http`，不直接创建不受控 client：

- 统一超时、连接池、代理、TLS、重试和限频。
- egress host/path/method 白名单和 capability 检查。
- 敏感 URL/query/header 脱敏。
- 请求和响应大小限制。
- 测试时统一 stub/fixture 注入。

运行时插件的网络访问只能通过 host function，不能默认继承 OS 进程网络权限。

### 7.4 任务与事件

- 所有后台任务由 `JobRegistry` 注册，TaskSupervisor 管理取消、并发、超时、重试、
  状态和错误。
- 持久化定时任务继续使用 SQLite 原子认领，兼容旧 `analyzer`/`server` 双进程部署。
- 插件发布版本化事件，例如 `analysis.completed.v1`、`market.quote.updated.v1`。
- 事件包含 producer id、schema version、occurred_at 和 payload。
- 事件默认可丢、可重复；可靠投递使用 outbox/job，不把事件总线当分布式事务。

### 7.5 API 路由

插件路由统一挂在：

```text
/api/plugins/{plugin_id}/...
```

宿主负责认证、授权、CORS/CSRF、大小限制、审计、错误格式和 SSE/WS 连接。插件只
声明 route metadata 和 contract。插件间不通过猜测路径互调，需要协作用 service 或
事件。

### 7.6 UI 贡献

纯 Rust NSH UI 使用编译期贡献注册表：

```rust
pub struct UiContribution {
    pub plugin_id: PluginId,
    pub page_id: String,
    pub title_key: String,
    pub icon: String,
    pub permission: Option<String>,
    pub order: i32,
}
```

UI 插件 crate 在 NSH root 中把页面构造器注册到 `UiRegistry`：

- Shell/Sidebar 从 registry 生成导航。
- 根据 plugin enabled 状态决定注册/显示。
- 插件页面只从 `ui-kit` 取公共组件和 theme token。
- 禁用后入口消失；访问旧 URL 显示“插件已禁用/不可用”。
- 简单设置页由 schema 生成，复杂设置页作为 UI 插件构建。

UI 插件与服务端插件共享 contract crate，但 UI crate 不能依赖 `sqlx`、`tokio`、
`reqwest`、存储实现或服务端 kernel。它只依赖 DTO、API client 和可编译到 WASM 的
`nsh_core`/`nsh_base` 代码。

## 8. 首批插件拆分

第一批按“能力族 + 实现”拆分，避免每个函数都成为插件：

| 能力族 | Kernel/contract | Plugins |
| --- | --- | --- |
| 行情 | `market-contract`、`market-core` | tencent、tushare、longbridge、tickflow、yfinance、akshare/efinance adapter；baostock/futu 单列风险 |
| 财务/新闻/宏观 | `intelligence-contract` | alphavantage、finnhub、hithink、miaoxiang、tickplus、twse/tpex、fxmacrodata |
| 券商导入 | `broker-contract` | ibkr-flex、futu、csv |
| LLM | `llm-contract`、`llm-core` | openai、anthropic、gemini、azure、vertex、bedrock、cohere、ollama、local-cli、openai-compatible |
| 搜索 | `search-contract`、`search-core` | serpapi、tavily、bocha、brave、minimax、searxng |
| 通知 | `notify-core` | wecom、feishu、telegram、discord、slack、email、dingtalk、webhook、astrbot、gotify、ntfy、pushover、pushplus、serverchan3 |
| Bot/长连接 | `bot-contract` | feishu-stream、dingtalk-stream、wecom-aibot、discord-bot |
| 分析 | `analysis-core` | indicators、technical、market-review、sentiment、cross-asset、recommendation |
| 筛选/策略 | `screening-core` | screener、20 个策略数据包、quant-explorer |
| 组合 | `portfolio-core` | transactions、fifo-lots、cash-ledger、corporate-actions、fx、snapshots、imports |
| 回测/信号 | `backtest-core` | backtest、decision-signals、feedback、posterior-evaluation |
| 告警 | `alert-core` | alert-rules、indicators、worker、history |
| Agent/MCP | `agent-core` | tools、skills、strategies、deliberation、memory、mcp-readonly |
| 报告 | `report-core` | markdown-report、email-card、share-image、export |
| 调度/同步 | core jobs | scheduled-analysis、market-sync、portfolio-sync |
| UI | `ui-api`、`ui-kit` | shell/login/plugin-center + 各业务族 UI 插件 |

20 个 YAML 策略不必拆成 20 个 Rust crate。它们是策略数据包，由 `screening-core`
校验、启用和展示；需要新 Rust 因子时，再作为独立代码插件贡献 factor。

## 9. 构建裁剪与发行版

编译期插件在 composition root 显式注册，Cargo feature 控制编译：

```toml
[features]
default = ["ui-home", "market-tencent", "market-tushare"]
full = [
  "market-tushare", "market-tencent", "market-longbridge", "market-tickflow",
  "llm-openai", "llm-anthropic", "notify-feishu", "notify-email",
  "plugin-portfolio", "plugin-screening", "plugin-backtest",
]
```

不使用 `inventory` 自动扫描作为唯一发现方式：它会让链接器裁剪、构建顺序和诊断变
得不直观。显式 `register_builtin_plugins(&mut catalog)` 更容易测试、审计和裁剪。

发行集：

- `lite`：核心 UI、登录、插件管理和少量基础 provider。
- `standard`：常用 A 股、LLM、通知、History 和 Portfolio。
- `full`：原项目全部功能插件。
- `server`：无桌面 UI，仅 Axum 加所选插件。

UI 插件和 server 插件应成对配置，避免服务端有功能但没有 UI 入口，或页面调不到
服务。`nsh.json` 和 Cargo features 可由统一的 `plugin-set` 配置生成。

## 10. 运行时第三方插件后续方案

### 10.1 服务端 WASM Component

优先评估 Wasmtime Component Model 和 WASI 0.2：

- 插件实现固定 WIT world：`init`、`handle-request`、`run-job` 等。
- 宿主提供 host functions：`http-fetch`、`kv-get/set`、`secret`、`log`、
  `publish-event`。
- fuel、memory、time limit 做资源隔离；capability 在 host function 层强制检查。
- 插件更新有签名、版本、migration 和回滚。

限制：WASM 插件不能直接使用任意 C 库、原生线程或本地文件，TA-Lib、SQLite 原生扩展
等不适合直接 WASM 化；它只提供无界面服务端能力。

### 10.2 独立进程 JSON-RPC

需要原生依赖或语言无关能力的插件可使用 sidecar：

- manifest 声明 command、env、capability 和协议版本。
- stdio 上的 JSON-RPC 2.0，宿主负责启动、健康检查、超时、重启、取消、日志和资源
  限制。
- 插件提供 API handler、job handler、provider/channel，结果为 JSON DTO。
- 跨进程无法共享内存/事务，事件与时间线显式序列化。
- 不可信代码还需 OS 级沙箱；独立进程本身不等于安全隔离。

## 11. 权限模型

编译期官方插件与宿主同信任，仍需声明能力，用于审计和未来运行时复用：

```rust
pub enum Capability {
    StorageOwn,
    ConfigOwn,
    SecretRead(String),
    NetworkHttp { host: String, methods: Vec<String> },
    JobsRegister,
    EventsPublish(String),
    EventsSubscribe(String),
    ApiExpose,
    UiContribute,
}
```

- 默认拒绝，未知 capability 在构建/加载时失败。
- 插件不能读取另一个插件的 secret，除非宿主显式授权共享。
- 网络使用 host/path/method 规则。
- 插件不能绕过核心授权访问高权限系统 API。
- 运行时插件只能通过 host functions 访问外部世界。
- 插件中心显示 id、版本、来源、状态、能力和最近错误。

## 12. 插件中心

`plugin-center` 只管理宿主 API，不含业务逻辑：

- 列出 bundled/installed 插件、版本、API、来源、依赖和能力。
- 展示 `running`、`disabled`、`unconfigured`、`incompatible`、`degraded`、
  `failed` 及错误/日志入口。
- 启用/停用、编辑配置、触发重建任务。
- 编译期插件显示“随应用发布”；运行时安装包操作第二阶段提供。
- 插件页面可由 config schema 驱动。

配置保存采用原子流程：校验、写入版本化配置、通知重载；失败保留旧配置并显示错误。
需要重启的字段标注 `requires_restart`。

## 13. 迁移顺序

不能先把 26 万行代码搬进一个 plugin 就宣称完成。顺序应为：

1. 写宿主和契约：`plugin-api`、`plugin-host`、配置、存储、任务、事件、API/UI
   registry 和 fake plugin 生命周期测试。
2. 做第一条垂直链：`market-core` + `market-tushare` + `history` + `ui-history`，
   验证 provider 注册、fallback、SQLite migration、API route、UI 导航和失败状态。
3. 迁核心基础设施：旧 config、SQLite、auth、scheduler 作为 host services 或 system
   plugins，保证旧数据可读。
4. 逐域迁移：先 contract/kernel，再把现有代码改为 provider/adapter/strategy/
   feature 插件；旧模块保留到 golden test 通过。
5. 最后才评估运行时插件，不在 MVP 绑定动态插件市场。

每一步要求：插件关闭后宿主编译和启动不受影响；配置缺失显示 `unconfigured`；插件
失败不拖垮其他独立插件；有契约测试、golden fixtures 和版本兼容测试。

## 14. 避免过度拆分

- 每个指标、表单字段或内部 service 都做成插件，会带来大量 crate、manifest 和
  编译成本；先以“能力族 + adapter”为单位。
- 策略 YAML、报告模板作为数据包，不必每份写 Rust crate。
- 领域 kernel 保持在插件层，避免 Core 变成第二个单体。
- 插件不共享内部表，不通过 `AppState` 互调，不暴露私有类型为全局 API。
- UI 与服务端共享 DTO，不共享数据库 entity 和内部 model。

## 15. 待验证项

1. `dsa-plugin-api` 如何同时支持编译期 Rust UI 与未来 WASM/进程协议，而不让 Core
   依赖 NSH 或 Axum 的具体类型。
2. 一个插件能否贡献页面、导航和槽位，同时 UI crate 不引入 `tokio`/`sqlx`，保证
   Web WASM 体积。
3. 配置 schema、migration、secret 和热重载失败时能否回滚。
4. 共享 SQLite 连接下插件 namespace、事务边界和旧数据库迁移。
5. 每个 provider/channel/LLM 插件关闭时，宿主、UI、任务和通知是否仍能运行。
6. 是否接受 NSH `.nshpkg` 的 QuickJS 体积和同 VM 信任模型；这项应作为独立 ADR，
   不默认进入纯 Rust MVP。
