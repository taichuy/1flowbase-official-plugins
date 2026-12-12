use super::*;

#[tokio::test]
async fn saved_edits_survive_failed_sync_and_retry_confirms_publication() {
    let host = FakeHost::new("ws-pending");
    invoke(
        &host,
        "settings_update",
        json!({"body":{"allowlist":["old"]}}),
    )
    .await;
    let before = host.synced_policies.lock().unwrap()[0].clone();
    *host.reject_next_sync.lock().unwrap() = Some(fail_status("test_sync_failure", 503));
    let edit = invoke(&host, "settings_update", json!({"body":{"enabled":false}})).await;
    assert_eq!(edit["publication"]["saved"], true);
    assert_eq!(edit["publication"]["pending"], true);
    assert_eq!(*host.synced_policies.lock().unwrap(), [before]);
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state["enabled"], false);
    assert_eq!(state["publication"]["published_revision"], 1);
    let retry = invoke(&host, "publish_retry", json!({})).await;
    assert_eq!(retry["publication"]["pending"], false);
    assert_eq!(retry["publication"]["published_revision"], 2);
    assert!(!host.synced_policies.lock().unwrap()[1].enabled);
}

#[tokio::test]
async fn invalid_regex_is_rejected_before_a_policy_is_saved() {
    let host = FakeHost::new("ws-invalid");
    let error = operations::execute(&host, "rules_create", custom_rule("["))
        .await
        .unwrap_err();
    assert_eq!(error.code, "privacy_custom_regex_invalid");
    assert!(host.rows.lock().unwrap().is_empty());
    assert!(host.synced_policies.lock().unwrap().is_empty());
}

use runtime_extension_sdk::{
    PluginDataTarget, PluginDataValue as Data, PrivacyMaskingRuleDto, PrivacyMaskingRuleKind,
    PrivacyMaskingRuleMode, PrivacyMaskingSubjectBindingDto,
};
use std::collections::BTreeMap;

fn row<'a>(pairs: impl IntoIterator<Item = (&'a str, Data)>) -> BTreeMap<String, Data> {
    pairs
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect()
}
fn text(value: &str) -> Data {
    Data::String(value.into())
}
fn target(name: &str) -> PluginDataTarget {
    PluginDataTarget::OwnedCollection {
        collection_code: name.into(),
    }
}
fn upsert(
    name: &str,
    identity: BTreeMap<String, Data>,
    values: BTreeMap<String, Data>,
) -> PluginDataOperation {
    PluginDataOperation::Upsert {
        target: target(name),
        identity,
        values,
    }
}
fn has_upsert(ops: &[PluginDataOperation], name: &str, field: &str) -> bool {
    ops.iter().any(|op| matches!(op, PluginDataOperation::Upsert {target: t, values, ..} if *t == target(name) && values.contains_key(field)))
}
fn legacy_fixture() -> PrivacyMaskingWorkspacePolicyDto {
    let rules = (0..129)
        .map(|i| PrivacyMaskingRuleDto {
            rule_id: format!("custom_{i:03}"),
            name: format!("Rule {i}"),
            kind: PrivacyMaskingRuleKind::CustomRegex,
            builtin_code: None,
            placeholder_kind: "CUSTOM".into(),
            pattern: Some(format!("pattern{i}")),
            enabled: true,
            priority: i,
        })
        .collect::<Vec<_>>();
    let binding = PrivacyMaskingSubjectBindingDto {
        binding_id: "bind_1".into(),
        subject_kind: PrivacyMaskingSubjectKind::ModelProviderInstance,
        subject_id: "inst-1".into(),
        subject_name: "Model".into(),
        enabled: true,
        restore_output: true,
        rule_mode: PrivacyMaskingRuleMode::SelectedRules,
        rule_ids: rules.iter().map(|r| r.rule_id.clone()).collect(),
    };
    PrivacyMaskingWorkspacePolicyDto {
        enabled: true,
        allowlist: vec!["untouched".into()],
        rules,
        output_bindings: vec![],
        subject_bindings: vec![binding],
    }
}
fn binding(kind: &str, id: &str, rules: Value) -> Value {
    json!({"path":{"subject_kind":kind,"subject_id":id},"body":{"rule_ids":rules,"rule_mode":"selected_rules"}})
}

