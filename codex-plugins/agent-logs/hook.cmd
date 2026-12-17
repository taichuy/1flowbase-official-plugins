@echo off
setlocal
set "bin=%LOCALAPPDATA%\1flowbase\agent-logs\0.8.0\codex-logs-collector.exe"
if exist "%~dp0codex-logs-collector.exe" set "bin=%~dp0codex-logs-collector.exe"
if not exist "%bin%" (
  echo {}
  exit /b 0
)
"%bin%" plugin-hook
