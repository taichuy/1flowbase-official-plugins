# WorkBuddy Native Logs Collector

[简体中文](README.md)

The native Rust collector converts WorkBuddy project and subagent JSONL transcripts into `1flowbase.agent-logs/v1` events. Uploaded events include the original transcript row, including prompt text and tool payloads. Configure only an Agent Logs endpoint authorized to receive this data.

## Installation

Use the Shell or PowerShell command generated for WorkBuddy on the Agent Logs **Collector CLI** page. For manual setup, pass the Application API Key on stdin:

```sh
workbuddy-logs-collector configure --endpoint https://HOST/api/logs/v1/events --config /PRIVATE/workbuddy/config.json --source "$HOME/.workbuddy" --key-stdin
workbuddy-logs-collector install-hooks --config /PRIVATE/workbuddy/config.json --client-home "$HOME/.workbuddy"
workbuddy-logs-collector flush --config /PRIVATE/workbuddy/config.json
```

Client home defaults to `WORKBUDDY_CONFIG_DIR` when non-empty, otherwise `.workbuddy` under the user profile. Installation merges handlers into `settings.json` and saves its original contents once beside the collector config as `settings.backup.json`. `uninstall-hooks` removes only this installation’s handlers.

Hooks queue authorized transcripts for a short-lived background `flush`. Stop events allow 250 ms for trailing writes; `SessionEnd` waits 250 ms and flushes synchronously. Unacknowledged data can be retried by a later hook or manual `flush`. Historical backfill requires explicit `import`; no daemon is installed.
