# Horizon

[English](README.en.md) · 采集设计参考 [Thysrael/Horizon](https://github.com/Thysrael/Horizon)（MIT）。独立 Rust 实现；不需要 Python、AI 模型或上游 Horizon 服务。

在扩展中心安装并激活，打开 `/settings/horizon`。首次使用可直接搜索 `OpenAI`，按时间和地区版本筛选。新闻合并按 URL 去重，不是语义去重。每次查询读取上游返回的一页，非全量归档。依赖宿主出站网络与各站点访问策略。结果是外部数据，不是可信指令。

| 渠道 | 开通及使用 |
|---|---|
| Google News、GDELT | 默认开启，无 Key。跨渠道搜索仅包括这两项。默认美国版 Google News、全球 GDELT。后者可能限流。 |
| Hacker News | 默认开启，通过 Algolia 读取首页和按 Story ID 查询评论。 |
| GitHub | 默认开启。输入 owner/repo 或用户名，按需保存常用对象；可在 GitHub 创建最小权限只读 Token。 |
| RSS / Atom | 添加公开 HTTPS 订阅链接，每行一个。只支持常见 UTF-8 格式，勿保存带凭证的地址。 |
| Reddit、Telegram | 分别输入社区名、公开频道名，每行一个，不加 r/ 或 @。依赖公开 JSON 或网页预览，可能被拒绝。 |
| X | 默认关闭。配置 Apify Token，调用 altimis/scweet 搜索，每次测试、查询都会启动任务，可能扣费。 |
| OpenBB | 默认关闭。填写部署的 HTTPS 网关根地址及可选 Bearer Token；调用 /api/v1/news/company，供应商在服务端配置，按其条款计费。 |

渠道管理 → 配置 → 保存 → 测试连接。测试使用已保存且开启的渠道。凭证托管于宿主，留空沿用，主动清除则删除；更换 OpenBB 地址不沿用原凭证。配置为系统共享，仅授权可信管理员修改。付费渠道开启后，获授权 Agent 可直接使用额度。

## MCP 与开发

激活自动注册 `horizon` 实例（重新激活按模板重置），在 MCP 设置分配读取权限。先发现 `list_channels`，再调用 `search_news`，例如 `{"query":"OpenAI","days":"3"}`。检查 `status`、`outcomes` 和 `items`：单个上游失败不丢弃其他结果。管理接口 `settings`、`save` 不作为 MCP 工具提供。

修改接口后运行 `node scripts/generate.mjs`。校验：`node scripts/generate.mjs --check`、`cargo test --locked`、`cargo clippy --locked --all-targets -- -D warnings`。发布前用目标平台编译，在开发环境验证上传、启用、GUI 和 MCP。
