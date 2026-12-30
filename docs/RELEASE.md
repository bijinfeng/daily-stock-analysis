# 发布与自动更新流程

## 身份与版本

- 应用 ID：`com.dailystockanalysis.app`（`nsh.json` 的 `id`）。发布后不要更改 id，否则签名、数据目录和更新身份都会失效。
- 版本：每次发布递增 `nsh.json` 的 `version`（semver）与 `build`（整数，必须严格递增；宿主拒绝更旧的 build）。
- 更新源：`nsh.json` 的 `updater` 使用 GitHub Releases：
  - `github`: `bijinfeng/daily-stock-analysis`
  - `publicKey`: `keys/update.pub` 的**内容**（32 字节 Ed25519 公钥的 base64，不是文件路径）
- 客户端读取 `https://github.com/bijinfeng/daily-stock-analysis/releases/latest/download/latest.json`；draft / prerelease 不会提供给 updater。

## 签名密钥

```sh
nsh keygen keys/update
```

- `keys/update.secret` 是私钥：只保存在发布者本机 / CI Secrets 中，**绝不提交到仓库**（`keys/*.secret` 已加入 `.gitignore`）。
- `keys/update.pub` 是公钥：内容写入 `nsh.json` 的 `updater.publicKey` 并提交。
- 丢失私钥后旧客户端无法信任新清单：应使用新密钥并随新版本发布新的公钥。
- 密钥位置：`keys/update.secret`（与 `keys/update.pub` 同目录，均在仓库根目录的 `keys/` 下；`keys/update.secret` 仅本机保存，被 `.gitignore` 忽略，不会进入 git）。
- 写入 GitHub Secret `UPDATE_SIGNING_KEY`：

  ```sh
  base64 -w0 keys/update.secret
  ```

  复制输出（单行，无换行）作为 Secret 值；macOS 可用 `base64 -i keys/update.secret | tr -d '\n'`。

## GitHub Secrets

在仓库 Settings → Secrets and variables → Actions 添加：

| Secret | 说明 |
| --- | --- |
| `UPDATE_SIGNING_KEY` | 私钥的 base64 单行：`base64 -w0 keys/update.secret` |
| `MACOS_SIGNING_IDENTITY`（可选） | 例如 `Developer ID Application: Name (TEAMID)`；未设置时 macOS 使用 `--sign -` ad-hoc 签名（生产分发需要 Developer ID + notarization） |
| `MACOS_CERTIFICATE_P12_BASE64`（可选） | Developer ID 证书 `.p12` 的 base64 |
| `MACOS_CERTIFICATE_PASSWORD`（可选） | `.p12` 密码 |
| `MACOS_KEYCHAIN_PASSWORD`（可选） | CI 临时 keychain 密码 |

`GITHUB_TOKEN` 由 Actions 自动提供，无需手动添加。发布 GHCR 镜像需要仓库（或组织）允许 Actions 写入 Packages；发布 Release 需要 `contents: write`（workflow 已声明）。

## CI

`.github/workflows/ci.yml` 在 push / PR 到 `main` 时运行：

- **rust**：Rust 1.97.1 + cargo cache → `cargo test`、`(cd server && cargo test)`、`(cd xtask && cargo test)`。
- **ui**：安装 Linux 依赖（`libgtk-4-dev`、`libwebkit2gtk-4.1-dev`、`clang` 等）、Rust 1.97.1 + `wasm32-unknown-unknown`、`native-shell/setup-nsh@v1`（pin 0.11.1）→ `nsh check && nsh test`。

## 发版步骤

1. 修改 `nsh.json` 的 `version` 与 `build`（例如 `1.0.1` / `2`），提交并合并到 `main`。
2. 创建并推送 tag：

   ```sh
   git tag v1.0.1
   git push origin v1.0.1
   ```

3. `.github/workflows/release.yml` 自动执行：
   - `validate`：校验 tag（`vX.Y.Z`）与 `nsh.json` `version` 一致，并找出上一个版本 tag。
   - `desktop`（matrix：ubuntu/macos/windows）：`nsh package --target linux|macos|windows`；macOS 有签名 secrets 用 Developer ID，否则 `--sign -` ad-hoc。
   - `server`：`cargo build --release --locked -p dsa-server`（standard 档）+ `nsh package --target web`，打包 `dsa-server-<version>-linux-x86_64.tar.gz` 与 `dsa-web-<version>.tar.gz`。
   - `docker`：构建并推送 `ghcr.io/bijinfeng/daily-stock-analysis`（`latest`、semver 版本 tag、sha 短 tag，`DSA_FEATURES=standard`，`linux/amd64`）。
   - `release`：写入签名私钥，生成/读取 `CHANGES.md`（缺省用上一 tag 的 `git log`），下载上一版本归档并生成差分补丁，运行 `nsh update-manifest`，用 `gh` 创建 GitHub Release 并上传归档、补丁、`latest.json`、`latest.json.sig`、`notes*.md`。

也可在 Actions 页面手动触发 `workflow_dispatch`：可指定 `tag`（默认 `v<nsh.json version>`）与 `push`（是否推送 GHCR 镜像，默认否）。

## 差分更新（Smaller downloads）

`release` job 在生成清单前，先用 `gh release download <prev_tag> -p '<AppName>-<prev_version>-*' -D previous` 拉取上一版本归档，然后：

```sh
nsh update-manifest <本次 archives> \
  --previous previous/* \
  --notes CHANGES.md \
  --key keys/update.secret \
  --base-url https://github.com/bijinfeng/daily-stock-analysis/releases/download/<tag>
```

`nsh update-manifest` 为每个平台生成 zstd 补丁（`from-<prev_version>.patch`），与 `latest.json`、`latest.json.sig` 一起上传到 Release。首个 Release 没有上一版本时跳过 `--previous`。补丁生成在 Ubuntu runner 上执行，约 1 分钟/平台、内存峰值约 0.7GB。

本地手动生成清单示例：

```sh
nsh package --target linux
nsh update-manifest .nsh/out/* \
  --notes CHANGES.md \
  --key keys/update.secret \
  --base-url https://github.com/bijinfeng/daily-stock-analysis/releases/download/v1.0.0
```

## 回滚

- 不要复用或回退 `build` 编号：宿主拒绝旧 build。
- 回滚时发布一个更高 `build` 的修复版本（新 tag），或删除有问题 Release 的资产并重新发布正确版本。
- 不要删除仍被客户端用作差分的上一版本 Release 资产，否则 `--previous` 无法命中。

## 本地校验

```sh
nsh check
nsh test
```

## 限制

- 当前 release workflow 只构建 `standard` 主 Docker 镜像；`lite` / `full` 变体与独立 web/nginx 镜像尚未加入 matrix（可后续扩展 tag 后缀 `-lite`/`-full` 与 `ghcr.io/bijinfeng/daily-stock-analysis-web`）。
- GitHub Pages 自动部署未启用；Web 静态包目前作为 Release artifact / `dsa-web-<version>.tar.gz` 上传。
