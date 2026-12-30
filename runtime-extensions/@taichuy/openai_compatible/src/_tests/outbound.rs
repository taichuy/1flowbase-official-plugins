use crate::{build_typed_chat_completion_body, ProviderInvocationInput};
use serde_json::{json, Value};

fn outbound(role: &str, blocks: Value) -> anyhow::Result<Value> {
    let input = serde_json::from_value(json!({
        "contract_version":"1flowbase.provider/v2", "provider_instance_id":"test",
        "provider_code":"openai_compatible", "protocol":"openai_compatible", "model":"test",
        "messages":[{"role":role,"content":"fallback","content_blocks":blocks}]
    }))?;
    Ok(build_typed_chat_completion_body(&input)?["messages"][0]["content"].take())
}

#[test]
fn outbound_preserves_order_detail_and_image_only_without_fallback() {
    let image =
        json!({"type":"image_url","image_url":{"url":"https://example.invalid/a","detail":"high"}});
    let mixed = json!([
        {"type":"text","text":" A "}, image, {"type":"text","text":"B"},
        {"type":"image_url","image_url":{"url":"https://example.invalid/b","detail":"low"}}
    ]);
    assert_eq!(outbound("user", mixed.clone()).unwrap(), mixed);
    assert_eq!(
        outbound(
            "user",
            json!([{"type":"image","source":{"media_type":"image/jpeg","data":"YQ=="}}])
        )
        .unwrap(),
        json!([{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,YQ=="}}])
    );
    assert_eq!(outbound("user", json!([image])).unwrap(), json!([image]));
    for role in ["tool", "system", "assistant"] {
        let error = outbound(role, json!([image])).unwrap_err().to_string();
        assert!(
            error.contains(role) && error.contains("image") && error.contains("[0]"),
            "{error}"
        );
    }
    assert!(outbound("user", json!([{"type":"image_url"}])).is_err());
    for blocks in [Value::Null, json!([]), json!([{"type":"text","text":""}])] {
        assert_eq!(outbound("user", blocks).unwrap(), "fallback");
    }
    assert_eq!(
        outbound(
            "user",
            json!([{"type":"text","text":"A"},{"type":"text","text":"B"}])
        )
        .unwrap(),
        "AB"
    );
}

#[test]
fn outbound_chat_lowers_native_choices() {
    for (choice, expected) in [
        (json!({"type":"none"}), json!("none")),
        (json!({"type":"auto"}), json!("auto")),
        (json!({"type":"required"}), json!("required")),
        (
            json!({"type":"tool","name":"lookup"}),
            json!({"type":"function","function":{"name":"lookup"}}),
        ),
    ] {
        let mut input = ProviderInvocationInput {
            model: "test".into(),
            ..Default::default()
        };
        input.model_parameters.insert("tool_choice".into(), choice);
        assert_eq!(
            build_typed_chat_completion_body(&input).unwrap()["tool_choice"],
            expected
        );
    }
}

#[test]
fn outbound_only_absent_tools_inherit_parameter() {
    let old = json!([{"type":"function","function":{"name":"old"}}]);
    let mut raw = json!({"contract_version":"1flowbase.provider/v2","provider_instance_id":"test",
        "provider_code":"openai_compatible","protocol":"openai_compatible","model":"test","messages":[{"role":"user","content":"hi"}],
        "model_parameters":{"tools":old.to_string()}});
    let wire = |raw: &Value| {
        build_typed_chat_completion_body(&serde_json::from_value(raw.clone()).unwrap()).unwrap()
    };
    assert_eq!(wire(&raw)["tools"], old);
    raw["tools"] = json!([]);
    assert!(wire(&raw).get("tools").is_none());
    raw["tools"] = json!([{"type":"function","function":{"name":"new"}}]);
    assert_eq!(wire(&raw)["tools"], raw["tools"]);
    raw["tools"] = Value::Null;
    assert!(serde_json::from_value::<ProviderInvocationInput>(raw).is_err());
}
