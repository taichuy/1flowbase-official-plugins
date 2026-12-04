# WorkBuddy 原生日志采集器

[English](README.en.md)

原生 Rust 客户端将 WorkBuddy 项目及子代理的 JSONL 会话记录转换为 `1flowbase.agent-logs/v1` 事件。上传内容保留原始记录，包括提示词、工具参数及结果；请确认目标 Agent Logs 应用有权接收这些数据。

## 安装

在 Agent Logs 的 **Collector CLI** 页面选择 WorkBuddy，运行生成的 Shell 或 PowerShell 命令。也可手动配置，通过标准输入传入 Application API Key：

```sh
workbuddy-logs-collector configure --endpoint https://HOST/api/logs/v1/events --config /PRIVATE/workbuddy/config.json --source "$HOME/.workbuddy" --key-stdin
workbuddy-logs-collector install-hooks --config /PRIVATE/workbuddy/config.json --client-home "$HOME/.workbuddy"
workbuddy-logs-collector flush --config /PRIVATE/workbuddy/config.json
```

优先使用非空的 `WORKBUDDY_CONFIG_DIR`，否则使用用户主目录下的 `.workbuddy`。安装程序将钩子合并到 `settings.json`，原文件只备份一次，保存为采集器配置旁的 `settings.backup.json`。`uninstall-hooks` 仅移除本次安装的处理器。

钩子将授权范围内的会话文件加入队列，由短时后台进程执行 `flush`。停止类事件为末尾写入预留 250 毫秒；`SessionEnd` 等待 250 毫秒后同步刷新。未确认的数据可在后续事件或手动 `flush` 时重试。不会安装常驻进程，补录历史会话需显式执行 `import`。
