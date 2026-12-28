use super::*;
use tokio_tungstenite::tungstenite::protocol::Role;

fn admitted() -> ProviderInvocationInput {
    let mut input = ProviderInvocationInput::default();
    input.client_transport = Some(ProviderClientTransport::Websocket);
    input.run_context.insert(
        "physical_transport_session".into(),
        json!({
            "logical_session_id":"logical", "generation":3, "worker_incarnation":7,
            "task_id":"task", "state":"active", "physical_deadline_unix_ms":unix_ms()+60000
        }),
    );
    input
}

#[test]
fn admitted_policy_matches_host_even_with_legacy_false() {
    use ChatGptTransportMode::*;
    let mut input = admitted();
    input
        .model_parameters
        .insert("use_responses_websocket".into(), json!(false));
    assert_eq!(
        responses_transport(HttpSse, &input).unwrap(),
        ResponsesWebsocket
    );
    input
        .model_parameters
        .insert("responses_transport_policy".into(), json!("force_http_sse"));
    assert_eq!(
        responses_transport(ResponsesWebsocket, &input).unwrap(),
        HttpSse
    );
    input.client_transport = Some(ProviderClientTransport::Http);
    input.model_parameters.insert(
        "responses_transport_policy".into(),
        json!("force_websocket"),
    );
    assert_eq!(
        responses_transport(HttpSse, &input).unwrap(),
        ResponsesWebsocket
    );
    input.model_parameters.clear();
    assert_eq!(
        responses_transport(ResponsesWebsocket, &input).unwrap(),
        HttpSse
    );
}

#[tokio::test]
async fn http_reservation_is_fenced_and_closed_without_peer_ack() {
    let mut sessions = Sessions::default();
    let mut input = admitted();
    input.client_transport = Some(ProviderClientTransport::Http);
    sessions.admit(&input).unwrap();
    let command = json!({"logical_session_id":"logical","generation":3,"worker_incarnation":7,
        "action":"drain","deadline_unix_ms":unix_ms()+60000});
    for field in ["worker_incarnation", "generation", "logical_session_id"] {
        let mut wrong = command.clone();
        wrong[field] = if field == "logical_session_id" {
            json!("other")
        } else {
            json!(8)
        };
        assert!(sessions.control(wrong).await.is_err());
    }
    let receipt = sessions.control(command.clone()).await.unwrap();
    assert_eq!(receipt["close_reason"], "requested_drain");
    assert_eq!(receipt["physical_state"], "closed");
    assert_eq!(receipt["closure_evidence"]["local_released"], true);
    assert_eq!(
        receipt["closure_evidence"]["identity"]["worker_incarnation"],
        7
    );
    assert!(receipt["close_acknowledged"].is_null());
    assert_eq!(sessions.control(command).await.unwrap(), receipt);
    assert!(sessions.admit(&input).is_err());
}

#[tokio::test]
async fn native_ws_streams_opaque_and_terminal_only_item_and_blocks_replay() {
    for complete in [true, false] {
        let (a, b) = tokio::io::duplex(4096);
        let mut session = ResponsesWebsocketSession {
            stream: WebSocketStream::from_raw_socket(a, Role::Client, None).await,
            turn_state: None,
            created_at: Instant::now(),
        };
        let mut peer = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let opaque = json!({"type":"response.opaque","extra":[42]});
        peer.send(Message::Text(opaque.to_string().into()))
            .await
            .unwrap();
        if complete {
            let terminal = json!({"type":"response.completed","response":{"id":"resp","status":"completed","output":[{"type":"message","content":[]}]}});
            peer.send(Message::Text(terminal.to_string().into()))
                .await
                .unwrap();
        } else {
            peer.send(Message::Close(None)).await.unwrap();
        }
        let mut events = vec![];
        let result = read_websocket_response(
            &mut session,
            &mut json!({"type":"response.create"}),
            "model".into(),
            true,
            &mut |event| {
                events.push(event.clone());
                Ok(())
            },
        )
        .await;
        assert!(
            matches!(&events[0], ProviderStreamEvent::NativeEvent{event,..} if event == &opaque)
        );
        if complete {
            result.unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(
                        e,
                        ProviderStreamEvent::OutputItem {
                            phase: ProviderOutputItemPhase::Done,
                            ..
                        }
                    ))
                    .count(),
                1
            );
        } else {
            let error = result.unwrap_err();
            assert!(!error.fallback_allowed && !error.reconnect_allowed);
        }
    }
}

#[test]
fn ready_is_scoped_to_live_host_socket_and_deadline() {
    let mut sessions = Sessions::default();
    let mut input = admitted();
    let created = Instant::now();
    let mut metadata = json!({});
    sessions
        .standalone
        .attach_transport(&mut metadata, created, false, true);
    assert!(metadata.get(RECEIPT_KEY).is_none());
    let state = sessions.admit(&input).unwrap();
    state.attach_transport(&mut metadata, created, true, true);
    assert_eq!(metadata[RECEIPT_KEY]["physical_state"], "ready");
    assert_eq!(metadata[RECEIPT_KEY]["generation"], 3);
    assert_eq!(metadata[RECEIPT_KEY]["reused"], true);
    assert!((1..=60000).contains(&metadata[RECEIPT_KEY]["ttl_remaining_ms"].as_u64().unwrap()));
    state.attach_transport(&mut metadata, created, false, false);
    assert_eq!(metadata[RECEIPT_KEY]["physical_state"], "faulted");
    state.websocket_response_ids_seen.insert("cursor".into());
    input
        .run_context
        .get_mut("physical_transport_session")
        .unwrap()["generation"] = json!(4);
    assert!(sessions
        .admit(&input)
        .unwrap()
        .websocket_response_ids_seen
        .is_empty());
    input
        .run_context
        .get_mut("physical_transport_session")
        .unwrap()["worker_incarnation"] = json!(8);
    assert!(sessions.admit(&input).is_err());
}

#[tokio::test]
async fn peer_ack_requires_observed_close() {
    let (a, b) = tokio::io::duplex(4096);
    let mut session = ResponsesWebsocketSession {
        stream: WebSocketStream::from_raw_socket(a, Role::Client, None).await,
        turn_state: None,
        created_at: Instant::now(),
    };
    let mut peer = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
    let (ack, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(close_peer(&mut session), async {
            assert!(matches!(peer.next().await, Some(Ok(Message::Close(_)))));
            let _ = peer.flush().await;
        })
    })
    .await
    .unwrap();
    assert!(ack);
}

#[tokio::test]
async fn close_after_discard_does_not_claim_peer_ack() {
    let mut runtime = ChatGptProviderRuntime::default();
    runtime.sessions.admit(&admitted()).unwrap().failed_age_ms = Some(17);
    let receipt = runtime
        .sessions
        .control(json!({
            "logical_session_id":"logical","generation":3,"worker_incarnation":7,
            "action":"close","deadline_unix_ms":unix_ms()+60000
        }))
        .await
        .unwrap();
    assert_eq!(receipt["close_reason"], "requested_close");
    assert_eq!(receipt["close_acknowledged"], false);
    assert_eq!(
        receipt["closure_evidence"]["no_ack_reason"],
        "transport_error"
    );
    assert_eq!(receipt["connection_age_ms"], 17);
}
