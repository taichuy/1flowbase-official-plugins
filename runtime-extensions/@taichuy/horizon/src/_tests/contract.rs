use super::*;
#[test]
fn configuration_boundary() {
    for s in [
        "http://example.com",
        "https://127.1/a",
        "https://a:b@site.com",
        "https://[::1]",
        "https://localhost/a",
    ] {
        assert!(web(s).is_err(), "{s}");
    }
    assert!(web("https://news.google.com/rss").is_ok());
    let mut cfg = Config {
        key: "private".into(),
        ..Default::default()
    };
    assert!(!cfg.summary("github").to_string().contains("private"));
    assert!(cfg.validate("twitter").is_ok());
    cfg.enabled = true;
    cfg.key.clear();
    assert!(cfg.validate("twitter").is_err());
}
#[test]
fn feeds() {
    let rows=parse::feed(r#"<rss><channel><item><title><![CDATA[A & B]]></title><link>https://example.com/a?x=1&amp;y=2</link><source>BBC</source></item></channel></rss>"#).unwrap();
    assert_eq!(rows[0]["title"], "A & B");
    assert_eq!(rows[0]["url"], "https://example.com/a?x=1&y=2");
    assert_eq!(
        parse::feed(
            r#"<feed><entry><title>Hi</title><link href="https://example.com/x"/></entry></feed>"#
        )
        .unwrap()[0]["title"],
        "Hi"
    );
    assert!(parse::feed("<html>blocked</html>").is_err());
}
#[test]
fn aggregate() {
    let mut out = Report::default();
    let row = json!({"url":"https://example.com","title":"A"});
    out.add("google", Ok(vec![row.clone(), row]));
    out.add("gdelt", Err("network"));
    let v = out.finish();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["status"], "partial_failure");
}