#[tokio::test]
async fn published_metadata_failure_stays_pending_after_host_sync() {
    let host = FakeHost::new("ws-metadata");
    *host.reject_write.lock().unwrap() = Some(Box::new(
        |ops| matches!(ops, [PluginDataOperation::Upsert { target: t, values, .. }] if *t == target("workspace_settings") && values.len() == 1 && values.contains_key("published_revision")),
    ));
    let status = invoke(&host, "settings_update", json!({"body":{"enabled":false}})).await;
    assert_eq!(status["publication"]["pending"], true);
    assert!(status["publication"].get("sync").is_none());
    assert_eq!(host.synced_policies.lock().unwrap().len(), 1);
    assert_eq!(
        invoke(&host, "state_get", json!({})).await["publication"]["pending"],
        true
    );
    let retry = invoke(&host, "publish_retry", json!({})).await;
    assert_eq!(retry["publication"]["pending"], false);
    assert_eq!(retry["publication"]["published_revision"], 1);
}

#[tokio::test]
async fn migration_is_paged_idempotent_and_retries_the_same_identities() {
    let ws = "ws-migration";
    let host = FakeHost::new(ws);
    let snapshot = legacy_fixture();
    let legacy = serde_json::to_string(&snapshot).unwrap();
    host.plugin_data(vec![upsert(
        "workspace_config",
        row([("workspace_id", text(ws))]),
        row([
            ("policy_json", text(&legacy)),
            ("config_updated_at", text("2026-11-30T00:00:00Z")),
        ]),
    )])
    .await
    .unwrap();
    let before = host.rows.lock().unwrap().clone();
    let legacy_view = invoke(&host, "state_get", json!({})).await;
    assert_eq!(legacy_view["rules"].as_array().unwrap().len(), 131);
    assert_eq!(*host.rows.lock().unwrap(), before);
    let mut successful_batches = 0;
    *host.reject_write.lock().unwrap() = Some(Box::new(move |ops| {
        if has_upsert(ops, "subject_rule_associations", "rule_id") {
            successful_batches += 1;
            return successful_batches == 2;
        }
        false
    }));
    assert!(store::load_workspace_policy(&host).await.is_err());
    let tables = host.rows.lock().unwrap().clone();
    assert_eq!(tables["subject_rule_associations"].len(), 64);
    assert!(!tables.contains_key("workspace_settings"));
    assert_eq!(tables["workspace_config"][0]["policy_json"], text(&legacy));
    *host.reject_write.lock().unwrap() = Some(Box::new(|ops| {
        has_upsert(ops, "workspace_settings", "migration_version")
            && ops.iter().any(|op| matches!(op, PluginDataOperation::Delete { target: t, .. } if *t == target("workspace_config")))
    }));
    assert!(store::load_workspace_policy(&host).await.is_err());
    {
        let tables = host.rows.lock().unwrap();
        assert_eq!(tables["workspace_config"][0]["policy_json"], text(&legacy));
        assert!(!tables.contains_key("workspace_settings"));
    }
    let (migrated_policy, migrated_publication) = {
        let loaded = store::load_workspace_policy(&host).await.unwrap();
        (loaded.policy.clone(), json!(loaded.publication()))
    };
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(json!(migrated_policy.rules), state["rules"]);
    assert_eq!(
        json!(migrated_policy.subject_bindings),
        state["subject_bindings"]
    );
    assert_eq!(json!(migrated_policy.enabled), state["enabled"]);
    assert_eq!(json!(migrated_policy.allowlist), state["allowlist"]);
    assert_eq!(migrated_publication, state["publication"]);
    assert_eq!(state["rules"].as_array().unwrap().len(), 131);
    assert_eq!(
        state["subject_bindings"][0]["rule_ids"],
        json!(snapshot.subject_bindings[0].rule_ids)
    );
    let once = host.rows.lock().unwrap().clone();
    assert_eq!(once["rules"].len(), 129);
    assert_eq!(once["subject_rule_associations"].len(), 129);
    assert_eq!(once["subject_bindings"].len(), 1);
    assert!(once["workspace_config"].is_empty());
    assert_eq!(invoke(&host, "state_get", json!({})).await, state);
    assert_eq!(*host.rows.lock().unwrap(), once);
    assert!(host.synced_policies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_association_staging_preserves_active_selection_and_other_subject() {
    let ws = "ws-staging";
    let host = FakeHost::new(ws);
    let snapshot = legacy_fixture();
    let rule_ids = snapshot.subject_bindings[0].rule_ids.clone();
    invoke(
        &host,
        "import_policy",
        json!({"body":{"workspace_id":ws,"policy":snapshot}}),
    )
    .await;
    invoke(
        &host,
        "subject_binding_upsert",
        binding(
            "model_provider_instance",
            "inst-1",
            json!(["builtin.email"]),
        ),
    )
    .await;
    invoke(
        &host,
        "subject_binding_upsert",
        binding("agent_flow", "app-1", json!(["builtin.email"])),
    )
    .await;
    let saved = host.rows.lock().unwrap().clone();
    let b_rows = |tables: &std::collections::HashMap<String, _>, collection: &str| -> Vec<_> {
        let rows: &Vec<BTreeMap<String, Data>> = &tables[collection];
        rows.iter()
            .filter(|r| r["subject_id"] == text("app-1"))
            .cloned()
            .collect()
    };
    let mut attempt = 0;
    *host.reject_write.lock().unwrap() = Some(Box::new(move |ops| {
        if has_upsert(ops, "subject_rule_associations", "rule_id") {
            attempt += 1;
            return attempt == 2;
        }
        false
    }));
    let edit = binding("model_provider_instance", "inst-1", json!(rule_ids));
    assert!(
        operations::execute(&host, "subject_binding_upsert", edit.clone())
            .await
            .is_err()
    );
    let failed = host.rows.lock().unwrap().clone();
    assert_eq!(failed["subject_rule_associations"].len(), 66);
    assert_eq!(failed["subject_bindings"], saved["subject_bindings"]);
    let state = invoke(&host, "state_get", json!({})).await;
    assert!(state["subject_bindings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|b| b["rule_ids"] == json!(["builtin.email"])));
    // A failed post-pointer cleanup leaves only invisible old/staged rows.
    *host.reject_write.lock().unwrap() = Some(Box::new(|ops| {
        ops.iter().any(|op| matches!(op, PluginDataOperation::Delete {target: t,..} if *t==target("subject_rule_associations")))
    }));
    invoke(&host, "subject_binding_upsert", edit).await;
    let latest = host.rows.lock().unwrap().clone();
    assert_eq!(latest["subject_rule_associations"].len(), 195);
    for collection in ["subject_rule_associations", "subject_bindings"] {
        assert_eq!(b_rows(&latest, collection), b_rows(&saved, collection));
    }
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state["subject_bindings"][1]["rule_ids"], json!(rule_ids));
}

#[tokio::test]
async fn association_rejects_missing_or_other_workspace_rules_and_subjects() {
    let host = FakeHost::new("ws-rule-owner");
    let rule = invoke(&host, "rules_create", custom_rule("sample")).await;
    invoke(
        &host,
        "subject_binding_upsert",
        binding(
            "model_provider_instance",
            "inst-1",
            json!([rule["rule"]["rule_id"]]),
        ),
    )
    .await;
    host.set_workspace("ws-other-rule-owner");
    assert_eq!(
        invoke(&host, "state_get", json!({})).await["subject_bindings"],
        json!([])
    );
    commit_and_check(&host, "settings_update", json!({"body":{"enabled":false}})).await;
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state["subject_bindings"], json!([]));
    assert_eq!(state["rules"].as_array().unwrap().len(), 2);
    assert!(!host.synced_policies.lock().unwrap().last().unwrap().enabled);
    for id in [rule["rule"]["rule_id"].as_str().unwrap(), "missing"] {
        let err = operations::execute(
            &host,
            "subject_binding_upsert",
            binding("model_provider_instance", "inst-1", json!([id])),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "privacy_rule_selection_unknown");
    }
    let err = operations::execute(
        &host,
        "subject_binding_upsert",
        binding(
            "model_provider_instance",
            "foreign-inst",
            json!(["builtin.email"]),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "privacy_subject_not_found");
    for operation in ["rules_update", "rules_delete"] {
        let error = operations::execute(
            &host,
            operation,
            json!({"path":{"rule_id":rule["rule"]["rule_id"]},"body":{"enabled":false}}),
        )
        .await
        .unwrap_err();
        assert_eq!(error.status, Some(404));
        assert_eq!(error.code, "privacy_rule_not_found");
    }
    let tables = host.rows.lock().unwrap();
    for collection in ["rules", "subject_bindings", "subject_rule_associations"] {
        assert_eq!(tables[collection].len(), 1);
        assert_eq!(tables[collection][0]["workspace_id"], text("ws-rule-owner"));
    }
    assert_eq!(tables["workspace_settings"].len(), 2);
}

#[tokio::test]
async fn explicit_import_retains_disabled_override_and_only_explicit_export_writes_legacy() {
    let ws = "ws-import";
    let host = FakeHost::new(ws);
    let first = invoke(&host, "state_get", json!({})).await;
    let mut input = json!({"body":{"workspace_id":"bad-workspace","builtin_override_ids":["builtin.ipv4_public"],"policy":{"enabled":false,"allowlist":["old"],"rules":first["rules"],"subject_bindings":[]}}});
    assert_eq!(
        operations::execute(&host, "import_policy", input.clone())
            .await
            .unwrap_err()
            .code,
        "privacy_policy_import_workspace_mismatch"
    );
    input["body"]["workspace_id"] = json!(ws);
    *host.reject_write.lock().unwrap() =
        Some(Box::new(|ops| has_upsert(ops, "rules", "definition")));
    assert!(operations::execute(&host, "import_policy", input.clone())
        .await
        .is_err());
    assert_eq!(
        operations::execute(&host, "publish_retry", json!({}))
            .await
            .unwrap_err()
            .code,
        "privacy_policy_import_incomplete"
    );
    let import = invoke(&host, "import_policy", input.clone()).await;
    assert_eq!(import["publication"]["pending"], true);
    assert!(host.synced_policies.lock().unwrap().is_empty());
    let rules = host.rows.lock().unwrap()["rules"].clone();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["rule_id"], text("builtin.ipv4_public"));
    assert!(operations::execute(&host, "import_policy", input.clone())
        .await
        .is_err());
    assert!(!host.rows.lock().unwrap().contains_key("workspace_config"));
    invoke(&host, "rollback_export", json!({})).await;
    let tables = host.rows.lock().unwrap();
    let Data::String(ref raw) = tables["workspace_config"][0]["policy_json"] else {
        panic!("missing legacy JSON")
    };
    let legacy: PrivacyMaskingWorkspacePolicyDto = serde_json::from_str(raw).unwrap(); // Loader used by plugin HEAD.
    assert_eq!(
        serde_json::to_value(legacy).unwrap(),
        input["body"]["policy"]
    );
}

#[test]
fn concurrent_same_identity_uses_upsert_and_keeps_one_logical_row_in_protocol_model() {
    let ws = "ws-concurrent";
    let host = FakeHost::new(ws);
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|threads| {
        for enabled in [true, false] {
            let (host, start) = (&host, &start);
            threads.spawn(move || {
                start.wait();
                tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .unwrap()
                    .block_on(async {
                        invoke(host, "settings_update", json!({"body":{"enabled":enabled}})).await;
                    });
            });
        }
    });
    let settings = &host.rows.lock().unwrap()["workspace_settings"];
    assert_eq!(settings.len(), 1);
    assert_eq!(settings[0]["revision"], Data::Number("2".into()));
}

async fn commit_and_check(host: &FakeHost, handler: &str, payload: Value) -> Value {
    let response = invoke(host, handler, payload).await;
    let saved = store::load_workspace_policy(host).await.unwrap().policy;
    assert_eq!(host.synced_policies.lock().unwrap().last(), Some(&saved));
    response
}

#[tokio::test]
async fn committed_operation_edits_publish_the_same_policy_as_a_fresh_read() {
    let host = FakeHost::new("ws-edit-snapshot");
    let created = commit_and_check(&host, "rules_create", custom_rule("sample")).await;
    let rule_id = created["rule"]["rule_id"].as_str().unwrap();
    assert_eq!(created["rules"].as_array().unwrap().len(), 3);
    let updated = commit_and_check(
        &host,
        "rules_update",
        json!({"path":{"rule_id":rule_id},"body":{"priority":99}}),
    )
    .await;
    assert_eq!(updated["rules"][2], updated["rule"]);

    let mut input = binding(
        "model_provider_instance",
        "inst-1",
        json!([rule_id, "builtin.email", rule_id]),
    );
    let created = commit_and_check(&host, "subject_binding_upsert", input.clone()).await;
    assert_eq!(
        created["binding"]["rule_ids"],
        json!(["builtin.email", rule_id])
    );
    input["body"]["enabled"] = json!(false);
    let updated = commit_and_check(&host, "subject_binding_upsert", input.clone()).await;
    assert_eq!(updated["binding"]["enabled"], false);

    let deleted =
        commit_and_check(&host, "rules_delete", json!({"path":{"rule_id":rule_id}})).await;
    assert_eq!(deleted["rules"].as_array().unwrap().len(), 2);
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(
        state["subject_bindings"][0]["rule_ids"],
        json!(["builtin.email"])
    );
    commit_and_check(
        &host,
        "subject_binding_delete",
        json!({"path":input["path"]}),
    )
    .await;
    let state = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state["subject_bindings"], json!([]));
}

