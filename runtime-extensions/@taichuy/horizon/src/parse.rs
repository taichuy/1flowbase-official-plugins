use super::*;
// Read only feed fields; never load DTDs, external entities or active markup.
fn decode(s: &str) -> String {
    let s = s.trim();
    if let Some(s) = s
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        return s.to_string();
    }
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    Some(s.split_once(a)?.1.split_once(b)?.0)
}
fn field(s: &str, key: &str) -> String {
    let start = format!("<{key}");
    let end = format!("</{key}>");
    s.match_indices(&start)
        .find_map(|(i, _)| {
            let tail = &s[i + start.len()..];
            if !tail.starts_with(['>', ' ', '\n', '\t']) {
                return None;
            }
            between(tail, ">", &end).map(decode)
        })
        .unwrap_or_default()
}
pub fn feed(s: &str) -> Result<Vec<Value>> {
    let tag = if s.contains("<feed") {
        "entry"
    } else if s.contains("<rss") || s.contains("<rdf:RDF") {
        "item"
    } else {
        return Err("invalid_feed");
    };
    let mut rows = vec![];
    for chunk in s.split(&format!("<{tag}")).skip(1) {
        if !chunk.starts_with(['>', ' ', '\n', '\t']) {
            continue;
        }
        let entry = chunk
            .split_once(&format!("</{tag}>"))
            .ok_or("invalid_feed")?
            .0;
        let mut link = field(entry, "link");
        if link.is_empty() {
            for part in entry.split("<link").skip(1) {
                let attrs = part.split('>').next().unwrap_or_default();
                if attrs.contains("rel=\"self\"") {
                    continue;
                }
                if let Some(x) =
                    between(attrs, "href=\"", "\"").or_else(|| between(attrs, "href='", "'"))
                {
                    link = decode(x);
                    break;
                }
            }
        }
        let date = if tag == "item" {
            field(entry, "pubDate")
        } else {
            field(entry, "updated")
        };
        rows.push(json!({"title":field(entry,"title"),"url":link,"published_at":date,"source":field(entry,"source")}));
    }
    Ok(rows)
}
pub fn telegram(s: &str) -> Result<Vec<Value>> {
    if !s.contains("tgme_channel_info") {
        return Err("channel_unavailable");
    }
    Ok(s.split("data-post=\"").skip(1).filter_map(|x|{let path=x.split('"').next()?;let msg=between(x,"tgme_widget_message_text", "</div>")?.split_once('>')?.1;let title=msg.replace("<br>"," ").split('<').enumerate().map(|(i,p)|if i==0{p}else{p.split_once('>').map(|x|x.1).unwrap_or_default()}).collect::<String>();Some(json!({"title":decode(&title),"url":format!("https://t.me/{path}"),"published_at":between(x,"datetime=\"","\"")}))}).collect())
}
