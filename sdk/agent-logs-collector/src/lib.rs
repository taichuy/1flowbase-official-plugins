//! Standalone source scheduling, identity, durable checkpoints and canonical HTTP delivery.
pub mod cli;
mod collector;
mod config;
mod journal;
pub use journal::append_record;
mod pending;
mod source;
pub use collector::{
    collect, collect_with_options, CollectOptions, CollectReport, SourceAdapter,
    DEFAULT_BATCH_TARGET_BYTES,
};
pub use config::{configure, Config};
pub use control_plane_contracts::ports::runtime::agent_logs::{
    AgentLogEvent, AgentLogEventKind, AgentLogUsage, AgentLogUsageBasis, AgentLogsBatch,
    AgentLogsReceipt, AGENT_LOGS_SCHEMA_VERSION,
};
pub use pending::{collect_pending, enqueue_source, validate_source, PendingReport};
pub use source::{atomic_write, hash, CheckpointLock, Position};

/// Explicit selection must never drain unrelated pending sources.
pub async fn collect_one<A: SourceAdapter>(
    config: &Config,
    adapter: &A,
    path: &std::path::Path,
) -> anyhow::Result<CollectReport> {
    let path = validate_source(config, adapter, path)?;
    anyhow::ensure!(path.is_file(), "Missing transcript");
    let _guard = CheckpointLock::wait(&config.state_path)?;
    collector::collect_locked(config, adapter, CollectOptions::default(), Some(&path)).await
}

pub fn panel_nonce() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The OTLP gateway authenticates before accepting an empty trace export.
pub async fn probe_logs(base: &str, key: &str) -> anyhow::Result<()> {
    use anyhow::ensure;
    let url = format!("{base}/api/logs/otlp/v1/traces");
    config::validate_endpoint(&url)?;
    let parsed = reqwest::Url::parse(&url)?;
    ensure!(
        parsed.scheme() == "https"
            || matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        "远程服务请使用 HTTPS"
    );
    ensure!(!key.trim().is_empty(), "请输入应用 API Key");
    let res = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()?
        .post(url)
        .bearer_auth(key)
        .json(&serde_json::json!({"resourceSpans":[]}))
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("无法连接日志服务"))?;
    ensure!(
        res.status().is_success(),
        "日志服务拒绝连接 (HTTP {})",
        res.status().as_u16()
    );
    ensure!(
        res.json::<serde_json::Value>().await.is_ok_and(
            |v| v.is_object() && v.as_object().unwrap().keys().all(|k| k == "partialSuccess")
        ),
        "日志服务响应无效"
    );
    Ok(())
}

#[cfg(test)]
#[path = "_tests/collector.rs"]
mod tests;
