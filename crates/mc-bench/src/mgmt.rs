//! Minimal Minecraft Server Management Protocol client (JSON-RPC 2.0 over WebSocket, Bearer
//! secret, TLS off). Requests are issued one at a time; notifications are collected.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub struct Mgmt {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    pub notifications: Vec<Value>,
}

impl Mgmt {
    pub async fn connect(port: u16, secret: &str) -> Result<Mgmt> {
        let mut req = format!("ws://127.0.0.1:{port}").into_client_request()?;
        req.headers_mut().insert("Authorization", format!("Bearer {secret}").parse()?);
        let (ws, _) = tokio::time::timeout(Duration::from_secs(5), tokio_tungstenite::connect_async(req))
            .await
            .context("management connect timeout")??;
        Ok(Mgmt { ws, next_id: 1, notifications: Vec::new() })
    }

    pub async fn call(&mut self, method: &str, params: Option<Value>, timeout: Duration) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let mut req = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if let Some(p) = params {
            req["params"] = p;
        }
        self.ws.send(Message::Text(req.to_string().into())).await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .map_err(|_| anyhow!("{method}: no reply within {timeout:?}"))?
                .ok_or_else(|| anyhow!("{method}: management connection closed"))??;
            let text = match msg {
                Message::Text(t) => t.to_string(),
                Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                Message::Close(_) => bail!("{method}: management connection closed"),
                _ => continue,
            };
            let v: Value = serde_json::from_str(&text).with_context(|| format!("bad JSON-RPC message: {text}"))?;
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(e) = v.get("error") {
                    bail!("{method}: JSON-RPC error {e}");
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
            if v.get("method").is_some() && self.notifications.len() < 100_000 {
                self.notifications.push(v);
            }
        }
    }

    /// `minecraft:server/status` → `started` flag.
    pub async fn started(&mut self) -> Result<bool> {
        let v = self.call("minecraft:server/status", None, Duration::from_secs(5)).await?;
        Ok(v.get("started").and_then(Value::as_bool).unwrap_or(false))
    }
}
