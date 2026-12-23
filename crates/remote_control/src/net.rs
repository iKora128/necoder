//! リレーと Push サービスへの HTTPS / WSS（旧ホストの `fetch` / `ws` / `https.request` の代わり）。
//!
//! - TLS は rustls（暗号の実装は ring・静的リンク）。証明書は OS の検証器（rustls-platform-verifier）に
//!   任せる。necoder がほかの HTTPS で使う curl と同じく、OS に入れた CA が効く
//! - HTTP は HTTP/1.1 を 1 要求 1 接続（`Connection: close`）。相手は自分のリレーと既知の Push サービスだけ
//! - WebSocket は tungstenite に、ここで張った TLS の流れを渡す
//!
//! プロキシは見ない（旧ホストの Node.js の fetch / ws も見ていなかった）。

use anyhow::{anyhow, bail, Context as _, Result};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_platform_verifier::BuilderVerifierExt as _;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs as _};
use std::sync::Arc;
use std::time::Duration;
use tungstenite::client::ClientRequestBuilder;
use tungstenite::handshake::HandshakeError;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::WebSocket;
use url::{Position, Url};

/// 応答の見出しの上限。
const MAX_HEAD: usize = 64 * 1024;
/// 応答の本文の上限（リレーの JSON と Push サービスの短い本文しか読まない）。
const MAX_BODY: usize = 1024 * 1024;

/// TLS の設定（プロセスで 1 つ作って使い回す）。
///
/// 暗号の実装は ring（Apache-2.0 AND ISC・C と asm を静的リンク・OpenSSL 不要）。rustls 0.23.48 は
/// post-quantum の鍵交換が無いことを理由に ring の既定の provider を deprecated にしたが、代わりの aws-lc-rs は
/// OpenSSL ライセンスの部分を含み、AGPL の配布と相容れないので使わない。中身は TLS の内側の E2E 暗号
/// （`channel`）でも守っている。
#[allow(deprecated)]
pub(crate) fn tls() -> Result<Arc<ClientConfig>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("TLS の設定を作れません")?
        .with_platform_verifier()
        .context("OS の証明書の検証器を使えません")?
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// TCP か、その上の TLS。
pub(crate) enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Stream::Plain(tcp) => tcp,
            Stream::Tls(stream) => &stream.sock,
        }
    }

    /// 読み取りの待ち時間（WebSocket の受信ループは短くして、送信と心拍を挟む）。
    pub(crate) fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.tcp().set_read_timeout(timeout)
    }

    /// 接続を即座に切る（ws の `terminate`）。
    pub(crate) fn shutdown(&self) {
        if let Err(error) = self.tcp().shutdown(std::net::Shutdown::Both) {
            if error.kind() != ErrorKind::NotConnected {
                eprintln!("Remote connection shutdown: {error}");
            }
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(tcp) => tcp.read(buffer),
            Stream::Tls(stream) => stream.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(tcp) => tcp.write(buffer),
            Stream::Tls(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(tcp) => tcp.flush(),
            Stream::Tls(stream) => stream.flush(),
        }
    }
}

/// `url` の相手へ TCP（https / wss なら TLS も）で繋ぐ。読み書きの待ち時間は `timeout`。
fn connect(url: &Url, tls: &Arc<ClientConfig>, timeout: Duration) -> Result<Stream> {
    let secure = match url.scheme() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        scheme => bail!("unsupported_scheme: {scheme}"),
    };
    let port = url
        .port_or_known_default()
        .ok_or_else(|| anyhow!("invalid_url"))?;
    let (addresses, server_name): (Vec<SocketAddr>, ServerName<'static>) = match url.host() {
        Some(url::Host::Domain(domain)) => (
            (domain, port)
                .to_socket_addrs()
                .with_context(|| format!("{domain} を引けません"))?
                .collect(),
            ServerName::try_from(domain.to_owned()).map_err(|_| anyhow!("invalid_host"))?,
        ),
        Some(url::Host::Ipv4(address)) => (
            vec![SocketAddr::from((address, port))],
            ServerName::from(std::net::IpAddr::V4(address)),
        ),
        Some(url::Host::Ipv6(address)) => (
            vec![SocketAddr::from((address, port))],
            ServerName::from(std::net::IpAddr::V6(address)),
        ),
        None => bail!("invalid_url"),
    };
    let mut last_error = None;
    let mut connected = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(tcp) => {
                connected = Some(tcp);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let tcp = match (connected, last_error) {
        (Some(tcp), _) => tcp,
        (None, Some(error)) => return Err(error).context("接続できません"),
        (None, None) => bail!("接続先のアドレスがありません"),
    };
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    if !secure {
        return Ok(Stream::Plain(tcp));
    }
    let connection = ClientConnection::new(tls.clone(), server_name)?;
    Ok(Stream::Tls(Box::new(StreamOwned::new(connection, tcp))))
}

