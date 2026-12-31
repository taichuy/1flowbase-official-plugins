use crate::{build_chat_completion_body, ProviderInvocationInput};
use serde_json::json;

// #3146 R10 published Pi and OpenCode requests used the same 309-byte PNG.
const PNG: &str = concat!(
    "data:image/png;base64,",
    "iVBORw0KGgoAAAANSUhEUgAAAIAAAACACAIAAABMXPacAAAA/ElEQVR42u3RQQ0AMAgEsBOBhv3m39Fe",
    "iJgNSJrUQZPbq71Tq0WAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECA",
    "AAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQ",
    "IECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAEC",
    "BAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBEzwAbGeJCpTHM8pAAAA",
    "AElFTkSuQmCC",
);

#[test]
fn chat_body_preserves_published_png_and_client_block_order() {
    let image = json!({"type":"image_url","image_url":{"url":PNG}});
    let prompt = json!({"type":"text","text":"Describe the left half"});
    for blocks in [
        json!([prompt, image]),
        json!([prompt, {"type":"text","text":"Attached file"}, image, {"type":"text","text":"c.png"}]),
        json!([image]),
    ] {
        let input = ProviderInvocationInput {
            model: "deepseek-4.1f".into(),
            messages: serde_json::from_value(json!([{
                "role":"user", "content":"not a second copy", "content_blocks":blocks
            }]))
            .unwrap(),
            ..Default::default()
        };
        let body = build_chat_completion_body(&input).unwrap();
        assert_eq!(body["messages"], json!([{"role":"user", "content":blocks}]));
    }
}
