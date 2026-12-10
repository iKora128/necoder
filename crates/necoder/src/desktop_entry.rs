//! Linux のデスクトップ登録（`.desktop` とアイコン）。
//!
//! GNOME などは、窓の app_id（Wayland）/ WM_CLASS（X11）と同じ名前の `.desktop` を探して
//! ドック・Alt+Tab の名前とアイコンを決める。無いと「不明なプログラム」になりアイコンも出ない
//! （2026-12-02 Ubuntu 実機で確認）。mac は .app の Info.plist、Windows は exe 埋め込みのアイコンが
//! この役を持つので、Linux だけここで持つ。
//!
//! 起動のたびに `$XDG_DATA_HOME`（既定 `~/.local/share`）の
//! - `applications/dev.necoder.editor.desktop`
//! - `icons/hicolor/512x512/apps/dev.necoder.editor.png`
//!
//! を確かめ、中身が違う時だけ書く（`Exec=` は今動いている実行ファイル＝ローカルビルドでも正しく指す）。
//! 起動時間の予算を食わないよう裏スレッドで行う。`NECODER_HOME` で状態を分けていても、
//! この 2 つは OS が決めた場所なので分けない。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

/// 窓の app_id と揃える（`workspace::APP_ID`）。
const DESKTOP_FILE_NAME: &str = "dev.necoder.editor.desktop";
const ICON_FILE_NAME: &str = "dev.necoder.editor.png";
const ICON_PNG: &[u8] = include_bytes!("../assets/icon/necoder.png");

/// 裏スレッドで `.desktop` とアイコンを最新にする。失敗しても起動は止めない（ログに出すだけ）。
///
/// **開発ビルド（debug）は書かない。** 書くと、`install.sh` で入れた普段使いのリリース版の登録が
/// `target/debug/necoder` に乗っ取られ、アプリ一覧から開くたびに遅い開発ビルドが起動する
/// （2026-12-10 実機で踏んだ）。開発ビルドを一覧に出したい時は `necoder register-desktop` を手で叩く。
pub fn install_in_background() {
    if cfg!(debug_assertions) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("desktop-entry".into())
        .spawn(|| {
            if let Err(error) = install() {
                eprintln!("デスクトップ登録（.desktop / アイコン）に失敗: {error:#}");
            }
        });
    if let Err(error) = spawned {
        eprintln!("デスクトップ登録のスレッドを立てられない: {error}");
    }
}

/// `.desktop` とアイコンを最新にする（`necoder register-desktop` からは同期で呼ぶ）。
pub(crate) fn install() -> Result<()> {
    let data_home = data_home().context("HOME が分からない")?;
    let executable = std::env::current_exe().context("実行ファイルの場所が分からない")?;
    write_if_changed(
        &data_home
            .join("icons/hicolor/512x512/apps")
            .join(ICON_FILE_NAME),
        ICON_PNG,
    )?;
    write_if_changed(
        &data_home.join("applications").join(DESKTOP_FILE_NAME),
        desktop_entry(&executable).as_bytes(),
    )?;
    Ok(())
}

/// `$XDG_DATA_HOME`（絶対パスの時だけ・XDG Base Directory の規約）か `~/.local/share`。
fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })
}

fn write_if_changed(path: &Path, contents: &[u8]) -> Result<()> {
    if std::fs::read(path).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("{} を作れない", parent.display()))?;
    }
    std::fs::write(path, contents).with_context(|| format!("{} に書けない", path.display()))
}

/// `.desktop` の中身。`StartupWMClass` は X11 の WM_CLASS との突き合わせ用（Wayland はファイル名で引く）。
fn desktop_entry(executable: &Path) -> String {
    let exec = quote_exec_argument(&executable.to_string_lossy());
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=necoder\n\
         Comment=Code editor\n\
         Exec={exec} %F\n\
         Icon=dev.necoder.editor\n\
         Terminal=false\n\
         Categories=Development;TextEditor;IDE;\n\
         StartupWMClass=dev.necoder.editor\n\
         StartupNotify=true\n"
    )
}

/// Desktop Entry 仕様の Exec 引数の引用。予約文字を含む時だけ `"…"` で囲み、`"` `` ` `` `$` `\` を逃がす。
/// さらに文字列値として `\` を二重にする（Exec は string 型の値なので escape が 2 段かかる）。
fn quote_exec_argument(raw: &str) -> String {
    const RESERVED: &[char] = &[
        ' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(',
        ')', '`',
    ];
    let quoted = if raw.contains(RESERVED) {
        let mut quoted = String::with_capacity(raw.len() + 2);
        quoted.push('"');
        for character in raw.chars() {
            if matches!(character, '"' | '`' | '$' | '\\') {
                quoted.push('\\');
            }
            quoted.push(character);
        }
        quoted.push('"');
        quoted
    } else {
        raw.to_string()
    };
    // `%` はフィールドコードと区別するため `%%`。
    quoted.replace('\\', "\\\\").replace('%', "%%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_are_left_as_is() {
        assert_eq!(
            quote_exec_argument("/home/neko/necoder/target/debug/necoder"),
            "/home/neko/necoder/target/debug/necoder"
        );
    }

    #[test]
    fn paths_with_spaces_or_specials_are_quoted() {
        assert_eq!(
            quote_exec_argument("/home/neko/my dev/necoder"),
            "\"/home/neko/my dev/necoder\""
        );
        // `$` は引用の中で `\$`、それが文字列値の escape で `\\$` になる。
        assert_eq!(quote_exec_argument("/opt/a$b"), "\"/opt/a\\\\$b\"");
        assert_eq!(quote_exec_argument("/opt/100%"), "/opt/100%%");
    }

    #[test]
    fn the_entry_points_at_the_running_executable() {
        let entry = desktop_entry(Path::new("/home/neko/bin/necoder"));
        assert!(entry.contains("Exec=/home/neko/bin/necoder %F\n"));
        assert!(entry.contains("Icon=dev.necoder.editor\n"));
        assert!(entry.contains("StartupWMClass=dev.necoder.editor\n"));
    }
}
