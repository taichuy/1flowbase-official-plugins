//! Workspace-scoped persistence in `owned_collections/workspace_config` plus built-in catalog merge.
use crate::{fail, fail_status, workspace_lock::WorkspaceLock, Failure, PrivacyHost, Result};
use runtime_extension_sdk::{
    PrivacyMaskingBuiltinRuleDescriptorDto, PrivacyMaskingRuleDto, PrivacyMaskingRuleKind,
    PrivacyMaskingSyncReceipt, PrivacyMaskingWorkspacePolicyDto,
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
    previous: Option<StoredPolicy>,
    _lock: WorkspaceLock,
    pub policy: PrivacyMaskingWorkspacePolicyDto,
    pub builtin_catalog: Vec<PrivacyMaskingBuiltinRuleDescriptorDto>,
}

/// Loads the workspace policy from `owned_collections` and merges the host's built-in rule catalog
/// so newly installed workspaces or host upgrades automatically surface all built-in rules.
pub(crate) async fn load_workspace_policy(host: &dyn PrivacyHost) -> Result<LoadedWorkspacePolicy> {
    let workspace_id = require_workspace_id(host).await?;
    // Cover the read/modify/write, Host sync and compensation with the same guard.
    // Reads of config also wait rather than exposing the provisional write.
    let lock = WorkspaceLock::acquire(&workspace_id).await?;
    let builtin_catalog = host.list_builtin_rules().await?;

    let result = host
        .plugin_data(json!({
            "target": target(),
            "operation": "find_one",
            "fields": ["policy_json", "config_updated_at"],
            "filters": workspace_filter(&workspace_id)
        }))
        .await?;

    let previous = match result.get("row") {
        Some(Value::Null) => None,
        Some(row) => Some(StoredPolicy {
            policy_json: stored_string(row, "/values/policy_json/value")?,
            config_updated_at: stored_string(row, "/values/config_updated_at/value")?,
        }),
        None => return Err(fail("plugin_data_response")),
    };
    let mut policy = match &previous {
        Some(stored) => serde_json::from_str(&stored.policy_json)
            .map_err(|_| fail("plugin_data_policy_corrupt"))?,
        None => PrivacyMaskingWorkspacePolicyDto {
            enabled: true,
            allowlist: Vec::new(),
            rules: Vec::new(),
            subject_bindings: Vec::new(),
        },
    };

    merge_builtin_rules(&mut policy, &builtin_catalog);

    Ok(LoadedWorkspacePolicy {
        workspace_id,
        previous,
        _lock: lock,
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

    sort_rules(policy);
}

fn sort_rules(policy: &mut PrivacyMaskingWorkspacePolicyDto) {
    policy.rules.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
}

// Keep the original owned values, not the parsed and catalog-merged policy.
struct StoredPolicy {
    policy_json: String,
    config_updated_at: String,
}

fn stored_string(row: &Value, path: &str) -> Result<String> {
    row.pointer(path)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| fail("plugin_data_policy_corrupt"))
}

impl StoredPolicy {
    fn values(&self) -> Value {
        json!({
            "policy_json": str_val(&self.policy_json),
            "config_updated_at": str_val(&self.config_updated_at)
        })
    }
}

async fn mutate_one(host: &dyn PrivacyHost, mut operation: Value) -> Result<()> {
    operation["target"] = target();
    let result = host.plugin_data(operation).await?;
    if result.get("affected").and_then(Value::as_u64) != Some(1) {
        return Err(fail("privacy_policy_store_conflict"));
    }
    Ok(())
}

impl LoadedWorkspacePolicy {
    pub(crate) async fn persist_and_sync(
        &mut self,
        host: &dyn PrivacyHost,
    ) -> Result<PrivacyMaskingSyncReceipt> {
        sort_rules(&mut self.policy);
        let next = StoredPolicy {
            policy_json: serde_json::to_string(&self.policy)
                .map_err(|_| fail("privacy_policy_serialize_failed"))?,
            config_updated_at: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|_| fail("privacy_policy_timestamp_failed"))?,
        };
        let filters = workspace_filter(&self.workspace_id);
        let mut values = next.values();
        let write = if self.previous.is_some() {
            json!({"operation": "update", "filters": filters, "values": values})
        } else {
            values["workspace_id"] = str_val(&self.workspace_id);
            json!({"operation": "insert", "values": values})
        };
        mutate_one(host, write).await?;

        match host.sync_policy(self.policy.clone()).await {
            Ok(receipt) => {
                self.previous = Some(next);
                Ok(receipt)
            }
            Err(sync_error) => {
                let rollback = match &self.previous {
                    Some(previous) => {
                        json!({"operation": "update", "filters": filters, "values": previous.values()})
                    }
                    None => json!({"operation": "delete", "filters": filters}),
                };
                match mutate_one(host, rollback).await {
                    Ok(()) => Err(sync_error),
                    Err(rollback_error) => Err(Failure {
                        code: "privacy_policy_rollback_failed".into(),
                        status: Some(500),
                        details: Some(
                            json!({ "sync_error": sync_error, "rollback_error": rollback_error }),
                        ),
                    }),
                }
            }
        }
    }
}
