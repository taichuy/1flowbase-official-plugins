use super::*;

#[test]
fn multiplex_keeps_one_worker_and_preserves_egress_responses() {
    let config =
        FixedYamlV1::from_yaml(include_str!("../../tests/fixtures/representative-v1.yaml"))
            .unwrap();
    let shared = Arc::new(tokio::sync::Mutex::new(
        Worker::new(config, PathBuf::from("missing-core")).unwrap(),
    ));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sync = json!({"operation":"sync_egresses","input":{}});
            let first = dispatch(shared.clone(), sync.clone()).await;
            assert_eq!(first["operation"], "sync_egresses");
            assert!(!first["result"]["egresses"].as_array().unwrap().is_empty());
            let rejected = dispatch(
                shared.clone(),
                json!({"operation":"sync_egresses","input":{"secret":"never-echo-this"}}),
            )
            .await;
            assert_eq!(rejected["operation"], "sync_egresses");
            assert!(rejected["error"]["code"].is_string());
            assert!(!rejected.to_string().contains("never-echo-this"));
            assert_eq!(dispatch(shared.clone(), sync).await, first);
        });
}
