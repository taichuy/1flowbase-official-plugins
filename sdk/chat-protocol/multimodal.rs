//! Chat image messages are ordered parts, never flattened text plus attachments.
use crate::chat_content::{chat_content_item, responses_image_content_item};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};

fn is_image(block: &Value) -> bool {
    matches!(
        block.get("type").and_then(Value::as_str),
        Some("image" | "image_url" | "input_image")
    )
}

/// Leave text-only and reasoning history to the provider's existing lowering.
pub(crate) fn image_content(
    blocks: &[Value],
    role: &str,
    tool_call_id: Option<&str>,
) -> Result<Option<Value>> {
    let Some(first) = blocks.iter().position(is_image) else {
        return Ok(None);
    };
    ensure!(
        role == "user" || (role == "tool" && tool_call_id.is_some_and(|id| !id.trim().is_empty())),
        "image content_blocks[{first}] requires user or tool with tool_call_id, got role {role}"
    );
    let mut parts = Vec::with_capacity(blocks.len());
    for (index, block) in blocks.iter().enumerate() {
        if is_image(block) {
            let item = image_part(block).with_context(|| {
                format!("invalid image source in content_blocks[{index}] on role {role}")
            })?;
            parts.push(item);
        } else if matches!(block["type"].as_str(), Some("text" | "input_text")) {
            let text = block["text"]
                .as_str()
                .with_context(|| format!("content_blocks[{index}] must contain string text"))?;
            parts.push(json!({"type":"text", "text":text}));
        } else {
            bail!("unsupported canonical message block in image content_blocks[{index}] on role {role}");
        }
    }
    Ok(Some(Value::Array(parts)))
}

fn image_part(block: &Value) -> Option<Value> {
    // Only missing source fields may use the SDK's base64/PNG defaults.
    if let Some(source) = block.get("source") {
        let source = source.as_object()?;
        if !source.get("type").is_none_or(Value::is_string)
            || !source.get("media_type").is_none_or(Value::is_string)
        {
            return None;
        }
    }
    let item = responses_image_content_item(block.as_object()?)?;
    if !valid_image_url(item["image_url"].as_str()?)
        || !item.get("detail").is_none_or(Value::is_string)
    {
        return None;
    }
    chat_content_item(item)
}

// Check transport syntax only. The plugin neither fetches URLs nor decodes images.
fn valid_image_url(url: &str) -> bool {
    if let Some(inline) = url.strip_prefix("data:image/") {
        let Some((subtype, data)) = inline.split_once(";base64,") else {
            return false;
        };
        let payload = data.trim_end_matches('=');
        return !subtype.is_empty()
            && subtype
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
            && !payload.is_empty()
            && payload.len() % 4 != 1
            && data.len() - payload.len() <= 2
            && (data.len() == payload.len() || data.len() % 4 == 0)
            && payload
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'));
    }
    reqwest::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
}

#[cfg(test)]
#[path = "_tests/multimodal.rs"]
mod tests;
