//! 1 行 JSON の要求と応答（旧 ipc.mjs）。GUI の制御 IPC と、ホストの管理用の口の両方に使う。
//!
//! 口の実体は GUI と同じ `control_transport`（unix socket / Windows の名前付きパイプ）。
//! 1 接続 1 要求: `{"method","params","auth"?}\n` を送り、`{"ok":true,"result"}` か
//! `{"ok":false,"error"}` の 1 行を受ける。

use anyhow::{anyhow, Result};
use control_transport::ControlStream;
use serde_json::{json, Value};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::Path;
use std::time::Duration;

/// 既定の待ち時間（ipc.mjs と同じ 12 秒・無通信がこれだけ続いたら諦める）。
pub(crate) const TIMEOUT: Duration = Duration::from_secs(12);

/// 応答 1 行の上限（JavaScript の文字列長 = UTF-16 の単位数）。
const MAX_RESPONSE: usize = 2_000_000;

/// 要求が失敗した理由。
#[derive(Debug)]
pub(crate) enum IpcError {
    /// 繋がらない（`kind` で「相手が居ない」を見分ける）。
    Connect(std::io::Error),
    /// 繋がった後の失敗（タイムアウト・途中で切れた・相手のエラー）。結果は分からない。
    Failed(anyhow::Error),
}

impl IpcError {
    /// 相手が居ない（口が無い・誰も待っていない）か。ホストが止まっている時の判定に使う。
    pub(crate) fn is_absent(&self) -> bool {
        matches!(self, IpcError::Connect(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused))
    }
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IpcError::Connect(error) => write!(formatter, "connect {}: {error}", error_code(error)),
            IpcError::Failed(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for IpcError {}

/// `ENOENT` などの短い名前（Node.js の `error.code` と同じ表記・ログで原因を引けるように）。
fn error_code(error: &std::io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::NotFound => "ENOENT",
        ErrorKind::ConnectionRefused => "ECONNREFUSED",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::TimedOut | ErrorKind::WouldBlock => "ETIMEDOUT",
        _ => "EIO",
    }
}

/// `socket` へ 1 つ要求を送り、応答の `result` を返す。
pub(crate) fn request(
    socket: &Path,
    method: &str,
    params: Value,
    timeout: Duration,
    auth: Option<&str>,
) -> Result<Value, IpcError> {
    let mut stream = ControlStream::connect(socket).map_err(IpcError::Connect)?;
    exchange(&mut stream, method, params, timeout, auth).map_err(IpcError::Failed)
}

fn exchange(
    stream: &mut ControlStream,
    method: &str,
    params: Value,
    timeout: Duration,
    auth: Option<&str>,
) -> Result<Value> {
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut message = json!({ "method": method, "params": params });
    if let Some(auth) = auth {
        message["auth"] = Value::String(auth.to_owned());
    }
    let mut line = message.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut data = Vec::new();
    let mut buffer = [0_u8; 64 * 1024];
    let newline = loop {
        let read = match stream.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err(anyhow!("ipc_timeout_outcome_unknown"));
            }
            Err(error) => return Err(error.into()),
        };
        if read == 0 {
            return Err(anyhow!("ipc_closed_outcome_unknown"));
        }
        let start = data.len();
        data.extend_from_slice(&buffer[..read]);
        // UTF-16 で 200 万単位を超えうるのは UTF-8 で 600 万バイトを超えた時だけ（正確な数は行で数える）。
        if data.len() > MAX_RESPONSE * 3 {
            return Err(anyhow!("ipc_response_too_large"));
        }
        if let Some(offset) = data[start..].iter().position(|byte| *byte == b'\n') {
            break start + offset;
        }
    };
    let text = std::str::from_utf8(&data[..newline]).map_err(|_| anyhow!("ipc_invalid_utf8"))?;
    if !crate::channel::within_javascript_length(text, MAX_RESPONSE) {
        return Err(anyhow!("ipc_response_too_large"));
    }
    let response: Value = serde_json::from_str(text)?;
    if response.get("ok").and_then(Value::as_bool) != Some(true) {
        let error = response
            .get("error")
            .and_then(Value::as_str)
            .filter(|error| !error.is_empty())
            .unwrap_or("ipc_failed");
        return Err(anyhow!("{error}"));
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}
