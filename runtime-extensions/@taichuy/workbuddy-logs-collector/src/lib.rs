//! WorkBuddy transcript discovery and conversion. Delivery and checkpoints belong to the SDK.
use agent_logs_collector::{
    atomic_write, AgentLogEvent, AgentLogEventKind as Kind, AgentLogUsage, AgentLogUsageBasis,
    CheckpointLock, Position, SourceAdapter,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
pub mod hooks;

pub struct WorkBuddyAdapter {
    client_home: PathBuf,
    parent_links_path: Option<PathBuf>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct WorkBuddyContext {
    session: String,
    turn: Option<String>,
    child_key: Option<String>,
    parent: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    seen_usage_ids: BTreeSet<String>,
}
impl WorkBuddyAdapter {
    pub fn new(client_home: PathBuf, parent_links_path: Option<PathBuf>) -> Self {
        Self {
            client_home,
            parent_links_path,
        }
    }
    fn links(path: &Path) -> Result<BTreeMap<String, String>> {
        match fs::read(path) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.into()),
        }
    }
    fn record_child(&self, c: &WorkBuddyContext, id: &str) -> Result<()> {
        let (Some(path), Some(turn)) = (&self.parent_links_path, &c.turn) else {
            return Ok(());
        };
        let _lock = CheckpointLock::wait(path)?;
        let mut links = Self::links(path)?;
        if links
            .insert(format!("{}/{id}", c.session), turn.clone())
            .as_ref()
            != Some(turn)
        {
            atomic_write(path, &serde_json::to_vec(&links)?)?;
        }
        Ok(())
    }
}
fn string(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}
fn text(v: &Value, kind: &str) -> Option<String> {
    string(v).or_else(|| {
        let parts: Vec<_> = v
            .as_array()?
            .iter()
            .filter(|b| b["type"] == kind || b["type"] == "text")
            .filter_map(|b| string(&b["text"]))
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    })
}
fn prompt(raw: &str) -> Option<String> {
    let clean = if let Some((inner, _)) = raw
        .split_once("<user_query>")
        .and_then(|(_, s)| s.split_once("</user_query>"))
    {
        inner.trim().to_owned()
    } else {
        let mut s = raw.to_owned();
        while let Some(i) = s.find("<system-reminder") {
            let Some(j) = s[i..].find("</system-reminder>") else {
                break;
            };
            s.replace_range(i..i + j + "</system-reminder>".len(), "");
        }
        s.trim().to_owned()
    };
    (!clean.is_empty()).then_some(clean)
}
fn serialized(v: &Value) -> Option<String> {
    string(v).or_else(|| (!v.is_null() && !v.is_string()).then(|| v.to_string()))
}
// Link only explicitly identified agents, not arbitrary IDs mentioned in tool output text.
fn child_id(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return serde_json::from_str::<Value>(s)
            .ok()
            .filter(Value::is_object)
            .and_then(|obj| child_id(&obj));
    }
    ["agentId", "agent_id"]
        .iter()
        .find_map(|k| string(&v[*k]).filter(|s| s.starts_with("agent-") && s.len() > 6))
}
fn timestamp(v: &Value) -> Result<String> {
    if let Some(s) = v.as_str() {
        OffsetDateTime::parse(s, &Rfc3339)?;
        return Ok(s.to_owned());
    }
    let ms = v.as_u64().context("Invalid WorkBuddy timestamp")?;
    Ok(OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)?.format(&Rfc3339)?)
}
fn count(v: &Value, key: &str) -> Option<i64> {
    v[key]
        .as_i64()
        .filter(|n| (0..=9_007_199_254_740_991).contains(n))
}
fn usage(row: &Value) -> Option<AgentLogUsage> {
    let p = &row["providerData"];
    let (r, m, u) = (&p["rawUsage"], &row["message"]["usage"], &p["usage"]);
    let input_tokens = count(r, "prompt_tokens")
        .or_else(|| count(m, "input_tokens"))
        .or_else(|| count(u, "inputTokens"));
    let output_tokens = count(r, "completion_tokens")
        .or_else(|| count(m, "output_tokens"))
        .or_else(|| count(u, "outputTokens"));
    let hits = [
        count(m, "cache_read_input_tokens"),
        count(r, "prompt_cache_hit_tokens"),
        count(r, "cache_read_input_tokens"),
        count(&r["prompt_tokens_details"], "cached_tokens"),
    ];
    let input_cache_hit_tokens = hits
        .into_iter()
        .flatten()
        .find(|n| *n > 0)
        .or_else(|| hits.into_iter().flatten().next());
    let cache_write_tokens = count(m, "cache_creation_input_tokens")
        .or_else(|| count(r, "cache_creation_input_tokens"))
        .or_else(|| count(r, "prompt_cache_write_tokens"));
    let total_tokens = count(r, "total_tokens")
        .or_else(|| count(m, "total_tokens"))
        .or_else(|| count(u, "totalTokens"))
        .or_else(|| Some(input_tokens? + output_tokens?).filter(|n| *n <= 9_007_199_254_740_991));
    [
        input_tokens,
        output_tokens,
        input_cache_hit_tokens,
        cache_write_tokens,
        total_tokens,
    ]
    .iter()
    .any(Option::is_some)
    .then(|| AgentLogUsage {
        basis: AgentLogUsageBasis::Delta,
        response_id: string(&p["messageId"]).or_else(|| string(&row["id"])),
        input_tokens,
        output_tokens,
        input_cache_hit_tokens,
        cache_write_tokens,
        total_tokens,
    })
}
fn is_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}
fn is_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}
fn jsonl(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "jsonl") && is_file(p)
}
fn entries(p: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(p)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
}
fn eligible_dir(p: &Path) -> bool {
    is_dir(p)
        && !matches!(
            p.file_name().and_then(|n| n.to_str()),
            Some("tool-results" | "audit-log" | "logs" | "traces")
        )
}
fn project(p: &Path, out: &mut Vec<PathBuf>) {
    for entry in entries(p) {
        if jsonl(&entry) {
            out.push(entry)
        } else if eligible_dir(&entry) {
            let children = entry.join("subagents");
            if is_dir(&children) {
                out.extend(entries(&children).filter(|p| jsonl(p)));
            }
        }
    }
}
impl SourceAdapter for WorkBuddyAdapter {
    type Context = WorkBuddyContext;
    fn source_client(&self) -> &'static str {
        "workbuddy"
    }
    fn roots(&self, source: &Path) -> Vec<PathBuf> {
        if jsonl(source) {
            return vec![source.to_owned()];
        }
        let mut out = vec![];
        if !is_dir(source) {
            return out;
        }
        let nested = source.join("projects");
        let home =
            source == self.client_home || is_dir(&nested) || is_file(&source.join("settings.json"));
        if home || source.ends_with("projects") {
            let projects = if home { nested.as_path() } else { source };
            if !home {
                project(source, &mut out);
            }
            if is_dir(projects) {
                for p in entries(projects).filter(|p| eligible_dir(p)) {
                    project(&p, &mut out);
                }
            }
        } else if source.parent().is_some_and(|p| p.ends_with("projects")) && eligible_dir(source) {
            project(source, &mut out);
        }
        out.sort();
        out
    }
    fn source_identity_seed(&self, path: &Path, first: &[u8]) -> Vec<u8> {
        let mut seed = path
            .file_stem()
            .unwrap_or_default()
            .as_encoded_bytes()
            .to_vec();
        seed.push(b':');
        seed.extend_from_slice(first);
        seed
    }
    fn create_context(&self, first: &Value) -> Result<Self::Context> {
        self.create_context_for_path(Path::new(""), first)
    }
    fn create_context_for_path(&self, path: &Path, first: &Value) -> Result<Self::Context> {
        let session = string(&first["sessionId"]);
        ensure!(
            session.is_some()
                || matches!(
                    first["type"].as_str(),
                    Some(
                        "session-meta"
                            | "message"
                            | "file-history-snapshot"
                            | "ai-title"
                            | "reasoning"
                            | "function_call"
                            | "function_call_result"
                    )
                ),
            "Not a WorkBuddy transcript"
        );
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let child_key = path
            .parent()
            .filter(|p| p.ends_with("subagents"))
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .map(|parent| format!("{parent}/{stem}"));
        Ok(WorkBuddyContext {
            session: session.unwrap_or_else(|| stem.to_owned()),
            child_key,
            turn: None,
            parent: None,
            model: None,
            effort: None,
            seen_usage_ids: BTreeSet::new(),
        })
    }
    fn convert(&self, record: &Position, c: &mut Self::Context) -> Result<Vec<AgentLogEvent>> {
        let row = &record.line;
        let ty = row["type"].as_str().unwrap_or("");
        let role = row["role"].as_str();
        let p = &row["providerData"];
        if let Some(s) = string(&row["sessionId"]) {
            c.session = s
        }
        let Some(ts) = row.get("timestamp") else {
            return Ok(vec![]);
        };
        let occurred_at = timestamp(ts)?;
        if c.session.is_empty() {
            return Ok(vec![]);
        }
        let meta = row["isMeta"] == true || row["isCompactSummary"] == true || p["isMeta"] == true;
        if ty == "message" && role == Some("user") && !meta {
            let turn = string(&row["id"])
                .or_else(|| string(&p["conversationRequestId"]))
                .context("WorkBuddy prompt lacks turn ID")?;
            if c.turn.as_ref() != Some(&turn) {
                c.turn = Some(turn);
                c.model = None;
                c.effort = None;
                c.seen_usage_ids.clear();
            }
        } else if c.child_key.is_some()
            && c.turn.is_none()
            && matches!(
                ty,
                "message" | "reasoning" | "function_call" | "function_call_result"
            )
        {
            c.turn = Some(format!("{}:root", c.session));
        }
        if row["isApiErrorMessage"] != true {
            if let Some(model) = [&p["model"], &row["message"]["model"]]
                .into_iter()
                .filter_map(string)
                .find(|m| m != "auto" && m != "<synthetic>")
            {
                c.model = Some(model);
            }
        }
        if let Some(effort) = [
            &row["reasoningEffort"],
            &p["reasoningEffort"],
            &row["effort"]["level"],
        ]
        .into_iter()
        .find_map(string)
        {
            c.effort = Some(effort)
        }
        if c.parent.is_none() {
            if let (Some(key), Some(path)) = (&c.child_key, &self.parent_links_path) {
                c.parent = Self::links(path)?.remove(key);
            }
        }
        let event = |kind, phase: Option<&str>, content| AgentLogEvent {
            event_id: String::new(),
            source_session_id: c.session.clone(),
            source_task_id: c.turn.clone().unwrap_or_default(),
            parent_source_task_id: c.parent.clone(),
            sequence: 0,
            occurred_at: occurred_at.clone(),
            kind,
            content,
            phase: phase.map(str::to_owned),
            name: None,
            call_id: None,
            model_id: c.model.clone(),
            reasoning_effort: c.effort.clone(),
            provider_code: None,
            usage: None,
            inherited: false,
            raw: row.clone(),
        };
        let mut facts = vec![];
        let usage_event = |u: AgentLogUsage| {
            if u.response_id
                .as_ref()
                .is_some_and(|id| !c.seen_usage_ids.insert(id.clone()))
            {
                return None;
            }
            let mut e = event(Kind::Usage, None, None);
            e.usage = Some(u);
            Some(e)
        };
        match (ty, role) {
            ("message", Some("user")) => {
                let content = text(&row["content"], "input_text");
                if meta {
                    let mut e = event(Kind::Context, None, content);
                    e.inherited = row["isCompactSummary"] == true;
                    facts.push(e)
                } else {
                    facts.push(event(Kind::User, None, content.as_deref().and_then(prompt)))
                }
            }
            ("reasoning", _) => {
                if let Some(s) = text(&row["rawContent"], "reasoning_text")
                    .or_else(|| text(&row["content"], "reasoning_text"))
                {
                    facts.push(event(Kind::Assistant, Some("reasoning"), Some(s)))
                }
            }
            ("function_call" | "function_call_result", _) => {
                let call = ty == "function_call";
                let output = &row["output"];
                let result = &p["toolResult"];
                let content = if call {
                    serialized(&row["arguments"])
                } else {
                    string(&output["text"])
                        .or_else(|| string(output))
                        .or_else(|| string(&result["content"]))
                        .or_else(|| serialized(output))
                };
                let mut e = event(
                    if call {
                        Kind::ToolCall
                    } else {
                        Kind::ToolResult
                    },
                    None,
                    content,
                );
                e.name = string(&row["name"]);
                e.call_id = string(&row["callId"]);
                facts.push(e);
                if call {
                    facts.extend(usage(row).and_then(usage_event));
                }
                if let Some(id) = [
                    row,
                    &row["arguments"],
                    output,
                    &output["text"],
                    result,
                    &result["content"],
                ]
                .into_iter()
                .find_map(child_id)
                {
                    self.record_child(c, &id)?;
                }
            }
            ("message", Some("assistant")) => {
                let content = text(&row["content"], "output_text");
                let status = row["status"].as_str();
                let u = usage(row);
                let error =
                    row["isApiErrorMessage"] == true || matches!(status, Some("failed" | "error"));
                let cancelled = matches!(status, Some("cancelled" | "aborted" | "interrupted"));
                let terminal = !error && status == Some("completed") && u.is_some();
                let phase = (terminal && content.is_some()).then_some("final_answer");
                if content.is_some() {
                    facts.push(event(
                        if error {
                            Kind::Context
                        } else {
                            Kind::Assistant
                        },
                        phase,
                        content.clone(),
                    ));
                }
                if !error && !cancelled {
                    facts.extend(u.and_then(usage_event));
                }
                if error || cancelled || terminal {
                    facts.push(event(
                        Kind::TaskEnd,
                        if cancelled && !error {
                            Some("cancelled")
                        } else {
                            phase
                        },
                        if terminal { content } else { None },
                    ));
                }
            }
            _ => {}
        }
        Ok(facts)
    }
}
#[cfg(test)]
#[path = "_tests/adapter.rs"]
mod tests;
