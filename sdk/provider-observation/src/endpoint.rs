//! Inference overrides must not become prefixes for catalog or accounting calls.
use anyhow::{ensure, Context, Result};
use reqwest::Url;
use serde_json::Value;

/// Returns the service base and the optional exact inference endpoint.
pub fn resolve(
    config: &serde_json::Map<String, Value>,
    default: Option<&str>,
) -> Result<(String, Option<String>)> {
    let raw = config
        .get("base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if config.get("full_url").and_then(Value::as_bool) != Some(true) {
        return Ok((
            raw.or(default).context("base_url is required")?.to_owned(),
            None,
        ));
    }
    let mut url =
        Url::parse(raw.context("base_url is required")?).context("invalid inference URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.has_host() && url.fragment().is_none(),
        "expected an HTTP(S) inference URL without a fragment"
    );
    let endpoint = url.to_string();
    let path = url.path().trim_end_matches('/');
    let base = [
        "/chat/completions",
        "/responses",
        "/v1/messages",
        "/services/aigc/text-generation/generation",
        "/services/aigc/multimodal-generation/generation",
    ]
    .iter()
    .find_map(|suffix| path.strip_suffix(suffix))
    .or_else(|| path.split_once("/v1beta/models/").map(|(prefix, _)| prefix))
    .unwrap_or("")
    .to_owned();
    url.set_path(&base);
    url.set_query(None);
    Ok((url.to_string(), Some(endpoint)))
}

pub fn request_url(base: &str, endpoint: Option<&str>, path: &str) -> Result<Url> {
    let mut url = Url::parse(endpoint.unwrap_or(base)).context("invalid provider URL")?;
    if endpoint.is_none() {
        url.set_path(&format!("{}{path}", url.path().trim_end_matches('/')));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(raw: &str, full: bool) -> serde_json::Map<String, Value> {
        serde_json::from_value(serde_json::json!({"base_url":raw,"full_url":full})).unwrap()
    }

    #[test]
    fn exact_inference_and_separate_catalog() {
        for (path, prefix) in [
            ("/v1/responses", "/v1"),
            ("/v1/chat/completions", "/v1"),
            ("/v1/messages", ""),
            ("/v1beta/models/a:streamGenerateContent", ""),
            ("/custom/", ""),
        ] {
            let raw = format!("https://example.org{path}?x=1");
            let (base, full) = resolve(&config(&raw, true), None).unwrap();
            assert_eq!(
                request_url(&base, full.as_deref(), "/responses")
                    .unwrap()
                    .as_str(),
                raw
            );
            assert_eq!(
                request_url(&base, None, "/models").unwrap().as_str(),
                format!("https://example.org{prefix}/models")
            );
        }
    }

    #[test]
    fn legacy_mode_joins_before_query() {
        let (base, full) = resolve(&config("https://example.org/v1/?q=x", false), None).unwrap();
        assert_eq!(
            request_url(&base, full.as_deref(), "/responses")
                .unwrap()
                .as_str(),
            "https://example.org/v1/responses?q=x"
        );
        assert!(resolve(&config("not-url", true), None).is_err());
    }
}
