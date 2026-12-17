use agent_logs_collector::{collect_with_options, configure, CollectOptions, Config};
use anyhow::{ensure, Result};
use codex_logs_collector::CodexAdapter;
use std::{collections::BTreeMap, io::Read, path::PathBuf, time::Duration};
mod hooks;
mod panel;
const HELP: &str = concat!(
    "codex-logs-collector ", env!("CARGO_PKG_VERSION"),
    "\n\nmcp | panel --no-open | plugin-hook\nconfigure --endpoint URL --source PATH --config PATH [--key-stdin]\n",
    "import --config PATH [--batch-bytes BYTES]\nwatch --config PATH [--batch-bytes BYTES] (manual fallback)\n",
    "hook --config PATH (Codex JSON on stdin)\nflush --config PATH\n",
    "install-hooks|uninstall-hooks --config PATH [--codex-home PATH]\n",
    "--help | --version\n\nKey: --key-stdin or FLOWBASE_AGENT_LOGS_API_KEY. Default source: CODEX_HOME or ~/.codex.\n",
    "Batch bytes: positive serialized request target (default 1048576); oversized events are sent intact.\n",
    "Config credentials are private; source/state identity is preserved on upgrades.\n"
);
fn codex_home() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("CODEX_HOME") {
        return absolute(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| anyhow::anyhow!("Cannot determine user home"))?;
    absolute(PathBuf::from(home).join(".codex"))
}
fn absolute(path: PathBuf) -> Result<PathBuf> {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            p => normalized.push(p.as_os_str()),
        }
    }
    Ok(normalized)
}
fn options(args: &[String], command: &str) -> Result<(BTreeMap<String, String>, bool)> {
    let mut values = BTreeMap::new();
    let mut key_stdin = false;
    let mut index = 0;
    while index < args.len() {
        let option = &args[index];
        if command == "configure" && option == "--key-stdin" {
            ensure!(!key_stdin, "Duplicate option");
            key_stdin = true;
            index += 1;
            continue;
        }
        let allowed = option == "--config"
            || (command == "configure" && matches!(option.as_str(), "--endpoint" | "--source"))
            || (matches!(command, "import" | "watch" | "hook" | "flush")
                && option == "--batch-bytes")
            || (matches!(command, "install-hooks" | "uninstall-hooks") && option == "--codex-home");
        ensure!(allowed, "Unknown option; use --help");
        let value = args
            .get(index + 1)
            .filter(|value| !value.starts_with("--"))
            .ok_or_else(|| anyhow::anyhow!("Option requires a value"))?;
        ensure!(
            values.insert(option.clone(), value.clone()).is_none(),
            "Duplicate option"
        );
        index += 2;
    }
    Ok((values, key_stdin))
}
#[cfg(unix)]
async fn shutdown() {
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
    } else {
        let _ = tokio::signal::ctrl_c().await;
    }
}
#[cfg(not(unix))]
async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}
async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        print!("{HELP}");
        return Ok(());
    }
    if args == ["--version"] {
        println!("codex-logs-collector {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let command = args[0].as_str();
    if args == ["mcp"] {
        return panel::mcp(codex_home()?).await;
    }
    if args == ["panel"] || args == ["panel", "--no-open"] {
        return panel::serve(codex_home()?).await;
    }
    if args == ["plugin-hook"] {
        panel::hook(codex_home()?).await?;
        println!("{{}}");
        return Ok(());
    }
    ensure!(
        matches!(
            command,
            "configure"
                | "import"
                | "watch"
                | "hook"
                | "flush"
                | "install-hooks"
                | "uninstall-hooks"
        ),
        "Unknown command; use --help"
    );
    let (values, key_stdin) = options(&args[1..], command)?;
    let path = values
        .get("--config")
        .ok_or_else(|| anyhow::anyhow!("--config is required"))?;
    let home = codex_home()?;
    if matches!(command, "install-hooks" | "uninstall-hooks") {
        let hook_home = values
            .get("--codex-home")
            .map(PathBuf::from)
            .unwrap_or(home);
        hooks::register(&PathBuf::from(path), &hook_home, command == "install-hooks")?;
        return Ok(());
    }
    if command == "configure" {
        let endpoint = values
            .get("--endpoint")
            .ok_or_else(|| anyhow::anyhow!("--endpoint is required"))?
            .clone();
        let source = values
            .get("--source")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.clone());
        let key = if key_stdin {
            let mut value = String::new();
            std::io::stdin()
                .read_to_string(&mut value)
                .map_err(|_| anyhow::anyhow!("Cannot read API key from stdin"))?;
            value.trim_end_matches(['\r', '\n']).to_owned()
        } else {
            std::env::var("FLOWBASE_AGENT_LOGS_API_KEY")
                .map_err(|_| anyhow::anyhow!("Use --key-stdin or FLOWBASE_AGENT_LOGS_API_KEY"))?
        };
        configure(&PathBuf::from(path), endpoint, &source, key)?;
        println!("Collector configured");
        return Ok(());
    }
    let config = Config::load(&PathBuf::from(path))?;
    let mut collect_options = CollectOptions::default();
    if let Some(bytes) = values.get("--batch-bytes") {
        collect_options.batch_target_bytes = bytes
            .parse()
            .map_err(|_| anyhow::anyhow!("--batch-bytes requires a positive integer"))?;
        ensure!(
            collect_options.batch_target_bytes > 0,
            "--batch-bytes requires a positive integer"
        );
    }
    let adapter = CodexAdapter { codex_home: home };
    if command == "hook" {
        hooks::run(&config, &adapter, collect_options).await?;
        // All lifecycle events accept an empty object; never steer or continue a turn.
        println!("{{}}");
        return Ok(());
    }
    if command == "flush" {
        let report =
            agent_logs_collector::collect_pending(&config, &adapter, collect_options).await?;
        println!(
            "Uploaded {} events; {} sources remain pending",
            report.uploaded, report.pending_sources
        );
        ensure!(
            report.pending_sources == 0,
            "Some sources remain queued for retry"
        );
        return Ok(());
    }
    if command == "import" {
        let report = tokio::select! { result = collect_with_options(&config, &adapter, collect_options) => result?, _ = shutdown() => { return Ok(()); } };
        println!(
            "Uploaded {} events; {} files await explicit turn ownership",
            report.uploaded, report.unattributed_files
        );
        return Ok(());
    }
    let stop = shutdown();
    tokio::pin!(stop);
    let mut backoff = 1u64;
    loop {
        let outcome = tokio::select! { result = collect_with_options(&config, &adapter, collect_options) => result, _ = &mut stop => return Ok(()) };
        let delay = match outcome {
            Ok(report) => {
                if report.uploaded > 0 {
                    println!("Uploaded {} events", report.uploaded);
                }
                backoff = 1;
                1
            }
            Err(error) => {
                eprintln!("{error}");
                let delay = backoff;
                backoff = (backoff * 2).min(30);
                delay
            }
        };
        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(delay)) => {}, _ = &mut stop => return Ok(()) }
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
