//! Best-effort display metadata for observed iLink item type 8, not a video download.
use serde_json::Value;

pub(super) fn summary(item: &Value) -> String {
    let payloads = std::iter::once(item).chain(
        item.as_object()
            .into_iter()
            .flatten()
            .filter(|(k, v)| k.ends_with("_item") && v.is_object())
            .map(|(_, v)| v),
    );
    let mut lines = Vec::new();
    for payload in payloads {
        for (field, label) in [
            ("title", "标题"),
            ("description", "摘要"),
            ("desc", "摘要"),
            ("author", "作者"),
        ] {
            if let Some(s) = payload[field]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let line = format!("{label}：{s}");
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
        }
    }
    if let Some(text) = item["unsupported_item"]["text"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        lines.push(format!("微信附带文字：{text}"));
    }
    if lines.is_empty() {
        "[微信分享卡片：未解析到可读正文]".into()
    } else {
        format!("[微信分享卡片]\n{}", lines.join("\n"))
    }
}
