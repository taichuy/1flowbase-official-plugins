use super::*;

#[test]
fn chat_messages_wrap_native_calls_once_and_preserve_wire_calls() {
    let encoded = r#"{ "q": "hello" }"#;
    let wire = json!({
        "id": "c4", "type": "function", "index": 3,
        "function": {"name": "existing", "arguments": encoded}
    });
    let input = ProviderInvocationInput {
        messages: serde_json::from_value(json!([
            {"role": "assistant", "content": "", "tool_calls": [
                {"id": "c1", "name": "lookup", "arguments": {"q": "hello"}},
                {"id": "c2", "name": "lookup", "arguments": encoded},
                {"id": "c3", "name": "ping", "arguments": {}},
                wire
            ]},
            {"role": "tool", "content": "found", "tool_call_id": "c1"}
        ]))
        .unwrap(),
        ..Default::default()
    };

    let messages = build_chat_messages(&input);
    assert_eq!(
        messages[0]["tool_calls"],
        json!([
            {"id": "c1", "type": "function", "function": {"name": "lookup", "arguments": r#"{"q":"hello"}"#}},
            {"id": "c2", "type": "function", "function": {"name": "lookup", "arguments": encoded}},
            {"id": "c3", "type": "function", "function": {"name": "ping", "arguments": "{}"}},
            wire
        ])
    );
    assert_eq!(messages[1]["tool_call_id"], "c1");
    assert!(messages[1].get("tool_calls").is_none());
}
