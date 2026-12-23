//! `necoder remote …`（`ne remote …`）の入口（旧 `relay/host/cli.mjs`）。
//!
//! - `init [origin]`: リレーと、この PC 固有の鍵（VAPID・管理用の秘密）を作る。既存の設定・鍵は上書きしない
//! - `start`: ホストを裏で起こす（`serve` を切り離して起動し、管理用の口が答えるまで待つ）
//! - `serve`: ホストの本体（管理用の口を待ち受け、端末ごとにリレーへ繋ぐ）
//! - `pair [端末名] [task-id…]` / `pair-json`: QR を発行する（必要ならホストを起こす）。`pair-json` は設定画面用
//! - `status` / `stop`: 起動中のホストへの問い合わせ・停止
//! - `devices-json` / `revoke <端末 id>`: ホストが止まっていても、保存済みの表で一覧・失効する
//!
//! 管理用の口は同じユーザーだけが開ける口（unix socket 0600 / 名前付きパイプ）で、さらに `config.json` の
//! `adminToken` を要求する。

use crate::bridge::{Bridge, Config, Device, HostServices, VapidKeys};
use crate::channel::{random, valid_secret};
use crate::ipc::{self, IpcError};
use crate::qr::Matrix;
use crate::store::{open_private_log, Locations, Store};
use crate::{lock, power};
use anyhow::{anyhow, bail, Context as _, Result};
use control_transport::{ControlListener, ControlStream};
use serde_json::{json, Map, Value};
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq as _;
use url::Url;

/// 既定のリレー（本人運用の公開リレー・DECISIONS 2026-09-13）。
const DEFAULT_ORIGIN: &str = "https://control.necoder.com";
/// 管理用の口の 1 要求の上限。
const MAX_ADMIN_REQUEST: usize = 8192;
/// 管理用の口で、相手が黙っていたら切るまでの時間。
const ADMIN_IDLE: Duration = Duration::from_secs(15);
/// `start` がホストの返事を待つ回数と間隔（合わせて 6 秒）。
const STARTUP_TRIES: u32 = 40;
const STARTUP_INTERVAL: Duration = Duration::from_millis(150);
/// 止める時に、端末へ close を送る猶予。
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);

/// `serve` を別のプロセスとして起こす方法。necoder なら「自分の実行ファイル + `remote`」。
pub struct Launcher {
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
}

/// `necoder remote <args…>` を処理する。
pub fn run(args: &[String], launcher: &Launcher) -> Result<()> {
    let locations = Locations::current()?;
    let command = args.first().map(String::as_str).unwrap_or("help");
    let rest = args.get(1..).unwrap_or_default();
    match command {
        "serve" => {
            let shutdown = Arc::new(Shutdown::default());
            signals::watch(shutdown.clone());
            serve(&locations, &shutdown)
        }
        "init" => init(&locations, rest.first().map(String::as_str)),
        "start" => {
            println!("{}", pretty(&ensure_started(&locations, launcher)?));
            Ok(())
        }
        "pair" | "pair-json" => pair(&locations, launcher, command == "pair-json", rest),
        "devices-json" => {
            println!("{}", list_devices(&locations)?);
            Ok(())
        }
        "revoke" => {
            println!(
                "{}",
                pretty(&revoke_device(
                    &locations,
                    rest.first().map(String::as_str)
                )?)
            );
            Ok(())
        }
        "status" | "stop" => {
            let mut params = Map::new();
            if let Some(id) = rest.first() {
                params.insert("id".to_owned(), Value::String(id.clone()));
            }
            println!(
                "{}",
                pretty(&admin(&locations, command, Value::Object(params))?)
            );
            Ok(())
        }
        _ => {
            println!(
                "necoder Remote: init [https://origin] | start | serve | pair [device-name] [task-id...] | status | devices-json | revoke <device-id> | stop"
            );
            println!("pair は現在開いているプロジェクトだけを共有します。");
            Ok(())
        }
    }
}

/// `JSON.stringify(value, null, 2)` と同じ字下げ。
fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn store(locations: &Locations) -> Store {
    Store::new(locations.state_dir.clone())
}