#[tokio::test]
async fn duplicate_persisted_identities_are_conflicts_only_for_active_data() {
    let ws = "ws-duplicate-storage";
    let host = FakeHost::new(ws);
    let rule = invoke(&host, "rules_create", custom_rule("example")).await;
    invoke(
        &host,
        "subject_binding_upsert",
        binding(
            "model_provider_instance",
            "inst-1",
            json!([rule["rule"]["rule_id"]]),
        ),
    )
    .await;
    {
        let mut tables = host.rows.lock().unwrap();
        let rows = tables.get_mut("subject_rule_associations").unwrap();
        let mut inactive = rows[0].clone();
        inactive.insert("selection_revision".into(), text("inactive"));
        rows.extend([inactive.clone(), inactive]);
    }
    assert_eq!(
        invoke(&host, "state_get", json!({})).await["subject_bindings"][0]["rule_ids"],
        json!([rule["rule"]["rule_id"]])
    );
    for collection in ["rules", "subject_bindings", "subject_rule_associations"] {
        let key = collection;
        {
            let mut tables = host.rows.lock().unwrap();
            let records = tables.get_mut(key).unwrap();
            records.push(records[0].clone());
        }
        let error = operations::execute(&host, "state_get", json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.status, Some(409), "duplicate {collection}");
        assert_eq!(error.code, "privacy_policy_store_conflict");
        host.rows.lock().unwrap().get_mut(key).unwrap().pop();
    }
}

