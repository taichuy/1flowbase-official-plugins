//! The public tool only opens the view. Private state stays in component-only metadata.
use super::*;
use std::io::Write;
use tokio::io::AsyncBufReadExt;

const URI: &str = "ui://agent-logs/manager-v82.html";
const MIME: &str = "text/html;profile=mcp-app";
const OPEN: &str = "open_agent_logs";
const REQUEST: &str = "manage_agent_logs";

fn descriptor() -> Value {
    json!({"uri":URI,"name":"Agent Logs","mimeType":MIME})
}
fn tools() -> Value {
    json!({"tools":[
        {"name":OPEN,"title":"打开会话同步","description":"Open the local 1FlowBase Agent Logs control panel. Does not upload data.",
          "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
          "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false},
          "_meta":{"ui":{"resourceUri":URI},"openai/outputTemplate":URI}},
        {"name":REQUEST,"description":"Only for the mounted Agent Logs view.",
          "inputSchema":{"type":"object","properties":{"action":{"type":"string"},"access":{"type":"string"}},"required":["action","access"],"additionalProperties":true},
          "_meta":{"ui":{"visibility":["app"]},"openai/visibility":"private","openai/widgetAccessible":true}}
    ]})
}
async fn handle(
    panel: &tokio::sync::Mutex<Panel>,
    access: &str,
    msg: &Value,
) -> Result<Value, i32> {
    let params = &msg["params"];
    Ok(match msg["method"].as_str().unwrap_or_default() {
        "initialize" => json!({"protocolVersion":match params["protocolVersion"].as_str(){
            Some(v @ ("2024-11-05"|"2025-03-26"|"2025-06-18"|"2025-11-25"))=>v,
            _=>"2025-11-25"
        },"capabilities":{"tools":{},"resources":{}},"serverInfo":{"name":"1flowbase-agent-logs","version":env!("CARGO_PKG_VERSION")}}),
        "ping" => json!({}),
        "tools/list" => tools(),
        "resources/list" => json!({"resources":[descriptor()]}),
        "resources/templates/list" => json!({"resourceTemplates":[]}),
        "resources/read" if params["uri"] == URI => {
            json!({"contents":[{"uri":URI,"mimeType":MIME,"text":view(),
            "_meta":{"ui":{"prefersBorder":false,"csp":{"connectDomains":[],"resourceDomains":[]}},
            "openai/ui":{"availableDisplayModes":["inline","fullscreen"]}}}]})
        }
        "tools/call" if params["name"] == OPEN => {
            json!({"content":[{"type":"text","text":"Agent Logs · 本机会话同步"}],"_meta":{"access":access}})
        }
        "tools/call" if params["name"] == REQUEST => {
            let args = &params["arguments"];
            if args["access"] != access {
                json!({"isError":true,"content":[{"type":"text","text":"请从本机插件重新打开管理界面"}]})
            } else {
                let data = panel
                    .lock()
                    .await
                    .request(args.clone())
                    .await
                    .unwrap_or_else(|e| json!({"error":e.to_string()}));
                json!({"content":[],"_meta":{"data":data}})
            }
        }
        "tools/call" | "resources/read" => return Err(-32602),
        _ => return Err(-32601),
    })
}
pub async fn run(home: PathBuf) -> Result<()> {
    let panel = std::sync::Arc::new(tokio::sync::Mutex::new(Panel::new(home.clone())?));
    // Keep stdout exclusively for JSON-RPC. EOF drops the listener and its tasks.
    let _listener = server::start_mcp(panel.clone()).await;
    // Run separately from the single-threaded MCP reactor: checkpoint waits
    // are blocking and must not prevent initialize, ping or HTTP responses.
    std::thread::Builder::new()
        .name("agent-logs-recovery".into())
        .spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                if rt.block_on(super::recover(home)).is_err() {
                    eprintln!("Agent Logs startup scan failed");
                }
            }
        })?;
    let token = agent_logs_collector::panel_nonce();
    let mut input = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = input.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if msg.get("id").is_none() && msg.get("method").is_some() {
            continue;
        }
        let mut response = json!({"jsonrpc":"2.0","id":msg["id"]});
        match handle(&panel, &token, &msg).await {
            Ok(result) => response["result"] = result,
            Err(code) => response["error"] = json!({"code":code,"message":"Invalid MCP request"}),
        }
        let mut out = std::io::stdout().lock();
        writeln!(out, "{response}")?;
        out.flush()?;
    }
    Ok(())
}
