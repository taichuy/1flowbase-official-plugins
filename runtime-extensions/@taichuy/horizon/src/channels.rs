use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use runtime_extension_sdk::HttpEgressRequest;
use std::collections::BTreeMap;
pub const TOOLS: [(&str, &str); 11] = [
    ("search_google_news", "google"),
    ("search_gdelt", "gdelt"),
    ("get_hackernews", "hackernews"),
    ("get_hackernews_comments", "hackernews"),
    ("get_github_releases", "github"),
    ("get_github_events", "github"),
    ("get_rss_items", "rss"),
    ("get_reddit_posts", "reddit"),
    ("get_telegram_messages", "telegram"),
    ("search_twitter", "twitter"),
    ("get_company_news", "openbb"),
];
fn request(op: &str, c: &Config, q: &Value) -> Result<HttpEgressRequest> {
    if !c.enabled {
        return Err("disabled");
    }
    let param = |k: &str| q[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let term = || param("query").ok_or("query_required");
    let target = param("target").unwrap_or_default();
    let mut headers = BTreeMap::from([("user-agent".into(), "1flowbase-Horizon/0.1".into())]);
    let mut data = None;
    let mut url = match op {
        "search_google_news" => web("https://news.google.com/rss/search")?,
        "search_gdelt" => web("https://api.gdeltproject.org/api/v2/doc/doc")?,
        "get_hackernews" | "get_hackernews_comments" => {
            web("https://hn.algolia.com/api/v1/search")?
        }
        "get_github_events" if valid(target) => web(&format!(
            "https://api.github.com/users/{target}/events/public"
        ))?,
        "get_github_releases"
            if target
                .split_once('/')
                .is_some_and(|(a, b)| valid(a) && valid(b)) =>
        {
            web(&format!("https://api.github.com/repos/{target}/releases"))?
        }
        "get_rss_items" | "get_reddit_posts" | "get_telegram_messages" => {
            if !c.targets.iter().any(|t| t == target) {
                return Err("target_not_configured");
            };
            match op {
                "get_rss_items" => web(target)?,
                "get_reddit_posts" => web(&format!("https://www.reddit.com/r/{target}/hot.json"))?,
                _ => web(&format!("https://t.me/s/{target}"))?,
            }
        }
        "search_twitter" => {
            data = Some(
                json!({"source_mode":"search","search_query":term()?,"search_sort":"Latest","max_items":100}),
            );
            web("https://api.apify.com/v2/acts/altimis~scweet/run-sync-get-dataset-items")?
        }
        "get_company_news" if valid(target) => web(&format!(
            "{}/api/v1/news/company",
            c.targets
                .first()
                .ok_or("target_required")?
                .trim_end_matches('/')
        ))?,
        _ => return Err("invalid_target"),
    };
    match op {
        "search_google_news" | "search_gdelt" => {
            let days = match param("days").unwrap_or("1") {
                d @ ("1" | "3" | "7" | "30") => d,
                _ => return Err("invalid_range"),
            };
            let (region, lang, edition, country, language) = match param("edition").unwrap_or("us")
            {
                "cn" => ("CN", "zh-CN", "CN:zh-Hans", "CH", "chinese"),
                "gb" => ("GB", "en-GB", "GB:en", "UK", "english"),
                "us" => ("US", "en-US", "US:en", "US", "english"),
                _ => return Err("invalid_edition"),
            };
            if op == "search_google_news" {
                url.query_pairs_mut()
                    .append_pair("q", &format!("{} when:{days}d", term()?))
                    .append_pair("hl", lang)
                    .append_pair("gl", region)
                    .append_pair("ceid", edition);
            } else {
                let mut search = term()?.to_string();
                if param("edition").is_some() {
                    search.push_str(&format!(" sourcecountry:{country} sourcelang:{language}"))
                }
                url.query_pairs_mut()
                    .append_pair("query", &search)
                    .append_pair("mode", "ArtList")
                    .append_pair("format", "json")
                    .append_pair("timespan", &format!("{days}d"));
            }
        }
        "get_hackernews" => {
            url.query_pairs_mut().append_pair("tags", "front_page");
        }
        "get_hackernews_comments" => {
            let id = target.parse::<u64>().map_err(|_| "invalid_target")?;
            url.query_pairs_mut()
                .append_pair("tags", &format!("comment,story_{id}"));
        }
        "get_company_news" => {
            let provider = param("provider").unwrap_or("nasdaq");
            if !valid(provider) {
                return Err("invalid_provider");
            }
            url.query_pairs_mut()
                .append_pair("symbol", target)
                .append_pair("provider", provider);
        }
        _ => (),
    }
    if !c.key.is_empty()
        && matches!(
            op,
            "get_github_events" | "get_github_releases" | "search_twitter" | "get_company_news"
        )
    {
        headers.insert("authorization".into(), format!("Bearer {}", c.key));
    }
    if data.is_some() {
        headers.insert("content-type".into(), "application/json".into());
    }
    Ok(HttpEgressRequest {
        method: if data.is_some() { "POST" } else { "GET" }.into(),
        headers,
        url: url.into(),
        body_base64: data.map(|v| STANDARD.encode(v.to_string())),
    })
}
pub async fn fetch(http: &HttpEgressClient, op: &str, c: &Config, q: &Value) -> Result<Vec<Value>> {
    let res = http
        .execute(request(op, c, q)?)
        .await
        .map_err(|_| "network")?;
    match res.status {
        200..=299 => (),
        401 | 403 => return Err("access_denied"),
        429 => return Err("rate_limited"),
        404 => return Err("not_found"),
        _ => return Err("upstream"),
    }
    let bytes = STANDARD
        .decode(res.body_base64)
        .map_err(|_| "invalid_response")?;
    let s = std::str::from_utf8(&bytes).map_err(|_| "encoding")?;
    let result = match op {
        "get_rss_items" | "search_google_news" => parse::feed(s),
        "get_telegram_messages" => parse::telegram(s),
        _ => rows(op, serde_json::from_str(s).map_err(|_| "invalid_response")?),
    }?;
    if !c.key.is_empty()
        && result.iter().any(|row| {
            row.as_object().is_some_and(|fields| {
                fields
                    .values()
                    .any(|value| value.as_str().is_some_and(|v| v.contains(&c.key)))
            })
        })
    {
        return Err("unsafe_response");
    }
    Ok(result)
}
fn rows(op: &str, v: Value) -> Result<Vec<Value>> {
    let list = match op {
        "get_hackernews" | "get_hackernews_comments" => &v["hits"],
        "search_gdelt" => &v["articles"],
        "get_reddit_posts" => &v["data"]["children"],
        "get_company_news" => &v["results"],
        _ => &v,
    };
    list.as_array()
        .ok_or("invalid_response")?
        .iter()
        .filter(|r| r["noResults"] != true)
        .map(|r| row(op, r))
        .collect()
}
fn row(op: &str, r: &Value) -> Result<Value> {
    let row = match op {
        "get_hackernews" | "get_hackernews_comments" => {
            let id = r["objectID"].as_str().ok_or("invalid_response")?;
            let discussion = format!("https://news.ycombinator.com/item?id={id}");
            json!({"title":if op=="get_hackernews"{&r["title"]}else{&r["comment_text"]},"url":r["url"].as_str().unwrap_or(&discussion),"story_id":if op=="get_hackernews"{json!(id)}else{r["story_id"].clone()},"published_at":r["created_at"],"source":r["author"],"comments":r["num_comments"],"score":r["points"]})
        }
        "search_gdelt" => {
            json!({"title":r["title"],"url":r["url"],"source":r["domain"],"published_at":r["seendate"]})
        }
        "get_github_events" => {
            let repo = r["repo"]["name"].as_str().ok_or("invalid_response")?;
            json!({"title":format!("{} · {repo}",r["type"].as_str().unwrap_or_default()),"url":format!("https://github.com/{repo}#event-{}",r["id"].as_str().unwrap_or_default()),"published_at":r["created_at"],"source":r["actor"]["login"]})
        }
        "get_github_releases" => {
            json!({"title":r["name"].as_str().filter(|s|!s.is_empty()).or(r["tag_name"].as_str()),"url":r["html_url"],"published_at":r["published_at"],"source":r["author"]["login"]})
        }
        "get_reddit_posts" => {
            let p = &r["data"];
            json!({"title":p["title"],"url":format!("https://www.reddit.com{}",p["permalink"].as_str().ok_or("invalid_response")?),"source":p["subreddit"],"score":p["score"],"comments":p["num_comments"],"published_at":p["created_utc"]})
        }
        "search_twitter" => {
            json!({"title":r["text"],"url":format!("https://x.com/i/status/{}",r["id"].as_str().ok_or("invalid_response")?),"published_at":r["created_at"],"source":r["handle"]})
        }
        "get_company_news" => {
            json!({"title":r["title"],"url":r["url"],"source":r["source"],"published_at":r["date"]})
        }
        _ => return Err("invalid_operation"),
    };
    Ok(row)
}
#[cfg(test)]
#[path = "_tests/channels.rs"]
mod tests;
