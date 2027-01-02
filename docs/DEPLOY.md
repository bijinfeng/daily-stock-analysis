# 部署与裁剪发行（Stage 6）

本文覆盖三种交付形态：单机服务端二进制（`lite` / `standard` / `full` 三档裁剪）、
Web 静态包，以及 Docker / Docker Compose 部署。

## 1. 裁剪发行版（Cargo feature tiers）

`dsa-server` 默认启用 `standard`。未启用的插件不会编译进二进制；内核
（`market-core`、`notify-core`、`llm-core`、`search-core`、`bot-core`、
`analysis-core`、`backtest-core`、`alert-core`、`portfolio-core`、
`screening-core`、`decision-signals-core`、`usage-core`、`import-core` 等）始终编译。

| 档位 | 构建命令 | 包含内容 |
| --- | --- | --- |
| `lite` | `just build-server-lite`（等价于 `cargo build --release -p dsa-server --no-default-features --features lite`） | 行情 `market-tencent`；LLM `llm-ollama`、`llm-local-cli`；其余插件全部裁剪 |
| `standard`（默认） | `just build-server`（`cargo build --release -p dsa-server`） | `lite` + 其余标准行情源（sina、eastmoney、stooq、finnhub、alphavantage、tickplus、tushare、hithink、miaoxiang、tw-institutional、akshare、efinance、yfinance、tickflow）+ 16 个通知渠道 + 全部 LLM provider + 7 个搜索 provider + 4 个 Bot 平台（feishu-stream、dingtalk、wecom-aibot、discord）+ `agent-core` |
| `full` | `just build-server-full`（`PROTOC=/path/to/protoc cargo build --release -p dsa-server --features full`） | `standard` + `market-longbridge`、`market-baostock`、`market-pytdx`、`market-futu`（`futu-client` 生成 protobuf 绑定，需要 `protoc`） |

直接验证三档编译：

```sh
cargo check -p dsa-server --no-default-features --features lite
cargo check -p dsa-server                        # standard（默认）
PROTOC=/tmp/protoc/bin/protoc cargo check -p dsa-server --features full
```

实际启用的 feature 列表以 `server/Cargo.toml` 的 `[features]` 为准。运行时
`/api/health` 与插件状态接口会反映当前编译进来的插件集合。

## 2. 服务端运行

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `DSA_LISTEN_ADDR` | `127.0.0.1:8000` | 监听地址；容器内设为 `0.0.0.0:8000` |
| `DSA_DATABASE_PATH` | 未设置（内存库） | SQLite 文件路径；生产环境指向持久卷，如 `/data/dsa.db` |
| `DSA_ADMIN_AUTH_ENABLED` | `false` | 设为 `true` 开启管理端登录与会话校验 |
| `DSA_ADMIN_PASSWORD` | 空 | 可选，启动时作为初始管理员密码凭据；未设置时可在认证设置页首次设置密码 |
| `RUST_LOG` | `info` | tracing 日志级别 |
| 各 provider 凭据 | 空 | 见 `docs/baseline/catalog.json` 与各插件 `from_env()`；未配置的 provider 保持禁用/未配置状态 |

```sh
just server
# 或
DSA_LISTEN_ADDR=0.0.0.0:8000 DSA_DATABASE_PATH=/var/lib/dsa/dsa.db \
  ./target/release/dsa-server
```

健康检查：`GET /api/health`（无需认证）。数据库文件所在目录需要写权限，
SQLite 以 WAL 模式运行。

## 3. Web 静态包

服务端不直接托管 SPA 静态文件（`route_inventory` 将 `/`、`/assets/...`、
`/{full_path}` 视为 Web 包路由）。前端通过 nsh 产出静态站点，与 API 同源反代或
独立托管：

```sh
just build-web      # nsh build（类型检查 + 构建）
just package-web    # nsh package --target web → .nsh/out/Daily Stock Analysis/
```

产物为 `index.html` + 按内容命名的静态资源，可直接放到任意静态服务器 / CDN。
部署挂载路径必须在打包前通过 `nsh.json` 的 `web.base` 配置（保留末尾 `/`）：
默认根部署为 `/`；部署到 `/console/` 时改为 `/console/` 后重新打包，并将产物托管在该路径。
静态服务器的 history 回退也须指向同一挂载路径的 `index.html`
（根部署为 `/index.html`，子路径部署为 `/console/index.html`），且不重写真实静态资源。
`web-host.js` 将该可信配置传入启动参数 `deploymentBase`，使导航和登录返回保持在部署内；
不会把请求中的未知页面路径、query 或 hash 当作部署路径。仅把根部署的包复制到子目录并不够。
部署路径回归测试：`node --experimental-vm-modules --test tests/web-bootstrap.test.mjs`；
它运行实际打包生成的 bootstrap、生产 host 和编译后的 router，渲染/WASM 使用替身。

API 地址通过 `DSA_API_BASE` 在构建期指定；同源部署时由反向代理把 `/api/` 转发到
`dsa-server`（见 `deploy/nginx.conf` 与 `docker-compose.yml`）。

## 4. Docker

`Dockerfile` 为多阶段构建：

- **builder**：`rust:1.97.1-slim-bookworm`（与 `justfile` 的 `toolchain` 一致），安装 `build-essential`（bundled SQLite 需要
  C 编译器）与 `protobuf-compiler`（`full` 档的 Futu 客户端需要 `protoc`），
  通过 `ARG DSA_FEATURES=lite|standard|full` 选择裁剪档位，`cargo build --release --locked -p dsa-server`。
