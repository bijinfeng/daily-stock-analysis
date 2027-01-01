# Jobs / analysis 终态一致性修复

## 范围与基线

- 分支：`fix/jobs-terminal-state-consistency`。
- 在独立 worktree 中，从 fetch 后的 `origin/main` 开始；基线 `b0a21a114a9d8c4cbdd350c9897c9dd8892b076e`。
- 交付前 main 已推进到 `ad90216feff9684bd5428189723033231686d0a1`；以普通 merge 合入，无冲突。该上游改动新增市场 freshness 迁移，本任务相对 main 仍不新增 schema。合并后的完整 Rust 验证重新执行。
- 只修复现有单进程协作式 jobs/analysis/market-review/portfolio 执行模型，不增加分布式队列、租约、状态枚举或 schema。

## 实际状态机与映射

```text
内存 JobQueue:
queued -> running -> succeeded | failed | cancelled | timed_out
            |
            +-- 重试 -> queued -> running（整个重试周期仍由同一个执行者持有）

SQLite dsa_jobs:
pending -> running -> completed | failed | cancelled | timed_out
pending/running --进程重启恢复--> failed + error_code=interrupted

API:
queued/pending -> pending
succeeded/completed -> completed
failed/timeout/timed_out -> failed
running/cancelled -> 原值
```

`interrupted` 是既有错误字段中的错误码，不是新增状态。`timeout` 是读取层兼容的旧拼写；当前队列和持久化超时写作 `timed_out`。

| 入口/阶段 | 写入与职责 | 读取/对外表现 |
| --- | --- | --- |
| `JobQueue::enqueue/run` | 原子认领；已有所有者或终态不能再次调度；重试保留所有权 | `get/list` 返回内存快照 |
| `JobQueue::cancel` | 取消 token；终态不被后续成功、失败或重试覆盖 | 取消返回值与保留的终态一致 |
| queue run guard | panic、abort、drop 将未完成执行置为 failed，并通知协作式子任务取消 | 不遗留内存 running |
| `JobQueue::fail` / durable arbitration | 基础设施故障使用 failed，而非伪装为用户取消；已有终态获胜者被保留 | running 写失败、取消后 panic 与 DB 终态一致 |
| 同步 analyze / market_review | 先检查 pending/running 持久化；业务执行只产生结果；独立监督者在超时 future 外写终态 | 完成响应必须已经持久化；请求断开不丢失 finalizer |
| portfolio submit/run | 复用同一监督和终态逻辑；保留 account/code/phase 活跃任务去重和 force 上下文 | 终态后显式重提获得新 ID，不重放旧 ID |
| terminal persistence | 拒绝写入或 affected rows != 1 都视为失败；保留待写终态并重试 | 持久化仍失败时返回 503，不伪造 completed，也不把已知终态返回为 running |
| Database owner / startup | 同一 Database owner 的所有适配器共享 queue、待写终态及 recovery-once 控制数据；事务恢复并检查是否仍有目标活跃行 | 第二适配器不误恢复活跃任务；静默忽略恢复写入时返回 503，失败初始化可重试；不重放 |
| status / list / flow / SSE | 在一致锁顺序下协调待写终态并读取 DB 快照；活跃 DB 行还核对已知的终态 queue，覆盖 finalizer 尚未登记的窗口 | 已知终态不能漏报为 200/running；必要时短暂 503。所有读取使用相同归一化；SSE 仍是一次快照加 done |

主要代码位置：

- `crates/dsa-service-storage/src/lib.rs`：不含金融概念的 owner-local 控制数据初始化；跨 clone 共享、失败可重试、无 runtime/DB 强引用环；没有 schema 变化。
- `crates/dsa-service-jobs/src/lib.rs`：状态、执行认领、终态仲裁、guard 和队列回归。
- `crates/dsa-service-analysis-api/src/portfolio_jobs.rs`：共享监督、持久化重试、恢复及 portfolio 去重。
- `crates/dsa-service-analysis-api/src/lib.rs`：同步执行入口、checked insert/update、按 owner 初始化和查询/SSE。
- `crates/dsa-service-analysis-api/src/lifecycle_tests.rs`：真实 handler / SQLite 生命周期测试。
- `crates/dsa-service-analysis-api/src/portfolio_jobs_tests.rs`：portfolio 原有契约和补充零行写入回归。

