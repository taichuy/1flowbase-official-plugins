mod agent_logs;
mod fake_host;
mod persistence;

use self::fake_host::FakeHost;
use super::*;
use runtime_extension_sdk::PrivacyMaskingSubjectKind;

async fn invoke(host: &FakeHost, handler: &str, payload: Value) -> Value {
    operations::execute(host, handler, payload).await.unwrap()
}

fn custom_rule(pattern: &str) -> Value {
    json!({ "body": {
        "name": "Employee ID", "placeholder_kind": "emp_id", "pattern": pattern, "priority": 5
    } })
}

#[tokio::test]
async fn initializes_builtins_and_loads_idempotently_with_workspace_isolation() {
    let host = FakeHost::new("ws-builtin");
    let first = invoke(&host, "state_get", json!({})).await;
    assert_eq!(first["workspace_id"], "ws-builtin");
    assert_eq!(first["rules"][0]["rule_id"], "builtin.email");
    assert_eq!(first["rules"][0]["enabled"], true);
    assert_eq!(first["rules"][1]["rule_id"], "builtin.ipv4_public");
    assert_eq!(first["rules"][1]["enabled"], false);
    assert_eq!(invoke(&host, "state_get", json!({})).await, first);
    assert!(host.rows.lock().unwrap().is_empty());

    invoke(
        &host,
        "rules_update",
        json!({ "path": { "rule_id": "builtin.email" }, "body": { "enabled": false } }),
    )
    .await;
    let persisted = invoke(&host, "state_get", json!({})).await;
    assert_eq!(persisted["rules"].as_array().unwrap().len(), 2);
    assert_eq!(persisted["rules"][0]["enabled"], false);
    assert_eq!(invoke(&host, "state_get", json!({})).await, persisted);
    host.set_workspace("ws-builtin-other");
    assert_eq!(
        invoke(&host, "state_get", json!({})).await["rules"],
        first["rules"]
    );
}

#[tokio::test]
async fn custom_regex_crud_and_allowlist_are_synced() {
    let host = FakeHost::new("ws-crud");
    let created = invoke(&host, "rules_create", custom_rule(r"EMP-\d{6}")).await;
    let rule_id = &created["rule"]["rule_id"];
    assert_eq!(created["rule"]["placeholder_kind"], "EMP_ID");
    let updated = invoke(&host, "rules_update", json!({ "path": { "rule_id": rule_id }, "body": { "pattern": "EMP-[0-9]+", "priority": 30 } })).await;
    assert_eq!(updated["rule"]["pattern"], "EMP-[0-9]+");
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state["rules"][2], updated["rule"]);

    let settings = invoke(&host, "settings_update", json!({ "body": { "allowlist": [" Example@test.local ", "EXAMPLE@test.local", "  ", "other"] } })).await;
    assert_eq!(
        settings["allowlist"],
        json!(["Example@test.local", "other"])
    );
    assert_eq!(
        json!(
            host.synced_policies
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .allowlist
        ),
        settings["allowlist"]
    );

    invoke(&host, "subject_binding_upsert", json!({ "path": { "subject_kind": "model_provider_instance", "subject_id": "inst-1" }, "body": { "rule_mode": "selected_rules", "rule_ids": [rule_id, "builtin.email"] } })).await;
    invoke(
        &host,
        "rules_delete",
        json!({ "path": { "rule_id": rule_id } }),
    )
    .await;
    let after_delete = invoke(&host, "state_get", json!({})).await;
    assert_eq!(after_delete["rules"].as_array().unwrap().len(), 2);
    assert_eq!(
        after_delete["subject_bindings"][0]["rule_ids"],
        json!(["builtin.email"])
    );
    assert_eq!(
        host.synced_policies
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .subject_bindings[0]
            .rule_ids,
        ["builtin.email"]
    );
    let err = operations::execute(
        &host,
        "rules_delete",
        json!({ "path": { "rule_id": "builtin.email" } }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "builtin_rule_cannot_delete");
}

#[tokio::test]
async fn preview_forwards_unsaved_regex_text_and_restore_choice_without_writing() {
    let host = FakeHost::new("ws-preview");
    let result = invoke(&host, "preview", json!({ "body": { "text": "a secret", "restore_output": false, "draft_rule": { "name": "Preview", "placeholder_kind": "custom", "pattern": "secret" } } })).await;
    assert_eq!(result["masked_text"], "a {{CUSTOM_abcd2345}}");
    assert!(result["restored_text"].is_null());
    let (text, policy, restore_output) = host.preview_call.lock().unwrap().take().unwrap();
    let policy = policy.unwrap();
    assert_eq!(text, "a secret");
    assert!(!restore_output);
    assert_eq!(policy.rules.len(), 1);
    assert_eq!(policy.rules[0].pattern.as_deref(), Some("secret"));
    assert_eq!(policy.rules[0].placeholder_kind, "CUSTOM");
    assert!(host.rows.lock().unwrap().is_empty());
}