/// HTTP の要求（1 要求 1 接続）。
pub(crate) struct Request<'a> {
    pub(crate) method: &'a str,
    pub(crate) url: &'a Url,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: Vec<u8>,
    pub(crate) timeout: Duration,
}

/// HTTP の応答。
#[derive(Clone, Debug)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

impl Response {
    /// 2xx か（fetch の `response.ok`）。
    pub(crate) fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// 1 つ要求を送り、応答を読み切って返す。
pub(crate) fn fetch(request: &Request<'_>, tls: &Arc<ClientConfig>) -> Result<Response> {
    let url = request.url;
    let mut stream = connect(url, tls, request.timeout)?;
    let host = url.host_str().ok_or_else(|| anyhow!("invalid_url"))?;
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let target = &url[Position::BeforePath..Position::AfterQuery];
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nUser-Agent: necoder-remote\r\n",
        request.method,
        if target.is_empty() { "/" } else { target }
    );
    for (name, value) in &request.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !request.body.is_empty() || request.method != "GET" {
        head.push_str(&format!("Content-Length: {}\r\n", request.body.len()));
    }
    head.push_str("\r\n");
    let mut message = head.into_bytes();
    message.extend_from_slice(&request.body);
    stream.write_all(&message)?;
    stream.flush()?;
    read_response(&mut stream)
}

/// 応答の見出しと本文を読む（Content-Length / chunked / 切断まで）。
fn read_response(stream: &mut impl Read) -> Result<Response> {
    let mut data = Vec::new();
    let mut buffer = [0_u8; 16 * 1024];
    let (status, head_length, length, chunked) = loop {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut response = httparse::Response::new(&mut headers);
        match response.parse(&data)? {
            httparse::Status::Complete(head_length) => {
                let status = response.code.ok_or_else(|| anyhow!("invalid_response"))?;
                let header = |name: &str| {
                    response
                        .headers
                        .iter()
                        .find(|header| header.name.eq_ignore_ascii_case(name))
                        .and_then(|header| std::str::from_utf8(header.value).ok())
                        .map(str::trim)
                };
                let chunked = header("Transfer-Encoding")
                    .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
                let length = header("Content-Length").and_then(|value| value.parse::<usize>().ok());
                // 1xx（100 Continue など）は読み飛ばして次の見出しを待つ。
                if (100..200).contains(&status) {
                    data.drain(..head_length);
                    continue;
                }
                break (status, head_length, length, chunked);
            }
            httparse::Status::Partial if data.len() > MAX_HEAD => bail!("response_head_too_large"),
            httparse::Status::Partial => {
                let read = read_some(stream, &mut buffer)?;
                if read == 0 {
                    bail!("connection_closed_before_response");
                }
                data.extend_from_slice(&buffer[..read]);
            }
        }
    };
    let mut body = data.split_off(head_length);
    if status == 204 || status == 304 {
        return Ok(Response {
            status,
            body: Vec::new(),
        });
    }
    if chunked {
        return Ok(Response {
            status,
            body: read_chunked(stream, body)?,
        });
    }
    match length {
        Some(length) if length > MAX_BODY => bail!("response_too_large"),
        Some(length) => {
            while body.len() < length {
                let read = read_some(stream, &mut buffer)?;
                if read == 0 {
                    bail!("connection_closed_mid_body");
                }
                body.extend_from_slice(&buffer[..read]);
            }
            body.truncate(length);
        }
        None => loop {
            let read = read_some(stream, &mut buffer)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buffer[..read]);
            if body.len() > MAX_BODY {
                bail!("response_too_large");
            }
        },
    }
    Ok(Response { status, body })
}

