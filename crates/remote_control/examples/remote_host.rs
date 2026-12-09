//! GUI を含まないスマホ連携のホスト（`necoder remote` と同じ物）。
//!
//! relay のブラウザ試験（`relay/test/fixture.mjs`）・PWA の撮影（`relay/test/preview.mjs`）・本番リレーの
//! 疎通確認（`relay/test/production-smoke.mjs`）が、necoder 本体（GPUI）をビルドせずにホストを動かすための物。
//! 配布物には入らない。
//!
//! ```sh
//! cargo build -p remote_control --example remote_host
//! NECODER_REMOTE_HOME=/tmp/x NECODER_GUI_SOCK=/tmp/x/gui.sock target/debug/examples/remote_host init http://localhost:8791
//! ```

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => {
            eprintln!("自分の実行ファイルの場所が分かりません: {error}");
            std::process::exit(1);
        }
    };
    // `serve` を別プロセスで起こす時は、この実行ファイルを `serve` で呼ぶ（necoder は `remote serve`）。
    let launcher = remote_control::Launcher {
        program,
        arguments: Vec::new(),
    };
    if let Err(error) = remote_control::run(&args, &launcher) {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
