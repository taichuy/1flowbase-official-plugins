---
name: agent-logs
description: 在 Codex 内打开 1FlowBase Agent Logs，管理日志服务、项目自动同步、会话上传和失败重试。
---

Open the local Agent Logs view in Codex. Prefer the plugin's open_agent_logs MCP tool when the client renders MCP Apps. Only the component may invoke manage_agent_logs. Never ask for keys, read transcripts, or change upload consent.

When the host does not render MCP Apps, use its open_in_codex right panel. From the installed plugin directory (two levels above this skill), run the bundled codex-logs-collector executable with arguments panel --no-open as a background process. If the package has no bundled executable use panel.ps1 on Windows or sh run.sh panel on macOS/Linux. Read the one loopback URL from stdout privately and pass it directly to open_in_codex with placement right and target type browser. Do not display or persist the URL, navigate outside Codex, or open an external browser. If neither view is supported report the host limitation. Let the user configure targets and approve hooks in Settings.
