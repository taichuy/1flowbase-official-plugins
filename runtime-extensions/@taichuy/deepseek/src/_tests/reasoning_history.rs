use crate::{
    build_chat_completion_body, ProviderInvocationInput, ProviderMessage, ProviderMessageRole,
};
use serde_json::{json, Value};

#[test]
fn replay_preserves_explicit_empty_reasoning_and_rejects_non_text() {
    // OpenCode sends an explicit empty reasoning_content for a compaction
    // summary when the model returned only visible text.
    for text in [json!(""), json!("reasoning"), Value::Null, json!(1)] {
        let input = ProviderInvocationInput {
            model: "deepseek-v4-flash".into(),
            messages: vec![ProviderMessage {
                role: ProviderMessageRole::Assistant,
                content: "summary".into(),
                name: None,
                tool_call_id: None,
                is_error: None,
                tool_calls: None,
                content_blocks: Some(json!([
                    {"type":"reasoning","text":text},
                    {"type":"text","text":"summary"}
                ])),
            }],
            ..Default::default()
        };
        let result = build_chat_completion_body(&input);
        if text.is_string() {
            let wire = &result.unwrap()["messages"][0];
            assert_eq!(wire["content"], "summary");
            assert_eq!(wire["reasoning_content"], text);
        } else {
            assert!(result.is_err());
        }
    }
}
