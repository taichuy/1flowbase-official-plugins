//! Managed service operation handlers for `@taichuy/privacy-masking`.
use crate::{
    fail_status,
    store::{self, Edit, ALL_LOGS_NAME},
    PrivacyHost, Result,
};
use runtime_extension_sdk::{
    PrivacyMaskingLogsQuery, PrivacyMaskingRuleDto, PrivacyMaskingRuleKind, PrivacyMaskingRuleMode,
    PrivacyMaskingSubjectBindingDto, PrivacyMaskingSubjectKind, PrivacyMaskingWorkspacePolicyDto,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSettingsBody {
    enabled: Option<bool>,
    allowlist: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRuleBody {
    name: String,
    placeholder_kind: String,
    pattern: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_custom_priority")]
    priority: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateRuleBody {
    name: Option<String>,
    placeholder_kind: Option<String>,
    pattern: Option<String>,
    enabled: Option<bool>,
    priority: Option<i32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftRuleBody {
    #[serde(default)]
    name: Option<String>,
    placeholder_kind: String,
    pattern: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewBody {
    text: String,
    #[serde(default = "default_true")]
    restore_output: bool,
    #[serde(default)]
    draft_rule: Option<DraftRuleBody>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpsertSubjectBindingBody {
    #[serde(default)]
    create_only: bool,
    subject_name: Option<String>,
    enabled: Option<bool>,
    restore_output: Option<bool>,
    rule_mode: Option<PrivacyMaskingRuleMode>,
    rule_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogsQueryBody {
    subject_kind: Option<PrivacyMaskingSubjectKind>,
    subject_id: Option<String>,
    placeholder_kind: Option<String>,
    rule_id: Option<String>,
    flow_run_id: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_custom_priority() -> i32 {
    200
}

fn parse_body<T: serde::de::DeserializeOwned>(payload: &Value) -> Result<T> {
    let body = payload.get("body").cloned().unwrap_or_else(|| json!({}));
    serde_json::from_value(body).map_err(|_| fail_status("privacy_masking_invalid_input", 400))
}

fn path_str<'a>(payload: &'a Value, key: &str) -> Result<&'a str> {
    payload
        .pointer(&format!("/path/{key}"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| fail_status("privacy_masking_invalid_path", 400))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportBody {
    workspace_id: String,
    policy: Value,
    #[serde(default)]
    builtin_override_ids: Vec<String>,
}

async fn validate_custom_rule(host: &dyn PrivacyHost, rule: &PrivacyMaskingRuleDto) -> Result<()> {
    if rule.kind == PrivacyMaskingRuleKind::CustomRegex {
        host.preview_masking(
            String::new(),
            Some(PrivacyMaskingWorkspacePolicyDto {
                enabled: true,
                rules: vec![rule.clone()],
                ..Default::default()
            }),
            false,
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn execute(
    host: &dyn PrivacyHost,
    handler: &str,
    payload: Value,
) -> Result<Value> {
    match handler {
        "state_get" => state_get(host).await,
        "publish_retry" => {
            let mut loaded = store::load_workspace_policy(host).await?;
            let publication = loaded.publish(host).await;
            Ok(json!({"success":true, "publication":publication, "sync":publication.sync}))
        }
        "import_policy" => {
            let body: ImportBody = parse_body(&payload)?;
            let publication = store::import_snapshot(
                host,
                &body.workspace_id,
                store::parse_snapshot(body.policy)?,
                &body.builtin_override_ids,
            )
            .await?;
            Ok(json!({"success":true, "publication":publication}))
        }
        "rollback_export" => {
            let loaded = store::read_workspace_policy(host).await?;
            loaded.rollback_export(host).await?;
            Ok(json!({"success":true, "publication":loaded.publication()}))
        }
        "settings_update" => settings_update(host, parse_body(&payload)?).await,
        "rules_create" => rules_create(host, parse_body(&payload)?).await,
        "rules_update" => {
            let rule_id = path_str(&payload, "rule_id")?.to_string();
            rules_update(host, &rule_id, parse_body(&payload)?).await
        }
        "rules_delete" => {
            let rule_id = path_str(&payload, "rule_id")?.to_string();
            rules_delete(host, &rule_id).await
        }
        "preview" => preview(host, parse_body(&payload)?).await,
        "subjects_list" => {
            let candidates = match payload.pointer("/query/view") {
                None => false,
                Some(view) if view == "candidates" => true,
                Some(_) => return Err(fail_status("privacy_masking_invalid_input", 400)),
            };
            subjects_list(host, candidates).await
        }
        "subject_binding_upsert" => {
            let (subject_kind, subject_id) = subject_path(&payload)?;
            subject_binding_upsert(host, subject_kind, subject_id, parse_body(&payload)?).await
        }
        "subject_binding_delete" => {
            let (subject_kind, subject_id) = subject_path(&payload)?;
            subject_binding_delete(host, subject_kind, subject_id).await
        }
        "logs_query" => logs_query(host, parse_body(&payload)?).await,
        _ => Err(fail_status("privacy_masking_unknown_handler", 404)),
    }
}

async fn state_get(host: &dyn PrivacyHost) -> Result<Value> {
    let loaded = store::read_workspace_policy(host).await?;
    Ok(json!({
        "success": true,
        "workspace_id": loaded.workspace_id,
        "enabled": loaded.policy.enabled,
        "allowlist": loaded.policy.allowlist,
        "rules": loaded.policy.rules,
        "builtin_catalog": loaded.builtin_catalog,
        "subject_bindings": loaded.policy.subject_bindings,
        "publication": loaded.publication()
    }))
}

async fn settings_update(host: &dyn PrivacyHost, body: UpdateSettingsBody) -> Result<Value> {
    let mut loaded = store::load_workspace_policy(host).await?;
    if let Some(enabled) = body.enabled {
        loaded.policy.enabled = enabled;
    }
    if let Some(allowlist) = body.allowlist {
        let mut cleaned = Vec::new();
        for entry in allowlist {
            let trimmed = entry.trim();
            if !trimmed.is_empty()
                && !cleaned
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
            {
                cleaned.push(trimmed.to_string());
            }
        }
        loaded.policy.allowlist = cleaned;
    }
    let publication = loaded.save_and_publish(host, Edit::Settings).await?;
    Ok(json!({
        "success": true,
        "enabled": loaded.policy.enabled,
        "allowlist": loaded.policy.allowlist,
        "sync": publication.sync,
        "publication": publication
    }))
}

async fn rules_create(host: &dyn PrivacyHost, body: CreateRuleBody) -> Result<Value> {
    let name = body.name.trim();
    let placeholder_kind = body.placeholder_kind.trim();
    let pattern = body.pattern.trim();
    if name.is_empty() || placeholder_kind.is_empty() || pattern.is_empty() {
        return Err(fail_status("privacy_rule_fields_required", 400));
    }

    let mut loaded = store::load_workspace_policy(host).await?;
    let rule = PrivacyMaskingRuleDto {
        rule_id: format!("custom_{}", Uuid::new_v4().simple()),
        name: name.to_string(),
        kind: PrivacyMaskingRuleKind::CustomRegex,
        builtin_code: None,
        placeholder_kind: placeholder_kind.to_ascii_uppercase(),
        pattern: Some(pattern.to_string()),
        enabled: body.enabled,
        priority: body.priority,
    };
    validate_custom_rule(host, &rule).await?;
    loaded.policy.rules.push(rule.clone());

    let publication = loaded.save_and_publish(host, Edit::PutRule(&rule)).await?;

    Ok(json!({
        "success": true,
        "rule": rule,
        "rules": loaded.policy.rules,
        "sync": publication.sync,
        "publication": publication
    }))
}

async fn rules_update(
    host: &dyn PrivacyHost,
    rule_id: &str,
    body: UpdateRuleBody,
) -> Result<Value> {
    let mut loaded = store::load_workspace_policy(host).await?;
    let idx = loaded
        .policy
        .rules
        .iter()
        .position(|r| r.rule_id == rule_id)
        .ok_or_else(|| fail_status("privacy_rule_not_found", 404))?;

    let validate_regex = body.pattern.is_some() || body.placeholder_kind.is_some();
    let mut updated_rule = loaded.policy.rules[idx].clone();
    {
        let rule = &mut updated_rule;
        if let Some(enabled) = body.enabled {
            rule.enabled = enabled;
        }
        if let Some(priority) = body.priority {
            rule.priority = priority;
        }
        if rule.kind == PrivacyMaskingRuleKind::CustomRegex {
            if let Some(name) = body.name {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return Err(fail_status("privacy_rule_fields_required", 400));
                }
                rule.name = trimmed.to_string();
            }
            if let Some(placeholder_kind) = body.placeholder_kind {
                let trimmed = placeholder_kind.trim();
                if trimmed.is_empty() {
                    return Err(fail_status("privacy_rule_fields_required", 400));
                }
                rule.placeholder_kind = trimmed.to_ascii_uppercase();
            }
            if let Some(pattern) = body.pattern {
                let trimmed = pattern.trim();
                if trimmed.is_empty() {
                    return Err(fail_status("privacy_custom_regex_empty", 400));
                }
                rule.pattern = Some(trimmed.to_string());
            }
        }
    }
    if validate_regex {
        validate_custom_rule(host, &updated_rule).await?;
    }
    loaded.policy.rules[idx] = updated_rule.clone();

    let publication = loaded
        .save_and_publish(host, Edit::PutRule(&updated_rule))
        .await?;

    Ok(json!({
        "success": true,
        "rule": updated_rule,
        "rules": loaded.policy.rules,
        "sync": publication.sync,
        "publication": publication
    }))
}

async fn rules_delete(host: &dyn PrivacyHost, rule_id: &str) -> Result<Value> {
    let mut loaded = store::load_workspace_policy(host).await?;
    let idx = loaded
        .policy
        .rules
        .iter()
        .position(|r| r.rule_id == rule_id)
        .ok_or_else(|| fail_status("privacy_rule_not_found", 404))?;

    if loaded.policy.rules[idx].kind == PrivacyMaskingRuleKind::Builtin {
        return Err(fail_status("builtin_rule_cannot_delete", 400));
    }
    loaded.policy.rules.remove(idx);
    for binding in &mut loaded.policy.subject_bindings {
        binding.rule_ids.retain(|id| id != rule_id);
    }

    let publication = loaded
        .save_and_publish(host, Edit::DeleteRule(rule_id))
        .await?;

    Ok(json!({
        "success": true,
        "rules": loaded.policy.rules,
        "sync": publication.sync,
        "publication": publication
    }))
}

async fn preview(host: &dyn PrivacyHost, body: PreviewBody) -> Result<Value> {
    let mut loaded = store::read_workspace_policy(host).await?;
    let override_policy = if let Some(draft) = body.draft_rule {
        let pattern = draft.pattern.trim();
        let placeholder_kind = draft.placeholder_kind.trim();
        if pattern.is_empty() || placeholder_kind.is_empty() {
            return Err(fail_status("privacy_rule_fields_required", 400));
        }
        PrivacyMaskingWorkspacePolicyDto {
            enabled: true,
            allowlist: loaded.policy.allowlist.clone(),
            rules: vec![PrivacyMaskingRuleDto {
                rule_id: "draft_preview".to_string(),
                name: draft
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Draft Regex")
                    .to_string(),
                kind: PrivacyMaskingRuleKind::CustomRegex,
                builtin_code: None,
                placeholder_kind: placeholder_kind.to_ascii_uppercase(),
                pattern: Some(pattern.to_string()),
                enabled: true,
                priority: 1,
            }],
            output_bindings: vec![],
            subject_bindings: Vec::new(),
        }
    } else {
        loaded.policy.enabled = true;
        loaded.policy
    };

    let result = host
        .preview_masking(body.text, Some(override_policy), body.restore_output)
        .await?;

    Ok(json!({
        "success": true,
        "masked_text": result.masked_text,
        "restored_text": result.restored_text,
        "hits": result.hits,
        "total_hits": result.total_hits
    }))
}

const ALL_LOGS: &str = PrivacyMaskingSubjectKind::AGENT_LOG_ALL_ID;

fn subject_path(payload: &Value) -> Result<(PrivacyMaskingSubjectKind, &str)> {
    let kind = PrivacyMaskingSubjectKind::parse(path_str(payload, "subject_kind")?)
        .ok_or_else(|| fail_status("privacy_subject_kind_invalid", 400))?;
    let id = path_str(payload, "subject_id")?;
    if kind == PrivacyMaskingSubjectKind::AgentLogs
        && (payload.pointer("/path/subject_id").and_then(Value::as_str) != Some(id)
            || id != ALL_LOGS)
    {
        return Err(fail_status("privacy_subject_id_invalid", 400));
    }
    Ok((kind, id))
}

async fn subjects_list(host: &dyn PrivacyHost, candidates: bool) -> Result<Value> {
    let loaded = store::read_workspace_policy(host).await?;
    let subjects = host.list_subjects().await?;
    let mut bindings: HashMap<_, _> = loaded
        .policy
        .subject_bindings
        .iter()
        .map(|binding| ((binding.subject_kind, binding.subject_id.clone()), binding))
        .collect();

    let mut model_provider_instances: Vec<Value> = subjects
        .model_provider_instances
        .into_iter()
        .filter_map(|inst| {
            let binding = bindings.remove(&(
                PrivacyMaskingSubjectKind::ModelProviderInstance,
                inst.instance_id.clone(),
            ));
            (binding.is_none() == candidates).then(|| {
                json!({
                    "instance_id": inst.instance_id,
                    "display_name": inst.display_name,
                    "provider_code": inst.provider_code,
                    "protocol": inst.protocol,
                    "status": inst.status,
                    "enabled_model_ids": inst.enabled_model_ids,
                    "binding": binding
                })
            })
        })
        .collect();
    let mut agent_flows: Vec<Value> = subjects
        .agent_flows
        .into_iter()
        .filter_map(|flow| {
            let binding = bindings.remove(&(
                PrivacyMaskingSubjectKind::AgentFlow,
                flow.application_id.clone(),
            ));
            (binding.is_none() == candidates).then(|| {
                json!({
                    "application_id": flow.application_id,
                    "name": flow.name,
                    "status": flow.status,
                    "binding": binding
                })
            })
        })
        .collect();

    let mut agent_logs = Vec::new();
    let global = bindings.remove(&(PrivacyMaskingSubjectKind::AgentLogs, ALL_LOGS.to_owned()));
    if global.is_none() == candidates {
        agent_logs.push(json!({"subject_id": ALL_LOGS,"name": ALL_LOGS_NAME,"binding": global}));
    }

    // A persisted binding can outlive its target. Keep it visible for cleanup.
    if !candidates {
        for binding in &loaded.policy.subject_bindings {
            if !bindings.contains_key(&(binding.subject_kind, binding.subject_id.clone())) {
                continue;
            }
            let name = if binding.subject_name.is_empty() {
                &binding.subject_id
            } else {
                &binding.subject_name
            };
            match binding.subject_kind {
                PrivacyMaskingSubjectKind::AgentLogs => {}
                PrivacyMaskingSubjectKind::ModelProviderInstance => {
                    model_provider_instances.push(json!({
                        "instance_id": binding.subject_id,
                        "display_name": name,
                        "provider_code": null,
                        "protocol": null,
                        "status": null,
                        "enabled_model_ids": [],
                        "binding": binding
                    }))
                }
                PrivacyMaskingSubjectKind::AgentFlow => agent_flows.push(json!({
                    "application_id": binding.subject_id,
                    "name": name,
                    "status": null,
                    "binding": binding
                })),
            }
        }
    }

    Ok(json!({
        "success": true,
        "model_provider_instances": model_provider_instances,
        "agent_flows": agent_flows,
        "agent_logs": agent_logs
    }))
}

async fn subject_binding_upsert(
    host: &dyn PrivacyHost,
    subject_kind: PrivacyMaskingSubjectKind,
    subject_id: &str,
    body: UpsertSubjectBindingBody,
) -> Result<Value> {
    let log_name =
        (subject_kind == PrivacyMaskingSubjectKind::AgentLogs).then(|| ALL_LOGS_NAME.to_owned());
    let mut loaded = store::load_workspace_policy(host).await?;

    let existing = loaded
        .policy
        .subject_bindings
        .iter()
        .position(|b| b.subject_kind == subject_kind && b.subject_id == subject_id);
    let mut binding = if let Some(index) = existing {
        if body.create_only {
            return Err(fail_status("privacy_subject_binding_exists", 409));
        }
        let mut updated = loaded.policy.subject_bindings[index].clone();
        if let Some(name) = body.subject_name {
            updated.subject_name = name.trim().to_string();
        }
        if let Some(enabled) = body.enabled {
            updated.enabled = enabled;
        }
        if let Some(restore_output) = body.restore_output {
            updated.restore_output = restore_output;
        }
        if let Some(rule_mode) = body.rule_mode {
            updated.rule_mode = rule_mode;
        }
        if let Some(rule_ids) = body.rule_ids {
            updated.rule_ids = rule_ids;
        }
        updated
    } else {
        let exists = match subject_kind {
            PrivacyMaskingSubjectKind::AgentLogs => log_name.is_some(),
            PrivacyMaskingSubjectKind::ModelProviderInstance => host
                .list_subjects()
                .await?
                .model_provider_instances
                .iter()
                .any(|s| s.instance_id == subject_id),
            PrivacyMaskingSubjectKind::AgentFlow => host
                .list_subjects()
                .await?
                .agent_flows
                .iter()
                .any(|s| s.application_id == subject_id),
        };
        if !exists {
            return Err(fail_status("privacy_subject_not_found", 404));
        }
        PrivacyMaskingSubjectBindingDto {
            binding_id: format!("bind_{}_{}", subject_kind.as_str(), subject_id),
            subject_kind,
            subject_id: subject_id.to_string(),
            subject_name: body.subject_name.unwrap_or_default().trim().to_string(),
            enabled: body.enabled.unwrap_or(true),
            // Locked decision #2: bidirectional restoration defaults to ON
            restore_output: body.restore_output.unwrap_or(true),
            rule_mode: body.rule_mode.unwrap_or(PrivacyMaskingRuleMode::AllEnabled),
            rule_ids: body.rule_ids.unwrap_or_default(),
        }
    };

    if let Some(name) = log_name {
        if binding.enabled
            && binding.rule_mode == PrivacyMaskingRuleMode::SelectedRules
            && binding.rule_ids.is_empty()
        {
            return Err(fail_status("privacy_agent_logs_rules_required", 400));
        }
        binding.subject_name = name;
        binding.restore_output = false;
    }
    binding.rule_ids.sort_unstable();
    binding.rule_ids.dedup();
    if let Some(index) = existing {
        loaded.policy.subject_bindings[index] = binding.clone();
    } else {
        loaded.policy.subject_bindings.push(binding.clone());
    }
    let publication = loaded
        .save_and_publish(host, Edit::PutBinding(&binding))
        .await?;

    Ok(json!({
        "success": true,
        "binding": binding,
        "sync": publication.sync,
        "publication": publication
    }))
}

async fn subject_binding_delete(
    host: &dyn PrivacyHost,
    subject_kind: PrivacyMaskingSubjectKind,
    subject_id: &str,
) -> Result<Value> {
    let mut loaded = store::load_workspace_policy(host).await?;
    loaded
        .policy
        .subject_bindings
        .retain(|b| !(b.subject_kind == subject_kind && b.subject_id == subject_id));
    let publication = loaded
        .save_and_publish(host, Edit::DeleteBinding(subject_kind, subject_id))
        .await?;

    Ok(json!({
        "success": true,
        "sync": publication.sync,
        "publication": publication
    }))
}

async fn logs_query(host: &dyn PrivacyHost, body: LogsQueryBody) -> Result<Value> {
    let _ = store::require_workspace_id(host).await?;
    let page = host
        .list_logs(PrivacyMaskingLogsQuery {
            subject_kind: body.subject_kind,
            subject_id: body.subject_id,
            placeholder_kind: body.placeholder_kind,
            rule_id: body.rule_id,
            flow_run_id: body.flow_run_id,
            limit: body.limit,
            cursor: body.cursor,
        })
        .await?;

    Ok(json!({
        "success": true,
        "items": page.items,
        "next_cursor": page.next_cursor
    }))
}
