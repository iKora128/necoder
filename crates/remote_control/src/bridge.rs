//! 端末ごとの認証・命令の検査・受付記録・Push の判断・ペアリング（旧 `relay/host/bridge.mjs`）。
//!
//! - 公開する命令は [`ALLOWED`] だけ。期限（60 秒以内）・GUI の世代（`instance_id`）・共有したプロジェクトを
//!   毎回確かめる（[`validate_command`]）
//! - 変更を伴う命令は **IPC より前に受付記録を保存する**。クラッシュ後の自動再送で同じ命令を二重に実行しない。
//!   結果の分からない命令は `outcome_unknown_check_history` で断る
//! - Push は 3 種類（承認・質問待ち / 走っていたスレッドの完了 / 新しい端末の登録）。本文は種類だけ
//! - ペアリングの資格情報はすべてここで作る（リレーはハッシュしか持たない＝アカウント不要）
//! - ペアリング済みの端末がある間、電源に挿さっていれば Mac を idle sleep させない（`caffeinate`）

use crate::channel::{self, random, valid_secret};
use crate::link::{self, Link};
use crate::power::{self, WakeLock};
use crate::push::{PushFailure, Vapid};
use crate::store::Store;
use crate::{ipc, lock, net, now_ms};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use url::Url;

/// スマホから受け付ける命令（これ以外は `invalid_request`）。
pub(crate) const ALLOWED: [&str; 9] = [
    "snapshot",
    "thread",
    "get_diff",
    "send_message",
    "interrupt",
    "permission_response",
    "new_thread",
    "question_response",
    "set_setting",
];
/// 変更を伴う命令（受付記録を IPC より前に保存する）。
const MUTATIONS: [&str; 6] = [
    "send_message",
    "interrupt",
    "permission_response",
    "new_thread",
    "question_response",
    "set_setting",
];
/// 端末の種類として受け取ってよい値（スマホの PWA が confirm に添える）。ほかは捨てる。
/// `settings::remote` の `DEVICE_MODELS` と同じ。
pub(crate) const DEVICE_MODELS: [&str; 6] =
    ["iPhone", "iPad", "Android", "Mac", "Windows", "Linux"];
/// lastSeen を保存し直す最短の間隔。接続中の毎メッセージでディスクに書かない。
const SEEN_PERSIST_INTERVAL: i64 = 60_000;
/// 登録できる端末の数（失効済みと期限切れの未使用 QR は数えない）。
const MAX_DEVICES: usize = 8;
/// QR（未使用の部屋）の有効期間。
const PAIRING_LIFETIME: i64 = 300_000;
/// GUI の状態を見に行く間隔。
const POLL_INTERVAL: Duration = Duration::from_millis(1500);
/// リレーの部屋の期限（30 日）を延ばす間隔。
const RENEW_INTERVAL: Duration = Duration::from_secs(12 * 3600);
/// 電源の状態を実測する間隔。
const POWER_CHECK_INTERVAL: i64 = 30_000;
/// リレーへの HTTP の待ち時間。
const RELAY_TIMEOUT: Duration = Duration::from_secs(10);
/// PoW の難易度の天井（26 bit でも期待 6700 万回）。
const MAX_DIFFICULTY: f64 = 26.0;
const MAX_PROOF_ATTEMPTS: u64 = 200_000_000;
/// 受付記録を残す期間。
const RECEIPT_LIFETIME: i64 = 86_400_000;

/// `config.json` の `vapid`。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct VapidKeys {
    #[serde(rename = "publicKey")]
    pub(crate) public_key: String,
    #[serde(rename = "privateKey")]
    pub(crate) private_key: String,
    #[serde(flatten)]
    pub(crate) extra: Map<String, Value>,
}

/// `config.json`（`ne remote init` が作る）。知らない項目も落とさずに書き戻す。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Config {
    /// リレーの origin（既定は `https://control.necoder.com`）。
    pub(crate) origin: String,
    /// スマホに見せるこの PC の名前（init した時のホスト名）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// 管理用の口の認証に使う秘密。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) admin_token: Option<String>,
    pub(crate) vapid: VapidKeys,
    /// `false` ならスリープを止めない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) keep_awake: Option<Value>,
    #[serde(flatten)]
    pub(crate) extra: Map<String, Value>,
}

/// `devices.json` の 1 台（GLOSSARY の `PairedDevice`）。知らない項目も落とさずに書き戻す。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Device {
    /// 部屋の id（端末の id）。
    pub(crate) room: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) phone_token: Option<String>,
    /// ペアリングの秘密（QR の秘密 → ペアリング成功で新しい長期鍵へ置き換わる・失効で消す）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) secret: Option<String>,
    #[serde(default)]
    pub(crate) name: String,
    /// 共有しているプロジェクト（GUI の task id）。
    #[serde(default)]
    pub(crate) tasks: Vec<String>,
    #[serde(default)]
    pub(crate) paired: bool,
    /// QR の期限（unix ms）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expires: Option<i64>,
    /// スマホがペアリングの確認まで済ませたか。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) confirmed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revoked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) paired_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_seen: Option<i64>,
    /// Web Push の購読（PWA の `PushSubscription.toJSON()`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) subscription: Option<Value>,
    /// 最後に知らせた「待ち」の指紋（同じ待ちで何度も知らせない）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_notification: Option<String>,
    #[serde(flatten)]
    pub(crate) extra: Map<String, Value>,
}

impl Device {
    pub(crate) fn is_revoked(&self) -> bool {
        self.revoked == Some(true)
    }

    fn is_confirmed(&self) -> bool {
        self.confirmed == Some(true)
    }

    /// 未使用の QR の期限が切れたか（期限が無ければ切れていない扱い・JavaScript の比較と同じ）。
    fn expired(&self, now: i64) -> bool {
        self.expires.is_some_and(|expires| expires <= now)
    }

