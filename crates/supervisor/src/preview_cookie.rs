//! A preview data stream that adds a device-held cookie to every request it
//! forwards to the local service, for panel services that require a secret
//! (openvscode-server's connection token). The preview bridge is otherwise a
//! raw byte pipe; for these mappings it speaks HTTP/1.1 itself so the secret
//! never travels in a URL. A response to a request without the right cookie
//! also sets it in the browser, because the page's own scripts read it (the
//! editor sends the token in its WebSocket handshake message).
use std::sync::Arc;

use anyhow::Result;
use hyper::body::Incoming;
use hyper::header::{HeaderValue, COOKIE, SET_COOKIE};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::io::DuplexStream;
use tokio::net::TcpStream;

/// Aborts the serving task when the preview stream that owns it ends.
pub(crate) struct Bridge(tokio::task::JoinHandle<()>);
impl Drop for Bridge {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The stream to pump preview bytes into, and the task behind it. `first` is
/// the upstream connection already opened (so a stopped service is refused
/// before the data channel opens); later requests dial `port` again.
pub(crate) fn bridge(
    first: TcpStream,
    port: u16,
    cookie: (String, String),
) -> (DuplexStream, Bridge) {
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    let upstream = Arc::new(tokio::sync::Mutex::new(Upstream {
        first: Some(first),
        idle: None,
        port,
    }));
    let cookie = Arc::new(cookie);
    let task = tokio::spawn(async move {
        let service = hyper::service::service_fn(move |request| {
            let upstream = upstream.clone();
            let cookie = cookie.clone();
            async move { forward(request, &upstream, &cookie).await }
        });
        if let Err(error) = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(theirs), service)
            .with_upgrades()
            .await
        {
            tracing::debug!(%error, "preview cookie bridge ended");
        }
    });
    (ours, Bridge(task))
}

struct Upstream {
    first: Option<TcpStream>,
    idle: Option<hyper::client::conn::http1::SendRequest<Incoming>>,
    port: u16,
}
impl Upstream {
    async fn connection(&mut self) -> Result<TcpStream> {
        if let Some(first) = self.first.take() {
            return Ok(first);
        }
        let socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, self.port)).await?;
        socket.set_nodelay(true)?;
        Ok(socket)
    }
    async fn sender(
        &mut self,
        upgrade: bool,
    ) -> Result<hyper::client::conn::http1::SendRequest<Incoming>> {
        if !upgrade {
            if let Some(mut sender) = self.idle.take() {
                if sender.ready().await.is_ok() {
                    return Ok(sender);
                }
            }
        }
        let (sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(self.connection().await?)).await?;
        tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        });
        Ok(sender)
    }
}

/// `Cookie` with `name` set to `value`, keeping the browser's other cookies.
pub(crate) fn with_cookie(existing: &[&str], name: &str, value: &str) -> (String, bool) {
    let mut had = false;
    let mut pairs: Vec<&str> = existing
        .iter()
        .flat_map(|header| header.split(';'))
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = pair.split_once('=').map_or(*pair, |(key, _)| key).trim();
            if key == name {
                had |= pair.split_once('=').is_some_and(|(_, v)| v.trim() == value);
                false
            } else {
                true
            }
        })
        .collect();
    let ours = format!("{name}={value}");
    pairs.push(&ours);
    (pairs.join("; "), had)
}

