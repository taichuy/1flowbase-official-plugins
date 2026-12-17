// Offline marketplace for the current host. Keep the binary out of the source tree.
import { execFileSync } from "node:child_process";
import { cpSync, readFileSync, mkdirSync, copyFileSync, chmodSync, writeFileSync } from "node:fs";
import { resolve, join } from "node:path";
const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.argv[2]);
const plugin = "codex-plugins/agent-logs";
const { version } = JSON.parse(readFileSync(join(root, plugin, ".codex-plugin/plugin.json"), "utf8"));
if (execFileSync(binary, ["--version"], { encoding: "utf8" }).trim() !== "codex-logs-collector " + version)
  throw Error("Incorrect collector version");
const output = join(root, "dist", "agent-logs-" + version + "-" + process.platform + "-" + process.arch);
mkdirSync(output, { recursive: true });
for (const part of [".agents/plugins", plugin]) {
  cpSync(join(root, part), join(output, part), { recursive: true });
}
const destination = join(output, plugin, "codex-logs-collector" + (process.platform === "win32" ? ".exe" : ""));
copyFileSync(binary, destination);
chmodSync(destination, 0o755);
const entry = "codex-logs-collector" + (process.platform === "win32" ? ".exe" : "");
writeFileSync(
  join(output, plugin, ".mcp.json"),
  JSON.stringify({ mcpServers: { agent_logs: { cwd: "./", command: "./" + entry, args: ["mcp"] } } }, null, 2),
);
console.log(output);
