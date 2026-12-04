use crate::WorkBuddyAdapter;
use agent_logs_collector::{
    atomic_write, collect_pending, enqueue_source, hash, validate_source, CheckpointLock,
    CollectOptions, Config,
};
use anyhow::{Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "SubagentStop",
    "SessionEnd",
];
pub fn selected_transcript(input: &Value) -> Result<Option<PathBuf>> {
    let event = input["hook_event_name"]
        .as_str()
        .context("WorkBuddy hook lacks event name")?;
    if !EVENTS.contains(&event) && !matches!(event, "SubagentStart" | "PreCompact" | "PostCompact")
    {
        return Ok(None);
    }
    let path = |key: &str| input[key].as_str().filter(|p| !p.is_empty());
    Ok((if event == "SubagentStop" {
        path("agent_transcript_path").or_else(|| path("transcript_path"))
    } else {
        path("transcript_path")
    })
    .map(PathBuf::from))
}
#[cfg(windows)]
fn rebase_source_prefix(selected: PathBuf, source: &Path) -> PathBuf {
    let mut suffix = selected.components();
    for component in source.components() {
        if !suffix
            .next()
            .is_some_and(|part| part.as_os_str().eq_ignore_ascii_case(component.as_os_str()))
        {
            return selected;
        }
    }
    let mut rebased = source.to_owned();
    rebased.extend(suffix);
    rebased
}
pub fn absolute(path: &Path) -> Result<PathBuf> {
    let input = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut result = PathBuf::new();
    for part in input.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                result.pop();
            }
            part => result.push(part.as_os_str()),
        }
    }
    Ok(result)
}
#[cfg(windows)]
fn clear_std_handle_inheritance() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn SetHandleInformation(h_object: isize, dw_mask: u32, dw_flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    // STD_INPUT_HANDLE (-10), STD_OUTPUT_HANDLE (-11), STD_ERROR_HANDLE (-12)
    for std_handle in [0xFFFF_FFF6u32, 0xFFFF_FFF5u32, 0xFFFF_FFF4u32] {
        unsafe {
            let handle = GetStdHandle(std_handle);
            if handle != 0 && handle != -1 {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn spawn_detached_flush(config_path: &Path, options: CollectOptions, settle_ms: u64) -> Result<()> {
    #[cfg(windows)]
    clear_std_handle_inheritance();

    let binary = std::env::current_exe().context("Cannot locate collector executable")?;
    let mut cmd = Command::new(binary);
    cmd.arg("flush")
        .arg("--config")
        .arg(config_path)
        .arg("--batch-bytes")
        .arg(options.batch_target_bytes.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if settle_ms > 0 {
        cmd.env("FLOWBASE_COLLECTOR_SETTLE_MS", settle_ms.to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NO_WINDOW prevents console flashing and never blocks parent.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    let _child = cmd.spawn().context("Cannot spawn detached flush worker")?;
    Ok(())
}

pub async fn run(
    config: &Config,
    config_path: &Path,
    adapter: &WorkBuddyAdapter,
    options: CollectOptions,
) -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .read_to_end(&mut bytes)
        .context("Cannot read WorkBuddy hook input")?;
    let input: Value = serde_json::from_slice(&bytes).context("Invalid WorkBuddy hook input")?;
    let event = input["hook_event_name"]
        .as_str()
        .context("WorkBuddy hook lacks event name")?;
    let selected = selected_transcript(&input)?;
    if let Some(selected) = selected {
        #[cfg(windows)]
        let selected = rebase_source_prefix(selected, &config.source_path);
        match validate_source(config, adapter, &selected) {
            Ok(selected) => {
                enqueue_source(config, adapter, &selected)?;
            }
            Err(error) => eprintln!("WorkBuddy transcript skipped: {error}"),
        }
    }
    if event == "SessionEnd" {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Err(error) = collect_pending(config, adapter, options).await {
            eprintln!("WorkBuddy flush deferred: {error}");
        }
    } else {
        let settle_ms = if matches!(event, "Stop" | "StopFailure" | "SubagentStop") {
            250
        } else {
            0
        };
        if let Err(error) = spawn_detached_flush(config_path, options, settle_ms) {
            eprintln!("WorkBuddy flush deferred: {error}");
        }
    }
    Ok(())
}
fn quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
fn command(binary: &Path, config: &Path) -> String {
    if cfg!(windows) {
        let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "''"));
        let script = format!("& {} hook --config {}", quote(binary), quote(config));
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        format!(
            "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    } else {
        format!("{} hook --config {}", quote(binary), quote(config))
    }
}
pub fn merge_settings(document: &mut Value, tag: &str, command: &str, install: bool) -> Result<()> {
    let settings = document
        .as_object_mut()
        .context("WorkBuddy settings must be an object; left unchanged")?;
    if !install && !settings.contains_key("hooks") {
        return Ok(());
    }
    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("WorkBuddy hooks must be an object; left unchanged")?;
    for event in EVENTS {
        if let Some(groups) = hooks.get_mut(*event) {
            let groups = groups
                .as_array_mut()
                .context("Invalid WorkBuddy hook groups; left unchanged")?;
            for i in (0..groups.len()).rev() {
                let Some(handlers) = groups[i].get_mut("hooks").and_then(Value::as_array_mut)
                else {
                    continue;
                };
                if handlers.is_empty() {
                    continue;
                }
                handlers.retain(|handler| handler["statusMessage"].as_str() != Some(tag));
                if handlers.is_empty() {
                    groups.remove(i);
                }
            }
        }
        if install {
            let handler = json!({"type":"command", "command":command, "timeout": if *event == "SessionEnd" { 5 } else { 30 }, "statusMessage":tag});
            hooks
                .entry(*event)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .context("Invalid WorkBuddy hook event")?
                .push(json!({"hooks":[handler]}));
        }
    }
    Ok(())
}
/// Only this installation's handlers are replaced; all unrelated settings and
/// handlers are preserved, with an exact private backup before any mutation.
pub fn register(config: &Path, home: &Path, install: bool) -> Result<()> {
    let config = absolute(config)?;
    if install {
        Config::load(&config)?;
    }
    let path = absolute(home)?.join("settings.json");
    let _lock = CheckpointLock::acquire(&path)?;
    let existing = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("Cannot read WorkBuddy settings"),
    };
    if !install && existing.is_none() {
        return Ok(());
    }
    let mut document: Value = match &existing {
        Some(bytes) => serde_json::from_slice(bytes)
            .context("Invalid WorkBuddy settings JSON; left unchanged")?,
        None => json!({}),
    };
    let tag = format!(
        "1flowbase agent logs {}",
        hash(config.to_string_lossy().as_bytes())
    );
    let binary = std::env::current_exe().context("Cannot locate collector executable")?;
    merge_settings(&mut document, &tag, &command(&binary, &config), install)?;
    let bytes = serde_json::to_vec_pretty(&document)?;
    if existing.as_deref() != Some(bytes.as_slice()) {
        if let Some(original) = existing.filter(|_| install) {
            let backup = config
                .parent()
                .context("Config needs parent directory")?
                .join("settings.backup.json");
            if !backup.exists() {
                atomic_write(&backup, &original)?;
            }
        }
        atomic_write(&path, &bytes)?;
    }
    println!(
        "WorkBuddy hooks {}. Other settings retained; historical import is explicit.",
        if install { "installed" } else { "removed" }
    );
    Ok(())
}
#[cfg(test)]
#[path = "_tests/hooks.rs"]
mod tests;
