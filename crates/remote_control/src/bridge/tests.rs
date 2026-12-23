//! 旧 `relay/test/bridge.test.mjs` の移植と、暗号チャネルを本物で通した受け答えの試験。

use super::*;
use crate::channel::phone;
use std::sync::atomic::AtomicUsize;
use std::sync::Weak;

type GuiHandler = Box<dyn FnMut(&str, &Value) -> Result<Value> + Send>;
type FetchHandler = Box<dyn FnMut(&str, &str) -> Result<net::Response> + Send>;
type ReceiptHandler = Box<dyn FnMut() -> Result<()> + Send>;

/// 外への口の偽物（呼ばれた回数と中身を記録する）。
struct Fake {
    gui: Mutex<GuiHandler>,
    gui_calls: Mutex<Vec<(String, Value)>>,
    device_saves: AtomicUsize,
    receipt_saves: AtomicUsize,
    on_receipts: Mutex<ReceiptHandler>,
    power: Mutex<bool>,
    power_reads: AtomicUsize,
    fetch: Mutex<FetchHandler>,
    pushes: Mutex<Vec<(Value, String)>>,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Arc::new(Fake {
            gui: Mutex::new(Box::new(|_, _| Ok(Value::Null))),
            gui_calls: Mutex::new(Vec::new()),
            device_saves: AtomicUsize::new(0),
            receipt_saves: AtomicUsize::new(0),
            on_receipts: Mutex::new(Box::new(|| Ok(()))),
            power: Mutex::new(true),
            power_reads: AtomicUsize::new(0),
            fetch: Mutex::new(Box::new(|_, _| {
                Ok(net::Response {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            })),
            pushes: Mutex::new(Vec::new()),
        })
    }

    fn on_gui(&self, handler: impl FnMut(&str, &Value) -> Result<Value> + Send + 'static) {
        *lock(&self.gui) = Box::new(handler);
    }

    fn on_receipts(&self, handler: impl FnMut() -> Result<()> + Send + 'static) {
        *lock(&self.on_receipts) = Box::new(handler);
    }

    fn on_fetch(&self, handler: impl FnMut(&str, &str) -> Result<net::Response> + Send + 'static) {
        *lock(&self.fetch) = Box::new(handler);
    }

    fn pushed(&self) -> Vec<String> {
        lock(&self.pushes)
            .iter()
            .map(|(_, kind)| kind.clone())
            .collect()
    }
}

impl Services for Fake {
    fn gui(&self, method: &str, params: Value) -> Result<Value> {
        lock(&self.gui_calls).push((method.to_owned(), params.clone()));
        (lock(&self.gui))(method, &params)
    }

