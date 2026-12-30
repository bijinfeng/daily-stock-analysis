# 阶段 1 验收报告

## 状态

阶段 1 核心契约与基础设施已落地，当前为“可运行的宿主骨架 + 第一行情垂直链的
解析/fallback 契约”，不宣称 16 个行情源或 140 个路由已经完成。

## 已通过项

| 验收项 | 证据 |
| --- | --- |
| workspace 初始化 | `Cargo.toml` 包含 `crates/*`、`plugins/*`、`server`；`ext/dsa-native` 独立 workspace |
| 插件 manifest / capability / config schema | `crates/dsa-plugin-api` 编译与单元测试通过 |
| 生命周期 / 依赖拓扑 / 环检测 / 禁用 / 失败隔离 / 逆序停止 | `dsa-plugin-host` 5 项测试通过 |
| 配置加载 / 环境覆盖 / 敏感字段脱敏 | `dsa-service-config` 测试通过 |
| SQLite migration ledger / WAL / busy timeout / 备份恢复 / 完整性检查 | `dsa-service-storage` 2 项测试通过 |
| 任务队列取消 / 超时 / 重试 / 进度 | `dsa-service-jobs` 3 项测试通过 |
| 事件总线 | `dsa-service-events` 2 项测试通过 |
| 出站 HTTP 策略 / 限频 / fixture transport | `dsa-service-http` 3 项测试通过 |
| 认证兼容哈希 / 会话 / 限流 / Axum 中间件 / 健康检查 / 错误格式 | `dsa-service-security` 3 项 + `dsa-service-api` 3 项测试通过 |
| UI Registry 契约 | `dsa-ui-api` 测试通过 |
| 首条行情契约与 Tencent fixture | `market-core` 1 项 + `market-tencent` 3 项测试通过 |
| 进程内服务随机 loopback 端口 | `dsa-server` 测试通过 |
| NSH 混合模式桥接 | `ext/dsa-native` 3 项 Rust 测试通过；`nsh check` 通过 |
| TSX 界面基线 | `nsh test` 7 个页面测试 + 3 个 native Rust 测试全部通过 |
| release 服务端 / 真实 HTTP smoke | 约 2.4 MB；health/plugins/ui manifest/404 实测通过 |

## 尚未完成的阶段目标

- 16 个行情源中仅 Tencent 有可回归 fixture，其余 15 个待实现。
- 140 个 v1 路由中仅 health/auth/plugins/ui manifest 骨架已接入。
- 36 张表的业务迁移、20 个筛选策略、分析流水线、决策信号、组合、回测、
  告警、LLM/Agent、通知和 Bot 均待后续阶段。
- Web SSE/WS、桌面令牌与健康证明头、Docker、安装包、导入向导、裁剪发行版待做。

## 已知风险

1. 路由基线实际可枚举为 140 个 v1 + 3 个 app 级（去重 143），与计划摘要的
   148 不一致；已在 `PHASE_0_BASELINE.md` 记录。
2. `dsa-server` 的 `register_builtin_plugins` 目前只注册 `market-core` 和
   `market-tencent`，实时网络 transport 尚未接入，provider 失败时按设计返回错误。
3. 当前界面仍是静态工作台基线，业务数据与插件状态尚未接真实 API。
4. `nsh.json` 的正式 app id 仍为 `com.example.dailystockanalysis`，阶段 6 再替换。（历史记录：阶段 6 已替换为 `com.dailystockanalysis.app`。）
5. 原版 12 个页面包含 NotFound/Login；当前静态预览有 11 个工作区入口，插件中心
   以抽屉入口预留，尚未成为独立页面。

## 复现命令

```sh
cargo check --workspace --all-targets
cargo test --workspace
cargo test --manifest-path ext/dsa-native/Cargo.toml
nsh check
nsh test
cargo build --release -p dsa-server
DSA_LISTEN_ADDR=127.0.0.1:18089 target/release/dsa-server
```

阶段 1 记录的环境结果：`cargo check` 无编译错误；`cargo test --workspace`
共 36 项通过、0 失败；`nsh test` 共 10 项通过、0 失败。`rustfmt` 与
`clippy` 组件在当前 toolchain 中未安装，因此未运行 `cargo fmt --check` 和
`cargo clippy`，列为剩余检查项。


