//! Workspace-scoped persistence in `owned_collections/workspace_config` plus built-in catalog merge.
use crate::{fail, fail_status, PrivacyHost, Result};
use runtime_extension_sdk::{
    PrivacyMaskingBuiltinRuleDescriptorDto, PrivacyMaskingRuleDto, PrivacyMaskingRuleKind,
    PrivacyMaskingWorkspacePolicyDto,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

fn target() -> Value {
    json!({
        "kind": "owned_collection",
        "collection_code": "workspace_config"
    })
}

fn str_val(value: &str) -> Value {
    json!({ "type": "string", "value": value })
}

fn workspace_filter(workspace_id: &str) -> Value {
    json!([{
        "field": "workspace_id",
        "operator": "equal",
        "value": str_val(workspace_id)
    }])
}

/// Resolves the trusted workspace ID exclusively from host-authenticated caller context.
pub(crate) async fn require_workspace_id(host: &dyn PrivacyHost) -> Result<String> {
    let caller = host
        .inspect_caller()
        .await?
        .ok_or_else(|| fail_status("privacy_masking_caller_required", 401))?;
    let ws = caller.current_workspace_id.trim().to_string();
    if ws.is_empty() {
        return Err(fail_status("privacy_masking_workspace_required", 400));
    }
    Ok(ws)
}

pub(crate) struct LoadedWorkspacePolicy {
    pub workspace_id: String,
    pub exists_in_store: bool,
    pub policy: PrivacyMaskingWorkspacePolicyDto,
    pub builtin_catalog: Vec<PrivacyMaskingBuiltinRuleDescriptorDto>,
}

/// Loads the workspace policy from `owned_collections` and merges the host's built-in rule catalog
/// so newly installed workspaces or host upgrades automatically surface all built-in rules.
pub(crate) async fn load_workspace_policy(host: &dyn PrivacyHost) -> Result<LoadedWorkspacePolicy> {
    let workspace_id = require_workspace_id(host).await?;
    let builtin_catalog = host.list_builtin_rules().await?;

    let mut op = json!({
        "operation": "find_one",
        "fields": ["workspace_id", "policy_json", "updated_at"],
        "filters": workspace_filter(&workspace_id)
    });
    op["target"] = target();
    let result = host.plugin_data(op).await?;

    let (exists_in_store, mut policy) = match result.get("row") {
        Some(Value::Null) | None => (
            false,
            PrivacyMaskingWorkspacePolicyDto {
                enabled: true,
                allowlist: Vec::new(),
                rules: Vec::new(),
                subject_bindings: Vec::new(),
            },
        ),
        Some(row) => {
            let raw = row
                .pointer("/values/policy_json/value")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("plugin_data_policy_corrupt"))?;
            let parsed: PrivacyMaskingWorkspacePolicyDto =
                serde_json::from_str(raw).map_err(|_| fail("plugin_data_policy_corrupt"))?;
            (true, parsed)
        }
    };

    merge_builtin_rules(&mut policy, &builtin_catalog);

    Ok(LoadedWorkspacePolicy {
        workspace_id,
        exists_in_store,
        policy,
        builtin_catalog,
    })
}

/// Ensures every host built-in rule exists in `policy.rules` while preserving user toggles & priorities.
pub(crate) fn merge_builtin_rules(
    policy: &mut PrivacyMaskingWorkspacePolicyDto,
    catalog: &[PrivacyMaskingBuiltinRuleDescriptorDto],
) {
    let existing_builtins: HashSet<String> = policy
        .rules
        .iter()
        .filter(|r| r.kind == PrivacyMaskingRuleKind::Builtin)
        .filter_map(|r| r.builtin_code.clone())
        .collect();

    for (idx, desc) in catalog.iter().enumerate() {
        if !existing_builtins.contains(&desc.builtin_code) {
            policy.rules.push(PrivacyMaskingRuleDto {
                rule_id: desc.builtin_code.clone(),
                name: desc.display_name_zh.clone(),
                kind: PrivacyMaskingRuleKind::Builtin,
                builtin_code: Some(desc.builtin_code.clone()),
                placeholder_kind: desc.placeholder_kind.clone(),
                pattern: None,
                enabled: desc.default_enabled,
                priority: ((idx + 1) * 10) as i32,
            });
        }
    }

    policy.rules.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
}

/// Persists `policy` into `owned_collections` for `workspace_id` after host `sync_policy` succeeded.
pub(crate) async fn save_workspace_policy(
    host: &dyn PrivacyHost,
    workspace_id: &str,
    exists_in_store: bool,
    policy: &PrivacyMaskingWorkspacePolicyDto,
) -> Result<()> {
    let serialized =
        serde_json::to_string(policy).map_err(|_| fail("privacy_policy_serialize_failed"))?;
    let now = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

    let values = json!({
        "workspace_id": str_val(workspace_id),
        "policy_json": str_val(&serialized),
        "updated_at": str_val(&now)
    });

    let mut op = if exists_in_store {
        json!({
            "operation": "update",
            "filters": workspace_filter(workspace_id),
            "values": values
        })
    } else {
        json!({
            "operation": "insert",
            "values": values
        })
    };
    op["target"] = target();

    let result = host.plugin_data(op).await?;
    let affected = result.get("affected").and_then(Value::as_u64).unwrap_or(0);
    if affected != 1 {
        // Fallback insert if concurrent record didn't exist yet on update
        if exists_in_store && affected == 0 {
            let mut insert_op = json!({
                "operation": "insert",
                "values": {
                    "workspace_id": str_val(workspace_id),
                    "policy_json": str_val(&serialized),
                    "updated_at": str_val(&now)
                }
            });
            insert_op["target"] = target();
            let inserted = host.plugin_data(insert_op).await?;
            if inserted.get("affected").and_then(Value::as_u64).unwrap_or(0) == 1 {
                return Ok(());
            }
        }
        return Err(fail("privacy_policy_store_conflict"));
    }
    Ok(())
}
