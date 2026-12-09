//! 旧 `relay/test/host-lifecycle.test.mjs` の移植（ホストはこのプロセスの中で動かす）と、
//! 偽の GUI・偽のリレーを相手にしたペアリング。

use super::*;
use std::io::BufRead as _;
use std::net::TcpListener;

/// 試験が終わったら一時的な置き場を消す。
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!("一時ディレクトリを消せない: {error}");
        }
    }
}

/// 一時的な状態の置き場と口。unix の socket は短いパスにする（macOS の `SUN_LEN` は ~104 バイト）。
fn locations(label: &str) -> (Locations, Temporary) {
    let unique = format!(
        "ncr-{label}-{}-{}",
        std::process::id(),
        crate::now_ms() % 1_000_000
    );
    let base = if cfg!(windows) {
        std::env::temp_dir()
    } else {
        PathBuf::from("/tmp")
    };
    let state_dir = base.join(&unique);
    std::fs::create_dir_all(&state_dir).expect("一時ディレクトリ");
    let (admin_socket, gui_socket) = if cfg!(windows) {
        (
            PathBuf::from(format!(r"\\.\pipe\{unique}-admin")),
            PathBuf::from(format!(r"\\.\pipe\{unique}-gui")),
        )
    } else {
        (state_dir.join("host.sock"), state_dir.join("gui.sock"))
    };
    let temporary = Temporary(state_dir.clone());
    (
        Locations {
            state_dir,
            admin_socket,
            gui_socket,
        },
        temporary,
    )
}

fn launcher() -> Launcher {
    Launcher {
        program: PathBuf::from("unused"),
        arguments: Vec::new(),
    }
}

