use crate::{build_typed_chat_completion_body, ProviderInvocationInput};
use serde_json::{json, Value};

fn replay(role: &str, block: Value) -> anyhow::Result<Value> {
    let input: ProviderInvocationInput = serde_json::from_value(json!({
        "contract_version": "1flowbase.provider/v2",
        "provider_instance_id": "provider-test",
        "provider_code": "openai_compatible",
        "protocol": "openai_compatible",
        "model": "deepseek-v4-flash",
        "messages": [{
            "role": role,
            "content": "summary",
            "content_blocks": [block, {"type": "text", "text": "summary"}]
        }],
        "required_capabilities": ["message_blocks.reasoning_history.v1"]
    }))
    .unwrap();
    build_typed_chat_completion_body(&input)
}

#[test]
fn assistant_reasoning_preserves_empty_and_nonempty_strings_on_wire() {
    for text in ["", "private reasoning"] {
        let body = replay("assistant", json!({"type": "reasoning", "text": text})).unwrap();
        assert_eq!(
            body["messages"],
            json!([{"role": "assistant", "content": "summary", "reasoning_content": text}])
        );
    }
}

#[test]
fn reasoning_rejects_missing_null_and_non_string_text() {
    for block in [
        json!({"type": "reasoning"}),
        json!({"type": "reasoning", "text": null}),
        json!({"type": "reasoning", "text": 1}),
    ] {
        let error = replay("assistant", block).unwrap_err();
        assert!(error.to_string().contains("must contain string text"));
    }
}

#[test]
fn reasoning_rejects_non_assistant_and_redacted_history() {
    for text in ["", "private reasoning"] {
        let error = replay("user", json!({"type": "reasoning", "text": text})).unwrap_err();
        assert!(error.to_string().contains("only valid on assistant"));
        let error = replay(
            "assistant",
            json!({"type": "reasoning_redacted", "text": text}),
        )
        .unwrap_err();
        assert!(error.to_string().contains("redacted reasoning"));
    }
}