    /// 未使用の QR がまだ使えるか。
    fn fresh(&self, now: i64) -> bool {
        self.expires.is_some_and(|expires| expires > now)
    }
}

/// 設定画面に出す 1 台（`devices-json`）。
#[derive(Clone, Debug, Serialize, PartialEq)]
pub(crate) struct DeviceSummary {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) model: Option<String>,
    pub(crate) status: &'static str,
    pub(crate) paired_at: Option<i64>,
    pub(crate) last_seen: Option<i64>,
    pub(crate) expires: Option<i64>,
    pub(crate) projects: Vec<String>,
}

/// 設定画面に出す端末の一覧（失効済みと期限切れの未使用 QR は出さない）。
/// `online(device)` は「いま認証済みの経路が開いているか」— ホストが止まっていれば常に false。
pub(crate) fn describe_devices(
    devices: &[Device],
    online: impl Fn(&Device) -> bool,
    now: i64,
) -> Vec<DeviceSummary> {
    devices
        .iter()
        .filter(|device| !device.is_revoked() && (device.paired || device.fresh(now)))
        .map(|device| DeviceSummary {
            id: device.room.clone(),
            name: device.name.clone(),
            model: device.model.clone().filter(|model| !model.is_empty()),
            status: if !device.paired {
                "waiting"
            } else if online(device) {
                "online"
            } else {
                "offline"
            },
            paired_at: device.paired_at.filter(|time| *time != 0),
            last_seen: device.last_seen.filter(|time| *time != 0),
            expires: if device.paired { None } else { device.expires },
            projects: device.tasks.clone(),
        })
        .collect()
}

/// JavaScript の真偽（`null` / `false` / `0` / `""` は偽）。
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// JavaScript の `===`（オブジェクトと配列は参照の比較なので、JSON から来た物どうしは常に偽）。
fn strict_equal(left: Option<&Value>, right: Option<&Value>) -> bool {
    match (left, right) {
        (None, None) | (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Bool(left)), Some(Value::Bool(right))) => left == right,
        (Some(Value::Number(left)), Some(Value::Number(right))) => left.as_f64() == right.as_f64(),
        (Some(Value::String(left)), Some(Value::String(right))) => left == right,
        _ => false,
    }
}

/// `Number.isSafeInteger` を満たす整数（`25.0` のような書き方も整数とみなす）。
fn safe_integer(value: Option<&Value>) -> Option<i64> {
    let number = value?.as_f64()?;
    let limit = channel::MAX_SAFE_INTEGER as f64;
    (number.fract() == 0.0 && number.abs() <= limit).then_some(number as i64)
}

/// JavaScript の `String(value)`（指紋と端末名に使う範囲で）。
fn javascript_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() < 1e21 => format!("{float:.0}"),
            _ => number.to_string(),
        },
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                item => javascript_string(Some(item)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// JavaScript の `Number(value)`（リレーの `difficulty` を読む範囲で）。
fn javascript_number(value: Option<&Value>) -> f64 {
    match value {
        None | Some(Value::Null) => 0.0,
        Some(Value::Bool(value)) => f64::from(u8::from(*value)),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) if text.trim().is_empty() => 0.0,
        Some(Value::String(text)) => text.trim().parse().unwrap_or(f64::NAN),
        Some(_) => f64::NAN,
    }
}

/// 公開 API の範囲・共有対象・期限・GUI の世代を検証する。
pub(crate) fn validate_command(
    message: &Value,
    tasks: &[String],
    snapshot: Option<&Value>,
    now: i64,
) -> Result<()> {
    let method = message.get("method").and_then(Value::as_str);
    if message.get("type").and_then(Value::as_str) != Some("request")
        || !message
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(valid_secret)
        || !method.is_some_and(|method| ALLOWED.contains(&method))
    {
        bail!("invalid_request");
    }
    let expires = safe_integer(message.get("expires_at"));
    if !expires.is_some_and(|expires| expires > now && expires <= now + 60_000) {
        bail!("command_expired");
    }
    if method == Some("snapshot") {
        return Ok(());
    }
    let params = message.get("params");
    let Some(snapshot) = snapshot else {
        bail!("host_state_changed");
    };
    if !strict_equal(
        params.and_then(|params| params.get("instance_id")),
        snapshot.get("instance_id"),
    ) {
        bail!("host_state_changed");
    }
    let task = params
        .and_then(|params| params.get("task_id"))
        .and_then(Value::as_str);
    if !task.is_some_and(|task| tasks.iter().any(|shared| shared == task)) {
        bail!("project_not_shared");
    }
    Ok(())
}

/// Push の送り先を既知の Push サービスへ限定する（SSRF を拒否）。
pub(crate) fn valid_subscription(subscription: &Value) -> bool {
    let Some(url) = subscription
        .get("endpoint")
        .and_then(Value::as_str)
        .and_then(|endpoint| Url::parse(endpoint).ok())
    else {
        return false;
    };
    let host = url.host_str().unwrap_or("");
    let allowed = host.ends_with(".push.apple.com")
        || host == "fcm.googleapis.com"
        || host == "updates.push.services.mozilla.com";
    let key = |name: &str, length: usize| {
        subscription
            .get("keys")
            .and_then(|keys| keys.get(name))
            .and_then(Value::as_str)
            .is_some_and(|key| {
                key.len() == length
                    && key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            })
    };
    allowed
        && url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && key("p256dh", 87)
        && key("auth", 22)
}

/// ダイジェストの先頭の連続するゼロ bit 数（PoW の判定・Worker 側と同じ規則）。
pub(crate) fn leading_zero_bits(digest: &[u8]) -> u32 {
    let mut bits = 0;
    for byte in digest {
        if *byte == 0 {
            bits += 8;
            continue;
        }
        return bits + byte.leading_zeros();
    }
    bits
}

/// 指紋を JavaScript の既定の `sort`（UTF-16 の単位順）で並べる。
fn sort_like_javascript(values: &mut [String]) {
    values.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
}

