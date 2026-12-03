# Install necoder

[macOS](#macos) · [Windows](#windows) · [Linux (Ubuntu / Debian)](#linux-ubuntu--debian) · [After installing](#after-installing) · [日本語](#necoder-のインストール)

All downloads are on [GitHub Releases](https://github.com/iKora128/necoder/releases/latest). necoder is free software (AGPL-3.0) and collects no telemetry.

## macOS

**macOS 13 or later, Apple Silicon.**

1. Download `necoder.dmg` from [Releases](https://github.com/iKora128/necoder/releases/latest).
2. Open it and drag **necoder** into **Applications**.

Builds are signed and notarized by Apple. necoder updates itself from Releases and checks the Apple signature before it installs an update.

**The `ne` command**: open **Settings → Command line** and click **Install** (macOS asks for your password once). It goes into `/usr/local/bin`. Then `ne .` opens the current folder.

**Where things are**: settings, history and logs are in `~/Library/Application Support/necoder/`. To uninstall, move necoder from Applications to the Trash; that folder stays.

## Windows

**Windows 10 or later, x64.**

Run this in PowerShell. It installs for your user only (no admin rights) into `%LOCALAPPDATA%\Programs\necoder`, with a Start menu entry, a desktop shortcut, **Open with necoder** in the Explorer context menu and `necoder` on PATH:

```powershell
irm https://necoder.com/install.ps1 | iex
```

Or download from [Releases](https://github.com/iKora128/necoder/releases/latest):

- `necoder-windows-x64-setup.exe`: the same installer, with a checkbox for each option.
- `necoder-windows-x64.zip`: the portable build. Unzip it and double-click `necoder.exe`. Keep the other files next to it.

If a downloaded file shows **"Windows protected your PC"**, click **More info → Run anyway**. It is shown once. The PowerShell line does not trigger it.

**Updates**: necoder tells you when a new version is out and opens the release page. Run the same command (or installer) again.

**Where things are**: settings in `%APPDATA%\necoder`, history and logs in `%LOCALAPPDATA%\necoder`. Uninstall from **Settings → Apps**; those folders stay.

## Linux (Ubuntu / Debian)

**Preview.** Ubuntu 22.04 or later, Debian 12 or later (other distributions with glibc 2.35 or later should work). x86_64 or arm64. X11 or Wayland.

Run this in a terminal. It installs for your user only (no sudo):

```sh
cd "$(mktemp -d)" && wget -qO- "https://github.com/iKora128/necoder/releases/latest/download/necoder-linux-$(uname -m | sed s/aarch64/arm64/).tar.gz" | tar -xz && ./necoder/install.sh
```

With `curl` instead of `wget`: replace `wget -qO-` with `curl -fsSL`.

Or download `necoder-linux-x86_64.tar.gz` / `necoder-linux-arm64.tar.gz` from [Releases](https://github.com/iKora128/necoder/releases/latest), extract it, and run `./necoder/install.sh`.

`install.sh` puts:

| What | Where |
|---|---|
| necoder | `~/.local/lib/necoder/` |
| the `ne` command | `~/.local/bin/ne` |
| app list and dock entry, icon | `~/.local/share/applications/dev.necoder.editor.desktop`, `~/.local/share/icons/hicolor/512x512/apps/` |

Then open **necoder** from your app list, or run `ne .` in a terminal. If `~/.local/bin` did not exist before, log out and back in once so that `ne` is on your PATH.

**Updates**: necoder tells you when a new version is out and opens the release page. Run the same command again.

**Uninstall**: `~/.local/lib/necoder/install.sh --uninstall`. Settings (`~/.config/necoder`) and history (`~/.local/share/necoder`) stay.

**Where things are**: settings in `~/.config/necoder`, history in `~/.local/share/necoder`, logs in `~/.local/state/necoder/logs`. API keys for connections are kept in your keyring (GNOME Keyring / KWallet).

**Not on Linux yet**:

- PDF, HTML preview and the Web tab open in your browser or default app instead of inside necoder. Design Mode (picking an element on a page for an agent) is not available.
- No notification sound and no unread badge on the dock.

### Build from source (Linux)

```sh
sudo apt install build-essential libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev \
  libxcb1-dev libzstd-dev libasound2-dev libfontconfig1-dev libfreetype6-dev libssl-dev
git clone https://github.com/iKora128/necoder.git && cd necoder
cargo run --release -p necoder   # the Rust toolchain is pinned by rust-toolchain.toml (rustup fetches it)
```

`./scripts/bundle-linux.sh` makes the same tar.gz as Releases in `dist/`.

## After installing

**AI**: install and log in to the CLI of any one agent you like: Claude Code, Codex, GitHub Copilot, Qwen Code, OpenCode, Kimi CLI or Grok Build. **Settings → AI Agents** shows which ones were found. No agent is required; with every agent off, necoder works as a plain editor.

**Something broke?** **Help → Report a Bug** pre-fills an issue.

---

# necoder のインストール

[macOS](#macos-1) · [Windows](#windows-1) · [Linux（Ubuntu / Debian）](#linuxubuntu--debian) · [インストールのあと](#インストールのあと) · [English](#install-necoder)

ダウンロードはすべて [GitHub Releases](https://github.com/iKora128/necoder/releases/latest) にあります。necoder は自由ソフトウェア（AGPL-3.0）で、テレメトリは一切ありません。

## macOS

**macOS 13 以降・Apple Silicon。**

1. [Releases](https://github.com/iKora128/necoder/releases/latest) から `necoder.dmg` をダウンロードします。
2. 開いて **necoder** を **アプリケーション** へドラッグします。

Apple の署名と公証を受けています。アップデートはアプリが Releases から取ってきて、Apple の署名を確かめてから入れます。

**`ne` コマンド**: **設定 → コマンドライン** の **インストール** を押します（パスワードを 1 回聞かれます）。`/usr/local/bin` に入り、`ne .` で今のフォルダを開けます。

**置き場**: 設定・履歴・ログは `~/Library/Application Support/necoder/` にあります。アンインストールは、アプリケーションの necoder をゴミ箱へ入れるだけです（このフォルダは残ります）。

## Windows

**Windows 10 以降・x64。**

PowerShell で次の 1 行を実行します。自分のユーザーだけに入り（管理者権限は不要）、置き場は `%LOCALAPPDATA%\Programs\necoder` です。スタートメニュー・デスクトップのショートカット・エクスプローラの右クリック「necoder で開く」・PATH の `necoder` まで揃います:

```powershell
irm https://necoder.com/install.ps1 | iex
```

[Releases](https://github.com/iKora128/necoder/releases/latest) から取ることもできます:

- `necoder-windows-x64-setup.exe`: 同じインストーラです。項目ごとにチェックで選べます。
- `necoder-windows-x64.zip`: ポータブル版です。展開して `necoder.exe` をダブルクリックします。ほかのファイルは同じ場所に置いたままにしてください。

ブラウザで落としたファイルで **「Windows によって PC が保護されました」** と出たら、**詳細情報 → 実行** を押します（初回だけ）。PowerShell の 1 行では出ません。

**アップデート**: 新しいバージョンが出るとアプリが知らせ、リリースのページを開きます。同じコマンド（かインストーラ）をもう一度実行してください。

**置き場**: 設定は `%APPDATA%\necoder`、履歴とログは `%LOCALAPPDATA%\necoder`。アンインストールは **設定 → アプリ** から（これらのフォルダは残ります）。

## Linux（Ubuntu / Debian）

**プレビュー版です。** Ubuntu 22.04 以降・Debian 12 以降（glibc 2.35 以降のほかのディストリビューションでもたぶん動きます）。x86_64 / arm64。X11 / Wayland。

ターミナルで次の 1 行を実行します。自分のユーザーだけに入ります（sudo は不要）:

```sh
cd "$(mktemp -d)" && wget -qO- "https://github.com/iKora128/necoder/releases/latest/download/necoder-linux-$(uname -m | sed s/aarch64/arm64/).tar.gz" | tar -xz && ./necoder/install.sh
```

`wget` の代わりに `curl` を使うなら、`wget -qO-` を `curl -fsSL` に置き換えてください。

[Releases](https://github.com/iKora128/necoder/releases/latest) から `necoder-linux-x86_64.tar.gz` / `necoder-linux-arm64.tar.gz` を取り、展開して `./necoder/install.sh` を実行しても同じです。

`install.sh` が置くもの:

| 何 | どこ |
|---|---|
| necoder 本体 | `~/.local/lib/necoder/` |
| `ne` コマンド | `~/.local/bin/ne` |
| アプリ一覧とドックの登録・アイコン | `~/.local/share/applications/dev.necoder.editor.desktop`、`~/.local/share/icons/hicolor/512x512/apps/` |

あとはアプリ一覧の **necoder** か、ターミナルの `ne .` で開けます。`~/.local/bin` がそれまで無かった場合は、一度ログインし直すと `ne` が PATH に入ります。

**アップデート**: 新しいバージョンが出るとアプリが知らせ、リリースのページを開きます。同じコマンドをもう一度実行してください。

**アンインストール**: `~/.local/lib/necoder/install.sh --uninstall`。設定（`~/.config/necoder`）と履歴（`~/.local/share/necoder`）は残ります。

**置き場**: 設定は `~/.config/necoder`、履歴は `~/.local/share/necoder`、ログは `~/.local/state/necoder/logs`。接続の API キーはキーリング（GNOME キーリング / KWallet）に入ります。

**Linux でまだできないこと**:

- PDF・HTML のプレビュー・Web タブは、necoder の中ではなくブラウザか既定のアプリで開きます。Design Mode（ページの要素を選んでエージェントに渡す）は使えません。
- 通知音と、ドックの未読バッジはありません。

### ソースからビルド（Linux）

```sh
sudo apt install build-essential libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev \
  libxcb1-dev libzstd-dev libasound2-dev libfontconfig1-dev libfreetype6-dev libssl-dev
git clone https://github.com/iKora128/necoder.git && cd necoder
cargo run --release -p necoder   # Rust のツールチェインは rust-toolchain.toml で固定（rustup が自動で取ります）
```

`./scripts/bundle-linux.sh` で、Releases と同じ tar.gz が `dist/` にできます。

## インストールのあと

**AI**: 好きなエージェントの CLI をどれか 1 つ入れてログインしてください（Claude Code・Codex・GitHub Copilot・Qwen Code・OpenCode・Kimi CLI・Grok Build）。**設定 → AI エージェント** で見つかったものが分かります。どれも必須ではなく、全部オフなら普通のエディタとして使えます。

**困ったら**: **ヘルプ → バグを報告** で issue の下書きができます。
