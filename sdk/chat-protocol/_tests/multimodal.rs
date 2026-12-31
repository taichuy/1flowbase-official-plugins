use crate::{build_invocation_messages, ProviderInvocationInput};
use serde_json::{json, Value};

fn wire(messages: Value) -> anyhow::Result<Vec<Value>> {
    let input = ProviderInvocationInput {
        messages: serde_json::from_value(messages).unwrap(),
        ..Default::default()
    };
    build_invocation_messages(&input)
}

#[test]
fn tool_images_stay_with_their_call_and_keep_order_detail_and_duplicates() {
    let source =
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"YQ=="}});
    let url = json!({"type":"input_image","image_url":"https://example.invalid/a","detail":"low"});
    let text = json!({"type":"text","text":" between "});
    let messages = wire(json!([
        {"role":"tool","tool_call_id":"a","content":"fallback","content_blocks":[source,text,url,source]},
        {"role":"tool","tool_call_id":"b","content":"fallback","content_blocks":[url]}
    ])).unwrap();
    let inline = json!({"type":"image_url","image_url":{"url":"data:image/png;base64,YQ=="}});
    let remote =
        json!({"type":"image_url","image_url":{"url":"https://example.invalid/a","detail":"low"}});
    assert_eq!(
        messages,
        vec![
            json!({"role":"tool","tool_call_id":"a","content":[inline,text,remote,inline]}),
            json!({"role":"tool","tool_call_id":"b","content":[remote]})
        ]
    );
}

#[test]
fn images_reject_wrong_roles_and_unlinked_tool_results() {
    for (role, id) in [
        ("system", Some("a")),
        ("assistant", Some("a")),
        ("tool", None),
        ("tool", Some("")),
        ("tool", Some("  ")),
    ] {
        let err = wire(json!([{
            "role":role,"tool_call_id":id,"content":"fallback","content_blocks":[
                {"type":"text","text":"before"},
                {"type":"image_url","image_url":{"url":"https://example.invalid/a"}}
            ]
        }]))
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(role) && err.contains("image") && err.contains("[1]"),
            "{err}"
        );
    }
}

#[test]
fn invalid_image_or_unsupported_neighbor_never_becomes_partial_content() {
    for invalid in [
        json!({"type":"image_url"}),
        json!({"type":"image_url","image_url":{"url":"  "}}),
        json!({"type":"image_url","image_url":{"url":"file:///tmp/a.png"}}),
        json!({"type":"image_url","image_url":{"url":"data:text/plain;base64,YQ=="}}),
        json!({"type":"image_url","image_url":{"url":"data:image/png;base64,%%%"}}),
        json!({"type":"image","source":{"media_type":"image/png","data":""}}),
        json!({"type":"image","source":{"media_type":"application/pdf","data":"YQ=="}}),
        json!({"type":"image","source":{"media_type":42,"data":"YQ=="}}),
        json!({"type":"image","source":{"type":null,"data":"YQ=="}}),
        json!({"type":"input_image","image_url":"https://example.invalid/a","detail":42}),
        json!({"type":"document"}),
        json!({"type":"tool_result"}),
        json!({"type":"reasoning","text":"private"}),
        json!({"type":"reasoning_redacted"}),
        json!({"type":"future_vendor_block"}),
    ] {
        let err = wire(json!([{
            "role":"user","content":"fallback","content_blocks":[
                {"type":"image_url","image_url":{"url":"https://example.invalid/a"}}, invalid
            ]
        }]))
        .unwrap_err()
        .to_string();
        assert!(err.contains("[1]"), "{invalid}: {err}");
    }
}
