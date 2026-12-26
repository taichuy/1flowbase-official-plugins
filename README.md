# 1flowbase Official Plugins

## Codex App

[1FlowBase Agent Logs 本地插件](codex-plugins/agent-logs/README.md) 支持本机项目自动同步、历史会话选择及原采集 CLI 接管。

## Collector icons / 采集器图标

采集器的 `_assets/icon.svg` 由目录生成器嵌入 `source.icon`，作为可独立更新的展示资源；不进入已签名的采集器分发包，也不要求升级 CLI 版本。

The catalog generator embeds each collector's `_assets/icon.svg` in `source.icon`. These presentation assets can be updated independently of the signed collector distribution and CLI version.

复用来源 / Reused artwork:

- Claude Code: [CC Switch](https://github.com/farion1231/cc-switch), `src/icons/extracted/claude.svg`.
- Codex (OpenAI mark): [CC Switch](https://github.com/farion1231/cc-switch), `src/icons/extracted/openai.svg`; explicit dark fill for image rendering.
- DeepSeek Harness: [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness), `website/public/favicon.svg`.
- OpenCode: [OpenCode](https://github.com/anomalyco/opencode), `packages/console/app/src/asset/brand/opencode-logo-light-square.svg`.

---

## 中文


`1flowbase` 官方 provider 插件仓库。

这个仓库承载：

- 官方 provider 插件源码.
- 发布与打包自动化
- 官方插件注册表 `official-registry.json`

## 仓库结构

- `host-extensions/`：宿主能力扩展目录
- `runtime-extensions/`：运行时扩展目录
- `runtime-extensions/@taichuy/`：模型供应商运行时扩展目录
- `capability-plugins/`：能力插件目录
- `capability-plugins/@taichuy/nodes/`：节点能力插件目录
- `agent-flow/@<organization>/<workflow_id>/`：官方 AgentFlow 工作流模板
- `applications-demo/@<organization>/<name>/`：分片应用模板源码及签名 ZIP 发布（见 [说明](applications-demo/README.md)）
- `mcp/@<organization>/<bundle_id>/`：按组织维护的整套 MCP 配置包源码
- `mcp/catalog.json`：官方 MCP 配置包签名版本历史目录（`1flowbase.mcp-catalog/v2`）
- `model-pricing/@<provider_code>/<model-key>/pricing.json`：按厂家维护的模型计费源
- `model-pricing/catalog/v1/`：自动生成的计费索引、分页、搜索索引和兼容快照
- `official-registry.json`：已发布插件目录元数据
- `scripts/`：注册表与发布辅助脚本
- `.github/workflows/`：CI 与发布自动化

当前官方 model provider 位于 `runtime-extensions/@taichuy/<provider_code>/` 下，通常包含：

- `manifest.yaml`：插件稳定身份、版本号与运行时元数据
- `Cargo.toml` 与 `src/`：Rust provider runtime 源码
- `provider/`：provider 协议定义与运行时代码
- `models/`：内置模型元数据
- `i18n/`：界面文案
- `readme/`：provider 说明文档
- `demo/`：本地调试页面资源

提供 `base_url` 的模型供应商在 `config_schema` 同时声明 `full_url`（boolean，默认 false）。控制台据此显示完整 URL 开关和协议地址示例。运行时使用 `provider_observation::endpoint::resolve` 读取配置，只有推理调用向 `request_url` 传入完整地址；模型发现、余额、计数等仍使用服务基础地址。自定义路径无法推导服务前缀时，辅助接口从同源根路径构造。新增协议需同步补充控制台地址示例和端点测试。

运行时 manifest 使用必填的 `publisher_namespace` 声明发布者身份，并通过
`slot_codes` 与可选 `keywords` 提供目录分类和搜索元数据。`vendor` 仅用于展示或
法律信息，不参与目录组织或 ID 计算。发布流程将这些字段投影到
`official-registry.json` 与 Extension Catalog v1。
注册表同时保存从实际 provider 目录生成的仓库相对 `manifest_locator`；源码路径与
`publisher_namespace` 相互独立，不从发布者或 `vendor` 推导。

## 当前官方 Provider

- `openai_compatible`：OpenAI-compatible API provider 插件

## 共享 Worker

OpenAI、Anthropic、Gemini、DeepSeek、OpenAI-compatible 和 Aliyun Bailian 使用
`stdio_json_multiplex_v1`，需要包含主仓 #2144 的 Host。旧 Host 会拒绝未知协议；
升级应先部署 Host，再更新插件。每个 Cargo manifest 将 canonical
`runtime-extension-sdk` 固定到主仓的精确 Git revision，独立 checkout 不依赖本机相邻目录。
SDK revision 改动属于插件源码变更，必须随对应 manifest version 一起发布。

独立会话并发共享进程，同会话保持顺序；取消、相关联输出和字节背压由 SDK/Host
共同处理。进程复用不改变供应商协议和模型选择，也不声明机器能承受的固定并发数。

## 发布流程

仓库当前包含两个 GitHub Actions workflow：

- `provider-ci`：在 `pull_request` 和 `push main` 时运行，校验 registry JSON、执行 provider 打包 dry-run，并运行脚本测试
- `provider-release`：在 `main` 分支收到 `runtime-extensions/@taichuy/**/manifest.yaml` 变更时运行
- `mcp-bundle-release`：校验 MCP 包版本、打包 ZIP、对原始 ZIP 字节计算 checksum 与 Ed25519 签名、发布不可变 Release，并保留版本历史
- `agent-flow-catalog`：校验模板声明的整数发布版本，对原始 JSON bytes 做 SHA-256 与 Ed25519 签名，发布不可变 Release asset，并原子更新可枚举历史版本的 catalog

### MCP 配置包

每个 MCP 配置包固定放在 `mcp/@<organization>/<bundle_id>/`，根目录包含
`manifest.json`、`tools/` 和 `instances/`。ZIP 解压后的根目录保持同样结构。

修改任一 Tool、Instance 或 manifest 时，必须提升 `manifest.json` 的
`bundle_version`。合并到 `main` 后，发布流程会创建
`mcp-<organization>-<bundle_id>-v<version>` Release，并将 ZIP 的 SHA-256
写入 `mcp/catalog.json`。`mcp/_maintenance/release-history.json` 是发布历史的维护状态，不能手工删改已有版本。本地可运行：

```bash
node --test scripts/_tests/*mcp*.test.mjs
node scripts/update-mcp-catalog.mjs validate --bundle-root mcp/@taichuy/1flowbase_zh_hans
```

正式发布由版本号驱动：

`manifest.yaml` 是 provider 发布版本的唯一维护位置。`Cargo.toml` 中的 `version` 仅用于满足 Cargo 对包元数据的要求，不参与插件发布版本管理。

1. 修改 provider 实现代码。
2. 更新 `runtime-extensions/@taichuy/<provider_code>/manifest.yaml` 中的 `version:`。
3. 将变更合并到 `main`。
4. GitHub Actions 会自动：
   - 检测哪些 provider 的版本发生了变化
   - 创建或复用 `<provider_code>-v<version>` release tag
   - 为多个 Linux target 构建 Rust binary 并打包为 `.1flowbasepkg`
   - 发布 GitHub Release 资产
   - 更新 latest-only `official-registry.json`，其中每个 provider 条目包含 `icon` 与 `artifacts[]`

如果只改代码而没有修改 provider 版本号，就不会触发正式发布。

## 本地同步

当 GitHub Actions 发布流程自动提交 `official-registry.json` 后，本地 `main` 可能出现“本地领先、远端也领先”的状态。终端同步时可以使用：

```bash
node scripts/sync-main.mjs
```

该脚本只会自动处理满足以下条件的远端领先提交：

- 作者是 `github-actions[bot]`
- commit message 是 `chore: update official plugin registry for version changes`
- 只修改 `official-registry.json`

满足条件时，脚本会自动 `fetch`、`rebase origin/main` 并 `push origin main`。如果远端包含其它提交，或当前工作区不干净，脚本会停止并提示手动处理。

也可以配置一个本地 Git alias：

```bash
git config alias.sync-main '!node scripts/sync-main.mjs'
```

之后使用 `git sync-main`。

## Repair Release

当某个 `<provider_code>-v<version>` tag 已经存在，但需要对同一版本补发或修复多平台产物时，可手动触发 `provider-release` workflow，并设置：

- `provider_code`：目标 provider，例如 `openai_compatible`
- `provider_code=all`：按各自 `manifest.yaml` 当前版本重打全部有源码 provider
- `version`：目标版本，例如 `0.3.9`
- `allow_existing_tag_repair`：设为 `true`

这个模式适用于：

- 某些平台在首次发布时失败，需要补齐缺失产物
- workflow 本身修复后，需要对同一版本重新打包验证

`provider-release` 在 repair 模式下会先删除同一 `provider + version + os/arch` 的旧 release asset（兼容历史 checksum 长文件名与当前短文件名），再上传新包。因此同一平台最终只会保留一份 `.1flowbasepkg`。完整 SHA-256 独立保存在 Registry 与 artifact metadata 中，不依赖文件名传递。

## Release Assets 说明

GitHub Release 页面中的 `Assets` 数量，不等于插件平台包数量。

- `.1flowbasepkg`：由 workflow 上传的真实插件安装包
- `Source code (zip)` / `Source code (tar.gz)`：GitHub 针对 tag 自动提供的源码归档，不是 1flowbase 插件包，也不参与 `official-registry.json`

例如一个 provider 发布了 `darwin/linux/windows x amd64/arm64` 共 6 个平台包时，release 页面通常会显示：

- `6` 个 `.1flowbasepkg`
- `2` 个 GitHub 自动源码包

合计 `Assets 8` 属于正常现象。

## 新增 Provider

1. 在 `runtime-extensions/@taichuy/<provider_code>/` 下创建新目录。
2. 至少补齐以下文件：
   - `manifest.yaml`
   - `provider/<provider_code>.yaml`
   - `Cargo.toml`
   - `src/main.rs`
3. 按需补充 `models/`、`i18n/`、`readme/`、`demo/`。
4. 确保 `provider-ci` 通过。
5. 当需要正式发布时，提升该 provider 的 `version`。

## 对主仓库的依赖

provider 打包由主仓库负责执行：

- `https://github.com/taichuy/1flowbase`

发布 workflow 会检出这个主仓库，并使用其中的插件打包 CLI 生成 `.1flowbasepkg` 产物。