## 根因与修复

1. 同步 handler 原来把终态写入放在会被超时/取消丢弃的执行 future 中；外层只返回错误。现在由独立监督者在 worker 结束后统一持久化。
2. 原来的 running/completed/failed 写入错误被 `let _` 忽略，甚至会在 DB 仍为 running 时返回 completed。现在检查写入错误和受影响行数，并在读取前协调待写终态。
3. 队列缺少原子所有权与终态保护，允许同一 ID 并发或终态后再次执行；取消也可能被完成结果覆盖。现在拒绝重复调度并从最终保留的快照决定返回结果。
4. market-review 的部分错误分支持有 DB connection guard 时再次写任务状态，可发生互斥锁死锁。业务执行和终态写入分离后，不再持有旧连接写终态。
5. 重启恢复原来仅覆盖 portfolio；现在覆盖本模型拥有的同步分析/复盘任务，同时保留不相关任务。

## 独立终审与集中修复

完整终审发现并集中补齐了六项边界：共享 DB 的第二适配器误恢复活跃任务、恢复写入被静默忽略、running 写失败造成 queue Cancelled/DB Failed、协调与读取间隙、取消后 panic 被映射为 failed，以及终态 attempts 元数据变化。新增回归还覆盖跨适配器待写终态、并发首次初始化、恢复事务回滚/重试、owner 生命周期与无引用环，以及重试退避期间的所有权。

## TDD 红绿记录

原始 P1 的失败回归先于对应生产修复执行；初始 red 阶段不是最终测试失败。修复波次有两项适配器 fixture 的首轮设置存在缺陷，修正后在保留的 pre-fix 生产源码上回放确认红灯，再验证最终源码为绿；不将这两项描述为最初 fixture 已正确复现。

| 回归阶段 | 红灯 | 具体故障 |
| --- | --- | --- |
| 队列首轮 | 4 passed / 4 failed | 终态重执行、重复所有者、取消被成功覆盖、abort 后仍 Running |
| 同步 handler 首轮 | 0 passed / 7 failed | 超时/取消仍 running、完成写失败伪报完成、running/failed/insert 写失败、请求断开丢失终态 |
| market-review/恢复补充 | 9 passed / 11 failed | 同时覆盖两个同步入口、扩大恢复及已有 portfolio 契约 |
| 预取消返回映射 | 0 passed / 1 failed | Cancelled 被错误归类为不可运行 |
| terminal update 零行 | 0 passed / 1 failed | SQLite RAISE(IGNORE) 被误认为写入成功 |
| insert 零行 | 0 passed / 2 failed | 同步/portfolio 确认了未插入的任务 |
| adapter enablement | 0 passed / 1 failed | 同步 runtime 不得隐式开启 portfolio 提交入口 |
| interrupted token | 0 passed / 1 failed | guard 必须同时通知协作式子任务 |

初始 market-review 业务失败 fixture 还复现了旧代码的 DB 锁死锁；该次运行被停止，不计作通过。修复后的完整测试包含其失败路径并通过。

集中修复波次的红灯证据：`fix-1-corrected-red.log` 两项适配器断言失败；`fix-1-2-3-5-red.log` 覆盖恢复/基础设施/取消后 panic；`fix-1-3-4-red.log` 三项共享 owner/终态读取断言失败；`fix-3-retained-success-red.log` 一项保留终态失败；`fix-6-red.log` 复现取消后 attempts 从 1 变成 2。

