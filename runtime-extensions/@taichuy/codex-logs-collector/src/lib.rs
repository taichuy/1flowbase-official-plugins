//! Codex private rollout format adapter; delivery belongs to the shared SDK.
use agent_logs_collector::{
    AgentLogEvent, AgentLogEventKind as Kind, AgentLogUsage, AgentLogUsageBasis, Position,
    SourceAdapter,
};
use anyhow::{ensure, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct CodexAdapter {
    pub codex_home: PathBuf,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexContext {
    session: String,
    provider: Option<String>,
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    turn: Option<String>,
    parent: Option<String>,
    inherited_before: Option<i64>,
}
fn string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}
fn text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => Some(
            items
                .iter()
                .map(|item| item.get("text").and_then(Value::as_str).unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => Some(value.to_string()),
    }
}
// Codex context-fragments::to_annotated_content defines positional classifications;
// missing entries are unknown. Legacy rollouts without classifications keep their role.
fn user_message_events(payload: &Value, mut event: AgentLogEvent) -> Vec<AgentLogEvent> {
    let Some(kinds) =
        payload["internal_chat_message_metadata_passthrough"]["content_item_kinds"].as_array()
    else {
        event.kind = Kind::User;
        return vec![event];
    };
    let Some(parts) = payload["content"].as_array() else {
        return vec![event];
    };
    let mut user = Vec::new();
    let mut context = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let target = if matches!(
            kinds.get(index).and_then(Value::as_str),
            Some("user.text" | "user.image" | "user.audio" | "user.answered_question")
        ) {
            &mut user
        } else {
            &mut context
        };
        target.push(part.clone());
    }
    let mut events = Vec::new();
    if !context.is_empty() {
        let mut injected = event.clone();
        injected.content = text(&Value::Array(context));
        events.push(injected);
    }
    if !user.is_empty() {
        event.kind = Kind::User;
        event.content = text(&Value::Array(user));
        events.push(event);
    } else if events.is_empty() {
        events.push(event);
    }
    events
}

// Match Codex protocol::plaintext_agent_message_content: a mixed encrypted message
// is not a complete readable request. Preserve its entire original payload in raw.
fn agent_message_text(payload: &Value) -> Option<String> {
    let parts = payload["content"].as_array()?;
    let mut texts = Vec::new();
    for part in parts {
        if part["type"] != "input_text" {
            return None;
        }
        texts.push(part["text"].as_str()?);
    }
    let content = texts.join("\n");
    (!content.trim().is_empty()).then_some(content)
}