/// 起動中のホストへ 1 要求（`config.json` の `adminToken` で認証する）。
fn admin(locations: &Locations, method: &str, params: Value) -> Result<Value, IpcError> {
    let config: Option<Value> = store(locations).read("config").map_err(IpcError::Failed)?;
    let token = config
        .as_ref()
        .and_then(|config| config.get("adminToken"))
        .and_then(Value::as_str);
    ipc::request(&locations.admin_socket, method, params, ipc::TIMEOUT, token)
}

/// アカウントも事前登録も無い。作るのは「どのリレーを使うか」と、この PC 固有の鍵だけ。
fn init(locations: &Locations, origin: Option<&str>) -> Result<()> {
    let origin = Url::parse(
        origin
            .filter(|origin| !origin.is_empty())
            .unwrap_or(DEFAULT_ORIGIN),
    )
    .map_err(|_| anyhow!("Invalid URL"))?
    .origin()
    .ascii_serialization();
    let store = store(locations);
    if let Some(existing) = store.read::<Value>("config")? {
        let existing = existing.get("origin").and_then(Value::as_str).unwrap_or("");
        if existing != origin {
            bail!("origin_conflict: 既存の設定は {existing} です");
        }
        bail!("Already initialized; existing device keys preserved");
    }
    let (public_key, private_key) = crate::push::generate_vapid_keys()?;
    store.write(
        "config",
        &Config {
            origin: origin.clone(),
            name: Some(hostname()),
            admin_token: Some(random(32)?),
            vapid: VapidKeys {
                public_key,
                private_key,
                extra: Map::new(),
            },
            keep_awake: None,
            extra: Map::new(),
        },
    )?;
    println!("Initialized ({origin}). Run: ne remote pair");
    Ok(())
}

/// 止める合図（管理用の口の `stop`・SIGTERM / SIGINT）。
#[derive(Default)]
pub(crate) struct Shutdown {
    triggered: Mutex<bool>,
    signal: Condvar,
}

impl Shutdown {
    pub(crate) fn trigger(&self) {
        *lock(&self.triggered) = true;
        self.signal.notify_all();
    }

    pub(crate) fn is_triggered(&self) -> bool {
        *lock(&self.triggered)
    }

    fn wait(&self) {
        let mut triggered = lock(&self.triggered);
        while !*triggered {
            triggered = match self.signal.wait(triggered) {
                Ok(triggered) => triggered,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }
}

/// ホストの本体。`shutdown` が引かれるまで戻らない。
pub(crate) fn serve(locations: &Locations, shutdown: &Arc<Shutdown>) -> Result<()> {
    let store = Arc::new(store(locations));
    let mut config: Config = store
        .read("config")?
        .ok_or_else(|| anyhow!("run_init_first: init を実行してください"))?;
    let token = match config.admin_token.clone() {
        Some(token) => token,
        None => {
            let token = random(32)?;
            config.admin_token = Some(token.clone());
            store.write("config", &config)?;
            token
        }
    };
    let origin = Url::parse(&config.origin).map_err(|_| anyhow!("HTTPS origin required"))?;
    let local =
        origin.scheme() == "http" && matches!(origin.host_str(), Some("localhost" | "127.0.0.1"));
    if origin.scheme() != "https" && !local {
        bail!("HTTPS origin required");
    }
    match admin(locations, "status", json!({})) {
        Ok(_) => bail!("Host already running"),
        Err(error) if error.is_absent() => {}
        Err(error) => return Err(error.into()),
    }
    store.secure()?;
    let devices: Vec<Device> = store.read("devices")?.unwrap_or_default();
    let services = Arc::new(HostServices::new(
        store.clone(),
        locations.gui_socket.clone(),
    )?);
    let bridge = Arc::new(Bridge::new(config.clone(), devices, services));
    // 死んだ socket ファイルは bind が除いて継ぐ（生きた相手が居れば AddrInUse）。unix は 0600。
    let listener = ControlListener::bind(&locations.admin_socket)
        .with_context(|| format!("{} で待ち受けられません", locations.admin_socket.display()))?;
    // 待ち受けのスレッドが終わると `finished` の送り手が落ちる（止める時に、畳んだかを時間を区切って待つ）。
    let (finished_sender, finished) = std::sync::mpsc::channel::<()>();
    let accepting = {
        let (bridge, shutdown) = (bridge.clone(), shutdown.clone());
        std::thread::Builder::new()
            .name("remote-admin".to_owned())
            .spawn(move || {
                accept_admin(listener, &bridge, &token, &shutdown);
                drop(finished_sender);
            })?
    };
    let started = bridge.start();
    if let Err(error) = &started {
        eprintln!("Host start failed: {error:#}");
        shutdown.trigger();
    } else {
        println!("necoder Remote host started: {}", config.origin);
    }
    shutdown.wait();
    bridge.stop();
    // accept を 1 回起こして畳ませる（待ち受けを閉じ、以後の要求に答えない）。口のファイルを外から消されて
    // いると起こせないので、待つのは少しだけ（残ったスレッドはプロセスの終了と一緒に消える）。
    if let Err(error) = ControlStream::connect(&locations.admin_socket) {
        eprintln!("Local control shutdown: {error}");
    }
    match finished.recv_timeout(Duration::from_secs(1)) {
        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            if accepting.join().is_err() {
                eprintln!("Local control: thread panicked");
            }
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("Local control: still accepting; leaving it to process exit");
        }
    }
    #[cfg(unix)]
    if let Err(error) = std::fs::remove_file(&locations.admin_socket) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Local control: {error}");
        }
    }
    // 端末へ close（1000 host_stopped）を送る猶予。
    std::thread::sleep(SHUTDOWN_GRACE);
    started
}