/// ホストをこのプロセスのスレッドで動かし、管理用の口が答えるまで待つ。
fn start_host(locations: &Locations) -> (Arc<Shutdown>, std::thread::JoinHandle<Result<()>>) {
    let shutdown = Arc::new(Shutdown::default());
    let thread = {
        let (locations, shutdown) = (locations.clone(), shutdown.clone());
        std::thread::spawn(move || serve(&locations, &shutdown))
    };
    for _ in 0..100 {
        if admin(locations, "status", json!({})).is_ok() {
            return (shutdown, thread);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("ホストが起動しない");
}

fn stop_host(locations: &Locations, thread: std::thread::JoinHandle<Result<()>>) {
    assert_eq!(
        admin(locations, "stop", json!({})).expect("stop"),
        json!({ "stopped": true })
    );
    thread.join().expect("serve のスレッド").expect("serve");
    assert!(
        admin(locations, "status", json!({})).is_err_and(|error| error.is_absent()),
        "止めた後も管理用の口が答える"
    );
}

#[test]
fn starts_requires_local_auth_and_stops() {
    let (locations, _temporary) = locations("host");
    init(&locations, None).expect("init");
    let (_shutdown, thread) = start_host(&locations);
    let status = admin(&locations, "status", json!({})).expect("status");
    assert_eq!(status["online"], false);
    assert_eq!(status["devices"], json!([]));
    assert_eq!(status["origin"], DEFAULT_ORIGIN);
    assert_eq!(
        list_devices(&locations).expect("devices"),
        json!({ "running": true, "devices": [] })
    );
    // 認証の無い要求は断る。
    let unauthenticated = ipc::request(
        &locations.admin_socket,
        "pair",
        json!({}),
        ipc::TIMEOUT,
        None,
    );
    assert!(unauthenticated.is_err_and(|error| error.to_string() == "local_auth_required"));
    let wrong = ipc::request(
        &locations.admin_socket,
        "status",
        json!({}),
        ipc::TIMEOUT,
        Some(&"a".repeat(43)),
    );
    assert!(wrong.is_err_and(|error| error.to_string() == "local_auth_required"));
    // 二重起動はしない。
    let second = serve(&locations, &Arc::new(Shutdown::default()));
    assert!(second.is_err_and(|error| error.to_string() == "Host already running"));
    let config: Value = store(&locations)
        .read("config")
        .expect("read")
        .expect("config");
    assert_eq!(config["adminToken"].as_str().map(str::len), Some(43));
    assert_eq!(
        config["vapid"]["publicKey"].as_str().map(str::len),
        Some(87)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode(&locations.state_dir), 0o700);
        assert_eq!(mode(&locations.state_dir.join("config.json")), 0o600);
        assert_eq!(mode(&locations.admin_socket), 0o600);
    }
    stop_host(&locations, thread);
    // init は既存の設定・鍵を上書きしない。
    assert!(init(&locations, None)
        .is_err_and(|error| error.to_string().contains("Already initialized")));
    assert!(init(&locations, Some("https://relay.example"))
        .is_err_and(|error| error.to_string().starts_with("origin_conflict")));
}

#[test]
fn lists_and_revokes_devices_while_the_host_is_stopped() {
    let (locations, _temporary) = locations("devices");
    // 未初期化でも失敗にしない（設定画面は開くたびに読む）。
    assert_eq!(
        list_devices(&locations).expect("devices"),
        json!({ "running": false, "devices": [] })
    );
    // 失効時のリレーへの削除は届かない宛先にして、ローカルの失効だけで完了することを見る。
    init(&locations, Some("http://127.0.0.1:9")).expect("init");
    let room = "a".repeat(43);
    let other = "b".repeat(43);
    std::fs::write(
        locations.state_dir.join("devices.json"),
        json!([
            { "room": room, "hostToken": "c".repeat(43), "secret": "d".repeat(43), "name": "Phone", "model": "iPhone",
              "tasks": ["p"], "paired": true, "confirmed": true, "pairedAt": 1000, "lastSeen": 2000 },
            { "room": other, "name": "Phone", "tasks": ["p"], "paired": false, "expires": 1 }
        ])
        .to_string(),
    )
    .expect("devices.json");
    let listed = list_devices(&locations).expect("devices");
    assert_eq!(
        listed,
        json!({ "running": false, "devices": [{ "id": room, "name": "Phone", "model": "iPhone", "status": "offline",
            "paired_at": 1000, "last_seen": 2000, "expires": null, "projects": ["p"] }] })
    );
    assert_eq!(
        revoke_device(&locations, Some(&room)).expect("revoke"),
        json!({ "revoked": true, "relay_deleted": false })
    );
    assert_eq!(
        list_devices(&locations).expect("devices")["devices"],
        json!([])
    );
    let saved: Value = store(&locations)
        .read("devices")
        .expect("read")
        .expect("devices");
    assert_eq!(saved[0]["revoked"], true);
    assert!(saved[0].get("secret").is_none());
    assert!(revoke_device(&locations, Some("not-a-device"))
        .is_err_and(|error| error.to_string() == "device_not_found"));
}

/// 偽の GUI（`remote_snapshot` に 1 つのプロジェクトを返す）。
fn fake_gui(socket: &std::path::Path) {
    let mut listener = ControlListener::bind(socket).expect("GUI の口");
    std::thread::spawn(move || loop {
        let Ok(mut stream) = listener.accept() else {
            return;
        };
        let mut line = String::new();
        if std::io::BufReader::new(&mut stream)
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let result = match request["method"].as_str() {
            Some("remote_snapshot") => json!({ "instance_id": "instance-a",
                "projects": [{ "id": "project-a", "name": "necoder", "threads": [] }] }),
            _ => Value::Null,
        };
        let response = format!("{}\n", json!({ "ok": true, "result": result }));
        if stream.write_all(response.as_bytes()).is_err() {
            continue;
        }
    });
}

/// 偽のリレー（health は PoW 無し・部屋の作成は 201・WebSocket は断る）。作られた部屋の数を返す。
fn fake_relay() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("relay");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let created = Arc::new(Mutex::new(Vec::new()));
    let record = created.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0_u8; length];
            if reader.read_exact(&mut body).is_err() {
                continue;
            }
            let (status, reply) = if request_line.starts_with("GET /api/health") {
                ("200 OK", r#"{"version":1,"difficulty":0}"#.to_owned())
            } else if request_line.starts_with("POST /api/rooms/") {
                lock(&record).push(String::from_utf8_lossy(&body).into_owned());
                ("201 Created", r#"{"created":true}"#.to_owned())
            } else if request_line.contains("/ws ") {
                (
                    "400 Bad Request",
                    r#"{"error":"websocket_required"}"#.to_owned(),
                )
            } else {
                ("200 OK", r#"{"ok":true}"#.to_owned())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            if stream.write_all(response.as_bytes()).is_err() {
                continue;
            }
        }
    });
    (origin, created)
}