    fn save_devices(&self, _devices: &[Device]) -> Result<()> {
        self.device_saves.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn save_receipts(&self, _receipts: &Map<String, Value>) -> Result<()> {
        self.receipt_saves.fetch_add(1, Ordering::SeqCst);
        (lock(&self.on_receipts))()
    }

    fn load_receipts(&self) -> Result<Map<String, Value>> {
        Ok(Map::new())
    }

    fn on_ac_power(&self) -> bool {
        self.power_reads.fetch_add(1, Ordering::SeqCst);
        *lock(&self.power)
    }

    fn fetch(&self, request: &net::Request<'_>) -> Result<net::Response> {
        (lock(&self.fetch))(request.method, request.url.path())
    }

    fn push(
        &self,
        subscription: &Value,
        payload: &[u8],
        _vapid: &Vapid<'_>,
    ) -> Result<(), PushFailure> {
        let kind = serde_json::from_slice::<Value>(payload)
            .ok()
            .and_then(|payload| payload["type"].as_str().map(str::to_owned))
            .unwrap_or_default();
        lock(&self.pushes).push((subscription.clone(), kind));
        Ok(())
    }

    fn websocket(
        &self,
        _url: &Url,
        _token: &str,
        _max_payload: usize,
        _timeout: Duration,
    ) -> Result<tungstenite::WebSocket<net::Stream>> {
        bail!("no network in tests")
    }
}

fn config(origin: &str) -> Config {
    Config {
        origin: origin.to_owned(),
        name: Some("Test Mac".to_owned()),
        admin_token: None,
        vapid: VapidKeys {
            public_key: "key".to_owned(),
            private_key: "secret".to_owned(),
            extra: Map::new(),
        },
        keep_awake: None,
        extra: Map::new(),
    }
}

fn secret() -> String {
    random(32).expect("random")
}

fn device(tasks: &[&str]) -> Device {
    Device {
        room: secret(),
        host_token: Some(secret()),
        name: "Phone".to_owned(),
        tasks: tasks.iter().map(|task| (*task).to_owned()).collect(),
        ..Device::default()
    }
}

fn bridge_with(fake: &Arc<Fake>, config: Config, devices: Vec<Device>) -> Arc<Bridge> {
    let services: Arc<dyn Services> = fake.clone();
    Arc::new(Bridge::new(config, devices, services))
}

fn command() -> Value {
    json!({ "type": "request", "id": secret(), "method": "send_message", "expires_at": now_ms() + 25_000,
        "params": { "instance_id": "instance-a", "task_id": "project-a", "thread_id": "thread-a", "message": "test" } })
}

fn message(result: Result<Value>) -> String {
    result
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default()
}

#[test]
fn validates_scope_sharing_expiry_and_gui_generation() {
    let tasks = vec!["project-a".to_owned()];
    let snapshot = json!({ "instance_id": "instance-a" });
    let base = command();
    validate_command(&base, &tasks, Some(&snapshot), now_ms()).expect("valid");
    let changes = [
        json!({ "method": "shell" }),
        json!({ "expires_at": 0 }),
        json!({ "expires_at": now_ms() + 120_000 }),
        json!({ "params": { "instance_id": "instance-a", "task_id": "project-b" } }),
        json!({ "params": { "instance_id": "old", "task_id": "project-a" } }),
    ];
    for change in changes {
        let mut changed = base.clone();
        for (key, value) in change.as_object().expect("object") {
            changed[key] = value.clone();
        }
        assert!(
            validate_command(&changed, &tasks, Some(&snapshot), now_ms()).is_err(),
            "{changed} を通した"
        );
    }
    // GUI が居なければ、snapshot 以外は断る。
    assert_eq!(
        message(validate_command(&base, &tasks, None, now_ms()).map(|()| Value::Null)),
        "host_state_changed"
    );
}

#[test]
fn records_the_receipt_before_ipc_and_runs_a_command_once() {
    let fake = Fake::new();
    let saved = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let (saved_in_gui, calls_in_gui) = (saved.clone(), calls.clone());
    let fake_for_gui = fake.clone();
    fake.on_gui(move |_, _| {
        assert!(
            fake_for_gui.receipt_saves.load(Ordering::SeqCst) > 0,
            "受付記録より先に IPC へ送った"
        );
        saved_in_gui.store(1, Ordering::SeqCst);
        calls_in_gui.fetch_add(1, Ordering::SeqCst);
        Ok(json!({ "accepted": true }))
    });
    let shared = device(&["project-a"]);
    let room = shared.room.clone();
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![shared]);
    *lock(&bridge.snapshot) = Some(json!({ "instance_id": "instance-a" }));
    let link = Arc::new(Link::new(room.clone()));
    let request = command();
    assert_eq!(
        bridge.execute(&room, &link, &request).expect("first"),
        json!({ "accepted": true })
    );
    assert_eq!(
        bridge.execute(&room, &link, &request).expect("second"),
        json!({ "accepted": true })
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(saved.load(Ordering::SeqCst), 1);
}

#[test]
fn never_reruns_unknown_outcomes_failed_receipts_or_revoked_devices() {
    let fake = Fake::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    fake.on_gui(move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        bail!("timeout")
    });
    let shared = device(&["project-a"]);
    let room = shared.room.clone();
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![shared]);
    *lock(&bridge.snapshot) = Some(json!({ "instance_id": "instance-a" }));
    let link = Arc::new(Link::new(room.clone()));
    let request = command();
    assert!(message(bridge.execute(&room, &link, &request)).contains("timeout"));
    assert!(message(bridge.execute(&room, &link, &request)).contains("outcome_unknown"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    fake.on_receipts(|| bail!("disk_full"));
    assert!(message(bridge.execute(&room, &link, &command())).contains("disk_full"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    bridge.update_device(&room, |device| device.revoked = Some(true));
    assert!(message(bridge.execute(&room, &link, &command())).contains("revoked"));
    assert!(message(
        bridge
            .receive(&link, 0, &json!({ "type": "hello" }))
            .map(|()| Value::Null)
    )
    .contains("revoked"));
}

#[test]
fn a_device_revoked_while_recording_never_reaches_ipc() {
    let fake = Fake::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    fake.on_gui(move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(Value::Null)
    });
    let shared = device(&["project-a"]);
    let room = shared.room.clone();
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![shared]);
    *lock(&bridge.snapshot) = Some(json!({ "instance_id": "instance-a" }));
    let weak: Weak<Bridge> = Arc::downgrade(&bridge);
    let revoked_room = room.clone();
    fake.on_receipts(move || {
        if let Some(bridge) = weak.upgrade() {
            bridge.update_device(&revoked_room, |device| device.revoked = Some(true));
        }
        Ok(())
    });
    let link = Arc::new(Link::new(room.clone()));
    assert!(message(bridge.execute(&room, &link, &command())).contains("revoked"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn push_subscriptions_are_limited_to_known_services() {
    let subscription = json!({ "endpoint": "https://web.push.apple.com/abc",
        "keys": { "p256dh": "a".repeat(87), "auth": "b".repeat(22) } });
    assert!(valid_subscription(&subscription));
    for endpoint in [
        "http://web.push.apple.com/a",
        "https://127.0.0.1/a",
        "https://push.apple.com.evil.test/a",
        "https://user@fcm.googleapis.com/a",
        "https://fcm.googleapis.com:444/a",
    ] {
        let mut changed = subscription.clone();
        changed["endpoint"] = json!(endpoint);
        assert!(!valid_subscription(&changed), "{endpoint} を通した");
    }
    let mut short = subscription.clone();
    short["keys"]["auth"] = json!("b".repeat(21));
    assert!(!valid_subscription(&short));
}

#[test]
fn proof_of_work_follows_the_relay_difficulty() {
    let fake = Fake::new();
    let bridge = bridge_with(&fake, config("http://relay.test"), Vec::new());
    let room = secret();
    let health = |difficulty: Value| {
        move |_: &str, _: &str| {
            Ok(net::Response {
                status: 200,
                body: json!({ "version": 1, "difficulty": difficulty })
                    .to_string()
                    .into_bytes(),
            })
        }
    };
    // difficulty 0（既定）は計算せず素通り。
    fake.on_fetch(health(json!(0)));
    assert_eq!(bridge.prove_work(&room).expect("off"), None);
    // リレーが到達不能でも pair を止めない（部屋作成の失敗として POST 側で出る）。
    fake.on_fetch(|_, _| bail!("offline"));
    assert_eq!(bridge.prove_work(&room).expect("offline"), None);
    // 要求されたら、Worker の provenWork と同じ「先頭ゼロ bit」を満たす nonce を返す。
    fake.on_fetch(health(json!(8)));
    let nonce = bridge.prove_work(&room).expect("solve").expect("nonce");
    assert!(
        nonce.len() <= 64
            && nonce
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    );
    assert!(
        leading_zero_bits(&Sha256::digest(
            format!("necoder-room|{room}|{nonce}").as_bytes()
        )) >= 8
    );
    // 天井を超える難易度は解こうとせず即座に諦める。
    fake.on_fetch(health(json!(64)));
    assert_eq!(
        message(bridge.prove_work(&room).map(|_| Value::Null)),
        "proof_of_work_too_hard"
    );
    // 数字の文字列も JavaScript の Number と同じく読む。
    fake.on_fetch(health(json!("1")));
    assert!(bridge.prove_work(&room).expect("string").is_some());
}

#[test]
fn counts_leading_zero_bits_like_the_worker() {
    assert_eq!(leading_zero_bits(&[0xff]), 0);
    assert_eq!(leading_zero_bits(&[0x7f]), 1);
    assert_eq!(leading_zero_bits(&[0x01]), 7);
    assert_eq!(leading_zero_bits(&[0x00, 0x80]), 8);
    assert_eq!(leading_zero_bits(&[0x00, 0x00]), 16);
    let vectors: Value =
        serde_json::from_str(include_str!("../../testdata/vectors.json")).expect("vectors");
    let room = vectors["proof_of_work"]["room"].as_str().expect("room");
    for case in vectors["proof_of_work"]["cases"].as_array().expect("cases") {
        let nonce = case["nonce"].as_str().expect("nonce");
        let digest = Sha256::digest(format!("necoder-room|{room}|{nonce}").as_bytes());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, case["digest"].as_str().expect("digest"));
        assert_eq!(
            u64::from(leading_zero_bits(&digest)),
            case["bits"].as_u64().expect("bits")
        );
    }
}

/// ペアリング済みの端末（スリープの抑止の試験だけが使う・mac 専用）。
#[cfg(target_os = "macos")]
fn paired() -> Device {
    Device {
        paired: true,
        ..device(&[])
    }
}

#[cfg(target_os = "macos")]
#[test]
fn keeps_the_mac_awake_only_while_a_paired_device_exists() {
    let fake = Fake::new();
    // 未ペア（QR を出しただけ）では掴まない — 使われないまま Mac が起き続けるのを避ける。
    let idle = bridge_with(&fake, config("http://relay.test"), vec![device(&[])]);
    idle.update_wake_lock();
    assert!(!idle.keeps_awake());
    // revoke 済みも数えない。
    let revoked = bridge_with(
        &fake,
        config("http://relay.test"),
        vec![Device {
            revoked: Some(true),
            ..paired()
        }],
    );
    revoked.update_wake_lock();
    assert!(!revoked.keeps_awake());
    // 明示的に切っていれば掴まない。
    let mut disabled_config = config("http://relay.test");
    disabled_config.keep_awake = Some(Value::Bool(false));
    let disabled = bridge_with(&fake, disabled_config, vec![paired()]);
    disabled.update_wake_lock();
    assert!(!disabled.keeps_awake());
    // ペアリング済みが 1 台あれば掴み、stop で放す。
    let live = bridge_with(&fake, config("http://relay.test"), vec![paired()]);
    live.update_wake_lock();
    let first = lock(&live.wake_lock)
        .as_ref()
        .map(WakeLock::id)
        .expect("caffeinate");
    live.update_wake_lock(); // 冪等（二重に起こさない）
    assert_eq!(
        lock(&live.wake_lock).as_ref().map(WakeLock::id),
        Some(first)
    );
    live.stop();
    assert!(!live.keeps_awake());
}

#[cfg(target_os = "macos")]
#[test]
fn releases_the_wake_lock_on_battery_and_takes_it_back_on_ac() {
    let fake = Fake::new();
    *lock(&fake.power) = false;
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![paired()]);
    // 電池のうちはペアリング済みでも掴まない。
    bridge.refresh_power();
    assert!(!bridge.keeps_awake());
    // 挿し直したら掴む（30 秒の絞りがあるので計測時刻を戻してから見る）。
    *lock(&fake.power) = true;
    lock(&bridge.power).checked_at = 0;
    bridge.refresh_power();
    assert!(bridge.keeps_awake());
    // 抜いたら放す。
    *lock(&fake.power) = false;
    lock(&bridge.power).checked_at = 0;
    bridge.refresh_power();
    assert!(!bridge.keeps_awake());
    bridge.stop();
}

#[test]
fn measures_power_at_most_every_30_seconds() {
    let fake = Fake::new();
    let bridge = bridge_with(&fake, config("http://relay.test"), Vec::new());
    bridge.refresh_power();
    bridge.refresh_power();
    bridge.refresh_power();
    assert_eq!(fake.power_reads.load(Ordering::SeqCst), 1);
    lock(&bridge.power).checked_at = 0;
    bridge.refresh_power();
    assert_eq!(fake.power_reads.load(Ordering::SeqCst), 2);
    bridge.stop();
}

#[test]
fn pushes_done_once_when_a_running_thread_finishes_and_attention_for_waits() {
    let fake = Fake::new();
    let subscribed = Device {
        subscription: Some(json!({ "endpoint": "https://web.push.apple.com/abc" })),
        ..device(&["project-a"])
    };
    let room = subscribed.room.clone();
    let other = Device {
        subscription: subscribed.subscription.clone(),
        ..device(&["project-a"])
    };
    let other_room = other.room.clone();
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![subscribed, other]);
    let snapshot = |thread: Value| {
        json!({ "projects": [{ "id": "project-a", "threads": [thread] },
            { "id": "project-b", "threads": [{ "id": "other", "running": false }] }] })
    };
    let notify = |thread: Value| {
        bridge
            .maybe_notify(&room, &snapshot(thread))
            .expect("notify")
    };
    notify(json!({ "id": "t", "running": true }));
    notify(json!({ "id": "t", "running": true }));
    assert_eq!(
        fake.pushed(),
        Vec::<String>::new(),
        "走っている間は知らせない"
    );
    notify(json!({ "id": "t", "running": false }));
    notify(json!({ "id": "t", "running": false }));
    assert_eq!(fake.pushed(), ["done"], "終わった時に 1 回だけ");
    // 質問で止まった＝完了ではなく attention。答えて走り、終われば done。
    notify(json!({ "id": "t", "running": true }));
    notify(json!({ "id": "t", "running": true, "blocked": true, "question_pending": true }));
    notify(json!({ "id": "t", "running": false, "blocked": true, "question_pending": true }));
    assert_eq!(fake.pushed(), ["done", "attention"]);
    notify(json!({ "id": "t", "running": true }));
    notify(json!({ "id": "t", "running": false, "session_lost": true }));
    assert_eq!(
        fake.pushed(),
        ["done", "attention"],
        "切断は完了として知らせない"
    );
    // 共有していないプロジェクトのスレッドは見ない。
    let unshared = |running: bool| json!({ "projects": [{ "id": "project-b", "threads": [{ "id": "x", "running": running }] }] });
    bridge
        .maybe_notify(&other_room, &unshared(true))
        .expect("notify");
    bridge
        .maybe_notify(&other_room, &unshared(false))
        .expect("notify");
    assert_eq!(fake.pushed(), ["done", "attention"]);
}

#[test]
fn lists_devices_without_revoked_or_expired_codes() {
    let now = 10_000;
    let entry = |room: &str, paired: bool| Device {
        room: room.to_owned(),
        name: "Phone".to_owned(),
        tasks: vec!["a".to_owned()],
        paired,
        confirmed: paired.then_some(true),
        ..Device::default()
    };
    let devices = vec![
        Device {
            paired_at: Some(1),
            last_seen: Some(2),
            model: Some("iPhone".to_owned()),
            ..entry("online", true)
        },
        entry("offline", true),
        Device {
            expires: Some(now + 1),
            ..entry("waiting", false)
        },
        Device {
            expires: Some(now - 1),
            ..entry("expired", false)
        },
        Device {
            revoked: Some(true),
            ..entry("revoked", true)
        },
    ];
    let listed = describe_devices(&devices, |device| device.room == "online", now);
    let statuses: Vec<(&str, &str)> = listed
        .iter()
        .map(|device| (device.id.as_str(), device.status))
        .collect();
    assert_eq!(
        statuses,
        [
            ("online", "online"),
            ("offline", "offline"),
            ("waiting", "waiting")
        ]
    );
    assert_eq!(listed[0].model.as_deref(), Some("iPhone"));
    assert_eq!(listed[1].model, None);
    assert_eq!(listed[2].expires, Some(now + 1));
    assert_eq!(
        serde_json::to_value(&listed[0]).expect("json"),
        json!({ "id": "online", "name": "Phone", "model": "iPhone", "status": "online",
            "paired_at": 1, "last_seen": 2, "expires": null, "projects": ["a"] })
    );
}

/// スマホを演じる: 本物の握手で暗号チャネルを張り、ホストが送った物を開ける。
struct Phone {
    channel: Option<channel::Channel>,
    outbox: crate::link::TestOutbox,
    generation: u64,
    /// welcome と一緒に届いた封じたフレーム（まだ開けていない物）。
    pending: Vec<String>,
}

impl Phone {
    fn connect(bridge: &Arc<Bridge>, link: &Arc<Link>, secret: &str) -> Phone {
        let (generation, outbox) = link.attach_for_test();
        let mut phone = Phone {
            channel: None,
            outbox,
            generation,
            pending: Vec::new(),
        };
        let initiation = phone::initiate(secret, &link.room).expect("initiate");
        bridge
            .receive(link, generation, &initiation.hello)
            .expect("hello");
        let sent = phone.outbox.drain();
        let welcome: Value = serde_json::from_str(&sent[0]).expect("welcome");
        phone.channel =
            Some(phone::finish(secret, &link.room, &initiation, &welcome).expect("finish"));
        phone.pending = sent[1..].to_vec();
        phone
    }

    /// ホストから届いた封じたフレームを開ける。
    fn received(&mut self) -> Vec<Value> {
        let mut frames = std::mem::take(&mut self.pending);
        frames.extend(self.outbox.drain());
        frames
            .iter()
            .map(|text| {
                if let Some(code) = text.strip_prefix("close:") {
                    return json!({ "closed": code });
                }
                let frame: Value = serde_json::from_str(text).expect("frame");
                self.channel
                    .as_mut()
                    .expect("channel")
                    .open(&frame)
                    .expect("open")
            })
            .collect()
    }

    fn seal(&mut self, value: Value) -> Value {
        serde_json::to_value(
            self.channel
                .as_mut()
                .expect("channel")
                .seal(&value)
                .expect("seal"),
        )
        .expect("frame")
    }
}

#[test]
fn accepts_only_known_device_models_and_thins_out_last_seen_saves() {
    let fake = Fake::new();
    let phone_device = Device {
        secret: Some(secret()),
        paired: true,
        ..device(&[])
    };
    let (room, key) = (
        phone_device.room.clone(),
        phone_device.secret.clone().expect("secret"),
    );
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![phone_device]);
    let link = Arc::new(Link::new(room.clone()));
    let mut phone = Phone::connect(&bridge, &link, &key);
    let saves_after_hello = fake.device_saves.load(Ordering::SeqCst);
    assert_eq!(saves_after_hello, 1, "hello の lastSeen を 1 回保存する");
    let frame = phone.seal(json!({ "type": "confirm", "model": "<script>" }));
    bridge
        .receive(&link, phone.generation, &frame)
        .expect("confirm");
    assert_eq!(bridge.device(&room).expect("device").model, None);
    let frame = phone.seal(json!({ "type": "confirm", "model": "Android" }));
    bridge
        .receive(&link, phone.generation, &frame)
        .expect("confirm");
    let saved = bridge.device(&room).expect("device");
    assert_eq!(saved.model.as_deref(), Some("Android"));
    assert!(saved.last_seen.is_some_and(|seen| seen > 0));
    // lastSeen は間引かれ、続く確認は確認そのものの保存だけ。
    assert_eq!(fake.device_saves.load(Ordering::SeqCst), 3);
    let received = phone.received();
    assert_eq!(received[0]["type"], "ready");
    assert!(received[1..]
        .iter()
        .all(|value| value["type"] == "snapshot"));
}

#[test]
fn announces_a_new_device_once_to_the_mac_and_to_other_phones() {
    let fake = Fake::new();
    let fresh = Device {
        secret: Some(secret()),
        paired: true,
        ..device(&[])
    };
    let subscription = json!({ "endpoint": "https://web.push.apple.com/mine" });
    let mine = Device {
        paired: true,
        confirmed: Some(true),
        subscription: Some(subscription.clone()),
        ..device(&[])
    };
    let revoked = Device {
        revoked: Some(true),
        ..mine.clone()
    };
    let revoked = Device {
        room: secret(),
        ..revoked
    };
    let unconfirmed = Device {
        paired: true,
        subscription: Some(json!({ "endpoint": "https://web.push.apple.com/u" })),
        ..device(&[])
    };
    let (room, key) = (fresh.room.clone(), fresh.secret.clone().expect("secret"));
    let bridge = bridge_with(
        &fake,
        config("http://relay.test"),
        vec![fresh, mine, revoked, unconfirmed],
    );
    let link = Arc::new(Link::new(room.clone()));
    let mut phone = Phone::connect(&bridge, &link, &key);
    for _ in 0..2 {
        // 再接続のたびに来る確認では知らせない。
        let frame = phone.seal(json!({ "type": "confirm", "model": "Android" }));
        bridge
            .receive(&link, phone.generation, &frame)
            .expect("confirm");
    }
    let notices: Vec<(String, Value)> = lock(&fake.gui_calls)
        .iter()
        .filter(|(method, _)| method == "remote_device_added")
        .cloned()
        .collect();
    assert_eq!(
        notices,
        [(
            "remote_device_added".to_owned(),
            json!({ "model": "Android" })
        )]
    );
    let pushes = lock(&fake.pushes).clone();
    assert_eq!(pushes, [(subscription, "device_added".to_owned())]);
}

#[test]
fn registration_continues_when_the_gui_notice_fails() {
    let fake = Fake::new();
    fake.on_gui(|_, _| bail!("ENOENT"));
    let fresh = Device {
        secret: Some(secret()),
        paired: true,
        ..device(&[])
    };
    let (room, key) = (fresh.room.clone(), fresh.secret.clone().expect("secret"));
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![fresh]);
    let link = Arc::new(Link::new(room.clone()));
    let mut phone = Phone::connect(&bridge, &link, &key);
    let frame = phone.seal(json!({ "type": "confirm" }));
    bridge
        .receive(&link, phone.generation, &frame)
        .expect("confirm");
    assert!(bridge.device(&room).expect("device").is_confirmed());
}

