use super::*;
use runtime_extension_sdk::{
    PrivacyMaskingAgentFlowSubjectDto, PrivacyMaskingBuiltinRuleDescriptorDto,
    PrivacyMaskingCallerDto, PrivacyMaskingLogEntryDto, PrivacyMaskingModelInstanceSubjectDto,
    PrivacyMaskingPreviewResult, PrivacyMaskingRuleKind, PrivacyMaskingRuleMode,
    PrivacyMaskingSubjectKind, PrivacyMaskingSubjectsPage, PrivacyMaskingSyncReceipt,
    PrivacyMaskingWorkspacePolicyDto,
};
use std::collections::HashMap;
use std::sync::Mutex;

struct FakeHost {
    caller_workspace: Mutex<String>,
    rows: Mutex<HashMap<String, Value>>,
    synced_policies: Mutex<Vec<PrivacyMaskingWorkspacePolicyDto>>,
    reject_next_sync: Mutex<Option<String>>,
}

impl FakeHost {
    fn new(workspace_id: &str) -> Self {
        Self {
            caller_workspace: Mutex::new(workspace_id.to_string()),
            rows: Mutex::new(HashMap::new()),
            synced_policies: Mutex::new(Vec::new()),
            reject_next_sync: Mutex::new(None),
        }
    }

    fn set_workspace(&self, ws: &str) {
        *self.caller_workspace.lock().unwrap() = ws.to_string();
    }
}