#[tokio::test]
async fn legacy_empty_is_absent_and_migration_removes_a_staged_default_override() {
    let ws = "ws-default-legacy";
    let host = FakeHost::new(ws);
    host.rows.lock().unwrap().insert(
        "workspace_config".into(),
        vec![row([
            ("workspace_id", text(ws)),
            ("policy_json", text("")),
            ("config_updated_at", text("old")),
        ])],
    );
    let initial = invoke(&host, "state_get", json!({})).await;
    assert_eq!(initial["publication"]["saved"], false);

    let mut rules = initial["rules"].as_array().unwrap().clone();
    let mut stale_builtin = rules[0].clone();
    let id = stale_builtin
        .as_object_mut()
        .unwrap()
        .remove("rule_id")
        .unwrap();
    stale_builtin["enabled"] = json!(false);
    host.rows.lock().unwrap().insert(
        "rules".into(),
        vec![row([
            ("workspace_id", text(ws)),
            ("rule_id", text(id.as_str().unwrap())),
            ("definition", Data::Json(stale_builtin)),
        ])],
    );
    let mut bindings = legacy_fixture().subject_bindings;
    bindings[0].rule_ids = vec!["builtin.ipv4_public".into(), "builtin.email".into()];
    let mut flow = bindings[0].clone();
    flow.binding_id = "binding-flow".into();
    flow.subject_kind = PrivacyMaskingSubjectKind::AgentFlow;
    flow.subject_id = "app-1".into();
    bindings.push(flow);
    rules.reverse();
    let legacy = json!({"enabled":true,"rules":rules,"subject_bindings":bindings});
    host.rows
        .lock()
        .unwrap()
        .get_mut("workspace_config")
        .unwrap()[0]
        .insert("policy_json".into(), text(&legacy.to_string()));
    drop(store::load_workspace_policy(&host).await.unwrap());
    let result = invoke(&host, "state_get", json!({})).await;
    assert_eq!(result["rules"], initial["rules"]);
    assert_eq!(result["subject_bindings"][0]["subject_kind"], "agent_flow");
    assert_eq!(
        result["subject_bindings"][0]["rule_ids"],
        json!(["builtin.email", "builtin.ipv4_public"])
    );
    let tables = host.rows.lock().unwrap();
    assert!(tables["rules"].is_empty());
    assert!(tables["workspace_config"].is_empty());
}

