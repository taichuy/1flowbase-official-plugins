mod channels;
mod parse;
use runtime_extension_sdk::{HttpEgressClient, MultiplexEmitter, PluginCredentialClient};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use url::Url;
type Result<T> = std::result::Result<T, &'static str>;
const CHANNELS: [&str; 9] = [
    "google",
    "gdelt",
    "hackernews",
    "github",
    "rss",
    "reddit",
    "telegram",
    "twitter",
    "openbb",
];
fn web(s: &str) -> Result<Url> {
    let u = Url::parse(s).map_err(|_| "invalid_url")?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || !matches!(u.host(),Some(url::Host::Domain(d)) if d.contains('.')&&!d.ends_with(".local")&&!d.ends_with(".localhost"))
    {
        return Err("invalid_url");
    };
    Ok(u)
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    enabled: bool,
    targets: Vec<String>,
    key: String,
}
impl Config {
    fn summary(&self, id: &str) -> Value {
        json!({"channel":id,"enabled":self.enabled,"targets":self.targets,"has_key":!self.key.is_empty()})
    }
    fn validate(&self, id: &str) -> Result<()> {
        if !CHANNELS.contains(&id) {
            return Err("unknown_channel");
        }
        if !self.key.is_empty()
            && (!matches!(id, "github" | "twitter" | "openbb")
                || self.key.bytes().any(|b| !b.is_ascii_graphic()))
        {
            return Err("invalid_key");
        }
        if self.enabled && id == "twitter" && self.key.is_empty() {
            return Err("key_required");
        }
        if self.enabled
            && matches!(id, "rss" | "telegram" | "reddit" | "openbb")
            && self.targets.is_empty()
        {
            return Err("target_required");
        }
        for t in &self.targets {
            match id {
                "rss" => {
                    web(t)?;
                }
                "openbb" => {
                    let u = web(t)?;
                    if u.query().is_some() || self.targets.len() != 1 {
                        return Err("invalid_url");
                    }
                }
                "github" if t.split('/').count() <= 2 && t.split('/').all(valid) => (),
                "telegram" | "reddit" if valid(t) => (),
                _ => return Err("invalid_target"),
            }
        }
        Ok(())
    }
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
async fn read(store: &PluginCredentialClient, id: &str) -> Result<Config> {
    if !CHANNELS.contains(&id) {
        return Err("unknown_channel");
    }
    match store
        .get(format!("horizon-{id}"))
        .await
        .map_err(|_| "storage")?
    {
        Some(v) => serde_json::from_value(v).map_err(|_| "storage"),
        None => Ok(Config {
            enabled: matches!(id, "google" | "gdelt" | "github" | "hackernews"),
            ..Default::default()
        }),
    }
}
#[derive(Default)]
struct Report {
    items: Vec<Value>,
    outcomes: Vec<Value>,
    seen: HashSet<String>,
    failed: usize,
}
impl Report {
    fn add(&mut self, id: &str, result: Result<Vec<Value>>) {
        match result {
            Ok(items) => {
                let before = self.items.len();
                for mut row in items {
                    let Some(link) = row["url"].as_str() else {
                        continue;
                    };
                    if !matches!(Url::parse(link),Ok(u) if matches!(u.scheme(),"https"|"http"))
                        || !self.seen.insert(link.into())
                    {
                        continue;
                    }
                    row["channel"] = json!(id);
                    self.items.push(row)
                }
                self.outcomes
                    .push(json!({"channel":id,"count":self.items.len()-before}));
            }
            Err(e) => {
                self.failed += 1;
                self.outcomes.push(json!({"channel":id,"error":e}));
            }
        }
    }
    fn finish(self) -> Value {
        let status = if self.failed == self.outcomes.len() {
            "failure"
        } else if self.failed > 0 {
            "partial_failure"
        } else if self.items.is_empty() {
            "empty"
        } else {
            "success"
        };
        json!({"success":true,"status":status,"items":self.items,"outcomes":self.outcomes})
    }
}
#[derive(Default, Clone)]
pub struct Runtime;
impl Runtime {
    pub async fn dispatch(&self, request: Value, emitter: MultiplexEmitter) -> Value {
        let data = &request["input"];
        let result = run(
            PluginCredentialClient::new(emitter.clone()),
            HttpEgressClient::new(emitter),
            data["handler"].as_str().unwrap_or_default(),
            &data["input_payload"],
        )
        .await
        .unwrap_or_else(|e| json!({"success":false,"error":{"code":e}}));
        json!({"ok":true,"result":result})
    }
}
async fn run(
    store: PluginCredentialClient,
    http: HttpEgressClient,
    op: &str,
    input: &Value,
) -> Result<Value> {
    let body = &input["body"];
    let q = if op == "search_twitter" {
        body
    } else {
        &input["query"]
    };
    match op {
        "settings" | "list_channels" => {
            let mut items = vec![];
            for id in CHANNELS {
                let c = read(&store, id).await?;
                if op == "settings" {
                    items.push(c.summary(id))
                } else if c.enabled {
                    items.push(json!({"channel":id,"tools":channels::TOOLS.iter().filter(|(_,ch)|*ch==id).map(|x|x.0).collect::<Vec<_>>() }))
                }
            }
            return Ok(json!({"success":true,"items":items}));
        }
        "save" => {
            let id = body["channel"].as_str().ok_or("invalid_channel")?;
            let old = read(&store, id).await?;
            let mut draft = body.clone();
            draft
                .as_object_mut()
                .ok_or("invalid_config")?
                .remove("channel");
            let mut cfg: Config = serde_json::from_value(draft).map_err(|_| "invalid_config")?;
            if body.get("key").is_none() && (id != "openbb" || cfg.targets == old.targets) {
                cfg.key = old.key;
            }
            cfg.validate(id)?;
            store
                .put(format!("horizon-{id}"), json!(cfg))
                .await
                .map_err(|_| "storage")?;
            return Ok(json!({"success":true,"item":cfg.summary(id)}));
        }
        _ => (),
    }
    let mut report = Report::default();
    if op == "search_news" {
        let a = read(&store, "google").await?;
        let b = read(&store, "gdelt").await?;
        let (google, gdelt) = tokio::join!(
            channels::fetch(&http, "search_google_news", &a, q),
            channels::fetch(&http, "search_gdelt", &b, q)
        );
        if a.enabled {
            report.add("google", google)
        }
        if b.enabled {
            report.add("gdelt", gdelt)
        }
        if !a.enabled && !b.enabled {
            return Err("disabled");
        }
    } else {
        let (name, id) = channels::TOOLS
            .iter()
            .copied()
            .find(|x| x.0 == op)
            .ok_or("invalid_operation")?;
        let c = read(&store, id).await?;
        if !c.enabled {
            return Err("disabled");
        }
        if matches!(id, "rss" | "telegram" | "reddit") && q.get("target").is_none() {
            for target in &c.targets {
                let mut params = q.clone();
                params["target"] = json!(target);
                report.add(id, channels::fetch(&http, name, &c, &params).await)
            }
        } else {
            report.add(id, channels::fetch(&http, name, &c, q).await)
        }
    }
    Ok(report.finish())
}
#[cfg(test)]
#[path = "_tests/contract.rs"]
mod tests;
