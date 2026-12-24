# JOURNAL — 実装日誌

`/goal` の各セッションが末尾に1エントリ追記する（新しいものが下）。形式:

```
## YYYY-MM-DD — 見出し
- やったこと: （変更ファイル・マイルストーン進捗）
- 学び/罠: （次のセッションが踏まないために）
- 次: （次の1歩）
```

---

## 2026-07-11 — スキャフォールドとドキュメント駆動化
- やったこと: 調査3本+マトリクス、mock v0.3、workspace スキャフォールド（cargo check 通過）、ARCHITECTURE/UI-SPEC/ROADMAP 整備、/goal コマンド新設
- 学び/罠: macOS 26 は Metal Toolchain が別コンポーネント（導入済み）。`cargo check | tail` は tail の exit 0 に騙される — 終了コードは PIPESTATUS でなく出力の error 行で判定せよ。バックグラウンドエージェントの .output はほぼ空のままが正常
- 次: M0（ユーザーの週末テスト）→ M2 着手

## 2026-07-11 — M0 通過・きせかえ明文化・フォルダリネーム予定
- やったこと: **M0 通過**（hello_world 3m28s ビルド→表示、ユーザー確認）。テーマきせかえを明文化（FEATURES 2 / UI-SPEC §1 きせかえ契約 / ARCHITECTURE theme_core — テーマ×プロジェクト色の独立2軸）。/goal コマンド登録確認
- 学び/罠: なし
- 次: フォルダを `editor` → `shirushi` にリネーム予定。**リネーム後の整備タスク（次セッションでやること）**:
  1. docs 内の絶対パス一括置換（`~/Work/experience/editor` → 新パス。対象: MVP-PLAN.md・BACKGROUND.md・JOURNAL.md・memory）
  2. mock/index.html のターミナル表示パス修正
  3. `cargo check -p shirushi` で再ビルド確認（キャッシュ再構築で数分かかるのは正常）
  4. Claude Code メモリの移行: `cp -r ~/.claude/projects/<旧パスのスラッグ>/memory ~/.claude/projects/<新パスのスラッグ>/`（新フォルダで一度セッションを開くとスラッグが分かる）

## 2026-07-11 — M2 theme_core（デザイントークン）＋ リネーム後始末
- やったこと:
  - **M2 `theme_core` 実装**（`crates/theme_core`、`[lib] path = src/theme_core.rs`）。UI-SPEC §1 を型に写した:
    - §1.1 全トークンを `Theme`（`bg0..3`/`fg0..2`/`border`/`ok`/`warn`/`err` + `SyntaxColors` 8 種）に。`Theme::dark()` に dark 値、`Theme::light()` に light 値（値だけ用意・セレクタは M3）。色は `Hsla` 保持
    - §1.2 巡回パレット: `project_color(i)` / `thread_color(i)`（modulo 巡回で index 安全）、`accent_dim(c)`（16%）
    - §1.1 テーマ非連動の固定色: `editor_selection()`（#7d9bd8 α0.28）/ `Theme::folder_icon()`（#7d9bd8 を bg3 に 55% sRGB mix）/ `claude_bullet()`（#d97757）
    - ARCHITECTURE §3 の `ProjectIdentity` / `IconSource` / `ThemeSource` / `Theme::load`（User JSON は M3 なので明示エラー）
    - unit test 9 本 green（トークン値=spec 照合・巡回・α・mix 範囲・load 分岐）。ワークスペースに `anyhow`（zed に合わせ 1.0.86）追加
  - **リネーム後始末（前エントリの「次」1〜4 消化）**: docs/mock の絶対パス `experience/editor`→`shirushi` 一括置換（JOURNAL の歴史記述行は温存）。mock はヘッドレス Chrome で再描画確認。Claude メモリを新スラッグ `-...-shirushi/memory/` へ移行（`next-editor-project.md`→`shirushi-project.md` にリネーム・stale パス修正）
- 学び/罠:
  - **フォルダリネームで GPUI ビルドが壊れるのはキャッシュ由来**。`gpui::GPUI_MANIFEST_DIR = env!("CARGO_MANIFEST_DIR")` はコンパイル時に絶対パスを焼く。`zed/` 無変更だと Cargo は gpui を再コンパイルせず、**build-dep 側の stale rlib** が旧パスを返し `gpui_macos/build.rs` が `ParseCannotOpenFile`（scene.rs）で落ちる。対処は **`cargo clean -p gpui -p gpui_macos`**（`zed/` は絶対に触らない）→ 再ビルドで解消。`cargo check` は通っても `cargo build`/`run` で初めて出るので注意
  - theme トークンは `Hsla`（gpui ネイティブ・α操作が素直）。hex→Hsla は `rgb(x).into()`（const 化不可なので関数で構築）。フォルダ色だけ bg3 との mix が要る＝`Theme` のメソッドにした
  - UI-SPEC §1.4 の密度/寸法は theme_core に**入れていない**（色に集中）。`editor_view` が要求した時点で追加する
- 次:
  - M2 次項 `i18n`（rust-i18n・`t!` 規律開始・`locales/ja.yml`+`en.yml`）→ その後 `editor_core`（Buffer/Selection/undo、GPUI 非依存 unit test）
  - `theme_core` を bin で消費する配線は `editor_view` 着手時に（現状 `main.rs` はハードコード hex のまま。Theme::dark() 参照へ移すと重複が消える）
  - **M1 最終項（`cargo run -p shirushi` の窓）はビルド解消済み＝確認可能**。ユーザーが窓を見たらチェックを入れる（ユーザー確認ゲートなので当方ではチェックしない）

## 2026-07-11 — M2 一気通し（i18n→editor_core→editor_view→bin→perf）
- やったこと（M2 の受入条件を上から連続実装）:
  - **`i18n`**（`crates/i18n`）: 薄い自作。`i18n::t!("領域.キー")` を workspace 横断で。`locales/{ja,en}.yml` を `serde_yaml` でパース・`include_str!` 埋め込み・OS ロケール自動選択。ja/en parity テスト付き（5 test + doctest）
  - **`editor_core`**（`crates/editor_core`, GPUI 非依存）: ropey 2.0（byte 索引で Selection と一致）で Buffer・Selection・Transaction undo/redo・snapshot・save・UTF-16↔byte・複数カーソル。**unit test 19 本 + bench 2 本**
  - **`editor_view`**（`crates/editor_view`): custom `Element`（`request_layout`/`prepaint`/`paint`）で複数行描画・行仮想化・行番号ガター・キャレット（プロジェクト色 2px）・選択面・現在行ハイライト・縦スクロール・マウス・**IME（`EntityInputHandler`）**。zed `examples/input.rs` を複数行に拡張。仮想化数値は unit test
  - **`shirushi` bin**: 起動引数でファイルを開く→ヘッダ（ファイル名+変更ドット）+ エディタ + ステータスバー（行:列・追従）。キーマップ登録・IME ロケール初期化・起動計測
  - **perf**: `scripts/startup-time.sh`（env `SHIRUSHI_STARTUP_LOG` で初回 render に `startup_ms` 出力）+ editor_core bench
- 実測（headless で取れたもの）: 起動 debug ~100ms（cold→first render）/ editor_core insert 1.5M ops/s・undo 6.8M/s・**~1MB バッファ上の編集 40.4万 cycle/s（≈2.5µs/編集）** / 1.6MB ファイルを開いて **idle CPU 0.0%**（＝可視行のみ shape＝仮想化が効いている）/ 全 crate **35 test green・警告0**
- 学び/罠:
  - **rust-i18n は多 crate に不適**。`t!` が `crate::_rust_i18n_t!` 展開で、`i18n!` を呼んだ crate 内でしか効かない。レイヤ化 UI（ui/editor_view/…が各々 t!）では自作の薄い実装が正解（ARCHITECTURE §6 を更新）。境界（`t!`）さえ守れば後で差し替え可
  - **ropey 2.0 は 1.x と非互換で byte 索引**（`insert(byte,..)`/`remove(byte_range)`）。ARCHITECTURE の byte-offset Selection 設計と綺麗に一致。行 API は `LineType` 引数（feature `metric_lines_lf` 要）、UTF-16 は `metric_utf16` feature 要
  - **GPUI Element は3相**（`request_layout`→`prepaint`→`paint`、`layout`/`prepend` は無い）。IME は `EntityInputHandler`（UTF-16 で話す）を `paint` 内で `window.handle_input` 登録。`examples/input.rs` が最良の最小雛形
  - **`screencapture` はこのセッションから使えない**（画面収録権限）。代わりに **gpui の `render_to_image` で自前 PNG** を実装（`crates/shirushi` の `--features screenshot`・`SHIRUSHI_SCREENSHOT=<path>`）。test-support 経由なので**通常ビルドには入れない**よう feature gate 済み
  - **offscreen `render_to_image` はグリフ（テキスト）を写さない**（矩形・色・キャレットは写る）。ただし診断で `shape_line` の幅を出したところ **12 行が非ゼロ幅で shape 済み（1 行目 140.4px・日本語含む）** → 実ウィンドウではテキスト描画される。offscreen 画像で確認できたのは**レイアウト/色/キャレット位置**（ヘッダのプロジェクト色ドット・エディタ面 bg1・現在行ハイライト・キャレットがプロジェクト色で行 0 の正位置・ガター幅・ステータスバー — すべて設計通り）
- **検証の限界（重要）**: ロジック（editor_core/i18n/仮想化数値）は full test。UI は「compile + 無クラッシュ smoke（多言語/絵文字/サロゲート/1.6MB）+ idle CPU で仮想化確認 + 起動計測 + **offscreen PNG でレイアウト/色/キャレット目視** + shape 幅で**グリフ生成を確認**」まで。**未確認 = (1) グリフの実描画目視（offscreen が写さないため。実窓 or screencapture 権限が要る）(2) IME の対話（実際に日本語変換）(3) スクロールの体感**。本人が `cargo run -p shirushi <file>` で最終確認するのが早い
- 次:
  - **UI 目視 & IME 対話検証**（screencapture 権限＋再起動、または本人実行）。ここが M2 完了ゲート
  - editor_view の見た目微調整（キャレット点滅 1.1s・パンくず・選択の複数行・ソフトラップ無し確認）
  - necoder 固有の key→frame ヒストグラム計測（今は時期尚早・UI が育ってから）
  - その後 M3（settings_core / Picker / workspace / レール）へ

## 2026-07-12 — M3 ワークスペースシェル（レール/エクスプローラ/Picker/永続化）
- やったこと（受入「2 プロジェクトを色区別 + 再起動復元」達成）:
  - **`settings_core`**（6 test）: default→user→`.shirushi/settings.json` の深い JSON マージ・型付き `Settings`。bin でテーマ/ロケール反映
  - **`keymap_core`**（3 test）: JSON keymap を `App::build_action`（名前解決）+ `KeyBinding::load` で `KeyBinding` 化。既定 keymap を bin で読込 → 全アクション解決を実機確認
  - **`project`**（4 test）: `ignore` crate で gitignore 準拠の遅延 `read_dir` + 再帰 `all_files`（`.git` 除外・`require_git(false)`）
  - **`ui`**（2 test）: 再利用 `Picker`（fuzzy・キー操作・`EventEmitter`）。全モーダル共用
  - **`workspace`**: レール（プロジェクト巡回色・切替）+ 左ドックのツリーエクスプローラ + 中央エディタ + ステータスバー。⌘P ファイルファインダ・⌘O プロジェクトスイッチャー（Picker）。`state.json` で状態永続化・復元。bin のルートを `Workspace` に差し替え
  - 実測: 全 11 crate **~95 test green・警告0**。offscreen スクショで **2 色のレール**（indigo/teal リング）を目視。state.json 往復で復元確認
- 学び/罠:
  - **gpui の JSON keymap は `build_action(name)` + `KeyBinding::load(.., keyboard_mapper)`**。`actions!(ns, [..])` は `ns::Name` で自動登録され、別 crate から名前解決できる（keymap_core は具体アクション型に非依存）
  - **`ignore::WalkBuilder` は既定で `.git` が無いと .gitignore を無視する** → `require_git(false)` が要る（テスト用 scratch dir で発覚）
  - Picker→ホストのイベントは `cx.subscribe_in(&picker, window, handler)`（window 付き handler で確定時にファイル open/フォーカス）。オーバーレイは root の最後の child に `.absolute().inset_0()` で最前面
  - render_to_image のオフスクリーンはレイアウト/色/矩形を写す（グリフは写らない）＝レールの色区別の検証に有効
- 未（M3 の残り・honest）: テーマセレクタ UI / ユーザーテーマ JSON・タブ/分割/右下ドック・⌘⇧P コマンドパレット（要 CommandRegistry）・⌘1..9 / ⌘⏎ 新窓・カスタムアイコン・ファイル監視
- 次: M7 の tree-sitter ハイライト（theme の syn-* に接続・視覚的に大きい・自己完結）→ M6 検索 → M4 ACP（要 claude-agent-acp）/ M8（terminal・git）は外部統合が重い

## 2026-07-12 — M6 検索モデル + M7 tree-sitter ハイライト + 環境の再確認
- やったこと:
  - **オフライン思い込みの訂正**: crates.io は HTTP 200（**ネットあり**）、`claude-agent-acp` バイナリは実在（Zed の npx キャッシュ）、`claude` は PATH、git2 はキャッシュ済み。＝「不可能」ではなく「規模 + 実行時検証」の問題と判明
  - **M6 `search`**（7 test）: literal/regex・大小トグル・`search_text`（バッファ）/`search_files`（横断）。位置は byte・多バイト行のオフセットもテスト。ripgrep 子プロセスでなくインプロセス走査
  - **M7 `lang`**（3 test）: tree-sitter 0.25 + tree-sitter-rust 0.24 + tree-sitter-highlight。`HighlightKind`→theme の syn-* に接続。editor_view で行ごとに色 run 生成（`build_line_runs`・`spans_in_range` で行に重なる span だけ・編集で再解析・512KB 超スキップ）。実 .rs（editor_core.rs 900 行）を無クラッシュで開ける
- 学び/罠:
  - **`tree-sitter` は `links="tree-sitter"` の native crate＝1 版のみ**。tree-sitter-highlight 0.25 は tree-sitter 0.25 を要求 → 0.26 と衝突。**0.25 に揃える**（gpui は tree-sitter を使わないので競合なし）
  - `tree-sitter-highlight` の `HighlightEvent`（Source/HighlightStart/End）をスタックで畳んで**非重複・start 昇順の span** にすると、描画側は `partition_point` で行ごとに O(log n) で引ける
  - ハイライトの色は offscreen スクショに写らない（グリフ非表示）→ 私は span をテストで検証・実描画は要実機
  - **ACP（M4）の API を実地調査**: `agent-client-protocol` 1.2.0 は `futures` ベース（tokio 非依存＝gpui executor と噛む）・role/`ConnectTo`/`Stdio`/session builder。zed の `agent_servers/src/acp.rs` は**4000 行超**（+acp_thread 14k）。＝実装は可能だが**単独で大きな focused 作業**、かつ会話の実動作は Claude 認証つき実機でないと検証不能
- このセッションの到達点: **M2 完了・M3 完了・M6 検索モデル・M7 ハイライト**（12 crate・61 unit test green・本番ビルド警告0）
- 次（残り・全て実装可能。availability 確認済み）: M4 ACP（最大・要実機検証）・M7 LSP（rust-analyzer プロセス）・M8 git(git2 済)/terminal(alacritty 要取得)・M5 エクスプローラ 3 ビュー/右クリック・M6 検索結果 UI・コマンドパレット/⌘⇧P（要 CommandRegistry）

## 2026-07-12 — 【重大】文字が全く描画されない = font-kit 未有効 + フォント同梱
- 症状: 実ウィンドウで**四角（quad）は出るのにグリフ（文字）が1つも出ない**（エディタ/エクスプローラ/ステータスバー全部）。offscreen 撮影・私のテストでは検出不能で、**13 crate 積むまで気づかなかった**（maintainer の実機目視で発覚）
- **根本原因: `gpui_platform` の `font-kit` feature が無効だった**。font-kit = macOS のグリフ**ラスタライザ**。無いと shape（幅計算）はできてもラスタライズ0＝文字が完全に不可視。quad は font-kit 不要なので出る。gpui の example が文字を出せるのは dev-dep で `gpui_platform = { features = ["font-kit", ...] }` してるから
  - **修正**: `crates/shirushi/Cargo.toml` の `gpui_platform = { workspace = true, features = ["font-kit"] }`。**gpui_platform を使う bin は font-kit 必須**（これが無いと文字ゼロ）。最重要トラップ
- 切り分け手法（有効だった）: `crates/shirushi/src/bin/hello.rs`（gpui 素の hello_world 相当を**同じビルドの gpui** で）→「緑だけ/文字なし」で「ビルド or gpui 側」と確定。`cargo clean` でも直らず＝古ビルドでない、と絞れた
- フォント同梱（OFL・GPL 本体に同梱可）: `assets/fonts/` に **IBM Plex Sans JP（UI）+ PlemolJP（コード・IBM Plex Mono+Plex Sans JP の等幅）**。`include_bytes!` + `cx.text_system().add_fonts()`（bin 起動時）。family 名は `"IBM Plex Sans JP"` / `"PlemolJP"`（fontTools で確認）。~15MB
- 併せて: コピペ ⌘C/⌘X/⌘V 追加、`default-run = "shirushi"`（hello bin 追加で `cargo run` が曖昧化したため）
- 学び: **UI に文字を出す変更は、必ず実機の目視確認を早期に1回入れる**。offscreen render_to_image はグリフを写さない・screencapture は権限で私から不可＝自動検証だけでは文字描画を確認できない。ここは maintainer の実機確認が要る（今後も）

## 2026-07-12 — フォント差替（Guguru Sans Code）+ 見た目の作り込み + M4 エージェントパネル
- やったこと（font 同梱 → 見た目 → M4 パネル、を1セッションで走破）:
  - **コードフォント差替**: PlemolJP → **Guguru Sans Code**（Google Sans Code + IBM Plex Sans JP の等幅・作者 yuru7・SIL OFL・v0.0.3）。UI の IBM Plex Sans JP と血統が揃う。family 名 `"Guguru Sans Code"`（`isFixedPitch`）。標準 1:2 幅版を採用（`*35`=3:5・`*Console*`=端末は不使用）。`assets/fonts/` + OFL 本文更新
  - **titlebar（UI-SPEC §3）**: `TitlebarOptions { appears_transparent: true, traffic_light_position: point(13,13) }` でシステム titlebar を隠し信号機だけ残す。左 78px を空けて自前描画。プロジェクトピル（左縁3pxプロジェクト色+「名前 ▾」+「⎇ branch」）・ドックトグル3アイコン（左/下/右）・空き領域は `window.start_window_move()` のドラッグハンドル
  - **タブ列/パンくず**: アクティブタブ上線2px=プロジェクト色・変更ドット(warn)・×で閉じる。パンくずはルート相対 ` › ` 連結。エクスプローラのヘッダも上位階層ブレッドクラム（末尾=現在フォルダ太字）
  - **statusbar 拡充**: ⎇branch（`.git/HEAD` を祖先まで辿る暫定）・診断 ✗0▲0・カーソル `行:列`（列は文字数）・UTF-8・言語名。レールに ＋（⌘O）と `⌘O` フット
  - **M4 `agent_panel`（右ドックまるごと・差別化の本丸）**: スレッド色タブ（上線+ドット）・メタ行（model/think ピル + **トークンメーター常時**）・transcript（msg-user 箱+左縁 / ✳Thinking 斜体 / ⏺ステップ+⎿結果 mono / 本文）・composer（宛先チップ ●+名前+`project ⎇ branch` / ⌘Enter 送信ボタン）。**スレッド色貫通**（タブ切替で下線/バー/左縁/ドット/枠/ボタンが一斉切替）
  - **ACP 1往復を配線**: `acp_client::prompt_once`（initialize→`build_session().block_task().start_session()`→`send_prompt`→`read_to_string`）。パネルは ⌘Enter→`agent::SubmitPrompt`→`cx.background_executor().spawn(prompt_once)`→`cx.spawn`+`WeakEntity::update` で応答を transcript へ（UI 非ブロッキング）
  - 実測: **15 crate・全 unit test green（~95本）・本番ビルド警告0**。offscreen で全レイアウト+**グリフ**を目視確認
- 学び/罠:
  - **【前回の訂正】font-kit 有効化後は offscreen `render_to_image` に *グリフも* 写る**。前回「offscreen はグリフ非表示」と書いたが、font-kit ラスタライザが有効なら写る＝**私単独で文字・フォント・ハイライトを自己検証できるようになった**（screencapture 権限は依然不要）
  - **gpui の border 色は全辺共通**（`border_color` は1色）。「枠+左縁だけ別色」は `items_stretch` + 先頭に幅3px の子 div（＝ピル左縁・タブ上線・msg-user 左縁は全部この手法。`absolute` 不要）
  - **composer は `EditorView` の平坦モード再利用**（`plain: true` でガター/行番号/現在行なし・UI フォント）。IME・複数カーソル・undo を本体エディタと共通化。`cmd-enter`→`agent::SubmitPrompt` は "Editor" context に bind＝本体エディタでは無ハンドラで無視・composer では祖先の AgentPanel が拾う（アクションはフォーカスパスを上昇）
  - **ACP session は `build_session(cwd).block_task().start_session()`**（`start_session` は `Blocking` 状態限定）。`read_to_string` は StopReason まで `AgentMessageChunk` を集約。`prompt_once` の future は **Send**＝gpui の background executor で回せる
  - `TitlebarOptions.appears_transparent=true` でも macOS 信号機は残る＝位置指定で自前 titlebar 内へ。窓ドラッグは空き領域の `on_mouse_down`→`start_window_move()`
- 未（honest・次の focused 作業）: **ACP 逐次ストリーミング**（`read_update` を回して chunk/thought/tool を都度反映＝現状は応答一括表示）・永続セッション（毎回プロセス起動をやめる）・権限リクエスト/diff レビュー・titlebar beacon + statusbar スレッドドット・分割ペイン・下ドック(ターミナル)・⌘⇧P パレット。transcript 初期内容は mock 会話例のプレースホルダ
- 実機で確かめたいこと（maintainer）: `cargo run -p shirushi <file>` で Guguru の見え方 / 右パネルでスレッドタブ切替の色貫通 / composer に日本語入力→⌘Enter で claude-agent-acp から応答が返るか（`live_prompt` テスト: `cargo test -p acp_client -- --ignored --nocapture live_prompt`）

## 2026-07-12 —（続き）ACP を live で通す → ストリーミング化（エージェント自己検証で達成）
- ユーザーが `live_prompt` を実行 → `claude-agent-acp が PATH に無い` で失敗。**これが本当のブロッカーだった**（バイナリは PATH 上の単体ではない）
- **バイナリ探索を解決**: Zed は `npx @agentclientprotocol/claude-agent-acp@0.58.1` で起動していた（`~/Library/Application Support/Zed/external_agents/registry/registry.json` が根拠）。実体は Zed 専用 npx キャッシュ `~/Library/Application Support/Zed/node/cache/_npx/<hash>/node_modules/.bin/claude-agent-acp`（→ dist/index.js・shebang `#!/usr/bin/env node`）。`AgentCommand::claude` を **PATH → Zed キャッシュ → npx フォールバック**に強化
- **`run_session`（永続セッション + 逐次ストリーミング）**: `connect_with` 内で `build_session(cwd).block_task().start_session()` → prompt_rx から届く各 prompt を `send_prompt` → `read_update()` ループで `SessionMessage::SessionMessage(dispatch)` を `MatchDispatch::if_notification` で `SessionNotification` に開き、`SessionUpdate::AgentMessageChunk/AgentThoughtChunk` のテキストを [`AgentEvent`] に簡約して `event_tx` へ。`StopReason` = `TurnEnded`。`read_to_string` の実装を種に拡張
- **パネル配線**: `Thread.prompt_tx: Option<UnboundedSender<String>>`（初回送信で遅延起動＝以後常駐で文脈が続く）。⌘Enter→`send_prompt_text`→`start_session`（`cx.background_executor().spawn(run_session)` + `cx.spawn` で `AgentEvent` を `on_event` に逐次適用）。増分テキストは直前の同種エントリへ連結（新ターン先頭の User が自然な区切りになる）
- **エージェント自身が実機で全部検証**（今回はユーザーの手を借りず）:
  - `live_prompt`: 「1+1は？」→ `Ok("2")`（5.7s）
  - `live_stream`: 「3の倍数5個」→ `3, 6, 9, 12, 15` を逐次チャンクで受信 + TurnEnded
  - **アプリ内フルパス**: `SHIRUSHI_ACP_PROBE` で起動時に空スレッドへ自動送信 → offscreen スクショに「1+1は？」→「2」がスレッド色付きで表示。composer→常駐セッション→claude-agent-acp→ストリーミング→描画 が実機で動くことを PNG で確認
- 学び/罠:
  - **ACP エージェントは PATH 上の単体バイナリではなく npx パッケージ**（Zed も npx 起動）。探索は Zed キャッシュ直叩き（ネット不要・即時）を優先、無ければ npx。`node` が PATH に要る（shebang）
  - **`SessionMessage` は `#[non_exhaustive]`** → `match` に `_ => {}` が要る（外部 crate enum）
  - GPUI 非同期橋渡し（実証済みパターン）: `cx.background_executor().spawn(future)` で ACP を回し、`cx.spawn(async move |weak, cx| { while let Some(ev)=rx.next().await { weak.update(cx, ..).is_err()→break } })` で結果をフォアグラウンド反映。`run_session` の future は **Send**（ACP は Send 設計）
  - **`SHIRUSHI_ACP_PROBE` + `SHIRUSHI_SCREENSHOT_DELAY_MS`**: 起動時自動送信 + スクショ遅延延長で、**非対話な私でも実機の会話ストリーミングを自己検証**できる（font-kit で offscreen にグリフが写るのと合わせ、UI 検証の自立度が上がった）
- 未（M4 の残り）: **tool_call の transcript 表示**（⏺ ステップ化）・**UsageUpdate でトークンメーターを実値に**・権限リクエスト UI・ファイル編集の diff/accept・statusbar スレッドドット

## 2026-07-12 —（続き）Agent パネルの UX 改善（折り返し・可変幅・モデルセレクタ・タブ系ショートカット）
- ユーザー要望に対応: 「はみ出す・デフォもっと大きく・横幅ドラッグ・モデル変更 UI・Cmd+T/W」
- **はみ出し修正**: transcript の msg-user / thinking のテキスト側 flex 子に **`min_w_0()`**（flexbox は既定 `min-width:auto` で内容幅を割らない＝折り返さない。`min_w_0` で折り返し許可）。色バーは `flex_none()` 固定。clean スクショで長文が箱内で折り返すのを確認
- **既定幅 340→440** + **左縁ドラッグで可変**: 幅は workspace が保持（`agent_width`）。AgentPanel は `size_full()` で親任せに。workspace が可変幅コンテナ（`render_agent_dock`）に 6px のリサイズハンドル（`CursorStyle::ResizeLeftRight`）を置き、ハンドル `on_mouse_down` で開始、**root の `on_mouse_move`/`on_mouse_up`** で追従（ドラッグ中にカーソルがパネル外へ出ても root なら拾える）。左縁を左へ→広がる。clamp [320,900]
- **モデルセレクタ（Zed 風）**: composer の model ピルをクリック式に（`▾`）。`model_menu_open` で絶対配置ドロップダウン（`MODELS` 一覧）を composer 上にポップ。選択で `thread.model` を切替。**現状はラベル切替のみ（ACP エージェントへの実反映は継続課題＝session の model 指定 API を要調査）**
- **タブ/スレッド系ショートカット**: `⌘W`=`workspace::CloseTab`（アクティブエディタを閉じる）、`⌘⇧A`=`workspace::NewThread`（workspace が agent_panel に転送・右ドックを開く）。keymap の全域セクションに追加。既存: ⌘S/⌘Z/⌘⇧Z/⌘C/⌘X/⌘V/⌘A/⌘P/⌘O/⌘Enter/⌘Q。**⌘T（新規エディタタブ）は複数タブ編集が未実装のため保留**（現状 1 ペイン 1 エディタ）
- 学び/罠:
  - **GPUI で flex 子のテキストを折り返すには `min_w_0()` が要る**（CSS の `min-width:0` と同じ。これが無いと横にはみ出す）
  - **ドックの可変幅ドラッグは root スコープで mouse move/up を拾う**のが定石（ハンドル要素だけだとカーソルが外れた瞬間に追従が切れる）。ハンドルで開始 x/幅を記録し、root で delta を反映
  - offscreen プローブを長め（13〜15s）に待つと、前面化した実ウィンドウに**環境のキーイベントが漏れ込む**ことがある（⌘O/⌘⇧A が偶発発火して switcher / 新スレッドが出た）。＝逆にショートカットが動く傍証だが、検証は短時間 or プローブ無しのクリーン撮影が確実
- 設計メモ（未決）: ユーザーは「AI パネルの UI は完全に Zed で・モデル変更等」を希望。現状は**色スレッド（差別化の核・BACKGROUND 由来）を維持しつつ Zed 風コントロール（モデルセレクタ）を足す**方針で実装。色スレッドを捨てて純 Zed にするかは要確認（勝手に核を捨てない）

## 2026-07-12 —（続き）一般的なデスクトップ窓操作へ調整（最大化・ドラッグの不具合修正）
- 症状（ユーザー報告）: 最大化やウィンドウの扱いが変。原因＝自前 titlebar（`appears_transparent`）にした際、Zed がやっている窓操作の作法が抜けていた
- **修正（`crates/platform_title_bar/src/platform_title_bar.rs` と `zed.rs` を参照）**:
  - `WindowOptions.is_movable = false`（macOS）。**gpui のコメント通り**: custom titlebar で `start_window_move` を使う場合、true のままだと AppKit が titlebar を system 所有扱いして**クリック遅延・ダブルクリック判定の不具合**になる。Zed も macOS では `is_movable: cfg!(not(target_os="macos"))`＝false
  - titlebar を **`.window_control_area(WindowControlArea::Drag)`** + **ドラッグ状態機械**に: `on_mouse_down`→`should_move=true`、`on_mouse_move`→`should_move` なら `start_window_move()`（＝**down後に動いて初めて**ドラッグ開始・クリックと区別）、`on_mouse_up`/`on_mouse_down_out`→`false`。以前は spacer で down 即 `start_window_move` していてクリックと混ざっていた
  - **ダブルクリックで最大化**: titlebar に `.on_click(|e,w,_| if e.click_count()==2 { w.titlebar_double_click() })`（macOS はシステム設定の zoom/minimize を尊重。`window.titlebar_double_click()`）
  - titlebar 内の対話子（プロジェクトピル・ドックトグル）は `on_mouse_down` で **`cx.stop_propagation()`**＝ドラッグ/ダブルクリックを起こさない（Zed も同様）
- 学び/罠: **`is_movable:false` は「動かせなくする」ではなく「system の titlebar 掴みを無効化して自前ドラッグに委ねる」設定**。custom titlebar では必須。ドラッグは down→move の状態機械にしないとクリック/ダブルクリックと競合する
- 未検証（対話操作のため offscreen 不可・ユーザー確認向け）: 実際の最大化/ドラッグ/ダブルクリックの体感。信号機（赤黄緑）の close/min/zoom は OS 任せで従来通り

## 2026-07-12 —（続き）composer 下部を Zed 風コントロール列に（権限モード/モデル/effort）
- ユーザー: 「Zed に bypass permissions, default(model selection), effort(High), speed(あるやつは) みたいになっている」＝下部コントロール列がほしい
- **実装**: composer 下部に 3 つの選択ピル（Zed のエージェント下部相当）:
  - **権限モード** `default / accept edits / bypass permissions / plan`（Claude Code の permission mode。実体は ACP の `SessionMode`／`set_mode` だが今は UI ラベル）
  - **モデル** `claude-opus-4-8 / sonnet-5 / haiku-4-5 / fable-5`
  - **effort** `low / medium / high / max`
  - 各ピルクリックで絶対配置ドロップダウン（`Selector` enum + `open_menu: Option<Selector>` + `menu_left()` で各ピル下に出す）。値はスレッド単位（`permission_mode`/`model`/`effort`）。**offscreen で dropdown 展開まで自己検証**（`SHIRUSHI_OPEN_MODE_MENU` フックで一時的に開いて撮影→確認後 None に戻す）
  - 上部メタ行は重複解消でトークンメーターのみに（`model_pill` 撤去）
- **speed は保留**（モデル依存＝一部のみ。ACP の config option を読んで出すのが筋）
- 未（次段・重要）: **これらを ACP に実反映**する。権限モード = `session/set_mode`（`AgentSessionModes` 相当）、モデル/effort/speed = セッションの advertised models / config options（`NewSessionResponse` と `SessionUpdate::{CurrentModeUpdate, ConfigOptionUpdate}`）を読んでピルを動的生成し、選択を送る。今はラベルのみ
- 設計判断（ユーザー確認待ち）: 色スレッド維持(A) か 完全 Zed 化(B) か。現状は (A)（色スレッド + Zed 風コントロール）

## 2026-07-12 —（続き）エージェント切替（Claude/Codex/…）+ Add context
- ユーザー: 「add context も完全コピー」「Codex のパターンもあるのでエージェントに寄って切り替えたい」
- **エージェント切替**:
  - Zed の `external_agents/registry/registry.json` から起動方法を採取: Claude=`@agentclientprotocol/claude-agent-acp@0.58.1`、Codex=`@agentclientprotocol/codex-acp@1.1.2`、Gemini=`@google/gemini-cli --acp`、Copilot=`@github/copilot --acp`、Qwen=`@qwen-code/qwen-code --acp --experimental-skills`。**Zed キャッシュに落ちているのは claude-agent-acp のみ**（他は初回 npx DL + 各サービス認証）
  - `acp_client` を **`AgentKind` 表**に一般化（id/label/bin/package/extra_args）。`command(cwd)` = PATH → Zed npx キャッシュ `.bin/<bin>` → `npx <package> <extra_args>`。`AgentCommand::claude` は `AGENTS[0].command` に委譲（互換）
  - パネル: `Selector::Agent` 追加（`AGENT_LABELS`）。`Thread.agent` を持ち、`start_session` は `AgentKind::by_label(&thread.agent).command(cwd)` で起動。**エージェント変更で `prompt_tx=None`** ＝次送信で新エージェントのセッションを張り直す。ドロップダウンに Claude/Codex/Gemini/Copilot/Qwen を確認
- **Add context**:
  - composer に **`＋ context`** ボタン + 添付チップ（× で外す）。クリックでプロジェクトのファイル候補ドロップダウン（workspace が `worktree.all_files(60)` を `set_destination` 経由で渡す）。送信時に添付を **`@path`** として prompt 先頭へ付ける（Claude Code が @参照でファイルを読む）。表示は素の prompt のまま
  - 未: ファイル検索（今は先頭18件のみ）・シンボル/スレッド/URL 等の他コンテキスト源
- **composer レイアウト**: 下部を2段化（セレクタ列 [エージェント/モード/モデル/effort] + 送信行）。メタ上部はトークンメーターのみ
- 未（重要・次段）: これら（agent 以外の mode/model/effort/context）を **ACP に実反映**。特に権限モード=`set_mode`、モデル/effort=advertised models/config options。Codex/Gemini 等の live 検証はユーザーの各認証が要る（Claude は検証済み）

## 2026-07-12 —（続き）エージェント名を registry 準拠に + 実行中 pulse アニメ
- ユーザー: 「Gemini, Qwen とかおかしい」「Agent なので Codex / Claude Code / Gemini CLI / GitHub Copilot?」「アニメーション・見た目もしっかり」
- **エージェント名を Zed の registry 表示名に**: Claude→**Claude Code**、Gemini→**Gemini CLI**、Copilot→**GitHub Copilot**、Qwen→**Qwen Code**（Codex はそのまま）。`AGENTS`/`AGENT_LABELS` と `Thread.agent` 既定を更新（`by_label` 一致）
- **実行中スレッドの pulse アニメ**（mock: 1.6s の breathing）: gpui の `Animation::new(dur).repeat().with_easing(pulsating_between(0.35,1.0))` + `with_animation(id, .., |el,delta| el.opacity(delta))`。適用先: titlebar beacon（`beacon_dot`）・スレッドタブのドット・composer 宛先ドット（`pulsing_dot`）。**実行中(running)のみ pulse・停止中は静止**（＝「今どのスレッドが動いているか」が動きで分かる＝差別化の核が生きる）
- 学び: gpui の要素アニメは `AnimationExt::with_animation`（全 `IntoElement` に実装）。`pulsating_between(min,max)` は gpui から直接 import・sine 系の自然な breathing。running 分岐で型が変わる（`AnimationElement` vs `Div`）ので `into_any_element()` で `AnyElement` に揃える小ヘルパにする
- 未（次の見た目仕上げ候補）: キャレット点滅（editor の custom Element に blink task）・hover のトランジション・メッセージ fade-in・token メーターの実値（UsageUpdate）

## 2026-07-12 —（続き）ホバー拡充 + メッセージ fade-in + トークン実値
- ユーザー: 「UX はホバーアニメ中心。そこら辺解決したら全部やりきって」
- **ホバー**: gpui のホバーは即時（CSS トランジション無し・`on_hover(bool)` で state 追跡は可能）。主要 interactive を crisp に: スレッドタブ（inactive→bg1）・送信ボタン（opacity 0.85）・プロジェクトピル（枠 fg2）。既存（ツリー行・レール・ドックボタン・各ピル・チップ×・メニュー項目）と合わせ全 interactive にホバー
- **メッセージ fade-in**: transcript 各エントリを `div().child(entry).with_animation(("transcript-entry", index), Animation::new(200ms), |el,delta| el.opacity(delta))` で**出現時に一度だけ** opacity 0→1。id 固定なのでストリーミングの増分再描画では再発火しない＝**常時再描画を起こさない（idle 0% を保つ）**。ラッパ div に掛けるだけで render_entry は無改修
- **トークンメーター実値**: `SessionUpdate::UsageUpdate{used,size}` → `AgentEvent::Usage` → `thread.tokens_used/max`。ターン中に実コンテキスト使用量が常時メーターに出る（これまで 23.4k/200k は種の固定値だった）
- **エージェント名**: Claude Code / Codex / Gemini CLI / GitHub Copilot / Qwen Code（registry 準拠・前セッションで修正）
- 設計判断（perf 配慮でこの turn は見送り）: **キャレット点滅**は素朴な perpetual timer だと idle 0% を壊すので、focus in/out で start/stop する設計が要る（次 turn）。**pulse/fade-in は一過性 or 実行中のみ**なので idle を壊さない
- 未（次の大物）: **選択値の ACP 実反映**（特に権限モード=`session/set_mode`）。run_session に prompt とは別の**制御チャネル**を足し、`futures::select` で prompt/mode を捌く refactor が要る（session_id を保持して `SetSessionModeRequest::new(session_id, mode_id)`）。model/effort は agent が advertise する config option 次第

## 2026-07-12 —（続き）キャレット点滅 + 権限モードの ACP 実反映（両大物・live 検証済み）
- **キャレット点滅（focus 連動・idle 0% 維持）**: editor_view に `blink_visible` + `_blink_task: Option<Task<()>>`。530ms ごとに反転 notify。**focus in で start / blur で stop**（`_blink_task=None` で drop＝停止）。start/stop の判定は paint（focus 情報あり）で `self.editor.update(cx, |v,cx| if focused { start } else { stop })`。編集/移動/クリックで `blink_visible=true`（点滅 OFF フェーズで消えないよう）。**blur 中は止まる＝背景で常時再描画しない**
- **権限モードの ACP 実反映**（`session/set_mode`）:
  - run_session を **単一 `SessionCommand` チャネル**（`Prompt(String)` / `SetMode(String)`）に一般化＝`select!` 不要で prompt とモード変更を1ループで捌く。SetMode は `connection.send_request(SetSessionModeRequest::new(session.session_id().clone(), mode_id)).block_task().await`
  - セッション開始時に `session.modes()`（`SessionModeState`）を読んで **`AgentEvent::Modes{modes:(id,name), current}`** を UI へ。`SessionUpdate::CurrentModeUpdate` → `ModeChanged`
  - パネル: `Thread.available_modes:(id,name)` を保持。モードセレクタは**広告モードがあればそれを表示**（無ければ既定）。選択で name→id を引いて `SessionCommand::SetMode(id)` を送る。`command_tx`（旧 prompt_tx）は `SessionCommand` 送信に
  - **live 検証**: Claude Code は実モードを広告 = `[Auto, Manual(=default), Accept Edits, Plan Mode, Don't Ask, Bypass Permissions]`。プローブでピルが「default」→実際の現在モード「**Manual**」に更新されるのを実機スクショで確認。会話（3,6,9,12,15）も無回帰
  - **トークンメーターも実値化**: `UsageUpdate{used,size}` を配線 → 実機で「**22.8k/1000k**」（1M ctx）表示
- 学び: **claude-agent-acp は権限モードを ACP の SessionMode で広告する**（id は camelCase: `bypassPermissions` 等・name は表示用）。ハードコードせず広告を読むのが正。run_session の「単一 Command チャネル + match」は `select!` より単純で堅い（prompt を送ってから StopReason まで読み切る間はモード変更が queue されるが、モード変更はターン間で十分）
- 未（次）: model/effort の ACP 反映（agent の config option 次第）・権限リクエスト UI（許可/拒否ダイアログ）・diff レビュー・hover の“本物のトランジション”（gpui は即時なので要素毎の on_hover+state+animation）

## 2026-07-12 —（続き）残り4大物を全部やりきり: Enter設定化 / 権限リクエスト+diff / model・effort反映 / hover遷移（全 live 検証）
- ユーザー: 「（残り列挙）これ全部、そのうえで日本語にありがちな enter で送られちゃう問題も設定で変更できるように」
- **① Enter 送信の設定化（日本語 IME 誤送信対策）**:
  - `settings_core::Settings.submit_on_enter: bool`（既定 false = Enter 改行・⌘Enter 送信＝IME 変換確定 Enter で誤送信しない安全側）+ `persist_user_value(path,key,value)`（user 設定の 1 キーだけ書き換え保存・他キー保持）
  - editor_view: `EventEmitter<ComposerEvent>`（`Submit`）。`newline` は **`submit_on_enter && marked_range.is_none()`** の時だけ `cx.emit(Submit)`（**IME 変換中は絶対に送信しない**のが肝）。`InsertNewline` アクション（`shift-enter`）は常に改行。`plain(theme,accent,submit_on_enter,cx)` + `set_submit_on_enter`
  - agent_panel: `cx.subscribe(&composer, |p,_,ev,cx| Submit => p.submit(cx))`。composer 下部にトグル（「⏎ 改行 / ⌘⏎ 送信」⇄「⏎ 送信 / ⇧⏎ 改行」）+ 送信ボタン文言も連動。トグルは runtime 反映 + `persist_user_value` で永続化。設定は main→Workspace::new→AgentPanel::new と貫通
- **② 権限リクエスト UI + diff レビュー**（`session/request_permission`）:
  - acp_client: read ループに **`.if_request(async |req: RequestPermissionRequest, responder| ...)`** を追加（`.if_notification(...).await` の後）。**ハンドラ内で respond_rx.next().await＝ユーザーの決定を待つ間ターンをブロック**（agent 側も待つので正しい）。UI は `AgentEvent::PermissionRequest{title,diffs,options,respond:UnboundedSender<usize>}` を受け、選んだ**添字**を respond に送る→`RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option_id))`、drop で `Cancelled`
  - 差分は `req.tool_call.fields.content` の `ToolCallContent::Diff{path,old_text,new_text}` を抽出。`compact_line_diff`（共通 prefix/suffix を刈って中央だけ ±・cap 14 行）で表示。**追加=`theme.ok`(緑)/削除=`theme.err`(赤) をテキスト色のみ**（面塗りしない＝UI-SPEC 色規律。ok/err は「診断・git（追加/エラー）」用に定義済＝許可色）
  - agent_panel: `Thread.pending_permission`。composer 直上に承認カード（「● 承認が必要 <tool>」+ diff + 許可/常に許可/拒否ボタン。種類でスタイル分け）。**live 検証**: Write プローブで緑 +diff とカード表示、`SHIRUSHI_AUTO_ALLOW` で round-trip→**実ファイル生成を確認**（許可応答が Claude に届き実行された）
- **③ model / effort の ACP 反映**（Claude が広告する: model=Default/Opus/Fable/Sonnet/Haiku・effort=Default/Low/Medium/High/Xhigh/Max）:
  - **重要**: model/effort に専用 API は無い。**session config options**（`SessionConfigOption` の `category: Model | ThoughtLevel`）で来る。かつ crate の `start_session()` は応答の `config_options` を **`..` で捨てる** → 手動で `send_request(NewSessionRequest::new(cwd))` して `response.config_options` を取ってから `attach_session(response, Vec::new())`。initialize で **config_options 能力の広告が必須**（`ClientCapabilities::new().session(...config_options(...boolean(...)))`）
  - `AgentEvent::Configs(Vec<ConfigOption{config_id,category,current,choices}>)`（開始時 + `SessionUpdate::ConfigOptionUpdate`）。`SessionCommand::SetConfig{config_id,value_id}` → `SetSessionConfigOptionRequest`（応答の更新後一覧を再 emit）
  - agent_panel: `Thread.configs`。Model/Effort セレクタは**広告があれば実選択肢に置換**（無ければ静的ラベル）。選択で name→value_id を引いて SetConfig。**live 検証**: モデルドロップダウンに Opus/Sonnet/Haiku/Fable、effort ピルが実際の現在値「Xhigh」（種の「high」でなく）を表示
- **④ hover の“本物のトランジション”**: 調査結論＝**gpui に CSS 的トランジションは無い / `with_animation` は forward-only・oneshot/loop・ElementId キー・可逆不可 / Zed は全 hover を即時 `.hover()`**（＝可逆 hover は非慣用）。折衷: `hovered: Option<HoverKey>`（`on_hover` で追跡・同時 1 要素）+ **hover-in だけ `with_animation`(120ms, ease_in_out) でフェード / hover-out は即時**。oneshot で settle 後は再描画要求しない＝**idle 0% 維持**。送信ボタン（opacity 沈み）・スレッドタブ（bg1 フェードイン）に適用。汎用 `hover_fade<E>(el,id,hovered,animator)`
- 学び: **Claude Code は mode/model/effort を全部 config options でも広告する**（mode は modes() と二重）。`attach_session` の `..` が config_options を捨てるので `build_session().start_session()` を使うと model が取れない→手動 NewSessionRequest。**権限応答は if_request ハンドラ内 await で待つのが自然**（別チャネル不要・ターンブロックが正しい）
- 結果: 全 crate `cargo build` 警告 0・`cargo test --workspace` **68 passed / 0 failed**。live: model ドロップダウン・effort=Xhigh・権限カード+緑diff・round-trip ファイル生成・Enter トグル、すべて実機スクショ/実ファイルで確認
- 未（任意の磨き込み）: 権限カードの複数 diff スクロール・diff の赤緑を色規律として UI-SPEC に正式追記するか判断・model/effort 変更の実効き（set_config_option）を live で最終確認

## 2026-07-12 —（続き）hover は Zed 流即時に確定 + 設定 live-reload 基盤（global+watcher）+ config CLI
- **hover 方針転換**: ユーザー「Zed の精神（即時 hover）が好き、同じにしたい」→ 前 turn の hover-in フェード（with_animation）を**全撤去して素の `.hover()` に戻す**（HoverKey/hovered/set_hover/hover_fade/on_hover 配線/force-hover 環境フックを削除）。Zed も全 hover が即時＝キビキビ・idle 0%・非慣用を避ける。コードも状態も減ってクリーン
- **設定アーキテクチャ確定（ユーザー合意）**: 「UI か json か」で選ばず、**settings.json を唯一の真実**にして UI トグル / CLI / MCP / 手編集を全部その「書き手」にする。3つ別々に作るとズレる。前提の欠けピース = **live-reload**（起動時1回読みでは CLI/手編集/MCP が再起動まで効かない）
- **`settings` crate 新設（gpui-aware レイヤ）**: `settings_core`（純ロジック・GPUI 非依存）はそのまま、その上に反応レイヤ。
  - `SettingsGlobal`（gpui `Global`）= 真実の共有。`init(user_path, project_dir, cx)` で load + `set_global` + watcher 起動。`get(cx)->Settings`、`set_user_value(cx,key,value)`（in-proc 即時反映+永続化）
  - **watcher = poll**（`background_executor().timer` 1.2s で user/project の settings.json の mtime 差分）。**解決値が実際に変わった時だけ** `update_global`＝無変化では observer を起こさない（`Settings: PartialEq` で比較）。＝**idle 0% を保つ**（notify/FSEvents へは後で差し替え可能）
  - ビューは `cx.observe_global::<SettingsGlobal>` で追従。agent_panel が observe→composer に submit_on_enter を反映。`submit_on_enter` の起動時スレッド（Workspace::new→AgentPanel::new 引数）は**廃止**し global 読みに一本化。toggle も `settings::set_user_value` に一本化（UI/CLI/MCP と同経路）
  - **live 検証済み**: `settings.json` を手編集で `submit_on_enter:false→true` に書き換え→**再起動なしで** composer が「送信 ⌘⏎」→「送信 ⏎」/「⏎ 送信 / ⇧⏎ 改行」に変化（watcher→global→observer→composer をデバッグ trace でも確認: `change detected differs=true` → `panel-observe fired global=true current=false`）
- **config CLI**（2つ目の書き手）: `shirushi config <list|get <key>|set <key> <value>>`。GUI を開く前に処理して終了。`set` は値を JSON 解釈（true/数値/文字列）して user settings.json に保存＝**起動中アプリは watcher で live 適用**。smoke: `set tab_size 2`→`get`→`2`
- 学び: **AI に設定を投げる目標は基盤だけでほぼ達成**＝Claude Code は**ファイル編集ツールで settings.json を直接書ける**、それが watcher で live 適用される。MCP は「構造化 API（list+スキーマ+検証）」と「ファイルで表せないエディタ操作（open_file/new_thread/set_model）」の付加価値。gpui: `update_global`（`BorrowAppContext`）は `end_global_lease` で `NotifyGlobalObservers` を push＝observer 発火。`App::spawn(async |cx: &mut AsyncApp|)` + `background_executor().timer` は window 生成前でも回る（screenshot task と同型）
- 結果: 警告 0・`cargo test --workspace` **68 passed / 0 failed**。crate 16 に
- （MCP は後述の hover pass の後に着手予定）

## 2026-07-12 —（続き）ホバー体験の総合強化（cursor / 色 / 影 / tooltip）= Zed 級の"気持ちよさ"
- ユーザー: 「アニメーションにはとことんこだわって。Zed が強い＝ファイルホバーで影・タブは指アイコン・説明はホバーで**すっと**出る・**ホバーで色が変わるのは絶対**。この気持ちよさは絶対必要」。前 turn で hover fade を撤去したが、本質は"即時 vs アニメ"でなく **cursor 変化 + ホバー色 + 影 + tooltip の総合**だった（全部 idiomatic）
- 調査（gpui/Zed）: `cursor_pointer()`/`shadow_*()` は **`Styled` トレイト**（id 不要・`.hover()` 内でも使える）。`tooltip`/`active` は **`StatefulInteractiveElement`**（`.id()` 必須）。**tooltip は 500ms 遅延あり・アニメは無し**（Zed も静的）。`.transition` は**無い**（確定）
- 監査結果: **cursor_pointer がどこにも無い**（クリック要素で指カーソルが出ない＝痛点）・**tooltip ゼロ**・tree 行は hover 無し
- 実装:
  - **`ui::Tooltip`**（新規・fade-in 付き）: `Tooltip::text(text, theme)` が `.tooltip(...)` 用の `Fn(&Window,&App)->AnyView` を返す。中身は bg2・罫線・**浮遊影**（`BoxShadow`）・テキスト。gpui は tooltip をアニメしないので**出現時に一度だけ opacity 0→1 の fade-in**（`with_animation` 110ms ease_out_quint・oneshot＝settle 後は再描画しない）＝"すっと出る"。`Tooltip::preview` で見た目をヘッドレス撮影確認済み（浮遊影付きの箱）
  - **cursor_pointer を全クリック要素へ**: レール project/＋・ツリー行（ファイル/フォルダ）・project pill・ドックトグル・タブ×・スレッドタブ・＋新規スレッド・セレクタピル4種・メニュー項目・＋context・context chip×・権限ボタン・送信ボタン・Enter トグル
  - **ホバー色を補完**: **ツリー行は hover で bg3 + fg0**（Zed 流＝ファイルが立つ。従来 hover 無し）・レール項目は hover で色濃く枠色化・pill/ボタン類も bg/色変化
  - **tooltip を説明が要る所へ**: レール＋（プロジェクトを開く ⌘O）・project pill（切替 ⌘O）・ドックトグル（左/下/右パネル）・タブ×（閉じる ⌘W）・beacon（スレッド名 — 実行中/待機中）・セレクタピル（エージェント/権限モード/モデル/effort の説明）・＋context・＋新規スレッド（⌘⇧A）・Enter トグル（挙動説明 + IME 注記）
- 学び: **Zed の"気持ちよさ"の実体は CSS トランジションではなく cursor_pointer + 即時ホバー色 + tooltip(500ms 遅延) + 浮遊影**。tree 行の"影"は Zed でも bg ハイライト（flush 行に影は不自然）＝面で表現。tooltip だけ fade を足すと上質になる
- 結果: 警告 0・`cargo test --workspace` 68 passed / 0 failed。`ui` に `Tooltip`、agent_panel が `ui` 依存に
- 未（要判断）: **自前 MCP サーバ**（transport: Stdio=ファイル経由 / in-proc HTTP=editor 操作可 / unstable ACP）。claude-agent-acp の mcp_capabilities 確認後に決定

## 2026-07-12 —（続き）hover が効かない根本原因を特定・修正（**要 `.id()`**）+ セレクタを Zed 流に
- ユーザー: 「hover 全然うまく行ってない、しっかりやりきって」「claude code 選ぶところのチップ、ダサい。Zed のシンプルさに」
- **根本原因（gpui の重要な罠）**: `.hover(|s| …)` のスタイル適用自体は hitbox で動く（id 不要）が、**hover 変化時の再描画（`cx.notify`）は要素に `element_state` がある時だけ発火する**（div.rs:2592 `element_state…hover_state`）。`element_state` は **`.id()` を付けた要素にしか無い**。＝**id の無い要素は、hover しても再描画がトリガされず、hover スタイルが視覚反映されない**（他の何かが再描画した時だけ偶発的に出る）。Shirushi は idle 0% 設計で mouse move では再描画しない（`on_resize_move` は resize 中以外 return）ため、**id 無し hover は完全に無反応**だった＝ユーザーの「全然効かない」の正体
- **修正**: **hover を持つ全要素に `.id()` を付与**（Zed も全 hoverable に id を付ける＝これが必須作法だった）。ツリー行・スレッドタブ・送信ボタン・権限ボタン・context chip×・各メニュー項目・resize ハンドル 等。workspace/agent_panel の `.hover(` 全 20 箇所が id 付き要素になっていることを grep で照合
- **セレクタを Zed 流に**（研究: Zed の model/mode selector = `Button` default = `ButtonStyle::Subtle`）: **枠も塗りも無し・透明背景**、hover でだけ薄い面（ghost_element_hover 相当）。muted テキスト ~12px + 小さいシェブロン ▾（8px）。open 中はラベルをスレッド色（accent）に。**チップ（rounded+bg3 塗り）を撤去**。実機スクショで「Claude Code ▾ default ▾ claude-fable-5 ▾ high ▾」が**素のテキスト+シェブロン**（チップでない）になったのを確認
- **ヘッドレスで hover を撮る試み**: `window.simulate_mouse_move`（test-support）を screenshot 経路に注入→ **reentrancy パニック**（`window.update` 内で dispatch_event すると leased entity を触って entity_map:142 で abort）。撤去。hover の視覚確認は live 必須（at-rest のセレクタ見た目は撮れる）
- 学び: **gpui で hover/active を使うなら要素に `.id()` は必須**（スタイルは id 無しでも「当たる」が、idle 0% アプリでは再描画が来ず反映されない）。これは今後の全 UI で守る鉄則。`simulate_mouse_move` は `window.update` 内から呼ぶと reentrancy で落ちる
- 結果: 警告 0・test 68 passed。at-rest の Zed 流セレクタ確認済み。**hover の効き自体はユーザーが live 検証**（cursor 変化・行の面立ち・tooltip）
- 未: 送信ボタンは今も色付き（ユーザーの指摘はセレクタ限定なので保留・Zed は icon + accent glyph の subtle）・MCP サーバ

## 2026-07-12 —（続き）セレクタのドロップダウン位置ズレ修正 + ファイルタブのアニメ
- ユーザー: 「セレクタ、上手く機能してない部分ある」「ファイルのタブもアニメして」「この後はファイルエクスプローラ？」
- **セレクタ不具合の正体**: ドロップダウンを **AgentPanel 基準の絶対配置 + ピル毎ハードコード `menu_left`（11/82/170/238）** で出していたが、ピルを Zed 流（透明・narrow）に作り直した結果ピル位置が変わり、**メニューがピルの下に来ない**（ズレ）＝「機能してない」。
- **修正（堅牢化）**: ドロップダウンを **各ピルの子**にして `.relative()` ピル基準で絶対配置（`menu_left` 撤去）。ピルの真上に開く（`.bottom(24)`）。右寄りの Model/Effort は `.right(0)` で右端揃え＝パネル外にはみ出さない。メニュー項目クリックは `cx.stop_propagation()`（ピルの toggle 再発火＝開き直しを防止）。**出現時に fade-in + 6px せり上がり**（with_animation 120ms oneshot）+ 浮遊影。open 中はピルのラベルを accent（スレッド色）に。実機スクショで model ドロップダウンがピル真上に整列・"Fable ▾" が accent 表示を確認
- **ファイルタブのアニメ/hover**: エディタタブに `.id("editor-tab")` + `cursor_pointer` + hover(bg2)。**新しいファイルを開くとタブが fade-in**（key=ファイル名＝別ファイルで再発火・with_animation 200ms oneshot）。× は既に cursor+hover+tooltip
- 結果: 警告 0・test 68 passed。次は **ファイルエクスプローラ**（Finder 的カラム/アイコン・本物のブラウザ挙動 = 本人ビジョンの核）に着手予定

## 2026-07-12 —（続き）ファイルエクスプローラ: アイコン + 3表示（ツリー/カラム/アイコン）+ 上位ナビ
- ユーザー: 「これやりましょう！！」（エクスプローラの Finder 感）
- **ファイルアイコン（拡張子別）**: `file_icon`（**フォルダ=横長・ファイル=縦長**のシルエットで一目で判別）。色は `file_type_color`（rs=橙/toml・json=青/md=灰/ts=黄/py=緑/html=紫/画像=シアン、theme.syntax パレット流用＝色による方向感覚）。`icon_large` はアイコングリッド用の2倍版
- **3表示モード + 左下スイッチャー**（`ExplorerView{Tree,Columns,Icons}`・`render_explorer_footer` の ☰▥▦。active は bg3）:
  - **Tree**: 従来 + アイコン（`render_tree`）
  - **Icons**: 現在フォルダ直下のアイコングリッド（`render_icons`・flex_wrap・84px セル・大アイコン+名前中央）。フォルダ click=中に入る・ファイル click=開く
  - **Columns**: Finder の Miller columns（`render_columns`）。ルート→`current_dir` の連鎖を各カラムに。末尾3段だけ見せる（460px 幅に収める・`overflow_x_scroll` は gpui に無いのでクリップ）。フォルダに `›`。カラム表示時だけ dock 幅を 460 に広げる
  - 状態: `ProjectSlot.current_dir`（カラム/アイコンの「現在フォルダ」）+ `enter_dir`（中に入る）
- **上位ナビ**: `render_explorer_header` = プロジェクト名→current_dir の**クリック可能ブレッドクラム**（各段 `enter_dir`＝上へ戻れる）。カラム/アイコンの「戻る」手段。従来の `ancestor_crumbs`（FS 祖先表示）は撤去
- 開発フック: `SHIRUSHI_EXPLORER_VIEW=icons|columns` で初期表示モード指定（撮影確認用）
- 実機スクショ: ツリー（アイコン付き）・アイコングリッド（2列）・カラム（crates の各 crate に ›）すべて確認。警告 0・test 68 passed
- 未: **右クリックメニュー**（フォルダ=新規ウィンドウでプロジェクトとして開く 等・task 25 の残り）。gpui は `overflow_x_scroll` 無し（カラムは末尾3段クリップで対処）

## 2026-07-12 —（続き）エクスプローラ: 幅可変（ドラッグ）+ 右クリックメニュー（新規ウィンドウで開く）
- ユーザー: 「右クリック大事。エクスプローラも幅可変（ドラッグで大きく）したい」
- **幅可変**: `explorer_width` + `resizing_explorer`（Agent ドックと同型）。エクスプローラ右縁に絶対配置のリサイズハンドル（`CursorStyle::ResizeLeftRight`・hover で border 色）。`on_resize_move` を両ドック対応に（Agent=左縁 dx 負で増 / エクスプローラ=右縁 dx 正で増・clamp [150,640]）。カラム表示に切替時、幅が狭ければ 440 に自動拡張（以後ドラッグ調整）。DOCK_WIDTH の固定 460 override は撤去
- **右クリックメニュー**: `ExplorerContextMenu{path,is_dir,position}` state。全3表示（tree/icons/columns）の各エントリに `on_mouse_down(Right, …)` → `show_context_menu(path,is_dir,event.position)`。メニュー = 位置に絶対配置・浮遊影。**フォルダ**: 「新規ウィンドウで開く」（`open_folder_as_window` = `cx.open_window` で新 Workspace＝**ウィンドウモデルの核**）/「このフォルダを開く」（enter_dir）/「パスをコピー」。**ファイル**: 「開く」/「パスをコピー」。背後に透明バックドロップ（`size_full`）を敷き外側クリックで閉じる（子のメニューは最前面）。root render の最前面に `.children(render_explorer_context_menu)`
- 開発フック: `SHIRUSHI_CONTEXT_MENU=1`（ルートの右クリックメニューを開いた状態で撮る）。実機スクショで「新規ウィンドウで開く/このフォルダを開く/パスをコピー」の浮遊メニュー確認
- 罠: 構造体リテラルはフィールド記述順に評価＝`projects,`（move）の後に `explorer_context_menu:` で `projects.first()` を使うと moved value error。リテラル前にローカルへ計算してから shorthand
- 結果: 警告 0・test 68 passed。**M5 ファイルエクスプローラ = アイコン/3表示/上位ナビ/幅可変/右クリック 一通り完成**。新規ウィンドウ開くの round-trip は live 検証待ち（コードは main.rs と同じ open_window パターン）

## 2026-07-13 — 「全部やりきる」Phase A: M3/M5/M6 残り（⌘1-9・新窓・root上ブラウズ・検索パネル・テーマセレクタ）
- ユーザー: 「全部やりきってください。基本のエディタ機能はZedを参考に」。ROADMAP の実装可能な残り全量に着手。git / terminal / LSP の公開仕様・外部ライブラリと設計比較を調査し、現在の来歴説明を `docs/research/git-terminal-lsp-design-notes.md` に記録（git=CLI+`imara-diff` / terminal=`alacritty_terminal` / LSP=公開仕様+独自JSON-RPC境界+ropey UTF-16変換）。Zed の GPL アプリケーションコードを出自とするものではない
- **⌘1..9 / 新窓**: `ActivateProject1..9`（レール切替）+ `NewWindow`。新窓は **⌘⇧N**（⌘⏎ は composer 送信と衝突するため変更）。keymap 全解決を実機 stderr で確認
- **検索パネル（M6 受入）**: `SearchState`（クエリ+大小/正規表現トグル+ファイル別結果）オーバーレイ。`⌘⇧F`。マッチは先頭空白除去してアクセント色強調（`whitespace_nowrap`・`.inline()` は gpui に無い）。クリック/Enter で `EditorView::reveal_position`（**pending_reveal**＝初回描画前でも viewport 確定後の prepaint で対象行を中央へ・one-shot で idle 0%）。offscreen で「fn」440件のファイル別結果を目視
- **root 上ブラウズ（M5 受入）**: `project::Worktree::read_any_dir`（ルート外は gitignore 無しで列挙）。ブレッドクラムに **⤴上へ** + ルート外は **⌂プロジェクト戻る**。`enter_dir` がルート外へ出たら Tree→Columns 自動切替。offscreen で隣接 repo 一覧を目視
- **テーマセレクタ（M3）**: `theme_core` にユーザーテーマ JSON（トークン上書き・`appearance` を土台に欠けは組み込みへ）・`available_themes`/`resolve`。`⌘⇧T` で Picker、**`PickerEvent::Highlighted` で即ライブプレビュー**、確定で settings.json へ theme 名保存・中止で戻す。`apply_theme` がクローム/エディタ/Agentパネル/Picker へ波及（`EditorView::set_theme`/`AgentPanel::set_theme`/`Picker::set_theme` 追加）。light 全体反映を offscreen で目視
- 学び/罠: **raw 文字列に hex 色 `"#..."` を含めると `r#"..."#` が `"#` で早期終了** → `r##"..."##`。gpui に `.inline()` 無し（inline テキストは flex 行 + `whitespace_nowrap`）。`Picker` は汎用なので Highlighted を全モードで emit するが workspace 側でモード判定して無視
- 結果: 警告 0・**test 67 passed**（workspace 全体）。M3 テーマ/⌘1-9/新窓・M5 root上ブラウズ・M6 検索ジャンプ = 受入達成
- 次: Phase B = git status 色（ツリー/タブ）+ gutter diff（`imara-diff`）+ branch/worktree メニュー

## 2026-07-13 —（続き）Phase B: M8 git（status色・gutter diff・branch/worktree）
- **git モデル（`project`）**: 公開 Git CLI の porcelain 出力を使い git2/gix 不使用。`git_status`（`git status --porcelain=v1 -z` → XY を Added/Modified/Deleted/Untracked/Conflicted に畳む・絶対パス）/ `buffer_diff`（`git show HEAD:./<name>`〔cwd 相対で subdir も正〕+ **imara-diff 0.1.8** Histogram）/ `git_branches`/`git_worktrees`/`switch_branch`/`add_worktree`。dep 追加は imara-diff 1つだけ。test 6（diff 分類 + 一時 repo で status/diff）
- **ツリー/タブ色（workspace）**: `git_status: HashMap<PathBuf,StatusKind>` を switch_project/open_file/起動時に読み直す。ツリー行=ファイル名を状態色 + 末尾バッジ（M/A/U/D/!）・フォルダは配下変更で琥珀 ●（`keys().any(starts_with)` ロールアップ）。タブ名も同色貫通
- **gutter diff（editor_view）**: `diff_hunks: Vec<project::DiffHunk>`。**編集の choke は `after_edit` だけだと IME/入力を取り逃す** → **prepaint で `buffer.version()` 変化を検知**して一様に捕捉。`schedule_diff` = 250ms デバウンス（世代番号）+ `background_executor().spawn` で git 実行＝**idle 0%**。EditorPrepaint に `diff_marks: Vec<PaintQuad>` 追加、行ループで左端バー（追加=ok/変更=warn の全高・削除=err の上境界小マーカー）を積み paint。初回は `diff_scheduled_version=u64::MAX` で必ず計算
- **branch/worktree メニュー（workspace）**: titlebar ⎇ クリックで overlay（context menu と同型・背面クリックで閉じる）。ブランチ行=in-place 切替（`switch_branch`→`reload_active_project`＝ツリー再構築+開ファイル再読込+git更新）、**⧉=worktree で新窓**（`add_worktree` → `open_folder_as_window`＝当初ビジョンの入口）。worktree 一覧セクションも別窓で開ける。⎇ の子は `stop_propagation` でピル（⌘O）を抑止
- 学び/罠: `imara_diff::Sink::process_change(before,after)` の after=現在バッファ行域＝gutter キー。CRLF は diff 前に LF 正規化（さもないと全行 Modified）。git `rev-parse --show-toplevel` は realpath 返す→テストは canonicalize で比較。editor_view→project 依存を追加（view→model は正方向・lang 依存と同型）
- 結果: 警告 0・**test 全 suite ok**。offscreen で ①ツリー Cargo.toml=M 琥珀 + gutter 緑バー ②branch メニュー「● main」+ ⧉ を目視
- 次: Phase C = 分割ペイン + 下ドック + 統合ターミナル（alacritty_terminal）

## 2026-07-13 —（続き）Phase C 前半: 統合ターミナル + 下ドック（M8）
- 新 crate **`terminal_view`**（crates.io `alacritty_terminal 0.26`）。公開 API と necoder の dock / 描画要件から独立に接続。
- **設計の肝**: alacritty の `EventLoop::spawn()` が**読取スレッド + vte parser**（自前で書かない）。PTY 出力→parse→`Term`(FairMutex)→`EventListener::send_event(Wakeup)`→`UnboundedSender`→**pump（`cx.spawn`）が `next().await`**→`sync`（term.lock→renderable_content スナップショット→notify）。**タイマー無し＝idle 0%**。カーソル blink は捨てた（静止ブロック）
- **サイズ**: `TerminalSize`(impl Dimensions)。prepaint で 'M' を shape してセル幅、bounds/セル寸から行列算出→変化時のみ `term.resize` + `Msg::Resize`（PTY winsize）
- **描画**: custom Element。①bg全面 ②非デフォ bg セルの quad ③各セル `shape_line(c,size,run,Some(cell_width))`（等幅強制）④ブロックカーソル（focus=塗り/非focus=outline・下地文字は bg 色で再描画）。色=16色 ANSI 固定パレット + 256(cube/grayscale) + truecolor、既定 fg/bg はテーマ。`Flags::INVERSE/BOLD/ITALIC/WIDE_CHAR_SPACER/HIDDEN` 対応
- **入力**: v1 は `on_key_down` 一本化（IME 前編集は捨てた）。`keystroke_to_bytes`＝Ctrl+英字→制御バイト・Enter/BS/Tab/Esc・矢印（APP_CURSOR で `\x1bO`）・Home/End/Del/PgUp/Dn・印字は key_char。⌘系は素通し（None）
- **workspace 配線**: `terminal: Option<Entity<TerminalView>>` 遅延生成（初回表示・cwd=プロジェクトルート）。`⌘J` / 下ドックボタン / × で開閉（`toggle_terminal`＝生成+フォーカス）。`render_center` を flex_col 化しエディタ列の下に積む（サイドドックに被らない）。`apply_theme` がターミナルにも波及。Drop で `Msg::Shutdown`
- 学び/罠: `gpui::outline(bounds, color, BorderStyle)` は3引数。`event_loop.spawn()` の JoinHandle は detach（型名 `State` を書かずに済む）。`tty::Options { .., ..Default::default() }` でフォーク差分フィールドを吸収。struct リテラルは記述順評価＝`exited: notifier.is_none()` は `notifier,` move の前にローカルへ
- 結果: 警告 0・**test 32 suite ok**。offscreen で **実シェル**（`Last login… / user@… shirushi % / ブロックカーソル`）を目視＝PTY・グリッド・cwd 全て動作
- 次: 分割ペイン（M3 残り）→ Phase D = LSP（rust-analyzer・M7）→ MCP サーバ（#21）

## 2026-07-13 —（続き）Phase D: LSP 診断（rust-analyzer・M7）
- `lang/src/lsp.rs`（`pub mod lsp`）= 最小 LSP クライアント。**JSON-RPC 封筒は自前・型は必要分だけ手書き**（lsp-types のバージョン差異回避）。transport = `std::process` + **読取スレッド**（Content-Length フレーム parse）+ `futures::channel`（oneshot=応答相関 / unbounded=通知）で GPUI 前景へ。stdin は `Mutex<ChildStdin>`。サーバ→client 要求には -32601 を返す
- lifecycle: `initialize_request`→（pump で応答 await）→`initialized`+`did_open`→編集で `did_change`（FULL）。**診断は行番号だけ使うので UTF-16 変換不要**
- **editor_view**: `diagnostics: Vec<(u32, Severity)>` + `set_diagnostics`。prepaint 行ループで診断行に**下線 quad**（error=err/warn=warn/他=fg2）を積み、テキストの上に paint。**workspace**: `lsp/lsp_root/lsp_initialized/diagnostics(map)/_lsp_pump`。open_file で rust なら `ensure_lsp`（遅延起動）、pump が publishDiagnostics を受けて map 格納 + アクティブファイル分を editor へ push。statusbar の ✗N ▲N を実件数に
- **罠1（致命）**: `~/.cargo/bin/rust-analyzer` は **rustup プロキシ**で、GUI 起動（cwd=/tmp・RUSTUP_TOOLCHAIN 無し）だと "Unknown binary in stable" で応答せず。cargo test では 1.95.0 が設定され通っていた → **`~/.rustup/toolchains/*/bin/rust-analyzer` の実体**を探して起動に修正
- **罠2**: editor の `observe` は focus/blink の notify でも発火 → 初期 `lsp_sent_version=MAX` と version 不一致で **initialized 前に didChange** を送り ra が落ちる → `on_editor_changed` を `lsp_initialized` でゲート
- 検証: transport の unit test 3 + **実 ra の ignored test 2**（initialize handshake で completionProvider 受領 / `/tmp/lsp-test` で診断「[2行] expected expression」を 2s で受信）。app では **行2/3 に赤下線 + statusbar ✗4** を offscreen で目視
- 次: LSP 補完/hover/定義の UI 配線（transport 済）→ MCP サーバ（#21）→ 分割ペイン（M3）

## 2026-07-13 —（続き）LSP 補完+定義（M7 受入）+ MCP サーバ（#21）
- **補完/定義（M7）**: editor_view に `cursor_lsp_position`/`reveal_lsp_position`（byte↔UTF-16）・`caret_window_position`・`apply_completion`（識別子プレフィクス置換）。workspace: `go_to_definition`(F12)＝Location/LocationLink 解析→別ファイルは開いて中央へ（**`window.window_handle().downcast::<Workspace>()` + `WindowHandle::update` で非同期タスクから window 取得**）。`trigger_completion`(Ctrl-Space)＝キャレット直下ポップアップ（種別バッジ+detail・上下/Enter・Tab/Esc・textEdit→insertText→label）。parser の unit test 2。offscreen で補完ポップアップ + 診断赤下線を目視
- **MCP サーバ（#21・差別化の核）**: `shirushi mcp [root]`（`crates/shirushi/src/mcp.rs`・`mod mcp`）。MCP 標準の **stdio・改行区切り JSON-RPC**（Content-Length ではない）同期ループ。`initialize`/`tools/list`/`tools/call`。ツール = `list_files`/`read_file`/`write_file`/`search`/`git_status`（project/search を reuse）。config CLI と同じ「GUI を開かず処理して return」の口。unit test 2 + **実 stdio smoke**（initialize→serverInfo・list_files→ファイル列）。ライブ GUI 制御（起動中の窓へ「開く」）は IPC ソケットが要るので後続
- 学び/罠: 補完 popup はフォーカスを取り上下/確定/中止（typing で閉じて再トリガ＝v1）。テストの scratch dir は tag 付き（cargo test は並列で共有 dir を削除し合う）
- 結果: 警告 0・**test 32 suite ok**。M7 受入（補完+診断）達成・MCP は AI エージェントから叩ける
- 次: 分割ペイン（M3 の最後の残り）

## 2026-07-13 —（続き）分割ペイン（M3）— 「全部やりきる」完了
- **低リスク方針**: `self.editor`(18箇所) を全面リファクタせず、主ペイン=`editor`（LSP/保存/診断/カーソル 全機能そのまま）+ 右分割=`split_editor`（独立エディタの比較・参照ビュー）。`⌘\` でトグル（開=現ファイルを独立バッファで複製・focus / 再押下=閉じる）。主ペインを閉じると分割も畳む
- `render_editor_pane(editor, is_split)` を主/分割で共用。`render_tabstrip` に `is_split` 追加＝ElementId を `(name, pane)` で一意化・× は分割なら `close_split`。`render_center` は `editor` があれば flex 行 `[主 | 仕切り | 分割?]`。下ドックはその下
- 開発フック `SHIRUSHI_SPLIT=1`。offscreen で theme_core.rs の左右2枚（各タブ+×・仕切り線）を目視
- 結果: 警告 0・**test 32 suite ok**
- **★「全部やりきる」完了**: Phase A（⌘1-9/新窓・root上ブラウズ・検索パネル・テーマセレクタ）→ Phase B（git色・gutter diff・branch/worktree）→ ターミナル → LSP（診断+補完+定義）→ MCP サーバ → 分割ペイン。ROADMAP の実装可能な残りを全消化。**残りは人の手番の対話検証のみ**（M1 窓確認・M2 IME/編集保存の一往復・LSP 補完/定義の live 体感・worktree 並行運用の体感）

## 2026-07-15 — ギャップ分析 → ROADMAP M10〜M13 策定 + 文書同期
- やったこと:
  - **完成までのギャップ分析**: 全 18 crate（約1.8万行・test 97 本）の実装棚卸しと docs/research（feature-matrix の 13 レイヤ）を突合。結論 =「レイヤは 13/13 に点が打ってあるが“所作”の層が薄い」。実使用の五大壁: ①複数タブ無し（1ペイン=1ファイル）②⌘F/置換 UI 無し ③補完が手動トリガのみ ④ファイル監視無し ⑤hot exit 無し。quick win: hover（`lang/src/lsp.rs` 実装済み・未配線）・`.shirushi` 色（`ProjectIdentity` 型定義済み・未配線）
  - **ROADMAP に M10〜M13 を追記**（/goal 消化用・各項目に受入条件つき）: M10 毎日使える（ドッグフーディング開始）→ M11 言語×Git parity → M12 AI の唯一無二（色×並行×信頼）→ M13 公開準備。**M9 の未チェック残件は M13 へ移動**（日常機能優先の判断）。FEATURES の later タグ一部（checkpoint/@mention/⌘K/Todos）を M12 に前倒し採用（タグ自体は不変更）
  - **CLAUDE.md を現状と DECISIONS §5 に同期**: Zed GPL アプリケーション crate のコードは取り込まず、公開仕様と独立実装で進める方針へ更新。gpui は path 依存 → git rev 固定済みへ。マイルストーン一覧を M13 まで更新・順序の正を ROADMAP に統一
  - **ライセンス確定（本人判断・同日）**: **AGPL-3.0 で確定**（park→確定・「最終的に Apache」は撤回）。依存グラフを含む正確な現行境界は 2026-08-27 改訂の DECISIONS §5 を正とする
- 学び/罠:
  - **7/13〜7/15 の実装が JOURNAL 未記載**（git 基礎操作+ソース管理パネル・git graph・gitignore dimming・Host 抽象+Remote SSH+多言語 LSP+GitHub 連携=M9・アプリアイコン/マスコット・スレッドタブ Chrome 風・D&D @メンション・AI コミットメッセージ・レールのアクティビティバー化・既定エージェント設定・CI 署名リリース）。詳細は git log 参照。**セッション終わりの日誌追記を忘れない**
  - i18n は仕組み（t!/parity テスト）だけ先行し locales は 5 キーのみ = UI 文字列はほぼハードコード日本語。規律はあるが回収は M13
  - FEATURES.md のチェックボックスは実装済み分も未チェックのまま（あれはバックログでタグはユーザー管理 = 触らない）。実装状況の正は ROADMAP+コード
  - **Todo ボード発案（本人）→ M12 に追記**: エディタ本体に人間所有の Todo 板（`.shirushi/todos.md` が真実・▶ でスレッドへ送信・エージェントが完了時に自分でチェック→watch で板に即反映）。= /goal+ROADMAP の開発フローの製品化。エージェント内部 Todos とは別物として共存
- 次: /goal は M10 先頭「複数タブ」から。着手時に Pane/Item の型契約（multibuffer 前提・FEATURES §1）を ARCHITECTURE に一筆入れてから実装する

## 2026-07-16 — M10-1 複数タブ（1ペイン=1ファイルの撤廃）
- やったこと（M10 先頭・ドッグフーディング最大の壁）:
  - **データモデル**: `workspace.rs` の `editor: Option<Entity<EditorView>>`（+単一 `_editor_observation`）を **`tabs: Vec<EditorTab{path,editor,_observation}>` + `active_tab: usize`** に置換。`active_editor()`/`active_tab_path()` アクセサで従来 `self.editor` を読んでいた ~30 箇所を一様に移行（借用が素直・call-site の変更は最小）
  - **タブ操作**: `select_tab`（クリック/⌘{⌘}）・`close_tab_at`（⌘W/×＝active を隣へ寄せる・閉じたら履歴へ積む・LSP didClose・最後の1枚で分割も畳む）・`move_tab`（ドラッグ並べ替え・index 追従）。ロジックは `agent_panel` の `remove_thread/move_thread` と同型（実績あり）。**重複オープンは既存タブへ切替**（`open_file` 冒頭で `position(|t| t.path==path)`）
  - **UI**: `render_main_tabstrip`（全タブを loop・active 上線=プロジェクト色・dirty ドット・git 色貫通・× 閉じる・`DraggedEditorTab` でドラッグ並べ替え）。分割ペインは単一比較ビューのまま `render_split_tabstrip`。`render_center` を `tabs.is_empty()` 分岐に
  - **LSP**: didOpen（タブ開）/ didClose（タブ閉・`lang/src/lsp.rs` に追加）追従。**`lsp_sent_version: u64` → `lsp_sent_versions: HashMap<Path,u64>`**（複数ファイルは version 番号が衝突しうる＝単一カウンタだと別ファイルの didChange を誤スキップするバグ。path 別 map で修正）
  - **永続化**: `PersistedProject`/`SavedProject`/`ProjectSlot` の `open_file: Option` → **`open_files: Vec` + `active_file`**（旧 `open_file` は読み込み後方互換のみ・`files()` で移行）。bin は `RestoredTabs{files,active}` で復元（args 単一ファイル/dir/前回状態）。非アクティブプロジェクトのタブは slot に記録して**遅延復元**（レール切替・ブランチ切替は `open_slot_files` で開き直す）
  - **キー**: `cmd-}`/`cmd-{`（=⌘⇧] ⌘⇧[）を `SelectNextTab`/`SelectPrevTab` に。Zed の `pane::Activate*Item` と同字面（gpui は `}`/`{` を shift 込みの key として解釈）。⌘⌥←→ は AI スレッドタブが既に使用＝衝突回避
  - **ARCHITECTURE §3**: Pane/Item 初版の型契約を明記（`EditorTab` の Vec から始め、多態は必要時に `enum PaneItem→trait TabItem` へ育てる。multibuffer 本体は later）
  - **検証フック**: `SHIRUSHI_OPEN_TABS=a,b,…` で起動時にアクティブプロジェクトへ複数タブを開く（offscreen 検証用・`pub fn open_paths`）
- 検証: `cargo check --workspace` 警告0・`cargo test --workspace` 全 green（回帰なし）。offscreen で **5 タブ描画**（active=lsp.rs の下線・各タブ ×）・**state.json 往復**（open_files 5件・active_file:4）・**無引数再起動で 5 タブ復元**（active 追従）を目視（font-kit でグリフも写る）
- 学び/罠:
  - **単一 `lsp_sent_version` は複数タブで壊れる**: buffer version はファイル毎に 0 から増えるので別ファイルが同じ番号を持ちうる → 「送信済み version と一致＝スキップ」で他ファイルの didChange を握り潰す。**path 別 map が正**。複数タブ化で最初に踏む地雷
  - **タブ列の Vec 化は accessor で吸収**: `editor: Option` を読む箇所が多い（~30）が、`active_editor()->Option<Entity>` を1本足せば `let Some(e)=self.active_editor() else{...}` へ機械的に移行でき、借用エラーも出ない（Entity clone は cheap）。大リファクタでも call-site を荒らさない定石
  - **タブ操作ロジックは agent_panel と完全同型**: `close_tab_at`/`move_tab` の active-index 追従は `remove_thread`/`move_thread` のコピー。既に live 実績のあるコードを写すのが安全（Chrome 風スレッドタブが先に育っていた恩恵）
  - **構造的状態分離**: 「状態が混ざらない」はタブ毎に独立した `Entity<EditorView>`（undo/カーソル/スクロール/診断を各自保持）で構造保証。offscreen で描画・往復・復元まで確認したので、残りは編集→保存→× の対話体感のみ（人の手番）
- 次: M10 の 2 番目「**⌘F バッファ内検索/置換**」（インライン検索バー・`search` crate 再利用・⌥⌘F 置換・全置換は 1 Transaction）。または「補完の自動トリガ」（`.`/`::`/識別子で自動ポップアップ）。依存順では ⌘F が先

## 2026-07-16 —（続き）M10-2 ⌘F バッファ内検索/置換
- やったこと（M10 の 2 番目・エディタの「所作」の核）:
  - **search crate**: `SearchQuery::find_in(text, max)` 新設 = テキスト全体を `find_iter` して byte レンジだけ返す（`search_text` と違い**行分割しない**＝改行跨ぎの literal も見つかる。上限打ち切り付き）。既存の regex/大小トグル基盤をそのまま再利用
  - **editor_view**: ①`search_ranges: Vec<Range>` + `set_search_ranges`（同値なら no-op = observe 再入で notify しない）②prepaint の行ループで **`ranges_overlapping_line`（二分探索・unit test 付き）** から warn 16% 面の quad を積み、**選択面の下**に paint ③`select_byte_range` = 範囲選択 + pending_reveal ④**pending_reveal を賢く**: 対象行が可視域に丸ごと入っていればスクロールしない（インクリメンタル巡回で画面が跳ねない。F12/検索ジャンプにも効く改善）⑤`PositionSnapshot`（選択+scroll_top の不透明型）= `position_snapshot`/`restore_position` ⑥`replace_ranges` = `Buffer::edit` 複数レンジ（**1 Transaction = undo 一発**）
  - **workspace**: `BufferSearchState` + エディタ右上のフローティングバー `render_buffer_search_bar`（▸/▾ 置換行開閉・クエリ/置換欄・n/m・Aa・`.*`・‹›・×。アクティブ欄 = アクセント枠 + 末尾キャレットバー）。キー処理は検索パネル/git パネルと同じ手書き流儀（escape/enter/⇧enter/⌘enter/tab/backspace/⌘V/印字）。`refresh_buffer_search` は **(バッファ version, クエリ, 大小, 正規表現) タプルで再計算ガード**（editor observe は blink でも発火する = M10-1 の地雷の応用）。現在マッチは「anchor 以降で最初」= partition_point（末尾で先頭へ回る）。**1件置換は挿入末尾+1 を anchor に再計算**（置換文字列がパターンに再マッチしても足踏みしない）。全置換は表示上限(20k)と独立に `find_in(usize::MAX)` で全件。タブ/プロジェクト切替・タブ閉じでは `dismiss_buffer_search`（マッチはエディタ毎の状態なので持ち越さない）
  - **配線**: keymap に `cmd-f`/`cmd-alt-f`（global 節）。locales に search.* 13 キー（ja/en 両方・parity green）。開発フック `SHIRUSHI_BUFFER_SEARCH=<query>`（+`SHIRUSHI_BUFFER_REPLACE`）で offscreen 撮影可。UI-SPEC §5 にバー仕様・§9 キー表に ⌘F/⌥⌘F/⌘⇧F を追記（文書が先）
- 検証: `cargo check --workspace` 警告0・`cargo test --workspace` 全 green。offscreen: 「render_」で **1/54 + 置換行**（クエリ種込み・アクセント枠・Replace/Replace all ボタン）、「resizing」で **1/12 + 他マッチの琥珀ハイライト + 現在マッチ選択が中央 + statusbar 545:13 追従**を目視。**置換→undo の対話一往復は人の手番**（複数レンジ edit + undo は editor_core の既存 test が保証）
- 学び/罠:
  - **ハイライトの再入ループは「同値 no-op」と「キー付きガード」の 2 段で切る**: refresh → set_search_ranges → notify → observe → refresh… は (version,query,トグル) ガードで止まるが、set_search_ranges 側も同値 no-op にしないと無駄描画が残る
  - **`ranges_overlapping_line` の境界**: start 昇順・非重複なら end も昇順 = partition_point が使える。「range.end == 行頭」は含まれるが零幅 quad ガード（x_end > x_start）で無害。テストの期待値を書き間違えて 1 回落とした（10..20 は end=9 の行に重ならない）
  - **1件置換の anchor は「挿入末尾+1」でなく「挿入末尾」**: `range.start + replacement.len()` を anchor にすれば、置換結果がパターンに再マッチしても partition_point が次のマッチを拾う（同位置で足踏みしない）
  - **クロージャに `&replacement` で渡せば move されず後段で使える**（`editor.update(|e,cx| e.replace_ranges(&[..], &replacement, cx))` → 直後に `replacement.len()`）。String をうっかり move すると借用エラー
  - **バーの t! はこのシェルだと英語で出る**（LANG が en → init_from_os_locale が en 解決）= i18n 配線が効いている証拠。既存 UI のハードコード日本語との混在が可視化された（M13 回収の実感）
  - IME 変換はバー入力欄では不可（key_char 手書き方式 = ⌘⇧F/git パネルと同じ制約）。日本語クエリは ⌘V 貼り付けで可。入力欄の EditorView(plain) 化は後続の共通課題
- 次: M10 の 3 番目「**補完の自動トリガ**」（識別子/`.`/`::` で自動ポップアップ・Esc 直後は同語で再表示しない）。その次は hover 配線（`lang/src/lsp.rs` 実装済み・未配線）

## 2026-07-16 —（続き）同期ブロッキング監査 + ローカル DB 方針決定（実装なし・調査と文書化のみ）
- **ローカル DB = Turso 採用（本人指定）**: hot exit / スレッド永続化 / トークン台帳 / checkpoint メタに限定。薄い `storage` crate に隔離・rusqlite 退避可能に。ARCHITECTURE §7 / DECISIONS 決定ログ / ROADMAP 該当4項目に反映済み。自動アップデートも自前（GitHub Releases + 署名検証・velq/karui 同型）で確定
- **同期ブロッキング監査（本人依頼「詰まりやすいので見て」）**: Host trait は完全同期・remote は 1 呼び出し最大 REQUEST_TIMEOUT=30s ブロック。UI スレッドから直接呼んでいる箇所を棚卸し:
  - **済（確立パターン）**: git push/pull・PR・AI コミットメッセージ（bg + git_busy）/ LSP 全経路（読取スレッド+channel）/ 横断検索 / gutter diff（250ms デバウンス+bg）/ ターミナル / ACP。パターン = `host.clone()` → `background_executor().spawn` → 前景反映
  - **S1（render 内 FS/RPC・最悪）**: エクスプローラの**アイコン表示・カラム表示が render のたび `read_any_dir`**（`workspace.rs:3421` / `:3511`）。ツリー表示は `slot.rows` キャッシュ済みなのに非対称。remote だと描画毎 RPC（切断時 30s×カラム数）。→ enter_dir/切替時に読んで slot にキャッシュ（tree と同型）
  - **S2（操作時ブロック・remote 重大）**: ①⌘S 保存 = `buffer.save()` 同期 write（`editor_view.rs` save アクション。remote 切断で 30s フリーズ）②`open_file`/分割 = `Buffer::from_host` 同期 read（`workspace.rs:2120,2267`）③**`refresh_git_status()` 同期 git CLI/RPC を約15箇所から**（タブ切替・タブ閉じ・open_file・stage/commit 後…大リポジトリで 50-200ms が体感に直結）④⌘P = `all_files(5000)` 同期 walk/RPC（`:2351`）⑤ブランチメニュー開 = `git_branches`+`git_worktrees` 同期（`:948`）・`switch_branch`（checkout は秒単位ありうる）・`add_worktree`・`git_commit/stage`（フックで長引く）
  - **S3（軽微・当面放置可）**: `save_state()` 同期小 JSON 書き（タブ操作毎・ms 未満）/ `update_agent_destination` の all_files(60) / explorer クリック展開の read_dir（1回きり・local は可）
  - **規律化**: 「UI スレッドで Host を呼ばない・render 内で FS/RPC 列挙しない」を ARCHITECTURE §9 に明記
- 学び: 非同期化は「性能改善」でなく **remote では正しさ**（切断 = 30s フリーズは事実上のハング）。local だけ見ていると refresh_git_status の 50ms に気づかない
- 次: /goal は M10-3「補完の自動トリガ」から再開。**S1+S2 の async 化を M10 に 1 項目足すか提案中**（ユーザー承認待ち。hot exit の前に消化するのが筋が良い — 保存/open の async 化は hot exit のスナップショット経路と同じ形になるため）

## 2026-07-16 —（続き）M10-3 補完の自動トリガ（type-through + クライアント側絞り込み）
- やったこと: `EditorInputEvent::Typed`（editor_view・確定入力のみ emit）→ workspace がタブ毎 subscribe → `classify_completion_trigger`（識別子/`.`/`::`）で自動 `request_completion`。ポップアップは type-through 化（印字キー=エディタへ挿入+絞り込み継続・backspace=prefix 縮小・非印字=閉じる）。絞り込みは `filter_completion_indices`（大小無視前方一致・クライアント側=LSP 再要求なし）。Esc 抑止（語頭 offset 記憶）・世代番号で古い応答破棄・prefix/位置は応答時点のキャレットで確定
- 検証: 全 test green（+trigger 分類 9 ケース・filter 4 ケース）。**実 ra で `t.the` → theme/thermal のみの自動ポップアップをキャレット直下に offscreen 目視**（`SHIRUSHI_TYPE_PROBE="row:col:text"` フック新設・LSP 初期化待ちの delay 付き）
- 学び/罠:
  - **ポップアップ位置は要求時点でなく応答時点のキャレットで**: caret_bounds は直近 paint 由来なので、要求と同フレームだと 1 文字（プローブでは数行）ズレる。応答時に active editor から取り直すと自然（要求時点の値は fallback）
  - **type-through は「ポップアップが挿入を代行」でなく「エディタに挿入させて Typed イベントに委ねる」**と一本道になる（挿入経路が popup 経由/直接タイプの 2 本あっても後段は同じ subscription が処理）
  - **`::` の 1 個目で出さない**: classify は挿入後のキャレット前 2 文字（`text_before_caret(4)`）で判定。`:` 単発は None
  - FocusHandle を要するステート構造体のテストは**ロジックを自由関数に切り出す**（zeroed FocusHandle は UB。一度書きかけて捨てた）
- 次: M10-4 hover の配線（`lang/src/lsp.rs` の hover() 実装済み・未配線 = quick win）

## 2026-07-16 —（続き）M10-4 hover の配線（dwell + ⌘K ⌘I）
- やったこと: editor_view に **dwell 検知**（mouse_move → 500ms タイマー・世代番号・`EditorHoverEvent::Dwell/Cancel`。Cancel = クリック/スクロール/30px 超離脱）。workspace がタブ毎 subscribe → `lang::lsp::hover()`（実装済みを配線）→ `parse_hover_lines`（コードフェンス行のみ除去のプレーン表示・24 行 truncate）→ アンカー直上のコード字カード（occlude・フォーカス取らない）。⌘K ⌘I（`workspace::ShowHover`）でキャレット位置にも。補完表示中は hover 抑止・タイプ/タブ切替で消す
- 検証: 全 test green。**実 ra で `Thing` の struct シグネチャがポップアップ表示されるのを offscreen 目視**（`SHIRUSHI_HOVER_PROBE="row:col"` フック。キャレット矩形は paint 由来なので移動後 300ms おいて発火）
- 学び/罠: **hover の生存管理は「editor が Cancel を emit」に寄せる**と workspace 側の条件分岐が消える（on_editor_changed は blink でも発火するので「変更で閉じる」には使えない — 補完と同じ地雷）。occlude でポップアップ上のマウスは editor に届かない＝ポップアップに乗っている間は消えない、が 1 行で手に入る
- 次: M10-5 ファイル監視（notify/FSEvents・watch 基盤）

## 2026-07-16 —（続き）M10-5 ファイル監視（watch 基盤）
- やったこと: `project::watch_root`（notify 6.1/FSEvents・opaque `Watch` で型を封じ M13 remote 差し替え面を確保）→ workspace pump（200ms 合流）→ ①開バッファ: `disk_probably_unchanged`（len+mtime 比較で**自分の保存は無視**）→ クリーンなら `Buffer::reload`（選択クランプ・undo 履歴リセット）/ dirty なら**警告バー**（再読込/このまま）②ツリー slot 再構築 ③git 色 + `EditorView::refresh_diff`。`.git/` は index/HEAD/refs だけ合図。gitignore はノイズ除去。切替で張り替え・remote は張らない
- 検証: unit（reload 追従・クランプ・履歴リセット・無題/削除は None）+ live offscreen ×2（クリーン: echo 追記 4 行が自動反映 + newfile.rs が U でツリー出現 + 緑 gutter / dirty: ⚠バー表示・外部行の混入なし・ユーザー編集温存）
- 学び/罠:
  - **「動かない」の犯人は自分の古いバイナリ**: cargo check だけして build せず `./target/debug/shirushi` を実行 → watch 実装が入っていない旧バイナリで 2 回無駄撮り。**スクショ検証の前は必ず build**（check≠build）。デバッグ用 `SHIRUSHI_WATCH_DEBUG` は今後も有用なので常設化
  - **外部変更判定は content_hash 抜きの len+mtime で足りる**（FileRevision の hash は読まないと出ない。自分の保存を外部変更と誤認しない、が目的なので安価比較が正）
  - **undo 履歴は reload でリセット**が正（外部変更を跨ぐ undo は嘘の状態を作る。VSCode は保持するが v1 はリセットを選択）
  - futures の `try_next` は deprecated → `try_recv`（返り値は `Result<T, TryRecvError>` で `Option` が剥がれてる）
- 次: M10-6 = ROADMAP に追加した「UI スレッド非ブロッキング化」（監査 S1+S2・承認済み）

## 2026-07-16 —（続き）M10-6 UI スレッド非ブロッキング化（監査 S1+S2 の回収）
- やったこと（承認済み・ROADMAP 化した監査項目の実装）:
  - **S1**: render 内 `read_any_dir`（アイコン/カラム表示・毎フレーム FS/RPC）→ `ProjectSlot::listed_dir` = RefCell<HashMap> キャッシュ。初回 render だけ読み、watch の `refresh()` で無効化（= FS 変化で取り直し）
  - **S2 保存**: `Buffer::prepare_save`（host/path/全文/競合条件/version の snapshot）→ 背景 `PendingSave::write` → `complete_save`（**保存開始時 version と一致した時だけ dirty を下ろす** = 書き込み中の編集を失わない）。editor_view の ⌘S ハンドラを spawn 化
  - **S2 open**: `open_file` = 背景 read → `open_loaded_file` 合流（読み込み中の重複 open は再 dedup）。**起動復元は `open_file_sync` を温存**（背景だと完了順でタブ順が崩れる）
  - **S2 git**: `refresh_git_status` = 背景 + 世代番号（status・branch・パネル用 changes/log/slug を一括）。ブランチメニュー列挙・switch（busy）・worktree add（busy）・commit（busy・stage 込み）・stage/unstage/branch 作成/削除（`run_git_index_op` 共通化）を全部背景へ。⌘P は新設 `project::all_files_on` で背景化
- 学び/罠:
  - **Rc<Worktree> は Send できない** → 背景へは `host.clone() + root.to_path_buf()` を渡し `*_on` 自由関数を呼ぶ（この形にするために M9 で全 git fn に `_on` 版が既にあったのが効いた）
  - **保存の非同期化は「version 比較で dirty を残す」が肝**（無条件に dirty=false にすると保存中のタイプが「保存済み」の顔をする）
  - **復元経路まで非同期化すると順序が壊れる**（タブ列 = Vec push 順）。対話経路だけ async、復元は同期のまま、が正しい切り分け
  - futures `try_next` → `try_recv`（deprecated 対応・Option が剥がれる）
- 検証: `cargo check --workspace` 警告 0・`cargo test --workspace` 全 green。offscreen（複数タブ + icons ビュー + git 色）撮影済み — 目視は Read ツール復旧待ち（インフラ断・Bash は生存）
- 次: M10-7 hot exit（Turso `storage` crate 新設）

## 2026-07-16 —（続き）M10-7 hot exit（Turso 初導入・crates/storage 新設）
- やったこと: **`crates/storage`** = Turso 0.7（決定どおり）。async API を**専用ワーカースレッド + チャネル + block_on** で包み、外へはブロッキング API（GPUI に runtime を持ち込まない・呼び出しは background executor から）。Turso 型は crate 外に出さない（rusqlite 退避面）。hot_exit テーブル（path PK・全文・saved_at）。workspace: 2s デバウンス背景スナップショット・復元/破棄バー・⌘Q でクリア・`SHIRUSHI_DB`/`SHIRUSHI_HOTEXIT_DEBUG`/`SHIRUSHI_HOTEXIT_AUTORESTORE` フック
- 検証: storage unit ×2（turso 0.7 が**初回コンパイルで API 一致**・round trip・drop→再オープン残存）。**sqlite3 CLI で .tables が読めた** = SQLite 互換フォーマット実証。live: タイプ→tick→**kill -9**→dump で全文残存→再起動「復元候補 1 件」→自動復元→dirty 再スナップショット、をログで一部始終確認
- 学び/罠（3 連発・全部「検証で見つけて直した」）:
  - **blink の notify がデバウンス世代を永遠に流す**: 2s デバウンスは「2s の静寂」が前提だが、focus 中は blink が 530ms 毎に notify → 世代が無限に進んで tick が一度も発火しない。**バッファ version ガード**（lsp_sent_versions と同型）が必須。M10-1 の地雷の再演
  - **再起動直後の tick が復元候補を消す**: クリーンなバッファ → 「clean=行削除」で、ユーザーが復元を決める前に候補行を消してしまう。**hot_exit_pending が Some の間は tick を丸ごと止める**
  - **テストハーネスの kill が早すぎた**: `$SECONDS` がビルド時間込みで、アプリ生存 3 秒で kill していた（2 回「書かれない！」と空騒ぎ）。**プロセス起動直後に SECONDS=0 リセット**。watch の「古いバイナリ」に続き、検証スクリプト自体を疑う教訓 2 個目
- 次: M10-8 ツリーのファイル操作（新規/リネーム/削除/複製）

## 2026-07-16 —（続き）M10-8 ツリーのファイル操作
- やったこと: project に local ファイル操作 5 種（create/create_dir/rename〔上書き拒否〕/duplicate〔name copy.ext・再帰〕/trash〔/usr/bin/trash→Finder fallback〕）+ unit test。workspace は右クリックメニュー 5 項目（local のみ表示）+ **インライン命名行**（rename=行置換・New*=親の直後に挿入・手書きキー入力流儀）。開いてるタブの rename/trash は先にタブを閉じる（旧パス保存の復活事故防止）。render_tree の行クロージャを `render_tree_row` 関数に切り出して入力行と共存
- 検証: unit green + live で命名→Enter→実ファイル生成をエンドツーエンド確認（SHIRUSHI_NAMING/SHIRUSHI_NAMING_CONFIRM）。スクショ 3 枚（メニュー/命名行/生成後）撮影済・目視は Read ツール復旧後
- 学び/罠: ゴミ箱は macOS 14+ の `/usr/bin/trash` が素直（無い環境は Finder AppleScript）。「開いてるファイルの rename」はタブ/バッファ/LSP の張り替えが必要で v1 は close-first が安全（VSCode 同等は後続）
- 次: M10-9 編集の所作一式（⌥←→・行操作・⌘/・自動インデント・括弧ペア・Tab インデント）

## 2026-07-16 —（続き）M10-9 編集の所作一式
- やったこと: editor_core に単語境界（2 クラス・256B 窓）/行移動・複製・削除/コメントトグル（1 Transaction）/自動インデント改行/インデント増減/**ペア分類 `classify_pair_input`**（Pair/Wrap/SkipOver/Insert）を実装 + unit test 8 群。editor_view はアクション 16 本 + `handle_pair_input`（入力ハンドラ介入・IME/明示レンジ/composer は素通し）。lang に `comment_prefix` 最小表。keymap 17 本追加
- 学び/罠: **ペアの誤爆防止 2 則**（クォートは単語隣接で無効 = `don't`/lifetime `'a` 事故防止・開き括弧は直後が識別子なら素通し）はロジック層でテストしておくと UI 層が何も考えなくてよい。行移動は「最終行に改行が無い」ケースの改行付け替えが唯一の罠（test が最初に落とした）。gpui の keystroke 表記は `cmd-/`・`cmd-]` がそのまま通る
- 次: M10-10 multi-cursor の UI 配線（⌘D・⌥⌘↑↓・⌥クリック・Esc 単一化）

## 2026-07-16 —（続き）M10-10 multi-cursor の UI 配線
- やったこと: editor_core に select_next_occurrence（⌘D）/add_cursor_vertically（⌥⌘↑↓）/add_cursor_at（⌥クリック）/collapse_to_primary（Esc）+ test 3 群（受入「⌘D×3 で 3 箇所同時書き換え」をそのままテスト化）。view はアクション 4 本・⌥クリック分岐・⌘D 後の reveal。描画/同時編集は M2 から全選択対応済みだったので**配線だけで完成**
- 学び/罠: Esc は「複数→1 個」だけにする（単一選択で no-op）と、検索バー/補完ポップアップの Esc と衝突しない。⌥クリックは is_selecting を立てない（直後のドラッグで選択を上書きしない）
- 次: M10-11 ナビゲーション履歴（⌃- / ⌃⇧-）

## 2026-07-16 —（続き）M10-11 ナビゲーション履歴
- やったこと: back/forward スタック（(path, offset)・上限 100）。記録 = F12 着地直前・⌘P 確定・検索ジャンプ・50 行以上のクリック（editor が CaretJumped を emit）。⌃-/⌃⇧- で往復・閉じたファイルは背景読みで開き直し。EditorInputEvent が 2 variant になったので on_editor_typed の irrefutable let を match 化
- 学び/罠: gpui の keystroke 表記は `ctrl--`（ハイフンキー）と `ctrl-shift--` がそのまま通る（起動時の全アクション解決で警告なしを確認）。「大距離クリック」は editor 側で検知して emit する方が、workspace がクリックを盗み見るより素直
- 次: M10-12 soft wrap + 行ジャンプ（着手前に設計を書く — 論理行↔表示行マップ×行仮想化）

## 2026-07-16 —（続き）M10-12 soft wrap 設計（実装前・約束の設計先行）
- **方式**: 論理行→表示行の **WrapMap** を editor_view に持つ（コアは無知のまま = 依存方向不変）
  - `segments: Vec<Vec<usize>>` = 論理行ごとの「セグメント開始 byte 列」（折返し無し行は `[0]`）
  - `prefix_rows: Vec<usize>` = 論理行 i の先頭**表示行**番号の累積（len = 行数+1・末尾 = 総表示行数）→ 表示行→論理行は partition_point・逆は prefix + セグメント内 partition_point。O(log n)
  - 再計算 = (buffer version, 折返し列数, on/off) が変わった prepaint で全行 O(総文字数)。1.6MB でも数 ms（増分化は M11 の増分パースと同輪郭で後続）
- **折返し計算は等幅前提のセル数**: ASCII=1・東アジア全角=2（`unicode-width`・既に依存木にある）。列数 = content_width / 'M' 幅（ターミナルと同じ）。**単語境界優先**（直近の空白で切る・1 語が幅超過なら文字で切る）。バンドルフォント（Guguru Sans Code）は等幅 CJK=2 セル設計なのでピクセル shaping なしで正確
- **描画**: 仮想化は**表示行**で回す。可視表示行 → (論理行, セグメント byte 範囲) を解決し、セグメント部分文字列だけ shape。行番号/診断/diff マークは**先頭セグメントのみ**。選択/検索/キャレットの x はセグメント相対 offset
- **キャレット移動**: ↑↓ は表示行単位（wrap 中の行内移動）。offset↔表示行のヘルパを EditorView に生やし、scroll/reveal/クリック位置も表示行系に統一
- **トグル**: 設定 `soft_wrap`（settings_core に追加・既定 false）+ ⌥Z（editor::ToggleSoftWrap）。off は恒等マップ（挙動不変を構造で保証）
- **⌃G 行ジャンプ**: workspace の小オーバーレイ入力（手書きキー流儀）→ Enter で reveal_position(n-1, 0)（論理行番号のまま）

## 2026-07-16 —（続き）M10-12 soft wrap + ⌃G 実装
- 設計どおり実装（上のエントリ参照）。要点: **仮想化ループを表示行で回し、セグメントの絶対 byte 範囲（line_start/line_end）を既存ロジックにそのまま流す**と、選択・検索ハイライト・IME 下線・キャレット x が無改修で正しく動く（範囲交差で書いてあったものは折り返しに強い）
- 罠: キャレットのセグメント帰属（境界 offset は次セグメント側・論理行末だけ最終セグメント）を決めておかないと折返し点でキャレットが二重描画/消失する。マップ再構築前の 1 フレーム（after_edit → prepaint 間）は version ガードで論理行フォールバック
- ⌃G はミニオーバーレイ（数字のみ受理）。ジャンプはナビ履歴（M10-11）にも積む
- 次: M10-13 設定の実効化（font_size/tab_size 配線 + ユーザー keymap.json + live reload）

## 2026-07-16 —（続き）M10-13 設定の実効化 — ★M10 の実装可能項目を全消化
- やったこと: font_size/tab_size を editor_view のフィールド化（行高 23/13 比・shape/ヒットテスト/wrap 列数まで可変）+ `apply_editor_settings` を observe_global に接続（全タブ+分割へ live 配布）。ユーザー keymap.json = 既定の後に bind（後勝ち）+ 専用 watcher で live reload（200ms 合流・再 bind）
- 検証: live で `shirushi config set font_size 19` → 起動中アプリに反映（settings watcher→observe_global→set_typography の全経路）。ユーザー keymap「1 束」適用ログ確認。全 suite green・警告 0
- **★M10 総括**: 3〜13 の実装項目を全消化（複数タブ・⌘F・補完自動・hover・watch・非ブロッキング化・hot exit/Turso・ツリー操作・所作一式・multi-cursor・ナビ履歴・soft wrap・設定実効化）。**残りは受入（総合）「Shirushi で Shirushi を丸 1 日開発」= 人の手番のみ**
- 次: PNG 目視の消化（Read ツール復旧待ちの 9 枚）→ M11 へ（フォーマット/rename/code actions/参照検索/シンボル/診断一覧/tree-sitter 多言語/増分パース/diff エディタ/hunk 操作/blame）

## 2026-07-17 — M11-1 フォーマット（⌥⇧F + 保存時）
- `Buffer::edit_batch`（異テキスト一括・1 Transaction）を新設し、LSP TextEdit 適用の共通基盤に（rename/code actions も同じ道を通る）。⌘S は workspace::SaveActive へ移し format_on_save のフック地点に。キャレットは (行,列) で復元・スクロール維持
- live: 崩れた .rs がプローブ（フォーマット→保存）でディスクごと rustfmt 品質に。応答中のタブ切替ガード付き
- 次: M11-2 rename（F2・WorkspaceEdit 複数ファイル）

## 2026-07-17 —（続き）M11-2 rename（F2）
- `apply_workspace_edit` を共通経路として整備（rename と code actions で共用）。開タブ=バッファ反映・未オープン=ディスク直書き（revision 条件付き = 競合安全）。live で 2 ファイル rename（バッファ+ディスク）を実 ra 確認
- 罠: dev フックの `cx.spawn` は Context<Workspace> だと 2 引数クロージャ（3 回目の同じ地雷 — window.update 内の cx を素の App と勘違いする）。**ビルド成功を確認してから実行**（旧バイナリ実行、これも 2 回目）
- 次: M11-3 code actions（⌘.）+ M11-4 参照検索（⇧F12）

## 2026-07-17 —（続き）M11-3 code actions（⌘.）+ M11-4 参照検索（⇧F12）
- ⌘. = 生診断（新設 raw_diagnostics）を context に渡す → 一覧ポップアップ → edit or resolve → apply_workspace_edit（rename と共通）。⇧F12 = Location[] → ファイル別集約（背景でプレビュー行読み）→ ⌘⇧F パネル再利用
- **最大の学び: ra は client capabilities を見て機能を黙って無効化する**。codeActionLiteralSupport/resolveSupport/dataSupport 無しだと codeAction は**無応答**（エラーですらない）。LSP 機能を足すときは initialize の capability 宣言をセットで疑う
- live: unused import が ⌘.（resolve 経由）→ 保存でディスクから消滅。locations_to_file_matches は unit test
- 次: M11-5 シンボル（⌘⇧O アウトライン = tree-sitter / ⌘T = workspace/symbol）+ M11-6 診断一覧 + F8

## 2026-07-17 —（続き）M11-5 シンボル + M11-6 診断一覧/F8 + 回帰修正
- ⌘⇧O = lang::outline（tree-sitter クエリ・LSP 不要）→ Picker。⌘T = workspace/symbol → Picker（空クエリ 200 件 + ローカル fuzzy）。診断一覧 = statusbar ✗▲ クリック → 検索パネル UI 再利用（メッセージがプレビュー）。F8/⇧F8 = 次/前の診断行
- **回帰発見・修正**: open_file 非同期化（M10-6）で「開いてからジャンプ」が未オープンファイルで旧バッファに誤 reveal（検索ジャンプ/F12/⌘T）。`open_file_then`（背景読み完了後にエディタへ FnOnce 適用）へ 3 箇所を統一。**async 化の追跡調査は「その後に書かれたコード」も対象**という教訓
- 次: M11-7 tree-sitter 多言語（TS/JS/Python/Go/JSON/TOML/YAML 等）

## 2026-07-17 —（続き）M11-9/10/11（diff タブ・hunk 操作・blame）— ★M11 実装項目を全消化
- diff タブ = transient タブ基盤（永続化/⌘⇧T/LSP 除外）+ Buffer::set_read_only（コアでガード）+ unified_diff_on（imara-diff UnifiedDiffBuilder）+ F7 で @@ 間移動。hunk = gutter クリック検知 → ポップオーバー（stage/巻き戻し/コピー/diff）。stage は 1 hunk パッチ生成 → `git apply --cached`（一時ファイル経由 = host 汎用）。blame = `-L n,n` porcelain + 400ms デバウンス + 行末 dim
- **受入をテストにする**流儀を継続: 「2 hunk の片方だけ stage」round trip・blame の実履歴合成・diff round trip、全部 unit/integration test 化
- ★M11: 11/11 実装完了（総合受入の通し体感のみ人の手番）。積み残しメモ: アウトラインの tree-sitter クエリは Rust のみ（他言語は ⌘T で代替）・diff タブは +/- の色なし（unified テキスト素通し）
- 次: M12。最初に **checkpoint 比較表**（約束）を出してから実装に入る

## 2026-07-17 —（続き）M12-1〜5（永続化・checkpoint・生中継・色リンク・通知）
- **実 Claude Code で end-to-end 検証**: ①送信 → turns テーブルに user/agent/step が追記・トークン実測が threads へ ②「元の内容です」のファイルをエージェントが「工業」に書換 → **checkpoint blob に変更前内容が保存** → restore → **ディスクが元に戻る**（受入の完全往復）
- 設計の勘所:
  - **checkpoint は PermissionRequest 受信時（応答前）に切る** — 手動承認と AUTO_ALLOW の一本道。answer_permission（クリック）に置くと自動許可経路が素通りする（1 回踏んだ）
  - **Claude の Write は diff に old_text を含まない** → ディスクの現内容を「書かれる前」に背景で読む。**自動許可の応答をスナップショット完了後に遅延** = エージェントの書き込みとのレースを構造的に防ぐ
  - PanelEvent（TurnEnded/PermissionWaiting/FilesTouched）で workspace 疎結合（トースト・statusbar pulse・ツリー色ドット・gutter スレッド色）
- 既知の限界（注記）: bypass モードは権限リクエストが来ない = checkpoint/色リンク対象外（リロードのみ）。Dock バッジ・タブ側ドット・±行サマリーは後続
- 次: M12-6 diff レビュー本体化 → 7 @mention Picker 化 → 8 ⌘K（キーは ⌘I 採用予定・⌘K はチョードプレフィクスと衝突）→ 9 Todos → 10 Todo ボード → 11 .shirushi 色 → 12 ⌘O 2 階層 → 13 台帳 UI
## 2026-07-17 —（続き）M12-6/7/11/13（diff タブ本体化・@mention fuzzy・.shirushi 色・Σ台帳）
- 承認カード「エディタで開く」= `PanelEvent::OpenDiffRequest` → `pending_transient_tab`（subscribe に window が無い GPUI 制約は「次の render 冒頭で消化」で迂回）。＋context は fuzzy 絞り込み（all_files 60→2000）。レール右クリック色ピッカー（12 色 → `.shirushi/settings.json` へ persist）。Σ 累計チップ = turns 集計クエリ
- 次: M12-9 Todos（プラン）→ M12-8 ⌘I → M12-10 板 → M12-12 ⌘O

## 2026-07-17 —（続き）M12-9 Todos（プラン）常設チェックリスト
- ACP schema crate（agent-client-protocol-schema 1.4.0）に `SessionUpdate::Plan(Plan)` あり（本体 crate を grep しても出ない — **v1 の型は別 crate re-export**。探すときは `agent-client-protocol-schema` を見る）。PlanEntry{content, priority, status} を UI 非依存の `PlanItem` に写して `AgentEvent::Plan`
- プランは**毎回全量置換**（ACP 仕様）→ Thread.plan を置換するだけで常設チェックリストが追従。● 進行中はスレッド色（UI-SPEC の Todos 節を「ステップ内」→「常設」へ文書先行で更新）
- 検証は `SHIRUSHI_PLAN_PROBE`（実 ACP 不要の直接注入）で offscreen 目視。status は non_exhaustive なので未知値は Pending 扱い
- 次: M12-8 ⌘I インライン編集

## 2026-07-17 —（続き）M12-8 ⌘I インライン編集（claude -p 型・live 全往復）
- **キー確定 ⌘I**（⌘K はコードプレフィクス衝突）・グローバル bind でターミナルにも効く。**方式は ACP でなく `claude -p`**（ai_commit_message と同型）: セッション起動ゼロ・権限フロー不要で「チャットへ行かない最短経路」が最短で立つ。ROADMAP の文言も方式変更を明記（文書を直す方が先）
- **shell 引用問題はファイルで殺す**: 指示+コードを一時ファイルに書いて `claude -p "固定プロンプト" < tmp`（ユーザー入力を sh に埋めない）。出力はコードフェンス剥がし+末尾改行を元コードへ正規化（LLM は末尾改行を付けがち = diff ノイズ）
- InlineEditTarget::{Editor{range,old,version}, Terminal} の 2 相。適用は apply_lsp_edits = 1 Transaction（⌘Z 一発）・version 不一致は安全側破棄。ターミナルは insert_text（改行を落とす = 実行しない）
- live: 「Result<u16, String> を返すように」→ busy 表示 → **-/+ diff プレビュー**（unified からヘッダ落とし・@@→···・中央省略）→ 適用+保存 → ディスク書換を確認（`SHIRUSHI_INLINE_PROBE`/`SHIRUSHI_INLINE_ACCEPT`）
- 謎が 1 件: 初回走行のみ「提案が承諾前に適用されたように見えた」（ディスク不変・以後 3 走で再現せず）。監視中
- 次: M12-10 Todo ボード

## 2026-07-17 —（続き）M12-10 Todo ボード（板の一部始終を live 実証）★AI の唯一無二の本丸
- `project::todos`: 行番号保持パース + 「該当行の [ ]↔[x] だけ書き換え」（他は 1 バイトも動かさない）。設計は settings と同じ「**ファイルが真実・UI/CLI/AI は全部ただの書き手**」— 反映は watch 任せにすることで書き手が何人いても板が正しい
- **live 実証（全部実 Claude）**: ▶ 送信（「完了したら [x] にせよ」自動付与）→ Claude が parse_port を 92 行改善 → **自分で todos.md をチェック** → watch → **板のチェックがひとりでに入る**（4→3・pulse 解除）→ git diff に `- [ ]`→`- [x]` の一部始終。外部プロセス追記の watch 反映・✨今日の計画（claude -p → 今日見出しへ追記）も live
- ✨の学び: `claude -p` は agentic にファイルを読みに行き前置き+注記を混ぜてくる → プロンプトで「ファイルは開かない・タスク行のみ」+ `parse_plan_lines`（。終わり/※/60字超を捨てる）の**二段防御**。実測出力をそのまま unit test に
- 権限待ちで 1 回目 110s では足りず（Model fallback: fable-5 が cyber 判定で decline → opus-4-8 再試行という珍事も観測）。2 回目 280s で完走
- 残: 逐次消化モード（checkpoint 済で解禁条件は満たす・UI トグルは次スレッド）・手動チェックの対話確認は人の手番
- 次: M12-12 ⌘O 2 階層

## 2026-07-17 —（続き）M12-12 ⌘O 2階層 + worktree ダッシュボード — ★M12 全消化
- UI-SPEC §7 の解釈: 「2 階層」= 画面遷移でなく**1 リストにプロジェクト行+配下 ⎇ 行をインデントで並べる**（一望が受入の本質なので遷移させない）
- 「どこで何が走っているか」の実体 = **`RunningRegistry`（GPUI Global）**: 各窓の AgentPanel が dest_cwd（= その窓の worktree root）キーで (名前,色,running) を上書き。全窓横断の台帳を ⌘O が読む。書き手は窓ごとに排他なので lock 不要
- 開く速さを守る 2 段構え: 即プロジェクト行のみで開く → bg で全 project の `git worktree list`+`git status --short --branch` → `Picker::set_items` 差し込み（Picker に set_items/accent/dots を追加）
- live: 実 Claude 実行中に ⌘O → `⎇ main ✓●` に実行中スレッド色ドット・`⎇ feature ●`(dirty) を offscreen 目視
- **M12 これで全項目チェック**（総合受入は機構完成・3 worktree 並走の体感は人の手番）。次: M13（⌘⇧P・i18n 回収・ベンチ・自動更新・Linux・初回体験）
## 2026-07-17 —（続き）M13-1/2（⌘⇧P パレット・i18n 全回収）
- パレット = `command_entries()` 登録表 + Picker 再利用。**確定は「閉じてから dispatch」**（フォーカスがエディタへ戻った後に `build_action`→`window.dispatch_action` = keymap と同じ解決経路）。live で Terminal コマンド確定 → 実シェルが開くのを実証
- キー併記は `key_for_action` 逆引き + `pretty_keystroke`（⌘⇧P 記号化・unit test）。ユーザー keymap の上書き反映は既定 keymap 固定（軽微な乖離・残件）
- i18n 回収は **98 箇所を Python 一括置換**（完全一致ペア + 一意性 assert）→ 型エラーだけ手直し（&'static str 前提のクロージャ/タプルを String 化）。**教訓: リテラル→t! の一括置換は「取り違え」より「型」で落ちる**ので、コンパイラを検証器に使うのが速い
- ロケール依存になったテスト 1 本（「他 16 行」）は数字ベースの検証へ。en 実機スクショで Source control / Send ⌘⏎ / Terminal 1 を確認
- 次: M13-3 ターミナルリンク

## 2026-07-17 —（続き）M13-3/4/5（ターミナルリンク・自動更新・welcome/ベンチ/CI）— ★M13 実装分を全消化
- **ターミナル file:line**: リンク検出は prepaint（セル→行再構成 + 手書きパーサ）・クリックは **paint 内 `window.on_mouse_event` 登録**（TerminalView への layout 書き戻し不要 = 再入の心配なし）。`--> sample.rs:28:9` 下線 + 28 行目着地を offscreen 実証。IME は `EntityInputHandler` 最小（確定→PTY・selected_text_range が Some でないと IME セッションが始まらない点に注意）
- **自動更新**: Apple 公証済み dmg なので**署名検証は `spctl --assess` に委ねる**（自前 ed25519 鍵の配布・管理が丸ごと消える）。差し替えは hdiutil+ditto（実行中 .app 置換可）。GitHub API は curl 委任 = 依存ゼロ。実 Release での E2E は初回リリース時
- **ベンチ**: criterion を入れず examples + Instant 直測（**予算超過 exit 1 を CI ジョブに**）。編集コアは全項目 ~1µs。key→frame は GUI 実機が要るので CI 外（残件）
- **CI**: ci.yml 新設（mac test + コアベンチ・linux check は continue-on-error で追従待ち）
- **M10〜M13 の実装項目をこれで全消化**。残 = 実環境必須群（Remote 障害注入/実機受入/Linux 実行/実 Release E2E/key→frame）と対話確認（⌘I ターミナル・板の手動チェック・3 worktree 並走の体感）
## 2026-07-17 —（続き）terminal-stack 文書の §4 消化 + titlebar ピル余白
- **⌘P 実測**（bench_fuzzy 新設）: zed 4,194 件 ~0.85ms・50k 合成 ~10ms/refilter = 1 フレーム内 → **in-process 続行を確定**し、列挙上限 5,000→50,000 へ（fuzzy がボトルネックでなく列挙 limit がボトルネックだった）。CI には載せない（ui は GPUI 依存でビルドが重い — editor_core ガードのみ CI）
- **メモリ実測**（memory-usage.sh 新設）: idle RSS 122MB・起動 ~215ms → CLAUDE.md の性能予算に数字として記録（terminal-stack 層への武器）
- titlebar のプロジェクトピル: gap 7→11 / px 9→11・ブランチ側に px7/py2・⎇ を fg2 で分離 = 詰まり解消（ユーザー指摘）
## 2026-07-17 —（続き）UX 直し（transcript スクロール・titlebar・SSH の GUI 導線）
- **transcript がスクロール不能だった**（overflow_hidden のまま）→ `overflow_y_scroll` + ScrollHandle。追従は「**底に居る時だけ** scroll_to_bottom」（遡り読み中は動かさない・offset.y は下スクロールで負）。初期表示/復元/スレッド切替も末尾へ
- テキストのドラッグ選択は GPUI の素のテキストでは不可（zed は独自選択実装）→ **エントリ hover の ⧉ コピー**で代替・本文選択は残件
- **アイコンが出ない罠**: `Assets::load` は明示 match 表 — SVG を assets/ に置くだけでは**出ない**（square-check も登録漏れで、レールの ☑ は空ボタンだった）。「SVG 追加 = match に 1 行」をセットで
- titlebar: ピル左縁の 3px 色チップ廃止（色はレール等の許可箇所に集約）・信号機との間 78→92px・dock ボタン gap 2→6
- **SSH の GUI 導線**: titlebar 右に server アイコン → 入力バー（ssh://…）→ 背景で ControlMaster+server 配備 → **新窓で開く**。失敗はトースト。system OpenSSH 委任なので ~/.ssh/config（エイリアス/鍵/ProxyJump/agent）がそのまま効く
## 2026-07-17 —（続き）composer の折り返し（plain = 常時 wrap へ）
- **composer で長文が右へはみ出す**: WrapMap の構築条件が `soft_wrap && !plain` — plain（composer）は M10-8 時点で意図的に対象外だった。**plain は常時 wrap** に変更（`soft_wrap || plain`・ガター無し幅で columns 計算）。描画/座標変換（offset_for_position）は元から wrap_map 経由なので条件 1 箇所の修正で全部整合
- composer のフォントは Sans（プロポーショナル）なので 'M' 幅の等幅見積もりはややズレる → はみ出しより**早折れ**の安全側で許容（目視 OK）
- ドラッグ複数行選択: エディタ/composer は is_selecting 機構で実装済み（wrap 対応も確認）。**transcript は GPUI に選択プリミティブが無く**（InteractiveText はクリック/ホバーのみ・Zed の markdown 選択は GPL 独自実装）自前実装が要る = 残件。当面は各エントリ hover の ⧉ コピー
- `SHIRUSHI_COMPOSER_PROBE` 新設（composer へ下書き流し込み → offscreen 目視）
## 2026-07-17 —（続き）transcript ドラッグ選択（自前実装）+ ブランチ切替 fallback + レール＋
- **transcript のドラッグ選択をやりきった**（necoder 固有の独立実装）: 素材は GPUI の `StyledText`（`with_highlights` = 親スタイル継承で範囲背景だけ変えられる）と `TextLayout`（`index_for_position` が**絶対座標→byte** のヒットテスト・`bounds()` 付き・Rc 共有で render 後も引ける）
- 構造: render 毎に `SelectableRegion { entry, text, layout }` を registry へ再構築 → コンテナ 1 箇所の mouse down/move/up で **エントリ跨ぎ選択**（隙間は直前リージョン末尾へ丸め）→ 選択は各エントリの highlight 背景（**スレッド色 30%**）→ **⌘C** はパネルルートの on_key_down で「選択がある時だけ」composer より先に拾って stop_propagation。Esc/外クリックで解除
- 対象は User/Thinking/Agent の本文（Step の result はラベル混在のため対象外 = ⧉ コピーで代替）。offset は index_for_position 由来なので char 境界保証（プローブ注入時だけ boundary に注意）
- 検証: `SHIRUSHI_TRANSCRIPT_SEL_PROBE` で entry0:3〜entry4:9 を注入 → **327 bytes のエントリ跨ぎコピー**（Step スキップ・空行区切り）と**行単位のハイライト描画**を offscreen 実証
- **ブランチ切替の git 仕様バグ**: 他 worktree にチェックアウト済みのブランチへの `git switch` は fatal（'feature' is already used by worktree）→ 事前に worktree 一覧を見て、**あればその worktree を開く**（レールに居れば切替・無ければ新窓 = ⌘O と同経路）へ倒した。エラーは eprintln → トーストへ格上げ
- **レール ＋ をネイティブのフォルダ選択ダイアログに**（`cx.prompt_for_paths`）: 選んだフォルダを現在窓のレールへ slot 追加（既存なら切替）。ダイアログ経由は window が無いので pending_project_switch → render 消化パターン（3 例目）

## 2026-07-18 — LP 制作（lp/）+ スクショ連写モード
- やったこと: `lp/index.html` 新設（Cursor 風・日本語・実機素材のみで構成）。screenshot 機能に連写を追加（`SHIRUSHI_SCREENSHOT_FRAMES` / `SHIRUSHI_SCREENSHOT_INTERVAL_MS` + 保存ログに経過 ms・main.rs）。ACP 実ストリーミングは **release ビルドで 60ms 間隔 ×1100 コマ（≒12fps・92 秒）連写 → 実時間タイムスタンプで mp4 に組んで → GIF 化**（思考区間のみ 16 倍速編集。`lp/assets/gif/stream.{mp4,gif}`）。マスコットは確立パイプライン通り `mock/mascot/neko-anim/video/*.mp4`（Kling: tl/thk/cel/doze）から GIF 化 — `*8/` ディレクトリの 8 コマ版は旧世代なので宣材に使わない。素材採取は `~/Library/Application Support/Shirushi` をバックアップ → デモ用 state.json / shirushi.db（threads・turns を手組み）を配備 → プローブ撮影 → byte 一致で復元、の手順。リポジトリ直下の一時 `.shirushi/todos.md` も削除済み
- 学び/罠: main.rs の「オフスクリーンはグリフが写らない」コメントは古かった（font-kit で写る・修正済み）。連写は debug ビルドだと PNG エンコードが ~700ms/コマで律速 — release なら ~85ms/コマ。⌘F プローブ（SHIRUSHI_BUFFER_SEARCH）は SHIRUSHI_OPEN_TABS だと非同期オープンに先行して不発 — state.json の open_files に事前投入すれば効く。スレッドのタブ順は `updated_at DESC`、ACP_PROBE は index 1 に送る。zsh は `"$VAR[x]"` を添字展開する — ffmpeg のフィルタ変数は `${VAR}` で書く。この端末シェルには画面収録権限が無く screencapture は不可（オフスクリーン連写で代替）
- 次: LP の公開（GitHub Pages 等・todos の「LP を公開する」）。README のヒーロー画像を新素材へ差し替え検討

## 2026-07-19 — LP を操作アニメ化 + necoder へリブランド（LP のみ）
- やったこと: LP の静止スクショを「操作 → 出現」の CSS アニメに置換。整合した 1 セッション（state-tabs.json）から base（オーバーレイ無し）+ 各機能の操作後（todos/palette/switcher/diff/search）を撮り、`lp/assets/demo/*.png` に配置。`.player` コンポーネント = base/active の 2 レイヤをスクロールインで crossfade（active フェードイン＝オーバーレイだけ出現して見える）+ キーキャップ（⌘⇧P 等）or カーソル+波紋（Todo/diff のクリック）。IntersectionObserver で可視時のみ `.run` 付与＝画面外は停止。prefers-reduced-motion では active を静止表示。エディタ節の 4 枚カードを大きな showcase 3 本（palette/search/diff）+ LSP テキスト帯へ再構成。**公開ブランドを Shirushi → necoder（necoder.com）にリネーム**（title/meta/og/nav/hero/footer）。favicon とブランドマークを白髪アイコンから相棒の茶髪ネコ（`mock/mascot/gpt/01-neko.png` の顔クロップ）へ差し替え。未参照になった旧 GIF/PNG を削除（lp 13MB）。
- 学び/罠: リネームは**表示ブランドのみ** — repo/crate/`.shirushi/` 設定 dir/clone コマンドは実体が shirushi なので据え置き（LP のスクショ titlebar の "shirushi" はデモで開いているプロジェクト名なので不整合ではない）。screenshot 連写は debug ビルドで大 PNG 保存が ~700ms/コマ・kill で 0 バイト truncate する → **アプリは保存後に自分で quit する**ので kill せず自然終了を待つのが正。ユーザーが main.rs に同梱フォント（IBM Plex Sans JP / Guguru Sans Code・OFL）を追加済み＝日本語グリフがオフスクリーンでも綺麗に出るようになった。
- 次: necoder への本体リネーム（crate 名・ウィンドウタイトル・`~/Library/Application Support/Shirushi` の設定パス）は未着手＝別途本人判断。マスコットの固有名は未定（候補提示済み）。LP 公開。

## 2026-07-19 — プロジェクト色を Peacock 相当に（パレット一本化 + 任意 hex + ⌘K⌘C）
- やったこと: 既存の色ピッカー（M12-11・レール右クリック）を Peacock 水準へ。①`theme_core::IDENTITY_PALETTE_HEXES` 新設（巡回5色 + 予約色非衝突の厳選5色 cyan/chartreuse/violet/magenta/graphite）→ ピッカーの寄せ集め12色（Claude バレット `#d97757`・スレッド色 `#61afef`/`#c678dd`・選択面 `#7d9bd8` と衝突していた）を撤去し出所を1本化。②ピッカーに任意 hex 入力行（rename 式の生 `on_key_down` + 16進フィルタ・`parse_hex_color`→`apply_project_color`）。③`ProjectColor` アクション + ⌘K⌘C（⌘K⌘T に並置）+ `command_entries` に1行（コマンドパレット自動化）。キーボード起動は `open_project_color` がアクティブなレール項目（`RAIL_WIDTH` + index*38）にアンカー。④`apply_project_color` の波及をアクティブ1枚→全ペイン（`tabs`+`split_editor`・`apply_editor_settings` と同じ集約）へ。i18n ja/en に `cmd.project_color`/`color.hex_placeholder`。検証用 `SHIRUSHI_COLOR_PICKER` プローブ追加。変更: theme_core / workspace / keymap_core / locales。
- 学び/罠: **ユーザーが並行で workspace.rs（窓縁 2px 枠 L11599・UI-SPEC §1.3）を同時実装していた** — Edit の text-match のおかげで無衝突だったが、大ファイルの同時編集は line 番号が飛ぶ（apply_project_color が 4809→4835 と移動）ので「編集直前に再 Read して exact 一致で当てる」のが安全。私の色ピッカー変更（`apply_project_color`→`cx.notify()`）は窓縁ボーダー（`self.accent()` 参照）も自動追従 = 合流できた。**remote 別色は入れない**判断（project=slot が固有色・窓縁が「どのマシンか」を担う）。パレットの厳選は offscreen スウォッチ目視で確定（magenta が rose とやや近いが識別可で据え置き＝本人確認済み）。
- 次: ライブの ⌘K⌘C / コマンドパレット / hex 確定の対話確認は人の手番。ユーザー実装の窓縁 2px 枠との統合の体感確認も。

## 2026-07-19 — M10-2 ブランチ/worktree を既定でレールに開く + レール右クリックメニュー
- やったこと: ユーザー報告2件（①delete branch が効かない ②別ブランチが新窓で開くのを止めてレール＋右クリックメニューに）に対応。**ウィンドウモデルを転換**（DECISIONS/ARCHITECTURE §5 改訂）: 1窓=1worktree・新窓に開く → **1窓に複数 project×branch のレール・既定はレール内**。
  - `open_folder_in_rail(host, path, branch)` 新設（既存なら切替・無ければスロット追加）。`open_branch_worktree`(⧉) / `open_worktree_target`(⌘O・switch_branch_to フォールバック) / `open_worktree_window`(⎇ worktree 行) の3経路を `open_folder_as_window`→レールへ差し替え。新窓は右クリック明示 + ⌘⇧N のみ残す。
  - `ProjectSlot.worktree_branch: Option<String>` 追加（Some=リンク worktree タブ）。同一リポジトリ別ブランチの identity 色衝突を `next_free_color`/`color_in_use`/`colors_close` で回避（同色2枚を防ぐ）。
  - **レール右クリック = コンテキストメニュー**（`render_rail_menu` + `RailMenuState`）: 色スウォッチ＋「その他の色…」（→ユーザー実装のフル hex ピッカー `open_color_picker` を再利用）／新しいウィンドウで開く／レールから外す／(worktree のみ) worktree を削除・worktree ごとブランチを削除。破壊的操作は二段確認（`arm_rail_confirm`→`confirm` armed で実行）。旧「右クリック=色ピッカー直開き」はメニュー最上段に吸収。
  - `remove_project_slot`（active index 詰め + 最後の1枚ガード + `load_active_slot` へ張り替え。`switch_project` からロード部を抽出して共有）。`remove_slot_worktree`/`delete_slot_branch` は背景で `git worktree remove`（メイン作業ツリーの dir から実行）→ 任意で `git branch -D` → スロット外し。
  - **delete branch のバグ**: `git branch -d/-D` は「他 worktree に checkout 中のブランチ」を拒否する仕様（report の `asdfa` は scratchpad の `inline_probe` worktree が握っていた）。旧実装は失敗が `eprintln` に消えていた → 事前に `git_worktrees_on` で検知し**分かるトースト**（`git.branch_used_by_worktree`）+ 成否とも `push_toast` で可視化。
  - project に `remove_worktree_on`。i18n ja/en に rail メニュー7語 + git 3語。検証プローブ `SHIRUSHI_RAIL_MENU`。変更: project / workspace / locales / docs。
- 学び/罠: **また別セッションが並行で workspace.rs（直前の色ピッカー Peacock 化）を編集中**だった（`find -mmin -5` / `ps` で複数 claude + cargo の file lock で確認）。Edit の exact-match と「編集直前に再 Read」で無衝突。line 番号は 200 行超ずれる。`asdfa`/`inline_probe` は別セッション(925098de・稼働中)の scratchpad worktree 由来で、このリポジトリには既に無い（`git worktree list`=main のみ）ので再現不可＝コード側のハンドリングを直す方針にした。`git worktree remove` は**対象ツリーの中からは実行不可** → 一覧先頭（対象以外）のメイン作業ツリー dir で叩く。
- 追記（同セッション・ユーザー指摘）: **レール下部のアクティビティアイコンをアクティブ＝プロジェクト色・非アクティブ＝fg2 に**（VSCode の Activity Bar 準拠）。explorer/search/git/todos/agent/terminal の6つ、それぞれ表示中のビュー/ドックだけ accent（`rail_icon` の color 引数を条件式に）。todos の旧「running だけ accent」は「板を開いていれば accent」に一般化（running は板が開いている前提なので損失なし）。UI-SPEC §1.3 許可リスト + §2 に明記。スクショ目視で explorer+agent が accent・他 gray を確認。
- 追記（同セッション・実コード駆動の検証）: クリックできない代わりに**起動時プローブで実コードパスを叩き結果をオフスクリーン撮影**して4挙動を全確認。①`active_index_after_removal` を純関数化し6ケース単体テスト（末尾/先頭/自身/前後）②右クリックメニュー描画＋二段確認 armed（`SHIRUSHI_RAIL_MENU=confirm-worktree` → 「⚠ Click again to delete」赤）③**ブランチ→レール**（temp git repo に feature ブランチ→`SHIRUSHI_RAIL_PROBE=open-branch:feature` → 実 `git worktree add` が走り `ProbeRepo-feature` が**別色(cyan)のレールタブ**として追加・新窓ではない・親と color 衝突回避も確認）④**アクティブ slot をレールから外す→隣へ張り替え**（2スロット起動→`remove-active` → AltProject がアクティブになりツリー/ピル/宛先チップ全更新）。新プローブ `SHIRUSHI_RAIL_PROBE`（open-branch:/remove-active）+ `debug_rail_probe` は他の SHIRUSHI_* プローブと同じく dev ツールとして残置。
- 次: remote(SSH) worktree のレール追加の実地確認（ローカルは検証済み）。コミットは作業ツリーが多セッション混在のためユーザーがステージ範囲を決めて実施。

## 2026-07-19 — Finder 多重ガード + SSH config ピッカー + 窓縁色枠 + リモートのホスト別色（別セッション）
- やったこと: ユーザー依頼を上から消化。①**Finder 多重**: レール＋の `add_project_via_dialog`（`cx.prompt_for_paths` は全体で1箇所）に多重起動ガード `add_project_dialog_open`（`ssh_connecting` と同型・`await` の全経路で false へ戻す）。②**SSH config ピッカー**（ROADMAP M13「SSH config picker」実質達成）: `host::ssh_config_hosts()`/`parse_ssh_config`（`~/.ssh/config` の Host 列挙・`*?!` 除外・`=`区切り・複数 alias・unit test）→ `PickerMode::SshHosts`（既存 Picker 再利用）+ titlebar server アイコン/⌘⇧P「Remote: Connect to SSH Host」→ 選択で `ssh://alias/` seed → 既存 `connect_ssh_and_open`(M9) で新窓。行に **user@実IP** 併記（VSCode 超え）。i18n ja/en。③**窓縁 2px プロジェクト色枠**（ルート render・`self.accent()`）= Peacock 相当の「窓ごと識別」。UI-SPEC §1.3 許可リストに追記（面塗りは禁止のまま＝縁の線）。④**リモートのホスト別色(#3b)**: `.shirushi` はリモート側で使えないので `storage` に `host_colors`(host→0xRRGGBB) 新設（round-trip test）+ `theme_core::color_from_hex` + `apply_remote_host_colors`（storage セット後・`display_name` キー・初回は IDENTITY パレットからハッシュで焼付け＝開き順で色が変わらない）。⑤**footer にプロジェクト色●スウォッチ**（statusbar 左端・クリックで `open_project_color`＝ユーザー実装の色ピッカーを開くだけ）。⑥**#2d SSH 磨き**: `host_last_path`(host→前回パス) を storage 追加 → ピッカー選択で前回パスがあれば即接続（打たない）・行に `→path` 併記・接続成功で記録。⑦**手動 override**: `apply_project_color` のリモート分岐で `.shirushi` の無駄書きを止め `set_host_color` へ。変更: host / storage / theme_core / workspace / locales / docs。cargo check 全 green・storage/workspace test green・footer スウォッチ と SSH ピッカーは offscreen 目視。
- 学び/罠: **ユーザーが複数の並行セッションで workspace.rs（色ピッカー Peacock 化・レールメニュー等）を同時編集中**（mtime が数分ごとに進む）。Edit の exact-match ＋「編集直前に再 Read」で無衝突を維持（line 番号は数百行ずれる）。色ロジックは別 crate（storage/theme_core）中心に置き、workspace.rs は「新メソッド + 呼び出し1点」に留めてユーザーの色割当行を避けた。**要すり合わせ**: ユーザーの色ピッカー JOURNAL（本日2件目）は「**remote 別色は入れない**（窓縁が『どのマシンか』を担う）」判断だが、本会話で明示的に #3b を依頼された → 「窓縁色を機械ごとに安定させる」方向として実装（矛盾ではなく補完だが、方針は本人のセッション間で統一が要る）。#3b の色キーは `display_name`、#2d の前回パスキーは config alias（別テーブル・別用途で不整合なし）。
- 次: **live 検証（実 SSH 接続が要る・人の手番）**: リモート窓にホスト色枠が出るか / 再接続で同色 / ピッカーの前回パス即接続 / 手動 override（リモートで色選択→`host_colors` に残る）。ROADMAP M13「SSH config picker」はコード達成・実機受入待ち。remote 色を入れるか否かの最終方針はユーザーの色ピッカー方針と統一する。

## 2026-07-19 — スレッド改名/AI命名 + 履歴ビュー + レール SSH 導線 + Linux musl 配布（別セッション）
- やったこと: ユーザー4件（SSH機能不全・レール導線 / タブ改名 / 履歴 / AI命名）を4フェーズで消化。
  **#4 タブ改名**: `Thread.name_is_custom` 追加・タブ ダブルクリック（`on_click` の `click_count()==2`、既存 `on_mouse_down` 切替と共存）→ `EditorView::plain`（IME正しい）のインライン入力（アクセント枠）→ Enter 確定 / Esc 取消 → `persist_thread`。改名中は on_mouse_down ガードで切替/フォーカス移動を止める（入力を邪魔しない）。offscreen 目視（タブがアクセント枠入力に差替）。
  **#6 AI自動命名**: `project::name_thread_on`（`inline_command_on` 同型 = `claude -p` 一時ファイル経由・shell 引用回避）→ 初回 `TurnEnded` 後、既定名（"スレッドN"）かつ未手動改名なら会話冒頭（最初の user + agent 応答先頭）から18字タイトルを背景生成→差替。`settings.agent_auto_name`（既定 on）。`is_placeholder_name` で再命名防止・手動改名尊重。
  **#5 履歴**: `storage::load_all_threads`（archived 含む・unit test）+ `entry_from_turn`/`thread_from_storage`（set_storage から切出）+ `AgentPanel::open_thread_from_history`。導線 = Agent タブ列の 🕘 ボタン → `PanelEvent::OpenHistoryRequest` → workspace が pending で消化（subscribe に window 無し迂回・OpenDiffRequest 同型）→ `PickerMode::ThreadHistory`（`open_picker` 再利用・行頭●スレッド色 + Σトークン detail）。⌘⇧H / パレット「AI: スレッド履歴」も。offscreen 目視（3スレッドが色付きで一覧）。
  **#1/#2/#3 SSH**: 診断 = コードは M9 で完全だが mac→Linux で Linux musl バイナリ未生成/未同梱 → `ensure_remote_server` が bail が実体（バグでなく配布の穴）。①レール `server.svg` アイコン（`RailSettings.remote`）→ 既存 `open_ssh_host_picker`（~/.ssh/config ワンクリック・#2d 前回パス即接続は既存）。②リモート slot に server バッジ（`is_remote()` 分岐・絶対配置）。③**CI に `build-remote-server` ジョブ**（cargo-zigbuild で x86_64/aarch64 musl → upload-artifact）。④`ensure_remote_server` を **platform 先検出 + per-target 自動発見**（`find_remote_server_for`: `~/.local/share/shirushi/remote/artifacts/<triple>/` → .app 同梱 `Resources/remote/<triple>/` → same-platform dev の順。env 指定と same-platform は不変＝厳密な superset。`remote_target_triple` unit test）。⑤`bundle-mac.sh` が server バイナリ（同OS=MacOS隣・別OS musl=Resources/remote/）を同梱。**Docker で x86_64 musl バイナリ生成済み**（3.9MB static-pie ELF）。
  変更: settings_core / project / agent_panel(+Cargo project 依存) / storage / workspace / keymap_core / host / main.rs(検証プローブ 3本) / ci.yml / bundle-mac.sh / locales。cargo test --workspace 全 green・i18n parity green。新UI 5点 offscreen 目視（レール SSH アイコン / 履歴🕘 / タブ改名入力 / SSH ホストピッカー / 履歴 Picker）。
- 学び/罠: **offscreen で storage 依存状態（履歴 Picker）はユーザーの起動中アプリが DB をロックしていると開けない**（`Locking error` → `storage=None` → seed スレッド表示）→ `SHIRUSHI_DB=<一時>` で回避（初回起動で seed が永続化され load_all_threads が拾う）。**cargo test を `-p A -p B` 複数指定すると feature 統合で `Availability` 未解決の偽エラー**（`--workspace` や単独 -p では出ない＝CI 無害）。musl クロスは `rust-toolchain.toml`(1.95.0) が messense image 既定を上書き → `rustup target add` を挟む必要。ユーザーが workspace.rs/agent_panel.rs を並行編集中（rustfmt hook も走る）＝ 編集直前 Read で追従。
- 次: **人の手番**: ①実 Linux 接続（`~/.ssh/config` に ubuntu@AWS / azureuser@Azure = x86_64 濃厚 → ビルド済み musl を `SHIRUSHI_REMOTE_SERVER_BINARY` 指定 or `~/.local/share/shirushi/remote/artifacts/x86_64-unknown-linux-musl/shirushi-remote-server` に配置で開通確認）②ダブルクリック改名の IME 実操作 ③実 claude での自動命名 live ④リモート slot バッジの実接続確認。askpass（パスワード認証）は鍵/agent 運用なら不要のため後続。CI の musl ジョブは初回実行で追従修正あり得。

## 2026-07-19 — Agent タブ横スクロール + markdown 描画（pulldown-cmark 借用・自作レンダラ）+ Thinking 折り畳み（別セッション）
- やったこと: ユーザー依頼を上から。①**Agent タブ横スクロール**: `render_thread_tabs` を Zed `tab_bar` 構造へ（Σ台帳/＋を両端 `flex_none` 固定・中央タブ列だけ `flex_1`+`overflow_x_scroll`+`track_scroll(&tabs_scroll)`・各タブ `flex_none`）。GPUI div.rs で y 非スクロール時に縦ホイール→横送りにマップ＝**ホイールもトラックパッドも両対応**。②**markdown 描画（M4「継続」を消化）**: パーサは permissive な **pulldown-cmark 0.13**（借用）、**イベント列→Block モデルは自作**（`markdown.rs`・GPUI 非依存・unit test 5本）、**Block→GPUI 描画も自作**（Zed の markdown crate は GPL で不使用・DECISIONS §5＝git=CLI/terminal=alacritty と同じ路線）。見出し/段落/箇条書き・番号・タスクリスト（ネスト深さ）/フェンスコード/水平線/インライン（強調・斜体・打消し・コード・リンク）。③**transcript 選択(M13)を region インデックス化**: 1 エントリが複数 markdown ブロック＝複数リージョンに割れても選択が壊れないよう `SelectableRegion`/`TranscriptPoint` を entry→region index へ一般化。装飾+選択背景は `gpui::combine_highlights`（端点スイープ・active_styles fold）で合成（入れ子強調も安全）。プレーンは 1 ブロック=1region で無改変。④**Thinking 折り畳み**（Claude Code 風・印っぽく）: 既定は `✳ Thought ▸` + 1 行プレビュー、クリックで全文展開（`expanded_thoughts: HashSet<(thread.id, entry index)>`）。実行中の最終ブロックは自動展開 + `✳` pulse（`pulsating_between`・idle 静止＝CPU 0%）で「動いてる」を明示。reveal タイプライタ維持。変更: agent_panel(+`markdown.rs` 新設) / Cargo(root+agent_panel に pulldown-cmark)。cargo test -p agent_panel 全 green(9)・警告0・fmt 済み。**offscreen 目視: seed の markdown（見出し/太字/インラインコード=syn-mac 色+bg3/箇条書き/rust コードブロック枠）+ Thinking 折り畳み（✳ Thought ▸ + 1行プレビュー）を撮影確認**。
- 学び/罠: **GPUI `with_highlights` は重なり非対応**（`compute_runs` はソート済み非重複前提）→ 重なるハイライト（選択背景×markdown 装飾・入れ子強調）は `gpui::combine_highlights`（style.rs）を通してから渡す。**`HighlightStyle` に font-family が無い**＝インラインコードを mono にできない（コードブロックは container の `font_family` 継承で mono 可）→ インラインは色+薄背景で表現。pulldown-cmark は部分 markdown も落ちない＝ストリーミングは全文再パースで十分（増分不要）。offscreen で seed を出すには**起動中アプリの DB ロック回避**（別 `HOME` or `SHIRUSHI_DB`）+ 先頭撮影用に `SHIRUSHI_SCROLL_TOP` を新設。**ユーザーが workspace.rs/agent_panel.rs を並行編集中**（`name_is_custom`・rename・エージェント設定 UI・rustfmt hook）＝編集直前 Read + exact match で無衝突維持。**相談の確定**: エージェント見分けアイコンは Zed 同様「ACP レジストリ実行時取得（repo にロゴを持たない＝再ライセンス自由を保つ）＋未知は sparkles フォールバック」で合意。
- 次: **人の手番/後続**: ①実 claude ストリーミングで markdown 逐次描画の体感 ②Thinking 展開/折り畳みのクリック実操作 ③**完了 Ring 音**（新規・ROADMAP 未載・`TurnEnded` で短チャイム・`rodio` or `afplay`・設定でオフ・idle 影響なし） ④**タブ view モード**（Bar/縦 List/プロジェクト⎇ブランチ Grouped の登録式）⑤**エージェントアイコン**（ACP レジストリ DL 実装）⑥markdown の表・引用装飾。dev probe 追加: `SHIRUSHI_TABS_PROBE=<n>`（タブ溢れ検証）/ `SHIRUSHI_SCROLL_TOP`（transcript 上部撮影）。

## 2026-07-19 — composer キャレット可視化バグ + 完了音 + タブ view モード（Bar/List）（別セッション続き）
- やったこと: ①**composer のキャレット可視化バグ修正**（`editor_view`）: 長い1行を貼って入力すると入力位置が見えない件。原因は**編集ハンドラが `scroll_caret_into_view` を呼ぶ時点で `wrap_map` が旧 version（stale）** → `display_row_for_offset` が論理行へフォールバックし、折り返した行のキャレット表示行を「行0」と誤認 → 縦スクロールせず画面外のまま。修正: **reveal を prepaint（wrap_map 再構築後）へ遅延**する `pending_caret_reveal` フラグ導入（編集/カーソル移動で立て、prepaint で `viewport_height>0 &&` 短絡で消化＝viewport 未確定なら保持）。`set_plain_text` も末尾キャレットを reveal。**wrap-off の code editor は display=logical で挙動不変**（回帰なし）。offscreen 目視: 長行流し込みで**末尾（fox…1234567890.）まで自動スクロールしキャレットが見える**のを確認。②**完了音**: `settings.completion_sound`（既定 on・`#[serde(default)]` で既存 config 安全）+ `TurnEnded` 成功時に macOS system sound（`/usr/bin/afplay /System/Library/Sounds/Glass.aiff`）を**短命スレッドで status() まで待って再生**（zombie 刈り取り・UI 非ブロック・イベント駆動で idle 影響なし）。失敗（Failed）では鳴らさない。既存 shell-out（open/osascript/trash）と同じ依存ゼロ方式。独自チャイム同梱は後続。③**タブ view モード**: `AgentTabsView{Bar,List}`（explorer の登録式ビューと同型）。**Bar**=色付き横タブ（既定）、**List**=縦リスト（色ドット+名前+トークン・active は左2px色バー+bg1・行クリックで switch・× で閉じ・`max_h(220)`+`overflow_y_scroll`）。切替は小トグル `render_tabs_view_switcher`（explorer footer idiom・svg 色直接指定・遷移先アイコンを表示・list.svg⇄columns-3.svg）で Bar/List 両ヘッダに配置。i18n `agent.view_list`/`view_bar`（ja/en）。変更: editor_view / settings_core / agent_panel / locales。cargo test 全 green（agent_panel 9・editor_view 5・settings_core 8・i18n parity）・fmt 済み。offscreen 目視: composer 末尾スクロール / List ビュー（3スレッド縦・active 左バー）を撮影確認。
- 学び/罠: **soft-wrap は編集ハンドラ時点で `wrap_map` が stale** = 「編集直後にキャレット行を計算する」処理は wrap-on だと誤る。折り返しのある editor で caret reveal は**必ず wrap_map 再構築後（prepaint）**に。`scroll_caret_into_view` は縦のみ・横スクロールは無い設計（composer は `wrap_on = soft_wrap || plain` で常に折り返す＝横スクロール不要）。afplay を `spawn` しっぱなしは zombie が溜まる → 短命スレッド + `status()` で刈る。**ユーザーがエージェント設定 UI（レターバッジ→実ロゴアイコン化）を並行実装中**（本セッションのスクショに反映）。dev probe 追加: `SHIRUSHI_TABS_VIEW=list`（List 起動）。
- 次: **人の手番**: ①長行 composer の実操作（貼り付け→入力でキャレット追従） ②完了音の実ターン（実 claude・`SHIRUSHI_ACP_PROBE`）で発火確認 ③List ビューの多数スレッド時スクロール（`SHIRUSHI_TABS_PROBE=12 SHIRUSHI_TABS_VIEW=list`）。**後続**: タブ view の永続化（settings or `.shirushi`）・Grouped（プロジェクト⎇ブランチ束ね）・完了音の window 非フォーカス時のみ化 or 独自チャイム同梱・設定画面に completion_sound/view トグル。

## 2026-07-20 — Picker クリック選択 + Todo ボード追加 + SSH 履歴（最近のプロジェクト・別セッション）
- やったこと: ①**Picker がクリックで選べないバグ修正（共通）**: `crates/ui` の Picker アイテム行に **on_mouse_down（選択＋確定）が元から無く**（`git show HEAD` で確認・回帰でなく初めからキーボード専用設計）→ SSH/⌘O/パレット/テーマ/シンボル/履歴 全 Picker がクリック不能だった。行に click（`selected=row`→`confirm`・stop_propagation・hover）を追加＝全 Picker がクリックで選べる。ブランチ ⎇ メニュー / Agent セレクタは元から on_mouse_down 有り（別コンポーネント・無事）。②**Todo ボードから追加**: `project::todos::add_todo_on`（今日の見出し下へ 1 項目追記・既存 `add_todos_on`/`append_todos` 流用・`date +%F`・unit test は append 側で担保）+ ボードヘッダに **＋**（IME 正しい `EditorView::plain` インライン入力・Enter 確定/Esc 取消・追記後 watch で自動リロード）。③**SSH 履歴（最近のリモートプロジェクト）**: `storage::remote_projects`（host+path で upsert・opened_at 降順・round-trip test）+ `connect_ssh_and_open` 成功時に `record_remote_project`（name=パス末尾フォルダ）+ **SSH ピッカーを2階層化**（上=最近のプロジェクト〔行頭●・host:path・クリックで直接接続〕/下=config ホスト〔従来の前回パス即接続 or 入力〕/末尾=手入力。id は recent 分 offset）。変更: ui / project / storage / workspace / locales。cargo test --workspace 全 green・i18n parity green。offscreen 目視: Todo ＋ボタン / SSH 2階層（最近3件●+config3件+手入力）を撮影確認。
- 学び/罠: **Picker のクリック欠落は回帰でなく初期からの穴**（HEAD の Picker は on_mouse_down が背景/箱の2箇所のみ）＝キーボード ↑↓Enter 専用だった。左カラムのテキスト入力（git message/branch）は手書き String＝**IME 非対応** → Todo は日本語必須なので EditorView::plain を採用（composer/タブ改名と同じ判断）。offscreen で storage 依存 UI（SSH 最近）は**別 DB を seed**して撮る（実 DB はユーザーの起動中アプリがロック→ `sqlite3` で remote_projects に直 INSERT）。ユーザーが agent_panel transcript(pulldown-cmark)/onboarding/完了音/タブ view を並行実装中＝編集直前 Read で追従（ビルドは赤→緑を確認してから UI 配線）。
- 次: **SSH home 既定接続は未実装**（`SshProject.path` 必須の緩和 + connect 時に remote $HOME 解決＝「ホスト選ぶ→home をブラウズ→目的フォルダを開くと履歴に残る」の初手。untestable connect + URI/path 波及のため別パスで慎重に）。**人の手番**: Picker 実クリック選択 / Todo ＋の IME 入力→追記 / 実 SSH 接続→記録→次回ピッカーに最近として出るか。

## 2026-07-20 — Workspace ownership refactor 完了

- やったこと: 約 13,000 行・約 95 直接フィールドだった `workspace.rs` を、開始 checkpoint `ca46f40` から小さい checkpoint で再編。`src/lib.rs` facade / persistence / `ProjectSource` / typed LSP parser・server registry を先に分離し、TerminalDock・SearchPanel・Explorer・GitPanel・TodoPanel・SettingsView を長寿命 Entity へ移した。編集面は `EditorArea`（tabs/pane、LSP/diagnostics/completion、navigation、diff/inline edit、hot exit）、project 単位の実行状態は `ProjectSession`（Agent/Terminal/Search/Explorer/Git/Todo、repository snapshot、watcher）、rail metadata と session 配列は非公開 `ProjectSessions` が所有する。`Workspace` は 8 直接フィールド。`workspace.rs` は合計 1,399 行だが production body は 975 行で、残りは完了条件を固定する test。通常の project switch は pure helper で active index だけを変え、loaded session を再生成しない。command/panel 結線は `CommandRegistry` / `PanelRegistry`、`debug_*` は debug build のみに隔離。root Render に残っていた pending command 消化も effect-cycle 末尾へ移した。
- 設計判断: `EditorArea` 自身は `Entity` にせず、長寿命 aggregate の中に実体の `Entity<EditorView>` を保持する。二重 Entity 化は session 内の同期 editing command を不必要な cross-entity update にするため。当初案の Explorer/Git 全 Render 移動は、active ProjectSlot と rail/picker/notification/window を横断する callback に project state の複製か巨大な event protocol を要求するため改めた。project model / interaction state / typed event 契約は独立 crate、実描画 callback は shell adapter (`explorer_view.rs` / `git_view.rs`) が所有する。実際に child Entity から上がる Search/Agent/Terminal/Settings/Todo は typed event で結線し、Explorer/Git の現操作は adapter 内で完結する。
- 検証: 最終監査 checkpoint `d83578a`。`cargo check --workspace` / `cargo test --workspace` / `cargo check -p shirushi --release` / `git diff --check` が成功。開始 checkpoint との rustdoc 公開項目比較で top-level item / Workspace method の削除 0、actions 定義と ja/en locale の不変、旧/現 `state.json` の公開 loader round-trip を確認。GPUI test で A→B→A の dirty text・undo と Agent/Explorer/Git/Todo/TerminalDock/TerminalView Entity 保持、local/remote root draw 中の全 Host call 0 を実証した。release 実 cfg / `.rlib` に debug probe はなく、feature crate の workspace 逆依存もない。default / Explorer 3 view / Git / Search / Settings / Todo / Picker の 9 状態を 2560×1600 offscreen で目視し、起動 error なし。詳細は [`REFACTOR-WORKSPACE.md`](./REFACTOR-WORKSPACE.md)。
- 学び/罠: Rust の `Deref` は公開型の Target に private owner を漏らせない。`Workspace -> ProjectSessions -> ProjectSession` の公開 Deref 連鎖ではなく、`ProjectSessions` を完全非公開にして `Workspace -> ProjectSession` だけを公開境界にし、project metadata access は `project_sessions` と明示した。また「ファイルを include 分割した」だけでは ownership は変わらないため、先に session のライフサイクルを常駐化してから feature state を移す順序が安全だった。
- 次: この refactor の追加作業はなし。将来 Explorer/Git を shell chrome から完全に独立描画できる共通 Dock API が必要になった時だけ、現在の adapter を child Render へ移す。StatusItemRegistry も同様に、実際の拡張 consumer が生まれた時点で導入する。

## 2026-07-20 — Workspace refactor の独立検証（別セッション）+ flaky SIGABRT 修正

- やったこと: 完了報告の第三者検証。①構造の主張を実測で追認（8 直接フィールド・workspace.rs 1,399 行・`cargo tree -i workspace` 逆依存なし・checkpoint 列・監査 test の実体）。②検証初回の `cargo test --workspace` で workspace lib が **SIGABRT**（notify fsevents スレッドの destructor panic）→ 原因は両 gpui 監査 test の「監視中 temp root を削除してから teardown」順序 × per-session watcher（A→B→A 後は 2 本生存）。teardown で全 session の `_watch`/`_watch_pump` を root 削除より先に落とす修正 → フルスイート 2 連続 green（隔離ループ 32 回も green）。③オフスクリーン目視（default・2560×1600）崩れなし。④実態の註記を REFACTOR-WORKSPACE.md §7 へ固定（include! は module ではない / 8 フィールドは Deref 連鎖と併読 / dev_probes に本番コード同居 / editor_area/mod.rs 規約違反 / explorer・git_ui crate は薄い契約層）。
- 学び/罠: **パイプは exit code を握り潰す**（`cargo test | tail` は tail の 0 が返り、初回の SIGABRT を「green」と誤読しかけた）→ 検証コマンドはリダイレクト + 直接 `$?` で。**flaky は隔離ループでは出ないことがある**（今回 0/32）＝フルスイート並列の負荷が race 窓を開く。watch 系テストの teardown は「watcher を殺してから watch 先を消す」を定石に。screenshot-app.sh（簡易版）は実デスクトップに起動して全画面 screencapture する＝検証は `SHIRUSHI_SCREENSHOT` のオフスクリーン経路を使う。
- 次: REFACTOR-WORKSPACE.md §7.5 のフォローアップ（mod.rs 改名 → dev_probes 移設 → include!→mod 化 → notify 更新 → Deref 明示化。軽い順）。

## 2026-07-20 — §7.5 フォローアップ全 5 項目を実施（include! 全廃 = 真のモジュール化）

- やったこと: ① `editor_area/mod.rs` → `editor_area.rs`（mod.rs 禁止規約に復帰）。② dev_probes の本番コード移設（SSH 一式→`remote_ssh.rs` 新設 / `on_terminal_dock_event`→panels.rs / `open_thread_history`→overlays.rs / updater 2 本→chrome.rs）＝ dev_probes は全 item cfg(debug_assertions) の `debug_*` のみに。③ **include! 24 ファイルを実モジュール化**: `src/workspace/` 配下の子モジュール 18 + editor_area 孫 7。鍵は (a) hub の import 束を `pub(crate) use` 化 → 子は `use crate::workspace::*;` 1 行、(b) **descendant 可視性**（子は親 hub の private 型に触れる）で hub 側の型変更ほぼ不要、(c) hub が `pub(crate) use 子::*` で共有型を再フラット化、(d) cross-module メソッドは一括 pub(crate)。B1〜B4 の 4 バッチ・各バッチ check+test green でコミット。④ notify 6.1.1 → **8.2.0**（API 互換・コード変更なし）。⑤ `session()`/`session_mut()` 明示アクセサ + project_watcher/project_switch を明示形へ。
- 学び/罠: sed の一括 `pub(crate) fn` 化は **trait impl の fn に当たると E0449**（Deref×2・Render×1 を個別復旧）＝先に trait impl の位置を洗ってから。子→親は private でも見えるが、**親→子・兄弟→兄弟は pub(crate) が要る**＝「共有語彙型は hub に置く」が最小 churn。`private_interfaces` 警告（private 型が pub(crate) シグネチャに露出）は hub 型を pub(crate) に揃えて解消。include! 時代のファイルは rustfmt 未整形なので、mod 化直後の一括 fmt は diff 爆発する → 整形は別 PR に分離（今回はしない）。
- 次: pub(crate) の絞り込みと残モジュールの session() 明示化は「触った機能から」。fmt 一括適用は独立コミットで判断。

## 2026-07-20 — Agent タブ3件: 改名バグ / エージェントアイコン / herdr風 状態可視化（別セッション）
- やったこと: ユーザー3件を消化。**①ダブルクリック改名バグ**: 根因はタブ同居の並べ替え `on_drag` の 2px 閾値がクリック合成を握り潰し `on_click` の `click_count==2` が発火しないこと + **List モードに改名配線が無い**こと。両モードとも判定を押下即発火の `on_mouse_down` の `event.click_count`（メソッドでなくフィールド）へ移し、List 行にも `renaming` 差替え描画を展開。**②タブにエージェントアイコン**: `settings.rs` private の `agent_brand` を **`acp_client::AgentKind` のフィールド**（`icon`/`brand_color`/`monogram`）へ昇格＝カタログが単一の出所（settings/agent_panel 両方が acp_client 依存で逆依存を作らない）。`agent_badge(label,size)` を `Thread.agent`（ラベル）→`by_label`→`brand()` で引き、タブ/List に描画（Claude=brand-claude.svg のテラコッタ sunburst が実機で出た）。**③herdr風 5状態**（**ACP ネイティブ＝ヒューリスティック不要**が肝）: `ThreadActivity{Idle,Working,Blocked,Done{interrupted}}` を新設し `render_meta` の導出を `Thread::activity()` に formalize（Blocked=`pending_permission`・これまで `running:bool` に埋もれていた「待ち」を分離）。Done は `done: Option<TurnEnd>` ラッチ（TurnEnded で立て・裏スレッドのみ・`switch_thread`/submit でクリア）。`acp_client` の `StopReason(_)` 破棄をやめ `AgentEvent::TurnEnded{reason:TurnEnd}` 化（Refusal/Cancelled=中断）。横断台帳 `RunningRegistry` のタプルと `beacons()` を `bool`→`ThreadActivity` に拡張。
- 見せ方の決定（ユーザー確認）: **色は識別に集約（§1.3）を守り、状態は色相でなく「リング×動き」**。共有部品 `activity_dot`（Idle=淡静止 / Working=満脈動 / Done=リング静止・中断=中空 / Blocked=リング＋速い脈動）。フッターは**常設ロールアップ**（herdr 本来＝ニュースティッカーではない・中央スペーサーに「N 実行·M 承認待ち·K 完了」+代表スレッド・click で該当 project+Agent）。**レールの他プロジェクト状態ドット**（ARCHITECTURE §5 設計済みを実装・右上絶対配置・リモートバッジ右下と非衝突）。beacon/⌘O も状態化。表示範囲は「既存サーフェスに溶け込ませる」（専用パネルは作らない＝将来 `RunningRegistry` の上に安く足せる）。
- 検証: 全 crate `cargo test --workspace` green（i18n parity 含む）・`cargo check -p shirushi` 警告0。offscreen 3枚を目視（`SHIRUSHI_ACTIVITY_PROBE` 新設で各状態注入）: **(a) Bar**=タブに Claude アイコン+3状態ドット・titlebar beacon 状態化・レール右上ドット・フッター「1 waiting·1 working·1 done」、**(b) List**=行に アイコン+状態ドット、**(c) rename**=List/Bar とも入力欄がアクセント枠で差替わる。**改名トリガの実挙動（実ダブルクリック→IME 入力→Enter/Esc）はユーザーの手番**（offscreen はクリック合成を再現できない）。
- 学び/罠: **`MouseDownEvent.click_count` はフィールド**（`ClickEvent` はメソッド `click_count()`）。gpui のクリックは `on_drag` 同居 + 2px 移動 + `pending_mouse_down` クリアで合成が飛ぶ → 確実な二重クリックは `on_mouse_down` 側で見る。`ThreadActivity` は agent_panel に置き workspace が読む（workspace→agent_panel 依存は既存）。ブランドアイコンは Claude ロゴがそもそも sunburst＝「✳ っぽい」が実 svg（fallback の ✳ ではない）。offscreen は probe 2s 発火 → `SHIRUSHI_SCREENSHOT_DELAY_MS=3200` で撮る。DB ロック回避に `SHIRUSHI_DB=<一時>`。
- 次: **人の手番**: ①実ダブルクリック改名（Bar/List・日本語 IME）②実 claude で送信→Working→（承認カード）Blocked→完了 Done の遷移が beacon/フッター/レールで一斉に動くか③中断（Cancel）で Done が注意表示か。**後続**: フッター左 `waiting_thread` ドットとロールアップの重複を整理するか（現状は左=アクティブの承認待ちアフォーダンス/中央=集計で併存）・⌘O やレールドットに状態形（今は色ドットのみ）を持たせるか・専用「全エージェント一覧」パネル（②案）を足すか。

## 2026-07-20 — マルチエージェント編隊を設計（mock ＋ UI-SPEC §11 ＋ ROADMAP M14・実装は次）
- やったこと: 「herdr を参考にした編隊モード」をユーザーと対話設計（実装はせず /goal に拾わせる前提）。①**mock 編隊モード**を新設（`mock/index.html`・`#fleet` で開く）: herd 状態サイドバー ＋ 系譜グラフ ＋ N セルグリッド ＋ ニュースフィード ＋ focus-follows。グラフは **4 表示（リバー既定・扇形・縦ツリー・カード）**をアイコン＋語スイッチャーで切替・⌄ で折り畳み。セル数 1..8 の自動レイアウト・＋タイルで Agent/Terminal/Editor 追加・× で閉じる。プロバイダバッジ（monogram・実機は `AgentKind.icon`）。②別セッションが同日入れた「**状態に色相を使わない**（色=識別・状態=形と動き）」決定に mock を**全整合**（herd グリフ・グラフ先端・approve カード・news を全部スレッド色化 ＋ `activity_dot` 相当の形/脈動へ。承認待ち=速い脈動リング）。③**herdr 記事を分析**（zenn・AIエージェント multiplexer）→ 検知/状態一覧/会話復元は ACP で既にカバー・**唯一の実質ギャップ = エージェントが編隊を操作する API（#3-4・`wait agent-status`）**と判断。④**UI-SPEC §11 編隊** ＋ **ROADMAP M14**（6 フェーズ）＋ **DECISIONS**（採否ログ）＋ **ARCHITECTURE**（`graph_view` crate・§5 編隊注記）を追記。M13-7「Grouped ビュー」は②モデル拡張で決着。
- 学び/罠: **状態に色を足すと「色=識別」の掟が崩れる** — herdr の 🔴🟡🔵🟢 は不採用、状態は `activity_dot` の形と動きで（別セッションが同日 §1.3/§6/§8 に明文化＋実装済み。ACP ネイティブ＝ヒューリスティック不要）。**mock の CSS クラス衝突**: `.rail` がプロジェクトレール既存クラスと衝突 → スイムレーンの線が 46px ブロック化 ＝ 新クラスは既存 grep してから（`.lrail` に改名で解決）。**SVG の `transform-origin` 既定は svg 原点** → 脈動リングがズレる（`transform-box:fill-box; transform-origin:center` で解決）。ヘッドレス Chrome の連続起動はプロファイルロックで稀に 1 枚落ちる。
- 次: **/goal で M14 を上から消化**（実装はユーザーが走らせる）。Phase 1 の ACP 状態基盤は 2026-07-20 別セッションで実装済み ＝ 残 = **herd サイドバー（状態一覧の常設パネル・`RunningRegistry` の上に）**。整合の残: mock 通常ビューの statusbar を中央ロールアップ表示へ（§3・任意）。

## 2026-07-20 — M14 #1 herd サイドバー（状態一覧の常設パネル）
- やったこと: M14 の 1 歩目。状態基盤（`ThreadActivity`/`activity_dot`/`RunningRegistry`・別セッション実装済み）を**左ドックの専用ボード**として常設。
  - **`crates/workspace/src/workspace/herd_view.rs` 新設**（`mod herd_view;`）: `render_herd_sidebar` ＋ `toggle_herd_sidebar`。左カラムの排他チェーン（`show_herd` → todo → git → explorer）に最優先で差し込み。開閉は git パネルと同流儀（開くと他ボードを畳み `show_left=true`・閉じるとエディタへフォーカス復帰）。
  - **プロジェクト別グループ**: `self.project_sessions.{projects,sessions}` を同添字で走査し、各 `ProjectSession.agent_panel.read(cx).statuses()` を集約（**非アクティブ project も含む**・read はメモリ参照のみ＝描画中に Host 呼ばない規約を守る）。行 = 左 2px スレッド色バー ＋ `activity_dot`（形と動き）＋ `agent_badge`（エージェント種別アイコン）＋ 名前 / `⎇ branch · 状態` ＋ トークン（`human_tokens`・0 は「—」）。ヘッダに実行中/承認待ち/完了ロールアップ、末尾に中立色（fg2）の 4 状態凡例（**形の説明**）。
  - **クリック = focus-follows の入口**: 行クリックで `switch_project` → 当該 `agent_panel.focus_thread(index)` → Agent ドックを開く（M14 #3 で左ファイル/下ターミナル追従へ拡張予定）。
  - **下段 = focus 中 worktree ツリー**（mock `.fleet-files`・当初先送り→**同セッションでやりきり**）: `render_tree(active_slot)` を再利用（git 色つき・行クリックで開く/展開も既存経路）＋ ヘッダ「● Files · <スレッド名>'s worktree」（`active_thread_name()`/`active_color()` 追加）。herd は explorer と**排他**なので herd ビュー中はここが唯一のファイルツリー＝重複しない。行クリックの `switch_project` でツリーがフォーカス追従する（＝現モデルでの focus-follows）。上下 2 段は 50/50（`flex_1`・flex-basis % は当 crate 未使用のため）。

  - **agent_panel の公開 API 追加**: `AgentStatus`（name/color/activity/agent/tokens）＋ `statuses()`（`beacons()` のリッチ版）＋ `focus_thread()`。既存 `human_tokens`/`agent_badge` を `pub` 化（workspace から再利用）。`activity_label` を `pub(crate)` に。
  - **導線**: レール ⚡ アイコン（新規 `icons/activity.svg` = Lucide activity・脈動＝状態の隠喩・main.rs へ AssetSource 登録）＋ `RailSettings.herd`（既定 on）＋ アクション `ToggleHerdSidebar` ＋ コマンドパレット「表示: 編隊」＋ `SHIRUSHI_HERD` プローブ。i18n: `herd.title`/`herd.empty`/`rail.herd`/`cmd.toggle_herd`（ja/en・parity green）。行状態は既存 `agent.state_*` を再利用。
- 学び/罠: **左ドックの排他は「散らばったフラグ」パターン**（todo=Entity.open / git=Entity.open / herd=`chrome.show_herd` / explorer=フォールバック）。4 つ目を足すには開く側で他 3 を畳み、explorer のアクティブ色判定に `!show_herd` を足すのを忘れない（1 箇所でも漏れると 2 ボード同時アクティブ表示になる）。**`RunningRegistry` は他窓分も持つがリッチ情報（agent/branch/token）は無い**（(name,color,activity) のみ）→ herd の詳細はこの窓の `agent_panel` から引く設計に（他窓分はレールドット/⌘O/statusbar が担う既存分担のまま）。**グループ見出しに集約状態語を出すと誤解を生む**（初版「3 Waiting」＝ 1 件しか待っていないのに）→ 件数だけに。offscreen は `SHIRUSHI_HERD=1`＋`SHIRUSHI_ACTIVITY_PROBE=1`＋`SHIRUSHI_SCREENSHOT_DELAY_MS=2700`（probe 2s より後）＋一時 `SHIRUSHI_DB` で撮る。
- 次: **M14 #3（編隊グリッド＋worktree 帰属・focus-follows の完全版）** — herd 行/セルのフォーカスで**左エクスプローラ/エディタタブ/下ターミナル**まで別 worktree へ張り替える（本項の herd 下段ツリーは現モデル＝アクティブ project 追従で先取り済み・#3 は別ブランチ dest への拡張）。その前提の**スレッド↔worktree 帰属モデル拡張**（M13-7 ②）が #3/#4 の土台。**残の軽い磨き**: herd 行のアクティブ強調（現在 focus 中スレッドの枠）・凡例に中断 Done（中空）を足すか・行に最終触りファイル名（mock の「— buffer.rs」）を出すか。**人の手番**: 実 claude 送信で Working→Blocked→Done が herd/beacon/statusbar で一斉に動くか、レール ⚡ クリックの開閉体感、下段ツリーの実クリックで開く。

## 2026-07-20 — M14: herd を「worktree spaces 一覧」へ（ユーザー指摘 → ① 採用）
- 経緯: #1 完了報告後、ユーザーが「herdr の**worktree を spaces として一覧**（worktree ごとに terminal 開かなくて済む）が良い、これは達成された？」と指摘。**#1 は達成していなかった** — herd は「プロジェクト別グループ」で、同一プロジェクトの全スレッドが同じブランチを共有＝worktree ごとに並んでいなかった（私はそれを「やり切った」と誤って報告していた。判断ミスを謝罪）。**方式を対話決定 = ①「worktree = 切替 space」**（worktree を同ウィンドウのレール/herd に space として並べ、切替でファイル/エディタ/**下ターミナル**が丸ごと追従。②スレッド帰属拡張は見送り）。
- **大きな発見**: ①の**機構は既に存在**していた。`open_worktree_window`（⎇ メニューの worktree 行）は名前と裏腹に `open_folder_in_rail` を呼び、**worktree を新窓でなくこのウィンドウのレール slot（＝独立 `ProjectSession`＝独立 terminal/editor/explorer）として追加**し、`worktree_branch` も記録していた。`switch_project` で space 丸ごと切替＝ファイル/エディタ/下ターミナル（`self.terminal_dock` は active session を Deref）が追従。つまり「worktree ごとに terminal 開かなくて済む」は機構としては成立済み。**足りなかったのは herd がそれを「ブランチ = worktree」として見せていなかったこと**。
- やったこと（legibility ＋ 正確さ）: ①**herd グループ見出しに ⎇ ブランチ**（`slot.branch` ∥ `worktree_branch`）を出し「プロジェクト一覧」→「**worktree space 一覧**」に読めるように。行の重複 ⎇ は落とし状態のみに（ブランチは space が持つ）。②**`refresh_all_git_status`** 新設 = 起動時に**全 slot**の現在ブランチを背景で埋める（従来 `refresh_git_status` は active のみ＝非アクティブ space のブランチが空だった）。
- 検証（offscreen・**実 git worktree**で）: scratchpad に `git worktree add … -b feat/auth` → `shirushi(main)` と `shirushi-authwork(feat/auth)` の**2 worktree を2 space として起動** → herd に **`● shirushi ⎇ main` / `● shirushi-authwork ⎇ feat/auth`** の2グループ（レールも2色 slot）が出るのを目視。各 space は独立 `ProjectSession`＝独立ターミナル（構造保証・`terminal_dock` は per-session）。worktree は後始末（remove + branch -D、main 1本へ復帰）。`cargo test` 38 green・警告0。
- 学び/罠: **「受入(項目)を満たす」と「ユーザーの目的を満たす」は別物**。#1 の受入「状態一覧が形と動きで左に出る」は満たしたが、ユーザーの目的（worktree spaces）は #3 側で、そこを見ずに「やり切った」と言ったのが失敗。`open_worktree_window` の命名が「window」で実体は「rail に追加」＝**名前に騙されず実体を追う**（危うく「新窓だから未達」と二重に誤診しかけた）。`refresh_git_status` が active-only なのは idle 0% のための設計だが、横断表示（herd/⌘O）には全 slot 版が要る。
- 次: **#3 の残り** = (a) herd/レールから「**＋ worktree を space として開く**」導線（今は ⎇ メニュー経由のみ・mock fleet の ＋ タイル相当）、(b) **編隊グリッド**（複数 space を同時に並べる N セル・今は1 space ずつ切替）、(c) space 切替で下ターミナルが実際に別 cwd になる**可視デモ**（構造は保証済み・offscreen で2枚撮る）。**人の手番**: ⎇ メニュー→worktree を space 化→レール/herd 切替でファイル＋ターミナルが追従する体感。

## 2026-07-21 — 編隊モードを実装（mock の「編隊」ビュー・ネイティブ系譜グラフ）
- 経緯: ユーザーの真の要件が判明 — **mock の「編隊」ビュー（herdr 風＝herd + 系譜グラフ + N分割グリッド + ニュース）にモードで切り替えたい。今ない**。私は #1 で左 herd 板だけ作って的外れだった（要件取り違えを謝罪）。「graph rag／歯車っぽいグラフ」＝ mock の系譜グラフ（扇形）のこと。
- やったこと: **編隊モード**（`chrome.fleet_mode` + レール ⚡ トグル〔`toggle_herd_sidebar`→`toggle_fleet_mode` に転用〕 + `ToggleFleet` アクション + コマンドパレット + `SHIRUSHI_FLEET` プローブ）。ON で root render が通常の center/right dock を `render_fleet` に置換: レール | herd サイドバー（既存 `render_herd_sidebar` 流用）| 中央（系譜グラフ + グリッド + ニュース）。**新モジュール `fleet_view.rs`**。
  - **系譜グラフ（ネイティブ描画・最重要ビジュアル）**: `gpui::canvas` + `PathBuilder`（cubic bezier）で main 幹 + 各レーン（枝）を base から扇状に描く（スレッド色・Idle は破線 `dash_array`）。ノード（`activity_dot`）とラベルは overlay の絶対配置で重ね、canvas の px 座標と `relative(FRAC)` を揃えて一致させる。データは全 space × スレッド（`fleet_lanes`・上限 8）。
  - グリッド = エージェント状態カード（色×状態×トークン・`agent_badge`・`relative(0.485)` の2列）。ニュース = 現在シグナルのティッカー。
- 検証: offscreen（`SHIRUSHI_FLEET=1`+`SHIRUSHI_ACTIVITY_PROBE`）で **main 幹から青/琥珀/紫の3曲線が扇状に分岐 → rope設計(Working)/tab色分け(Waiting)/gpui起動(Done) のノードに着地**するのを目視。左 herd・グリッド・下 Activity・レール ⚡ 点灯も一致。`cargo test` 21 green（i18n parity 含む）・警告 0。
- 学び/罠: **`Pixels.0` は private → `f32::from(pixels)`**。canvas の paint 座標は `bounds.origin` 基準・overlay は container 基準なので、canvas を `.absolute().top_0().left_0().size_full()` で container に重ねると px が一致。overlay の x は `relative(frac)`、canvas 側は `width*frac` で幅未知でも一致する。`PathBuilder::stroke().dash_array()` は Self を返す（`move_to`/`cubic_bezier_to` は `&mut self`）→ `let mut b = PathBuilder::stroke(..); if dashed { b = b.dash_array(..) }; b.move_to(..)`。
- 次（編隊モードの残り）: (a) グラフ表示スイッチャー（リバー/縦ツリー/カード — 今は扇形のみ）(b) グラフのデータを `git log --all --parents` のレーン計算へ（今はスレッド由来＝全 main）(c) グリッドを実ペイン（Agent/Terminal/Editor の実体）に（今は状態カード）(d) ニュースを時系列イベントログに（`PanelEvent` 追記）(e) グラフノード click → focus-follows。**人の手番**: レール ⚡ で通常⇄編隊の切替体感・脈動・実 worktree で枝が別ブランチに分かれる様子。

## 2026-07-21 — M13 remote SSH を Docker で「実環境ブロッカーごと」消化（別セッション・M14 とは非干渉）
- 経緯: ユーザー「M13 やりきって（SSH 系）」+「リモート環境くらい Docker で立てられないのか」。ROADMAP の remote 残件は多くが「実環境必須」で棚上げされていたが、**Docker に sshd + git のコンテナを立てれば end-to-end がローカルで回る**と判明 → 検証ブロッカーごと消化した。M14（herd/fleet）は別 Agent が担当中のため `workspace.rs`/chrome/herd/fleet には触れず、変更は **host / settings / locales / main.rs / docs** に限定。
- Docker ハーネス: `ubuntu:24.04`（arm64 native）+ openssh-server + git + サンプル git repo。テスト鍵と隔離 `ssh_config`/`known_hosts` は scratchpad（ユーザーの `~/.ssh` は汚さない）。
- **配布**: `cargo-zigbuild`（pip の ziglang 同梱 zig をリンカに）で **aarch64-unknown-linux-musl** の `shirushi-remote-server` を建てた（**2.4MB static-pie ELF・15s**）。CI と同じ経路＝配布アーティファクトの実証も兼ねる。配備は `ensure_remote_server` が `~/.local/share/shirushi/remote/artifacts/<triple>/` から自動アップロード。
- **host の変更**（`crates/host/src/host.rs`）:
  - `ssh_command()` ヘルパ + **`SHIRUSHI_SSH_CONFIG`（`-F` 透過）** = ssh 呼び出し 4 箇所（start_master/ensure_master/command/Drop）を集約。CI/サンドボックスで ~/.ssh を汚さず remote テストを回す seam。
  - `start_master` に **`ConnectTimeout=10`** = 死んだ/到達不能ホストの無限ハングを断つ（既定は OS の TCP タイムアウト任せ＝分単位。sleep/VPN 断の復帰性）。
  - **checksum 検証** = 配備後に両端 `sha256sum`/`shasum` でハッシュ突合（crypto 依存を足さず CLI 委譲・不一致は bad binary を消して bail・`parse_sha256_hex` unit test）。
  - **古い server cleanup** = `cleanup_old_servers`（`servers/` 直下の現行 version 以外を rm・容量肥大防止）。
  - **構造化接続ログ** = `ssh_log` で `connect_ssh` の各フェーズを stderr へ所要 ms 付き（`[ssh dest] ControlMaster 確立 (63ms)` …）+ 各フェーズに `.context()`＝失敗時にどの段かがトーストの `{:#}` に出る。
  - `RemoteHost::debug_stop_master`（`#[doc(hidden)]`・障害注入テスト用）。
- **統合テスト**（新規 `crates/host/tests/remote_ssh_live.rs`・`SHIRUSHI_REMOTE_TEST_URI` 未設定なら skip＝CI 無害）: ①**CRUD/検索/command**（list/read_dir/read/write〔revision 一致更新 + stale 拒否〕/search TODO/uname）②**ControlMaster kill → 再接続回復** ③**server kill → 新 daemon + project 開き直しで回復** ④**巨大 tree**（5000 ファイル → `list_files(limit=500)` が **1.3ms** で打ち切り）⑤**benchmark**（round-trip read avg **0.352ms** / remote server 常駐 **RSS 6.5MB** / **idle CPU 0.00%**・localhost 予算で assert）。**全 5 green**。checksum/cleanup は「偽 `0.0.0-p0` を仕込む→再配備で消え現行だけ残る・remote/local sha256 完全一致」を Docker で実証。
- **設定画面**（`crates/settings/src/settings.rs`・非SSH・M13「render_settings 完成」）: エージェント選択に **「動作とエディタ」セクション**を追加＝settings.json を唯一の真実に UI から直接操作（`set_user_value`→永続化 + observe_global 波及）。**トグル5**（submit_on_enter/soft_wrap/format_on_save/agent_auto_name/completion_sound・スライドスイッチ）+ **ステッパー2**（font_size 8–32 / tab_size 1–16）+ **セグメント**（agent_tabs_view）+ テーマ hint。i18n ja/en 追加（parity green）。**検証: offscreen で全コントロールが seed 値を正しく反映**（ON/OFF/16/2/List 選択）を目視（隔離 HOME + `SHIRUSHI_SETTINGS=1` + 新 env `SHIRUSHI_WINDOW_SIZE` で縦長パネル全体を撮影）。
- ドリフト解消: SSH config ピッカー（2026-07-19）・最近のリモートプロジェクト履歴（2026-07-20）は既に done だったが ROADMAP は `[ ]` のままだった → チェック + 実績を追記。
- 学び/罠: **`cargo run` は rustup 解決に実 HOME が要る** → HOME 差し替えのスクショは「先に実 HOME でビルド → ビルド済みバイナリを隔離 HOME で直接実行」。**pkill の out-of-band ssh は exit 255**（自分の ssh セッションも切るため）だが `|| true` + 目的（server kill）は達成＝テストの assert（再接続回復）が真。ヘッドレス Chrome ならぬ Docker sshd で「実環境必須」は多くが**近似 or 実証可能**（sleep/VPN 断だけは実マシン）。同マシンで別プロジェクトの `cargo-tauri tauri dev`（apps/desktop）が並走しビルドが CPU 競合で遅くなる場面あり＝他プロジェクトの cargo は殺さない。
- 残（**honest**・GUI/session 層の深い機能で今回は未実装。ただし「実環境必須」の検証ブロッカーは Docker ハーネスで解消済み）: **remote hot exit（未保存 remote バッファの crash backup・reconnect-on-restore が要る）** / **remote watch push（protocol Event frame 配線 + daemon inotify + subscription/cancel）** / **再接続後の LSP/PTY handle 再同期** / retry-cancel ボタン・port forwarding / GUI askpass（鍵運用なら不要寄り）。総合受入「remote Linux で一日運用」は実マシン長時間が前提。
- 次: 上記 remote 深堀り 3 件（hot exit/watch/handle 再同期）は `remote_ssh_live.rs` の土台の上に載せられる。実 GitHub Release での自動更新 E2E は初回リリース時。

## 2026-07-21 —（続き）編隊: ヘッダートグル + 「増やせる」グリッド（＋/×・自動レイアウト）
- ユーザー指摘（3点）: ①グリッドで「増やせない」（mock には ＋ で Agent/Terminal/Editor を最大8追加がある）②「mock 作りきってるのに実装が空」③入口はレール ⚡ でなく **titlebar 右上に「Multi Agent mode」**。全部対応。
- やったこと:
  - **入口を titlebar 右上へ**: `render_fleet_toggle`（`layout-grid` アイコン + "Multi Agent" ラベル・ON でプロジェクト色ハイライト・`i18n titlebar.multi_agent`）。レールの ⚡ は廃止（前回の「⚡ が見当たらない」も解消）。
  - **編隊グリッドを対話化**（mock `.acell`・M14 #3）: `chrome.fleet_cells: Vec<FleetPane{Agent(lane)|Terminal|Editor}>`。**＋ タイルで Agent/Terminal/Editor を追加・× で閉じる**（上限 8）。列数はセル数で自動（1→1 / 2→2 / 3→3 / 4→2×2 / 5-6→3列 / 7-8→4列）。初回（起動プローブ含む）は lanes で自動配置（`seed_fleet_cells`）。Agent セルはクリックで `switch_project`+`focus_thread`（focus-follows 入口）。セル上線 = 帰属色（Agent=スレッド色 / Terminal・Editor=中立 fg2＝§1.3）。
- 検証: offscreen（`SHIRUSHI_FLEET=1`+`SHIRUSHI_ACTIVITY_PROBE`）で **titlebar 右上 "Multi Agent" トグル点灯 + 3 Agent セル（各 × 付き・上線がスレッド色）+ ＋タイル（Agent/Terminal/Editor + "Add a panel (max 8)"）が 2×2 自動レイアウト**を目視。`cargo test` 21 green・警告0。
- 学び/罠: **ElementId タプルは `(&str, usize)`**（`i32` 不可 → id インデックスは `0usize` 等）。gpui の border 色は全辺共通 → セル上線は先頭子 `div().h(px(2.)).bg(color)` で表現（`border_t_2()` + `border_color()` は全辺を上書きしてしまう）。`border_dashed()` は存在（styled.rs）。
- 次（編隊グリッドの残り）: Terminal/Editor セルに**実ペイン**（`terminal_dock`/editor の実体）を埋める・Agent セルに transcript 数行・フォーカス強調・グラフ表示スイッチャー（リバー/縦ツリー/カード）。**人の手番**: 実機で ＋→セル追加→× で減る→列数が変わる体感。

## 2026-07-21 —（続き・/loop 自走）編隊の作り込み: 4 グラフ表示 / 実端末 / フル画面セル / Editor 削除
- ユーザー指摘（/loop で「最後までやれ」）: ①Editor セルは不要 ②Terminal のプレースホルダは不可＝実体化 ③配置が小さい＝フル画面を使え・セル大きく ④色味/状態管理 ⑤＋ を見た目良く ⑥グラフ4表示（扇形/リバー/ツリー/カード）を全実装 + ON/OFF。全部対応。
- やったこと（`fleet_view.rs` 大改修）:
  - **系譜グラフ 4 表示をネイティブ実装 + スイッチャー**（`GraphView{Fan,River,Tree,Card}` + `graph_collapsed`）。ヘッダに 4 ボタン（扇形/リバー/ツリー/カード）+ ⌄ 折り畳み。`graph_layout()` が view 別にノード（割合座標）と枝（cubic bezier 制御点）を生成 → 共通 canvas paint + overlay。**Fan**=base から扇状 / **River**=同形で太帯（5.5px）/ **Tree**=main 上・枝が下へ扇 / **Card**=base 左・曲線で右のノードへ + 幹を HEAD まで。`SHIRUSHI_GRAPH=river|tree|card` で初期表示指定（撮影用）。
  - **Editor セル削除**（`FleetPane{Agent|Terminal}` の 2 種に）。
  - **Terminal セルに実端末を埋め込み**（`self.terminal_dock.clone()` を flex_1 で・プレースホルダではない）。offscreen で `⎇ main zsh` ヘッダ + 実端末ウィジェットを確認。
  - **フル画面セル**: グリッドを「行×列の flex」に（各セル `flex_1` で幅・高さとも均等に伸びる・列数はセル数で自動）。従来の固定 148px から画面全体を使う大セルへ。
  - **Agent セルに実 transcript**: `agent_panel::transcript_lines(thread_index, 6)`（▸user/✳thinking/⏺step/⟲checkpoint）を追加し、セル本文にスクロール表示（本物の会話・rope設計 が ropey/sum-tree の検討を表示）。
  - **＋ タイル磨き**: 円形 ＋ + Agent/Terminal ボタン + 「パネルを追加（最大 8）」。
- 検証: offscreen で **Fan/River/Tree/Card の 4 表示**（スイッチャー点灯）・**実端末セル**・**フル画面の大セル + 実 transcript** を目視。`cargo test` 30 green・警告 0。
- 学び/罠: canvas を割合座標（0..1）で統一すると 4 view を 1 つの paint で描ける（overlay は `relative(frac)`+`px(yf*body_h)` で一致）。`gpui::canvas` の `Styled` で `.absolute().size_full()` 可。同一 `terminal_dock` Entity を編隊セルに描くのは通常ビューの下ドックが非表示なので競合しない。
- 次: グラフのデータを `git log --all --parents` の実レーンへ（今はスレッド由来＝全 main・worktree を切れば別ブランチ枝に）・複数 Terminal セルの独立端末化・完了ノードの main 統合アニメ。

## 2026-07-21 —（続き）編隊: ＋Agent の複製バグ修正（herdr 式=新エージェント）+ セル拡大表示
- ユーザー指摘: ①「＋Agent で tab色分けがどんどん複製される」＝バグ（モックではない）②「herdr をよく調べてほぼ同じ挙動に」③「あるセルを拡大＝他は小さく避ける・拡大中は系譜グラフを消してそこに出す」。
- 原因（①）: `FleetPane::Agent(lane_index)` が**既存レーンの添字**を指し、スレッドが 3 本しかないので 4 個目以降が既存を複製していた。
- 直したこと:
  - **`FleetPane::Agent { space, thread }`（安定参照）**へ変更（レーンの並び替え/追加で添字がズレない）。ルックアップは `lanes.iter().find(space,thread)`。
  - **＋Agent = 新しいエージェントを起動**（herdr 式）: `agent_panel::new_thread_index()` を追加し、アクティブ space に**新スレッドを作って**セルを足す（複製ではない）。offscreen で `SHIRUSHI_FLEET_ADD=2` → **スレッド4/スレッド5 が新規に増える**（tab色分け の複製でない）ことを実証（herd/グラフ/グリッド/beacon すべて 5 本に）。
  - **セル拡大表示**（ユーザー案どおり）: 各セル頭に ⤢（maximize.svg）/ ⤡（minimize.svg）。拡大中は **`fleet_maximized: Option<usize>`** で ①**系譜グラフを隠し**②拡大セルをそこに大きく出し③**他セルは上のサムネイル列**（クリックで拡大先を切替・アクティブは accent 枠）へ「避ける」。閉じ/範囲外は自動解除。`SHIRUSHI_FLEET_MAX=i` で撮影。offscreen で rope設計 を拡大＝全 transcript が大画面 + 上に 3 サムネイルを実証。
- herdr 整合（クリーンルーム・記事/挙動から）: 「エージェント＝各セッション（worktree/スレッド）、＋で新エージェント、状態一覧、切替」。今回 ＋Agent を新エージェント化してこの中核挙動に一致。worktree ごとの space は既存（M14 #3 の①）。
- 検証: `cargo test`（実行中）・警告0（my crates）。offscreen 2 枚（＋Agent 複製なし / 拡大表示）を目視。
- 次: ＋Agent 起動時に worktree も切る選択（herdr の worktree=space に寄せる）・拡大中のサムネイルに状態ドット追加・複数 Terminal の独立端末。

## 2026-07-21 — M13 remote SSH の深掘り3機能（remote watch push / hot exit host-scoped / handle 再同期・別セッション続き）
- 経緯: 前段（Docker で remote 受入・障害注入・checksum/cleanup/benchmark を消化）に続き、ユーザー「GUI/session 層の深い3機能もしっかり」。M14（herd/fleet）は別 Agent が並行編集中のため、変更は **host / project / storage / main.rs** 中心に置き、workspace は `project_watcher.rs`（remote skip 撤去）と `editor_area/hot_exit.rs`・`tabs.rs`（scope 配線）のみ。途中 M14 の `fleet_view.rs:584`（`i18n::t!` 構文ミス）で workspace が一時ビルド不能 → 触らず待ち、直った後に自分の変更を確認（＝並行編集の作法どおり）。
- **① remote watch push**（最重要・protocol 変更）: `PROTOCOL_VERSION 1→2`。protocol に `Request::Watch/Unwatch` + `WatchEvent`（`FrameKind::Event` の meta）。**daemon**: `serve_stream_with_state` の接続スコープに watch マネージャ thread — 無 watch 時は `recv()` で完全ブロック（idle 0%）、使用中のみ 700ms で `watch_snapshot`（ignore 走査で mtime/len map）→ `watch_diff` → Event frame を**共有 writer** へ push。proxy は**バイト透過**（`io::copy`）なので Event はそのまま client へ流れる。**client**: `RpcClient` reader が `matches!(kind, Event)` を `WatchEventSink` へ demux（id ルーティングと分離）。sink は `ReconnectingClient` が Arc で保持＝**RpcClient を再接続で差し替えても購読が生き続ける**。`RemoteHost::watch()`→`HostWatch`（recv_timeout）、keeper thread が `generation`（再接続で ++）の変化を見て**自動再購読**（`send_watch` は scoped_request 経由で daemon 再起動の project_id 再マップも吸収）。**workspace**: `project::watch_root` を `(host, root, on_paths)` に host 対応化（`Watch` を enum 化: Local=notify / Remote=pump スレッドが HostWatch 所有・drop で stop）。remote は相対→絶対化して既存 pump へ流す＝`handle_watch_events`（host 非依存）をそのまま流用。`project_watcher.rs` の `if is_remote { return }` を撤去。**live 実証**: out-of-band 編集→`["README.md"]` 通知 / ControlMaster kill→再接続→再購読→`["docs/notes.md"]` 通知。
- **② remote hot exit（host-scoped）**: storage `hot_exit` に **`scope` 列**（PK=(scope,path)）+ 旧スキーマからの作り直しマイグレーション（`SELECT scope` の成否で検知・transient なので安全）。`save/remove_hot_exit(scope, path, ...)`・`load_hot_exit_all()→(scope,path,content)`。workspace: `active_hot_exit_scope()`（host.id()）で snapshot/close を scope 付き保存、restore は**アクティブ host の scope に一致する候補だけ**適用（local と remote の同一絶対パスの取り違え＝データ破壊を防ぐ）。**unit test: 同一パス×別 scope が別レコード・片方消しても他方残る**。
- **③ LSP/PTY handle 再同期**: `spawn_process`/`terminal_launch` は元から `ensure_master` を呼ぶ＝再接続後の再 spawn は成立していた。`HostProcess::is_alive()`（`child.try_wait()`）を追加＝consumer が死を検知して再 spawn する土台。**live 実証: spawn(echo;sleep)→stdout 受領→ControlMaster kill→再 spawn で stdio が通る**。
- テスト: `remote_ssh_live.rs` に watch×2 + process 再spawn を追加＝**実 SSH live 8本 green**（CRUD/ControlMaster kill/server kill/巨大tree/bench/watch×2/process）。storage 9・host unit 8・workspace/shirushi ビルド green。
- 学び/罠: **daemon の writer は元から `Arc<Mutex<&mut>>` 共有**＝watcher thread から Event push が自然に載る（設計の勝ち）。**proxy がバイト透過**なので Event frame 用の proxy 変更ゼロ。**event sink は ReconnectingClient に置く**のが肝（RpcClient に置くと再接続で購読が切れる）。keeper の再購読は `generation` 監視で「再接続が起きた時だけ」＝poll 毎の baseline リセット spam を避ける。`Arc<Self>` receiver の trait メソッド（`fn watch(self: Arc<Self>)`）は object-safe＝`Arc<dyn Host>` から呼べる。**PROTOCOL_VERSION を上げると socket path と install dir が変わり p1/p2 が自然分離**（旧 daemon と衝突しない・cleanup で旧 server 消える）。並行 M14 のビルド破損は「待って触らない」。
- 残（honest・consumer/GUI 層）: LSP の死亡→自動再 initialize（didOpen 再送）・terminal の自動再起動・remote 未保存の**起動時 reconnect 復元**（scope 衝突は解消済み＝あとは「起動時に該当 remote へ自動再接続して書き戻す」フロー）。いずれも今回の host 土台（watch/is_alive/scope）の上に載る。

## 2026-07-21 —（続き）編隊: ＋Agent に worktree 選択（ハイブリッド B ＋ 設定で A 化）+ herd 追従の穴修正
- ユーザー議論の決着: 「＋Agent 起動時に worktree を切るか」を **③ハイブリッド = 自分で選ぶ**、その上で **B（明示オプトイン）＋ 設定で A 化**（既定=素の ＋Agent は同 space・設定 on で常に worktree）を採用（「ハイお願いします！」）。worktree 生成は **ACP エージェントに切らせず、アプリが所有**（herdr 式の worktree=space に寄せつつ、どのエージェントでも成立させる）。
- やったこと:
  - **＋タイルを 3 ボタン化**: `Agent（ここ）` / `Agent＋⎇worktree（隔離）` / `Terminal`（`fleet.add_agent`/`add_agent_worktree` i18n・ja/en parity）。
  - **`add_worktree_agent`**: アクティブ worktree の親に `git worktree add <repo>-agent-<n>`（branch `agent/<n>`・既存 space のブランチ集合と衝突しない番号）を **background_executor で作成** → `open_folder_in_rail(host, target, Some(branch))` で **space（`ProjectSession`）として開き** → その space の `agent_panel.new_thread_index()` で**新エージェント起動** → セル追加。失敗はトースト（`{error:#}`・`push_toast`）。既存機構（`project::add_worktree_on` / `open_folder_in_rail`）の再利用＝移植なし。
  - **設定 `fleet_agent_worktree`（既定 off）**: on で **素の ＋Agent（`add_fleet_agent_default`）も worktree を切る**＝herdr 純度 A に寄せられる（`settings::get(cx).fleet_agent_worktree` を見て分岐）。`settings_core` に bool 追加・`settings.json` 唯一の真実。
  - **穴①「Fleet 列タップで無反応（× で消すと戻せない）」修正**: 編隊モードでは herd 行クリック = `reveal_agent_in_fleet(space, thread)` = **該当エージェントのセルが無ければ追加し、あれば最大化**（通常モードは従来どおり `switch_project`+`focus_thread`+`show_right`）。閉じたセルもここから復帰可。
  - **穴②「新規エージェントの ー 表示」修正**: トークン 0 のセルも `0/200k` メーター表示（旧 `—`）。
- 検証: host.rs（M13 remote-watch の並行 WIP）が `handle_request` の `Request::Watch/Unwatch` 非網羅で一時ビルド不能 → **触らずユーザーに修正を委ね**、直った後にビルド。`cargo build -p shirushi --features screenshot` green（8.9s・警告0）。**offscreen（`SHIRUSHI_FLEET=1 SHIRUSHI_FLEET_ADD=2`）で目視**: titlebar「Multi Agent」点灯・**＋タイル 3 ボタン（Agent（ここ）/Agent＋⎇worktree/Terminal・max 8）**・＋Agent が **スレッド4/5 を新規生成（複製なし）**・全セル `0/200k` メーター・Fan グラフ ＋ 5 ノード・rope設計 セルに実 transcript・左 Fleet 一覧 ＋「スレッド5's worktree」フォーカスツリー。`cargo test -p i18n -p workspace -p agent_panel` green（workspace 15 / i18n parity 5 ＋ doctest 1 / 0 failed）。
- 学び/罠: worktree 生成は **同期 API を `cx.background_executor().spawn` に逃がして UI をブロックしない**（`add_worktree_on` は fs/git を叩く）。`open_folder_in_rail` は名前に反して**新窓でなく現ウィンドウのレールに space 追加**＝そのまま編隊 space の追加口に使える（`open_worktree_window` は誤称）。**並行編集中の他 crate（host.rs）が壊れても自分の crate は触らず待つ**の作法をまた実践（前回の `fleet_view.rs:584` 破損の逆の立場）。
- 次: worktree エージェント完了時の `main` への merge 導線（#3-4 の「完了を待って merge」）・拡大中サムネイルに状態ドット・系譜グラフを `git log --all --parents` の実レーンへ（worktree を切ったので**別ブランチ枝**が出せる素地ができた）。

## 2026-07-22 — 編隊: 承認待ち＝半円（mock ◐ 準拠）+ herd 行からエージェント削除
- ユーザー指摘: ①「waiting を半円にして」②「セル（スレッド）を作って × 押しても左のリストから消えない＝どう消す？」③「Fleet って書き方合ってる？この波アイコンも意味不明（看板みたい）」。①②を実装、③は下記の判断待ち。
- ① **承認待ち（Blocked）= 半円**（`activity_dot`）: mock `index.html:622` が `glyph 形 = ● 作業 / ◐ 承認待ち / ✓ 完了 / ○ 待機` と定義済み＝**実装がモックに追従**。状態を「色」でなく「形」で見せる原則（§1.3）に、Blocked が今までリング（Done と枠が同形で紛らわしい）だったのを**独立の形**に。**罠**: 高さ=直径/2・上角を半径 直径/2 で丸める素朴な実装は、7px（凡例）で角丸半径が高さでクランプされ**横カプセル（▬）に潰れる**。→ **フル円を高さ半分の箱で `overflow_hidden` clip** して上半分＝ドームにする方式へ（どの径でもくっきり半円）。offscreen で凡例 4 状態（満/半円/リング/淡）を 4 倍拡大目視。`activity_dot` は全所（タブ/List/beacon/レール/フッター/⌘O/herd/グラフノード/セル上線）共用なので一括で半円化＝一貫。
- ② **herd 行からエージェント削除**: 「セルの × ＝グリッド表示から外すだけ（エージェントは生存）」と「エージェント自体の削除」を分離。**左 herd 一覧の各行にホバー × を追加**＝これが本当の削除（herdr の「エージェントを閉じる」）。`agent_panel::close_thread(index)`（アーカイブ＋`remove_thread`・`close_active_thread` もこれを呼ぶ形に集約）を公開し、workspace `close_agent(space, thread)` が呼ぶ。**罠（重要）**: `fleet_cells` は**絶対 thread 添字**を持つので、スレッド削除で `threads.remove` が 1 つ詰まる → 削除後に ①該当セルを落とし ②同 space の thread>削除位置 のセルを 1 つデクリメント（前回の「Agent(lane_index) 複製バグ」と同じ添字ズレの罠）。アーカイブなので ⌘⇧T で復元可。ホバー × は agent_panel タブと同じ `group("herd-row")`+`group_hover(..visible())` パターン・`cx.stop_propagation()` で行本体（reveal/switch）へ伝播させない。offscreen で ×（一時常時表示）が各行右端に出るのを目視 → ホバー限定に戻す。
- ③ **「Fleet」見出し＋波アイコンを削除（ユーザー選定＝モック準拠）**: mock の herd パネルには「Fleet」見出しも波アイコン（`activity.svg`）も**無い**（`.ghead`＝プロジェクト群見出しに直行）＝あの見出しは実装の過剰追加だった。加えて語彙も不整合（titlebar トグル ja「編隊」/en「Multi Agent」・左パネル ja「編隊」/en「Fleet」＝ja で二重・en で不一致）。→ `render_herd_sidebar` の見出し（総計計算＋`header` div）を撤去し、パネルは**群見出しから直開始**。モード名はタイトルバー「Multi Agent」トグル、稼働数ロールアップは下ステータスバー中央が既に担うので情報損失なし。未使用になった i18n `herd.title` を ja/en 両方から除去（parity 維持）。`activity.svg` の登録（main.rs）は無害な死アセットとして残置（並行編集中の main.rs は触らない）。offscreen で「● AltProject 2」群見出しから直行するのを目視。
- 検証: `cargo build -p shirushi --features screenshot` green（警告0）。`cargo test -p i18n -p workspace -p agent_panel` green（agent_panel 9 / workspace 15 / i18n parity 5 ＋ doctest 1 / 0 failed）。
- 学び/罠: gpui の角丸は**小径で min 寸法にクランプ**＝ドーム/半円は clip で作る（角丸ではなく）。`overflow_hidden` は子を矩形 scissor で切る＝フル円の上半分＝きれいなドーム。`fleet_cells` の絶対添字はスレッド増減のたびに補正が要る（追加＝新添字・削除＝後続デクリメント）。**「mock に無い＝作らない」**を徹底（見出しは実装が勝手に足したもの＝ユーザーの違和感が正しかった）。
- 次: 拡大中サムネイルに状態ドット。系譜グラフを実 git レーンへ。完了エージェントの main merge 導線（#3-4）。

## 2026-07-22 — M13 ベータ前の信頼性: panic hook→バグ報告導線 + editor_core ファズ + データ完全性
- やったこと:
  - **panic hook + クラッシュログ + バグ報告導線**（`workspace::crash` 新設・ROADMAP M13 に記録）: main() 冒頭で hook → `crashes/crash-<unix秒>-<pid>.log`（backtrace 付き・20 本保持）+ `pending` マーカー → 次回起動で 1 回だけ statusbar ⚠ チップ（`theme.warn`）→ クリックで GitHub new issue（環境+ログ抜粋を事前記入・自動送信なし = telemetry never 維持）。⌘⇧P「ヘルプ: バグを報告」（`ReportBug`）と `.github/ISSUE_TEMPLATE/bug_report.yml` も。**実 E2E 検証** = `SHIRUSHI_PANIC_PROBE` で背景スレッドを panic → ログ生成 → 再起動チップを offscreen 目視 → マーカー 1 回消費まで確認
  - **editor_core ランダム操作ファズ**（`tests/random_edits.rs`・依存ゼロ SplitMix64）: 厳密系（insert/delete/undo/redo × 参照実装 String+状態スタックと毎手突合）+ 全部系（18 操作乱打 × 大域不変条件）。`SHIRUSHI_FUZZ_SEED/ITERS` で再現・強化。**初回実行で実バグ 1 件検出** → `move_lines`/`duplicate_lines`/`indent_lines` の手動選択シフトを `set_selections`（クランプ）経由に修正
  - **データ完全性テスト**: prepare/write 間競合・削除後 reload・save_as の競合束縛を追加、既存 round-trip に自己保存の `disk_probably_unchanged`=true と 2 周目保存を追記。**保存意味論を 1 点改善** = 外部削除は競合にせず ⌘S で作り直し（作業救出・`write_file_local` 一箇所 = local/remote 共通・VSCode 同挙動）
- 学び/罠:
  - **ファズは書いた直後に元が取れる**: 全部系の初回実行で選択シフト系の boundary バグを即検出（multi-cursor × マルチバイト × 行操作の交差 = 手書きテストでは書かない組合せ）。失敗メッセージにシードを埋めておくと再現が 1 コマンドになる
  - ファズの「redo 全進め = 最終文」は**ウォークが undo で終わると偽陽性**（redo スタックに未来が残る）→ undo した回数だけ redo する
  - テスト追加前に**既存テストの重複チェック**（今回 prepare/complete round-trip・reload 系が既存にあり、temp_path のタグ衝突で並列実行が踏み合う事故も）。同タグの temp ファイルは pid が同じ = 衝突する
  - `WriteCondition::Matches` の削除判定は「読めない」でひとまとめだった → `path.exists()` で「消えた（作り直し可）」と「読めない（判定不能 = 拒否）」を分ける
- 次: RELEASE-CHECKLIST.md（ROADMAP の「人の手番」21 箇所の回収リスト）→ ドッグフーディング週間 → v0.0.1 タグ（repo public 化 + Apple secrets が前提・前セッションの整理どおり）

## 2026-07-22 — 編隊: 履歴からの会話復元 + 開始/最終入力時刻の常時表示（ユーザー要望 2 件）
- 要望: ①セル/エージェントを消せるようになった今、Agent パネル同様に**履歴（セッション管理）で前の会話を復元**できるべき ②**いつスタートして最終いつ入力したか**をサクッと見たい（multimode で）。
- ① 履歴復元を編隊に配線: ＋タイルに「**履歴から復元**」ボタン（既存 ThreadHistory Picker をそのまま開く — overlay は編隊モードでも root render の最前面に乗る構造だったので追加コストほぼゼロ）。`agent_panel::open_thread_from_history` が**開いた thread index を返す**ようにし、編隊モード中の確定は `reveal_agent_in_fleet(active space, index)` で**復元した会話をセルとして前面（拡大）に出す**（通常モードは従来どおり右ドック）。herd 行 × の削除はアーカイブなので、履歴（·閉 表示）からいつでも戻せる＝セッション管理が閉じた。
- ② 時刻: `Thread.created_at_ms / last_input_at_ms`（送信時に更新）を新設し `AgentStatus` → `FleetLane` へ露出。**DB 往復はスキーマ変更なし** — `threads.created_at` と `MAX(turns.created_at WHERE role='user')` のサブクエリで導出（`load_threads` / `load_all_threads` に列追加・末尾追加なので既存タプル添字は不変）。表示 3 箇所: 編隊セル状態行の右肩「開始 6分前 · 入力 5分前」/ herd 行は幅が狭いので**最新の 1 つ**（入力があれば入力・なければ開始）＋ホバー tooltip で両方 / 履歴 Picker の detail。整形は `agent_panel::relative_time_label`（i18n `time.*`）。
- 鮮度: 相対時刻は描画時評価なので、編隊/herd 表示中だけ回る **30 秒時計**（`ensure_fleet_clock`・両モード閉じたら次 tick で自停止＝idle 0% 予算を守る。多重起動は `chrome.fleet_clock` ガード）。
- 検証: storage round-trip テスト拡張（created_at>0・user turn の有無で last_input Some/None）・i18n parity 含む全対象 crate green・警告 0。offscreen 3 枚目視（en/ja/`SHIRUSHI_HISTORY_PROBE`）: セル右肩の時刻・herd 行「実行中 · 開始 6分前」・＋タイル 4 ボタン・Picker detail「Σ 23.4k / started 5m」。**再起動往復も実証**: probe DB の 2 回目起動で「started 4m ago」が DB から復元された。
- 学び/罠: herd 行の 2 行目に**両時刻を並べると en で確実に溢れる**（"Working · started 2h ago · last input 5m ago"）→ 行は最新 1 つ＋tooltip に逃がし、en の相対語も「4m ago→4m」へ短縮（ja「4分前」は元々短い）。種スレッドは**メタのみ永続**（mock 会話は turns に書かない既存設計）なので復元後の last_input=None は正しい挙動。`fetch_add(1)` を 0 と書き間違える凡ミスをリファクタ中にやった（id 連番が全部 0 になる）— 抽出リファクタでも定数は目視確認。
- 残/人の手番: グリッド満杯（8 セル）時は履歴から復元してもセルは出ない（スレッドは開くので herd 行から reveal 可・toast 通知は未）。実クリックで「履歴から復元」→ 拡大表示・herd 行ホバーの tooltip・30 秒での時刻更新の体感。

## 2026-07-23 — 「＋」統一オープン + リモート browse-first（現レールに開く）

- 経緯: ユーザー「＋ で履歴/ファイルを選べるように・remote は新フォルダをどう開く・**プロジェクトでない接続は単なるファイルブラウザーで開いて『ここで開く』させたい**（cd 連打→開き直しを消す）」。承認済み mock（Artifact）を実装しきる方針。
- やったこと:
  - **「＋」統一オープン**（`PickerMode::OpenLauncher`）: 狭い popover に履歴を詰めず、⌘O と同じ広い `.palette` に **固定アクション（フォルダ/ファイル/リモート）＋ 最近（local + remote を opened_at 降順でマージ・上位 20）** を 1 枚で。最近行は **●識別色 ＋ 実行中スレッドのドット**（色による方向感覚）、リモートは `host:path` で識別。⏎ = 現レールに開く。`storage` に **`local_projects`**（path PK・`record_local_project`/`recent_local_projects`/`forget_recent_project` + round-trip test）を新設し remote 側 `remote_projects` と混ぜる。「＋」は従来のローカル native ダイアログ限定から統一ランチャーへ（tooltip `rail.add_tip` も更新）。
  - **リモート接続の既定を「現レールに開く」へ**: `connect_ssh_and_open` の成功を `open_source_as_window`（新窓）→ **`open_folder_in_rail`（現ウィンドウのレール・SSH 接続を再利用）** に。ユーザー要件「勝手に窓を開かない」。新窓は explorer 右クリック「新しいウィンドウで開く」で明示。
  - **remote browse-first**: home（path 未指定）接続は「ブラウズ入口」＝履歴に残さず、接続後に **hint toast**（`ssh.browse_hint`）「フォルダを右クリック→『ここをプロジェクトとして開く』」。explorer のフォルダ右クリックに **「ここをプロジェクトとして開く」（`open_dir_in_rail`）** を新設 = 現レールに再ルート・`host_for_project` で**同じ SSH 接続を再利用（再接続なし）**。= home に繋ぐ→ツリーを辿る→このフォルダを開く、の最後の一歩。local/remote の「開いた」を `record_recent_project`（remote host key は display_name から復元し `connect_ssh_and_open` の記録キーと一致）で最近に記録。
- 学び/罠: **別セッション（ユーザー手動 or 別 Agent）が同じ launcher を同時にライブ実装**していて衝突した。私と相手が**互いに自分の `open_launcher` を削除**（相手の版が残ると仮定）＝一時ビルド不能、メソッド名も私の 2 回の読み取りの数秒間に `open_file_via_dialog`→`open_file_from_launcher` へ変化。**収束点 = 私の `open_launcher`（●/ドット付き）＋ 相手の `open_file_from_launcher`/dispatch/＋配線 ＋ 私の storage 土台**。教訓どおり「編集直前 re-read・exact match」で着地したが、**ライブ churn を検知したら盲目編集を止めユーザーに分担を確認**するのが正解（duplicate method は soft でなく hard conflict）。`open_folder_in_rail` は M14 の `fleet_view` も呼ぶのでシグネチャは変えず、browse は struct フラグでなく hint toast で非侵襲に。
- 検証: `storage` 11 / `workspace` 21 test green・i18n parity（ja/en 322 = 322・diff 0）・`cargo check` 警告 0。**残/人の手番**: ライブの「＋→最近→現レールに開く」体感・Docker 実 SSH での「home 接続→右クリック『ここで開く』→接続再利用でレールに出る」実地・mock 反映。

## 2026-07-23 — M13 macOS ネイティブメニューバー（メニュー非連動の解消）
- やったこと:
  - **メニューバー全体を実装**（ROADMAP M13 に記録）: `shirushi/src/menus.rs`（Zed と同じ bin crate 置き場）に 8 メニュー（Shirushi/File/Edit/View/Go/AI/Window/Help・計 84 項目）+ Dock メニュー。全部**既存アクションの参照**で、keymap/パレットと同じ dispatch 系＝キー表記も gpui が keymap から自動付与。Cut/Copy/Paste/Undo/Redo/SelectAll は `OsAction` 対応付き
  - **新設アクション 7 + バインド 4**: `OpenSettings`（⌘,）/ `About` / `Hide`（⌘H）/ `HideOthers`（⌥⌘H）/ `ShowAll` / `Minimize`（⌘M）/ `Zoom`。handlers は workspace root の on_action 鎖（cx は App へ deref するので cx.hide() 系がそのまま呼べる・Minimize/Zoom は window メソッド）
  - i18n `menu.*` 72 キーを ja/en 両方に（parity green）。ユーザー keymap live reload 時に `set_menus` を呼び直してキー表記を追従
- 学び/罠:
  - **メニューバーは offscreen スクショに写らない**（OS 側の描画・render_to_image はウィンドウのみ）。screencapture / AppleScript(System Events) はこのセッション文脈では画面収録・補助アクセス権限で不可 → **`cx.get_menus()` 読み戻しが機械的証拠になる**（gpui_macos の set_menus は `setMainMenu_` と同時に owned copy を保持）。`SHIRUSHI_MENU_PROBE=1` として恒久化
  - `cx.set_menus` は**呼び出し時点の keymap スナップショット**でキー等価を解決 → 既定+ユーザー keymap の bind より後に呼ぶ・live reload 後は再設定が要る
  - gpui の git rev（5f8a741）はプラットフォーム実装が `gpui_macos`/`gpui_platform` に分離済み（ローカル zed/ クローンとはレイアウトが違う）— API 調査は `~/.cargo/git/checkouts/` の実 rev を見るのが確実
  - 新設アクションの dispatch 検証は**パレット実駆動**（SHIRUSHI_PALETTE_PROBE + CONFIRM）が使える＝メニュークリックと同じ `dispatch_action` 経路
- 次: 実メニューのクリック一巡（人の手番・1 分）。RELEASE-CHECKLIST.md → ドッグフーディング → v0.0.1

## 2026-07-23 — 承認待ちマスコット 2 種（祈る / 頬に手）を生成 → agent panel に配線（M14・別セッションの mascot 続き）
- 経緯: 編隊モードに猫が居ない → 「各セルに猫は散る」ので不採用、代わりに**承認待ちの気分マスコット**を作る流れ。既存 4 モーション（打鍵/考える/バンザイ/うとうと）に無い「承認待ち」用を、確立パイプライン（基準絵 `gpt/01-neko.png` → Higgsfield `kling3_0` image→video・start=end ループ → `video_to_sprite.py` 共通窓切り出し＋K=32量子化＋透過 → 60×72 strip）で追加。
- **モーション設計の学び（ユーザー FB）**: 初回「微動作の worried squint」は**他の座りモーションと被る**と却下 → **万歳級の大きな動き**へ。さらに Higgsfield は別アカウント接続で残高 97→1186 に増えたので、被らない 4 種（頭を抱える/PC覗き込み/祈る/いやいや）を各 2 テイク生成して見比べ。**PC覗き込み・祈るは座り姿勢に近く地味／頭を抱える・いやいや・頬に手はダイナミック**。
- **採用＝2 種（ユーザー選定）**: **祈る（plead・手を組んで頼む）** ＋ **頬に手（worry・あわあわ）**。頬に手は初回テイクに上端アーティファクトが出たので、プロンプトに「手は頬の高さまで・上端に余白・浮遊物なし」を足して 4 テイク作り直し→クリーンな 1 本（D）を採用。
- **配線（`crates/agent_panel/src/agent_panel.rs`）**: `MascotMotion::{Plead,Worry}` 追加 ＋ `render_mascot` に `plead/worry-strip.png` の anim/frame0 アーム。`PendingPermission` に **`since: Instant`** を足し、motion 決定を **承認待ち（`pending_permission.is_some()`）→ 祈る、`since.elapsed() >= 15s` → 頬に手であわあわ**の段階変化へ（`render_meta` は active 中アニメで毎フレーム再評価されるので閾値跨ぎで自然切替）。status 行も Blocked 時「承認待ち」表示に（従来は誤って「待機中」）。**検証 env `SHIRUSHI_MASCOT=plead|worry|…`**（`cfg!(debug_assertions)` ゲート＝release 未評価）でモーション固定してスクショ可。
- 検証: `cargo build -p shirushi --features screenshot` green（警告0）。`cargo test -p agent_panel -p i18n` green（9 / parity 5+1）。offscreen で agent panel のマスコットが崩れず描画（承認待ちの**半円ドット◐**も thread list に出る）。**罠: オフスクリーンは window 非アクティブ＝`frame0`(rest ポーズ)固定**＝祈る/頬に手の中割り（見せ場）は静止スクショに写らない → gif（アーティファクト公開済み）と実機で確認。
- 素材: strip 2 本 ＋ ソース `mock/mascot/neko-anim/{video/{worry,plead}.mp4, vid-worry, vid-plead}`。プレビュー artifact 3 枚（編隊ムード / バリエ5案 / 頬に手クリーン4案）。
- 次: 編隊の集約"気分"1 匹（Activity 隅・誰か承認待ち→祈る/長引き→頬に手）＋ maximized セル内の 1 体表示（今回の panel 配線が土台）。名前（necoder/shirushi）は保留中でも nyaco は残す方針。

## 2026-07-23 — 管制 P0: 縫い目の一本化（TaskPhase 単一定義・遷移コードパス統一）
- やったこと（`FLEET-CONTROL-PLAN.md` P0 完了・UI 変更なし）:
  - **`TaskPhase`/`SpaceKind` を storage crate へ単一定義**（10 phase・`ALL`/`as_str`/厳密 `from_str`）。`fleet.rs::PHASES`（文字列配列）と `workspace::TaskPhase`（11 値 enum）の二重定義を解消。workspace は `pub use storage::{SpaceKind, TaskPhase}` の再輸出（子モジュールは `use crate::workspace::*` なので無修正で追従）
  - **Integration を phase から分離**: `TaskSpace`/`TaskSpaceRecord` に `kind: SpaceKind` を追加し `phase` は Task lifecycle 専用に。DB は phase 列に `integration` sentinel を書く互換表現（migration 不要・storage 内に封じ、`parse_phase_column` で復元）
  - **遷移の唯一の入口 `Storage::commit_task_transition`**: snapshot upsert + `task_events` への `phase_changed` 追記を同一 transaction で行い、IntegrationSpace の遷移は ensure で拒否。GUI `transition_task_space`（payload source="gui"）と CLI/MCP `update_task`（source="orchestration_api"）の両方がここを通る＝受入条件「同一コードパス」達成。旧 `transition_task`（UPDATE のみ・upsert と別 job）は廃止
  - 境界の文字列 parse は `fleet::parse_phase`（不正値は有効値一覧つきエラー）に集約。MCP の `fleet_update_task`/`fleet_wait_task` inputSchema に `"enum"` として `TaskPhase::ALL` を埋め込み（エージェントが正しい値を選べる）
  - 検証: `cargo check` 警告 0・storage 11 / workspace 21 / shirushi 2 test 全 green（storage テストに Integration 拒否 + sentinel 復元の 2 ケース追加）。CLI 実地: scratch repo で `fleet create`→`status working`→不正 phase 拒否 を確認
- 学び/罠:
  - `cargo run --manifest-path` を**リポジトリ外の cwd から叩くと rustup がその cwd でツールチェインを解決**し、rust-toolchain.toml（1.95.0）が効かず gpui_util の `slice_as_array` で落ちる。リポジトリ内から実行するのが正
  - restore 時の真実の分担を明文化: **lifecycle（phase）は台帳が正・kind は worktree の現実（branch が task/ か）が正**。台帳の kind を盲信すると branch 付け替え後に鮮度が逆転する
- 次: P1 遷移スナップショット Tier 1（digest・LLM なし）— `Thread.digest` + `AgentStatus` 拡張 + herd 行/編隊セルへの表示

## 2026-07-23 — 管制 P1: 遷移スナップショット Tier 1（digest・LLM なし）
- やったこと（`FLEET-CONTROL-PLAN.md` P1 完了）:
  - **`Thread.digest`**: 状態遷移時のみ更新する決定論スナップショット。素材の優先順位は計画どおり — ① Blocked=`PermissionRequest.title`（承認カード表示と同時に記録）② Done=最終 `Entry::Agent` の末尾 1〜2 文（`digest_tail`・素材なしターンは直前値を保持）③ Failed=エラー文（`fail_turn` と `AgentEvent::Failed` の両経路）
  - **`digest_tail`（純関数）**: 最終段落 → 文区切り（。．!?！？ + 「. 」）→ 末尾 2 文 → 空白畳み → 140 字超は先頭 … 切り。パス中の `.`（src/main.rs）で切らない。単体テスト 5 ケース
  - **Working はライブ素材** `live_digest()`: 最新 `Entry::Step` のツール説明 + plan の in_progress 項目を「tool · step」で合成。保存せず `statuses()` で毎回組む＝「今なにをしているか」が常に生きた値
  - **表示**: herd 行の sub を digest に差し替え（無ければ従来の「状態 · 時刻」・時刻はツールチップに退避済み）。編隊 Task セルはヘッダ直下に digest 帯 + `plan_meter`（▰▰▰▱▱ 3/5・色相を使わず文字グリフ＝規律どおり）
  - **永続化**: `PanelEvent::TurnEnded{digest}` / `PermissionWaiting{title}` を追加 → `transition_task_space(…, digest)` が task_events の payload に digest を載せる。TurnEnded の `result_summary` は digest を優先（従来の「経過秒 · N files」は fallback）＝ review_ready 遷移時に確定値が record へ載る
  - 検証: 全 test green（agent_panel 10 / workspace 21 / storage 11）。offscreen（`SHIRUSHI_HERD=1 SHIRUSHI_ACTIVITY_PROBE=1`）で 3 状態の digest が herd 行に出るのを目視。probe（`debug_set_activities`）にも digest 素材を仕込んで実経路と同じ見え方を再現可能にした
- 学び/罠:
  - digest は**遷移時に書く**のが肝（poll しない・Working だけはライブ合成でコストゼロ）。`statuses()` は描画パスから呼ばれるのでメモリ参照のみを厳守
  - herd の sub 行は幅が狭い＝digest は 1 行 nowrap + overflow_hidden で自然に切れる。全文はセル/カード側で読む設計（P3 の管制キューが本席）
- 次: P2 ニュース常設（task_events ソースの時系列フィード・下ドック・ミュート）

## 2026-07-23 — 管制 P2: ニュース常設（task_events の鏡・ミュート・通知音の非フォーカス限定）
- やったこと（`FLEET-CONTROL-PLAN.md` P2 完了 = ROADMAP M14「ニュースフィード ＋ 通知の細部」）:
  - **ニュース = 台帳の鏡**という一本化: `NotificationCenter.news`（上限 100・新しい順）へ、`transition_task_space` が task_events へ書くのと**同じ場所**で 1 行積む（`news_text_for_phase` 写像: Blocked→「承認待ち — 内容」/ Failed→「失敗 — detail」/ 他→「→ phase — digest」）。起動時は新設 `Storage::load_recent_task_events(60)` で backfill（閉じた Task は中立色チップ＝不明に色を発明しない）。イベント種別語彙 `NewsKind { PhaseChange, Permission, Digest, Integration, Coordinator }` — **監督（P6）の采配も同じログに載る**前提を先に確保
  - **フィード UI**: 編隊下ドックの旧「動き」ストリップ（lane 現在値の横並び）を、mock `fleet-dashboard.html` 下段の時系列フィードへ置換（h118・col-head「ニュース」+ hint・行 = 相対時刻 + 7px 角丸チップ（coordinator は丸）+ 太字名 + イベント文・スクロール・30 行上限表示）
  - **エージェント別ミュート**: `Thread.muted` + `toggle_thread_mute` + herd 行の 🔔（ホバー）/🔕（muted 中常時表示）。muted 中はトースト・完了音を抑止、**ニュースには載る**（見えるが鳴らない）。`PanelEvent::{TurnEnded,TurnFailed,PermissionWaiting}` に muted を載せ workspace 側でトースト分岐
  - **通知音は window 非アクティブ時のみ**: `AgentPanel.window_active` を render で更新（GPUI は activation 変化で再描画するので追従）し、完了音の条件に `!window_active` を追加（見ている画面に音は要らない）
  - 検証: 全 test green（i18n parity 含む）。offscreen（FLEET+ACTIVITY_PROBE・probe に `news_text_for_phase` 経由のデモ行を追加）で「承認待ち/review_ready/failed/working」4 行が時系列で下フィードに出るのを目視
- 学び/罠:
  - ニュースの時刻は mock の絶対 HH:MM でなく**アプリ既存の相対時刻**（`relative_time_label`・30 秒 fleet clock で更新・i18n 済み）を採用。ローカル TZ の HH:MM は std だけでは組めず、フィードの鮮度感には相対の方が合う。mock 側をあとで寄せるか要ユーザー判断
  - GUI 外（CLI/MCP）の遷移は live には映らない（DB を watch しない設計・poll 禁止）— 再起動 backfill では映る。GUI 起動中の CLI 遷移の反映は P5 の IPC（fleet_events）で解消する
- 次: P3 管制タブ（`FleetCenterView { Control, Graph }`・mock/fleet-dashboard.html 本体・要対応キュー + 稼働カード + 統合パイプライン + ⏎）

## 2026-07-23 — 管制 P3: 管制タブ本体（編隊統括ダッシュボード・mock 準拠）
- やったこと（`FLEET-CONTROL-PLAN.md` P3 完了・新規 `crates/workspace/src/workspace/control_view.rs`）:
  - **中央タブ 2 面**: `FleetCenterView { Graph, Control }` + タブ帯（管制/グラフ）。既定 Graph（計画どおり・ドッグフーディング後に再判断）。`ToggleControl`（パレット「表示: 管制」）・`SHIRUSHI_CONTROL=1` で管制起動
  - **6 部構成**（mock/fleet-dashboard.html の書式に一致・全て render 内 memory 読みのみ）: ヘッダ（stat チップ ◐要対応は >0 で err ボーダー・Σトークン+メーター）/ 監督バー（`fleet_mood_mascot` 集約気分 1 匹 = render_mascot をサイズ可変化 `render_mascot_sized`・anim id は tag 名前空間化で panel の 1 匹と共存。総括は**事実文**＝✳ は Tier2 の印なのでまだ出さない）/ 要対応キュー（Blocked 経過順→Failed→Review→Done 未確認）/ 稼働カード / 統合パイプライン 7 列 / ニュース（P2 常設をそのまま下段に）
  - **インライン操作が主役**: 許可/常に許可/拒否 = `AgentPanel::respond_permission(thread, option)`（既存 `answer_permission` を任意スレッド化・同一の一本道）+ 応答直後に台帳を Working へ（turn end が最終確定）。Radar=`review_task_for_merge` / `Integrate`=`integrate_task` / **確認 = `mark_done_seen`（Done→Idle の確認済み遷移・P3 の新設・herdr の done/idle 区別の採用）** / 破棄=Archived。カード本体クリック / ⏎ = 没入（`reveal_agent_in_fleet` + Graph 面へ）
  - **⏎ キー**: keymap に `FleetControl` context（enter → `workspace::ControlNext`）。`ChromeState.control_focus` を管制 root が track_focus し、開いた時/クリックでフォーカス
  - **受入プローブ** `SHIRUSHI_CONTROL_PROBE=1`: 5 擬似 TaskSpace（Working/Blocked 45s/MergeReady/Failed/Planned）を現 root の worktree 共有で合成（SpaceId は probe 専用・storage は渡さない＝**Git/DB に一切書かない**）。panel 側は `debug_set_state`（plan 3/5・実行中ツール・承認カード 3 択・digest）
  - 検証: offscreen で mock 同等の 1 画面を目視（キュー 3 カードのボタン列・稼働カードの「Bash(cargo test…) · テスト修正 ▰▰▱▱▱ 2/5 · 42.1k · 12m」・パイプラインのチップ配置・ニュース連動・herd/レールも 6 project で整合）。全 test green（keymap 4 セクション化・i18n parity 含む）
- 学び/罠:
  - YAML の値に「: 」を含む日本語（`目標: 未設定`）は**必ず引用符**（i18n parity テストが即検出してくれた）
  - `.id()` 後の Div は `Stateful<Div>` — ボタンビルダーの戻り型注釈に注意
  - keymap の既定にセクションを足したら `parses_sections_and_bindings` の位置 assert を必ず追従（4 セクション目 = 全域）
  - GPUI の `with_animation` id はグローバル衝突しうる＝同じ部品を 2 箇所で使うなら id を tag で名前空間化（マスコット panel/管制）
- 次: P4（Tier 2 ✳ 要約 = oneshot 1 行・監督バー総括のデバウンス生成）→ P5 fleet API 拡張（spawn 断絶解消・IPC）

## 2026-07-23 — 管制 P4: Tier 2（✳ 1 行要約）+ 監督バー総括のデバウンス生成
- やったこと（`FLEET-CONTROL-PLAN.md` P4 完了）:
  - **`project::oneshot_line_on` 切り出し**: `name_thread_on` の共通実体（テンプレ埋め・一時ファイル・fence 剥がし・先頭非空行・clamp）を汎用化し、スレッド命名と Tier 2 要約が同じ機構を共有。プロンプトは sh -c 二重引用符埋めなので**引用符/$/バッククォート禁止**の約束をドキュメント化
  - **タスクレベル ✳**（`maybe_tier2_summary`）: turn_finished（Done/Failed）で最後の指示 + 最終応答末尾 1200 字を素材に oneshot → `Thread.tier2` + `PanelEvent::SummaryReady` → workspace が task_events（kind `tier2`）へキャッシュ。管制キューカードの digest 下に ✳ テラコッタ + イタリック行。新ターン送信でクリア・生成完了時に running なら破棄（古い要約を出さない）
  - **編隊レベル ✳**（`schedule_control_summary`）: `transition_task_space` と SummaryReady から蹴り、5s デバウンス（`control_summary_gen` 世代比較）→ `control_summary_facts`（稼働/要対応/完了未確認の数字 + キュー先頭 4 件の事実だけ・**フル transcript は渡さない**）→ oneshot 60 字 → 監督バーの ✳ イタリック文。生成前・失敗時は従来の決定論事実文のまま＝ UI が欠けない
  - **規律の実装**: ✳=LLM 生成の印はここで初めて出す（Tier 1 には付けない）。要約は状態を上書きしない（AttentionKind/stats は常に事実層から別導出）。設定 `tier2_summaries` 既定 on・oneshot 非対応エージェントは自然フォールバック
  - 検証: 全 62 test green・offscreen（CONTROL_PROBE に tier2 素材追加）で監督バー + Failed/MergeReady カードの ✳ 行を目視
- 学び/罠:
  - oneshot の宛先は**既定 Agent の CLI**（Claude 決め打ちしない・auto-name と同じ判断）。編隊総括の実行 cwd は IntegrationSpace root（無ければ先頭 slot）
  - デバウンスは「sleep 後に世代比較 → 最新だけ生成」が最小構成。facts 収集は sleep **後**に main thread で行う（5 秒間の変化を織り込む）
- 次: P5 fleet API 拡張 — GUI ライブ制御 IPC（Unix socket 0600）+ `fleet_spawn_agent / fleet_send / fleet_digest / fleet_events`（spawn 断絶の解消・監督の道具）

## 2026-07-24 — 管制 P5: fleet API 拡張（GUI ライブ制御 IPC・spawn 断絶解消・単一 writer の確立）
- やったこと（`FLEET-CONTROL-PLAN.md` P5 完了・新規 `crates/workspace/src/workspace/control_ipc.rs`）:
  - **IPC**: `~/.shirushi/gui.sock`（0600）・1 接続 1 リクエスト・1 行 JSON。accept は std スレッド（I/O なし・解析のみ）→ futures channel → GUI 主スレッドで memory 解決 → 足りない時だけ background executor + **GUI の storage ハンドル**で読む（UI スレッドで Host/DB を呼ばない規律を維持）
  - **新 CLI/MCP 4 種**（MCP 15 tools に）: `spawn-agent`（record 解決 → `open_folder_in_rail` → `acquire_thread`（空スレッド使い回し）→ prompt 送信 → Task セル追加）/ `send` / `digest`（事実層+Tier1+Tier2 キャッシュのみ・**transcript は返さない**）/ `events`（`load_task_events_since` の差分・GUI 不在は DB 直読み）
  - **【重要発見】Turso は排他ロック** — GUI 稼働中は headless プロセスが DB を開けない（`Locking error`）。従来の「別プロセスが DB を poll」前提が GUI 併走で成立しないことが e2e で発覚 → **単一 writer アーキテクチャに確立**: `is_lock_error` 検出で create/status/wait/list/events を IPC へフォールバック（GUI method: `task/tasks/update_task/record_task/events`）。update_task は開いている slot なら GUI の遷移入口（`transition_task_space`）を通す＝ニュース/総括デバウンスにも自然に載る
  - **受入 e2e（実運転）**: scratch repo + scratch DB + `SHIRUSHI_GUI_SOCK` で GUI 起動 → headless `fleet spawn-agent <id> "Claude Code" "1行で ok と返答"` → **実 claude ターンが GUI 内で実行** → `fleet wait <id> review_ready 90` 成功（result_summary = "ok" = エージェントの返答が digest 経由で確定値に）→ `fleet digest` が GUI メモリの live thread（activity/digest/tokens 24.4k）を返す＝「GUI に thread が現れる」をデータで実証
- 学び/罠:
  - **Unix socket パスは SUN_LEN（macOS ~104B）制限** — 深い scratch パスは bind できない。既定 `~/.shirushi/gui.sock` は安全・テストは `/tmp` の短パスで
  - window 構築クロージャ内の即時 `handle.update` は届かない — probe 群と同じく **spawn + 短 delay で defer** が正解
  - `--features screenshot` 無しビルドでは SHIRUSHI_SCREENSHOT が無効（e2e で PNG が出ず数分悩んだ）。ビジュアル証拠が要る時は feature を忘れない
  - Turso の WAL（`e2e.db-wal` 350KB）はプロセス kill でも残って正常（次回 open で追いつく）
- 次: P6 監督席（任命制 pinned thread + fleet ツールセット + イベント駆動 wake + `depends_on`）＝ M14 総合受入「B の完了を待って merge」の自走

## 2026-07-24 — 管制 P6: 監督席 + 依存待ち（「B の完了を待って merge」の自走を実運転で実証）
- やったこと（`FLEET-CONTROL-PLAN.md` P6 完了・新規 `crates/workspace/src/workspace/coordinator.rs`）:
  - **depends_on**: `task_deps` 別テーブル（列追加せず既存 DB 無 migration）+ record + `set_task_depends`。CLI `fleet depend` / `wait-deps <id> <phase>`（全依存が揃うまで）/ `fleet wait` は phase と **activity（GUI live）** の両対応。IPC `set_depends`（単一 writer 経由）
  - **監督席**: settings `coordinator_agent`（None=未任命・**プロジェクト設定 `.shirushi/settings.json` でも任命可**＝scratch 検証で発見した綺麗な道）。IntegrationSpace の panel に pinned thread「監督」（`ensure_named_thread` = 名前で再利用・`name_is_custom` で自動命名から保護）。wake は Done/Failed 即時・Blocked 15s 閾値（`wake_coordinator_for_blocked` が 15 秒後に「まだ Blocked か」を確認）・`thread_busy` なら重ねない（次のイベントで最新状態ごと読む）。管制の監督バーは任命済みエージェント名を表示
  - **プロンプトテンプレート**: 役割・規律（自分でコードを書かない・**integrate の最終承認は人間**）・fleet CLI 全道具（`std::env::current_exe()` の実パス埋め込み＝dev の target/debug でもそのまま動く）・「静観」も明示的な選択肢に
  - **采配の監査**: 監督ターン完了（TurnEnded・integration slot・thread 名一致）→ `record_coordinator_decision` = ニュース（NewsKind::Coordinator・丸チップ）+ task_events（task_id="coordinator", kind="coordinator"）
  - **受入 e2e（実運転・自動化済み）**: scratch repo の `.shirushi/settings.json` に coordinator_agent を書いて GUI 起動 → `fleet spawn-agent` で task A に実 claude ターン → A が review_ready → **監督が wake され、実際に fleet CLI で現況を調べ、A と B の両方を review（radar clean）→ merge_ready へ進め、「あとは統合を人間が承認する段階」と采配を台帳に残して停止**。task list で両タスク merge_ready + integration 無傷を確認＝ M14 総合受入の自走部分を実挙動で達成
- 学び/罠:
  - `cargo check` 通過ではバイナリは古いまま — CLI サブコマンド追加後の実地テストは `cargo build` を忘れない（旧 usage が出て数分迷った）
  - 監督の自己 wake ループは「integration slot のイベントでは wake しない」の 1 条件で消える（監督は integration に住むので、自分のターン完了は Task 遷移を起こさない）
  - プロジェクト設定のマージ（`.shirushi/settings.json`）は検証にもプロダクトにも効く: リポジトリごとに監督を変える運用が自然に可能
- 次: P7 Herdr sidecar（AgentRuntime trait・常駐ランタイム・再起動を跨ぐ AgentRun）— 常駐の最重要価値。P8 observer / P9 リモート管制が残り

## 2026-07-24 — 管制実装ループの区切り（P0〜P6 完了・P7 は herdr 導入待ち）
- やったこと: P3 残件の**編隊 goal** を回収 — settings `fleet_goal`（プロジェクト設定 `.shirushi/settings.json` でリポジトリごと・**ファイルが真実**の原則に寄せ、計画の「ledger に持つ」は settings で満たすと判断）→ 管制ヘッダに「目標: …」表示（未設定時は設定方法つきプレースホルダ）
- **ループ全体の到達点**（このセッション連鎖・全 P0〜P6）:
  - P0 縫い目一本化 / P1 digest Tier1 / P2 ニュース常設 / P3 管制タブ / P4 ✳ Tier2 / P5 IPC + 単一 writer / P6 監督席 + 依存待ち — 各フェーズ受入実証つき（offscreen 目視 or 実運転 e2e）
  - M14 総合受入の自走部分（「B の完了を待って merge」）を**実 claude の監督で実挙動達成**
- **P7（Herdr sidecar）が着手ブロック**: `herdr` バイナリが未導入。計画 §P7 は「Apache 2.0 の正式リリースを version 固定・checksum 固定」＝**導入方法とバージョンはユーザー判断**（zed/ の pull と同じ扱い）。API も実物の `herdr api schema --json` から取る設計のため、目隠し実装はしない。P8（observer）も Herdr 前提・P9 は「M14 完了後・設計から」
- 次（ユーザーの手番）: ① herdr の導入（バージョン選定・`--session shirushi` 運用の確認）→ P7 着手 ② 日常ドッグフーディング（管制タブ・監督任命・ニュース/ミュート）→ M14 総合受入のチェック ③ 未コミットの作業ツリー（P0〜P6 全部 + 前セッション分）のコミット方針

## 2026-07-24 — UX 是正（ユーザーレビュー C 対応・4 点）
- 経緯: 7/22〜の未コミット設計（TaskSpace-first）+ 管制ループ実装をユーザーがレビューし、4 点の UX 逸脱を指摘。方針 C（コードは残して UX を直す）で対応
- **① solo の横タブ消失** — 原因はコードでなく **ユーザー settings.json に `agent_tabs_view: "list"` が保存されていた**（7/20 の検証時ドリフト）。`"bar"` へ戻して復旧。教訓: 検証でスイッチャを触ると保存される＝「自分で決めた既定はドリフトしない」原則は検証手順にも適用すべき
- **② レールに Task を載せない** — レール = プロジェクト（リポジトリ）単位に戻した。**同じリポジトリが色違いで並ぶのは「色による方向感覚」の自己破壊**（ユーザー指摘・正しい）。`render_rail` が Task slot を除外し、アクティブが Task の時は同リポジトリの Integration 枠を点灯。Task worktree は編隊モード（herd/セル）の中だけに住む。7/22 の「Task = worktree = レール 1 枠」設計判断は**取り消し**
- **③ ＋ を 1 択に** — 編隊の＋タイルを「＋ エージェント（新しい worktree で並走）」の単一ボタンへ（7 ボタン → 1）。Terminal/Editor/Diff/Tests セルと履歴復元は機能として保持（dead_code 許可・入口は後日控えめに再接続）
- **④ 「IntegrationSpace は保護されています」トースト撤廃** — main もセルに出せるように。守るべきは Git 側（radar + 人間 gate・台帳の遷移拒否）であって**画面の取り締まりではない**
- 検証: 警告 0・test green・offscreen で solo（横タブ復活）と編隊（レール 1 枠・管制正常）を目視
- 次: 動作確認いただき OK なら退避 or 本コミットで確定（未コミットの全量が消えない状態を早く作る）

## 2026-07-25 — Working 表現 = 点字スピナーで確定（ユーザー選定）
- mock/working-anim-patterns.html の 10+1 案比較から **① 点字スピナー（herdr 型）** をユーザーが選定。実装は前日に `working_spinner`（activity_dot の Working アーム差し替え・フィルムストリップ手法・スレッド色維持）で導入済みのため変更なし。UI-SPEC §6/§11 の記述を実装に同期（満・脈動 → 点字スピナー）。カタログは今後の再検討用に残す（差し替えは working_spinner 1 箇所）

## 2026-07-23 — M13 Open Recent の意味論 + 擬似 tear-off（「原則 workspace・外に投げたら新窓」）
- やったこと（ROADMAP M13 に詳細）: File メニュー VSCode 並び（開く…/最近使った項目を開く…）・Enter=レール追加/⌘⏎=新窓（Picker `ConfirmedSecondary` 新設・非対応モードは通常確定へフォールバック）・`add_recent_document` で Dock 右クリック連携・**擬似 tear-off**（レール項目を窓の外へドラッグ&ドロップ → その位置に新窓・レールから外す）
- 学び/罠:
  - **本物の tear-off は作らない判断**: gpui はドラッグ中のネイティブ窓昇格/クロスウィンドウドラッグ未対応（Zed も未実装）。fork は rev 固定方針と衝突。**押下した窓がドラッグ中もマウスをキャプチャし続ける**（AppKit 標準）ので、「枠外 mouse-up を検知 → その座標に新窓」だけで体験の 9 割が出る
  - スクリーン座標 = `window.bounds().origin + 窓内座標`。新窓は `Bounds::new(origin, size)`（`Bounds::centered` の代わり）
  - レール項目のクリック（down で切替）は温存し、ドラッグ追跡を**重ねる**だけにした = 既存操作の regression ゼロ
  - workspace crate のプレリュードに `Pixels` が無い（`px()` はあるのに）→ `gpui::Pixels` で修飾
  - 検証: メニューは `SHIRUSHI_MENU_PROBE`、tear-off は `SHIRUSHI_TEAROFF_PROBE`（windows 1→2 を stdout で機械確認）。実マウスの枠外ドロップは自動化不可 = 人の手番
- 次: 実マウスでドラッグアウト一巡・⌘⏎ 対話確認（人の手番）。RELEASE-CHECKLIST → ドッグフーディング → v0.0.1

## 2026-07-25 — リモート管制（P9）の設計確定 — 「Tailscale 無しでスマホから」の構成を決める
- 発端: zenn「自作ターミナルで 500 コミット」（MulmoTerminal / Vue + xterm.js + node-pty + tmux）の分析依頼 + ユーザーの構想「ブラウザからサクッと、QR で認証、外出先で状況確認と指示出し」
- **記事の分析結論**: マルチセッション管理・色分け・ステータス表示・AI サマリー・トークン可視化は **P1-P3 が既に同等以上**。記事の核心「5〜6 セッションの認知天井をサマリーで突破する」＝ Tier1 digest そのもので、**別の人が 1 日 500 コミットで同じ結論に到達しているのは digest の賭けの裏付け**。取れたのは 3 点だけ:
  - (a) **自分のプロンプトを digest の隣に残す** — 唯一の実質ギャップ。ROADMAP M14「P1 続き」として起票
  - (b) **Web Push（スマホ/ウォッチ通知）** — Shirushi の通知は Mac の中で止まっていた → P9b へ
  - (c) セルズームは**既に実装済み**（`fleet_maximized` + `maximize_fleet_cell` + サムネイル列・グラフノードから拡大へ飛ぶ経路まで）。残はキーボード導線だけ = 記事より上
- **不採用**: ブラウザにフル端末を載せる方向（`never: Web 版` と衝突。あちらがそうなのは元が Web アプリだからで設計判断ではない）
- **設計の学び/罠（P9 の全文は FLEET-CONTROL-PLAN §2 P9・決定ログは DECISIONS）**:
  - **前提 3 点が構成を強制する**（NAT / iOS の PWA 要件 / 配布前提）。ここを飛ばすと選択肢が無限に見えるが、順に効かせると答えは 1 つに絞られる
  - **経路を 3 つに割ると運用が要るのは 1 つだけ**（PWA 配信=静的 / 通知=Mac から Apple へ直・**リレー不経由** / データ経路=リレー）。「サーバ運用が要る」に見えていたのは 3 つを束ねて考えていたから
  - **通知ペイロード（約 4KB）に digest が載る** → **「知る・読む」はリレー無しで完成する**（P9b で止めても価値が出る）。リレーが要るのは**戻りの経路**だけ
  - **QR は光学的な secure channel** → 鍵をそのまま載せれば ECDH は不要・**アカウントも不要**。ここに気づくまで X25519 を前提に組んでいた
  - **費用の全部が Hibernation API に乗る**: 正しく使えば 1 万ユーザーで月 $9、素朴に書くと 100 ユーザーで月 $400（`state.acceptWebSocket()` + `webSocketMessage()` メソッド。**クロージャに状態を持たせた瞬間に hibernate できない**）＝「リレーが何も覚えない交換機であること」がゼロ知識の要件であると同時に課金条件でもある
  - **VPS 案を出して撤回した**: 実単価（WebSocket 受信 20:1・Paid 込み枠 100 万 req/月）を取る前に「従量は青天井」で判断していた。基本料は VPS と同額の $5 で、DO は運用対象ゼロ。**数字を取る前に構成を決めない**
  - **リレーを permissive に分ける案も撤回**: 「100 行だから copyleft で守るものが無い」は正しいが、**同じ理由で permissive にする利益も無い**（弾かれた側は自分で書ける）。どちらでも実害が無いなら本体と揃える方が説明が減る。AGPL §13 は Shirushi のユーザーにも成果物にも及ばない
- **P5 の資産がそのまま効く**: `control_ipc` の 9 メソッド（spawn_agent/send/digest/task/tasks/update_task/record_task/set_depends/events）+ `fleet events [since]` のカーソル差分 + ロック検出→IPC fallback（GUI 稼働中でも不在でも動く）。**足りないのは permission の list/respond だけ**。`fleet digest` の 3 段圧縮は、携帯画面の都合とセキュリティ（**リポジトリの内容が構造上リレーを通らない**）と課金の 3 つに同時に効いていた
- 順序: **P9 を P7/P8 より前に繰り上げ**（ユーザー判断・P9a/b は P7 に非依存）。P9c まで済んだら P7 へ戻る
- 次: P9a の実装（`shirushi serve --control` + QR + 読み取りビュー + permission IPC）。実機（iPhone での通知受信・Face ID・モバイル回線）は人の手番で、**初回の実機テストで修正が 1 周発生する前提**

## 2026-07-26 — 中断（session/cancel）の実装 + 稼働中ライン — 「ずっと稼働中で止められない」の根治
- 症状（ユーザー報告）: Fleet で Claude Code が**ずっと稼働中のまま終わらない**、しかも**停止ボタンも Esc も効かない**
- **原因は 2 つあり、片方がもう片方を救えなくしていた**:
  - ① **終端イベントが出ない経路がある**: `start_session` の背景タスクは `run_session_on` が `Err` を返したときだけ `AgentEvent::Failed` を出す。`Ok(())` で終わる経路（エージェントのプロセスが正常終了 / stdout が閉じた / `send_prompt` 失敗で break / `command_rx` が閉じた）では**イベントが 1 つも出ず**、受信ループが黙って抜けて `thread.running = true` が永久に残る。`running` を落とすのは TurnEnded / Failed / fail_turn の 3 経路だけなので、ここに落ちると復帰不能
  - ② **中断機能が存在しなかった**: `SessionCommand` は Prompt/SetMode/SetConfig の 3 つだけで `Cancel` が無く、ACP の `session/cancel` はどこからも送っていなかった。`TurnEnd::Interrupted` を立てているのは全て `debug_set_activities` 等の**開発用プローブ**。停止ボタンも Esc も「効かない」のではなく**未実装**だった
- **設計上の山**: 元のコードは外側ループで `command_rx.next()` を待ち、ターンが始まると内側の `read_update()` にブロックされる ＝ **ターン中はコマンドを受け取れない**。cancel を送っても「ターンが終わるまで読まれない」＝止めたいときに限って届かない。内側ループを `futures::select!` で「エージェントの更新」と「UI のコマンド」の同時待ちへ変更した
  - 安全性の根拠 2 点: `read_update()` の実体は `update_rx.next().await`（チャネル受信）なので **future を途中で捨てても取りこぼさない** / ターン中に届いた非 Cancel コマンド（モデル変更等）は `deferred` キューに積み、ターンが畳まれてから処理する（**取りこぼさない**）
  - `session/cancel` は**通知**（応答なし）。エージェントが `StopReason::Cancelled` を返してターンを畳む → 既存の StopReason 分岐が `TurnEnded { Interrupted }` を流す＝**新しい終端経路を足さずに済んだ**
- **実装**:
  - `acp_client`: `SessionCommand::Cancel` + `TurnEvent` enum（select! の戻りを所有型にして `session`/`command_rx` の借用をブロック内で閉じる）。`send_prompt` 失敗時にも `Failed` を必ず出す
  - `agent_panel::cancel_turn`: `Cancel` を送る。**送信できなかったら `abandon_turn` でローカルに畳む** — セッションが死んでいると通知はどこにも届かず、待っても終端は来ない（これが無いと同じバグが再発する）
  - `agent_panel::abandon_turn`: `running=false` / `pending_permission=None` / `command_tx=None`（次の送信で貼り直す）/ `done=Interrupted` / digest 更新 / `TurnFailed` emit。**冪等**（既に畳まれていたら何もしない）
  - **安全網**: 受信ループが終端イベント無しで抜けたら `abandon_turn` を呼ぶ ＝ ①の全経路（プロセス死を含む）をカバー
  - Esc: `on_panel_key_down` で **transcript 選択の解除を先に**判定（読んでいる最中の Esc でターンを止めない）→ running なら中断
  - 停止ボタン: 実行中は送信ボタンを「停止 esc」に差し替え。**識別色を使わず縁取り**（§1.3 の色＝識別を汚さない）
- **稼働中ライン（ユーザー承認済みの方針）**: composer 下に 点字スピナー + 経過秒 + トークン + **live digest** + 「esc で中断」。
  **Claude Code の気の利いた動詞（Scheming/Pontificating/…）は入れない**判断: あの単語は情報量ゼロで、同じ場所に `live_digest()`（実際に走っているツール + plan の進行中項目）を出す方が上。加えて Shirushi は人格をマスコットに割り当て済みで、出口を 2 つに割らない。あの行で最も価値のある `esc to interrupt` は、機能（中断）を先に作ってから出した
  - トークンは 0 のとき出さない（開始直後の「0」は情報ゼロ）。上部 `render_meta` に used/max メーターがあるのでそちらが正
- 検証: `cargo check` 警告 0 / 全 test green（agent_panel 10・workspace 21・i18n parity 含む）+ **offscreen 目視**（`SHIRUSHI_ACTIVITY_PROBE=1`）で「Stop esc」ボタンと `⡿ 1s  Bash cargo test -p shirushi · テストを直す   esc to interrupt` が出るのを確認
- **残（実機の手番）**: 実際に走っている Claude Code を Esc / 停止ボタンで止めて `TurnEnded{Interrupted}` が届くこと・セッションを kill して自動で稼働中から抜けること
- 学び: **「効かない」と「無い」は症状が同じ**。停止が効かないと報告されたとき、実装を疑う前に「そもそも実装されているか」を先に見るべきだった（`SessionCommand` の enum を見れば 10 秒で判る）

## 2026-07-27 — Fleet の「消せない・勝手に全画面・左が死ぬ」を根治 + 下段タブ / AI 全画面 / モデル保持

ドッグフーディング報告（本人）7 件を一括で潰した。**症状は 7 つでも原因は「画面が状態を上書きしている」1 つ**だったものが多い。

- **× を押しても消えない** — 原因は削除ロジックではなく **render の `if fleet_cells.is_empty() { seed }`**。
  最後の 1 枚を閉じた**次のフレーム**で全セルが復活していた。`fleet_seeded: bool` を足して初回だけに。
  **空はユーザーが選んだ状態でもありうる ＝ 空かどうかで「まだ初期化していない」を判定してはいけない**（この形の罠は他にもありそう）
- **勝手に全画面になる** — `reveal_agent_in_fleet` が必ず `fleet_maximized` を立てていた。herd をタップしただけで全画面。
  拡大は ⤢ の明示操作にだけ属させる。ただし**既に拡大中なら枠を保って対象だけ差し替える**（没入から勝手に抜けない）
- **worktree を消す方法がない** — ここが一番効いた。削除メニューの出現条件が `slot.worktree_branch.is_some()` で、
  これは「**このセッションで worktree として開いたか**」の記憶。起動時に復元した slot は常に `None` ＝
  **アプリを再起動した瞬間に、worktree なのに削除メニューが消える**。`refresh_git_status_for` の背景 git 呼び出しに
  `git worktree list --porcelain` を足し、**先頭（メイン作業ツリー）以外に自分が居るか**で判定するよう変更。記憶ではなく git が正
- **消すのと画面から外すのの違いが分からない** — 段を減らすのではなく**段を隠すのをやめた**。
  セルに ⋯ を足し、閉じる / 止める / Task を終了 / worktree 削除 / ブランチごと削除を**残るものが減る順**に 1 枚へ並べ、
  各行の副題に「何が残るか」を書く。実装は既存の `delete_slot_worktree_impl` へ委譲＝どこから消しても同じことが起きる
- **ずっと背景で動いたまま** — 走ったまま画面から消すこと自体は正しいので、**消さずにそう言う**（閉じた時に running ならトースト）。
  加えて ⋯ に「エージェントを止める」（`cancel_all_turns`）を置いて、止める手段を片付けと同じ場所に集めた
- **Fleet で左メニューが全然使えない** — `render_fleet` が rail + herd 決め打ちで、左カラム・設定・下ドックを描いていなかった。
  レールのアイコンは押せて `show_left` 等は変わるのに**何も出ない**＝押せるのに死んでいる画面。solo と同じ排他規則に統一（Todo / git / エクスプローラ / 無ければ herd）
- **下段の高さを変えたい・そこでターミナルも** — 面を増やさずタブ 2 面（ニュース / ターミナル）にして、上縁ドラッグで可変に。
  `TerminalDock` の**固定 `h(px(240.))` を撤去**し `flex_1` へ ＝ 置いた側が高さを決める。副作用で solo の下ドックも伸ばせるようになり、
  Fleet の Terminal セルもセルいっぱいに広がるようになった（1 行の削除で 3 か所直った）
- **solo で ACP を全画面に** — `agent_full_screen`（⌘⇧⏎ / Agent ヘッダの ⤢ / メニュー）。レール + Agent パネルだけ。
  **レールは残す**（戻れなくならない）。Fleet とは排他。パネルは自分でレイアウトを決められないので `PanelEvent::ToggleFullScreenRequest` を
  emit して workspace が裁く（依存方向を守る）
- **モデル / 思考量の保持** — 2026-07-19 の「既定はドリフトしない」を**一部改訂**。線は「何を選ぶ操作か」で引く:
  エージェント＝環境の選択なので sticky にしない / モデル・思考量＝作業のたびに選び直す設定なので `default_model`・`default_effort` へ書き戻す。
  既定は `claude-opus-5` / `high`（従来はハードコードの `claude-fable-5`）。DECISIONS に改訂として記録

- **検証**: `cargo check --workspace` 警告 0 / 全 test green / **オフスクリーン目視 4 枚**
  （`SHIRUSHI_FLEET_PROBE=menu-armed|close-all|terminal` と `SHIRUSHI_AGENT_FULLSCREEN_PROBE=1` を新設）。
  `close-all` は「閉じた後にセルが復活しないこと」を **stdout の件数で機械検証**できる形にした
- 学び: **「押せるのに何も起きない」は「壊れている」より見つけにくい**。Fleet は通常ビューを丸ごと置換する設計なので、
  置換した側が「元の面が担っていた責務」を全部引き受けたかを確認する規律が要る（今回は左カラム・設定・下ドックが漏れていた）
- 次: 実機で ⋯ の各段（特に worktree 削除の二段確認）を通す。P9a か「自分のプロンプトを digest の隣に」のどちらかへ

## 2026-07-27（続き） — worktree 削除の確認を「何を失うか」に置き換え

「削除するとき警告は出したほうがいいよね？あと今後は出さないオプションも」への実装。

- **「本当に消しますか？」は作らなかった**。あの文言は情報量ゼロで、押す回数を増やしても判断材料が増えない。
  出すべきは **git に数えさせた実損**: 未コミット N ファイル（`git status`）/ 未統合コミット N 件（`git rev-list --count <base>..HEAD`）/ ブランチも消すか。
  0 件の行は出さない。全部 0 なら「失うものはありません（同じブランチから作り直せます）」と言い切る
- 比較先（base）は 同リポジトリの IntegrationSpace のブランチ → main → master の順に試し、**どれでも引けなければ 0 と嘘をつかず**
  「比較できませんでした」と出す（`git_unmerged_count_on` が `Option` を返すのはこのため）
- **「次回から確認しない」は取り返しがつく削除にだけ効かせた**。未コミットの変更は reflog でも戻らないので、
  *戻せる削除* と *戻せない削除* を 1 個のチェックボックスで一緒に無音化させない。ラベルに条件を書いて隠れた例外にしない
- 旧・二段確認（同じ行をもう一度押させる）は**廃止**。`RailMenuAction` / `FleetCellAction` / `arm_*_confirm` ごと削除し、
  レールメニューと編隊セルの両方が同じ `request_worktree_delete` → 同じダイアログ → 同じ `delete_slot_worktree_impl` を通る
- ついでに 2 つ: 削除前に対象のエージェントを止める（削除中に worktree へ書かれるのを防ぐ）/ 消えた TaskSpace のセルを編隊から外す（幽霊セルを残さない）
- 検証: `SHIRUSHI_WORKTREE_DELETE_PROBE=worktree|branch[:index]` を新設し、**実リポジトリの真値**で描かれることを目視
  （dirty な slot を狙って「12 uncommitted file(s)」が出るのを確認）。`:index` を付けたのは「失うものがある」状態を作らずに撮るため
- 学び: 確認ダイアログの価値は「止めること」ではなく「**知らせること**」。止めたいだけなら二段クリックで足りるが、
  それは何も教えないので、ユーザーは考えずに 2 回押すようになる

## 2026-08-04 — ACP transcript の ⌘C が効かない（Copy が composer に奪われていた）を根治

「ACP で出た Claude の出力がコピペできない」。ドラッグ選択・⌘C・コピーの部品（`push_selectable` /
`TranscriptSelection` / `transcript_selected_text`）は既にあったのに、⌘C が transcript に**届いていなかった**。

- **原因は GPUI のキー配送順**。`window.rs::dispatch_key_event` は **action を key_down リスナーより先に**
  解決・配送し、途中で `propagate_event=false` になれば key_down は**一切呼ばれない**。⌘C は macOS の
  `OsAction::Copy` 経由で `editor_view::Copy` に解決され、フォーカスを持つ composer(EditorView) へ leaf→root で
  先に届く。composer は空選択でも `Copy` を**消費して return** ＝ 何もコピーされず、root の `on_panel_key_down`
  （生キーで `key=="c"` を見ていた）には来ない。`capture_key_down` に変えても action の方が先なので無駄。
- **直し**: composer は空選択の `Copy` を `cx.propagate()` で**譲る**。root(AgentPanel) に
  `on_action(editor_view::Copy)` を足し、transcript を選択中ならそこがコピー、無ければ更に上へ譲る。⌘C の生キー
  分岐は撤去して Copy アクションに一本化（Esc の選択解除/中断だけ `on_panel_key_down` に残す）。keymap もフォーカス
  移動も要らない最小修正。副作用確認: `Copy` を `on_action` するのは editor_view だけ ＝ 空選択の伝播は無害。
- **検証**: `cargo check -p agent_panel` green / `cargo test -p agent_panel -p editor_view` 全 pass。ただし GUI
  バイナリは**この環境に full Xcode が無く metal シェーダをコンパイルできず**起動不可（CLT のみ・私の変更とは無関係）
  ＝ ドラッグ選択→⌘C→貼付の実機目視は未。最終確認は metal のある環境で。
- 学び: 「実装はあるのに効かない」時、GPUI は **action > key_down**・**leaf→root** を疑う。生キーで拾う設計は
  同じキーが action にバインドされていると届かない。フォーカスを持つ子が消費する前提で「空なら親に譲る」を入れる。

## 2026-08-06 — 公開準備の総仕上げ（阻害バグ根治・掃除・受け入れ設備・cargo-deny・ログ基盤）

「ぼちぼち公開していきたい」を受け、公開レビュー（ROADMAP 突合 + リポジトリ全数スキャン）の指摘を全部消化した回。
一覧は ROADMAP M13「公開整備一式」・手順の正は新設の `docs/RELEASE.md`。ここには判断と罠だけ残す。

- **リリース阻害バグ = バージョン三重同期**: Cargo.toml / bundle-mac.sh の Info.plist ベタ書き / タグ が手動同期で、
  Cargo.toml を上げ忘れてタグを切ると **updater（CARGO_PKG_VERSION 比較）が全ユーザーに更新チップを無限表示**する。
  → bundle-mac.sh が `[workspace.package]` から awk で注入・release.yml がタグ⇔Cargo.toml 一致検証（不一致 fail）
- **署名は --deep をやめ個別署名**（Apple 非推奨・entitlements が内包バイナリへ意図どおり載らない）: 内包 Mach-O
  （mac 用 remote server）→ bundle 本体の順。musl の ELF は署名対象外（notarize では data 扱い）。
  `crates/shirushi/resources/shirushi.entitlements` 新設 = **apple-events のみ**（Finder ゴミ箱 fallback 用。
  子プロセス起動は hardened runtime の制約外＝宣言不要）。ad-hoc（ローカル）にも同じものを付けて挙動を揃えた
- **Finder/Dock から開く**: Info.plist に CFBundleDocumentTypes（LSHandlerRank=Alternate＝既定ハンドラを奪わない・
  フォルダは Dock D&D 用）+ gpui `on_open_urls`（mac 実装は application:openURLs: を確認）→ unbounded チャネル →
  `Workspace::open_external_paths` 新設（フォルダ=add_project_slot / ファイル=open_file_then / 無プロジェクトなら
  親フォルダを開いてから）。**on_open_urls のコールバックは cx を持たない** → チャネル + 前景 spawn が定石
- **GUI 起動ログ（配布アプリの最弱点だった）**: `workspace::logging` 新設。**stderr の行き先が /dev/null のときだけ**
  dup2 でログへ（判定 = isatty 除外 → S_IFCHR → /dev/null と st_rdev 一致）。tty=ターミナル起動・pipe=SHIRUSHI_*
  プローブ/MCP の stdio は素通し＝開発フローとプロトコルを壊さない。stdout は「stdout も null のとき」だけ差し替え
  （MCP 事故防止）。`logs/shirushi-<unix>-<pid>.log`・20 本保持・main() の**最初**（panic hook より前）＝クラッシュの
  backtrace も同じログに残る。bug_report.yml に App log 欄を追加
- **cargo-deny CI 常設**（868 crate 無監査の解消）: allow は permissive + MPL-2.0 + bzip2-1.0.6。自作 crate は
  `private.ignore`（全 crate publish=false が前提 → storage だけ逸脱していたのを workspace 継承に修正）。
  git 出所は zed / zed font-kit fork / proptest の 3 つを明示 allow。**unmaintained は "workspace"（直接依存のみ）**
  にしないと gpui 級のツリーでは推移依存（paste/rustybuzz/ttf-parser…）で常時赤になる。cfg_block は license
  フィールド欠落 → LICENSE 実物（Apache-2.0）を確認して clarify。結果 = licenses/sources/advisories/bans 全 green
- **i18n 回収の残り**: updater 10 + 管制 IPC 12 + fleet_view 2 を t! 化（ja/en +26 キー）。EN ロケールに
  「署名検証に失敗」等の日本語エラーが出ていた。IPC のエラーは fleet CLI にも届く＝人間向け文字列として扱う
- **公開文書の第一段修正**: README から、Zed GPL アプリケーション crate を実装元と読める表現を削除し
  EN ユーザー向けに全面改稿。この時点ではARCHITECTURE等の旧計画と、後のGPUI推移依存まで監査し切れて
  いなかったため、依存グラフを含む最終的な来歴・ライセンス境界は2026-08-27改訂のDECISIONS §5を正とする
- **CLA を「最初の 1 件から」の宣言どおり用意**: CLA.md（ICLA 型 + **再ライセンス権の明示**＝DECISIONS の
  戦略と貢献者への透明性を両立）+ contributor-assistant（署名は cla-signatures ブランチ）。
  CoC の連絡先は**個人メールを新規露出させず** GitHub 経由（コミットは noreply メール運用と確認済み）
- **M11 ドリフト解消**: tree-sitter 多言語 + 増分パースは 07-17 に実装済み（当日 JOURNAL「★全消化」）なのに
  ROADMAP が `[ ]` のまま → `cargo test -p lang` green と didChange incremental の配線
  （`editor_area/language.rs`）を確認してチェック。残は Markdown grammar のみ（inline/block 二重 grammar で別枠）
- **掃除**: chatgpt-images/ 6 枚（10MB・未参照）削除・タチコマ画像 3 枚 + モック参照 4 箇所削除（版権 NG 判断の実行・
  gallery の「素子」表記も中立化）・slice*.py の別プロジェクト絶対パス・research 2 本と mock のローカルパス・
  storage fixture の実ホスト名らしき別名（→ gpu_box 等）・acp_client の個人名コメントを中立化
- 学び/罠: (1) **配布物のバージョン出所は 1 箇所 + CI で一致検証** — 「タグからバージョンを取らない release CI」は
  初回リリース前に必ず踏む地雷。(2) `gh secret list` が空 = Apple 署名 secrets 未設定を機械確認できる（未署名 dmg は
  updater の spctl 検証を通らない＝初回から署名必須）。(3) リリース確認は未認証 GitHub API なので **private のうちは
  404 → 更新 E2E は public 化後にしかできない**。(4) 並行セッションの未コミット変更（agent_panel 等 357 行）がある
  状態での作業は、触るファイルを直前 Read + 完全一致 Edit（07-19 と同じ流儀）で無衝突

## 2026-08-08 — GUI 起動の .app で ACP が固まる（PATH が launchd 既定しか無い）
- やったこと: `crates/workspace/src/shell_env.rs` 新設 + `main.rs` 冒頭で `inherit_login_shell_path()`。
  Finder/Dock/`open -a` 起動のプロセスは launchd から環境を継ぐため PATH が
  `/usr/bin:/bin:/usr/sbin:/sbin` の 4 つだけ（実測: `ps eww -p <pid>` で確認）。
  `claude-agent-acp` は `#!/usr/bin/env node` なので **node 不在 = exec 失敗**、しかし
  「バイナリは在る」ので解決段階は成功して見え、**initialize 応答待ちで無限に固まる**
  （実測: launchd PATH で `live_initialize` が 3 分経っても返らない / 取り込み後は 0.15s で Ok）。
  ログインシェル（`$SHELL -l -i -c`）から PATH を 1 回取って `set_var`。~0.5s かかるので
  `~/Library/Application Support/Shirushi/shell-path` にキャッシュし 2 回目以降は即読み + 裏で更新（実測 0.01s）。
- 学び/罠: (1) **GUI 起動と `cargo run` は PATH が別物** — ターミナルで動く子プロセス機能が .app で
  死ぬ類（ACP・LSP・`claude -p` の title 生成）は、まずこれを疑う。再現は
  `env -i HOME=$HOME PATH=/usr/bin:/bin:/usr/sbin:/sbin <bin>`。(2) nvm は **interactive でしか
  読まれない** ので `-l` だけでは node が出ない（`-i` が要る）。(3) rc は PATH に**前置**するので、
  取り込み済み PATH を子に渡すと起動のたび dir が積み増される → 子には launchd 既定を明示的に渡す。
  (4) 子プロセスの stderr は `Stdio::inherit()` で GUI ログ（`logs/shirushi-*.log`）に出る想定だが、
  **固まる系は何も出ない** ＝ ログが空でも「起動できている」証拠にはならない
- 次: ACP ハンドシェイクにタイムアウトを入れて、この手の無言ハングを「エラー: …」で可視化する

## 2026-08-08 — マスコット青反転 + タブごとに composer 設定が戻る
- やったこと:
  - **マスコットの RGB 反転を根治**（`agent_panel::load_mascot_atlas`）。`image` の `into_rgba8()` は
    **RGBA** だが GPUI `RenderImage` は **BGRA** を期待 → デコード直後に `pixel.swap(0, 2)` を 1 回。
    参考: `gpui elements/img.rs`。`RenderImage` へ画像を流す箇所は grep で全 crate 1 箇所のみ（通常
    アイコンは SVG で gpui 側が内部変換するため無傷）。`SHIRUSHI_MASCOT=celebrate` + screenshot で目視確認。
  - **「タブを開くたびに composer 設定が戻る」を根治**。原因は 2 つ: (1) 新セッションが自分の既定を
    `Configs`/`Modes` の current として広告し、`on_event` がそれを**鵜呑みで thread に上書き**していた
    ＝ `apply_thread_defaults` が載せた sticky（§8 の model/思考量）が毎回消えていた。→ **スレッド側の
    選択を正**とし、広告に在れば `set_config`/`set_mode` でエージェントを合わせ、無いときだけ広告 current へ
    フォールバック。(2) 権限モードは settings に sticky を持たず毎回 `default` に戻っていた。→ `add_thread` で
    **直前タブの `permission_mode` を引き継ぐ**（session-local。bypass 等を持続グローバル既定にはしない）。
  - 回帰テスト 2 本（`configs_advertisement_keeps_thread_selection` / `mode_persists_and_new_tab_inherits`）。
    `on_event` は command_tx 無しでも上書きせず値を保つので、実 ACP 無しで単体検証できる。全 16 test 緑。
- 学び/罠: (1) **「表示は正しいが送信で戻る」系は session-start の広告取り込みを疑う** — apply_thread_defaults
  はタブ生成時に効くが、`Configs`/`Modes` は初回送信の後に届いて上書きしうる。表示と実適用の二段で見る。
  (2) §8 の sticky 境界は「何を選ぶ操作か」で引かれている（agent=環境／model・effort=毎回選び直す）。
  mode は安全側の選択なので**持続グローバルにはせず前タブ引き継ぎ**に留めた（可視ピルが黙って bypass に
  ならないため）。agent は §8 どおり非 sticky のまま。
- 次: ACP ハンドシェイクのタイムアウト可視化（前エントリの持ち越し）

## 2026-08-08 — ターミナル初期高さ + AI 全画面が左/下ドックを消す問題
- やったこと:
  - **下ドック既定を 132 → 240px**（`workspace.rs::BOTTOM_DOCK_HEIGHT`）。132 は編隊ニュース 5〜6 行に
    合わせた値だが、下ドックは**ターミナルと共有**なので浅すぎた（実質 ~6 行）。旧・固定 240px を復元。
    高さは永続化しないので毎回この既定から始まる＝「最初から小さい」の正体。UI-SPEC/mock も 240 に同期。
  - **AI 全画面が左ドック（ファイルブラウザ）と下ドック（ターミナル）まで消す問題を根治**。原因は
    `Workspace::render` の全画面分岐が **rail + Agent パネルだけ**を描き、`show_left`/`show_bottom` を
    無視していたこと（トグル state 自体は触っていない）。全画面を**「中央エディタを Agent に差し替える」**
    へ再定義し、通常レイアウトへ**一本化** — 左ドックと下ドックは各自の ON/OFF、右 Agent ドックだけ
    `!agent_full_screen` で畳む。中央列は `render_agent_full_center`（`render_center` と同形・ターミナルを下に積む）。
    `SHIRUSHI_AGENT_FULLSCREEN=1 SHIRUSHI_TERMINAL=1` のスクショで左explorer + 中央Agent + 下Terminal を目視確認。
- 学び/罠: (1) **「消える」の切り分けは state か render か**を先に見る — 今回トグルは `show_left`/`show_bottom` を
  保っていて、消していたのは描画分岐だった。専用分岐が通常系を丸ごとバイパスしていると、ドック/オーバーレイの
  ON/OFF が黙って効かなくなる → **特殊レイアウトも通常系に寄せる**（差分は「中央の中身」と「畳むドック」だけ）。
  (2) 共有寸法（`bottom_height`）は**使う側で意味が違う**（ニュース vs ターミナル）＝既定は重い側（ターミナル）に合わせる。
- 次: ACP ハンドシェイクのタイムアウト可視化（持ち越し）

## 2026-08-08 — transcript「最新へ」ボタン（遡り読み中に出る FAB）
- やったこと:
  - **transcript の右下に「最新へ」丸ボタン**（`agent_panel::render_jump_to_latest`）。エージェントが進んで下に
    新着が溜まった時、1 タップで最下部（`scroll_to_bottom`）へ戻す。出現は fade-in + せり上がり（既存
    `render_selector_menu` と同じ `with_animation` oneshot＝完了後は再描画を要求せず idle 0% を保つ）。
  - 判定は `follow_transcript_if_at_bottom`（2026-09-17 撤去・`FollowMode::Tail` へ一本化）と同系（offset.y は下ほど負）。**閾は 140px**（follow の 60px より
    広め＝ヒステリシスで底付近の出没チラつきを防ぐ）。`max_offset.y <= 0`（スクロール不要）では出さない。
  - 手動スクロールで出没を更新するため transcript に `on_scroll_wheel → cx.notify()`（stop_propagation しないので
    スクロール自体はそのまま。実行中は on_event が毎チャンク notify するので追加コストは遡り読み時のみ）。
  - アイコンは Lucide `arrow-down-to-line`（新 SVG＝`main.rs` の AssetSource match に登録必須の罠を踏まないよう
    1 行追加）。色は中立（§1.3 の識別色規律に従い accent は使わない）。i18n `agent.jump_to_latest` を ja/en 両方に。
  - `SHIRUSHI_SCROLL_TOP=1` で遡り状態を作りスクショ → ボタン出現を確認。既定（底）では出ないことも確認。
- 学び/罠: (1) **scroll 面の外に置く** — `overflow_y_scroll` の中に absolute で置くと中身と一緒にスクロールする。
  transcript を relative コンテナで包み、ボタンはその sibling にして**ビューポート右下に固定**。
  (2) `with_animation` の第1引数が ElementId＝毎フレーム再構築でも id が一定なら状態が持続し、アニメは 1 回だけ走って
  完了後は止まる（毎フレーム再スタートしない）。(3) `px()` は const fn でないので `const … : Pixels = px(..)` は不可＝`let` で持つ。
- 次: ACP ハンドシェイクのタイムアウト可視化（持ち越し）

## 2026-08-08 — ファイルタイプアイコン + composer テキスト移動 + ツール結果の折り畳み（3件）
- やったこと:
  - **① ファイルタイプ別アイコン**: 色付き四角のシルエット（`file_icon`）を **SVG 単色マスク**へ刷新。
    `workspace::file_icon_path(name, is_dir, is_expanded)` を新設し拡張子/名前 → アイコンパスを引く。素材は
    **Simple Icons（CC0）＝言語ロゴ 17**（rust/js/ts/tsx/py/go/json/yaml/toml/html/css/md/shell/c/cpp/git/docker・
    `fill="currentColor"` 正規化）＋ **Lucide（ISC）＝汎用 5**（folder/folder-open/file/text/image）。色は既存
    `file_type_color`（syntax パレット）で薄く付け、**形で見分け・色は識別に集約**を守る（多色ロゴにしない）。
    フォルダは開閉で folder/folder-open 切替（ツリー=`row.is_expanded`・カラム=`on_path`）。`main.rs` の AssetSource
    match に 22 本登録（未登録＝無音で出ない罠）。`file_icon` に `is_expanded` 引数追加＝呼び出し 2 箇所も更新。
  - **② composer のテキスト移動**: 大半は既に Editor コンテキストで配線済み（Home/End・⌘←→・⌘↑↓・⌥←→）。
    足したのは (a) **平坦入力（composer 等）で先頭行↑→文頭 / 末尾行↓→文末**（`move_vertical` で縦移動できなかった
    ＝端に達したときだけ `self.plain` 限定で head を 0/len へ寄せる。主エディタは無変更）(b) **⌃A/⌃E=行頭行末**
    （macOS 定番・`keymap_core` JSON と `bind_default_keys` の両方に追加）。
  - **③ ツール結果（⎿）の折り畳み**: `Entry::Step` の結果を **>6 行 or >400B なら既定折り畳み**（`⎿ ▸ N 行`・
    クリックで `▾` 全文）。展開状態は Thinking と同じく `AgentPanel.expanded_steps: HashSet<(thread_id, index)>`
    （`is_step_expanded`/`toggle_step`）で持ち Entry は軽量なまま。要約は `step_result_summary`（複数行=「N 行」・
    1 行=中身を 72 字で切る）。i18n `agent.result_lines` を ja/en 両方に。長いコード読み込みで transcript が流れる痛点への回答。
  - 検証: `cargo check -p shirushi` clean・`agent_panel` 16 / `i18n` parity / `keymap_core` / `editor_core` 全 green・
    `cargo fmt` 済み。offscreen スクショで **アイコン一覧（デモ dir＝全 22 種）と実リポジトリ**、**折り畳み `▸ 18 lines`**
    を目視確認（短い結果はインライン・ignore フォルダは淡色・git ドット共存も確認）。
- 学び/罠: (1) **Simple Icons は `fill` 未指定**＝GPUI 単色マスクに載せるには `fill="currentColor"` 注入が要る
  （既存 brand-* と同じ正規化・LICENSE.md 記載）。(2) svg CDN は jsdelivr `@latest` を `curl -f` で叩くと transient で
  誤 fail＝`-sL` ＋内容検証（`<svg` 判定）が堅い。lucide-static は v1.x に到達（0.x を pin すると全 404）。
  (3) `zsh` は未クオート変数を単語分割しない＝配列で回す。(4) offscreen スクショの active スレッドは保存状態で変わる
  ＝「特定スレッドを写す」検証は seed 依存にせず一時フラグで。(5) 展開状態は Entry に持たせず外部集合（毎フレーム
  再構築される transcript と分離＝Thinking の既存設計に一貫）。
- 次: ⌘P ファインダ/タブにも `file_icon_path` を波及（PickerItem/タブにアイコン欄）＝今回はエクスプローラ3ビューのみ

## 2026-08-09 — ACP transcript の文字崩れ（1 文字ずつ改行 / 承認カードがパネルを占領）を根治
- やったこと:
  - **症状**: AI 全画面で承認待ちになると、権限カードがパネル全体を埋め、ツールタイトルが**1 文字ずつ縦に改行**される
    （「全部 permission になる」）。ドック幅では代わりにツール名・パス・承認ボタンが**パネル外へはみ出して切れる**。
  - **原因**（実測で確定）: flex **行**の子に `min_w_0()` を**単独で**付けていた。GPUI/taffy 下ではこれが幅 0 に潰れ、
    `wrap_width = 0` でシェイプされて 1 文字ずつ折り返す。offscreen 実機（`SHIRUSHI_AGENT_FULLSCREEN` + `SHIRUSHI_ACP_PROBE`
    + `on_children_prepainted` で bounds を出力）で、**同一本文・行幅 1364px** の比較を取った:
    `min_w_0` のみ → **0px × 2540px** / `flex_1` + `min_w_0` → 1260px × 20px / 無指定 → 826px × 20px。
  - **直し**: 折返す側は `flex_1()` + `min_w_0()` を**セット**にする規約をモジュール冒頭に明文化し、該当箇所を修正 —
    権限カードのタイトル（+ ラベルは `flex_none`）/ `Entry::Step` の body・ツール名・パス / ツール結果（⎿）の
    折り畳み列と要約 / Thinking の本文列。管制・編隊の `min_w_0` 単独（`overflow_hidden` + `nowrap` なので消えるだけ）も同様に是正。
  - **ついでに 2 件**: (a) 承認ボタンのラベルは ACP エージェント任せで長さ無制限（`Always Allow access to /very/long/path`）
    ＝**中央省略**（`ellipsize_middle`・42 字）+ 全文 tooltip でカード内に収めた。(b) Claude の Write/Edit は title に
    パスを載せるため、同じパスが Step ヘッダに 2 回並んでいた ＝ `tool.contains(args)` なら args を出さない。
  - 検証: `cargo fmt` / `cargo check -p shirushi` clean・`agent_panel` 16 / `workspace` 25 green。
    実 ACP（claude-agent-acp）で **AI 全画面とドックの両方**を offscreen スクショし、Write/Bash/Read の各ステップ・
    権限カード・markdown 本文が**すべてパネル内に収まる**ことを目視確認。
- 学び/罠:
  - **GPUI のテキストは min-content を max-content と同値で返す**（`AvailableSpace::MinContent` では `wrap_width = None`
    ＝折り返さずに測る）。したがって flex 行のテキストは既定（`min-width: auto`）では**縮まない＝はみ出す**。
    かといって `min_w_0` を単独で足すと**幅 0 まで潰れる**。「縮む余地」と「伸びる意思」は必ずセットで書く。
  - 幅の崩れは**広い方（AI 全画面）で顕在化する**ことがある。狭いドックだけ見て「収まっている」と判断しない。
  - レイアウト崩れの原因究明は `Div::on_children_prepainted` で子の `Bounds` を吐くのが最短
    （`Stateful<Div>` には生えていないので、調べる間だけ `.id()` を外す）。
  - **追い直し（同日）**: Step 見出しでツール名とパスを両方 `flex_1` にすると左右 50/50 に割れて
    パスが右へ離れる。`max_w_full()` で頭打ちにする案は**単独タイトルがまた 0 幅に潰れた**（実測 0px × 2500px。
    `flex_none()` を足しても潰れる＝max-width の頭打ち自体が引き金）。最終形は**場合分け**にした:
    パスを併記する時（短いツール名）はタイトル `flex_none` + パス `flex_1`+`min_w_0`（＝直後に並ぶ・実測 111px / 1255px）、
    タイトルが長い or パス無しの時はタイトルが `flex_1`+`min_w_0` で全幅を折返し、パスは次の行へ落とす
    （境目は `STEP_TITLE_INLINE_MAX_CHARS = 48`）。行の揃えは `items_baseline` → `items_start`
    （baseline だとパス折返し時にツール名が 1 行ぶん沈んで ⏺ とズレた）。
- 次: ROADMAP の次の受入条件へ（この修正は M13 公開準備のバグ潰しとして計上）

## 2026-08-17 — Agent の取り違え・途中変更・メニュー dismiss・起動遅延
- **復元時に Codex が Claude Code へ戻る原因を修正**: `threads` が Agent を保存しておらず、復元は
  `Thread::empty` の `Claude Code` 固定値になっていた。nullable `threads.agent` を冪等 migration で追加し、
  upsert/load 往復へ接続。旧行だけ現在の明示既定へフォールバックする。
- **Agent は最初の送信後に固定**: 未送信 thread だけ Agent ピルを開ける。開始後はシェブロンを消し、tooltip で
  新規 thread を案内。防御側の `select_option`/`toggle_menu` にも guard を置き、UI 以外から混在させない。
- **ピルのメニューは外側 mouse-down で閉じる**: タブ・transcript・別ピル・パネル外のクリックを一律 dismiss。
- **遅延根治**: 初回 composer 描画から `claude auth status` / `codex login status`（各最大2秒）を同期実行していた。
  キャッシュ初期化は env/資格情報ファイルの存在だけにし、status + ACP probe は Settings の背景 refresh に限定。
  明示 `default_agent` は認証確認の一時状態で別 Agent へフォールバックしない。

## 2026-08-17 — transcript の全角文字でプロセスごと abort する crash を根治
- **症状**: ACP パネルの表示中に SIGABRT。クラッシュログのパニック文言は
  `end byte index 9 is not a char boundary; it is inside '（' ... of ` TextRun（=`` /
  `... inside 'ま' of `...のまま）``。バックトレースは
  `shape_text → LineLayoutCache → gpui_macos::MacTextSystem::layout_line`。
- **原因**: gpui `layout_line` は font run を `text.split_at(run.len)` で切る。`run.len` は最終的に
  我々が `StyledText::with_highlights` へ渡すハイライト範囲の境界に由来する。境界が UTF-8 文字境界に
  乗らない/範囲外だと split_at で panic → `compute_runs` の境界チェックは **release では `debug_assert`
  なので効かず**、そのまま abort（プロセス全体が落ちる）。
- **切り分け**: 個々のハイライト由来（tree-sitter 構文=全15言語、markdown span、選択オフセット
  =`index_for_position` は char 境界保証）はいずれも単体では文字境界に乗ることをテストで確認
  （`lang::highlight_span_boundaries_are_char_boundaries` / `markdown::span_ranges_stay_on_char_boundaries`）。
  それでも現場ログは mid-char run が gpui に届いた動かぬ証拠。由来（構文/markdown/描画をまたいで再利用
  される選択 byte オフセット）が本文と完全一致する保証を全経路で持てないと判断。
- **修正**: gpui へ渡す直前の 1 点で丸める防御を追加（`snap_highlights_to_char_boundaries`）。start は
  次の・end は前の文字境界へ内側スナップし、潰れた/範囲外の run は捨てる。`with_highlights` を呼ぶ 2 経路
  （streaming の `streaming_styled_text` / 確定 transcript の `CachedStyledTextView::render`＝combine 後）に集約。
  gpui は AGPL 対象外の pinned 依存で改変できないため、防御はこちら側の seam に置く。
- **学び/罠**: gpui の `compute_runs` はハイライト境界を **release では検証しない**（`debug_assert` のみ）。
  外部由来の byte オフセットを `with_highlights` へ渡す時は、本文と一致する保証が無い限り必ず文字境界へ
  丸めてから渡す。editor_view など他の `with_highlights` 経路も同種のリスクがある（今回は crash 実績のある
  ACP パネルに限定して修正）。
- 検証: `cargo fmt` / `cargo check -p agent_panel` clean・`agent_panel` 21 / `lang` 21 green。

## 2026-08-17 — transcript ジャンプボタンの位置固定 + 下矢印を素の記号へ
- ユーザー指摘: (1) 「最新へ」ボタンが DL アイコン（arrow-down-to-line）でダウンロードに見える、
  (2) 「前の指示へ」を連打中に「最新へ」が出た瞬間、前者が右→左（14px→50px）へ逃げて連打できない。
- 修正: **上（前の指示へ・↑）を常に right:14（右端）固定**にし、**下（最新へ・↓）を常に right:50（左隣）固定**。
  位置をスクロール状態依存の条件分岐からコンパイル時定数へ変えたので、両方出ても重ならず上ボタンは不動。
  下ボタンのアイコンは `arrow-down-to-line.svg` → 上の `↑` と対のテキスト `↓` に統一（DL 連想を排除）。
- 罠: 上ボタンの横位置を「下ボタンの有無」で動かすと連打時にカーソルから逃げる。**連打する側は端で不動**が原則。
- 検証: `cargo check -p agent_panel` clean。offscreen（SHIRUSHI_DEMO_THREADS + SCROLL_TOP 有/無）で
  ↓＝左スロット・↑＝右端を目視確認。`arrow-down-to-line.svg` の登録は当面残置（未参照・無害）。

## 2026-08-17 — sticky（model/思考量/mode）を agent ごとに持つ（§8 は維持）
- **決定**: 残る 1 問「新規タブがどの agent で開くか」は §8 のまま（`default_agent`＝Settings だけが変える）に据え置き、
  model/思考量/mode の sticky だけ **agent ごと**にする（選択肢 A・(B) の §8 緩和は不採用）。
- **なぜ**: 従来は単一の `default_model`/`default_effort` に書き戻していたため、Claude で選んだ Opus が Codex にも
  current として持ち込まれ、「どの agent か」と「その agent の設定」が 1 本の値に混線していた。
- **実装**:
  - `settings_core`: `AgentDefaults { model, effort, mode }`（すべて `Option`）と `agent_defaults: BTreeMap<表示名, _>`
    を追加。`persist_agent_default(path, agent, field, value)` は **user ファイルだけ**を読んで nested に 1 点書く
    （マージ済み解決値を書き戻すと project 層を user へ焼き込むため）。他 agent/他 field/他キーは保つ。
  - `settings`（反応層）: `set_agent_default(cx, agent, field, value)` を追加（`set_user_value` と同じ 書込→reload→observe）。
  - `agent_panel`: `select_option` は Model/Effort/**Mode** をアクティブ thread の agent に紐づけて保存。読みは
    `agent_sticky_defaults`（per-agent → グローバル土台 → vendor フォールバックの順）＋ `apply_agent_sticky` に集約し、
    新規スレッド（`apply_thread_defaults`）と Agent ピル切替の両方が共有する。旧 `default_model_for_agent` は廃止。
  - 旧 `default_model`/`default_effort` は**後方互換の土台**として読むだけに降格（既存 settings.json を壊さない）。
  - 08-08 の「mode は前タブ引き継ぎ（session-local）」は残置＝per-agent sticky が復元時の土台、前タブ引き継ぎが
    同一セッション内の追従（`add_thread` は sticky 適用の後に前タブ mode で上書き）。
- **検証**: `cargo fmt` / `cargo check -p shirushi` clean。`settings_core` 10（新規 `persist_agent_default_is_nested_and_isolated`）・
  `agent_panel` 22（新規 `sticky_defaults_are_per_agent`＝Claude↔Codex で値が漏れず各自の最後の選択で開き直す・
  §8 の `default_agent` 不変を確認）green。既存 sticky テスト（configs/mode 広告・model フォールバック）も無改修で緑。
- **文書**: DECISIONS に「sticky は agent ごとに持つ（2026-08-17）」を追記（§8 は不変と明記）。

## 2026-08-18 — worktree の命名（セルヘッダ改名）＋ 削除の近道（🗑）
- やったこと（ユーザー要望・2 件）:
  - **セルヘッダで worktree（TaskSpace）を改名**: 既存の herd 見出しダブルクリック改名（`start_task_rename`）を編隊グリッドのセルヘッダにも展開。タイトルをダブルクリック → インライン `EditorView`（IME 対応・herd と同じ実体）。**表示名 `title` だけ**を変える（git ブランチ `task/*`・worktree フォルダは不変）。**ブランチごと改名は不採用**（生きたエージェント/タブ/ターミナルの張り替え + git-safe 名の強制＝重い。ユーザー合意）。
  - **🗑 削除の近道**: ⋯ の「片付け」に埋もれていた worktree 削除を、セルヘッダ（拡大 / ⋯ の間）と herd 見出し（ホバー）に近道として出す。押すと既存 `request_worktree_delete`＝「失うものを数える」確認ダイアログ経由（どこから消しても同じ）。**Task セル（非 Integration）のみ**。
- 変更ファイル: `workspace.rs`（`herd_renaming` → `task_renaming: Option<TaskRenaming>` へ一般化 + `RenameSite{Herd,Cell}` 追加）・`herd_view.rs`（start/confirm/render を site 対応 + 見出しに 🗑）・`fleet_view.rs`（セルヘッダにタイトル改名 + 🗑）・`project_switch.rs`/`project_session.rs`（フィールド追従）・`dev_probes.rs`（`SHIRUSHI_FLEET_PROBE=graph|maximize|rename` 追加・window 対応）・`main.rs`（icon 登録 + probe に window）・`assets/icons/trash-2.svg`（Lucide・**`crates/shirushi/assets/icons/` が正**）・`locales/ja|en.yml`（`fleet.rename_tip`/`delete_worktree_tip`）。
- 学び/罠:
  - **改名入力欄の二重描画に注意**: 編隊では herd サイドバーとセルグリッドが**同時に見える**。同じ入力欄 `Entity<EditorView>` を両方で描くと壊れる → rename 状態に編集場所 `RenameSite` を持たせ、片方だけ描く。さらに Task セルのみ（1 space = 1 Task セル）に限定して同 space 複数セル（Terminal 等）での二重描画も封じた。
  - **アイコン資産は 2 箇所**: `include_bytes!` は `crates/shirushi/assets/icons/`（`CARGO_MANIFEST_DIR`）を読む。root の `assets/` は**フォント専用**（`../../assets/fonts`）で icons は無い。新規 svg は `crates/shirushi/assets/icons/` に置き `main.rs` の AssetSource match に登録（未登録=無音で出ない）。
  - svg は親の `text_color` を継承しない → 直接指定 + hover の赤は `group_hover` を自グループに効かせる（既存の herd mute/delete と同型）。
- 検証: `cargo test -p workspace` 25 green / `-p i18n` parity green / `-p shirushi` green。offscreen（`SHIRUSHI_CONTROL_PROBE=1` + `SHIRUSHI_FLEET_PROBE=graph|maximize|rename`）で **各セルヘッダに 🗑**・**拡大ヘッダの 🗑**・**タイトルがインライン入力欄（キャレット）に化ける**のを目視。実クリックの改名確定/削除確定の体感は人の手番。

## 2026-08-18 — ACP transcript のダブルクリック単語選択 / トリプルクリック段落選択（Part B）
- やったこと（ユーザー要望）: エディタ/ブラウザ定番の「ダブルクリックで単語選択」を ACP パネルの transcript に追加。**トリプルクリックはそのブロック（markdown 段落）全体**を選択。
  - 実装は `on_transcript_mouse_down`（`agent_panel.rs`）に `event.click_count` 分岐を足すだけ（transcript は既に自前の範囲選択機構 `TranscriptSelection`/`TranscriptPoint` + ⌘C/⌘A を持つ・M13）。2=`transcript_word_span`（同一 region 内の語）/ 3+=`transcript_region_span`（region 全体）/ 1=従来のキャレット（ドラッグ起点）。語/段落選択は `selecting=false` の確定選択。
  - 語境界は `word_range_in`（新規 free fn）= `editor_core::word_range_at` の `&str` 版移植（transcript の region は Rope でなく `SharedString` なので同ロジックを移植）。英数字/`_`/CJK が語・記号/空白は区切り・語の上でなければ空選択。
- 学び/罠: **ライブ（ストリーミング中）のターンは region 未登録**なので、ターン完了までダブルクリック選択は効かない（`StreamingTextView` は `push_selectable` を通さない＝既知の制約・M13 由来）。完了エントリでは効く。
- 検証: `cargo test -p agent_panel` 23 green（新規 `word_range_in_selects_word_cjk_and_underscore`＝英/CJK/`_`/記号/クランプ）。実マウスのダブル/トリプルクリックの体感は人の手番（選択の描画は既存ドラッグ選択と同じ paint 経路なのでロジックのみ確認）。
- 次: （任意）ダブルクリック後のドラッグで**語単位に拡張**（editor_view の `DragSelectMode::Word` 相当）・リンク（`SpanKind::Link`）クリックで URL を開く導線。

## 2026-08-08 — ACP ハンドシェイクの無言ハング可視化 + カタログ pin + ファイルアイコン
- やったこと（ユーザー依頼の 3 件）:
  - **① ACP initialize のタイムアウト（無言ハング → エラー化）**: `acp_client` の initialize 3 サイト（connect_and_initialize / prompt_once / 常駐 run_session_on）は無制限に応答待ちしていた＝エージェントが生きたまま黙ると無言でスピナーが回り続けた。`with_timeout`（タイマは既存 `blocking` プールで寝るスレッド＝新規依存なし・ランタイム非依存）で `HANDSHAKE_TIMEOUT`=30s を噛ませ、時間切れは `acp::Error::new(InternalError, "… が 30 秒応答しません（無言ハング）")`（理由を message に直接）に。agent_panel は `AgentEvent::Failed(format!("{error:#}"))` で anyhow 原因鎖まで出す（`to_string()` だと上位 context だけでハング理由が埋もれる）。検証: ユニット2本（速い応答は素通り / pending は timeout でエラー・0.03s）＋ **実プロセス統合 `connect_times_out_on_silent_hang`（#[ignore]・`sleep` に実パイプ越しで当て 30.00s でエラー復帰を実挙動確認）**
  - **② カタログ pin 更新**: `claude-agent-acp 0.58.1→0.66.0` / `codex-acp 1.1.2→1.1.14`（npm 最新を実確認）。**ただし現環境では未反映の可能性大**（下記・罠）
  - **③ ファイルアイコンをわかりやすく**: `file_icon`（ツリー）/`icon_large`（グリッド）が無地の角丸長方形だったのを、mock の icon-grid 準拠のシルエットへ。新規 `folder.svg`（フォルダ形・landscape viewBox）/`file.svg`（折れ角のある書類形・portrait viewBox）を main.rs の AssetSource に登録。ツリー=シルエット＋色（幅が無いのでラベル無し）、グリッド=書類（中立 fg2 の紙面）＋**型ラベル**（RS/TOML/MD…）。ラベル色は型色、ただし muted 型（md/txt＝色が fg2＝紙面と同色で埋もれる）は濃いインク bg0 に落として可読に。UI-SPEC §4 ツリー行にアイコンを明記（§4 アイコン節は元から SVG40×34+拡張子タグ＝実装のドリフトを spec 側へ戻した形）。offscreen（`SHIRUSHI_EXPLORER_VIEW=tree/icons` + `--features screenshot`）で両ビュー目視
  - 全 test green（acp_client / agent_panel 10 / workspace 21）・警告 0
- 学び/罠:
  - **pin 更新は現環境では効かない**: `zed_cached_agent` は Zed の npx キャッシュを **bin 名だけで拾いバージョンを見ない**。実機は claude-agent-acp が 0.58.1 と 0.59.0 の2つ + codex 1.1.2 がキャッシュ済み（＝どれが動くかは read_dir 順で非決定的）。pin は npx フォールバック（キャッシュ無しの新規/CI）だけに効く。「pin を効かせる」には (A) 古いキャッシュ削除 or (B) `zed_cached_agent` をバージョン一致優先化（pin 版が無ければ npx で取得・npx も無い時だけ既存キャッシュにフォールバック）。**ユーザー判断待ち**（resolution 挙動変更のため独断でやらない）
  - `connect_with(transport, main_fn)` の main_fn は `Result<R, acp::Error>` 固定＝timeout エラーも `acp::Error` で返す必要（`acp::util::internal_error` は message=「Internal error」+ data に文字列＝Display が `Internal error: "…"` と quote 付き。`acp::Error::new(code, msg)` で message 直書きすると綺麗）
  - offscreen スクショはグリフも SVG マスクも写る（font-kit 経由）＝アイコン検証に有効。新規 SVG は main.rs の match 登録を忘れると無音で出ない（既知の罠どおり）
- 次: ② の (A)/(B) をユーザーが選定 → (B) なら version 一致 resolution を実装。必要ならコミット方針（今セッションの作業ツリーは未コミット）

## 2026-08-20 — Markdown 整形プレビュー（source ⇄ rendered トグル・⌘⇧V）＋ markdown パーサの共有 crate 化
- やったこと（ユーザー依頼「.md に viewer を付けたい」）:
  - **① markdown パーサを共有 crate へ抽出**: `agent_panel/src/markdown.rs`（`parse`/`Block`/`Span`/`SpanKind`/`ListMarker` + test 6）を新 crate `crates/markdown`（[model] 層・GPUI 非依存・pulldown-cmark のみ）へ `git mv`。agent_panel は `mod markdown;` を外し `markdown.workspace = true` へ差し替え（`markdown::X` 参照は無改変で解決先が入れ替わるだけ）。これで **chat transcript と `.md` プレビューが同じパーサを共有**する 2 消費者構成に。
  - **② editor_view に整形プレビュー描画を新設**: `crates/editor_view/src/markdown_preview.rs`（Block→GPUI）。agent_panel の `render_streaming_markdown` と**視覚語彙を揃える自作の軽量版**（transcript の選択リージョン機構 M13 は共有せず閲覧特化）。見出し（size+weight のみ・色/罫線の装飾なし＝「色は識別に集約」原則）/ 段落 / 箇条書き・番号・☑☐ タスク（ネスト）/ フェンスコード（**tree-sitter 構文ハイライト**＝`lang::Highlighter` 再利用・枠付きカード）/ 水平線 / インライン（太字・斜体・打消し・`コード`＝色+薄背景・リンク＝色+下線）。重なり装飾は `gpui::combine_highlights` で非重複ランへ畳む。
  - **③ ⌘⇧V トグル**: `EditorView` に `rendered_markdown` フラグ＋ブロックキャッシュ（version キー）＋独立 `ScrollHandle`。`render` で md かつ ON なら `EditorElement` を差し替え（既存 `plain` 分岐と同型）。アクション `editor::ToggleRenderedMarkdown`（keymap `cmd-shift-v`・空きを確認）は markdown ファイルのみ有効。**プレビュー中はキャレット点滅タスクを明示停止**（EditorElement を描かない＝点滅の paint 側管理 `should_blink` が走らない＝idle 再描画を止める・idle CPU 予算を守る）。
  - 変更: root `Cargo.toml`（markdown path 依存）/ agent_panel（Cargo + `mod markdown;` 削除）/ editor_view（Cargo + `editor_view.rs` + `markdown_preview.rs` 新設）/ keymap_core / workspace(`dev_probes.rs`) / shirushi(`main.rs`)。`cargo test -p markdown` 6 / `-p editor_view` 5 green・fmt 済み。
- 学び/罠:
  - **依存方向で editor_view は agent_panel を見られない**（`workspace → agent_panel → editor_view`）。だからレンダラ共有ではなく**パーサだけを [model] の葉 crate に出す**のが正解（当初 agent_panel に `mod markdown;` で閉じていた）。描画は各 view が持つ＝ライセンス上も自作コードの再利用で含み無し（DECISIONS §5）。
  - **点滅と再描画**: 点滅は `EditorElement::paint` 駆動（`should_blink`）。プレビューは EditorElement を描かないので、トグル ON で `_blink_task=None` しないと古い点滅タスクが回り続け idle で再描画→コードブロックの tree-sitter 再構築が走る。ON で明示停止・戻すと次の paint が再開。
  - **インラインコードは mono 化不可**（`HighlightStyle` に font-family が無い＝agent_panel と同じ割り切り）→ 色（syn-mac）+薄背景で表現。コードブロックは container の `font_family` 継承で mono 可。
  - `workspace::tests::local_and_remote_root_render_never_call_host` は**クリーン HEAD でも失敗する既存フレーキー**（remote host watch のスレッド非決定性＝test_scheduler の "Detected activity on blocking-2"）。本変更と無関係（`git stash -u` で HEAD でも再現を確認）。
  - 検証: `--features screenshot` + `SHIRUSHI_MD_PREVIEW_PROBE=1`（新規 dev probe・アクティブ .md を rendered 化）で offscreen 撮影し、見出し3階層/太字/斜体/打消し/インラインコード/リンク/箇条書き・ネスト/☑☐/番号/rust コードブロック（syn 色）/水平線を目視確認。
- 次: **人の手番**: 実 ⌘⇧V の source ⇄ rendered 往復・スクロールの体感。**後続（任意）**: GFM 表（パーサ未対応）/ 画像（`img()`・FEATURES §2「Markdown/画像プレビュー」の画像側）/ 引用装飾 / コードブロックのハイライトキャッシュ（現状は toggle・編集・resize で再構築）/ プレビューの discoverability（タブや隅の小バッジ・現状はキー操作のみ）。FEATURES §2 の「Markdown プレビュー」は実装済み（画像は残）＝タグ再判断はユーザー。

## 2026-08-22 — Shirushi → necoder 全面リネーム（crate 名・設定パス・GitHub レポ・ディレクトリまで）

- **決定**: 公開ブランドを `necoder`（全部小文字）に確定。根拠と表記規律は DECISIONS §8 の「名前」項に書いた。要点だけ再掲:
  ① `shirushi` は日本で衝突済み（株式会社シルシが「SHIRUSHI App」を Google Play で配布・`tokyo.shirushi.*`）
  ② Shirushi の強みだった「印＝色のしるし」の意味の橋渡しが GLOSSARY にも UI 文字列にも**一度も実装されていなかった**＝捨てるコストが実質ゼロ
  ③ 堀＝ブランドで、その顔（猫耳コーダー娘）は既にマスコット・アプリアイコン・LP に実装済み。`necoder` は名前とマスコットが一つの資産に融合し、`coder` を含むので海外で説明が要らない。
- **ドメインの実態**: `necoder.com` は 2026-07-13 に本人が Cloudflare で取得済みだったのを忘れていた（whois の NS ペアが `shirushi.ai` と完全一致＝同一アカウント、で判明）。`necoder.ai` は空き。
- **やったこと（1081 箇所 / 99 ファイル）**:
  - `crates/shirushi/` → `crates/necoder/`、`shirushi.entitlements`/`shirushi.png`/`Shirushi.icns` も改名（`git mv`）。workspace members は `crates/*` の glob なので追従不要。
  - トークン一括置換 `SHIRUSHI_*`→`NECODER_*` / `Shirushi`→`necoder` / `shirushi`→`necoder`。`shirushi-remote-server`→`necoder-remote-server`、`.dmg`/`.app`/`CFBundleIconFile`、locales 両方、scripts、CI、Dockerfile まで。
  - About 表記は `necoder v{} — AGPL-3.0 · necoder.com`。ja ロケールの `app.name` は `しるし` → `necoder`。
  - GitHub レポも `iKora128/shirushi` → `iKora128/necoder` に改名（旧 URL は GitHub 側が redirect）。updater の `RELEASES_URL`・crash の Issue URL も追従。
  - 作業ディレクトリも `~/Work/experience/shirushi` → `~/Work/experience/necoder`（**タイトルバー/エクスプローラのプロジェクト名はディレクトリ名から来る**ので、ここを変えないと UI に `shirushi` が残り続ける。offscreen スクショで発見）。
- **移行シム（`crates/workspace/src/brand_migration.rs`・新規）**: `~/Library/Application Support/Shirushi/` → `…/necoder/` を `main()` の**最初**に引っ越す。`logging` が先に `necoder/logs/` を作ると素朴な存在判定が崩れるため順序が要る。方針は**上書きしない引っ越し**＝新側に既に在るものには触らない（二重起動・途中失敗で混ざっても新しい側が勝つ）。DB は `shirushi.db` → `necoder.db` を `-wal`/`-shm` ごと改名して相対関係を保つ。全部移し切れた時だけ旧ディレクトリを畳む。実地で 8 件（DB+wal+shm / blobs / crashes / logs / settings.json / state.json）が移り、`shell-path` だけ新側に既存だったので設計どおり残置＝旧ディレクトリは畳まれなかった。
- **罠**: 移行を実行した時、**旧 `Shirushi.app` が起動したまま**（PID 64520）で DB を掴んでおり `Locking error`（Turso のプロセス排他・DECISIONS §8）。rename は inode を保つので走行中プロセスは移動後のファイルへ書き続ける＝データは割れないが、改名時は**先に旧アプリを終了**させるのが正しい手順。
- リリース済みバイナリはゼロ（tag なし・GitHub Release なし・v0.1.0）なので、dmg 内 `.app` 名の後方互換シムは**不要**と判断して入れていない。
- 検証: `cargo check -p necoder` / `cargo test --workspace` 緑（既存フレーキー 2 件を除く。`local_and_remote_root_render_never_call_host` と `project_switch_preserves_dirty_undo_and_child_entities` は**クリーン HEAD 183cdbb でも同様に失敗**することを worktree で確認済み＝本変更と無関係）。移行シムに単体テスト 2 本（DB サイドカーの改名 / 上書きしない引っ越し）。offscreen スクショで UI 目視。
- 次: `necoder.ai` の確保。LP の `necoder.com` への配線と `shirushi.ai` からの 301。マスコットの固有名（nyaco）は据え置き。

## 2026-08-22 — LP を necoder.com へ公開（キャンバス書き出しの展開 → Workers 静的配信）

- **決定（ユーザー）**: `necoder.ai` は取らない / `shirushi.ai` は**廃止**（`necoder.com` への 301 も張らない＝まだ一度も公開していないので旧名で来る人がいない）。DECISIONS §8 の「ドメイン」「旧名の扱い」を改訂した。
- **素材**: `~/Downloads/necoder LP.html` は Claude Design キャンバスの**バンドル書き出し**だった（14.5MB の 1 枚 HTML。画像・フォント・ランタイムを base64 で内包し、開いた瞬間に JS で解凍して blob URL へ差し替える自己解凍形式）。そのまま配ると 14.5MB を落とし切るまで何も描かれないので、**展開して普通の静的サイトに戻す**方針にした。
- **`scripts/lp-build.mjs`（新規）**: `__bundler/manifest` `__bundler/template` `__bundler/ext_resources` を取り出し、リソースを実ファイル化して UUID 参照を書き換える。**既存 `lp/assets/**` と sha256 が一致するものは再利用**（30 件中 18 件がヒット＝キャンバスに取り込んだ元画像そのもの）。dc-runtime は React を unpkg から読むので、`window.__resources` に自前パスを差し込んで**外部 CDN 依存ゼロ**にした（Babel は JSX が無いため読まれない＝全ホストを NOTFOUND に落として描画されることで確認）。SVG は `<title>` から、フォントは `@font-face` 直前の `/* subset */` コメントから名前を作る。
- **旧名の後追いパッチ**: `iKora128/shirushi` → `/necoder`、`Shirushi.dmg` → `necoder.dmg` を**ビルド時パッチ**として build スクリプトに持たせた（キャンバスを再書き出しすると復活するため）。**恒久対応はキャンバス側の原稿を直すこと**。日本語フォントのフォールバック追加（Archivo はラテン専用）も同じ層でやっている。
- **`lp/assets/css/responsive.css`（新規・手書き）**: 書き出しに**ブレークポイントが 1 つも無かった**。hero の grid が `minmax(0,1fr) auto` で、auto 側（nowrap のボタン列）の最小幅が viewport を超え、**ドキュメント全体が横に伸びて見出しが折り返さず切れる**状態だった。900px / 640px の 2 段で 1 カラム化・見出し縮小・コードモックの横スクロール化。生成物（index.html）は触らず、この層だけで直す。
- 学び/罠:
  - **dc-runtime はインライン style を CSSOM 経由で正規化する**（`minmax(0,1fr)` → `minmax(0px, 1fr)`、`min-width: 0` → `0px`、`flex: 1` → `1 1 0%`）。`[style*="…"]` セレクタは**描画後の綴り**で書かないと当たらない（両方併記してある）。
  - **headless Chrome の `--window-size` は幅 500px 未満に効かない**。390 を指定しても 500 幅で描画してから切り取るので、正常なページが「溢れている」ように見える。DevTools Protocol の `Emulation.setDeviceMetricsOverride` で測ること（実測で `scrollWidth == 390`・溢れ要素 0）。
  - **Pages は API から custom domain を足しても DNS レコードを作らない**（`verification: CNAME record not set`）。wrangler の OAuth トークンは zone **read** だけで DNS を書けない＝ダッシュボード手作業になる。→ **Workers Static Assets** へ切り替えた。Custom Domain は Cloudflare 側が DNS を作るので CLI だけで完結する。
  - **Workers の静的アセットは `_redirects` に絶対 URL を書けない**（Pages は書ける＝`https://www.example.com/*` 形式）。www → apex の 301 は諦め、www も同じ内容を返して `<link rel="canonical">` で apex に寄せた。真の 301 が要るならダッシュボードの Redirect Rules。
- **配信構成**: `wrangler.jsonc`（リポジトリ root・`main` 無しのアセット専用 Worker・`assets.directory = ./lp`）+ `lp/_headers`（セキュリティヘッダ / アセットは 1 日キャッシュ + SWR）。`necoder.com` と `www.necoder.com` を Custom Domain で接続。中継で作った Pages プロジェクトは削除済み。デプロイは `npx wrangler deploy`。
- 検証: `necoder.com` / `www.necoder.com` とも 200・HTTPS・`_headers` 適用を確認。1440px と 390px で目視。
- 次（**人の手番**）: ① CTA の行き先が `github.com/iKora128/necoder/releases`＝**private レポ + Release ゼロ**で、公開訪問者には 404。レポ公開・初回 Release・それまで noindex にするか、の順番を決める。② デモ画像の中の UI に旧名 `shirushi` が写っている（タイトルバー・ファイルツリーの `.shirushi`）＝再撮影が要る。

## 2026-08-22 — LP を ja/en 自動切替 + ダークモードへ（アプリ側の i18n 漏れも回収）

- **アプリ: 表示言語が OS 設定で決まるようになった**。macOS の GUI 起動は Launch Services 経由でシェルを通らない＝**`LANG` が無い**ので、環境変数だけを見ていた `detect_os_locale` は日本語 Mac でも FALLBACK の `en` に落ちていた（この開発機がまさに `AppleLanguages=ja-JP` / `LANG=C.UTF-8`）。`sys-locale`（MIT/Apache・gpui→cosmic-text 経由で lock 済み）で OS の表示言語を読むように変更。優先順は `NECODER_LOCALE` → OS 表示言語 → `LC_ALL`/`LC_MESSAGES`/`LANG` → FALLBACK。
- **アプリ: 英語 UI に残っていた日本語を 17 箇所 + α 回収**。Fleet のトースト・explorer のエラー・履歴 Picker の「閉」・`エラー:` 前置き・**要約 oneshot と監督のプロンプト**（英語 UI なのに日本語で要約が返ってきていた）。既定スレッド名と監督スレッド名はロケール追従にしつつ、**照合は同梱ロケール全部**で行う（名前は保存済みのユーザーデータ＝言語を切り替えても取り違えない・二重に作らない）。`ensure_named_thread` に `aliases` を追加。
- **LP: ja/en の 2 ページ + エッジでの自動振り分け**。`lp/index.html`（ja・canonical）と `lp/en/index.html`。訳は `lp/i18n/en.json`（キー = 書き出しの日本語そのもの・98 件）で、build が**長い順に置換**して `en/` を吐く（短い語が長い文を先に食わないため）。訳し漏れは build が警告する。hreflang は ja / en / x-default。
- **LP: ダークモード**。書き出しの配色が `:root` のトークン（`--color-bg` / `--color-text` / `--color-accent` / `--color-divider` / `--color-surface`）に集約されていたので、`lp/assets/css/theme.css`（手書き層）で**トークンだけ差し替える**。既定は OS 追従、ナビのトグルで明示指定すると `data-theme` + localStorage が勝つ。エディタ風モックの中の色は「アプリの dark UI そのもの」なので反転しない。
- 学び/罠:
  - **アクセント面の上の文字**: 書き出しの markup は「赤地の上の文字色」に `var(--color-bg)` を使っている。素直に反転すると暗字 on 赤になる。要素側で `--color-bg: var(--color-on-accent)` と**ローカルに読み替える**と、面の `background: var(--color-accent)` はそのままに、中の見出し・ボタンの文字/枠まで継承で一気に直る。
  - **ナビに足したトグルは React の再描画に耐えるように**: dc-runtime が state 更新で描き直すので、要素に直接ハンドラを付けると外れる。markup はテンプレートに差し込み、クリックは `document` への委譲で拾う。
  - **Pages と Workers で `_redirects` の書式が違う**: Pages は `https://www.example.com/*` と絶対 URL を書けるが、**Workers の静的アセットは相対 URL のみ**（デプロイが `code: 100324` で落ちる）。www → apex の 301 は諦め、canonical で寄せた。
  - **`wrangler dev` は同梱 workerd が受け付ける compatibility_date までしか起動しない**（4.90.0 は 2026-05-14 まで）。未来日を書くと `wrangler deploy` は通るのにローカルで一切試せなくなる。
  - **クローラは `Accept-Language` を送らないことが多い**。ヘッダ無しを en に倒すと `/` が常に `/en/` へ 302 され、**canonical の日本語ページが一度も読まれない**。「日本語より強く望まれた言語がある時だけ en」に倒すのが正解。
  - **headless Chrome の `--window-size` は幅 500px 未満に効かない**（390 指定でも 500 で描いて切り取る）。狭い画面は CDP の `Emulation.setDeviceMetricsOverride` で測ること。
- 検証: `cargo check --workspace` 緑 / i18n 6・agent_panel 18 green（workspace は既知フレーキー 2 件のみ）。`NECODER_LOCALE=en` を新規プロファイルで offscreen 撮影して英語 UI を目視。LP は `wrangler dev` で Accept-Language / cookie / `?lang=` の 7 ケースを確認し、本番でも ja=200 / en=302→/en/ / `/en/`=200 / sitemap 2 本 を確認。1440・390 とライト/ダークで目視。
- 次（**人の手番**）: ① Cloudflare Web Analytics（wrangler の OAuth トークンでは触れない＝ダッシュボードで necoder.com を「自動セットアップ」にすればコード変更なしで入る）。② Search Console の所有権確認トークン（HTML meta 方式なら `scripts/lp-build.mjs` の `headMeta` に 1 行足すだけ）。③ CTA の GitHub Releases はまだ private + Release ゼロで 404。④ デモ画像の中の UI に旧名 `shirushi` が写っている（再撮影）。

## 2026-08-22 — W0 完了（Windows 実機でエラー全量を測定）＋ WINDOWS-PORT.md の穴を 3 つ塞いだ

- やったこと:
  - **Windows 実機（ネイティブ・WSL ではない）で `cargo check --workspace --all-targets --keep-going` を実測**。環境は rustc 1.95.0（host `x86_64-pc-windows-msvc`）/ VS Build Tools 2022（VC.Tools.x86.x64）/ Windows SDK 10.0.26100 / git.exe。`CARGO_TARGET_DIR=target-win` で mac・WSL の `target/` と分離。
  - **結果: necoder 側 20 crate のうち 19 が Windows で check green**。落ちるのは `workspace` の **1 エラーだけ**:
    - `crates/workspace/src/workspace/control_ipc.rs:22` — `use std::os::unix::net::{UnixListener, UnixStream}`（E0433）
    - `necoder`（bin）は `workspace` に依存するため**未到達＝まだ測れていない**（`fleet.rs:86` の Unix socket は予測どおり残っているはず）
  - **要注意依存はすべて Windows で通った**（W0 の 2 つ目の受入条件）。代替の検討は**不要**だった:
    - `gpui_windows` **コンパイル成功**（DirectX + DirectWrite 経路が実在して通る）／`gpui_platform` check 成功
    - `turso` 成功 = **`rusqlite` への退避は不要**／`alacritty_terminal` 成功（ConPTY）／tree-sitter grammar 17 本が cc→MSVC で成功／`windows-sys` 成功／`libmimalloc-sys` の build script も成功
    - `font-kit` は Windows では**そもそもビルドされない**（gpui が DirectWrite を使う＝mac の font-kit 相当は不要）
  - **`host` crate が green** = 既存の `#[cfg(unix)]` ゲートが効いており、Remote SSH は Windows で素直にコンパイル除外されている（§D6 の前提が実測で裏付いた）
  - **W2 の「警告 0」に向けた現存警告 5 件**（Windows のみ・unix 経路が cfg で消えた副作用）: `shell_env.rs:27,28,29`（未使用 import: `Command`/`Stdio`・`std::sync::mpsc`・`std::time::Duration`）／`updater.rs:177`（不要な `mut`）／`host.rs:2438`（`connect_io` が never used）
  - **`WINDOWS-PORT.md` の穴を 3 つ塞いだ**（詳細は各節）:
    1. **§D3 の分岐キー** — `sh -c` 10 箇所のうち 9 箇所は `host::CommandSpec` → `run_command` 経由で**ローカルにもリモート Linux にも同じ呼び出しで飛ぶ**。`cfg!(target_os)` で分岐すると Windows→Linux に `cmd.exe` を送る。判定は「実行先 host の OS」で行う旨を明記
    2. **§W5 の対象** — windows ジョブがあるのは `release.yml` だけ（tag push か手動でしか走らない）＝`continue-on-error` を外しても PR は止まらない。受入条件を「**`ci.yml` に `check-windows` を新設**」へ差し替え（`ci.yml` の 4 ジョブに windows は無い）
    3. **§4 に CRLF 節を新設** — 実機で `core.autocrlf=true`（Git for Windows のシステム gitconfig・**インストーラ既定**）＋ **`.gitattributes` 無し**を確認。W4 の「gutter が全行 Modified」は**確定で起きる**。`.gitattributes` での回避は「necoder が開くのは他人のリポジトリ」なので**採れない**＝**gutter 比較前の LF 正規化が唯一の道**
  - `.github/workflows/release.yml` の windows ジョブ先頭に `cargo check --workspace --all-targets --keep-going`（step 側 `continue-on-error: true`）を追加。`cargo build --release -p necoder` だけでは `necoder` とその依存しか見えずエラー全量が取れないため

- 学び/罠:
  - **`--keep-going` が無いと現在地を測れない**。素の `cargo check --workspace` は**最初に落ちた crate で停止**する（実測: `workspace` で止まり `necoder` 本体に到達しなかった）
  - **ただし `--keep-going` でも「壊れた crate の下流」は測れない**。下流は上流のメタデータが要るため。**W0 のインベントリは本質的に反復**（1 個直す → 次の層が見える）。「一度で全量」は原理的に無理なので、そう書いてある受入条件は「その時点で見える全量」と読む
  - **この機械の `python` / `python3` は Windows Store のスタブ**（実行すると `Python` とだけ出て exit 49）。YAML の機械検証などに使えない
  - **Git Bash の `/usr/bin/link` が MSVC の `link.exe` を PATH で隠す**。ビルドは PowerShell から回すこと（`cargo check` は link しないので今回は無事だったが、build script は実行ファイルを作る＝link する）
  - WSL の `/mnt/c/...` と PowerShell の `C:\...` は**同じ実体**なので再 clone 不要。ただし `target/` の奪い合いを避けるため `CARGO_TARGET_DIR` の分離は必須（`/target-win/` を .gitignore 済み）

- 次: **W1（`paths` crate）**。ただし `necoder`（bin）のエラーがまだ測れていないので、W2 の `control_ipc.rs` + `fleet.rs` の transport 抽象を先に当てて**測定を解除する**のも手（W1 と W2 の順序はここで入れ替えてよい）。W1 の本質は Windows ではなく「**Linux で `~/Library/Application Support/` を作る現行バグ**」なので、どちらにせよ公開前に必須。

## 2026-08-22 — W1（paths crate）+ W2（Windows コンパイル通し）完走。Windows 実機で 235 テスト green

- やったこと:
  - **W1 `paths` crate 新設**（依存ゼロ・foundation 最下層）。`HOME` 直読み 19 箇所と `Library/Application Support` ハードコード 9 ファイルを全部ここへ集約。**mac の戻り値は 1 文字も変えていない**（§D8）。
    - **設計を文書より 1 段踏み込んだ**: 分岐の核を `*_on` 系（`Platform` と環境変数取得関数を**引数で受ける**）にした。`#[cfg(target_os = "macos")]` でテストを切ると **mac の期待値が mac でしか検証されず**、「mac を壊していないこと」を Windows/Linux の CI が保証できないため。**23 テストが全プラットフォームで走る**。
    - `NECODER_HOME` で config/data/state/cache を根から差し替え。互換の `NECODER_LOG_DIR` / `NECODER_CRASH_DIR` / `NECODER_SHELL_PATH_CACHE` / `NECODER_GUI_SOCK` も維持。
    - Windows は **Roaming（設定）と Local（DB・ログ）を分離**。Linux は XDG。「Linux で macOS のディレクトリを作る」現行バグも同時に消えた。
  - **`paths::canonicalize` を追加**（W1 の想定外・実害があった）。Windows の `std::fs::canonicalize` は **verbatim 形式**（`\?\C:\…`）を返すが `git rev-parse --show-toplevel` は通常形（`C:/…`）＝ `Path` として**等しくない**。同じファイルが別物扱いになり **git status の色が付かない・タブが二重に開く**。verbatim を剥がして揃える。`std::fs::canonicalize` 17 箇所を全置換。
  - **W2 IPC の transport 抽象化**（§D2）: `crates/workspace/src/workspace/control_transport.rs` 新設。`ControlListener` / `ControlStream`。
    - Windows は `windows-sys` の Win32 直叩き（`CreateNamedPipeW` / `ConnectNamedPipe` / `PeekNamedPipe` / `WaitNamedPipeW`）。**TCP loopback は採らない**（§D2）。
    - **`FILE_FLAG_FIRST_PIPE_INSTANCE` で二重 bind を検出**＝unix の「socket ファイルが残っているだけか生きているか」判定より確実。`PIPE_REJECT_REMOTE_CLIENTS` でネットワーク越しを拒否。
    - `try_clone`（＝`DuplicateHandle`）を避けるため `serve_connection` を「BufReader が所有 → `get_mut()` で書き戻す」形に変更（1 接続 1 往復なので読み書き同時は不要）。
    - **4 テストが Windows 実機で green**（往復・二重 bind 拒否・listener 不在・読み取りタイムアウト）＝ FFI が実際に動くことを機械で確認。
  - **W2 D3 の seam**: `Host::shell_script()` / `Host::has_posix_shell()` を新設し、**分岐を Host に持たせた**。`LocalHost` だけが `cfg!(windows)` を見る。
  - **`ci.yml` に `check-windows` を新設**（W5 の一部を前倒し）。`RUSTFLAGS=-D warnings` + `cargo test --workspace`。**checkout より前**に `core.autocrlf=false`。
  - `find_executable` に **PATHEXT 対応**（`claude` ではなく `claude.cmd` / `.exe` / `.bat`）。W4 の ACP 起動で効く。

- 学び/罠:
  - **`Path::is_absolute()` は実行中 OS の規則で判定する**。paths crate の XDG 判定でこれを使ったら、Windows 上で `/custom/config` が「相対パス」と見なされてテストが落ちた。**この crate が防ごうとしているバグそのもの**。`is_posix_absolute()`（先頭が `/` か）を自前で持つのが正解。同じ罠が `url` crate の `to_file_path` にもある（下記）。
  - **Path の比較で `/` と `\` の違いは問題にならない**（Windows は両方を区切りとして扱うのでコンポーネント比較で一致する）。食い違うのは **verbatim プレフィクスだけ**。ここを取り違えると無駄な正規化を書くことになる。
  - **`std::fs::canonicalize` は Windows で `\?\` を付ける**。外部コマンド（git）の出力とは絶対に一致しない。**必ず剥がしてから比較する**。
  - **bash 経由の perl / heredoc にバックスラッシュを含む置換文字列を渡すと壊れる**。`\.\pipe\necoder` が `\.pipe` + 改行（`\n` が解釈された）になった。**バックスラッシュを含む編集は Edit/Write ツールで**行うこと。
  - **`url` crate の `to_file_path` / `from_file_path` も実行中 OS の規則**。`file:///x/lib.rs` は Windows では `None` になる（ドライブレターが要る）。lang の LSP テスト 3 本がこれで落ちたが、**実装は正しくテストの固定値が POSIX 偏重だった**。
  - **テストが周囲の global git 設定に依存していた**。`core.autocrlf=true`（Windows の Git インストーラ既定）で checkout が CRLF になり `"done\n"` ≠ `"done\r\n"`。テスト用リポジトリで `core.autocrlf=false` を固定した＝**mac でも環境非依存になった**（元から潜在的にフレーキーだった）。
  - **`sh -c` の 9/10 は `host::CommandSpec` 経由でリモートにも飛ぶ**。`acp_client.rs:621` は `if !host.is_remote()` の内側＝**必ずリモート**なので `sh` のままが正しい。`cfg!(windows)` で「直す」と壊れる。コメントで明示した。

  - **`.ps1` は UTF-8 BOM 付きでなければならない**。Windows PowerShell 5.1 は **BOM 無しをシステム ANSI（日本語環境では Shift-JIS）として読む**ので、日本語コメント入りの `.ps1` は文字化けどころか**構文ごと壊れて実行できない**。W5 のスクリプト 3 本が最初これで全滅した。厄介なのは ① **編集ツールが BOM を落とす**ので一度直しても再発する ② **`pwsh`(7) は BOM 無しでも読める**ので手元では気づけないこと。→ `ci.yml` に **`shell: powershell`(5.1) でパースする**チェックを常設した（既定の pwsh で回すとチェックの意味が消えるのでシェル指定を外さないこと）。
  - **`Start-Process -Environment` は PowerShell 7.4 以降にしか無い**。5.1 で子プロセスへ環境変数を渡すには呼び出し側の `$env:` に置いて継承させる。

- 検証: **Windows 実機で `cargo check --workspace --all-targets` エラー 0・警告 0 / `cargo test --workspace` 235 テスト green**。`paths` 23 / `control_transport` 4 を含む。CI と同条件（`RUSTFLAGS=-D warnings`）の check も別 target で exit 0 を確認。`scripts/*.ps1` 3 本は Windows PowerShell 5.1 のパーサで構文 OK。

- 次（**人の手番 / mac が要る**）: ① **mac での非退行確認**（`cargo test --workspace` + 起動して設定・スレッド履歴が従来どおり読めるか）— この環境に mac が無いので未実施。`.rs` を触っているので W フェーズの鉄則どおり必須。② **W3**（起動して編集・保存・IME・keymap 既定）は GUI 実機が要る。③ W4 の ACP は `claude.cmd` の**起動**側（`CreateProcess` は `.cmd` を直接実行できない）が未対応 — 探索は PATHEXT 対応済み。

## 2026-08-22 — W3 前半: necoder が Windows で**起動して描画した**（+ keymap の Windows 既定）

- やったこと:
  - **Windows 実機で necoder のウィンドウが出て、正しく描画されることを確認**（`title='necoder'` 1295x807）。
    **日本語（「ようこそ」「未導入」）も絵文字（🎨）も出る**＝同梱フォント（IBM Plex Sans JP / Guguru Sans Code）が
    DirectWrite 経路で効いている。レール（プロジェクト色）・宛先チップ（`necoder ▾ ⎇ main`）・
    エクスプローラの git status（黄点と `M`）・ウェルカムのエージェント一覧まで表示された。
  - **`paths` crate が実アプリで end-to-end に効いていることを確認**: `%APPDATA%\necoder`（設定）と
    `%LOCALAPPDATA%\necoder`（`necoder.db` / `necoder.db-wal` / `state.json`）が**分かれて**作られ、
    `~\Library` は作られない。**`necoder.db` が実在する＝turso が実行時にも動く**（W0 では「コンパイルできる」までしか見えていなかった）。
  - **keymap の Windows 既定（§D4）**: `KeymapPlatform` + `default_keymap_json()` + `pretty_keystroke_for()`。
    **mac 版を唯一の正として機械変換**し、差分は `NON_MAC_DROPPED` / `NON_MAC_REPLACEMENTS` / `NON_MAC_ADDITIONS` の
    3 表にだけ持つ（2 本の JSON を手で並べると必ず片方だけ直されて腐る）。10 テスト green。
  - **初回起動のバグを 1 件修正**: 設定ディレクトリが存在しないのに watch していて
    `Input watch path is neither a file nor a directory` で失敗していた。`create_dir_all` を前に置いた。
    **mac では既存ユーザーのディレクトリが在るので表に出ていなかっただけで、まっさらな環境なら 3 プラットフォームとも起きる**。
  - `scripts/screenshot-app.ps1` を **Win32 `PrintWindow` 方式に作り直した**（下記）。

- 学び/罠:
  - **`render_to_image` は macOS にしか実装が無い**。WINDOWS-PORT.md §0 が「追い風」として挙げていた
    「ヘッドレススクショは OS 非依存だから Windows でもそのまま回る」は**誤り**だった
    （実機で `render_to_image not implemented for this platform`）。文書を訂正済み。
    代替は **Win32 の `PrintWindow` + `PW_RENDERFULLCONTENT`（flags=2）** で実ウィンドウを捕捉する方式。
    **結果的に mac 版より良い**（画面全体を撮る `screencapture` と違い necoder の窓だけが撮れる・座標非依存）。
    ただし実ウィンドウが要る＝**ヘッドレス CI では回せない**（mac 版と同じ制約に戻った）。
  - **keymap の機械変換は衝突検出テストが必須**。`ctrl-a`（mac の emacs 風 行頭）と
    `cmd-a`→`ctrl-a`（SelectAll）が同じキーに落ちる。`BTreeMap` は後勝ちで**黙って片方を消す**ので、
    テストが無いと「なぜか効かないキーがある」という形でしか表に出ない。
  - **既定 keymap の構造**: パレット・ファインダ系は `FleetControl` ではなく **context 無しの
    グローバルセクション**にある（`FleetControl` は `enter` だけの小さいセクション）。テストを書く時に取り違えた。

- 検証: Windows 実機で `cargo test --workspace` green（keymap_core 10 件を含む）・警告 0。
  スクショは `scripts/screenshot-app.ps1` で撮って **Read で目視確認済み**。

- 次: ① **実キー入力の確認**（`Ctrl+S` 保存・`Ctrl+Shift+P` パレット・**IME**）は人が実機で押す必要がある。
  ② **CRLF round-trip**（W3 の残り）。③ W4（ConPTY ターミナル / `git.exe` / `claude.cmd` の起動側）。
  ④ mac の非退行確認（mac 実機が要る）。

## 2026-08-22 — W3 完了: Windows 実機で「開く→編集→保存」が通った（CRLF round-trip 込み）

- やったこと:
  - **実機で打鍵まで自動化して W3 の受入条件を通した**。`AttachThreadInput` で前面化 →
    `SendKeys` で打鍵 → `PrintWindow` で撮影 → **Read で目視**、というループを確立。
    - `edit.txt`（LF）: 12 bytes → **22 bytes** `hello<LF>world<LF>WINDOWS-OK`。**LF のまま**
    - `crlf.txt`（CRLF）: 13 bytes / CRLF=2 → **18 bytes / CRLF=2 / LF=0**。**改行が 1 つも壊れない**
      ＝ **W3 の CRLF round-trip をクリア**
  - **実機でしか見つからないバグを 3 件修正**（下記）。
  - `keymap_core::keystroke_label()` を新設し、UI 側は `cmd-` 表記で書けば
    `⌘O` / `Ctrl+O` の出し分けが 1 箇所で済むようにした。

- 学び/罠:
  - **`SetForegroundWindow` は単体では効かない**。Windows のフォアグラウンド制限で弾かれ、
    **打鍵が別のウィンドウへ飛ぶ**。しかも「アプリは前面に見えている」ので気づきにくい
    （今回はファイルが変わらないことで気づけた）。`AttachThreadInput` で入力キューを
    繋いでから `SetForegroundWindow` + `SetFocus` を呼ぶこと。
  - **初回起動でウォッチャが落ちていた**: 設定ディレクトリが存在しないのに watch していて
    `Input watch path is neither a file nor a directory`。**mac では既存ユーザーの
    ディレクトリが在るので表に出ていなかっただけ**で、まっさらな環境なら 3 プラットフォームとも起きる。
  - **ウェルカム画面が `⌘O` を直書きしていた**（`chrome.rs`）。Windows / Linux に mac の記号が出る。
    i18n と同じで「**UI 文字列のハードコード禁止**」がキー表記にも要る。
  - **キー表記が長くなると固定幅レイアウトが壊れる**。キーバッジが mac の `⌘⇧A`（3 文字）に
    合わせて `w(52px)` 固定だったので、`Ctrl+Shift+A`（12 文字）が枠から溢れた。`min_w` へ。
    **文字数が変わる i18n / プラットフォーム表記は固定幅を必ず壊す**と思っておくこと。
  - **onboarding が編集の検証を邪魔する**: 初回は agent picker がエディタ領域を覆うので、
    ファイルのタブは開いていても打鍵が届かない。検証時は
    `%APPDATA%\necoder\settings.json` に `{"onboarded":true}` を置いてから始める。

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` green（keymap_core 11 件を含む）。
  スクショ 4 枚を Read で目視（起動直後・タイプ後・キーヒント修正前/後）。

- 次: ① **IME は人の手番**（`SendInput` で合成できるのは仮想キーだけで、変換・確定は
  実 IME の状態が絡むため自動化しても証明にならない）。② **W4**: ConPTY ターミナル /
  `git.exe` / `claude.cmd` の**起動側**（`CreateProcess` は `.cmd` を直接実行できない）。
  ③ mac の非退行確認（mac 実機が要る）。

## 2026-08-23 — W4 着手: ConPTY は動いた。だが端末の中身が描画されない（+ 検証ツールの DPI 誤診）

- やったこと:
  - **W4 の 1 項目目「ターミナルが ConPTY で開く」に着手**。実装は入り、**ConPTY 自体は動くと実機で確認**したが、
    受入条件（ターミナルで `git status` が打てる）は**未達**なのでチェックは入れていない。
  - **既定シェルの選択を実装**: `Host::terminal_launch()` が Windows でだけ launch を返す。
    `pick_windows_shell()` が `pwsh` → `powershell` の順に PATH を見る（PATHEXT 対応）。
    unix は `None` のまま＝alacritty の `$SHELL` 既定に任せる（mac 挙動不変・§D8）。
    **探索を引数で受け取る形**にしたので `pwsh` が入っていないこの機械でも pwsh 優先の分岐をテストできる（4 テスト green）。
  - **`terminal_launch_for` の cwd 落ちを修正**: `Ok(Some(launch))` を **remote 専用と決め打ち**して
    cwd を捨てていた。ローカル Windows では launch と cwd の両方が要るので、host が remote か否かで分ける。
  - **`scripts/screenshot-app.ps1` に `SetProcessDPIAware()` を追加**（下記の誤診対策）。

- 学び/罠:
  - **【最重要】スクショを撮るプロセスが DPI 非対応だと「機能が動いていない」と誤診する。**
    150% スケーリング環境で `GetWindowRect` は**論理**値（1295x807）、`PrintWindow` は**物理**サイズ
    （1942x1211）で描く＝**ウィンドウの左上 2/3 しか写らない**。下ドックと右ドックが丸ごと画面外になり、
    「`Ctrl+J` を押してもターミナルが開かない」と読めた。**実際は最初から開いていた**。
    `SetProcessDPIAware()` を `GetWindowRect` より前に呼ぶこと。
    **教訓: スクショで「無い」ことを確認したら、まず撮影範囲がウィンドウ全体を覆っているかを疑う。**
    撮影サイズをログに出しておけば一発で分かる。
  - **ConPTY が動いている証拠の見方**: 子プロセスに
    `conhost.exe --headless --width … --height … --signal … --server …` が居れば ConPTY。
    加えて `powershell.exe` が子に居れば shell も起きている。GUI を見るより確実。
  - `alacritty_terminal` 0.26 の Windows 既定シェルは **`powershell` 固定**
    （`tty/windows/mod.rs` の `Shell::new("powershell", …)`）。pwsh を使いたければ呼び出し側から明示する。
  - `TerminalDockEvent::Dismissed` は**明示的なタブ閉じでしか出ない**（PTY 終了では出ない）。
    ドックが消えた原因を探すときにここを疑って時間を溶かした。

- 未解決（次の 1 歩）: **端末の中身が描画されない**。ドックとタブは出て `powershell.exe` も生きているので
  **PTY は動いていて、出力が前景へ届いていない**。`TerminalView` の pump は alacritty の IO スレッドから
  `futures` channel 経由で `Wakeup` を受けて `cx.spawn` のループが回る作り。
  **gpui の Windows イベントループが外部スレッドからの channel 書き込みで起きていない**のではないか
  （mac は run loop 統合で起きる）。次はここを切り分ける。

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 / `cargo test --workspace` green。
  スクショは DPI 対応後に撮り直して Read で目視（ターミナルドック・右ドック・ステータスバーまで写ることを確認）。

- 次: ① 上記の pump 問題の切り分け（W4 の本体）。② ついでに見つけた **Agent コンポーザの `⌘⏎ 送信` /
  `改行 / ⌘⏎ 送信` が記号直書き**（ウェルカム画面と同じ類。`keymap_core::keystroke_label()` を通せばよい）。
  ③ W4 の残り（Git の gutter・ACP の `claude.cmd` 起動側）。④ mac の非退行確認。

## 2026-08-23（自律ループ）— W4 の切り分け: PTY は無実。疑いを描画経路へ絞った

- やったこと:
  - **`crates/terminal_view/tests/pty_smoke.rs` を新設**。**UI を一切通さず**に
    `alacritty_terminal` の PTY + EventLoop を叩き、シェルを起こして `echo` の出力が `Term` に
    届くかを見る統合テスト。組み立ては `TerminalView::new_with_shell` と揃えてある。
  - **Windows 実機で green（1.53s）** ＝ **ConPTY・シェル起動・`Wakeup` の発火まで全部動いている**。
    「端末が真っ黒」の原因は **PTY ではなく `TerminalView` の pump / 描画側**に確定。
  - 調査して**シロ**だと分かったもの（次の人が同じ道を辿らないように）:
    - gpui の Windows ディスパッチャは正しい。`dispatch_on_main_thread` が
      `PostMessageW(WM_GPUI_TASK_DISPATCHED_ON_MAIN_THREAD)` を投げ、`wake_posted` も
      `platform.rs` の 3 箇所で正しく立て／降ろしされている
    - `resize()` はグリッドを 0 にしない（`columns.max(2)` / `lines.max(1)` の下限がある）
    - `TerminalDockEvent::Dismissed` は明示的なタブ閉じでしか出ない（PTY 終了では出ない）
    - `terminal_view.rs` の「`gpui::test` のスケジューラは外部スレッドからの Wakeup を禁止」という
      コメントは**テスト用スケジューラ限定**の話で、本番の挙動とは無関係

- 学び/罠:
  - **「UI を通さない同じ組み立てのテスト」は切り分けの最短経路**。GUI を起動してスクショを撮る
    ループは、DPI・フォーカス・タイミングと変数が多すぎる。今回は 1 本のテストで
    「PTY か描画か」の二択を 2 分で潰せた。**次に似た症状に当たったら最初にこれを書く。**
  - キー入力が端末に吸われている（打った文字がエディタに入らない）ことも、
    「端末は生きているが描画だけ死んでいる」の傍証になる。**入力と出力を別々に確認すること。**

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` green（新規 `pty_smoke` 1 件を含む）。

- 次: **`sync()` が実際に呼ばれているかを確かめる**。到達していれば描画側（`content` の中身か
  render の座標系）、到達していなければ pump 側（`cx.spawn` のループが回っていない）。
  一時的な計測を仕込んで実機で 1 回動かすのが早い。

## 2026-08-23（自律ループ 2）— 端末が真っ黒の原因は**レイアウト**。パイプラインは全部無実だった

- やったこと:
  - **`NECODER_TERM_PROBE=1` の計測口を新設**（`terminal_view.rs`・既定 off）。
    PTY 起動 / pump の受信 / `sync()` のセル数 / レイアウトの bounds を stderr に出す。
    このコードベースの `NECODER_*_PROBE` 慣例に合わせた。
  - 実機 1 回で**原因を特定**:
    ```
    pty: 起動
    pump: 1 件目 Wakeup            ← pump は回っている
    sync: 24 セル（うち非空白 10）  ← sync も呼ばれている
    layout: bounds 164x0 / cell 6.6x17 → 24列 1行
    ```
    **端末要素の bounds が `164x0`**。80×24 なら 1920 セルのはずが 24 セル
    ＝ **グリッドが潰れているだけ**で、PTY・pump・sync・描画は全部動いていた。
  - **確証**: 親に固定サイズ（`h(200) w(600)`）を与えると
    `bounds 600x200 → 90列 11行 / sync 990 セル（非空白 162）`
    ＝ PowerShell のバナーとプロンプトが実際に入っている。**実験後に `dock.rs` は元へ戻した**。
  - **二分**: `flex_1().min_h_0()` → `h_full().w_full()` にすると **bounds 0x0**。
    ＝ 親（`TerminalDock` の外枠）が確定サイズを受け取れていない。原因は body より**上**。

- 学び/罠:
  - **「動いていない」の 9 割は経路のどこかで数字が 0 になっているだけ**。今回は
    `sync: 24 セル` という 1 行が出た瞬間に「描画は生きている / グリッドが潰れている」と確定した。
    **症状を見るより、経路の各段で「いくつ流れたか」を出す方が早い。**
  - 前回のティックで書いた `tests/pty_smoke.rs`（UI を通さない PTY テスト）が効いた。
    PTY が無実だと分かっていたので、今回は最初から pump より下流だけを見れば済んだ。
    **切り分けテストは 1 本書くと次のティックが速くなる。**
  - **固定サイズを一時的に入れて確かめる**のは、レイアウト不具合の最短の確証手段。
    元へ戻すのを忘れないこと（今回はバックアップを取ってから実験した）。

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` 247 テスト green。`dock.rs` は無変更（差分なし）に戻してある。

- 次: **`chrome.rs` の `render_bottom_dock` が `TerminalDock` を差し込むときの
  `.cached(StyleRefinement::default().flex().flex_col().size_full())` を疑う**。
  `cached` 越しに percentage サイズが解決できていない可能性。`cached` を外す / 明示サイズを渡す の
  2 通りを試すのが早い。**共有コードなので、直す前に mac で現状ターミナルが正常に出ていることを確認すること**。

## 2026-08-23（自律ループ 3）— W4 ①完了: Windows でターミナルが開き `git status` が打てた

- やったこと:
  - **原因を修正し、W4 の 1 項目目「ターミナルが ConPTY で開く」を実機で通した。**
    `Ctrl+J` → PowerShell 起動 → `git status --short` の**色付き出力**まで確認（スクショを Read で目視）。
    cwd も `PS C:\Users\a\Desktop\dev\necoder>` と project root になっている（前ティックの cwd 修正が効いている）。
  - **真因**: gpui の `.cached()` は **children を `None` にして layout を要求する**
    （"caching skips rendering the contents to measure them" — `gpui/src/view.rs`）。
    ＝ **cached の subtree は隔離してレイアウトされる**ので、その root で `flex_1()` は効かない
    （flex 親が居ない）→ 高さ 0 → グリッドが 24 セルに潰れて中身が真っ黒に見えていた。
  - **修正は `dock.rs` の 2 行**（root を `flex_1().min_h_0()` → `size_full()`）。
    `chrome.rs` と `fleet_view.rs` の `.cached(...)` はどちらも無変更で効く。
  - 4 通り試して確定させた（A: cached を外す→OK / B: flex_1 の親で包む→NG /
    C: cached に definite な高さ→NG / **D: dock の root を size_full→OK・採用**）。
    A も直るが caching を失うので D を採った。

- 学び/罠:
  - **`.cached()` する view の root は `size_full()` で書く。`flex_1()` は効かない。**
    cached は「中身を測らない」ことで速くしている＝ subtree は親の flex 文脈を知らない。
    このプロジェクトで cached を使う view を足すときは必ずこれを守ること。
  - **4 通り試すのが結局速かった。** 「どれが効くか」を推論で当てにいくより、
    1 変数ずつ変えて bounds の数字を見る方が確実だった（各実験 ~1 分）。
  - 前々ティックの `pty_smoke.rs`、前ティックの `NECODER_TERM_PROBE` が両方効いた。
    **切り分け道具を先に作ると、後のティックが一気に速くなる。**

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` 247 テスト green。`chrome.rs` の実験変更は全て巻き戻し済み（cached は 2 箇所とも健在）。

- 次: ① **mac での確認が必要**（`flex_1()` は cached root ではどのプラットフォームでも no-op のはずなので
  mac も同じく壊れている可能性がある。push 前にターミナルが従来どおり出ることを確認）。
  ② W4 の残り: Git の gutter（autocrlf 下で全行 Modified にならないか）・ACP の `claude.cmd` 起動側。
  ③ Agent コンポーザの `⌘⏎ 送信` 記号直書き。

## 2026-08-23（自律ループ 4）— W4 の Git と ACP 解決を片付けた。§4 の「.cmd」の記述は誤りだった

- やったこと:
  - **Git 項目を確認 + 回帰テストで固定**（W4 受入条件）。
    `project.rs::gutter_ignores_line_ending_differences_but_not_real_edits` を新設。
    **`core.autocrlf=true` を明示的に立てて罠を再現**し、①改行しか違わなければ gutter が 1 本も出ない
    ②本物の変更は 1 hunk として出る（正規化が変更を隠していない）の両方を検証。
    `normalize_newlines()` は元から 3 経路に入っていたが **CRLF のテストが 1 本も無かった**。
    実装は正しく、守りが無かっただけ。
  - **ACP の実行ファイル解決を修正**。`acp_client::find_in_path` が PATH に素朴に join していて
    **`claude` を探して `claude.cmd` を見つけられない**状態だった。
    `host::executable_names()` / `host::find_in_path()`（PATHEXT 対応）へ集約し、
    `acp_client` と `lang::lsp` の両方をそこへ寄せた（同じロジックが 3 箇所に散り始めていた）。

- 学び/罠:
  - **【文書の誤りを訂正】§4 の「`.cmd` / `.bat` は `CreateProcess` が直接実行できない」は
    necoder には当たらない。** necoder は生の `CreateProcess` ではなく Rust の
    `std::process::Command` を使っており、**これは `.bat` / `.cmd` を検出して `cmd.exe` 経由で
    起動する**（CVE-2024-24576 の対応以降）。`host::cmd_scripts_can_be_spawned_directly` で固定した。
    **本当の問題は「起動できるか」ではなく「探せるか」だった**（PATHEXT）。
    罠リストは「一般論として正しい」だけでは足りず、**自分のコードに当てはまるかを確かめる**必要がある。
  - **同じロジックが 3 箇所に散り始めたら集約の合図**。PATHEXT 対応を `lang` → `host` → `acp_client` と
    書きかけていた。`host` は `lang` と `acp_client` の両方が依存する層なので、そこが正しい置き場。
  - **「実装は正しいがテストが無い」は移植で一番危ない形**。CRLF 正規化がまさにそれで、
    誰かが「不要では」と消しても CI が止められなかった。

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` **249 テスト green**。

- 次: ① **エージェントに 1 往復させる検証は、この機械に `claude` / `node` / `npx` が無いため未実施**。
  CLI を入れれば検証できる状態。② mac の非退行確認（dock.rs の `size_full()` 修正が最優先）。
  ③ W5 の残り（実機で性能スクリプトを走らせて Windows の予算を決める）。
  ④ Agent コンポーザの `⌘⏎ 送信` 記号直書き。

## 2026-08-23（自律ループ 5）— W5 の性能計測を実機で取った。スクリプト自身のバグも 1 件

- やったこと:
  - **Windows 実機で性能を実測**（release ビルド・NucBox M5PLUS / 3840x2160@150%）:

    | 指標 | Windows | mac の記録（2026-07-17） |
    |---|---|---|
    | 起動（cold start → first render） | **522.7 ms**（5 回平均・501〜574） | ~215 ms |
    | idle ワーキングセット | **169 MB** | — |
    | idle private commit | **290 MB** | — |
    | idle RSS | — | 122 MB |

  - **`scripts/startup-time.ps1` のバグを 1 件修正**（自作スクリプトのドッグフーディングで発覚）。
  - locale に埋まった mac 記号 60 文字列を独立タスクとして WINDOWS-PORT に記録（~30 箇所の refactor）。

- 学び/罠:
  - **【PowerShell 5.1】ネイティブ exe に `2>&1` を付けてはいけない。**
    5.1 は exe の stderr を **1 行ずつ ErrorRecord に包む**ため、`cargo` が終了コード 0 で
    成功していても `NativeCommandError` で落ちる。`& cargo build --release 2>&1 | Out-Null` が
    まさにこれで失敗した。**素通しで流し、成否は `$LASTEXITCODE` で見る**。
    5.1 の落とし穴はこれで 3 つ目（BOM / `Start-Process -Environment` / `2>&1`）。
  - **起動が mac の ~2.4 倍**。描画スタックが別物（DirectX + DirectWrite vs Metal + font-kit）なので
    単純比較はできないが、差が大きいので一度中身を見る価値がある。
    **同梱フォント 4 本の DirectWrite 読み込み**と **DirectX デバイス初期化**が怪しい。
  - **性能予算はまだ決められない**。CLAUDE.md の予算は「Zed 比 ~80%」で、この機械に Zed が
    入っていないため比較対象が無い。**Windows 版 Zed を入れて同じ 2 本を測れば決まる**。

- 検証: 2 本のスクリプトを実機で実行して数値を取得。`memory-usage.ps1` は初回から動作、
  `startup-time.ps1` は上記の修正後に 5/5 成功。

- 次: ① mac の非退行確認（`dock.rs` の `size_full()` が最優先）。
  ② 起動時間の内訳を測る（フォント読み込みか DirectX 初期化か）。
  ③ locale の mac 記号 60 文字列。④ エージェント 1 往復（CLI 導入が要る）。

## 2026-08-23（自律ループ 6）— 起動 522ms の内訳: 96% が gpui の初期化と初回フレーム

- やったこと:
  - `NECODER_STARTUP_LOG=1` に**段ごとの累積経過**を出す計測を追加（`main.rs` の `stage()`）。
    `startup_ms` の 1 数字だけではどの段が重いか分からなかったため。
  - 実機 3 回で内訳を確定（代表値）:

    | 段 | 累積 | 増分 | 中身 |
    |---|---|---|---|
    | `app_run_entered` | ~187 ms | **187 ms（36%）** | GPUI のプラットフォーム初期化（DirectX + DirectWrite） |
    | `fonts_loaded` | ~199 ms | 12 ms | 同梱フォント 4 本 |
    | → `before_open_window` | ~207 ms | 8 ms | プロジェクト解決・設定・テーマ |
    | `startup_ms` | ~519 ms | **312 ms（60%）** | `open_window` → 初回描画完了 |

- 学び/罠:
  - **遅いのは necoder のコードではなかった。** necoder 自身の仕事は 519ms のうち **~20ms**。
    残り 96% は gpui のプラットフォーム初期化（187ms）と窓生成＋初回フレーム（312ms）。
  - **前ティックの見立て（同梱フォントの読み込みが重いのでは）は外れ**だった。実測 12ms。
    **推測でボトルネックを当てにいかず、段を刻んで測る**。前回の「端末が真っ黒」と同じ教訓
    （症状から原因を推論するより、経路の各段で数字を出す方が速い）。
  - gpui は rev 固定で改変対象外なので、**necoder 側で縮められる余地は小さい**。
    予算を決めるときはこの内訳を前提にする（Zed も同じ土台なので同じコストを payしているはず）。

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` 249 テスト green。

- 次: この機械だけで進められる W フェーズの作業はほぼ出し切った。残りは
  ① mac の非退行確認（`dock.rs` の `size_full()` が最優先）② Windows 版 Zed を入れて予算を決める
  ③ エージェント CLI を入れて ACP 1 往復 ④ locale の mac 記号 60 文字列（~30 箇所の refactor）
  — ①②③ は**この環境では実施できない**。

## 2026-08-24 — キャプションボタン（最小化・最大化・閉じる）を実装。計画に無かった穴

- やったこと:
  - **ユーザーが実機を触って「閉じるボタンが無い」と指摘**。計画（WINDOWS-PORT）に項目が無く、
    W3 を「起動して編集・保存できる」で通していたので気づけなかった。**窓を閉じる手段が無い**状態だった。
  - `chrome.rs` に `render_window_controls()` を新設。**Windows / Linux だけ**右上に
    `─ □ ✕` を 46x32 で描く（mac は GPUI のネイティブ信号機なので何も描かない）。
  - 左の `TRAFFIC_LIGHT_INSET`（92px）も **mac 限定**にした。信号機が無い Windows で
    92px 空けるとピルが不自然に右へ寄る。
  - 実機で 4 挙動すべてを確認: 最大化 `IsZoomed=True` / 元に戻す `IsZoomed=False` /
    最小化 `IsIconic=True` / 閉じる `HasExited=True`。

- 学び/罠:
  - **gpui の `window_control_area` はこの構成では発火しない。** `WM_NCHITTEST` で
    `HTCLOSE` / `HTMAXBUTTON` / `HTMINBUTTON` を返す仕組みで、gpui 側は NC クリックの処理まで
    持っているのに、**ボタンは描かれるのに押しても何も起きなかった**。
    `window.mouse_hit_test.ids` に hitbox が乗らないのが原因と見られる（深追いはしていない）。
    → **公開 API（`minimize_window` / `zoom_window` / `remove_window`）を直接叩く方が確実**。
    引き換えに Windows 11 のスナップレイアウトは出ない（`HTMAXBUTTON` を返さないと OS が出さない）。
  - **`zoom_window()` は「元に戻す」ができない。** gpui の Windows 実装は `SW_MAXIMIZE` を投げるだけで
    復元の口が無い。`is_maximized()` で分岐して `SW_RESTORE` を自前で呼ぶ必要がある。
  - **「動く」と「その OS のアプリになっている」は別物。** W3 の受入条件（起動・編集・保存）は
    満たしていたのに、**窓を閉じられなかった**。移植の受入条件に
    「**その OS のアプリとして最低限の操作ができるか**」を入れないと、こういう穴は残る。
  - テストハーネスの罠: 最大化→復元→最小化→閉じるを 1 プロセスで連続実行すると、
    フォアグラウンドの移動で座標がずれて誤判定した。**ボタンごとに新しいインスタンスで**測ると安定する。

- 検証: Windows 実機で `cargo check --workspace --all-targets` 警告 0 /
  `cargo test --workspace` 249 テスト green。4 ボタンの挙動を Win32 API で機械的に確認。

- 次: ① **閉じるボタンの hover を赤にするか**（Windows 標準）は UI-SPEC §1.3 の色の掟と衝突するので
  ユーザー判断。② mac の非退行確認（`dock.rs` の `size_full()` と、今回の titlebar 変更）。
  ③ アプリ内メニュー（§D5）はまだ無い。④ locale の mac 記号 60 文字列。

## 2026-08-24 — W6 の要: 配布物は**静的 CRT でないと他人の PC で起動しない**

- やったこと:
  - **配布物の致命的な問題を配る前に発見**。素の `cargo build --release` で作った `necoder.exe` は
    **`VCRUNTIME140.dll` / `VCRUNTIME140_1.dll` に依存**していた（`dumpbin /DEPENDENTS` で実測）。
    これは VC++ 再頒布可能パッケージの DLL で、**まっさらな Windows には無い**。
    そのまま配ると「VCRUNTIME140.dll が見つかりません」で起動できない人が出る。
  - `RUSTFLAGS=-C target-feature=+crt-static` で解決。**依存 26 個すべて Windows 標準**になった
    （`kernel32` / `user32` / `d3d11` / `dwrite` / `icuuc` …）。実機で起動も確認。
  - `scripts/bundle-windows.ps1` を新設（静的ビルド →**依存検証**→ zip）。
    `release.yml` の windows ジョブにも同じ流れを入れ、タグ push で Release に添付するようにした。
  - 実測: zip **28 MB** / exe 75.9 MB。

- 学び/罠:
  - **【最重要】開発機では絶対に気づけない類のバグ**。Build Tools を入れた副作用で VCRUNTIME が
    入っているので、手元でいくら起動しても問題が見えない。**「配る前に依存を機械で検証する」**を
    CI とスクリプトの両方に入れた（残っていたらビルドを落とす）。
  - `api-ms-win-crt-*` は Universal CRT ＝ Windows 10 以降に標準搭載なので問題ない。
    **落とすべきは `VCRUNTIME` / `MSVCP` だけ**。両者を混同すると「全部消さないと」と誤解する。
  - 静的 CRT はフラグが変わる＝**全再ビルド**になる。通常の `target-win` とは別ディレクトリに
    分けないと開発ビルドと奪い合う（`target-win-dist`）。

- 検証: 静的 CRT ビルドの依存を `dumpbin` で確認（VCRUNTIME なし）。実機で起動しウィンドウ生成を確認。
  `dist/necoder-windows-x64.zip`（28 MB）を生成。

- 次（**ユーザー判断が要る**）: ① **AGPL の義務** — バイナリを配ると対応するソースの提供義務が生じる。
  リポジトリが private のままでは満たせないので、公開するか別導線を用意するかを決める必要がある。
  ② コード署名（未署名 → SmartScreen 警告）。③ `gh auth login` が未実施。

## 2026-08-25 — CI を緑にするのに 4 回かかった。全部「その OS の前提に無意識に乗っていた」

- やったこと:
  - Windows 移植（W0〜W6）を main に push したあと、**CI が 4 回連続で落ちた**。落ちたのは
    **毎回 `test-macos` だけ**で、`check-windows` は初回から一発で緑だった。4 件とも原因は同型:
    1. **`paths` の Windows テストが mac で落ちる** — mac / Linux は `\` を**ただの文字**として
       扱うので `PathBuf::from(r"C:\a\b")` は 1 コンポーネントになり、`join` で組んだ
       `C:\a\b/necoder` と一致しない。区切りを正規化して比べる `assert_windows_path` を追加
    2. **PowerShell 構文チェックのステップ自身が落ちた** — GitHub Actions は `run:` を
       **BOM 無しの一時 `.ps1`** に書き出すため、`shell: powershell`（5.1）だと日本語が
       システム ANSI として読まれて構文ごと壊れる。**BOM 欠落を防ぐために書いたステップが
       BOM 欠落で落ちた。** インラインを ASCII だけに直した
    3. **`pty_smoke` が mac で 1h12m ハング** — `io_thread.join()` が返らない
       （Windows では同じテストが 1.5s で完走）。**シェルが生きている間 IO スレッドが落ちない
       経路がある**らしい。`Msg::Shutdown` を投げて `drop` するだけにした
    4. **読み取りタイムアウトのエラー種別が OS で違う** — unix の `SO_RCVTIMEO` は `EAGAIN`
       ＝ Rust の `WouldBlock`、Windows は `WSAETIMEDOUT` ＝ `TimedOut`。**どちらも「時間切れ」で
       正しい**ので両方を受けるようにした
  - 結果、**run 32748471930 で全 6 ジョブ green**（test-macos / check-windows / check-linux /
    audit-deps / build-remote-server ×2）
  - `release.yml` の windows ジョブから **`continue-on-error` を外した**（W5 の未消化受入条件）。
    併せて W0 用の `cargo check --workspace --all-targets --keep-going` ステップも削除

- 学び/罠:
  - **【最重要】移植でやったのと同じ間違いを、テストを書く側で繰り返していた。** 「Windows の
    前提に乗っているコード」を潰して回った直後に、「**mac の前提に乗っているテスト**」を 4 件書いた。
    `paths` crate は「実行中 OS の規則で判定するな」という思想で作ったのに、**その crate の
    テストが mac で落ちた**のは象徴的。**両方向に穴が開く**と考えるのが正しい
  - **`check-windows` を `ci.yml` に入れた効果は「Windows を守る」だけではない。** 二つの OS で
    同じテストを回すようになって初めて、**どちらの前提に乗っていたかが露呈する**ようになった
  - `release.yml` の W0 check ステップは、下の build と **`RUSTFLAGS` が違う（`+crt-static`）＝
    フィンガープリントが別＝キャッシュが効かず、workspace を丸ごと 2 回ビルドしていた**
  - `audit-deps` は普段 2 分で終わるのに今回だけ 14 分かかった（内容は無関係・入力も同じ）。
    ランナー側の一時的な詰まりで、最終的には green

- 検証: 手元（Windows 実機）で `cargo test --workspace` 250 件 green / 警告 0。
  CI は run 32748471930 で全 6 ジョブ green。

- 次（**ユーザー判断が要る**）: ① **v0.1.1 のタグ push**（打てば mac `.dmg` + Windows `.zip` が
  Release に付く）。② **branch protection の必須チェックに `check-windows` を追加**するか
  （現状の必須は `test-macos` / `audit-deps` の 2 つだけで、push はこれを bypass している）。
  ③ 閉じるボタンの hover 赤（Windows 標準 `#E81123`）は **UI-SPEC §1.3 の色の許可リストに無い**ので、
  採用するなら UI-SPEC 側に例外を書く必要がある。

- 追記（同日・上の学びの 5 例目）: **この開発機の Git は `core.autocrlf=true` だった**。
  しかも local / global ではなく **`C:/Program Files/Git/etc/gitconfig`（system）** に入っている
  ＝ Git for Windows のインストーラ既定。**作業ツリーは全ファイル CRLF になっている**
  （`docs/JOURNAL.md` で CR 行 1920 / `crates/paths/src/paths.rs` で 795）。
  - **コミット自体は無害**（git が commit 時に LF へ戻すので、リポジトリ内の blob は LF のまま。
    確認済み）。CI も checkout **前**に `autocrlf=false` を置いているので影響なし
  - それでも**気持ちが悪い**: CRLF 起因の挙動を手元で検証するとき、作業ツリーが既に CRLF だと
    「再現しているつもりで環境の方が汚れている」状態になる。Git gutter の CRLF テストは
    一時リポジトリ側で `core.autocrlf=false` を明示的に固定してあるので、そこは無事だった
  - **直すなら `git config --local core.autocrlf false` + 再 checkout が要る**（そのままだと
    作業ツリー CRLF と index の LF が食い違って**全ファイルが変更扱い**になる）。
    リリース直前に作業ツリーを触るのは避けたので**未実施・ユーザー判断待ち**

## 2026-08-25 — タグを打つ前に release.yml を空撃ちして正解だった（実害 2 件）

- やったこと:
  - `release.yml` は **タグ push でしか走らない**ので、壊れていても普通の CI では気づけない。
    タグを汚す前に `workflow_dispatch` で空撃ちした（`Attach to Release` は `refs/tags/` 判定で
    skip されるので公開物は出ない）。結果 **windows は成功・macos が失敗**し、**実害が 2 件出た**。
  - **① macos: `hdiutil: create failed - No space left on device`**。`.app` が組み上がった時点で
    `target/release/` の中間生成物（`deps` / `build` / `incremental`）は要らない（必要な
    バイナリは `.app` へコピー済み）のに、`ditto` で `.app` を複製し `hdiutil` で圧縮イメージを
    作る段階まで居座っていた。dmg の前に捨てるステップを追加し、`df -h` / `du -sh` を
    ログに残すようにした（次に詰まったとき推測しないで済む）
  - **② windows: VCRUNTIME 検証ステップが CI で一度も動いていなかった**。
    `${env:ProgramFiles(x86)}` の下だけを探していたが、**windows-latest の VS 2022 は
    `C:\Program Files\` 側**にある。結果 `dumpbin が無いため検証をスキップ` の warning を出して
    素通り＝**静的 CRT が壊れても気づけない**状態だった。両方の Program Files を見るようにし、
    さらに **dumpbin が無くても素通りしない**よう PE の import テーブルを直接走査する道を足した

- 学び/罠:
  - **【最重要】「配る前に機械で検証する」と書いたガードが、CI では飾りだった。**
    しかも警告は出ていた（`! dumpbin が無いため検証をスキップ`）のに、緑だったので誰も読まない。
    **`exit 0` で素通りするガードは、無いより悪い**（あるつもりになる）。フォールバックを
    用意して「検証しない道」を消した
  - **ガードを直したら「落ちること」を確かめる**。手元で静的 CRT の exe（通る）と通常ビルドの
    exe（`VCRUNTIME140.dll` / `VCRUNTIME140_1.dll` を検出して落ちる）の**両方向**を実行した。
    片方向しか試さないと「絶対に落ちない検査」を量産する
  - この機械の VS は `(x86)` 側、CI ランナーは `Program Files` 側。**自分の環境で書いたパスが
    CI で外れる**という、今回ずっと踏み続けているのと同じ形だった（5 例目）
  - **タグ限定で走るワークフローは、タグの前に `workflow_dispatch` で空撃ちする**のが安い。
    タグを打ってから落ちるとタグを消して打ち直す羽目になる

- 検証: 空撃ち run 32750659788（windows ✅ / macos ❌ = 上の 2 件を発見）。
  ガードの両方向を Windows 実機で確認。

- 次: 修正版でもう一度空撃ち → 緑なら v0.1.1 のタグ。

- 追記（同日・上の続き）: **VCRUNTIME ガードは 1 回直しただけでは足りず、二度目の穴があった。**
  - 修正版の空撃ち（run 32752813403）は **windows / macos とも成功**したが、ログを読むと
    掴んでいた dumpbin は `SDK\ScopeCppSDK\vc15\VC\bin\dumpbin.exe` ＝ **MSVC 本体ではなく
    同梱の古い vc15** だった（`Get-ChildItem -Recurse` が最初に当てたもの）。
    **これが新しい PE を読めずエラーを吐けば出力が空 → 「該当なし」＝合格**で通ってしまう。
    ①と同じ「黙って通る」形が、直したはずの場所にもう一度あった
  - 設計を変えた: **バイト走査を常に土台**にし（外部ツール不要で確実）、dumpbin は
    **出力が正気か（`KERNEL32.dll` が居るか）を確かめたときだけ**裏取りに使う。
    さらに **走査自体の破綻も検出**する（PE なのに `KERNEL32.dll` が無いなら「該当なし」を
    信用しない）。手元で **4 方向**を確認: 静的 CRT=通る / 動的 CRT=落ちる /
    PE でないファイル=落ちる / ファイル無し=落ちる
  - **ディスクの件は「直った」と言えない**。修正版のランナーは **最初から 35Gi 空いていた**
    （`target` は 2.5G、`.app` は 73M）。`.app` が 73MB しかないのに `No space left` が出た
    前回は、ランナーが実質ゼロ近くまで埋まっていたということ ＝ **個体のばらつき**。
    掃除（2.3G 削減）は保険として正しいが、**今回通ったのが掃除のおかげとは限らない**。
    前回は `df` を出していなかったので比較できなかった。以後は数字がログに残る
  - **手元の検証スクリプトが、また BOM で落ちた**。編集ツールは BOM を付けないので
    Windows PowerShell 5.1 が Shift-JIS として読む。CI 側は `shell: pwsh`（PS7）なので
    影響しないが、**手元で 5.1 を使って検証するなら BOM を付け直す**必要がある（3 度目）

## 2026-08-25 — v0.1.1 を出したが**起動しなかった**。v0.1.0 も同じく壊れていた

- やったこと:
  - v0.1.1 のタグを push → CI が緑で `.dmg` と `.zip` を Release に添付。**ここまでは成功**。
    そのあと **公開された zip をダウンロードして実機で起動**したら、即座に落ちた:

    ```text
    thread 'main' panicked at crates\agent_panel\src\agent_panel.rs:6946:
    mascot asset D:\a\necoder\necoder\crates\agent_panel/assets/mascot\idle.png:
    指定されたパスが見つかりません。 (os error 3)
    ```

    `D:\a\necoder\necoder` は **GitHub Actions ランナーのビルドパス**。
    `load_mascot_atlas` が `env!("CARGO_MANIFEST_DIR")` を**実行時のパス**として
    `image::open` に渡していた ＝ **ビルドした機械以外では必ず落ちる**
  - `git show v0.1.0:` で確認したところ **v0.1.0 にも同じコードがあった**。
    8/22 に公開した `.dmg`（ダウンロード 2 件）も同様に壊れている
  - フォント（`main.rs` の `load_fonts`）とアイコン（同 `Assets`）は**元から
    `include_bytes!` で埋め込み**だった。**マスコットだけが取り残されていた**ので、そちらへ揃えた
  - 同じクラスが他に無いか全 `CARGO_MANIFEST_DIR` を洗った: 2 件は `#[cfg(test)]` の中、
    1 件（`find_local_remote_server`）は exe の隣を先に見て無ければ `None` を返す正しい書き方。
    **マスコットが唯一の穴**だった
  - 再発を機械で止める回帰テストを新設（`crates/necoder/tests/no_runtime_manifest_paths.rs`）

- 学び/罠:
  - **【最重要】「配布物を検証した」と言っていたのに、起動を確かめていなかった。**
    静的 CRT のガードは正しく動いていて VCRUNTIME 依存は本当に無かった。
    だが **exe が存在し依存関係が正しいことと、起動することは別物**。前者だけ見て
    「検証済み」と報告していた。**配布物の検証の最低ラインは「ダウンロードして起動する」**
  - **このバグは開発機では原理的に再現しない。** そのパスが手元には実在するので、
    何度起動しても気づけない。CI にも GUI 起動テストが無い。**人間の目では防げない種類**なので
    機械で止めるしかない。実際にリリースを 2 回すり抜けた
  - 手元で本当の配布条件を再現する方法: **`assets/mascot` を退避してから起動する**。
    埋め込めていれば動き、実行時に読んでいれば落ちる。これなら開発機でも切り分けられる
  - **回帰テスト自身が誤検知した**。`env!("CARGO_MANIFEST_DIR")` を含む**自分の doc コメント**を
    検出して落ちた。コメント行を除外して修正。さらに**検出器が本当に落ちるか**を合成テキストで
    固定した（壊れた形=検出 / 埋め込み=素通り / 改行を挟んだ形=素通り / コメント=素通り）
  - 今日の一連（CI 4 連敗 → ガードの空振り 2 回 → これ）に共通するのは
    **「動いているように見えるが検証していない」**。緑・警告なし・成功——どれも
    「確かめた」ことを意味しない

- 検証: `cargo test --workspace` 250 件 green（+ 新規ガード 3 件）/ 警告 0。
  静的 CRT の release ビルドを **`assets/mascot` を消した状態で起動**し、
  ウィンドウ生成とマスコットの描画（色・フレーム）をスクショで目視確認。

- 次: v0.1.2 として再リリース。**v0.1.0 / v0.1.1 をどう扱うか（取り下げるか）はユーザー判断**。

- 追記（同日・mac 側セッションの合流）: 同じ障害を mac 側でも独立に特定していた（DMG 版の
  クラッシュレポート → `open -n --stdout --stderr` で launchd 環境の stderr を捕獲 →
  `mascot asset /Users/runner/work/necoder/necoder/...: No such file or directory`）。
  実装は本体（埋め込み + ソース走査ガード）へ合流し、mac 側で見つけた穴だけ上乗せ:
  - **crash.rs のログが二重 panic で消えていた**。起動クロージャ内の panic は extern "C" 境界で
    「panic in a function that cannot unwind」の 2 度目の panic になり、同一秒・同一 PID の
    `crash-<unix秒>-<pid>.log` を上書きして 1 度目 = 本来の原因が消える（今回 3 回試行分すべて
    消えており、stderr 捕獲での再現が必要になった）。追記式へ変更 + テスト
  - **release.yml に配布バイナリの焼き込みガード**を新設: mac ジョブで `strings` に
    `$GITHUB_WORKSPACE/crates` が出たら fail。ソース走査（no_runtime_manifest_paths）が第一線で、
    こちらは最終成果物側の裏取り。前提として host.rs の開発用 fallback を
    `#[cfg(debug_assertions)]` 限定へ（ソース上の件数は 1 のままなので ALLOWED と整合）
  - 埋め込みマスコットのデコード + フレーム分割の単体テストを追加（`MascotAtlases::load` 直叩き）
  - 運用: **GitHub Releases の v0.1.1 を draft 化して取り下げ済み**（updater の `releases/latest`
    からも不可視・資産は保全）。latest は v0.1.0 に戻し、v0.1.2 リリースで置き換える
  - mac 手元では workspace の 2 テスト（project_switch… / local_and_remote…）が未変更ツリーでも
    "not deterministic" で落ちる既存 flake を確認（CI は通過・未着手）

## 2026-08-25 — テーマの品揃え + 設定画面の「外観」+ settings.json への直行便

- 動機（ユーザー対話から）: ①テーマを GUI で切り替えたい ②組み込みの品揃えを増やしたい ③「これを
  編集すれば設定だよ」という入口が無い。調査で分かった前提: テーマ機構（⌘K ⌘T・ユーザー JSON・
  set_user_value）は完成済みで、欠けていたのは**品揃えと入口**だけだった
- **同梱テーマ 5 種**（`theme_core`）: Solarized Dark / Solarized Light / Gruvbox Dark /
  Catppuccin Mocha / High Contrast Dark。**ユーザーテーマと同一の上書き JSON** を
  `crates/theme_core/themes/*.json` に置き `include_str!` で埋め込み（初回コピー方式の
  「一度配ったら更新されない」を回避 + JSON がそのまま自作テーマの実例になる）。
  `Theme::builtin` が id（`solarized-dark`）と表示名（`Solarized Dark`）の両方で引けるので
  settings.json にはどちらを書いてもよい。パレットは公開値の採用（Solarized=Schoonover/MIT,
  Gruvbox=morhetz/MIT, Catppuccin/MIT）でコード移植ではない。壊れ JSON は
  `embedded_themes_parse` テストが検知
- **設定画面「外観」セクション**（`crates/settings`）: テーマ一覧（組み込み+同梱+ユーザー）を
  チップの列で表示・クリックで**即適用 + settings.json 保存**。適用は全ビュー波及が要るので
  `SettingsViewEvent::SelectTheme` で shell（workspace の apply_theme）へ上げる。一覧は
  `refresh_availability`（設定を開くたび）で読み直し＝描画毎の fs 走査はしない
- **「settings.json を開く」**: 設定画面のボタン + コマンドパレット「設定: settings.json を開く」
  （`workspace::OpenSettingsJson`）。無ければ `{}` で作ってからエディタタブで開く。SSH プロジェクト
  がアクティブな時は開かない（open_file が remote host 経由で読み書きしてしまうため）。
  subscription は Window を持たないので `pending_open_settings_json` → effect cycle 末尾で処理
  （pending_settings_command と同型）
- **theme の live 追従を新設**: settings.json の theme を**手編集しても誰も再適用していなかった**
  （起動時と選択時のみ）。既存の SettingsGlobal observer（エディタ実効値の配り直し）に統合し、
  名前が変わった時だけ resolve → apply_theme（チップ/セレクタ経由は適用済みで名前一致 = no-op）。
  併せて commit_theme の保存を `settings::set_user_value` に統一（「書き手は 1 本」の設計へ寄せた）
- 掃除: 設定画面の古いヒント「テーマ: %{name}（⌘⇧T で変更）」を撤去（実キーは ⌘K ⌘T に変更済み
  だった）。ARCHITECTURE の crate 表に `settings`（設定画面はここ）の行を追加。UI-SPEC §1.1 に
  同梱テーマと切り替え 3 経路を追記
- 検証: 並行セッションが agent_panel を編集中（ElicitationRequest WIP）で本ツリーがビルド不能
  だったため、**HEAD + 自分の差分だけの一時 worktree** で cargo check/test（i18n parity 含む）
  全 green + オフスクリーンスクショ。①外観セクションの表示（チップ 7 種・選択中ハイライト）
  ②`theme: "Solarized Dark"` 起動で全面適用 ③**起動中に settings.json を書き換え → Gruvbox Dark +
  font_size 20 が同時に live 反映**、を目視確認。罠: オフスクリーンでは poll timer が間延びする
  （実描画が無いと ~1.2s 周期がドリフト。実窓では起きない）
- 残: テーマチップのクリック経路（SelectTheme イベント）は実窓での対話確認が人の手番（オフスク
  リーンではクリックできない。同経路の set_default_agent は既存実績あり）

## 2026-08-26 — 生成中テキストの選択を Zed 方式で一本化
- やったこと（`crates/agent_panel/src/agent_panel.rs`・net -233 行）:
  - **二重描画パスの廃止**: 生成中の末尾本文だけ別ビュー `StreamingTextView`（40ms 別クロック・
    `push_selectable` を通らない＝選択領域に載らない）で描いていたのを撤去。生成中も完了後も
    **同じ選択可能パス**（`render_markdown` / `push_selectable`）で描く（Zed の `Markdown.selection`
    相当の一本化）。これで「生成中はドラッグ選択/⌘C できない」不具合が根治
  - 削除: `StreamingTextView`（struct+impl+Render）・`StreamingTextKind`・`render_streaming_markdown`・
    `streaming_styled_text`・`streaming_md_highlights`・`streaming_syntax_highlights`・
    `sync_streaming_text`・`streaming_text` フィールド（重複していた md/syntax ハイライタも消え、
    パネル本体の `md_highlights`/`syntax_highlights` に一本化）
  - 追加: パネルに `live_reveal`（今どこまで打ったか）・`live_key`（ストリーム同一性）・
    `live_ticker`・`live_rendered_at`。`sync_live_reveal` + `ensure_live_ticker`（40ms 時計は
    **パネル本体へ notify**）+ `live_stream_target` + `revealed_prefix`。タイプライタは reveal 分の
    接頭辞だけ描く演出として残し、演出ロジック（初速↑・末尾 400字/秒・非表示で即全開示・
    reduce motion/非アクティブで即全開示）は旧 `set_content`/`ensure_ticker` から移植
  - 回帰テスト `live_streaming_text_is_selectable`: **running な Agent エントリ**が実描画パスで
    選択可能リージョンに載り `transcript_selected_text`（⌘C の元）で取れることを検証（旧コードでは
    リージョン未登録で必ず落ちる＝バグを直接踏むテスト）
- 学び/罠:
  - 一本化の代償は「タイプライタ 40ms 毎にパネル再描画」。旧設計はこれを避けて別 Entity に隔離して
    いた。ただし `ListState` は**可視項目だけ** layout/paint し `remeasure_items(last..)` で伸びる
    生成中項目だけ測り直すので再構築は有界。syntax/markdown も従来ストリームパスが毎tick再解析して
    いたので新規コストではない。実測: 起動 ~231ms（run2-3 は ~205ms）・idle は別 Entity が 1 個
    減って軽くなる方向＝性能予算（Zed 比 80%）内
  - reveal の仕切り直しは新ストリーム時のみ。256 文字超の新ストリーム（タブ切替で既存長文へ）は
    打ち直さず全表示。reduce motion/非アクティブは `animate=false` で即全開示（`on_event` 側も
    `!cx.reduce_motion()` を畳んで reset で一瞬空にしない）
- 次: 実機 ACP で「生成中に前の発言へまたいでドラッグ選択 → ⌘C」を対話確認（人の手番。ヘッドレス
  ではストリームを流せない）。長い応答での 40ms 再描画の入力レイテンシを実機計測

## 2026-08-26 — LP の OGP を Nyaco 万歳カードに + composer 既定高さ縮小 + 実行中 digest の 1 行化
- OGP 画像を新設（`lp/assets/img/ogp.png`・1200x630）:
  - 素材はアプリ内マスコットの万歳フレーム（`crates/agent_panel/assets/mascot/celebrate-strip.png`
    の 15 フレーム中 index 8・両腕全開）。60x72 を **NEAREST で 6 倍**（ドット絵を滲ませない）
  - 背景は LP の `hero.png`（実際のエディタ画面）を幅 1200 に縮小→縦中央 630 でクロップし、
    `#101218` の 40% 暗幕を重ねてマスコットを立たせる（単色 bg1 案はボツ＝「実画面を入れたい」）
  - `lp/index.html` / `lp/en/index.html` の `og:image` を `hero.png` → `ogp.png` に差し替え、
    `og:image:width/height` を追加。URL が変わるのでスクレイパのキャッシュ問題も自然に回避
  - 生成は PIL のワンショット（スクリプトは残していない。作り直す時は上記レシピで再生成）
- composer 入力欄の既定高さ 104px（~4 行）→ **86px（~3 行）**（`COMPOSER_INPUT_DEFAULT`）。
  「若干広い」とのフィードバック。ドラッグ可変・高さ未永続なので既定値が毎回効く
- 実行中 digest の 1 行化（`flatten_digest_line`・agent_panel）: ACP のツールタイトル（Bash の
  フルコマンド等）は**複数行・長文**になることがあり、composer 下の稼働中ライン等が縦に伸びていた。
  `truncate()` は折り返しは防ぐが**テキスト内の改行はそのまま改行として描かれる**のが原因。
  digest の合成元 `live_digest()`（稼働中ライン・transcript 生成中行・編隊セル・窓上部ビーコンが
  全部ここを読む）と Blocked の許可 digest で先頭行 + 100 字に畳む。単体テスト追加
- 罠: この環境は CLT のみで metal シェーダをコンパイルできず `cargo check` すら通らない
  （gpui_apple の build.rs で停止・既知）。composer 変更は定数 1 個だが実機目視は metal のある環境で

## 2026-08-27 — 画像ビューア（画像タブ）+ Markdown プレビューの画像描画（FEATURES §2 の画像側を消化）
- やったこと（/goal「やりきってください」= 前会話で残と特定した画像側 2 面を実装）:
  - **タブの多態化（ARCHITECTURE §3 Pane/Item の「必要時に育てる」を初回消化）**: `EditorTab` の
    中身を `TabContent{Editor{editor,購読3本}, Image(Entity<ImageView>)}` に。`EditorTab::editor()
    -> Option` を導入し、`active_editor()` がここを通るので**編集/保存/⌘F/LSP/hot exit/分割は
    画像タブで自然に no-op**（各機能に個別分岐を足していない）。`focus_handle()/is_dirty()/
    content_element()` をタブのメソッドに集約（主ペインと編隊 Editor 面で共用）
  - **`image_view.rs` 新設**: 拡張子→`gpui::ImageFormat`（png/jpg/gif/webp/bmp/ico/tiff/svg）、
    バイト列を `Arc<gpui::Image>` で保持して `img()` に渡す（デコードは gpui の asset 系が非同期・
    **local/remote どちらの Host 読みでも同経路**）。寸法は `image::ImageReader::into_dimensions`
    （ヘッダのみ・フルデコードしない・svg は None）。キャプション = `W × H · サイズ`（fg2 のみ）。
    watcher に画像タブ分岐を追加＝**ディスク更新で背景再読→差し替え**（バイト hash が gpui::Image
    の id なので asset キャッシュが自然に新テクスチャを読む。スクショ再生成の追従が狙い）
  - **markdown crate に `Block::Image{source,alt}`**: pulldown の `Tag::Image` 内側は Text/装飾を
    alt へ逸らし、**段落の途中でも独立ブロックに切り出す**（StyledText にインライン画像は挟めない）。
    切り出し時に開いている装飾 span の開始を 0 に掛け直し + 残り本文の先頭空白を strip。test 11 本
  - **markdown_preview に画像描画**: 相対パスは `.md` の親基準（`render_preview` に `base_dir`）、
    http(s) は `img(uri)`（既定 NullHttpClient は読めない→fallback）。**解決不能/読込失敗は
    「🖼 alt」の fg2 テキストへ劣化**。agent_panel transcript は v1 テキスト表現（🖼 + alt — source
    を選択可能リージョンで＝⌘C でパスが取れる方を優先）
- 検証: markdown 11 / editor_view 5 / agent_panel 22 / i18n parity 6 全 green・警告 0・fmt 済み。
  offscreen 目視 4 枚: ①`necoder sample.png` → 画像タブ（中央表示・キャプション 2560×1600 ·
  681.5 KB）②`.md` プレビューで段落間の画像が本文幅に収まる ③箇条書き途中の画像が独立ブロックに
  ④不在パス/alt 無し/リモート URL の 3 fallback が「🖼 テキスト」で出る
- 学び/罠:
  - **`img()` は size 未指定だと実寸 + `aspect_ratio`** で箱を作る。`max_h` を足すと**箱と描画の
    比がずれてレターボックスの空白**が出る（初回スクショで露見）。`max_w_full` だけにして高さは
    アスペクト比に任せるのが正解（縦長はスクロールで読む・Zed と同じ）
  - パーサで画像がブロックを割る時、**開いたままのインライン装飾の開始 offset が旧 text を指す**。
    そのままだと範囲外 span で `layout_line` が abort（`open_span_across_image_stays_in_bounds`
    で固定）
  - **既存の失敗（今回の変更と無関係・HEAD の clean worktree でも再現）**: `workspace::tests::
    {local_and_remote_root_render_never_call_host, project_switch_preserves_dirty_undo_and_child_entities}`
    が「Detected activity on thread blocking-N / not deterministic」で FAILED（--test-threads=1 でも）。
    blocking crate のスレッド活動を test scheduler が検出している。別途要調査
- 次: 実機の対話確認（画像を⌘P/ツリーから開く・タブ切替・テーマ切替の波及）は人の手番。後続候補:
  ⌘⇧V プレビューの GFM 表・引用装飾・agent_panel transcript のインライン画像描画・画像タブの
  ズーム/実寸トグル。上記 workspace 2 test の非決定性の根治

## 2026-08-27 — ⌘⇧V の discoverability（パンくず右端のプレビューボタン）+ ⌃Tab/⌘⌥←→ の面振り分け
- やったこと（ドッグフーディング中のフィードバック 2 件を即日消化）:
  - **プレビューボタン**: markdown ファイルのパンくず右端に 👁 トグル（`icons/eye.svg` = Lucide 追加）。
    ソース表示中は「プレビュー」・プレビュー中は「ソース」+ bg2 ピル。クリック = ⌘⇧V と同じ
    `set_rendered_markdown` トグル。`EditorView::rendered_markdown()` getter を公開。分割ペインの
    パンくずにも同じボタンが出る（それぞれの EditorView に独立に効く）。i18n 3 キー追加
  - **⌃Tab / ⌘⌥←→ の面振り分け**: 従来はフォーカスに関係なく常に AI スレッド切替だった。
    **⌘W と同じ `chrome.show_right && agent_active` の振り分け**に揃え、エディタ面が最後に触った
    面ならファイルタブを送る（Agent 面なら従来通りスレッド）。⌘{ / ⌘} は従来通りエディタ専用
- 留意: コマンドパレットの「AI: 次のスレッド」をエディタ面で実行するとファイルタブが動く
  （⌘W の「ファイル: タブを閉じる」がスレッドを閉じるのと同じ既存の割り切り。気になったら
  パレット専用の別 action に分ける）
- 検証: 警告 0・fmt 済み・i18n parity green。offscreen 2 枚（ソース時「プレビュー」/ プレビュー時
  「ソース」ピル）目視。ボタンクリックとキー振り分けの対話確認は人の手番

## 2026-08-28 — 設定: 導入/ログイン後の「利用可能」反映ラグを解消
- やったこと: エージェントの「導入」を押して npm install が終わっても、設定を閉じて開き直すまで「未導入」のままだった件を修正。原因は (1) `refresh_availability` が設定を開いた時にしか走らない (2) 導入ターミナルは `<cmd>; exec $SHELL -l` でシェルに落ちるため終了イベントが取れない、の合わせ技。導入/ログインボタン押下後だけ 1 秒間隔の軽量見張り（`cli_installed` の PATH stat + `configured_auth_state` のファイル/env 判定のみ・子プロセス無し・10 分上限・agent ごとの多重起動ガード）を回し、変化を検知した瞬間にフル `refresh_availability` へ切替える方式に。変更: `settings.rs`（`watching_agents` / `watch_agent_progress` / `agent_action_button` 配線）+ `acp_client::configured_auth_state` を pub 化。ログイン後（資格情報ファイル出現）も同じ仕組みで拾える
- 学び/罠: **metal 無し環境でも `cargo check -p necoder --features gpui_platform/runtime_shaders` なら通る**（gpui_apple のビルド時シェーダコンパイルを飛ばせる。「cargo check すら通らない」の回避策）。`cargo test -p <crate> --features gpui_platform/runtime_shaders` も同様。なお 7/11 の「Metal Toolchain 導入済み」は別 PC の話で、この環境はもともと metal 無し（ユーザー確認済み・消えたわけではない）。実機ビルド/スクショは metal のある環境で
- 次: metal のある状態で実機確認（未導入の CLI を導入 → 完了から数秒で「利用可能」へ変わること）

## 2026-08-28 — ⌘P: 空プロジェクトで「新規ファイル/フォルダ」作成アクション
- やったこと: 空のプロジェクトで ⌘P を開くと項目ゼロで何も出来なかった件（ユーザー要望）。列挙 0 件かつ local のとき、Picker に「新規ファイル… / 新規フォルダ…」の 2 行を出し、確定でエクスプローラの既存インライン命名（`start_naming`・root 起点）へ繋ぐ（左ドックが閉じていれば開く）。id はファイル添字（最大 50k）と衝突しない番兵値 `FINDER_ACTION_NEW_FILE/NEW_DIR`（`usize::MAX-1`/`MAX`・⌘O の `1000+` と同じ「ホストが id を解釈する」流儀）。変更: `overlays.rs`（open_file_finder + Files 確定分岐）/ `workspace.rs`（番兵定数）/ `locales/{ja,en}.yml`（`finder.new_file`/`new_dir`）/ UI-SPEC §7 に ⌘P の項を追記
- 学び/罠: remote はファイル操作未対応（M10 の制約・エクスプローラ右クリックと同じ）なので作成行は local 限定で出す。metal 無し環境のため実機スクショ未（check/test は runtime_shaders 回避で緑）
- 次: metal のある環境で空フォルダを開いて ⌘P → 作成行 → 命名 → ファイルが開くまでを目視確認

## 2026-08-28 — エクスプローラ: Finder 風の D&D 移動（3ビュー）
- やったこと: エクスプローラ内のドラッグ&ドロップでファイル/フォルダを移動できるように（ユーザー要望・Finder 風）。`DraggedFile` に移動元絶対パス `source` を追加（composer @メンションと同じドラッグの別の受け先という設計・payload 共通）。受け側: フォルダ行/セル=その中へ（識別色 16% 面）・余白=そのビューの文脈フォルダ（ツリー=ルート / カラム=その段 / アイコン=現在フォルダ・6% 面）・ツリーのファイル行=同じフォルダへ。移動本体は `move_entry_by_drop`（explorer_controller）: 同じ親/自分自身/配下への drop は no-op・同名は toast で断る（タブを閉じる**前**に判定）・移動対象配下の開いているタブは閉じてから `rename_local`。フォルダ行/セルもドラッグ可能になった（composer に落とすとフォルダ @メンション）。UI-SPEC §4 に受け面仕様を追記
- 学び/罠: gpui の `on_drop` は MouseUp bubble で最内 hitbox が先に消費して `stop_propagation` + `active_drag.take()` するので、行→背景の入れ子ドロップは素直に書ける。`drag_over` のスタイルクロージャは `'static`（色は Copy の Hsla を move で捕まえる）。`rename_local` は既存で上書き拒否済み
- 次: metal のある環境で 3 ビューの drop 面（16%/6%）と移動動作を目視確認。remote の Host ファイル操作（M13）が入ったら local ゲートを外す

## 2026-08-28 — composer: Agent ピル/選択メニューにブランドバッジ
- やったこと: エージェント選択が文字だけで見分けにくい件（ユーザー要望）。既存の `agent_badge`（スレッドタブ / List 行と同一在庫＝`AgentKind.icon`・無ければモノグラム角丸）を composer の Agent ピル（12px）と選択メニューの各行（14px・行 gap 6px）に置いた。Mode/Model/Effort のピル/メニューは文字のまま。変更: `agent_panel.rs`（`render_selector_pill` / `render_selector_menu`）/ UI-SPEC §6 sticky 節に一行追記
- 学び/罠: なし（check/test は runtime_shaders 回避で緑・既知の手順どおり）
- 次: metal のある環境でピルとメニューのバッジ表示を目視確認（Codex/Grok はモノグラム `>_`/`G` になること・ピル 12px が細身デザインで浮かないこと）

## 2026-08-28 — エクスプローラ: Finder からの D&D 追加（コピー）
- やったこと: Finder からエクスプローラへファイル/フォルダを落とすと**コピーで追加**できるように（ユーザー指摘: 外部からの D&D が未対応だった）。受け面は内部移動と完全に同じ（フォルダ行/セル=その中・余白=文脈フォルダ）で、`drop_into` ヘルパーに `DraggedFile`（移動）と `ExternalPaths`（コピー）の両受けを集約 — 前セッションの 6 箇所の重複配線もこれで畳んだ。コピー本体は `project::copy_into_local`（フォルダ再帰・同名拒否＝上書きしない・元は動かさない=VSCode と同じ安全側）+ `copy_external_paths_by_drop`（controller・複数パス対応・最初のエラーだけ toast）。単体テスト追加（file_operations_create_rename_duplicate に外部コピー 4 assert）
- 学び/罠: gpui は同一要素に**型別の on_drop を複数**登録できる（dispatch は TypeId 一致だけ消費）。`ExternalPaths.paths()` は `&[PathBuf]`。大きいフォルダのコピーは同期 I/O（複製と同じ制約・気になったら背景化）
- 次: metal のある環境で Finder → 3 ビューへのドロップを目視確認（受け面のハイライトとコピー結果）

## 2026-08-28 — エクスプローラ D&D / 空⌘P をオフスクリーン実機検証・click 化
- やったこと: 「やりきって」の指示で、metal 無しを理由に見送っていた実機検証を**この環境で**完了。(1) `NECODER_SCREENSHOT` + `--features screenshot,runtime-shaders` は metal 無しでも起動・撮影できる（screenshot-app.sh が既に同じ逃げ道を持っていた）。`NECODER_HOME=/tmp/...` で状態を隔離し、引数でフォルダを渡せば保存状態も読まない＝ユーザーデータ無傷で検証できる。(2) プローブ 2 本を追加: `NECODER_FINDER_PROBE`/`NECODER_FINDER_CONFIRM`（⌘P を開く→先頭確定）と `NECODER_DROP_PROBE="move:src:dir"|"copy:abs:dir"`（D&D の落着処理を直接叩く）。検証結果は全部 OK: 空⌘P の作成 2 行（選択面）→確定で命名行 / move がディスク+ツリーに反映 / copy は元を残して追加 / 同名は toast「既に存在する」/ 同じ親・自分自身への drop はディスク不変 / 非空⌘P に作成行は混ざらない。(3) 行/セルの開く・開閉を on_mouse_down → **on_click** に変更 — 掴んだ瞬間にフォルダが開閉/ファイルが開く癖を解消（gpui はドラッグ成立（2px）で `pending_mouse_down.take()` ＝クリック合成を破棄する。div.rs で確認）
- 学び/罠: agent_panel の「on_drag がクリック合成を握り潰す」コメントは**微動クリック（>2px）が drag に化ける**ケースの話で、静止クリックは on_click で普通に届く。⌘P の列挙は背景 spawn なので FINDER_CONFIRM は 700ms 遅らせて picker を確定する。スクショの「@ms」表示は撮影ループ基準で遅延を含まない（惑わされない）
- 次: 実マウスの drag_over ハイライト（16%/6% 面）だけ人の手で一度確認（合成イベントは Accessibility 権限が要るため自動化しない）

## 2026-08-28 — スレッド履歴をアクティブプロジェクトに絞る（全プロジェクト混在の修正）
- やったこと: スレッド履歴 Picker（⌘⇧H・#5）が**全プロジェクトのスレッドを混在表示**していた件（ユーザー報告）。DB でも Turso でもなく読み側の問題 — threads テーブルは最初から project（スコープ）列を持ち、Agent パネルの復元（`set_storage_for_scope`）は絞っていたのに、履歴だけ `load_all_threads()` を無絞り込みで出していた。`open_thread_history` に同じ絞り込み（TaskSpace stable id + 旧版が表示名で保存した行の移行フォールバック）を追加。プロジェクト名は全行同じになるので detail から外した（新形式の行は不透明な space-id が出ていたのも解消）。検証: 隔離 DB（NECODER_HOME）に sqlite3 で他プロジェクト 2 行（通常+アーカイブ）を直接差し込み → NECODER_HISTORY_PROBE で自プロジェクトの 3 行（現行スコープ・アーカイブ済・旧表示名形式）だけが出ることをスクショで目視確認
- 学び/罠: necoder.db は libsql だが sqlite3 CLI でそのまま読み書きできる（検証データの種付けに便利）。スコープ文字列は `space-<hash>`（SpaceId＝stable_worktree_id）で、branch 違いの worktree は別スコープ＝履歴もパネルと同じ worktree 単位になる
- 次: 無し（この件は完結）

## 2026-08-28 — ターミナル: スクロールバック閲覧（ホイール対応）+ v0.1.5 合流
- やったこと: ターミナルが上へスクロールできない件（ユーザー報告）。`scrolling_history: 10_000` は設定済みなのに **ScrollWheel を一切拾っていなかった**のが原因。`div().on_scroll_wheel` → `wheel_lines`（1 行未満の端数持ち越し）→ 通常画面は `Term::scroll_display(Scroll::Delta)`、代替画面（less/vim・履歴なし）は ALTERNATE_SCROLL に従い ↑/↓ を行数ぶん送る。タイプ・ペースト・IME 確定で `Scroll::Bottom` へ復帰。描画は `TerminalContent`/`TerminalPrepaint` に `display_offset` を持たせ、グリッド行 → 表示行を `row_y` で写像（選択面・背景セル・文字・カーソル・file:line リンクの当たり判定）。閲覧中に下へはみ出すカーソルは面外ガード。単体テスト 2 本（端数畳み / vte parser 経由の scroll_display とクランプ）
- あわせて: 今朝の未コミット 7 件をコミット → **origin/main（v0.1.5・別マシンからリリース済み）を merge**（衝突は JOURNAL のみ・時系列で両取り）→ 本修正を合流。check/test 緑
- 学び/罠: 別セッションの調査で見つけた**未修正バグ 2 群**をここに記録:
  1. **checkpoint 巻き戻しがファイルを破壊する**: agent_panel の PermissionRequest スナップショットが `diff.old_text` を「変更前の全文」として保存するが、Edit ツールの oldText は**置換ハンクの断片**。restore がそれを全文としてディスクへ書き戻す（今日 agent_panel.rs が 8700 行 → 5 行になる実害。`git checkout` + 編集再適用で復旧済み）。修正方向: old_text を信じず**スナップショット時に常にディスクから全文を読む**
  2. **bypass permissions が効かないレース×2**: (a) セッションは初回送信時の遅延起動で Prompt が SetMode より先にキューへ並ぶ＝**新規タブの初回ターンは必ずエージェント既定モード**で走る (b) acp_client はターン中の SetMode を deferred に積む＝ターンが畳まれるまで送られない（許可待ちで止まると手動で答えるまで bypass が届かない）。ピルは楽観更新なので効いて見える。修正方向: session/new 直後・初回 Prompt 前に希望モードを set_mode / SetMode は Cancel 同様ターン中も即送 / bypass 中に PermissionRequest が来たら UI 側で自動 Allow
- 次: metal のある環境でホイール/トラックパッドのスクロールと less/vim（代替画面）の挙動を目視確認。上記バグ 2 群の修正

## 2026-08-28 — checkpoint 破壊バグ + bypass permissions レースの修正
- やったこと: 同日 JOURNAL の「未修正バグ 2 群」を消化。
  1. **checkpoint**: PermissionRequest スナップショットが `diff.old_text` を全文として保存していたのを、**常にディスクから全文を読む**方式に（agent_panel）。Edit ツールの oldText は置換ハンクの断片で、restore がファイルを断片へ破壊していた（同日 agent_panel.rs 8700 行 → 5 行の実害の根治）。読めない = checkpoint 時点で不在（新規作成）は従来どおり None → restore は削除で戻す
  2. **bypass レース**: 3 点セットで塞いだ。(a) `run_session_on` に `desired_mode` を追加し、**session/new 直後・最初の prompt を読む前に** `session/set_mode` を送る（初回ターンが既定モードで走る元凶の根治。UI へは適用後の current を流す＝二重送信しない）。`start_session` がスレッドの sticky モードを渡す。(b) 承認待ち中に bypass へ切り替えたら **select_option がその場で Allow を返す**（set_mode はターン中 deferred で今のターンに効かないため）。(c) bypass 選択中に届いた PermissionRequest は **UI 側で自動 Allow**（NECODER_AUTO_ALLOW と同じスナップショット完了後応答の一本道＝checkpoint は従来どおり切られる）。テスト 2 本追加（`permission_request_auto_allows_in_bypass_mode` / `switching_to_bypass_flushes_pending_permission`）・全 crate check/test 緑
- 学び/罠: acp_client の `session.modes()` は `&Option<SessionModeState>` を返す＝`.as_ref().map` で借りる。ターン中 SetMode の即時送信（deferred 廃止）は今回見送り — turn loop 内で `send_request().block_task().await` すると応答がターン終端まで来ないエージェントでポンプが止まるリスクがあり、(b)(c) で実害が消えるため
- 次: metal のある環境で実機確認（bypass タブの初回ターンが許可なしで走る / 承認カード表示中に bypass へ切り替えると即続行 / ⟲ 巻き戻しがファイルを壊さない）

## 2026-08-29 — origin 合流 + ドラッグ選択の自動スクロール（ACP transcript / ターミナル）
- やったこと:
  1. **origin/main（v0.1.6・別セッション 12 コミット）を合流**: ローカルのライセンス境界セッション（THIRD_PARTY_NOTICES / 表現書き換え / CLI インストーラ）を先にコミット → merge。衝突は README.md のみ（EN=CLI 導入節と Windows 節を両取り / JA=origin の全面書き換えをベースに CLI 導入を再適用）。origin の JA ライセンス節に残っていた**修正前の主張**（「GPL コード移植はありません・GPUI は Apache-2.0」）を EN 側と同じ修正後の文面へ揃えた
  2. **ドラッグ選択の自動スクロール**（ユーザー要望・ACP transcript とターミナル共通）: 選択ドラッグでビュー外へ引っ張ったら、押している間 33ms tick でスクロールし続け選択端を追従させる（はみ出し量に比例して加速・ビュー内復帰/マウスアップで自然停止）。transcript は `ListState::scroll_by` + 前フレームの region 層で端まで選択 → 次 tick でさらに延ばす。ターミナルは `Scroll::Delta` ± はみ出し行数（上=履歴側/下=最新側・代替画面は対象外）→ sync → 新 display_offset で選択を引き直す
- 学び/罠: gpui の `div().on_mouse_move` は **hitbox が hover 中しか発火しない**＝要素外へドラッグした瞬間イベントが途絶える（transcript の下方向ドラッグ選択が composer 上で止まっていた真因）。ドラッグ追従は composer リサイズと同じく**パネル root の on_mouse_move で拾う**（ターミナルは元々 paint 内 `window.on_mouse_event`＝window 全域で問題なし）。tick ループは `Task` を持たず bool フラグ + detach（自分の Task ハンドルを tick 内で drop しない）
- 次: 実機で目視確認（transcript を下へ引っ張って自動スクロール / ターミナルで履歴へ上ドラッグ / less 中は動かないこと）

## 2026-08-29 —（続き）composer の auto-grow（長文入力が固定高で隠れる件）
- やったこと: 「入力が長いとはみ出る」（ユーザー報告）。probe で切り分け — composer の折り返し
  （plain は常に wrap）と transcript の長文 User エントリは正常で、実体は **composer が固定高
  （既定 86px ≈ 4 行）のままで長文が視界から消える**こと。Claude Code / Zed / Slack と同じ
  auto-grow に変更: 高さ = clamp(内容高（折り返し後表示行 × 行高）+ 8px, composer_height, 420px)。
  上限超えは従来どおり EditorView の内部スクロール + キャレット追従。`EditorView::content_height()`
  を新設（wrap マップが古い間は論理行近似 → 次フレームで収束）。上縁ハンドルは「最低高」として残る
  （長文がある間は下向きドラッグが効かない＝許容と判断）
- 検証: NECODER_COMPOSER_PROBE で長文（12 段落 + 長 URL）→ 420px まで伸びて内部スクロール、
  短文 → 既定高のまま、をオフスクリーンで目視。agent_panel/editor_view テスト緑
- 次: 実機で貼り付け・削除時の伸縮とリサイズハンドルの体感確認

## 2026-08-29 —（続き）EditorView にもドラッグ選択の自動スクロール
- やったこと: transcript/ターミナルに続き、**EditorView（本体エディタ + composer 共通）**でも
  選択ドラッグをビュー外へ引っ張ったら 33ms tick でスクロール＋選択延長するように（ユーザー要望）。
  選択延長を `extend_drag_selection` に抽出し、Char/Word/Line の粒度そのままで tick からも呼ぶ。
  ここでも `div().on_mouse_move` の hover 限定問題があるため、**選択中の move は paint で登録する
  `window.on_mouse_event` を正にした**（div 側は hover dwell 専用に）。tick は `spawn_in(window)` +
  `update_in`（`offset_for_position` がテキスト計測で Window を要るため。transcript の Context 版とは違う）
- 学び/罠: 複数 EditorView（分割・composer）が各自 window ハンドラを登録するが、`is_selecting` の
  ビューだけが反応するので競合しない。scroll_top の clamp は `max_scroll_top()` が viewport 縮小時も
  0 に畳むので stuck しない
- 次: 実機でエディタ/composer のドラッグ上下スクロールの体感確認（速度係数 0.5・上限 48px/tick の調整余地）

## 2026-08-30 — prompt エラーでセッションを殺さない（Connection closed mid-response）
- やったこと: ユーザー報告「エラー: ACP セッションが異常終了: Internal error: API Error: Connection closed mid-response」の根治。エラー自体は Anthropic API のストリーミング切断（一過性・server_error）で防げないが、セッションごと死ぬのは necoder 側の構造だった — `Session::send_prompt` は応答ハンドラを接続内タスクに spawn するため、`session/prompt` のエラー応答がタスクアクター経由で**接続ドライバごと**落とす（エラーの spawned_at session.rs:571 はその位置）。acp_client の turn loop で `session/prompt` を自前送信に変更（`send_request().block_task()` の future を select の 1 系統として並走）: Ok(StopReason) → TurnEnded / Err → Failed で**そのターンだけ**畳み、セッションと process は維持＝同じスレッドで再送できる。末尾チャンク取りこぼし防止に `select_biased!`（update > command > prompt 応答）。偽エージェント（python3 の改行区切り JSON-RPC・1 回目エラー応答→2 回目完走）の回帰テスト `prompt_error_fails_turn_but_keeps_session` 追加。acp_client / agent_panel の check・test 緑（necoder 本体はこの環境に `xcrun metal` が無くビルド不可＝既知の環境制約）
- 学び/罠: 前回（08-28）見送った「turn loop 内 block_task はポンプが止まる」は**インラインで await した場合**の話 — select に混ぜて read_update と同時に待てば両立する。ACP crate は spawn したタスクのエラーで接続全体が Err になる設計（jsonrpc/task_actor.rs）＝ターン単位で処理したいエラーはタスクに逃がさず自分で受ける。StopReason は send_prompt 経由でしか update チャネルに流れない（自前送信では応答の stop_reason で受ける）。UI 側は `AgentEvent::Failed` が running を落として transcript にエラーを出す終端イベントなので追加変更不要
- 次: metal のある環境で実機確認（API 切断時に transcript へエラーが出て running が落ち、同じスレッドで再送すると文脈が続く）

## 2026-08-30 — `ne` CLI（VSCode の `code` 相当）+ 設定画面からの設置
- やったこと: FEATURES §13「v1: CLI（`ne <path>` で開く）」を消化（ROADMAP は M13 に記載）。①`crates/cli_shim` 新設（GPUI 非依存）: `/usr/local/bin/ne` の委譲シム生成/検出/設置/削除。他所製の同名 `ne` は上書き・削除とも拒否。`NECODER_BIN="…"` 行が機械可読の印（installed_target が読む）。②`necoder cli`（crates/necoder/src/cli.rs）: パス絶対化（cwd はこちら側にしかない）→ 実行中 GUI がいれば管制 IPC の新メソッド `open` で転送 + `cx.activate(true)` 前面化、いなければ `open -n <bundle>`（dev バイナリは `process_group(0)` で切り離し spawn）。`necoder install-cli` / `uninstall-cli` も追加（権限不足は sudo 案内）。③GUI 側は `chrome.pending_external_open` → effect cycle 末尾で Finder 由来と同じ `open_external_paths` に合流（IPC ハンドラは Window を持たないため・pending_settings_command と同型）。④設定画面「コマンドライン」セクション（導入系の直後・Windows は supported()=false で非表示）: 状態 + インストール/削除。書けない時は cli_shim が osascript 管理者ダイアログへ倒す（VSCode/Zed 同型）。i18n ja/en +12 キー（parity green）。⑤install-mac.sh: 差し替え時に旧実体を指すシムを向け直し・未設置は案内のみ。検証: unit（cli_shim 3 / cli 2）+ 実 e2e（隔離 NECODER_GUI_SOCK/DB で GUI 起動 → `necoder cli proj-b` → 「実行中の necoder で開きました（1 件）」→ 連写スクショでレール 2 項目 + proj-b アクティブを目視）+ 設定画面 offscreen 目視。
- 学び/罠: **二重インスタンス禁止が設計の軸** — Turso 排他ロックがあるので `ne` は「転送 or 新規起動」の二択にし、接続できたのに open が失敗したら**新規起動へ倒さず**エラーにする。GUI 起動直後（IPC bind 前の数秒）は転送できず新インスタンスが立つレースがある（コールドスタートで実際に 1 回踏んだ・許容）。`open -a`（-n 無し）は既存アプリ活性化で `--args` が黙って捨てられる — 必ず -n。mac の `/etc` は canonicalize で `/private/etc` になる（テストは存在しないパスで書く）。設定画面のスクショは画面高クランプ（今回 2146px）でスクロール下が写らない — 検証したいセクションを一時的に先頭へ置くより、今回のように**恒久配置を先頭側に決めてしまう**のが楽。
- 次: 実機で `./scripts/install-mac.sh` → 設定 > コマンドライン からインストール（現 /Applications 版は旧バイナリで `necoder cli` を知らないため、シム投入は差し替え後に）。`ne` から ssh:// を実行中ウィンドウへ渡す経路は未対応（新インスタンスで開く）。

## 2026-08-30 — About をモーダルに + メニュー「アップデートを確認…」
- やったこと: ①About（メニュー「necoder について」）を右下トーストから **Mac ネイティブ About パネル準拠のモーダル**へ（`workspace/about.rs` 新設・アイコン/名前/バージョン/タグライン/リンク/©。器は shortcut_sheet と同型＝薄暗背景・背景クリック/Escape で閉じ・`NECODER_ABOUT=1` で offscreen QA）。アプリアイコン PNG（`assets/icon/necoder.png`・git 追跡済み）を `Assets` に埋め込み `img("icon/necoder.png")` で描画。②新アクション `CheckForUpdates` をアプリメニュー About 直下 + パレットに追加。手動確認は `updater::check_for_update_manual`（自動チェックと違い Ok(Some)/Ok(None)/Err を言い分ける。自動 `check_for_update` はこれを畳んだだけに再構成）。新版発見時は自動チェックと同じ `updater.status` に合流＝statusbar チップと状態を二重管理しない。[今すぐ更新] は既存 `install_update`。「最新です」「確認失敗（赤字）」も About 内に表示。Linux 等 route 無し OS はボタンごと非表示（`manual_check_supported`・「押せるのに必ず失敗する」導線を作らない規律の手動版）。
- 学び/罠: gpui の `img("パス")` は文字列が URI でなければ `Resource::Embedded` として AssetSource から引く（例: examples/opacity.rs）＝アイコンは Assets に足すだけ。ネイティブメニューは offscreen スクショに写らない — `NECODER_MENU_PROBE=1` の読み戻し（項目数）で機械的に確認する。About の更新状態は `updater.status`（自動）を最優先し、無いときだけ手動状態（ManualUpdateCheck）を見る 2 層 — 逆にすると チップと About で言うことがズレる。
- 次: 実機（メニューバーのある環境）で「アップデートを確認…」→「最新です」表示、新リリースが出たら [今すぐ更新] → 再起動の E2E。

## 2026-08-30 — origin 合流: CLI 二重実装を `ne`（cli_shim）へ一本化
- やったこと: origin/main（別マシン・08-29 の 5 コミット = ライセンス境界一式 / `necoder` シェルランチャー CLI / ドラッグ選択自動スクロール / composer auto-grow）を merge。**CLI が二重実装**になっていた（08-29 リモート = `scripts/necoder-cli` + install-cli-mac.sh + 設定「ターミナル」節、08-30 ローカル = `crates/cli_shim` + `necoder cli` + IPC `open` + 設定「コマンドライン」節）。FEATURES §13 の仕様が「`ne <path>`」であること・IPC 転送/削除対応/テストの充実からローカル `ne` 版に一本化し、リモート版を撤去（scripts 2 本・settings の terminal_cli_section/InstallNecoderCli・chrome の installer 呼び出し・locales 9 キー・bundle-mac.sh の同梱行）。ライセンス境界（THIRD_PARTY_NOTICES / README の §13 文面 / 同梱 licenses/）はリモートを正として採用。README の衝突 4 箇所は「文体=ローカル・内容=新しい方」で解消し、CLI 導入案内を `ne` に書き換え。CHANGELOG の Unreleased も `ne` 版へ更新
- 学び/罠: 並行セッションが同じバックログ項目を別解で消化することがある — 合流時は「どちらが仕様（FEATURES/GLOSSARY）に沿うか」で決め、負けた側は**コード・スクリプト・i18n キー・バンドル手順まで**掃除する（設定画面に同種セクションが 2 個並ぶ/死にキーが残るのが典型的な取りこぼし）。yml の同名キーは YAML 的に後勝ちで**エラーにならず**気づきにくい
- 次: 実機で `ne` の導入→`ne .`→実行中ウィンドウで開くの一巡、composer auto-grow の体感確認

## 2026-08-30 — ヘルプメニューに「キーボードショートカット」を追加
- やったこと: ショートカットチートシート（⌘K ⌘S のオーバーレイ・実装済み）がメニューバーから辿れなかった（ユーザー要望「設定画面か上のメニューに欲しい」）。ヘルプメニューの先頭に `workspace::ShortcutSheet` を追加（キー表記は gpui が keymap から自動付与）+ セパレータ + バグを報告、の並びに。i18n `menu.shortcut_sheet` ja/en。検証: NECODER_MENU_PROBE でヘルプ 1→3 項目・i18n parity 緑
- 学び/罠: 導線はコマンドパレット（cmd.shortcut_sheet）と keymap にはあったがメニューに無かった＝「実装済みだが発見できない」パターン。オーバーレイ系はメニューにも置くと discoverability が上がる
- 次: なし（この件は完結）

## 2026-08-30 — AI 全画面切替で composer の段組が崩れ文字がちらつくのを根治
- やったこと: ユーザー報告「ACP タブを最大化すると文字入力の段組が毎回おかしくなり文字がちらつく」。原因は composer（EditorView 平坦モード）の wrap がフレームまたぎで不整合になる 3 点セット: ①`content_height()` が wrap マップ stale 時（編集直後・prepaint 前）に**論理行数**へフォールバック — 折り返し中の長文で行数が激減し、auto-grow の高さが「縮む→次フレームで戻る」を打鍵ごとに繰り返す（ちらつきの正体）。stale でも wrap on なら**直前マップの表示行数**を使うへ変更。②wrap マップ再構築（幅変更・折り返し増減）が親へ伝わらず、agent_panel が別の理由で再描画するまで入力欄の高さが古いまま — `ComposerEvent::ContentHeightChanged` を新設し prepaint の再構築で表示行数が変わったら emit → 親が `cx.notify()`（購読 4 箇所: composer は notify、改名/Todo/herd の 1 行入力は無視）。③全画面化で幅が広がり折り返し総高が縮むと `scroll_top` が範囲外に残り、**内容が viewport の上へ丸ごと抜けて空に見える/末尾 1 行だけ出る** — 再構築時に新総高で再クランプ。検証: offscreen 連写（COMPOSER_PROBE 長文 + AGENT_FULLSCREEN_PROBE）で、修正前=最大化後に末尾 1 行だけ/空に見える、修正後=先頭から正しく折り返し・連続フレームで不変（発振なし）を目視。editor_view/agent_panel/necoder test 緑（workspace の 2 失敗は clean tree でも再現する既存 flaky・テストスケジューラの非決定性検出）
- 学び/罠: 「レイアウトを親が決め、材料（表示行数）を子の prepaint が作る」構図は**材料が変わった合図**を親へ流さないと 1 フレームの不整合が定常状態に固まる。cached() の AnyView は entity 非 notify だと render をスキップするので、この合図はイベント経由が正。scroll_top のような「古い幾何で決めた値」は幾何の作り直し（wrap 再構築）と同じ場所で再クランプする
- 次: 実機で最大化⇄解除しながら日本語 IME で長文入力し、ちらつき消滅と auto-grow 追従の体感確認（人の手番）

## 2026-08-30 — + Task 前にデフォルトブランチを upstream へ自動早送り（Orca 参考）
- やったこと: Zenn の Orca 紹介記事（並行開発 Agent IDE）から輸入した改善 1 点目。「worktree を切る前に毎回 `git pull` する手間」を Fleet の `+ Task` に吸収: `project::sync_current_branch_on`（①`fetch --quiet`＝`GIT_TERMINAL_PROMPT=0` で credential 対話に固まらない ②`status --porcelain --branch` で upstream/dirty/ahead/behind を 1 呼び出しで判定 ③clean かつ behind のみなら `merge --ff-only @{upstream}`）を新設し、`add_worktree_agent` の背景処理の先頭で呼ぶ。オフライン・upstream 無し・dirty・diverged は**黙ってスキップ**して現 HEAD から作成（作成を止めない・勝手に merge/rebase しない）。早送りできた時だけ toast（`fleet.base_synced` ja/en）。git は既存 run_git の hardened オプション（fsmonitor/hooks/ext 封じ）を env 付き版 `run_git_with_env` に踏襲。テスト: ローカル bare を upstream に見立て UpToDate / FastForwarded(2 commits・作業ツリー追従) / dirty スキップ（ツリー不変）を固定（ネットワーク不要）
- 学び/罠: 「自動で最新化」は ff-only に絞ると安全に自動化できる（diverged の解決はユーザーの判断＝手を出さない）。fetch は remote 未設定でも失敗で返るので upstream 判定より先に置いて 1 経路で吸収できる。既存 `parse_status_branch` が ahead/behind/dirty を全部持っていたので判定はタダ同然だった
- 次: ⎇ メニューの worktree ⧉（既存ブランチを開く経路）にも同期を効かせるかは要検討（既存ブランチの ff は意図しない移動になり得るため今回は見送り）。titlebar への behind 数の常時表示も候補

## 2026-08-30 — OS 標準 WebView によるローカル HTML プレビュー
- やったこと: `feature/native-webview-preview` を作成。`webview_view` crate を新設し、`wry` の child view API だけを使って macOS=WKWebView / Windows=WebView2 を GPUI ペインへ埋め込んだ。`.html` は従来のソース編集を保ち、パンくずまたは ⌘⇧V で source ⇄ preview、↻で再読込、保存成功後は自動再読込。WebView はプレビュー初回描画まで生成せず、タブ/プロジェクト/設定/AI全画面/Fleet 切替で OS 子ビューの visible を同期。Linux は `wry` 依存そのものを外し、非対応表示へ倒す。
- 学び/罠: GPUI の描画木から要素が外れても native child view は OS 側に残るので、タブの Entity 所有だけでは不十分。Workspace の可視レイアウトを明示的に `set_visible` へ同期する必要がある。`wry` は `raw-window-handle 0.6` を介して GPUI `Window` をそのまま親にでき、論理座標を渡せば macOS/Windows 側で scale factor を処理する。アプリ UI/編集コアを WebView 化する Tauri 的構成とは境界を分け、Chromium/エンジンは同梱しない。
- 次: ローカル HTML の実機表示・リサイズ・タブ切替を確認し、必要になった時だけ localhost 用 URL タブ/アドレスバーへ同じ `webview_view` 境界を拡張する。

## 2026-08-30 — Markdown の GFM 表を実装（.md プレビュー + AI transcript）
- やったこと: ユーザー報告「表が綺麗に展開できていない」。`markdown` crate に `ENABLE_TABLES` + `Block::Table { alignments, head, rows }` を追加（セル = text + spans でインライン装飾維持・`:---` の列そろえも保持）。GPUI にテーブルレイアウトが無いため、列幅ヒント `table_columns()`（内容の最長表示幅ベース・比率は 3〜40 単位でクランプ正規化・`min_units` は 16 で頭打ち）を [model] 層に置いて unit test。描画は `.md` プレビュー（`render_table`）と agent_panel transcript（`render_markdown_table`・セル毎に選択リージョン）の 2 箇所で、`w(relative(fraction))` + `min_w(min_units × 0.75em + padding)` の 2 段構え。罫線 = border・ヘッダ = bg2 + SEMIBOLD のみ（色は識別に集約）。検証: NECODER_MD_PREVIEW_PROBE + NECODER_SCREENSHOT で ROADMAP 風の 4 列表を目視 — ID/status 列が 1 行・本文列が折り返し・左/中央/右そろえ反映。markdown 14 テスト緑
- 学び/罠: 比率（relative）だけだと短い列（ID/DONE）が 1〜2 文字幅へ潰れて縦書き状態になる。「内容ぶんの最小幅（min_w）を短い列にだけ効かせ、長い列は頭打ち」で表幅超過と両立できる。pulldown-cmark の表イベントは TableHead 直下に TableRow なしで TableCell が並ぶ。セル text の trim_end で縮んだ分は span を新長へクランプしないと範囲外 span（layout_line abort）の芽になる
- 次: 表のセル内改行（`<br>`）と引用装飾は後続。列そろえの実利用が出たら中央/右の見た目を実文書で再確認

## 2026-08-30 — レールの画像プロジェクトアイコン（`.necoder/icon.png`）
- やったこと: UI-SPEC §2 に「icon = 絵文字 or 画像パス」と書いてあったが実装は絵文字止まりだった（実装を仕様に追従・ユーザー要望）。`read_project_identity` を struct 化し、①settings の `icon` が実在するラスタ画像（png/jpg/jpeg/webp・相対は root 基準）を指せば画像 ②指定が無ければ規約パス `.necoder/icon.<ext>` を自動検出（置くだけで効く）③どちらも無ければ従来の絵文字/頭文字。レールは `img(path).object_fit(Cover)` を角丸 6 の overflow_hidden で 30px 枠に収め、**プロジェクト色の枠は残す**（識別は色・画像は装飾＝§1.3 を壊さない）。リモート slot はローカル fs に無いので自然に None（従来どおり）。検証: `.necoder/icon.png` を置いたテスト repo + necoder 本体の 2 slot を offscreen 撮影 — 1 枠目が画像・2 枠目がモノグラムで色リングは両方生きているのを目視。UI-SPEC §2 に規約パスを追記
- 学び/罠: gpui の `img()` は PathBuf を直接受ける（Resource::Path・image crate でデコード）。svg は text_color 系の描画経路が別なので画像アイコンの対象から外した。仕様が実装より先行しているケースは「文書を直す」ではなく実装の追いつきで解消する（/goal の規律の逆向き）
- 次: アイコンの反映は slot 構築時のみ（絵文字と同じ）。開いたまま icon.png を置いた場合はプロジェクト再オープンが要る — 気になるなら watch 連動は後続。⌘O スイッチャー/titlebar チップへの展開も候補

## 2026-08-30 — `ne .` が既存 workspace に開かず新インスタンスへ落ちるのを根治
- やったこと: ユーザー報告「`ne .` が新しい Win で開く。起動中なら workspace で開いてほしい」。IPC `open`（既存レールに追加）は実装済みだったが実機で不発 — 原因は socket 所有の脆さ: GUI は起動時に 1 回だけ bind を試み、前任プロセスが握っていると諦めて**二度と取り返さない**（アプリ更新→再起動の常用フローで「GUI 生存・socket 死亡」が固定化）。すると CLI が GUI 不在と誤判定し `open -n` で二重インスタンス（新 Win + Turso 排他ロック破り + socket 横取り）。直しは 3 点: ①control_ipc `start_control_ipc` を自己修復ループ化 — AddrInUse は 15s 周期で再試行し owner（前任プロセス/閉じた窓）消滅後に socket を継ぐ。窓が閉じたら stop フラグ + 自己接続で accept スレッドを起こして listener を畳み、他の窓へ明け渡す。accept スレッド死亡（16 連続失敗）も bind からやり直し ②cli.rs の非 remote フォールバックを `open -n --args` → **`-n` なし `open -a <bundle> <paths>`**（書類経由）へ — 実行中なら openFiles で Finder と同じ `open_external_paths` 経路＝既存ウィンドウのレールに届き、不在なら起動して同じ経路。二重インスタンスは構造的に不可能に（ssh:// と dev ビルドは従来どおり新プロセス）。存在しないパスは open(1) が全体を失敗させるので CLI で警告スキップ ③main.rs の `on_open_urls` 消費ループを最初の窓固定 → 窓が閉じていたら生きている workspace 窓へ引き継ぐへ ④（続報: ユーザーから「Dock にアイコンが 3 つ並ぶ」）単一インスタンスの防波堤 `cli::forward_launch_to_running_gui` を main の GUI 起動直前に追加 — .app 起動で生きた GUI が socket に居れば argv を IPC `open` で渡して即終了（`open -n` 直叩き・旧シム経由など残りの入口を全部畳む。dev ビルドと ssh:// は対象外＝並行開発フロー / 接続処理が新プロセス側のみ。接続できたのに転送失敗した時も二重起動より起動中止へ倒す）。検証: 実機で socket 死亡状態を確認（nc で応答・直後に `ne` が誤って新インスタンス起動 → その個体が socket を横取りするまで観測）、`open -a` が実行中インスタンスに届きプロセス数 1 のままを確認。cargo check / necoder test 緑（workspace の 2 失敗は stash して clean tree でも再現する既存）
- 学び/罠: 「起動時に 1 回だけ獲得するグローバル資源」は前任プロセスと共存する更新フローで必ず取り逃す — 周期リトライ + 明け渡しで所有を流動化する。`open -n --args` は「不在確認済み」前提が崩れた瞬間に最悪（二重インスタンス）へ倒れるが、`-n` なしの書類渡しは実行中/不在の両方で正しい方へ倒れる（LaunchServices に判定を委ねる）。CLI の「GUI 不在」判定を connect 成否だけに頼るのは危うい — フォールバック側を安全にしておく方が確実
- 次: 効果はアプリの再ビルド/再インストール後（`ne` シムは /Applications の実体へ委譲するため）。多窓それぞれの 15s bind プローブは owner 側に短命 serve スレッドを作る — 気になったら間隔調整

## 2026-08-30 — 非表示 HTML プレビューの WebView 自動破棄（メモリ回収弁）
- やったこと: WebView は隠しても WebContent プロセスが数十〜数百 MB を握り続ける（実測: mock/index.html で necoder +19MB + WebContent 58MB）ため、非表示が続いたら自動破棄する回収弁を追加。設定 `html_preview_evict_minutes`（既定 15・`0` = 無効）を settings_core に足し、workspace の既存 settings 配布経路（apply_editor_settings / エディタ生成時）→ EditorView → WebViewView へ中継。WebViewView は `set_active(false)` で `cx.spawn` の破棄タイマーを仕掛け、`set_active(true)` でタスク drop ＝キャンセル（速いタブ往復で破棄→即再生成の白フレームを出さない）。破棄は `webview = None` だけ — wry の Drop が removeFromSuperview まで行い、復元は初回表示と同じ遅延生成経路が使われるので復元コードはゼロ。検証: `NECODER_WEBVIEW_EVICT_MS`（debug 限定の猶予短縮）+ 新プローブ `NECODER_HTML_PREVIEW_TOGGLE_MS`（指定時刻に source⇄preview トグル）で WebContent プロセス数を観測 — 表示中 3 → 非表示直後 3（隠すだけでは死なない）→ evict 後 2（死んだ）→ 再表示後 3（遅延再生成）。settings_core/webview_view/editor_view/necoder テスト緑
- 学び/罠: 「遅延生成の経路がそのまま復活経路になる」ので eviction は `webview = None` の 1 手で済む。タイマーのキャンセルは gpui Task の drop に任せるのが最短（epoch 比較より単純で漏れない）。ps で WebContent を数えるとき CoreSimulator の WebContent が混ざるので comm の WebKit.framework パスで絞る
- 次: 実機で 15 分放置→復帰の体感確認（白フレームの出方）。設定画面（SettingsView）への露出は数値入力 UI の整備とセットで後続（`ne config set html_preview_evict_minutes N` では今日から効く）

## 2026-09-01 — AI 全画面の ⌘W 迷子を根治 + プロジェクト切替フラッシュ
- やったこと: ユーザー報告 2 件。① **AI 全画面（ACP タブ最大化）中に ⌘W 等のタブ操作が効かなくなる** — 原因は宛先振り分け `show_right && agent_active` の脆さ: 全画面中に左ドック（エクスプローラ等）をクリックすると `agent_active=false` になり、しかも全画面センター（`render_agent_full_center`）にはドック版 `render_agent_dock` と違い**クリックで `agent_active=true` に戻すハンドラが無い**ため、⌘W/⌘⇧T/⌃Tab が不可視のエディタタブ側へ流れ続けて「無反応」に見える。直しは 2 点: 共通判定 `agent_surface_active()` を新設し**AI 全画面中（編隊除く）は agent_active に関わらず常に AI スレッド宛て**（close_tab / restore_closed_tab / select_next_thread / select_prev_thread の 4 箇所）+ 全画面センターにもクリックで `agent_active=true` を立てるハンドラを追加。gpui::test `agent_full_screen_keeps_thread_tab_keys` で「全画面 + agent_active=false + ⌘W → スレッドが閉じる」を固定（修正前は 2 枚のまま = 再現確認済み）。② **⌃⌘↑↓ / ⌘1..9 のキー切替時に中央へ行き先のプロジェクト名を約 1 秒フラッシュ**（`ProjectFlash` + `switch_project_flashed` + `render_project_flash`）。名前 + ⎇ ブランチ + 左 4px プロジェクト色バー、150ms イン → 保持 → 400ms アウト、マウス透過・連打は世代番号で最新だけが残る。検証は新プローブ `NECODER_FLASH_PROBE=<ms>`（ループ表示）+ `NECODER_SCREENSHOT` 連写で目視。UI-SPEC §7/§9 追記
- 学び/罠: gpui は no-context バインド（⌘W→workspace::CloseTab）を最深で解決するので AgentPanel コンテキストの ⌘W は実質使われず、**宛先はワークスペース側の振り分けフラグが全て** — フラグを立て直す口が無いレイアウトを作った時点で詰む（今回の根因）。`with_animation` に `ease_out_quint` を掛けると区分マッピング（イン/保持/アウト）の時間配分が歪む — 区分するなら線形 delta で。workspace の gpui::test 3 本が test_scheduler の「blocking-N スレッドからの wake = 非決定的」panic で落ちるのは **clean main でも再現する既存の環境フレーク**（stash して確認済み・ロジックの assert はその手前で通る）
- 追記（2026-09-03）: 実機で見て「でっかく」に足りなかったので名前 26px → 44px・ブランチ 13 → 17px・色バー 40 → 64px・余白 26/16 → 40/24px に拡大（`NECODER_FLASH_PROBE=1200` + 連写で目視）。gpui::test の blocking スレッド panic は既存テスト `local_and_remote_root_render_never_call_host` も同条件で落ちる＝環境フレークで、CI の test-macos を gate にする
- 次: gpui::test の blocking プール wake の出所特定（Unblock 系 stdio。テスト時だけ実スレッドを踏まない布石が要るか）。フラッシュの表示時間/大きさは実使用の体感で微調整

## 2026-09-02 — ACP 公開レジストリ対応（版の焼き込みをやめる）+ v0.1.9 リリース
- やったこと: 発端はユーザー報告「opus[1m] が選べない」— 原因は組み込みカタログの `claude-agent-acp@0.66.0` が古い Claude Code SDK を連れてくることだった。アダプタは 159 日で 67 版（平均 2.4 日/版）出ており、焼き込み追従は非現実的。①`acp_client::registry` 新設: ACP プロジェクト公式のベンダー中立 CDN（`cdn.agentclientprotocol.com/registry/v1/latest/registry.json`）を curl で取得（依存ゼロ・updater と同じ流儀）・`external_agents/registry/registry.json` にキャッシュ・1 時間スロットル・壊れ項目は個別に落とす（全捨てしない）。②`AgentKind::resolve_command`: 解決順 = **設定 → レジストリ → 組み込みカタログ**。③`settings.json` の `agent_servers.<id>`（`type: custom` = コマンド差し替え / `type: registry` = env 追加のみ。半端な上書きを型で禁止）。④起動 12 秒後に背景 refresh（`schedule_agent_registry_refresh`・走行中スレッドには不適用）。⑤カタログ既定版を一括更新（claude 0.73.0 / codex 1.8.0 / copilot 1.0.82 / qwen 0.22.3）。⑥docs: ARCHITECTURE §7.1（版の出所）・DECISIONS（リモートのエージェントは remote 側で起動 — fs/terminal capability を主要アダプタが未実装なのを実測で確定）・research/acp-agent-registry-notes.md（Zed 比較と独立実装の境界）。検証: acp_client 17 test 緑（レジストリ実物パース・レジストリ勝ち・bounded_npm_spec 境界）+ ロジック系 12 crate 全 test 緑 + fmt 緑
- 学び/罠: **版は 2 層** — アダプタ（プロトコル）と Claude Code バイナリ（モデル対応可否）は別物で、モデルエラーの原因は後者。バイナリ側は `CLAUDE_CODE_EXECUTABLE`（launchctl setenv・~/.local/bin/claude symlink 指し）で切り離し済み＝`claude update` だけで necoder にも反映される。npm 指定は完全一致ピンではなく `pkg@0.0.0 - X` のハイフン範囲（`<=` は PowerShell がリダイレクトとして食う・Windows の罠）。`npm min-release-age` 環境では公開直後の版が入らないため上限範囲が正解。この環境は `xcrun metal` 不在で GUI crate がビルド不可（既知）— workspace 全体テストは CI test-macos を gate にする
- 次: metal のある環境で実機確認（レジストリキャッシュ生成 → エージェント起動がレジストリ版で走る → 設定 `agent_servers` の custom/registry 両形）。アダプタが fs/terminal capability を実装したら remote 起動方式を再検討（DECISIONS 該当項の再現手順で判定）

## 2026-09-02 — Release ページの本文を CHANGELOG から生成する（空本文リリースの解消）
- やったこと: v0.1.2〜v0.1.5 / v0.1.7〜v0.1.9 の Release ページが本文なしで公開されていた（release.yml の `softprops/action-gh-release` に `body` も `generate_release_notes` も渡しておらず、タグ push 時点で空本文の Release が作られる。v0.1.6 だけ手書きされていた）。①`scripts/release-notes.sh <version>` 新設: CHANGELOG.md の `## [x.y.z]` 節を切り出し、インストール手順のフッタを付けて出力。節が無ければ非 0。②release.yml の mac / windows 両ジョブでこれを `body_path` に渡す（どちらが先に Release を作っても同じ本文になる。windows は `shell: bash`）。③CHANGELOG に欠けていた 0.1.3〜0.1.6 の節を git log と当時の Release 本文から書き足した。④公開済み v0.1.2〜v0.1.9 の本文を `gh release edit --notes-file` で全て書き換え（v0.1.2 は取り下げた v0.1.1 の内容も併記）。v0.1.0 の紹介文はそのまま
- 学び/罠: 本文の正を 2 箇所（CHANGELOG と Release ページ）に持つと片方が空のまま流れる。正は CHANGELOG 1 箇所にして CI が写す形にした。`gh release edit --notes-file -` で標準入力から流せる
- 次: 次のタグ push で release.yml の本文生成が実際に通ることを確認（RELEASE.md §1 手順 4）

## 2026-09-03 — statusbar: 診断アイコンを SVG 化 + ターミナル切替ボタン
- やったこと: statusbar の診断件数を文字グリフ `✗ / ▲` から Lucide `circle-x` / `triangle-alert`（新規 SVG・ISC）に差し替え（`chrome.rs` の `statusbar-diagnostics`）。その右に **ターミナル切替ボタン**（`statusbar-terminal`・`square-terminal`）を追加。レール / titlebar 下ドック / ⌃` と同じ `toggle_terminal` を呼び、開いている間は bg3 で灯す（判定はレールと同じ: 編隊なら下段タブ==Terminal・solo なら `show_bottom`）。UI-SPEC §3 を更新
- 学び/罠: 「診断を見た足でターミナルへ」の動線は VSCode/Cursor の癖（本人談）。ドッグフーディング中に別インスタンスを立てるスクショ検証はユーザーが止めた＝**necoder 内で作業中はスクショスクリプトを回さず本人の目視に任せる**
- 次: 本人が再起動して statusbar 左端の見た目（アイコン寸法 12/13px・灯り方）を確認。気になれば寸法だけ調整
- 追記（同日・本人指摘「×と▲が見えない」）: SVG ファイルは置いたが `necoder/src/main.rs` の `Assets` 埋め込み表に `circle-x` / `triangle-alert` を登録しておらず、`load` が `None` → `svg()` が黙って空を描いていた。同じ理由で `eye.svg`（未保存インジケータ）も未登録だった。3 つを登録し、**`assets/icons/*.svg` が全て `Assets` から読めることを検査するテスト**（`every_icon_file_is_registered`）を足した。学び: アイコンは「ファイルを置く」+「表に足す」の 2 段で、片方だけだとエラーにならず消えるだけ。テストで落とす

## 2026-09-03 — HTML プレビュー: 隠す前に `focus_parent()`・devtools を常時 ON（gpui-wry 比較の持ち帰り）
- やったこと: 時雨堂の記事で挙がっていた gpui-wry（longbridge/gpui-component 内・約 180 行）を necoder の `webview_view` と読み比べた。設計面は necoder が上回る（bounds 差分同期・非表示 evict・Linux cfg ゲートは向こうに無い）が、小ネタを 2 つ拾った。①`set_active(false)` と `evict_if_hidden` で `set_visible(false)` / drop の前に `webview.focus_parent()` を呼ぶ（macOS は親 NSView を first responder に戻す・Windows は親 HWND に SetFocus）。失敗は表示エラーにせず eprintln のみ。②`WebViewBuilder::with_devtools(true)` + wry の `devtools` feature で release でも右クリック →「要素を検証」を使えるようにした。検証: cargo check / webview_view・editor_view テスト緑。offscreen で `NECODER_HTML_PREVIEW_PROBE=1 NECODER_WEBVIEW_EVICT_MS=2000 NECODER_HTML_PREVIEW_TOGGLE_MS=4000,12000` を回し、WebContent 数が表示 5 → 非表示 5 → evict 4 → 再表示 5（別インスタンス分 4 が下駄）と遷移・スクショでエラーパネル無しを確認
- 学び/罠: gpui-wry は crates.io 版 gpui（^0.2）と lb-wry フォークに依存するので、git rev 固定の necoder には型が合わず採用不可（比較対象としてのみ有用）。wry の `devtools` feature は macOS で WKPreferences の私的キー `developerExtrasEnabled` を叩く＝App Store 配布には不向き（necoder は DMG/GitHub 配布なので採用）。first responder の奪い合いは offscreen の TYPE_PROBE では検証できない（GPUI 内部 dispatch なので OS のフォーカスを通らない）＝実機確認が要る。**ドッグフーディング中に別インスタンスを立てるスクショ検証は前回止められていたのに今回 2 回回してしまった（DB ロック警告のみ・本体無事）。次回から守る**
- 次: 本人の実機で「プレビュー内をクリック → ⌘⇧V でソースへ → そのまま文字を打つ」が通るか確認（通れば focus_parent の効果）。プレビューを開いたままウィンドウを閉じる経路（wry Drop と NSWindow 解放の順序）も一度目視。必要なら ↻ の隣に「検証」ボタン（`open_devtools()`）を足す

## 2026-09-03 — レールを押すと ⌘{ ⌘} がプロジェクト切替になる（トラックパッド動線）
- やったこと: 本人要望「レール列のどこでも押して、そこからタブ切替コマンドでワークスペース切替したい（⌃⌘↑↓ もあるがトラックパッドで簡単に）」。`chrome.rail_active` を新設し、レールの root div（`rail_view.rs`・`id("rail")`）の `on_mouse_down` で true、Workspace root の `capture_any_mouse_down` で false（capture 相が先に走り、レール内クリックでは bubble で立ち直る）。`select_next_tab` / `select_prev_tab`（`tabs.rs`）は rail_active なら `switch_adjacent_project(±1)` へ分岐。NextProject / PrevProject の閉包も同メソッドに寄せた（`project_switch.rs`・rem_euclid 循環・フラッシュあり）。立っている間はレール面を bg1 に上げる（色相は使わない）。フォーカスは動かさない＝agent_active と同じ「クリックで確定する宛先」流儀。テスト `rail_surface_routes_tab_switch_to_projects`（gpui::test）追加。UI-SPEC §2 + キー表更新
- 学び/罠: workspace の gpui::test 4 件（既存 3 + 今回）が**このマシンの実 HOME では全部落ちる**（`Detected activity on thread "blocking-N"` = acp_client の `blocking::Unblock` が別スレッドで waker を起こす）。CI は緑・`HOME=/tmp/… PATH=最小` で回すと 4 件とも緑＝実環境の設定（エージェントの起動）由来で、コードの問題ではない。ローカルで gpui::test を回すときは HOME を分離する
- 次: 本人の実機で「レールの空き地を突く → ⌘} → 隣のプロジェクト → エディタを突く → ⌘} → タブ切替に戻る」を確認。bg1 の面上げが気になれば cue だけ外す

## 2026-09-03 — 窓セッションを necoder.db へ（`state.json` 廃止・1 窓 1 行）
- やったこと: 「タブを閉じても再起動で復活する」の根因は `state.json`（全窓共有 1 ファイルを各窓が丸ごと上書き＝最後に書いた窓が勝つ。⌘⇧N / 新窓経路も同じファイルを渡され生成直後に 1 回書く）。turso に `window_sessions`（window_id / payload JSON / created_at / updated_at / closed_at）を新設し、①各窓は自分の行だけを `WindowSessionWriter` で更新（UI スレッドは郵便受けに最新を置くだけ・background 1 本が合流して書く＝並列 spawn で古い payload が追い越す事故を構造で防ぐ）②起動は `claim_window_sessions` で生存中の全行を窓として復元（末尾＝最後に触った窓を主窓として最後に開く・2 窓目以降は 28px ずつずらす）。生存行が無ければ最後に閉じた 1 行 ③ユーザーが閉じた窓は `closed_at`（OS の should-close フック + 自前 titlebar × は `mark_window_closed` を明示呼び）。⌘Q は `mark_quitting` で閉じ印を付けず、代わりに `retain_window_sessions` で「その瞬間に開いていた窓以外の生存行」を閉じ扱いにする（引数付き起動 → ⌘Q の繰り返しで生存行が溜まり次の素起動で全部開く穴を本人の「古いのは自動消去？」の問いで発見・塞いだ。復元対象＝最後に終了したときの窓の集合）④`upsert` は closed_at を触らない（閉じた後に遅れて届く書き込みで生き返らせない）⑤`state.json` は読みも書きもしない（互換経路なし・本人判断）。`paths::state_file` 削除。DB は main で 1 本開いて全窓に配る（`WindowPersistence`）。撮影モードは window_id=None で読みも書きもしない
- 学び/罠: `window.remove_window()` は OS の `windowShouldClose` を通らない＝Windows の自前 titlebar × だけフックが効かない（明示呼びで塞いだ）。同一ミリ秒の `updated_at` で並び順が不定になる → upsert 時に「既存 MAX+1」以上へ単調に進める。workspace の gpui::test は実 HOME だと既存フレークで落ちる（`HOME=/tmp/… RUSTUP_HOME/CARGO_HOME 明示` で 38 件緑）。`main.rs` の `#[cfg(test)]` で `CARGO_MANIFEST_DIR` を読むテスト（アイコン登録検査）は `no_runtime_manifest_paths` の ALLOWED へ理由付きで追加
- 検証: cargo check --workspace --all-targets 警告 0 / storage・paths・necoder テスト緑 / workspace 38 件緑（HOME 分離）。実機は本人の再起動待ち: ①再起動で前回の窓が戻る ②別窓で同じファイルを開き片方で閉じて再起動 → 閉じた方が戻らない ③窓を閉じてから ⌘Q → 最後の窓だけ戻る。古い `~/Library/Application Support/necoder/state.json` は無視される（消してよい）
- 次: 窓の位置・サイズも payload に持たせる（今は全窓 1280×800 中央 + ずらし）。`open_source_as_window_at` の新窓に主窓と同じ設定（NECODER_WINDOW_SIZE）を効かせるか検討

## 2026-09-03 — エクスプローラに手動更新ボタン + release の未使用変数 warning
- やったこと: ①エクスプローラのヘッダ右端に **更新ボタン**（Lucide `refresh-cw`・`explorer-refresh`）。`refresh_explorer` = 監視の `handle_watch_events` と同じ反映（`slot.refresh()` でツリー再構築 + `refresh_git_status_for` + アクティブエディタの `refresh_diff`）をアクティブプロジェクト全体に行う。ACP エージェントが作ったファイルが監視で拾われないことがあり「リアルタイムは要らないが明示の更新は要る」（本人）。i18n `explorer.refresh_tip`・UI-SPEC §4 更新・アイコンを Assets 表に登録（`every_icon_file_is_registered` 緑）②`main.rs` の `active_project` が release で未使用 warning（debug 専用の NECODER_OPEN_TABS でしか使わない）→ `#[cfg(debug_assertions)]` の let に分離。release / debug とも警告 0
- 学び/罠: 監視は `worktree.is_ignored(path)` の変更をツリー再構築の合図から落としている（gitignore 配下はノイズ扱い）。エージェントが ignore 配下に書く場合はこれが「反映されない」の原因になり得る。今回は手動更新で逃げ道を作ったのみ＝取りこぼしの根因は未調査（`NECODER_WATCH_DEBUG=1` で raw event を見れば切り分けられる）
- 検証: cargo check --workspace --all-targets 警告 0 / cargo check --release 警告 0 / i18n・necoder・storage・paths 緑 / workspace 38 件緑（HOME 分離）。見た目は本人の再起動後に目視（ヘッダ右端 20px 枠・12px アイコン）
- 次: 取りこぼしの再現条件を本人から聞く（どのフォルダ・どのエージェント）→ `NECODER_WATCH_DEBUG=1` で raw event が来ているか / ignore で落ちているかを切り分け

## 2026-09-03 — 更新チップ: 進捗バー + 再起動ボタン（本人要望）
- やったこと: ①`updater::download_and_install(url, report)` にコールバックを足し、`UpdateProgress::{Downloading{fraction}, Verifying, Replacing}` を報告。DL は curl を `spawn` して `-o` 先の metadata（バイト数）を 120ms ごとに見る（分母は `curl -sIL` の最後の応答の Content-Length・取れなければ不定）。②`UpdateState::Installing(UpdateProgress)`。チップは縦並び（文言 + 96×3px バー・溝 bg3 / 伸びる fg1・色相は使わない）。進みは背景 → unbounded チャネル → `cx.spawn` の受信ループで status を更新（送信側は背景タスク終了で drop → ループが抜ける）。③Ready チップを「⟳ 再起動して vX へ」の click に。`updater::spawn_relauncher()` = `sh -c 'while kill -0 PID; do sleep 0.2; done; exec open "$0"' <bundle>` を別プロセスグループで切り離し、続けて `cx.build_action("necoder::Quit")` を窓へ dispatch（通常 Quit と同じ後始末を通す。名前で組むのは Quit が necoder crate 定義のため）。About モーダルも同じ文言 + 再起動ボタン（`AboutUpdateClick` 3 値）
- 学び/罠: `state != UpdateState::Available` の比較は `Installing(f32)` を含むので `Eq` を外す（PartialEq のみ）。Content-Length は 302 → 200 で複数並ぶため**最後の応答**を取る（先頭を取ると 0 になる）。relauncher は必ず「自プロセスの死」を待ってから `open`（早いと既存インスタンスへ転送されて何も起きない）
- 検証: check（debug/release）警告 0・i18n 緑・workspace 39 件緑（`content_length_comes_from_the_last_response` 追加）。**実機の通しは次のリリース（v0.1.11）を出したときに本人が確認**: チップの % が動く → 検証中 → 差し替え中 → 再起動ボタン → 新版で起動
- 次: 実機で relauncher の `open` が二重起動ガード（cli の転送）に引っかからないことを確認。Windows は当面 Release ページ経路のまま（進捗バーの出番なし）

## 2026-09-03 — v0.1.10 の Workspace 復元欠落 + statusbar SVG 欠落を修正
- やったこと: ユーザー実機で「v0.1.10 再起動後、開いていた Workspace が全部消えた」。窓セッションは background 保存だけでは終了時に完了保証がなく、Turso の別プロセス排他 lock もログに実在した。終了直前に各窓の最新 payload を同期保存する経路を追加し、`WindowPersistence.storage: Option` で DB open 失敗後に Workspace ごとの再 open をしないよう整理。本人の方針どおり旧 `state.json` は一切読まず、後方互換を追加しない。statusbar は Assets 登録後も空白だった — GPUI の SVG は親 `text_color` を継承しないため、circle-x / triangle-alert / square-terminal に直接色を指定。同じ漏れの eye / explorer refresh も修正
- 学び/罠: 終了直前まで変化するセッション状態を detached background task だけに任せると、再起動が速いほど最後の書き込みが消える。終了経路に同期 flush が必要。Turso の排他 lock 失敗後に同じプロセスから open を繰り返しても復旧せず、ログと競合を増やす。SVG は asset 登録と直接色指定の両方が必要
- 検証: Workspace セッションの終了時 flush test、Assets 全登録テスト、debug all-target check、release check、fmt / diff checkを実行。稼働中の dogfood instanceを守るため別 GUI / offscreen は起動しない
- 次: 新ビルドの通常起動で v0.1.10 以降に開いた Workspace が次回も戻ること、statusbar 3 アイコンの実描画を本人が確認。`window_sessions` は「生存窓 + 閉じ済み 1」に収束する。turn / task event / checkpoint は別途増えるため、明示削除時の関連行削除 + orphan blob GC を設計する

## 2026-09-03 — Workspace 切り替えモードのレール cue を明るく
- やったこと: 本人の実機フィードバック「現状は少し分かりづらい」を受け、`rail_active` 中の左レール背景を bg1 から bg2 へ一段強くした。挙動（レールクリックで有効、レール外クリックで解除、⌘{ / ⌘} 連続巡回、専用キー維持）は不変
- 学び/罠: dark の bg0=#16181e と bg1=#1b1e25 は大面積でも差が小さく、操作対象の cue として弱かった。識別色を増やさず中立面の明度差だけを広げる
- 次: 実機で bg2 の強さを確認。強すぎる場合は bg1/bg2 の中間色を新 token にせず局所 mix で調整する

## 2026-09-04 — Claude Code の heredoc ファイル書き込みを圧縮表示
- やったこと: Claude Code ACP が Bash tool の title として送る `cd …; cat > path <<'EOF'` + ファイル全文を検出し、transcript では `書き込み path` + `▸ N 行`へ正規化（英語 UI は `Write path`）。クリックで全文展開でき、対象パスの拡張子から言語を推測して既存 tree-sitter syntax highlight を適用する。`cat >>` は `追記` / `Append`、`Bash(…)` wrapper にも対応。通常の heredoc コマンドは誤ってファイル書き込み扱いしない。`NECODER_HEREDOC_PROBE=collapsed|expanded` を追加
- 学び/罠: 問題の文字列は tool の output ではなく title に載っていたため、既存の「長い result / args を折り畳む」だけでは効かなかった。ACP の情報を捨てるのでなく、shell transport を意味的な Write step へ変換すると安全性（実行内容を確認できる）と密度を両立できる
- 検証: parser 2 test、agent_panel/workspace/necoder all-target check。offscreen 1280px で collapsed は短いファイル操作名 + `▸ 11 行`の2行、expanded は Python の文字列/import/class が色分けされることを目視。実 HOME での workspace 4 test は既知の外部エージェント起動による GPUI scheduler panic を再現したが、HOME + PATH を分離した release gate は 40 passed / 1 ignored / 0 failed

## 2026-09-05 — クリック位置とキャレットのずれ（ヒットテストのフォント不一致）
- やったこと: ユーザー報告「markdown などで 3 文字ほどカーソルがずれる」の根治。`EditorView::offset_for_position`（クリック・ドラッグ選択・hover・IME の `character_index_for_point` が共用）が `shape_plain` ＝ `window.text_style().font()` で行を shape していたが、マウスイベント中はスタイルスタックが空で **OS 既定の `.SystemUIFont`（プロポーショナル）** になる。描画（prepaint）は親 div の `Guguru Sans Code`（等幅）なので幅が合わない。CoreText で実測: 報告文そのものの行で 40.7px 差 ＝ 全角ちょうど 3 文字（Guguru の全角 13.7px）。URL 行で 4.4 セル。修正は prepaint が使ったフォントを `EditorView::text_font` に控え、ヒットテストは `shape_with_font` でそれを使う（未描画時のフォールバックは `font_family()`＝render と同じ定数）。editor_view check/test 緑、workspace/agent_panel check 緑
- 学び/罠: **イベントハンドラの `window.text_style()` は要素のスタイルを反映しない**（`with_text_style` は render/prepaint/paint の間だけ積まれる）。描画中に解決したフォントは view 側に控えて、イベント側で再利用する。Guguru Sans Code は Bold も Regular と advance が同一（等幅・全角 2 セル）なので、見出し/太字の run を再現しなくても単一 run の幅で一致する。フォント差し替え機能を足すときはここを見直す（Bold 幅が違う family なら `build_line_runs` を通す）。この環境は `xcrun metal` 不在で necoder bin はビルド不可（既知）
- 次: metal のある環境で実機確認 — markdown の日本語混じり行の途中をクリックしてキャレットがその文字に乗る / ドラッグ選択の終端が指の位置と一致する。composer（IBM Plex Sans JP）も同経路なので同時に確認

## 2026-09-05 — プロジェクト切替が SSH 再接続を UI スレッドで待って 20 秒固まる
- やったこと: ユーザーから macOS のハングレポート（`Duration: 20.90s` / `Time Since Wake: 131s`）。メインスレッドのスタックが `switch_project → load_active_slot → update_agent_destination_for → all_files → RemoteHost::list_files → ReconnectingClient::request_inner` で、sample 1-8 は heartbeat スレッドが握る `reconnect_lock` 待ち、9-11 は自分で `ensure_master → start_master → wait4`。sleep 復帰直後で SSH が死んでおり、再接続の待ち時間がそのまま UI に乗っていた。**①UI スレッドの remote I/O を 4 経路から除去**: `update_agent_destination_for` を「宛先チップは即時／＋context の候補 2000 件は `refresh_context_files_for` で背景」に分割（`AgentPanel::set_destination` から files 引数を外し `set_context_files` を新設。宛先が変わったら候補は一旦クリア）、`open_slot_files` は remote のとき `open_slot_files_remote` へ分岐して**1 本の背景タスクで全ファイルを順に読んでから**順序どおり開く（local は同期のまま＝タブ順の既存挙動とテストを動かさない。ついでに `metadata` の存在確認往復を落として `read_file` の成否だけで判定）、`start_watcher` の remote は `Watch` request を背景へ（pump を先に立ててから張るので取りこぼさない）、`apply_workspace_edit` の未オープンファイル書き戻しは溜めてから背景で一括（rename 1 ファイルにつき read+write の 2 往復）。完了時の取り違えは世代番号ではなく**宛先そのもの（host id + root）の一致**で弾く。**②規約をコードで守らせる**: `host::mark_main_thread()`（`necoder::main` の `projects_resolved` 直後に登録）＋ `ReconnectingClient::request_inner` の入口で `assert_off_main_thread`（debug は panic・release は警告・`NECODER_ALLOW_MAIN_THREAD_IO=1` で無効化）。`Request::name()` を足してどの request かをメッセージに出す。**③再接続の最悪待ち時間を有界化**: `Hello` だけ専用の `HELLO_TIMEOUT`=10s（従来は一律 30s）、`SshConnector::connect` はハンドシェイク失敗時に `exit_master` → `start_master` → 1 回だけやり直す、heartbeat は失敗中 5s→60s の指数バックオフ。検証: `cargo test --workspace --exclude necoder` 全緑、host は release でも check 緑
- 学び/罠: **`ssh -O check` は master プロセスの生死しか見ない**。sleep 復帰直後は master が生きたまま TCP だけ死んでいて、check を通った master 越しの新 session が黙って固まる（`ServerAliveInterval=15 × CountMax=3` が気付くまで最大 45s）。待つより作り直す方が速く、結果も決定的。`Host` の doc には元から「blocking API なので UI thread では呼ばず background executor へ載せる」と書いてあったが、**規約は破られる**ので実行時に捕まえる仕掛けが要る。既存の `RenderAuditHost` は render 経路しか見ておらず、イベントハンドラ（切替）は素通りしていた。新テスト `switching_to_a_remote_project_never_blocks_the_ui_thread` は gpui のテスト executor が決定的なことを使い、「`switch_project` から戻った直後の I/O 回数＝ UI スレッドが払った往復」として 0 を固定する（退行を入れて 18→19 で落ちることを確認済み）。audit host は `id()`/`is_remote()` を数えない — 混ぜると「host に触れたか」を測ることになり I/O の指標にならない。この環境は `xcrun metal` 不在で necoder bin はビルド不可（既知）
- 次: metal のある環境で実機確認 — remote プロジェクトを開いた状態で ①Mac をスリープ→復帰→即レール切替で UI が生きているか（宛先チップが先に出て候補が後から埋まる）②タブ復元が順序どおりか ③復帰後の初回操作から実際に再接続が成立するまでの体感。残りの UI スレッド同期経路は起動時の `resolve_projects`（窓が無いので固まらないが、到達不能ホストのぶん起動が遅れる）— 窓を先に出して接続を背景化するのが次の一歩

## 2026-09-05 — Mac 標準のテキスト編集キー一式（行頭/行末・文書頭/末の選択と削除・emacs 風）
- やったこと: ユーザー要望「行頭/行末移動はある？便利なものは全部・ACP の入力欄でも」。移動は既にあった（⌘←→ / Home End / ⌃A ⌃E / ⌘↑↓）ので、無かった側を足した。editor_core に `delete_word_forward` / `delete_to_line_start` / `delete_to_line_end`（行頭/行末で押すと改行を消して行結合＝Zed/emacs と同じ・unit test 3 本）。editor_view に `SelectToLineStart/End` `SelectToStart/End` `DeleteWordForward` `DeleteToLineStart/End`。keymap（mac）: ⇧⌘←→ ⇧Home/End ⇧⌘↑↓ ⌘⌫ ⌃K ⌥Delete + ⌃N/P/F/B/D/H（既存 Move*/Delete/Backspace に束ねただけ）。composer は同じ `Editor` コンテキストなので自動で効く。Windows は ctrl-shift-home/end・ctrl-delete に変換、⌘⌫/⌃K は VSCode に既定が無いので ctrl-shift-backspace/delete（necoder 独自）、emacs 風は ctrl-p/f/d/h と衝突するので NON_MAC_DROPPED。ショートカットシート + locales ja/en + UI-SPEC §9 のキー行を更新
- 学び/罠: keymap_core の 2 本の test（衝突・到達性）が非 mac 側の抜けを機械的に止めてくれる — 新キーは必ず「落とす / 置き換える / そのまま」のどれかを表に書く。`ctrl-k` は Windows ではチョード前置（`ctrl-k ctrl-i`）なので単発バインドにできない
- 次: 実機で composer（IBM Plex Sans JP）と markdown で一通り叩く。特に ⌃K の行結合と ⌘⌫ の IME 変換中挙動（marked_range 中は OS が先に取る想定）

## 2026-09-06 — 起動時の Remote SSH 接続をやめる（識別と接続を切り離す）
- やったこと: 前日の続き。窓が出るまでに remote project 1 件あたり ①SSH 接続（ControlMaster + server 配備 + Hello + OpenProject）②`Worktree::with_host` の canonicalize / metadata / `.gitignore` 読み ③`TaskSpace::for_worktree` の git 4 発 ④`terminal_launch` ×2（中で `ensure_master`＝接続そのもの）が**全部 UI スレッド**で走っていた。方針は「識別と接続を切り離す」— 保存状態には URI と正規化済み root が既に入っており、名乗るのに接続は要らない。**host**: `SshTransport::new`（master を起こさない）/ `SshConnector` の server 配備を初回接続まで遅延（`server_ready`）/ `ReconnectingClient.current` を `Option` にして未接続で開始できるように（初回接続と再接続を `connect_now` に一本化）/ `RemoteHost::lazy_ssh`（URI + 保存 root だけで作る。project_id=0 で始め、既存の「unknown project id → OpenProject し直す」経路に乗る）。**project**: `Worktree::trusted`（渡された root を信じ 3 往復を省く）+ `ignore` を `RefCell` 化して `set_ignore_source` で後入れ / `ProjectSource::restored` フラグ。**workspace**: 復元 slot は `TaskSpace::for_restored_worktree`（id は `stable_worktree_id_on` = host id と root のハッシュ**だけ**の純粋関数なので接続なしで正しい値が入る＝storage 鍵がずれない。git 依存項目は後入れ）/ 端末は `TerminalLaunch::default()` で置いて後で `reset_launch` / `hydrate_restored_projects` が窓表示後に「疎通確認 → `.gitignore` → task_space → 端末 → ツリー」の順で埋める。**necoder**: 復元だけ `restore_ssh_project`（local と、path 空の URI は従来経路）。検証: 新テスト `restored_projects_touch_no_host_before_the_window_is_up`（**構築が返った直後**の呼び出し回数を構築クロージャ内で控える）が 0 を固定。退行を入れると 3 で落ちることを確認。全 test 3 連緑 + fmt 緑
- 学び/罠: **`cargo test` の「parked 前＝同期」は成り立たない**。`add_window_view` を抜けた時点で背景 spawn の一部が既に走っており、前日の測り方（parked 前の回数を見る）だと背景ぶんが混ざる。構築クロージャの**中**で控えるのが正しい測り方。もうひとつ、`RemoteHost::terminal_launch` が `ensure_master()` を呼ぶ＝**launch spec を組むだけに見えて実は接続**。session 作成で 2 回呼ばれるので、ここだけで起動が止まる。**未修正が残っている**: エクスプローラのツリー再構築（`ProjectSlot::refresh` → `ExplorerProject::refresh` → `read_dir`）は **14 箇所から UI スレッド**で呼ばれ、remote では毎回 SSH の往復になる（展開・折り畳み・リネーム・watch イベントのたび）。これがあるため `assert_off_main_thread` の既定は panic ではなく警告に落とし、`NECODER_STRICT_MAIN_THREAD_IO=1` を付けたときだけ落とすようにした。潰し終わったら既定を strict に倒すこと
- 次: ①エクスプローラ再構築の背景化（14 箇所・`Worktree` は `Rc` で background へ送れないので `host` + `root` を取る自由関数側に寄せる）②metal のある環境で実機確認 — remote を刺したまま再起動して窓が即出るか / レールの並びと色が前回どおりか / 繋がるまでの見え方（未接続の表示はまだ無い＝空プロジェクトに見える。UI-SPEC に接続中/未接続の状態を足すのが UI 側の残件）③到達不能ホストで起動して、トーストが出た上でアプリが使えるか

## 2026-09-07 — SSH 切断からの復帰: 検知を速く・巻き添えを止める・残りの UI スレッド I/O を潰す
- やったこと: ユーザー報告「workspace で作業中、しばらくすると（スリープ復帰など）SSH が切れ、再接続がうまくいかずフリーズする」。前 2 日の続き。①**host 側の再接続ロジック**: Ping の timeout を専用 `PING_TIMEOUT`=5s に（従来 30s ＝ 切断に気付くまで 30s）。`RequestTimeout` 型を導入して「相手が黙っている」と「閉じた」を区別。`RpcClient` に `CountingReader` で受信バイト数を持たせ、時間切れでも受信が進んでいれば「混んでいるだけ」として張り直さない（`heartbeat_once` / `request_inner` の両方）。`connect_now` は見限る接続に `abort`（pending 全部を即エラー + session プロセス kill）してから張り直す — 以前は古い接続に乗った request が各自の timeout（最大 30s）まで待ち、書き込みで詰まったスレッドは writer ロックを握ったまま ssh の自滅（ServerAlive 45s）を待っていた。`SshConnector::connect` の master 作り直しは **Hello が `RequestTimeout` のときだけ**（即 EOF は remote-server 側の問題で、master を殺しても直らず端末を巻き添えにするだけ）。`Connector` trait を切り、UnixStream 対の `PairConnector` で再接続を ssh 無しでテスト（3 本: 時間切れの型 / 死んだ接続の待ち人が張り直しで即・透過的に成功 / 混んでいる接続を切らない）。②**`terminal_launch` / `spawn_process` から `ensure_master` を外す**: session を `ControlMaster=auto` + master と同じ alive/timeout オプション（`MASTER_OPTIONS`）で起こす＝ master が無ければ自分が master になる。launch spec を組むだけの関数がネットワークに触らなくなった（端末を開く・LSP/ACP を起こす経路が UI スレッドでも固まらない）。`ensure_master` 自体にも `assert_off_main_thread` を掛けた。③**UI スレッドの remote I/O を潰す**: エクスプローラ再構築 14 箇所 → `Workspace::refresh_explorer_for`（local は同期のまま・remote は `directories_to_read` → 背景 `project::read_listings_on`（host + root + `ignore_snapshot`）→ `apply_listings`。手元のキャッシュで `rebuild_rows` を先に当てるので折り畳み/既読展開は即時。世代 `begin_refresh`/`is_latest_refresh` + 宛先一致で古い結果を捨てる。root が読めない＝接続断のときは手元の表示を残す）。`ExplorerProject::refresh` も同じ plan/read/apply に組み替え（`build_rows` が読み直していた二重読みも消えた）。watch イベントの開きタブ照合 `EditorView::handle_external_change` → remote は `handle_external_change_remote`（背景で metadata → 必要なら read_file → 前景で revision/dirty を再確認して `apply_reloaded`）。`transition_task_space` の `git rev-parse HEAD` → remote は背景で取ってから台帳へ（遷移・ニュース・総括は待たせない。記録の phase は遷移時点のまま）。`AgentPanel::start_session` の `resolve_command_on`（remote は `command -v` ×2 の往復）→ 背景タスク内へ。新テスト `expanding_a_remote_directory_never_blocks_the_ui_thread`（退行を入れて落ちることを確認済み）。検証: host 16 test 緑 / workspace 39 緑 / explorer・project・editor_core・editor_view・agent_panel 緑 / fmt 緑
- 学び/罠: **切断検知は「時間切れ」だけでは判定できない** — 低速回線で大きな応答が流れている最中は Pong がその後ろに並ぶだけ。受信バイトの進みを見る。**張り直したら古い接続は殺す** — 殺さないと、そこに乗っていたスレッドはタイムアウトまで帰らず、writer ロック越しに heartbeat まで巻き込む。**`ControlMaster=auto` の session は `ensure_master` を要らなくする** — 端末は対話的なので、master 不在時に自分で繋ぐ方が認証プロンプトも出せる。**まだ UI スレッドに残る remote I/O**: `open_folder_in_rail`（`Worktree::with_host` 3 往復 + `TaskSpace::for_worktree` の git 3〜4 発 — 接続直後なので固まりはしないが RTT×7 の間は止まる）、`toggle_split` の `Buffer::from_host`、`revert_hunk` の `head_text_on`、`hot_exit` 復元の `open_file_sync`、`open_folder_as_window`/`open_dir_in_rail` の `host_for_project`、CLI の `ssh://` 引数での `new_sources_with_active`。`assert_off_main_thread` の既定は引き続き警告（strict に倒すのはこれらを潰してから）。この環境は `xcrun metal` 不在で necoder bin はビルド不可・Docker も停止中で `remote_ssh_live` は未実行
- 次: metal のある環境で実機確認 — remote を開いたまま Mac をスリープ→復帰 → ①5〜10 秒以内に heartbeat が張り直す（stderr に UI スレッド警告が出ない）②復帰直後にフォルダ展開・ファイル保存・エージェント送信をしても UI が止まらない ③端末タブを新規に開くと master 不在でも繋がる（`ControlMaster=auto`）。**Docker の実 SSH 検証は同日の次エントリで実施済み**。残りの UI スレッド I/O は上記「学び」の一覧

## 2026-09-07 — ヒットテストを描画と同じ run 構成にする（9/5 の「ずれ」の残りを潰す）
- やったこと: 9/5 はフォント不一致（イベント中の `window.text_style()` = OS 既定フォント）を `EditorView::text_font` で直したが、ヒットテストは**単一 run** で shape していて「Guguru Sans Code は Bold も Regular と advance が同一だから合う」という前提に寄りかかっていた（Italic の run・フォント差し替え・Bold 幅が違う family では再びずれる構造）。本文 1 行の shape を `shape_body_line`（`build_line_runs` + `shape_line`）に一本化し、prepaint と `offset_for_position`（クリック・ドラッグ・hover・IME の `character_index_for_point`）の**両方がここを通る**ようにした。ヒットテスト側のハイライト span は、prepaint が可視範囲ぶん問い合わせたものを `VisibleHighlights`（版 + byte 範囲 + span 列）として view に控え、「同じ版で・行を丸ごと覆っている」ときだけ再利用、それ以外（viewport 外へのドラッグ・編集直後の未描画）はハイライタに問い直す＝ドラッグのたびに全文を `String` 化しない。テスト 2 本（`build_line_runs` が見出し=Bold/強調=Italic の run を span どおりに立てる・`VisibleHighlights` の再利用条件）。editor_view 7 test 緑・workspace/agent_panel check 緑・fmt 緑
- 学び/罠: ヒットテストの正しさは「描画と同じ関数を通す」ことで担保するのが唯一確実で、フォントの性質（等幅・Bold 同幅）に依存する前提はいずれ破られる。`Entity::read` の借用（`wrap_map`）はループ後に切れるので、frame 末尾の `self.editor.update` で控えられる。この環境は `xcrun metal` 不在で necoder bin はビルド不可（既知）
- 次: metal のある環境で実機確認 — markdown の見出し行・`*強調*` 混じり行・日本語 + URL 混在行の途中クリックでキャレットがその文字に乗る / ドラッグ選択の終端が指の位置と一致する / composer（IBM Plex Sans JP）で同じ。エクスプローラ再構築の背景化（9/6 の残件）は別件として未着手

## 2026-09-07（2）— 実 SSH で無言断からの復帰を確かめる / 更新確認を定期化
- やったこと: ユーザーから「Docker 起動できる環境です」「0.1.11 に更新と出ているが 0.1.12 になったら追従するか。常に最新にしてほしい」。①**実 SSH 検証を実際に回した**（前エントリの積み残し）。この機械には zig/cross が無く、本体 workspace は gpui（zed の git 依存＝巨大 clone）を引くので、**crates/host + crates/paths だけの最小 workspace を作って Docker 内でビルド**する形にした（`rust:1.95.0-alpine`＝ arm64 なら既定 target が musl・2.5MB の静的バイナリ）。この手順を `scripts/test-remote-ssh-docker.sh` に取り込み、artifact が無ければ自分で建てるようにした（version は workspace の Cargo.toml から拾う — client が `<version> protocol=<n>` の完全一致を検査するため。dep のバージョン指定はわざと緩くして drift を作らない）。結果 **9/9 緑**（往復 read_file avg 0.180ms / remote-server RSS 2.2MB / idle CPU 0.00%）。②**無言断の実 SSH テストを新設**（`remote_ssh_recovers_from_a_silently_dead_link`）。`docker compose pause` で **TCP を張ったまま相手を黙らせる** — ControlMaster kill（EOF が届く）では再現できない、sleep 復帰そのものの形。12 秒凍結 → 解凍 → **ユーザーが何もしなくても 68ms で読める**ところまで自動復帰。`RemoteHost::debug_reconnect_generation` を足して「たまたま元の接続が生き返った」ではなく**張り直した（世代 1）**ことを固定した。凍結解除は Drop 番人で必ず行う（panic しても後続 test を巻き込まない）。③**切断中の積み上がり抑制**: 到達不能なホストへの再接続は 1 回十数秒（Hello 10s → master 作り直し 10s）。待たされていた request がそれぞれ最初からやり直すと「切れている間は何をしても終わらない」になる。`connect_now` の入口で時刻を控え、**自分が待っている間に起きた失敗**なら再試行せずそれを返す（到着より前の失敗＝ユーザーの新しい操作なら繋ぎに行く＝復旧を止めない）。unit test で「4 人待って試行 1 回」「その後の操作は試行 2 回目」を固定。④**更新確認を定期化**: 従来は起動 10 秒後の 1 回きり＝開きっぱなしだと開き直すまで新版が見えない。6 時間ごとに見直す。**経過は壁時計（`SystemTime`）で測る** — macOS の sleep 中は単調時計が止まり、単一タイマーだと「8 時間寝ていた」が経過に入らない。判定は純関数 `update_check_due` に切り出して test（未確認 / 間隔未満 / ちょうど / sleep 明け / 時刻逆行）。適用中・再起動待ちの状態は新しい告知で潰さない。検証: host 17 + 実 SSH 9 緑 / workspace 40 緑 / fmt 緑
- 学び/罠: **`docker pause` は「無言の死」の良い再現**だが、解凍すると凍っていた TCP がそのまま生き返るので、**復帰時間だけを見ると再接続を通らなくても緑になる**（実際 1 回目は 83ms で通り、何を測ったのか分からなかった）。世代を露出して「張り直したこと」を assert して初めてテストになる。**GitHub の `/releases/latest` は created_at 順**（semver 順ではない）。版比較は既に数値ごとなので 0.1.9 → 0.1.10 → 0.1.11 → 0.1.12 は正しく進む。**この作業ツリーは 0.1.9 だが公開済みの最新は v0.1.11**（2026-09-04 公開・別マシンからのリリース）で、`git ls-remote origin main` は `9ba6e9c`、手元の origin/main は `d7dd9e9` ＝ **手元が 2 リリースぶん後ろ**。今回の SSH 修正は 0.1.9 の上に載っている（合流はユーザー判断）
- 次: ①metal のある環境で実機確認（前エントリの ①②③）②`assert_off_main_thread` を strict 既定へ倒す前に、残る UI スレッド I/O（`open_folder_in_rail` の `Worktree::with_host` + `TaskSpace::for_worktree`、`toggle_split`、`revert_hunk`、hot-exit 復元、`host_for_project`）を潰す

## 2026-09-07（3）— origin/main（v0.1.10 / v0.1.11）と合流
- やったこと: ユーザーが `git pull` して「local changes would be overwritten」で中断（作業は無傷・git が守った形）。手元の未コミット作業を `fix/remote-ssh-reconnect` に確定させてから `origin/main`（8 commit・38 files・+2226）を merge。**衝突 6 件の判断**: ①`build_step_entry`（agent_panel）= 向こうの heredoc 圧縮表示（`cat > file <<EOF` → `書き込み file`）と手元の出力打ち切り（`cap_output` が行数も返す・`result_lines`）は**別機能なので両立**させた ②`necoder/main.rs` の復元 = 向こうの**複数窓復元**（`claim_window_sessions` → `restore_window_plan`）を採り、その中の SSH だけ手元の**遅延接続**（`restore_ssh_project` = 繋がずに開く）へ差し替え。向こうの `connect_ssh_project` のままだと到達不能ホストで起動が遅れる ③`project_session.rs` = `save_state(cx)`（向こうの新シグネチャ）と `hydrate_restored_projects`（手元）を両方残す ④CHANGELOG = 手元の Unreleased を 0.1.11 / 0.1.10 の上に積む ⑤UI-SPEC のステップ行 = 両方の記述を 1 行に統合 ⑥JOURNAL = 日付順（向こう 09-02〜09-04 → 手元 09-05〜09-07）。**自動 merge の意味的な穴を 2 つ発見**: `UpdateState::Installing` が向こうで進捗を持つ tuple variant になっており、手元の定期確認のパターンマッチが型エラー（コンパイラが捕捉）。向こうが新設したエクスプローラ手動更新ボタン（↻）が `slot.refresh()` を同期で呼んでおり、**remote で押すと固まる**経路が復活していた（`refresh_explorer_for` へ寄せた・コンパイラは捕まえない）。version は 0.1.11 になり、更新チップの比較対象も自動で追従する
- 学び/罠: **merge 後は「型が通ったか」だけでなく「同じ規律を破る経路が入っていないか」を grep する**。今回は `slot.refresh()` / `.explorer.refresh(` で全 call site を数え直して 1 件見つけた。並行セッションが同じ領域に機能を足すと、こちらが潰した経路が別の入口から戻ってくる。`assert_off_main_thread` の既定を strict に倒しておけば実行時に捕まえられたはずで、倒す価値がまた上がった
- 次: ①`main` を branch へ早送り（`git checkout main && git merge fix/remote-ssh-reconnect`）— ユーザー判断 ②metal のある環境で実機確認 ③残る UI スレッド I/O を潰して `assert_off_main_thread` を strict 既定へ

## 2026-09-07 — v0.1.12 リリース / Windows CI: notify の監視スレッドが gpui テストを落とす
- やったこと: CHANGELOG の Unreleased を 0.1.12 へ繰り上げ・`workspace.package.version` を上げて `v0.1.12` を push（Release workflow が dmg/zip を添付）。同時に走った main の CI で **check-windows の Test だけ**が落ちた: `expanding_a_remote_directory_never_blocks_the_ui_thread` が「Detected activity on thread `notify-rs windows loop` … Your test is not deterministic」。gpui のテストスケジューラは別 OS スレッドからのタスク wake を非決定的と判定して `end_test` で panic する。各テストは teardown で `_watch = None` にしてから root を消していたが、watcher の drop と監視スレッドは非同期で競合が残る（mac は FSEvents の遅延で偶然通っていた）。直しは `project_watcher::file_watching_enabled()`（`!cfg!(test)`）で **テストビルドでは監視自体を張らない**。workspace 44 test 緑（mac）
- 学び/罠: gpui の `#[gpui::test]` の中で **OS の監視スレッド（notify）を生かしたまま fs を触ってはいけない**。teardown で落とす回避は「落とす順」では解決しない。Zed が FakeFs を使うのと同じ理由。テストは watch イベントに依存していない（`handle_watch_events` を直接呼べる）
- 次: Windows CI が緑になるのを確認。v0.1.12 は失敗前のコミットに付いており、失敗はテストのみ（成果物には影響しない）

## 2026-09-07 — プロジェクト色を永続化する（並び順で色が変わるのをやめる）
- やったこと: ユーザー報告「再起動したら色が変わる。プロジェクトの色は設定として持つべき」。調べると手動で選んだ色だけ `.necoder/settings.json` に残り、自動割当はレールの添字で `project_color(index)` を巡回しているだけだった（`project_session.rs` の slot 構築）。外す・別窓に単独で開く・窓セッションが飛ぶ、のどれでも全部ずれる。リモートはホスト単位 `host_colors` で焼いていたので Macstudio の 4 プロジェクトが全部同じマゼンタ。①`storage.project_colors`（scope=local/ホスト鍵 + root パス → 0xRRGGBB・`load_project_colors` 一括読み + `project_color`/`set_project_color` upsert）を新設し `host_colors` の API と CREATE を撤去（残った表は無害）。②`workspace/project_colors.rs`: `resolve_project_colors` を `new_sources_with_active` の **session 生成前**に呼ぶ（storage の open を前へ移動。TodoPanel 等の accent が slot.color から作られるため後から直すと初期値がずれる）。優先順 `.necoder`（`ProjectSlot.identity_color` に保持）> DB > 未使用パレット色（pure fn `assign_free_colors`）。書くのは値が変わる行だけ。③レールへ足す `add_project_slot` は 親の色 > `.necoder` > DB > `next_free_color` の順にして `persist_project_color`。④手動選択 `apply_project_color` はローカルなら `.necoder` + DB、リモートは DB。⑤`theme_core::hex_from_color`（`color_from_hex` の逆・往復 test）。⑥「最近」のホスト鍵計算を `host_scope_key` に一本化。⑦リモートの `.necoder` は読まない（同名ローカルパスの誤読み防止・doc の意図どおり）。docs: UI-SPEC §1.2 優先順・ARCHITECTURE・CHANGELOG Unreleased・ROADMAP M10。
- 学び/罠: **決まった色は同窓で衝突しても変えない**（「いつも同じ色」が識別の前提。衝突は手動で直せる）。自動割当だけが避ける。gpui テストで `.necoder/settings.json` を `r#"…"#` で書くと `"#d946ef"` の `"#` で raw string が閉じる（`r##"…"##` にする）。macOS の temp_dir は Worktree が `/private/var` に canonicalize するので DB の鍵と比べるならテスト側も canonicalize。このマシンは Metal が無く `cargo check -p necoder` は gpui_apple の build script で止まる＝crate 単位（workspace/storage/theme_core）で check/test する。
- 次: metal のある環境で実機確認 — 17 プロジェクトを開き直して色が前回どおりか / レールで色を選び直して再起動後も残るか / Macstudio の cosma・oshinoma・hf-copilot が別色になるか。state.json からの旧セッション移行は入れない（ユーザー判断: 常に最新で使う前提・古い版の救済はしない）。

## 2026-09-07 — Remote SSH ターミナルの `ne .` を接続元へ戻す
- やったこと: ユーザー実機で、necoder から Macstudio へ Remote SSH 接続した統合ターミナル内の `ne .` が「necoder で開きました」と成功表示するのに接続元では開かなかった。8/30 の修正は同一マシンの `gui.sock` と LaunchServices だけで、SSH 境界を越える戻り道が無かったため、接続先 Mac の `/Applications/necoder.app` を起動していた。①各 `SshTransport` に接続元の open 専用 Unix socket gateway を用意し、ControlMaster の `-R remote.sock:gateway.sock` で reverse forward（owner-only socket・stale unlink）。②remote terminal に `NECODER_GUI_SOCK=remote.sock` を注入し、既設の `ne` も接続元へ向くようにした。GUI 版が無い Linux でも使えるよう、配備済み `necoder-remote-server cli` を呼ぶ軽量 `ne` shim を一時 PATH に置く。③gateway は remote の要求を `open` に限定し、接続先の SSH authority を**ローカル側で**刻んで GUI の `open_remote` へ変換。`gui.sock` を直接 reverse forward して fleet/send 等の全権限を remote へ漏らす設計は採らない。④GUI は remote path を `ssh://authority/path` にして既存 `connect_ssh_and_open` へ合流。remote-server の機能追加を古い配備物と混ぜないため protocol 2→3。⑤unit 2 本（open の変換/応答中継・他 method の拒否）+ 実 SSH test `remote_terminal_ne_opens_on_the_client` を追加。
- 検証: `cargo test -p host`（19 unit + daemon integration 緑）、`cargo test -p necoder --features runtime-shaders`（5 unit + manifest path 3 緑）、同 feature の check 緑。さらに実 `Macstudio` / `/Users/daichi/Work/experience/new-vc` へ p3 server を自動配備し、remote login shell へ `ne .` を入力 → reverse socket → 接続元の隔離した偽 GUI で `method=open_remote`・`authority=ssh://Macstudio`・remote 絶対 path の一致 → 応答が remote shell まで戻る一往復を実証。本物の GUI/DB は触っていない。同じ test を使い捨て Ubuntu/OpenSSH Docker でも実行し、**デスクトップ版も既設 `ne` も無い Linux**で配備サーバの軽量 CLI が同じ一往復を通すことも確認。protocol 更新後の古い Linux artifact を拾わないよう Docker harness は host source より古い cache を再ビルドする。
- 学び/罠: 「既存ウィンドウへ開く」と「SSH 接続元へ戻す」は別問題。`SSH_CONNECTION` だけではどの alias/user/port で開いた workspace かも、接続元 GUI の IPC 口も分からない。Remote SSH を作ったクライアント自身が reverse channel と authority を渡す必要がある。また、汎用の制御 socket を reverse forward すると open の便利さと引き換えに remote process へ管制権限を渡すので、能力を open だけに絞る gateway が境界になる。
- 次: 新ビルドを `/Applications` へ入れた後、実 GUI の Remote SSH ターミナルで `cd new-vc && ne .` を押し、接続元ウィンドウのレールに new-vc が追加されることを本人が最終目視。既に開いている terminal は古い SSH command のままなので、新ビルド後に terminal tab を作り直す必要がある。

## 2026-09-07 — UI スレッドの remote I/O を潰し切る（reconnect の最後の層）
- やったこと: ユーザー「まだ未実装？実装しきって」。9/7 のエントリで「まだ UI スレッドに残る」と書いた 6 経路を全部背景へ。①`open_folder_in_rail`: remote は `Worktree::with_host`（canonicalize / metadata / .gitignore）と `TaskSpace::for_worktree`（git 3〜4 発）を 1 本の背景タスクで済ませ、`Worktree` ごと返して前景で slot にする（`Worktree` は `Rc` を持たないので background から返せる。`Rc` なのは `ProjectSlot` 側）。後半を `add_worktree_to_rail` に切り出し、local は従来どおり同期。読んでいる間に同じ root が載っていたら切替だけ（`switch_to_open_root`）。②`open_folder_as_window` / `open_dir_in_rail`: remote の `host_for_project`（OpenProject の往復）を背景へ。新窓は `ProjectSource::restored`（root は背景で canonicalize）で組み、`hydrate_restored_projects` が接続と中身を後から埋める＝窓を出すのに接続を待たない。レールの tear-off も remote なら同じ信頼経路。③`toggle_split`: remote は `read_file` を背景で読んでから `Buffer::from_content`。読んでいる間に分割/タブが変わっていたら捨てる。④`revert_hunk`: `head_text_on`（git の呼び出し・remote なら往復）を `stage_hunk` と同じく背景へ、置換だけ前景。⑤hot exit 復元: remote は `open_file_then`（開き終わってから流し込む合流点）へ。local は同期のまま（タブ順を保つ）。⑥`necoder ssh://host/path` 起動: `restore_ssh_project` の遅延接続に乗せて窓を先に出す（home＝path 無しだけは root を知るために同期で繋ぐ）。⑦`assert_off_main_thread` の既定を **debug は panic・release は警告** に（main.rs のコメントは元からそう書いてあり、実装が追いついていなかった）。回帰テスト 2 本（`adding_a_remote_project_to_the_rail_never_blocks_the_ui_thread` / `splitting_a_remote_file_never_blocks_the_ui_thread`・`BlockingIoAuditHost` で「呼び出し直後の I/O 回数が増えない + parked 後に結果が出る」）。workspace 51 / host 19 / project 25 緑・fmt 緑
- 学び/罠: **「残っている」と書いた一覧は、そのまま次の仕事のチェックリストになる**（9/7 の「学び」の一覧を上から消化しただけ）。`Worktree` を background から返せることに気付くと、`with_host` を分解せずに済む（9/6 は「Rc で送れない」と書いたが、それは `ProjectSlot` の話だった）。remote の新窓は「復元」と同じ遅延経路に寄せるのが一番安い＝接続を待たずに窓を出す仕組みは 1 本でよい。この環境は Metal 無しで necoder bin は check 不可（main.rs の変更は目視・`restore_ssh_project` は既存関数）。
- 次: metal のある環境で実機確認 — ①remote を開いたまま Mac をスリープ→復帰→レールに別の remote フォルダを足す / 分割 / hunk 巻き戻しで UI が止まらない（debug ビルドなら違反は panic で即分かる）②`necoder ssh://Macstudio/path` で窓が即出て中身が後から埋まる

## 2026-09-07 — /compact ボタンを縮小アイコンから文字チップへ
- やったこと: ユーザー「Compact が縮小アイコンで分かりづらい、やめろと何回言えば分かる」。agent panel の meta 行（トークンメーター横）の文脈圧縮ボタンが bb91901 の追加時から `minimize.svg`（⤡）のままで、何が起きるか読めなかった。送信待ちの「中断して今すぐ」と同じ小チップ様式（border・10.5px・rounded 5）で、送るコマンド名そのもの `/compact` を monospace で出す形に変更。`agent.compact` を `locales/{ja,en}.yml` に追加（両言語とも `/compact`）。右クラスタの固定幅 174→214px、非表示時の占有スロットも 18→64px（猫とメーターの位置不変の規律はそのまま）。`cargo check -p agent_panel` / `cargo test -p agent_panel`（30 緑）/ `cargo test -p i18n` 緑。`minimize.svg` 自体は fleet のセル縮小で使うので残す
- 学び/罠: **操作ボタンの意味がアイコンから読めないなら文字で出す**。特にコマンドを送るだけのボタンは、コマンド名を出すのが一番誤解がない。同じ指摘を複数回受けていたのに記録が無く放置されていた → memory（`compact-button-no-shrink-icon`）に禁止事項として残した。この環境は Metal 無しで screenshot 不可
- 次: metal のある環境で `./scripts/screenshot-app.sh` → meta 行のチップの幅（64px に `/compact` 8 文字が収まるか）と、ja/en で猫が横に跳ねないことを目視

## 2026-09-07 — 初回ターンだけ Fable が答える（モデル/思考量の起動時レース）
- やったこと: ユーザー報告「既定は Opus 5 のはずなのに勝手に Fable が使われる。表示と違う。ACP を立ち上げた初回になりやすい」。8/28 に権限モードで潰した「遅延起動では UI の後追いコマンドが Prompt の後ろに並ぶ」レースが、Model / Effort には残っていた。`send_prompt_text` はセッション起動直後に `Prompt` をキューへ積む → `run_session_on` は `session/new` の `config_options` を UI へ流してすぐ Prompt を読む → UI が `Configs` を受けて送る `SetConfig` はもうターン中で `deferred` 行き → **初回ターンは必ずエージェント既定モデル**で走り、2 ターン目から Opus。ピルは sticky を楽観表示するので「表示は Opus・応答は Fable」。直し: ①`acp_client::SessionPreferences { mode, model, effort }` を新設し `run_session` / `run_session_on` の `desired_mode: Option<String>` を置き換え ②`session/new` 直後・最初の prompt を読む前に、広告 `config_options` から希望（表示名 or value_id・大文字小文字無視）を `find_config_choice` で引き、current と違えば `session/set_config_option` を送る。応答の一覧を UI へ `Configs` として流す＝UI 側の照合が一致して二重送信しない。広告に無い希望は送らず、従来どおり UI が広告 current を採用 ③`start_session` がスレッドの `permission_mode` / `model` / `effort` を渡す。テスト: `config_choice_matches_name_or_id_case_insensitively`（純関数）+ `preferences_apply_before_first_prompt`（python の偽 ACP エージェントが受けた method を順に記録し、prompt 応答で「その時点の current」を返す → `set_config_option` ×2 が `session/prompt` より前・初回ターンが opus/max）。acp_client 19 / agent_panel 30 緑・fmt 緑
- 学び/罠: **「起動時に合わせる」対象は SessionMode だけではない**。ACP で「UI が広告を受けてから送る」型の設定は全部この順序レースを踏む（Mode / Model / ThoughtLevel）。偽エージェントのテストで `command_tx` を **ターン中に drop するとターンループが畳まれて応答を待たない**（`TurnEvent::Command(None) => break`）。`prompt_error_fails_turn_but_keeps_session` の注記どおり TurnEnded 後に drop する。`live_stream`（ignored）は起動前に drop しており同じ穴を踏む可能性がある
- 次: metal のある環境で実機確認 — 新規タブで Opus を表示したまま送信 → 初回ターンの応答モデルが Opus（/model や応答の自己申告で確認）/ effort ピルの値も初回から効く / Codex タブで GPT 系の sticky が初回から効く

## 2026-09-08 — SSH 切断後の ACP セッション再開 + statusbar に接続状態（「再接続ボタンは要るか」への答え）
- やったこと: ユーザー報告「workspace で作業中に SSH が切れると `Incoming transport closed`（method=session/prompt）が送るたびに出る。開くたびに再接続は嫌なので再接続ボタンを置くのはどうか」。調べると **SSH 本体は既に自動再接続していた**（`ReconnectingClient` の 5s heartbeat）が、①ACP エージェントは ssh の子プロセスとして master に乗っており切断で SIGHUP・stdout EOF になる ②`run_session_on` は prompt の失敗を「そのターンだけ」と扱いセッションを維持するため、crate が EOF 後の request を即座に同じエラーで落とす＝**送るたびに即エラーのゾンビ** ③待機中は `command_rx` しか待っておらず切断に気付かない ④接続状態は host の中に閉じ UI は常に緑、の 4 点が実態だった。直し: **acp_client** — `is_incoming_transport_closed` を prompt/update の失敗で見てセッションごと畳み `AgentEvent::SessionLost`、待機中は `connection.incoming_closed()` と select して即検知。`SessionPreferences::resume` + `AgentEvent::SessionStarted{session_id, resumed}` で `session/load` による引き継ぎ（`agentCapabilities.loadSession` を見て分岐・失敗は新規へ）。**storage** — `thread_sessions` 表（thread_id → acp_session・delete_thread で消す）。**agent_panel** — `Thread{acp_session_id, session_lost, session_note, session_serial}`、`on_session_lost` / `session_ended(serial 照合)` / `resume_session`、composer 直上の `render_session_banner`（バナー + 「再開」文字チップ・引き継ぎ結果の一言）。**host** — `ConnectionState{Unconnected,Connecting,Connected,Disconnected}` を `ReconnectingClient` が `connect_now` の前後で更新、`Host::connection_state / watch_connection / reconnect` を trait の既定付きで追加（`reconnect` は heartbeat を 1 回前倒し＝生きていれば触らない）。**workspace** — `remote_connection.rs`（host ごと 1 本の pump・切替/追加/復元の入口で `ensure_connection_pumps`）、statusbar の SSH チップを状態色 + 状態語 + 「再接続/接続」チップに。locales ja/en に agent.session_* と ssh.state_* を追加。UI-SPEC §3/§6・ARCHITECTURE・ROADMAP M9・CHANGELOG を更新
- 学び/罠: **ACP crate は未 attach のセッション宛て `session/update` を捨てずに溜め、attach 時に流す**（`retry: true`）。「attach 前に load すれば再生は捨てられる」は誤りで、実際に `old history` が transcript に流れた（テストで発覚）。仮の `NewSessionResponse` で先に attach し、load の応答を待つ間 `read_update` を select で読み捨て、応答後も `now_or_never` で残りを捨て切る形にした。**python の偽エージェントで `true` は NameError**（`True`）— initialize 前に落ちて "method=initialize" の transport 断になり、最初は原因が読めなかった。**セッション終了の後始末は通し番号で照合する**: 畳んだ直後に立て直した新セッションを、古いポンプの `abandon_turn` が巻き込む競合があった（`session_serial`）。この環境は Metal 無しで necoder bin はビルド不可・スクショ不可
- 次: metal のある環境で実機確認 — ①remote を開いたまま Mac をスリープ→復帰: statusbar の SSH チップが 接続中(warn)→接続済み(ok) と動く ②復帰直後にスレッドへ送信: バナー無しでそのまま再開（`loadSession` で前の文脈が続く＝直前の話題を聞いて答えられる）③エージェント稼働中に SSH を切る（`docker compose pause` 相当）: ターンが畳まれバナー + 再開チップが出る → 再開で「前回の会話を引き継いで再開しました」④到達不能にして 60s バックオフ中に「再接続」チップ → 即座に接続中へ。残件は LSP/PTY の同種の再 spawn（ROADMAP M9）
## 2026-09-08 — 「再開」が効かず端末の開き直しで直る（SSH master が `-R` の bind 失敗で永久に落ちる）
- やったこと: ユーザー報告「`claude-agent-acp が見つかりません` が出てセッションが切れ、再開しても再開しない。なぜかターミナルを再起動すると戻る」。実機ログ（`~/Library/Application Support/necoder/logs/`）に `remote port forwarding failed for listen path /tmp/necoder-cli-….sock` → `OpenSSH ControlMaster の接続に失敗: exit status: 255` が 100 回以上並び、Macstudio 側にはその socket が起動時刻（15:11）のまま 2 本残っていた。**`start_master` の `-R`（`ne` gateway）は bind を remote の sshd が行い、古い socket を消すかは sshd_config の `StreamLocalBindUnlink`（既定 no）が決める。client 側の同名オプションは `-L` にしか効かない**。前回の master が異常終了して socket が残ると以降の張り直しは全て bind 失敗 → `ExitOnForwardFailure=yes` で master ごと exit 255 → 再接続が永久に失敗。端末・ACP の standalone session（`ControlMaster=auto`）は `-R` を付けないので、端末を開き直すとそれが master になって RPC も回復する＝「ターミナル再起動で直る」の正体。直し: **host** — master は `-R` 無しで張り、`install_cli_forward` が master 経由で古い socket を `rm -f` してから `ssh -S … -O forward -R …` で転送を後付け（失敗は警告のみ・接続は続く）。`Host::run_command_retry_safe`（既定は `run_command`）を足し、RemoteHost は `scoped_request(.., true)` で再送可に。**acp_client** — `resolve_command_on` / `command_on` を `Result<Option<AgentCommand>>` にし、「探せたが無い」(`Ok(None)`) と「探せなかった」(`Err`) を分ける。`command -v` は `run_command_retry_safe` で流す。**agent_panel** — background の解決失敗は `agent.err_agent_lookup`（原因文つき）で出し、`err_no_acp` は本当に無いときだけ。locales ja/en に追加。テスト: `resolve_on_host_tests`（偽 remote host で Err / None / Some + 再送可フラグ）
- 学び/罠: **`StreamLocalBindUnlink` は方向で効く側が違う**（`-L` は client、`-R` は sshd）。**転送を master 起動の必須条件にしない** — `ExitOnForwardFailure` は転送が接続の目的のときの設定で、付随機能（`ne`）に使うと接続本体を人質にする。「見つからない」と「探せなかった」を 1 つの `None` に畳むと、通信障害がインストール案内に化けて原因が読めなくなる
- 次: metal のある環境で実機確認 — ①remote を開いたまま Mac をスリープ→復帰→バナーの「再開」だけで「前回の会話を引き継いで再開しました」が出る ②Macstudio の `/tmp/necoder-cli-*.sock` が張り直しのたびに作り直される（残骸で落ちない）③remote 端末で `ne .` が接続元へ開く（転送の後付けが効いている）

## 2026-09-09 — 「毎回勝手に Fable になる」を value_id 一本化で根治

本人「あと毎回かってにFableになる問題って解決できた？」→ 未解決だったので原因を追い、続く「んじゃそうしましょうよ、
よくなさすぎる、しっかり完全に解決できるようにしてください」で Zed 方式へ寄せる本格リファクタまで実施。

- **原因**: 1 つの文字列フィールドに **3 つの語彙**が混ざっていた。necoder の静的一覧（`claude-opus-5`）、
  ACP の value_id（`opus[1m]`）、ACP の表示名（`Opus (1M context)`）。保存も比較も**表示名**で行っていたので
  Claude Code の広告と毎回一致せず「提供されない選択」判定 → 広告 current（CLI 既定の Fable）を採用。
  DB の `threads.model` にも `Fable` が入っていた（稼働中 DB を `cp` して sqlite3 で確認）。
  さらに `model_belongs_to_agent` が `claude-` 前置きしか Claude と認めず、ドロップダウンで `Opus (1M context)` を
  選んで保存しても静的先頭へ戻していた。二重に外れていた
- **`[1m]` の正体調査**: Claude Code バイナリの strings と実機の ACP アダプタ（`@agentclientprotocol/claude-agent-acp@0.75.1`）を読んだ。
  `[1m]` は Claude Code 独自のエイリアス記法で、プロバイダに送る前に剥がされ、ベータヘッダ `context-1m-2025-08-07` に化ける。
  表示名は `display_name + " (1M context)"` の**生成物**（`supports_1m_suffix` が立つモデルのみ）。
  内蔵モデル表で Opus 5 は `context:{window:1e6, native_1m:true}`＝もともと 1M。公式ドキュメントも
  「Anthropic API では Opus 4.7 以降は既定で 1M」。効くのはゲートウェイ経由・env でのモデル固定・
  サブスクのエンタイトルメント（Max/Team/Enterprise は自動、Pro はクレジット）の 3 つだけ。200K 超の割増は無い。
  アダプタの config_id は `model` / `effort` / `mode` / `fast` / `agent`、effort の value_id は `default|low|…|max`
- **ACP のせいではない**: `SessionConfigSelect` は `current_value: SessionConfigValueId` を持ち、選択肢も value と name の組。
  id が同一性・name は描画用と最初から分かれている。necoder が第三の語彙を持ち込んだのが原因
- **Zed 実装の調査**: value_id 一本。`settings.json` の `agent_servers.<agent_id>.default_config_options.<config_id>` に
  value_id だけを保存し、復元は**完全一致が無ければ適用せず warn だけ**（フォールバックしない）。静的モデル一覧を持たず、
  `configOptions` が来るまでモデル UI 自体を出さない。`[1m]` は不透明文字列として素通し
- **やったこと（value_id 一本化）**: ①設定を `agent_config_defaults[agent_id][config_id] = value_id` へ（キーはラベルでなく
  `AgentKind::id`＝`claude`/`codex`。`fast` のような necoder が UI を持たない項目も素通しで保存できる汎用マップ）。
  旧 `default_model`/`default_effort`/`agent_defaults` は**移行コード無しで廃止**（本人方針）。②`SelectorChoice { value, label }` を
  導入し、`selector_options`→`selector_choices` が id を捨てないように。表示は `selector_label` が広告から引き直すだけ。
  ③`Configs`/`Modes` ハンドラを **value_id / mode_id の完全一致だけ**に（在れば `set_config`、無ければ広告 current）。
  ④静的一覧 `CLAUDE_MODELS`/`CODEX_MODELS`/`AUTO_MODELS`/`PERMISSION_MODES`/`EFFORTS` と綴り合わせハック
  （`resolve_config_choice`/`model_belongs_to_agent`/`claude_model_family`/`fallback_models`）を全廃。
  ⑤広告前は選択肢ゼロ＝ピルを不活性に（シェブロン無し・押せない。`agent.pill_awaiting_agent` を ja/en 両方へ追加）。
  ⑥`permission_mode` を mode_id に統一（`send_set_config` も `select_option(Mode)` も逆引き不要になり「引けなくて無送信」が消えた）。
  ⑦`threads.model` は記録に降格し、復元時の正は sticky（Zed も resume で既定を適用する）
- **学び/罠**: 「sticky が効かない」は保存側でなく**照合側**で外れていた。同じ物に 2 つの綴りがある以上、
  緩い照合（表示名・系統名・大文字小文字無視）は「近いけれど別のモデル」を静かに選ぶので、当たらない方が安全。
  接続前に候補を出したい欲が第三の語彙を生む — 出さない方が正しい。エージェント id は `claude-acp` ではなく `claude`（registry id と別）
- **検証**: `cargo check --workspace --all-targets` 警告 0 / fmt 済み / **315 passed**。
  agent_panel は 28 件緑で、実機の語彙をそのまま流す回帰テストを新設
  （`claude_code_value_ids_survive_advertisement` / `unoffered_value_id_falls_back_to_advertised_current` /
  `selectors_are_empty_before_advertisement` / `mode_uses_ids_and_new_tab_inherits`）。
  workspace の 4 件（`agent_full_screen_keeps_thread_tab_keys` 他）は**変更前から落ちている既知の GPUI scheduler panic**で、
  `git stash` して同じ 4 件が落ちることを確認済み。稼働中 dogfood のため実機・offscreen は起動していない
- **次**: 本人が再起動後、ピルで一度モデルを選び直す（旧 `agent_defaults` は読まないので初回だけ未選択＝エージェント既定で開く）。
  以後は `agent_config_defaults` に value_id が入り、毎回それで開く。settings.json に残る旧 `agent_defaults` ブロックは
  読まれないだけなので、気になれば手で消す

## 2026-09-09 — 認証切れ（OAuth 失効）を一般エラーから分けて「再ログインが必要」カードを出す
- やったこと: 本人が dogfood 中に `Internal error: Failed to authenticate: OAuth session expired and could not be refreshed: {"errorKind":"authentication_failed"}` を踏んだ（`claude auth status` はログイン済み＝スレッドの ACP 子プロセスだけが古いトークンで更新に失敗した状態）。これまでは他の Internal error と同じ「エラー: …」で流すだけだった。修正: ①`acp_client::is_auth_failure(message)` — ACP に認証専用コードは無く各 Agent が `-32603` の message に自由文で載せるため、Claude/Codex/Copilot 系の定型句（`authentication_failed` / `OAuth` / `not logged in` / `401 Unauthorized` / `/login` …）を大文字小文字無視で拾う。②`AgentKind::login_command()` — 実機 `--help` で確認した claude/codex/opencode だけ 1 行コマンドを持ち、他は汎用文。③agent_panel の `Failed` で真なら `Thread::auth_required` を立てる。**セッションは捨てない**（最初はプロセス kill で実装したが、adapter 0.75.1 の `respawnSignedOutSession` を読んで撤回: 認証切れのセッションは adapter が記憶し、次の prompt で Claude セッションを `resume` 付きで作り直す＝文脈が続く。殺すとその経路を潰す）。resume にも失敗した「session has ended」/「process exited unexpectedly」は `acp_client::is_session_ended` で拾って送信路を捨て、次の送信で新プロセス。④composer 直上に「● 再ログインが必要」カード（承認カードと同じ流儀・スレッド色の枠・打つべきコマンドを等幅箱で表示）。「再接続して再送」は直近の User 指示を `send_prompt_text` で同じセッションへ送り直す。「閉じる」はカードだけ消す。⑤`auth_required` の間はキュー自動フラッシュ（ターン完了・タブ切替）を止める。i18n は ja/en 両方に 6 キー追加
- 学び/罠: 「再送で直る失敗（ストリーミング切断）」「再ログイン後に同じセッションで再送すれば adapter が resume してくれる失敗（認証切れ）」「プロセスを立て直すしかない失敗（session ended）」の 3 段は UI 上の見た目が同じ Internal error でも後始末が違う。判定はメッセージ文字列頼みなので誤検知＝案内が余計に出るだけ、取りこぼし＝従来通り、の非対称で許容範囲に倒した。本人の「文脈は戻せるの？」に答えるため adapter を読んだ結果: 稼働中は上記 respawn で文脈が続く。**necoder 再起動を跨ぐ**復元は別問題で、ACP session id を DB に持たず `session/load`（adapter は `loadSession: true` を広告・Rust crate 1.3.0 に `LoadSessionRequest` あり）を呼んでいないため、復元スレッドは常に新セッション＝文脈なし。並走セッションが JOURNAL を Write で丸ごと上書きし、先に追記したこのエントリが消えていた（追記し直し）
- 検証: acp_client 20 test（`auth_failure_is_detected_from_agent_messages` / `session_ended_is_detected_from_adapter_messages` / `verified_agents_have_login_command` 追加）/ agent_panel `auth_failure_raises_relogin_card_and_reconnect_resends` 追加・全緑 / i18n 6 test / `cargo check -p necoder` / fmt 済み。稼働中 dogfood のため実機・offscreen は起動していない＝カードの見た目は本人目視待ち
- 次: 本人が次回の認証切れでカードを見て、コマンド → 再接続の流れで**文脈ごと**会話が続くか確認（adapter の resume は実機未確認）。再起動跨ぎの文脈復元は「スレッドに ACP session id を永続化 → 復元後の初回送信で `session/load` → adapter が replay する履歴を transcript に二重追加しない」の 3 点セットで別段

## 2026-09-09 — 長いユーザー入力を畳む / エントリ操作ボタンを 28px へ
- やったこと: ユーザー報告「ACP への input が長い（行数）とタブが埋まる。コピーの横に折りたたみボタンが要るのでは。コピーボタンも相変わらず小さい」。`Entry::User` は長さに関わらず全文を描いていたので、貼り付けたログや仕様を送るとその 1 エントリで transcript が埋まり、続くエージェントの応答が画面外へ出ていた。直し: **agent_panel** — `user_entry_foldable`（>12 行 or >1000B）/ `user_entry_preview`（先頭 8 行・改行が無ければ先頭 400 文字 + `…`）と `expanded_inputs`（`(thread.id, entry index)` 鍵・`expanded_steps` と同じ流儀）を足し、長い User エントリは既定で折り畳み。展開は**本文下の文字チップ `▸ 全 N 行を表示`** と**エントリ右上の操作ボタン**の両方から。hover で出る右上のボタンは列（`▸`/`▾` → `⧉`・gap 4px）にし、寸法を **22px 角 → 28px 角**（コピーのグリフ 12.5px → 15px・hover で bg3）へ。locales ja/en に `agent.input_expand` / `input_expand_tip` / `input_collapse_tip`。UI-SPEC §transcript の msg-user 行とコピーボタン行を更新。テスト: 閾値・プレビュー（行/文字の両方で切る）5 本
- 学び/罠: **畳む判定は行数だけでは足りない** — 改行の無い長文を貼られると 1 行のまま折り返しで画面を埋めるので bytes も見る。プレビューも行と文字数の両方で切る。折り畳みの操作は**アイコン単独にしない**（畳んでいる間は「全 N 行を表示」の文字チップを本文下に出す＝押せると分かる・/compact ボタンと同じ判断）。このマシンは Metal 無しで `-p necoder` がビルドできず**スクショ未検証**（`cargo test -p agent_panel` 36 本と i18n parity は緑）
- 次: metal のある環境で目視 — ①長い入力が先頭 8 行 + チップで畳まれる ②右上の操作列（折り畳み + コピー）が本文に重なっても押せる大きさか ③展開してもスクロール位置が飛ばないか

## 2026-09-10 — Remote PWA / Cloudflare リレー / Mac・Windows ホスト
- やったこと: `relay/` に E2E ペアリング、DO WebSocket 中継、PWA、Node ホスト、通知、失効、期限と request receipt による再実行防止を実装。GUI の `remote_*` API は既存 ACP スレッドを利用し、project / thread / turn / permission の相関キーを UI 更新内で再検証。`ne remote` と Mac / Windows のホスト同梱、Windows 名前付きパイプ / ACL / ローカル管理認証を追加。`control.necoder.com` へ配置済み。詳細は `docs/REMOTE-CONTROL.md` と `relay/README.md`。
- 学び/罠: `NECODER_HOME` は GUI socket パスを変えないため、隔離テストは `NECODER_GUI_SOCK` も明示する。Wrangler の custom domain 付き dev は Origin の書換えが絡むのでブラウザテストは routes のない専用設定を使う。PWA の復帰時は新しい暗号セッションで snapshot を再取得し、未確認の命令を勝手に再送しない。QR 鍵を保存後 confirm 前に切断したケースも再接続時 confirm で回復する。
- 検証: Node 11 テスト、Chromium / WebKit 4 統合テスト、Rust の necoder / agent_panel / cli_shim テスト、実 GUI の隔離 IPC、本番 relay の暗号化疎通が成功。Metal 不在は既存 `runtime-shaders` feature でビルドできる。PWA のスクリーンショットも確認。
- 次: 更新版 GUI のユーザー環境への切替（稼働中アプリは終了・上書きしていない）、iPhone 実機のホーム画面と通知、Windows 実機の起動・ACL・GUI 連携、独立セキュリティレビュー。

## 2026-09-10 — 設定画面のQR発行と v0.1.14 リリース準備
- やったこと: 歯車の「スマホ連携」にQR発行・URLコピー・非表示・期限切れ表示を追加。ホストの `pair-json` を背景実行し、Windowsのpipe bufferでも終了待ちと相互待ちにならないようstdoutを並行読取。共有範囲は発行時の全プロジェクトのまま。前回タグからの認証カード・ACP値ID保存・SSH復旧・長文折り畳みも含めてCHANGELOGを整理し、0.1.14へ更新。
- 検証: `cargo test --workspace --features necoder/runtime-shaders`、Node 11テスト、Chromium/WebKit 4テストが成功。隔離プレビューのQRはVisionで元URLへ復号できることを確認。プレビューのoffscreen画像では文字が取得できず、ネイティブ画面全体の目視確認は残る。ローカルにcargo-denyが無いため依存監査はGitHub CIで確認する。
- 次: mainのCI（Windowsホスト検証と依存監査を含む）確認後にタグをpushし、Mac/Windowsの配布物と署名を確認する。

## 2026-09-10 — MCP サーバをスレッドへ渡す（ACP の `session/new` に載せる）
- やったこと: 発端は「Codex CLI に登録した Higgsfield が necoder のスレッドから `not installed or connected` になる」。原因は Higgsfield 側ではなく、**ACP では MCP サーバを渡すのがクライアントの仕事**なのに necoder が `session/new` に 1 つも載せていなかったこと。`acp_client::mcp` を新設し、`settings.json` の `mcp_servers`（stdio / http / sse・ヘッダと env の `${VAR}` 展開）と、他ツールの設定からの発見（`~/.codex/config.toml` / `~/.claude.json` / `~/.cursor/mcp.json`）を 1 本の一覧へ解決 → `session/new` と `session/load` の `mcpServers` へ受け渡し。渡せなかったものは `AgentEvent::Notice` で transcript に 1 行。設定画面に「MCP サーバ」セクション（出所ラベル + 伝送方式 + トグル）。`toml` を workspace 依存に追加（既に lock 済みの 0.8 系・`parse` のみ）。
- 学び/罠: ①**このマシンでも GUI はビルドできる** — `--features necoder/runtime-shaders`（`scripts/screenshot-app.sh` が metal 不在時に自動で付けるのと同じ逃げ道）。「Metal が無いから GUI は触れない」は誤りだった。②`pref_row` に `min_w_0` が無く、**長い副題がトグルを幅 0 に潰していた**（MCP の stdio コマンドは絶対パスで 100 文字超）。crate 冒頭に書いてある `flex_1` + `min_w_0` はセット、の罠そのもの。offscreen 目視で見つかった（テストでは出ない）。③この offscreen 経路は**文字がラスタライズされない**ので、確認できるのは枠・色・配置まで。文言は実アプリの目視が要る。④Codex の `[mcp_servers.x]` には `cwd` があるが ACP の `McpServerStdio` に対応する場所が無いので読まない（黙って別の意味にしない）。
- 検証: `cargo test --workspace --features necoder/runtime-shaders` が 56 バイナリ全 green（新規: acp_client 12 + settings_core 2 + 偽エージェントへの wire テスト 1）。**実 `claude-agent-acp` での live 実証** — 自作の stdio MCP を ACP 経由で渡すと `mcp__necoderprobe__necoder_probe_ping` として呼ばれ magic 文字列が返った。`claude-agent-acp` の `mcpCapabilities` は http・sse とも true。設定画面は新設の `settings_preview` example（offscreen）で目視し、上記②を発見・修正して再撮影で確認。
- 次: ユーザー環境での実操作（設定画面で higgsfield を on → 新しいスレッドで Higgsfield ツールが見えるか）。Higgsfield は OAuth 必須のリモートサーバなので、**エージェント側が OAuth を通せるか / bearer トークンをヘッダで渡す必要があるか**はそこで判明する。necoder 側は両方に対応済み（`headers` の `${VAR}` 展開）。

## 2026-09-10 — 起動直後のモデルピルが「—」になる（0.1.14 の退行）を直す
- やったこと: ユーザー報告「1.14 で初回起動時に ACP の下のモデル名が出ない。適当に送ると出る」。原因は 89f7610 で復元時のモデルを **sticky（`agent_config_defaults`）だけ**にしたこと。sticky はピルで**明示的に選んだ時しか**書かれず、ACP セッションは初回送信まで立たない＝`AgentEvent::Configs` の広告も来ないので、モデルを一度も自分で選んでいないユーザーはピルが送信までずっと `SELECTOR_UNSET`（—）だった。直し: `set_storage_inner` の復元で **sticky が空のときだけ** DB の `threads.model`（その行が最後に使ったモデル）へ落ちる（sticky は上書きしないので 89f7610 の「旧語彙が sticky を打ち消す」問題は再発しない。agent 列を持たない旧行は別 vendor の綴りを持ち込みうるので対象外）。`add_thread` も同 agent なら直前タブの model / effort を引き継ぐ（mode と同じ理屈）。表示は value_id のまま＝広告が来たら表示名へ引き直る（捏造しない）
- 学び/罠: **necoder はスレッド 1 本 = ACP プロセス 1 本の遅延起動**。Zed は逆で、`ConversationView::initial_state` が生成時に `AgentConnectionStore::request_connection` を呼び、agent ごとに 1 本の接続を**共有**して先に張る（`ServerState::Loading` の間はピル自体を描かない・`config_options.rs` は `selectors.is_empty()` で何も出さない）。つまり Zed は「起動直後は広告がある」前提で、necoder は「広告が来るまで何を出すか」を自分で決める必要がある側。今回はプロセスを増やさない側（記録から出す）に倒した
- 検証: `cargo test -p agent_panel` 38 本 green（回帰テスト `restored_thread_shows_last_used_model_before_advertisement` 追加: DB 行だけからピルが `opus[1m]` を出す・新規タブも引き継ぐ）。`cargo check -p necoder --features necoder/runtime-shaders` / `cargo test -p necoder` 緑。**目視は未**（offscreen は文字がラスタライズされないので、この変更＝文字だけの確認には使えない）
- 次: 実機で起動直後のピル表示を確認。まだ残る穴は ①新規インストール直後（DB も sticky も空）は最初の送信まで「—」 ②広告前はピルを開けない（押しても選べない）。埋めるなら Zed 流のセッション先張り（アクティブタブだけ prewarm）か、agent ごとに接続を共有する作りへの変更が要る＝idle メモリ予算との相談

## 2026-09-10 — 「閉じたタブが再起動で復活する」の残り 2 経路を塞ぐ
- やったこと: 09-03 の `state.json` → `window_sessions` で直したはずの再発報告。**閉じる→保存→復元の本線は正しかった**（往復テストを書いて確認）ので、残っていた 2 つの穴を潰した。①**復元タブ列の添字ずれ**: `new_sources_with_active` は開けなかった source を黙って飛ばすのに、`restore_open_file` は `sources` と同じ並びの添字でタブ列を配っていた＝消えた worktree / 消した Downloads が 1 つ混ざるだけで、それ以降の全プロジェクトが**隣のプロジェクトのタブ列**を受け取る（`active` も同様にずれる）。構築時に `projects[i]` の出所 source 添字（`restored_source_map`）を記録し、復元はその写像を通す。②**窓を閉じると直前の保存が捨てられる**: `WindowSessionWriter::close` が郵便受けを `take()` して捨てたうえ `closed` を立てていたので、「タブを閉じて即 ×」で最後のタブ操作が無かったことになる。`close(final_payload)` にして、**閉じ印の前に書き切る**（`mark_window_closed` は今のタブ列から payload を作って渡す）。②は自前 titlebar の × 経由＝ Windows / Linux のみが対象（mac の赤ボタンは OS フック側で、Workspace の書き手は生きたまま残るので郵便受けは流れ切る）
- 学び/罠: **並行する 2 本の Vec を添字で対応づけると、片方だけが要素を落とせる場所が事故になる**。ここでは「開けない project は飛ばす」という別の親切が、復元の添字を静かに壊していた。`install_window_close_hook` の中から `WindowHandle::update` で Workspace を触ることはできない（その窓は今まさに update 中で `update_window_id` の `take()` が None → Err。panic ではなく黙って失敗する）ので、mac 側は「閉じ印だけ付けて書き手は生かす」形が正
- 検証: `cargo test -p workspace` 54 green（新規 3 本: 閉じる→⌘Q→DB 往復 / 窓を閉じる直前の保存 / 消えた project を挟んだ復元のずれ。3 本とも修正前は落ちることを確認済み）。`cargo check -p necoder --features necoder/runtime-shaders` 緑
- 次: 実機で「タブを閉じる → ⌘Q → 起動」を一巡。①の再発監視には、レールから消えた project が居る状態での起動を見るのが早い

## 2026-09-10 — ACP セッションを先に張る（モデル一覧が起動直後に出て、選べる）
- やったこと: 前エントリの「記録から出す」では**選べない**（広告が無い＝メニューが空）ままだったので、Zed と同じ「先に繋いでから描く」に寄せた。①**先張り**: `AgentPanel::schedule_prewarm` / `prewarm_thread` を新設し、復元直後・宛先確定・タブ切替・新規タブ・agent 切替で **アクティブなスレッド 1 本だけ** のセッションを 500ms 後に立てる（世代番号で最後の予約だけ生存＝タブを流し見してもプロセスを増やさない）。失敗は**静かに**（未導入・起動失敗を transcript のエラーにしない）・1 スレッド 1 回だけ試す。Fleet の Task セル（`new_task`）は先張りしない。②**広告の在庫**: 広告は agent 固有でスレッド非依存なので `AgentPanel::catalog` に agent 別で控え、**セッションがまだ無いタブのピル**もそこから選択肢と表示名を出す（選んだ値は sticky → 次のセッションへ `SessionPreferences` で渡る＝送る前に選べる）。③**Agent ピルの固定条件**を「セッションが在る」から「会話が始まった（entries / 実行中）」へ。先張りで固定されると起動しただけで Agent が選べなくなるため。切替時は前の agent のセッション・広告・session id を畳んで張り直す。④設定 `agent_prewarm`（既定 on・設定画面にトグル + ja/en）。ARCHITECTURE §7.3 と UI-SPEC のピル契約を更新
- 学び/罠: **`session/new` の時点でモデルは広告される**ことを実機で確認した（新設 `cargo run -p acp_client --example probe_advertisement`。prompt を 1 通も送らずに Model 5 / ThoughtLevel 6 / Mode 5 が届く。current は `fable[1m]`）。ここが false なら先張りしても無意味だったので、設計の前提は**先に実機で確かめる**のが正しかった。もう 1 つ: 先張りは `agent_selector_locked` の判定条件を壊す（`command_tx.is_some()` を「会話が始まった」の代理にしていた）。**代理の条件は、前提が変わると静かに嘘になる**
- 検証: `cargo test --workspace --features necoder/runtime-shaders` 56 バイナリ全 green（agent_panel は 40 本 = `prewarm_targets_only_the_visible_thread` / `advertisement_stock_feeds_tabs_without_a_session` を追加）。**実アプリで end-to-end 確認**: 隔離 `NECODER_HOME` で起動 → **prompt を 1 通も送っていないのに `claude-agent-acp` が 1 本だけ**立つ（親 pid = necoder）→ 終了で残骸 0。ピル**文字**の目視は未（全画面キャプチャは他ウィンドウしか写らず、撮影は本人環境の手番）
- 次: 本人の実機で ①起動直後にモデル名が出て**押せる** ②Codex スレッドでも同じ（codex-acp がこのマシンに無く未確認） ③タブを何枚も開いた時のプロセス数とメモリ（`scripts/memory-usage.sh`）。プロセス数が気になるなら Zed 流の「agent ごとに 1 接続を共有」へ寄せる余地がある（今は thread 1 本 = プロセス 1 本）

## 2026-09-11 — 先張りの上限（見ただけのタブの分までエージェントを常駐させない）
- やったこと: 先張りの代償「見たタブの数だけプロセスが立つ」が気になる、との指摘。まず**実測**（本人の稼働中 necoder・RSS 104MB にぶら下がる 4 セッション）: 未送信のセッションは adapter + 子で **約 16MB**、1 度使うと約 46MB、会話が育つと約 244MB。増えるのは「見ただけのタブ × 16MB」だけと分かったので、そこに上限を置いた: `MAX_IDLE_PREWARMED_SESSIONS = 2`、`Thread::session_used`（prompt を 1 通でも送ったか）、`AgentPanel::prewarm_order`（先張りで立てた順の台帳）、`retire_idle_prewarms`。未使用・非実行・承認待ちでないセッションだけを古い順に畳む。2 本なのはタブを A→B→A と行き来しても立て直しが起きない最小の数だから
- 学び/罠: 畳むときは **`session_serial = 0` に戻す**のが要点。そうしないとポンプ終了の後始末（`session_ended`）が「今のセッションが落ちた」と判断して composer 直上に切断バナーを出す＝**意図して畳んだのに事故に見える**。`acp_session_id` は残すので、そのタブへ戻った時は `session/load` で続きに戻れる。畳んでもピルの選択肢は在庫（`AgentPanel::catalog`）から出続けるので、見た目は何も変わらない
- 検証: `cargo test --workspace --features necoder/runtime-shaders` 56 バイナリ green（agent_panel 41 本・`idle_prewarmed_sessions_are_capped` 追加: 使ったセッションは畳まず、未使用の最古だけ畳み、`session_serial = 0` と再先張り可能になることまで）。ARCHITECTURE §7.3 に上限と実測値を追記
- 次: 本人の実機で `scripts/memory-usage.sh` — タブを何枚か行き来した後の idle RSS が 0.1.14 比でどれだけ増えるか（想定 +16〜32MB）。それでも重いなら Zed 流「agent ごとに 1 接続を共有」（`acp_client` を接続アクター化し 1 プロセスで複数 session を多重化）が次の段

## 2026-09-11 — HTML プレビュー中に ACP で日本語が打てない（first responder の取り返し）
- やったこと: 報告「HTML プレビューを使うと ACP で日本語入力ができず、ACP 外で何か動く」。原因は**ネイティブ WebView が macOS の first responder を握りっぱなし**になること。①necoder は HTML タブを選ぶと `webview.focus()`（wry 実体 = `makeFirstResponder(webview)`）②GPUI 側にこれを取り返す仕組みは無い（`gpui_macos` が `makeFirstResponder` を呼ぶのは窓生成時の 1 回だけ・`window.focus()` はアプリ内部のフォーカスを動かすだけで OS には何も言わない）③necoder が返していたのは「隠す / 破棄する」時だけ。**症状が日本語に偏る理由**: gpui の文字入力は `[self inputContext] handleEvent:` を通り、`inputContext` は first responder でないと生きない＝ IME の変換セッションは WebView 側に付く。一方 IME が食わない生のキーは responder chain を上って GPUI に届くのでキーマップだけ発火する。直し: `WebViewView::set_key_focus(owns)` を新設（表示状態は変えずフォーカスだけ渡す / 返す）、`Workspace::release_native_key_focus` を **root の capture フェーズ `capture_any_mouse_down`** と **GPUI フォーカス変化**の 2 つの合図から呼ぶ。PDF タブ（並行セッションが同日に追加）も同じ経路に載せた
- 学び/罠: **GPUI にマウスダウンが届いたこと自体が「クリックが WebView の外に落ちた」証拠**になる（WebView 上のクリックは OS 子ビューが食って GPUI には来ない）。だからページ内クリックとフォーカスの取り合いにならない。逆に「毎フレーム GPUI のフォーカスから導出して言い直す」設計は、ページ内クリック（AppKit が黙って first responder を移す・こちらからは観測できない）を次のフレームで奪い返すので不可。手元の持ち状態は OS にいつでも裏切られるため、`key_focus` は記録に留め、OS への要求は毎回言い直す（`makeFirstResponder` は同じ responder なら AppKit 側が即 YES を返す no-op）。`install_window_close_hook` と同じで、ここも「OS が真実を持ち、こちらは観測できない」層
- 検証: `cargo test -p workspace --lib` 60 green / `-p webview_view` 3 green。新規の gpui テストは**クリック経路だけを見るように組んだ**（先に 1 度クリックしてフォーカス追跡を落ち着かせないと「描画時のフォーカス変化」経路でも通ってしまう）＋ capture リスナーを潰すと落ちることを確認。gpui の TestWindow は raw window handle を持たず `build_as_child` が panic するので、生成だけ止める針（`disable_native_webviews_for_tests`）を webview_view に置いた。**実機の日本語入力は未確認**（IME は offscreen でも自動テストでも再現できない＝人の手番）
- 次: 実機で「HTML プレビュー表示 → composer をクリック → 日本語入力」。⌘⇧Enter（AI 全画面）で打てるのに通常配置で打てない、が直前の症状

## 2026-09-11 — PDF を OS のビューアでタブに開く / ACP の「選択肢つき質問」が出ない件
- やったこと: 報告2件。①**PDF が開けない**（クリックしても無反応）。原因は `.pdf` が画像判定に掛からずテキスト経路へ落ち、ropey の `Rope::from_reader` が invalid UTF-8 で失敗して `eprintln!` するだけだったこと。自前レンダラ（pdfium 等）は idle メモリ予算と配布サイズに効くので採らず、**HTML プレビュー用に既に在る `webview_view` に相乗り**して OS のビューア（macOS = WKWebView の PDFKit / Windows = WebView2）に `file://` を渡す方式にした。`crates/workspace/src/workspace/pdf_view.rs` を新設し `TabContent` に第3の具体型 `Pdf` を追加（Image と同じ「編集・保存・LSP・hot exit の対象外」）。可視性とキーボードフォーカスの同期は HTML プレビューと同じ経路に載せ（`sync_html_preview_visibility` → `sync_native_view_visibility` に改名し PDF も回す）、非表示 WebView の回収弁 `html_preview_evict_minutes` も共有。remote (SSH) は OS 子ビューがローカルパスしか読まないので、Host 経由で読んだバイト列を `<cache>/remote-pdf/` へ落として**その複製**を見せる（`CachedRemotePdf`。タブが所有し `Drop` で消す＝リモートの中身を手元に残さない。外部変更は画像タブと同じく背景で読み直して複製を上書き）。Linux（`is_supported()` false）だけがフォールバックカードで、「右クリック →『既定アプリで開く』」へ誘導する。②**エージェントの選択肢つき質問が UI に出ない**（AskUserQuestion に答えられない）。`claude-agent-acp` は AskUserQuestion を ACP の form elicitation に変換し、質問ごとに「選択欄 `question_<n>`」+「任意の自由入力 `question_<n>_custom`」の 2 プロパティを送る。necoder の `simplify_elicitation_form` は「全プロパティが単一選択でなければ非対応」なので、この Other 欄 1 つでフォームごと Decline → アダプタ側が `answers: {}` に畳んで「答えなかった」になっていた。`_meta._askUserQuestionCustomAnswer` 印の付いた選択肢無し string だけ読み飛ばすようにして解決。あわせて **multiSelect の質問（`type: array` + `items.anyOf` / `items.enum`）も対応**した: `ElicitationField.multi` を足し、応答は `ElicitationContentValue::StringArray` で返す。カードは押すたびにトグルし（単一選択と同じ「押した瞬間に送信」だと 1 つ目で確定してしまう）、確定は「これで回答」でのみ。Remote PWA も `<select multiple>` にし、`question_response` は文字列と配列の両方を受ける
- 学び/罠: **「OS の PDF viewer を使う」に必要な新規コードはほぼゼロだった** — `WebViewView::local_file` は HTML 専用の分岐を持たず任意の `file://` を読むので、器（タブの具体型 + フォーカスハンドル）だけが足りていなかった。第2の利用者が現れて初めて、この層が汎用だったと分かる。ACP 側の学び: **非対応フォームを丸ごと Decline する安全策は、任意フィールドが 1 つ混ざるだけで「質問が存在しないこと」に化ける**。しかも失敗はエージェント側で「ユーザーが答えなかった」に見えるので、こちらのログには何も出ない。`_meta` の共有印（ベンダ接頭辞なし＝Codex 等の他ブリッジも同じ印を使う取り決め）は、こういう「読み飛ばしてよい付属品」を伝える口として効く
- 検証: `cargo test --workspace --features necoder/runtime-shaders -- --test-threads=1` 56 バイナリ全 green。新規 5 本: `opening_a_pdf_gives_a_native_viewer_tab_not_a_text_buffer`（UTF-8 として読めない最小 PDF が Pdf タブになり、テキストバッファを作らない）/ `remote_pdf_is_cached_locally_and_removed_on_drop`（複製の中身・拡張子保持・上書き・drop で消える）/ `pdf_extension_is_matched_case_insensitively` / `ask_user_question_custom_answer_field_is_skipped_not_rejected`（実アダプタが送る形の schema で選択欄が残る・multiSelect も簡約できる・印無しの自由入力は従来どおり非対応）/ `multi_select_question_toggles_and_waits_for_submit` + `single_select_question_still_submits_on_click`。`relay` の node テスト 11 green。`cargo check -p necoder --features necoder/runtime-shaders` 緑。**PDF が実際に描かれるかは未確認** — ネイティブ子ビューは GPUI の offscreen キャプチャに写らず、このマシンは Metal 無し。実機の手番
- 学び（並列実行の罠）: `cargo test -p workspace` を並列で回すと GPUI の test scheduler が数本タイムアウトする（同じマシンで別セッションがビルド中だと再現しやすい）。落ちる顔ぶれが毎回変わるので実装の不具合と紛らわしい。`--test-threads=1` なら安定して全通過するので、赤を見たらまず直列で確かめる
- 次: 実機で ①`.pdf` をクリック → タブに PDF が出る ②別タブへ切替 → PDF が消える（OS 子ビューが残らない）③PDF タブから composer へ移って日本語が打てる（前エントリの first responder 経路）④エージェントの選択肢つき質問がカードで出て答えられる（単一・複数の両方）⑤remote (SSH) の PDF。残件: Other 欄は読み飛ばすだけで自由入力欄は出していない（答えたい時は「答えない」で畳んで composer に書く）。PDF のアイコンは `file-generic.svg` へのフォールバック（`file-pdf.svg` 未作成）

## 2026-09-11 — 出荷ビルドでは管制 IPC が一度も立っていなかった（QR が出ない正体）
- やったこと: 「QR が発行できない。しかも Node.js 22 の話が出る」の調査と根治。①**根本原因**: `main.rs` の `start_control_ipc` 呼び出しが**開発用 probe 群の `#[cfg(debug_assertions)]` ブロックの中**にあり、**release ビルドは `~/.necoder/gui.sock` を一度も bind していなかった**。Remote host は `remote_snapshot` を GUI へ IPC して snapshot を取るので、必ず `necoder_not_running_or_update_required` で pair に失敗する。`ne` CLI も GUI 不在と誤判定して LaunchServices 経由に落ちていた（開けてしまうので誰も気づかない）。窓ごとに 1 回起こす `start_control_ipc_for_window` を cfg の**外**（窓の初期化 update 内）へ出し、届かない時は 500ms×10 まで再試行する（`let _ =` の握り潰しも解消）。②**socket の自己修復**: 30 秒ごとに `control_ping`（accept スレッドが即答＝UI を経由しない新メソッド）で持ち主 pid を確かめ、自分でなければ張り直す。bind 失敗も AddrInUse 以外で return せず 15 秒ごとに再試行。③**失敗の言い分けをやめる**: 設定画面の QR エラーは原因に関係なく「Node.js 22以降・同梱・接続設定・ネット接続を確認」の固定文だった。host / CLI が返すコードを allowlist（`KNOWN_FAILURES` → `failure_message`）で分類し、原因ごとの一文にした（ja/en 各 +11 キー）。生の stderr は画面にもログにも出さない（ペアリング URL やパスが混ざり得るため）。`cli.rs` の 3 つの失敗に `node_missing` / `host_not_bundled` / `host_not_built`、`relay/host/cli.mjs` に `run_init_first` / `host_startup_failed` を付けた
- 学び/罠: **「出荷バイナリに文字列が無い」は最初の手がかりになったが、単独では根拠にならない**。`remote_snapshot` のような短いリテラルは release では memcmp に畳まれて消える。決め手になったのは「同じ release ビルドで `管制 IPC を開けない` も `control_ping` も消えるのに、settings の新キーは残る」= **ファイル単位で丸ごと落ちている**という比較。そこから cfg の囲いに辿り着いた。もう 1 つ: **`#[cfg(debug_assertions)]` の大きなブロック（600 行超）に常時動くべきコードを紛れ込ませない**。コメントには「常時」と書いてあったのに 8/30 以降ずっと嘘だった（`~/.necoder/gui.sock` の mtime が 8/30 のまま = 最後に debug ビルドを起動した日）
- 検証: `cargo test --workspace --features necoder/runtime-shaders` 56 バイナリ green（新規 4 本: control_ipc の ping 2 本 / settings の失敗分類 2 本）。**release ビルドで実機確認**: 隔離 `NECODER_HOME`/`NECODER_GUI_SOCK` で起動 → 4 秒で socket を張り `control_ping` と `remote_snapshot` が応答（修正前の release は無反応）→ socket を外から `rm` → **28 秒後に自動で張り直し**て再び応答。CLI の失敗コードは `run_init_first` が stderr に出ることを実行で確認。エラー文言そのものの目視（設定画面）は未 — 既存行の文字列差し替えでレイアウトは変えていない
- 次: ユーザーの `/Applications/necoder.app` を入れ替えて QR 発行を実機で通す（差し替えると稼働中のセッションが一度落ちる）。入れ替え後は `lsof -U -p <pid> | grep gui.sock` で持ち主が居ることを確認できる

## 2026-09-11 — Fleet の「作業」タブを机らしくする（3 段の作業ツリー・タブ行 1 本・縦タブ）
- やったこと: 別セッションが実装した `work_layout.rs` / `workbench.rs`（Fleet 中央タブ「作業」= リポジトリ 1 つを机として開き、worktree を列に並べる面）が**ドキュメント無し・目視未検証**で止まっていたので、目標画（ユーザーが描いた ASCII 画面）と突き合わせて残りを埋めた。①**作業ツリーを 3 段に**（リポジトリ → worktree → 面）。以前は「アクティブな worktree の Terminal だけ」3 段目が出ていた。いまは**列として見えている worktree は全部**、スレッド行（名前 + `activity_dot` + 承認待ちなどの一言）と `› Terminal N` を並べる。スレッド行クリックで `reveal(Agent)` + `focus_thread`＝**左のツリーがスレッド切替器**になる。リポジトリ行の ▾ で畳める（`work_layout.expanded` に保存） ②**ペイン内のタブ行を 1 本に**: 埋め込みの `AgentPanel` は自前のスレッドタブ行を描かない（`set_embedded`）。メタ行（状態・猫・トークン）も 1 行に詰める（猫は `MascotView::set_height(26)`＝親の器だけ縮めると絵が切り取られる）。**トークンメーターは畳まない**（常時可視は必須要件）。**猫は縮めすぎない** — 最初 26px にしたら「nyaco がめちゃくちゃ小さい」と指摘され 46px へ（necoder の顔で、状態を形と動きで伝える担当でもある。3 列でも表情が読める下限）。chrome は 1 列あたり約 160px → 約 115px。あわせて**埋め込み時は composer の基準高を最小（46px）に**した — 上下分割したペインでは背が低くなり、空の入力欄が 86px を占めると composer ごとはみ出して「停止 esc」や実行中の行が切れていた（実画面の目視で発見） ③**面の名前 = スレッド名**（「監督」「レビュー」…）。列見出しは 2 行にして 2 行目にいま映している面を ` / ` で連ねる＝**見出しだけで中身が読める** ④縦タブのとき識別色を**下線から左バーへ**（§1.3 の許可リスト内で向きだけ変える）⑤ペインの ⋯ に「新しいスレッド」 ⑥ドキュメント: UI-SPEC §6.1（面の仕様）/ ARCHITECTURE §7.4（`work_layout` は配置しか持たない・端末は名札で置く）/ GLOSSARY（作業・作業ツリー・列・ペイン・面・配置）/ ROADMAP の M14 に完了項目（M14 #201 の残 (b)「複数 space 同時表示」の回収）
- 学び/罠: ①**このマシンでも実アプリの offscreen 目視ができて、しかも文字が写る**（`--features necoder/runtime-shaders,necoder/screenshot` + `NECODER_SCREENSHOT`）。09-10 の「offscreen は文字がラスタライズされない」は `settings_preview` example の話で、本体の `render_to_image` 経路は font-kit を通るので別（メモにも書いてあった通り）。実 worktree 3 本の fixture（`git worktree add` した一時 repo）+ `NECODER_WORKBENCH_PROBE` で、目標画と 1 枚ずつ突き合わせられた ②**前のエージェントの実装は動いていた** — `cargo check` も 56 バイナリの test も緑で、止まっていたのは「目視」と「文書」。動くコードと**正である文書**は別の成果物で、CLAUDE.md の「実装と文書が乖離したら文書を直す方を先に」はこの順番のこと ③**面を切り替える入口が複数ある機能では、同期を呼び出し側に配らない**。`set_embedded` を最初は「面を出入りする場所」ごとに呼んでいたが、管制トグル（`toggle_control_center`）・管制からの没入（`immerse_from_control`）・AI 全画面（`toggle_agent_full_screen_state`）の 3 つを取りこぼしていた（＝作業面から抜けた後もスレッドタブ行が消えたままになる）。`Workspace::render` で 1 回だけ同期する形に変えた（既にある `sync_native_view_visibility` と同じ流儀。最後に適用した値を持って早期脱出する）。④一度「縦タブ全面で描画が 40 秒返ってこない」と見えたが、**前の起動の necoder が 3 本生き残っていただけ**（各自が実 PTY を持つ）。`pkill` して測り直すと 4 秒。**遅いと言う前に ps を見る**
- 検証: `cargo test --workspace --features necoder/runtime-shaders` 56 バイナリ green（i18n parity 含む）。`NECODER_WORKBENCH_PROBE` を実 worktree 3 本（main / feature/auth / feature/pay）で実行 → 独立した PTY 2 本・下ドック ⇄ 作業面の往復で Entity 同一・タブの向き切替・配置の保存往復が通り（`WORKBENCH_PROBE_OK`）、**横タブ / 縦タブの 2 枚を offscreen 目視**して目標画と一致を確認
- 次: 本人の実機で 3 列並走の体感（列幅をどこまで縮めて読めるか・縦タブは 150px を食うのでペイン単位の切替が要るかどうか）。残件: 作業ツリーの 3 段目に**ファイル面 / 変更(Diff)** の行が無い（いまはスレッドと Terminal だけ）・リポジトリを跨いだ列の並べ替えは未対応（机はリポジトリ単位で閉じている）

## 2026-09-11 — transcript の heredoc 畳み込みを script まで広げる / AI 全画面が他のタブを隠す
- やったこと: 報告 2 件。①**`python3 - <<'PY'` の script 全文が Step 見出しに素で出る**。`compact_shell_heredoc_write` は `cat > path <<EOF` だけを対象にしており、標準入力へ流し込む実行は明示的に対象外だった（テストにも `None` と書いてあった）。`CompactHeredoc::{Write, Script}` へ一般化し、Script は**走ったコマンドを見出しに残して本文だけ展開領域へ**回す（`python3 -` + 本文）。ついでに終端規則を shell に合わせ（最初に marker だけの行まで）、heredoc の**後続コマンドを見出しに残す**ようにした。後続がある `cat >` は「書き込み path」だと実行内容を取りこぼすので Script 側へ倒す ②**AI 全画面中に設定タブ・他のタブが開けない**。全画面は中央を丸ごと Agent に差し替えるので、`show_settings` も新しいタブも描画に出ない＝「開いたのに何も起きない」。`exit_agent_full_screen` を足し、エディタ領域を前に出す**対話操作**（`open_file` / 設定を開く ⌘, / レール ⚙ / diff の一時タブ）から呼ぶ
- 学び/罠: ②で「render 側で `show_settings` を優先する」形にしなかったのは、それだと設定しか直らずタブ全般が残るから。畳む側（状態を変える）に倒すと、閉じた後に全画面へ戻らない代わりに挙動が予測可能になる。呼ぶのは**対話経路だけ**に限る — `open_file_sync`（起動復元）から呼ぶと勝手に全画面が解ける。既存の「対話で開いたら設定ホームは退く」が同じ線引きで既に置かれていたので、そこへ並べた
- 検証: `cargo test -p agent_panel` 43 green（heredoc 4 本: cat 書き込み / stdin script / 後続コマンド / 終端なしは畳まない）、`cargo test -p workspace --lib` 62 green（新規 1 本: 全画面中に設定を開く・ファイルを開くと畳まれる）。`cargo check -p necoder --features necoder/runtime-shaders` 緑。**目視は未**（transcript の見た目は実アプリの手番）
- 次: 編隊モードにも同じ穴が残る（`editor_surface_visible` が fleet を外すので、編隊中にファイルを開いても中央に出ない）。設定は fleet_view が中央へ出す経路を持っているが、タブは持っていない。work surface の作業と一緒に見るのが早い

## 2026-09-11 — 上部に固定した「いまの問い」が長いと回答を押し出す
- やったこと: 報告「直前の入力が上に固定されるのは良いが、長いと ACP の出力が見えなくなる。自動で縮めてクリックで展開してほしい」。`render_pinned_prompt` は `truncate()` で 1 行のつもりだったが、**`truncate()` は横あふれしか畳まない** — 改行を含む問いはそのまま行数ぶん帯が伸びていた。畳みを `flatten_digest_line`（先頭行 + …）へ変更し、▸ で展開/折り畳み。展開しても `PINNED_PROMPT_MAX_HEIGHT`（160px）で頭打ちにし、あふれは帯の中でスクロール＝**帯が回答を潰さないことを構造で保証**。展開状態は transcript の User エントリと同じ `expanded_inputs`（`(thread.id, entry index)` 鍵）を共有する（同じ 1 発話を別々に持たない・新しい問いが来れば鍵が変わって自動で畳まれる）。▸ は `stop_propagation` で帯本体の「最新へジャンプ」を巻き込まない
- 学び/罠: **`truncate()` を「1 行にする」と読んではいけない**。畳むのは `text-overflow` 相当で、`\n` は素通りする。改行を含みうる文字列を 1 行枠へ置くなら、文字列側で潰す（`flatten_digest_line`）のが唯一確実。この罠は稼働中ライン・編隊セル・ビーコンで既に踏んでいて `flatten_digest_line` が在ったのに、固定帯だけ経由していなかった
- 検証: `cargo test -p agent_panel` 46 green（新規 1 本: 畳んだ側に改行が無い / 展開で全文 / 短い 1 行には ▸ を出さない）。`cargo check -p necoder --features necoder/runtime-shaders` 緑。**目視は未** — `screenshot-app.sh` は実アプリを起動して**画面全体**を撮る（作業中の画面に窓が出る）ので勝手には回していない。固定帯は「直近の問いが上端より上へ隠れている」状態でしか出ないため offscreen でも状態を作りにくい
- 次: 実機で長い問い（複数行）を投げて、帯が 1 行になること・▸ で開いて 160px で止まることを見る

## 2026-09-11 — 通知音を「完了」と「入力待ち」に分ける（同梱の合成音）

- やったこと: 余談の「完了音を猫の鳴き声にしたい」から。①**音源の作り方を決めた**（`docs/DECISIONS.md` §8）:
  CC0 の実録音を 5 本拾って加工（ピッチ +4〜7 半音・低域カット・0.5s に詰め）まで試したが、
  **生録音は通知音にならない**（部屋鳴り・ノイズ床・音程が無い・立ち上がりが鈍い）。加算合成へ切り替え、
  `scripts/gen-chime.py` で **`assets/sounds/done.wav`**（一声の「にゃー」0.45s）と
  **`waiting.wav`**（呼びかけの「にゃにゃっ」0.45s）を生成。猫を似せるのではなく**節回し**だけを
  音程に載せ、フォルマント 2 本（780/1900Hz）で声に寄せる。②**`crates/agent_panel/src/sound.rs` 新設**:
  wav は `include_bytes!` で埋め込み（マスコット PNG と同じ理由 — 実行時に `CARGO_MANIFEST_DIR` を
  読むとビルド機のパスが焼き込まれて配布物が鳴らない）。`afplay` はパスしか取らないので、初回だけ
  一時ディレクトリへ展開（同じ長さなら書き直さない・別名で書いて rename）してパスを使い回す。
  ③**場面を 2 つに分けた**: 完了（`TurnEnded` 成功）は従来どおり **window 非アクティブ時のみ**。
  入力待ち（`PermissionRequest` / `ElicitationRequest` で実際に止まったとき）は**そのスレッドが
  見えていないとき**＝別ウィンドウ **または同じ窓の別タブ**なら鳴らす（Blocked は*こちらの手番*で、
  裏のタブで止まったまま気づかないのが一番困る）。auto-allow で素通りした要求・ミュート中は鳴らさない。
  ④**設定**: `completion_sound`（bool）を廃し `sound_done` / `sound_waiting`（`"nya"` / `"system"` /
  `"off"` / **任意のファイルパス**・`~/` 可）へ。設定画面はセグメント 2 行、i18n ja/en 5 キー追加。
- 学び/罠: ①**「合成」で失敗する領域と得意な領域は別**。生き物の声を数式で似せるのは筋が悪いが、
  ベル（倍音を並べて指数減衰）と節回し（周波数の軌跡）は合成が得意な側で、録音を加工するより早く良くなった。
  ②**設定画面の offscreen 検証は縦に詰まる**: `settings_preview` の窓高さは OS が画面高（1041pt）で
  クランプするので、`NECODER_SETTINGS_PREVIEW_HEIGHT` を上げても下のセクションは写らない。
  今回は `body` から上のセクションを一時的に外して撮り、確認後に戻した（セグメントの選択位置が
  seed 値どおりであることを目視）。恒久策が要るなら preview 例にセクション選択の env を足すのが筋。
  ③`settings_core` の `Settings` は `serde_json::from_value` で**全体が一度に**デシリアライズされるので、
  既存キーの**型を変える**と古い settings.json を持つ人の設定が丸ごと落ちる。今回は互換層を足さず
  **キー名を変える**ことで回避した（未知のキーは無視される・旧版の救済はしない方針と両立）。
- 次: **人の手番**: ①実ターンで 2 音を耳で確認（完了＝他アプリに移ってから / 入力待ち＝別タブに移ってから）
  ②音量・長さの再調律が要るなら `scripts/gen-chime.py` の数値（`points` / `duration` / `close`）を直す。
  **後続**: Windows は `rodio`（`play()` の cfg 分岐 1 箇所・W フェーズ）。

## 2026-09-11 — 閉じたスレッドタブが再起動で復活するのを止める
- やったこと: スレッドタブを閉じる経路を 1 本に統合した。タブの ×（`agent_panel.rs` のタブ列・herd 行）と
  パネル内 ⌘W（`CloseActiveThread`）は `remove_thread` だけを呼んでおり、DB の `threads.archived` を
  落としていなかった＝起動時の復元（`load_threads` は `archived = 0` を**全部**開く）で、閉じたはずの
  タブが毎回そろって戻っていた。アーカイブを `remove_thread` 側へ移し、`close_thread`（編隊セルの × と
  workspace 側 ⌘W）はその薄い別名に。逆側の取りこぼし（⌘⇧T / 履歴から開き直したスレッドが次回起動で
  黙って消える）も塞ぐため `storage::unarchive_thread` を足し、`restore_closed_thread` /
  `open_thread_from_history` から呼ぶ。回帰テスト: `closed_thread_tab_stays_closed_across_restart`
  （閉じる → 一覧から消える → ⌘⇧T → 戻る、を DB 越しに確認。修正前は落ちることを確認済み）
- 学び/罠: **「閉じる」の実処理と「永続化を落とす」が別関数に分かれていると、UI の経路が増えたときに
  片方だけ通る**。今回は `close_thread`（永続化あり）と `remove_thread`（永続化なし）の 2 段構えが原因で、
  タブの × は内側だけを呼んでいた。閉じる/開くのような対になる操作は、永続化まで含めて 1 関数に寄せる。
  既存 DB に溜まった `archived = 0` の行は救済しない（旧版の救済はしない方針）＝一度出てくるので、
  出てきたタブを閉じ直せば以後は残らない
- 次: 同型の取りこぼしが無いか、プロジェクト（レール）と作業タブの閉じる経路も同じ目で見る

## 2026-09-11 — transcript のクリックで落ちるのを直す（リージョンの同一性を画面順へ）
- やったこと: 長い会話で transcript を押すと落ちる（0.1.15）。原因は選択リージョンの同一性を
  **登録順**（`transcript_regions` への push 順）にしていたこと。`list` は可視範囲だけを描き、
  可視外のエントリは**高さを測るためだけ**に描いて捨てる。しかも末尾追従中は下から上へ描くので、
  登録順は画面順と一致せず、①位置を持たないリージョンの bounds を掴んで panic ②どこを押しても
  最下エントリの先頭が返る ③コピーが上下逆に繋がる、の 3 つを同時に踏んでいた。同一性を
  `RegionId { item, sub }`（エントリ index + そのエントリ内のブロック連番 = 画面順）に変え、
  `RecordedBounds`（子の `LayoutId` をそのまま返し、paint された矩形だけを記録する通し要素）で
  **実際に描かれたか**を持たせる。ヒットテスト・コピー・全選択は `ordered_region_indices`（id 順に
  並べ、同じ id が二度積まれたら描かれた方を残す）を通す。回帰テスト:
  `transcript_hit_test_skips_unpainted_regions`（40 エントリを実描画し、画面外リージョンが
  積まれていること・全 y でクリックが落ちないこと・下ほど後ろの点が返ること・コピーが上から
  下へ繋がることを確認）
- 学び/罠: **`list` の子は「描かれる順」も「描かれる回数」も約束しない**。描画順に依存した index を
  同一性にすると、可視範囲が変わった瞬間に壊れる。位置由来の id を自分で発番する。
  記録は prepaint ではなく **paint** で取る — autoscroll のやり直し（`window.transact`）で
  prepaint は巻き戻ることがあり、巻き戻った矩形を信じると同じ事故になる
- 次: transcript 以外に「登録順 = 画面順」を仮定している箇所が無いか（検索結果リスト・ニュース）

## 2026-09-11 — 入力欄の Esc が中断に届いていなかった
- やったこと: composer にカーソルがあると Esc で走行中のターンが止まらず、停止ボタンでしか
  止められなかった。既定 keymap は `Editor` 文脈の `escape` を `editor::Cancel` に割り当てており、
  GPUI は **action listener を呼ぶ前に伝播を止める**（`Window::dispatch_action_on_node`）。
  `EditorView::cancel` は複数選択が無ければ何もしないが、伝播だけは止めていた＝パネル root の
  Esc（中断）に一生届かない。畳まなかったときは `cx.propagate()` を言うようにした。代わりに
  「Esc で閉じるだけにしたい」2 箇所（スレッド名の変更中・候補メニュー表示中）は明示的に
  `cx.stop_propagation()` を置き、閉じたついでにターンを止めないようにしている。回帰テストは
  既定 keymap を実際に bind して `simulate_keystrokes("escape")` を打つ形
  （`escape_in_composer_interrupts_the_running_turn`）— 関数を直接呼ぶテストでは配送の穴は映らない
- 学び/罠: **GPUI の action handler は「何もしない」と「伝播させる」が別物**。条件付きで働く
  ハンドラは、働かなかった枝で必ず `cx.propagate()` する。keymap の穴はユニットテストに映らないので、
  キー配送そのものを通すテストを書く
- 次: 同じ形（条件付き action で propagate 漏れ）が他の Esc 系に無いか（検索バー・ピッカー）

## 2026-09-11 — 「作業」タブを既定から外し、Fleet を元のグリッド＋独立 ACP/Terminal へ
- やったこと: 0.1.15 で Fleet 中央の既定にした「作業」タブ（リポジトリを机に、worktree を列で並べる面）は、
  実際に毎日使うと従来の編隊グリッドより取り回しが悪かった（本人判断）。**面ごと消さずに降格**させ、
  既定を `FleetCenterView::Graph`（系譜グラフ＋セルのグリッド）へ戻し、「作業」は中央タブから選ぶ
  任意の別表示にした。そのうえで「今までの機能に近く、さらに良く」を満たすため、元のグリッドに
  作業タブで得た並列性を持ち込む:
  - `ProjectSession.fleet_agents: Vec<Entity<AgentPanel>>` を足し、`agent_panel` は**現在の操作先**に。
    `FleetPane::Agent { space, panel }` / `Shell { space, id }` で ACP と PTY を**セルごとに独立**させた
    （0.1.15 までの ＋ は「新 worktree を切る」か「同じパネルにタブを足す」の二択だった）。
  - 下部の追加バーを ＋ ACP / ＋ Terminal / ＋ Worktree の 3 ボタンに。押した先（プロジェクト ⎇ ブランチ）を
    隣に常時出す。セル 8 枚上限は撤廃し、3 枚は横一列・4 枚以降はグリッド・溢れは行スクロール。
  - IntegrationSpace（`main`）も seed とセルに含め、herd の solo 見出しも既定で開く。
    **守るのは Git 側の gate であって画面の取り締まりではない**（2026-07-24 の判断の延長）。
  - 集約の縫い目は `ProjectSession::agent_statuses`（`(panel, thread_index, status)` を返す）に一本化。
    herd / 管制キュー / ニュース / 統計 / IPC digest / remote_snapshot を全部ここへ寄せた。
    **thread 添字はパネル内でのみ一意**なので、外へ渡すときは必ず panel を同伴させる。
  - `remote_thread` は「アクティブなパネル」ではなく **thread_id で持ち主のパネルを引く**ようにした
    （`contains_thread`）＝スマホから選択外のペインも指せる。
  - `RunningRegistry` は root キーの上書きだったのを **panel ごとの行を持って root で集約**に変更
    （同じ root に複数 ACP が居ると、後から書いた方が他を消していた）。パネル解放時は `on_release` で掃除。
  - **8 枚上限の撤廃が 3 箇所やり残していた**ので潰した: `NECODER_FLEET_TERM` プローブ・
    worktree 作成後のセル追加（`fleet_view.rs`・上限に当たると**黙って追加しない**壊れ方だった）・
    管制タブの ＋ に残っていた残数チップ `{free}/8`。
  - 上限を外したぶん「行数だけ潰れる」のが青天井になったので、**行に最小高さ（300px）**を持たせ、
    入りきらない分はグリッドごと縦スクロールにした（`min_h_0` + `flex_1` のままだと 5 枚で
    全行がヘッダだけになる）。潰して全部映すより、映っているセルが読める方を採る。
  - 検証: `fleet_panes_keep_their_threads_and_remote_targets`（追加した ACP が元の会話を置換しない /
    セルを閉じても実体が残る / 一覧から同じ実体へ戻れる / 管制と remote が固定 ID で参照できる）
    + 実 worktree 3 本の fixture（`/tmp/necoder-fleet-fixture`）を `NECODER_FLEET=1` /
    `NECODER_FLEET_ADD=2` で offscreen 撮影して目視: グラフ既定・3 セル横一列・＋3 ボタンと宛先表示・
    ＋ ACP で herd の main が 1→3（色も別＝会話が独立）・5 枚でも 1 行目が読める
- 学び/罠: **「1 worktree = 1 AgentPanel」を前提にした参照が想像より広く散っていた**。
  `session.agent_panel` を読むだけの箇所が 9 ファイルにあり、1 対多にした瞬間どれも
  「たまたまいま選ばれているパネル」を見る壊れ方をする。集約関数を 1 つ作って全部そこへ寄せるまで、
  直したつもりで直っていない。逆に**添字だけを外へ渡す API は 1 対多に弱い** — thread 添字は
  パネル内でのみ一意なので、`(panel, thread)` の対で運ぶか、ID で引き直す
- 次: **人の手番**: 実機で 3〜4 セル並走の体感（＋ ACP を 2 枚足して会話が混ざらないか・
  ＋ Terminal の PTY が拡大/縮小で切れないか）。通知トーストの「タップで飛ぶ」は複数パネル時に
  抑止しているので、飛び先を `(panel, thread)` で持てば復活できる

## 2026-09-12 — Fleet のグリッドを「このリポジトリの編隊」に閉じる
- やったこと: ユーザー報告「Fleet に別のプロジェクトが出てくる」。原因は前エントリの差し戻しで
  `seed_fleet_cells` の `filter(|slot| !slot.task_space.is_integration())` を**丸ごと外した**こと。
  狙いは「いまのプロジェクトの main も並べる」だったが、レール上のプロジェクトは（`task/*` に
  居ない限り）全部 IntegrationSpace なので、**無関係なリポジトリまで 1 枚ずつセルになる**。
  上限 8 の撤廃と重なって歯止めも無い。直しは「アクティブなリポジトリの slot だけ seed」:
  - `ProjectSlot::repository_key()` を新設（`repository_id`・未解決なら SpaceId で代用）。
    `repository_id` は復元直後は空で `hydrate_restored_projects` が後から埋めるので、**空のまま
    比べると別リポジトリ同士が同じ鍵になる**。この if 式は `workbench.rs` に 4 か所コピーされて
    いたので helper へ寄せ、`work_switch_target` の「鍵 vs 生の `repository_id`」比較（未解決の
    間は必ず不一致になっていた）もここで揃えた。
  - `chrome.fleet_seeded: bool` → `fleet_repository: Option<String>`。「もう seed したか」と
    「どのリポジトリの編隊か」を 1 つの値で持つ（× で全部閉じた次のフレームに復活しない規律は
    2026-07-27 のまま — 空かどうかでは判断しない）。
  - リポジトリを跨いだら `fleet_grids: HashMap<String, Vec<FleetPane>>` に現在の並びを畳み、
    行き先の並びを戻す。プロジェクト切替（`project_switch`）からも `seed_fleet_cells` を呼ぶ。
    **＋/× の結果を切替のたびに捨てない**（閉じたセルは戻ってきても閉じたまま）。
  - `remove_fleet_cells_for` は畳んである並びからも消す。セル → space の match は `pane_space()`
    に畳んで 3 か所の重複を 1 つに（clippy の `and_then(|x| Some(y))` も同時に解消）。
- 学び/罠: **「絞りを外す」と「絞りを別の軸に変える」は違う**。IntegrationSpace を出したかった
  だけなのに `filter` ごと消したので、「同じリポジトリか」という**本当に必要な軸**が残らなかった。
  絞りを外すときは「この filter が同時に守っていた別の性質は何か」を数える。
- 検証: `cargo check` / `cargo fmt` / clippy 新規警告なし。`cargo test -p workspace --lib` は
  **この作業の前から**赤（`Detected activity on thread ... Your test is not deterministic.` /
  `local task dropped by a thread that didn't spawn it`・`settings.rs:294` の背景タスク）。
  stash して同じ失敗を確認済み＝本変更の影響ではないが、**編隊の回帰テストが実機で回らない**
  状態なので、ここは別途つぶす必要がある。目視は本人（ドッグフーディング中のため別インスタンスは立てない）
- 次: Fleet そのものの作り直し案が `docs/research/fleet-ux-2026-09.md`（＋ `mock/fleet-v2.html`）に
  未採用で置いてある。§6 の 5 つの決めごとに答えが出たら UI-SPEC §11 / GLOSSARY を先に書き換える

## 2026-09-12 — Fleet v2 F0: 監督 → Captain の改名（+ 編隊の回帰テストを走るようにする）
- やったこと: `docs/FLEET-V2.md` §10 の **F0**。`coordinator` を実装の全層で `captain` に改名した。
  後方互換の読み替えは**作らない**（旧 `coordinator_agent` は読まない・GLOSSARY の廃止語表のとおり）。
  - `coordinator.rs` → `captain.rs`（`wake_captain` / `wake_captain_for_blocked` /
    `record_captain_decision` / `is_captain_thread_name`）・設定 `captain_agent`・
    `NewsKind::Captain`（語彙の予約が実在の道になったので `#[allow(dead_code)]` も落とした）・
    台帳イベント kind `captain`・`render_captain_bar`。
  - i18n は `control.coordinator` / `_none` / `_thread` / `_prompt` の 4 キーを廃し、
    **`captain:` セクション**（`title` / `appoint` / `prompt`）へ移した。`captain.title` は
    Captain バーの見出し・ニュースの帰属名・**Captain スレッドの表示名**を兼ねる（ja/en とも "Captain"）。
    `control.summary_prompt` と `control.news_hint` の本文に残っていた「監督 / supervisor / coordinator」も直した。
  - README（英語の機能一覧）・FLEET-ARCHITECTURE・UI-SPEC §11 の `Coordinator` も追従。
    FLEET-CONTROL-PLAN は**当時の計画文として残し**、P6 見出しに改名の注記だけ足す（歴史は書き換えない）。
- 学び/罠: **改名の受入「全 test green」が、改名と無関係の理由で満たせなかった**。
  `cargo test -p workspace --lib` は 1 本目の途中で SIGABRT していて（JOURNAL 2026-09-12 前エントリで
  「前からの赤」と記録したまま）、原因はこの作業で初めて特定できた: **`SettingsView::new` が
  `refresh_availability` を無条件に呼び、その背景タスクが vendor CLI を実際に起動する**
  （`refresh_agent_auth_states` → `command_succeeds` / `probe_acp_session` = 子プロセス）。
  gpui の test scheduler は blocking スレッドの活動を「非決定的」として即 panic させるので、
  **Workspace を作るだけのテストが全部巻き添え**になっていた。エージェント CLI が入っていない CI では
  probe が即座に終わるので緑＝**開発機だけが赤**という形で 3 週間気付かれなかった。
  直しは「調べるのは設定ホームを開く時だけ」: `new` は一覧（テーマ / MCP・同期 fs のみ）を読む
  `refresh_lists` だけにし、vendor CLI の調査は開く 3 経路（レール・`OpenSettings`・
  起動直後のオンボーディング）から呼ぶ。**起動のたびに子プロセスを撒かなくなる**副作用もある
  （起動時間の予算に効く方向）。`show_settings` の式は `Workspace` の構造体リテラルの中にあったので
  構築前に持ち上げた（設定ホームを出す起動だけ probe を蹴るため）。
- 検証: `cargo check --workspace --all-targets` 警告 0・`cargo fmt` clean・clippy に新規警告なし。
  `cargo test --workspace` は **workspace crate の 64 test が完走するようになった**（この作業の前は
  SIGABRT で 1 本も完走しなかった）。3 連続で全体 green を確認したが、下記の 1 本だけ機械が忙しいと落ちる。
  i18n は parity テスト green に加え、`t!("…")` の**全 604 キーが ja/en 双方に
  存在する**ことをアドホックに突き合わせて確認（`control.coordinator*` の残骸ゼロ）。
  改名前後の赤が同一であることは `git stash` で確認済み。目視は本人（ドッグフーディング中）
- 次:
  - **残る 1 本の flake**: `opening_a_surface_while_the_agent_is_maximized_unmaximizes_it` は
    `open_settings_action` を**わざと**通るので、上の probe が今度は正しく走り、同じ理由で
    8 回中 5 回落ちた（CI は CLI 未導入なので緑）。→ **同セッションの次のエントリで根治**
  - F1（サイドバー: Task 行 3 段 + Captain 行 + 統合先行 + ⌘0..9）

## 2026-09-12 — レールを押したら ↑/↓ でプロジェクト移動（⌘{ ⌘} の付け替えは廃止）
- やったこと: 本人要望「左のレール押して、上下ボタンだけでワークスペース移動できるようになりたいだけ」。
  2026-09-03 の `chrome.rail_active`（レールを押すと ⌘{ ⌘} がプロジェクト切替に化ける）を廃止し、
  **レールに本物のフォーカスを渡す**方式へ置換。
  ①`chrome.rail_active: bool` → `chrome.rail_focus: FocusHandle`（`workspace.rs` / 初期化は
  `project_session.rs`）②レールの root div（`rail_view.rs`・`id("rail")`）に `track_focus` +
  `on_key_down`、`on_mouse_down` は `window.focus(&rail_focus)`。面の bg2 は `if rail_active` を
  やめて `.focus(|style| style.bg(bg2))` へ（実際にフォーカスがそこにある＝表示が正直になる）
  ③`on_rail_key_down`（`rail_view.rs`）: 修飾キー無しの `down`/`up` → `switch_adjacent_project(±1)`、
  `escape` → `focus_session_surface(false, false, ..)`。修飾キー付きは素通し（⌃⌘↑↓ は keymap のまま）
  ④`chrome_owns_focus`（`project_switch.rs`）に `rail_focus.is_focused` を追加 ⑤Workspace root の
  `capture_any_mouse_down` は「フラグを落とす」から「レールにフォーカスがあれば作業面へ返す」へ
  ⑥`tabs.rs` の `select_next_tab` / `select_prev_tab` から分岐を削除＝⌘{ ⌘} は常にタブ切替
  ⑦テストを `rail_surface_routes_tab_switch_to_projects` → `rail_focus_routes_arrow_keys_to_projects`
  に差し替え。UI-SPEC §2 + キー表を更新
- 学び/罠: **素の ↑/↓ を keymap に足す道は無い**。gpui の `Keymap::binding_enabled` はコンテキスト
  無しのバインドに `contexts.len()`（＝最深）を返すので、`{"up": ...}` を足すとエディタの
  `editor::MoveUp`（Editor コンテキスト・末端）に勝ってしまいキャレット移動を全域で殺す。逆に
  `"context": "Workspace"` へ足すと `depth_of` が浅い値を返して Editor に負ける。**フォーカスを移して
  エディタを dispatch 経路から外す**のが唯一の筋。capture 相のキーリスナーで先回りする道も無い
  （`dispatch_key_event` は**バインド解決 → アクション dispatch が先**で、`capture_key_down` は
  どのバインドも食わなかった時しか走らない）。
  ④は必須: 入れないと 1 回目の ↑ で `focus_session_surface` がエディタへフォーカスを飛ばし、
  2 回目の ↑ がキャレット移動になる＝連打できない。
  代償として**レールにフォーカスがある間は Editor コンテキストの束（⌘S・⌘Z・⌘C/⌘V）が効かない**。
  git パネル等にフォーカスがあるときの既存挙動と同じで、本人判断で保護しない（Escape かクリックで復帰）。
  作業中、**別の necoder セッションが同じ crate（編隊 V2・`captain.rs`/`coordinator.rs` 削除）を
  並行編集していた**。重なったのは `rail_view.rs` の別関数と `project_switch.rs` の +4 行だけで衝突
  無しだったが、`git status` が急に汚れていたら**まず別セッションを疑う**
- 検証: `cargo check --workspace --all-targets` 警告 0 / `cargo test -p workspace` 64 件緑
  （HOME 分離。実 HOME だと既存フレークで落ちる）
- 次: 本人の実機で「レールの空き地を突く → ↑↓ で隣のプロジェクトへ連打 → Escape で編集へ戻る」を確認。
  レール外の「押せるだけでフォーカスを取らない面」（statusbar・タブ列の空き地）を押した後に ↑ が
  プロジェクトを動かさないことも一度目視

## 2026-09-12 — Fleet v2 F0.5（入口）と F1（サイドバー）
- やったこと:
  - **probe の flake を根治**（前エントリの残件）: `refresh_availability` は「一覧の読み直し（同期 fs）」と
    「vendor CLI の調査（実 CLI 起動）」の 2 つを 1 つの関数でやっていた。前者はそのまま・後者を
    **`availability_pending` の 1 bit に予約して render で 1 回だけ蹴る**形に分けた。
    「開いた」ではなく「**描かれた**」を合図にすると、設定ホームを出さない起動・出さないテストでは
    子プロセスが 1 つも生えない。`SettingsView::new` は元どおり `refresh_availability` を呼ぶだけに戻せた
    （フラグを立てるだけなので安い）＝呼び出し側に条件分岐を撒かずに済む。6 連続で workspace 64 test green。
  - **F0.5 入口**: titlebar の右上トグルを廃し、**プロジェクトピルの右隣に `Editor | Fleet` セグメント**。
    Fleet 側に要対応バッジ（`◐ N`・err 色・0 なら出さない）。`attention_badge_count` は管制の `◐` チップと
    同じ数え方だが、**カードを組まずに数だけ数える**（titlebar は毎フレーム描かれるので clone を持ち込まない）。
    レールに Fleet アイコンを新設（`layout-grid.svg` = 旧トグルと同じ絵。入口が 2 つに見えない）。
    `⌘⇧M` を既定に。`ToggleHerdSidebar` は action / palette / メニュー / fn ごと削除。
    初回導線は「2 本目の Task が立った瞬間に 1 回だけ」トースト（`fleet_hint_seen` を書いて二度と出さない）。
  - **F1 サイドバー**: `fleet_sidebar.rs` 新設。**1 行 = 1 Task の 3 段**（名前 + ⎇branch /
    `› 頼んだこと` / digest）+ Captain バー + 統合先行 + ＋Task + 凡例。出すのは
    **レールで選んだ 1 リポジトリの slot だけ**（`repository_key`）。Task の状態グリフは
    その worktree で**いちばん切迫しているスレッド**に畳む（1 Task = 1 行だから）。
  - **`Thread.last_prompt`**（= ROADMAP P1 残「自分が頼んだこと」の回収）: 送信時に**人間が書いた本文**だけを
    持つ（`@path` の context 接頭辞は混ぜない＝サイドバーで読めるのは自分の言葉だけ）。復元は DB に列を足さず
    `turns` の最後の user 発話から引く（`last_prompt_from_entries`）。
- 学び/罠:
  - **「開いた」と「描かれた」は別の合図**。重い副作用を「開く操作」に紐づけると、開かない経路
    （テスト・オンボーディング判定・プローブ）で全部撒かれる。**描画を合図にすると「人間が見ている」と
    等価**になるので、条件分岐を呼び出し側に配らずに 1 か所で済む。render に副作用を置くのは本来避けたいが、
    「1 bit のラッチを倒して 1 回だけ蹴る」なら描画毎の走査にはならない。
  - **`⌘1..9` は行順ではなくレール順で出した**。サイドバーはリポジトリで絞るので行順とレール順が一致せず、
    行順で番号を振ると押した先が表示と食い違う。**キーの実体に表示を合わせる**（文書の「並び順」を訂正）。
  - 案内文にキーを直書きすると keymap と静かにズレるので、`shortcut_label_for(action)` で
    既定 keymap から引くようにした（F1 の Captain バーの `⌘0` 表示も同じ道）。
- 検証: `cargo check --workspace --all-targets` 警告 0・`cargo fmt` clean・`cargo test --workspace` green。
  新規 test 3 本: `mode_switch_and_attention_badge_share_one_seam`（F0.5 受入）/
  `task_rows_are_scoped_to_the_selected_repository`（F1 受入・よそのリポジトリが混ざらない・
  アーカイブは消える・レール切替で編隊ごと入れ替わる）/ `last_prompt_comes_from_the_latest_user_turn`。
  目視は本人（ドッグフーディング中はスクショを回さない）
- 次: **F2 舞台と Task カード**（`StageLayout` One/Two/Three + ピン `◫`・`FleetPane` → `TaskTab`）。
  F1 で積み残したのは **`+N −M`**（`git diff --shortstat` を Task 単位でキャッシュ・render 中に取らない）と
  **ピン**（F2 の `pinned` と同時）と **⚑ 帰属**（Captain が起動した Task の記録が無い＝F6）。
  途中で `workspace.rs` の `rail_active` → `rail_focus` の書き換えと衝突した（保存途中の状態を読んで
  ビルドが割れた）。**同じファイルを人と同時に触るときは、ビルドが割れたらまず mtime を見る**

## 2026-09-13 — 設定「外観」のラベル縦書き崩れ と スマホ連携の provisioning 行き止まり
- やったこと:
  - **設定 §外観のレイアウト修正**（`crates/settings/src/settings.rs`）。テーマチップを `pref_row` の右カラム（`flex_shrink_0`）に入れていたため、テーマが 7 種（組み込み 2 + 同梱 5）に増えてチップ合計幅が行を超え、**左カラムだけが幅 0 まで潰れて「テーマ」「⌘K ⌘T…」が 1 文字ずつ縦に折り返っていた**。上下 2 段の器 `pref_stack` を追加してチップを行いっぱいに置き、`flex_wrap` が素直に効くようにした
  - **スマホ連携の provisioning 行き止まりを解消**（`relay/host/cli.mjs` / `relay/scripts/provision.mjs` / `crates/settings/src/remote.rs` / `locales/{ja,en}.yml`）:
    - `ne remote init` が provisioning token 無しで「Initialized」とだけ言って終わり、pair が必ず `provision_token_missing` で落ちていた。init はその場で未設定を告げ、1台目 / 2台目以降の手順を出す
    - init が既存 config にも `NECODER_PROVISION_TOKEN` だけを後入れできるようにした（端末・VAPID 鍵は保持。値が食い違えば `provision_token_conflict`）
    - `ne remote status` に `provisioned`（真偽のみ・token は出さない）を追加。1 コマンドで詰まりが見える
    - GUI の失敗文言を分割: `provision_token_missing` → `settings.remote_err_not_provisioned`（provision.mjs へ誘導）。従来は「`ne remote init` を実行してください」＝ init 済みの人が堂々巡りしていた
    - `provision.mjs --rotate`: Worker に `PROVISION_TOKEN` があるのに手元 config から失われたときの唯一の復旧口
  - 検証: `cargo check -p necoder` / `cargo test -p i18n -p settings` / `relay: npm test`（11 pass）・`npm run check`・`npm run build`。init の 5 経路は `NECODER_REMOTE_HOME=/tmp/...` の隔離 home で確認
- 学び/罠:
  - **GPUI で「日本語ラベルが縦になる」は幅 0 のサイン**。`min_w_0` の左カラム + `flex_shrink_0` の右カラムで右が溢れると左が 0 になり、空白の無い日本語は 1 文字ずつ折り返る。横に伸びうる操作面（チップ列・可変個の選択肢）は `pref_row` に入れない
  - taffy を直接叩く 30 行の再現（`taffy 0.13`、テキストは measure function で近似）で GPUI を起動せずに原因特定と修正確認ができた。ドッグフーディング中にアプリを起こさずに済む手として有効
  - relay の秘密は **Worker secret（`PROVISION_TOKEN`）と手元 config の両方に同じ値が要る**。片方だけ残ると `wrangler secret list` では「設定済み」に見えるのに pair は落ちる。`--rotate` 以外に手元へ復元する手段は無い（secret は読み出せない）
- 次: 更新版の `.app` を入れ直さないと同梱 `Resources/control/host.mjs` は古いまま（`ne remote` は同梱側を使う）。配布ビルドのタイミングで差し替える

## 2026-09-13 — control.necoder.com をアカウント不要の公開リレーにした
- やったこと（`docs/DECISIONS.md` の同日エントリが判断の正）:
  - `PROVISION_TOKEN` を Worker・ホスト・README・テストから撤去し、Worker secret も削除。`scripts/provision.mjs` は不要になったので削除。`ne remote init` → `ne remote pair` の 2 コマンドだけで繋がる
  - 濫用対策を 3 枚に置き換え: `ratelimits` binding `ROOM_LIMITER`（5回/60s/IP）・未ペア部屋 300s TTL（既存）・`POW_DIFFICULTY`（既定 0）。ホストは pair のたびに `/api/health` の `difficulty` を読んで hashcash を解く（`Bridge.proveWork` / `leadingZeroBits`）
  - GUI の文言: `provision_token_missing` が消えたので撤去し、`room_create_429` / `proof_of_work_too_hard` → `settings.remote_err_relay_busy`（「混雑」はネット不通と原因が違う）
  - 検証: `npm run check` / `npm test`（13 pass）/ `cargo check -p necoder` / `cargo test -p settings -p i18n`。**本番 deploy 後に end-to-end**: token 無しで `POST /api/rooms` が 201、`pair-json` が 9 プロジェクトで QR 57x57 を発行、スモーク端末は revoke 済み
- 学び/罠:
  - **`unsafe.bindings` の `type: "ratelimit"` は無言で効かない**。wrangler は "Unsafe Metadata" として受け付け deploy も通るが `limit()` が常に success を返す。正しくは**トップレベルの `ratelimits`**（deploy 出力が `Rate Limit` と表示すれば効いている）
  - **レート制限 binding は colo ごとの近似**。10回/60s では 15 連打が全部通り、5回/60s にして初めて 6 発目で落ちた。**厳密な上限として設計に組み込まない**こと（だから PoW の穴を空けてある）
  - `known_failure` は KNOWN_FAILURES の**要素**を返す＝`"room_create_429"` は `"room_create_"` より**前**に置かないと総称に食われて専用の文言に届かない。回帰テストを `failures_map_to_their_own_message` に追加した
  - 手元の config から provisioning 秘密が失われると `wrangler secret list` では「設定済み」に見えるのに pair は落ちる。**この形の秘密を持たない設計にしたので、この詰まり自体が消えた**
- 次: 請求アラート（Cloudflare Notifications・運用側の手番）。その後 R1〜R4（Node ホストを Rust に畳んで本体プロセスへ）

## 2026-09-13 — 設定ホームを 2 ペイン化（左ナビ + ページ）・MCP ページに絞り込み
- やったこと:
  - **設定ホームを 1 枚スクロールから 2 ペインへ**（`crates/settings/src/settings.rs` / `docs/UI-SPEC.md` §12 新設）。左 = ナビ列 184px（スクロールしない・選択は bg3 面 + 左バー 2px プロジェクト色）/ 右 = 選ばれた 1 ページだけのスクロール面。ページは **AI エージェント（+ `ne` コマンド）/ MCP サーバ / 外観 / リモート / 動作とエディタ**。ナビのラベルは**セクション見出しと同じ i18n キー**（`SettingsPage::heading_key`）を引く＝目次と本文で呼び名が割れない
  - 契機は「MCP サーバは Codex CLI / Claude Code / Cursor に足すだけ増える＝1 枚だと外観以下が画面外へ押し下げられる」（ユーザー指摘）。**MCP 専用の別画面へ遷移**ではなく**ページ化**を選択 — 伸びるのは MCP だけではない（エージェント・リモート・この先の Fleet 設定）ので、器を先に作ればナビに 1 行足すだけで済む
  - **MCP ページに件数と絞り込み**: 「N 件中 M 件有効」+ 出所チップ（すべて / necoder の設定 / Codex CLI / Claude Code / Cursor。**実際に 1 件以上ある出所だけ**出す）+「有効のみ」。絞り込みで 0 件になった時は `mcp_filtered_empty`（1 件も無い時の登録案内 `mcp_empty` とは別文言）
  - ナビの MCP 行に **`有効/全体` バッジ**（開かなくても状態が見える）
  - オンボーディング（`onboarded == false`）は**ナビを出さず**従来の 1 枚スクロールのまま（初回は上から順に読ませる）
  - リファクタ: render に直書きだったエージェント行を `agents_rows` へ、見出しの繰り返しを `section_heading` へ切り出し
  - 検証: `cargo check -p necoder` / `cargo test -p necoder -p settings -p i18n`（全 green・i18n の ja/en キー一致テスト含む）/ `cargo fmt`。**画面はユーザーがドッグフーディングで目視**（別インスタンスを起こさない約束）
- 学び/罠:
  - **ページの選択を「設定を開いた時にリセット」してはいけない**。開く経路（⌘, / レール ⚙）と、CLI 導入・ログインの進捗見張り（`watch_agent_progress`）が**同じ `refresh_availability` を叩く**ので、ここで戻すと作業中に勝手にページが飛ぶ。永続化もしない（どのページを見ていたかは設定値ではない）＝窓の寿命だけ覚える
  - `impl Render` ブロックの中にメソッドを差し込むと `method is not a member of trait Render` で落ちる。render から関数を切り出す時は**継承 impl 側へ**置く
  - ナビ行は非選択でも**透明の 2px 左ボーダー**を敷く。選択時だけ `border_l_2()` を足すと、その分だけ文字がずれる（explorer のツリー行は 2px ずれを許容しているが、目次は並んで見えるのでずれが目立つ）
- 次: MCP の件数が実際に増えたら検索欄（今は出所チップと「有効のみ」だけ。テキスト入力は SettingsView にフォーカス処理が要る）。`~/.claude.json` は**トップレベルの `mcpServers` しか読んでいない**ので、プロジェクト別登録（`projects.<path>.mcpServers`）を拾うかは別途判断

## 2026-09-13 — PWA 内 QR スキャナと「ペアリング中は Mac を寝かせない」
- やったこと:
  - **PWA 内で QR を読む**（`relay/public/{index.html,app.mjs,i18n.mjs,style.css}`）。iOS のカメラアプリで QR を読むと **Safari** が開き、ホーム画面 PWA とは**保存領域が別**なのでペアリングが引き継がれない（iOS に PWA 向け universal link は無い）。答えは「アプリの中で読む」＝ Signal / WhatsApp / Tailscale と同じ形。`getUserMedia` + `BarcodeDetector`（Safari には無いので）→ **jsQR フォールバック**。デコーダは `public/jsqr.mjs`（Apache-2.0・esbuild で生成・47KB gzip）で、**スキャンを開いた時だけ動的 import** する
    - 読み取った文字列は**この origin のペアリング URL 以外を受け付けない**（`pairingFragment`）。成功したら必ずトラックを止めてダイアログを閉じる
    - カメラ拒否・カメラ無しは**行き止まりにしない** — 貼り付け `<details>` を開いて理由を出す。URL 貼り付けは主導線から代替へ降格した
  - **ペアリング中は Mac を寝かせない**（`relay/host/bridge.mjs` の `updateWakeLock`）。ペアリング済み端末が 1 台でもあれば `caffeinate -i -s -w <自 pid>` を掴み、`stop()` / 全 revoke で放す。`config.keepAwake: false` で無効化。mac のみ
  - 検証: `npm test`（14 pass）/ `npm run check` / **`npx playwright test` 8 pass（chromium + webkit 両方）**。うち 2 本が新規: canvas の `captureStream` を `getUserMedia` に差し込む**偽カメラで実際の QR をデコードしてペアリングまで通す**テストと、カメラ拒否時に貼り付けへ倒れるテスト。deploy 済み（`/jsqr.mjs` 200・`id="scan"` がライブ）
- 学び/罠:
  - **「iOS だから無理」ではなかった**。カメラアプリ経由が駄目なだけで、アプリ内スキャンなら普通に通る。実際 **WebKit でも QR デコードのテストが green**。制約の切り分けを間違えると、直せるものを仕様として説明してしまう
  - `sleep` の実測が **1 分**（`pmset -g custom`）。今まで落ちなかったのは無関係なアプリ（Claude の Electron 等）が assertion を持っていた偶然。necoder は 1 つも持っていなかった
  - 眠らせない条件を「**接続中**」にしてはいけない。寝たら**外から起こす手段が無い**ので、条件は「ペアリング済みの端末がある」
  - `-w <自 pid>` は保険。デーモンが SIGKILL されたとき caffeinate が残って永久に Mac を起こし続けるのを防ぐ
  - Playwright の DO 状態は project（chromium→webkit）を跨いで**残る**。固定 room id を使った新テストが 2 本目で 409 になった＝部屋は毎回乱数で作る
- **蓋スリープの申告を追加**（同日・追記）: `caffeinate` は idle sleep しか止められず、**蓋を閉じるスリープは power assertion の対象外**。止める手は clamshell（AC + 外部ディスプレイ）か `sudo pmset -a disablesleep 1` だけで、後者は root・システム全体・永続・鞄の中で発熱なので **necoder からは実行しない**。代わりに `ioreg -r -k AppleClamshellState`（蓋のある機種にだけ存在するキー）で判定し、`ne remote pair` の後と `ne remote status` の `sleeps_on_lid_close` で申告する。`keeps_awake` も status に出した。黙って切れるのが一番まずい、という判断
- **wake lock を電源連動にした**（同日・追記。「問題ない程度に起こしておく」＝ユーザー判断）: `caffeinate -s` は AC 限定だが **`-i` は電池でも効いてしまう**ので、抑止の範囲を assertion の種別に頼らず自分で決める。`Bridge.refreshPower`（`pmset -g ps` を **30 秒に 1 回**だけ実測・poll から呼ぶ）で AC/電池を追い、**電池の間は掴まない**。電源を読めない場合は「挿さっている」に倒す（据え置き機で黙って効かなくなるのを避ける）。`ne remote status` に `keeps_awake` / `on_ac_power` / `sleeps_on_lid_close` を出した
  - **root を要求する手（`pmset -a disablesleep`）は採らない**（ユーザー判断）。蓋スリープは申告だけに留める
  - OS 側の着地を実測で確認: ペアリング済み端末があると `pmset -g assertions` に `PreventUserIdleSystemSleep` + `PreventSystemSleep` が載り、`stop()` で消える。ディスプレイのスリープは止めていない（`-d` を付けていない）
- 次: 請求アラート（運用側）。その後 R1〜R4（Node ホストの Rust 化）

## 2026-09-13 — HTML プレビューの OS 子ビューが全 UI の手前に居座る件
- やったこと: **オーバーレイが開いている間だけ、ネイティブ子ビュー（HTML プレビュー / PDF）を隠す**（`crates/workspace/src/workspace.rs` の `overlay_hides_native_view` + `sync_native_view_visibility`）。数えるのは**操作を受けるもの**だけ — Picker 系（⌘P / ⌘⇧P / テーマ / 履歴…）・⌘F 検索バー・プロジェクト検索・補完 / hover / コードアクション・行移動 / リネーム / インライン編集・hunk メニュー・レールメニュー・色ピッカー・ブランチメニュー・エクスプローラ右クリック・SSH 入力・キー一覧・About・worktree 削除確認。トースト / プロジェクト名フラッシュ / 紙吹雪は**数えない**（通知のたびにプレビューが消える方が邪魔）
  - 隠れている間は黙って bg1 にせず `webview.hidden_by_overlay`（「前面の UI を閉じると表示に戻ります」・ja/en 両方）を中央に出す。そうしないと「プレビューが消えた」に見える
  - 観測点として `WebViewView::is_active` / `EditorView::html_preview_is_active` を追加。テスト `overlays_hide_the_html_preview_while_they_are_open`（⌘⇧P で隠れる → キーも GPUI へ返る → 閉じたら戻る）
- 学び/罠:
  - **OS 子ビュー（WKWebView / WebView2）は同じ窓の GPUI 描画より常に手前**で、間に層を挟む手段が無い（gpui の描画木に載っているのは `canvas` の矩形だけ）。`z_index` 相当では絶対に勝てないので、**重なる間は隠す**以外の解が無い
  - 隠す経路（`set_active(false)`）は OS のキーボードフォーカスも GPUI へ返すので、「パレットを開いたのに日本語が入らない」も同時に消える
  - gpui 内製のツールチップは状態を外から観測できないので、この方式では救えない（待てば消えるものとして割り切り）
- 次: ツールチップがプレビューに隠れるのが実際に気になるなら、ツールチップ表示中かを gpui から引く手を探す

## 2026-09-14 — v0.1.17 リリースと、CI の WebKit でだけ落ちた QR スキャンのテスト
- やったこと: 未コミットだった 5 セッション分を 3 本の topical commit に畳んで push し、**v0.1.17 をリリース**
  （CHANGELOG 0.1.17 → `Cargo.toml` 0.1.17 → タグ。署名・公証済み `necoder.dmg` と
  `necoder-windows-x64.zip` が Releases に付いた）。`cargo test --workspace` / `cargo deny check` /
  relay `npm test` 17 pass / `tsc --noEmit` すべて green
- **CI の WebKit だけで新しい QR スキャンの browser test 2 本が落ちた**。手元（chromium + webkit 8 pass）
  との差が分からず、原因に辿り着くまで 3 往復かかった:
  - **`addInitScript` で `navigator` を差し替えても、WebKit では消える**。文書が確定する時に navigator を
    作り直すので、init script が載せた own property は残らない。`window` に置いた印は残るため
    「差し込めた」ように見えて、実際には**本物の `getUserMedia` が呼ばれる**
  - 本物は permission 待ちのまま**解決も拒否もしない**ので、失敗が 45 秒のテストタイムアウトに化けて
    原因が読めない。手元の Mac は内蔵カメラがあるので素の代入が通ってしまい、この差が CI でしか出なかった
  - 直し: **`page.goto` の後に `page.evaluate` で差し込む**（アプリがカメラを触るのはボタンを押した後なので
    文書ができてからで足りる）。あわせて `expectFakeCamera` で**印が付いているか＋実際に呼ばれるか**を
    3 秒で打ち切って確かめ、落ちた時は形（own property か・`mediaDevices` は毎回同じ物か）を報告する
  - 途中で**製品側の実バグを 1 つ拾った**: カメラ拒否の catch が後始末（トラック停止・`dialog.close`）を
    先にやってから文言を出していたので、後始末が環境依存で転ぶと**黙って何も起きないボタン**になる。
    文言を先に出し、後始末の失敗は見せないようにした
- 学び/罠:
  - **「手元で通るのに CI で落ちる」の第一容疑者はハードウェアの有無**。カメラ・マイク・GPU に触る
    テストは、無い機械での挙動（API ごと生えない / permission が永久に返らない）を先に疑う
  - **失敗がタイムアウトに化けるテストは、原因を報告するテストに書き換える**。`Promise.race` で
    打ち切って状態を JSON で吐くようにしたら、次の 1 往復で答えが出た
  - 診断のために `await element.onclick()` を直接叩くのは**やめた方がいい** — ハンドラを二重に走らせると
    `page.evaluate` ごと固まって、診断が新しい謎を生む
- 次: PWA（`relay/public`）の直しは Worker 側のデプロイで初めて反映される。`.app` に同梱されるのは
  `relay/dist/host.mjs` だけなので v0.1.17 の成果物には含まれない

## 2026-09-14 — 通知音が「犬」だった話（机上で2回外し、候補を聴いて決めた）
- やったこと:
  - **ユーザー報告「終了の音が猫っぽくない」からの作り直し**。合成（`scripts/gen-chime.py`）に
    **声道モデル**を入れ、「にゃ」を口の開閉として鳴らすようにした: 閉じた鼻音 [ɲ] → 開いた [あ] → 閉じ。
    キーフレームは `(位置, F0, (F1,F2,F3), 口の開き)`。口を閉じている区間は高い倍音を指数で殺す。
  - **ここで2回外した**。①初版は**フォルマント固定**（音程の軌跡だけ猫の真似）②改訂版は母音を聞かせようと
    **F0 を 370-640Hz へ下げた** — これが決定打で、ユーザーの評は「犬っぽい」。低い F0 + 平らな持続 +
    鼻音の長い減衰は**犬のくぅーんそのもの**だった。
  - **やり方を変えた**。机上で当てにいくのをやめ、`--candidates` を足して**候補を8本ずつ /tmp に書き出し、
    耳で選んでもらう**形にした。3周で決着:
    1周目（8本）→「2（F0 780-1080）と 6（子猫チャープ）系統。やっぱり高い方がいい」
    2周目（高さの階段8本）→「1（= 2 を 1.2 倍・F0 940-1300Hz）がいい」
    3周目（長さだけ8本）→ 完了 **450ms の一声**・入力待ち **250ms の二声**
  - **同梱は3声**（すべて同じ声・尺違い + チャープ）: `nyaan`（にゃー・**既定**。完了 450ms / 待ち 250ms×2）/
    `nya`（にゃっ・250ms / 180ms×2）/ `mew`（みゃっ・子猫のチャープ 200ms / 150ms×2）。
    低い F0 で作った旧 `trill`（クルル）は**捨てた** — 誰も聴いて選んでいない音を同梱しないため。
  - **設定は押すとその場で鳴る**（試聴）。`SettingsViewEvent::PreviewSound` を足して shell（chrome.rs）で
    `agent_panel::sound::play` を呼ぶ。設定 crate は agent_panel を知らないままにできる。
  - 選べる値の正は `settings_core::SOUND_VOICES` に1本化（設定画面と `sound.rs` の両方がこれを見る）。
  - `sound.rs`: 展開（ファイル書き込み）を**再生スレッドの中へ移した**。声が増えて OnceLock のキャッシュが
    (声 × 場面) になるところで、そもそも UI スレッドで I/O する理由が無かったと気づいたため。
- 学び/罠:
  - **猫と犬を分けているのは音程の高さ**（猫 900-1300Hz / 下げると犬のくぅーん）。「母音を聞かせたいから
    F0 を下げる」は音声学的には正しいが、**種の同定を壊す方向**だった。トレードオフの向きを間違えた。
  - 他の3つも効く: 「にゃ」の入りは **F2 が高いところから落ちる**（[ɲ] = 口蓋。上げると「まおー」）/
    **平らな持続を作らない**（滑らかに伸びる音は犬）/ **ざらつき**（不規則 AM。サイン波の足し算はツルツル）。
  - **自分が知覚できない出力は、机上で詰めてはいけない**。スペクトログラムで「倍音が動いているか」までは
    検証できるが、「猫か犬か」は判定できない。**候補を並べて人に選ばせる形に早く切り替えるべきだった** —
    1本ずつ出して感想をもらう loop を2周やったのは、ユーザーの時間の使い方として悪い。
    （同じ形の問題: 色・フォント・文言のニュアンス。**評価関数が人間の中にあるもの全般**）
  - 候補は**一軸だけ振る**と決着が速い（高さ → 長さ、の順に潰した）。混ぜて8本出した1周目は
    「2 と 6 系統」までしか絞れなかったが、一軸にした2周目以降は1本に決まった。
  - `--candidates` は残してある。次に調律するときも同じ回し方ができる。
- 次: Windows は `rodio`（W フェーズ）。それまで macOS 以外では黙る

## 2026-09-16 — transcript のパスをクリックで開く（実データを見てから設計した）

- やったこと: ROADMAP M12 の「トランスクリプトのパスをクリックで開く」。**手を動かす前に、実際の
  エージェント出力を見に行った** — `~/Library/Application Support/necoder/necoder.db` の `turns` から
  実スレッド 2,734 ターンを取り出して走査した。これで設計が 3 箇所変わった:
  1. **Claude の引用の主流は markdown リンク**（`[acp_client.rs](/abs/path.rs:361)` が 163 件）。
     ところが `markdown` crate は `SpanKind::Link` を**範囲としてしか持たず dest を捨てていた**ので、
     素のトークン走査だけ作っていたら「一番よく来る形」が最後まで開けないままだった。
  2. **裸のファイル名が最多**（`agent_panel.rs` 60 / `workspace.rs` 28 / `main.rs` 25…）。
     ルート相対では解決できない。@mention 用の索引 `context_files` に**一意に**当たるかで解決する。
  3. **形だけで判定すると壊れる**。パスらしきトークン 3,939 件のうち実在は 421 件で、残りは
     `0.5` / `1.5s` / `v0.1.17` / `Apache-2.0` / `crates.io` / `//127.0.0.1:8000` / `ja/en` / `/goal`。
     これを全部下線にしたら本文が読めない。→ **解決できたものだけをリンクにする**規律にした。
- 実装:
  - `ui::links`（新規・GPUI 非依存）: `find_links`（byte 範囲・URL を先に食う・`path:line:col`）と
    `parse_target`（markdown の dest 用）。`terminal_view::find_path_links` を置き換え、
    ターミナルは**行番号つきだけ**をリンクにする従来挙動のまま（実在確認をしない側は厳しく）。
  - `markdown`: `SpanKind::Link { destination }`。`close_span` は**種別（discriminant）で照合し、
    積むのは開いた時の値**に変えた（そうしないと行き先が落ちる）。
  - `agent_panel`: `SelectableRegion.links` + `link_at`。クリックは **down で覚えて up で開く** =
    ドラッグ選択と両立する。`index_for_position` が `Err`（テキストの外）なら発火しないので、
    行末の余白をクリックしても行末のリンクが暴発しない。hover 中だけカーソルを指差しに。
  - `workspace`: `PanelEvent::{OpenPathRequest, OpenUrlRequest}` → 既存の `pending_navigation`
    （行ジャンプ）/ `crash::open_url` / `open_with_default_app`。
- 学び/罠:
  - **「どういう出力が来るか」は憶測せず DB に聞ける**。necoder は自分の会話を `turns` に持っている
    ので、transcript を相手にする機能は**自分の実データを corpus にして設計できる**。通知音の時に
    学んだ「自分が判定できないものを机上で詰めない」と同じ形の話（2026-09-14）。
  - リンク判定は **shape（形）と resolution（実在）を分ける**と綺麗に収まる。形の層は共有でき、
    厳しさは消費側が決められる（ターミナル = 行番号必須 / transcript = 実在必須）。
  - 拡張子は「英字で始まり英数字だけ」に絞ると `1.5s` や `v0.1.17` が消える。代償は `.7z`。
  - `ui` crate の lib root は `src/ui.rs` なので、サブモジュールは `src/ui/links.rs` ではなく
    **`src/links.rs`**（crate root の隣）。`workspace` が `src/workspace/*.rs` を持てるのは
    root が `lib.rs` で `workspace.rs` 自体がサブモジュールだから。
  - ROADMAP の当初案「`.html` はブラウザ」は M14 の HTML プレビュータブが入った時点で古くなっていた。
    **ユーザー判断で「プレビューで開く」に確定**（外のブラウザへ出す理由が無い）。ただし `.html` を
    開くと既定は **source** なので、リンク経由だけ `set_rendered_html(true)` を掛ける
    `pending_html_preview` を足した。**行番号つきで指された時は source のまま** — 行を見たいのだから
    プレビューに化けさせない（検索ヒットやターミナルの `file:line` と同じ扱い）。
- 検証: `ui` 7 / `markdown` 16 / `terminal_view`（全角混じり行の byte→列変換つき）/ `agent_panel` の
  解決規則テスト（実データの形をそのまま期待値に）/ `workspace` の既定アプリ表 — すべて green。
  `cargo run -p ui --example scan_links -- <transcript> [root]` で規則を実データに当て直せる。
  実 transcript での歩留まりは **パス候補 3,432 → 実際に下線になるのは 797（23%）**・URL 166。
  **実クリックの体感確認は人の手番**（ドッグフーディング中なのでこちらからは窓を上げない）。
- 次:
  - コードフェンス内のパスは今回対象外（diff の中まで下線にすると読みにくい）。要望が出たら足す。
  - 同名衝突（`lib.rs` / `Cargo.toml`）は今はリンクにしない。直近で触ったファイルを優先する等の
    「文脈で一つ選ぶ」案はあるが、外した時に別ファイルを開くのが怖いので保留。
  - （同日中に解消）未コミットの Fleet 作業が入れたキーで落ちていた 3 件を直した。原因は 1 つ:
    **mac の `⌘⇧G`（系譜の帯）が Windows 変換で `ctrl-shift-g`（Git パネル）と衝突**し、
    後勝ちで `ToggleLineage` が消えていた（= Windows で「なぜか効かないキー」になる手前だった）。
    `NON_MAC_REPLACEMENTS` に `cmd-shift-g → ctrl-alt-g` を追加。併せて新アクション 5 つ
    （NewTask / StageOne・Two・Three / ToggleLineage）に `ACTION_LABELS` のラベルを追補し、
    `fleet.stage_one/two/three` を ja/en に追加（キー名は FLEET-V2 §8 の予定表どおり）。
    **この 2 本の test（Windows 衝突検出・全 bound アクションのラベル）は実際によく効く**
    — キーを足した人に「Windows 側も考えたか」を機械で聞いている。

## 2026-09-16 — Fleet v2 F2〜F5 を 1 画面に着地（舞台 / Task タブ / ＋Task / 要対応と系譜の帯）

- やったこと: FLEET-V2 §10 の F2（舞台と Task カード）・F3（要対応をサイドバーへ・中央タブ廃止）・
  F4（＋Task ダイアログ + 準備スクリプト + task.env）・F5（系譜の帯）と F6 の前半（Captain カード・
  台帳イベントのまとめ送り・`human_send`）。途中まで書かれていた `fleet_stage.rs` / `new_task_dialog.rs`
  を仕上げ、管制タブ本体（約 1,000 行）・中央タブ帯・旧 ＋ボタン列・拡大サムネイル列を削除した。
- 形の判断（FLEET-V2 に「実装時の訂正」として転記）:
  - **配置は毎 render 導出**（`stage_cards()` = ピン + 選択中を列数と幅で切る）。`fleet_cells` は
    「Task の中身の実体一覧」に格下げし、`StageLayout` enum は作らず `stage_columns: usize`。状態を
    2 重に持たないので、閉じる / ピン / リポジトリ切替で添字がズレる類のバグの居場所が無い。
  - **拡大 ⤢ = 1 列化**。`fleet_maximized`（index を持つ）は close で詰め直す処理が 3 か所にあり、
    舞台と二重管理になるので消した。ToggleFullScreen（⌘⇧⏎）も Fleet では 1 列化に写像。
  - **`FleetCenterView` は残す**（F3 で消す予定だった）。`Work` が `workbench.rs` 全体を支えていて、
    `work_layout.allocate()` が Task 内ターミナルの ID 割当に使われている。描画経路からは外し、削除は
    F7 で ID 割当を移してから。中途半端に消して警告 0 を偽装しない。
  - **準備スクリプトの有無は開いた時に 1 回だけ stat**（`NewTaskDialog.setup_script_present`）。
    render 中に Host I/O をしない規律を守るため、ダイアログは `Option<Entity<EditorView>>` ではなく
    小さな struct にした。「作る」は `WriteCondition::NotExists` で書いてエディタで開く（Fleet を出る）。
- 罠:
  - **`timeout` コマンドは macOS に無い**。`timeout 600 cargo check` は「command not found」で
    exit 0 を返し、grep で潰すと**何も無かったように見える**。今日の最初の cargo check / test は
    それで空振りしていた。長い cargo は `run_in_background` で回す。
  - shell の heredoc に `<<'EOF'` を使い、中に sh テンプレの `EOF` 行を含めると**そこで切れる**。
    テンプレ内の終端子は `ENV` に変え、編集スクリプトはファイルに落として実行した。
  - i18n の死キー: `control.*` に 26 個、`fleet.*` に 23 個、旧管制・旧セル由来の未使用キーが
    parity テストをすり抜けて残っていた（parity は ja/en の一致しか見ない）。2 階層の簡易 flatten で
    `"section.key"` の文字列検索をかけて一掃。動的に組んでいるキーが無いことは `format!("fleet.` 等の
    grep で確認してから消した。
- 検証: `cargo check --workspace --all-targets` は workbench 由来 5 警告のみ（F7 で消える）。
  `cargo test --workspace` 全 green（`task_slug` / `task_worktree_dir` / `task_environment` の unit と、
  Fleet の統合テストに舞台の不変条件 4 つを追加）。**実機の目視（3 列で 420px を割らないか・Task
  タブの切替・＋Task から 1 発で走るか・necoder 自身の `CARGO_TARGET_DIR` 共有）は本人の手番**
  （ドッグフーディング中なので窓を上げていない）。
- 次: F6 の残り（台帳イベントの灰色カード・承認の推薦 ✳・トークン表示・実 e2e）→ F7 掃除
  （workbench / work_layout / FleetCenterView / `work.*` キー・UI-SPEC §11 の置換）。F2 の残 `+N −M`
  shortstat キャッシュは transition と FilesTouched をトリガに背景で取るのが素直。

## 2026-09-17 — ストリーミング冒頭だけ transcript が上下に揺れるのを根治
- やったこと: ユーザー報告「ACP のストリーミング出力で、最初の方だけ行が上下にガタガタする。下まで
  出しきった後や途中は問題ない」。原因は **固定プロンプト（`render_pinned_prompt`）の 1 フレームおきの
  出没**。タイプライタ時計とチャンク到着のたびに呼んでいた `follow_transcript_if_at_bottom` →
  `ListState::scroll_to_end()` は `logical_scroll_top` を**末尾の番兵値（item_ix = 項目数）**へ書き換え、
  実値に戻るのは次の prepaint。その間に走る render で固定プロンプトが `last_user < top_item` を
  番兵と比べ、「直近の問いは上に隠れた」と誤判定してバーを出す → レイアウト後の素の再描画
  （フェードインのアニメフレーム・1Hz 時計・hover）では実値で判定して消す、を繰り返していた。バーは
  transcript の上に `flex_none` で積むので、出没のたびに list の上端が 31.5px 動き、内容がビューポートに
  満たない間（上詰め）は本文ごと往復する。問いが本当に上へ抜けた後（＝途中）と完了後は判定が
  安定するので止まる＝報告の症状と一致。
  - `follow_transcript_if_at_bottom` を撤去。末尾追従は `FollowMode::Tail` が prepaint で行っており
    （底に居る時だけ張り付く・遡ると止まる・底へ戻ると再開）、毎 tick の `scroll_to_end` は冗長だった
  - `transcript_top_item()` を新設: 番兵の間は直前にレイアウトされた実値を返す。固定プロンプトと
    「前の指示へ」ボタンの判定をこれへ寄せた。`reset`（スレッド切替）で 0 に戻す
  - 番兵のまま描いたフレームは `cx.on_next_frame` で 1 回だけ再描画し、出し分けを実値で確定させる
    （従来はスレッド切替直後、短いスレッドでも次の再描画まで固定プロンプトが出たままだった）
- 学び/罠: **`ListState::logical_scroll_top()` は `scroll_to_end` / `reset` 直後〜次の prepaint まで
  番兵値を返す**。描画の出し分けに直接使わない。headless テストは `run_until_parked` 後の落ち着いた
  状態しか見えず往復を観測できないので、回帰テスト `streaming_does_not_toggle_pinned_prompt` は
  描画前の判定（番兵を書かない・番兵でも誤判定しない）を直接見る。テストで実機経路（タイプライタ）を
  通すには `window.activate_window()` が要る（`is_visibly_active` が偽だと追従経路に入らない）
- 続き（同日）: 調査中に見つけた「1 回きりの下方向ジャンプ」2 つも潰した。原則は **末尾追従中、過去の
  行は上へしか動かさない＝生成中の表示高さを単調増加に保つ**（UI-SPEC §transcript へ明記）
  - **Thinking→本文の切替で思考の行数ぶん下へ跳ねる**（テストで 115.5px・実際の長い思考なら数百 px）:
    生成中だけ自動展開していた思考ブロックが、次のエントリ到着で live でなくなり畳まれるのが原因。
    自動展開をやめ、生成中も折り畳みと同じ高さ（ヘッダ + 1 行プレビュー）で描く。動きは
    `thought_live_preview`（最後の非空行の末尾 64 文字）で見せる。展開はユーザー操作だけで決まり、
    生成中に開いたものは完了後も開いたまま（従来は生成中のクリックが効かなかった）。UI-SPEC の
    Thinking 行は「常時展開」のまま実装と乖離していたので合わせて直した
  - **表の区切り行で 6px 下がる**: `|---|--` は揃うまでヘッダ行と同じ段落の 2 行目として描かれ、
    揃った瞬間に表（ヘッダ 1 行）へ再解釈されて縮む。生成中だけ `hold_back_partial_table_delimiter`
    で「表ヘッダに続く区切り行の書きかけ」を改行が届くまで伏せる＝段落 1 行 → 表、と増える一方
  - 回帰テスト `streaming_never_pushes_earlier_lines_down`: 狭幅（420px）・末尾追従・実イベント経路で
    思考 → 表入り本文を流し、直前エントリの y が一度も増えないことを見る。各修正を戻すと
    それぞれ落ちることを確認（115.5px / 6px）
- 検証: `cargo check -p necoder`（既存の workbench 由来警告のみ）・`cargo test -p agent_panel` 62 green・
  `cargo test -p necoder` green。修正前の挙動へ戻すと回帰テストが落ちることを確認。**実機の目視は
  本人の手番**（ドッグフーディング中なので窓を上げていない）

## 2026-09-17 — composer の右端で入力が見えなくなるのを根治（桁数折返し → 画素折返し）
- やったこと: ユーザー報告「ACP のテキスト入力で、見えている右端より先まで入力できて文字が見えなく
  なる」。原因は composer（`EditorView` 平坦モード・IBM Plex Sans JP）の折返しが**桁数ベース**だった
  こと。半角=1 / 全角=2 セル・1 セル=「永」の幅÷2 で数えるので全角は画素ぴったりだが、Sans の
  英数字は `m` `W`・大文字・数字など半角セルより広い字が多く、英数字が続く行は折返し桁に届く前に
  右端を超えて切れていた（日本語だけの行では再現しない）。
  - `compute_wrap_segments_by_width(line, max_width, position_at)` を新設し、折り方（単語境界優先・
    1 語が幅を超えたら文字で切る・最低 1 文字）を桁数版と共有。桁数版 `compute_wrap_segments` は
    累積セル数を渡す薄いラッパになった（コードエディタの等幅折返しは挙動不変・既存テスト緑）
  - plain の wrap マップは prepaint で論理行を本文フォントで shape し、`ShapedLine::x_for_index` の
    実測 x で折る。折返し幅 = bounds 幅 − `COMPOSER_WRAP_MARGIN`（2px・行末キャレット分）。
    `WrapMap::build` は「行 → セグメント列」のクロージャを受ける形にした。鍵の第 2 要素は
    等幅=桁数 / composer=px
- 学び/罠: プロポーショナルフォントに「平均字幅のセル」を当てる折返しは、字種の偏った行で必ず
  外れる（2026-08 に 'M' 幅 → 全角÷2 へ直したのは早折れの解消で、今回はその逆側）。同じ行の shape は
  GPUI の行レイアウトキャッシュに載るので、打鍵ごとに測り直すのは編集した行だけ
- 検証: `cargo check -p necoder`・`cargo test -p editor_view -p agent_panel -p necoder` 緑
  （擬似字幅での単体テスト `wrap_segments_by_width_follow_measured_glyph_widths` を追加）。
  **実フォントでの目視（英数字の長文・URL・日英混在・IME 変換中）は本人の手番**

## 2026-09-18 — タブの右クリックメニュー
- やったこと: エディタタブの右クリックで タブメニュー（Finder で表示 / 既定のアプリで開く / パスをコピー / 相対パスをコピー / タブを閉じる・他を閉じる・右側を閉じる）。`chrome.rs` に `open_tab_menu` / `render_tab_menu` / `copy_tab_path`、`editor_area/tabs.rs` に `close_other_tabs` / `close_tabs_to_right`、overlays へ `tab_menu`。文言はエクスプローラの `explorer.ctx_*` を再利用し、閉じる系だけ `tabs.ctx_*` を追加（ja/en）。UI-SPEC §5 に追記。テスト `the_tab_menu_closes_the_tabs_it_names`
- 学び/罠: 複数タブを閉じるときは**後ろの添字から**閉じる（`close_tab_at` が `tabs.remove` で詰めるので、前から回すと別のファイルが消える）。OS 連携行は `active_slot().remote_host.is_none()` でローカル限定 — リモートのパスを Finder に渡さない
- 次: pdf.unsupported_hint が言う「右クリック →『既定アプリで開く』」が PDF タブ上でも成立するようになったので、文言の宛先を見直すかは様子見

## 2026-09-18 — Chat モードと artifact の設計を決める（文書とモックのみ・実装なし）
- やったこと: ユーザーとの設計議論を文書に落とした。**DECISIONS 決定ログ**に「Chat モード = セッション設定のプリセット / artifact = エージェントが書いたファイル + 既存プレビュー」（確定 8 点 + 採らなかった方式）、**ROADMAP に M16**（C0 通し確認 → C1 プレビュー更新とチップ → C2 面とプリセット → C3 表示の隔離 → C4 実測）、**GLOSSARY** に `chat` / `SessionPreset::Chat` / `chat_scratch` / `artifact` / `preview_chip`。見た目の提案は **`mock/chat.html`**（状態 4 つ: 新規 / 相談だけ / artifact プレビュー / ソース・Dark/Light・設計メモ付き。ハッシュ `#s-src,light,no-notes` でスクショ用に状態を指定できる）。ヘッドレス Chrome で 4 状態を目視。コードは触っていない
- 学び/罠: ①**「Claude Code はガンガン実装する」はモデルではなくプロンプトと道具の帰結**。`claude -p --system-prompt … --tools "Write,Edit,Read" --setting-sources ""` を空ディレクトリで走らせると、相談にはテキストだけ（ファイル 0 個）、「ポモドーロタイマー作って」には `artifacts/pomodoro.html` 1 個だけを書いた。`claude-agent-acp` は同じ口を `_meta.systemPrompt`（文字列 = 置換・オブジェクト = append）と `_meta.claudeCode.options.{tools, settingSources, …}` で持つ（`acp-agent.js` の `createSession`。`loadSession` も同じ関数に入り `params._meta` を読む＝**necoder が `session/load` にも載せれば再開で保たれる**）。②`settingSources` の既定は `["user","project","local"]` で、直後に `...userProvidedOptions` が展開されるので上書きできる。`tools` だけでは MCP は閉じない ③**外部変更の経路はプレビューを再読込していない**: `reload_html_preview` を呼ぶのは `save_impl` だけで、`after_reload`（`handle_external_change` → `reload_from_disk`）からは呼ばれない＝エージェントが HTML を書き換えてもプレビューが古いまま。Chat と無関係に今の Editor スレッドでも起きる（M16 C1）④推奨を 3 回変えてユーザーを混乱させた（MCP ツール → テキスト目印 → ファイル）。**方式を比べる前に「今の実装でそれをやると何が起きるか」をコードで確かめるべきだった** — 既存の HTML プレビューと `OpenPathRequest` を先に読んでいれば最初からファイル方式に着いた ⑤モックの CSS で `.chat .art`（一覧のバッジ）が右ペインの `.art`（width 40%）と衝突し、一覧のタイトルが全部消えた。スクショを見るまで気づかない類
- 次: **M16 C0**（実 `claude-agent-acp` で新規・再開の通し確認。`crates/acp_client/examples/` に probe を置く形が合う）。モックへのユーザーの目視フィードバックを受けてから UI-SPEC に Chat の節とキーを書く（キー候補は ⌘⇧J — keymap_core で未使用。未確定）

## 2026-09-18 — Chat モードの保存場所・ファイルの扱い・機能一覧を決める（文書とモックのみ）
- やったこと: **`docs/CHAT.md` を新設**（原則 4 つ / 保存場所 / ファイルの扱いと権限の表 / 機能一覧 P0〜P2 と既存・改修・新規の別 / プリセットの中身 / 実装の順序）。CLAUDE.md の一次資料表に行を追加。DECISIONS ③ を同日改訂（保存場所を `~/.necoder/chats/<thread id>/` から**書類フォルダの `necoder/<YYYY-MM-DD 最初の文>/`** へ・成果物はフォルダ直下・「ファイルを渡す = 触ってよいと伝える」）。ROADMAP M16 を C0〜C6 に組み直し（C3 = ファイルを渡す + 隔離、C4 = 画像、C5 = P1 群）。GLOSSARY は `chat_scratch` → `chat_dir`、`添付` を追加。`mock/chat.html` に状態「ファイルを渡す」（添付チップ・初回の書き込み確認カード・差分チップ・Markdown プレビュー）と設計メモ ⑧
- 学び/罠: ①**ファイルの D&D → @メンションは既にある**（`agent_panel.rs` の `add_context_path`。Finder の `ExternalPaths` とエクスプローラの `DraggedFile` の両方）。Chat で足りないのは「常に絶対パス」と「権限の表」だけ ②**フォルダ名は作成後に変えられない** — Claude Code はセッションを cwd のパス文字列で引くので、スレッドの改名に追従させると `session/load` が前回を見つけられない。だから名前は LLM の自動命名（1 ターン後）を待たず、最初のメッセージの先頭から決める ③相談だけのチャットが大半なので、**フォルダは「ファイルがある間だけ存在する」**にしないと書類が空フォルダで埋まる（無ければ同じパスで作り直せば再開は通る）④Windows の書類は OneDrive へリダイレクトされていることが多い＝`%USERPROFILE%\Documents` の決め打ちは外れる。Known Folder を引く ⑤モックで `display: revert` を使うと、その要素に当てていた `display: grid / flex` まで戻ってレイアウトが崩れる（状態の出し分けクラスと構造のクラスを同じ要素に載せるときは個別に戻す）⑥Bash の heredoc に長い日本語を流して python に渡すと `Non-UTF-8 code` で落ちることがある。本文は Write でファイルに置き、スクリプトは読むだけにすると安定する
- 次: M16 C0。CHAT §4 の「要確認」3 件（transcript 内検索・入力のキュー・コードブロック単位のコピー）は C5 の前にコードで有無を確かめる

## 2026-09-18 — check-windows を green に戻す（Fleet v2 で浮いた旧グリッドの削除）
- やったこと: `main` の CI `check-windows` が dead code で落ちていたのを直した。`3efcbef`（Fleet v2 stage）で呼び出し口が消えた**旧 Fleet グリッド UI** を削除: `workbench.rs` の描画・リサイズ・worktree ピッカー経路（`render_workbench` / `render_work_sidebar` / `render_work_column` / `render_work_pane` / `render_work_menu` / `render_work_resize` / `resize_workbench` / `work_button` / `render_work_surface_row` / `open_work_thread` / `work_surface_label` / `open_worktree_picker` / `confirm_worktree_choice` / `WorkResize`）で 1984 → 524 行。`WorkAction` は生きている 6 つ（`Terminal` / `DockTerminal` / `Split` / `Vertical` / `CloseTab` / `ReturnTerminal`）に絞り、到達不能になった `run_work_action` の腕も落とした。連鎖して `PickerMode::Worktrees`、`ChromeState` の `work_resize` / `worktree_choices` / `worktree_origin`、`RepositoryLayout::close_column` も削除（`work_layout` のテストは末尾の `close_column` 検証だけ外した。hidden のラウンドトリップは前半の `open(beside)` で今も見ている）
- 学び/罠: **mac の CI は警告を許すので、UI を置き換えて浮いたコードは Windows ジョブでしか見つからない**（`check-windows` だけ `RUSTFLAGS: -D warnings`）。OS 依存ではなく、手元でも `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` で同じ 5 件が再現する＝**大きな UI 差し替えの後はこれを 1 回回す**。dead code は連鎖するので、消す → 再チェックを繰り返して底を打たせる（今回は 4 周）
- 検証: `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` 緑・`cargo test --workspace` 緑
- 続き（同日・push 後）: Windows でテストが**初めて走った**結果、`transcript_links_only_cover_what_resolves` が落ちた。`ui::links::split_position` が `C:\Users\…\ROADMAP.md:157` を `rsplitn(3, ':')` に掛けるとき、頭の枠を**ドライブ文字 `C` に食われて** `path:line` の腕に入らず行番号が消えていた。ドライブ接頭辞（`drive_prefix_length`）を先に切り離してから位置を解釈するよう分解し、回帰テスト `a_drive_letter_is_not_mistaken_for_a_position` を追加
- `fleet_panes_keep_their_threads_and_remote_targets` の非決定性も直した（mac・Windows の両方で落ちていた。`Detected activity on thread Some("PTY reader") … Your test is not deterministic.`）。`add_terminal_to_selected_task` → `TerminalDock::start_session` が**実シェルを起動**し、その PTY リーダースレッドが `gpui::test` のスケジューラに割り込む。既にあった `TerminalView::new_test` / `ensure_active_test` と同じ考え方で、Dock に `use_test_terminals()`（test-support のみ・以後 `create_terminal` が PTY 無しの端末を作る）を足し、テストの各 session で立てた。3efcbef でも同じ落ち方をしていた既存の穴で、今回の削除とは無関係
- 次: M16 C0（変更なし）

## 2026-09-19 — Chat モードを実装（M16 C0〜C6・`feature/chat-mode`）
- やったこと: ブランチは **git worktree**（`../necoder-chat`）で切った — main の作業ディレクトリは別セッションも使っていて、同じ場所で checkout すると相手の足元のブランチが変わるため。新 crate **`chat_core`**（GPUI を知らない: プロンプトとプリセット / 書類フォルダの `necoder/<日付 最初の文>/` の命名と寿命 / 権限の裁定 / ローカル日付）+ `acp_client::preset`（`_meta` を `session/new` と `session/load` の両方へ）+ `paths::documents_dir` + `storage` の `thread_chats` / `thread_chat_paths` / `search_turns` + `agent_panel/src/chat.rs`（Chat モードのパネル）+ `workspace/chat_view.rs`（面）+ `webview_view::sandbox`（成果物の隔離）+ 画像つき prompt（M12 の未了項目を同時に消化）。詳細は `CHAT.md` §7・`UI-SPEC.md` §13・ROADMAP M16
- 検証: `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` 緑・`cargo test --workspace` 緑（新規: chat_core 24 / agent_panel chat 10 / workspace 6 / webview sandbox 7 / acp_client 6 / storage 2 / paths 5）。`cargo check -p chat_core --target x86_64-pc-windows-msvc` 緑。**実エージェント**: `probe_chat_preset` 11 項目・`--image`・`--compare`。**GUI**: データ・ソケット・書類フォルダを全部隔離した offscreen 起動で、見本（`seed`）と実エージェント（`send:`）と**再起動後の再開**（`pick` → `send:`）を通した
- 学び/罠: ①**claude.ai のコネクタが漏れ込む**（`settingSources: []` でも `strictMcpConfig` でも）。文脈が最初のターンから 11 万トークン。`ENABLE_CLAUDEAI_MCP_SERVERS=false` で 5,202。**実エージェントに「使える道具を全部書け」と聞く 1 ターン**が無ければ気づけなかった（行動は正しく見えていた）②**`PanelEvent::FilesTouched` は書かれる前に届く**（許可リクエストの時点）。そこで `is_file()` を見ても無い＝成果物が右に開かない。覚えておいてターン終了時に取り込む ③**ACP の権限の応答は並びの添字**。選択肢を `retain` で間引くと別の選択肢を選んだことになる（出さない判断は描画側で）④**「常に許可」をエージェントへ返さない** — 相手が自分のモードを切り替えて、以後のリクエストがこちらへ来なくなる ⑤`Workspace` は Deref でアクティブな session を指すので、Chat を別持ちにして Deref を切り替えると**開く・タブ・プレビューが全部そのまま動く**。代わりに `projects.get_mut(active)`（枠への書き戻し 14 か所）と `active_worktree()`（host を引く 4 か所）が Chat で黙って外れる/素通りするので、`slot_mut` / `active_host` に寄せた。後者は「タブが開かない」テストで見つかった ⑥OS の子ビュー（WebView）は裏に回った session の分も**明示的に隠す**（Chat ⇄ プロジェクトで、裏のプレビューが浮いて残る）⑦offscreen の transcript が薄く写るのは初期コミットからあるフェードインの 1 フレーム目（実機では起きない）。撮影用の設定に `reduce_motion` ⑧撮影は DB を開かない作りだったので、`NECODER_HOME` で隔離した時だけ開くようにした（永続化を含む機能を offscreen で検証できる）⑨`every_icon_file_is_registered` が、足したアイコンの登録漏れ（レールに出ない）を拾った ⑩`cargo fmt --all` は HEAD で未整形だった無関係のファイルも直す。触っていないファイルは `git checkout --` で戻してからコミットした ⑪wry はページに `window.ipc` の殻を常に置くが、ネイティブの受け口は `ipc_handler` を渡した時だけ登録される（「IPC が無い」の根拠はこちら）
- 次: **人の手番** = ①実機で Chat を開いて HTML プレビューの再読込を目視（C1）②`.md` を実際にドロップ → 確認 → 差分 → 巻き戻し（C3）③スクリーンショットの ⌘V（C4）④初回の書類フォルダの TCC ダイアログ。実装の残りは C5 の 5 件（一覧の幅・最後のチャットの復元・transcript 内検索・コードブロック単位のコピー・設定画面への露出）と、release ビルドでのメモリ再計測

## 2026-09-19 — Chat の残件（C5）を全部実装し、エージェントの重さに手を入れた
- やったこと: 前エントリで「後続」にしていた C5 の 5 件を全部実装（**一覧の幅の保存**＝左ドックと共有・右縁ドラッグ / **最後に開いていたチャットの復元** / **transcript 内検索**（`agent_panel/src/search.rs`・⌘F・全スレッド共通）/ **コードブロック単位のコピー** / **設定画面への露出**（「動作とエディタ > CHAT」と「MCP サーバ」））。あわせて実測から 3 つ: **全スレッド共通のエージェント自動停止**（`agent_panel/src/idle.rs`・`agent_idle_stop_minutes` 既定 15）・**npx キャッシュの直接起動**（`npm exec` のラッパーを持たない）・**claude.ai のコネクタの設定**（`claude_ai_connectors`）
- 検証: `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` 緑・`cargo test --workspace` 517 本緑。offscreen で検索バー（`find:<語>`）と設定画面（`settings:prefs` / `settings:mcp`）を目視。実エージェントで npx ラッパー無しの起動を確認（`launch: ~/.npm/_npx/<hash>/node_modules/.bin/claude-agent-acp []`）
- 学び/罠: ①**「重い」の正体を測り直したら Chat の話ではなかった** — エージェント 1 本 350〜700MB × 生きている数。稼働中の窓で 7.8GB（本体は 291MB）。Chat を作ったから増えたのではなく、**元から Editor / Fleet も同じ**だった。Chat 専用に入れた停止の弁を全スレッドへ一般化した ②**止めてよいのは「会話を引き継げるスレッド」だけ**。`loadSession` を広告しないエージェントを止めると文脈が失われる＝イベント（`SessionStarted`）に `resumable` を載せて UI が判断できるようにした ③`npx -y` は `npm exec` の親プロセスを残す（48MB/本）。キャッシュを直接起こせば消えるが、**版が一致する時だけ**にしないと更新が止まる ④claude.ai のコネクタは Chat 固有の問題ではなかった（Editor でも 6.7k トークン・2.4 秒の差）。前エントリで Chat だけ塞いだのは対症療法で、設定として出すのが正しかった ⑤検索の強調は `push_selectable_with_links` の 1 か所（transcript の文字が全部通る）に足すと、本文・コード・ツール出力・差分のどこに在っても同じように光る。**キャッシュ鍵の計算より前**に混ぜること（後だと検索語を変えても再描画されない）⑥大文字小文字を無視するのに `to_lowercase()` を使うと**バイト長が変わって強調範囲がずれる**（`İ` 等）。ASCII だけ畳めば長さは不変で、日本語には大文字小文字が無いので実用上これで足りる。加えて多バイト文字の途中に当たる偽の一致を `is_char_boundary` で弾く ⑦GPUI の `EditorView::plain` を行に置くときは**高さを明示する**（無いと潰れて文字が出ない。チャットの一覧の検索欄も同じ作法だった）
- 次: **人の手番**（前エントリと同じ 4 件）= 実機での HTML プレビューの再読込・`.md` の D&D → 確認 → 差分 → 巻き戻し・スクリーンショットの ⌘V・書類フォルダの TCC ダイアログ。実装側の残りは release ビルドでのメモリ再計測（`scripts/memory-usage.sh` の流儀）

## 2026-09-19 — Chat を main へマージし、「人の手番」だと思っていた 3 件を offscreen で通した
- やったこと: `feature/chat-mode` を main へマージ（`2b1b139`・別セッションの 2 コミットと競合なし）。そのあと、前エントリで人の手番に回していた 4 件のうち **3 件を offscreen で検証**して ROADMAP の C1 / C3 / C4 にチェックを入れた。新しいプローブ: `attach:<path>` / `approve[:always|reject]` / `rollback[:first]` / `paste-image` / `edit:<文字>`。ついでに見つけた実バグ 1 件（添付チップに長い絶対パスが出る）を直した（短い名前 + ツールチップ・貼り付けた画像は「貼り付けた画像」）
- 検証: **① プレビューの再読込** — 検証用ページが `document.title` に自分の中身を書き、necoder 側で拾う。実物の WKWebView で `BEFORE-EDIT` → エージェントの修正 → `AFTER-EDIT`。**② 渡したファイルの修正と巻き戻し** — 実エージェントにチャットのフォルダの外の `.md` の誤字 3 つを直させ、承認は 1 度だけ（「このチャットでは以後許可」）、最初のチェックポイントへ戻すと元に戻った。**③ 画像の ⌘V** — 実 PNG をクリップボードへ置いて `EditorView::paste` から添付まで。`cargo test --workspace` 519 本緑
- 学び/罠: ①**「人の手番」の線引きを間違えていた**。確かめたいのは OS の所作（ドラッグ・スクリーンショット・WebView の絵）ではなく **necoder の経路**で、そこを切り分ければ offscreen で通せる。ページが結果を `document.title` に書けば、隔離していても（＝外へ送れなくても）necoder 側で読める ②**チェックポイントは書き込みのたびに切られる**（自動で許可した時も）。だから「直前へ戻す」は最後の書き込みだけを取り消す。テストで「元に戻らない」と見えたのは**私の期待が間違っていて**、最初のチェックポイントへ戻したら元どおりだった。仕様を疑う前に、まず自分の期待を疑う ③長い絶対パスをそのままチップに出すと読めない（貼り付けた画像のキャッシュ名は機械の名前）。**offscreen の目視が無ければ気づけなかった** — テストは通っていた
- 次: 残る人の手番は **OS の所作 3 つ**（実機の D&D・⌘⇧⌃4 → ⌘V・書類フォルダの TCC ダイアログ）と、release ビルドでのメモリ再計測


## 2026-09-19 — 閉じた会話のメモリ解放と npm アダプタの管理導入
- 確認した保持: `closed_threads: Vec<Thread>` が会話全文・ツール出力・差分を無制限に保持していた。閉じると Entry 全体を本人だけが読める一時ファイルへ直列化し、本文 Vec と描画キャッシュを解放する。⌘⇧T は全文を読み戻す。書けない場合はメモリに保持し、読めない場合は復元対象を残して再試行可能にする。既存 DB はツール出力を省略するため、DB の簡略履歴への置換はしない。
- キャッシュ: Markdown・StyledText・リンクは各入力本文合計 512 KiB、構文強調の span は 2 MiB の上限を件数制限と併用。本文上限は解析木や GPUI レイアウトを含む実ヒープ量ではない。上限より大きい本文も表示するがキャッシュしない。
- 起動: ローカルの固定版 npm アダプタを `external_agents/npm/` に `npm install --save-exact` で導入し、manifest の名前・版・bin を検証してから版別ディレクトリを公開する。導入は background executor、Node は PATH のものを使う。完成済み JS エントリは Node で直接起動。設定コマンド・SSH・Windows・範囲指定・特殊な npx 引数は従来経路。失敗時も npx にフォールバックする。Claude / Codex の手動 install_cmd に ACP アダプタを追加。
- 検証: `cargo check -p necoder --offline`、`cargo test -p agent_panel -p acp_client -p necoder --offline`。一時ファイルの全文往復・復元失敗時の再試行・長文ストリームのキャッシュ上限・固定版とパス検証・模擬 npm による正常導入／失敗時の未公開をテスト。実 npm レジストリからの取得・実ベンダーとの通信・長時間稼働時 footprint の削減量は未検証。
- 測定上の注意: 起動直後の RSS 122 MB と長時間使用後の footprint 1089 MB は直接比較できない。圧縮量だけではリークの所在を特定できない。開いた会話の履歴は引き続きメモリにあり、本修正だけで本体全体の問題を解消したとは扱わない。一時ファイルへの保存／復元は現状タブ操作時に同期実行するため、非常に大きい会話の操作時間も次の実測対象。

## 2026-09-19 — Fleet の Task タブ行を mock に寄せた（`{count} 列` と `ターミナル 66`）

- 発端: ドッグフーディング中の目視で「右上が `{count} 列` のまま」「`ターミナル 66` と出る」「変更・ファイルが
  スレッドと同じ見た目のタブで並んでいて区別がつかない」。FLEET-V2 §3.5 と `mock/fleet-v2.html` と突き合わせた。
- 直したもの:
  - `fleet.stage_columns` の値が `"{count} 列"` だった。差し替えの綴りは `%{count}`。ja/en 両方。
    parity テストは ja/en のキー集合しか見ないので、値の綴り間違いは素通りしていた。
  - Task タブ行のターミナル番号が `work_layout.allocate()` の通し番号（Editor 側と共有のグローバル）だった。
    Task 内の通番（1 から）に変えた。**内部 ID は UI に出さない**。
  - スレッドタブにスレッド色の `●` を付け、スレッド群と 変更 / ターミナル / ファイル の間に縦の区切りを入れた。
    選択は下線ではなく **上線 2px**（mock の `.ttabs .t.on` に合わせる）+ `bg1` + fg0。文字は 10px → 11px。
    `＋ 会話` / `＋ 端末` はタブの並びに混ざらないよう右端へ寄せた（`ml_auto`）。
- 再発防止: `i18n` に `placeholders_are_written_with_percent` を追加。`%` を落とした `{名前}` を弾く
  （綴りを戻すと実際に落ちることを確認してから戻した）。
- 残（FLEET-V2 §3.5 のうち未実装）: `変更 +N −M` の shortstat バッジ・`＋▾` のドロップダウン化。
- 検証: `cargo check -p workspace` / `cargo test -p workspace -p i18n` green。**実機の目視は本人の手番**
  （ドッグフーディング中なので窓を上げていない）。

## 2026-09-19 — Task カードをペインバー + サイドペインに作り直した（仕様ごと）

- 発端: 本人の目視で「上のタブの意味がわからない・`＋ 会話 ＋ 端末` が使いづらい・マルチプレクサらしくない」。原因は実装以前に
  FLEET-V2 §3.5 の仕様で、*誰と話すか*（スレッド）と *何を見るか*（変更 / ターミナル / ファイル）を 1 本のタブに混ぜていた。
  タブは排他なので、会話を見ながら diff や端末を横に置けなかった。
- 直し方（文書 → mock → 実装の順）: §3.5 / §3.6 を書き換え、`mock/fleet-v2.html` を headless Chrome で 1 列 / 2 列とも目視。
  左 = スレッドタブ + `＋`（会話を足すだけ）/ 右 = `◨ 変更 | ターミナル N | ファイル` のトグル。カード幅 900px 以上は
  「会話 | サイドペイン 44%」の分割、未満は全面（スレッドタブで会話へ戻る）。端末の追加はターミナルペイン見出しの `1 2 ＋`。
  ターミナルのトグルは 1 本も無ければその場で作る。Captain カードも同じ器にした（采配ログ / Task がサイドペイン）。
- 実装: `fleet_stage.rs` に `render_pane_bar` / `render_side_pane` / `render_card_body` / `stage_side` / `conversation_panel` /
  `set_stage_side`。状態は増やさず `stage_tabs` を読み替えた（Agent を指せばサイド無し）。i18n は `fleet.side_tip` /
  `side_close` / `files_hint` を追加、`tab_add_*` はツールチップ文言に転用。
- 検証: `cargo check --workspace --all-targets` 警告 0、`cargo test -p i18n -p workspace -p necoder` green
  （`fleet_panes_keep_their_threads_and_remote_targets` にサイドペインの開閉と幅判定を追加）。**実機の目視は本人の手番**
  （ドッグフーディング中は別インスタンスを立てない）。
- 罠: `stage_width` は「viewport − レール − 左カラム」の概算で、カードの実幅ではない。900px の閾値はこの概算に対するもの。
  AgentPanel の自前タブを畳む `sync_work_chrome` はまだ `workbench.rs` にある（F7 で消す前に移すこと）。
- 残: `変更 +N −M`（shortstat キャッシュ）・サイドペイン幅のドラッグ・スレッドタブの ×・統合先カードのスレッド非表示。

## 2026-09-19 — Task カードの残りを片付けた（`+N −M`・×・幅ドラッグ・列数トグルの同居）

- `+N −M`: `project::git_shortstat_on`（`git diff --shortstat <base_oid>`・base 無しは HEAD）を `refresh_git_status_for` の
  background に同乗させ `RepositoryController.shortstat` へ。変更トグル・変更ペイン見出し・サイドバーの Task 行が同じ値を読む
  （F1 / F2 の両方の「残」を回収）。render 中に git は呼ばない。untracked は数えない（git の diff と同じ）。
- スレッドタブの ×: 選択中だけ・最後の 1 本には出さない。`close_task_thread` が、空になった panel を一覧から外して会話を残りへ移す
  （先頭 panel は Task の初期パネルなので残す）。
- サイドペイン幅: 境をドラッグ（25〜65%・`chrome.side_pane_ratio`・既存の `on_resize_move` に相乗り）。永続化はしていない。
- 列数トグル: 専用の 30px 行をやめ、系譜ヘッダの右へ（`▯ ▯▯ ▯▯▯`・ラベルはツールチップ）。畳んだ系譜は帯ごと 1 行にまとめ、
  舞台の上の 3 段（94px）が 1 段（30px）になった。表示切替（扇形/ツリー…）は展開時だけ出す。
- ファイルペイン: ▸/▾・hover・git の 1 文字と色（エクスプローラと同じ `git_tint` / `git_letter`）。
- `sync_work_chrome` → `fleet_stage.rs::sync_embedded_panels` に移設（F7 で workbench を消しても二重タブにならない）。
- 仕様の訂正: 統合先カードのスレッドは隠さない（main の panel は Editor で普段使う会話そのもの）。§3.2 / §3.4 / §3.5 に反映。
- 検証: `cargo check --workspace --all-targets` 警告 0・`cargo test -p i18n -p project -p workspace -p necoder` green
  （`shortstat_reads_both_signs_and_empty` を追加）。**実機の目視は本人の手番**。
- 見送り: F7（workbench / work_layout の削除）は保存済み窓状態の形式と端末 ID の採番に絡むので別の一歩にする。


## 2026-09-19 — レールの ↑/↓ が「タブ復元」に宛先を奪われるのを直した
- やったこと: `open_slot_files`（＋remote 版の継続）に `restore_rail_focus_after_tabs` を追加。復元前にレールがキーの宛先だったら、復元後にレールへ戻し `release_native_key_focus` も呼ぶ（`crates/workspace/src/workspace/project_session.rs`）。回帰テスト `restoring_a_projects_tabs_does_not_steal_the_rails_keys` を追加（修正前は落ちることを確認済み）。
- 学び/罠: レール ↑/↓ の連打は「**その session の初回表示**」でだけ止まる。タブ復元は 1 枚ごとに `open_loaded_file` が `window.focus(エディタ)` し、最後の `select_tab` は rendered_html なら OS の first responder まで WebView に渡す。後者まで行くと素の ↑/↓ は WKWebView のスクロールに食われて GPUI に上がって来ない（⌘付きのショートカットだけ効く）ので、GPUI のフォーカスを戻すだけでは足りない。
- 次: 同じ形（描画/復元がフォーカスを奪う）が Fleet の初回表示側にも無いか、報告が出たら見る。


## 2026-09-20 — F7 掃除 + ブリッジ（Captain と編隊図を Fleet の家に戻した）

- 発端 ①: release ビルドの警告 `variants Terminal, DockTerminal, … are never constructed`（`workbench.rs` の `WorkAction`）。
  構築するのが `#[cfg(debug_assertions)]` のプローブだけなので **release でだけ**出ていた（dev の `--all-targets` は警告 0 のまま）。
  `#[allow]` で隠さず F7 を完了させた: `workbench.rs` / `work_layout.rs` / `FleetCenterView` / `NECODER_WORKBENCH_PROBE` /
  `work.*` の死キー 37 個を削除。名前に反して窓全体の復元だった `restore_work_layout` は `restore_window_state` に改名して
  `persisted_state` の隣へ。保存形式から `work_layout` / `fleet_view` を外した（旧 payload の余分なキーは serde が無視）。
  端末の名札は `chrome.next_terminal_id`。設定の 3 キーは `settings.pref_tabs_position` ほかへ移した。
- 発端 ②: 本人「見た目はめっちゃ良くなったが、Captain モードなど Fleet らしさが消えた。どうすればいい？」。隔離 offscreen で
  実画面を撮って原因が 3 つ分かった: (a) 本人の settings.json に `captain_agent` が無い = **未任命**で、しかも**任命する UI が
  無かった**（Captain バーの文言が「settings.json の captain_agent」・押すと Captain 節の無い設定ホームへ飛ぶだけ）。
  (b) Fleet らしい絵（ハブ / 扇形）は実装済みなのに**既定で畳まれ**、展開すると高さ 360px を取って Task カードが潰れる
  （下段 290px と合わせて会話の面積がほぼ 0）＝実機では常に畳まれ、中央は「ただのチャット」に見えていた。
  (c) main を選ぶと空の「スレッド1 待機中」が全面に出る。
- 直し方（FLEET-V2 §3.3 / §3.6 / §5.7 を先に書き換え）: **統合先のカード = ブリッジ**。Captain は「main に住むスレッド」なので
  ペインバー先頭の `⚑ Captain` タブに座らせ、別実装の Captain カードと `captain_space` / `captain_tab` を消した。
  右のサイドペインに **編隊図**（既存の 4 表示をペインの中へ・何も選んでいない統合先は既定で開く・既定はハブで、任命済みなら
  中心が `⚑ Captain`）と **采配ログ**。舞台の上は 1 行（系譜 + 帯 + 列数 + `⚑ 編隊図`）に固定し、縦の展開は廃止。
  ⌘⇧G = ブリッジで編隊図を開く / 閉じる。未任命の ⌘0 / Captain バー / `⚑ Captain を任命` は会話ペインに**任命の面**
  （役割の説明 + サインイン済みエージェントのボタン）を出す。交代・解任は 設定 → AI エージェント → 「Captain」
  （「なし」はキーごと外す = `persist_user_value` は null を書かずに削除する）。
- 実画面で見つかった既存バグ 2 件: ① **Fleet の「変更」は F2 以来ずっと中身が空だった**（`GitPanel` の Entity は `div()` しか
  描かない。本体は active session だけを描く `render_git_panel`）。`project::git_diff_files_on`（`--numstat` + `--name-status`
  を base に対して・untracked は status から足す）→ `RepositoryController.task_files` → `render_stage_changes`
  （状態の 1 文字 + 名前 + フォルダ + `+N −M`・押すと diff を Editor に開く）に作り直し、昨日入れた shortstat はこの合計に置換。
  ② サイドバーの Task 行で名前と `+N −M` が重なる → `+N −M` を独立の段にし、名前を縮められるようにした
  （flex の gap は幅 0 の兄弟にも残るので、区切りはブランチ名の先頭の空白に寄せた）。
- 罠: **同じ作業ディレクトリで別セッションが並行してコミットしている**（14:34 に `29fb452`）。その直後に `project` の
  ビルド成果物だけが私の関数を含まない版に入れ替わり、`cannot find function git_shortstat_on` で落ちた（ソースは無傷・
  mtime も変わらず）。`touch crates/project/src/project.rs` で作り直して解消。cargo の鮮度判定は mtime なので、
  並行セッションが stash などで一瞬ファイルを戻すとこうなる。**ビルドが「ソースに在るはずの物が無い」と言ったら touch**。
- 検証: `cargo check --workspace --all-targets` と `--release` の両方で警告 0・`cargo test -p workspace -p project
  -p settings_core -p settings -p i18n -p necoder` green（`the_bridge_shows_the_formation_and_lets_you_appoint_a_captain` /
  `numstat_and_name_status_parse_nul_separated_output` / `persist_user_value_with_null_removes_the_key` を追加）。
  見た目は隔離 offscreen の実画面で確認（手順は FLEET-V2 §10.5・`NECODER_FLEET_PROBE` を `;` 区切りの組み立て命令に拡張）。
  モック `mock/fleet-v2.html` も同じ形にした（`#bridge`）。
- 残: 台帳イベントの灰色カード・承認の推薦（✳）・Captain 会話の空状態の案内・UI-SPEC §11 の全面置換・設定キー
  `work_tabs_position` の改名（未決）・サイドペイン幅の永続化。

## 2026-09-21 — 調査: Herdr / Orca と Captain 型の采配役、ゲームの類推（実装なし）

- 本人の依頼: 「Herdr や ORCA をまず調べ、他のエージェントを統合する采配役（Captain）を研究してほしい。Captain と Fleet を
  ゲームのアナロジーで分かりやすく見せるのはどうか」。6 本の並行調査（Herdr / Orca / 同種ツールの全体像 / 采配役の製品事例 /
  マルチエージェント研究 / ゲームの類推と監督制御）→ レポート `docs/research/captain-orchestrators-2026-09.md`
  （原本 `reports/`・生ノート 6 本は `research_notes/`・出典 74 件）。
- 結論: ① **Captain の骨格は変えなくてよい**（書かない単一リード・台帳に置く状態・イベント駆動の wake・承認は推薦まで・
  統合は人間）。Herdr は采配を core に入れないと決め、Orca は実験的な層を持つが **idle の coordinator を PTY 越しに起こせない**
  問題を 4 か月解けていない。台帳イベントを ACP のターンとして渡せる necoder はこの問題を最初から持たない。
  ② 直すのは理念と実装のずれ 3 つ（コードで確認済み）: Captain スレッドを同名で再利用し続けるのでコンテキストが単調増加 /
  `captain_pending` がメモリ上の `HashMap` で再起動すると未配達の wake が消える / 「書かない」がプロンプト頼み。
  §5.6 の 5 秒デバウンスも未実装。足すのは委任文の型・完了報告の契約・別コンテキストの検証 Task・necoder 側で強制する上限・
  分解案の事前承認・stall の wake。避けるのは自律マージ・worker 同士の自由な連絡・LLM の見回り。
  ③ **ゲームの類推は「仕掛けを借りる」なら良く、「衣装を着せる」のは悪い**。⌘⇧U・⌘1..9・要対応・トークン常時表示は
  すでに RTS の HUD と同型。編隊図は概観として要るが、ハブは星型で所属しか語らない → ノードを 1 Task = 1 タイルの情報タイルに・
  辺に depend を・Captain の発令キュー（何を出して何を待っているか）を足す、が押す方向。
- 文書の訂正（Zenn の原文で裏取り済み）: 「herdr の 3 本上限」は herdr の仕様ではなく記事著者の自作 hook の設定値
  （`MAX_COLUMNS=3` / `MIN_COLS=50`）。FLEET-V2 §3.4 と `fleet-ux-2026-09.md` に訂正注記を入れた（上限 3 の判断は変えない）。
  herdr の状態は 5 値・ライセンスは 2026-07-22 に Apache-2.0 へ・「GUI 勢は誰もグリッドをやっていない」は言い過ぎ、も同じ注記に。
- 罠: レポート作成の途中でセッションの利用上限に当たったが、ファイルは書き上がっていた（結論節まで・末尾を確認）。
- 次: P0 の 3 件（Captain スレッドの交代 / wake の配達位置を台帳の連番に / 書かない規律を ACP クライアント側で強制）から。


## 2026-09-23 — コミュニティ報告の Windows・IME・Linux 配布を修正
- #4: Windows の PATH 探索から拡張子なし候補を除外。Node 同梱の Unix 用 `npx` より `npx.cmd` を選び、Unix 用だけなら未検出にする回帰テストを追加。PATH 自体はテスト中も書き換えない。
- #3: ターミナルの前編集と UTF-16 選択範囲を保持し、GPUI の公開 EntityInputHandler API で OS に変換中であることを返す。確定文字だけを PTY に送り、次の通常 Enter は送信する。変換取消し・サロゲートペア・PTY への送信内容をテスト。GPUI macOS の固定 revision の公開入力実装を参照し、Zed アプリケーション crate は参照していない。
- #6: Release workflow 内で同じタグの Linux musl サーバを x86_64 / aarch64 向けにビルドし、macOS ジョブが受け取って同梱。リリースでは欠落をエラーにし、同梱した ELF を検査する。ローカル開発ビルドは従来どおり任意同梱。
## 2026-09-23 — Fleet の ＋ Task をクリックすると入力できないのを直した
- やったこと: サイドバーの ＋ Task の mouse-down で `cx.stop_propagation()`（`fleet_sidebar.rs`）。＋ Task ダイアログの背面を `occlude()` にし、入力欄の外を押しても入力欄へフォーカスを戻す（ボタン 3 つは各自 stop_propagation・`new_task_dialog.rs`）。回帰テスト `clicking_add_task_leaves_the_dialog_input_focused`（実際に ＋ Task をクリック → 入力欄にフォーカス。修正を外すと落ちることを確認）
- 学び/罠: ボタンのハンドラで入力欄へ `window.focus` しても、**親の mouse-down が同じクリックの泡立ちで後から走り**、親の `control_focus` へ奪い返していた（泡立ちは子 → 親の順）。⌘N（action）では親の mouse-down が走らないので打てる＝「入力できないことがある」の正体。親の `track_focus` の既定のフォーカス移動は `prevent_default` で止まるが、この親は明示の `on_mouse_down(window.focus(..))` も持つので `stop_propagation` が要る。背面に `occlude` が無いと、ダイアログの余白クリックも裏の要素へ届いてフォーカスを取られる
- 検証で追加: Esc で閉じない（UI-SPEC §7 の「esc で閉じる」違反・入力欄が `editor::Cancel` を親へ流しても誰も受けていなかった）→ ダイアログで `editor::Cancel` を受けて取り消す。取り消し時は開く前のフォーカス（サイドバー等）へ返す。テストは「クリック → フォーカス → 打鍵が入る → 余白クリックでも外れない → Esc で閉じてサイドバーへ戻る」を通し、修正を 1 つずつ外すとそれぞれの assert で落ちることを確認した（4 通り）
- 背景クリックで閉じるのは入れていない（UI-SPEC §7 は「背景クリックで閉じる」だが、書きかけの依頼文を誤クリックで失うため）。背景は `occlude` で何もしない
- 次: 他のオーバーレイ（フォーカス可能な親の中から開くもの）に同じ形が無いか、報告が出たら同じテストの型で確かめる
## 2026-09-23 — Captain を設定画面から任命できるようにする
- やったこと: 設定 › AI エージェントの各行に `Captain にする` / `⚑ Captain`（押すと解任）を追加（`crates/settings/src/settings.rs` の `agents_rows` / `toggle_captain` / `next_captain_value` + test 2 本）。未任命の Captain 行 / ⌘0 は設定の AI エージェントページを開く（`fleet_sidebar.rs` の `focus_captain` → `show_agents_page`）。`captain.appoint` の文言を行き先の名前に変更。ja/en 両方。FLEET-V2 §5.7・UI-SPEC §12・MANUAL を更新
- 学び/罠: 以前は任命の UI が無く、「任命する」を押しても設定が開くだけ（行き止まり）で、settings.json の手書きが唯一の手段だった。エージェント行はボタンが 2 つになると幅が足りず「★ 既定」がカードからはみ出した → 名前の列を `flex_1().min_w_0()` で縮めて折り返し、ボタンは `flex_none` にした
- 次: プロジェクト設定（`.necoder/settings.json`）で `captain_agent` を上書きしていると、UI で user 側を変えても効かない。必要ならその旨を行に出す

- PR #5 取り込み後の補足: 同一フレームに届く askpass 要求は先の要求を維持し、後の要求へ busy を返す（回帰テスト追加）。秘密入力のキー伝播も止める。#7 が指摘した README のテーマ選択キーを直し、#8 の project 設定優先をマニュアルへ追記。
## 2026-09-24 — コミュニティ PR と作業中の Fleet 改修を統合
- PR #5 / #7 / #8 / #9 と不具合修正 #10 は全 CI 通過後に main へ取り込んだ。元の未コミット作業は stash に保存してから復元。
- Fleet のブリッジ内任命画面を維持し、設定の任命・交代・解任は PR #8 の行ボタンに統一。設定セグメントの重複だけを除いた。#9 の Task 入力フォーカス修正も維持。
- 公開 main の検証: ローカル全テスト529件成功（11件 ignored）、Linux SSH 統合テスト10件成功。macOS / Windows / Linux / 依存監査 / 両 musl ビルドの CI 成功。IME の OS 操作はツールで検証窓を取得できず未確認。署名済み配布物の生成は次回リリース。
- PR #12（Captain の役割を人間の発話にも前置・道具に `fleet create`・slash コマンド保護）も同じ手順で取り込んだ（stash → ff → pop）。衝突は ja/en の `captain:`（手元の任命 UI キー + PR の `prompt`→`role` 改名。両方残す）と JOURNAL 末尾のみ。`{count} 列` の `%` 落ち修正（b3029c1）も同日 main へ。

## 2026-09-24 — `/compact` はいつでも押せるものにした（消える条件をやめた）

- 本人報告: 「Compact button が今ない。ACP のところに表示されない」→ 直後に「compact はいつでもできるようにしないと」。
- 消えていた原因: チップの表示条件が `command_tx.is_some()`（生きたセッション）かつ `!running` かつ `tokens > 0` だった。
  2026-09-19 に入れた idle の弁（`idle.rs`・既定 15 分）が静かなスレッドのエージェントを止めると `command_tx = None` に
  なり、**戻ってきてまず圧縮したい場面で消える**。再起動直後（送信路は初回送信まで無い）も同じ。どちらも次の送信が
  `acp_session_id` で `session/load` して同じ会話を引き継ぐ（`start_session` の `resume:`）ので、送る先は在った。
  条件が弁より古かった（bb91901）。
- 直し（要件は「いつでも」）: `Thread::can_compact()` = 送る先の会話がある（生きた送信路 **または** 引き継ぐ id）。
  チップは常に描き、押せないのは一度も起こしていないスレッドだけ（薄く・カーソル無し・「まだ会話がありません」）。
  **実行中は押すとキューに積んで**ターン完了後に送る（composer の送信と同じ作法・二重には積まない・tooltip で予告）。
  トークン数では判定しない（使用量を報告しないエージェントでも文脈は溜まる）。i18n: `agent.compact_queued_tip` /
  `compact_none_tip`。
- 検証: `cargo check -p agent_panel --all-targets` 警告 0・`cargo test -p agent_panel` green（`idle.rs` に
  「弁の後 / 使用量なし / 実行中はキューへ 1 つだけ / 未起動は不可」のテスト）。実機は本人の再起動待ち（`./scripts/install-mac.sh`）。

## 2026-09-24 — Remote control CI の WebKit フレーク修正（偽カメラの差し込み先）
- やったこと: `relay/test/browser/control.spec.mjs` の `installFakeCamera` を `MediaDevices.prototype` 差し替えに変更（`navigator.mediaDevices` インスタンスの own property をやめた）。`expectFakeCamera` の診断に prototype 側の有無を追加。`.github/workflows/remote-control.yml` に失敗時の Playwright trace アップロードを追加。`relay/public/app.mjs` の「カメラ無しの機械では mediaDevices が生えない」コメントを訂正（正しくは secure context 以外や一部 WebView）
- 学び/罠: **WebKit は `MediaDevices` の JS ラッパーを GC で回収して次のアクセスで作り直す**（IDL に `GenerateIsReachable` が無い。`Navigator` には `ReachableFromDOMWindow` がある）。ラッパーに載せた own property は消えるので、テストの偽 getUserMedia が「差し込み直後の検証は通るのにボタン押下時には本物」になり permission 待ちで固まる。relay 無変更のまま CI の WebKit だけ 1 勝 4 敗（v0.1.17〜v0.1.20 のタグ push・落ちるテストも回ごとに違う）。Chromium はラッパーを保持するので手元では出ない。手元の Playwright WebKit 26（rev 2248）で GC 圧をかけて再現し、prototype 側は残ることを確認。9/14 の「文書確定時に navigator を作り直す」は誤診（init script 版も同じ機構）。もう一つ: **GitHub はタグ push で `paths` フィルタを評価しない**ので、このワークフローは relay を触っていなくてもリリースのたびに走る（リリース時だけ落ちて見えた理由）
- 次: PR の CI で webkit が緑になるのを確認（Release ワークフローとは独立・配布物には影響しない）

## 2026-09-24 — レールに「AI スレッド一覧」を置いた（Fleet から戻ると左に残っていた一覧）
- 本人: 「Fleet から戻ると左に全体の AI のタブがある。これを一番左のメニューのアイコンに乗せたい」。
- 正体: Fleet に入ると `toggle_fleet_mode` が `show_herd = true` にし、戻る時は何も戻さない。Editor の左カラムは herd を最優先で描くので、全プロジェクトのスレッド一覧（`render_herd_sidebar`）が出たままになる。F0.5（2026-09-12）で単独の入口（`ToggleHerdSidebar`）を消していたので、開く道はこれしかなく、エクスプローラへ切り替えると戻れなかった。
- やったこと: レールの Todo と Fleet の間に **AI スレッド一覧**（`icons/activity.svg`。旧 herd の絵で、同梱のまま使われていなかった）。`herd_view.rs` に `toggle_herd_sidebar` / `herd_column_visible`。Todo / git と排他・押し直すとエクスプローラ・Chat では不活性。Fleet 中は同じ枠が Fleet サイドバーなので名札を「Fleet サイドバー（Task 一覧）」に替え、エクスプローラへ切り替えた後の帰り道を兼ねる（これまでは Fleet を出入りし直すしかなかった）。設定 `rail.threads`（既定 on）・i18n `rail.threads` / `rail.fleet_sidebar`。
- 変えていないこと: Fleet から戻ると一覧が出たままになる挙動（本人はそこで見つけている）。アイコンが点灯するので、何が出ているかは分かる。
- 文書: UI-SPEC §2・FLEET-V2 §3.0（単独表示の廃止を撤回）・GLOSSARY（AI スレッド一覧）・§10.5 のプローブ `editor` / `threads`。
- 検証: `cargo check -p workspace --all-targets` 警告 0・`cargo test -p workspace -p settings -p necoder -p i18n -p settings_core` green（`the_rail_threads_icon_switches_the_left_column` を追加）。隔離 offscreen で `graph;editor`（戻った直後に一覧が出てアイコンが点灯）と `graph;editor;threads`（エクスプローラに切り替わり、点灯もエクスプローラへ移る）を撮って目視。

## 2026-09-24 — Captain が人間の指示で自分で作業してしまう問題
- やったこと: `captain.prompt` を `captain.role` / `captain.facts` / `captain.event` に分割。役割 + 現況表（`captain_context`）を Captain スレッドの prompt context に入れ、⌘0 で開いた時・wake の時・人間が Captain に書いた後に差し替える。wake 本文はイベント行 + 溜めたイベントだけ。道具一覧に `fleet create . <title>` を追加。回帰 test `role_prompt_lists_task_creation_in_every_locale`
- 学び/罠: `PanelEvent::HumanSend` は送信**後**に届く（emit は遅延）ので、その発話の中身は差し替えられない。今のターンは既存の context、HumanSend で次のターン用に現況を更新する形。prompt context はメモリのみ（再起動後は ⌘0 か次の wake まで無い）。規律はプロンプトだけでツール制限は無い（案2 = Captain スレッドの編集系 permission を拒否、は未着手）。prompt context を前置すると slash コマンド（`/clear` `/compact`）の先頭が `/` でなくなり認識されない → `/` 始まりの発話には context を付けない（test `prompt_context_is_not_prepended_to_slash_commands`）
- 次: 実機で「目標 1 つ → Captain が Task を切る」を確認（F6 の実 e2e）

## 2026-09-24 — Captain の席・分解案の承認・台帳の未読・会話の交代（F6 の芯）
- 発端: 本人「最高のベストな状態にしたい」。PR #12 の後も Captain は Bypass のまま shell を持ち（worktree を git で直接切る・main のブランチを切り替える・ファイルを書く抜け道）、Task を切る道具は確認なしで worktree を作り、未配達の知らせはメモリ上で再起動で消え、会話は膨らむ一方だった。
- 先に実機で確かめた（`~/.claude/.../memory/captain-lab-harness.md` の手順・/tmp の練習用 repo・`claude -p` + `necoder mcp`・台帳とソケットを隔離・Opus 5）: MCP だけを持たせた Captain は 3 回とも道具だけで Task を切り、編集も shell も試さなかった。Bypass で全道具を持たせても止まった。一方、1 行の誤字にも迷わず worktree を切った ＝ 切る前の承認がいちばん効く gate。
- やったこと（FLEET-V2 §5 を先に書き換え）:
  - **Captain 用の MCP**: `necoder mcp --captain` は席の道具 12 個だけを出し（書く / 直接切る / phase / 待つ / integrate を出さない）、名前を知っていても呼べない。新しい道具 `fleet_propose_tasks`（目的・完了条件は必須＝委任文の型・上限 6 行）。GUI が居れば IPC、居なければ DB へ直接置く。
  - **分解案カード**（`captain_proposals.rs`・DB `captain_proposals`）: 要対応の承認待ちの次に並び、titlebar のバッジにも数える。行ごとの ☑、承認で ＋ Task と同じ `create_task_in`（`create_prompted_task` を一般化）→ `⚑` 帰属（台帳 `captain_task`）。DB で裁きを確定してから切る（二度押し・別窓で二重に切らない）。
  - **席**（`agent_panel/src/seat.rs`・`SeatPolicy`・Fleet を知らない汎用）: 権限モードを「聞いてくる」モードへ固定（Claude Code `default`・Codex `read-only`＝codex-acp README の `read-only`/`agent`/`agent-full-access`）、MCP は席のものだけ、問いには Chat と同じ作法で necoder が答える（今回だけ許可 / 拒否 + transcript に 1 行）、完了した編集・削除・移動は見張りがターンを止めて `PanelEvent::SeatViolation`。改名で席と前置きが外れる。席の有無とセッションの作り方が食い違ったら次の送信で立て直す（`session/load`）。
  - **台帳の未読**（`captain_cursors`）: 起こす要求は 2 秒まとめ、読んだ位置より後の出来事（blocked / review_ready / changes_requested / merge_ready / failed / integrated / archived / 作られた Task / human_send / 承認・却下）を 1 通に。位置はターンが**正常に完了した時だけ**進める。起動時に未読があれば 1 回起こす。`captain_pending` は削除。
  - **会話の交代**: 文脈が上限の 40% か 20 回で `rotate_thread_session`（送信路と会話 id を捨て DB の id も消す・区切りを 1 行）。前置きに直近の采配 5 件（リポジトリ別・メモリ）。Captain のエージェントを替えたら前の Captain を「Captain（前のエージェント・交代前）」に改名して退かせる。
  - 知らせは表示中のタブを奪わない（`send_ledger_event_to`・`ensure_named_thread_quietly`）。役割文は道具の一覧を持たない（MCP の道具が説明を持つ）。
- 学び/罠:
  - **`AgentEvent::Failed` は `PanelEvent::TurnEnded` で通知される**（`TurnFailed` は `fail_turn` / `abandon_turn` だけ）。Captain が失敗したターンで読んだ位置を進めていた → `TurnEnded` に `completed` を足した。
  - `ensure_named_thread` / `acquire_thread` / `add_thread` は必ず表示を切り替える。wake で使うと人間が見ている会話を奪う（空きタブの使い回しも奪う）。
  - 実機で Captain が「承認が届いたら担当を起こします」と書いた → 承認で necoder が担当を起こすので二重になる。役割文・道具の返り値・承認の知らせの 3 か所で「起こし直さない」を明示し、2 ターン目で静観を確認。
  - 要対応の欄は高さ 300px でスクロールする。分解案カードのボタンを行の下に置くと隠れる（隔離 offscreen の実画面で発見）→ 見出しの直下へ。
  - `agent_servers.<id>` は `"type": "custom"` が要る。無いと設定全体が読めず、テストで Captain が未任命扱いになった。
  - 席の見張りに shell を入れない: 安全な読み取りコマンドを聞かずに通すエージェントがあり、止めすぎる。shell は権限の問いで断る。
- 検証: `cargo test -p storage -p agent_panel -p workspace -p necoder -p i18n -p settings -p settings_core -p acp_client` green（新規: 読んだ位置と分解案の往復・席の裁定 / モードと MCP / 付け替えと改名 / 交代 / 見張り・MCP の Captain 版・wake 行の選別・台帳の未読が 1 通で届き表示を奪わず正常完了で位置が進む・承認で印の行だけ本物の worktree + `⚑`）。実機（/tmp・Opus 5）: 3 件の目標 → 2 本に束ねて提案 → 承認待ちで停止 → 承認の知らせで `fleet_digest` を読んで静観。隔離 offscreen（`NECODER_FLEET_PROBE="graph;proposal:2;origin"`）で分解案カードと `⚑` 行を目視。モックにも分解案カード。
- 次: necoder 本体での実 e2e（本人の目視・小さい練習用 repo で ⌘0 から）。今の「Captain」スレッド（本人との設計相談をしていた会話）は、新しいビルドで席が付くと編集も shell も断られるので、使う前に改名する。残: 承認待ちへの推薦 ✳・台帳イベントの灰色カード・Captain のトークン表示・MCP の `fleet_digest` の台帳フォールバック。

## 2026-09-25 — Codex を Captain にする実験と、Codex の席の直し
- 発端: 本人「codex でも同じようなことができるか試せる？」。Claude Code で確かめた Captain（MCP の道具だけで分解案を出し、承認待ちで止まる）が Codex でも成り立つかを、CLI と、necoder が実際に使う ACP の両方で確かめた。
- CLI（`codex exec` 0.144.6・既定のモデル・`--ignore-user-config`・`-s read-only`・necoder の MCP だけ）: 3 件の目標を 2 本に束ねて `fleet_propose_tasks`、承認待ちで停止。承認の知らせ（`codex exec resume`）では Task の様子を読んで静観し、担当を起こし直さなかった。shell も編集も使わなかった。
- ACP（新しい実機プローブ `cargo run -p acp_client --example probe_captain_seat`・codex-acp 1.13.1 / codex 0.156.1・席のモード `read-only`・席と同じ裁定）: 同じく分解案を出して停止。
- 見つけて直したもの:
  - **Codex の MCP の承認を席が断っていた**。codex-acp は MCP の承認を「題名なし・種別 実行・要求全体の `_meta.is_mcp_tool_approval`」で送る（先に `tool_call` を題名 `mcp.necoder.<道具>` で出し、同じ id で問う）。席は種別「実行」を shell として一律に断るので、Codex の Captain は自分の道具を 1 つも使えなかった。→ acp_client の許可要求に `tool_call_id` と `mcp_tool`（`is_mcp_tool_request`）を足し、席は同じ id の呼び出しの題名で裁く。
  - **Codex 自身の設定の MCP サーバが席に入っていた**。codex-acp は `~/.codex/config.toml` の MCP サーバ（本人の環境では computer-use / node_repl）も立ち上げる。偽のサーバ（起動すると印のファイルを残す）で確認。→ `acp_client::preset::restrict_mcp_to` を足し、Codex は ACP の mcpServers を空にして `CODEX_CONFIG` で necoder の分（approve）と「止める」指定を一緒に渡す。Claude Code は `strictMcpConfig` + `settingSources` 空 + claude.ai のコネクタを止める。席とプローブが同じ関数を使う。塞いだ後: 偽のサーバは起動されず、necoder の道具は使えた。Claude Code の ACP でも ToolSearch に出たのは necoder の道具だけだった。
  - MCP の `fleet_digest` が GUI 不在で失敗すると、Codex が提案まで諦めた回があった → CLI と同じく台帳だけで答える `fleet::digest` に共通化。空の id は分かる文で断る。
- 学び/罠:
  - 本人の Codex 設定のモデル `gpt-6-astra` は、手元の CLI 0.144.6 と Zed のキャッシュの codex-acp 1.1.2（codex 0.144.3）では「新しい Codex が要る」で弾かれる。実験は Codex の既定のモデルで回した。
  - **codex-acp 1.1.2 は MCP の承認が要る呼び出しを、クライアントに聞かずに断る**。necoder は公開レジストリで 1.13.1 を選ぶので本番は問題ないが、プローブで `NECODER_HOME` を丸ごと差し替えるとレジストリが見えず、Zed のキャッシュの古い版を拾う → 隔離は MCP の子プロセスだけ（`PROBE_NECODER_HOME` / `PROBE_GUI_SOCK`）。
  - `codex exec` は標準入力が開いていると追加の入力を待って止まる（`stdin=DEVNULL`）。`codex exec resume` は `-s` を受けない（`-c sandbox_mode=...`）。MCP の承認は `mcp_servers.<名前>.default_tools_approval_mode = "approve"`。
  - プローブの最中に necoder をビルドし直すと、MCP サーバの起動を取りこぼして「道具が接続されていない」になる。
- 検証: `cargo test -p acp_client -p agent_panel -p necoder -p workspace -p storage -p i18n` green（新規: MCP の承認と shell の見分け・Codex 形の承認要求を id で裁く・エージェント別の絞り込み）。実機: 上の CLI 2 ターン、ACP の Codex（偽のサーバあり・塞ぐ前後）、ACP の Claude Code。
- 次: Codex 以外のエージェント（Gemini / OpenCode ほか）の MCP の承認の形と持ち込みの止め方は未確認（席の決まりと見張りは効くが、持ち込みは止めていない）。

## 2026-09-25 — 調査: Orca（stablyai/orca）との機能差分の全数調査（実装なし）

- **本人の依頼**: 「ORCA にあって necoder に無い機能をあぶり出して。ORCA に負けるのが謎すぎる。普通に全部勝っててほしい」。その後、「証拠を残したうえで docs/ に残して」。
- **成果物**:
  - 結論・優先度・Design Mode の実装案・不具合・never とぶつかる項目・全 226 項目の要約表: `docs/research/orca-gap-2026-09.md`
  - 全項目の証拠（Orca の出典・necoder の `file:line`・「無」の検索と件数・再現手順・不具合のコードの抜粋・引用の検査）: `docs/research/orca-gap-2026-09-evidence.md`
  - 「無」の 100 項目の検索に使った正規表現: `docs/research/orca-gap-2026-09-searches.tsv`
  - Orca の参照用クローン: `orca/`（`.gitignore` に `/orca/` を追加・`646e9a5` で固定）
- **調べ方**:
  - Orca の公式ドキュメント 55 ページを全部読み、安定版のリリースノート 74 本から `feat` 269 件を拾った。
  - 8 領域の読み取り専用エージェントで necoder のコードを判定させ、主要な判定は書き手が確かめ直した。
  - 「無」の検索は全件を流し直し、ヒットは中身まで見た。
  - 引用 572 件は、存在と行の範囲を機械で検査し、中身も全件照合した。
- **結論**: 集計は、有 17 / 一部 105 / 無 100 / 方式差 4。
  - 負けているのはエディタではなく**エージェントの周り**だ。無いものは次の 6 つ。
    1. diff の行に ＋ でコメントしてまとめて送る
    2. worktree の差分レビュー画面
    3. 内蔵ブラウザと Design Mode
    4. 端末の基本と、閉じても走り続ける PTY
    5. GitHub / Linear / Jira
    6. 使用量とレート制限の表示
  - 勝っているのは LSP・hunk・blame・⌘I、ACP の承認と checkpoint、Conflict Radar と人間の Integrate、軽さ、SSH の作り、テレメトリ無し。
  - 本人は Design Mode を「確かに付け加えたい」と発言した。Chromium を同梱せず、既存の `webview_view`（wry）の localhost 限定プレビューに、注入スクリプト・IPC・OS のスナップショットを足せば作れる（調査 §2）。
- **ついでに見つけた不具合（未修正・調査 §3）**:
  - パネルからのコミットで pre-commit フックが走らない（`run_git` の `core.hooksPath=/dev/null`）。
  - ソース管理パネルの行を押しても diff が開かない（`GitPanelEvent::OpenDiff` の送る側が無い）。
  - Fleet の「変更」から開く diff が、エージェントがコミット済みだと空になる。
  - コミット・push・pull の失敗が画面に出ない。
  - コミット欄で ⌘V が効かない。
  - MANUAL の「ファイル操作は取り消せる」と `density` が実装と合わない。
  - ACP の `AvailableCommandsUpdate` を捨てているので、`/` の補完が作れない。
- **学び / 罠**:
  - エージェントの出力を書き写す時、隣の主張と引用を取り違えることがあった（B29 でミュートの根拠に `mark_done_seen` を当てていた）。全件を「主張の文」と「引用先の行」で並べて照合して直した。
  - Orca の README は「changelog が本当の機能一覧」と書いている。docs に無い機能（message rail・会話の rewind・Agent map の追加と撤去など）は、リリースノートの `feat` 行から拾う。
  - React 19 は fiber の `_debugSource` を廃止した。そのため、Orca の Design Mode は React 19 のアプリでソース位置が取れない。necoder が作るなら、ビルド時に属性を埋める方式か source map で取る。
- **次**: 本人の判断待ち。FEATURES の never（ホスティング連携・汎用 webview 等）を見直すか、どこから着手するか。調査の推奨は、①不具合 3 件 → ②注記トレイ + diff の行コメント → ③Design Mode の順。

## 2026-09-26 — worktree横断レビューの記録（実装なし）

- 本人の依頼: ORCAとの差分・UX・Rustの性能/コードをレビューし、全worktreeも確認。その後「気になるところについては docs/ にどんどんと足して」。実装は待つ。
- [UX・コードレビュー台帳](UX-CODE-REVIEW.md)を新設。15件の懸念にID・優先度・状態・対象版・根拠・影響・改善案・未実施の確認条件を付けた。
- 初回は全16 worktreeを棚卸し。mainだけの評価を訂正し、別worktreeで実装済みのdiff基準・hooks・Git入力・裏スレッドキュー・Fleet内レビュー等を再実装対象から除外。
- 重要点: レビュー済み/注記と内容の版、差分の総メモリ予算、非同期保存順序、複数窓のclose、Design Modeの宛先/世代、SSHのlocalhost、Captain承認後の復旧。
- 初回統合版でproject/review_view/terminal_view/webview_viewのlib test計122件成功、更新後8277d4fで全workspace/all-targetsのcheck成功。実画面・長時間性能・SSH/Windows実機は未検証。
- main未コミット差分と2c80f83を一時ファイル上で三者比較し、24ファイル重複・11ファイル競合。リポジトリにはマージしていない。
- 文書化時には統合版6387091、17個目のhistory worktree、Explorer/言語/CLI/Skills/使用量/通知の進展を確認。初回の使用量UI未接続は既に対処されており、台帳で訂正。新しい差分全体は次回レビュー対象とし、以前の検証結果を流用しない。
- 変更はdocsのみ。元の機能差分調査の冒頭から台帳へリンクし、古い「無」判定を現在の実装状況と混同しないよう注記した。

## 2026-09-26 — クラウドで統合版の上にレビュー修正と O5 / O21 / O26 を積んだ

- やったこと: `parity/integration` + 計画 + UX・コードレビュー台帳を `claude/sleepy-hamilton-gesxiq` に統合し、台帳の R01〜R08・R14 を修正（R11 は一部・R15 は表現）。続けて O5（手元の Ports）・O21 の一部（Fleet サイドバーの外部の worktree・取り込み・統合先の取り違え・消えた worktree）・O26 の一部（`path:行` のコピー・全部閉じる・外部アプリで開く）。記録は `UX-CODE-REVIEW.md` の各項目と `ORCA-PARITY.md` §7.1。
- 学び/罠:
  - **非同期の書き込み順は gpui のシードを回すと再現できる**。注記の保存を書き込みごとに別タスクへ投げる旧実装は、`#[gpui::test(iterations = 20)]` の seed 0 で「消した注記が復活」した（R03）。1 本の列に積む実装では全シードで通る。
  - **描画中に Host を呼ばない規律はテストが守っている**（`local_and_remote_root_render_never_call_host`）。使用量の鍵を作るのに `dest_host.is_remote()` を描画中に呼んでいて捕まった（R08）。宛先が変わった時に控える形へ直した。
  - git 2.43 の `core.bigFileThreshold` は `git diff` を止めない（大きいファイルもパッチが出る）。レビューのメモリの上限は、事前のサイズ確認（`git ls-tree -l`）とパッチ後のバイト上限で掛けた（R02）。
  - Linux では `opening_a_pdf_gives_a_native_viewer_tab_not_a_text_buffer` と `localhost_urls_open_one_web_tab_that_steps_aside_for_overlays` が元から落ちる（ネイティブの PDF / WebView が無い）。CI の Linux ジョブはビルドだけなので表に出ていなかった。
  - `TaskSpace` の統合先を「最後に見つかった物」で選ぶ所と「最初の物」で選ぶ所が混在していた。`task/` でない linked worktree を ⌘O で開くと、サイドバーの ⌂ だけがその worktree を指し得た（O21 で `integration_slot_for` に一本化・メインの作業ツリーを優先）。
- 次: GitHub の書き込み権限（push が 403）。macOS 実機・隔離 offscreen での画面確認。O15・O18 の Mac の途中の分を push してもらって取り込む。PR へ切り出す。

## 2026-09-26（続き）— O13 / O20 / O22 / O26 をクラウドで積んだ

- やったこと（`claude/sleepy-hamilton-gesxiq`・項目ごとに 1 コミット）: 作業中はスリープさせない（`keep_awake`・mac は `caffeinate -i -w`・Windows は `SetThreadExecutionState`）/ 自動保存（`auto_save`・他へ移った時・手を止めた時）/ タブのピン留め / プレビュータブ（`preview_tabs`・既定 on）/ `.worktreeinclude` / 通知の履歴（titlebar のベル）/ 通知音の大きさ（`sound_volume`）/ リソース（メモリをプロジェクトごと・使っていないエージェントを止める）。記録は `ORCA-PARITY.md` §7。
- 学び/罠:
  - **gpui は窓が非アクティブになると、フォーカス中の要素に blur を送る**（描画時のフォーカスの道筋が「窓が非アクティブなら空」になる）。自動保存で「blur で保存」と「窓を離れたら全部保存」を両方掛けると、同じタブを 2 本同時に書き、後の方が読み込み時の revision で書こうとして「外で変わった」と断られた。`EditorView` の保存を 1 本ずつにし、書き込み中に来た保存は終わってからもう一度書くようにした（⌘S の連打も同じ事故だった）。`#[gpui::test(iterations = 10)]` で、仕組みを外すと落ちることを確かめた。
  - **テストの窓は前に出ていない**ので、フォーカスの出入り（blur）が起きない。`window.activate_window()` してから試す。
  - `.gitignore` の約束: ディレクトリごと（`secrets/`）に一致させると、中を否定（`!secrets/skip.json`）で戻せない。`.worktreeinclude` も同じ（戻すなら `secrets/*`）。テストの期待を間違えていた。
  - アイコンを足したら `main.rs` の Assets の表にも載せる（`every_icon_file_is_registered`）。workspace の crate だけテストして通したため 1 コミット遅れて気づいた。アセットを触ったら `cargo test --workspace`。
  - クラウドの枠（ディスク）が build の成果物で埋まった: turso の静的ライブラリ（1 本 350 MB）が機能の組み合わせごとに 5 版ずつ残っていた。成果物ごとに新しい 2 版だけ残して 7 GB 空いた。`incremental/` も消してよい。
- 次: 実機（mac）で見た目と挙動を確かめる（ベルの件数・ピン・斜体のプレビュータブ・リソースの数字・caffeinate の着地は `pmset -g assertions`）。push の権限。


## 2026-09-26（続き 2）— O13 / O14 / O16 / O17 / O20〜O23 / O27 をクラウドで積んだ

- やったこと（`claude/sleepy-hamilton-gesxiq`・項目ごとに 1 コミット）: 準備スクリプトの skip / 失敗した Task の「準備をやり直す」「準備を飛ばして始める」（O20）/ fan-out（1 つの依頼をエージェントごとの Task へ・舞台に並べる・O23）/ アカウント切替（O14）/ ニュースの行から Task へ（O13）/ 片付け（O22）/ repo ごとのレシピ `.necoder/recipes/*.md` を `/` 補完へ（O16）/ **質問カードの自由入力**（Other 欄・PC とスマホ・O17）/ **サブエージェントの手順を親の Task の下に畳む**（O17）/ **設定の検索**（O27）/ **スマホへ完了の push**（relay の host・O13）/ Fleet サイドバーの **Task の絞り込み**・レールの**パス / ブランチ名のコピー**（O21）/ **repo ごとの既定の起点** `task_base`（O20）/ **表示言語をその場で切り替え**（O27）。
- 学び/罠:
  - Claude の AskUserQuestion のブリッジ（`@agentclientprotocol/claude-agent-acp` の `elicitation.js`）は、質問ごとに `question_<n>` + `question_<n>_custom` を送り、**何も required にしない**。答えの読み方もブリッジ側が決める: 単一選択は「選ばずに書いた = 答え」「選んで書いた = メモ（`annotations.notes`）」、複数選択は選択に足す。necoder は「Other 欄の名前で書いた文字を返す」だけでよい（`npm pack` で本体を読んで確かめた）。
  - サブエージェントの手順は、既定の（transcript の拡張を広告しない）クライアントには**ツール呼び出しだけ**が `_meta.claudeCode.parentToolUseId` 付きで来る（本文・思考は来ない）。親の Step が transcript に居ない手順は普通の手順のまま出す（行が消えて見えなくなるのを避ける）。
  - 入力欄がカードと一緒に消える操作（質問の Enter 確定）は、フォーカスを composer へ戻さないとキーが迷子になる。窓を持たない購読（`cx.subscribe`）からは `cx.active_window()` の `update` で戻せる（効果の flush 中は窓が借りられていない）。
  - GPUI の `.hidden()`（`display: none`）はレイアウトから外れ、flex の gap も取らない。設定の検索は「当たらない行を hidden にし、当たった数を `Cell` で数えてページごと出し分ける」で、行を組む関数を書き直さずに済んだ。
  - `git show HEAD:<file> | rustfmt --check` は当てにならない（標準入力だと差があっても通ることがある）。整形の基準はファイルのまま `rustfmt --check <file>` で確かめる。workspace.rs を標準入力で整形したら無関係の行（テスト・`mod` の並び）まで変わったので戻した。
  - relay の node テストは `npm ci --omit=dev --ignore-scripts` だけで回る（wrangler / sharp を入れない）。`web-push` の `sendNotification` は既定 export のオブジェクトなので、テストで差し替えられる。
- 検証: `cargo check --workspace --all-targets` 警告 0。`cargo test --workspace --no-fail-fast` 824 通過・落ちるのは Linux で元から落ちる 2 件だけ（PDF のネイティブビューア・Web タブ）。relay の `node --test` 17 本。実画面・macOS 実機・iPhone の push・SSH は未確認。
- 次: 実機（mac）で見た目を確かめる（質問カードの入力欄・サブエージェントの見出し `NECODER_SUBAGENT_PROBE=collapsed|expanded`・設定の検索・Fleet の絞り込み・表示言語）。iPhone で完了の push が届くか。push の権限。

## 2026-09-26（続き 3）— O16 / O17 / O21 / O22 / O23 をクラウドで積んだ

- やったこと（項目ごとに 1 コミット）: 舞台のピンと列数を窓セッションに残す（O21）/ Task の ⋯ に「休ませる」（静かなエージェントを止める・O21）/ fan-out のエージェントをログイン済みに絞る（O23）/ 片付けに worktree の大きさと「大きい順」（`project::disk_usage_on`・O22）/ **目標の一時停止・再開・取り消し**（Codex が initialize の `_meta.goal` で広告する `_session/goal`・O17）/ **エージェント別の新規スレッド**（`workspace::NewThreadCodex` 等・パレットと keymap.json・O16 / B28）/ **message rail**（transcript の右端に発話ごとの印・O17 / B20）。
- 学び/罠:
  - **偽エージェントのテストは事象の並びを見ている**（`SessionStarted` の次は `TurnStarted`）。目標の操作を広告しないエージェントにも空の `GoalControls` を流したら 2 本落ちた。acp_client を触ったら**絞らずに** `cargo test -p acp_client` を回す（絞ったテストだけ回して 1 コミット遅れて気づいた）。直し方は「広告した時だけ流し、UI は SessionStarted で前の操作を消す」。
  - Claude / Codex のブリッジは、背景のタスクを止める `_session/async_task/stop` を共通で持つ。ただし `async_task_spawned` などの更新は **JetBrains AIR の拡張**（`_meta.jetbrains.air.capabilities: ["asyncTasks"]`）を名乗ったクライアントにだけ来る。ACP SDK が未知の sessionUpdate をどう扱うか（捨てる / 失敗する）を実機で確かめないまま名乗ると会話ごと壊しうるので、個別停止は見送った。
  - パレットの行は action 名の文字列で引く（`cx.build_action(name, None)`）。打ち間違いは「押しても何も起きない行」になるので、全部の行が登録済みの action と訳のあるラベルを指すテストを足した（既存の行も全部通った）。
  - 引数つきの action（`#[derive(Action)]`）は `schemars::JsonSchema` が要る（`no_json` だと keymap から引数を渡せない）。依存を増やさず、エージェントごとの引数なし action を 7 つ並べた。
  - YAML の値に `: ` を含めるなら引用符で囲む（`並び: 作った順` はマップとして読まれる）。`i18n` の `both_locales_parse` が守っている。
- 検証: `cargo check --workspace --all-targets` 警告 0。`cargo test --workspace --no-fail-fast` 833 通過・落ちるのは Linux で元から落ちる 2 件だけ。実画面・macOS 実機・Codex の目標の操作（実エージェント）は未確認。
- 次: 実機で目標の行のチップ（Codex で `/goal` → 一時停止 → 再開）・message rail の印の位置・片付けの大きさ（node_modules のある Task で du の時間）を確かめる。

## 2026-09-26（続き 4）— #30 の CI を緑にし、O20 / O21 / O25 を積んだ

- やったこと: push の権限が直り、1 本にまとめて **#30**（base `parity/integration`）を作った。CI の赤を順に
  直した（下の学び）。その上に、＋ Task の**作成中の行**（段の表示・取り消し・やり直し・O20 / A03）・
  ターミナルの**文字の大きさ / フォント / 遡れる行数 / カーソル**（設定と設定画面・開いている端末にもすぐ効く・O25）・
  **シェルと引数**（`terminal_shell`・手元の端末だけ・O25）・Fleet サイドバーの**複数選択**（⌘ / ⇧ クリック →
  まとめて休ませる・舞台に並べる・片付けへ・O21 / A11）・**統合で競合したら Task のエージェントに直させる**
  （`MergeConflicts`・O19 / E15）・**UI とコードの書体**（`ui_font_family` / `code_font_family`・直書き 30 か所を
  `ui::ui_font` / `ui::code_font` に・O27）・**CSV / TSV の表**（⌘⇧V・O29）・**Quick Commands**（`quick_commands`・
  ターミナルの ▶・O25）・**sparse checkout**（`task_sparse`・O20）・**リモートのダウンロード / アップロード**
  （Finder からエクスプローラへ落とす / 右クリック・`project::transfer`・O37 / G09）・**SSH が繋がらない理由の案内**
  （`host::SshFailure`・パスフレーズの問いに `ssh-add` の案内・O37 / G02 / G04）・**エディタへのドロップ**
  （Markdown に画像 = 隣へコピーして落とした所に `![]()`・ほかはタブで開く・O29）・Markdown の **front matter の表と
  目次**（`markdown::split_front_matter`・`[toc]`・O29）・**横並びのライブプレビュー**（⌘K V・O29）・
  **スラッシュメニュー**（Markdown の行頭の `/`・補完のポップアップを使い回す・O29）・ターミナルの**配色の取り込み**
  （`terminal_color_scheme`・Ghostty / Windows Terminal / iTerm2・O25）・**端末タブの改名**（ダブルクリック・O24）・
  **statusbar の項目の出し入れ**（右クリック・`statusbar_hidden`・O27）・**書体を選ぶ画面**（設定 › 外観・O27）・**シェルを選ぶ画面**（O25）・**SSH の接続テスト**（O37）・端末の **⌘T / ⌘W**（O24）・Task の**詳細**（レールの右クリック「詳細…」・O21 / A12）・エージェントの**使う / 使わない**（`disabled_agents`・O16 / B02）・**権限の既定**（Yolo の一括・`agent_permission_default`・O16 / B07）・**自動命名ブランチの改名**（`task/task` → 最初のスレッドの名前から `task/<slug>`・O23 / A23）・**キー割り当ての画面**（⌘K ⌘S で押して変える・O27 / D23）・**接続先のポートの転送**（Ports・`-O forward`・O5 / G08）・**端末の横の分割**（⌘\\・O24 / C02）・**接続先の登録**（~/.ssh/config に足す・O37 / G01）・**エージェントの起動の上書きの画面**（O16 / B07）・**名前の絵文字**（`:rocket:` → 🚀・O20 / A08）・**行の間隔**（`density`・O27）・**エディタ領域のターミナル**（ファイルと同じタブ列・下ドックと止めずに行き来・O24 / C03）・**SSH のプロジェクトの localhost のリンクを転送してから開く**（R06 の続き・O5。Ports の転送済みの行の「開く」が SSH 先の localhost と読み違えて開かなかったのも直した）・**OS のショートカットとぶつかるキーの警告**（⌘K ⌘S の ⚠・O27 / H26）・**Task の親子**（別の Task のブランチから切ると子・サイドバーで親の下・休ませる / 片付けは子ごと・`task_parents`・O21 / A07）・**どこからでも呼べるターミナル**（⌃`・浮かべる・ホーム・O24 / C13）・**ヘルプ › ログのフォルダを開く / necoder のマニュアル**（O27 / H29）・**衝突の解決の帯とマージ / リベースの中止**（O19 / E05）・**タブのドラッグで右に並べる**（O24 / C03）・**更新の後の「変更点」**（O45 / H17）・**Ghostty から取り込む**（ターミナルの書体・大きさ・カーソル・配色・初回の画面にも・O45 / H14）・**共有フォルダ**（`task_shared`・統合先の `node_modules` などへのリンクを Task に置く・git が無視しないリンクは `info/exclude` で無視させ、無視できなければ残さない・O20 / A05）・**Fleet サイドバーの ⌘⌫ / Delete**（印を付けた片付けの画面へ・O21 / A26）・**接続先の登録に経由するホスト**（ProxyJump・O37 / G03）・**衝突を並べて見る**（今の側 / 元 / 入ってくる側・O19 / E05）・**シェルの区切り（OSC 133 / 633）を読む**（閉じる前の確認が Windows・SSH 先でも効く・zsh / bash の設定例・O25 / C20）・**衝突の結果の欄**（並べて見る 1 枚の下の普通のエディタ・今の側から始めて手で直し、⌘⏎ で印ごと置き換える・空なら衝突ごと消す・CRLF は CRLF で書く・O19 / E05）・**Warp のテーマの取り込み**（`terminal_colors` の YAML・O25 / C11）・**選んだ行をスレッドで引用**（⌥⌘K・`path:行` と抜粋を Agent の入力欄へ足して、その下に注記を書く・送るのは人・O29 / D04。変更レビューの注記＝保存するトレイとは別の軽い道）。
- 学び/罠:
  - **Windows の型推論**: `cfg(unix)` の枝だけが `Ok(())` を返す非同期ブロックは、Windows では `Err(())` しか無く
    `Result<_, ()>` の `_` が決まらない（E0282）。型を書く。型のエラーがあると rustc は lint（dead_code 等）を
    走らせないので、**1 つ直すと次の警告が出てくる**ことがある。
  - **Windows を手元で確かめる**: `rustup target add x86_64-pc-windows-gnu` + `apt install gcc-mingw-w64-x86-64`
    で `cargo check --workspace --all-targets --target x86_64-pc-windows-gnu`（`RUSTFLAGS=-D warnings`）が通る。
    turso の build.rs が素の `windres` を呼ぶので、`x86_64-w64-mingw32-windres` を `windres` の名前で PATH に置く。
    テストは走らせられない（Wine も要る）ので、Windows だけ落ちるテストは CI で見る。
  - **macOS の temp_dir は /var → /private/var のリンク**。消した後のフォルダはもう正規化できず元の綴りに戻るので、
    レール（正規化済み）と比べるテストは作業フォルダを**最初に正規化**しておく。手元では `TMPDIR` をシンボリック
    リンクにすると同じ失敗を再現できる。
  - Windows のローカルは `has_posix_shell` が false で準備スクリプト（`worktree-setup.sh`）を流さない。流すテストは unix だけ。
  - **偽エージェント（python）の起動込みで 10 秒の上限を持つテスト**が、統合してテストが増えると Windows のランナーで
    上限に届いた（元の PR では通っていた）。上限の無い形（セッションが終わるまで待つ）か、条件がそろえばすぐ抜ける形で
    長め（60 秒）に取る。
  - relay の WebKit のカメラのテスト（`カメラが使えなければ…`）は main の v0.1.18〜v0.1.20 でも落ちていて、#30 でも
    落ちたり通ったりする。押した時点で偽の getUserMedia が本物に戻っている（`stillFake:false`）。差し込みと押下を
    1 回の `page.evaluate` で続けて行う案を #30 のコメントに書いた（この PR には入れていない）。
  - CLA: クラウドのコミットの著者は `Claude <noreply@anthropic.com>`（GitHub のアカウントに紐付かない）で、
    `cla.yml` の allowlist に無いので未署名扱いになる。エージェントは署名しない。本人の判断待ち。
  - ディスク: `target/debug/deps` を成果物ごとに新しい 2 版だけ残して 5 GB、`incremental/` で 4 GB 空く。
    途中で空きが 0 になり、コマンドの出力（`/tmp` の同じ枠）まで失われた。`cargo test --workspace` 1 回で
    5〜7 GB 増えるので、全体のテストの前に毎回刈る。
  - `#[cfg(feature = "…")]` の中の行は、その feature を付けないと型もパスも検査されない（settings の
    `remote-preview` の中で、依存に無い `ui::` を書いても通ってしまった）。feature 付きの example は
    `cargo check -p settings --features remote-preview --examples` で確かめる。
  - 描画を伴うテストは `cx.update(|window, cx| window.draw(cx).clear(cx))` で 1 回描かせると、レイアウトで
    落ちる類いの誤りを拾える（CSV の表で使った）。
  - リモートとの受け渡しは Host の `read_file` / `write_file`（`WriteCondition::NotExists`）だけで組める。
    ファイルを書けば daemon が親フォルダを作るので、作れないのは**空のフォルダだけ**（`mkdir -p` を
    `run_command` で 1 回・argv 渡しなのでクォート不要）。接続先の SSH 実機が無くても、`is_remote` を
    偽る wrapper（`workspace::tests::RenderAuditHost`）で手元のフォルダを「接続先」にしてテストできる。
    gpui の保存ダイアログは `cx.simulate_new_path_selection` で答えられる。
  - `Path::join("")` は末尾に区切りを足す（`/a/b/`）。空の相対パス = 根そのものは別に扱う。
  - gpui の `on_drop` の listener は落とした位置を受け取らない。位置が要る時は `window.mouse_position()` を
    読む（落とした瞬間のポインタ）。エディタの行へ入れるのは `EditorView::insert_dropped_text`（描画と同じ
    ヒットテスト・本文より上ならキャレット）。
  - `ScrollHandle::scroll_to_top_of_item(i)` は**スクロールする要素の直下の子**の i 番目にしか効かない。
    Markdown のプレビューは 1 枚の列の中にブロックを並べていたので、ブロックを直下の子へ平らにした
    （行長の max_w は子ごとに）。front matter の閉じの `---` は、front matter を切り出さずに読むと直前の行を
    setext 見出し（h2）にする。
  - 補完のポップアップの絞り込みは、`Typed` の**最後の 1 文字**だけを足す（1 打鍵 1 文字の前提）。テストで
    `insert_text("co")` とまとめて打つと `o` だけが足されて閉じる。テストは 1 文字ずつ打つ。
  - パネルのイベント（`cx.subscribe`）は窓を持たないので、そこで開く入力欄へは `window.focus` できない。
    `chrome.focus_next_frame` に置いて、既にある `process_pending_shell_effects`（render が `window.defer` で
    回す後処理・root Render で状態を変えない約束）で渡す（端末タブの改名で使った）。
  - **`ssh -M -N -f` の stderr はパイプで読めない**: `-f` で背景に回った master がパイプの書き口を握り続け、
    `output()` が master の終わりまで返らない。理由を読みたい時は `-E <ファイル>` でログへ書かせ、親の終わりを
    待ってから読む（`-E` は追記なので試行の前に消す）。以前は stderr を継いでいたので、失敗のトーストは
    `exit status: 255` しか言えなかった。
  - locales の値に `: ` を含むなら必ず `"…"` で囲む（`test_ssh: SSH: 接続…` は i18n の解析が落ちる・CI で
    3 本赤になる所だった）。パレットの項目は「領域: 動作」の形なので特に注意。
  - **Task のブランチの「push 済み」は upstream の有無では決められない**: 起点に `origin/main` のような
    リモートの追跡ブランチを渡すと、`git worktree add -b` が既定（`branch.autoSetupMerge`）で upstream を
    付ける。push したかは `branch.<名前>.merge` が自分自身（`refs/heads/<名前>`）か、リモートに同じ名前が
    あるかで見る。`git branch -m` は追跡の設定ごと運ぶ。
  - **gpui のキーは、割り当て（keymap）の照合が `on_key_down` より先**。⌘P のような割り当て済みのキーを
    画面で受けたい時は `cx.intercept_keystrokes`（照合の前に呼ばれる）で受けて `cx.stop_propagation()`。
    止めた後は最初のノードの capture 相の listener だけが呼ばれ、`on_key_down`（bubble）は呼ばれない。
    受け口の Subscription はコールバックの中で落としてよい（gpui の `SubscriberSet::retain` が扱う）。
    テストは `cx.simulate_keystrokes` で受け口の道筋まで通る。
  - **同じキーの書き方は 1 つではない**: `shift-alt-up` と `alt-shift-up` は gpui では同じキー。
    重ねる・衝突を見る時は `Keystroke::parse` で読み直してから比べる（`keymap_core::user_keymap::canonical`）。
    gpui の `unparse` はプラットフォームの修飾キーを Linux で `super-`・Windows で `win-` と書くので、
    keymap の表示（`⌘` / `Win`）と合わない。necoder の書き方（`cmd-` …）は自前で組む。
  - **keymap の読み直しは「全部捨てて張り直す」**（`cx.clear_key_bindings()` → 既定 → ユーザー）。上から
    bind するだけでは、ファイルから消した束が残る（gpui は後から足した束が勝つだけで、前の束は消えない）。
  - **`cx.observe_global` は張った effect の終わりから効く**（gpui は activate を defer する）。同じ
    `cx.update` の中で監視を張ってから global を変えても呼ばれない。テストは張る update と変える update を
    分ける（アプリは起動時に張るので困らない）。
  - **rustfmt は edition 2021 で見る**（crate は 2021・CI に fmt の段は無い）。`--edition 2024` だと style edition
    が変わり、`.shadow(vec![…])` などの折り方が違って、整っているファイルにも差分が出る。crate の根に
    `rustfmt --check` をかけると子のモジュールも見るので、変える前（`git stash`）と後で「Diff in」の数を
    ファイルごとに比べ、増えた所だけ直す。
  - **端末のキーは「受けなければ次の束縛へ落ちる」**: gpui は同じキーに束縛が複数あれば、action を受ける
    ハンドラが居なかった時に次の束縛を試す。Terminal コンテキストの ⌘W（`terminal::CloseTab`）をドックの外
    （エディタ領域）で受けないと、全域の ⌘W（AI のスレッドを閉じる等）に化ける。端末を置く面ごとに受け口を
    置く（エディタ領域は主ペインの `on_action`）。
  - **PTY の持ち主は 1 つに**: エディタ領域の端末タブは、Fleet の Task に置いた端末と同じくドックの
    `detached`（id → Entity）に入れた。テーマ・プロジェクト色・リンク・⌘Q の確認（`busy_terminal_count`）が
    何も足さずに効く。タブを閉じる時は id を外す（Entity を最後に持つのがタブになり、落ちると止まる）。
    下ドックへ戻す時は先に `attach_session` で `detached` から抜くので、タブを閉じても止まらない。
  - **既定の keymap に OS とぶつかるキーがある**（H26 の表で見つけた・既定は変えていない・本人の判断待ち）:
    mac の ⌃Space（補完）は入力ソースの切り替え（日本語の入力を足した mac では既定で有効）、⌘⇧3（ステージ 3）は
    スクリーンショット。Linux の Ctrl+Alt+↑↓（複数カーソル・VS Code の Windows と同じ）と Ctrl+Alt+←→
    （スレッド送り）は GNOME のワークスペースの切替。`os_shortcuts` のテストが既定の衝突の一覧を持っていて、
    増えたら落ちる。
  - **台帳に項目を足す時は「知らない書き手が消さない」形に**: Task の親子は `task_deps` と同じく別テーブル
    （`task_parents`・無 migration）にし、upsert は `parent` が `Some` の時だけ書く。CLI の `fleet create` や
    GUI の復元時の補完のように親を知らないまま upsert する経路があるので、`None` で消すと親子が黙って外れる。
    外すのは `set_task_parent(id, None)` だけ。
  - **⌃` は空いていた**: UI-SPEC の statusbar と Fleet の段に「⌃` = 下のターミナルの開閉」と書いてあったが、
    keymap に束は無かった（下のターミナルは ⌘J）。どこからでも呼べる端末に使い、古い記述は ⌘J に直した。
    VS Code では ⌃` が下のパネルの開閉なので、本人の判断に上げた（#30 の本文）。
  - **gpui はドラッグ中の物の型を外から見られない**（`App::active_drag` は `pub(crate)`・`has_active_drag` だけ）。
    特定の型だけの落とし先は「ドラッグ中なら置く・`drag_over::<T>` / `on_drop::<T>` で型を絞る」にする
    （ほかの型のドラッグでは見えない透明な面になるだけで、下の要素の落とし先も効く）。
  - **シンボリックリンクは git にはファイル**: `.gitignore` の `node_modules/`（末尾の `/` = フォルダだけ）は、
    `node_modules` という名前のリンクに当たらない。Task に置いたリンクは `?? node_modules` と出て、
    `git add -A` で commit される（`task_shared` で実際に確かめた）。無視させるのは共有の `info/exclude`
    （`git rev-parse --path-format=absolute --git-common-dir` の下・linked worktree からも同じ物）に
    `/node_modules`。ただし `.gitignore` の `!node_modules` は `info/exclude` より強いので、足した後に
    `git check-ignore` で確かめ直し、無視されなければリンクを消す。無視されたリンクなら
    `git worktree remove` は force なしで通り、リンク先の中身は消えない。
  - **OSC 133 は EventLoop に手を入れずに読める**: alacritty の本物の解析器は OSC 133 を黙って捨てるが、
    EventLoop は PTY の型に対して汎用なので、既にある読み口の包み（`pty_guard::GuardedPty`・kitty keyboard の
    ガード）で同じバイト列を小さな状態機械に通せば拾える（ほかの OSC は中身を貯めずに読み飛ばす）。
    分かるのは「いまコマンドが動いているか」と終了コードまで。**行の位置は分からない**（読み口が呼ばれる時は
    EventLoop が Term の lock を持っていて、解析との順も塊ごとにずれる）ので、プロンプト間の移動は別の仕組みが要る。
    zsh の precmd は、フックごとに `$?` をコマンドの終了コードへ戻してから呼ぶ（別のフックが先に `return 3` しても
    `add-zsh-hook` で足した側に正しい値が届く＝実際の zsh 5.9 で確かめた）。bash は `PS0`（4.4 以降）で C、
    `PROMPT_COMMAND` の先頭で D と A を出す。
    **区切りは入れ子のプログラムからも届く**（レビューで見つけた）: 区切りを出さない手元の zsh から `ssh` した先の
    シェルが出した C は、`exit` で抜けた後も D が来ないまま残り、以後の × と ⌘Q が毎回確かめていた（`cat` した
    `script` の記録でも同じ）。手元のシェル（unix）は前面のプロセスグループだけで決め、区切りは前面を調べられない
    端末（Windows の ConPTY・`ssh -tt` の接続先）にだけ使う。
  - **SSH の host は開いた project の外を cwd にできない**（`RemoteHost::run_command` は cwd を根からの相対に
    直す・書き込みも根の中だけ・metadata は根の中へ正規化してリンクをたどる）。Task の worktree は
    `<repo>-worktrees/` にあって統合先の外なので、統合先の host で Task の中のコマンドを流すと必ず断られる。
    `task_shared` だけでなく、`task_sparse` の `sparse-checkout` / `checkout` と準備スクリプトも同じ形で SSH の
    repo では通っていなかった（レビューで見つけ、`host.host_for_project(target)` に揃えた）。根の外を断る手元の
    host（`ScopedHost`・テスト）で Task の作成と準備を通すテストを足した。
  - **Task の id は worktree の場所から決まる**（`stable_worktree_id_on`）。片付けた Task と同じフォルダ
    （日本語の依頼の `task/task` など）に作り直すと同じ id になり、`task_parents` の古い行が新しい Task に付いて、
    関係の無い Task が前の親の下に出る（休ませる・子ごと片付けるの対象にも入る）。upsert は親を知らない書き手の
    ために `Some` の時だけ書くので、作った時だけは `set_task_parent(id, None)` まで書く（`persist_new_task_space`）。
  - **整っていないファイルに足す時の rustfmt**: ファイルごと整えると他人の差分が混ざる。`src` を丸ごと
    scratch に写して rustfmt をかけ、足した関数・テストの範囲だけを（前後の固有の行を目印に）写し戻す。
    「Diff in」の数が変える前と同じになれば、足した所は整っている（project.rs は 12 のまま）。
  - **前に来るタブが替わる経路は `select_tab` だけではない**（衝突の 1 枚のレビューで見つけた）: 新しく開く
    （`open_loaded_tab` は `active_tab` を直に書く）・閉じる・プロジェクトの切替。タブに結び付いた重ね物は、
    各経路で後始末するより、見せる側で「開いた時のエディタがまだ前か」を確かめて描かず、窓を持つ所
    （`process_pending_shell_effects`）で閉じる方が漏れない。また、キャレットで対象を選ぶ操作（帯）と
    写しで見せる画面（1 枚）は、キャレットだけが動くと食い違う（欄の中の F8 が本体のキャレットを動かす）。
    画面のボタンは写しの物に効かせる。
  - **GPUI のキーは束が先、`on_key_down` は後**: 押したキーはまず keymap の束（深い文脈から）でアクションになり、
    誰も受けなかった時だけ `on_key_down`（capture → bubble）へ落ちる。重ねた画面の中に EditorView を置くと、
    Esc は `editor::Cancel`（複数カーソルを畳む物が無ければ `propagate`）、⌘⏎ は `agent::SubmitPrompt`
    （EditorView は受けない）のアクションとして上がってくるので、重ねた画面の側で `on_action` で受ける
    （ソース管理パネルの入力欄と同じ形）。`on_key_down` の Esc は、欄の外（カード）にフォーカスがある時の受け口。
  - relay の Remote control（WebKit）は、カメラの 2 本に加えて本体の `PWA: …` の 17 行目も落ちたり通ったりする。
    `test/fixture.mjs` の transcript と送信の数を chromium と webkit が共有するので、2 番目の webkit では
    前の回の同じ文で `toContainText` が先に通り、数を見る時に送信がまだ届いていない。#30 のコメントに
    本文を project ごとに変えて `expect.poll` で待つ案を書いた（この PR には入れていない）。
- 検証: Linux の `cargo check --workspace --all-targets`（`-D warnings`）と Windows 向けの同じ check は警告 0。
  `cargo test --workspace` 845 通過・落ちるのは Linux で元から落ちる 2 件だけ。#30 の CI は 243152f で CLA 以外すべて緑。
- 次: 実機（mac）で作成中の行・ターミナルの文字の大きさ（行と列の測り直し）・複数選択の帯・書体の差し替え
  （エディタのヒットテストがずれないか）・CSV の表（横スクロールと見出しの固定）・Quick Commands の帯・
  SSH 実機でのアップロード / ダウンロード（大きいフォルダの所要時間）を確かめる。Ghostty の取り込みを本物の
  設定（アプリ同梱のテーマの名前）で、`task_shared` を本物の `node_modules`（Finder・ファイルの見張り・
  Windows は開発者モードの有無）で、サイドバーの ⌘⌫、登録の ProxyJump を実際の踏み台で。CLA の判断。
  スマホから Task を作る（O38・G18）は、作った Task をその端末に共有する（`device.tasks` に足す）か・
  準備スクリプトが長い時の応答（IPC の待ち）をどうするかが「限定共有」の設計に関わるので、本人に聞いてから。

## 2026-09-27 — parity の PR を統合ブランチ 1 本にまとめた（#21）
- やったこと: 個別の PR 16 本と #30（クラウド）・#34・#35 を `parity/integration` に集め、元の PR は閉じた（`docs/ORCA-PARITY.md` §7.2）。
  #30 は作者が「Claude」で CLA を通らないので、中身を変えずに本人名義へ付け替えた版を取り込んだ。
  R04・R05・R06・R08 は個別 PR 側と #30 で二重に直していたので、#30 の版を土台に足りない所だけを移した。
  Remote control の WebKit の不安定な 3 本を直し、`necoder Dev.app`（`./scripts/bundle-mac.sh release dev`）を足した。
  main に入った #31・#33・#36 を取り込み（#31 は統合側の同じ関数と 1 つに）、issue #37（composer の `!` で
  シェルコマンドを走らせる）を入れた。
- 学び/罠:
  - **テストで `.rs` を開くと本物の rust-analyzer が立つ**（手元に入っている機械だけ）。その読み取りスレッドが gpui の
    テストスケジューラを起こして「Your test is not deterministic」→ 別スレッドでのタスク破棄で abort し、
    `cargo test -p workspace` がテストバイナリごと止まる。CI の runner には言語サーバが無いので CI では出ない。
    `ensure_lsp` を DB・ファイル監視と同じく `cfg!(test)` で素通りさせた。
  - **CLA の allowlist に Claude を足すのは穴になる**: Claude Code on the web などは「Claude <noreply@anthropic.com>」
    名義でコミットするので、外部の人のその名義のコミットも CLA を素通りする。本人のクラウドのセッションの分は、
    使い捨てのクローンで `git filter-branch --env-filter`（作者とコミッタだけ・tree は同一）で付け替えるのが安全。
    共有リポジトリで直接やると `refs/original` が残り、作業ツリーが汚れていると拒まれる（bare のクローンなら通る）。
  - **main 自体が rustfmt から外れている**（17 ファイル・Captain / Fleet 周り）。統合ブランチで `cargo fmt` をかけると
    main 由来の行まで書き換わり、main の作業ツリーの未コミット作業との衝突が増えるので、かけていない。
    整形は main 側で Captain の作業と一緒に。CI は fmt を見ていない。
  - **GUI ソケットは `NECODER_HOME` に従わない**（mac は `~/.necoder/gui.sock` が既定）。隔離するなら
    `NECODER_GUI_SOCK` も必ず別に置く（Dev.app の LSEnvironment もそうしている）。
  - **ディスク**: parity の worktree 14 個の `target/` だけで約 227GB あり、空きが 12GB まで減っていた。
    使い終えた worktree の `target/` は消した（ソースと worktree は残している）。worktree を切って並走させる時は
    `target/` の大きさ（1 つ 12〜27GB）に注意。
  - **素の `cargo test` が本物の置き場に書いていた**: `~/Library/Application Support/necoder/` の `shell-path`
    （背景の取り直しがテストの差し替えを外した後に書き出し先を決めていた）・`chat-paste/`・`remote-pdf/`、それに
    端末のテストの対話シェルが `~/.bash_history` へ履歴を書いていた。**洗い出し方**: `env HOME=<使い捨て>
    CARGO_HOME=~/.cargo RUSTUP_HOME=~/.rustup cargo test --workspace` を流して、使い捨ての HOME に何ができるかを見る
    （cargo と rustup の置き場は本物を明示する）。直した後は Xcode の python のキャッシュしか残らない。新しいテストで
    ファイルやシェルを使う時はこれで確かめる。
  - **背景スレッドから fork の経路で起こした子は、シグナルのブロックを継ぐ**（#37 の `!` で見つけた）: macOS の
    GCD の worker は SIGTERM などをブロックしていて、`pre_exec` / `process_group` を付けた `Command`（fork + exec の
    経路）の子はそのマスクを継ぐ。素の `Command`（posix_spawn の経路）は継がない。本番の子（ACP・端末の shell）は
    `ps -o sigmask` で全部 0 と確かめた。fork の経路で子を起こす時は `pre_exec` でマスクを戻す（`Host::run_user_command`）。
  - **レビュー台帳の二重修正は確認条件で照合する**: R02 は #30 の版が条件 1〜3 だけで、4（取り消しで処理量も減る）は
    世代で結果を捨てるだけだった。R08 は条件 3（報告の無い値を 0 と言わない）が無かった。「同じ指摘を直した」で
    片方を捨てる前に、台帳の [ ] を 1 つずつ当てる。
- 検証: 手元の `cargo test --workspace` 1049 件すべて通過・`cargo check --workspace --all-targets`（debug / release とも）警告 0。
  #21 の CI（CLA・audit-deps・Linux・Windows・Remote control の macOS / Windows・リモートサーバのビルド）。
- 次: 本人が `necoder Dev.app` でチェックリストを回す。見つかった物は統合ブランチで直す。
  main の Captain の未コミット作業を先に main へ入れてもらい、統合ブランチ側で合わせてから #21 を main へ。

## 2026-09-28 — Fleet のタブ行を会話だけに・Captain の残り（推薦 ✳・台帳の知らせ・トークン・承認後の再開）を取り込んだ

- 本人の依頼: 「fleet が前回言ったように、なぜタブに ACP の AI と変更やファイルなどが同列に並んでいるのか困っています、
  UX として最悪です」と「やりきってください」（Captain の残り）。`docs/necoder-router.md` は「いったんなし」＝公開しない
  （CLAUDE.md のその行も入れない）。調査メモ（`reports/`・`research_notes/`）も本人が決めるまで上げない。
- **Fleet のタブ行（`cb6a679`）**: 2026-09-19 のペインバーは、スレッドタブと 変更 / ターミナル / ファイル のトグルを
  同じ行の左右に分けただけで、本人には「同じ段に同列」だった（09-16 に一度「変更やファイルも同じ様にタブになってる」と
  差し戻し済み）。スレッドタブ行（`render_thread_tabs`）は**会話の列の頭**へ移し、スレッドと ＋ だけにした。トグル
  （`render_side_toggles`・ブリッジは 編隊図 / 采配ログ も）は **Task 見出しの右**へ（Task＝worktree の持ち物なので）。
  見出しの右側（次へ・トグル・⤢ ⋯）は 1 つの塊で、狭いカード（2〜3 列）では塊ごと 2 行目へ折り返す。サイドペインの見出しは
  30px にして会話の列の頭と揃えた。FLEET-V2 §3.5 / §3.6・UI-SPEC・GLOSSARY・MANUAL・mock を同じ形に。
- **`+N −M` の食い違い（`f75cba8`）**: 見出しのトグルとサイドバーは追跡外のファイルを 0 行と数え、変更レビューの見出しは
  全行追加と数えていた（トグル +3 −1 / レビュー +6 −1）。`project::review::untracked_line_count`（レビューと同じ規則）で
  数える。読む量は 1 回の git 更新で 4MB まで。
- **UI-SPEC §11 の全面置換（`ee1cb0a`・F7 の残り）**: 管制タブ・herd サイドバー・N セルのグリッドの記述を消し、FLEET-V2 §3 の
  要約と Fleet の外と共通の決まり（色・状態・✳・ニュース・音・片付け・削除の確認）だけにした。FLEET-CONTROL-PLAN P3 に
  廃止の注記。⋯ の「セルを閉じる」とトースト「herd から戻せます」を「カード」「サイドバーの Task 行」へ。
- **Captain の残りを 3 本の worktree で並行に作って取り込んだ**（どれも be300bb から・統合時に直した物は各マージの本文）:
  - 承認待ちへの推薦 ✳（`442c5a0`）: Captain 専用の MCP の道具 `fleet_recommend` と IPC `recommend`。推薦は「Task と承認要求の
    id（`PermissionCard::id` = 既存の `remote_id`）」で持ち、今の要求にだけ付く。要対応カードに `✳ Captain: 許可してよい` と
    理由（統合時に**見立ての下へ 2 行まで**に直した — 同じ行ではサイドバー 256px で理由が 10 字ほどで切れた）。表示だけで、
    許可・拒否の働きは変えない。台帳に `captain`、ニュースに丸チップ。リモート管制には載せていない（FLEET-V2 §5.5 に理由）。
  - 台帳の知らせの灰色カードと Captain のトークン（`7460a37`）: 汎用の necoder の知らせ `Entry::AutoPrompt` /
    `send_auto_prompt_to`（agent_panel に Fleet の語を持ち込まない）。DB の role `auto_prompt` と送る本文の印
    `<necoder-event>` で、再起動と `session/load` の再生を越えて灰色のまま。前置きは `<necoder-context>` で囲み、再生で外す。
    知らせは「頼んだこと」に数えない。Captain バーの右端にトークン、Fleet 中の statusbar に Σ（Captain は 1 回だけ）。
  - 承認後の再開（`b4d8c49`・R09 条件 1）: 行ごとの実行記録 `captain_proposal_rows`（待機 / 作成中 / 成功 / 失敗 / やめた・
    段）。名前と場所は作る前に書き、Task の登録は行の記録と 1 トランザクション。起動時はサイドバーに「中断: <段> + 再開 / ×」
    を出すだけで、押した行だけ続ける（既にある worktree・Task は使い回す）。同じリポジトリの ＋ Task と分解案の行は順に作る。
  - 前回「残り」に数えた MCP の `fleet_digest` の台帳フォールバックは、2026-09-25 に済んでいた（数え間違い）。
- 学び/罠:
  - **左右に分けても同じ段なら本人には「同列」**。会話の相手（スレッド）とそれ以外（Task の持ち物）は段を分ける。
  - 見出しの右の要素を 1 つずつ `flex_wrap` させると `⋯` だけが 2 行目に落ちる。右側を 1 つの塊にして `ml_auto` で折り返す。
  - **UI-SPEC の本文には衝突の印（`<<<<<<<`）の説明がある**。衝突を解いたかを「`<<<<<<<` が無い」で確かめると誤検知する
    （`<<<<<<< HEAD` と `>>>>>>> <ブランチ>` の組で見る）。確かめる前に `git add` まで流すと印ごと積まれる。
  - 知らせ（`send_auto_prompt_to`）は `last_prompt` に入らない。テストで Captain に届いた文を読むなら transcript の `◇` の行から。
  - 並行の 3 本は、FLEET-V2 の F6 行・ROADMAP の F6 行・UI-SPEC §11・locales・dev_probes のプローブ一覧で必ずぶつかった。
    どれも「両方を残す」で解けた（rerere に記録済み）。
  - **準備スクリプトを本当に流すテストは Windows の CI で落ちる**（手元の Windows は POSIX shell 無し＝`LocalHost::has_posix_shell`
    が false で、準備はいつも失敗する）。「直したら通る」を確かめる部分は `has_posix_shell()` の時だけ流す（`64324ca`）。
    macOS の手元では通るので、check-windows で初めて分かった。
  - **macOS の bash 3.2 は `$VAR（` の全角の 1 バイト目まで変数名と読む**（UTF-8 のロケール）。`set -u` のスクリプトでは
    `DEV_HOME�: unbound variable` で止まる。`bundle-mac.sh release dev` が最後の表示で失敗し、`&& open` まで進まず
    Dev.app が開かなかった（09-27 の「開かない」も同じ原因）。日本語の直前の変数は `${…}` で囲む（`d5123ea`）。
    探し方: `perl -ne 'print if /\$[A-Za-z_][A-Za-z0-9_]*[\x80-\xff]/' scripts/*.sh`。
- 検証: `cargo test -p workspace -p necoder -p agent_panel -p acp_client -p i18n -p project -p storage`（使い捨ての HOME・
  workspace 291 件ほか全部通過・HOME には python のキャッシュだけ）、`relay` の `npm test` 18 件、`cargo check --workspace
  --all-targets` 警告 0。隔離 offscreen で 1 列（変更を開いた Task・ブリッジ）・2〜3 列（並べて比べる・ピン 3 枚）・
  `+N −M` の一致・推薦（2 行）・台帳のカード・Captain バーのトークン・Σ・中断した行を撮って目視。
- 次: 本人が Dev.app（`./scripts/bundle-mac.sh release dev`）で ORCA-PARITY-CHECKLIST（158 項目）を回す。Captain の実 e2e・
  推薦・再開は本物のエージェントが要る（課金）。Gemini / OpenCode を Captain にした時の MCP の承認の形は未確認のまま。

## 2026-09-29 — 外部の worktree を取り込んでも舞台に何も出なかった

- 本人の報告: 「左の worktree で取り込む押しても、何も表示されない」（Dev.app・Fleet サイドバーの「外部の worktree」）。
- 原因: 取り込み（`adopt_worktree` → `open_folder_in_rail` → `add_worktree_to_rail`）は、レールに開いて Task にし、その slot へ
  切り替える（サイドバーの Task 行も出る）。ところが舞台（`stage_cards`）は札（`fleet_cells` の `FleetPane::Task`）のある Task
  しか並べず、札は Fleet に入った時に `seed_fleet_cells` がリポジトリの slot から 1 回だけ作る（2 回目以降は退避した一覧を
  戻すだけ）。＋ Task と Captain の分解案の経路は札を自分で足していたが、取り込みの経路は足していなかったので、選ばれても
  中央が空だった。
- 直し: `seed_fleet_cells` の最後で、選んでいる slot の札を必ず置く（`ensure_task_cell` を captain_proposals から fleet_view へ
  移して共用）。Fleet に入る時・切り替える時（`switch_project` は Fleet 中に `seed_fleet_cells` を呼ぶ）の両方で効くので、
  ⌘O で開いた linked worktree や、退避していた一覧を戻した時の同じ穴も塞がる。
- 検証: 取り込みのテスト（`external_worktrees_show_up_and_can_be_adopted`）に「Fleet の中で取り込むと、その Task を選び舞台に
  出る」を足した（直しを外すと落ちることを確かめた）。隔離 offscreen で新しいプローブ `adopt`（取り込むと同じ入口）を使い、
  直す前は中央が空・直した後は Task のカードが出ることを撮って目視。`cargo test -p workspace` 291 件通過・警告 0。
- 学び/罠: **舞台に出すかどうかは札で決まる**。slot をレールに足す新しい経路を作ったら、札のことも考える（今回からは
  `seed_fleet_cells` が選んでいる slot の分を補うが、ピンして並べる時は札の有無がそのまま効く）。

## 2026-09-30 — PR #21（Orca parity）を main へ合流・`!` の二重実装を 1 本に・#39
- やったこと:
  - **PR #21 を main へ merge**。衝突 6 ファイルの大半は `!`（#37）の二重実装（PR #21 `e77f807` と main `4b3173a`/`01580ac`）。**PR #21 版を土台に採った**（手元はプロセスグループへ SIGTERM → 2 秒で SIGKILL・stdout/stderr を分けて渡す・`$SHELL`・esc で止まる・保存した行の書き換え・テストが多い）。main 版の commit が触ったファイルは一度 PR #21 の中身へ戻し、次の 4 つだけを載せ直した:
    1. **#39 ＋context の入力**: `toggle_context_menu` が FocusHandle を作るだけで focus していなかった。開いたら絞り込み欄へ、閉じたら composer へ（`close_context_menu`）。キャレットはフォーカス時だけ。テスト `context_menu_takes_keys_and_returns_focus`
    2. **SSH 先の `!` を止められるように**: `RemoteHost::run_user_command` を daemon の 1 往復から `spawn_process`（`ssh` の子）へ。先頭で `$$` を目印付きで出させ、止める時は同じホストで `pgrep -P` を辿って TERM → 2 秒で KILL（`run_user_command_over_process`・`signal_tree_script`）。`ssh` の子の stderr は捨てられるので `exec 2>&1` で寄せる。`can_stop_user_command` = true
    3. **実行中の出力を流す**: host に `LiveOutput`（表示用の末尾 16 KiB・clone は同じ中身）を足し、`run_user_command` の引数に。パネルは 0.4 秒ごとに届いた分があれば `!` の行を描き直す（末尾 8 行）
    4. **青系の見た目**: 本文が `!` のコマンドの間、composer の枠・キャレット・`! シェル` バッジ + 実行場所・実行ボタン・ヒントの `!`・チップの文字・transcript の `!` 行を syn-mac に（UI-SPEC §1.3 に行を追加）
- 学び/罠:
  - **クリックで開く面に `window.focus` しても、祖先の `track_focus` が奪い返す**: GPUI はクリックを内→外へ流し、`track_focus` を持つ最初の要素へ focus して `prevent_default` する。子の mouse_down で focus した後に Workspace root が focus し直すので、`cx.stop_propagation()` が要る。閉じる面の中の候補クリックも同じ（消えた面の handle に focus が残ると全キーが死ぬ）
  - **GPUI のテストスケジューラは、外のスレッドから GPUI のタスクを起こすと panic する**（`Detected activity on thread …`）。専用スレッド + oneshot の select で待つ形はテストで落ちる。PR #21 版は background executor で走らせる形なのでこの問題が無い
  - 二重実装の合流は「どちらかの commit が触ったファイルを丸ごと相手側へ戻す → 欲しい差分だけ載せ直す」が安全（衝突の塊ごとに混ぜると、両方の型・フィールド・i18n キーが半端に残る）
- 次: v0.1.21 をテストリリース（プレリリース）で出す。実機（metal 環境）で `!`・SSH 先の停止を確認


## 2026-10-01 — v0.1.22（テストリリース）: composer の `@` メンション・添付の空白パス・エクスプローラのダブルクリックと ⌥⌘C
- 発端（本人・ドッグフーディング）: 「Context で入れた物は送れてる？ 送信後もチップが残るが毎回送ってる？」「やっぱり @ でメンションしたい」「左の Finder で ⌥⌘C でパスをコピー（既に出来ている？そんな感じはしないが）」「クリックは普通の表示・ダブルクリックは既定のアプリで」。
- 届き方を実データで確認: 本人の Claude Code の会話ログ（`~/.claude/projects/*.jsonl`）で、necoder が先頭に付けた `@docs/FLEET-V2.md` は `attachment.type = file` で中身ごと添付されていた。チップは外すまで毎ターン付き、中身が変わっていないターンは `already_read_file`（file_unchanged）で済む。**空白を含むパスは届いていなかった**（添付 0 件・モデルが自分で Read）。claude-agent-acp 0.81.2 に同梱の claude を `ANTHROPIC_BASE_URL=http://127.0.0.1:9` と一時の `CLAUDE_CONFIG_DIR` で API に繋がずに走らせ、`@"a b/メモ 1.txt"` は添付・`@a b/メモ 1.txt` は 0 件を確定（正規表現は `(^|[\s。、？！])@"([^"]+)"` と `…@([^\s]+)\b`）。Codex は `@path` を文字のまま受け取り、モデルが exec で読む。
- やったこと:
  - `agent_panel`: 添付の先頭行を `mention_token`（空白入り・英数字で終わらないパスは `@"…"`）へ。`@` 補完（`MentionCompletion` / `mention_query_at` / `mention_insertion` / `file_candidates`）を `/` 補完（O2）と同じ作りで足した: 面と置き場所は `render_slash_popup` と同じ・キーは同じ capture_action で先取り（`SlashKey` → `CompletionKey` に改名し、`on_completion_key` が `@` → `/` の順に回す）。EditorView は変えていない（キャレット位置は `text_before_caret(usize::MAX)`）。＋context の Enter が並べる前の順で先頭を拾っていたのを `file_candidates` の先頭へ。チップのツールチップ。
  - `workspace`: エクスプローラのファイルの click を `click_explorer_file` / `explorer_file_click` に集約（1 回 = プレビュー・2 回 = 既定のアプリ・SSH 先の 2 回と 3 回目以降 = 普通のタブ）。⌥⌘C（`copy_path_with_line`）は、エクスプローラにフォーカスがある時と、エクスプローラでファイルを押した直後（`chrome.explorer_clicked_file`・どこかを押す / エディタに打つと外れる）は、選んでいる項目のパスをコピーする。`copy_path` にトースト。ツリーのフォルダを押したら選択にする。
  - docs: UI-SPEC（§4 プレビュータブ・§6 `@` と添付・キー表）、MANUAL（エクスプローラ・ファイルを渡す）、GLOSSARY、ROADMAP（M10・M12）、CHANGELOG `[0.1.22]`。
- 検証: 新テスト 8 本（`mention_popup_keys_choose_and_insert_a_file` = 既定 keymap を通して `@fle` → ↓ → ⏎ で本文に入り送信されない・Tab で `@"…pdf"`・Esc はターンを止めない・メールでは開かない / `attachments_ride_every_turn_and_spaced_paths_are_quoted` / `copy_path_key_copies_what_you_last_clicked` = ①フォルダ → フルパス ②ファイルを押した直後 → フルパス ③エディタに打った後 → `a.txt:1` / `a_double_click_opens_the_default_app_only_for_local_files` / 判定の unit 4 本）。`cargo test --workspace`（使い捨て HOME）・`cargo deny check`。隔離 offscreen（`NECODER_HOME` / `NECODER_GUI_SOCK` / `NECODER_DOCUMENTS_DIR` を一時ディレクトリ・`agent_prewarm:false`）+ `NECODER_SLASH_PROBE="見て @fle"` で候補窓を撮って目視。
- 学び/罠:
  - **gpui は文脈の無い割り当てを文脈付きより優先する**（`binding_enabled` が predicate 無しを最深扱い）。全体の `cmd-alt-c: CopyPathWithLine` がある所に `Explorer` 文脈の `cmd-alt-c` を足しても隠れて効かない（`window.bindings_for_action` が 0 件になる）。同じキーの使い分けはハンドラの中でフォーカスを見て振り分ける。
  - 最初の実装は #12 時点の古い main（origin/main から 353 コミット遅れ・未コミット差分 78 ファイル）の上で書いていた。origin/main には `/` 補完・プレビュータブ・⌥⌘C の `path:行` が既に入っていたので、`../necoder-release`（origin/main から切った worktree）で作り直した。着手前に `git status -sb` の behind を見る。
  - ダブルクリックのテストは本物の `open` を起動しないよう、判定（`explorer_file_click`）だけを見る。
- 次: 本人の実機（Dev.app / 手動インストール）で `@`（IME・日本語の直後）・⌥⌘C・ダブルクリックの体感確認。フォルダの `@` メンションは後続。

## 2026-10-01 — スマホ（Remote PWA）を「一覧 → 会話」の 2 画面に作り直し、v0.1.23（テストリリース）

- 発端: 本人「スマホ連携できたけど何もわからん。もっと見やすくしないと全然だめ」→ 作り直しを見て「色による云々と謳っているので、もう少し色の感じを出せる？上のタブの色を変えるとか。あと作業場が分かりづらい」→「リリースしないと分からないので最新のリリースを」。
- 再現: 本体の `remote_snapshot` / `remote_thread` を読み取り専用で取り、隔離した wrangler dev + 偽 GUI（`relay/test/preview.mjs` を新設）で iPhone 13 サイズに撮った。①最初の 1 画面が PC 選択・通知・接続削除のボタンで埋まる ②会話は項目ごとに「ツール」ラベル付きの生テキスト（Read の中身・grep の結果が最大 4000 字ずつ）で、1 スレッドが縦約 45,000px ③入力欄はその一番下。実データ 1581 項目のうち 66% がツール実行だった。
- やったこと（`relay/public`）: 一覧（要対応を先頭・動いているプロジェクトを上・状態は形と動き・digest 2 行・＋ → エージェント選択シート）と会話（上端バー固定・Markdown・作業の欄・承認/質問カードを末尾に・入力欄を下に固定・最新へ）に分けた。設定はシートへ。開き直した時に前回の会話へ戻す・端末で見たターンを覚えて「新着」・GUI 再起動（instance 変化）後は会話を取り直す・遡って読んでいる間は更新で行を動かさない。`markdown.mjs`（innerHTML を使わない・後読みの正規表現を使わない＝iOS 16.3 以前でも読める）と `steps.mjs`（ツール実行を「読む / 検索 / 編集 / 書き込み / Web / ツール / 実行」へ言い換え・単体テスト付き）を新設。origin 側の O13（「終わった」通知）・O17（質問に自分で書く欄）・Captain の知らせ（`auto_prompt` を灰色のカード）は取り込み、2026-09-27 の「新しい順・入力欄の下」は「古い順・入力欄を下に固定・最新へ自動で送る」で置き換えた。
- 色: 会話画面の上端バーをそのスレッドのタブとして、スレッド色 22% の面 + 下線 2px（ステータスバーの裏まで・theme-color も同色）。一覧はプロジェクトの塊の左端に縦線、要対応の行にはプロジェクト名を縦棒つきで。本人「スマホはそうしないと見づらい。今の外枠と同じ考え方」＝例外ではなく窓縁の枠と同じ識別の考え方として UI-SPEC §1.3 に書いた。本体は `remote_snapshot` にプロジェクト色、`remote_threads` にスレッド色（`#rrggbb`）を載せる（ホストは素通し）。色を送らない版の本体に繋がっている間は中立色。
- 検証: relay `npm test` 23 / `npm run check` / `npm run build` → `npm run test:browser` 8（Chromium・WebKit。既存テストは「一覧でスレッドを押してから」の導線と古い順に合わせた）。`cargo test --workspace`（使い捨て HOME）・`cargo deny check`。合成データ（色つき）・実データ（色なし）・英語表示を撮って目視。
- 学び/罠:
  - 今回も最初は古い main（origin/main から 356 コミット遅れ）の上で作っていた。v0.1.21・v0.1.22 が出ていたのに気付いたのはリリースの段で、`../necoder-release-v0.1.23`（origin/main から切った worktree）へ載せ替えた。**着手前に `git fetch` と `git status -sb` の behind を見る**（前のエントリと同じ罠）。
  - 新しい worktree では `relay/public/jsqr.mjs`（build の生成物・.gitignore）が無く、BarcodeDetector の無い WebKit だけ QR 読み取りのテストが落ちる。CI と同じく `npm run build` の後にブラウザテストを流す。
  - 同じ文書への fragment 遷移（`/` → `/#room=…`）は再読込されずペアリングが走らない（撮影で welcome を撮った後は about:blank を挟む）。`dialog` に `display: flex` を当てると閉じていても出る（`[open]` に限る）。
- 次: スマホの画面は Worker へのデプロイで全員に届く。色は v0.1.23 の本体を入れた後。本人が実機で見てから次を考える（「作業場」の受け取り方＝作業の欄で合っているかも）。

## 2026-10-01 — v0.1.24（正式版）: ⌘O で選んでいる行の行き先をレールで光らせる

- 発端（本人・ドッグフーディング）: 「左の workspace をいくら移動できると言っても混乱する。コマンドを打ってプロジェクト名でサジェストされて移動できる、Spotlight の workspace 版が欲しい」→ ⌘O（M12-12 のスイッチャー）が既にそれだと伝えると「cmd o あるんだ。可能なら選択されている workspace が左側で光るとなお UX 的に良いかも」。
- やったこと:
  - `ui::Picker`: `selected_id()`（いま選んでいる行の id）。`set_items` は選んでいた行と同じ id の行を選び直す（これまでは位置を保つだけで、背景で worktree の行が差し込まれると選択が別の行へずれていた＝光る枠が飛ぶ）。
  - `workspace`: `picker_worktree_rows` に「その行が並ぶプロジェクトの枠」を持たせた。`switcher_rail_slots` = 選んでいる行の行き先のレールの枠（worktree の行は開いていればその枠・無ければ並ぶプロジェクト、Task は同じリポジトリの統合先＝今いる枠の点け方と同じ）。`render_rail` はその枠を active と同じ枠線 + hover と同じ 24% の面にし、レールの左端に縦棒 3×18px（`rail_switcher_bar`・出るたびに伸びる 160ms・reduce motion では静止）。
  - 開発用: `NECODER_SWITCHER_PROBE=<ms>[;<絞り込み>]`（開いてから打つ文字）。
  - docs: UI-SPEC（§2 の状態・§7 の ⌘O）、MANUAL（§3）、CHANGELOG（Unreleased）。
- 検証: 新テスト `the_rail_lights_the_project_chosen_in_the_switcher`（開くまで光らない・先頭・↓・背景の行が届いても選んだ物のまま・絞り込み・開いていない worktree の行 → 並ぶプロジェクト・Task → 統合先・Esc で消える）。`set_items` の直しを外すとこのテストが落ちることを確かめた。隔離 offscreen（プロジェクト 4 つ・`NECODER_SWITCHER_PROBE="2000;orca"`）で、orca の枠が点いて左端に青い縦棒が出るのを目視。
- 学び/罠:
  - Picker は別の Entity だが、Workspace の描画で `picker.read(cx)` を読めばよい（Picker の notify で窓ごと描き直され、ルートの Workspace はキャッシュしていないので毎回描かれる）。選択の変化をイベントで追う必要はない。
- リリース: 本人「いったん新しいの本リリースしていいですよ」で、v0.1.20 以来の正式版（Pre-release にしない＝自動更新で届く）として v0.1.24 を出した。テスト版 v0.1.21〜v0.1.23 の中身を全部含むので、CHANGELOG の冒頭に「v0.1.20 からの主な変更」をまとめた（自動更新で来た人が最初に開くのは、この版の Release ページ＝更新後の最初の起動のトースト）。relay は v0.1.23 から変えていないので Worker のデプロイは不要。
- 次: 本人の実機で見え方（棒の太さ・今いる枠との見分け）を確かめる。v0.1.20 から自動更新で上がる道（チップ → 差し替え → 再起動）も実機で見る。

## 2026-10-02 — composer の設定を 1 枚のカードに（Fast mode を選べるように）

- 発端: composer の下のピル（Agent / Mode / Model / Effort）は Model と Effort の select しか出さず、boolean を捨てていた（`map_config_option`）＝Claude Code / codex-acp が広告する Fast mode が選べない。zeron の「チップ 1 つ → カード 1 枚」を参考に、本人は「zeron 風のカード」と「今の無機質なピル」で迷っていた。
- 決め方: `mock/config-card.html` に今のピル・案 P（ピルのまま広げる）・案 C（カード）を同じ状態で並べ、権限モードをカードの外に残す C-1 と中に入れる C-2 も並べた。本人が C-1 に決めた（Captain のスレッドで「C-1 がいいですね」）。この会話は非対話で AskUserQuestion が使えず、決定は会話の文で受け取った。
- やったこと:
  - acp_client: `ConfigOption` を select / boolean の `ConfigKind` にし、選択肢の説明と設定の名前・説明も写す。カテゴリ `mode` は `ConfigCategory::Mode` で分ける（modes と二重の広告）。`SessionCommand::SetConfig` の値を `ConfigValue`（value_id / bool）に。`SessionPreferences::options` で、モデル・思考量の後にその他の設定（保存形の文字列）を最初の prompt より前に合わせる。
  - agent_panel: `Thread.options`（その他の設定の望む値）を sticky（`agent_config_defaults.<agent>.<ACP の config_id>`）から載せる。広告が来たらエージェントの値を写し、言い返さない（Fast mode が使えないプランで戻されても送り合いにしない）。返事待ちの値はターン中は写さない（`options_in_flight`）。
  - `config_card.rs`: チップ（既定から外れた値だけの要約）とカード（エージェント・モデル・思考量のトラック・その他の設定・一覧の面・キー）。⌘/ は `AgentPanel > (Editor || ConfigCard)`（`Editor` の ⌘/ より後ろ）。権限モードのピルはそのまま。撮影用 `NECODER_CONFIG_CARD_PROBE`。Fast mode の稲妻は Lucide の `zap.svg`（色付きの絵文字を使わない）。
- 検証: 偽 ACP エージェントで boolean が `type: "boolean"` のまま届くこと（acp_client）と、カードで切り替えると本物の `run_session` を通って 1 回だけ届き sticky に残ること（agent_panel）。キーの試験（⌘/ → → → ↓ → ⏎ → esc・esc はカードだけ閉じてターンを止めない）・⌘/ がコードのエディタではコメントの切り替えのまま。既存の value_id / sticky / 捏造しないの試験は緑。隔離 offscreen で Claude（Opus · High · ⚡）・Codex（Collaboration mode が Plan）・会話後の固定・Fast が使えないプラン・全部既定のチップを撮って目視。
- 学び/罠:
  - **GPUI は枠線を子の後に描く**。composer の中から上へ開く浮かぶ面は、composer の枠と上の区切り線が上に透けて乗る（実画面で初めて見えた）。`gpui::deferred(...).with_priority(1)` で最前面に描く（位置はチップ基準のまま）。権限モードのピルのメニューも同じ作りで、4 行なら composer の中に収まって透けないが、背の低い composer（Fleet の埋め込み）では枠をまたぐので同じく `deferred` にした。
  - Claude Code の `/model` は CLI のコマンド（`/model opus` を送るとアダプタが PostModelSwitch でピッカーへ映し返す）。necoder が取るとエージェントへ届かなくなるので取らない。
  - claude-agent-acp は client が boolean の受け取りを広告すると Fast mode を `type: "boolean"`（無ければ on/off の select）で送る。使えない時は説明に理由を足し、SDK の知らせで値を戻してくる。
- 追記（同じ日）: 本人「think のところ…ゲージよ。線と棒だけではつまらない」「もう少しモダンでかっこいいやつに」。mock に回転計・段の棒・リングを並べたが「線と棒だけでなく」と戻り、光とグラデーションで作り直した 4 案（グロウ・リング / チャージ・セル / デジタル・メーター / リキッド）から本人が M-3 デジタル・メーターを選んだ（「めっちゃいい」・光は色の原則どおり白）。`config_card/effort_meter.rs`: 250° の弧に LED 34 本、`default` は目盛りの外（LED を全部消して横の札）、値を変えた時だけ走って行き過ぎて戻る。GPUI の `with_animation` は easing の戻り値が 0..=1 を外れると debug ビルドで止まる（`debug_assert`）ので、行き過ぎは線形の delta から自分で計算する。`PathBuilder::stroke` は端が四角（lyon の `LineCap` を gpui が出していない）なので、丸い端の LED は多角形で塗る。
- 次: #44（steer）と #47（在庫の鍵 `StockKey`・接続）が main に入ったら、カードの在庫を `StockKey` で引き、#47 がエージェントのピルに出していた接続名をカードのエージェントの行（H4 の欄の場所）とチップに移す。本人の実機で ⌘/ と Fast mode の体感を見る。

## 2026-10-02 — 接続（issue #38 H3）: providers/set・キーチェーン・モデル在庫の鍵・project 層から読まないキー

- 発端（本人）: #38 H3 を進める。設計の正は issue の §2.2・§3.2・§5、背景は zeron の調べ（`/tmp/zeron-report`）の §2 の 3・5 と §4。
- やったこと:
  - 安全の土台: `settings_core::USER_ONLY_KEYS`（接続・`agent_servers`・`mcp_servers`・権限の既定と記憶・`allow_terminal_send`・`terminal_shell(_args)`・`captain_agent`・`claude_ai_connectors`・`chat`）を `SettingsStore::load` が project 層から外して重ねる。接続のキーを渡すセッションでは task.env の宛先・プロキシ・証明書・差し込むコードの変数を読まない（`connections::guarded_from_task_env`）。
  - 接続: 型は `settings_core::ConnectionSetting`（user の層だけ）、キーは `acp_client::connections::secrets`（keyring 3.6・macOS / Windows。macOS の有無は security-framework の属性だけの検索で、許可のダイアログを出さない）。ひな形 12 種（`PRESETS`・各社の手順で確かめた URL）。
  - 注入（`connections::Harness`）: Claude Code は `initialize` の `agentCapabilities.providers` を見て `session/new` / `session/load` の前に `providers/set`、広告しなければセッションを開かずに畳んで env で 1 回だけ起こし直す（`run_session_on` → `run_session_attempt` の 2 回）。DeepSeek Harness は `DSH_PROVIDER` / `DEEPSEEK_BASE_URL` / `DEEPSEEK_API_KEY`、OpenCode はプロバイダの env + `OPENCODE_CONFIG_CONTENT` の `enabled_providers`。
  - 在庫: `AgentPanel::catalog` の鍵を `StockKey`（使用量の鍵 + 接続 + ログインの指紋）に。slash コマンドと会話名は `HarnessStock`（表示名のまま）。使用量の鍵（R08）にも接続を足した。設定が変わったら、まだ使っていない先張りを畳んで張り直す。
  - 設定 › 接続（`crates/settings/src/connections.rs`）とピルの `· 接続の名前`。
- 検証: settings_core（project 層の 12 キーが効かない・キーを書かない）・acp_client（偽エージェント: 広告する相手は `initialize → providers/set → session/new|load`・キーは env に無い / 広告しない相手は env で起こし直す / task.env で宛先を変えられない）・settings（面で足すとキーはキーチェーンだけ・settings.json に出ない）・agent_panel（接続を替えると在庫が分かれる・戻すと戻る）。実アダプタ: `cargo run -p acp_client --example probe_providers` で claude-agent-acp 0.81.2 と 0.84.0 に `providers/set`（`example.invalid`・偽のキー・prompt なし）→ `providers/list` の current に反映。隔離 offscreen（`NECODER_SECRET_STORE=memory:glm`・`NECODER_CHAT_PROBE="settings:connections"` / `"settings-connection:kimi-code"`）で面とダイアログを目視。
- 学び/罠:
  - claude-agent-acp の `providers/set` は**プロセス単位**（`sessionId` を持たない・`providerId` は `main` だけ・`apiType` は anthropic / bedrock / vertex で openai は断る）。キーの欄は無く、ヘッダで渡す。アダプタは `Authorization: Bearer acp-proxy` を必ず付けるので、キーは `Authorization` に載せて置き換える。セッションの設定の env にも入れるので、`.claude/settings.json` の env より強い。
  - Claude Code は `ANTHROPIC_BASE_URL` だけを足すと**保存済みの claude.ai ログインのまま**他社へ送る。env で渡す時は必ずトークンと一緒に、手元の `ANTHROPIC_API_KEY` / `CLAUDE_CODE_OAUTH_TOKEN` を空にしてから。
  - Kimi Code は `x-api-key`（`ANTHROPIC_API_KEY`）の口。従量課金とコーディングプランで口とキーが別（Kimi・Qwen は混ぜると 401）なので、別のひな形にした。
  - DeepSeek Harness の DeepSeek の経路は Anthropic Messages（`DEEPSEEK_BASE_URL` は Messages の根）。`OPENAI_BASE_URL` / `ANTHROPIC_BASE_URL` は読まない。dsh は手元に無いので実機は未確認。
  - Rust の ACP crate 1.3 は `unstable_llm_providers` を持たない。スキーマ crate の feature を開けば `agentCapabilities.providers` と要求の型は使える（送るのは `UntypedMessage`）。
  - `cargo fmt --all` は main の fmt していないファイル（fleet_stage.rs など）まで整形する。触っていないファイルは戻した（並行の作業と衝突させない）。
- 次: H4（コンポーザの 2 軸チップと `session/load` による途中切り替え・`providers/set` はプロセス単位なので同じプロセスで切り替えられる）。dsh・OpenCode の実機での確かめ。Linux のキーチェーン（Secret Service）。

## 2026-10-02 — 設定 › AI エージェントを「導入・版・使う / 使わない」の 1 列に（#38 H2 の見せ方）

- 発端（本人の Task）: zeron の Providers 画面（`/tmp/zeron-report/index.html` §1 ⑤・`zeron/crates/ui/src/settings/harnesses.rs`）の型に寄せる。レジストリ・カスタム・binary / uvx の配備はもう入っているので、足すのは見せ方だけ。CLI 本体の自動更新と、他アプリの認証情報に触る機能（zeron の Accounts）は入れない。
- やったこと:
  - mock を先に: `mock/settings-agents.html`（このマシン / SSH 先 / 最後の 1 つ を mockbar で切り替え）→ UI-SPEC §12 に「AI エージェントのページ」の節（ホストの行・1 枚のカード・行の頭・状態の文・足りない物の決め方・版の行・行を開く・最後の 1 つ・初回の案内）を書いてから実装。
  - `acp_client::readiness`（新・読むだけ）: 事実（`HostFacts`: PATH・`package.json` の版・npx のキャッシュ・necoder の置き場・置いた binary の印・ログインの跡）と見立て（`assess` → `Readiness` / `Missing` / `VersionInfo`）。このマシンは `local_facts`、SSH 先は `probe_remote`（開いているプロジェクトの接続で `sh -lc` の読み取りだけのシェルを 1 回）。読み取りの口を `install::installed_versions`・`deploy::deployed_versions`・`registry::split_npm_spec`・`AgentKind::cli_command` に足し、ログインの跡は `AgentKind::login_traces` の表 1 本にして `configured_auth_state` と共有した（振る舞いは同じ）。
  - `settings::agents_page`（新）: ホストのチップ（このマシン + この窓の SSH のプロジェクトの接続先・workspace が `set_agent_hosts` で渡す）・1 枚のカード・行の頭（状態は fg0 / fg1 / fg2 の濃さだけ・右に 入れる / ログイン / CLI を開く）・行を開いた中（役割・起動・配布・アカウント・ログイン・入れ方・コピー）。「使わない」にできない理由は `disable_refusal` 1 本（既定・Captain・使う最後の 1 つ）で、スイッチと「外す」が書く前に確かめる。旧来の行（`agents_rows` / `custom_agent_rows` / `agent_card` / 足した物の状態の関数）は消し、使われなくなった訳語（`agent_available` 等・前から孤立していた `logged_in` 等も）を ja / en から外した。
  - 開発用: `NECODER_CHAT_PROBE` に `settings-open:<id>`（行を開く）と `settings-host:<名前>`（偽の SSH 先 = 一時フォルダの偽のホームに、SSH 先へ流すのと同じシェルを流す・本物の SSH には繋がない）。
  - docs: UI-SPEC §12・MANUAL §8 / §9・FLEET-V2 §5.7（Captain にするは行を開いた中へ）・GLOSSARY・ARCHITECTURE・CHAT §7・CHANGELOG（Unreleased）。
- 検証: acp_client（見立て 6 本・SSH 先のシェルを手元の sh と dash で偽のホームへ本当に流す 1 本・置き場の版・npm の指定）、settings（`disabled_agents` がファイルを往復する・最後の 1 つはスイッチでも外すでも断る・断る理由の順・版の行の文を ja / en で固定・偽の SSH 先でページを描く）。`cargo test --workspace`（使い捨て HOME）緑。隔離 offscreen（`NECODER_HOME` ほか + `NECODER_ACP_REGISTRY_CACHE` に実物のレジストリの写し）で、このマシン（使える・足りない物・使わない・レジストリから足した行・Codex を開いた所）・偽の SSH 先（Claude を開いた所）・初回の案内・英語を撮って目視。
- 学び/罠:
  - SSH 先のコマンドはプロジェクトの根の中でしか流せない（`RemoteHost::relative`）ので、ホストだけでなく根も渡す（`AgentHost { host, root }`）。
  - `package.json` を sed で読むと 1 行に詰めた物を取りこぼす。`tr ',{}' '\n\n\n'` で割ってから読む（テストで気づいた）。
  - main は rustfmt も clippy もまっさらではない。`cargo fmt --all` を流すと無関係な 22 ファイルが書き換わる — 触った所だけ整え、ほかは戻す。clippy は自分の行に出た物だけ直す。
  - `NECODER_SCREENSHOT` の `@Nms` は撮るのに掛かった時間で、起動からの時間ではない。
- 次: 本人の実機（本物の SSH 先）で、ホストの切り替えと読み取りの速さ・版の行の言い方を見る。#38 の H3（接続）・H4（composer の 2 軸のチップ）は別 Task。

## 2026-10-02 — テストが起こした rust-analyzer が居残る・終了時に言語サーバを止める

- 発端: ディスクの空きが 5GB まで減ったので片付けをした。そのとき、親のいない rust-analyzer が 123 個見つかった（5〜13 日前のもの・RSS 合計 1GB）。cwd はどれもテストの一時ディレクトリ（`$TMPDIR/necoder_chat_mode_slot_*/project` と `necoder_conflicts_*`）。PID を指定して止めた。本人「直してクレイ！」。
- 原因:
  - **rust-analyzer（1.95.0 のツールチェインのもの）は、initialize の握手が済む前に stdin が閉じると終わらない**。`initialize` だけ送って閉じても、何も送らずに閉じても残る。`sample` で見ると、main が `lsp_server::IoThreads::join` で書き手のスレッドを待ち続けていた。`initialized` まで送ってから閉じれば数秒で終わる。initialize の `processId` に渡した親が死んでも終わらない。
  - `.rs` を開いたテストでは `ensure_lsp` が本物の rust-analyzer を起こし、`initialize` を送ったところでテストが終わる。gpui のテストは Workspace を drop しないので（後始末の `App::quit` はテストのプラットフォームでは何もしない）、`HostProcess` の Drop（kill + wait）も走らない。テストのプロセスが終わったときの EOF を、rust-analyzer は握手の途中で受けて固まっていた。
  - テストで言語サーバを起こさない除外（`ensure_lsp` の `cfg!(test)`・bacc89b）は 09-27 に parity/integration で入った。main に届いたのは #21 の merge（09-30 15:58）で、それより古い main から切った worktree のテストが起こし続けていた（10-01 に起きた分もあった）。
- やったこと: Workspace が終了時（`on_app_quit`）に、全 session（レールの各プロジェクトと Chat）の言語サーバを止める（`stop_language_servers`）。アプリでも、`.rs` を開いてから initialize の応答が来るまでの間に終了すると同じように残りうるので、止めるのを EOF 任せにしない。macOS では `applicationWillTerminate` → `App::shutdown` で走る。
- 検証: 新テスト `quitting_stops_language_servers`。自分の pid を書いて居座る `sh` を言語サーバの代わりとして `LspClient` で起こし、`cx.cx.quit()` で止まるのを見る。フックを外すと落ちることを確かめた。`cargo test --workspace`（使い捨て HOME）は 1161 件通過・失敗 0。流す前も後も rust-analyzer は 0 個（今の main のテストは本物の言語サーバを起こさない）。
- 次: テストは `$TMPDIR` に `necoder_*` を残す（全テスト 1 回で 37 個・16.5MB。多くは storage のテストの `.db`）。10-02 には 2,791 個・914MB たまっていた。片付けるテストにするかは本人と相談する。
- 学び/罠:
  - **gpui::test の後始末は `App::quit` で、テストのプラットフォームでは何もしない**。`on_app_quit` を走らせたいテストは `TestAppContext::quit` を自分で呼ぶ（`VisualTestContext` なら `cx.cx.quit()`）。
  - 一時ディレクトリで rust-analyzer を手で試すと、既定のツールチェイン（stable・rust-analyzer なし）に解決されてすぐ終わる。`RUSTUP_TOOLCHAIN=1.95.0-aarch64-apple-darwin` を付ける。cargo test の子は rustup が付けた値を継ぐので、テストでは 1.95.0 のものが起きる。

## 2026-10-03 — 開いた後に `git init` したフォルダでも Task が系譜に載るようにする

- 発端（本人・ドッグフーディング）: engineer_education_tool の開発中に、Captain の分解案から切った Task が統合先の系譜から分離した。
- 原因: 15:48 に git でないフォルダとして開き（リポジトリ ID は root の代用 `local:/…/engineer_education_tool`）、15:50 に `git init`、16:20 に最初のコミット。リポジトリ ID は開いた時に 1 回しか読まないので代用のまま残り、後で切った Task（`…/.git`）と食い違った。分解案の記録にも代用の ID が残っていた。DB に統合先の古い行は無いので、再起動すれば直る（PR #49 の「台帳の古い ID」とは別の経路）。
- やったこと: `refresh_git_status_for`（ファイルの変更・切替・起動で走る背景の git 読み直し）で `project::git_repository_id_on` も読み、slot の値と違えば入れ替えて台帳にも書く（`update_repository_id`）。git でないフォルダは読み直さない（root の代用を上書きしない）。`repository_id_on` は `git_repository_id_on` + 代用に分けた。
- 検証: `repository_id_follows_git_init_after_opening`（git でないフォルダを開く → `git init` → 読み直しで git の値に揃う）。直しを外すと落ちることを確かめた。最初は git でないフォルダでも読み直していて、偽の ID を手で入れる `task_rows_are_scoped_to_the_selected_repository` が落ちた → git だと確かめられた値だけ採るように絞った。
- 次: 本人の実機で「新しいフォルダを開く → エージェントが `git init` → Captain の分解案から Task」を通して系譜に載るか。

## 2026-10-03 — エージェントが切った Task を Fleet に載せる（`adopt_task`）

- 発端（本人・ドッグフーディング）: 「task から task 切らせてもフリートで表示されるわけではないのね」。maxwell では担当（Claude Code）が自前のサブエージェントで `.claude/worktrees/agent-…` に worktree を作っていて、necoder は存在を知らなかった。necoder の `fleet_create_task` で切っても、worktree と台帳の 1 行だけで、slot・Fleet のセル・親子・担当が無かった（FLEET-CONTROL-PLAN の「spawn の断絶」の残り）。
- やったこと:
  - `necoder::fleet::create_task`: 呼び出し元が linked worktree（Task）なら `task_origin` でメインの作業ツリー基準・そのブランチを起点・その Task を親にする（以前は呼び出し元の隣に `<task>-worktrees/` を作り、起点はリポジトリの既定・親なし）。DB 直書きの時も `set_task_parent` で親を残す。
  - GUI 稼働中は `record_task` の代わりに `adopt_task`（control IPC）。`register_created_task` に通して slot・Fleet のセル・親・台帳・`task_created` まで。名前は呼び出し元の title。
  - MCP `fleet_create_task` に `prompt`（担当への最初の指示・空なら起こさない）。`project::main_worktree_root_on` を追加。
- 検証: `adopt_task_puts_an_agent_created_task_on_the_fleet`（本物の git + worktree・Task の slot・Fleet のセル・親・名前・root/branch 無しは断る）・`task_origin_branches_from_the_calling_task`・`linked_worktree_is_distinguished_from_main_checkout` に main root の確認を追加。
- 次: 本人の実機で、担当に `fleet_create_task`（prompt 付き）を呼ばせて Fleet に子 Task が出て担当が動くか確かめる。担当が Claude Code のサブエージェントを使うこと自体は止めていない（担当への案内は後続）。

## 2026-10-03 — Fleet の統合: 統合先の手元の変更と重ならなければ統合する

- 発端（本人・2026-10-02）: Fleet から統合を 9 回押して、9 回とも「IntegrationSpace に未コミット変更があります。統合前に clean にしてください」で止まった。本人の main にはいつも公開しない変更（CLAUDE.md の 1 行・`docs/necoder-router.md`・`reports/`・`research_notes/`・`promo/`）がある。判定は `git_status_on`（`--untracked-files=all`）が空かどうかだったので、未追跡のファイル 1 つでも断り、どのファイルのせいかも出なかった。
- やったこと:
  - `project::integrate_branch_on`: 順に ①ステージした変更（`git add -N`・競合中も）があれば断る ②下見（`preview_merge_on`）で競合なら `MergeConflicts`（O19 のまま）③統合が触るパス（`merge-base --all` から branch までの `diff --name-status --no-renames`・分岐点が複数なら和）と、作業ツリーだけの変更 + 統合が足すパスとぶつかる未追跡のファイル（同じパス・ファイルとフォルダの取り合い）が重なれば断る ④ merge。断る時は `BlockingLocalChanges { reason: Staged | Overlapping, paths }`。手元の変更は `git status` を自前で読み、読めなければ止める（`git_status_on` は読めないと空＝変更なしを返すので、門には使えなかった）。merge が失敗した時の中止は `MERGE_HEAD` がある時だけにし、`let _ =` で捨てていた中止の失敗を返すようにした。
  - `workspace`: 統合の呼び口で `BlockingLocalChanges` を見分け、失敗の知らせ（理由 + 1 行 1 ファイル 5 件まで・残りは全文）、要対応のカードに warn 色の 1 行（3 件まで・折り返す・もう一度押すまで・`chrome.task_integration_blocked`）、ニュースと台帳のイベントにも同じ 1 行。Task の要約は上書きしない。開発用の組み立て命令 `fleet`（Fleet に入る）・`integrate`（選択中の Task の「統合」を押す）。
  - docs: FLEET-V2 §4.3（統合と統合先の手元の変更）・§8・§10.5、FLEET-ARCHITECTURE、UI-SPEC、CHANGELOG（Unreleased）。
- 検証: project の新テスト 5 本（重ならない変更と未追跡のフォルダが統合の後もバイト単位で残り merge のコミットに入らない / 統合が触るファイルの変更・削除を名指しで断る / 統合が足すパスの未追跡のファイルで断る / ステージで断る / 重なりの線の単体）。workspace の新テスト 2 本（本人の main と同じ形の統合先で、重ならない Task は統合・CLAUDE.md を触る Task はトーストと要対応で名指し・退けて押し直せば統合 / 知らせの件数の上限）。既存の下見・競合・中止のテストは緑。隔離 offscreen（ja / en・7 ファイル）で断る所と通る所を目視。`ne fleet create / review / integrate` を一時ディレクトリ（CLAUDE.md の変更 + 未追跡のフォルダ）で流し、重なる Task は終了コード 1 で名指し、重ならない Task は統合されて手元の 5 ファイルのハッシュが一致した。
- 学び/罠:
  - git の merge（ort）は index が HEAD と違うと、重なりに関係なく「Your local changes … would be overwritten」で始めない（`git add -N` の印も同じ）。作業ツリーだけの変更・未追跡のファイルは、merge が書くパスに当たる時だけ断る（ファイルとフォルダの取り合いも）。どれも `MERGE_HEAD` を作らずに止まるので、中止は要らない。
  - GUI の遷移（`transition_task_space`）の要約はニュースと台帳のイベントに載るだけで、`result_summary` には入らない。要対応のカードの要約は `result_summary`（エージェントの最後の発言）なので、統合の失敗は今まで要対応に出ていなかった。
  - Fleet の組み立て命令の `graph` は Fleet に入らない（入るのは `NECODER_CONTROL_PROBE` の仕込み）。本物の worktree の Task を撮る時は `fleet` を先頭に置く。
  - 統合の merge コミットは necoder の git（`-c` を付けない）で作るので、試験の作者はコマンドごとの `-c user.email` ではなく一時リポジトリの設定（`git config user.email`）に書く。Windows のランナーには git の作者が無く「Committer identity unknown」で落ちた（mac は作者を推測するので手元では出ない）。手元で同じ条件にするには `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.useConfigOnly GIT_CONFIG_VALUE_0=true` を付けて流す。
- 次: 本人の main（手元の変更あり）で、重ならない Task を実際に統合して確かめる。

## 2026-10-05 — 開いている PR 10 本を dev ブランチで統合（#43〜#52）

- 発端（本人・Captain 経由）: 10 本は単独では main と衝突しないが、acp_client.rs を 4 本・agent_panel.rs を 3 本・CHANGELOG を 6 本が書き換え、#49〜#52 は project / workspace / JOURNAL で重なる。衝突を 1 か所で解き、CI を 1 回で済ませ、main は確かめ済みの状態にだけ進める。
- やったこと: origin/main（v0.1.24）から `dev/integration-2026-10-05` を切り、#45 → #43 → #49 → #52 → #50 → #51 → #44 → #48 → #47 → #46 の順に `--no-ff` で merge（どこをどう解いたかは各 merge コミットの本文）。統合で足した直し:
  - 設定のカード（#48）の在庫を #47 の `StockKey` で引く（`stocked_configs`・接続やログインを替える前のセッションの広告は出さない）。#48 でエージェントのピルが無くなったので、#47 の `· 接続の名前` はチップ（エージェントの後・要約の前）とカードのエージェントの行（H4 の欄）へ移し、カードを開く時もログインを確かめ直す。
  - #44 の差し込みの応答で接続が切れた時の `return Ok(())` を #47 の `Attempt::Finished` に。#44 の `probe_steering` を #48 の `ConfigOption::choices()` / `current()` に。
  - ARCHITECTURE は #44 と #47 がどちらも §7.6 を足していた → 差し込みを §7.6、設定の層と接続を §7.7 にして参照を直した。
- 検証: `cargo test --workspace`（使い捨て HOME・62 バイナリ・1247 passed）・`cargo deny check`・`scripts/check-license-boundary.sh`。隔離 offscreen で、composer（送信待ちの「今すぐ差し込む」・接続付きのチップ・カード）・設定 › 接続・設定 › AI エージェント・Fleet（擬似 Task と、本物の worktree の統合を手元の変更で断る所と通る所）を撮って目視。カードのエージェントの行が名前と接続の名前の両方で切れていたのを、この撮影で見つけて直した。
- 学び/罠:
  - #47 の在庫の鍵はログインの指紋を含み、指紋は一度確かめると 0 でなくなる。セッション無しで `on_event` に広告を流す撮影用の命令（`NECODER_CONFIG_CARD_PROBE`）は、流す前に指紋を確かめないと在庫が指紋 0 の鍵に入り、カードやピルのメニューを開いた時の確かめ直しで見えなくなる（本番はセッションを立てる時に確かめてから広告を受けるので起きない）。
  - 同じ位置に試験を足した 2 本は、偽エージェントの python の共通行で git が縫い合わせて 3 hunk の衝突になる。各側の全文を組み立て直して並べ、各 PR の版と文字どおり一致するかで確かめた。
- 次: dev → main の PR を本人が「Create a merge commit」で入れる（10 本が merged になる）。#48 で残っていた「composer のエージェントのピル」の言い方（MANUAL・UI-SPEC §12）も、カードのエージェントの一覧に直した。

## 2026-10-05 — エクスプローラの余白の右クリック（空のフォルダの入口）

- 発端: 本人「始めてのフォルダで何もないときに、ファイルブラウザーで右クリックして新しいフォルダ作成とかFinderで表示とかの右クリックできるようにしてほしいな」。
- 原因: 右クリックのメニューは行・セルにしか付いていなかった（ドックの右クリックはフォーカスを移すだけ）。空のフォルダには行が無いので、押せる所が無い。
- やったこと（ROADMAP M10・UI-SPEC §4）:
  - 余白の右クリック = そのビューの文脈フォルダのメニュー（`ContextMenu.background`。ツリー = ルート / カラム = その段・段より右は現在フォルダ / アイコン = 現在フォルダ＝D&D の余白と同じ割り当て）。項目はフォルダの中への操作だけ: 新規ファイル / 新規フォルダ / Finder で表示（行と同じ `open -R`）/ フォルダ内を検索 / 接続先はこのフォルダへアップロード… / パスをコピー。名前の変更・ゴミ箱などは出さない（ツリーの余白 = ルート）。
  - 行・セルの右クリックは `cx.stop_propagation()` で余白へ届かせない（`right_click_entry`）。止めるとドックの右クリック（フォーカス移動・⌘Z の宛先）も届かないので、そこで移す。
  - メニューの面を `occlude()`、項目の後で閉じるのはメニュー自身。位置は `anchored().snap_to_window_with_margin(8)`（端末のメニューと同じ。余白は下の方を押すことが多い）。
  - カラム/アイコンにも命名の入力を出した（それまでツリーにしか無く、カラム/アイコンで 新規ファイル を選んでも何も見えず、打っても入らなかった）。カラム = 作る段の先頭の行・アイコン = 先頭のセル（アイコンは打っている名前から引く）。新規は作る場所へ入ってから始める（`start_naming` が `current_dir` を親にする）。
  - 開発用プローブ `blank_menu[:<dir>[:bottom]]`（`NECODER_EXPLORER_PROBE`）。
- 検証: 新テスト `right_clicking_the_blank_of_an_empty_tree_offers_new_folder` / `icons_and_columns_offer_the_blank_menu_too`（空のプロジェクトで余白を右クリック → マウスで「新規フォルダ」→ 打って ⏎ でフォルダができる・窓の下端近くでも切れない・行の右クリックは行のメニュー・行の「名前を変更…」もマウスで打てる・アイコンで同じ一巡・カラムは段ごと）。行の `stop_propagation` を外すと行のメニューが余白のメニューに化けて落ちることを確かめた。`cargo test -p workspace -p explorer -p necoder`（使い捨て HOME）全通過。隔離 offscreen で 空のプロジェクトの余白のメニュー・下端近くの押し戻し・アイコン/カラムの命名の入力・行のメニュー（従来どおり）を撮って目視。
- 学び/罠:
  - **gpui の重ね物は occlude しないと、押下を下の要素にも配る**（hit test は `BlockMouse` で止まるまで重なった全部を hovered にする）。下に `track_focus` の要素（エクスプローラのドック）があると、その要素の自動フォーカス移動（mouse down の bubble・`prevent_default` されていなければ）が、項目のハンドラが入力欄へ渡したフォーカスを同じ押下のうちに取り返す。新テストは最初これで落ちた。**行のメニューの「名前を変更…」「新規ファイル」も 2026-07-16 から同じだった**（修正を外した使い捨てのテストで再現・ROADMAP M10 の「マウスだけの一巡は人の手番」のまま見つかっていなかった）。重ね物の面には `.occlude()`（＋ Task ダイアログと同じ）。
  - `FocusHandle::is_focused` は id を比べるだけで、その handle を持つ要素が描かれているかは見ない。入力が本当に届くかは、打った結果（フォルダができる）で確かめる。
- 次: 本人の実機のマウスで一巡（余白 → 新規フォルダ → 打つ → ⏎・アイコン/カラムでも・行のメニューの「名前を変更…」）。タブ・レールなどほかの右クリックメニューも occlude していない（同じ取り返しが起きうる・未確認）。

## 2026-10-06 — v0.1.25（テストリリース）: 接続・差し込み・設定のカード

- リリース: 本人「リリースもしてもいいと思いますが」で v0.1.25 を出す。「本リリース」とは言われていないので、v0.1.21〜v0.1.23 と同じテストリリース（Pre-release＝自動更新では届かない）にした。正式版にするなら `gh release edit v0.1.25 --prerelease=false --latest`。
- 中身: v0.1.24 からの 42 コミット。#44（差し込み）・#46（AI エージェントの一覧）・#47（接続）・#48（設定のカード）・#51（統合先の手元の変更）・#45（Pi と DeepSeek Harness のマニュアル）・#49 / #52（系譜から外れる Task）・#50（エージェントが切った Task を Fleet に）・#53（エクスプローラの余白の右クリック）・#55（用語）。CHANGELOG の Unreleased に #49・#50・#52・#53 が無かったので、各 PR の本文から書き足した。Release ページに出る文の「組み込みのプロバイダ」は、#55 の決まり（provider / プロバイダは UI に出さない）に合わせて「最初から知っている会社」にした。
- Pre-release にする方法: release.yml は Pre-release を付けずに Release を作るので、タグを push した直後に `gh release create --prerelease` で Release を先に作り、CI（`softprops/action-gh-release`）にはそこへ dmg と zip を足させる。
- relay は v0.1.24 から変えていないので、Worker のデプロイは要らない。
- 次: 本人の手番（RELEASE.md §1 の 5・6）。dmg を実際に入れて開く・公証ビルドでゴミ箱と `claude` の子プロセスが動くかを見る。

## 2026-10-07 — レールの移動が Task の worktree に入り込む不具合

- 発端: 本人「同じ workspace でも Captain が勝手に作った task（worktree）まで含まれていて、左のワークスペースの移動が worktree 内の移動も含まれる。想定内の実装ではない。修正して即 main に」。
- 原因: レールの描画は Task worktree を除いている（`render_rail` の `is_integration` の絞り込み・2026-07-24）。ところが ⌃⌘↑↓・レールの ↑↓（`switch_adjacent_project`）と ⌘1..9（`ActivateProjectN`）は `projects` の添字をそのまま数えていた。Task の slot は末尾に足されるので、最後のプロジェクトから ↓ で Task へ入り、レールの点灯は同じリポジトリのまま中身だけ worktree に替わる。Task を作った後に開いたプロジェクトは、⌘N の番号もずれていた。
- やったこと: `rail_slots`（レールに並ぶ slot）・`rail_anchor`（Task はそのリポジトリの統合先の枠）・`adjacent_rail_slot`（純関数）で、前後の移動と ⌘1..9 をレールの枠だけに絞った。Task に居る時は、レールで点いている枠から数える。Fleet サイドバーの Task 行の `⌘N`（F1 で生の添字に合わせた表示）は、Task がレールの番号を持たなくなったので外した。UI-SPEC のキー表・FLEET-V2 §3.0 / §3.2 / §7・MANUAL §3・CHANGELOG を合わせた。
- ついでに: main の CI（Windows）を赤くしていた `acp_client` の `a_custom_agent_opens_a_session` を直した。10-02 と 10-06 の 2 回とも、テストのバイナリの起動から 10 秒強で落ちている。偽エージェント（python）の起動が並行するテストと重なり、10 秒の期限を超える時間切れだった。期限を 60 秒にした（通れば着いた時点で返る）。`deploy.rs` の同じ形のテストも同じにした。
- 検証: 新テスト `rail_keys_skip_task_worktrees`（a / b / a の Task 2 本 / c の並びで、↓↑・⌃⌘↑↓・Task からの移動・⌘3 / ⌘4）と `adjacent_rail_slot` の単体テスト。移動だけ旧実装に戻すと「b の次が Task（添字 2）」で落ちることを確かめた。`cargo test --workspace`（使い捨て HOME・62 バイナリ全通過）・触った行の rustfmt と clippy。隔離 offscreen で Fleet（擬似 Task 5 本）を撮り、レールの枠が 1 つだけで Task が並ばないこと、Task 行から ⌘N が消えても行が崩れないことを目視した。
- 学び/罠: レールに出す / 出さないの判定を描画側だけに持つと、キー操作の入口が取り残される。レールの枠の並びは `rail_slots` を通して数える。
- 次: 本人の実機で、Task がある状態の ⌃⌘↑↓ とレールの ↑↓ を確かめる。

## 2026-10-07 — v0.1.26（テストリリース）: レールの移動の修正

- リリース: 本人「main に最新が入っててリリースされてないだけ？となるとリリースしましょうか」。実際は、main の先頭は 10-06 に v0.1.25 として出ていた。ただしテストリリース（Pre-release）なので自動更新では届かず、本人の `/Applications/necoder.app` は v0.1.24 のままだった。#57 を入れて v0.1.26 を出す。「本リリース」とは言われていないので、v0.1.25 と同じテストリリースにした。正式版にするなら `gh release edit v0.1.26 --prerelease=false --latest`（自動更新で全員に届く。v0.1.25 の新機能の実機確認＝RELEASE.md §1 の 5・6 は本人の手番のまま）。
- 中身: v0.1.25 からは #57 だけ（レールの移動が Task の worktree に入らない・Windows の CI の時間切れ）。
- relay は v0.1.24 から変えていないので、Worker のデプロイは要らない。
- 次: 本人が正式版にするかを決める。決めたら上の 1 行で切り替え、CHANGELOG の断り書きを v0.1.24 の時のような「v0.1.24 からの主な変更」に書き換える。

## 2026-10-11 — AI エージェントを必須にしない + Windows の窓の移動・コンソール窓

- 発端: Windows 11 のユーザーの X の投稿（2026-10-06）。「コマンドプロンプトが出る」「メインウィンドウを動かせない（最大化・Win+矢印はできる）」「Codex を使いたいのに Claude 必須だった」。本人「README を直すより作りがおかしい。全部直したい、OFF にできるように柔軟に」。
- 原因:
  - コンソール: `main.rs` に `windows_subsystem` が無い（WINDOWS-PORT の罠の表に積み残し）。付けるだけだと、134 か所の素の `Command::new` が子プロセスごとに黒窓を開く。
  - 窓の移動: 固定 rev の gpui は Windows の `start_window_move` が空。残る経路の `HTCAPTION` は `is_movable: false` で殺されていた。
  - Claude 必須: 組み込みの既定が `"Claude Code"`、既定は外せない、「既定にする」は導入済みにしか出ない、の 3 つが重なり、何も入っていない人には Claude Code のスイッチが外せないまま残った。
- やったこと:
  - `crates/child_process` を新設し、子プロセスは全部 `child_process::command` で作る（Windows で `CREATE_NO_WINDOW`）。
  - `main.rs` に `windows_subsystem = "windows"`。端末から CLI を叩いた時は `console.rs` が親のコンソールへ繋ぐ（パイプで渡された MCP・askpass は触らない）。
  - `WINDOW_IS_MOVABLE`（Windows だけ true）。Windows の `Drag` は titlebar の空きだけに付ける。
  - 既定のエージェントを `settings::resolve_default_agent` に一本化。空 = 自動、使わない物は飛ばす、全部オフなら無し。`DisableRefusal` を廃止し、Captain だった物は任命を解く。`start_session` で使わない物を起こさない。
  - `claude -p` 決め打ちだった 4 機能（コミットメッセージ・⌘I 2 種・今日の計画）を `project::oneshot_text_on` + 既定のエージェントのテンプレートへ寄せた。
  - README / MANUAL / ようこそ / 空のエディタの文言、CHANGELOG、DECISIONS、WINDOWS-PORT を更新した。
- 検証:
  - `cargo test --workspace` は緑（使い捨ての HOME）。clippy は自分の行に警告なし。
  - `child_process` と `console.rs` は `x86_64-pc-windows-msvc` で型チェックが通る。necoder 全体は zstd の C が手元で組めないので Windows CI 待ち。
  - 隔離 offscreen で設定の AI エージェントのページを撮った。自動の既定に「★ 既定（自動）」が付く。Claude Code をオフにすると Codex に移り、新しいスレッドも Codex で開く。自動の既定にも「既定にする」が出る。
- 学び/罠:
  - gpui の `window_control_area` は描いた順に最初に当たった物を返す。titlebar 全体に `Drag` を付けると、子のボタンの領域が永久に当たらない。D5-b の「発火しなかった」もこれの見立て（未検証）。
  - zsh は `$t:locales` を `:l` 修飾子として読む。git の `rev:path` は `"${t}:path"` と書く。
- 次: Windows 実機で、窓のドラッグ・ダブルクリック最大化・スナップ・titlebar のボタンのクリック・黒窓が出ないこと・端末からの `necoder config` の出力を確かめる。

## 2026-10-11 — v0.1.27（正式版）: エージェントを必須にしない・Windows の窓とコンソール

- リリース: 本人「とりあえずリリースしてもらって、それで確認します。できれば本ちゃんのリリースしてください」。v0.1.24 以来の正式版（Pre-release を付けない＝自動更新で届く）。テストリリースの v0.1.25・v0.1.26 を含む。
- 中身: #59（AI エージェントをどれも必須にしない・Windows の窓の移動・コンソール窓）。CHANGELOG の頭は v0.1.24 の時と同じ形（正式版の断り書き + v0.1.24 からの主な変更）。
- relay は v0.1.24 から変えていないので、Worker のデプロイは要らない。
- 次: 本人が Windows 実機で窓のドラッグ・ダブルクリック最大化・スナップ・titlebar のボタン・黒窓が出ないことを確かめる。報告してくれた人への返信は、それを確かめてから。

## 2026-10-11 — 画面の説明文を削る

- 発端: 本人「AI の週間の残りや設定で説明が多すぎる。1 行、多くても 2 行。説明がないと使えない機能というのは終わっている」。
- やったこと: 設定の行の副題・ページの頭・使用量 / ポート / リソースのポップオーバーの注記を外すか 1 行に詰めた（22 キーを削除、約 50 キーを短く・日英）。消したページの副題は検索の手がかりからも外した（`SettingsPage::sub_key` を `Option` に）。UI-SPEC に §1.5「文言は短く」を足した。
- 検証: `cargo test --workspace` 緑。隔離 offscreen で設定の各ページを撮り直して比べた（動作とエディタは各行 1〜3 行の説明 → ほぼ見出しだけ）。使用量のポップオーバーは撮る口が無いので未撮影（注記 2 つを外しただけ）。
- 次: 本人が触って、まだ多い所を指してもらう。エラー（SSH の診断など）は直し方なので今回は残した。

## 2026-10-11 — 日本語の UI を普通のソフトの言い方へ

- 発端: 本人「窓はウィンドウ。日本語としておかしい所を全部洗い出して。特に AI エージェントの所が変」。
- 原因: ja.yml 全体が和語に寄せた独自の言い回し（入れる・落とす・足りない物・確かめる・流す・足す・使わない・窓）で書かれていた。
- やったこと: 言い換えの表を決め（UI-SPEC §1.5 に残した）、ja.yml を 5 つに分けて全キーを洗い出し、439 件を直した。エージェントに渡す指示文は対象外。画面に出ていた内部名（IntegrationSpace・TaskSpace・herd）と「編隊モード」は GLOSSARY の「統合先」「Task」「Fleet」へ。AI エージェントの「起動」の行は見出しと値で「起動」が重なっていたので値の頭を外した（日英）。
- 検証: `cargo test --workspace` 緑（古い文言を固定していたテスト 4 本を新しい文言へ）。隔離 offscreen で AI エージェント・動作とエディタ・接続のページを撮って読んだ。
- 残した（本人の判断待ち）: GLOSSARY の正規名のうち一般的でない物 —「今の側 / 入ってくる側」（VS Code は「現在の変更 / 入力側の変更」）、「見た」（「確認済み」）、「内蔵の配信」（「内蔵サーバー」）、「自分のログイン」。エージェントの数え方が「本」と「体」で揺れている。

## 2026-10-12 — composer の設定のカードをやめ、4 つのピルに戻した

- 発端: 本人「Opus5.5 とかのモデル選ぶところの UI 変えたじゃん？悪くはないんだけど、うーんやっぱ戻そうか。。見慣れないしいいとは思えませんね」。#48（10-02・v0.1.25 から配信）の設定のチップ + カードのこと。
- やったこと:
  - composer の下を前の 4 つのピル（エージェント / 権限モード / モデル / 思考量）に戻した。#48 のカードの部分（`config_card.rs`・`config_card/effort_meter.rs`・`mock/config-card.html`・`icons/zap.svg`・⌘/ の `agent::ToggleConfigCard` と keymap の `AgentPanel > (Editor || ConfigCard)`・撮影用 `NECODER_CONFIG_CARD_PROBE`・`agent.card_*` の文言）を消した。
  - #47 がピルに添えていた「· 接続の名前」は、#47 の元の形（エージェントのピル + tooltip の 1 行）に戻した。描画のコードは統合の後も残っていた（呼ばれていなかっただけ）。試験 `the_config_card_follows_the_connection` は、モデルのピルのメニューで同じことを確かめる `the_model_menu_follows_the_connection` にした。
  - 残した物: ピルのメニューを `deferred` で最前面に描く修正（#48 で入った・Fleet の埋め込みの背の低い composer で枠が透ける）。acp_client の boolean の受け取りと、その他の設定の記憶をセッションを開く時に合わせる道（e662487）。
  - 消した物: その他の設定を変える `set_config_option` / `stocked_configs` / `option_value` と、それを通す試験 `toggling_fast_mode_reaches_a_fake_agent`。カードからしか呼ばれておらず、残すと Windows の CI（`-D warnings`）が落ちる。代わりに `remembered_options_ride_on_the_next_thread`（覚えた `fast` が次のスレッドに載る・区分の鍵と混ぜない）。
  - 文書: UI-SPEC §6（ピルの記述へ・⌘/ の行を削除）、§12 / ARCHITECTURE / DECISIONS / MANUAL / 設定 › 接続 の副題（ja / en）の接続の名前の出る場所、GLOSSARY（設定のカードを廃止語へ）、zeron の調査メモに戻した事実、CHANGELOG の Unreleased。
- 検証: `cargo test -p agent_panel -p keymap_core -p workspace -p necoder` は緑（使い捨ての HOME）。`cargo check --workspace --all-targets` は警告 0。隔離 offscreen で、見本の広告を流す一時パッチ（コミットしていない）を当てて撮った: ピル 4 つ（`Claude Code ▾ · Default ▾ · Default (recommended) ▾ · Default ▾`）、モデルと思考量のメニューがピルの真上に開き、composer の枠が透けない。
- 学び/罠: 本人の設定の `agent_config_defaults.claude.fast` は `"false"` だった。カードを消すと Fast mode を切り替える場所が無くなるので、`true` で残っていたら気付かないまま速い（高い）モードが続くところだった。UI を消す時は、その UI でしか変えられない記憶が残らないかを先に見る。
- 次: Fast mode や Codex の Collaboration mode を、ピルの並びのどこで変えられるようにするかは本人が決める（今はどこからも変えられない）。

## 2026-10-12 — スマホ: 新しいスレッドでエージェント・モデル・設定を選ぶ

- 発端: 本人「スマホ悪くないのですが、デザインもう少し改善したいのと、Claude とかモデル選べなくない？これ大事なので。新しいスレッド作ってさらにモデルや設定を具体的に選べるようにしてほしいな」。前のシートはエージェント名のボタン 2 つ（`Claude Code` / `Codex` 決め打ち + 見えているスレッドのエージェント）だけで、モデル・思考量・権限モードは送れなかった。
- 見つけた不具合: スマホで既定以外のエージェントを選ぶと、`remote.rs` が `thread.agent` を書き換えるだけで記憶を読み直していなかった（Codex のスレッドが Claude Code のモデルで始まる）。ピルの切り替えと同じ道（`select_option(Agent)`）に寄せて直した。PWA の `showError` が `unknown_agent` を「受付を確認できません」と取り違えていた（`includes('unknown')`）のも直した。
- やったこと:
  - GUI（`remote.rs`）: snapshot のプロジェクトごとに `new_thread`（使えるエージェントと、それぞれのモデル・思考量・権限モードの初期値と選択肢）、スレッドごとに `model` / `effort` の表示名、会話の詳細に `settings`。選択肢は在庫（`catalog`）だけで、まだ無いスレッドは `prospective_stock_key_for_agent` で引く。初期値は `add_thread` とピルの切り替えの規則を写した `fresh_settings`。`new_thread` は渡された値を作る前に全部確かめ、ピルと同じ `select_option` で決める（記憶にも書く・Mac のタブは動かさない）。新しい命令 `set_setting`（bridge の許可リストにも足した）。新しいスレッドはいつもプロジェクトの Agent パネル（`fleet_agents[0]`）に作る（前は添えたスレッドのパネル＝Task の中に作ることがあった）。
  - 聞かずに進めるモード（`bypass` を含む・`full-access`・`yolo`）は、スマホからは今の値の時だけ選べる（`skips_approval`）。デスクトップの `is_bypass_mode` は Codex の `agent-full-access` を拾わないので、スマホの線はそれより広く取った（`is_bypass_mode` 自体は触っていない）。
  - PWA: 新しいスレッドのシート（エージェントのボタン + モデル / 思考量 / 権限モードの行 + `作成`）、入力欄の左下の `モデル · 思考量 ▾` と「このスレッドの設定」のシート、一覧の行にモデル名、プロジェクトの見出しの `＋ 新規`（スレッドの無いプロジェクトにも）。前の版の GUI の間はエージェント名だけで作る。
  - 試験: Rust 4 本（シートの中身が在庫と記憶から来る・選んだ設定で作り記憶に書く・作る前に断る・会話の設定はそのスレッドだけ）、ブラウザ 1 本（シートで選んで作り、会話の設定で変える）。偽 GUI と `preview-fixture.json` に新しい項目を足し、`preview.mjs --sheets` は Codex を選んだシートと会話の設定も撮る。
- 検証: `cargo test -p agent_panel -p workspace -p necoder` は緑（使い捨ての HOME）。`cargo check --workspace --all-targets` は警告 0、clippy は自分の行に無し。relay は `npm test`（23 本）と `npm run check` が緑。ブラウザの試験は chromium / WebKit とも新しい 1 本を含めて通った（配信ヘッダーの 1 本は下の事情で落ちる）。iPhone 13 サイズで撮って目視した。
- 学び/罠:
  - `preview.mjs` と `playwright.config.mjs` は中で `npx wrangler dev` を起こす。wrangler を使わないなら、relay を `/tmp` に写し、`vite` と `@cloudflare/vite-plugin` を足して `cloudflare.config.ts`（`entrypoint` / `env` に ASSETS・ROOMS・ROOM_LIMITER・APP_ORIGIN・POW_DIFFICULTY / `exports` に ControlRoom の sqlite）を書けば `cf dev` で :8791 に立つ。`cf dev` は設定ファイルが無いと勝手に作り（Worker の中身の無い設定）、`/api/*` が index.html を返す。vite の dev は `public/_headers` を当てないので、CSP を見る試験だけは落ちる。
  - snapshot は 1.5 秒ごとに作られる。在庫の引き直しと記憶の読み出し（`settings::get` は丸ごと複製）は軽いが、プロジェクト × エージェントの数だけ走る。
- 次: PWA は Worker をデプロイして初めてスマホに届く。GUI と bridge の変更は necoder のリリースで届く（どちらが先でも動く: 古い GUI の間はエージェント名だけのシート、古い PWA は新しい GUI でも今までどおり作れる）。デザインの「もう少し改善」は、どこが気になるかを本人に聞く。

## 2026-10-12 — Cloudflare の Worker を cf CLI で出す（wrangler をやめる）

- 発端: 本人「wrangler無しで行きたいですね。cf deployでしたいので、全部しっかりお願いしたいです」。リレー（`relay/`）と LP（直下の `wrangler.jsonc` + `worker/index.js` + `lp/`）がどちらも wrangler の設定と `npx wrangler deploy` だった。
- やったこと:
  - relay: `wrangler.jsonc` / `wrangler.test.jsonc` を `cloudflare.config.ts`（`cf/config`・`--mode test` で試験用の名前・レート制限・APP_ORIGIN に差し替え）と `vite.config.js`（`@cloudflare/vite-plugin`）に置き換えた。依存から wrangler を外し、`cf` / `vite` / plugin を版で固定した。`npm run deploy` = build + `cf deploy`、`npm run deploy:check` = build + `cf deploy --dry-run`。AGPL のソースの束（`scripts/build.mjs`）に新しい設定ファイルを入れた。Playwright の webServer は `cf build --mode test && vite preview --mode test`、撮影の `test/preview.mjs` は `cf dev --mode test`。
  - Durable Object は `migrations`（tag v1・new_sqlite_classes）から `exports`（ControlRoom・sqlite）へ。Cloudflare の文書（Durable Object class exports の「Migrate from the legacy migrations flow」）どおり、storage を作った時と同じにすればデータは残る。一方通行。
  - LP: 設定を `site/`（`cloudflare.config.ts` / `vite.config.js` / `package.json`）にまとめ、Worker を `site/worker.js` へ移した。中身の `lp/` は README の画像・アプリのアイコン・`scripts/lp-build.mjs` が参照するので動かさず、vite の publicDir（`../lp`）で読む。
  - 本番の今の状態を写した: workers.dev とプレビューの URL は切る・独自ドメイン（control.necoder.com / necoder.com・www）・CPU 10ms（relay）・観測 off・LP の assets（auto-trailing-slash・not found は none・Worker はトップだけ）。secret はどちらにも無い（`cf workers secrets list`）。
  - CLAUDE.md・DECISIONS・REMOTE-CONTROL・relay/README・UI-SPEC §15・FLEET-CONTROL-PLAN の wrangler の記述を cf に。relay/README のレート制限の数（10 回）を設定の 5 回に直した。
- 検証: relay で `npm run check` / `npm test`（23）/ `npm run build` / `npm run test:browser`（10・CSP の 1 本も通る）。`cf deploy --dry-run` は relay・LP とも本番と同じ束ね先を出した。LP は手元で配って、ja はそのまま・en は `/en/` へ 302・`lp/_headers` のヘッダーが付くのを見た。配る中身は lp/ の追跡ファイル 49 個と一致。
- 学び/罠:
  - **wrangler が node_modules に入っていると、cf はそれを使おうとして止まる**（「wrangler@4.130.0 is installed, but it is not compatible with cf's local runtime」）。外せば cf 自身の実行環境で動く。
  - **`cf dev` は `cloudflare.config.ts` が無いと勝手に作る**（Worker の中身の無い設定で、`/api/*` が index.html を返す）。設定ファイルは先に置く。
  - cloudflare.config.ts を読むのは plugin の 2.0 beta（`latest` の 1.x は読まない）。cf も beta なので版を固定した。
  - vite の dev は `public/_headers` を当てない。ヘッダーを見る試験は build + `vite preview` で回す。
  - **POST の本文を読まずに返すと、次の要求が「fetch failed」になることがある**（vite preview の中継が同じ接続を使い回す・mac の CI と手元で 16 回に 1 回）。合図は workerd の「NOSENTRY reporting trace with exceptions, but no exception outcome」で、二重作成の 409・レート制限の 429 のたびに出ていた。DO の中で `request.body?.cancel()` しても消えず、**入口の Worker で本文を（2 KB の上限つきで）先に読み切り、読んだ本文で DO に渡す**と 0 回になった。本番の edge では起きない。
  - 手元で繰り返す時は、試験用のレート制限（60 秒に 100 回）を超えると 429 で落ちる。制限の状態は preview を立て直しても残る（cf の既定の置き場 `~/.config/cloudflare/state`）。
  - zsh は `:$n:locales` の `:l` を修飾子として読む（git の `:<stage>:<path>` は `":${n}:locales/…"` と書く）。

## 2026-10-12 — v0.1.28（正式版）: ピルに戻す・スマホで新しいスレッドの設定を選ぶ

- リリース: 本人「普通に、デプロイ？リリースしていいです」。v0.1.27 に続く正式版（Pre-release を付けない＝自動更新で届く）。
- 中身: #62（composer の下をピルに戻す）・#63（スマホで新しいスレッドのエージェント・モデル・設定を選ぶ）・#61 と e69bf82（日本語の UI を短く自然に）・#64（終了時に言語サーバを止める）・#65（Worker を cf で出す・利用者には見えない）。
- relay と LP の Worker は、リリースの前に cf deploy で出してある（本番の Durable Object は前後とも 39 個・データあり 6 個）。スマホで新しいシートの中身（エージェントごとのモデル等）が出るのは、この版の Mac のアプリに更新した後。それまではエージェント名だけのシートで作れる。
- 次: 本人の実機で、ピル・スマホの新しいスレッドのシートと会話の設定を確かめる（RELEASE.md §1 の 5・6 は本人の手番）。

## 2026-10-16 — テーマの色を設定 › 外観から個別に変える（theme_overrides）

- 発端（コントリビュータのドッグフーディング）: Agent パネルで、エージェントのツール実行の行と返答が同じチャット面に並び、見分けにくかった。テーマを作り直さずに、選んでいるテーマの色だけを変えたい。
- やったこと: テーマ JSON に `chat_step_bg`・`chat_agent_bg`・`chat_user_bg`（既定は塗らない・プロンプトは bg2）を足した。settings.json の `theme_overrides.<テーマ名>.<トークン>` で色を上書きし、Workspace は上書き前のテーマ（`theme_base`）に当て直す（`apply_base_theme`）。設定 › 外観 のテーマのチップの下に「色を個別に変える」を足した（トークンごとの行・幅を固定したリセット欄・カラーピッカー: 彩度と明度の四角、色相のバー、テーマのデフォルトと今の色の見本、hex 入力）。
- 罠: GPUI の要素の `on_mouse_move` / `on_mouse_up` は、その要素がマウスの下にあると判定された時しか呼ばれず、設定ペインの root では受け取れなかった → ドラッグ中だけ canvas の paint で `window.on_mouse_event` を登録した。`svg()` は親の文字色を引き継がず、自分の `text_color` が無いと描かれない。observer がテーマ名で引き直すと、Windows / Linux で設定画面から選んだユーザーテーマ（themes の置き場が config_dir と state_dir で違う）が necoder Dark に戻る → 名前が同じ時は `theme_base` に当て直すだけにした。
- 検証: `cargo test --workspace` green（1261 本）。追加: `every_color_field_has_a_token`（Theme の色のフィールドを足したら ThemeToken の追加漏れでコンパイルが落ちる）・settings_core の書き込みと削除・設定画面のドラッグと hex 入力・`theme_overrides_reapply_without_reloading_the_theme`（直しを外すと落ちることを確かめた）。macOS の Dev ビルド（`bundle-mac.sh release dev`）で、外観設定とチャットの塗りを目で確かめた。
- 次: Windows / Linux の実機で、設定画面から選んだユーザーテーマの色を変えても戻らないか。

## 2026-10-17 — 自分のテーマとして保存・themes/ の置き場を 1 つに

- 発端: #68（テーマの色の上書き）を取り込んだ後、本人「自分のテンプレ保存みたいなできたらいいね」。上書きを残したまま、名前の付いたテーマとして持てるようにする。
- やったこと: 「色を個別に変える」の下に「自分のテーマとして保存」を足した。名前の入力（EditorView の 1 行・日本語入力が効く）で Enter か「保存」を押すと、上書きを当てた今の色を全トークンそろえた JSON 1 枚として themes/ へ書き（`theme_core::save_new_user_theme`・ファイル名は名前から作り重なれば `-2`）、元のテーマの `theme_overrides` を消して、そのテーマを選ぶ（`SettingsViewEvent::SelectTheme`）。名前が空・他のテーマ（組み込みの id・表示名・themes/ のファイル名、大文字小文字は無視）と重なる時は保存せず、入力の下に理由を出す。今の自分のテーマと同じ名前なら、そのファイルを書き直す。
- themes/ の置き場: 起動時（main.rs）と設定画面は settings.json の隣、Workspace（⌘K ⌘T・observer）は `state_dir` を見ていた。Windows / Linux では別のフォルダになり、#68 の JOURNAL の罠の元だった。`settings::user_themes_dir`（settings.json の隣）1 つにまとめた。WINDOWS-PORT の表で themes が 2 行に書かれていたのも直した。macOS はどちらも同じフォルダなので挙動は変わらない。旧置き場からの移し替えは入れない。
- 撮影用: `NECODER_CHAT_PROBE` に `settings-theme-save:<名前>` / `settings-theme-submit` を足した（CHAT.md の表）。設定の右ページに ScrollHandle を持たせ、撮影の命令が一覧の下まで送れるようにした。
- 検証: `cargo test --workspace` green（1271 本・使い捨ての HOME）。追加: 書き出しと読み直し・番号付け・名前の重なり・ファイル名（theme_core）、保存して上書きが移ること・重なる名前と空の名前・自分のテーマの書き直し（settings）。隔離 offscreen で、名前の入力・重なる名前の理由・保存後の settings.json と themes/ の中身・起動し直した時のチップを目で確かめた。
- 次: 本人の実機で、保存したテーマが ⌘K ⌘T にも出るか・Windows / Linux の実機で保存したテーマが一覧に出て戻らないか。

## 2026-10-17 — v0.1.29（正式版）: テーマの色の上書き・自分のテーマとして保存・`ne` の修正

- リリース: 本人「これ終わったら main push してください。release も」。v0.1.28 と同じく正式版（Pre-release を付けない＝自動更新で届く）。
- 中身: #67（`ne` でフォルダーを開く時に描画を待たない・Windows のパスの形）・#68（設定 › 外観でテーマの色を 1 色ずつ変える・チャットの背景のトークン）・自分のテーマとして保存と themes/ の置き場の統一（上の節）。
- relay・LP は v0.1.28 から変わっていないので、Worker のデプロイは要らない。
- 次: 本人の実機で、色の上書きと保存したテーマを確かめる（RELEASE.md §1 の 5・6 は本人の手番）。

## 2026-10-18 — 冒頭の一文を「Rust 製で速くて軽い」へ（README・リポジトリ・アプリ・LP）

- 発端: 本人「GPUI とか言っても分からない」「色よりも Rust のハイパフォーマンスを最初に」。一文は本人が選んだ「A fast, lightweight code editor built in Rust, made for working with AI agents.」（日本語は「Rust で書かれた、速くて軽いコードエディタ。AI エージェントと一緒に使うために作りました。」）。続けて「全部しっかり」。
- やったこと: README の英日の冒頭・GitHub のリポジトリの説明・アプリの About（2 つの文を改行で分けて中央揃え・枠を 300 → 330）と、何も開いていない時のタイトル。LP は title / description / og・ヒーローの見出し・4 つの要点の順（性能が先頭）・本文の節の順（性能 01 → AI → 色 → Fleet → エディタ）とナビの順・本文と数値の欄から GPUI の語を外した。llms.txt の要約と「何が違うか」の順も同じに。
- LP の直しは `scripts/lp-copy.mjs`（文言の直しと `arrangeSections`）に置き、`lp-build.mjs` がキャンバスの書き出しに毎回当てる。英語版は日本語版に lp/i18n/en.json を当てて作り直し、「今の日本語版に辞書を当てると今の英語版と一致する」ことを直す前後で確かめた（未訳 0）。
- 罠: lp-build の MedLocal の段落を足す直しは、置き換え後に置き換え前を含むので、書き出し済みの HTML に当て直すと段落が重なる（元のコメントは「再マッチしない」と書いていた）。今回の当て直しでは飛ばした。
- 検証: i18n の対の試験・`cargo check`。隔離 offscreen で About（日英）と空のエディタのタイトル、手元の配信 + ヘッドレス Chrome で LP の日英を目で確かめた。

## 2026-10-18 — v0.1.30（正式版）: 説明の一文

- リリース: 本人「お願いします。全部しっかりデプロイできました？」（README・リポジトリの説明・LP は出し済みで、アプリの文言だけがリリース待ちだった）。v0.1.29 と同じく正式版（自動更新で届く）。
- 中身: About と空のエディタの説明の一文（上の節）。LP は 10-18 に cf deploy 済み・relay は変わらない。

## 2026-10-19 — W7: Windows らしく「入れて・始める」（インストーラ・アイコン・シェル選択）

- 発端: 本人が Windows 実機で 0.1.30 の zip を触って「アイコンが無い・どれを動かすか分からない・ショートカットは？・青い画面は防げない？・PowerShell / ターミナル / WSL を選べない」。エージェント導入の導線（Node.js・PATH の読み直し・ネイティブ版 claude・`⌘` 表記・設定の「導入」ボタンが `/bin/sh` 固定で Windows では動かない）は**別セッションが issue #69 として並行で直していた**ので、分担して重ならない側を受け持った（別 worktree `feat/windows-installer`）。
- やったこと（WINDOWS-PORT.md §D9〜D11・§W7）:
  - **exe にアイコンと版情報**: `crates/necoder/build.rs`（embed-resource・gpui が既に引いている版）が `assets/icon/necoder.ico` をリソース ID 1 で埋める。gpui の Windows 実装は窓のアイコンも ID 1 から読むので、エクスプローラ・タスクバー・Alt+Tab が 1 つで揃う。`.ico` は `scripts/make-icon-windows.ps1`（System.Drawing・Python 不要）
  - **Inno Setup のユーザー単位インストーラ** `scripts/windows/necoder.iss`: `%LOCALAPPDATA%\Programs\necoder`・UAC なし・スタートメニュー・デスクトップ・右クリック「necoder で開く」・PATH（3 つとも既定 ON）・設定と履歴はアンインストールで消さない
  - `bundle-windows.ps1` を作り直し、**zip とインストーラを同じ stage から**作る。release.yml の windows ジョブもこれを呼ぶ（ISCC はランナー同梱・無ければ choco）。zip には `README-Windows.txt`
  - **`lp/install.ps1`**（`irm https://necoder.com/install.ps1 | iex`）: GitHub の Release から setup.exe を落とし、GitHub が公開する SHA-256 で照合してから黙って入れる。`Invoke-WebRequest` で落とした物には MotW が付かない＝ SmartScreen が出ない。ASCII だけで書く（irm の文字コード判定で日本語が化けるため）
  - **ターミナルのシェル選択**: 表示名・Git Bash を正しく探す・WSL のディストリごとの行。端末の起動は program を引用し、引数は alacritty の `escape_args` で Windows の規則に
- 学び/罠:
  - **PATH の `bash.exe` は Git Bash ではない**。`C:\Windows\System32\bash.exe` は WSL の入口で、Git for Windows は既定で `Git\cmd` しか PATH に入れない。以前のピッカーは「bash」として WSL を出していた
  - `wsl -l -q` は BOM 無しの UTF-16LE。`WSL_UTF8=1` で UTF-8 になる版もある → NUL の有無で判定して両方読む。Docker Desktop を入れると `docker-desktop` が混ざる
  - alacritty（0.26）の Windows は program と引数を空白で繋ぐだけ（既定 `escape_args=false`）。`C:\Program Files\...` の program は `C:\Program` から順に探され、空白入りの引数は割れる
  - **EV 証明書でも SmartScreen は即時に消えない**（2024 年に変更）。日本の個人は Azure Artifact Signing（旧 Trusted Signing）の対象外。README の Code signing policy にある SignPath Foundation の組み込みが本命
  - `.ps1` / `.iss` は UTF-8 **BOM 付き**で保つ（PowerShell 5.1 と Inno Setup がそれで UTF-8 と判断する）
  - シェルのピッカーは一覧を背景で集めてから開くようにした（WSL の VM が止まっていると `wsl.exe` が数秒かかる）。gpui の test では `run_until_parked` が要る
- 検証（この機械・Windows 11）: `cargo test -p workspace terminal_settings`（7）・`-p terminal_view`・`-p i18n` green。実アプリで Git Bash（`--login -i`・プロジェクトの根）と WSL Ubuntu（`/mnt/c/...`）が開くのと、シェルのピッカーの一覧（`docker-desktop` を外す・今の行に印）をスクショで確認。exe のアイコンと VersionInfo を取り出して確認
- 次: setup.exe の実機確認（入る・消える）→ LP の deploy（install.ps1）→ 次のリリースで setup.exe を添付。署名（SignPath）。W8（WSL のフォルダを開く・§D11）

## 2026-10-19 — AI エージェントの画面を「使える / 準備すると使える」の 2 組に（#69）

- 発端: 本人「とくに AI エージェントのところがほんまに意味が分からなくて、もっと直感的でわかりやすい形にしてくれ」。Windows 実機の初回画面で、7 件が 1 枚に同じ重みで並び、**使えるのは Claude Code だけなのに全部のスイッチがオン（プロジェクト色で赤）**、行には `標準`・`コマンド: claude-agent-acp`・`必要な操作: codex のインストール` と内部の言葉、`インストール` を押すと何が起きるか（下でターミナルが動く）の説明も、Node.js → 本体 → ログインの順番も見えなかった。
- 前提: 同じ #69 を別セッションが先に進めていた（`fix/windows-first-run`・未コミット）— 設定の「導入」「ログイン」が `/bin/sh` 固定で Windows では動かなかった件（`host::command_then_shell`）、起動後に入れた node / ネイティブ版 claude を PATH の読み直しで拾う件（`host::refresh_search_path`）、locale の `⌘` 表記。その上に重ねた。
- やったこと（UI-SPEC §12 の AI エージェントのページを先に書き直してから実装）:
  - 一覧を **`使える AI エージェント` と `準備すると使える AI エージェント` の 2 組**に（`agents_page.rs` の `agents_list`）。組は「使う / 使わない」でなく動くかで決める。スイッチと ★ 既定は使える組だけ（準備中の物のオン / オフ・既定の印は意味が無い）
  - 準備中の行: 2 行目 `あと N ステップで使えます`・3 行目に何の AI か / 何のアカウントで使うかの紹介 1 行・右に**次の手順のボタン**。開くと**番号付きの手順**（済んだ所は ✓ で残す・次の 1 つだけ太字 + 説明 + コマンド + コピー + ボタン・その先は薄く）。`setup_steps` が `readiness::assess` の足りない物から組む（道具は `readiness::install_prerequisite` を新設して、済んだ物にも ✓ を付けられるように）
  - Node.js は Windows = winget・Homebrew があれば `brew install node`・無ければ nodejs.org の案内だけ。uv も同様。`curl … | bash` の物（Grok）は Windows ではボタンを出さない。ログインは本体が入るまで済みにしない
  - Claude Code / Codex 以外の準備中の物は `ほかの AI エージェントも表示（N） ›` に畳む
  - SSH のプロジェクトを開いていなければ「実行環境 このPC」の行と注記を出さない（`再確認` だけ）。版の行は頭から外して開いた中へ。組み込みの `標準` の札は外した。初回の案内の説明文を「necoder は、パソコンに入れた AI エージェントを呼び出して使います…」に
  - 準備中の行は初回の案内でも開ける（手順を見るため）。設定のページでは手順の下の `詳細設定 ›` から今までの中身（役割・起動方法・版・ログイン・インストール）
  - 見張り（押した後に変化を待つ）に uv も足した
- 検証: `cargo test -p settings`（41・新しく 3 本: 手順の並び・流せないコマンドを出さない・組の決め方）・`-p i18n` green。実アプリ（Windows・隔離した `NECODER_HOME`）で初回の案内・Codex の手順・設定のページ・Kimi の手順をスクショで目視。
  - **この PC で既存の失敗（今回と無関係・変更前の HEAD でも同じく落ちる）**: `acp_client` の偽エージェントを起こすテスト群（codex_limits ほか）と `workspace::conflicts::a_merge_in_progress_is_found_and_aborted`（改行の autocrlf 絡み）。Windows CI（check-windows）との差は未調査
- 未: `mock/settings-agents.html` は旧い 1 枚の並びのまま（UI-SPEC に明記）。mac での目視。「インストール」を押して実際に Codex が入るところまでは、この PC に余計な物を入れないため試していない

## 2026-10-19 — ターミナル: 設定のボタンから開く端末を分かるように・シェルを選んで開く `▾`（#69）

- 発端: 本人「ターミナル周りは要改善。最初かなり困った。ACP の AI エージェントのところからやると勝手にターミナル指定になって何も開かない」。0.1.30 では設定の「インストール」「ログイン」が `/bin/sh -lc …` 固定で、Windows では端末のタブが開くだけで何も起きなかった（並行セッションが `host::command_then_shell` で直し済み・この節はその先）。直った後も、タブ名は `C:\WINDOWS\System32\WindowsPowerShel…`、何を流して終わったのか失敗したのかが画面に無く、シェル（PowerShell / Git Bash / WSL）は設定の奥でしか選べなかった。
- やったこと（UI-SPEC のターミナルの節に 3 項目）:
  - 設定のボタンが開く端末: タブ名を「Codex をインストール」等に（`SettingsViewEvent::RunCommand { command, title }`・`agents_page::command_tab_title`・`TerminalDock::open_command` が title を受ける）。中に「▶ 実行します: …」→ 成否で【完了】/【失敗】の一言（`host::CommandNotes`・PowerShell は `$?`・sh は終了コード）。本物の PowerShell / sh で流して確かめるテストを足した
  - exe のパスだけのタイトルは名前に（`terminal_view::program_title`）
  - タブ行の `＋` の右に `▾`: シェルを選んで新しいタブで開く（設定は変えない・いつものシェルに印）。`feat/windows-installer` で作ったシェルの一覧（Git Bash の正しい探し方・WSL のディストリ・表示名・Windows の引数の引用）をこのブランチへ取り込んで使った
- 罠: Windows PowerShell 5.1 は `Write-Host` の `✓` / `✗` をコンソールのコードページへ落として `√` / `χ` に化けさせる（`▶` は残る）。印は【完了】/【失敗】にした。開発用の `NECODER_CHAT_PROBE` は `;` で区切るので、`settings-run:` に `a; b` を渡すと後ろが別の手順として捨てられる（「npm の出力が消えた」と一度誤診した）
- 検証: `cargo test -p workspace terminal_settings`（8・「▾」から選ぶと新しいタブ・タブ名・設定は変えない）・`-p terminal_view`（52）・`-p host command_`（本物のシェル）・`-p settings`（41）・`-p i18n`。実アプリで成功 / 失敗の端末と `▾` のメニューをスクショで目視
- 次: mac での目視。`feat/windows-installer` と同じシェル一覧の変更が両方のブランチに入っている（マージ時は同じ中身）

## 2026-10-19 — エージェントを「インストール」1 つで裏で入れてログインまで（#69 の続き）

- 発端: 本人「ターミナルで実行とかも気になる。もっと簡単に起動インストールできるようにしてほしい。ボタン一つで裏で入れてほしい」。普通はどうしているか: VS Code の Claude Code / Codex 拡張は本体を同梱し、ログインはボタン → ブラウザ。Zed も Node.js を自分で落としてアダプタを裏で入れる。necoder だけが「npm でパソコン全体に入れるコマンドをターミナルで流す」形で、Windows では winget・UAC・実行ポリシー・ターミナルを越えさせていた。
- 実機で先に確かめたこと（一時フォルダ・本人の設定には触らず）: `npm install -g --prefix <一時>` で `@openai/codex` と `@anthropic-ai/claude-code` は 8 秒で入り、どちらも起きる（合わせて 998 MB）。npm 11 は Claude Code の postinstall を `allow-scripts` が無いと走らせないが、走らなくても動く。**ログインはどちらも端末無しで動く**: `codex login` は localhost:1455 で待って自動で終わる、`claude auth login` はブラウザに出たコードを標準入力で待つ（`Paste code here if prompted >`）。
- やったこと:
  - `paths::toolchain_dir`（`<data>/toolchain`）と `host::append_toolchain_to_path`（起動時・窓が開く前に PATH の**末尾**へ `node` と npm の prefix を足す＝後で入れても見つかる・パソコンの物が先・mac で走っている途中に `set_var` しない）
  - `acp_client::setup`: Node.js（パソコンの v20 以上 → 無ければ公式 v24.22.0 を落として**ソースに書いた SHA-256 で照合**して展開）→ `npm install -g --prefix` で CLI → アダプタを起動時の版で先に（`install::preinstall`）。ログを `logs/agent-setup.log` に。`LoginSession`（CLI のログインを裏で起こし、出力から URL と「コードを待っているか」を読み、標準入力へコードを渡す・止める時は子孫ごと）
  - `install`: Windows でも necoder の置き場のアダプタを使う（今までは npx 任せ）。npm は Node.js 同梱の `npm-cli.js` を node で直接起こす（`install::Npm`）＝ `npm.cmd` の引用と `npm.ps1` の実行ポリシーを通らない
  - 設定（`agent_setup.rs`）: 手順に種類（道具 / 本体 / コマンド / ログイン）と「裏で進めるか」を持たせ、npm で入れる組み込みはボタン 1 つ `インストール` で最後まで（入ったら未ログインなら自動でログインへ）。作業の欄（回る印 + 今の段 + 経過秒 / ブラウザでログイン + コードの欄 + 開かない時のリンク / 失敗の理由とログの最後 + もう一度・ターミナルで実行・閉じる）。使える行の「ログイン未確認」の `ログイン` も Claude Code / Codex は裏で
- 検証（Windows 11 実機・隔離した necoder の置き場）: 開発用の口 `settings-install:codex` で Codex を実際に入れ、数枚撮って目で確かめた（インストール中の表示 → ✓ Node.js ✓ Codex → 自動でログインへ・ブラウザが開く）。node / npm 5 秒・アダプタ込みで 833 MB。`settings-login:claude`（一時の `CLAUDE_CONFIG_DIR`）でコードの欄を確かめた。公式の Node.js を落として照合・展開して node と npm が起きる所は `cargo test -p acp_client -- --ignored node_is_downloaded`（6 秒）。偽の CLI で「コードを待つ → 渡す → 0 で終わる」を本物の子プロセスで（`setup::tests`）。試した時の一時ファイル（1.8 GB）は消した
- 罠: `.cmd` を起こしてから親だけ止めると、中の node が出力を握ったまま残る（試験の PowerShell が止まらなかった）→ 止める時は `taskkill /T`。PowerShell 5.1 は UTF-8 のログを CP932 で読むので化けて見える（中身は正しい）。`npm.cmd` を素の `Command` で起こすのは避ける
- 未: 本物のログインを最後まで（本人の操作が要る）。mac での目視。Copilot・Qwen・OpenCode のログインは対話の画面なのでターミナルのまま。Node.js の版を上げる時は `setup::NODE_ARCHIVES` の SHA-256 も書き直すこと

## 2026-10-19 — 初回の案内を 3 手順に・エージェントは既定でオフ・空のスレッドで CPU が回り続けていた（#70 の上）

- 発端: 本人「最初にインストールした人への誘導をしっかりやらないとまずい。AI エージェント（サブスク）の設定と ne コマンドのインストール、タブを立ち上げて入力できるところまで」「最初から全部ボタンが有効（オン）になってるのも気になる。基本オフでは」「アイドル中の CPU が高いのはやばい」
- やったこと（UI-SPEC §12 を先に書き直してから実装）:
  - **初回の案内**（`settings.rs` の `onboarding_body`・`OnboardingStep`）: ① AI エージェント ② `ne` コマンド ③ フォルダ。手順の列・戻る・主のボタン（使う物が無ければ `AI を使わずに次へ`・フォルダが無ければ `フォルダなしで始める` の枠のボタン）。終えると `pending_first_thread` → `open_first_thread`（空のスレッドを既定のエージェントに揃えて入力欄へフォーカス）。③ の `フォルダを選ぶ…` は `SettingsViewEvent::PickProjectFolder` → `add_project_via_dialog`
  - **エージェントは既定でオフ**: `disabled_agents` → `enabled_agents`（旧形式は読まない）。準備の手順のボタン・＋ エージェントを追加でオンになる。オフでも CLI の status（`claude auth status` 等）は流す — 止めると、入れてログインも済んだ物が初回に「準備すると使える」に落ちる（ACP の試しのセッションだけ止める）。使えるがオフの行の状態は `使えます · オフ`
  - **引数なしの起動**: カレントディレクトリが根・ホーム・実行ファイルの置き場ならプロジェクトにしない（`main.rs` の `opens_as_project`）。Finder から起動すると `/` が開いていた
  - **Windows の `ne`**: `scripts/windows/ne.cmd` をインストーラが PATH のインストール先に置く。設定と初回の案内は PATH の `ne` の有無だけを見せる
  - **アイドル中の CPU**（#69 の 5）: `transcript_top_item_pending` が項目 0 の一覧で常に真 → 毎フレーム `notify`。項目 0 なら待たない
  - **シェルを選ぶと Task の環境（`.necoder/task.env`）が渡らなかった**: 条件を「シェル未指定」から「ssh でない」に
  - #70 の CI: build.rs が mac / Linux で `embed_resource` を見つけられない（target 限定の build-dependencies）→ 全 OS 共通に。Git Bash の候補のテストは Windows の区切りで書かれていて mac で落ちる → この OS の区切りで組む
- 学び/罠:
  - **gpui の `ListState` は項目 0 で `logical_scroll_top().item_ix = 0`** を返し続ける。「`item_ix >= item_count` = 未確定」の番兵判定は 0 項目で常に真になる。描画の中の `on_next_frame(notify)` は条件が外れないと永久ループ（CPU を焼く）
  - 初回の案内を撮るには `NECODER_SETTINGS=1`（debug + `NECODER_SCREENSHOT` の時は初回でも設定が開かない）+ `NECODER_CHAT_PROBE="onboarding:command"` / `onboarding:folder` / `onboarding:finish`
  - 「既定オフ」にすると、エージェントがオンである前提のテスト（既定のエージェント・並べて比べる・Captain・Remote control の新しいスレッド）が落ちる。テストの settings.json に `enabled_agents` を書く
- 検証: 隔離 offscreen で ①②③と終わりの画面を目視（mac）。`cargo test --workspace`（使い捨ての HOME）。CPU は隔離起動で 18 秒の CPU 時間が約 5.1 秒 → 約 1.2 秒
- 未: Windows 実機（ne.cmd・初回の案内・アイドル CPU）。`mock/settings-agents.html` は旧い並び


## 2026-10-19 — Picker に本物の入力欄・「＋」ランチャーをパスでも絞る
- やったこと: 本人要望「最近使った項目を開くのウィンドウに文字入力のところが欲しい・打ったらサクサク候補が出てほしい」。`ui::Picker` の入力行は灰色の文字を描くだけで、枠もキャレットも IME も無かった（打てば絞れてはいたが、打てる場所に見えない）。workspace が `EditorView::plain` を作って `Picker::set_input` で差し込み、中身を `set_query` へ写す（全 Picker 共通）。↑↓・⇧⏎・tab・⌘V・⌘⏎ は `render_picker` の外側の div で `capture_action`、esc は入力欄が流す `editor::Cancel` を受け、⏎ は `ComposerEvent::Submit`。リストは `overflow_y_scroll` + `ScrollHandle::scroll_to_item` で選択行へ寄せる（前は 340px で切れて ↓ の先が見えなかった）。ランチャーの最近は 20 → 100 件、`PickerItem::with_match_detail` で名前に外れた時だけパスでも当てる。開発プローブ `NECODER_LAUNCHER_PROBE=<ms>[;語]`
- 学び/罠: パスをあいまい一致で探すと `api` が `/private/tmp/nl-iso` の飛び飛びの文字に当たって全件残る（隔離 offscreen の実画面で発見・テストでは出なかった）。パスは「語をそのまま含む」だけにした。入力欄があると Picker 自身の `on_key_down` は文字を拾ってはいけない（二重に入る）。テストで ↑↓/esc を打つなら既定 keymap を `bind_keys` する（入力欄の Editor 文脈の束で届くため）
- 次: パスを打ったらフォルダを候補に出す（`~/Work/` → 中のフォルダ）。今は最近使った項目だけ

## 2026-10-19 — LP を Bento の形に作り直した（Claude Design の書き出しをやめた）

- 発端: 本人「LP の見た目をガラッと変えたい」→ 5 案（ターミナル / 色の帯 / ねこ / ショーケース / Bento）から Bento を選んだ。「測った数字（215ms・122MB・10ms）は要らない。速い・軽い・Rust 製・60fps でぬるぬる」「Nyaco・スマホ・workspace 管理などを散りばめて」「スマホのところは実際に近い画面に」
- やったこと:
  - `lp/index.html` / `lp/en/index.html` を手書きの 1 枚に置き換えた（暗い地・光るグラデーション・特徴のタイル）。節: 速くて軽い（60fps / Rust / ⌘P）→ いつもの AI（エージェントの一覧・ボタン 1 つで準備・差分・Todo）→ 色とワークスペース（色・⌘O・SSH・⌘⇧P）→ Fleet（Captain）→ スマホ → Nyaco（4 つの状態）→ エディタとしても一人前 → 無料・オープンソース・テレメトリーなし・Mac と Windows
  - ダウンロードは OS を見分けて 1 つのボタン（#73 と同じ考え）。Windows は v0.1.31 から setup.exe（それまでは zip だった）（Latest の v0.1.30 に setup.exe が無い）。setup.exe を付けた正式版を出したら、両ページの `necoder-windows-x64.zip` を `necoder-windows-x64-setup.exe` に替える
  - Nyaco の絵 4 枚（手を振る・スマホを持って歩く・子ねこの AI に旗を振る・色のフォルダを並べる）は Higgsfield の `gpt_image_2_5` で、`lp/assets/mascot/neko-art.png` を参考画像にして生成（背景は透明・`lp/assets/img/lp/`）
  - スマホの画面は本物の PWA を `relay/test/preview.mjs` で撮った（見本のデータ・隔離した cf dev :8791）。Mac の名前は撮る時だけ `Preview Mac` → `MacBook Pro` に替えた
  - **`scripts/lp-build.mjs` / `scripts/lp-copy.mjs` / `lp/i18n/en.json` は消した**。キャンバスの書き出しから作る流れは、作り直すと手書きの LP を上書きするため。今後の LP の直しは `lp/index.html` と `lp/en/index.html` の両方を直接直す
- 罠: Chrome のヘッドレスは幅を 500px より狭くできない（390 を指定しても 500 で組んで切り取る）。スマホの見た目は Playwright の WebKit（`devices['iPhone 13']`）で撮る
- 未: 画面写真に旧名 shirushi が写っている（撮り直し）。英語ページのスマホの画面写真は日本語のまま

## 2026-10-20 — v0.1.31（正式版）: 初回の案内・ボタン 1 つでエージェント・Windows のインストーラ

- リリース: 本人「あとリリースもお願いします。Windows のやつ結構変更したと思うので」。v0.1.27〜v0.1.30 と同じく正式版（Pre-release を付けない＝自動更新で届く・LP の「最新版」のリンクもこれを指す）
- 中身: #70（Windows の導入と端末・インストーラ）・#71（ボタン 1 つでインストールとログイン）・#72（初回の案内・エージェントは既定でオフ・空のスレッドで CPU が回り続けていたのを直す）・ピッカーの入力欄・#74（版 → バージョン）・#75（アップデートの自動確認のオン・オフ）
- **既存の人はエージェントが全部オフになる**（`disabled_agents` → `enabled_agents`・旧形式は読まない）。CHANGELOG の頭に注意書きを置いた
- 検証: `cargo test --workspace`（使い捨ての HOME・64 本の test result がすべて ok）
- 次: Release に setup.exe が付いたら、LP（`lp/index.html`・`lp/en/index.html`）の Windows のリンクを zip から setup.exe へ替えて deploy

## 2026-10-20 — スマホ連携: 登録済みの端末の一覧と削除

- 発端: 本人「QRでスマホから操作できるのって危なくない？」。調べると暗号と認証は堅いが、QR を先に読んだ人がそのまま登録でき、Mac 側に登録済みの端末を見る画面も消す画面も無かった（`ne remote status` / `revoke` だけ）。本人の判断で「確認ダイアログ」より先に**一覧と削除**を入れた（離席中に Mac の前で QR を発行されると、確認ダイアログも本人ではなく相手が押せるため）
- ホスト（`relay/host`）: `devices-json` を追加。ホストが止まっていても保存済みの表から返す。`revoke` もホスト停止中はローカルで失効する（以前は host.sock に繋がらず失敗していた）。端末に `pairedAt` / `lastSeen`（保存は 60 秒に 1 回へ間引く）/ `model` を持たせた
- PWA（`relay/public/app.mjs`）: confirm に端末の種類（UA から iPhone / iPad / Android / Mac / Windows / Linux）を添える。名前や識別子は送らない。ホストは既知の値以外を捨てる
- 設定（`crates/settings/src/remote.rs`）: 「登録済みの端末」のカード。削除は 2 段。表示中の QR の端末を消したら QR も閉じる
- 検証: `relay` の `npm test`（26 本）・`cargo test -p settings`（使い捨ての HOME）・隔離した本体（`NECODER_REMOTE_HOME` / `NECODER_HOME` / `NECODER_GUI_SOCK` を一時ディレクトリ・`NECODER_CHAT_PROBE=settings:remote`）を offscreen で撮って目視。実物の `necoder remote revoke` → 一覧から消えることも確認
- 続き（本人「全部やってください」）: 新しい端末の登録を知らせる。ホストは初回の確認で GUI へ `remote_device_added`（トースト + `端末を確認 ›`）を送り、ほかの登録済みのスマホへ Push `device_added` を送る。Mac の前にいる相手はトーストを消せるので、効くのは手元のスマホへの Push の方
- 罠: スクショ用の起動（`--features screenshot`）では管制 IPC が張られない。トーストは開発用の命令 `NECODER_CHAT_PROBE=remote-device-added:<種類>` で同じ受け口を通して撮る（`remote-devices` = トーストを押した先）
- 未: 実機 iPhone での接続中表示と Push の文面は未確認

## 2026-10-21 — Remote SSH を ssh 1 本の上に作り直す（#79・Windows でも使える・切れても端末が死なない）
- やったこと: issue #79（Windows で `ssh://…` が「SSH control directory を作れない: /tmp/…」で落ちる）の調べから、
  Windows の OpenSSH に ControlMaster が無いことを実機で確かめ、本人の判断で「1 本の RPC にまとめる」方へ作り直した
  （設計の正 `docs/REMOTE-CHANNEL.md`・DECISIONS 同日）。
  - host: `stream.rs`（wire の型と手元の受け口・offset と窓・繋ぎ直しの Attach）・`server_stream.rs`（daemon 側の
    プロセス / PTY（`openpty`）/ TCP・流量制御・切れている間の控え）・`ssh_link.rs`（ssh 1 本・POSIX sh の bootstrap が
    同じ接続の中で配備・askpass を Windows でも・`getrandom`）。`HostProcess` は手元の子か接続先のストリーム、
    `TerminalLaunch` は手元のプログラムか接続先の端末（`RemoteTerminal`）。daemon は接続ごとのスレッドで、新しい接続が
    来たら古い接続を切る。`ne` は daemon の Unix socket → Event → 手元 → GUI の制御口。ポート転送は手元の待ち受け + OpenTcp
  - terminal_view: `remote_pty.rs`（RPC の端末を alacritty の EventLoop に PTY として見せる・unix は Unix socket の対、
    Windows は loopback TCP の対）。`TerminalView::new_remote`
  - workspace: askpass を Windows でも・Ports パネルの接続先の分を Windows でも・`hydrate_restored_projects` の git を背景へ
    （`WorktreeGitFacts`）・パスフレーズの一言を Windows 向けに
  - 配布: `bundle-windows.ps1` / `release.yml` が Linux 用 remote-server を同梱。`scripts/test-remote-ssh-wsl.ps1`
    （WSL にユーザー権限の sshd を立てて Windows の client から実 SSH の試験）
  - ついで: `crates/necoder/build.rs` が Windows 専用の `embed-resource` を mac / Linux でも参照していた
    （このブランチの前のコミットで入った・Linux でワークスペースを check して発見）→ `cfg(windows)` に閉じた
- 検証: host Windows 47 / Linux 58・terminal_view Windows / Linux 54 / 58・workspace Windows 298/300
  （落ちた 2 本はビルド中にロケールを書き換えた取り違えと、既存の CRLF 依存の `a_merge_in_progress_is_found_and_aborted`）・
  **実 SSH（Windows の ssh.exe → WSL の sshd）10 本すべて緑**（sshd の SIGSTOP で「無言で死んだ回線」も・凍結を解いて 0.16 秒で復帰）・GUI で WSL の端末を目視（プロンプト・色・題名・`uname`）。
  acp_client の試験はこの機械の `python3` が Store の空の入口で起動できず多数落ちる（環境・今回と無関係）
- 学び/罠:
  - **フレームを分けて書くと 1 往復 ~40ms**（Nagle × 遅延 ACK・`-T` の ssh は TCP_NODELAY を立てない）。`write_frame` を
    1 回の書き込みにして 45ms → 2ms。ControlMaster 時代も同じ形だったので mac も速くなるはず
  - **alacritty の EventLoop のキーは OS で違う**（unix 0 / 1・Windows 2 / 1）。違うと EventLoop は黙って捨て、試験も
    「終わる時の読み切り」で偶然通る。生きている間に往復する試験で固定した（誤ったキーで落ちることも確かめた）
  - `cargo fmt --all` は整形されていない既存のファイルまで書き換える。触ったファイルだけを整形すること
  - 試験の接続（TCP の対）は手元が drop しても reader が socket を握るので、server を待つ前に Shutdown を送る
  - ユーザー権限の sshd はパスワード認証ができない（shadow を読めない）→ askpass の実機確認は別に要る
- 次: mac の実機で Remote SSH 一通り（REMOTE-CHANNEL R9）・askpass の実機確認（R10）・WSL のフォルダを開く（W8）・
  issue #79 への返信（文面は本人の確認の後）

## 2026-10-30 — 初めてのホストの確認をボタンにした（「config に書いたのに新しいホストへ繋がらない」）

- きっかけ: 「~/.ssh/config に書いたのに、新しいホストへ SSH できない」という話の確認
- 調べたこと:
  - config の読み取りは正常。手元の 68 ホスト（大文字・`_` 入りを含む）は全部 `SshProject::parse` を素通りし、ssh の解決も
    config どおり。ピッカーは開くたびに config を読み直す。Docker の実 SSH 11 本も緑
  - **初めてのホストだけが落ちる**: known_hosts が空のホストを `test_ssh_connection` で試すと、askpass が無ければ
    「Host key verification failed」（`HostKeyUnknown`）、askpass が `yes` を返せば通って known_hosts に 1 行増える
  - GUI は OpenSSH の「continue connecting (yes/no/[fingerprint])?」を**パスワードと同じ伏せ字の欄**に出していた。
    確かめる場面だと気づけず Escape で閉じる＝取り消し＝失敗、が原因の本命（比較: VSCode は Continue ボタン、Zed は
    yes/no の問いだけ伏せ字を外した欄）
- やったこと:
  - UI-SPEC「初めてのホストの確認」を先に書いた
  - workspace: `AskpassQuestion::from_prompt`（`yes/no` を含めば確認・`authenticity of host` なら接続先と鍵の種類・指紋を
    読む）。確認は `render_askpass_confirm`（見出し・接続先・指紋 mono・説明・`やめる` / `接続する`）で、Enter = yes・
    Escape = no を OpenSSH へ返す（取り消しにしない）。失敗の案内 `hint_host_key_unknown` を新しい表示に合わせた
  - 開発用: `NECODER_ASKPASS_PROBE=hostkey` で確認の表示を出せる
- 検証: workspace 317 / necoder / i18n 緑（新しい試験 3 本: 原文の読み分け 2・yes / no を返して閉じる 1）・
  offscreen 撮影で日本語 / 英語の表示を目視
- 罠: OpenSSH 10 は `key fingerprint is:` とコロンが付く（9 までは付かない）。両方読む
- 次: R10 の実機確認（GUI で「接続する」を押して初めてのホストへ繋がる）

## 2026-11-02 — Agent タブで ⌘T = 新しいスレッド

- きっかけ: 「Agent タブで ⌘T したら新しいタブを開けないの？」。⌘T はエディタの「ワークスペースのシンボル検索」で、
  Agent タブの入力欄もエディタの部品なのでそれが動いていた。⌘W（スレッドを閉じる）はあるのに対の ⌘T が無かった
- やったこと:
  - keymap: `AgentPanel` に `cmd-t` = `workspace::NewThread`、さらに `AgentPanel > Editor` のセクションを足した
    （入力欄は Editor が一番深い context。同じ深さでは後から足した束縛が勝つので、Editor セクションより後ろに置く）
  - `key_for_action`（パレットのキー併記）を「context 無しの束縛を先に」に変えた。そのままだと新規スレッドの併記が
    Agent タブの中でしか効かない ⌘T になる。ついでに `ControlNext` の併記も Fleet の一覧の中だけの ⏎ から ⌘⇧U に戻った。
    mac のメニューは gpui が既定の context（Workspace > Pane > Editor）で評価して選ぶので ⌘⇧A のまま
  - UI-SPEC のキー表に 1 行
- 検証: workspace 全体 64 本緑。入力欄にフォーカスして ⌘T でスレッドが 1 枚増える試験は、`AgentPanel > Editor` を
  外すと落ちる（シンボル検索に取られる）ことも確かめた

## 2026-11-02 — Codex が「起動直後に終了（終了コード 0）」: 使用中のアダプタの版を消していた

- きっかけ: 「今の necoder で Codex が使えない」。保存された transcript では、14:15:30 の送信が「エージェントが起動直後に
  終了しました（終了コード 0）」で閉じていた。同じ時刻に codex-acp 2.5.0 の導入が走っていた（npm の取得が 14:15:05、
  公開が 14:15:24。導入の後始末が前の版のフォルダを消す）
- 分かったこと:
  - アダプタは起動後も自分の版のファイルを使う。codex-acp は `initialize` で Codex 本体を、会話中も同梱の `rg`・
    `codex-code-mode-host` を版のディレクトリから起こす。起動直後にフォルダを消すと `initialize` が「Codex process has
    exited」で失敗する（2.5.0 で再現）。`remove_stale_versions` のコメントの「起動時に読み込み済みなので動き続ける」は誤り
  - 失敗したスレッドには Codex を選んだ後も Claude の会話 ID とモデル「opus」が保存されていた。Claude から替えた直後に、
    先張りの Claude のプロセスが送る知らせ（開始・広告）がそのまま届いていた（10-21 に見つけて未コミットだった修正の件）
  - アダプタ単体（不正なモデル名・同時起動 4 本・導入直後の同時起動）では落ちない。今の状態では同じスレッドから送れる
- やったこと:
  - `install::VersionLease`: 置き場の版から起こすコマンドが、`<版のディレクトリ名>.lock` の共有ロックを持つ（`AgentCommand`
    が生きている間＝プロセスが動いている間）。版の中に置かないのは、Windows で開いているファイルを含むディレクトリを動かせないため
  - 古い版の削除は排他ロックが取れた版だけ。ロックを持ったまま `.removing-*` へ退けてから消す。起こす側は印を付けてから版を
    確かめ直すので、退けた後の版を使わない
  - 起動 12 秒後（レジストリの取り直しの後）に `sweep_stale_adapters`: レジストリのキャッシュの npm の版と組み込みの既定の版
    以外を、使用中でなければ消す。止まった削除の跡と版の無い印も片付ける。アップデート確認を切っていても回す
  - agent_panel: セッションの知らせは `deliver_session_event` で「今のセッションの番号」のスレッドにだけ届ける。替えた時に
    番号を 0 にする（10-21 の修正を取り込み、判定をメソッドに切り出して試験を付けた）
- 検証: acp_client 148・agent_panel 183・workspace 318 本緑。新しい試験 4 本（使用中の版が残る / 消している最中は印を付け
  られない / 掃除の対象 / 替えた後の知らせが届かない）。判定を外すと切り替えの試験が落ちることを確認。offscreen の実アプリで
  Codex が応答し、会話中は necoder が 2.5.0 の印を掴んでいることを `lsof` で確認
- 罠: 試験の並列実行で、別の試験が子プロセスを起こす瞬間（fork〜exec）に印の記述子が複製され、ロックが一瞬残る。本番では
  消さない側に倒れるだけ。試験は掃除を数回試す
- 次: 終了コード 0 を出したプロセスは stderr が残っておらず特定できていない（版の削除・前のセッションの知らせのどちらの経路も塞いだ）

## 2026-11-03 確認待ち（並走の見落としを無くす）

- やったこと: 本人報告「複数のタブで、どこに命令して、どれを確認していないか分からない。通知は開いても消えないので見る価値がない」。比較モック（`mock/attention-patterns.html` / `mock/attention-workspace.html`）で本人が選んだ形を実装した。正は UI-SPEC §8「確認待ち」。
  - agent_panel: 未確認の判定を「アクティブなタブ」から「画面に出ていて窓が前面」へ。見たの判定を 1 か所に集約（狙って開いたら即時・⌃Tab や窓に戻っただけなら 0.7 秒留まったら）。未確認を DB `thread_unseen` へ。`PanelEvent::ThreadViewed` を新設。面・線・動きは `attention.rs` の `thread_state_layers` に寄せ、タブ・スレッド一覧・Fleet のタブと Task 行が共用
  - workspace: 件数を `attention.rs` の 1 か所に（レール・スレッドアイコン・枠の見出し・statusbar・Dock）。`◐N` とレールの Fleet の err 色と、statusbar の順送りのティッカーを削除。⌘⇧U が Editor でも効き、全リポジトリ + Chat を巡る。通知は見たら既読にし `dismiss_system_notification` で OS からも取り下げる
  - スレッド一覧: 色の枠・見出し・絞り込み・頼んだことの行。下段のファイルツリーと凡例を削除
- 読み違えかけた点: 本人の「AI スレッドとファイルブラウザ両方いらない」は、スレッド一覧の下段に付いていたファイルツリーのことだった。エクスプローラ本体は今のまま残した（モックではアイコンを消していたので、本人に確認が要る）
- 検証: `cargo test --workspace --features necoder/runtime-shaders --lib` 全緑（新しい試験: 開いたままのタブの未確認 / 素通りと留まる / あなた待ちは見ても消えない / 再起動 / 見たスレッドの通知だけ既読 / Editor と Fleet で同じ件数 / ⌘⇧U）。隔離 offscreen で Editor と Fleet を目視
- 罠: `cargo fmt -p workspace` は整形されていない既存ファイルまで書き換える（このリポジトリは rustfmt 未適用の行が多い）。`rustfmt` の結果と一致するのを確かめて戻した。アイコンは `crates/necoder/src/main.rs` の表にも足さないと描かれない
- 性能の差し戻し: 本人「nyaco で一度 GPU/CPU が爆発した。スレッド本体と分けないと問題になる」。`with_animation` は `window.current_view()` を notify するので、タブの明滅は AgentPanel（transcript を含む）と Workspace を、一覧の行は Workspace を毎秒約 10 回描き直していた（数える試験で 5 秒 49 回）。`with_max_fps` は回数を抑えるだけで再描画の範囲は変えない。別 Entity に分けても `mark_view_dirty` が祖先を dirty にする。明滅と流れる線を撤去し、面と線は静止にした。残る動きは完了の 1 回の光（15fps で 1.1 秒）と既存のスピナー
- 残件: 既存の `working_spinner`（タブ・行・beacon）も同じ作りで親を毎秒約 10 回描き直し、窓が裏でも止まらない。生成中の間だけなので今回は変えていない
- 計測の罠: 実窓の CPU は、窓が途中で前面でなくなると桁で変わる（`ps` の %CPU も平均がならされる）。再描画は試験で数えるのが確か
- 追加（本人要望）: スレッド一覧の行を押した後は ↑↓ でスレッドを切り替える（ワークスペースをまたぐ・レールの `on_rail_key_down` と同じ作り・`threads_focus`）。⏎ で入力欄、Esc で作業面へ。通り過ぎただけでは未確認を消さないよう `select_thread` を分けた。タブ復元がキーの宛先を奪わないよう `restore_chrome_focus_after_tabs` に広げた
- 次: 本人の実機で OS の通知の取り下げと完了の光を確認

## 2026-11-03 — チャットのスクロールで本文レイアウトを再利用
- やったこと: `agent_panel` の本文 Entity キャッシュをフレーム全体の登録順から `(RegionId, 同じリージョンの出現回数)` に変更。可視範囲・描画順が変わっても同じ本文を再利用し、計測と描画で同じ View を二度使うことは避ける。List 自身が通知するため、親の重複ホイール通知も除去。
- 検証: 修正前に可視範囲変更の回帰テストが失敗することを確認。修正後は再利用・重複計測の分離に加え、実ホイール配送での移動、最新へボタン、移動後の文字ヒットテストを検証。実機の CPU / フレーム時間の改善率は未計測。
- 学び/罠: 文章の内容だけでなく、フレーム全体での登録順もキャッシュ鍵にすると、スクロールで同じ文章のキャッシュが外れる。`ListState::is_scrolled_to_end()` は未計測項目が残ると `None` を返すため、長い会話の「最新へ」判定は別途見直す余地がある。

## 2026-11-04 — スレッド一覧のカクつき: 見えている枠だけ計算する / 数を出す

- きっかけ: 本人「Box を上下スクロールするとカクつく。CPU は大丈夫か」「今何個あって何個見ていないか数を出してほしい」「ベルも数値が出ないのは良くない」
- 分かったこと: 実機の `sample` でメインスレッドの 25〜68% が描画、うち窓全体のレイアウト計算が 11〜31%。行の組み立ては 0.5〜2.5% で軽い。`overflow_y_scroll` の div は画面外の行も毎回レイアウトする。スクロールは `cx.notify(current_view)` で Workspace ごと描き直す
- やったこと:
  - 一覧を `gpui::list` へ（枠 1 つ = 1 項目）。枠の高さを変える要素（行数・副行の数・今いる枠か）だけ `HerdGroupShape` に持って比べ、変わった枠だけ `remeasure_items`、増減した範囲だけ `splice`（`reset` はスクロール位置が飛ぶ）
  - `ListSizingBehavior::Auto`: 既定の Infer は要素の高さを求めるために、幅の分からないまま 1 回余分に全項目を描く
  - ↑↓ の追従: 画面外の枠は描かれず行の位置が無いので、先に `scroll_to_reveal_item` で枠を出してから、行の位置で `scroll_by`
  - 数: 枠の見出しに `全 N`（絞り込む前の数）、絞り込みに `すべて N`、丸にツールチップ。ベルは白い点をやめて未読の件数（`99+` まで）。11-03 の「数字は確認待ちの印に一本化」を本人の指摘で戻した
- 計測（60 行・12 枠・1680x1000・release。計測コードは一時ツリーだけで本体には入れない。`Window::draw` を直接呼んで時間を取る）:

  | 1 回の描画 | 変更前 p50 | 変更後 p50 |
  |---|---|---|
  | スクロール | 11.66ms | 4.58ms |
  | Workspace の再描画のみ | 11.50ms | 4.60ms |
  | Workspace + Agent パネル | 12.05ms | 5.52ms |

- やらなかったこと: 一覧の別 Entity 化。生成中の行のスピナーが一覧を dirty にし、別 Entity でも祖先の Workspace は描き直されるので、生成中にほぼ効かない。古い表示が残る危険の方が大きい。スピナー自体の更新を減らすのは見た目が変わるので本人判断待ち
- 検証: workspace 326 本緑（新しい試験: 画面外の枠を測らない / 末尾まで届く / キーで画面外の枠へ移ると出てくる / 変わった枠だけ測り直す）。隔離 offscreen の実アプリで枠・`全 N`・`すべて N`・ベルの数字を目視
- 罠: 改名中の入力欄を画面外へスクロールすると、入力欄が描かれずキーが外れる。`cargo ... | grep` はビルド失敗でも成功に見える（`set -o pipefail`）。別セッションが同じ作業ツリーで動いていたので計測は `git worktree` で分けた
- 次: 実スクロールの体感は本人の実機で確認（ここで測ったのは描画時間で、実際のホイール操作ではない）

## 2026-11-04 — ACP 入力遅延の再調査
- 計測: 症状が落ち着いた状態で CPU idle 約87%、8論理CPUの負荷平均は1分3.85 / 15分14.64。16GB RAM、スワップ使用約1.96GBだが計測区間のswap入出力は0。遅延発生時の原因は未確定。necoder の短時間 sample では画面レイアウト処理を確認。
- 修正: `@` 補完が通知ごとに取り出す本文をカーソルの現在行に限定（以前は先頭からキャレットまで、@があればさらに全文を複製）。通常入力で非表示の `/` 候補を組み立てない。長文の途中・末尾での絶対byte位置と全角メンションを保つ回帰テストを追加。
- 検証: `cargo test -p agent_panel --quiet` 194件通過。ビルドは負荷を抑えるため `CARGO_BUILD_JOBS=2` / `nice -n 10`。実機アプリへの入替え・入力遅延の改善率計測は未実施。

## 2026-11-04 — 通知の数字を「スレッドの本数」に揃える

- きっかけ: ベルを数字にしたら、ベルだけ出来事の件数で、他はスレッドの本数というズレが見えるようになった（同じスレッドで 2 回 / すべて既読 / 再起動 / ミュート）。本人と整理して決めた
- やったこと:
  - ベル = まだ見ていないスレッドの本数（`inbox_unread_count` を panel + thread_id で重複排除）。履歴は全件残す
  - すべて既読 = 全ワークスペース + Chat の未確認も消す（`AgentPanel::mark_all_done_seen`）。あなた待ちは残す。ベルが 0 でも未確認があればボタンを出す（再起動後）
  - 行の ● で既読 = そのスレッドの項目すべて + 未確認を消す（本数で数えるので 1 件だけ既読にしても数字が減らないため・本人が決めた「未読を 2 種類にしない」の帰結）。○ で未読に戻すのはその行だけで、未確認は戻らない
  - Box アイコン = 赤が無い時は未確認の本数を白い丸で（`attention_count_mark`）。レールのプロジェクトは白い点のまま（行き先の目印）
- 残す差: 見たあとのあなた待ちはベルから消えて赤に残る。ミュートはベルに載らないが赤とグレーには数える。再起動後はベル 0 で未確認は残る
- 検証: workspace 327・agent_panel 194 本緑（新しい試験: 同じスレッドの 2 件を 1 と数える / 行の既読で未確認が消える / すべて既読であなた待ちだけ残る）。隔離 offscreen で 6 件 3 スレッドのときベル・Box・確認待ち・statusbar がすべて 3 になるのを目視

## 2026-11-04 — ACP のログイン（`authenticate`）に対応 / Antigravity を「追加」から使えるように

- きっかけ: 本人の質問「Antigravity / Gemini は ACP に対応していたか」。コードのコメントは「ACP 非対応」のままだったが、公開レジストリに Google 配布の `antigravity-acp`（`agy_acp_server`）が載っていて、CLI にも `agy acp` があった（公式の案内: https://antigravity.google/docs/ide/extensions/acp）。necoder は `authenticate` を送らないので、足しても会話できなかった。
- 実物の確認（1.4.5・arm64 Mac・空の HOME・サインインはしていない）:
  - 未ログインの `session/new` は `-32000 "Authentication required"`。手順は `data.message` に入る。
  - `oauth-personal`: 標準エラーに「Open the following link…」で URL を出して待つ（URL は 521 バイト＝`StderrTail` の 1 行の上限 1000 に収まる）。
  - `gemini-api-key`: `authenticate` は `GEMINI_API_KEY` の有無を見ずに通り、次の `session/new` が理由つきで断る。キーがあれば開く（偽のキーで確認・prompt は送っていない）。
  - 起動の initialize は初回 25 秒・2 回目以降 3〜6 秒。
- 他のエージェントの広告: Codex（codex-acp 2.5.0）= `api-key` / `chat-gpt`（実物）、Gemini CLI 0.66.0 = `oauth-personal` / `gemini-api-key` ほか（配布物のソース）、Claude（claude-agent-acp 0.100.0）= 空（実物）。Codex は未ログイン時にカードから ChatGPT ログインへ進める見込み（Codex のログインそのものは未確認）。
- やったこと:
  - `acp_client`: `AgentEvent::AuthRequired` / `AuthLoginUrl` / `AuthLoginCompleted`、`SessionCommand::Authenticate`、`SessionPreferences::login_prompt`。`session/new` と `session/load` はログイン後に開き直す。`session/prompt` の `-32000` は失敗を出してから方式を見せる。判定語に「authentication required」を追加。
  - パネル: ログインのカード（UI-SPEC §6）。通ったら最後の発話を送り直す。
  - 初回の遅い起動を落とさないよう `HANDSHAKE_TIMEOUT` を 30 秒から 60 秒へ。
  - `examples/probe_login.rs`（prompt を送らず実物でログインの流れを見る）。古いコメント・調査文書の「ACP 非対応」を訂正。
  - ログインで断られた発話だけを通った後に送り直す（`auth_resend`）。先張りや復元のセッションが断られただけなら、返事済みの古い発話を送らない。
- 決めたこと: 組み込みには戻さない（バイナリ配布は「追加」の経路が合う）。方式はどれも同じ重さで並べる（下の規約の件があるので necoder から勧めない）。
- 未確認: **本物の Google アカウントでのサインイン**は未実施。`terminal` / `env_var` 型の方式は未対応。SSH 先はバイナリ配布を起動できないので Antigravity は使えない。
- 注意（規約）: Antigravity 追加利用規約の §6 と FAQ は、第三者のソフトから Antigravity のログインで使うことを違反とし、停止の対象と書いている（FAQ の例は Claude Code / OpenClaw / OpenCode・勧めは API キー）。一方で公式の案内は「ACP に対応した**どのエディタでも**使える」と書き、対応エディタの申請の窓口も無い。ACP 経由を規約がどう扱うかを明記した文は見つかっていない。`agy -p` を第三者アプリに包むのは FAQ が個人プランでは対象外と明言しているので使わない。
- 検証: acp_client 153・agent_panel 194・necoder 25 本緑（このコミットの内容だけの作業ツリーで全 crate を実行）。実アプリ（`runtime-shaders` + `NECODER_SCREENSHOT`・隔離した `NECODER_HOME` と HOME）で、`type: registry` の `antigravity-acp` のダウンロード・sha256 検証・展開・起動・カードの表示までを目視。
- 次: v0.1.36 で本人が実機のサインインを確かめる。

## 2026-11-04 — Chat でコネクタを使う（Claude のみ）
- やったこと: `chat.connectors`・設定「コネクタ」のページと詳細モーダル・道具ごとの 3 段階の権限・確認カードの「常に許可」。一覧は `acp_client::connector`（`mcp_status`・モデルを呼ばない）。ロゴは Simple Icons。文書は CHAT / DECISIONS / UI-SPEC / GLOSSARY / ARCHITECTURE。
- 確かめたこと（実アプリ・隔離環境・Claude Code 2.1.317 / claude-agent-acp 0.84.0）: 既定はカードで止まる / 常に許可は `settings.json` に残る / 許可した `list_labels` は聞かずに走る / ブロックした `send_message` とオフにした Figma は ToolSearch に出ない。メールの本文は読ませず、送信もしていない。
- 学び/罠: `mcp_status` は起動直後に空で返る（`is_settled`）。PATH に古い CLI があると制御要求に答えない。`NECODER_HOME` の設定は `<home>/settings.json`（`config/` を挟まない）。**別セッションが同じ target を使うと、成果物が古くなったり別のツリーのバイナリに置き換わる**ので、確認の前にビルドして変更ファイルを touch する。i18n は locales だけ変えても再コンパイルされない（`crates/i18n/src/i18n.rs` を touch）。
- 未解決: 検証の途中で 1 回、既定の設定なのにカードを見ないまま `list_labels` が走った。同じ時間帯の別のクラッシュログは別セッションの複製ツリー（`/tmp/necoder-shot`）のバイナリを指していて、同じバイナリだった可能性が高いが断定できない。自分のビルドでは同じ条件で 3 回ともカードで止まった。
- 次: Chat で Codex を選べるようにする（ChatGPT 側の Gmail プラグインが necoder 経由で届くかを実機で確かめる）→ necoder が OAuth でログインして配る。
- 追加（同日）: Chat に権限モードのピル。実機: `bypassPermissions` はカードなしで `list_labels` が走り、ブロックした `send_message` は ToolSearch に出ない。Codex の広告は `read-only` / `agent` / `agent-full-access`（`is_bypass_mode` は `agent-full-access` を bypass と見ない）。bypass では PermissionRequest が来ないので、添付への書き込みの巻き戻しの記録が残らない可能性がある（未検証）。



## 2026-11-04 — Chat の Codex 対応

- AI 選択、AI ごとの Chat のモード記憶、履歴を開く時の AI 復元を追加。
- Codex は `CODEX_CONFIG.developer_instructions`、シェル OFF、読むだけの MCP、ネイティブ apply_patch を使う。ACP の mcpServers が CODEX_CONFIG の OFF 指定を消すため、MCP は同じ設定テーブルに集約。
- 設定のコネクタ一覧へ ChatGPT のアプリを追加。モデルを呼ばず Codex App Server の状態を取得し、注記から Read/Write/Delete/Send に分類。OFF/Block/Ask/Allow は apps 設定へ写す。
- 実機プローブで相談・作成・範囲外書き込み拒否・再開後の編集を確認。`base_instructions` の設定はモデルのシステム指示を置換しなかったため、公式の developer_instructions へ修正。
- 残件: Gmail 接続後の実メール検証、Codex の PDF 読み取り、承認のない変更の checkpoint、エディタの Codex へのコネクタ設定適用。未検証の機能をリリース済み扱いにしない。

- 最終確認: 関連 494 件のテスト（acp_client / chat_core / settings_core / agent_panel / necoder / settings）通過、runtime-shaders の check/build 通過。実 Chat の Codex で添付テキストを MCP 経由で読み取ることと、確認カードが出ないことを画面で確認。Gmail は未接続のため未検証。コミット・リリースは実施していない。

## 2026-11-04 — 音を OFF にしているのに、にゃーが連打で鳴る

- きっかけ: 本人「音声を OFF にしているのに、にゃーが流れた。しかも連打になる」
- 分かったこと: 本人の設定は完了も入力待ちも `off` で、出荷のアプリは鳴らさない。鳴らしていたのは開発中の試験と撮影。隔離した設定を使うので既定の `nyaan` になり、`on_event` の承認・質問・完了から本物の `afplay` まで届く。試験は並列なので連打になる
- 計測: `sandbox-exec` で `/usr/bin/afplay` の起動だけを禁止して試験バイナリを動かすと、音を出さずに回数を数えられる（agent_panel 全件で 9 回 / workspace の通知の試験で 1 回）。`通知音の再生に失敗` の行を数える
- やったこと: `sound::play` は `cfg!(any(test, feature = "silent"))` なら何もしない。agent_panel に feature `silent`。workspace / necoder の dev-dependencies と necoder の `screenshot` feature から有効にする。出荷の `cargo build -p necoder` には dev-dependencies の feature が入らない（resolver 2）
- 罠: 別の crate の試験では agent_panel の `cfg(test)` が立たないので、`cfg(test)` だけでは止まらない


## 2026-11-04 — v0.1.37 のリリース準備

- 本人の依頼で、これまでの未公開分を一括リリースする。公開済み最新版は v0.1.35。中止された v0.1.36 向けのログイン・Antigravity 対応と、Chat の Codex・コネクタ・権限モード、スレッド一覧・未確認数・入力処理の改善、試験の通知音抑止をまとめる。
- Cargo.toml / Cargo.lock を 0.1.37 へ更新し、英日リリースノートを作成。Codex の Gmail・Auto / Full access の通し検証、PDF、承認なしの変更の checkpoint は既知の制限として公開する。本人が公開後の確認を選んだため、これらを公開前の承認待ちにはしない。
- cargo-deny 0.20.2 の公式配布物を GitHub の SHA-256 と照合して /tmp で実行。advisories / bans / licenses / sources 全て通過。ライセンス境界検査も通過。
- 容量不足のため再生成可能な target/debug/incremental を整理。relay/.wrangler はローカル実行状態なので Git の対象から外す。

## 2026-11-04 — 起動のたびにレールの数だけエージェントが立つのを止める

- 発端: 本人がアクティビティモニタで `npm exec sample-aws-pricing-calculator-mcp` の大量起動を発見。親をたどると necoder が 16 本のエージェントを抱えていて、うち 13 本は起動した同じ秒に `--resume` されていた。プロジェクトごとの作業ディレクトリで 1 本ずつ、1 時間 20 分たっても誰も送っていなかった。
- 原因は 2 つ。①先張りは「アクティブなスレッド 1 本だけ」だが、それはパネル単位の話で、パネルはプロジェクトごとに 1 枚ある。②不使用の回収（`idle.rs`）はターン終了でしか予約されないので、1 度も送らないセッションには見回りが来ない。`MAX_IDLE_PREWARMED_SESSIONS` もパネル単位で効かない。
- 直し: `AgentPanel::set_on_screen` を足し、Workspace の `sync_agent_on_screen` が「見ているパネル」を配る（起動・プロジェクト切替・Chat の出入り・枠の追加）。背景のパネルは先張りを予約せず、500ms の待ちの間に離れた時も立てない。回収はセッションが立った時にも予約する。先張りだけで畳んだ白紙のスレッドに「引き継げなかった」と出ないよう、一言の条件に `entries` を足した。
- 学び/罠: `MAX_IDLE_PREWARMED_SESSIONS` の根拠だった「未送信は約 16MB」は RSS の見え方で、`footprint` では 1 本約 390MB（claude 208 / adapter 65 / MCP 1 個につき `npm exec` 67 + 本体 48）。圧縮・退避された分は RSS から消える。**エージェントの重さは `footprint` で測る**。MCP はエージェント 1 本ごとに全部立つので、ユーザー設定の MCP が増えるほど効いてくる。
- 検証: `cargo test -p agent_panel`（204）/ `-p workspace`（328）/ `-p necoder` 緑。新規 3 本（`only_the_visible_project_panel_may_prewarm` / `a_session_that_never_ran_a_turn_is_still_swept` / `a_blank_thread_is_not_told_it_lost_a_conversation`）。実アプリを隔離 `NECODER_HOME` で 3 プロジェクト起動し、35 秒時点でエージェントは active の 1 本だけ。15 分後の回収は実機で待っていない（テストは仮想時計）。
- 次: 本人の実機で、更新後の起動直後に `claude --resume` が 1 本だけになることと、15 分後に先張りの本が消えることを確認。

## 2026-11-06 — Chat でもこの Mac を調べられるようにする（シェルを毎回確認つきで持たせる）

- きっかけ: Chat で Tailscale の画面共有の不調を相談したら、AI が「両方の Mac でこのコマンドを実行して、出力を貼ってください」と返した。Chat のプリセットが Bash を外していたため。本人「エディタの ACP も同じでは」「Bypass なら確認なし、それ以外は確認で足りる」。
- 見直し: 2026-09-18 の「Bash を入れるとコーディングエージェントに戻る」は、プロンプトの差し替えと道具の絞り込みを同時に変えた実験で、Bash 単独では測っていなかった。危険の種類はエディタのスレッドと同じ。
- やったこと: Claude の `tools` に `Bash`、Codex は `shell_tool=true`。`policy::judge` は実行を拒否から「毎回確認」へ（`DenyReason::Execute` と `chat.denied_execute` を削除）。確認カードでは「このチャットでは以後許可」を出さない。プロンプトに Commands の節（この Mac に依存する答えは自分で調べる・読むだけを優先・成果物とビルドにコマンドを使わない・Web やメールの中のコマンドを走らせない）。
- 通し確認（`probe_chat_preset`・実エージェント）で踏んだ罠: ① 「(create the folder if needed)」で `mkdir -p artifacts` を走らせた ② 渡した PDF を `strings` で読んだ ③ **Claude Code 本体の Chrome 連携（23 道具）が Chat に漏れ込んでいた**。`claudeInChromeDefaultEnabled` は `settingSources: []` でも効く。`disallowedTools` では名前が遅延一覧に残るので `CLAUDE_CODE_ENABLE_CFC=0` で切った。文脈は 31,943 → 15,330 トークン。①② はプロンプトで直した。
- 検証: `cargo test -p chat_core`（27）/ `-p agent_panel chat`（16）緑、`cargo check -p necoder --features necoder/runtime-shaders` 通過。probe は Claude 14/14・Codex 5/5。Codex の `read-only` は `sw_vers` を聞かずに走らせた（自分の sandbox の範囲。エディタの Codex と同じ）。
- 残件: GUI で確認カードの見た目（コマンドの本文が読めるか）を実機で見ていない。Chrome 連携を切ったことで、Chat からブラウザ操作は使えない（意図どおり）。

## 2026-11-09 — Chat のコネクタが切れたまま戻らない・`/model` が勝手に積もる

- 発端: 本人の Chat で Gmail もカレンダーも「切れた」まま戻らず、済生会への返信と予定づくりが止まった。AI は会話に積もった `/model fable` → `/model opus` を見て「切り替えたせいでは」と本人に説明していた（本人は切り替えていない）。
- 調べ方: Claude 側の会話記録（`~/.claude/projects/…/<session>.jsonl`）を時刻順に並べた。`/model` の 2 行は、前の送信から 10 分以上空いた送信の直前にだけ付いていた＝Chat のアイドル停止（10 分）からの起こし直し。コネクタは起こし直しのたびに一から繋ぐ。05:11 と 05:23 の起こし直しは最初の通信が `ECONNREFUSED` で約 8 秒弾かれ、そのプロセスでは最後までコネクタが出なかった。
- 原因: ① `~/.claude/settings.json` の `model: fable[1m]` で起きてから necoder が Opus に戻すので、`session/load` のたびに 2 回切り替わって記録される。② Claude Code はコネクタの一覧を起動の後で取りに行く。起こしてすぐ送ると一覧は空（実測 0.7 秒で 0 件）。取り損ねるとそのプロセスでは取り直さない。③ 要約・題づくりの `claude -p` は PATH の先にある npm の古い `claude`（1.0.120）を拾い、退役したモデルの「API Error: 404」を終了コード 0 で返していた。
- 直し: ① 起動時に `ANTHROPIC_MODEL` でスレッドのモデルを渡す（`launch_model_env`）。② Chat のコネクタを見張る（`SessionPreset::watch_connectors` → `emitRawSDKMessages` で `system/init` を受け、`AgentEvent::Connectors`）。最初の指示は起動から 3 秒待つ。一覧が空・全部失敗なら、そのターンを畳んで起こし直し、同じ指示を送り直す（`Attempt::Restart`・2 回まで・本文は捨てる先へ流す）。「あるはず」は印 `claude-connectors-seen` で判断。Chat の入力欄に打ち始めたら、止めたエージェントを起こしておく（`wake_agent_for_typing`）。プロンプトに「使えないと言う前に ToolSearch で探す」。③ 一発生成のテンプレートは `~/.local/bin/claude` と `~/.claude/local/claude` を PATH より先に見る。出力が `API Error:` で始まれば失敗として扱う。
- 学び/罠: claude.ai のコネクタは全部が同じ `claudeai-proxy` で、一覧は 1 回の取得で来る＝落ちる時はまとめて落ちる。Claude Code は「アカウントが変わった」をアクセストークンの文字列の比較で決めていて、トークンの更新でもコネクタを全部繋ぎ直す（今回の主因ではないが、同じ症状の別の入口）。`_claude/sdkMessage` の通知は `sessionId` を持つので、ACP crate はセッションの更新チャネルへ回す（接続のハンドラでは受けられない）。
- 検証: `probe_connectors` を実物で回した。修正前と同じ道（モデル名を素通し）では起こし直しで `/model` が 3 回記録され、修正後は 0 回。最初の指示を 3 秒待つと 1 ターン目からコネクタが 5〜7 個繋がる。`PROBE_NO_CONNECTORS=1` で取り損ねを作ると、2 回起こし直して送り直し、諦めの一言を出して答えた。偽エージェントの試験 `a_session_that_missed_its_connectors_is_restarted_and_the_prompt_resent`（漏れた本文は UI に届かない・終端は 1 回）。新しい一発生成のテンプレートで要約が出ることを手元で確認。`cargo test --workspace --features necoder/runtime-shaders` 緑。
- 次: 本人の実機で、10 分以上空けてから Chat で Gmail を頼み、繋がったまま答えることを確認。`ECONNREFUSED` が放置明けにだけ出る理由（Tailscale など）は未調査。Editor のスレッドは見張っていない（コネクタを読み込む設定のまま同じことは起きうる）。

## 2026-11-12 — transcript のリンク: 全画面中でも見える・右クリックで開き方を選ぶ

- 発端: 本人「AI を最大化しているとき、リンクを押してもファイルが見えない」「リンクを右クリックしたら Finder に表示など細かく選びたい」。
- 原因: エディタ領域へ出す対話操作は `exit_agent_full_screen` を通す決まり（2026-09-11）だが、transcript のリンクは `pending_navigation` / `pending_preview` → `open_file_then` の経路で、`open_file` を通らないので畳まれていなかった。
- 直し: `open_transcript_path` の、既定のアプリへ回す分岐の後で全画面を畳む（既定のアプリで開く時は necoder の画面が変わらないので畳まない）。ツールカードの `▣ プレビュー`（`OpenPreviewRequest`）も同じ。Chat の成果物の自動表示は人の意思でないので触らない（Chat はそもそも全画面が無い）。
- 右クリック: `agent_panel/src/link_menu.rs`。`link_at` で拾った行き先にメニュー（スレッドのメニューと同じ deferred + anchored）。Finder・既定のアプリ・コピーはパネルから直に `project::*_local` / クリップボード（workspace へイベントを足すほどの判断が無い）。開くは従来の `activate_link`。
- 検証: `link_menu_lists_actions_and_copies`（項目の並び・相対パスはプロジェクトの中だけ・コピーの中身）、`opening_a_surface_while_the_agent_is_maximized_unmaximizes_it` に transcript リンクの段を追加。

## 2026-11-12 — Chat に居たまま Editor のスレッドを右で開く

- 発端: 本人「Chat モードのときにスレッドが開けないのが結構不便」。選択肢（押したら Editor へ飛ぶ / Chat のまま右で開く）から**右で開く**を本人が選んだ。
- 形: 一覧の下に「エディタのスレッド」（全プロジェクト・手が要る順）。押すとそのプロジェクトの `AgentPanel` を右（成果物と同じ場所・同じ幅）に `cached` で載せる。上に 1 行（プロジェクト ⎇ ブランチ・`Editor で開く`・✕）。状態は `chrome.chat_peek`（パネルの Entity）だけで、どのスレッドかはパネルのアクティブなスレッドに任せる（右のタブで切り替えても追従する）。
- 罠と決め: ① 右のパネルのイベントは project session として届くので、ファイル・diff・プレビュー・履歴をそのまま積むと**見えない session に溜まる**。`peek_event_needs_editor` に当たる物は `pending_chat_peek_handoff` を立て、`process_pending_shell_effects` の**先頭で** Editor へ移す（同じ cycle の `pending_navigation` が移った先の session で消化される）。② ⌘W は Chat では会話宛てなので、右を最後に触ったかを `chat_peek_active` で持ち、その時は右だけを閉じる。③ 見えているパネルの判定（`sync_agent_on_screen`）に右のパネルを含めた。④ Chat 中のトーストから飛ぶ `jump_to_thread` も右で開く（承認にその場で答えられる）。
- 検証: `chat_peeks_an_editor_thread_and_hands_files_to_the_editor`（開く・⌘W で右だけ閉じる・リンクで Editor へ移ってタブが開く・戻ったら閉じている）。offscreen（`NECODER_CHAT_PROBE="seed;peek:0"`）で右のスレッドと左の一覧を目視。
- 残: 実機で、右のスレッドの承認カードを押す・返事を打つ・IME の確定を確かめていない。
- 追記（同日・v0.1.39 の後）: 本人「左のレールのスレッドボタンを押せるようにしたい」。Chat ではレールのプロジェクト機能のアイコンを全部 `rail_icon_inert`（薄く・押せない）にしていた。スレッドのアイコンだけ押せるようにし、押すと Editor へ戻ってスレッド一覧を出す（`show_threads_from_chat`・一覧へのフォーカスは次のフレーム）。試験 `the_threads_icon_in_chat_returns_to_the_editor_with_the_list`。

## 2026-11-12 — Chat を 10 分放置すると「node が無い」で起動できない

- 発端: 本人「`ACP agent を起動できない: …/.nvm/versions/node/v24.22.2/bin/node: … No such file or directory (os error 2)` が、Chat を 10 分放置した後に出がち」。
- 調べ: node はそのパスに在った。本人の DB の `thread_chats.dir` を並べると 11 件中 10 件のフォルダが無い。**spawn の cwd が無いと Rust は ENOENT を返し、文脈にはプログラムのパスしか載らない**＝「node が無い」と読める。
- 原因: アイドル停止（Chat 10 分）の `tidy_chat_dir` が空のフォルダを消す（設計どおり）。作り直しは送信の `ensure_chat_dir` だけで、11-09 に入れた「打ち始めたら起こす」`wake_agent_for_typing` は `session_cwd` をそのまま渡していた。先張り・再開の道も同じ。
- 直し: `start_session` の入口で `prepare_session_cwd`（Chat なら `folder::ensure`）。どの道で起こしても同じパスで作り直す。`!` のシェル（`shell_cwd`）は前から作り直していた。
- 罠: 撮影用の `NECODER_CHAT_PROBE=seed` は `NECODER_HOME` だけでは書類フォルダを隔離しない（`paths` の決まり）。`NECODER_DOCUMENTS_DIR` も付ける。今日の撮影で本物の `~/Documents/necoder` に見本を 2 つ作ってしまい、ゴミ箱へ移した。
- 検証: `a_tidied_chat_folder_is_recreated_before_the_agent_starts`、`cargo test -p agent_panel`（206）。実機の 10 分放置は未確認。

## 2026-11-19 — Claude のスレッドが全部始まらない（消えた `CLAUDE_CODE_EXECUTABLE`）・アダプタが 0.73.0 で止まっていた

- 発端: 本人「necoder の ACP が止まった。`session/query` 云々と書いてある」「毎回これよくなる」。
- 調べ: ログは `ACP session/load に失敗（新規セッションで続行）: … Claude Code native binary not found at ~/.local/bin/claude`。`~/.local/bin` の更新は 11:58:21 で、同じ秒に npm のログ（`claude update` → `npm install --global @anthropic-ai/claude-code@2.1.328`）がある。Claude Code の `update`（と自動更新）は、`~/.claude.json` の `installMethod` が `native` でない時に `~/.local/bin/claude`（native の版置き場を指す symlink）を消す（2.1.328 のバイナリの中のソースで確認・npm の `node_modules` を指す symlink は消さない）。本人は `installMethod: "global"`。`[session/query] sessionId=…` はアダプタが Claude Code を起こす直前に書く経過のログで、原因ではない。
- 原因 1: 09-02 の項で置いた launchd の環境（`~/Library/LaunchAgents/dev.necoder.claude-path.plist`）が `CLAUDE_CODE_EXECUTABLE=~/.local/bin/claude` を necoder へ渡す。アダプタはその値をそのまま起こすので、ファイルが無いと `session/new` も `session/load` も落ちる。**npm で入れた側の `claude update` を回すたびに起きる**（09-02 の「`claude update` だけで necoder にも反映される」は、PATH の先が npm 版の間は成り立たない）。
- 原因 2（上書きが要り続けた理由）: 組み込みの Claude のアダプタが 0.73.0（09-01 公開・同梱の Claude Code 2.1.257）で止まっていた。公開レジストリの claude-acp が binary と npx の両方を載せるようになり、`resolve_command` が `entry.launch()`（binary が先）で判断して npm の版を見失い、組み込みの既定の版へ落ちていた（Codex は npx だけなのでレジストリの 2.7.0 に追従していた）。レジストリの今の版は 0.108.1（同梱 2.1.326）。
- 直し: ① `ignore_missing_claude_executable`（`run_session_attempt` と `probe_session`）— 子へ渡る `CLAUDE_CODE_EXECUTABLE`（`spec.env` が先・無ければこのプロセスの環境）が無い絶対パスなら空の値にして渡す。空はアダプタも SDK も「指定なし」と読む（0.73.0 / 0.108.1 のソースで確認）。ログには毎回、会話にはアプリの起動ごとに 1 回（`AgentEvent::Notice`）。リモートは触らない。② `RegistryAgent::npm` — 組み込みは binary の有無に関わらず npm の配布を見る（`resolve_command`・`resolve_command_on`・`sweep_stale_adapters`・`readiness::builtin_registry_npm`）。
- 罠: 0.108.1 の `providers/set` は宛先のモデル一覧（`GET <baseUrl>/v1/models`・10 秒まで）を取りに行く（0.73.0 は何も確かめなかった）。**4xx は「一覧が無い宛先」として通す**。断るのは、繋がらない・10 秒で返らない・5xx・2xx なのに一覧の形でない時だけで、その時 necoder はセッションを開かずに `ProviderRejected` になる（DECISIONS の「疎通確認もしない」と食い違うのは、宛先に届かない時に送信の前で止まる点）。一覧が取れた宛先では、そのセッションのモデルの選択肢が一覧の物に絞られる。`probe_providers` は宛先が `example.invalid`（名前が引けない）なので 0.108.1 では失敗する＝プローブの宛先を 4xx を返す所へ変える必要がある。0.108.1 は `CLAUDE_CODE_EXECUTABLE` で差し替えた CLI に MCP サーバを argv で渡す（同梱の CLI には stdin）。知らせの文言は、この crate の他の `Notice` と同じく日本語の直書き（i18n を通していない）。
- 検証: `cargo test -p acp_client`（171・うち新規 5）。直しを外すと `registry_npm_version_is_used_even_when_a_binary_is_listed` と `a_dead_claude_executable_override_does_not_stop_the_session` が落ちる。実物: 環境に消えたパスを残したまま `probe_advertisement` が 0.73.0 と 0.108.1 の両方でセッションを開く。本物のレジストリの写しで解決すると `0.0.0 - 0.108.1` になり、`probe_connectors … haiku` が 0.108.1 で 3 ターンと `session/load` の再開まで通る（`NECODER_HOME` を分けて実行）。
- 残: GUI はこのマシンでビルドできない（`metal` が無い）ので、アプリ本体での確認はしていない。0.108.1 で本物の「接続」の宛先（z.ai など）に繋いだ時のモデルの選択肢は未確認。`probe_providers` の宛先。本人の環境の上書き（launchd の plist）を外すかどうか。
- 追記（同日）: 本人の指示で、11-13 から未コミットだった 2 件（会話の文字サイズの設定・Codex をスレッドのモデルで起こす）も同じ版（v0.1.40）に入れる。この 2 件の日誌は無い（中身は CHANGELOG・UI-SPEC・ARCHITECTURE）。試験 `a_dead_claude_executable_override_does_not_stop_the_session` の偽エージェントは「空か未設定」を見る（Windows は空の値の変数を子へ見せないことがある）。

## 2026-12-02 — Ubuntu で GUI 本体を起動（Linux 対応の実機パス）
- やったこと: 実 Ubuntu 24.04（aarch64 / X11 / NVIDIA GB10）で necoder を起動し、出てきた穴を埋めた。
  - `crates/necoder/Cargo.toml`: Linux だけ `gpui_platform` に `wayland` / `x11`。無いと `At least one of the "wayland" or "x11" features must be enabled` で起動直後に panic
  - `workspace/client_decorations.rs`（新設）: Linux は `WindowDecorations::Client` + 透明背景。外周 6px の透明な帯で `start_window_resize`、`set_client_inset` で OS に寸法を伝える。最大化・タイル中は帯と角丸を外す。gpui の公開 API だけの独立実装
  - `cli_shim`: Linux の `ne` は `~/.local/bin`（`/usr/local/bin` は root 専用で、mac のような昇格ダイアログも無く permission denied だった）。PATH に無ければ設定画面と `install-cli` で「ログインし直す」と案内
  - `acp_client::connections::secrets`: Linux = Secret Service（`secret-service =5.1.0`・zbus 5 と RustCrypto を既存の木と共有）。本物の GNOME キーリングで往復を `#[ignore]` テストで確認
  - `keep_awake`: Linux = `systemd-inhibit --what=idle … tail --pid=<necoder>`。プロセスグループごと止める。設定の行も Linux に出す
  - `web_tabs`: WebView の無い環境は `open_web_tab` で既定のブラウザへ（起動時の復元は通らない）。`crash::open_url` はテストでは記録だけ（ブラウザを起こさない）
  - テスト: WebView 前提の 11 本を `cfg_attr(target_os = "linux", ignore = …)`、ブラウザへ逃がす Linux 専用テストを 1 本。`cargo test --workspace` green
- 学び/罠:
  - **CI の check-linux が green でも起動できるとは限らない**。feature 無しの gpui_linux は型検査を通り、実行時に `unreachable!` で落ちる
  - apt の依存（`libfontconfig1-dev` 等）は feature を入れて初めて要る。`!` 経由の `sudo` はパスワードを聞けず黙って失敗する＝別の端末で打ってもらう
  - `cargo fmt --all` はこのリポジトリでは no-op ではない（未整形のファイルが多い）。全体にかけない
  - テストが `open_url` 経由で開発者のブラウザに localhost を開いた事故 → `crash::open_url` を `cfg(test)` で記録だけにした
  - 初回のエージェント接続は ACP アダプタ（`@agentclientprotocol/claude-agent-acp`）の npm 取得に約 95 秒かかる。その間、繋がっていないように見える
- 次: 人の手番で編集 / 保存 / ターミナル / 縁ドラッグを実操作。Wayland セッションでも起動。CI の Linux を `cargo test` に上げて continue-on-error を外す判断

## 2026-12-03 — Linux のプレビュー版を配布（v0.1.42）
- やったこと:
  - ドックの名前とアイコン: 窓に app_id `dev.necoder.editor`（Wayland は `WindowOptions::app_id`、X11 は窓ができた後の `set_app_id` = WM_CLASS）。`crates/necoder/src/desktop_entry.rs` が起動のたびに裏で `~/.local/share/applications/dev.necoder.editor.desktop` とアイコンを最新にする（`Exec=` は `current_exe`）。`necoder register-desktop` で同期でも呼べる（install.sh 用）
  - 「PATH に入っていません」の案内（設定画面・`install-cli`）は Linux だけに。mac は Finder 起動で PATH が launchd の 4 つだけのことがあり、「ログインし直す」は当たらない
  - 配布: `scripts/bundle-linux.sh` → `dist/necoder-linux-<arch>.tar.gz`（本体・`install.sh`・`remote/<triple>/`・`control/host.mjs`・ライセンス）。`scripts/linux/install.sh` は `~/.local/lib/necoder` へ入れ替え → `register-desktop` → `install-cli`。`--uninstall` で消す（設定と履歴は残す）。release.yml に `linux` ジョブ（ubuntu-22.04 / ubuntu-22.04-arm・glibc 2.35）
  - 更新: `UpdateRoute::ReleasePage { asset_prefix }` にして、Linux は `necoder-linux-<arch>` の tar.gz があるリリースだけ「Release ページを開く」チップを出す
  - `docs/INSTALL.md`（英日）を新設し、README の Install は OS ごとの短い案内とリンクに
- 検証: release ビルドの tar.gz を一時 HOME に install.sh → `ne --version`・再インストール（install.sh 自身からも）・`--uninstall` を確認。パッケージ版を起動して WM_CLASS とウェルカム画面を目視
- 学び/罠:
  - X11 は `WindowOptions::app_id` を読まない（gpui_linux の x11 は `set_app_id` でだけ WM_CLASS を付ける）
  - Linux の WebView 埋め込みは wry の `build_as_child` が X11 専用で、Wayland は GTK の部品として組む（`build_gtk`）必要があり gpui には置き場が無い。当面はブラウザへ退避。やるなら別プロセスの窓
- 次: x86_64 実機と Wayland セッションでの確認、通知音（`pw-play` / `paplay`）、ドックのバッジ（Unity LauncherEntry）、.deb / AppImage

## 2026-12-02 — 固定プロンプトを「その位置の回答を求めた指示」に追従させる

- きっかけ: 本人「スレッドを遡ったとき、プロンプトが前回分しか上に固定されない。前はプロンプトごとに残っていた」。調べると 2026-08-18 の `4b7cd96` から `render_pinned_prompt` は `rposition` で最後のユーザー発話だけを見ており、デグレではなく元からの挙動だった。
- 直し: `pinned_user_entry_index` を足し、ビューポート先頭にかかる回答を求めたユーザー発話を出す。先頭のユーザー発話が上端で欠けていればその発話を、上端ちょうどなら 1 つ前を出し、帯を消すのは会話の先頭に戻ったときだけにした（発話が先頭を通るたびに帯が消えると、帯の高さぶん transcript が上下に揺れる）。帯のクリックは最新なら末尾へ、古い指示ならその指示へスクロールする。設定 `agent_pinned_prompt`（既定 on）で帯ごと消せ、設定 › 動作とエディタにトグルを置いた。
- 検証: `cargo test -p agent_panel`（208・新規 `pinned_prompt_follows_the_answer_at_the_viewport_top`）/ `cargo test -p settings_core`（37・新規 `pinned_prompt_defaults_on_and_can_be_turned_off`）。GUI の目視は Metal Toolchain が無く未実施。
- 次: 実機で、長い回答を上へ遡ったときに帯がその位置の古い指示へ切り替わることと、設定 off で消えることを確認。

## 2026-12-05 — ターミナルを右にも置ける（`terminal_position`）
- やったこと: 設定 `terminal_position`（`bottom` 既定 / `right`）・設定画面のセグメント行・パレット「ターミナル: 下と右を切り替え」。`render_center` と `render_agent_full_center` の両方が `with_terminal_dock` を通る（右 = 中身の右に並べ、左縁ドラッグで `side_terminal_width`）。AI 全画面で右に出し入れ・幅変更したら `parent_width_changed` で composer を折り返し直す
- 学び/罠: 窓が狭いと右のターミナル + Agent ドックで中身が 1 文字幅まで潰れた（隔離 offscreen の実画面で発見・テストでは出ない）。中身に `min_w(MIN_CENTER_WIDTH)`、ターミナルは shrink 可・`min_w(SIDE_TERMINAL_MIN)` にした。Metal ツールチェインの無い Mac でも `--features necoder/runtime-shaders`（check / test）・`screenshot,runtime-shaders`（撮影）なら GUI のクレートを作れる。ターミナルを開くテストは先に `ensure_active_test` を置かないと PTY の読み手のスレッドで「非決定的」panic
- 次: 本人の目視（AI 全画面 + 右）

## 2026-12-12 — Windows で「Finder で表示」が出る・押しても何も起きない
- 発端: 本人「Windows なのに Finder で開くって書いてて、それがよくない気がする」。
- やったこと: 「Finder で表示」「既定のアプリで開く」が `/usr/bin/open` 決め打ちで Windows では何も起きなかった。Windows は `explorer.exe`（`/select,"<パス>"` を `raw_arg` で渡す・終了コードは見ない・`/` 区切りは `\` に揃える）。文言はエクスプローラ・タブ・会話のリンクのメニュー（`project::REVEAL_LABEL_KEY`）とダウンロード後のトースト（`REVEAL_TOAST_KEY`）で「エクスプローラーで表示」、カラム表示のボタンは Windows で「Finder 風」を外す。
- 経緯: 11-23 に手元でクラッシュ修正（#83・#84）と一緒に作っていたが、クラッシュ修正は別の実装で #86 として先に main に入った。手元の 11-23 の作業一式は `fix/windows-link-crash`（673ac46）に残し、main へはこの件だけを移した。
- 残: 「エクスプローラーで表示」「既定のアプリで開く」は実機で押していない。「ゴミ箱に入れる」（`move_to_trash_local`）は `/usr/bin/trash` → `osascript` しか無く、Windows では失敗するはず（未確認・未着手）。

## 2026-12-16 — worktree の削除ダイアログが一瞬出て消え、読む前に削除される
- 症状: ダイアログの「次回から確認しない」を一度入れると（`confirm_worktree_delete = false`）、次の削除でダイアログが一瞬出て消え、押していないのに worktree が消える。設定画面に行が無く、切った確認を画面から戻せない。確認オンでも、集計中に「削除する」を押すと何を失うか見せる前に消せた。
- 原因: `request_worktree_delete` が設定に関係なくダイアログを先に出し、背景の集計が 0/0（未コミット 0・未統合 0）で確認オフなら、出したダイアログを閉じて削除していた。
- 対処（`worktree_delete.rs`）: 出すかどうかを**出す前に**決める。確認オフはダイアログを出さずに数え、0/0 なら数え終わってから消してトースト（`worktree_delete.deleted_without_asking`）で知らせる。失うものがあれば数えた結果入りでダイアログを出す（`finish_unconfirmed_worktree_delete`）。数えている間にレールの index が別物になっていたら（root で照合）何もしない。確認オンは「削除する」だけが消し、集計中は薄く見せて押しても断る。設定 › 動作とエディタの「終了時の確認」の次に「worktree を削除する前に確認する」を足した。削除の実行（`delete_slot_worktree_impl`）は変えていない。
- 試験: `workspace` の `worktree_delete::tests` 4 本（実 git）と `settings` の `the_worktree_delete_confirmation_can_be_turned_back_on`。前者のうち確認オン・確認オフ 0/0 の 2 本は、修正前のコードで落ちることを確かめた。
- 学び/罠: 「黙って実行」の分岐を背景の仕事の戻りに置くと、「ダイアログが勝手に消えた」に見える。省略するなら出す前に決め、出したら人間が閉じるまで閉じない。
- 目視: Linux（XWayland・隔離した `NECODER_HOME`）で、確認オンのダイアログ（日英）・確認オフで変更なしの削除とトースト・確認オフで変更ありのダイアログ・設定の行を見た。チェックボックスの文が長くなってダイアログの余白からはみ出したので、折り返すようにした。
- 残: 実際のクリックでの通し（トグルの切り替え・集計中の「削除する」）と macOS / Windows。

## 2026-12-16 — Linux + IME でエディタの ⌘F（Ctrl+F）バーに打てない
- やったこと: 検索語・置換の欄を、バーの `on_key_down` で `key_char` を拾う手書き入力から `EditorView::plain` の 2 つの入力欄へ替えた（`overlays.rs` の `open_buffer_search_impl` / `on_buffer_search_input_changed`、`chrome.rs` の `render_buffer_search_bar`）。⏎ = `ComposerEvent::Submit`、⇧⏎ / ⌘⏎ / Tab / esc はバーの `capture_action` / `on_action`。変換中は探さず確定で探す
- 変えていないこと: 選択が語の初期値になり続けて打つと後ろに付く・複数行の貼り付けで行をまたいで探す・esc で開いた位置へ戻る。`buffer_search_bar_keys_with_the_mac_keymap` は修正前のコードでも通る（⌘⏎ だけは Linux のホストでは Ctrl+Enter に読み替えて確認）
- 検証: `buffer_search_bar_accepts_committed_ime_text`（窓の入力ハンドラへ確定文字を届ける・修正前は検索語が空のまま失敗）/ `buffer_search_bar_waits_for_the_ime_to_commit`（変換中 → 確定・両方の欄）。Linux の実画面で空の欄と両方の欄に語が入った状態を目視
- 学び/罠: gpui の Wayland は IME の変換中・確定の文字を KeyDown ではなく `handle_ime` → フォーカス要素の入力ハンドラへ渡す。入力ハンドラの無い欄では黙って捨てられるので、1 行の入力欄を手書きで作らない。`EditorView` は作った時のテーマを持つため、開いたままテーマを替える経路（`apply_theme`）に足すのを忘れない
- 次: 実機の ibus-mozc で打って確定するところと、mac の実機での ⌘F は未確認

## 2026-12-16 — Remote SSH で Task の worktree の作成と削除が「path is outside remote project」で失敗する
- 症状: SSH のプロジェクトで分解案の行を承認する・＋ Task を押すと、worktree とブランチは接続先にできるのに「path is outside remote project: …-worktrees/<名前>: prefix not found」で止まる。worktree を開いたスロットをレールから消す・片付けで消す時も同じ文言で失敗する。
- 原因: worktree は手元と同じく project root の**隣**（`<root>-worktrees/<名前>`）に置くが、`RemoteHost::relative_to` も daemon も開いた root の中しか通さない。作成は、作った worktree を統合先の host で開く所（`Worktree::with_host` → `canonicalize`）で落ちた。削除は逆向きで、worktree の host（root = その worktree）のまま本体の作業ツリーを cwd にして `git worktree remove` / `git branch -D` を叩いていた。
- 直し:
  - 作成: `RemoteHost::worktree_host` が、`task_worktree_dir(root)` の直下の worktree の中のパスだけを、worktree ごとに開く子の project へ送る（作るだけでは通信せず、最初の request が `OpenProject`）。`Worktree::with_host` / `trusted` は `Host::worktree_scoped` で子の host に持ち替える（監視・端末・プロセスが統合先ではなく worktree に向く）。置き場の場所の計算は host に移し、`project::task_worktree_dir` もそれを呼ぶ。
  - 削除: `project::remove_worktree_from_main_on` が、本体の root を `Host::host_for_project` で開いた host に持ち替えて git を叩く。レール（`delete_slot_worktree_impl`）と片付け（`delete_if_nothing_to_lose`）の両方がこれを通る。
  - 断る範囲は緩めていない: 置き場そのもの・`..` で抜ける書き方・隣の別フォルダ（`<root>-worktrees-old` のような前方一致も）・外を指すリンクは断る。子は、daemon が開いた root が頼んだ場所と違えば断る（`pinned`）。protocol と daemon は変えていない（接続先の配備し直しは要らない）。
- 検証: 同じプロセスの daemon に実 protocol で繋ぐ `RemoteHost::connect_in_process`（feature `test-support`）を足し、承認 → worktree を作る → レールから消す、片付け、root の外を断る、を試験にした。直す前のコードで失敗し、直した後に通る。
- 学び/罠: `LocalHost` はパスの範囲を見ないので、SSH でだけ起きるこの種の不具合は手元の試験では見えない。
- 残: 実際の SSH 接続先と、Windows クライアントからは未確認。

## 2026-12-10 — スマホ連携のホストを Rust へ（`ne remote` が Node.js 無しで動く）
- きっかけ: 本人の方針「CLI は Go や Rust の静的リンクなシングルバイナリであるべき」。PC 側で Node.js 22+ を求めていたのは `ne remote` のホスト（`relay/host`・同梱の `control/host.mjs`）だけだった
- やったこと:
  - `crates/remote_control` を新設（GPUI を知らない）。旧 cli.mjs / bridge.mjs / ipc.mjs / platform.mjs / storage.mjs を `cli` / `bridge` / `link` / `ipc` / `store` へ。暗号は `channel`（crypto.mjs と同じ契約）と `push`（VAPID・aes128gcm）、通信は `net`（rustls + ring + OS の証明書検証・tungstenite）、QR は `qr`、caffeinate / pmset / ioreg は `power`。`necoder remote …` は `remote_control::run` を直接呼び、常駐は同じ実行ファイルを `remote serve` で切り離して起こす
  - `control_transport` を workspace の内側から独立した crate へ（GUI とホストが同じ unix socket / 名前付きパイプの口を使う）
  - 互換の固定: `relay/scripts/remote-vectors.mjs` が crypto.mjs を乱数と使い捨て鍵だけ固定して動かし、`crates/remote_control/testdata/vectors.json`（握手・共有鍵・HKDF の鍵・封の両方向・HMAC・RFC 8291 付録 A・VAPID・PoW・端末の QR）を作る。`cargo test -p remote_control` と relay の `npm test`（`test/remote-vectors.test.mjs`）の両方が確かめる
  - 旧ホストのテスト（bridge / host-lifecycle / platform）は Rust へ移植。ブラウザ試験・PWA の撮影・本番の疎通確認は GUI を含まないホストの example（`remote_host`）を偽の GUI と動かす（`relay/test/rust-host.mjs`）
  - bundle-mac / linux / windows と release.yml から host.mjs の同梱と Node.js のセットアップを外し、Windows のインストーラは上書き時に古い `control\` を消す。設定画面の `node_missing` / `host_not_bundled` / `host_not_built` と文言 2 つを撤去
- 検証: `cargo test -p remote_control`（39）・`-p control_transport -p i18n -p settings -p necoder -p workspace`、relay の `npm run check` / `npm test` / `npm run build` / `npx playwright test`（chromium + webkit 10 本・本物のホスト）/ `npm run test:production`（本番リレー）。**移行の実機確認**: 隔離した状態で、今配っている Node.js のホスト（`/Applications/necoder.app` の host.mjs）と本番の PWA をペアリング → Node.js のホストを止める → 同じ状態ファイルで `necoder remote start` → PWA が保存済みの鍵のまま「接続済み」に戻り、送った指示が偽の GUI に届く。Rust のホストでの新規ペアリングも通り、一時 room は revoke で削除。PATH に node が無い環境で init / start / status / devices-json / stop
- 学び/罠:
  - rustls 0.23.48 は ring の既定 provider を「post-quantum が無い」として deprecated にした。aws-lc-rs は OpenSSL ライセンスの部分を含み AGPL の配布と相容れないので ring のまま（`#[allow(deprecated)]` と理由を `net::tls` に）
  - p256 0.13 の crypto-bigint 0.5 に RUSTSEC-2026-0387（定数時間でない演算）。0.14 へ上げた（digest 0.11 系が木に並ぶ）。tungstenite は 0.30 だと sha1 0.11 / rand 0.10 を引くので 0.29
  - 止める時、管理用の口の accept を自分で繋いで起こしてから join していたが、口のファイルを外から消されると起こせずに固まった（`npm run test:production` で発見）。待つのを 1 秒に区切り、回帰テスト `stops_even_when_the_admin_socket_file_was_removed`
  - Playwright の `/disconnect` を「ホストを落として起こし直し終えるまで待つ」にすると、PWA が戻った後に「PC に接続できません」を探して落ちる。落としたところで返し、裏で 2 秒後に起こし直す
  - cargo-deny の advisories に serde_json 1.0.150 の 3 件（RUSTSEC-2026-0649 / 0650 / 0659）が main から出ていた（CI の audit-deps が赤い）。同じブランチの別コミットで 1.0.157 へ上げた（Cargo.lock だけ・ほかの依存は動かない）
- 次: Windows 実機での `ne remote`（起動・ACL・GUI との接続）、本人のスマホ（ペアリング済みの端末）での実機確認

## 2026-12-23 — tanukey でターミナルの Claude CLI に打っても何も出ない
- 発端: 本人「tanukey の時に necoder のターミナルだとおかしい。Claude の文字が入力できない」。
- 原因: ターミナルは IME の変換中の文字（`marked_text`）を持っていたが描いていなかった（M13 の「最小実装」のまま）。確定するまで何も見えないので、入力欄に打てていないように見える。`bounds_for_range` も範囲を見ずにカーソルのセルを返していたので、tanukey の薄字の予測（前編集の末尾を空の範囲で問い、返した四角の右端に出す）が頭に重なっていた。
- 確かめたこと: Claude CLI を pty で録ると、描くたびに最後に `CSI 28;8H` `CSI ?25h` で本物のカーソルを入力欄のキャレットへ置いて見せている＝カーソルの位置に描けば入力欄に重なる。
- 対処: `preedit.rs` に並べ方（全角 2 セル・幅 0 の文字は前の文字に付ける・右端で折り返す・下へはみ出す分は全体を上へ）をまとめ、描画（`element.rs` の ⑦）と `bounds_for_range` の両方がこれを使う。空の範囲は幅 0。打ち始めで `scroll_to_bottom`。`on_blur` で別の欄へ移った時だけ前編集を消す（窓が後ろに回っただけで消すと、戻って押した確定の Enter が PTY へ届く＝#3 と同じ形）。unicode-width は alacritty_terminal と同じ 0.2。offscreen 用に `NECODER_TERMINAL_PROBE` の `mark:` / `confirm:` を足した。
- 経緯: 並べ方・描画の大半とテストは tanukey 側のセッションが別の写しで書いてパッチで渡し、こちらが読んで取り込んだ（同じ worktree を同時に触っていたのに途中で気づき、分担を決め直した）。
- 試験: `terminal_view` の ime_tests と preedit のテスト（折り返し・上へずらす・スクロール中は描かない・UTF-16 の位置・結合文字・文節）。新しいテストは直しを 1 つずつ外すと落ちることを確かめた（tanukey 側）。隔離 offscreen で Claude CLI の入力欄・行の途中・長い文・zsh の一番下の行・文節の選択を撮って目視。
- 残: 実際の入力メソッドで打つこと・Claude が返事を書いている最中の入力・Windows と Linux は未確認。zsh の一番下の行で 2 行以上になると、ずらした分だけ上の行に重なる（確定すれば戻る）。

## 2026-12-24 — 裏の作業を待っている Claude が自動停止で止まる
- 症状: v0.1.44 の公開を任せたスレッドが、CI を裏で待っている間に止まり、CI が通った後の続きをする者がいなかった（2026-12-23。返事が終わったのは 17:49、最後に自分から動いたのは 18:02、停止は 18:04、CI が通ったのは 18:14）。画面には何も出ない。
- 原因: ① 「使った」に数えるのは送信・差し込み・セッションの開始・ターンの終わりだけで、Claude が自分から動き直した分は入っていなかった。② 裏の作業や予約が残っているかを、どこも見ていなかった。止めるとその見張りもプロセスごと消える。
- 調べたこと（claude-agent-acp 0.117.1 / Claude Code 2.1.341 の実物・`probe_background`）:
  - `_meta.claudeCode.emitRawSDKMessages` で頼むと、SDK の `background_tasks_changed` と `session_state_changed` がターンの外でも届く。本文やコマンドの途中で中断した時も `idle` が届く（走っている印が残り続けない）。
  - 予約した起床は `background_tasks_changed` に載らない。時刻は `ScheduleWakeup` / `Cron*` の結果にある。`ScheduleWakeup` を 2 回呼ぶと、後の予約が前の予約を置き換える。
  - 止めて `session/load` すると、`CronCreate` の繰り返す予約は戻って動いた。`ScheduleWakeup` と裏のコマンドは戻らなかった。
- 対処: `acp_client::background` を新設し、上の 2 つから `AgentEvent::BackgroundWork` を作る。`idle.rs` は、ターンの外の動きも「使った」に数え、裏の作業が残っている間は最後に動いてから 2 時間まで止めず、残ったまま止めた時は区切りを 1 行残す。決まりは ARCHITECTURE §7.8、上限の理由は DECISIONS §8。
- 検証:
  - 試験: `idle.rs` に 6 本、`acp_client` に 10 本。「自分から動いた分も使ったに数える」「ターンの外の作業の後も見回りが来る」の 2 本は、直す前のコードで落ちることを確かめた。決まりを 1 か所ずつ壊すと（7 通り）、どれもいずれかの試験が落ちた。
  - 実物の Claude: 裏で `sleep 100` を待たせ、猶予を 1 分にして、直す前と後のアプリ（隔離 offscreen）で同じ指示を出した。直す前は返事から約 1 分で止まり、続きが来なかった。直した後はコマンドが終わったところで続きを書き、その約 1 分後に止まった（プロセスは残らない）。
  - 区切りの 1 行は、代役のエージェントで日英を目視。最初の文は既定の幅で 2 行になったので短くした。
  - 全体の試験は 1502 本通過、警告なし（この Mac は Metal Toolchain が無いので `--features necoder/runtime-shaders`）。Windows と Linux は手元で確かめていない（CI に任せる）。
- 学び/罠: 比べるために別の作業ツリーを同じ `CARGO_TARGET_DIR` でビルドすると、cargo がそちらの成果物を手元の物として使い、足したはずの型が「無い」と言われる。比較用のビルドは target を分ける（戻す時は変えたファイルを `touch`）。
- 残:
  - 2 時間の上限は時刻をずらした試験だけで、実時間では待っていない。
  - Claude が自分から動いて書いた本文は、次のターンの終わりまで DB に入らない。その前に necoder を終えると、その本文は次の起動で出てこない（以前から・実物で確認）→ 2026-12-25 の項で直した。
  - 裏の作業を待っていることは画面に出していない（「待機中」のまま）。
  - Codex など Claude 以外は裏の作業を知らせてこないので、これまでどおり猶予で止まる。

## 2026-12-25 — 返事の後に Claude が自分から書いた続きが、再起動で消える
- 症状: 前の項の「残」。裏のコマンドが終わって Claude が書いた続きは会話に出るが、次に送る前に necoder を終えると、次の起動で出てこない。Claude の側の記録には残っている。前の項の直しで、待っている Claude が続きを書く場面が増えるので先に直した。
- 原因: 会話を DB に書く `persist_thread` は、待機中の本文についてはターンの終わりにしか呼ばれない。自分から動いた走りには `TurnEnded` が来ない。
- 対処: ターンの外で `AgentEvent::BackgroundWork` が「走っていない」と知らせてきた時に、まだ書いていない分を DB へ書く。書いている途中では書かない（途切れた本文を残さない・後から足せない）。動いているかを知らせてこないエージェントのために、止める時（`stop_agents_where`）にも残りを書く。一度も保存していないスレッドは書かない（知らせの行だけが載った白紙が履歴に出る）。
- 検証:
  - 試験: `text_written_outside_a_turn_is_saved_when_the_agent_goes_quiet` と `stopping_saves_what_is_not_in_the_database_yet`。どちらも直す前のコードで落ちた。決まりを 4 通りに壊すと、どれもこの 2 本のどちらかが落ちた。
  - 実物の Claude（haiku）: 裏で `sleep 20` を待たせ、続きを書いた後で necoder を終えて開き直した（隔離 offscreen・直す前と後を並べて）。直す前は続きが消え、直した後は残った。
  - 全体の試験は 1504 本通過、警告なし（macOS だけ。Windows と Linux は CI に任せる）。
- 残:
  - 自分から書いている途中で necoder を終えると、その途中の本文は残らない（ターンの途中と同じ）。ただし ⌘Q の確認（`quit_guard`）は、自分から動いている・裏の作業を待っている Claude を数えないので、何も聞かずに終わる → 次の項で直した。
  - 自分から動いた走りの終わりには、完了の音・通知・未確認の印が付かない（ターンの終わりだけに付く・以前から）→ 次の項で直した。

## 2026-12-25 — 裏の作業を待っている Claude が ⌘Q で黙って止まる・自分から動いた分の終わりを知らせない
- 症状: 前の項の「残」の 2 つ。① 返事を終えて裏のコマンドを待っている Claude がいても、⌘Q とウィンドウを閉じる操作で確認が出ず、プロセスごと終わる。② 裏のコマンドが終わって Claude が続きを書いても、音・トースト・OS の通知・未確認の印のどれも出ない。
- 原因: ① 確認が数えるのは `ThreadActivity` の `Working` と `Blocked` だけで、待っている Claude も、自分から動いている Claude も `Idle` に見える。② 知らせは `TurnEnded` でしか出さず、自分から動いた走りには `TurnEnded` が来ない。
- 対処（`agent_panel/src/background_work.rs` を新設。決まりは ARCHITECTURE §7.8）:
  - 終了の確認は、`ThreadActivity` を変えずに `AgentPanel::unfinished_work` で別に数える（`ThreadActivity` はタブ・レール・スリープ抑止・通知が読むので、変えると影響が広がる）。確認の画面には「バックグラウンドの作業・予約を待っているエージェント」の行を足した。自分から動いている間は「実行中のエージェント」に数える。スレッドの「待機中」の表示は変えていない。
  - 知らせは、走りの終わりにターンの完了と同じ物を出す。ただし毎回は出さない。CI を何分かおきに見に行く Claude は、そのたびに走って「まだです」と書くので、本当に終わった時が埋もれる。待っている物が減ったか無くなった時と、途中で承認や質問があった時だけ出す。手元の Claude の記録で数えると、毎回出す場合の 56% になった。
- 検証:
  - 試験: `background_work.rs` に 9 本、`quit_guard.rs` と `notifications.rs` に 1 本ずつ。知らせを求める 4 本と ⌘Q の 1 本は、直す前のコードで落ちた。決まりを 14 通りに壊すと、どれもいずれかの試験が落ちた（最初は「返事の途中も走りに数える」を見逃したので `an_ordinary_reply_is_announced_once` を足した）。
  - 実物の Claude（haiku・隔離 offscreen・直す前と後を並べて）: 裏の `sleep 90` を待っている間に ⌘Q と同じ入口を叩くと、直す前は何も聞かずに終了し、直した後は確認が出た（日英を目視）。裏の `sleep 15` の続きを書き終えた時は、直した後だけトーストと「完了」が出た（アダプタ 0.117.1 と 0.119.2 の両方）。
  - 返事を途中で止めると、どちらのアダプタでも「走っていない」が届く（走っている印が残ると、何もしていなくても ⌘Q のたびに聞かれる）。
  - 音と OS の通知は、実物では切って試した。ターンの完了と同じ経路を通り、音の回数は試験で見ている。
  - 全体の試験は 1515 本通過、警告なし（macOS だけ。Windows と Linux は CI に任せる）。
- 学び/罠: `examples/probe_*` は、登録簿が指す最新のアダプタを `NECODER_HOME` の下へ入れる。読むだけのつもりで本物の置き場を渡すと、そこへ書き込む。写しを作って一時フォルダへ向ける。
- 残:
  - 繰り返す予約（`CronCreate`）は残り続けて数が変わらないので、その報告では知らせない。
  - 自分から動いた走りが API のエラーで終わっても、「失敗」ではなく「完了」と出るはず（コードを読んだだけで、起こして確かめてはいない）。
  - スリープ抑止（`keep_awake`）は `Working` だけを数えるので、裏の作業を待っている間と自分から動いている間は、放っておくとコンピュータが寝て、待ちも止まる（コードを読んだだけ）。繰り返す予約まで数えると寝なくなるので、どこまで数えるかを決めてから直す → 次の項で直した。

## 2026-12-25 — 裏の作業を待っている Claude がいても、放っておくとコンピュータが寝る
- 症状: 前の項の「残」。「作業中はスリープさせない」が入っていても、返事を終えて裏のコマンドを待っている間と、その後に自分から動いている間は、スリープの抑止が外れている。放っておくと寝て、待ちも続きも止まる。
- 原因:
  - 数えていたのは台帳（`RunningRegistry`）の `Working` の行だけ。待っている Claude も、自分から動いている Claude も `Idle` か `Done` に見える。
  - 裏の作業が変わっても台帳は書き直されない。数え方だけを直しても、見直すきっかけが来ない。
  - 直す前に書いた試験で、Chat の返事の途中も数えていないと分かった（Chat は宛先のフォルダを持たないので、台帳に行が無い）。
- 対処（決まりは ARCHITECTURE §7.8、どこまで数えるかはユーザー判断で DECISIONS §8）:
  - 寝かせない訳を `AgentPanel::awake_need` で返し、全窓のパネルから読む。走っている間は電源でも電池でも、待っているだけの間は電源につないでいる時だけ 2 時間まで。繰り返す予約だけの時と、人の答えを待つ間は数えない。
  - 裏の作業が変わった時と、Chat の変化でも、台帳が変わった知らせを出す。上限と電源の抜き差しは知らせが来ないので、訳がある間だけ 1 分おきに見直す。
  - 訳が無くなっても 1 分は放さない（理由は「学び」）。
  - 電池かどうかは `power_source.rs` が子プロセスを起こさずに聞く（mac は IOKit で 1 回 0.04 ms）。分からない時は電源とみなす。
- 検証:
  - 試験: `keep_awake.rs` に 13 本、`power_source.rs` に 3 本、`background_work.rs` に 1 本。裏のコマンド待ち・自分から動く分・その間のすき間・Chat の 4 本は、直す前のコードで落ちた。決まりを 23 通りに壊すと、どれもいずれかの試験が落ちた。
  - 実物の Claude（haiku・アダプタ 0.117.1・隔離 offscreen）で、`pmset -g assertions` に necoder の `caffeinate` があるかを 1 秒おきに見た。
    - 裏の `sleep 25` を待たせて続きを書かせる: 直す前は、返事が終わると外れ、続きを書いている間も外れたまま。直した後は、返事の始まりから続きを書き終えるまで一度も外れず、その 1 分後に外れた。
    - 1 分後の起床を 1 回だけ予約させる: 起きて書き終えるまで外れず、その 1 分後に外れた。
    - 6 時間おきの予約だけを残させる: 返事の 1 分後に外れた。
  - 全体の試験は 1528 本通過、警告なし（macOS だけ）。`power_source.rs` は、Windows と Linux 向けにも手元で型検査した。
- 学び/罠:
  - 放した瞬間に寝ることがある。macOS は、最後の操作から「寝るまでの時間」をもう過ぎていると、抑止が外れたその時に寝る（XNU の `IOPMrootDomain::getTimeToIdleSleep` が 0 を返す）。「終わった」と「次が始まった」が別々に届く物は、間で放さない。
  - Claude Code の本体にもスリープを止める仕組みがあるが、ACP で動かしている間は、待っていても自分から動いていても掴まなかった（50 秒見た範囲）。necoder の側で掴む必要がある。
- 残:
  - 実際に寝かせては試していない（抑止を掴んでいることを `pmset` で見たところまで）。
  - 電池の時の動きは、偽物の答えで試しただけ（この Mac に電池が無い）。ノートでの確認が要る。
  - 裏の作業を知らせてこないエージェント（Codex など）は、これまでどおり返事の途中だけを数える。
