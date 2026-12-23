//! 状態ファイルの置き場・形式・権限（旧 `relay/host` の storage.mjs / platform.mjs と同じ）。
//!
//! - 置き場: `NECODER_REMOTE_HOME` → Windows は `%LOCALAPPDATA%\necoder\remote`（非 roaming）、
//!   ほかは `~/.necoder/remote`
//! - 形式: `<名前>.json` に compact な JSON（`JSON.stringify` と同じ）。`config` / `devices` / `receipts`
//! - 権限: ディレクトリ 0700・ファイル 0600。Windows は ACL を作成ユーザーと SYSTEM だけに絞る
//!   （chmod は Windows の ACL を絞らないため）
//! - 書き込みは `<名前>.json.tmp` に書いてから rename（途中で落ちても壊れた JSON を残さない）
//!
//! Node.js 版が書いたファイルをそのまま読み書きする（ペアリング済みの端末を作り直させない）。

use crate::lock;
use anyhow::{anyhow, Context as _, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// ホストの状態と口の場所。
#[derive(Clone, Debug)]
pub(crate) struct Locations {
    /// 状態ファイルの置き場。
    pub(crate) state_dir: PathBuf,
    /// ホストの管理用の口（unix socket / 名前付きパイプ）。CLI と GUI はここで起動中のホストと話す。
    pub(crate) admin_socket: PathBuf,
    /// GUI の制御 IPC の口（`paths::runtime_socket`・GUI が待ち受けている所）。
    pub(crate) gui_socket: PathBuf,
}

impl Locations {
    /// 環境変数とホームディレクトリから決める。
    pub(crate) fn current() -> Result<Locations> {
        let home = paths::home_dir()
            .ok_or_else(|| anyhow!("ホームディレクトリが分かりません"))?
            .display()
            .to_string();
        let variable = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
        let state_dir = state_dir_on(cfg!(windows), &variable, &home);
        let admin_socket = admin_socket_on(cfg!(windows), &state_dir);
        let gui_socket = paths::runtime_socket()
            .ok_or_else(|| anyhow!("GUI の制御 IPC の場所が決められません"))?;
        Ok(Locations {
            state_dir: PathBuf::from(state_dir),
            admin_socket: PathBuf::from(admin_socket),
            gui_socket,
        })
    }
}

/// 状態の置き場（platform.mjs の `locations` と同じ規則）。OS を引数にし、Mac の上でも Windows の
/// 規則を確かめられるようにする。
fn state_dir_on(windows: bool, variable: &dyn Fn(&str) -> Option<String>, home: &str) -> String {
    if let Some(explicit) = variable("NECODER_REMOTE_HOME") {
        return explicit;
    }
    if windows {
        let local =
            variable("LOCALAPPDATA").unwrap_or_else(|| join_windows(home, &["AppData", "Local"]));
        join_windows(&local, &["necoder", "remote"])
    } else {
        format!("{}/.necoder/remote", home.trim_end_matches('/'))
    }
}

/// Windows のパスを `\` で繋ぐ（Node.js の `path.win32.join` と同じく `/` も `\` に揃える）。
fn join_windows(base: &str, parts: &[&str]) -> String {
    let mut joined = base.replace('/', "\\").trim_end_matches('\\').to_owned();
    for part in parts {
        joined.push('\\');
        joined.push_str(part);
    }
    joined
}

/// 管理用の口。unix は状態の置き場の `host.sock`、Windows は状態の置き場ごとの名前付きパイプ
/// （`NECODER_REMOTE_HOME` を分けた複数のホストがぶつからないよう、置き場のハッシュを名前に入れる）。
fn admin_socket_on(windows: bool, state_dir: &str) -> String {
    if !windows {
        return format!("{}/host.sock", state_dir.trim_end_matches('/'));
    }
    let hash: String = Sha256::digest(state_dir.to_lowercase().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(r"\\.\pipe\necoder-remote-{}", &hash[..24])
}

/// 状態ファイルの読み書き。
pub(crate) struct Store {
    dir: PathBuf,
    /// 置き場の権限を一度でも整えたか（失敗したら次に呼ばれた時にやり直す）。
    secured: Mutex<bool>,
    /// 書き込みを 1 本ずつにする（storage.mjs の `writes` の鎖と同じ）。
    writes: Mutex<()>,
}

impl Store {
    pub(crate) fn new(dir: PathBuf) -> Store {
        Store {
            dir,
            secured: Mutex::new(false),
            writes: Mutex::new(()),
        }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// 置き場を作り、本人だけが読める権限にする。
    pub(crate) fn secure(&self) -> Result<()> {
        let mut secured = lock(&self.secured);
        if *secured {
            return Ok(());
        }
        create_private_dir(&self.dir)
            .with_context(|| format!("{} を作れません", self.dir.display()))?;
        *secured = true;
        Ok(())
    }

    /// `<名前>.json` を読む。無ければ `None`。
    pub(crate) fn read<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let path = self.path(name);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .with_context(|| format!("{} を読めません", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("{} を読めません", path.display())),
        }
    }

    /// `<名前>.json` を書く（一時ファイルに書いてから置き換える・0600）。
    pub(crate) fn write<T: Serialize + ?Sized>(&self, name: &str, value: &T) -> Result<()> {
        let serialized = serde_json::to_string(value)?;
        let _writing = lock(&self.writes);
        self.secure()?;
        let destination = self.path(name);
        let temporary = self.dir.join(format!("{name}.json.tmp"));
        write_private_file(&temporary, serialized.as_bytes())
            .with_context(|| format!("{} に書けません", temporary.display()))?;
        std::fs::rename(&temporary, &destination)
            .with_context(|| format!("{} に書けません", destination.display()))
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }
}

/// 本人だけが書き込める空のファイル（あれば中身を消す）を開いて `contents` を書く。
fn write_private_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    // 既にあったファイルは open の mode では変わらないので、明示的に絞る。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// 追記用のログファイル（0600）を開く。
pub(crate) fn open_private_log(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Windows: chmod は ACL を絞らないので、作成ユーザーと SYSTEM だけに完全制御を付け、継承を切る。
/// storage.mjs と同じ PowerShell の .NET ACL API を使う（Set-Acl のモジュール自動読み込みに頼らない —
/// pwsh から起動した Windows PowerShell は違う PSModulePath を継ぐため）。
#[cfg(windows)]
fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let target = std::path::absolute(dir)?;
    let script = "$ErrorActionPreference='Stop'; $acl = New-Object System.Security.AccessControl.DirectorySecurity; \
        $acl.SetAccessRuleProtection($true,$false); $sid=[System.Security.Principal.WindowsIdentity]::GetCurrent().User; \
        $acl.SetOwner($sid); foreach ($id in @($sid, [System.Security.Principal.SecurityIdentifier]'S-1-5-18')) { \
        $rule=New-Object System.Security.AccessControl.FileSystemAccessRule($id,'FullControl','ContainerInherit,ObjectInherit','None','Allow'); $acl.AddAccessRule($rule) }; \
        [System.IO.Directory]::SetAccessControl($env:NECODER_ACL_TARGET,$acl)";
    let mut command = child_process::command("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("NECODER_ACL_TARGET", &target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let output = crate::power::output_with_timeout(command, std::time::Duration::from_secs(15))?;
    if !output.status.success() {
        anyhow::bail!(
            "ACL を設定できません: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn variables<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    /// platform.test.mjs と同じ: Windows は非 roaming の保存先と、置き場ごとの名前付きパイプ。
    #[test]
    fn windows_uses_local_appdata_and_a_pipe_per_state_dir() {
        let state_dir = state_dir_on(
            true,
            &variables(&[
                ("USERNAME", r"CORP\a.b"),
                ("LOCALAPPDATA", r"C:\Users\test\AppData\Local"),
            ]),
            r"C:\Users\test",
        );
        assert_eq!(state_dir, r"C:\Users\test\AppData\Local\necoder\remote");
        // Node.js 版と同じ名前（sha256("c:\users\test\appdata\local\necoder\remote") の先頭 24 桁）。
        assert_eq!(
            admin_socket_on(true, &state_dir),
            r"\\.\pipe\necoder-remote-69550a3c2bd0fba2a6bc9b80"
        );
        assert_eq!(
            state_dir_on(true, &variables(&[]), r"C:\Users\test"),
            r"C:\Users\test\AppData\Local\necoder\remote"
        );
    }

    #[test]
    fn unix_uses_the_existing_home_path_unless_overridden() {
        assert_eq!(
            state_dir_on(false, &variables(&[]), "/Users/test"),
            "/Users/test/.necoder/remote"
        );
        assert_eq!(
            admin_socket_on(false, "/Users/test/.necoder/remote"),
            "/Users/test/.necoder/remote/host.sock"
        );
        assert_eq!(
            state_dir_on(
                false,
                &variables(&[("NECODER_REMOTE_HOME", "/tmp/remote")]),
                "/Users/test"
            ),
            "/tmp/remote"
        );
    }

    fn temporary_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ncr-store-{label}-{}-{}",
            std::process::id(),
            crate::now_ms()
        ));
        std::fs::create_dir_all(&dir).expect("一時ディレクトリ");
        dir
    }

    /// Node.js 版が書いた形のファイルをそのまま読み、知らない項目も落とさずに書き戻す。
    #[test]
    fn round_trips_files_written_by_the_node_host() {
        let dir = temporary_dir("roundtrip").join("state");
        let store = Store::new(dir.clone());
        let devices = serde_json::json!([
            { "room": "a".repeat(43), "hostToken": "b".repeat(43), "phoneToken": "c".repeat(43),
              "secret": "d".repeat(43), "name": "iPhone", "tasks": ["p1", "p2"], "paired": true,
              "expires": 1_757_000_000_000_i64, "confirmed": true, "pairedAt": 1, "lastSeen": 2,
              "model": "iPhone", "lastNotification": "",
              "subscription": { "endpoint": "https://web.push.apple.com/x", "expirationTime": null,
                "keys": { "p256dh": "k", "auth": "a" } },
              "futureField": { "kept": [1, 2] } },
            { "room": "e".repeat(43), "hostToken": "f".repeat(43), "phoneToken": "g".repeat(43),
              "name": "Phone", "tasks": [], "paired": false, "expires": 1, "revoked": true }
        ]);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("devices.json"), devices.to_string()).expect("write");
        let read: Vec<crate::bridge::Device> = store.read("devices").expect("read").expect("some");
        store.write("devices", &read).expect("write back");
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("devices.json")).expect("read"))
                .expect("json");
        assert_eq!(written, devices);
        assert!(store.read::<Value>("absent").expect("read").is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path: &Path| {
                std::fs::metadata(path)
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777
            };
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join("devices.json")), 0o600);
        }
        if let Some(parent) = dir.parent() {
            std::fs::remove_dir_all(parent).expect("片付け");
        }
    }
}
