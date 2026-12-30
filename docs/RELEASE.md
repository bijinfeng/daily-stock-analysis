# 发布与自动更新流程

## 身份与版本

- 应用 ID：`com.dailystockanalysis.app`（`nsh.json` 的 `id`）。发布后不要更改 id，否则签名、数据目录和更新身份都会失效。
- 版本：每次发布递增 `nsh.json` 的 `version`（semver）与 `build`（整数，必须严格递增；宿主拒绝更旧的 build）。
- 更新 feed：`nsh.json` 的 `updater` 指向自托管更新源：
  - `url`: `https://updates.dailystockanalysis.app/latest.json`
  - `publicKey`: `keys/update.pub`

## 签名密钥

```sh
nsh keygen keys/update
```

- `keys/update.secret` 是私钥：只保存在发布者/CI 密钥库中，**绝不提交到仓库**（已加入 `.gitignore`）。
- `keys/update.pub` 是公钥：随 `nsh.json` 的 `updater.publicKey` 一起提交，客户端用它验证 `latest.json.sig`。
- 丢失私钥后旧客户端无法信任新清单：应使用新密钥并随新版本发布新的公钥。

## 本地校验与测试

```sh
nsh check
nsh test
```

## 打包归档

按目标平台分别打包（macOS/iOS 需额外签名参数，Linux/Windows 按需要选择 `--format appimage|deb|rpm` 等）：

```sh
nsh package --target linux
nsh package --target windows
nsh package --target macos --sign "Developer ID Application: ..."
nsh package --target web    # 静态站点，部署到 Web 主机；Web 端 checkForUpdate 返回 null
```

产物位于 `.nsh/out/`，归档名形如 `<name>-<version>-<os>-<arch>.<ext>`。

## 生成签名更新清单

准备 `CHANGES.md`（可附带语言版本，如 `--notes en=CHANGES.en.md`），然后：

```sh
nsh update-manifest .nsh/out/* \
  --notes CHANGES.md \
  --key keys/update.secret \
  --base-url https://updates.dailystockanalysis.app/
```

生成 `latest.json` 与 `latest.json.sig`（以及可选补丁文件）。

## 上传与生效

将以下文件上传到 `https://updates.dailystockanalysis.app/`：

- 各平台归档（路径与 `--base-url` 对应）
- `latest.json`
- `latest.json.sig`
- 任何生成的补丁与 `notes*.md`

客户端通过 `nsh/updater` 的 `checkForUpdate()` 读取 feed 并验证签名；开发运行下 `checkForUpdate()` 返回 `null`。Web 发布只需部署新的静态站点。

## 回滚

- 不要复用或回退 `build` 编号：宿主拒绝旧 build。
- 回滚时发布一个更高 `build` 的修复版本，或从更新源移除有问题的归档并发布新清单。
