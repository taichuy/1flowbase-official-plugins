use super::*;

fn request(id: &str, rule: &str) -> Value {
    json!({"path":{"subject_kind":"agent_logs","subject_id":id},
        "body":{"subject_name":"forged","restore_output":true,"rule_mode":"selected_rules","rule_ids":[rule]}})
}

async fn logs(host: &FakeHost, candidates: bool) -> Value {
    let query = if candidates {
        json!({"view":"candidates"})
    } else {
        json!({})
    };
    invoke(host, "subjects_list", json!({"query":query})).await["agent_logs"].clone()
}

#[tokio::test]
async fn global_logs_are_one_way_and_move_between_views() {
    let host = FakeHost::new("ws-global");
    let available = logs(&host, true).await;
    assert_eq!(available.as_array().unwrap().len(), 1);
    assert_eq!(
        available[0],
        json!({"subject_id":"all","name":"全部采集来源","binding":null})
    );
    assert_eq!(logs(&host, false).await, json!([]));
    for _ in 0..2 {
        let result = invoke(
            &host,
            "subject_binding_upsert",
            request("all", "builtin.email"),
        )
        .await;
        assert_eq!(result["binding"]["restore_output"], false);
        assert_eq!(result["binding"]["subject_name"], "全部采集来源");
        assert_eq!(
            logs(&host, false).await,
            json!([{"subject_id":"all","name":"全部采集来源","binding":result["binding"]}])
        );
        assert_eq!(
            logs(&host, true).await.as_array().unwrap(),
            &available.as_array().unwrap()[1..]
        );
    }
    invoke(
        &host,
        "subject_binding_delete",
        request("all", "builtin.email"),
    )
    .await;
    assert_eq!(logs(&host, true).await, available);
}

#[tokio::test]
async fn unknown_log_ids_never_publish() {
    let host = FakeHost::new("ws-invalid");
    for id in [
        "ALL",
        " all ",
        "client",
        "client:ff",
        "client:20",
        "client:636f646578",
    ] {
        for op in ["subject_binding_upsert", "subject_binding_delete"] {
            assert!(operations::execute(&host, op, request(id, "builtin.email"))
                .await
                .is_err());
        }
    }
    assert!(host.synced_policies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn empty_selected_log_rules_never_create_an_unprotected_binding() {
    let host = FakeHost::new("ws-empty");
    let mut body = request("all", "builtin.email");
    body["body"]["rule_ids"] = json!([]);
    assert!(operations::execute(&host, "subject_binding_upsert", body)
        .await
        .is_err());
    assert!(host.synced_policies.lock().unwrap().is_empty());
}
