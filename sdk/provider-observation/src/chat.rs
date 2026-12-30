use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

/// Lower the AI Native choice contract or a configured Chat Completions choice.
/// JSON text remains supported for provider parameters configured through the UI.
pub fn tool_choice(value: &Value) -> Result<Value> {
    let decoded;
    let value = if let Some(text) = value.as_str() {
        let text = text.trim();
        if matches!(text, "auto" | "none" | "required") {
            return Ok(json!(text));
        }
        decoded = serde_json::from_str::<Value>(text)
            .map_err(|_| anyhow::anyhow!("tool_choice must be a supported choice or valid JSON"))?;
        &decoded
    } else {
        value
    };

    if let Some(choice) = value.as_str() {
        if matches!(choice, "auto" | "none" | "required") {
            return Ok(value.clone());
        }
    }
    if let Some(choice) = value.as_object() {
        match choice.get("type").and_then(Value::as_str) {
            Some(kind @ ("auto" | "none" | "required")) if choice.len() == 1 => {
                return Ok(json!(kind));
            }
            Some("tool") if choice.len() == 2 => {
                if let Some(name) = choice.get("name").and_then(nonempty_name) {
                    return Ok(json!({"type": "function", "function": {"name": name}}));
                }
            }
            Some("function") if choice.len() == 2 => {
                if let Some(function) = choice.get("function").and_then(Value::as_object) {
                    if function.len() == 1 && function.get("name").and_then(nonempty_name).is_some()
                    {
                        return Ok(value.clone());
                    }
                }
            }
            _ => {}
        }
    }
    bail!("tool_choice must be auto, none, required, a Native {{type: tool, name}} choice, or a Chat Completions {{type: function, function: {{name}}}} choice");
}

fn nonempty_name(value: &Value) -> Option<&str> {
    value.as_str().filter(|name| !name.trim().is_empty())
}

/// Missing tools may inherit configured tools. A present field must still be an array, never null.
pub fn deserialize_tools<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Value>>, D::Error> {
    use serde::Deserialize;
    Vec::deserialize(deserializer).map(Some)
}

pub fn tools(
    primary: Option<&[Value]>,
    configured: impl FnOnce() -> Option<Value>,
) -> Option<Value> {
    match primary {
        None => configured(),
        Some([]) => None,
        Some(tools) => Some(Value::Array(tools.to_vec())),
    }
}

pub fn responses_image_content_item(object: &Map<String, Value>) -> Option<Value> {
    let image_url = object
        .get("source")
        .and_then(responses_image_source_url)
        .or_else(|| object.get("image_url").and_then(responses_image_url))
        .or_else(|| object.get("image").and_then(responses_image_url))
        .or_else(|| object.get("url").and_then(responses_image_url))?;
    let mut item = Map::new();
    item.insert("type".to_string(), Value::String("input_image".to_string()));
    item.insert("image_url".to_string(), Value::String(image_url));
    if let Some(detail) = object
        .get("detail")
        .or_else(|| {
            object
                .get("image_url")
                .and_then(|value| value.get("detail"))
        })
        .cloned()
    {
        item.insert("detail".to_string(), detail);
    }
    Some(Value::Object(item))
}

fn responses_image_source_url(source: &Value) -> Option<String> {
    let object = source.as_object()?;
    match object.get("type").and_then(Value::as_str) {
        Some("base64") | None => responses_base64_image_source_url(object),
        Some("url") => object
            .get("url")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        _ => None,
    }
}

fn responses_base64_image_source_url(object: &Map<String, Value>) -> Option<String> {
    let media_type = object
        .get("media_type")
        .and_then(Value::as_str)
        .unwrap_or("image/png");
    let data = object.get("data").and_then(Value::as_str)?;
    Some(format!("data:{media_type};base64,{data}"))
}

fn responses_image_url(value: &Value) -> Option<String> {
    value.as_str().map(ToOwned::to_owned).or_else(|| {
        value
            .get("url")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
    })
}

pub fn chat_content_item(item: Value) -> Option<Value> {
    match item.get("type").and_then(Value::as_str) {
        Some("input_text") => Some(json!({
            "type": "text",
            "text": item.get("text")?.clone(),
        })),
        Some("input_image") => {
            let mut image_url = Map::new();
            image_url.insert("url".to_string(), item.get("image_url")?.clone());
            if let Some(detail) = item.get("detail") {
                image_url.insert("detail".to_string(), detail.clone());
            }
            Some(json!({
                "type": "image_url",
                "image_url": image_url,
            }))
        }
        _ => None,
    }
}