#[test]
fn pairs_through_the_admin_socket_and_prints_a_scannable_code() {
    let (locations, _temporary) = locations("pair");
    let (origin, created) = fake_relay();
    fake_gui(&locations.gui_socket);
    init(&locations, Some(&origin)).expect("init");
    let (_shutdown, thread) = start_host(&locations);
    let output = pairing_output(&locations, &launcher(), true, &["Test phone".to_owned()])
        .expect("pair-json");
    let pairing: Value = serde_json::from_str(output.trim()).expect("json");
    let url = pairing["url"].as_str().expect("url");
    assert!(url.starts_with(&format!("{origin}/#room=")), "{url}");
    let fragment: HashMap<String, String> =
        url::form_urlencoded::parse(url.split_once('#').expect("#").1.as_bytes())
            .into_owned()
            .collect();
    assert!(
        valid_secret(&fragment["room"])
            && valid_secret(&fragment["token"])
            && valid_secret(&fragment["secret"])
    );
    let expires = pairing["expires"].as_i64().expect("expires");
    assert_eq!(fragment["expires"], expires.to_string());
    assert!(expires > crate::now_ms() && expires <= crate::now_ms() + 300_000);
    assert_eq!(pairing["tasks"], json!(["project-a"]));
    // 設定画面（settings::remote の parse_pairing）が受け取る形。
    let size = pairing["size"].as_u64().expect("size") as usize;
    let modules = pairing["modules"].as_str().expect("modules");
    assert!((21..=177).contains(&size) && modules.len() == size * size);
    let grid = rqrr::SimpleGrid::from_func(size, |x, y| modules.as_bytes()[y * size + x] == b'1');
    assert_eq!(rqrr::Grid::new(grid).decode().expect("decode").1, url);
    // リレーへ渡したのは token だけ（QR の秘密は渡さない）。
    let bodies = lock(&created).clone();
    assert_eq!(bodies.len(), 1);
    let body: Value = serde_json::from_str(&bodies[0]).expect("body");
    assert_eq!(body["phone"], json!(fragment["token"]));
    assert!(!bodies[0].contains(&fragment["secret"]));
    // 一覧には読み取り待ちとして出る。
    let listed = list_devices(&locations).expect("devices");
    assert_eq!(listed["devices"][0]["status"], "waiting");
    assert_eq!(listed["devices"][0]["name"], "Test phone");
    // 端末用の出力（QR と URL と共有対象）。
    let terminal = pairing_output(&locations, &launcher(), false, &[]).expect("pair");
    assert!(terminal.contains("共有対象: project-a"));
    assert!(terminal
        .lines()
        .any(|line| line.starts_with(&format!("{origin}/#room="))));
    stop_host(&locations, thread);
}

use std::collections::HashMap;

/// 管理用の口のファイルを外から消されても、止める時に固まらない（起こせない accept を待ち続けない）。
#[cfg(unix)]
#[test]
fn stops_even_when_the_admin_socket_file_was_removed() {
    let (locations, _temporary) = locations("gone");
    init(&locations, None).expect("init");
    let (shutdown, thread) = start_host(&locations);
    std::fs::remove_file(&locations.admin_socket).expect("socket");
    let started = std::time::Instant::now();
    shutdown.trigger();
    thread.join().expect("serve のスレッド").expect("serve");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "止まるのに {:?}",
        started.elapsed()
    );
}
