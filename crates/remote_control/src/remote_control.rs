//! スマホ連携のホスト（`necoder remote`・GLOSSARY の「リモート管制」）。
//!
//! necoder の GUI と、スマホの PWA（`relay/public`）を、リレー（`relay/src`・Cloudflare の Durable Object）
//! 越しに E2E 暗号で繋ぐ常駐プロセス。2026-12-10 に Node.js のホスト（旧 `relay/host`）から移した。
//! **necoder 本体のバイナリに入っていて、Node.js などの別の実行環境を要らない**。
//!
//! - `cli`: `init` / `start` / `serve` / `pair` / `status` / `devices-json` / `revoke` / `stop`（旧 cli.mjs）
//! - `bridge`: 端末ごとの認証・命令の検査・受付記録・Push の判断・ペアリング（旧 bridge.mjs）
//! - `link`: 端末ごとのリレーとの WebSocket（再接続・心拍・送信の順序）
//! - `channel`: PWA と共有する暗号の契約（`relay/public/crypto.mjs` と同じ値を出す・`testdata/vectors.json`）
//! - `push`: Web Push（VAPID・aes128gcm）
//! - `net`: リレーと Push サービスへの HTTPS / WSS（rustls + OS の証明書検証）
//! - `ipc`: GUI の制御 IPC と管理用の口への 1 行 JSON（旧 ipc.mjs）
//! - `store`: 状態ファイルの置き場・形式・権限（旧 storage.mjs / platform.mjs）
//! - `qr`: ペアリングの QR
//! - `power`: スリープの抑止（caffeinate）と電源・蓋の判定

mod bridge;
mod channel;
mod cli;
mod ipc;
mod link;
mod net;
mod power;
mod push;
mod qr;
mod store;

pub use cli::{run, Launcher};

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Mutex を取る。別のスレッドが持ったまま panic していても、中身はそのまま使う（ホストを止めない）。
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 今の時刻（Unix epoch からのミリ秒・JavaScript の `Date.now()`）。
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}
