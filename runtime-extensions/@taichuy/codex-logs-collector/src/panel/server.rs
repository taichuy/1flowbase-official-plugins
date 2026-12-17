use super::*;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
struct Server {
    host: String,
    token: String,
    panel: tokio::sync::Mutex<Panel>,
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
pub async fn serve(home: PathBuf) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let server = Arc::new(Server {
        host: listener.local_addr()?.to_string(),
        token: agent_logs_collector::panel_nonce(),
        panel: tokio::sync::Mutex::new(Panel::new(home)?),
    });
    let url = format!("http://{}/#{}", server.host, server.token);
    println!("{url}");
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            res = listener.accept() => {
                let (stream, _) = res?;
                let server = server.clone();
                tasks.spawn(async move { let _ = server.handle(stream).await; });
            }
            _ = tasks.join_next(), if !tasks.is_empty() => {},
            _ = tokio::time::sleep(Duration::from_secs(900)), if tasks.is_empty() => break,
        }
    }
    Ok(())
}
