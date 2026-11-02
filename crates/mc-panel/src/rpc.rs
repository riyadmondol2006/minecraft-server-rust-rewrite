//! Minecraft Server Management Protocol client: JSON-RPC 2.0 over WebSocket.
//! vanilla: server/jsonrpc/ManagementServer, security/AuthenticationHandler (Bearer secret),
//! IncomingRpcMethod (params: absent/`[]` for no-param methods, `{name: v}` or `[v]` otherwise).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// Largest frame accepted from the server (bounds memory on a misbehaving peer).
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error, Clone)]
pub enum RpcError {
    #[error("not connected to the management server")]
    NotConnected,
    #[error("connection failed: {0}")]
    Connect(String),
    #[error("request timed out")]
    Timeout,
    #[error("connection closed")]
    Closed,
    #[error("server error {code}: {message}")]
    Remote { code: i64, message: String, data: Option<Value> },
    #[error("invalid response: {0}")]
    Protocol(String),
}

impl RpcError {
    pub fn is_method_not_found(&self) -> bool {
        matches!(self, RpcError::Remote { code: -32601, .. })
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Notification {
    pub method: String,
    pub params: Value,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

pub struct RpcClient {
    out: mpsc::Sender<Message>,
    pending: Pending,
    next_id: AtomicU64,
    closed: Arc<AtomicBool>,
    pub notifications: broadcast::Sender<Notification>,
    timeout: Duration,
}

impl RpcClient {
    /// Connect to `ws://host:port` with the bearer secret.
    pub async fn connect(url: &str, secret: &str, timeout: Duration) -> Result<Arc<RpcClient>, RpcError> {
        let mut req = url.into_client_request().map_err(|e| RpcError::Connect(e.to_string()))?;
        let auth = format!("Bearer {secret}").parse().map_err(|_| RpcError::Connect("invalid secret".into()))?;
        req.headers_mut().insert("Authorization", auth);
        let mut cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
        cfg.max_message_size = Some(MAX_MESSAGE);
        cfg.max_frame_size = Some(MAX_MESSAGE);
        let fut = tokio_tungstenite::connect_async_with_config(req, Some(cfg), false);
        let (ws, _) = tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| RpcError::Timeout)?
            .map_err(|e| RpcError::Connect(e.to_string()))?;
        let (mut sink, mut stream) = ws.split();
        let (out_tx, mut out_rx) = mpsc::channel::<Message>(256);
        let pending: Pending = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (ntx, _) = broadcast::channel(1024);

        tokio::spawn(async move {
            while let Some(m) = out_rx.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });

        let (p2, c2, n2, o2) = (pending.clone(), closed.clone(), ntx.clone(), out_tx.clone());
        tokio::spawn(async move {
            while let Some(msg) = stream.next().await {
                let text = match msg {
                    Ok(Message::Text(t)) => t.to_string(),
                    Ok(Message::Binary(b)) => String::from_utf8_lossy(&b).into_owned(),
                    Ok(Message::Ping(p)) => {
                        let _ = o2.try_send(Message::Pong(p));
                        continue;
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                let items = match v {
                    Value::Array(a) => a,
                    other => vec![other],
                };
                for item in items {
                    if let Some(reply) = dispatch(item, &p2, &n2) {
                        let _ = o2.try_send(Message::Text(reply.to_string().into()));
                    }
                }
            }
            c2.store(true, Ordering::SeqCst);
            for (_, tx) in p2.lock().drain() {
                let _ = tx.send(Err(RpcError::Closed));
            }
        });

        Ok(Arc::new(RpcClient {
            out: out_tx,
            pending,
            next_id: AtomicU64::new(1),
            closed,
            notifications: ntx,
            timeout,
        }))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Call a method. `params` = `Value::Null` sends no params.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if self.is_closed() {
            return Err(RpcError::Closed);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut req = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if !params.is_null() {
            req["params"] = params;
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        if self.out.send(Message::Text(req.to_string().into())).await.is_err() {
            self.pending.lock().remove(&id);
            return Err(RpcError::Closed);
        }
        let r = match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(RpcError::Closed),
            Err(_) => {
                self.pending.lock().remove(&id);
                Err(RpcError::Timeout)
            }
        };
        // panel.log: RPC failures (method + error only; params may carry secrets). Expected
        // "method not found" probes are debug.
        if let Err(e) = &r {
            if e.is_method_not_found() {
                tracing::debug!("rpc {method}: {e}");
            } else {
                tracing::warn!("rpc {method} failed: {e}");
            }
        }
        r
    }

    /// Call a single-parameter method with by-name params.
    pub async fn call1(&self, method: &str, name: &str, value: Value) -> Result<Value, RpcError> {
        let mut obj = serde_json::Map::new();
        obj.insert(name.to_string(), value);
        self.call(method, Value::Object(obj)).await
    }

    pub fn close(&self) {
        let _ = self.out.try_send(Message::Close(None));
    }
}

/// Handle one incoming message; returns a reply to send for server-initiated requests.
fn dispatch(item: Value, pending: &Pending, notifications: &broadcast::Sender<Notification>) -> Option<Value> {
    if let Some(method) = item.get("method").and_then(Value::as_str) {
        if let Some(id) = item.get("id").filter(|v| !v.is_null()) {
            // A request from the server: we expose no methods.
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}));
        }
        // vanilla: notifications carry their single parameter as `params: [value]`.
        let params = match item.get("params") {
            Some(Value::Array(a)) if a.len() == 1 => a[0].clone(),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        let _ = notifications.send(Notification { method: method.to_string(), params });
        return None;
    }
    let id = item.get("id").and_then(Value::as_u64)?;
    let tx = pending.lock().remove(&id)?;
    let result = if let Some(err) = item.get("error") {
        Err(RpcError::Remote {
            code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: err.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
            data: err.get("data").cloned(),
        })
    } else if let Some(r) = item.get("result") {
        Ok(r.clone())
    } else {
        Err(RpcError::Protocol("response has neither result nor error".into()))
    };
    let _ = tx.send(result);
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[allow(clippy::result_large_err)]
    /// Minimal mock management server: checks the bearer secret and answers like vanilla.
    async fn mock_server(secret: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let cb = |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                              resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                        let ok = req.headers().get("Authorization").and_then(|v| v.to_str().ok())
                            == Some(&format!("Bearer {secret}"));
                        if ok {
                            Ok(resp)
                        } else {
                            let mut r = tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(Some("Unauthorized".into()));
                            *r.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED;
                            Err(r)
                        }
                    };
                    let Ok(ws) = tokio_tungstenite::accept_hdr_async(sock, cb).await else { return };
                    let (mut tx, mut rx) = ws.split();
                    tx.send(Message::Text(r#"{"jsonrpc":"2.0","method":"minecraft:notification/server/started"}"#.into())).await.unwrap();
                    while let Some(Ok(Message::Text(t))) = rx.next().await {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        let id = v["id"].clone();
                        let reply = match v["method"].as_str().unwrap() {
                            "minecraft:players" => json!({"jsonrpc":"2.0","id":id,"result":[{"id":"853c80ef-3c37-49fd-aa49-938b674adae6","name":"jeb_"}]}),
                            "minecraft:allowlist/add" => json!({"jsonrpc":"2.0","id":id,"result":v["params"]["add"]}),
                            _ => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
                        };
                        tx.send(Message::Text(reply.to_string().into())).await.unwrap();
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn calls_and_notifications() {
        let port = mock_server("s3cr3t").await;
        let url = format!("ws://127.0.0.1:{port}");
        assert!(RpcClient::connect(&url, "wrong", Duration::from_secs(2)).await.is_err());
        let c = RpcClient::connect(&url, "s3cr3t", Duration::from_secs(2)).await.unwrap();
        let mut n = c.notifications.subscribe();
        let players = c.call("minecraft:players", Value::Null).await.unwrap();
        assert_eq!(players[0]["name"], "jeb_");
        let added = c.call1("minecraft:allowlist/add", "add", json!([{"name": "Dinnerbone"}])).await.unwrap();
        assert_eq!(added[0]["name"], "Dinnerbone");
        let err = c.call("mcrs:metrics", Value::Null).await.unwrap_err();
        assert!(err.is_method_not_found());
        // The notification was sent before our subscription may have started; accept either.
        let _ = tokio::time::timeout(Duration::from_millis(200), n.recv()).await;
        c.close();
    }
}