/// 読めた分だけ返す。TLS の相手が close_notify を送らずに切った時は、切断（0）として扱う。
fn read_some(stream: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    loop {
        match stream.read(buffer) {
            Ok(read) => return Ok(read),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(0),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                bail!("timeout")
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// chunked の本文を解く（拡張は捨て、trailer は読み飛ばす）。
fn read_chunked(stream: &mut impl Read, mut pending: Vec<u8>) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut buffer = [0_u8; 16 * 1024];
    let mut fill = |pending: &mut Vec<u8>| -> Result<()> {
        let read = read_some(stream, &mut buffer)?;
        if read == 0 {
            bail!("connection_closed_mid_body");
        }
        pending.extend_from_slice(&buffer[..read]);
        Ok(())
    };
    loop {
        let line_end = loop {
            if let Some(position) = pending.windows(2).position(|window| window == b"\r\n") {
                break position;
            }
            if pending.len() > MAX_HEAD {
                bail!("invalid_chunk");
            }
            fill(&mut pending)?;
        };
        let line =
            std::str::from_utf8(&pending[..line_end]).map_err(|_| anyhow!("invalid_chunk"))?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| anyhow!("invalid_chunk"))?;
        pending.drain(..line_end + 2);
        if size == 0 {
            return Ok(body);
        }
        if body.len() + size > MAX_BODY {
            bail!("response_too_large");
        }
        while pending.len() < size + 2 {
            fill(&mut pending)?;
        }
        body.extend_from_slice(&pending[..size]);
        pending.drain(..size + 2);
    }
}

/// リレーへの WebSocket（ws の `new WebSocket(url, ['necoder-v1', 'auth.<token>'])` と同じ要求）。
/// `handshake_timeout` は接続と握手の待ち時間。張れたら読み取りの待ち時間は呼び手が決める。
pub(crate) fn websocket(
    url: &Url,
    token: &str,
    tls: &Arc<ClientConfig>,
    max_payload: usize,
    handshake_timeout: Duration,
) -> Result<WebSocket<Stream>> {
    let stream = connect(url, tls, handshake_timeout)?;
    let uri: tungstenite::http::Uri = url.as_str().parse().context("invalid_url")?;
    let request = ClientRequestBuilder::new(uri)
        .with_sub_protocol("necoder-v1")
        .with_sub_protocol(format!("auth.{token}"));
    let config = WebSocketConfig::default()
        .max_message_size(Some(max_payload))
        .max_frame_size(Some(max_payload));
    match tungstenite::client::client_with_config(request, stream, Some(config)) {
        Ok((socket, _response)) => Ok(socket),
        Err(HandshakeError::Failure(error)) => Err(anyhow!("websocket_handshake_failed: {error}")),
        Err(HandshakeError::Interrupted(_)) => Err(anyhow!("websocket_handshake_timeout")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &[u8]) -> Result<Response> {
        read_response(&mut std::io::Cursor::new(raw.to_vec()))
    }

    #[test]
    fn reads_content_length_chunked_and_close_delimited_bodies() {
        let response =
            parse(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello trailing").expect("length");
        assert_eq!(
            (response.status, response.body.as_slice()),
            (200, &b"hello"[..])
        );
        let response = parse(
            b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n4;ext=1\r\nWiki\r\n5\r\npedia\r\n0\r\nX-Trailer: 1\r\n\r\n",
        )
        .expect("chunked");
        assert_eq!(
            (response.status, response.body.as_slice()),
            (201, &b"Wikipedia"[..])
        );
        let response =
            parse(b"HTTP/1.1 410 Gone\r\nConnection: close\r\n\r\n{\"error\":\"room_expired\"}")
                .expect("close");
        assert_eq!(response.status, 410);
        assert_eq!(response.body, b"{\"error\":\"room_expired\"}");
        assert!(!response.ok());
        let response = parse(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n")
            .expect("continue");
        assert_eq!(response.status, 204);
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort").is_err());
    }

    #[test]
    fn builds_a_tls_configuration_with_the_os_verifier() {
        let config = tls().expect("TLS の設定");
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }
}
