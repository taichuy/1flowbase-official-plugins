@echo off
setlocal
set "bin=%LOCALAPPDATA%\1flowbase\agent-logs\0.8.2\codex-logs-collector.exe"
if exist "%~dp0codex-logs-collector.exe" set "bin=%~dp0codex-logs-collector.exe"
if not exist "%bin%" (
  echo Agent Logs collector missing. Open the plugin first. 1>&2
  exit /b 1
)
"%bin%" plugin-hook