#[tokio::test]
async fn migration_and_normalized_edits_keep_colliding_identities_workspace_local() {
    let a = "ws-shared-store-a";
    let b = "ws-shared-store-b";
    let host = FakeHost::new(a);
    let mut snapshot = legacy_fixture();
    snapshot.rules.truncate(1);
    let rule_id = snapshot.rules[0].rule_id.clone();
    snapshot.rules[0].name = "A rule".into();
    snapshot.subject_bindings[0].subject_name = "A subject".into();
    snapshot.subject_bindings[0].rule_ids = vec![rule_id.clone()];
    invoke(
        &host,
        "import_policy",
        json!({"body":{"workspace_id":a,"policy":snapshot}}),
    )
    .await;
    invoke(&host, "rollback_export", json!({})).await;
    let state_a = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state_a["subject_bindings"][0]["rule_ids"], json!([rule_id]));
    let rows_for_a = || {
        host.rows
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(collection, rows)| {
                let owned: Vec<_> = rows
                    .iter()
                    .filter(|row| row["workspace_id"] == text(a))
                    .cloned()
                    .collect();
                (!owned.is_empty()).then(|| (collection.clone(), owned))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let original_a = rows_for_a();

    host.set_workspace(b);
    snapshot.rules[0].name = "B rule".into();
    snapshot.subject_bindings[0].subject_name = "B subject".into();
    host.plugin_data(vec![upsert(
        "workspace_config",
        row([("workspace_id", text(b))]),
        row([
            (
                "policy_json",
                text(&serde_json::to_string(&snapshot).unwrap()),
            ),
            ("config_updated_at", text("2026-11-30T00:00:00Z")),
        ]),
    )])
    .await
    .unwrap();
    drop(store::load_workspace_policy(&host).await.unwrap());
    let state_b = invoke(&host, "state_get", json!({})).await;
    assert_eq!(
        state_b["subject_bindings"],
        json!(snapshot.subject_bindings)
    );
    assert!(state_b["rules"]
        .as_array()
        .unwrap()
        .contains(&json!(snapshot.rules[0])));
    {
        let tables = host.rows.lock().unwrap();
        for collection in ["rules", "subject_bindings", "subject_rule_associations"] {
            assert_eq!(tables[collection].len(), 2);
        }
        assert_eq!(tables["workspace_config"].len(), 1);
        assert_eq!(tables["workspace_config"][0]["workspace_id"], text(a));
    }
    assert_eq!(rows_for_a(), original_a);

    let path = json!({"rule_id":rule_id});
    let edited = commit_and_check(
        &host,
        "rules_update",
        json!({"path":path,"body":{"name":"B edited"}}),
    )
    .await;
    snapshot.rules[0].name = "B edited".into();
    assert_eq!(edited["rule"], json!(snapshot.rules[0]));
    let selection = binding(
        "model_provider_instance",
        "inst-1",
        json!([rule_id, "builtin.email"]),
    );
    commit_and_check(&host, "subject_binding_upsert", selection.clone()).await;
    {
        let tables = host.rows.lock().unwrap();
        let associations = &tables["subject_rule_associations"];
        assert_eq!(associations.len(), 3);
        assert_eq!(
            associations
                .iter()
                .filter(|row| row["workspace_id"] == text(b))
                .count(),
            2
        );
    }
    assert_eq!(rows_for_a(), original_a);
    commit_and_check(&host, "rules_delete", json!({"path":path})).await;
    let state_b = invoke(&host, "state_get", json!({})).await;
    assert_eq!(state_b["rules"].as_array().unwrap().len(), 2);
    assert_eq!(
        state_b["subject_bindings"][0]["rule_ids"],
        json!(["builtin.email"])
    );
    assert_eq!(rows_for_a(), original_a);
    commit_and_check(
        &host,
        "subject_binding_delete",
        json!({"path":selection["path"]}),
    )
    .await;
    assert_eq!(
        invoke(&host, "state_get", json!({})).await["subject_bindings"],
        json!([])
    );
    assert_eq!(rows_for_a(), original_a);
    {
        let tables = host.rows.lock().unwrap();
        for collection in ["rules", "subject_bindings", "subject_rule_associations"] {
            assert_eq!(tables[collection].len(), 1);
            assert_eq!(tables[collection][0]["workspace_id"], text(a));
        }
    }
    host.set_workspace(a);
    assert_eq!(invoke(&host, "state_get", json!({})).await, state_a);
}