#[tokio::test]
async fn subject_bindings_and_candidates_are_disjoint_across_binding_lifecycle() {
    let host = FakeHost::new("ws-subject-views");
    let candidates = json!({ "query": { "view": "candidates" } });
    let bound = invoke(&host, "subjects_list", json!({})).await;
    assert_eq!(bound["model_provider_instances"], json!([]));
    assert_eq!(bound["agent_flows"], json!([]));
    let available = invoke(&host, "subjects_list", candidates.clone()).await;
    assert_eq!(
        available["model_provider_instances"][0]["instance_id"],
        "inst-1"
    );
    assert_eq!(available["agent_flows"][0]["application_id"], "app-1");

    let mut mutation =
        json!({ "path": { "subject_kind": "model_provider_instance", "subject_id": "inst-1" } });
    invoke(&host, "subject_binding_upsert", mutation.clone()).await;
    mutation["body"] = json!({ "create_only": true, "enabled": false });
    let duplicate = operations::execute(&host, "subject_binding_upsert", mutation.clone())
        .await
        .unwrap_err();
    assert_eq!(duplicate.status, Some(409));
    let bound = invoke(&host, "subjects_list", json!({})).await;
    assert_eq!(
        bound["model_provider_instances"][0]["binding"]["enabled"],
        true
    );
    mutation["body"] = json!({ "enabled": false });
    invoke(&host, "subject_binding_upsert", mutation.clone()).await;
    let bound = invoke(&host, "subjects_list", json!({})).await;
    assert_eq!(
        bound["model_provider_instances"][0]["binding"]["enabled"],
        false
    );
    let available = invoke(&host, "subjects_list", candidates.clone()).await;
    assert_eq!(available["model_provider_instances"], json!([]));
    assert_eq!(available["agent_flows"][0]["application_id"], "app-1");

    invoke(&host, "subject_binding_delete", mutation).await;
    let bound = invoke(&host, "subjects_list", json!({})).await;
    assert_eq!(bound["model_provider_instances"], json!([]));
    let available = invoke(&host, "subjects_list", candidates).await;
    assert_eq!(
        available["model_provider_instances"][0]["instance_id"],
        "inst-1"
    );
}

#[tokio::test]
async fn model_instance_and_agent_flow_bindings_default_to_restoring_and_sync() {
    let host = FakeHost::new("ws-subjects");
    for (kind, id, name) in [
        ("model_provider_instance", "inst-1", "OpenAI Prod"),
        ("agent_flow", "app-1", "Customer Support Flow"),
    ] {
        let result = invoke(&host, "subject_binding_upsert", json!({ "path": { "subject_kind": kind, "subject_id": id }, "body": { "subject_name": name } })).await;
        assert_eq!(result["binding"]["restore_output"], true);
        assert_eq!(result["binding"]["rule_mode"], "all_enabled");
    }
    let catalog = invoke(&host, "subjects_list", json!({})).await;
    assert_eq!(
        catalog["model_provider_instances"][0]["binding"]["subject_id"],
        "inst-1"
    );
    assert_eq!(catalog["agent_flows"][0]["binding"]["subject_id"], "app-1");
    {
        let synced = host.synced_policies.lock().unwrap();
        assert_eq!(synced[1].subject_bindings.len(), 2);
        assert!(synced[1]
            .subject_bindings
            .iter()
            .all(|binding| binding.restore_output));
    }
    let deleted = invoke(
        &host,
        "subject_binding_delete",
        json!({ "path": { "subject_kind": "agent_flow", "subject_id": "app-1" } }),
    )
    .await;
    assert_eq!(deleted["sync"]["active_subject_count"], 1);
    assert_eq!(
        host.synced_policies
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .subject_bindings[0]
            .subject_id,
        "inst-1"
    );
}

#[tokio::test]
async fn log_query_forwards_filters_limit_and_cursor_and_returns_next_cursor() {
    let host = FakeHost::new("ws-logs");
    let page = invoke(&host, "logs_query", json!({ "body": {
        "subject_kind": "model_provider_instance", "subject_id": "inst-1", "placeholder_kind": "EMAIL",
        "rule_id": "builtin.email", "flow_run_id": "run-1", "limit": 20, "cursor": "cursor-first"
    } })).await;
    assert_eq!(page["items"][0]["workspace_id"], "ws-logs");
    assert_eq!(page["next_cursor"], "cursor-next");
    let query = host.logs_query.lock().unwrap().take().unwrap();
    assert_eq!(
        query.subject_kind,
        Some(PrivacyMaskingSubjectKind::ModelProviderInstance)
    );
    assert_eq!(query.subject_id.as_deref(), Some("inst-1"));
    assert_eq!(query.placeholder_kind.as_deref(), Some("EMAIL"));
    assert_eq!(query.rule_id.as_deref(), Some("builtin.email"));
    assert_eq!(query.flow_run_id.as_deref(), Some("run-1"));
    assert_eq!(query.limit, Some(20));
    assert_eq!(query.cursor.as_deref(), Some("cursor-first"));
}
