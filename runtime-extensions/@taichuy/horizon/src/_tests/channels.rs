use super::*;
#[test]
fn guard() {
    for (op, _) in TOOLS {
        assert_eq!(
            request(op, &Config::default(), &json!({})).err(),
            Some("disabled")
        )
    }
    let cfg = Config {
        enabled: true,
        ..Default::default()
    };
    for t in ["../foo", "a/b?x", "a//b", "a/b#secret"] {
        assert!(request("get_github_releases", &cfg, &json!({"target":t})).is_err())
    }
    assert!(request(
        "get_rss_items",
        &cfg,
        &json!({"target":"https://example.com"})
    )
    .is_err());
}
#[test]
fn mapping() {
    let rows = rows(
        "get_hackernews",
        json!({"hits":[{"title":"A","objectID":"42"}]}),
    )
    .unwrap();
    assert_eq!(rows[0]["url"], "https://news.ycombinator.com/item?id=42");
}
#[test]
fn paid_requests_keep_keys_in_headers() {
    for (op, domain) in [
        ("get_company_news", "gateway.example.com"),
        ("search_twitter", "api.apify.com"),
    ] {
        let cfg = Config {
            enabled: true,
            key: "test-secret".into(),
            targets: vec!["https://gateway.example.com".into()],
        };
        let request = request(op, &cfg, &json!({"target":"AAPL","query":"rust"})).unwrap();
        assert!(!request.url.contains("test-secret"));
        assert_eq!(Url::parse(&request.url).unwrap().host_str(), Some(domain));
        assert_eq!(request.headers["authorization"], "Bearer test-secret");
    }
}
#[test]
fn fixture_shapes() {
    for (op, data) in [
        (
            "get_company_news",
            json!({"results":[{"title":"a","url":"https://example.com/"}]}),
        ),
        ("search_twitter", json!([{"text":"a","id":"22"}])),
        (
            "search_gdelt",
            json!({"articles":[{"title":"a","url":"https://example.com/"}]}),
        ),
        (
            "get_reddit_posts",
            json!({"data":{"children":[{"data":{"title":"a","permalink":"/r/rust/"}}]}}),
        ),
    ] {
        let r = rows(op, data).unwrap();
        assert_eq!(r[0]["title"], "a");
        assert!(r[0]["url"].as_str().unwrap().starts_with("https://"));
    }
}
