// Git marketplace bootstrap only. Platform packages start the Rust server directly.
import { spawn } from "node:child_process";
import { join } from "node:path";
const win = process.platform === "win32";
const args = win
  ? ["-NoProfile", "-NonInteractive", "-File", join(import.meta.dirname, "panel.ps1"), "mcp"]
  : [join(import.meta.dirname, "run.sh"), "mcp"];
const child = spawn(win ? "powershell.exe" : "sh", args, { stdio: "inherit", windowsHide: true });
child.on("exit", (code) => (process.exitCode = code ?? 1));