impl PrivacyHost for FakeHost {
    fn inspect_caller(&self) -> BoxFuture<'_, Option<PrivacyMaskingCallerDto>> {
        let ws = self.caller_workspace.lock().unwrap().clone();
        Box::pin(async move {
            Ok(Some(PrivacyMaskingCallerDto {
                user_id: "user-1".into(),
                tenant_id: "tenant-1".into(),
                current_workspace_id: ws,
                is_root: true,
                effective_display_role: "root".into(),
            }))
        })
    }

    fn list_builtin_rules(&self) -> BoxFuture<'_, Vec<PrivacyMaskingBuiltinRuleDescriptorDto>> {
        Box::pin(async move {
            Ok(vec![
                PrivacyMaskingBuiltinRuleDescriptorDto {
                    builtin_code: "builtin.email".into(),
                    category: "personal".into(),
                    placeholder_kind: "EMAIL".into(),
                    default_enabled: true,
                    display_name_zh: "电子邮箱地址".into(),
                    display_name_en: "Email Addresses".into(),
                    description_zh: "邮箱".into(),
                    description_en: "Email".into(),
                },
                PrivacyMaskingBuiltinRuleDescriptorDto {
                    builtin_code: "builtin.ipv4_public".into(),
                    category: "network".into(),
                    placeholder_kind: "IP".into(),
                    default_enabled: false,
                    display_name_zh: "公网 IPv4 地址".into(),
                    display_name_en: "Public IPv4".into(),
                    description_zh: "IP".into(),
                    description_en: "IP".into(),
                },
            ])
        })
    }

    fn list_subjects(&self) -> BoxFuture<'_, PrivacyMaskingSubjectsPage> {
        Box::pin(async move {
            Ok(PrivacyMaskingSubjectsPage {
                model_provider_instances: vec![PrivacyMaskingModelInstanceSubjectDto {
                    instance_id: "inst-1".into(),
                    display_name: "OpenAI Prod".into(),
                    provider_code: "openai".into(),
                    protocol: "openai_responses".into(),
                    status: "ready".into(),
                    enabled_model_ids: vec!["gpt-4o".into()],
                }],
                agent_flows: vec![PrivacyMaskingAgentFlowSubjectDto {
                    application_id: "app-1".into(),
                    name: "Customer Support Flow".into(),
                    status: "published".into(),
                }],
            })
        })
    }

    fn sync_policy(
        &self,
        policy: PrivacyMaskingWorkspacePolicyDto,
    ) -> BoxFuture<'_, PrivacyMaskingSyncReceipt> {
        let reject = self.reject_next_sync.lock().unwrap().take();
        Box::pin(async move {
            if let Some(code) = reject {
                return Err(fail_status(&code, 400));
            }
            let enabled_rule_count = policy.rules.iter().filter(|r| r.enabled).count() as u32;
            let active_subject_count =
                policy.subject_bindings.iter().filter(|b| b.enabled).count() as u32;
            let mut synced = self.synced_policies.lock().unwrap();
            synced.push(policy);
            Ok(PrivacyMaskingSyncReceipt {
                policy_version: synced.len() as i64,
                enabled_rule_count,
                active_subject_count,
            })
        })
    }

    fn preview_masking(
        &self,
        text: String,
        _policy: Option<PrivacyMaskingWorkspacePolicyDto>,
        restore_output: bool,
    ) -> BoxFuture<'_, PrivacyMaskingPreviewResult> {
        Box::pin(async move {
            Ok(PrivacyMaskingPreviewResult {
                masked_text: text.replace("secret", "{{CUSTOM_abcd2345}}"),
                restored_text: restore_output.then_some(text),
                hits: vec![],
                total_hits: 1,
            })
        })
    }

    fn list_logs(&self, _query: PrivacyMaskingLogsQuery) -> BoxFuture<'_, PrivacyMaskingLogsPage> {
        let ws = self.caller_workspace.lock().unwrap().clone();
        Box::pin(async move {
            Ok(PrivacyMaskingLogsPage {
                items: vec![PrivacyMaskingLogEntryDto {
                    log_id: "log-1".into(),
                    workspace_id: ws,
                    flow_run_id: None,
                    application_id: None,
                    provider_instance_id: Some("inst-1".into()),
                    subject_kind: PrivacyMaskingSubjectKind::ModelProviderInstance,
                    subject_id: "inst-1".into(),
                    subject_name: "OpenAI Prod".into(),
                    model_id: "gpt-4o".into(),
                    protocol: "openai_responses".into(),
                    restore_enabled: true,
                    hit_count: 1,
                    restored_count: 1,
                    matched_rules: vec![],
                    created_at: "2026-11-28T00:00:00Z".into(),
                }],
                next_cursor: None,
            })
        })
    }

    fn plugin_data(&self, operation: Value) -> BoxFuture<'_, Value> {
        Box::pin(async move {
            let mut rows = self.rows.lock().unwrap();
            match operation["operation"].as_str().unwrap_or("") {
                "find_one" => {
                    let ws = operation["filters"][0]["value"]["value"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    match rows.get(&ws) {
                        Some(values) => Ok(json!({ "row": { "values": values } })),
                        None => Ok(json!({ "row": null })),
                    }
                }
                "insert" => {
                    let ws = operation["values"]["workspace_id"]["value"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    rows.insert(ws, operation["values"].clone());
                    Ok(json!({ "affected": 1 }))
                }
                "update" => {
                    let ws = operation["filters"][0]["value"]["value"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    if rows.contains_key(&ws) {
                        rows.insert(ws, operation["values"].clone());
                        Ok(json!({ "affected": 1 }))
                    } else {
                        Ok(json!({ "affected": 0 }))
                    }
                }
                _ => Err(fail("unsupported_op")),
            }
        })
    }
}

#[tokio::test]
async fn seeds_builtins_enforces_workspace_isolation_and_syncs_custom_rules() {
    let host = FakeHost::new("ws-alpha");

    // 1. First read seeds built-ins from host catalog
    let state = operations::execute(&host, "state_get", json!({}))
        .await
        .expect("state_get");
    assert_eq!(state["workspace_id"], "ws-alpha");
    assert_eq!(state["rules"].as_array().unwrap().len(), 2);

    // 2. Host validation rejection must NOT corrupt plugin owned_collections
    *host.reject_next_sync.lock().unwrap() = Some("privacy_custom_regex_matches_empty".into());
    let err = operations::execute(
        &host,
        "rules_create",
        json!({
            "body": {
                "name": "Bad Empty",
                "placeholder_kind": "BAD",
                "pattern": "a*"
            }
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "privacy_custom_regex_matches_empty");
    assert!(host.rows.lock().unwrap().is_empty());

    // 3. Valid custom regex creates rule and syncs to host
    let created = operations::execute(
        &host,
        "rules_create",
        json!({
            "body": {
                "name": "Employee ID",
                "placeholder_kind": "emp_id",
                "pattern": "EMP-\\d{6}",
                "enabled": true,
                "priority": 50
            }
        }),
    )
    .await
    .expect("create custom rule");
    let custom_id = created["rule"]["rule_id"].as_str().unwrap().to_string();
    assert_eq!(created["rule"]["placeholder_kind"], "EMP_ID");
    assert_eq!(created["sync"]["policy_version"], 1);

    // 4. Built-in rule cannot be deleted
    let del_builtin = operations::execute(
        &host,
        "rules_delete",
        json!({ "path": { "rule_id": "builtin.email" } }),
    )
    .await
    .unwrap_err();
    assert_eq!(del_builtin.code, "builtin_rule_cannot_delete");

    // 5. Upsert subject binding defaults restore_output to true and supports selected_rules
    let bound = operations::execute(
        &host,
        "subject_binding_upsert",
        json!({
            "path": { "subject_kind": "model_provider_instance", "subject_id": "inst-1" },
            "body": {
                "subject_name": "OpenAI Prod",
                "enabled": true,
                "rule_mode": "selected_rules",
                "rule_ids": [custom_id.clone(), "builtin.email"]
            }
        }),
    )
    .await
    .expect("bind subject");
    assert_eq!(bound["binding"]["restore_output"], true);
    assert_eq!(bound["binding"]["rule_mode"], "selected_rules");

    // 6. Deleting custom rule removes it from selected_rules bindings and re-syncs
    operations::execute(
        &host,
        "rules_delete",
        json!({ "path": { "rule_id": custom_id } }),
    )
    .await
    .expect("delete custom rule");
    let after_delete = operations::execute(&host, "state_get", json!({}))
        .await
        .unwrap();
    let rule_ids = after_delete["subject_bindings"][0]["rule_ids"]
        .as_array()
        .unwrap();
    assert_eq!(rule_ids, &vec![json!("builtin.email")]);

    // 7. Switching workspace sees clean isolated state (no ws-alpha bindings!)
    host.set_workspace("ws-beta");
    let beta_state = operations::execute(&host, "state_get", json!({}))
        .await
        .unwrap();
    assert_eq!(beta_state["workspace_id"], "ws-beta");
    assert!(beta_state["subject_bindings"].as_array().unwrap().is_empty());
    assert_eq!(beta_state["rules"].as_array().unwrap().len(), 2);

    // 8. Subjects list & logs query work cleanly
    let subjects = operations::execute(&host, "subjects_list", json!({}))
        .await
        .unwrap();
    assert_eq!(
        subjects["model_provider_instances"].as_array().unwrap().len(),
        1
    );
    assert_eq!(subjects["agent_flows"].as_array().unwrap().len(), 1);

    let logs = operations::execute(&host, "logs_query", json!({ "body": { "limit": 20 } }))
        .await
        .unwrap();
    assert_eq!(logs["items"].as_array().unwrap().len(), 1);
    assert_eq!(logs["items"][0]["workspace_id"], "ws-beta");

    // Verify RuleKind / RuleMode enum sanity
    assert_eq!(
        PrivacyMaskingRuleKind::Builtin,
        PrivacyMaskingRuleKind::Builtin
    );
    assert_eq!(
        PrivacyMaskingRuleMode::AllEnabled,
        PrivacyMaskingRuleMode::AllEnabled
    );
}
