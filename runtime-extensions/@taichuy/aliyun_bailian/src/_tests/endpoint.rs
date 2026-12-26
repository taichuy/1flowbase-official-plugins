use super::*;

#[test]
fn full_url_is_inference_only() {
    let raw = "https://example.org/gw/api/v1/services/aigc/text-generation/generation?x=a%2Fb&x=2";
    let config = normalize_provider_config(&serde_json::json!({
        "api_key":"test", "base_url":raw, "full_url":true
    }))
    .unwrap();
    assert_eq!(
        build_inference_url(
            &config,
            BailianProtocol::DashScope,
            "/services/aigc/text-generation/generation"
        )
        .unwrap(),
        raw
    );
    assert_eq!(
        build_url(&config, BailianProtocol::OpenAiResponses, "/models").unwrap(),
        "https://example.org/gw/compatible-mode/v1/models"
    );
}

#[test]
fn legacy_base_joins_before_query() {
    let config = normalize_provider_config(&serde_json::json!({
        "api_key":"test", "base_url":"https://example.org/gw/?q=1"
    }))
    .unwrap();
    assert_eq!(
        build_inference_url(
            &config,
            BailianProtocol::DashScope,
            "/services/aigc/text-generation/generation"
        )
        .unwrap(),
        "https://example.org/gw/api/v1/services/aigc/text-generation/generation?q=1"
    );
}

#[test]
fn protocol_prefix_is_not_part_of_catalog_root() {
    use BailianProtocol::*;
    for (protocol, prefix, path) in [
        (OpenAiChat, "/compatible-mode/v1", "/chat/completions"),
        (OpenAiResponses, "/compatible-mode/v1", "/responses"),
        (AnthropicMessages, "/apps/anthropic", "/v1/messages"),
        (
            DashScope,
            "/api/v1",
            "/services/aigc/multimodal-generation/generation",
        ),
    ] {
        let raw = format!("https://example.org/gw{prefix}{path}?route=1");
        let config = normalize_provider_config(&json!({
            "api_key":"test", "base_url": raw, "full_url": true
        }))
        .unwrap();
        assert_eq!(build_inference_url(&config, protocol, path).unwrap(), raw);
        assert_eq!(
            build_url(&config, OpenAiResponses, "/models").unwrap(),
            "https://example.org/gw/compatible-mode/v1/models"
        );
        let legacy = normalize_provider_config(&json!({
            "api_key":"test", "base_url": format!("https://example.org/gw{prefix}/?route=1"), "full_url": false
        })).unwrap();
        assert_eq!(build_inference_url(&legacy, protocol, path).unwrap(), raw);
    }
}

#[test]
fn full_url_requires_explicit_base_url() {
    for input in [
        json!({"api_key":"test", "full_url":true}),
        json!({"api_key":"test", "full_url":true, "base_url":null}),
        json!({"api_key":"test", "full_url":true, "base_url":"  "}),
    ] {
        assert!(normalize_provider_config(&input).is_err());
    }
    let legacy = normalize_provider_config(&json!({"api_key":"test", "full_url":false})).unwrap();
    assert_eq!(legacy.base_url, DEFAULT_BASE_URL);
}
