# Agent 框架与 AG-UI / A2UI 协议调研评估

状态：调研完成，待用户确认选型后进入实施。
日期：2026-12-29。
范围：阶段 4 的 `agent-core` 与"策略问股"页面。原计划中的"Rust 手写
agent loop / orchestrator / 工具调度"部分作废，改为"成熟框架 + 协议层"。

## 1. 结论摘要

1. **Agent 运行时采用 Rig**（`rig-core` + `rig-agent`，MIT，0.47.x / 0.48-rc）。
   它把 agent loop、工具调用、流式、多轮状态机、hook、typed extraction、
   重试与状态序列化都做成库，不需要在 `dsa-core` 里手搓。
2. **前端-agent 协议采用 AG-UI 1.0**（`ag-ui-protocol/ag-ui`，MIT，规范已冻结
   并带 JSON Schema）。它事件流的粒度（run/step、text、tool call、state delta、
   reasoning）和本项目的"策略问股"页面需求一致。
3. **生成式界面采用 A2UI 1.0**，渲染直接复用
   [`yerlytech/a2ui-nsh`](https://github.com/yerlytech/a2ui-nsh)（Apache-2.0，
   `nsh 0.11.1`，A2UI 1.0，Basic Catalog 18/18 组件，零 npm 运行时依赖）。
4. **职责边界**：AG-UI 管"对话/事件"，A2UI 管"界面渲染"，MCP（`rmcp`）管
   "工具与资源"。三者叠加不冲突，是三条正交的协议层。
5. **"不使用现成框架"的两个选项都被否决**：Python ADK / LangGraph 会破坏
   "去掉 Python 运行时"的交付约束；自研 agent loop 正是用户否定的方案。

## 2. 候选 Agent 框架对比

| 框架 | 语言 | 许可 | 活跃度（2026-12） | 能力 | 与项目契合度 |
| --- | --- | --- | --- | --- | --- |
| **Rig** (`rig-core` / `rig-agent`) | Rust | MIT | 9.5k stars，`rig-core` 590 万下载，当天仍在提交 | provider 抽象、agent loop、工具、钩子、流式、可序列化 run state、typed extraction、MCP (`rig-rmcp`)、多个向量库 | **高**：纯 Rust 库，可整体链接进插件，不需要子进程/网络 |
| ADK-Rust (`adk-rust` 3.1) | Rust | Apache-2.0 | 822 stars，51 个 crate | 自主 agent、政策审批、预算上限、耐久运行、带签名审计 | 中：目标是"自主长时 agent harness"，体量和运行时模型明显大于本项目的问答场景 |
| Swiftide | Rust | Apache-2.0 | 8.7 万下载 | 任务图、流式 RAG、索引管道 | 中：强在向量检索管道，不是长对话 agent |
| LangGraph / Python ADK | Python | 混合 | 生态最大 | 图状态机、社区节点 | **低**：需要 Python 运行时/子进程，与"无 Python 依赖"冲突 |

选定 Rig 的理由：

- 项目已有 `dsa-plugin-api` / 宿主层，Rig 的 `AgentBuilder` + `AgentHook`
  可以作为一个 `agent-core` 插件内部实现，不侵入插件契约；
- Rig 的 `AgentRunner::run_stream` 产出的是结构化增量（文本、工具调用），
  正好映射为 AG-UI 事件，不需要自行解析原始 SSE；
- `rig-agent` 的 run state 是 sans-I/O 可序列化状态机，适合"会话持久化 +
  后台执行 + 断点续跑"；
- 0.47.x 稳定线上还带 `rig-core::client` 与多个 provider 适配；但项目已有
  `llm-core` 的 12+ provider 体系，**不替换 `llm-core`**，而是给 Rig 提供一个
  "本项目的 provider"适配器（实现 Rig 的 `CompletionModel` trait，内部转调
  `LlmRegistry`），这样：
  - 多 Key 轮询、限频、降级、用量记录（`UsageEvent`）继续由 `llm-core` 承担；
  - Rig 只使用它擅长的 agent 编排能力；
  - 禁用一个 LLM provider 插件时，Rig 侧仍走 `LlmRegistry` 的 fallback。
- 风险控制：Rig 处于 0.47/0.48-rc 快速迭代期。固定版本、`cargo vendor`
  或锁 `Cargo.lock`，并在 `agent-core` 内做特征测试。若 0.48 稳定前接口变动，
  适配层收敛在 `plugins/agent-core/src/rig_adapter.rs` 单个文件。

## 3. AG-UI 1.0

- 规范已冻结（1.0），有 JSON Schema，TS / Python / .NET SDK 由 schema 生成，
  0.x 客户端与 1.0 双向兼容。
- 传输：HTTP POST + SSE（标准形态），事件为带 `type` 判别字段的 JSON；
  另有 HTTP + Protobuf 传输。
- 事件族：Run/Step 生命周期、TextMessage、ToolCall（start/args/end/result）、
  StateSnapshot / StateDelta、MessagesSnapshot、Activity、Reasoning、Subagent、
  Raw/Custom。未知事件按规范应忽略。
- 用户侧动作：`RunAgentInput`（threadId / runId / messages / state /
  forwardedProps 等）驱动一次 run。
- Rust 生态：AG-UI 官方仓库 `sdks/community/rust` 有社区 `ag-ui-core` 与
  `ag-ui-client`，但 SDK 只有类型与流式读取，**没有官方 Rust 服务端**，
  且 TODO 里还有未完成项。因此 `agent-core` 自己实现"Rig 增量 → AG-UI 事件"
  的映射层（规模很小，工作量约 1 个模块 + 契约测试），前端侧按 AG-UI 1.0
  事件类型解析。
- 前端消费：现有 `src/api.ts` 的 `request()` 是请求-响应式，SSE 需要新增
  一个基于 `EventSource`（或 `fetch` + `ReadableStream`）的 `streamRun()`
  工具，放在 `src/api.ts` 单一入口，其它页面不直接碰网络。

## 4. A2UI 1.0 与 `a2ui-nsh`

- A2UI 1.0 规范：消息 envelope（`createSurface` / `updateComponents` /
  `updateDataModel` / `deleteSurface` / `callRendererFunction` /
  `agentFunctionResponse`），数据模型用 JSON Pointer 绑定，组件用邻接表
  描述，严格 schema（`additionalProperties: false`），扩展通过
  `metadata.extensions` 传递。
- 安全模型：agent 只能发"组件类型 + 属性数据"，不能发 HTML/CSS/JS；
  渲染器只渲染自己目录内的原生组件。这正好匹配金融数据场景（不允许模型
  把账户号、持仓细节渲染成任意代码）。
- `a2ui-nsh` 状态（已核对其仓库与文档）：
  - A2UI 1.0，`nsh 0.11.1`（与本项目同一版本线），`nsh check` / `nsh test`
    / Web(WASM) / TUI / macOS / iOS / Android 均已验证；
  - Apache-2.0，零 npm 运行时依赖，纯 TSX；
  - 18/18 Basic Catalog v1 组件（Text/Image/Icon/Row/Column/Card/Divider/
    List/Tabs/Modal/Button/TextField/CheckBox/ChoicePicker/DateTimeInput/
    Slider/Video/AudioPlayer），14 个标准函数 + `@index`；
  - 多 catalog 扩展缝：`CatalogRegistry` + `ComponentRegistry` 支持按
    `catalogId` 注册自定义组件，所以可以做一个
    `tech.dsa.stock/v1` catalog，把"K 线卡片、评分条、信号徽章、回测净值图"
    等封装为原生 A2UI 组件，而不用把整个页面改成生成式 UI；
  - 协议核心 `src/core/` 零 `nsh` 导入，边界清晰。
- 引入方式：`a2ui-nsh` 尚未发布到 crates.io/npm（GitHub 只有 v0.1.0 tag）。
  建议做法：**vendor 源码到 `vendor/a2ui-nsh/`**（保留 LICENSE 与版权头，
  记录来源 commit），作为本地依赖接入 TSX；并在 `nsh.json` 的
  `capabilities.host` 确认 `a2ui.*` 不被需要（我们只是 TSX 引入，不需要 host
  capability）。如果后续官方发布到包管理器，再切回依赖版本。

### 4.1 已完成的本地集成验证（2026-12-29）

`a2ui-nsh` 已经按上述方式 vendor 到 `vendor/a2ui-nsh/`（来源 commit
`29bb30b9c2248bfc1fa45199c9c3025985a0fef8`，仅保留 `src/` 产品源码与
LICENSE，见 `vendor/a2ui-nsh/README.md`）。实测结果：

- 上游仓库在 `nsh 0.11.1` 下 `nsh check` 无类型错误；`src/index.test.ts`
  6/6、`src/catalog/basic/Text.test.tsx` 5/5 通过；
- vendor 进本项目后，删除上游测试文件（它们引用了未随 `src/` 复制的
  `tests/fixtures`），`nsh check` 全项目无类型错误；
- 新增 `vendor/a2ui-nsh/smoke/` 冒烟入口：用 `A2uiStore`（strictMode）+
  `createBasicCatalogRegistry` + `A2uiSurface` 渲染一个 A2UI 1.0
  `createSurface`（Column + 绑定 `@path` 的 Text + caption），
  `nsh test` 通过；主项目测试 46/46 通过；
- 实现细节：Basic Catalog v1 的 `Text.variant` 只有 `caption` / `body`
  两个值，`heading` 会被 strict 校验拒绝（冒烟时已修正）。

结论：**可以直接使用，无需改写协议层**；自定义股票 catalog 与页面接入
按第 5 节架构实现。
- 本项目使用边界（重要）：
  - **不是全站生成式 UI**。固定的 12 个工作区页面继续用 `nsh-ui`；
  - A2UI 只用于"策略问股"对话内由 agent 动态生成的卡片/表单（例如
    条件选股结果卡、下单前确认表单、回测参数表单）；
  - A2UI surface 的组件目录必须是白名单，新增组件要经过
    `tech.dsa.stock/v1` 的 schema 审查。

## 5. 三协议叠加后的目标架构

```
TSX (策略问股页)
  ├─ 用户消息 ───────────────►  POST /api/v1/agent/chat/stream (AG-UI 1.0, SSE)
  │                                    │
  │                                    ▼
  │                             agent-core 插件
  │                              ├─ Rig AgentRunner (run/stream)
  │                              │    ├─ CompletionModel → 转调 llm-core
  │                              │    └─ 工具: ToolRegistry (只读数据/计算)
  │                              ├─ AG-UI 事件编码器 (Rig 增量 → AG-UI 事件)
  │                              ├─ A2UI surface 构造器 (按需发 updateComponents)
  │                              └─ 会话/预算/审计持久化
  │
  └─ AG-UI 事件解码 ──► 文本消息 │ 工具轨迹 │ A2UI 消息 → <A2uiSurface>
```

- AG-UI 的 `Activity` / `Custom` 事件承载 A2UI envelope：或者把 A2UI 消息
  作为 AG-UI `ACTIVITY_SNAPSHOT/DELTA` 的 payload（推荐，规范内建），
  或者用 `CUSTOM` 事件。首选 `ACTIVITY` 族，避免为自定义事件造新通道。
- 工具：`agent-core` 内置 `ToolRegistry`，工具实现仍放在各业务插件
  （`screening-core` / `market-core` / `backtest-core` 等），由它们在
  `Plugin` 初始化时向 `agent-core` 注册只读工具。禁止 agent 直接写库；
  写操作（下单、改配置）必须走"确认表单 + 显式 action"路径。
- 审计与预算：沿用 `llm-core` 的 `UsageEvent`；agent 层再加单次 run 的步数
  上限、工具调用次数上限、token 预算（Rig 侧 + 本项目护栏双重检查）。
- 持久化：`conversation_sessions` / `conversation_messages` 等表由
  `agent-core` 的 migration 建；A2UI surface 的状态（data model）可随消息
  存快照，用于重放/导出。

## 6. 对原计划的影响

| 原计划条目 | 调整后 |
| --- | --- |
| `agent-core`（自研 loop / orchestrator / tools / memory / mcp） | `agent-core` = Rig 适配 + AG-UI 编码 + A2UI 构造 + 工具注册 + 持久化/预算；不再自研 loop |
| 20 个内置策略 YAML | 保留。作为 Rig 的 prompt/skill 资源加载（`strategies/*.yaml`），不做成 agent 循环 |
| 多角色编排 | 用 Rig 的多 agent 能力；先做单 agent + 工具，多 agent 作为后续 |
| skills / tools / MCP | skills 仍用 YAML/SKILL.md；tools 走 `ToolRegistry`；MCP 用 `rmcp`（Rig 有 `rig-rmcp`） |
| SSE 先做 Web 原型 | 改为"AG-UI 1.0 事件流"，前端用 `streamRun()`；SSE 契约按 AG-UI 事件名 |
| UiRegistry 页面插件 | 不变。A2UI 是页面内的动态卡片，不替代页面贡献机制 |
| 阶段 5 UI 插件 / `.nshpkg` | 不变 |

## 7. 风险与待确认

1. **Rig 版本线**：0.48 仍是 rc。建议锁 0.47.x 稳定版；若接口差异大，
   用 git 依赖锁 commit，并在 `cargo deny` 里放行。
2. **Rig 的 provider 覆盖**：我们不依赖 Rig 的 provider 列表（只接
   `llm-core` 适配），所以 Rig 升级不会影响 provider 扩展。
3. **a2ui-nsh 供应链**：作者仓库只有 10 stars、0.1.0 版本。缓解办法：
   vendor 源码 + 固定 commit + 跑它自带的 conformance 作为回归的一部分；
   如果未来作者停更，协议核心是纯 TS，可自行维护。
4. **AG-UI Rust 社区 SDK 不成熟**：服务端编码器自实现（约 300 行 + 测试），
   不做社区 SDK 依赖；前端按 AG-UI 1.0 JSON Schema 验证事件。
5. **Bundle 体积**：Rig + a2ui-nsh 都是 Rust/TSX 编译进包，需在发布前量
   体积（ns h 的 `--report` / `nsh package` 产物），在阶段 6 的产物验收中
   记录。
   已实测的 vendor 体积：`vendor/a2ui-nsh/src` 2.9MB、233 个文件（不含测试），
   冒烟 bundle 约 562KB（未压缩，headless）。
6. **是否要 A2UI 生成的表单回写**：A2UI 的 action 是回传给 agent 的，需要
   定"哪些 action 允许直接执行、哪些必须用户确认"。建议默认只读；写操作
   一律走确认 + 后端权限检查。

## 8. 验证方式（实施后）

- 契约：AG-UI 事件流用 JSON Schema 校验（每种事件一个 fixture）；
- 回归：`a2ui-nsh` 上游 conformance + 本项目 Basic Catalog 冒烟；
- 数值：agent 工具调用的数据来自各业务插件 golden，不在 agent 层重算；
- 降级：禁用 `llm-core` / 任一 provider / `agent-core` 时返回
  `503 service_unavailable`，页面显示 `DisabledAlert`；
- 预算：单 run 步数/token 上限触发时发出明确的 AG-UI `RUN_ERROR` 事件；
- UI：`nsh check` / `nsh test`，1440×900 / 1280×820 / 960×720 与深色模式截图。
