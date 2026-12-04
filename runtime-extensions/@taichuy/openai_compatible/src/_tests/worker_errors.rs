use super::*;

#[test]
fn upstream_http_error_preserves_wire_message_and_typed_details() {
    let body = " \n{\"future_error\":{\"shape\":\"unknown\"}}\n ";
    let details = json!({"status": 500, "request_id": "fixture-id"});
    let error = ProviderRuntimeError {
        kind: openai_compatible_provider::ProviderRuntimeErrorKind::ProviderUpstreamError,
        message: body.into(),
        provider_summary: Some("summary, not the body".into()),
        provider_details: Some(details.clone()),
    };
    assert_eq!(
        worker_stream_error(anyhow::Error::new(error).context("invoke")),
        json!({"type":"error", "error": {"kind":"provider_upstream_error", "message":body,
            "provider_summary":"summary, not the body", "provider_details":details}})
    );
}

#[test]
fn untyped_stream_error_keeps_existing_fallback() {
    assert_eq!(
        worker_stream_error(anyhow::anyhow!("fixture failure")),
        json!({"type":"error", "error":{"kind":"provider_upstream_error",
            "message":"fixture failure", "provider_summary":null, "provider_details":null}})
    );
}
