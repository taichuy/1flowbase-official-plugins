//! Managed service operation handlers for `@taichuy/privacy-masking`.
use crate::{fail_status, store, PrivacyHost, Result};
use runtime_extension_sdk::{
    PrivacyMaskingLogsQuery, PrivacyMaskingRuleDto, PrivacyMaskingRuleKind,
    PrivacyMaskingRuleMode, PrivacyMaskingSubjectBindingDto, PrivacyMaskingSubjectKind,
    PrivacyMaskingSyncReceipt, PrivacyMaskingWorkspacePolicyDto,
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

fn sync_json(receipt: &PrivacyMaskingSyncReceipt) -> Value {
    json!({
        "policy_version": receipt.policy_version,
        "enabled_rule_count": receipt.enabled_rule_count,
        "active_subject_count": receipt.active_subject_count
    })
}

async fn sync_and_persist(
    host: &dyn PrivacyHost,
    workspace_id: &str,
    exists_in_store: bool,
    policy: &mut PrivacyMaskingWorkspacePolicyDto,
) -> Result<PrivacyMaskingSyncReceipt> {
    policy.rules.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
    // Sync to Host FIRST so regex validation/compilation fails closed before mutating owned_collections.
    let receipt = host.sync_policy(policy.clone()).await?;
    store::save_workspace_policy(host, workspace_id, exists_in_store, policy).await?;
    Ok(receipt)
}

pub(crate) async fn execute(host: &dyn PrivacyHost, handler: &str, payload: Value) -> Result<Value> {
    match handler {
        "state_get" => state_get(host).await,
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
        "subjects_list" => subjects_list(host).await,
        "subject_binding_upsert" => {
            let kind_raw = path_str(&payload, "subject_kind")?;
            let subject_kind = PrivacyMaskingSubjectKind::parse(kind_raw)
                .ok_or_else(|| fail_status("privacy_subject_kind_invalid", 400))?;
            let subject_id = path_str(&payload, "subject_id")?.to_string();
            subject_binding_upsert(host, subject_kind, &subject_id, parse_body(&payload)?).await
        }
        "subject_binding_delete" => {
            let kind_raw = path_str(&payload, "subject_kind")?;
            let subject_kind = PrivacyMaskingSubjectKind::parse(kind_raw)
                .ok_or_else(|| fail_status("privacy_subject_kind_invalid", 400))?;
            let subject_id = path_str(&payload, "subject_id")?.to_string();
            subject_binding_delete(host, subject_kind, &subject_id).await
        }
        "logs_query" => logs_query(host, parse_body(&payload)?).await,
        _ => Err(fail_status("privacy_masking_unknown_handler", 404)),
    }
}

async fn state_get(host: &dyn PrivacyHost) -> Result<Value> {
    let loaded = store::load_workspace_policy(host).await?;
    Ok(json!({
        "success": true,
        "workspace_id": loaded.workspace_id,
        "enabled": loaded.policy.enabled,
        "allowlist": loaded.policy.allowlist,
        "rules": loaded.policy.rules,
        "builtin_catalog": loaded.builtin_catalog,
        "subject_bindings": loaded.policy.subject_bindings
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
            if !trimmed.is_empty() && !cleaned.iter().any(|existing: &String| existing.eq_ignore_ascii_case(trimmed)) {
                cleaned.push(trimmed.to_string());
            }
        }
        loaded.policy.allowlist = cleaned;
    }
    let receipt = sync_and_persist(
        host,
        &loaded.workspace_id,
        loaded.exists_in_store,
        &mut loaded.policy,
    )
    .await?;
    Ok(json!({
        "success": true,
        "enabled": loaded.policy.enabled,
        "allowlist": loaded.policy.allowlist,
        "sync": sync_json(&receipt)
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
    loaded.policy.rules.push(rule.clone());

    let receipt = sync_and_persist(
        host,
        &loaded.workspace_id,
        loaded.exists_in_store,
        &mut loaded.policy,
    )
    .await?;

    Ok(json!({
        "success": true,
        "rule": rule,
        "rules": loaded.policy.rules,
        "sync": sync_json(&receipt)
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

    {
        let rule = &mut loaded.policy.rules[idx];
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
    let updated_rule = loaded.policy.rules[idx].clone();

    let receipt = sync_and_persist(
        host,
        &loaded.workspace_id,
        loaded.exists_in_store,
        &mut loaded.policy,
    )
    .await?;

    Ok(json!({
        "success": true,
        "rule": updated_rule,
        "rules": loaded.policy.rules,
        "sync": sync_json(&receipt)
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

    let receipt = sync_and_persist(
        host,
        &loaded.workspace_id,
        loaded.exists_in_store,
        &mut loaded.policy,
    )
    .await?;

    Ok(json!({
        "success": true,
        "rules": loaded.policy.rules,
        "sync": sync_json(&receipt)
    }))
}

async fn preview(host: &dyn PrivacyHost, body: PreviewBody) -> Result<Value> {
    let mut loaded = store::load_workspace_policy(host).await?;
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

async fn subjects_list(host: &dyn PrivacyHost) -> Result<Value> {
    let loaded = store::load_workspace_policy(host).await?;
    let subjects = host.list_subjects().await?;

    let mut binding_map: HashMap<(PrivacyMaskingSubjectKind, String), &PrivacyMaskingSubjectBindingDto> =
        HashMap::new();
    for binding in &loaded.policy.subject_bindings {
        binding_map.insert((binding.subject_kind, binding.subject_id.clone()), binding);
    }

    let model_provider_instances: Vec<Value> = subjects
        .model_provider_instances
        .into_iter()
        .map(|inst| {
            let binding = binding_map
                .get(&(PrivacyMaskingSubjectKind::ModelProviderInstance, inst.instance_id.clone()))
                .copied();
            json!({
                "instance_id": inst.instance_id,
                "display_name": inst.display_name,
                "provider_code": inst.provider_code,
                "protocol": inst.protocol,
                "status": inst.status,
                "enabled_model_ids": inst.enabled_model_ids,
                "binding": binding.map(|b| json!(b)).unwrap_or(Value::Null)
            })
        })
        .collect();

    let agent_flows: Vec<Value> = subjects
        .agent_flows
        .into_iter()
        .map(|flow| {
            let binding = binding_map
                .get(&(PrivacyMaskingSubjectKind::AgentFlow, flow.application_id.clone()))
                .copied();
            json!({
                "application_id": flow.application_id,
                "name": flow.name,
                "status": flow.status,
                "binding": binding.map(|b| json!(b)).unwrap_or(Value::Null)
            })
        })
        .collect();

    Ok(json!({
        "success": true,
        "model_provider_instances": model_provider_instances,
        "agent_flows": agent_flows
    }))
}

async fn subject_binding_upsert(
    host: &dyn PrivacyHost,
    subject_kind: PrivacyMaskingSubjectKind,
    subject_id: &str,
    body: UpsertSubjectBindingBody,
) -> Result<Value> {
    let mut loaded = store::load_workspace_policy(host).await?;

    let binding = if let Some(existing) = loaded
        .policy
        .subject_bindings
        .iter_mut()
        .find(|b| b.subject_kind == subject_kind && b.subject_id == subject_id)
    {
        if let Some(name) = body.subject_name {
            existing.subject_name = name.trim().to_string();
        }
        if let Some(enabled) = body.enabled {
            existing.enabled = enabled;
        }
        if let Some(restore_output) = body.restore_output {
            existing.restore_output = restore_output;
        }
        if let Some(rule_mode) = body.rule_mode {
            existing.rule_mode = rule_mode;
        }
        if let Some(rule_ids) = body.rule_ids {
            existing.rule_ids = rule_ids;
        }
        existing.clone()
    } else {
        let created = PrivacyMaskingSubjectBindingDto {
            binding_id: format!("bind_{}_{}", subject_kind.as_str(), subject_id),
            subject_kind,
            subject_id: subject_id.to_string(),
            subject_name: body.subject_name.unwrap_or_default().trim().to_string(),
            enabled: body.enabled.unwrap_or(true),
            // Locked decision #2: bidirectional restoration defaults to ON
            restore_output: body.restore_output.unwrap_or(true),
            rule_mode: body.rule_mode.unwrap_or(PrivacyMaskingRuleMode::AllEnabled),
            rule_ids: body.rule_ids.unwrap_or_default(),
        };
        loaded.policy.subject_bindings.push(created.clone());
        created
    };

    let receipt = sync_and_persist(
        host,
        &loaded.workspace_id,
        loaded.exists_in_store,
        &mut loaded.policy,
    )
    .await?;

    Ok(json!({
        "success": true,
        "binding": binding,
        "sync": sync_json(&receipt)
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

    let receipt = sync_and_persist(
        host,
        &loaded.workspace_id,
        loaded.exists_in_store,
        &mut loaded.policy,
    )
    .await?;

    Ok(json!({
        "success": true,
        "sync": sync_json(&receipt)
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