/// 管理用の口の受付。要求は 1 本ずつ順に処理する（旧ホストの `jobs` の鎖と同じ）。
fn accept_admin(
    mut listener: ControlListener,
    bridge: &Arc<Bridge>,
    token: &str,
    shutdown: &Arc<Shutdown>,
) {
    let jobs = Arc::new(Mutex::new(()));
    loop {
        let stream = listener.accept();
        if shutdown.is_triggered() {
            return;
        }
        match stream {
            Ok(stream) => {
                let (bridge, token, shutdown, jobs) = (
                    bridge.clone(),
                    token.to_owned(),
                    shutdown.clone(),
                    jobs.clone(),
                );
                let spawned = std::thread::Builder::new()
                    .name("remote-admin-request".to_owned())
                    .spawn(move || handle_admin(stream, &bridge, &token, &shutdown, &jobs));
                if let Err(error) = spawned {
                    eprintln!("Local control: {error}");
                }
            }
            Err(error) => {
                eprintln!("Local control: {error}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_admin(
    mut stream: ControlStream,
    bridge: &Arc<Bridge>,
    token: &str,
    shutdown: &Arc<Shutdown>,
    jobs: &Mutex<()>,
) {
    if stream.set_read_timeout(Some(ADMIN_IDLE)).is_err()
        || stream.set_write_timeout(Some(ADMIN_IDLE)).is_err()
    {
        return;
    }
    let mut body = Vec::new();
    let mut buffer = [0_u8; 4096];
    let newline = loop {
        let read = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        body.extend_from_slice(&buffer[..read]);
        if body.len() > MAX_ADMIN_REQUEST {
            return;
        }
        if let Some(newline) = body.iter().position(|byte| *byte == b'\n') {
            break newline;
        }
    };
    let response = {
        let _job = lock(jobs);
        match answer(&body[..newline], bridge, token, shutdown) {
            Ok(result) => json!({ "ok": true, "result": result }),
            Err(error) => json!({ "ok": false, "error": error.to_string() }),
        }
    };
    let mut line = response.to_string();
    line.push('\n');
    if let Err(error) = stream
        .write_all(line.as_bytes())
        .and_then(|()| stream.flush())
    {
        eprintln!("Local control: {error}");
    }
}

fn answer(
    line: &[u8],
    bridge: &Arc<Bridge>,
    token: &str,
    shutdown: &Arc<Shutdown>,
) -> Result<Value> {
    let request: Value = serde_json::from_str(std::str::from_utf8(line)?)?;
    let authorized = request
        .get("auth")
        .and_then(Value::as_str)
        .is_some_and(|auth| {
            valid_secret(auth) && bool::from(auth.as_bytes().ct_eq(token.as_bytes()))
        });
    if !authorized {
        bail!("local_auth_required");
    }
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    match request.get("method").and_then(Value::as_str) {
        Some("status") => Ok(bridge.status()),
        Some("devices") => Ok(json!({ "running": true, "devices": bridge.describe() })),
        Some("pair") => {
            bridge.poll()?;
            bridge.pair(params.get("name"), params.get("tasks"))
        }
        Some("revoke") => bridge.revoke(params.get("id").and_then(Value::as_str).unwrap_or("")),
        Some("stop") => {
            let shutdown = shutdown.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                shutdown.trigger();
            });
            Ok(json!({ "stopped": true }))
        }
        _ => bail!("unknown_command"),
    }
}

/// ホストが動いていなければ裏で起こし、`status` を返す。
fn ensure_started(locations: &Locations, launcher: &Launcher) -> Result<Value> {
    match admin(locations, "status", json!({})) {
        Ok(status) => return Ok(status),
        Err(error) if error.is_absent() => {}
        Err(error) => return Err(error.into()),
    }
    let store = store(locations);
    if store.read::<Value>("config")?.is_none() {
        bail!("run_init_first: init を実行してください");
    }
    store.secure()?;
    let log_path = store.dir().join("host.log");
    let log = open_private_log(&log_path)
        .with_context(|| format!("{} を開けません", log_path.display()))?;
    let mut command = child_process::command(&launcher.program);
    command
        .args(&launcher.arguments)
        .arg("serve")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    detach(&mut command);
    command.spawn().context("ホストを起動できません")?;
    for _ in 0..STARTUP_TRIES {
        std::thread::sleep(STARTUP_INTERVAL);
        if let Ok(status) = admin(locations, "status", json!({})) {
            return Ok(status);
        }
    }
    bail!("host_startup_failed: see {}", log_path.display())
}

/// 端末を閉じても、親が終わっても生き続けるように切り離す（Node.js の `detached: true`）。
fn detach(command: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: setsid は async-signal-safe で、fork 後・exec 前の子でだけ走り、親の状態に触れない。
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // Win32 の値（winbase.h）。windows-sys の置き場は版で動くのでここで定義する。
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
}

fn pair(
    locations: &Locations,
    launcher: &Launcher,
    json_output: bool,
    rest: &[String],
) -> Result<()> {
    print!(
        "{}",
        pairing_output(locations, launcher, json_output, rest)?
    );
    Ok(())
}

/// `pair` / `pair-json` が出力する文字列。
fn pairing_output(
    locations: &Locations,
    launcher: &Launcher,
    json_output: bool,
    rest: &[String],
) -> Result<String> {
    ensure_started(locations, launcher)?;
    let name = rest
        .first()
        .filter(|name| !name.is_empty())
        .cloned()
        .unwrap_or_else(|| "Phone".to_owned());
    let tasks = rest.get(1..).unwrap_or_default();
    let result = admin(locations, "pair", json!({ "name": name, "tasks": tasks }))?;
    let url = result
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("invalid_pairing"))?;
    let matrix = Matrix::encode(url)?;
    if json_output {
        let mut output = result.as_object().cloned().unwrap_or_default();
        output.insert("size".to_owned(), json!(matrix.size));
        output.insert("modules".to_owned(), json!(matrix.bits()));
        return Ok(format!("{}\n", Value::Object(output)));
    }
    let shared: Vec<String> = result
        .get("tasks")
        .and_then(Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .map(|task| task.as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    let mut output = format!(
        "{}\n{url}\n5分以内に読み取り、PWAで接続してください。共有対象: {}\n",
        matrix.terminal(),
        shared.join(", ")
    );
    if power::has_lid() {
        output.push_str(
            "注意: この Mac は蓋を閉じるとスリープします（power assertion では止まりません）。\n  外部ディスプレイ + 電源で clamshell にするか、蓋を開けたままにしてください。\n",
        );
    }
    Ok(output)
}

/// 止まっているホストの代わりに、保存済みの端末の表を直接扱う（接続も wake lock も張らない）。
fn offline_bridge(locations: &Locations) -> Result<Option<Bridge>> {
    let store = Arc::new(store(locations));
    let Some(config) = store.read::<Config>("config")? else {
        return Ok(None);
    };
    let devices: Vec<Device> = store.read("devices")?.unwrap_or_default();
    let services = Arc::new(HostServices::new(store, locations.gui_socket.clone())?);
    Ok(Some(Bridge::offline(config, devices, services)))
}

/// 設定画面の端末一覧。ホストが止まっていても登録は残っているので、保存済みの表から出す。
fn list_devices(locations: &Locations) -> Result<Value> {
    match admin(locations, "devices", json!({})) {
        Ok(devices) => return Ok(devices),
        Err(error) if error.is_absent() => {}
        Err(error) => return Err(error.into()),
    }
    let devices = match offline_bridge(locations)? {
        Some(bridge) => serde_json::to_value(bridge.describe())?,
        None => json!([]),
    };
    Ok(json!({ "running": false, "devices": devices }))
}

/// 失効はホストが止まっていても行う（次に起動したホストはこの端末を認証しない）。
fn revoke_device(locations: &Locations, id: Option<&str>) -> Result<Value> {
    let id = id.unwrap_or("");
    if !valid_secret(id) {
        bail!("device_not_found");
    }
    match admin(locations, "revoke", json!({ "id": id })) {
        Ok(result) => return Ok(result),
        Err(error) if error.is_absent() => {}
        Err(error) => return Err(error.into()),
    }
    offline_bridge(locations)?
        .ok_or_else(|| anyhow!("device_not_found"))?
        .revoke(id)
}

/// この PC の名前（スマホに見せる・init の時に 1 回だけ読む）。
#[cfg(unix)]
fn hostname() -> String {
    let mut buffer = [0_u8; 256];
    // SAFETY: 長さ付きのバッファを渡す。gethostname は終端の NUL を含めて書く（切り詰めは下で扱う）。
    let result = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if result != 0 {
        return "necoder".to_owned();
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

#[cfg(windows)]
fn hostname() -> String {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };
    let mut size: u32 = 0;
    // SAFETY: 1 回目は必要な長さを聞くだけ（バッファ無し）。2 回目はその長さのバッファを渡す。
    unsafe {
        GetComputerNameExW(ComputerNameDnsHostname, std::ptr::null_mut(), &mut size);
    }
    let mut buffer = vec![0_u16; size as usize + 1];
    let mut length = buffer.len() as u32;
    let written =
        unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut length) };
    if written == 0 {
        return std::env::var("COMPUTERNAME").unwrap_or_else(|_| "necoder".to_owned());
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

/// SIGTERM / SIGINT で止める（unix）。
mod signals {
    use super::Shutdown;
    use std::sync::Arc;

    #[cfg(unix)]
    static SIGNALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    #[cfg(unix)]
    extern "C" fn record(_signal: libc::c_int) {
        SIGNALLED.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(unix)]
    pub(super) fn watch(shutdown: Arc<Shutdown>) {
        let handler = record as extern "C" fn(libc::c_int);
        // SAFETY: ハンドラは atomic を 1 つ立てるだけ（async-signal-safe）。
        unsafe {
            libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
            libc::signal(libc::SIGINT, handler as libc::sighandler_t);
        }
        let spawned = std::thread::Builder::new()
            .name("remote-signals".to_owned())
            .spawn(move || loop {
                if SIGNALLED.load(std::sync::atomic::Ordering::SeqCst) {
                    shutdown.trigger();
                    return;
                }
                if shutdown.is_triggered() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            });
        if let Err(error) = spawned {
            eprintln!("Signal watcher: {error}");
        }
    }

    /// Windows: 切り離して起動したホストにはコンソールが無い（止めるのは管理用の口の `stop`）。
    #[cfg(not(unix))]
    pub(super) fn watch(_shutdown: Arc<Shutdown>) {}
}

#[cfg(test)]
mod tests;