/// ホストが外へ出る口（テストでは偽物に差し替える）。
pub(crate) trait Services: Send + Sync {
    /// GUI の制御 IPC（`remote_*`）。
    fn gui(&self, method: &str, params: Value) -> Result<Value>;
    fn save_devices(&self, devices: &[Device]) -> Result<()>;
    fn save_receipts(&self, receipts: &Map<String, Value>) -> Result<()>;
    fn load_receipts(&self) -> Result<Map<String, Value>>;
    /// 電源に挿さっているか。
    fn on_ac_power(&self) -> bool;
    /// リレーへの HTTP。
    fn fetch(&self, request: &net::Request<'_>) -> Result<net::Response>;
    /// Web Push を 1 通。
    fn push(
        &self,
        subscription: &Value,
        payload: &[u8],
        vapid: &Vapid<'_>,
    ) -> Result<(), PushFailure>;
    /// リレーへの WebSocket。
    fn websocket(
        &self,
        url: &Url,
        token: &str,
        max_payload: usize,
        timeout: Duration,
    ) -> Result<tungstenite::WebSocket<net::Stream>>;
}

/// 実際のホストの口。
pub(crate) struct HostServices {
    store: Arc<Store>,
    gui_socket: PathBuf,
    tls: Arc<rustls::ClientConfig>,
}

impl HostServices {
    pub(crate) fn new(store: Arc<Store>, gui_socket: PathBuf) -> Result<HostServices> {
        Ok(HostServices {
            store,
            gui_socket,
            tls: net::tls()?,
        })
    }
}

impl Services for HostServices {
    fn gui(&self, method: &str, params: Value) -> Result<Value> {
        ipc::request(&self.gui_socket, method, params, ipc::TIMEOUT, None)
            .map_err(anyhow::Error::from)
    }

    fn save_devices(&self, devices: &[Device]) -> Result<()> {
        self.store.write("devices", devices)
    }

    fn save_receipts(&self, receipts: &Map<String, Value>) -> Result<()> {
        self.store.write("receipts", receipts)
    }

    fn load_receipts(&self) -> Result<Map<String, Value>> {
        Ok(self.store.read("receipts")?.unwrap_or_default())
    }

    fn on_ac_power(&self) -> bool {
        power::on_ac_power()
    }

    fn fetch(&self, request: &net::Request<'_>) -> Result<net::Response> {
        net::fetch(request, &self.tls)
    }

    fn push(
        &self,
        subscription: &Value,
        payload: &[u8],
        vapid: &Vapid<'_>,
    ) -> Result<(), PushFailure> {
        crate::push::send(subscription, payload, vapid, &self.tls)
    }

    fn websocket(
        &self,
        url: &Url,
        token: &str,
        max_payload: usize,
        timeout: Duration,
    ) -> Result<tungstenite::WebSocket<net::Stream>> {
        net::websocket(url, token, &self.tls, max_payload, timeout)
    }
}

struct PowerState {
    on_ac: bool,
    checked_at: i64,
}

/// ホストの本体。
pub(crate) struct Bridge {
    config: Config,
    services: Arc<dyn Services>,
    devices: Mutex<Vec<Device>>,
    receipts: Mutex<Map<String, Value>>,
    /// 最後に読んだ GUI の状態（GUI が居なければ None）。
    snapshot: Mutex<Option<Value>>,
    links: Mutex<HashMap<String, Arc<Link>>>,
    stopped: AtomicBool,
    polling: AtomicBool,
    /// 端末ごとの「前の poll で走っていたスレッド」。完了の Push を決めるだけなので保存しない。
    running_threads: Mutex<HashMap<String, HashSet<String>>>,
    /// 端末ごとに lastSeen を最後に保存した時刻（保存の間引き用・保存しない）。
    seen_persisted: Mutex<HashMap<String, i64>>,
    /// 電源が読めない機種・OS では「挿さっている」に倒す（据え置き機で黙って効かなくなるのを避ける）。
    power: Mutex<PowerState>,
    wake_lock: Mutex<Option<WakeLock>>,
    /// 端末の表と受付記録の保存を 1 本ずつにする（最後に保存した物が最新の状態になるように）。
    saving_devices: Mutex<()>,
    saving_receipts: Mutex<()>,
    /// 定期処理の待ちを停止で起こす。
    timers: Mutex<()>,
    timer_signal: Condvar,
}

impl Bridge {
    pub(crate) fn new(config: Config, devices: Vec<Device>, services: Arc<dyn Services>) -> Bridge {
        Bridge {
            config,
            services,
            devices: Mutex::new(devices),
            receipts: Mutex::new(Map::new()),
            snapshot: Mutex::new(None),
            links: Mutex::new(HashMap::new()),
            stopped: AtomicBool::new(false),
            polling: AtomicBool::new(false),
            running_threads: Mutex::new(HashMap::new()),
            seen_persisted: Mutex::new(HashMap::new()),
            power: Mutex::new(PowerState {
                on_ac: true,
                checked_at: 0,
            }),
            wake_lock: Mutex::new(None),
            saving_devices: Mutex::new(()),
            saving_receipts: Mutex::new(()),
            timers: Mutex::new(()),
            timer_signal: Condvar::new(),
        }
    }

