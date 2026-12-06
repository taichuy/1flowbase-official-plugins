use super::*;
use std::time::Duration;

// Withhold both API responses until both reads have arrived. Serial code cannot
// pass this barrier; this tests overlap without a wall-clock speed assertion.
#[tokio::test]
async fn profile_and_email_reads_overlap_and_both_must_succeed() {
    for rejected in [None, Some("/user"), Some("/user/emails")] {
        tokio::task::LocalSet::new().run_until(async {
            let (host, worker) = tokio::io::duplex(8192);
            let (worker_read, worker_write) = tokio::io::split(worker);
            let runner = tokio::task::spawn_local(serve_io(worker_read, worker_write, crate::dispatch));
            let (host_read, mut writer) = tokio::io::split(host);
            let mut reader = BufReader::new(host_read);
            let mut store=Store::default();
            let (cb,_)=start(&mut store,json!({})).await;
            let call = MultiplexEnvelope::new(MultiplexHostMessage::Call {
                call_id: "1".into(),
                request: json!({"method":"execute","input":{
                    "handler":"authenticate","config_payload":config(),"input_payload":cb}}),
            });
            writer.write_all(format!("{}\n",serde_json::to_string(&call).unwrap()).as_bytes()).await.unwrap();
            for operation in ["get","delete"] {
                let msg=next(&mut reader).await;
                let MultiplexWorkerMessage::Callback{ref service,ref request,..}=msg else { panic!() };
                assert_eq!(request["operation"], operation);
                let res=store.service(service.clone(),request.clone());
                answer(&mut writer,msg,res).await;
            }
            let token = next(&mut reader).await;
            answer(&mut writer, token, http(json!({"access_token":TOKEN}))).await;
            let first = next(&mut reader).await;
            let second = next(&mut reader).await;
            let mut paths = Vec::new();
            for message in [first, second] {
                let MultiplexWorkerMessage::Callback { ref request, ref service, .. } = message else { panic!("expected API read") };
                assert!(matches!(service, MultiplexHostService::HttpEgressV1));
                assert_eq!(request["headers"]["authorization"], format!("Bearer {TOKEN}"));
                let url = url::Url::parse(request["url"].as_str().unwrap()).unwrap();
                let path = url.path();
                paths.push(path.to_owned());
                let response = if rejected == Some(path) {
                    json!({"result":{"status":503,"headers":{},"body_base64":STANDARD.encode(format!("{SECRET}-{TOKEN}-{CODE}"))}})
                } else if path == "/user" {
                    http(json!({"id":42,"login":"fixture","created_at":"2010-01-01T00:00:00Z"}))
                } else {
                    assert_eq!(path,"/user/emails");
                    http(json!([{"email":"primary@example.test","primary":true,"verified":true}]))
                };
                answer(&mut writer, message, response).await;
            }
            paths.sort();
            assert_eq!(paths, ["/user", "/user/emails"]);
            let path=if rejected.is_none() {
                let msg=next(&mut reader).await;
                let MultiplexWorkerMessage::Callback{service:MultiplexHostService::AuthenticationExchangeV1,ref request,..}=msg else {panic!()};
                assert_eq!(request["profile"]["email"],"primary@example.test");
                answer(&mut writer,msg,json!({"result":{"outcome":"signed_in","redirect_path":"/home"}})).await;
                "/home"
            } else {"/sign-in?auth_error=external_auth_failed"};
            let MultiplexWorkerMessage::Response{response,..}=next(&mut reader).await else {panic!()};
            cleared(&response,&cb,path);
            writer.shutdown().await.unwrap();
            runner.await.unwrap().unwrap();
        }).await;
    }
}

async fn next(
    reader: &mut BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
) -> MultiplexWorkerMessage {
    let mut line = String::new();
    let count = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("both API reads must be sent before either response is returned")
        .unwrap();
    assert!(count > 0);
    serde_json::from_str::<MultiplexEnvelope<MultiplexWorkerMessage>>(&line)
        .unwrap()
        .message
}

async fn answer(
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    message: MultiplexWorkerMessage,
    response: Value,
) {
    let MultiplexWorkerMessage::Callback {
        call_id,
        callback_id,
        ..
    } = message
    else {
        panic!("expected HTTP callback")
    };
    let frame = MultiplexEnvelope::new(MultiplexHostMessage::CallbackResult {
        call_id,
        callback_id,
        response,
    });
    writer
        .write_all(format!("{}\n", serde_json::to_string(&frame).unwrap()).as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn concurrent_starts_for_one_entry_have_independent_transactions() {
    let store = std::cell::RefCell::new(Store::default());
    let start = || {
        invoke(
            config(),
            json!({"method":"GET","action":"start","login_entry_id":"entry-1"}),
            |s, r| store.borrow_mut().service(s, r),
        )
    };
    let (a, b) = tokio::join!(start(), start());
    let callback = |response: Value| {
        let result = &response["result"];
        let url = url::Url::parse(result["location"].as_str().unwrap()).unwrap();
        let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
        let cookie = &result["set_cookies"][0];
        json!({"method":"GET","action":"callback","login_entry_id":"entry-1","query":{"state":state,"error":"access_denied"},"cookies":{(cookie["name"].as_str().unwrap()):cookie["value"]}})
    };
    let (a, b) = (callback(a), callback(b));
    assert_ne!(a["query"]["state"], b["query"]["state"]);
    assert_eq!(store.borrow().0.len(), 2);
    let cancel = |cb: Value| invoke(config(), cb, |s, r| store.borrow_mut().service(s, r));
    let (ra, rb) = tokio::join!(cancel(a.clone()), cancel(b.clone()));
    cleared(&ra, &a, "/sign-in?auth_error=cancelled");
    cleared(&rb, &b, "/sign-in?auth_error=cancelled");
    assert!(store.borrow().0.is_empty());
}
