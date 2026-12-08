use rand::RngCore;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

pub const APP_VERSION: &str = "2.39.0";
static DETECTED_APP_VERSION: OnceLock<String> = OnceLock::new();

pub fn set_detected_app_version(ver: String) {
    let trimmed = ver.trim();
    if !trimmed.is_empty() {
        let _ = DETECTED_APP_VERSION.set(trimmed.to_string());
    }
}

pub fn effective_app_version() -> &'static str {
    DETECTED_APP_VERSION
        .get()
        .map(|s| s.as_str())
        .unwrap_or(APP_VERSION)
}

pub struct HostBridgeHandle {
    pub url: String,
    pub token: String,
    #[allow(dead_code)]
    pub port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl HostBridgeHandle {
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for HostBridgeHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn generate_hex_token(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn encode_string_field(field_num: u32, s: &str, out: &mut Vec<u8>) {
    if s.is_empty() {
        return;
    }
    encode_varint(((field_num as u64) << 3) | 2, out);
    encode_varint(s.len() as u64, out);
    out.extend_from_slice(s.as_bytes());
}

/// Wire-encoded `exa.host_bridge_pb.GetUpdateStatusResponse`
/// field 1: status (UpdateStatus) -> field 1: current_version, field 2: latest_version, field 3: update_available=false
fn encode_get_update_status_proto(version: &str) -> Vec<u8> {
    let mut status = Vec::new();
    encode_string_field(1, version, &mut status);
    encode_string_field(2, version, &mut status);
    // field 3 (update_available = false) omitted in proto3

    let mut resp = Vec::new();
    encode_varint((1 << 3) | 2, &mut resp);
    encode_varint(status.len() as u64, &mut resp);
    resp.extend_from_slice(&status);
    resp
}

pub async fn start_host_bridge() -> Result<HostBridgeHandle, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("HostBridge bind failed: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("HostBridge local_addr failed: {e}"))?;
    let port = addr.port();
    let expected_host = Arc::new(format!("127.0.0.1:{port}"));
    let token = generate_hex_token(32);
    let expected_token = Arc::new(token.clone());

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, peer)) => {
                            let host = Arc::clone(&expected_host);
                            let tok = Arc::clone(&expected_token);
                            tokio::spawn(async move {
                                let _ = handle_connection(stream, peer, &host, &tok).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });

    Ok(HostBridgeHandle {
        url: format!("http://127.0.0.1:{port}"),
        token,
        port,
        shutdown_tx: Some(shutdown_tx),
    })
}

async fn send_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    expected_host: &str,
    expected_token: &str,
) -> std::io::Result<()> {
    if !peer.ip().is_loopback() {
        return send_response(
            &mut stream,
            403,
            "Forbidden",
            "application/json",
            br#"{"error":"forbidden"}"#,
        )
        .await;
    }

    let mut buf = vec![0u8; 16384];
    let n = stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req_str.split("\r\n");
    let first_line = match lines.next() {
        Some(l) => l,
        None => return Ok(()),
    };
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut host_hdr = "";
    let mut auth_hdr = "";
    let mut content_type = "application/json";
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k_low = k.trim().to_ascii_lowercase();
            let v_trim = v.trim();
            match k_low.as_str() {
                "host" => host_hdr = v_trim,
                "authorization" => auth_hdr = v_trim,
                "content-type" => content_type = v_trim,
                _ => {}
            }
        }
    }

    if host_hdr != expected_host {
        return send_response(
            &mut stream,
            403,
            "Forbidden",
            "application/json",
            br#"{"error":"forbidden"}"#,
        )
        .await;
    }

    let bearer = auth_hdr
        .strip_prefix("Bearer ")
        .or_else(|| auth_hdr.strip_prefix("bearer "))
        .map(str::trim);
    match bearer {
        Some(tok) if constant_time_eq(tok.as_bytes(), expected_token.as_bytes()) => {}
        _ => {
            return send_response(
                &mut stream,
                401,
                "Unauthorized",
                "application/json",
                br#"{"error":"unauthorized"}"#,
            )
            .await;
        }
    }

    if method != "POST" {
        return send_response(
            &mut stream,
            405,
            "Method Not Allowed",
            "application/json",
            br#"{"error":"method_not_allowed"}"#,
        )
        .await;
    }

    let is_proto = content_type.to_ascii_lowercase().contains("application/proto");
    match path {
        "/exa.host_bridge_pb.HostBridgeService/GetUpdateStatus" => {
            let ver = effective_app_version();
            if is_proto {
                let bytes = encode_get_update_status_proto(ver);
                send_response(&mut stream, 200, "OK", "application/proto", &bytes).await
            } else {
                let json = format!(
                    r#"{{"status":{{"currentVersion":"{ver}","latestVersion":"{ver}","updateAvailable":false}}}}"#
                );
                send_response(&mut stream, 200, "OK", "application/json", json.as_bytes()).await
            }
        }
        "/exa.host_bridge_pb.HostBridgeService/ApplyUpdate" => {
            if is_proto {
                send_response(&mut stream, 200, "OK", "application/proto", &[]).await
            } else {
                send_response(
                    &mut stream,
                    200,
                    "OK",
                    "application/json",
                    br#"{"accepted":false}"#,
                )
                .await
            }
        }
        _ => {
            send_response(
                &mut stream,
                404,
                "Not Found",
                "application/json",
                br#"{"code":"unimplemented","message":"unknown method"}"#,
            )
            .await
        }
    }
}