async fn forward(
    mut request: Request<Incoming>,
    upstream: &tokio::sync::Mutex<Upstream>,
    (name, value): &(String, String),
) -> Result<Response<Incoming>> {
    let existing: Vec<&str> = request
        .headers()
        .get_all(COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .collect();
    let (cookie, had) = with_cookie(&existing, name, value);
    request.headers_mut().remove(COOKIE);
    request
        .headers_mut()
        .insert(COOKIE, HeaderValue::from_str(&cookie)?);
    let upgrade = request.headers().contains_key(hyper::header::UPGRADE);
    let downstream = upgrade.then(|| hyper::upgrade::on(&mut request));
    let mut upstream = upstream.lock().await;
    let mut sender = upstream.sender(upgrade).await?;
    let mut response = sender.send_request(request).await?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        if let Some(downstream) = downstream {
            let to_service = hyper::upgrade::on(&mut response);
            tokio::spawn(async move {
                if let (Ok(a), Ok(b)) = (downstream.await, to_service.await) {
                    let _ =
                        tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b))
                            .await;
                }
            });
        }
    } else if !upgrade {
        upstream.idle = Some(sender);
    }
    drop(upstream);
    if !had {
        response.headers_mut().append(
            SET_COOKIE,
            HeaderValue::from_str(&format!(
                "{name}={value}; Path=/; SameSite=Lax; Max-Age=604800"
            ))?,
        );
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn the_cookie_replaces_a_stale_one_and_keeps_the_others() {
        assert_eq!(with_cookie(&[], "t", "1"), ("t=1".into(), false));
        assert_eq!(
            with_cookie(&["a=b; t=old", "c=d"], "t", "1"),
            ("a=b; c=d; t=1".into(), false)
        );
        assert_eq!(
            with_cookie(&["t=1; a=b"], "t", "1"),
            ("a=b; t=1".into(), true)
        );
    }

    /// An upstream that answers each request with the Cookie it received, and
    /// echoes bytes after a WebSocket-style upgrade.
    async fn upstream() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buffer.extend_from_slice(&chunk[..n]);
                        while let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buffer[..end]).to_string();
                            buffer.drain(..end + 4);
                            let cookie = head
                                .lines()
                                .find_map(|l| l.strip_prefix("cookie: "))
                                .unwrap_or("")
                                .to_string();
                            if head.to_ascii_lowercase().contains("upgrade: websocket") {
                                socket.write_all(b"HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\nupgrade: websocket\r\n\r\n").await.unwrap();
                                socket.write_all(buffer.as_slice()).await.unwrap();
                                loop {
                                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                                    if n == 0 {
                                        return;
                                    }
                                    socket.write_all(&chunk[..n]).await.unwrap();
                                }
                            }
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{cookie}",
                                cookie.len()
                            );
                            socket.write_all(reply.as_bytes()).await.unwrap();
                        }
                    }
                });
            }
        });
        port
    }

    async fn read_response(stream: &mut DuplexStream) -> String {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).await.unwrap();
            buffer.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buffer).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let length: usize = text[..end]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                if buffer.len() >= end + 4 + length {
                    return text;
                }
            }
        }
    }

    #[tokio::test]
    async fn requests_carry_the_device_cookie_and_upgrades_pass_through() {
        let port = upstream().await;
        let first = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut stream, _bridge) = bridge(first, port, ("vscode-tkn".into(), "secret".into()));

        // No cookie yet: the service gets it, and the browser is given it.
        stream
            .write_all(b"GET /?folder=/w HTTP/1.1\r\nhost: 127.0.0.1\r\ncookie: other=1\r\n\r\n")
            .await
            .unwrap();
        let first = read_response(&mut stream).await;
        assert!(first.ends_with("other=1; vscode-tkn=secret"), "{first}");
        assert!(
            first
                .to_ascii_lowercase()
                .contains("set-cookie: vscode-tkn=secret; path=/; samesite=lax"),
            "{first}"
        );

        // With the cookie, on the same keep-alive stream: nothing to set.
        stream
            .write_all(b"GET /a HTTP/1.1\r\nhost: 127.0.0.1\r\ncookie: vscode-tkn=secret\r\n\r\n")
            .await
            .unwrap();
        let second = read_response(&mut stream).await;
        assert!(second.ends_with("\r\n\r\nvscode-tkn=secret"), "{second}");
        assert!(
            !second.to_ascii_lowercase().contains("set-cookie"),
            "{second}"
        );

        let upstream_port = port;
        let first = TcpStream::connect(("127.0.0.1", upstream_port))
            .await
            .unwrap();
        let (mut socket, _bridge) =
            bridge(first, upstream_port, ("vscode-tkn".into(), "secret".into()));
        socket.write_all(b"GET /ws HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: upgrade\r\nupgrade: websocket\r\ncookie: vscode-tkn=secret\r\n\r\n").await.unwrap();
        let mut head = vec![0u8; 512];
        let n = socket.read(&mut head).await.unwrap();
        assert!(String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 101"));
        socket.write_all(b"ping").await.unwrap();
        let mut echo = [0u8; 4];
        socket.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"ping");
    }
}