    /// 止まっているホストの代わりに、保存済みの端末の表を直接扱う（接続も wake lock も張らない）。
    pub(crate) fn offline(
        config: Config,
        devices: Vec<Device>,
        services: Arc<dyn Services>,
    ) -> Bridge {
        let bridge = Bridge::new(config, devices, services);
        bridge.stopped.store(true, Ordering::SeqCst);
        bridge
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// 接続・最初の poll・wake lock・定期処理を始める。
    pub(crate) fn start(self: &Arc<Self>) -> Result<()> {
        *lock(&self.receipts) = self.services.load_receipts()?;
        let rooms: Vec<String> = lock(&self.devices)
            .iter()
            .filter(|device| !device.is_revoked())
            .map(|device| device.room.clone())
            .collect();
        for room in rooms {
            self.connect(&room);
        }
        self.poll()?;
        self.update_wake_lock();
        let poller = self.clone();
        std::thread::Builder::new()
            .name("remote-poll".to_owned())
            .spawn(move || {
                while !poller.sleep(POLL_INTERVAL) {
                    if let Err(error) = poller.poll() {
                        eprintln!("Host poll: {error}");
                    }
                }
            })?;
        let renewer = self.clone();
        std::thread::Builder::new()
            .name("remote-renew".to_owned())
            .spawn(move || {
                while !renewer.sleep(RENEW_INTERVAL) {
                    renewer.renew();
                }
            })?;
        self.renew();
        Ok(())
    }

    /// `duration` 待つ。止まったら早く起きて true。
    fn sleep(&self, duration: Duration) -> bool {
        let deadline = std::time::Instant::now() + duration;
        let mut timers = lock(&self.timers);
        loop {
            if self.is_stopped() {
                return true;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            timers = match self.timer_signal.wait_timeout(timers, deadline - now) {
                Ok((timers, _)) => timers,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }

    /// 止める: 全端末を 1000 で閉じ、スリープの抑止を外す。
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        {
            let _timers = lock(&self.timers);
            self.timer_signal.notify_all();
        }
        let links: Vec<Arc<Link>> = lock(&self.links).values().cloned().collect();
        for link in links {
            link.close(1000, "host_stopped");
        }
        self.update_wake_lock();
    }

    fn device(&self, room: &str) -> Result<Device> {
        lock(&self.devices)
            .iter()
            .find(|device| device.room == room)
            .cloned()
            .ok_or_else(|| anyhow!("device_not_found"))
    }

    fn update_device(&self, room: &str, change: impl FnOnce(&mut Device)) {
        if let Some(device) = lock(&self.devices)
            .iter_mut()
            .find(|device| device.room == room)
        {
            change(device);
        }
    }

    pub(crate) fn is_revoked(&self, room: &str) -> bool {
        self.device(room).map_or(true, |device| device.is_revoked())
    }

    fn persist(&self) -> Result<()> {
        let _saving = lock(&self.saving_devices);
        let devices = lock(&self.devices).clone();
        self.services.save_devices(&devices)
    }

    fn persist_receipts(&self) -> Result<()> {
        let _saving = lock(&self.saving_receipts);
        let receipts = lock(&self.receipts).clone();
        self.services.save_receipts(&receipts)
    }

    fn link(&self, room: &str) -> Option<Arc<Link>> {
        lock(&self.links).get(room).cloned()
    }

    /// `room` の端末をリレーへ繋ぐ（既に繋いでいれば何もしない）。
    fn connect(self: &Arc<Self>, room: &str) {
        if self.connection_target(room).is_none() {
            return;
        }
        let link = {
            let mut links = lock(&self.links);
            if links.contains_key(room) {
                return;
            }
            let link = Arc::new(Link::new(room.to_owned()));
            links.insert(room.to_owned(), link.clone());
            link
        };
        if let Err(error) = link::spawn(self.clone(), link) {
            eprintln!("Remote connection: {error}");
        }
    }

    /// 繋ぐ先（WebSocket の URL とホストの token）。停止・失効・期限切れの未使用 QR なら None。
    pub(crate) fn connection_target(&self, room: &str) -> Option<(Url, String)> {
        if self.is_stopped() {
            return None;
        }
        let device = self.device(room).ok()?;
        if device.is_revoked() || (!device.paired && device.expired(now_ms())) {
            return None;
        }
        let mut url = Url::parse(&self.config.origin)
            .ok()?
            .join(&format!("/api/rooms/{room}/ws"))
            .ok()?;
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme).ok()?;
        Some((url, device.host_token?))
    }

    pub(crate) fn open_websocket(
        &self,
        url: &Url,
        token: &str,
        max_payload: usize,
        timeout: Duration,
    ) -> Result<tungstenite::WebSocket<net::Stream>> {
        self.services.websocket(url, token, max_payload, timeout)
    }

    /// 受け取った 1 通（JSON の文字列）を処理する。
    pub(crate) fn handle_message(
        self: &Arc<Self>,
        link: &Arc<Link>,
        generation: u64,
        text: &str,
    ) -> Result<()> {
        let message: Value = serde_json::from_str(text)?;
        self.receive(link, generation, &message)
    }

    /// 受け取った 1 通を処理する（旧 bridge.mjs の `receive`）。エラーなら呼び手が 1008 で閉じる。
    pub(crate) fn receive(
        self: &Arc<Self>,
        link: &Arc<Link>,
        generation: u64,
        message: &Value,
    ) -> Result<()> {
        let room = link.room.as_str();
        let device = self.device(room)?;
        if device.is_revoked() {
            bail!("device_revoked");
        }
        match message.get("type").and_then(Value::as_str) {
            // この通知はリレーが作るので、認証済みの online とはみなさない。
            Some("peer") => {
                link.reset();
                return Ok(());
            }
            Some("hello") => return self.greet(link, generation, &device, message),
            _ => {}
        }
        if !link.has_channel() {
            bail!("authentication_required");
        }
        let value = link.open_frame(message)?;
        self.seen(room)?;
        let device = self.device(room)?;
        match value.get("type").and_then(Value::as_str) {
            Some("confirm") => {
                let added = !device.is_confirmed();
                let model = value
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|model| DEVICE_MODELS.contains(model))
                    .map(str::to_owned);
                self.update_device(room, |device| {
                    device.confirmed = Some(true);
                    if model.is_some() {
                        device.model = model;
                    }
                });
                self.persist()?;
                if added {
                    self.announce_new_device(room)?;
                }
                return self.send_snapshot(room, link);
            }
            Some("subscribe") => {
                let subscription = value.get("subscription");
                if !device.is_confirmed() || !subscription.is_some_and(valid_subscription) {
                    bail!("invalid_push_subscription");
                }
                self.update_device(room, |device| device.subscription = subscription.cloned());
                self.persist()?;
                return link.send(&json!({ "type": "push_saved" }));
            }
            Some("unsubscribe") => {
                self.update_device(room, |device| device.subscription = None);
                self.persist()?;
                return link.send(&json!({ "type": "push_removed" }));
            }
            Some("heartbeat") => {
                return link.send(&json!({ "type": "heartbeat", "now": now_ms() }))
            }
            _ => {}
        }
        if !device.is_confirmed() {
            bail!("pairing_confirmation_required");
        }
        let response = match self.execute(room, link, &value) {
            Ok(result) => {
                json!({ "type": "response", "id": value.get("id"), "ok": true, "result": result })
            }
            Err(error) => {
                let mut response =
                    json!({ "type": "response", "ok": false, "error": error.to_string() });
                if let Some(id) = value.get("id") {
                    response["id"] = id.clone();
                }
                response
            }
        };
        link.send(&response)
    }

    /// hello: 相互認証して暗号チャネルを張る。未使用の QR なら、その秘密をここで消費し、復帰用の
    /// 新しい鍵を暗号チャネルの中だけで渡す。
    fn greet(
        self: &Arc<Self>,
        link: &Arc<Link>,
        generation: u64,
        device: &Device,
        hello: &Value,
    ) -> Result<()> {
        let room = link.room.as_str();
        if !device.paired && device.expired(now_ms()) {
            bail!("pairing_expired");
        }
        let accepted = channel::accept(device.secret.as_deref().unwrap_or(""), room, hello)?;
        link.authenticate(generation, accepted.channel, &accepted.welcome)?;
        if device.paired {
            self.seen(room)?;
            return link.send(&json!({ "type": "ready", "name": self.config.name }));
        }
        let rotated = random(32)?;
        let now = now_ms();
        self.update_device(room, |device| {
            device.secret = Some(rotated.clone());
            device.paired = true;
            device.confirmed = Some(false);
            device.paired_at = Some(now);
            device.last_seen = Some(now);
        });
        self.persist()?;
        self.update_wake_lock();
        link.send(
            &json!({ "type": "paired", "secret": rotated, "name": self.config.name, "room": room }),
        )?;
        self.renew();
        Ok(())
    }

    /// 新しい端末の登録を知らせる。Mac には GUI のトースト、ほかの登録済みのスマホには Push。
    /// 離席中に Mac の前で誰かが QR を発行して繋いでも、手元のスマホで気付けるように。
    /// どちらも届かなくても登録そのものは止めない（知らせは補助）。
    fn announce_new_device(&self, room: &str) -> Result<()> {
        let model = self.device(room)?.model;
        if let Err(error) = self
            .services
            .gui("remote_device_added", json!({ "model": model }))
        {
            eprintln!("New device notice (GUI): {error}");
        }
        let others: Vec<String> = lock(&self.devices)
            .iter()
            .filter(|other| {
                other.room != room
                    && !other.is_revoked()
                    && other.is_confirmed()
                    && other.subscription.is_some()
            })
            .map(|other| other.room.clone())
            .collect();
        for other in others {
            self.push(&other, "device_added")?;
        }
        Ok(())
    }

    /// 認証済みのやり取りがあった時刻を記録する（設定画面の「最終接続」）。
    fn seen(&self, room: &str) -> Result<()> {
        let now = now_ms();
        self.update_device(room, |device| device.last_seen = Some(now));
        {
            let mut persisted = lock(&self.seen_persisted);
            if now - persisted.get(room).copied().unwrap_or(0) < SEEN_PERSIST_INTERVAL {
                return Ok(());
            }
            persisted.insert(room.to_owned(), now);
        }
        self.persist()
    }

    /// 設定画面に出す一覧。接続中 = 認証済みの経路が開いていて、ペアリングの確認まで済んでいる。
    pub(crate) fn describe(&self) -> Vec<DeviceSummary> {
        let online: HashSet<String> = lock(&self.links)
            .iter()
            .filter(|(_, link)| link.is_online())
            .map(|(room, _)| room.clone())
            .collect();
        let devices = lock(&self.devices).clone();
        describe_devices(
            &devices,
            |device| device.is_confirmed() && online.contains(&device.room),
            now_ms(),
        )
    }

    /// 管理用の口の `status`。
    pub(crate) fn status(&self) -> Value {
        let devices: Vec<Value> = lock(&self.devices)
            .iter()
            .filter(|device| !device.is_revoked())
            .map(|device| {
                let mut summary =
                    json!({ "id": device.room, "name": device.name, "projects": device.tasks });
                if let Some(confirmed) = device.confirmed {
                    summary["paired"] = Value::Bool(confirmed);
                }
                summary
            })
            .collect();
        json!({
            "pid": std::process::id(),
            "online": lock(&self.snapshot).is_some(),
            "origin": self.config.origin,
            "keeps_awake": self.keeps_awake(),
            "on_ac_power": lock(&self.power).on_ac,
            "sleeps_on_lid_close": power::has_lid(),
            "devices": devices,
        })
    }

    fn execute(&self, room: &str, link: &Arc<Link>, message: &Value) -> Result<Value> {
        let device = self.device(room)?;
        if device.is_revoked() {
            bail!("device_revoked");
        }
        let snapshot = lock(&self.snapshot).clone();
        validate_command(message, &device.tasks, snapshot.as_ref(), now_ms())?;
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "snapshot" {
            self.send_snapshot(room, link)?;
            return Ok(json!({ "online": lock(&self.snapshot).is_some() }));
        }
        let mut parameters = match message.get("params") {
            Some(Value::Object(params)) => params.clone(),
            _ => Map::new(),
        };
        parameters.insert(
            "expires_at".to_owned(),
            message.get("expires_at").cloned().unwrap_or(Value::Null),
        );
        let parameters = Value::Object(parameters);
        let id = message.get("id").and_then(Value::as_str).unwrap_or("");
        let receipt = format!("{room}:{id}");
        let mutation = MUTATIONS.contains(&method);
        {
            let mut receipts = lock(&self.receipts);
            if let Some(previous) = receipts.get(&receipt) {
                if previous.get("status").and_then(Value::as_str) == Some("done") {
                    return Ok(previous.get("result").cloned().unwrap_or(Value::Null));
                }
                bail!("outcome_unknown_check_history");
            }
            if mutation {
                // IPC 送信前に記録する。クラッシュ後の自動再送で同じ命令を二重実行しない。
                let now = now_ms();
                receipts.insert(receipt.clone(), json!({ "status": "pending", "time": now }));
                let cutoff = (now - RECEIPT_LIFETIME) as f64;
                receipts.retain(|_, value| {
                    value
                        .get("time")
                        .and_then(Value::as_f64)
                        .is_some_and(|time| time > cutoff)
                });
            }
        }
        if mutation {
            self.persist_receipts()?;
        }
        if self.is_revoked(room) {
            bail!("device_revoked");
        }
        let result = self
            .services
            .gui(&format!("remote_{method}"), parameters.clone())?;
        if method == "thread" {
            link.select_thread(parameters, result.clone());
        }
        if mutation {
            lock(&self.receipts).insert(
                receipt,
                json!({ "status": "done", "result": result, "time": now_ms() }),
            );
            self.persist_receipts()?;
        }
        Ok(result)
    }

    fn send_snapshot(&self, room: &str, link: &Link) -> Result<()> {
        let device = self.device(room)?;
        let snapshot = lock(&self.snapshot).clone().map(|snapshot| {
            let mut shared = match snapshot {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            let projects = shared
                .get("projects")
                .and_then(Value::as_array)
                .map(|projects| {
                    projects
                        .iter()
                        .filter(|project| {
                            project
                                .get("id")
                                .and_then(Value::as_str)
                                .is_some_and(|id| device.tasks.iter().any(|task| task == id))
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            shared.insert("projects".to_owned(), Value::Array(projects));
            Value::Object(shared)
        });
        link.send(&json!({
            "type": "snapshot",
            "online": snapshot.is_some(),
            "snapshot": snapshot,
            "name": self.config.name,
            "vapid": self.config.vapid.public_key,
            "push_subscribed": device.subscription.is_some(),
            "now": now_ms(),
        }))
    }

    /// GUI の状態を読み、変わっていれば認証済みの端末へ送り、Push の要否を判断する。
    pub(crate) fn poll(&self) -> Result<()> {
        if self.is_stopped() || self.polling.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let result = self.poll_once();
        self.polling.store(false, Ordering::SeqCst);
        result
    }

    fn poll_once(&self) -> Result<()> {
        // 電源の抜き差しに追従する（中で 30 秒に絞られるので poll ごとに pmset は走らない）。
        self.refresh_power();
        // GUI 不在は通常状態。
        let next = self.services.gui("remote_snapshot", json!({})).ok();
        let changed = {
            let mut snapshot = lock(&self.snapshot);
            let changed = *snapshot != next;
            snapshot.clone_from(&next);
            changed
        };
        let devices: Vec<Device> = lock(&self.devices)
            .iter()
            .filter(|device| !device.is_revoked())
            .cloned()
            .collect();
        for device in devices {
            if let Some(link) = self.link(&device.room) {
                if link.has_channel() && device.is_confirmed() {
                    if changed {
                        self.send_snapshot(&device.room, &link)?;
                    }
                    if let Some(selection) = link.selection() {
                        let current = next.as_ref().and_then(|next| next.get("instance_id"));
                        if next.is_some() && strict_equal(current, selection.get("instance_id")) {
                            let sent = self
                                .services
                                .gui("remote_thread", selection.clone())
                                .and_then(|detail| {
                                    if link.replace_last_thread(&detail) {
                                        link.send(&json!({ "type": "thread",
                                        "task_id": selection.get("task_id"), "detail": detail }))?;
                                    }
                                    Ok(())
                                });
                            if sent.is_err() {
                                link.clear_selection();
                            }
                        }
                    }
                }
            }
            if let Some(snapshot) = next.as_ref() {
                if device.subscription.is_some() {
                    self.maybe_notify(&device.room, snapshot)?;
                }
            }
        }
        Ok(())
    }

    /// 走っていたスレッドが終わったら `done`、承認・質問の待ちが新しく出たら `attention` を Push する。
    fn maybe_notify(&self, room: &str, snapshot: &Value) -> Result<()> {
        let device = self.device(room)?;
        let threads: Vec<&Value> = snapshot
            .get("projects")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|project| {
                project
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| device.tasks.iter().any(|task| task == id))
            })
            .flat_map(|project| {
                project
                    .get("threads")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .collect();
        let key = |thread: &Value| {
            thread
                .get("id")
                .map_or("undefined".to_owned(), Value::to_string)
        };
        // 終わった: 前の poll で走っていて、いまは走っていない（承認・質問待ちでも、切断でもない）。
        // 待ちに入った時は下の attention が知らせる。
        let finished = {
            let mut running = lock(&self.running_threads);
            let was_running = running.remove(room).unwrap_or_default();
            let finished = threads.iter().any(|thread| {
                was_running.contains(&key(thread))
                    && !truthy(thread.get("running"))
                    && !truthy(thread.get("blocked"))
                    && !truthy(thread.get("session_lost"))
            });
            running.insert(
                room.to_owned(),
                threads
                    .iter()
                    .filter(|thread| truthy(thread.get("running")))
                    .map(|thread| key(thread))
                    .collect(),
            );
            finished
        };
        if finished {
            self.push(room, "done")?;
        }
        let pending: Vec<&&Value> = threads
            .iter()
            .filter(|thread| {
                truthy(thread.get("permission_id")) || truthy(thread.get("question_pending"))
            })
            .collect();
        let mut fingerprints: Vec<String> = pending
            .iter()
            .map(|thread| {
                if truthy(thread.get("permission_id")) {
                    javascript_string(thread.get("permission_id"))
                } else if truthy(thread.get("question_id")) {
                    javascript_string(thread.get("question_id"))
                } else {
                    format!("{}:question", javascript_string(thread.get("id")))
                }
            })
            .collect();
        sort_like_javascript(&mut fingerprints);
        let fingerprint = fingerprints.join(",");
        if device.last_notification.as_deref() == Some(fingerprint.as_str()) {
            return Ok(());
        }
        self.update_device(room, |device| device.last_notification = Some(fingerprint));
        self.persist()?;
        if pending.is_empty() {
            return Ok(());
        }
        self.push(room, "attention")
    }

    /// Push を 1 通。本文は種類（`attention` / `done` / `device_added`）だけ — コード・プロジェクト名・
    /// 入力は含めない。送信先も既知の Push サービスへ限定（購読は保存前に検証済み）。
    fn push(&self, room: &str, kind: &str) -> Result<()> {
        let Some(subscription) = self
            .device(room)
            .ok()
            .and_then(|device| device.subscription)
        else {
            return Ok(());
        };
        let payload = json!({ "type": kind }).to_string();
        let vapid = Vapid {
            subject: &self.config.origin,
            public_key: &self.config.vapid.public_key,
            private_key: &self.config.vapid.private_key,
        };
        let Err(failure) = self
            .services
            .push(&subscription, payload.as_bytes(), &vapid)
        else {
            return Ok(());
        };
        match failure {
            PushFailure::Status(status) => {
                if matches!(status, 404 | 410) {
                    self.update_device(room, |device| device.subscription = None);
                    self.persist()?;
                }
                eprintln!("Push delivery failed: {status}");
            }
            PushFailure::Network(error) => eprintln!("Push delivery failed: network ({error:#})"),
        }
        Ok(())
    }

    /// 新しい端末の QR を発行する（部屋を作り、繋いで待つ）。
    pub(crate) fn pair(
        self: &Arc<Self>,
        name: Option<&Value>,
        tasks: Option<&Value>,
    ) -> Result<Value> {
        let snapshot = lock(&self.snapshot)
            .clone()
            .ok_or_else(|| anyhow!("necoder_not_running_or_update_required"))?;
        let projects: Vec<Value> = snapshot
            .get("projects")
            .and_then(Value::as_array)
            .map(|projects| {
                projects
                    .iter()
                    .map(|project| project.get("id").cloned().unwrap_or(Value::Null))
                    .collect()
            })
            .unwrap_or_default();
        let requested = tasks.and_then(Value::as_array).cloned().unwrap_or_default();
        let selected = if requested.is_empty() {
            projects.clone()
        } else {
            requested
        };
        if selected.is_empty()
            || selected.iter().any(|id| {
                !projects
                    .iter()
                    .any(|project| strict_equal(Some(project), Some(id)))
            })
        {
            bail!("open_a_project_first");
        }
        let tasks: Vec<String> = selected
            .iter()
            .map(|id| {
                id.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("open_a_project_first"))
            })
            .collect::<Result<_>>()?;
        let now = now_ms();
        let active = lock(&self.devices)
            .iter()
            .filter(|device| !device.is_revoked() && (device.paired || device.fresh(now)))
            .count();
        if active >= MAX_DEVICES {
            bail!("device_limit_revoke_unused_devices");
        }
        // 資格情報は全部ここでローカル生成する（リレーはハッシュしか持たない＝アカウント不要）。
        // リレーへ示すのは「身元」ではなく、要求されていれば部屋あたりの PoW だけ。
        let device = Device {
            room: random(32)?,
            host_token: Some(random(32)?),
            phone_token: Some(random(32)?),
            secret: Some(random(32)?),
            name: device_name(name),
            tasks,
            paired: false,
            expires: Some(now + PAIRING_LIFETIME),
            ..Device::default()
        };
        let proof = self.prove_work(&device.room)?;
        let url = Url::parse(&self.config.origin)?.join(&format!("/api/rooms/{}", device.room))?;
        let mut headers = vec![("Content-Type", "application/json".to_owned())];
        if let Some(proof) = proof {
            headers.push(("X-Necoder-Pow", proof));
        }
        let body = json!({ "host": device.host_token, "phone": device.phone_token }).to_string();
        let response = self
            .services
            .fetch(&net::Request {
                method: "POST",
                url: &url,
                headers,
                body: body.into_bytes(),
                timeout: RELAY_TIMEOUT,
            })
            .map_err(|error| anyhow!("fetch failed: {error:#}"))?;
        if !response.ok() {
            bail!("room_create_{}", response.status);
        }
        lock(&self.devices).push(device.clone());
        self.persist()?;
        self.connect(&device.room);
        let expires = device.expires.unwrap_or(now + PAIRING_LIFETIME);
        let fragment = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("room", &device.room)
            .append_pair("token", device.phone_token.as_deref().unwrap_or(""))
            .append_pair("secret", device.secret.as_deref().unwrap_or(""))
            .append_pair("expires", &expires.to_string())
            .finish();
        Ok(
            json!({ "url": format!("{}/#{fragment}", self.config.origin), "expires": expires, "tasks": device.tasks }),
        )
    }

    /// リレーが要求する PoW を解く（difficulty 0 = 無効なら None）。難易度はリレー側の `POW_DIFFICULTY` を
    /// 上げるだけで効くので、ホストを配り直さずに濫用へ対応できる。到達不能・不正応答は「要求なし」に倒す
    /// （部屋作成の失敗として POST 側で拾う）。
    pub(crate) fn prove_work(&self, room: &str) -> Result<Option<String>> {
        let health = Url::parse(&self.config.origin)
            .and_then(|origin| origin.join("/api/health"))
            .ok()
            .and_then(|url| {
                self.services
                    .fetch(&net::Request {
                        method: "GET",
                        url: &url,
                        headers: Vec::new(),
                        body: Vec::new(),
                        timeout: RELAY_TIMEOUT,
                    })
                    .ok()
            })
            .filter(net::Response::ok)
            .and_then(|response| serde_json::from_slice::<Value>(&response.body).ok());
        let bits = javascript_number(health.as_ref().and_then(|health| health.get("difficulty")));
        if !bits.is_finite() || bits.fract() != 0.0 || bits <= 0.0 {
            return Ok(None);
        }
        if bits > MAX_DIFFICULTY {
            bail!("proof_of_work_too_hard");
        }
        let bits = bits as u32;
        for _ in 0..=MAX_PROOF_ATTEMPTS {
            let nonce = random(8)?;
            if leading_zero_bits(&Sha256::digest(
                format!("necoder-room|{room}|{nonce}").as_bytes(),
            )) >= bits
            {
                return Ok(Some(nonce));
            }
        }
        bail!("proof_of_work_too_hard")
    }

    /// ペアリング済みの部屋の期限（30 日）を延ばす。期限切れ（410）は再ペアリングが要る。
    pub(crate) fn renew(&self) {
        let targets: Vec<(String, String, String)> = lock(&self.devices)
            .iter()
            .filter(|device| device.paired && !device.is_revoked())
            .filter_map(|device| {
                Some((
                    device.room.clone(),
                    device.host_token.clone()?,
                    device.name.clone(),
                ))
            })
            .collect();
        for (room, token, name) in targets {
            let Ok(url) = Url::parse(&self.config.origin)
                .and_then(|origin| origin.join(&format!("/api/rooms/{room}")))
            else {
                continue;
            };
            let request = net::Request {
                method: "PATCH",
                url: &url,
                headers: vec![("Authorization", format!("Bearer {token}"))],
                body: Vec::new(),
                timeout: RELAY_TIMEOUT,
            };
            if self
                .services
                .fetch(&request)
                .is_ok_and(|response| response.status == 410)
            {
                eprintln!("Room expired; pair this device again: {name}");
            }
        }
    }

    /// 端末を失効させる。ローカルの失効はネット不通でも完了する（再起動してもこの端末は認証されない）。
    pub(crate) fn revoke(&self, room: &str) -> Result<Value> {
        let token = {
            let mut devices = lock(&self.devices);
            let device = devices
                .iter_mut()
                .find(|device| device.room == room)
                .ok_or_else(|| anyhow!("device_not_found"))?;
            device.revoked = Some(true);
            device.secret = None;
            device.subscription = None;
            device.host_token.clone()
        };
        self.persist()?;
        self.update_wake_lock();
        if let Some(link) = self.link(room) {
            link.reset();
            link.close(4003, "revoked");
        }
        let deleted = match (
            token,
            Url::parse(&self.config.origin)
                .and_then(|origin| origin.join(&format!("/api/rooms/{room}"))),
        ) {
            (Some(token), Ok(url)) => self
                .services
                .fetch(&net::Request {
                    method: "DELETE",
                    url: &url,
                    headers: vec![("Authorization", format!("Bearer {token}"))],
                    body: Vec::new(),
                    timeout: RELAY_TIMEOUT,
                })
                .is_ok_and(|response| response.ok()),
            _ => false,
        };
        Ok(json!({ "revoked": true, "relay_deleted": deleted }))
    }

    /// **ペアリング済みの端末が 1 台でもある間、Mac を idle sleep させない。**
    ///
    /// 外から繋ぐのが目的なので、「繋がっている間だけ」では意味が無い（寝てしまうと外から起こす手段が無い）。
    /// `ne remote stop` / 全端末の revoke で解除される。**電池駆動の間は掴まない**（ノートを鞄の中で
    /// 起こし続けて電池を溶かさないため）。電源に挿し直せば 30 秒以内に掴み直す。
    /// **ノート PC の蓋を閉じるスリープは止まらない**（assertion の対象外・`has_lid` で申告する）。mac 専用。
    pub(crate) fn update_wake_lock(&self) {
        if !cfg!(target_os = "macos") || self.config.keep_awake == Some(Value::Bool(false)) {
            return;
        }
        let on_ac = lock(&self.power).on_ac;
        let paired = lock(&self.devices)
            .iter()
            .any(|device| device.paired && !device.is_revoked());
        let wanted = !self.is_stopped() && on_ac && paired;
        let mut wake_lock = lock(&self.wake_lock);
        if wanted == wake_lock.is_some() {
            return;
        }
        if !wanted {
            *wake_lock = None;
            return;
        }
        match WakeLock::hold() {
            Ok(held) => *wake_lock = Some(held),
            Err(error) => eprintln!("Keep awake unavailable: {error}"),
        }
    }

    /// 電源の状態を見直して wake lock を張り直す（poll から呼ばれる・30 秒に 1 回だけ実測）。
    fn refresh_power(&self) {
        let now = now_ms();
        {
            let mut power = lock(&self.power);
            if now - power.checked_at < POWER_CHECK_INTERVAL {
                return;
            }
            power.checked_at = now;
        }
        let on_ac = self.services.on_ac_power();
        lock(&self.power).on_ac = on_ac;
        self.update_wake_lock();
    }

    /// idle sleep を実際に止めているか（`ne remote status` の表示用）。
    pub(crate) fn keeps_awake(&self) -> bool {
        lock(&self.wake_lock).is_some()
    }
}

/// `String(name || 'Phone').slice(0, 80)`（UTF-16 で 80 単位まで・サロゲートの途中では切らない）。
fn device_name(name: Option<&Value>) -> String {
    let name = if truthy(name) {
        javascript_string(name)
    } else {
        "Phone".to_owned()
    };
    let mut units = 0;
    name.chars()
        .take_while(|character| {
            units += character.len_utf16();
            units <= 80
        })
        .collect()
}

#[cfg(test)]
mod tests;