定点复核还发现队列 Succeeded 但没有真实分析输出时可能伪造完成。新增三项测试覆盖七种场景，红灯分别为 HTTP 200/500 而非 503、真实结果被覆盖；单独移除 SQL 保护也复现 completed 被降回 running。修复后要求本次真实输出或已持久化的真实 completed 结果；缺失时返回 503，保留终态且不重跑，已有真实结果原样保留。独立定点复核确认 ADDRESSED，未发现本次改动引入新的 Important 问题。

最终 jobs 为 12 个测试；analysis 单元为 41 个；analysis HTTP 集成为 12 个；storage 单元 10 个、集成 2 个。新增生命周期回归使用真实 SQLite 和 handler，只控制外部 provider 的等待，不发起真实网络调用。超时测试使用暂停的 Tokio 时钟，不等待真实 30 秒。

原始红绿日志保留在本 worktree 的 `.superpowers/sdd/2027-01-01-jobs-terminal-state-consistency/`（git ignored）；这里记录可复现命令和结果，不将运行日志加入源码提交。

## 控制线程独立验证

所有命令均退出 0，以下 scoped 和独立 CI 命令之间存在测试重叠，不相加为独立用例总数。Rust 命令及 scoped rustfmt 在合入最新 main 后重新执行；本地 UI 命令在合入前执行，合入后的当前 head UI 仍由远程 CI 再验证。

| 命令 | 结果 |
| --- | --- |
| `cargo test -p dsa-service-jobs -p dsa-service-analysis-api -p dsa-service-storage -p dsa-service-portfolio-api -p analysis-core -p portfolio-core` | 130 passed，0 failure lines |
| `cargo test -p dsa-server --test portfolio_analysis_job` | 1 passed |
| `cargo test --workspace` | 630 passed，0 failed（合入最新 main 后；合入前 609） |
| `cargo test --manifest-path server/Cargo.toml` | 43 passed |
| `cargo test --manifest-path xtask/Cargo.toml` | 2 passed |
| `rustfmt --edition 2024 --config skip_children=true --check`，传入六个变更 Rust 源文件 | 通过 |
| `git diff --check` | 通过 |
| `nsh check` | 通过 |
| `nsh test` | 398/398 通过 |

基线完整 workspace 为 568 passed。保留既有 llm-core / screening-core 等编译警告；UI 有既有 signal 调试提示及 layout-only 提示，不将它们描述为无警告或真实截图验证。UI 命令生成的无关 native lockfile 变动已还原。与基线比较，最终 workspace 没有新增 warning heading。

全 workspace 格式检查未通过：修复线程核验了 149 个存在格式差异的文件，当时这些文件均与 HEAD 相同。没有将大范围既有格式清理纳入本 PR；一处仅被 rustfmt 重排的既有 integration 测试文件也已还原。这里的通过结论仅指六个变更 Rust 源文件的 scoped rustfmt，而非整个仓库格式干净。

## 边界与未覆盖项

- 取消仍是协作式：不能抢占阻塞函数，也不回滚已经完成的外部调用或 history 写入。
- 存储持续拒绝终态写入时，物理 DB 行可能保留旧值；服务保留待写终态并返回 503，存储恢复后查询会重试落库。若进程在此期间丢失，启动恢复标记 failed/interrupted，不声称能恢复尚未持久化的结果。
- 同一 Database owner 及其 clone 内共享控制数据。独立打开的 Database 对象或其他进程不协调；不提供跨进程 exactly-once、持久分布式调度或自动重放。终态后的显式新 ID 重提保留原有语义。
- 若竞争的通用 queue runner 已成功却没有分析结果，保留 Succeeded，但 POST/读取返回 503，不伪造结果或重跑旧 ID；有效 finalization 或重启恢复前可能持续不可用。
- SSE 没有改成实时流。未调用真实外部 provider，未进行真实渲染截图或生产故障注入。
- 普通 PR/合并须单独检查当前 head 的远程 CI 和 CLEAN/mergeable；提交与 PR/merge SHA 在交付回报中给出。
