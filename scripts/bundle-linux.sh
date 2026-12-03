#!/usr/bin/env bash
# Linux 版の配布物 `dist/necoder-linux-<arch>.tar.gz` を作る（docs/INSTALL.md・release.yml の linux ジョブ）。
#
#   ./scripts/bundle-linux.sh            release ビルドから作る
#   ./scripts/bundle-linux.sh --skip-build   ビルド済みの target/release/necoder を使う（CI）
#
# 中身（展開すると necoder/ フォルダ 1 つ）:
#   necoder                       本体
#   install.sh                    ~/.local へ入れる（sudo 不要・scripts/linux/install.sh）
#   remote/<triple>/necoder-remote-server   Remote SSH の接続先へ送り込む Linux 用サーバ
#                                 （host::ssh_link の `<exe のフォルダ>/remote/<triple>/` 探索先）
#   control/host.mjs              Remote control（`ne remote`・cli.rs の `<exe のフォルダ>/control/`）
#   LICENSE / THIRD_PARTY_NOTICES.md / licenses/
#
# Linux 用 remote server は `target/<triple>/release/necoder-remote-server` から拾う。
# `NECODER_REQUIRE_REMOTE_SERVERS=1`（CI）なら無い時に止める。
set -euo pipefail
cd "$(dirname "$0")/.."

SKIP_BUILD=0
for argument in "$@"; do
    case "$argument" in
        --skip-build) SKIP_BUILD=1 ;;
        *) echo "unknown option: $argument" >&2; exit 2 ;;
    esac
done

case "$(uname -m)" in
    x86_64) ARCH=x86_64 ;;
    aarch64 | arm64) ARCH=arm64 ;;
    *) echo "error: 対応していない CPU: $(uname -m)" >&2; exit 1 ;;
esac

if [ "$SKIP_BUILD" = 0 ]; then
    cargo build --release -p necoder
fi
BIN=target/release/necoder
test -x "$BIN" || { echo "error: $BIN が無い" >&2; exit 1; }

if [ ! -f relay/dist/host.mjs ]; then
    (cd relay && npm ci && npm run build)
fi

STAGE=dist/linux-stage/necoder
rm -rf dist/linux-stage
mkdir -p "$STAGE/control" "$STAGE/licenses"
cp "$BIN" "$STAGE/necoder"
strip "$STAGE/necoder" 2>/dev/null || true
cp scripts/linux/install.sh "$STAGE/install.sh"
chmod +x "$STAGE/install.sh" "$STAGE/necoder"
cp LICENSE "$STAGE/LICENSE"
cp THIRD_PARTY_NOTICES.md "$STAGE/THIRD_PARTY_NOTICES.md"
cp third_party/licenses/*.txt "$STAGE/licenses/"
cp relay/dist/host.mjs relay/dist/THIRD_PARTY_LICENSES.txt "$STAGE/control/"

for triple in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
    artifact="target/$triple/release/necoder-remote-server"
    if [ -f "$artifact" ]; then
        mkdir -p "$STAGE/remote/$triple"
        cp "$artifact" "$STAGE/remote/$triple/necoder-remote-server"
        chmod +x "$STAGE/remote/$triple/necoder-remote-server"
        echo "  remote server 同梱: $triple"
    elif [ "${NECODER_REQUIRE_REMOTE_SERVERS:-0}" = "1" ]; then
        echo "error: Linux 用 remote server が無い: $artifact" >&2
        exit 1
    else
        echo "warning: Linux 用 remote server が無いので同梱しない（$artifact）。Remote SSH の初回の配備ができません" >&2
    fi
done

OUT="dist/necoder-linux-$ARCH.tar.gz"
tar -C dist/linux-stage -czf "$OUT" necoder
echo "→ $OUT ($(du -h "$OUT" | cut -f1))"