fn usage(value: &Value, basis: AgentLogUsageBasis, response_id: Option<String>) -> AgentLogUsage {
    let count = |key: &str| {
        value[key]
            .as_i64()
            .filter(|v| *v >= 0 && *v <= 9_007_199_254_740_991)
    };
    AgentLogUsage {
        basis,
        response_id,
        input_tokens: count("input_tokens"),
        output_tokens: count("output_tokens"),
        input_cache_hit_tokens: count("cached_input_tokens"),
        cache_write_tokens: count("cache_write_input_tokens"),
        total_tokens: count("total_tokens"),
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        _ => true,
    }
}
impl SourceAdapter for CodexAdapter {
    type Context = CodexContext;
    fn source_client(&self) -> &'static str {
        "codex"
    }
    fn roots(&self, source: &Path) -> Vec<PathBuf> {
        // Configuration persists the selected path, not the install-time environment.
        // Service environments may have a different CODEX_HOME; inspect only directory
        // entry metadata so Codex's unrelated history.jsonl is never parsed as rollout.
        let has_entry = |name: &str, directory: bool| {
            std::fs::symlink_metadata(source.join(name)).is_ok_and(|meta| {
                !meta.file_type().is_symlink()
                    && if directory {
                        meta.is_dir()
                    } else {
                        meta.is_file()
                    }
            })
        };
        let explicit_file = source
            .extension()
            .is_some_and(|extension| extension == "jsonl");
        let codex_root = source == self.codex_home
            || has_entry("config.toml", false)
            || has_entry("history.jsonl", false)
            || has_entry("sessions", true)
            || has_entry("archived_sessions", true);
        if !explicit_file && codex_root {
            vec![source.join("sessions"), source.join("archived_sessions")]
        } else {
            vec![source.to_owned()]
        }
    }
    fn create_context(&self, first: &Value) -> Result<Self::Context> {
        ensure!(
            first["type"] == "session_meta",
            "Codex rollout must begin with session_meta and id"
        );
        let meta = &first["payload"];
        let session = string(&meta["id"])
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Codex rollout must begin with session_meta and id"))?;
        Ok(CodexContext {
            session,
            provider: string(&meta["model_provider"]),
            model: None,
            reasoning_effort: None,
            turn: None,
            parent: None,
            inherited_before: meta["subagent_history_start_ordinal"]
                .as_i64()
                .or_else(|| meta["forked_from_ordinal_exclusive"].as_i64()),
        })
    }
    fn convert(
        &self,
        record: &Position,
        context: &mut Self::Context,
    ) -> Result<Vec<AgentLogEvent>> {
        let line = &record.line;
        let p = &line["payload"];
        let inherited = truthy(&line["metadata"]["inherited_user_message"])
            || truthy(&p["inherited"])
            || context
                .inherited_before
                .zip(line["ordinal"].as_i64())
                .is_some_and(|(before, ordinal)| ordinal < before);
        let line_type = line["type"].as_str().unwrap_or("");
        let payload_type = p["type"].as_str().unwrap_or("");
        let explicit = if inherited {
            None
        } else {
            // Responses API passthrough metadata has a different identity namespace.
            // It cannot establish or replace a Codex task/turn identity.
            string(&p["turn_id"]).filter(|id| !id.is_empty())
        };
        if explicit.as_ref().is_some_and(|s| !s.is_empty()) {
            let starts_turn = line_type == "turn_context"
                || (line_type == "event_msg"
                    && matches!(payload_type, "task_started" | "turn_started"));
            if starts_turn && context.turn != explicit {
                context.model = None;
                context.reasoning_effort = None;
                context.parent = None;
            }
            context.turn = explicit.clone();
        }
        if !inherited
            && (line_type == "turn_context"
                || (line_type == "event_msg"
                    && matches!(payload_type, "task_started" | "turn_started")))
        {
            context.turn = string(&p["turn_id"]).or_else(|| context.turn.clone());
            context.parent = string(&p["parent_turn_id"]).or_else(|| {
                string(&p["root_turn_id"]).filter(|root| Some(root) != context.turn.as_ref())
            });
            context.model = string(&p["model"]).or_else(|| context.model.clone());
            context.provider = string(&p["model_provider"]).or_else(|| context.provider.clone());
            if line_type == "turn_context" {
                context.reasoning_effort = string(&p["effort"]);
            }
        }
        if !inherited && line_type == "token_usage_record" {
            context.turn = string(&p["turn_id"]).or_else(|| context.turn.clone());
            if let Some(root) = string(&p["root_turn_id"])
                .filter(|root| !root.is_empty() && Some(root) != context.turn.as_ref())
            {
                context.parent = Some(root);
            }
        }
        let occurred_at = string(&line["timestamp"])
            .ok_or_else(|| anyhow::anyhow!("Rollout event lacks a valid source timestamp"))?;
        time::OffsetDateTime::parse(&occurred_at, &time::format_description::well_known::Rfc3339)
            .map_err(|_| anyhow::anyhow!("Rollout event lacks a valid source timestamp"))?;
        let mut event = AgentLogEvent {
            event_id: String::new(),
            source_session_id: context.session.clone(),
            source_task_id: explicit
                .or_else(|| context.turn.clone())
                .unwrap_or_default(),
            parent_source_task_id: context.parent.clone(),
            sequence: 0,
            occurred_at,
            kind: Kind::Context,
            content: None,
            phase: None,
            name: None,
            call_id: None,
            model_id: context.model.clone(),
            reasoning_effort: context.reasoning_effort.clone(),
            provider_code: context.provider.clone(),
            usage: None,
            inherited,
            raw: line.clone(),
        };
        match line_type {
            "session_meta" => {
                if let Some(base) =
                    string(&p["base_instructions"]["text"]).filter(|s| !s.trim().is_empty())
                {
                    event.kind = Kind::System;
                    event.name = Some("base_instructions".into());
                    event.content = Some(base);
                }
            }
            "response_item" => match payload_type {
                "message" => {
                    event.kind = match p["role"].as_str().unwrap_or("") {
                        "user" => Kind::Context,
                        "assistant" => Kind::Assistant,
                        role @ ("system" | "developer") => {
                            event.name = Some(role.into());
                            Kind::System
                        }
                        _ => Kind::Context,
                    };
                    event.content = text(&p["content"]);
                    event.phase = string(&p["phase"]);
                    if p["role"] == "user" {
                        return Ok(user_message_events(p, event));
                    }
                }
                "agent_message" => {
                    event.content = agent_message_text(p);
                    event.name = string(&p["author"]);
                }
                "function_call"
                | "custom_tool_call"
                | "local_shell_call"
                | "web_search_call"
                | "image_generation_call" => {
                    event.kind = Kind::ToolCall;
                    event.name = string(&p["name"]).or_else(|| Some(payload_type.into()));
                    event.call_id = string(&p["call_id"]).or_else(|| string(&p["id"]));
                    event.content = text(
                        p.get("arguments")
                            .filter(|v| !v.is_null())
                            .or_else(|| p.get("input").filter(|v| !v.is_null()))
                            .or_else(|| p.get("action"))
                            .unwrap_or(&Value::Null),
                    );
                }
                "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
                    event.kind = Kind::ToolResult;
                    event.call_id = string(&p["call_id"]);
                    event.content = text(&p["output"]);
                }
                _ => {}
            },
            "token_usage_record" => {
                event.kind = Kind::Usage;
                event.usage = Some(usage(
                    &p["usage"],
                    AgentLogUsageBasis::Delta,
                    string(&p["response_id"]).filter(|s| !s.is_empty()),
                ));
            }
            "event_msg" => match payload_type {
                "token_count" if !p["info"]["total_token_usage"].is_null() => {
                    event.kind = Kind::Usage;
                    event.usage = Some(usage(
                        &p["info"]["total_token_usage"],
                        AgentLogUsageBasis::Cumulative,
                        None,
                    ));
                }
                "item_completed" if p["item"]["type"] == "UserMessage" => {
                    let parts = p["item"]["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str())
                        .collect::<Vec<_>>();
                    let input = parts.join("\n");
                    if !input.trim().is_empty() {
                        event.kind = Kind::User;
                        event.content = Some(input);
                    }
                }
                "user_message" => {
                    event.kind = Kind::User;
                    event.content = text(&p["message"]);
                }
                "agent_message" => {
                    event.content = text(&p["message"]);
                    event.phase = string(&p["phase"]);
                }
                "task_complete" | "turn_complete" | "turn_aborted" => {
                    event.kind = Kind::TaskEnd;
                    if payload_type == "turn_aborted" {
                        event.phase = Some("cancelled".into());
                    } else if let Some(final_text) =
                        string(&p["last_agent_message"]).filter(|s| !s.trim().is_empty())
                    {
                        event.phase = Some("final_answer".into());
                        event.content = Some(final_text);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        if !inherited && event.kind == Kind::TaskEnd {
            context.turn = None;
            context.parent = None;
        }
        Ok(vec![event])
    }
}
#[cfg(test)]
#[path = "_tests/adapter.rs"]
mod tests;

#[cfg(test)]
#[path = "_tests/message_classification.rs"]
mod message_classification_tests;