- **runtime**：`debian:bookworm-slim`，仅含 `ca-certificates`、`curl` 与
  `/usr/local/bin/dsa-server`；以非 root 用户 `dsa`（uid 10001）运行，
  `DSA_LISTEN_ADDR=0.0.0.0:8000`、`DSA_DATABASE_PATH=/data/dsa.db`，
  声明 `VOLUME /data`、`EXPOSE 8000`，并用
  `HEALTHCHECK` 探测 `http://127.0.0.1:8000/api/health`。

```sh
# 构建某一档位镜像
just docker-build standard          # 或 lite / full
docker build --build-arg DSA_FEATURES=lite -t dsa-server:lite .

# 运行 API（SQLite 持久化到命名卷）
docker run --rm -p 8000:8000 -v dsa-data:/data dsa-server:standard
```

### Docker Compose（API + Web 静态包）

`docker-compose.yml` 包含两个服务：

- `api`：由本仓库 `Dockerfile` 构建，`DSA_FEATURES` 默认 `standard`（可用环境变量
  覆盖为 `lite` / `full`），数据库卷 `dsa-data` 挂载到 `/data`，通过 Docker
  `HEALTHCHECK` 就绪。
- `web`：`nginx:1.27-alpine`，将 `./.nsh/out/Daily Stock Analysis` 挂载为站点根目录，并由
  `deploy/nginx.conf` 提供 SPA history 回退（`try_files ... /index.html`）和
  `/api/` 反向代理（关闭缓冲以支持 SSE 流）。默认映射
  `${DSA_WEB_PORT:-8080}:80`。

```sh
just package-web                    # 先生成 .nsh/out/Daily Stock Analysis/ 静态包
just docker-up                      # docker compose up --build
# 浏览器打开 http://127.0.0.1:8080 ，API 走同源 /api/
```

构建镜像需要网络拉取基础镜像与 crates.io 依赖（仓库未 vendoring）。
`full` 档已在 builder 中预装 `protoc`，无需额外挂载。

### GHCR 发布镜像

`.github/workflows/release.yml` 在推送 `v*` tag（或手动触发并勾选 push）时构建并推送标准镜像：

```sh
docker pull ghcr.io/bijinfeng/daily-stock-analysis:latest
docker run --rm -p 8000:8000 -v dsa-data:/data \
  -e DSA_ADMIN_AUTH_ENABLED=true \
  ghcr.io/bijinfeng/daily-stock-analysis:latest
# GET http://127.0.0.1:8000/api/health
```

镜像 tag：`latest`、semver 版本（如 `1.0.0`）、git sha 短 tag。默认 `DSA_FEATURES=standard`、`linux/amd64`。
当前 workflow 未发布 `lite` / `full` 变体镜像与独立 web/nginx 镜像；本地仍可用 `just docker-build lite|full` 构建。
私有 GHCR 镜像需要 `docker login ghcr.io`（用户名 + PAT）；首次发布后需在仓库 Packages 设置中确认包可见性/权限。

### 桌面端连接服务端

桌面客户端（Windows/macOS/Linux）启动时会通过 `dsa-native` 的 `EmbeddedServer` 在进程内自动启动 `dsa-server`（随机本地端口，SQLite 数据保存在应用数据目录的 `dsa.db`），**无需用户手动运行 `dsa-server`**；默认连接内嵌服务端，仍可在客户端「设置 → 服务器连接」改为远程/局域网服务器。需要独立服务端时的三种方式：

1. **下载 Release 服务端包**：`dsa-server-<version>-linux-x86_64.tar.gz`、`dsa-server-<version>-macos-aarch64.tar.gz`、`dsa-server-<version>-windows-x86_64.zip`，解压后运行 `dsa-server`（Windows 为 `dsa-server.exe`）。标准 `standard` 档构建不需要 `protoc`。
2. **Docker 镜像**：`ghcr.io/bijinfeng/daily-stock-analysis:latest`（见上文 GHCR 发布镜像）。
3. **远程/局域网服务器**：服务端监听 `0.0.0.0:8000`，客户端在「设置 → 服务器连接」填 `http://<host>:8000`。

Windows 桌面安装包：Release 资产 `Daily Stock Analysis-setup.exe`（Inno Setup 6 生成；安装到当前用户，无需管理员权限）。macOS 桌面包使用 ad-hoc 签名时首次打开需右键 → 打开，或 `xattr -dr com.apple.quarantine "/Applications/Daily Stock Analysis.app"`；正式分发需要 Developer ID 签名与 notarization。

## 5. 验证记录与限制

- `cargo check` 三档（`lite` / `standard` / `full`）均通过；`just build-server-lite`
  与 `just build-server` 的 release 构建通过；`just build-server-full` 保留配方，
  其 `cargo check --features full` 在提供 `PROTOC` 时通过。
- `nsh package --target web` 产出静态站点到 `.nsh/out/Daily Stock Analysis/`
  （`.nsh/` 已在 `.gitignore` 中）。
- `docker compose config -q` 通过；`deploy/nginx.conf` 通过 `nginx -t`。
- 本环境 Docker Hub / 镜像站不可达，`docker build` 未能完成完整镜像构建与
  `/api/health` 容器冒烟测试：构建阶段可进入 `cargo build`（使用本地 1.97.1
  基础镜像验证了 Dockerfile 步骤），并据此把默认 builder 固定为
  `rust:1.97.1-slim-bookworm`（`rig-* 0.47.2` 要求 rustc ≥ 1.97.1）。完整镜像
  构建需在可拉取基础镜像与 crates.io 的环境中执行 `just docker-build`。
- 真实外部行情 / LLM / 搜索 / Bot 凭据不在镜像内预置，运行时通过环境变量注入；
  未配置凭据的 provider 会保持禁用或返回 `503 service_unavailable`。
- 镜像默认只运行 API 服务；SPA 由 `web` 服务或外部静态托管提供。
