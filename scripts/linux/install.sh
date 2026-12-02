#!/bin/sh
# necoder を Linux（Ubuntu / Debian など）の利用者のフォルダへ入れる。sudo は要らない。
# Install necoder for the current user on Linux (Ubuntu / Debian etc). No sudo needed.
#
#   ./install.sh              入れる / 更新する（install or update）
#   ./install.sh --uninstall  消す（設定と履歴は残す / keeps your settings and history）
#
# 入る場所 / What goes where:
#   ~/.local/lib/necoder/                                 本体（this folder's contents）
#   ~/.local/bin/ne                                       ターミナルの `ne` コマンド
#   ~/.local/share/applications/dev.necoder.editor.desktop  アプリ一覧とドックの登録
#   ~/.local/share/icons/hicolor/512x512/apps/dev.necoder.editor.png
set -eu

source_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
data_home=${XDG_DATA_HOME:-$HOME/.local/share}
install_dir=$HOME/.local/lib/necoder

if [ "${1:-}" = "--uninstall" ]; then
    if [ -x "$install_dir/necoder" ]; then
        "$install_dir/necoder" uninstall-cli || true
    fi
    rm -rf "$install_dir"
    rm -f "$data_home/applications/dev.necoder.editor.desktop"
    rm -f "$data_home/icons/hicolor/512x512/apps/dev.necoder.editor.png"
    echo "necoder を削除しました（設定と履歴は ~/.config/necoder と ~/.local/share/necoder に残っています）"
    echo "necoder was removed (settings and history stay in ~/.config/necoder and ~/.local/share/necoder)"
    exit 0
fi

if [ ! -x "$source_dir/necoder" ]; then
    echo "error: $source_dir/necoder がありません（tar.gz を展開したフォルダで実行してください）" >&2
    echo "error: $source_dir/necoder not found (run this from the extracted folder)" >&2
    exit 1
fi

# 実行中でも置き換えられるよう、別名で用意してから入れ替える（使用中のファイルを上書きしない）。
staging="$install_dir.new.$$"
rm -rf "$staging"
mkdir -p "$(dirname -- "$install_dir")"
cp -R "$source_dir" "$staging"
rm -rf "$install_dir"
mv "$staging" "$install_dir"

"$install_dir/necoder" register-desktop
"$install_dir/necoder" install-cli

echo
echo "necoder をインストールしました。アプリ一覧の「necoder」か、ターミナルで ne . で開けます。"
echo "necoder is installed. Open it from your app list, or run: ne ."
# ~/.local/bin が PATH に無い時の案内は install-cli が出す。
