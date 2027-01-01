# 持仓分析真实任务执行链

## 范围与基线

- 分支：`fix/portfolio-analysis-job`；独立 worktree，不修改共享 checkout。
- 执行 `git fetch origin main` 后基线：`359bfd7ce96b708be03bd96083ec95141eab989f`。
- 原始缺口：持仓分析 handler 校验持仓后只生成 UUID，返回 202/pending 和“已加入队列”，没有写 `dsa_jobs` 或调用执行器。旧测试仅断言响应字段。
- 未修改设置、提醒、信号或导入模块/行为。

## 实现与契约

- 持仓 handler 保留持仓/账户歧义/阶段校验，调用分析 adapter 提交真实任务。执行使用实际持仓的原始 symbol（保留交易所后缀），避免规范化 URL 符号导致缓存数据查不到。
- 新的 `PortfolioAnalysisJobs` 复用 `JobQueue`、`dsa_jobs`、实际 `execute_analysis` 和分析历史；持久插入成功后才 dispatch Tokio worker 并返回 202。
- 保留 `task_id`、`trace_id`、`status`、`message`、`analysis_phase`。增加 `duplicate`；状态查询/列表增加可选 `error_code`，不删除既有字段。
- 查询沿用 `GET /api/v1/analysis/status/{task_id}`、`GET /api/v1/analysis/tasks`、`GET /api/v1/analysis/tasks/{task_id}/flow`。不存在新的 `/analysis/tasks/{id}` 详情路由。
- 相同账户/实际 symbol/phase 的活跃任务在 SQLite 事务中去重。`force=true` 不并发复制已有活跃执行；终态后的再次提交始终新建任务。本实现没有完成结果缓存，force 不引入不存在的缓存刷新能力。
- 缺失/禁用 analysis plugin/service，或未附加 portfolio executor 时明确返回 503，不返回假任务。
- worker 在队列外持久化成功、执行失败、panic、超时、取消结果；超时 durable state 为 `timed_out`，沿用现有公开 `failed` 状态，并提供 `error_code=timed_out`。
- 状态写失败：开始执行前写失败会转为明确失败；终态写失败保留待落盘结果。查询/列表/flow/stream 或重提会重试；无法落盘时明确 503，不伪称仍在执行。存储恢复后再查询可完成持久化。
- server composition 启动时附加一个 executor。初始化时将本类型遗留 pending/running 标记 `failed/interrupted`，不影响其他类型任务，不伪称支持自动恢复执行。

## TDD 与验证证据

1. 基线命令：
   `cargo test --locked -p dsa-service-portfolio-api -p dsa-service-jobs -p portfolio-core -p dsa-service-analysis-api -p analysis-core`
   结果：67 项测试通过，0 失败（最初进度消息误写为 79；67 为日志逐套件合计）。
2. 第一轮 RED：
   `cargo test --locked -p dsa-service-portfolio-api position_analysis_accepts_held_symbol_and_rejects_unknown -- --nocapture`
   返回 101；持久任务计数实际 `0`，期望 `1`。未写实现前证明 UUID 不对应真实持久任务。
3. 第二轮 RED：
   `cargo test --locked -p dsa-service-portfolio-api position_analysis -- --nocapture`
   两项失败：持久计数 0/1；缺执行支持时实际 202、期望 503。
4. 初版 GREEN：相关 portfolio/jobs/analysis 命令通过；新增真实历史、并发去重、失败/panic、超时、排队/运行取消、重启中断测试通过。
5. 独立审查确认状态写失败可能留下永久 active 行，补测试后再运行：
   `cargo test --locked -p dsa-service-analysis-api portfolio_jobs -- --nocapture`
   结果 8 通过 / 2 失败：状态写失败用例等待终态超时；HTTP 状态投影没有超时 `error_code`（实际 Null、期望 timed_out）。同批 portfolio position tests 2/2 通过。
6. 修正后的 GREEN：
   `cargo test --offline -p dsa-service-analysis-api -p dsa-service-portfolio-api -p dsa-service-jobs -p portfolio-core -p analysis-core`
   结果 79 项通过 / 0 失败；包含 11 个 job lifecycle 测试。随后增加账户/phase/force 去重边界测试，纳入最终 workspace 验证。
7. 真实 server composition：
   `cargo test --locked -p dsa-server --test portfolio_analysis_job`
   结果 1/1 通过；通过生产 router 构建入口提交、查询完成、读取分析历史并检查数据库终态。
8. `git diff --check`：上述组合命令末尾通过；交付前再次执行。
9. 完整 `cargo test --locked --workspace`：连续两次均为 227 个 suite（含 doc tests），合计 542 通过 / 0 失败 / 0 ignored。最后一次包含四线程并发重复提交测试和真实 server composition 测试；`git diff --check` 同时通过。

一次中间 `--locked` 尝试因清理已不用的 uuid 依赖时 manifest/lock 尚未同步而未运行测试；随后用 `--offline` 同步本地依赖边，再恢复 locked 验证。没有降级/更换 registry 依赖版本。

## Cargo.lock 必要变化

只更新本地 package 的依赖边：portfolio API 依赖 analysis API；portfolio 测试直接使用 analysis-core/jobs；analysis API 使用已存在的 tracing 和 tempfile；移除 portfolio API 已不用的 uuid。无 registry package 版本/checksum 改变，无 schema migration。

## 覆盖和明确边界

- 覆盖临时数据库/文件数据库重开、真实确定性分析历史、带后缀 symbol 的缓存命中、现有 HTTP 查询/列表、并发重复提交、不同账户/phase、活跃 force、执行错误/panic、超时、排队/运行取消、完成后取消、重启中断、插入失败、执行前/终态写失败与存储恢复重试、生产 composition。
- 取消仅使用现有 `JobQueue` 内部接口；现有服务没有取消/恢复 HTTP 路由，此次不添加虚假的公开控制能力。
- 超时与取消是现有队列的协作式语义；不能硬杀同步 SQLite 工作或已经开始的 `spawn_blocking` provider 调用，也不能撤销已提交的历史记录/外部副作用。
- 不实现 durable queue claim、跨进程竞争、自动重放、exactly-once、shutdown drain。executor 初始化要求一个数据库只有一个活动 owner，且在接请求前执行一次。崩溃后的明确中断失败是恢复边界，不是自动恢复执行。
- `analysis_phase`/账户/force 被保留为任务上下文；现有确定性股票分析 pipeline 不支持 phase-aware 或账户成本驱动的算法，本次不冒称增加这些算法。
- 没有缓存行情时沿用 analysis-core 明确标注缺数据的确定性报告，不伪造行情。没有测试真实网络/LLM 凭据、真实持仓数据或 native UI；此次交付是后端执行链。
- 独立初审确认的持久状态写失败问题已通过失败用例复现并修正；后续静态复核未发现实质性剩余缺陷。静态复核没有替代上述实际测试。
- 尚未单独组合测试“running 和所有终态写同时被拒绝”、通过重提而非查询触发待落盘重试，以及 list/stream/flow 各自的存储失败分支；这些路径共用已测试的 reconcile helper。跨进程并发不在现有基础设施支持范围。
- 既有 warnings（llm-core、screening-core、agent-core、market API、search-searxng 等）未在本范围顺手修改。
