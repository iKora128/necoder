# necoder Remote

Mac / Windows に対応。PC 側のホストは necoder 本体に入っていて（`ne remote`・`crates/remote_control`・Rust）、**Node.js などの実行環境は要りません**（2026-12-10 まで Node.js 22 以上が必要だった）。
Windows では既存 GUI と同じユーザー別名前付きパイプへ接続します。ホストの保存先は `%LOCALAPPDATA%\necoder\remote`。Windows の ACL を作成ユーザーと SYSTEM に限定し、ホスト管理 API にも端末内の秘密による認証を要求します。
Windows も `necoder.exe` だけで動きます（以前 exe の隣へ同梱していた `control/host.mjs` は不要）。名前付きパイプの管理用の口は Windows の CI（`cargo test --workspace`）で確かめていますが、Windows 実機での起動・ACL・GUI との接続の確認は別途必要です。
`ne remote ...` が未インストールなら `necoder.exe remote ...` を使用できます。
GUI との IPC は GUI と同じ口（`crates/control_transport`・unix socket / 名前付きパイプ）、ACL は [Microsoft の DirectorySecurity](https://learn.microsoft.com/en-us/dotnet/api/system.security.accesscontrol.directorysecurity) を参照。

Mac の necoder をスマホの PWA から操作する独立した Cloudflare Worker。
既存の necoder.com の LP は変更せず、control.necoder.com に配置します。

## 構成

スマホ PWA → HTTPS / WebSocket → Cloudflare Durable Object ← outbound WebSocket ← Mac のホスト → Unix socket → necoder / ACP agent。
Mac に受信用ポートや SSH を公開しません。コード実行・セッション・履歴の正本は Mac にあります。
既存の ACP セッションを操作するため、別の Claude / Codex プロセスをスマホ用に二重起動しません。

## セットアップ

使う側に必要なのは **更新版 necoder だけ**です。Node.js も、アカウント登録も Cloudflare も要りません。

```sh
ne remote init
ne remote pair iPhone
```

資格情報（room id・host/phone token・E2E の長期鍵）は**すべて Mac がローカルで生成**します。
リレーは token の SHA-256 ハッシュしか持たず、E2E の鍵は QR のフラグメント（`#`）にしか載りません。
サインアップ・OAuth・ユーザーレコードは存在しません（DECISIONS 2026-07-25「QR がそのまま資格情報＝アカウント不要」）。

### リレーを自分で運用する場合

既定は `https://control.necoder.com`。self-host するなら `ne remote init https://<自分のorigin>` で差し替えます。

```sh
cd relay
npm ci
npm run build
npm run check
npm test
cf auth login
npm run deploy:check   # cf deploy --dry-run（束ね先と Durable Object の宣言を確かめる）
npm run deploy         # npm run build && cf deploy
```

デプロイは Cloudflare の `cf` CLI で行います（wrangler は使いません）。Worker の設定は `cloudflare.config.ts`、
vite の設定は `vite.config.js` です。自分の origin で運用する時は、`cloudflare.config.ts` の `domains` と
`APP_ORIGIN` を自分の値に替えてください。`cf` は作業したフォルダに `.cloudflare/`（ビルドの出力）を作ります
（`.gitignore` 済み）。

部屋作成（`POST /api/rooms/…`）はアカウント不要の開かれた入口なので、濫用対策は 3 枚で持ちます。
① Workers のレート制限 binding で IP あたり 5 回/60s（`cloudflare.config.ts` の `ROOM_LIMITER`）
② 未ペア部屋は 300 秒で `alarm()` が `deleteAll()`（量産しても残らない）
③ 足りなくなったら `POW_DIFFICULTY` を 20 前後へ上げる（既定 0＝無効）。
ホストは pair のたびに `/api/health` の `difficulty` を読んで PoW を計算するので、**ホストを配り直さずに**効きます。
ペアリングは一生に数回なので 1〜2 秒の CPU は体感に出ません。
運用側は Cloudflare Notifications で Workers / Durable Objects の使用量に請求アラートを設定してください。

```sh
ne remote init https://control.necoder.com
ne remote pair iPhone
ne remote status
ne remote revoke <device-id>
ne remote stop
```

開発時は `ne remote` の代わりに `cargo run -p necoder -- remote …`、GUI を含まない `cargo run -p remote_control --example remote_host -- …` を使えます。
`init` は既存の設定・鍵を上書きしません。設定は `~/.necoder/remote/config.json`、端末情報は `devices.json` に保存（ディレクトリ 0700、ファイル 0600）。
`pair` はホストを必要に応じてバックグラウンド起動します。Mac 再起動後は `ne remote start` を実行してください。
`NECODER_REMOTE_HOME` でホストの状態保存先、`NECODER_GUI_SOCK` で接続先 GUI socket / 名前付きパイプを変更できます。GUI の `NECODER_HOME` は IPC のパスを変えません。
`ne remote pair iPhone <task-id> ...` は指定プロジェクトだけを共有します。省略すると、その時点で開いているプロジェクトだけを共有します。
後から開いた別プロジェクトは自動共有されません。端末追加は最大 8 台、QR は 5 分で期限切れです。

iPhone はまず固定 HTTPS URL を Safari で開き「ホーム画面に追加」。**QR はホーム画面アプリの中の「QRを読み取る」で読み取ります**。
**iOS のカメラアプリで読むと Safari が開き、ホーム画面 PWA とは保存領域が別なのでペアリングが引き継がれません**（iOS に PWA 向けの universal link は無い）。だからアプリ内で読む。
QR の中身はこの origin のペアリング URL 以外を受け付けません。カメラを拒否した／使えない端末には URL 貼り付けの導線が開きます。
デコーダ（jsQR・Apache-2.0）は `public/jsqr.mjs` としてビルド時に生成し、**スキャンを開いた時だけ動的 import** します（起動時には読みません）。
通知はホーム画面に追加した対応 iOS とユーザーの明示許可が必要です。複数 Mac の通知を同じ PWA で使う場合は各 Mac の VAPID 鍵を揃えてください。

## 操作と切断

更新版の歯車メニューにある「スマホ連携」から、ターミナルなしでQRを発行できます。
発行時に開いている全プロジェクトを共有します。画面からURLのコピー、QRの非表示、再発行が可能です。
QRは5分で自動的に表示を終了します。「隠す」だけでは未使用QRは期限まで有効です。
初回ホスト設定（`ne remote init`）は必要です。設定画面で発行したQR画像やURLをファイルやログへ出力しません（接続鍵の保護ファイル保存は従来どおり行います）。

プロジェクト / スレッド一覧、直近の会話、指示送信、新規スレッド（エージェント・モデル・思考量・権限モードを選べる）、スレッドの設定の変更、実行中断、追跡ファイルの Git diff、今回だけの実行許可・拒否、選択式質問への回答に対応します。
常時許可、任意 shell、任意ファイルの読み書き、設定変更は公開 API に含めません。
実行中の追加指示は、いったん中断するか完了後に送信してください。ローカルの agent に設定済みの権限モードは継続し、bypass モードを PWA が強制的に承認必須に変えるわけではありません。逆に、承認を聞かずに進めるモード（bypass・full-access・yolo）へは PWA から上げられません（Mac で今そのモードのスレッドだけ、そのまま選べます）。
承認に必要な入力・差分が取得できない、または大きすぎる場合、スマホでは許可できません。Mac で確認してください。
本文は直近 60 項目、各 4 KB に制限。許可対象の差分を黙って切り詰めることはありません。
Git diff は HEAD と追跡ファイルの比較で、未追跡ファイルは含みません。

PWA を閉じても Mac の処理は PWA から独立しています。復帰時は新しい暗号セッションを作り、Mac から最新状態を再取得します。
Mac のスリープ・電源断・回線断の間は操作できません。Mac 自体の回線断は agent の API 通信も止める可能性があります。
**電源に挿さっていて、ペアリング済みの端末が 1 台でもある間、ホストが `caffeinate -i -s` で idle sleep を止めます**（mac のみ）。
外から繋ぐのが目的なので「繋がっている間だけ」では意味が無い — 寝てしまうと外から起こす手段がないため、ペアリングが生きている間ずっと掴みます。
**電池駆動の間は掴みません**（ノートを鞄の中で起こし続けて電池を溶かさないため）。電源を抜き差しすると 30 秒以内に追従します。
ディスプレイのスリープは止めません（画面は普通に消えます）。root は要求しません。
現在の状態は `ne remote status` の `keeps_awake` / `on_ac_power` / `sleeps_on_lid_close` で確認できます。
`ne remote stop` か全端末の revoke で外れ、`config.json` に `"keepAwake": false` を書けば掴みません。
**ノート PC の蓋を閉じるスリープは止まりません**（power assertion の対象外）。蓋のある機種は `ne remote pair` と `ne remote status`（`sleeps_on_lid_close`）で申告します。
蓋を閉じたまま使うなら **AC 電源 + 外部ディスプレイの clamshell**（Apple の想定する唯一の常道）か、`sudo pmset -a disablesleep 1`。
後者は **root・システム全体・再起動を跨いで永続**で、鞄の中で発熱し電池も溶かすため necoder からは実行しません（外すのは `sudo pmset -a disablesleep 0`）。
常時繋がる必要があるなら、ホストはノートではなく据え置き機に置いてください。Windows / Linux の keep-awake は未対応（`SetThreadExecutionState` / `systemd-inhibit` が必要）。
回線復旧後にホストが再接続します。GUI 再起動は別世代として扱い、古い承認は拒否します。
命令の期限は 25 秒。オフライン中の命令はキューに入れず、勝手に再送しません。
受付記録を IPC より前に永続化し、同じ request ID の二重実行を防ぎます。クラッシュ等で結果不明の場合は会話を確認してから再操作してください。
Mac が 30 日間 room を更新できないと relay room は期限切れになり、再ペアリングが必要です。

## セキュリティと運用

ペアリングの共有秘密で相互認証し、接続ごとの P-256 ECDH + HKDF + 方向別 AES-GCM を使用します。
PWA（`public/crypto.mjs`）とホスト（`crates/remote_control` の `channel`）の値の一致は `crates/remote_control/testdata/vectors.json` で固定しています（`scripts/remote-vectors.mjs` が crypto.mjs そのものから作り、`npm test` と `cargo test -p remote_control` の両方が確かめる）。
連番とセッション識別子で改ざん・再送・別接続からの流用を拒否します。ペアリング成功時に QR の秘密を別の長期鍵へ置換します。
Cloudflare は通信内容の復号鍵を持ちませんが、接続元・時刻・通信量は観測でき、通信を止めることはできます。
PWA の配信元や Cloudflare アカウントを乗っ取られると、改変 JS によって端末内の鍵を盗まれるリスクは残ります。
Cloudflare アカウントの MFA、最小権限のデプロイ資格情報、Mac のディスク暗号化とロックを推奨します。独立した暗号 / セキュリティ監査済みではありません。
PWA の保存鍵は IndexedDB の非抽出 CryptoKey で暗号化しますが、同じ origin の悪意ある JS に対する保護ではありません。
紛失時や覚えのない端末は、Mac の 設定 › スマホ連携 › 登録済みの端末 で削除します（`ne remote revoke <id>` と同じ）。回線断中やホスト停止中でもローカルのアクセス権を直ちに失効します。スマホの「接続を削除」だけでは Mac 側の登録は失効しません。
Push は 3 種類です: 承認・質問を待っている時（「エージェントが回答を待っています」）と、走っていたスレッドが終わった時（「エージェントが作業を終えました」・承認 / 質問待ちや切断は含めない）と、ほかの端末が新しく登録された時（「新しい端末が登録されました」・離席中に Mac の前で登録されても手元で気付けるように）。本文は種類だけで、会話・コード・プロジェクト名を含めません（端末の表示文は Service Worker の固定文）。通知の配信は OS と push service 次第であり、保証されません。
リレーは hibernation、サイズ / レート制限、期限付き room を使用。アカウント全体の料金上限や DDoS 予算保証ではありません。
費用は契約プラン・通信回数・DO ストレージ利用量によります。Cloudflare の利用状況を確認し、必要なら課金アラートを設定してください。
既存の necoder.com のサブドメインと Cloudflare 管理証明書を使うため、この構成のための別ドメイン購入は不要です。

## 検証

```sh
npm run check
npm test
npm run build
npx playwright install chromium webkit
npm run test:browser
```

ブラウザ統合テストはローカル Worker と隔離された fake GUI、本物のホスト（`cargo build -p remote_control --example remote_host`・`test/rust-host.mjs`）を起動し、ペアリング・操作・切断復旧・承認・失効を検証します。
ホストの単体試験（暗号のテストベクタ・命令の検査・受付記録・Push・状態ファイル・管理用の口）は `cargo test -p remote_control` です。
`npm run test:native` は `target/debug/necoder` を一時設定・一時 Git repo で起動し、実 GUI IPC を検証します（Mac 専用。ユーザーの GUI を終了しません）。
`npm run test:production` は本番 relay（`NECODER_RELAY_ORIGIN` で変更可）に隔離した状態の本物のホストから一時 room を作成し、ダミー状態の暗号化通信と不正命令拒否を検証した後、room を削除します。実プロジェクトや登録済み端末を操作しません。
実機 iPhone のホーム画面インストール、通知許可 / 配信、OS バックグラウンド復帰は別途実機で確認してください。
ホストは necoder 本体に入っているので、アプリの配布物（.app / zip / tar.gz）に同梱する物はありません。
公開する relay の対応ソースはビルド時に source.tar.gz として生成し、PWA からダウンロードできます。
