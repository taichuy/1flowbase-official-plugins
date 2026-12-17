use super::*;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
type SharedPanel = Arc<tokio::sync::Mutex<Panel>>;
struct Server {
    host: String,
    token: String,
    panel: SharedPanel,
}
impl Server {
    async fn receive(&self, stream: &mut TcpStream) -> Result<Option<Value>> {
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        let end = loop {
            let n = stream.read(&mut buf).await?;
            ensure!(n > 0, "EOF");
            let start = bytes.len().saturating_sub(3);
            bytes.extend_from_slice(&buf[..n]);
            if let Some(at) = bytes[start..].windows(4).position(|w| w == b"\r\n\r\n") {
                break start + at;
            }
            ensure!(bytes.len() < 16384, "Invalid headers");
        };
        let mut lines = std::str::from_utf8(&bytes[..end])?.lines();
        let method = lines.next().context("Missing request")?;
        let mut headers = BTreeMap::new();
        for line in lines {
            let (k, v) = line.split_once(':').context("Bad header")?;
            ensure!(
                headers.insert(k.to_ascii_lowercase(), v.trim()).is_none(),
                "Duplicate header"
            );
        }
        let header = |key: &str| headers.get(key).copied().unwrap_or_default();
        ensure!(header("host") == self.host, "Invalid host");
        if method == "GET / HTTP/1.1" {
            return Ok(None);
        }
        ensure!(
            method == "POST /api HTTP/1.1"
                && header("origin") == format!("http://{}", self.host)
                && header("x-panel") == self.token
                && header("content-type") == "application/json"
                && header("transfer-encoding").is_empty(),
            "Unauthorized"
        );
        let length: usize = header("content-length").parse()?;
        let mut body = bytes.split_off(end + 4);
        ensure!(body.len() <= length, "Invalid payload");
        stream
            .take((length - body.len()) as u64)
            .read_to_end(&mut body)
            .await?;
        ensure!(body.len() == length, "Incomplete payload");
        Ok(Some(serde_json::from_slice(&body)?))
    }
    async fn handle(&self, mut stream: TcpStream) -> Result<()> {
        let (status, kind, body) =
            match tokio::time::timeout(Duration::from_secs(8), self.receive(&mut stream)).await {
                Ok(Ok(None)) => ("200 OK", "text/html", view()),
                Ok(Ok(Some(v))) => {
                    let value = self
                        .panel
                        .lock()
                        .await
                        .request(v)
                        .await
                        .unwrap_or_else(|e| json!({"error":e.to_string()}));
                    ("200 OK", "application/json", value.to_string())
                }
                _ => (
                    "403 Forbidden",
                    "application/json",
                    json!({"error":"请重新打开管理页"}).to_string(),
                ),
            };
        let response=format!("HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\nConnection: close\r\n\r\n",body.len());
        stream.write_all(response.as_bytes()).await?;
        stream.write_all(body.as_bytes()).await?;
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}
impl Endpoint {
    fn read(path: &Path) -> Result<Self> {
        let endpoint: Self = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            endpoint.port != 0
                && endpoint.token.len() == 36
                && endpoint
                    .token
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b'-'),
            "Invalid endpoint"
        );
        Ok(endpoint)
    }
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/#{}", self.port, self.token)
    }
}

struct Owner {
    listener: TcpListener,
    server: Arc<Server>,
    _lease: CheckpointLock,
}
impl Owner {
    async fn bind(panel: SharedPanel, path: &Path, lease: CheckpointLock) -> Result<Self> {
        let previous = Endpoint::read(path).ok();
        let port = previous.as_ref().map_or(0, |e| e.port);
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => listener,
            Err(_) if port != 0 => TcpListener::bind("127.0.0.1:0").await?,
            Err(err) => return Err(err.into()),
        };
        let addr = listener.local_addr()?;
        let endpoint = match previous {
            Some(e) if e.port == addr.port() => e,
            _ => {
                let e = Endpoint {
                    port: addr.port(),
                    token: agent_logs_collector::panel_nonce(),
                };
                atomic_write(path, &serde_json::to_vec(&e)?)?;
                e
            }
        };
        Ok(Self {
            listener,
            _lease: lease,
            server: Arc::new(Server {
                host: addr.to_string(),
                token: endpoint.token,
                panel,
            }),
        })
    }
    async fn run(self) -> Result<()> {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                res = self.listener.accept() => {
                    let (stream, _) = res?;
                    let server = self.server.clone();
                    tasks.spawn(async move { let _ = server.handle(stream).await; });
                }
                _ = tasks.join_next(), if !tasks.is_empty() => {},
            }
        }
    }
}

// Only one MCP process per Codex home owns the listener. Standby processes
// keep serving their own stdio clients and can take over after an exit.
async fn claim(panel: &SharedPanel, path: &Path) -> Result<Owner> {
    let lease = CheckpointLock::acquire(path)?;
    Owner::bind(panel.clone(), path, lease).await
}
pub(super) async fn start_mcp(panel: SharedPanel) -> tokio::task::JoinHandle<()> {
    let path = panel
        .lock()
        .await
        .settings
        .with_file_name("panel-endpoint.json");
    let marker = path.with_extension("mcp");
    let mut primary = CheckpointLock::acquire(&marker);
    let mut owner = if primary.is_ok() {
        claim(&panel, &path).await.ok()
    } else {
        None
    };
    tokio::spawn(async move {
        loop {
            if let Some(instance) = owner.take() {
                let _ = instance.run().await;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            if primary.is_err() {
                primary = CheckpointLock::acquire(&marker);
            }
            if primary.is_ok() {
                owner = claim(&panel, &path).await.ok();
            }
        }
    })
}

pub async fn serve(home: PathBuf) -> Result<()> {
    let panel = Panel::new(home)?;
    let path = panel.settings.with_file_name("panel-endpoint.json");
    let marker = path.with_extension("mcp");
    // Standalone CLI compatibility. Yield the same endpoint to the plugin
    // if Codex starts after the standalone launcher.
    if let Ok(guard) = CheckpointLock::acquire(&marker) {
        if let Ok(lease) = CheckpointLock::acquire(&path) {
            let owner = Owner::bind(Arc::new(tokio::sync::Mutex::new(panel)), &path, lease).await?;
            println!("{}", Endpoint::read(&path)?.url());
            drop(guard);
            let running = owner.run();
            tokio::pin!(running);
            loop {
                tokio::select! {
                    result = &mut running => return result,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if CheckpointLock::acquire(&marker).is_err() {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
    for _ in 0..60 {
        if CheckpointLock::acquire(&path).is_err() {
            if let Ok(e) = Endpoint::read(&path) {
                if TcpStream::connect(("127.0.0.1", e.port)).await.is_ok() {
                    println!("{}", e.url());
                    return Ok(());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("Local panel is not ready")
}
