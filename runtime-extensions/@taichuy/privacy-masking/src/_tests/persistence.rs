use super::*;
use std::{future::poll_fn, task::Poll};
use tokio::sync::oneshot;

#[tokio::test]
async fn owned_collection_write_failure_does_not_sync_host() {
    let host = FakeHost::new("ws-write-fail");
    *host.reject_mutation.lock().unwrap() = Some("insert");
    let err = operations::execute(&host, "rules_create", custom_rule("EMP"))
        .await
        .unwrap_err();
    assert_eq!(err.code, "plugin_data_write_failed");
    assert_eq!(host.events(), ["find_one", "insert"]);
    assert!(host.rows.lock().unwrap().is_empty());
    assert!(host.synced_policies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn invalid_regex_rejection_rolls_back_first_insert() {
    let host = FakeHost::new("ws-invalid-insert");
    let err = operations::execute(&host, "rules_create", custom_rule("["))
        .await
        .unwrap_err();
    assert_eq!(err.code, "privacy_custom_regex_invalid");
    assert_eq!(err.status, Some(400));
    assert_eq!(
        host.events(),
        ["find_one", "insert", "sync_policy", "delete"]
    );
    assert!(host.rows.lock().unwrap().is_empty());
    assert!(host.synced_policies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn host_sync_error_preserves_code_details_and_exact_previous_values() {
    let workspace = "ws-rollback-update";
    let host = FakeHost::new(workspace);
    // Deliberate whitespace and a policy missing catalog defaults: a reserialization or
    // snapshot taken after merging built-ins would not reproduce these stored bytes.
    let old = json!({
        "workspace_id": {"type": "string", "value": workspace},
        "policy_json": {"type": "string", "value": "{ \"enabled\": true, \"allowlist\": [\"old\"], \"rules\": [], \"subject_bindings\": [] }"},
        "config_updated_at": {"type": "string", "value": "2001-02-03T04:05:06Z"}
    });
    host.rows
        .lock()
        .unwrap()
        .insert(workspace.into(), old.clone());
    let mut reject = fail_status("privacy_policy_storage_unavailable", 503);
    reject.details = Some(json!({"retryable": true}));
    *host.reject_next_sync.lock().unwrap() = Some(reject);

    let result = operations::execute(
        &host,
        "settings_update",
        json!({ "body": { "enabled": false, "allowlist": ["new"] } }),
    )
    .await
    .unwrap_err();
    assert_eq!(result.code, "privacy_policy_storage_unavailable");
    assert_eq!(result.status, Some(503));
    assert_eq!(result.details, Some(json!({"retryable": true})));
    assert_eq!(
        host.events(),
        ["find_one", "update", "sync_policy", "update"]
    );
    assert_eq!(host.rows.lock().unwrap().get(workspace), Some(&old));
    assert!(host.synced_policies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_compensation_surfaces_both_failures() {
    let host = FakeHost::new("ws-rollback-failure");
    *host.reject_mutation.lock().unwrap() = Some("delete");
    let err = operations::execute(&host, "rules_create", custom_rule("["))
        .await
        .unwrap_err();
    assert_eq!(err.code, "privacy_policy_rollback_failed");
    assert_eq!(err.status, Some(500));
    let details = err.details.unwrap();
    assert_eq!(
        details["sync_error"]["code"],
        "privacy_custom_regex_invalid"
    );
    assert_eq!(
        details["rollback_error"]["code"],
        "plugin_data_write_failed"
    );
}

#[tokio::test]
async fn concurrent_workspace_writes_wait_before_reading_then_sync_the_merged_policy() {
    let workspace = "ws-concurrent";
    let host = FakeHost::new(workspace);
    let other_workspace = FakeHost::new("ws-concurrent-independent");
    let (release, paused) = oneshot::channel();
    *host.pause_next_sync.lock().unwrap() = Some(paused);
    let mut first = std::pin::pin!(operations::execute(
        &host,
        "rules_create",
        custom_rule("EMP")
    ));
    let mut second = std::pin::pin!(operations::execute(
        &host,
        "settings_update",
        json!({ "body": { "allowlist": ["allowed"] } })
    ));
    poll_fn(|cx| {
        assert!(first.as_mut().poll(cx).is_pending());
        assert_eq!(host.events(), ["find_one", "insert", "sync_policy"]);
        assert!(second.as_mut().poll(cx).is_pending());
        assert_eq!(host.events(), ["find_one", "insert", "sync_policy"]);
        Poll::Ready(())
    })
    .await;
    // A separate workspace can write while the first workspace is waiting on Host sync.
    let mut other = std::pin::pin!(operations::execute(
        &other_workspace,
        "settings_update",
        json!({ "body": { "enabled": false } })
    ));
    poll_fn(|cx| {
        assert!(matches!(other.as_mut().poll(cx), Poll::Ready(Ok(_))));
        Poll::Ready(())
    })
    .await;
    release.send(()).unwrap();
    let first = first.await.unwrap();
    let second = second.await.unwrap();
    assert_eq!(second["sync"]["policy_version"], 2);
    assert_eq!(
        host.events(),
        [
            "find_one",
            "insert",
            "sync_policy",
            "find_one",
            "update",
            "sync_policy"
        ]
    );
    let rows = host.rows.lock().unwrap();
    let raw = rows[workspace]["policy_json"]["value"].as_str().unwrap();
    let stored: Value = serde_json::from_str(raw).unwrap();
    assert_eq!(
        stored,
        json!(host.synced_policies.lock().unwrap().last().unwrap())
    );
    assert_eq!(stored["rules"][0], first["rule"]);
    assert_eq!(stored["allowlist"], json!(["allowed"]));
}

#[test]
fn per_call_worker_lock_excludes_another_process_until_released() {
    const CHILD_WORKSPACE: &str = "PRIVACY_MASKING_TEST_LOCK_WORKSPACE";
    const CHILD_TEST: &str =
        "tests::persistence::per_call_worker_lock_excludes_another_process_until_released";
    if let Ok(workspace) = std::env::var(CHILD_WORKSPACE) {
        assert_eq!(
            crate::workspace_lock::try_process_lock(&workspace)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AddrInUse
        );
        return;
    }
    let workspace = format!("ws-worker-test-{}", std::process::id());
    let lock = crate::workspace_lock::try_process_lock(&workspace).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD_TEST])
        .env(CHILD_WORKSPACE, &workspace)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
    drop(lock);
    assert!(crate::workspace_lock::try_process_lock(&workspace).is_ok());
}
