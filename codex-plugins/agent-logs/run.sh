#!/bin/sh
set -eu
version=0.8.2
root=$(CDPATH='' cd "$(dirname "$0")" && pwd)
dir="${XDG_DATA_HOME:-$HOME/.local/share}/1flowbase/agent-logs/$version"
bin="$dir/codex-logs-collector"
if [ -x "$root/codex-logs-collector" ]; then bin="$root/codex-logs-collector"; fi
if [ "$1" = hook ]; then
  if [ -x "$bin" ]; then exec "$bin" plugin-hook; fi
  echo '{}'
  exit 0
fi
if [ ! -x "$bin" ]; then
  umask 077
  mkdir -p "$dir"
  temp=$(mktemp -d "$dir/setup.XXXXXX")
  trap 'rm -rf "$temp"' EXIT
  case "$(uname -s)" in Darwin) platform=darwin ;; Linux) platform=linux ;; *) exit 1 ;; esac
  case "$(uname -m)" in x86_64) arch=amd64 ;; arm64|aarch64) arch=arm64 ;; *) exit 1 ;; esac
  expected=$(tr -d '\r\n' < "$root/release.sha256")
  curl -fsSL --proto '=https' --proto-redir '=https' "https://github.com/taichuy/1flowbase-official-plugins/releases/download/codex-logs-collector-v$version/codex-logs-collector-$version-distribution.tar.gz" -o "$temp/dist"
  if command -v sha256sum >/dev/null; then actual=$(sha256sum "$temp/dist"); else actual=$(shasum -a 256 "$temp/dist"); fi
  [ "${actual%% *}" = "$expected" ] || exit 1
  file="codex-logs-collector-$version-$platform-$arch.tar.gz"
  tar -xzf "$temp/dist" -C "$temp" "$file"
  tar -xzf "$temp/$file" -C "$temp" ./codex-logs-collector
  chmod 700 "$temp/codex-logs-collector"
  mv "$temp/codex-logs-collector" "$bin"
  rm -rf "$temp"
  trap - EXIT
fi
case "$1" in mcp) exec "$bin" mcp ;; *) exec "$bin" panel ;; esac
