use super::*;
use runtime_extension_sdk::{
    serve_io, MultiplexEnvelope, MultiplexHostMessage as Host, MultiplexHostService,
    MultiplexWorkerMessage as Worker,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[test]
fn affinity_uses_host_winner_and_fails_closed_on_callback_errors() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(tokio::task::LocalSet::new().run_until(exercise()));
}

async fn exercise() {
    let (host, worker) = tokio::io::duplex(8192);
    let (r, w) = tokio::io::split(worker);
    let server = tokio::task::spawn_local(serve_io(r, w, dispatch));
    let (r, mut w) = tokio::io::split(host);
    let mut lines = BufReader::new(r).lines();
    for (index, (case, steps, expected)) in [
        (
            "new",
            vec!["miss", "write", "hit"],
            json!({"decision":"select","target_id":"b"}),
        ),
        (
            "bound",
            vec!["hit"],
            json!({"decision":"select","target_id":"b"}),
        ),
        (
            "offline",
            vec!["hit"],
            json!({"decision":"no_eligible_target","reason":"affinity_target_unavailable"}),
        ),
        (
            "malformed",
            vec!["bad"],
            json!({"decision":"no_eligible_target","reason":"plugin_data_unavailable"}),
        ),
        (
            "ambiguous",
            vec!["both"],
            json!({"decision":"no_eligible_target","reason":"plugin_data_unavailable"}),
        ),
        (
            "missing",
            vec![],
            json!({"decision":"no_eligible_target","reason":"conversation_required"}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let id = (index + 1).to_string();
        let mut request = json!({"method":"select_distribution","input":{"routing_policy_id":"p","conversation_id":"c","rule_version":"v","candidates":[{"target_id":"a","ready":true},{"target_id":"b","ready":case!="offline"}]}});
        if case == "missing" {
            request["input"]["conversation_id"] = Value::Null;
        }
        let mut frame = Host::Call {
            call_id: id.clone(),
            request,
        };
        let mut steps = steps.into_iter();
        loop {
            let mut wire = serde_json::to_vec(&MultiplexEnvelope::new(frame)).unwrap();
            wire.push(b'\n');
            w.write_all(&wire).await.unwrap();
            let out: MultiplexEnvelope<Worker> =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            match out.message {
                Worker::Response {
                    call_id, response, ..
                } => {
                    assert_eq!(call_id, id);
                    assert_eq!(steps.next(), None);
                    assert_eq!(response, json!({"ok":true,"result":expected}));
                    break;
                }
                Worker::Callback {
                    call_id,
                    callback_id,
                    service,
                    request,
                } => {
                    assert_eq!(call_id, id);
                    assert_eq!(service, MultiplexHostService::PluginDataV1);
                    let step = steps.next().unwrap();
                    let op = &request["operations"][0];
                    assert_eq!(
                        op["target"],
                        json!({"kind":"owned_collection","collection_code":"affinity"})
                    );
                    if step == "write" {
                        assert_eq!(request["idempotency_key"], "p:c:v");
                        assert_eq!(op["operation"], "upsert");
                        assert_eq!(op["values"]["target_id"]["value"], "a");
                    } else {
                        assert_eq!(op["operation"], "find_one");
                        assert_eq!(op["filters"].as_array().unwrap().len(), 3);
                        assert!(request.get("idempotency_key").is_none());
                    }
                    let results = match step {
                        "write" => json!([{"result":"mutation","affected":1}]),
                        "hit" => {
                            json!([{"result":"optional_row","row":{"values":{"target_id":{"type":"string","value":"b"}}}}])
                        }
                        "bad" => json!([]),
                        _ => json!([{"result":"optional_row","row":null}]),
                    };
                    let mut response = json!({"result":{"results":results,"replayed":false}});
                    if step == "both" {
                        response["error"] = json!({"kind":"storage_unavailable","code":"storage_unavailable","retryable":true});
                    }
                    frame = Host::CallbackResult {
                        call_id,
                        callback_id,
                        response,
                    };
                }
                _ => panic!("unexpected frame"),
            }
        }
    }
    drop(lines);
    drop(w);
    server.await.unwrap().unwrap();
}
