# 1FlowBase Agent Logs · Codex 本地插件 0.8.1

在 Codex App 的插件页选择「添加 → 添加插件市场」，把解压后含 .agents 的文件夹路径填入「来源」，其余留空。安装 **1FlowBase Agent Logs**。旧版与新版市场同名，升级时先移除旧市场引用，再添加新目录。无需删除采集器数据。更新后打开新会话并在设置中复核插件钩子。

## 在 Codex 内打开

点击插件详情页的「立即试用」，发送「打开本机 Agent Logs 管理界面」。也可在本地会话中输入 `$agent-logs`。支持 MCP Apps 的客户端由 open_agent_logs 渲染视图，否则技能通过 Codex 自带的右侧面板打开同一界面。右侧面板仅监听本机回环地址。Codex 启动插件 MCP 时会恢复管理服务，同一用户目录下的会话共用入口，最后一个 MCP 退出后服务关闭。首次升级或端口被占用时，请从插件重新打开面板。不要分享带令牌的地址。插件不修改宿主的「更多」菜单，不自动打开系统浏览器。

## 使用

- **项目树** 使用本地工作目录分组，按会话文件的最近修改时间排序。项目内先显示最近五条，点击「展开显示」查看更多。点击标题可预览会话。搜索会包含归档和空会话。标题优先使用 Codex 本地索引。
- **右上角设置 → 日志服务** 可添加或管理服务。输入名称、Base URL 和应用 API Key。远程地址须使用 HTTPS。空 OTLP 请求检查认证，实际上传以 /api/logs/v1/events 的回执为准。密钥保存在用户目录配置文件中。请只在管理界面输入密钥。
- **项目旁的 ⋯** 可设置新会话自动同步、同步全部历史、仅补未同步或批量选择。自动同步精确匹配目录，只对启用后新建的普通会话生效。历史补传包含已归档记录，按日志服务独立判断未同步、失败和有更新的记录。确认前不会上传。
- **会话旁的 ⋯** 可立即同步、设置单独的自动同步规则或查看记录。单独规则覆盖项目规则，可以补传该会话历史。空选择表示关闭，勾选「恢复跟随项目」删除例外。
- **批量选择** 支持搜索并全选当前结果。右上角设置可跨项目选择，也可查看同步记录、重试失败任务。空会话不会上传。
- 预览仅显示对话正文。实际上传完整轨迹，可能包含源码、命令、工具输出和敏感信息，请只同步有权分享的记录。暂停不会删除授权，恢复后可能补传暂停期间的内容。

0.6.0 配置直接沿用。0.5.0 单日志服务配置在首次修改时迁移，保留原配置和断点。旧 CLI 默认安装可显式接管，接管会备份并移除该安装的全量钩子，其他安装继续独立运行。更换日志服务地址或密钥时需要重新授权项目和会话。移除日志服务不删除断点、磁盘配置或云端数据。停用前可在应用 API 页面撤销密钥。

数据位于用户数据目录下的 1flowbase/collectors/codex，Windows 使用 LOCALAPPDATA，macOS 和 Linux 使用 XDG_DATA_HOME 或 ~/.local/share。

## 本机构建

在仓库根目录执行以下命令，Windows 二进制文件名加 .exe。

```sh
cargo build --locked --release --target-dir target/collectors --manifest-path runtime-extensions/@taichuy/codex-logs-collector/Cargo.toml
node scripts/collectors/local-codex-marketplace.mjs target/collectors/release/codex-logs-collector
```

离线包直接启动 Rust 可执行文件。Git 市场入口使用 Node.js 启动平台安装脚本，需要先由 collector-release 发布并写入 release.sha256。正式发布前请使用离线包。
