use serde_json::Value;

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