/// QR の秘密で握手 → 新しい長期鍵へ置き換え → 確認 → 命令 → 応答、を本物の暗号で通す。
#[test]
fn pairs_with_the_qr_secret_rotates_it_and_answers_requests() {
    let fake = Fake::new();
    fake.on_gui(|method, params| match method {
        "remote_send_message" => {
            assert_eq!(params["message"], "スマホから");
            assert!(params["expires_at"].is_number(), "期限を GUI へ渡す");
            Ok(json!({ "accepted": true }))
        }
        _ => Ok(Value::Null),
    });
    let qr = Device {
        secret: Some(secret()),
        expires: Some(now_ms() + PAIRING_LIFETIME),
        ..device(&["project-a"])
    };
    let (room, qr_secret) = (qr.room.clone(), qr.secret.clone().expect("secret"));
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![qr]);
    *lock(&bridge.snapshot) = Some(json!({ "instance_id": "instance-a",
        "projects": [{ "id": "project-a", "threads": [] }, { "id": "private", "threads": [] }] }));
    let link = Arc::new(Link::new(room.clone()));
    let mut phone = Phone::connect(&bridge, &link, &qr_secret);
    let paired_message = phone.received().remove(0);
    assert_eq!(paired_message["type"], "paired");
    assert_eq!(paired_message["room"], json!(room));
    assert_eq!(paired_message["name"], "Test Mac");
    let rotated = paired_message["secret"]
        .as_str()
        .expect("secret")
        .to_owned();
    assert_ne!(rotated, qr_secret, "QR の秘密を使い続けている");
    let saved = bridge.device(&room).expect("device");
    assert!(saved.paired && saved.confirmed == Some(false));
    assert_eq!(saved.secret.as_deref(), Some(rotated.as_str()));
    // 確認の前の命令は断る。
    let request = json!({ "type": "request", "id": secret(), "method": "send_message", "expires_at": now_ms() + 25_000,
        "params": { "instance_id": "instance-a", "task_id": "project-a", "thread_id": "t", "message": "スマホから" } });
    let frame = phone.seal(request.clone());
    assert_eq!(
        message(
            bridge
                .receive(&link, phone.generation, &frame)
                .map(|()| Value::Null)
        ),
        "pairing_confirmation_required"
    );
    // 確認すると、共有したプロジェクトだけの snapshot が届く。
    let frame = phone.seal(json!({ "type": "confirm", "model": "iPhone" }));
    bridge
        .receive(&link, phone.generation, &frame)
        .expect("confirm");
    let snapshot = phone.received().remove(0);
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(
        snapshot["snapshot"]["projects"],
        json!([{ "id": "project-a", "threads": [] }])
    );
    // 命令は応答で返る。共有していないプロジェクトへの命令は断る。
    let frame = phone.seal(request.clone());
    bridge
        .receive(&link, phone.generation, &frame)
        .expect("request");
    let response = phone.received().remove(0);
    assert_eq!(
        response,
        json!({ "type": "response", "id": request["id"], "ok": true, "result": { "accepted": true } })
    );
    let mut private = request.clone();
    private["id"] = json!(secret());
    private["params"]["task_id"] = json!("private");
    let frame = phone.seal(private.clone());
    bridge
        .receive(&link, phone.generation, &frame)
        .expect("request");
    assert_eq!(phone.received().remove(0)["error"], "project_not_shared");
    // 古い QR の秘密ではもう握手できない（新しい接続は新しい長期鍵で）。
    let stale = phone::initiate(&qr_secret, &room).expect("initiate");
    let (generation, _outbox) = link.attach_for_test();
    assert_eq!(
        message(
            bridge
                .receive(&link, generation, &stale.hello)
                .map(|()| Value::Null)
        ),
        "authentication_failed"
    );
    let mut again = Phone::connect(&bridge, &link, &rotated);
    assert_eq!(again.received()[0]["type"], "ready");
}

#[test]
fn expired_codes_and_unauthenticated_frames_are_rejected() {
    let fake = Fake::new();
    let expired = Device {
        secret: Some(secret()),
        expires: Some(now_ms() - 1),
        ..device(&[])
    };
    let (room, key) = (
        expired.room.clone(),
        expired.secret.clone().expect("secret"),
    );
    let bridge = bridge_with(&fake, config("http://relay.test"), vec![expired]);
    let link = Arc::new(Link::new(room.clone()));
    let (generation, _outbox) = link.attach_for_test();
    let hello = phone::initiate(&key, &room).expect("initiate").hello;
    assert_eq!(
        message(
            bridge
                .receive(&link, generation, &hello)
                .map(|()| Value::Null)
        ),
        "pairing_expired"
    );
    assert_eq!(
        message(
            bridge
                .receive(&link, generation, &json!({ "type": "sealed" }))
                .map(|()| Value::Null)
        ),
        "authentication_required"
    );
    // 期限切れの未使用 QR へは繋ぎにいかない。
    assert!(bridge.connection_target(&room).is_none());
}
