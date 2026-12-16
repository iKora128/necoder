//! project — ファイルシステムの走査。GPUI 非依存・テスト可能。
//!
//! ARCHITECTURE §2: M3 は**遅延 read_dir**（展開時に直下を読む）で、
//! `.git` と gitignore 対象を除外する（ripgrep の `ignore` crate を使用）。
//! ファイル監視・インクリメンタル更新は後続（M8/性能）で追加する。
//!
//! ⌘P の「無視されたファイルは 2 回目に」（[`ignored_files_local`]）は、stablyai/orca@646e9a5 の
//! `src/shared/quick-open-filter.ts`（ignoredPass）と `docs/site/content/docs/model/quick-open.mdx`
//! の考え方を参考にした（実装は独立。Orca は rg で自動に足し、necoder は一致なしの時に人が選ぶ）。

pub mod review;
pub mod file_operations;
pub mod todos;
pub mod transfer;

use anyhow::{Context as _, Result};
use host::{CommandOutput, CommandSpec, Host, LocalHost};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// A project execution source. Host and root must stay paired so identical remote/local
/// paths cannot be confused by the workspace shell.
#[derive(Clone)]
pub struct ProjectSource {
    host: Arc<dyn Host>,
    root: PathBuf,
    restored: bool,
}

impl ProjectSource {
    pub fn local(root: PathBuf) -> Self {
        Self {
            host: LocalHost::shared(),
            root,
            restored: false,
        }
    }

    pub fn new(host: Arc<dyn Host>, root: PathBuf) -> Self {
        Self {
            host,
            root,
            restored: false,
        }
    }

    /// 前回終了時に自分で保存した root から復元する。root は host が返した綴りそのものなので、
    /// 開くときに正式な綴りやディレクトリ判定を聞き直さない（起動を止めないため）。
    pub fn restored(host: Arc<dyn Host>, root: PathBuf) -> Self {
        Self {
            host,
            root,
            restored: true,
        }
    }

    /// 保存済み root からの復元か（＝ host へ問い合わせずに開いてよいか）。
    pub fn is_restored(&self) -> bool {
        self.restored
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn host(&self) -> &Arc<dyn Host> {
        &self.host
    }

    pub fn is_remote(&self) -> bool {
        self.host.is_remote()
    }

    pub fn into_parts(self) -> (Arc<dyn Host>, PathBuf) {
        (self.host, self.root)
    }

    pub fn into_parts_with_trust(self) -> (Arc<dyn Host>, PathBuf, bool) {
        (self.host, self.root, self.restored)
    }
}

/// ディレクトリ 1 項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    /// gitignore 対象か（ツリーで薄字表示にする。`.git` は列挙しないので常に false）。
    pub ignored: bool,
}

/// 1 プロジェクトのファイルツリー（ルート + gitignore マッチャ）。
pub struct Worktree {
    host: Arc<dyn Host>,
    root: PathBuf,
    /// 起動時の遅延復元では**空で始めて後から差し替える**（`.gitignore` の読み込みは
    /// remote だとネット往復になるので、窓を出す前には読まない）。Worktree は `Rc` で
    /// メインスレッド専用なので内部可変で十分。
    ignore: RefCell<Gitignore>,
    /// `host.is_remote()` のキャッシュ。Render は Host を一切呼ばない規律
    /// （workspace の render 監査テストが呼び出しゼロを強制する）ため、
    /// render から参照する判定はここを使う。
    remote: bool,
}

impl Worktree {
    /// ルートを開く。ルート直下の `.gitignore` を読み込む。
    pub fn new(root: impl AsRef<Path>) -> Result<Worktree> {
        Self::with_host(LocalHost::shared(), root)
    }

    /// local/remote 共通の host 上でルートを開く。
    ///
    /// SSH の host で project root の隣の Task worktree（`<root>-worktrees/<名前>`）を開いたら、その worktree に
    /// 向けた host（[`Host::worktree_scoped`]）に持ち替える（監視・端末・プロセスが統合先ではなく worktree に向く）。
    pub fn with_host(host: Arc<dyn Host>, root: impl AsRef<Path>) -> Result<Worktree> {
        let host = host.worktree_scoped(root.as_ref()).unwrap_or(host);
        let root = host.canonicalize(root.as_ref())?;
        anyhow::ensure!(
            host.metadata(&root)?.is_dir,
            "ディレクトリではない: {}",
            root.display()
        );

        let mut builder = GitignoreBuilder::new(&root);
        let ignore_path = root.join(".gitignore");
        // remote path を local fs へ渡さず、Host から読んだ各行を matcher に積む。
        if let Ok(contents) = host.read_file(&ignore_path) {
            if let Ok(contents) = String::from_utf8(contents.bytes) {
                for line in contents.lines() {
                    let _invalid_pattern = builder.add_line(Some(ignore_path.clone()), line);
                }
            }
        }
        let ignore = builder.build().unwrap_or_else(|_| Gitignore::empty());

        let remote = host.is_remote();
        Ok(Worktree {
            host,
            root,
            ignore: RefCell::new(ignore),
            remote,
        })
    }

    /// 渡された root を**そのまま信じて**開く（起動時の復元用）。
    ///
    /// [`Self::with_host`] は root の正式な綴りの問い合わせ・ディレクトリ確認・`.gitignore`
    /// 読み込みで host へ 3 回往復する。remote ではこれが窓の表示を止める。復元で渡す root は
    /// 前回 host が返した綴りそのものなので、聞き直す必要がない。
    /// 無視規則は空で始まるので、繋がったら [`Self::set_ignore_source`] で入れ直すこと。
    pub fn trusted(host: Arc<dyn Host>, root: PathBuf) -> Worktree {
        let host = host.worktree_scoped(&root).unwrap_or(host);
        let remote = host.is_remote();
        Worktree {
            host,
            root,
            ignore: RefCell::new(Gitignore::empty()),
            remote,
        }
    }

    /// `.gitignore` の本文から無視規則を組み直す（背景で読んだ内容を後から入れる）。
    pub fn set_ignore_source(&self, contents: &str) {
        let ignore_path = self.root.join(".gitignore");
        let mut builder = GitignoreBuilder::new(&self.root);
        for line in contents.lines() {
            let _invalid_pattern = builder.add_line(Some(ignore_path.clone()), line);
        }
        if let Ok(ignore) = builder.build() {
            *self.ignore.borrow_mut() = ignore;
        }
    }

    pub fn host(&self) -> &Arc<dyn Host> {
        &self.host
    }

    /// remote host 上の worktree か（構築時キャッシュ・render から呼んでよい）。
    pub fn is_remote(&self) -> bool {
        self.remote
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// ルートディレクトリ名（レール・プロジェクト名に使う）。
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| self.root.display().to_string())
    }

    /// ルート直下を列挙する。
    pub fn read_root(&self) -> Result<Vec<Entry>> {
        let root = self.root.clone();
        self.read_dir(&root)
    }

    /// ルート配下の全ファイルを再帰列挙する（gitignore 準拠・`.git` 除外）。ファイルファインダ用。
    /// 各要素は (絶対パス, ルート相対の表示文字列)。上限 `limit` 件で打ち切る。
    pub fn all_files(&self, limit: usize) -> Vec<(PathBuf, String)> {
        all_files_on(self.host.as_ref(), &self.root, limit)
    }

    /// 任意ディレクトリを列挙する（ルート外＝隣のリポジトリへ辿るブラウズ用）。
    /// ルート配下なら [`Self::read_dir`]（gitignore 準拠）に委譲。ルート外は gitignore を適用せず
    /// （ルートのマッチャは配下専用）、`.git` と隠しファイルを除いてディレクトリ優先→名前順で返す。
    pub fn read_any_dir(&self, dir: &Path) -> Result<Vec<Entry>> {
        read_any_dir_on(self.host.as_ref(), &self.root, &self.ignore.borrow(), dir)
    }

    /// パスが gitignore 対象か（watch イベントのノイズ除去用。ディレクトリ判定不能なら false 扱いで問い合わせる）。
    /// watch のパスは無視ディレクトリ配下のファイル（`target/debug/x.d`）で来るので親も辿る。
    /// `matched_path_or_any_parents` はルート外のパスで panic するため、先にルート配下か確かめる。
    pub fn is_ignored(&self, path: &Path) -> bool {
        if !path.starts_with(&self.root) {
            return false;
        }
        let ignore = self.ignore.borrow();
        ignore.matched_path_or_any_parents(path, false).is_ignore()
            || ignore.matched_path_or_any_parents(path, true).is_ignore()
    }

    /// 無視規則のスナップショット。`Worktree` は `Rc` で背景スレッドへ送れないので、
    /// remote のツリー読み取りを背景へ出すときは `host` + `root` + これを持ち出す。
    pub fn ignore_snapshot(&self) -> Gitignore {
        self.ignore.borrow().clone()
    }

    /// `dir` 直下を列挙する（`.git` は除外。gitignore 対象は**除外せず** `ignored=true` で薄字表示。
    /// VSCode 同様「無視ファイルも見えるが淡い」＝ git 管理有無が一目で分かる）。ディレクトリ優先→名前順。
    pub fn read_dir(&self, dir: &Path) -> Result<Vec<Entry>> {
        read_dir_on(self.host.as_ref(), &self.ignore.borrow(), dir)
    }
}

/// [`Worktree::read_dir`] の本体（`Worktree` を持たない背景スレッドから呼べる形）。
pub fn read_dir_on(host: &dyn Host, ignore: &Gitignore, dir: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for dir_entry in host.read_dir(dir)? {
        let name = dir_entry.name;
        if name == ".git" {
            continue;
        }
        let path = dir_entry.path;
        let is_dir = dir_entry.is_dir;
        let ignored = ignore.matched(&path, is_dir).is_ignore();
        entries.push(Entry {
            path,
            name,
            is_dir,
            ignored,
        });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// [`Worktree::read_any_dir`] の本体（`Worktree` を持たない背景スレッドから呼べる形）。
pub fn read_any_dir_on(
    host: &dyn Host,
    root: &Path,
    ignore: &Gitignore,
    dir: &Path,
) -> Result<Vec<Entry>> {
    if dir.starts_with(root) {
        return read_dir_on(host, ignore, dir);
    }
    let mut entries = Vec::new();
    for dir_entry in host.read_dir(dir)? {
        let name = dir_entry.name;
        if name == ".git" || name.starts_with('.') {
            continue;
        }
        let path = dir_entry.path;
        let is_dir = dir_entry.is_dir;
        entries.push(Entry {
            path,
            name,
            is_dir,
            ignored: false,
        });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| natural_name_cmp(&a.name, &b.name))
    });
}

/// 名前の自然順（D16）。数字の並びは数として比べ（`file2` < `file10`・`9` < `99` < `100`）、
/// 文字は大文字小文字を無視して比べる。数が同じなら先頭の 0 が少ない方を先に、最後は元の綴りで
/// 決める（読み直すたびに並びが揺れないよう全順序にする）。
pub fn natural_name_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let (mut left_rest, mut right_rest) = (left, right);
    while let (Some(left_char), Some(right_char)) =
        (left_rest.chars().next(), right_rest.chars().next())
    {
        if left_char.is_ascii_digit() && right_char.is_ascii_digit() {
            let left_end = digit_run_end(left_rest);
            let right_end = digit_run_end(right_rest);
            let ordering = compare_digit_runs(&left_rest[..left_end], &right_rest[..right_end]);
            if ordering.is_ne() {
                return ordering;
            }
            left_rest = &left_rest[left_end..];
            right_rest = &right_rest[right_end..];
            continue;
        }
        let ordering = left_char.to_lowercase().cmp(right_char.to_lowercase());
        if ordering.is_ne() {
            return ordering;
        }
        left_rest = &left_rest[left_char.len_utf8()..];
        right_rest = &right_rest[right_char.len_utf8()..];
    }
    // 片方が尽きた = 短い方が先。両方尽きたら元の綴りで決める。
    left_rest
        .len()
        .cmp(&right_rest.len())
        .then_with(|| left.cmp(right))
}

/// 先頭から続く ASCII 数字の終わり（byte 位置）。
fn digit_run_end(text: &str) -> usize {
    text.find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len())
}

/// 数字の並び同士を数として比べる（桁数に上限なし＝u64 に収まらない並びでも比べられる）。
fn compare_digit_runs(left: &str, right: &str) -> std::cmp::Ordering {
    let left_digits = left.trim_start_matches('0');
    let right_digits = right.trim_start_matches('0');
    left_digits
        .len()
        .cmp(&right_digits.len())
        .then_with(|| left_digits.cmp(right_digits))
        .then_with(|| left.len().cmp(&right.len()))
}

/// ディレクトリ → 直下の一覧。エクスプローラが描画に使うキャッシュの形。
pub type DirListings = std::collections::HashMap<PathBuf, Vec<Entry>>;

/// 複数ディレクトリをまとめて列挙する（エクスプローラのツリー再構築用・背景スレッド向け）。
///
/// 個々のディレクトリの失敗（消えた・権限）は空の一覧にする（従来の表示と同じ）。
/// **root が読めないときだけ `Err`** — それは接続が落ちている印で、その結果でツリーを
/// 空に塗り替えるより手元の表示を残す方がよい。
pub fn read_listings_on(
    host: &dyn Host,
    root: &Path,
    ignore: &Gitignore,
    directories: &[PathBuf],
) -> Result<DirListings> {
    let mut listings = DirListings::with_capacity(directories.len());
    for directory in directories {
        match read_any_dir_on(host, root, ignore, directory) {
            Ok(entries) => {
                listings.insert(directory.clone(), entries);
            }
            Err(error) if directory == root => {
                return Err(error)
                    .with_context(|| format!("root を列挙できない: {}", root.display()));
            }
            Err(_unreadable) => {
                listings.insert(directory.clone(), Vec::new());
            }
        }
    }
    Ok(listings)
}

impl Worktree {
    pub fn read_file(&self, path: &Path) -> Result<host::FileContent> {
        self.host.read_file(path)
    }

    pub fn write_file(
        &self,
        path: &Path,
        bytes: &[u8],
        condition: host::WriteCondition,
    ) -> Result<host::FileRevision> {
        self.host.write_file(path, bytes, condition)
    }

    pub fn git_status(&self) -> Vec<(PathBuf, StatusKind)> {
        git_status_on(self.host.as_ref(), &self.root)
    }

    pub fn git_current_branch(&self) -> Option<String> {
        git_current_branch_on(self.host.as_ref(), &self.root)
    }

    pub fn git_branches(&self) -> Vec<String> {
        git_branches_on(self.host.as_ref(), &self.root)
    }

    pub fn git_worktrees(&self) -> Vec<GitWorktree> {
        git_worktrees_on(self.host.as_ref(), &self.root)
    }

    pub fn switch_branch(&self, branch: &str) -> Result<()> {
        switch_branch_on(self.host.as_ref(), &self.root, branch)
    }

    pub fn add_worktree(&self, path: &Path, branch: &str) -> Result<()> {
        add_worktree_on(self.host.as_ref(), &self.root, path, branch)
    }

    pub fn stage_path(&self, path: &Path) -> Result<()> {
        stage_path_on(self.host.as_ref(), &self.root, path)
    }

    pub fn stage_all(&self) -> Result<()> {
        stage_all_on(self.host.as_ref(), &self.root)
    }

    pub fn unstage_path(&self, path: &Path) -> Result<()> {
        unstage_path_on(self.host.as_ref(), &self.root, path)
    }

    pub fn commit(&self, message: &str) -> Result<()> {
        commit_on(self.host.as_ref(), &self.root, message)
    }

    pub fn create_branch(&self, name: &str) -> Result<()> {
        create_branch_on(self.host.as_ref(), &self.root, name)
    }

    pub fn delete_branch(&self, name: &str, force: bool) -> Result<()> {
        delete_branch_on(self.host.as_ref(), &self.root, name, force)
    }

    pub fn push(&self) -> Result<()> {
        push_on(self.host.as_ref(), &self.root)
    }

    pub fn pull(&self) -> Result<()> {
        pull_on(self.host.as_ref(), &self.root)
    }

    pub fn git_changes(&self) -> Vec<WorkingChange> {
        git_changes_on(self.host.as_ref(), &self.root)
    }

    pub fn git_log_graph(&self, limit: usize) -> Vec<GraphCommit> {
        git_log_graph_on(self.host.as_ref(), &self.root, limit)
    }

    pub fn buffer_diff(&self, file: &Path, current: &str) -> Vec<DiffHunk> {
        buffer_diff_on(self.host.as_ref(), file, current)
    }
}

// ── git status / gutter diff（M8） ──
// 公開 Git CLI と imara-diff（純 Rust）を使う独立実装。
// 設計根拠は docs/research/git-terminal-lsp-design-notes.md。

/// ファイルの git 状態（ツリー/タブの色分け用）。色は識別に集約（UI-SPEC §1.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Added,
    Modified,
    Deleted,
    Untracked,
    Conflicted,
}

/// git を呼ぶ経路。**フックを走らせてよいか**をここで分ける（呼び出し側は関数名で選ぶ）。
///
/// 未信頼 repo の repo-local `.git/config` 経由のコード実行を封じる（Zed GHSA-fj2r 同型）。
/// フォルダを開くだけで `git status` が自動実行される（レールの git 色）ため、`core.fsmonitor`
/// による drive-by RCE が要点。ext:: リモート transport は**どちらの経路でも**封じる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitTrigger {
    /// necoder が自分で走らせる git（status / diff / log / blame / worktree 作成 / fetch…）。
    /// 開いただけの repo でも走るので、フック（`core.hooksPath`）も含めて全部封じる。[`run_git`]。
    Automatic,
    /// 利用者がボタンで明示したコミット / push。フック（pre-commit / commit-msg / pre-push）は
    /// その repo の持ち主が置いた検査なので、ターミナルの `git commit` と同じく走らせる。
    /// [`run_git_user_action`]。
    UserAction,
}

/// `git` に渡す引数の全体（`-c` の防御 + subcommand 以降）。git レベルのオプションは
/// subcommand より前に置く必要があるので先頭へ差す。
fn git_command_args<I, S>(trigger: GitTrigger, args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut command: Vec<String> = vec!["-c".into(), "core.fsmonitor=false".into()];
    if trigger == GitTrigger::Automatic {
        command.extend(["-c".into(), "core.hooksPath=/dev/null".into()]);
    }
    command.extend(["-c".into(), "protocol.ext.allow=never".into()]);
    command.extend(args.into_iter().map(Into::into));
    command
}

fn run_git_as<I, S>(
    host: &dyn Host,
    dir: &Path,
    trigger: GitTrigger,
    args: I,
    env: &[(&str, &str)],
) -> Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut spec = CommandSpec::new("git", dir).args(git_command_args(trigger, args));
    for (key, value) in env {
        spec.env.insert((*key).to_string(), (*value).to_string());
    }
    host.run_command(&spec)
}

/// necoder が自分で走らせる git（[`GitTrigger::Automatic`]・フックは走らない）。
fn run_git<I, S>(host: &dyn Host, dir: &Path, args: I) -> Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    run_git_as(host, dir, GitTrigger::Automatic, args, &[])
}

/// [`run_git`] の取り消せる版（変更レビューの読み込み。[`Host::run_command_cancellable`]）。
/// `cancel` が立ったら `Ok(None)`。読み取り専用（`--no-optional-locks`）の git だけに使う。
fn run_git_cancellable<I, S>(
    host: &dyn Host,
    dir: &Path,
    args: I,
    cancel: &AtomicBool,
) -> Result<Option<CommandOutput>>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let spec = CommandSpec::new("git", dir).args(git_command_args(GitTrigger::Automatic, args));
    host.run_command_cancellable(&spec, cancel)
}

/// 利用者が明示したコミット / push（[`GitTrigger::UserAction`]・フックを走らせる）。
fn run_git_user_action<I, S>(host: &dyn Host, dir: &Path, args: I) -> Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    run_git_as(host, dir, GitTrigger::UserAction, args, &[])
}

/// [`run_git`] の env 付き版。ネットワークを触る git（fetch 等）で
/// `GIT_TERMINAL_PROMPT=0` を差すために使う（credential 対話で永久に固まるのを防ぐ）。
fn run_git_with_env<I, S>(
    host: &dyn Host,
    dir: &Path,
    args: I,
    env: &[(&str, &str)],
) -> Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    run_git_as(host, dir, GitTrigger::Automatic, args, env)
}

/// `dir` を含む git リポジトリのルート（`git rev-parse --show-toplevel`）。repo 外なら `None`。
fn git_repo_root_on(host: &dyn Host, dir: &Path) -> Option<PathBuf> {
    let output = run_git(host, dir, ["rev-parse", "--show-toplevel"]).ok()?;
    if !output.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// `dir` を含む repo の working-tree 状態を読む。返すパスは**絶対**。
/// git が無い / repo でない / 失敗時は空（色を出さないだけ＝安全側）。
pub fn git_status(dir: &Path) -> Vec<(PathBuf, StatusKind)> {
    git_status_on(&LocalHost, dir)
}

pub fn git_status_on(host: &dyn Host, dir: &Path) -> Vec<(PathBuf, StatusKind)> {
    let Some(repo) = git_repo_root_on(host, dir) else {
        return Vec::new();
    };
    let output = run_git(
        host,
        &repo,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--no-renames",
            "-z",
        ],
    );
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut entries = Vec::new();
    for entry in stdout.split('\0') {
        // レイアウト: XY + ' ' + path（`-z` は path をクォートしない）。
        if entry.len() < 4 || &entry[2..3] != " " {
            continue;
        }
        let path = &entry[3..];
        if path.ends_with('/') {
            continue; // untracked ディレクトリ（配下ファイルで拾う）
        }
        let bytes = entry.as_bytes();
        entries.push((repo.join(path), classify_status(bytes[0], bytes[1])));
    }
    entries
}

/// porcelain の XY（X=index, Y=worktree）を 5 分類に畳む。順序が重要
/// （Untracked / Conflicted を先に判定してから A/D/M）。<https://git-scm.com/docs/git-status>
fn classify_status(x: u8, y: u8) -> StatusKind {
    match (x, y) {
        (b'?', b'?') => StatusKind::Untracked,
        (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => StatusKind::Conflicted,
        _ if x == b'A' || y == b'A' => StatusKind::Added,
        _ if x == b'D' || y == b'D' => StatusKind::Deleted,
        _ => StatusKind::Modified,
    }
}

// ── branch / worktree（M8: ブランチ横断の完成形） ──

/// 現在のブランチ名（`git rev-parse --abbrev-ref HEAD`）。detached HEAD / repo 外は `None`。
pub fn git_current_branch(dir: &Path) -> Option<String> {
    git_current_branch_on(&LocalHost, dir)
}

pub fn git_current_branch_on(host: &dyn Host, dir: &Path) -> Option<String> {
    let output = run_git(host, dir, ["rev-parse", "--abbrev-ref", "HEAD"]).ok()?;
    if !output.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty() && name != "HEAD").then_some(name)
}

/// linked worktree 間で共通な Git directory。Fleet の Repository ID は worktree root
/// ではなくこれを使い、同じ repository から切った TaskSpace を確実に束ねる。
pub fn git_common_dir_on(host: &dyn Host, dir: &Path) -> Option<PathBuf> {
    let output = run_git(
        host,
        dir,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()
    .or_else(|| run_git(host, dir, ["rev-parse", "--git-common-dir"]).ok())?;
    if !output.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    Some(if path.is_absolute() {
        path
    } else {
        dir.join(path)
    })
}

/// `root` が linked worktree（`git worktree add` で作った作業ツリー）か。メインの作業ツリーは
/// git dir と共通の git dir が同じ、linked は別（`.git/worktrees/<name>`）。repo 外は `false`。
/// 両方とも git が `--path-format=absolute` で解決した値なのでそのまま比べられる。手元だけは
/// シンボリックリンクの差（macOS の `/var` → `/private/var` など）を正規化して比べる（リモートの
/// パスを手元で正規化しない）。
pub fn is_linked_worktree_on(host: &dyn Host, root: &Path) -> bool {
    let Some(common) = git_common_dir_on(host, root) else {
        return false;
    };
    let Ok(output) = run_git(
        host,
        root,
        ["rev-parse", "--path-format=absolute", "--git-dir"],
    ) else {
        return false;
    };
    if !output.success() {
        return false;
    }
    let git_dir = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    if git_dir.as_os_str().is_empty() || git_dir == common {
        return false;
    }
    if host.is_remote() {
        return true;
    }
    let canonical = |path: &Path| paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical(&git_dir) != canonical(&common)
}

/// メインの作業ツリーの root（linked worktree から統合先を引く）。共通の git dir の親＝`<repo>/.git` の
/// `<repo>`。bare リポジトリ（共通の git dir が `.git` でない）や repo 外は `None`。
pub fn main_worktree_root_on(host: &dyn Host, dir: &Path) -> Option<PathBuf> {
    let common = git_common_dir_on(host, dir)?;
    if common.file_name()? != ".git" {
        return None;
    }
    common.parent().map(Path::to_path_buf)
}

/// UI / CLI / MCP が同じ TaskSpace ID を生成するための共有実装。
pub fn stable_worktree_id_on(host: &dyn Host, root: &Path) -> String {
    let identity = format!("{}\0{}", host.id(), root.display());
    let hash = identity.bytes().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    format!("space-{hash:016x}")
}

pub fn repository_id_on(host: &dyn Host, root: &Path) -> String {
    git_repository_id_on(host, root).unwrap_or_else(|| format!("{}:{}", host.id(), root.display()))
}

/// git リポジトリの中なら、その repository ID（[`repository_id_on`] と同じ値）。repo 外は `None`
/// （root の代用を返さない＝「git だと確かめられた値」だけが欲しい読み直し用）。
pub fn git_repository_id_on(host: &dyn Host, root: &Path) -> Option<String> {
    let repository_root = git_common_dir_on(host, root)?;
    Some(format!("{}:{}", host.id(), repository_root.display()))
}

/// 現在の HEAD commit。Task 作成時の base と review 時の head を別に保持するために使う。
pub fn git_head_oid_on(host: &dyn Host, dir: &Path) -> Option<String> {
    let output = run_git(host, dir, ["rev-parse", "HEAD"]).ok()?;
    if !output.success() {
        return None;
    }
    let oid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!oid.is_empty()).then_some(oid)
}

/// ローカルブランチ名の一覧（現在ブランチを先頭に）。repo 外は空。
pub fn git_branches(dir: &Path) -> Vec<String> {
    git_branches_on(&LocalHost, dir)
}

pub fn git_branches_on(host: &dyn Host, dir: &Path) -> Vec<String> {
    let output = run_git(host, dir, ["branch", "--format=%(refname:short)"]);
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.success() {
        return Vec::new();
    }
    let mut branches: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    if let Some(current) = git_current_branch_on(host, dir) {
        // 現在ブランチを先頭へ（キーが false=0 で先頭）。
        branches.sort_by_key(|branch| *branch != current);
    }
    branches
}

/// worktree の 1 項目（作業ツリーのパス + チェックアウト中のブランチ）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
}

/// worktree の一覧（`git worktree list --porcelain`）。repo 外は空。
pub fn git_worktrees(dir: &Path) -> Vec<GitWorktree> {
    git_worktrees_on(&LocalHost, dir)
}

pub fn git_worktrees_on(host: &dyn Host, dir: &Path) -> Vec<GitWorktree> {
    let output = run_git(host, dir, ["worktree", "list", "--porcelain"]);
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut list = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    let flush =
        |path: &mut Option<PathBuf>, branch: &mut Option<String>, list: &mut Vec<GitWorktree>| {
            if let Some(taken) = path.take() {
                list.push(GitWorktree {
                    path: taken,
                    branch: branch.take(),
                });
            }
        };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            flush(&mut path, &mut branch, &mut list);
            path = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("branch ") {
            branch = Some(rest.trim_start_matches("refs/heads/").to_string());
        }
    }
    flush(&mut path, &mut branch, &mut list);
    list
}

/// ブランチを in-place で切り替える（`git switch`）。作業ツリーが dirty だと失敗し得る。
pub fn switch_branch(dir: &Path, branch: &str) -> Result<()> {
    switch_branch_on(&LocalHost, dir, branch)
}

pub fn switch_branch_on(host: &dyn Host, dir: &Path, branch: &str) -> Result<()> {
    let output = run_git(host, dir, ["switch", branch]).context("git switch の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "ブランチ切替に失敗: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// [`sync_current_branch_on`] の結果。呼び出し側（+ Task）は FastForwarded の時だけ toast する。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchSyncOutcome {
    /// upstream へ早送りした（取り込んだコミット数付き）。
    FastForwarded { branch: String, commits: u64 },
    /// fetch はしたが既に最新だった。
    UpToDate,
    /// 同期の対象外または安全に進められない状態（理由はログ/デバッグ用の固定文字列）:
    /// detached / upstream 無し / fetch 失敗（オフライン含む）/ dirty / diverged。
    Skipped(&'static str),
}

/// worktree を切る前の「土台の鮮度」対策（2026-08-30・Orca の default branch 自動同期を参考）:
/// checked-out ブランチを upstream へ fast-forward する。①fetch ②clean 確認 ③ff-only の順で、
/// **どの段階で無理でも黙って諦める**（オフラインや fork 状態で worktree 作成を止めない）。
/// merge/rebase を勝手にしない＝早送りだけ。dirty なら fetch 止まり（作業ツリーに触らない）。
pub fn sync_current_branch_on(host: &dyn Host, dir: &Path) -> BranchSyncOutcome {
    // detached HEAD（rebase 中・タグ checkout 等）は対象外。
    let branch = match run_git(host, dir, ["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(output) if output.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => return BranchSyncOutcome::Skipped("head"),
    };
    if branch.is_empty() || branch == "HEAD" {
        return BranchSyncOutcome::Skipped("detached");
    }
    // fetch（credential 対話で固まらないよう GIT_TERMINAL_PROMPT=0）。remote 未設定もここで落ちる。
    let fetched = run_git_with_env(
        host,
        dir,
        ["fetch", "--quiet"],
        &[("GIT_TERMINAL_PROMPT", "0")],
    );
    match fetched {
        Ok(output) if output.success() => {}
        _ => return BranchSyncOutcome::Skipped("fetch"),
    }
    // upstream 有無 + ahead/behind + dirty を 1 呼び出しで（`## main...origin/main [behind 2]`）。
    let status_output = match run_git(host, dir, ["status", "--porcelain", "--branch"]) {
        Ok(output) if output.success() => String::from_utf8_lossy(&output.stdout).to_string(),
        _ => return BranchSyncOutcome::Skipped("status"),
    };
    if !status_output
        .lines()
        .next()
        .is_some_and(|first| first.contains("..."))
    {
        return BranchSyncOutcome::Skipped("no-upstream");
    }
    let status = parse_status_branch(&status_output);
    if status.dirty {
        return BranchSyncOutcome::Skipped("dirty");
    }
    if status.behind == 0 {
        return BranchSyncOutcome::UpToDate;
    }
    if status.ahead > 0 {
        return BranchSyncOutcome::Skipped("diverged");
    }
    let merged = run_git(host, dir, ["merge", "--ff-only", "--quiet", "@{upstream}"]);
    match merged {
        Ok(output) if output.success() => BranchSyncOutcome::FastForwarded {
            branch,
            commits: status.behind as u64,
        },
        _ => BranchSyncOutcome::Skipped("ff"),
    }
}

/// 既存ブランチの worktree を作る（`git worktree add <path> <branch>`）。
pub fn add_worktree(dir: &Path, path: &Path, branch: &str) -> Result<()> {
    add_worktree_on(&LocalHost, dir, path, branch)
}

pub fn add_worktree_on(host: &dyn Host, dir: &Path, path: &Path, branch: &str) -> Result<()> {
    let path = path.to_string_lossy().into_owned();
    let output = run_git(host, dir, ["worktree", "add", path.as_str(), branch])
        .context("git worktree add の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "worktree 作成に失敗: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Fleet の `+ Task` 用: 現在の HEAD から新規 branch と linked worktree を一度に作る。
/// 通常の「既存 branch を開く」[`add_worktree_on`] と混ぜず、既定操作が必ず隔離されるようにする。
pub fn create_task_worktree_on(
    host: &dyn Host,
    dir: &Path,
    path: &Path,
    branch: &str,
) -> Result<()> {
    add_task_worktree_on(host, dir, path, Some(branch), "HEAD")
}

/// Task の worktree を切り出す。`new_branch` が Some なら `start` から新しいブランチを切り、None なら
/// 既にあるブランチ `start` の worktree を作る。リポジトリに `task_sparse`（[`repository_task_sparse_on`]）が
/// あれば、そのフォルダ（と根のファイル）だけを取り出す sparse checkout（cone）にする（O20・A24）。
/// sparse の設定に失敗したら全部を取り出して続ける（空の worktree を残さない）。
fn add_task_worktree_on(
    host: &dyn Host,
    dir: &Path,
    path: &Path,
    new_branch: Option<&str>,
    start: &str,
) -> Result<()> {
    let sparse = repository_task_sparse_on(host, dir);
    let path_text = path.to_string_lossy().into_owned();
    let mut args: Vec<&str> = vec!["worktree", "add"];
    if !sparse.is_empty() {
        args.push("--no-checkout");
    }
    if let Some(branch) = new_branch {
        args.extend(["-b", branch]);
    }
    args.extend([path_text.as_str(), start]);
    let output = run_git(host, dir, args).context("Task worktree の作成に失敗")?;
    anyhow::ensure!(
        output.success(),
        "Task worktree の作成に失敗: {}",
        git_fail_message(&output)
    );
    if sparse.is_empty() {
        return Ok(());
    }
    // 新しい worktree の中の git は、その worktree を開き直した host で（SSH の host は開いた project の
    // 外を cwd にできない）。
    let worktree_host = host
        .host_for_project(path)
        .context("Task worktree を開けない")?;
    let mut set: Vec<&str> = vec!["sparse-checkout", "set", "--cone"];
    set.extend(sparse.iter().map(String::as_str));
    let configured =
        run_git(worktree_host.as_ref(), path, set).is_ok_and(|output| output.success());
    if !configured {
        eprintln!(
            "task_sparse を設定できないので全部を取り出します: {}",
            path.display()
        );
    }
    let branch = new_branch.unwrap_or(start);
    let output = run_git(worktree_host.as_ref(), path, ["checkout", "-q", branch])
        .context("Task worktree の取り出しに失敗")?;
    anyhow::ensure!(
        output.success(),
        "Task worktree の取り出しに失敗: {}",
        git_fail_message(&output)
    );
    Ok(())
}

/// リポジトリの `.necoder/settings.json` の `task_sparse`（O20・A24）: 新しい Task の worktree に取り出す
/// フォルダ（根からの相対パス・cone）。空・無い・読めない = 全部。`..` を含む物・`-` で始まる物は捨てる。
pub fn repository_task_sparse_on(host: &dyn Host, root: &Path) -> Vec<String> {
    repository_folder_list_on(host, root, "task_sparse")
}

/// リポジトリの `.necoder/settings.json` の `task_shared`（O20・A05）: 新しい Task の worktree に、統合先の
/// 同じ場所のフォルダへのリンクを置くフォルダ（根からの相対パス）。`node_modules`・`.venv` のように作り直すと
/// 重く、git が無視している物に使う。読み方は `task_sparse` と同じで、`.git` の中は捨てる。
pub fn repository_task_shared_on(host: &dyn Host, root: &Path) -> Vec<String> {
    repository_folder_list_on(host, root, "task_shared")
        .into_iter()
        .filter(|entry| entry.split('/').next() != Some(".git"))
        .collect()
}

/// `.necoder/settings.json` の `key` にあるフォルダの並び（根からの相対・区切りは `/`）。空・無い・読めない
/// = 空。`..` を含む物・`-` で始まる物は捨てる。
fn repository_folder_list_on(host: &dyn Host, root: &Path, key: &str) -> Vec<String> {
    let Ok(content) = host.read_file(&root.join(".necoder").join("settings.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&content.bytes) else {
        return Vec::new();
    };
    let Some(entries) = value.get(key).and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(|entry| {
            entry
                .trim()
                .replace('\\', "/")
                .trim_matches('/')
                .to_string()
        })
        .filter(|entry| {
            !entry.is_empty()
                && !entry.starts_with('-')
                && !entry.split('/').any(|part| part == "..")
        })
        .collect()
}

/// IntegrationSpace から見た Task branch の merge 可否。`git merge-tree` なので index / worktree を
/// 一切変更せず、Conflict Radar から安全に呼べる。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergePreview {
    pub clean: bool,
    pub detail: String,
}

pub fn preview_merge_on(
    host: &dyn Host,
    integration_dir: &Path,
    branch: &str,
) -> Result<MergePreview> {
    let output = run_git(
        host,
        integration_dir,
        ["merge-tree", "--write-tree", "HEAD", branch],
    )
    .context("merge preview の実行に失敗")?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok(MergePreview {
        clean: output.success(),
        detail: if stderr.is_empty() { stdout } else { stderr },
    })
}

/// `base` に取り込まれていない HEAD 側のコミット数（`git rev-list --count base..HEAD`）。
/// worktree 削除の確認で「消したら**どこにも残らない**コミットが何件あるか」を示すために使う。
/// base が解決できない（未 push の孤立ブランチ等）場合は 0 を返さず None ＝「数えられない」を区別する。
pub fn git_unmerged_count_on(host: &dyn Host, dir: &Path, base: &str) -> Option<usize> {
    let output = run_git(host, dir, ["rev-list", "--count", &format!("{base}..HEAD")]).ok()?;
    if !output.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// 統合の下見で競合した（O19）。[`integrate_branch_on`] がこれを入れたエラーを返し、UI は
/// `downcast_ref` で見分けて「競合を直させる」（Task のエージェントに頼む）を出す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflicts {
    /// 競合したファイル（リポジトリの根からの相対パス・git の綴り）。
    pub paths: Vec<String>,
    /// git の出力（統合の下見の結果・画面とトーストに出す）。
    pub detail: String,
}

impl std::fmt::Display for MergeConflicts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "競合のため統合できません: {}", self.detail)
    }
}

impl std::error::Error for MergeConflicts {}

/// `branch` を統合先（`integration_dir` の HEAD）へ取り込んだら競合するファイル（O19）。書き込みは
/// しない（`git merge-tree --write-tree`）。調べられなければ空。
pub fn merge_conflict_paths_on(
    host: &dyn Host,
    integration_dir: &Path,
    branch: &str,
) -> Vec<String> {
    match run_git(
        host,
        integration_dir,
        [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "HEAD",
            branch,
        ],
    ) {
        Ok(output) => merge_tree_conflicts(&String::from_utf8_lossy(&output.stdout)),
        Err(_) => Vec::new(),
    }
}

/// `git merge-tree --write-tree --name-only` の出力から競合したファイルを読む: 1 行目は木の OID、
/// 続いて空行までが競合したファイル（同じファイルは 1 回だけ）。競合が無ければ OID の 1 行だけ。
fn merge_tree_conflicts(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// 統合先の手元の変更のために断った統合（2026-10-03）。[`integrate_branch_on`] がこれを入れたエラーを
/// 返し、UI は `downcast_ref` で見分けて、ファイルを名指しした自分の言葉の文を出す（この crate は i18n を
/// 知らない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockingLocalChanges {
    pub reason: BlockingReason,
    /// 断る理由になったファイル（リポジトリの根からの相対パス・git の綴り・名前順）。
    pub paths: Vec<String>,
}

/// 統合先の手元の変更で統合を断った理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockingReason {
    /// ステージした変更がある。重なりに関係なく断る: 統合が途中で失敗した時の中止（`git merge --abort`
    /// = `reset --merge` 相当）は、ステージした変更を元に戻せないことがある。git の merge（ort）も
    /// index が HEAD と同じでなければ始めない。
    Staged,
    /// 統合が触るファイルを手元で変えている。または、統合がファイルを足すパスに未追跡のファイルがある。
    Overlapping,
}

/// [`BlockingLocalChanges`] の文（CLI・MCP・台帳に出る）に並べるファイルの数。残りは数だけ出す。
const BLOCKING_PATHS_SHOWN: usize = 10;

impl std::fmt::Display for BlockingLocalChanges {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headline = match self.reason {
            BlockingReason::Staged => {
                "統合先にステージした変更があるため統合できません（コミットするかステージを解除してください）"
            }
            BlockingReason::Overlapping => {
                "統合先の手元の変更が統合と重なるため統合できません（コミットするか退けてください）"
            }
        };
        let shown: Vec<&str> = self
            .paths
            .iter()
            .take(BLOCKING_PATHS_SHOWN)
            .map(String::as_str)
            .collect();
        write!(formatter, "{headline}: {}", shown.join(", "))?;
        let rest = self.paths.len().saturating_sub(BLOCKING_PATHS_SHOWN);
        if rest > 0 {
            write!(formatter, ", 他 {rest} ファイル")?;
        }
        Ok(())
    }
}

impl std::error::Error for BlockingLocalChanges {}

/// 統合先の手元の変更（`git status`・パスはリポジトリの根からの相対・git の綴り）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct LocalChanges {
    /// ステージした変更（index が HEAD と違う。競合中と `git add -N` も含む）。
    staged: Vec<String>,
    /// 追跡しているファイルの、作業ツリーだけの変更（変更・削除・種類の変更）。
    unstaged: Vec<String>,
    /// 未追跡のファイル（`--untracked-files=all` なのでフォルダではなく 1 ファイルずつ）。
    untracked: Vec<String>,
}

impl LocalChanges {
    fn is_empty(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty() && self.untracked.is_empty()
    }
}

/// 統合先の手元の変更を読む。読めなければエラー（統合を止める側に倒す。[`git_status_on`] は読めないと
/// 空＝変更なしを返すので、統合の判定には使わない）。
fn local_changes_on(host: &dyn Host, dir: &Path) -> Result<LocalChanges> {
    let output = run_git(
        host,
        dir,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--no-renames",
            "-z",
        ],
    )
    .context("git status の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "統合先の変更を読めない: {}",
        git_fail_message(&output)
    );
    Ok(parse_local_changes(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

/// `git status --porcelain=v1 -z --no-renames` を [`LocalChanges`] に分ける。XY の X = index・Y = 作業ツリー。
fn parse_local_changes(stdout: &str) -> LocalChanges {
    let mut changes = LocalChanges::default();
    for entry in stdout.split('\0') {
        // レイアウト: XY + ' ' + path（`-z` は path をクォートしない）。
        let bytes = entry.as_bytes();
        if bytes.len() < 4 || bytes[2] != b' ' {
            continue;
        }
        let path = entry[3..].to_string();
        match (bytes[0], bytes[1]) {
            (b'?', b'?') => changes.untracked.push(path),
            (b'!', b'!') => {}
            // `git add -N`（中身の無い印だけを index に置いた）は ` A`。index が HEAD と違い、git の merge も断る。
            (b' ', b'A') => changes.staged.push(path),
            (b' ', _) => changes.unstaged.push(path),
            _ => changes.staged.push(path),
        }
    }
    changes
}

/// 統合が触るパス（2026-10-03）: 統合先の HEAD と `branch` の分岐点から `branch` までの差分。分岐点が
/// 複数ある（criss-cross）時は全部の和。merge が作業ツリーに書くのはこの内側だけ（統合先も同じ変更を
/// 持っていれば書かないので、git の線より少し広い）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct IntegrationTouches {
    /// 統合が変える・消す・足すパスの全部。
    paths: BTreeSet<String>,
    /// そのうち `branch` が足したパス（未追跡のファイルとの重なりはこれだけで見る）。
    added: BTreeSet<String>,
}

fn integration_touches_on(
    host: &dyn Host,
    integration_dir: &Path,
    branch: &str,
) -> Result<IntegrationTouches> {
    let output = run_git(
        host,
        integration_dir,
        ["merge-base", "--all", "HEAD", branch],
    )
    .context("git merge-base の実行に失敗")?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let bases: Vec<&str> = stdout.split_whitespace().collect();
    anyhow::ensure!(
        output.success() && !bases.is_empty(),
        "統合が触るファイルを調べられません（統合先と {branch} の分岐点が無い）: {}",
        git_fail_message(&output)
    );
    let mut touches = IntegrationTouches::default();
    for base in bases {
        let output = run_git(
            host,
            integration_dir,
            [
                "--no-optional-locks",
                "diff",
                "--name-status",
                "--no-renames",
                "-z",
                base,
                branch,
                "--",
            ],
        )
        .context("git diff の実行に失敗")?;
        anyhow::ensure!(
            output.success(),
            "統合が触るファイルを調べられません: {}",
            git_fail_message(&output)
        );
        for (kind, path) in parse_name_status(&String::from_utf8_lossy(&output.stdout)) {
            if kind == StatusKind::Added {
                touches.added.insert(path.clone());
            }
            touches.paths.insert(path);
        }
    }
    Ok(touches)
}

/// 統合と重なる手元の変更（名前順）: 統合が触るファイルの作業ツリーだけの変更と、統合が足すパスと
/// ぶつかる未追跡のファイル。git の merge が「上書きされる」と断る所と同じ線に引く。
fn overlapping_local_changes(local: &LocalChanges, touches: &IntegrationTouches) -> Vec<String> {
    let unstaged = local
        .unstaged
        .iter()
        .filter(|path| touches.paths.contains(path.as_str()));
    let untracked = local
        .untracked
        .iter()
        .filter(|path| untracked_collides(path, &touches.added));
    unstaged
        .chain(untracked)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// 未追跡のファイル `path` と、統合が足すパスがぶつかるか: 同じパス・`path/…` を足す（ファイルの場所に
/// フォルダを作る）・`path` の上のフォルダの場所にファイルを足す。後の 2 つも git の merge は断る。
/// `--untracked-files=all` でも入れ子の git リポジトリは `dir/` とフォルダで出るので、フォルダとして比べる
/// （その中に統合がファイルを足すなら重なり。git は同じ名前が無ければ黙って書き込むが、人の別の
/// リポジトリの中へは書かない側に倒す）。
fn untracked_collides(path: &str, added: &BTreeSet<String>) -> bool {
    let path = path.trim_end_matches('/');
    if added.contains(path) {
        return true;
    }
    let folder = format!("{path}/");
    if added
        .range(folder.clone()..)
        .next()
        .is_some_and(|next| next.starts_with(&folder))
    {
        return true;
    }
    path.match_indices('/')
        .any(|(index, _)| added.contains(&path[..index]))
}

/// 始まった merge を中止する（`git merge --abort`）。git が始める前に断った時（`MERGE_HEAD` が無い）は
/// 戻す物が無いので何もしない。
fn abort_started_merge_on(host: &dyn Host, dir: &Path) -> Result<()> {
    let merging = run_git(host, dir, ["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .context("git rev-parse の実行に失敗")?;
    if !merging.success() {
        return Ok(());
    }
    let output =
        run_git(host, dir, ["merge", "--abort"]).context("git merge --abort の実行に失敗")?;
    anyhow::ensure!(output.success(), "{}", git_fail_message(&output));
    Ok(())
}

/// 明示的に merge-ready となった Task を IntegrationSpace へ統合する。統合先に手元の変更があっても、
/// 統合が触るファイルと重ならなければ統合し、手元の変更はそのまま残す（git の merge は統合が触らない
/// ファイルを書かない・stash は使わない・2026-10-03）。断るのは、ステージした変更がある時・下見
/// （[`preview_merge_on`]）で競合する時・手元の変更が統合と重なる時（未追跡のファイルは、統合が同じ
/// パスにファイルを足す時だけ）。merge 自体が失敗したら、始まった merge を中止して戻す。
/// 競合した時のエラーは [`MergeConflicts`]（競合したファイルが分かった時だけ）、手元の変更で断った時は
/// [`BlockingLocalChanges`] を持つ。
pub fn integrate_branch_on(
    host: &dyn Host,
    integration_dir: &Path,
    branch: &str,
) -> Result<String> {
    let local = local_changes_on(host, integration_dir)?;
    if !local.staged.is_empty() {
        return Err(anyhow::Error::new(BlockingLocalChanges {
            reason: BlockingReason::Staged,
            paths: local.staged,
        }));
    }
    let preview = preview_merge_on(host, integration_dir, branch)?;
    if !preview.clean {
        let paths = merge_conflict_paths_on(host, integration_dir, branch);
        anyhow::ensure!(
            !paths.is_empty(),
            "競合のため統合できません: {}",
            preview.detail
        );
        return Err(anyhow::Error::new(MergeConflicts {
            paths,
            detail: preview.detail,
        }));
    }
    if !local.is_empty() {
        let touches = integration_touches_on(host, integration_dir, branch)?;
        let paths = overlapping_local_changes(&local, &touches);
        if !paths.is_empty() {
            return Err(anyhow::Error::new(BlockingLocalChanges {
                reason: BlockingReason::Overlapping,
                paths,
            }));
        }
    }
    let message = format!("Integrate {branch}");
    let output = run_git(
        host,
        integration_dir,
        ["merge", "--no-ff", branch, "-m", message.as_str()],
    )
    .context("git merge の実行に失敗")?;
    if !output.success() {
        let detail = git_fail_message(&output);
        abort_started_merge_on(host, integration_dir)
            .with_context(|| format!("統合に失敗し、merge の中止にも失敗しました: {detail}"))?;
        anyhow::bail!("統合に失敗したため merge を中止しました: {detail}");
    }
    git_head_oid_on(host, integration_dir).context("統合後の HEAD を取得できない")
}

/// worktree を削除（`git worktree remove [--force] <path>`）。dirty だと非 force で git が拒否＝安全側。
/// メインの作業ツリーは git が拒否する（呼び手はレールから外すへ倒す）。
pub fn remove_worktree(dir: &Path, path: &Path, force: bool) -> Result<()> {
    remove_worktree_on(&LocalHost, dir, path, force)
}

pub fn remove_worktree_on(host: &dyn Host, dir: &Path, path: &Path, force: bool) -> Result<()> {
    let path = path.to_string_lossy().into_owned();
    let args: &[&str] = if force {
        &["worktree", "remove", "--force", path.as_str()]
    } else {
        &["worktree", "remove", path.as_str()]
    };
    let output =
        run_git(host, dir, args.iter().copied()).context("git worktree remove の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "worktree 削除に失敗: {}",
        git_fail_message(&output)
    );
    Ok(())
}

/// `target`（linked worktree）を持つリポジトリの本体作業ツリー（`git worktree list` の先頭側で `target` 以外）。
/// `git worktree remove` は対象ツリーの中からは叩けないので、削除はここを cwd にする。見つからなければ `None`
/// （`target` 自身が本体＝消せない）。
pub fn main_worktree_of_on(host: &dyn Host, target: &Path) -> Option<PathBuf> {
    git_worktrees_on(host, target)
        .into_iter()
        .map(|worktree| worktree.path)
        .find(|path| path != target)
}

/// linked worktree `target` を本体作業ツリー `main` から消し（`--force`）、`branch` があればそれも消す（`-D`）。
///
/// `host` は `target` を開いた host でよい。SSH では Task の worktree は「root = その worktree」の host で開いて
/// おり、daemon は root の外（本体作業ツリー）を cwd にしたコマンドを「path is outside remote project」で断る。
/// そこで本体の root を project として開いた host（[`Host::host_for_project`]）に持ち替えて git を叩く。
/// 開いた host は本体の root の中しか扱わないので、root 外拒否そのものは緩めない（手元の host は同じ物が返る）。
pub fn remove_worktree_from_main_on(
    host: &dyn Host,
    main: &Path,
    target: &Path,
    branch: Option<&str>,
) -> Result<()> {
    let main_host = host
        .host_for_project(main)
        .with_context(|| format!("本体の作業ツリーを開けない: {}", main.display()))?;
    remove_worktree_on(main_host.as_ref(), main, target, true)?;
    if let Some(branch) = branch {
        delete_branch_on(main_host.as_ref(), main, branch, true)?;
    }
    Ok(())
}

// ── git 基礎操作（stage / commit / push / pull / branch 作成・削除） ──
// すべて `git` CLI ラッパ。失敗は stderr（空なら stdout）を人間向けに返す。

/// 失敗した git コマンドの人間向けメッセージ（stderr 優先・空なら stdout。commit の
/// 「nothing to commit」等は stdout に出るため両対応）。
fn git_fail_message(output: &CommandOutput) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_string();
    }
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// 失敗した git / gh の出力（[`git_fail_message`]）を運ぶエラー。見出し（「コミットに失敗」等）は
/// `context` で重ねるので、`{error:#}` は従来どおり「見出し: 出力」になる。
/// UI は [`failure_output`] で出力だけを取り出し、自分の言葉の見出しに添える
/// （この crate は i18n を知らない）。フックで止まったコミットでは、ここにフックの出力が入る。
#[derive(Debug)]
pub struct CommandFailed {
    pub output: String,
}

impl std::fmt::Display for CommandFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.output)
    }
}

impl std::error::Error for CommandFailed {}

/// 成功でなければ、出力を [`CommandFailed`] に包んで見出しを重ねたエラーにする。
fn ensure_command_success(output: &CommandOutput, headline: &str) -> Result<()> {
    if output.success() {
        return Ok(());
    }
    Err(anyhow::Error::new(CommandFailed {
        output: git_fail_message(output),
    })
    .context(headline.to_string()))
}

/// エラーの「理由」（UI の見出しに添える部分）。git / gh が失敗したならその出力、
/// 起動できなかった等ならエラーの連鎖全体（`{error:#}`）。
pub fn failure_output(error: &anyhow::Error) -> String {
    match error.downcast_ref::<CommandFailed>() {
        Some(failed) => failed.output.clone(),
        None => format!("{error:#}"),
    }
}

/// 変更を index に上げる（`git add -- <path>`）。
pub fn stage_path(dir: &Path, path: &Path) -> Result<()> {
    stage_path_on(&LocalHost, dir, path)
}

pub fn stage_path_on(host: &dyn Host, dir: &Path, path: &Path) -> Result<()> {
    let path = path.to_string_lossy().into_owned();
    let output =
        run_git(host, dir, ["add", "--", path.as_str()]).context("git add の実行に失敗")?;
    ensure_command_success(&output, "stage に失敗")
}

/// 全変更を index に上げる（`git add -A`）。
pub fn stage_all(dir: &Path) -> Result<()> {
    stage_all_on(&LocalHost, dir)
}

pub fn stage_all_on(host: &dyn Host, dir: &Path) -> Result<()> {
    let output = run_git(host, dir, ["add", "-A"]).context("git add -A の実行に失敗")?;
    ensure_command_success(&output, "stage に失敗")
}

/// エクスプローラの「変更を破棄」（D16）の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardOutcome {
    /// HEAD の内容へ戻した（index も作業ツリーも）。
    Restored,
    /// git の管理外になった（未追跡・HEAD に無いまま add しただけのファイル）。git では中身を
    /// 戻す先が無いので、**ファイルを片付けるのは呼び出し側**（ゴミ箱へ入れる＝取り消せる形で）。
    Untracked,
}

/// 1 ファイルの変更を破棄して HEAD の状態へ戻す（`git restore --source=HEAD --staged --worktree`）。
/// HEAD に無いファイル（未追跡・add しただけ）は index から外すだけで [`DiscardOutcome::Untracked`]
/// を返す。競合中のファイルは破棄しない（どちらの内容を残すかは人が決める）。
pub fn discard_path_on(host: &dyn Host, dir: &Path, path: &Path) -> Result<DiscardOutcome> {
    let path_arg = path.to_string_lossy().into_owned();
    let output = run_git(
        host,
        dir,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--no-renames",
            "-z",
            "--",
            path_arg.as_str(),
        ],
    )
    .context("git status の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "変更を読めない: {}",
        git_fail_message(&output)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(entry) = stdout
        .split('\0')
        .find(|entry| entry.len() >= 4 && &entry[2..3] == " ")
    else {
        anyhow::bail!("変更が無い: {}", path.display());
    };
    let (index, worktree) = (entry.as_bytes()[0], entry.as_bytes()[1]);
    match classify_status(index, worktree) {
        StatusKind::Untracked => return Ok(DiscardOutcome::Untracked),
        StatusKind::Conflicted => {
            anyhow::bail!("競合中のファイルは破棄しない: {}", path.display())
        }
        _ => {}
    }
    if index == b'A' {
        let output = run_git(
            host,
            dir,
            ["rm", "--cached", "--quiet", "--", path_arg.as_str()],
        )
        .context("git rm --cached の実行に失敗")?;
        anyhow::ensure!(
            output.success(),
            "index から外せない: {}",
            git_fail_message(&output)
        );
        return Ok(DiscardOutcome::Untracked);
    }
    let output = run_git(
        host,
        dir,
        [
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
            path_arg.as_str(),
        ],
    )
    .context("git restore の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "変更を破棄できない: {}",
        git_fail_message(&output)
    );
    Ok(DiscardOutcome::Restored)
}

/// index から下ろす（`git restore --staged -- <path>`）。
pub fn unstage_path(dir: &Path, path: &Path) -> Result<()> {
    unstage_path_on(&LocalHost, dir, path)
}

pub fn unstage_path_on(host: &dyn Host, dir: &Path, path: &Path) -> Result<()> {
    let path = path.to_string_lossy().into_owned();
    let output = run_git(host, dir, ["restore", "--staged", "--", path.as_str()])
        .context("git restore --staged の実行に失敗")?;
    ensure_command_success(&output, "unstage に失敗")
}

/// staged 変更をコミット（`git commit -m <message>`）。message 空・staged 無しは失敗。
/// 利用者の明示操作なので**フックを走らせる**（pre-commit / commit-msg が止めたらその出力が
/// [`CommandFailed`] に入る）。
pub fn commit(dir: &Path, message: &str) -> Result<()> {
    commit_on(&LocalHost, dir, message)
}

pub fn commit_on(host: &dyn Host, dir: &Path, message: &str) -> Result<()> {
    anyhow::ensure!(!message.trim().is_empty(), "コミットメッセージが空");
    let output = run_git_user_action(host, dir, ["commit", "-m", message])
        .context("git commit の実行に失敗")?;
    ensure_command_success(&output, "コミットに失敗")
}

/// 新しいブランチを作って切り替え（`git switch -c <name>`）。既存名なら失敗。
pub fn create_branch(dir: &Path, name: &str) -> Result<()> {
    create_branch_on(&LocalHost, dir, name)
}

pub fn create_branch_on(host: &dyn Host, dir: &Path, name: &str) -> Result<()> {
    anyhow::ensure!(!name.trim().is_empty(), "ブランチ名が空");
    let output =
        run_git(host, dir, ["switch", "-c", name]).context("git switch -c の実行に失敗")?;
    ensure_command_success(&output, "ブランチ作成に失敗")
}

/// ブランチを削除（`git branch -d`; `force` で `-D`）。現在ブランチは git が拒否する。
pub fn delete_branch(dir: &Path, name: &str, force: bool) -> Result<()> {
    delete_branch_on(&LocalHost, dir, name, force)
}

pub fn delete_branch_on(host: &dyn Host, dir: &Path, name: &str, force: bool) -> Result<()> {
    let flag = if force { "-D" } else { "-d" };
    let output =
        run_git(host, dir, ["branch", flag, name]).context("git branch -d の実行に失敗")?;
    anyhow::ensure!(
        output.success(),
        "ブランチ削除に失敗: {}",
        git_fail_message(&output)
    );
    Ok(())
}

/// 現在ブランチを push（`git push`）。upstream 未設定なら `-u origin <branch>` で再試行
/// （初回 push の定番動線）。remote が無ければ失敗を返す。
/// 利用者の明示操作なので**フックを走らせる**（pre-push が止めたらその出力が [`CommandFailed`] に入る）。
pub fn push(dir: &Path) -> Result<()> {
    push_on(&LocalHost, dir)
}

pub fn push_on(host: &dyn Host, dir: &Path) -> Result<()> {
    let output = run_git_user_action(host, dir, ["push"]).context("git push の実行に失敗")?;
    if output.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("has no upstream") || stderr.contains("--set-upstream") {
        let branch = git_current_branch_on(host, dir)
            .context("push: 現在ブランチが取得できない（detached HEAD?）")?;
        let retry = run_git_user_action(
            host,
            dir,
            ["push", "--set-upstream", "origin", branch.as_str()],
        )
        .context("git push --set-upstream の実行に失敗")?;
        return ensure_command_success(&retry, "push に失敗");
    }
    ensure_command_success(&output, "push に失敗")
}

/// upstream から pull（`git pull --ff-only`）。fast-forward できなければ失敗（安全側・merge しない）。
pub fn pull(dir: &Path) -> Result<()> {
    pull_on(&LocalHost, dir)
}

pub fn pull_on(host: &dyn Host, dir: &Path) -> Result<()> {
    let output = run_git(host, dir, ["pull", "--ff-only"]).context("git pull の実行に失敗")?;
    ensure_command_success(&output, "pull に失敗")
}

// ── GitHub 連携（M8: `gh` CLI 経由。git と同じ host 上で動かす＝remote repo でも同じ動線） ──

/// `gh` を `dir` で実行する（git と同じく host 経由）。
fn run_gh<I, S>(host: &dyn Host, dir: &Path, args: I) -> Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    host.run_command(&CommandSpec::new("gh", dir).args(args))
}

/// origin リモートが GitHub なら `owner/repo` を返す（PR ボタンの表示判定に使う）。GitHub 以外は `None`。
pub fn github_slug(dir: &Path) -> Option<String> {
    github_slug_on(&LocalHost, dir)
}

pub fn github_slug_on(host: &dyn Host, dir: &Path) -> Option<String> {
    let output = run_git(host, dir, ["remote", "get-url", "origin"]).ok()?;
    if !output.success() {
        return None;
    }
    parse_github_slug(String::from_utf8_lossy(&output.stdout).trim())
}

/// GitHub の remote URL から `owner/repo` を取り出す（https / ssh 両形式）。テスト可能な純関数。
fn parse_github_slug(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let slug = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = slug.split('/');
    let owner = parts.next().filter(|part| !part.is_empty())?;
    let repo = parts.next().filter(|part| !part.is_empty())?;
    // owner/repo の 2 段ちょうどだけ受ける（余分な段は弾く）。
    parts.next().is_none().then(|| format!("{owner}/{repo}"))
}

/// 現在ブランチから PR 作成ページをブラウザで開く（`gh pr create --web`）。
/// ブラウザ側で内容確認して作成＝安全側（in-app 入力は不要）。
pub fn create_pr(dir: &Path) -> Result<()> {
    create_pr_on(&LocalHost, dir)
}

pub fn create_pr_on(host: &dyn Host, dir: &Path) -> Result<()> {
    let output = run_gh(host, dir, ["pr", "create", "--web"])
        .context("gh pr create の実行に失敗（gh 未導入？）")?;
    ensure_command_success(&output, "PR 作成に失敗")
}

/// 現在ブランチの PR をブラウザで開く（無ければリポジトリのトップを開く）。
pub fn open_pr_web(dir: &Path) -> Result<()> {
    open_pr_web_on(&LocalHost, dir)
}

pub fn open_pr_web_on(host: &dyn Host, dir: &Path) -> Result<()> {
    // まず現在ブランチの PR。無ければ repo トップ。
    if run_gh(host, dir, ["pr", "view", "--web"])
        .map(|output| output.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    let output = run_gh(host, dir, ["repo", "view", "--web"])
        .context("gh repo view の実行に失敗（gh 未導入？）")?;
    ensure_command_success(&output, "リポジトリを開けません")
}

// ── AI コミットメッセージ生成（M8: AI-agent-native。既定のエージェントの CLI に diff を渡す） ──

/// tracked 変更（`git diff HEAD`）を既定のエージェントの CLI に渡してコミットメッセージを 1 本生成する。
/// `template` = 既定のエージェントの一発生成テンプレート（[`oneshot_text_on`]・Claude Code / Codex）。
/// 差分なし / CLI 未導入 / 失敗時は Err。host 経由なので remote でも（CLI があれば）動く。
pub fn ai_commit_message_on(host: &dyn Host, dir: &Path, template: &str) -> Result<String> {
    let output = run_git(host, dir, ["diff", "HEAD"]).context("git diff を実行できません")?;
    ensure_command_success(&output, "差分を取れません")?;
    let diff = String::from_utf8_lossy(&output.stdout).to_string();
    anyhow::ensure!(!diff.trim().is_empty(), "差分が無い（先に stage/編集を）");
    let message = oneshot_text_on(host, dir, &diff, template, COMMIT_MESSAGE_PROMPT)?;
    anyhow::ensure!(!message.trim().is_empty(), "生成結果が空");
    Ok(message.trim().to_string())
}

/// worktree の一望情報（⌘O ダッシュボード・M12-12）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorktreeStatus {
    /// upstream より進んでいるコミット数。
    pub ahead: usize,
    /// upstream より遅れているコミット数。
    pub behind: usize,
    /// 未コミットの変更があるか。
    pub dirty: bool,
}

/// worktree の ahead/behind と dirty を 1 コマンドで取る（`git status --short --branch`）。
pub fn worktree_status_on(host: &dyn Host, dir: &Path) -> Result<WorktreeStatus> {
    // run_git 経由で `.git/config` ハードニング（fsmonitor/hooks/ext 無効化）を通す。
    let output = run_git(host, dir, ["status", "--short", "--branch"])
        .context("git status を実行できません")?;
    anyhow::ensure!(
        output.success(),
        "git status に失敗: {}",
        git_fail_message(&output)
    );
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(parse_status_branch(&stdout))
}

/// `git status --short --branch` の出力をパースする（pure・テスト用に分離）。
/// 先頭行 `## main...origin/main [ahead 1, behind 2]` + 残り行数 = dirty。
fn parse_status_branch(stdout: &str) -> WorktreeStatus {
    let mut status = WorktreeStatus::default();
    let mut lines = stdout.lines();
    if let Some(first) = lines.next() {
        if let Some(bracket) = first.find('[') {
            let inside = first[bracket + 1..].trim_end_matches(']');
            for part in inside.split(',') {
                let part = part.trim();
                if let Some(count) = part.strip_prefix("ahead ") {
                    status.ahead = count.trim().parse().unwrap_or(0);
                } else if let Some(count) = part.strip_prefix("behind ") {
                    status.behind = count.trim().parse().unwrap_or(0);
                }
            }
        }
    }
    status.dirty = lines.any(|line| !line.trim().is_empty());
    status
}

/// 選択コードを自然言語の指示で書き換える（⌘I インライン編集・M12-8）。
/// 既定のエージェントの CLI（`template`・[`oneshot_text_on`]）に「指示 + 対象コード」を**一時ファイル経由**で
/// 渡し、書き換え後のコードだけを受け取る。指示・コードはファイル経由なので shell 引用の心配が無い。
/// host 経由なので remote でも（CLI があれば）動く。
pub fn inline_rewrite_on(
    host: &dyn Host,
    dir: &Path,
    instruction: &str,
    code: &str,
    template: &str,
) -> Result<String> {
    // 指示は 1 行に正規化（ペイロードの構造を単純に保つ）。
    let instruction = instruction.replace(['\n', '\r'], " ");
    let payload = format!("指示: {instruction}\n--- 対象コード ---\n{code}");
    let text = oneshot_text_on(host, dir, &payload, template, INLINE_REWRITE_PROMPT)?;
    // 末尾改行は元コードに合わせる（LLM は末尾改行を付けがち → 差分ノイズを消す）。
    let text = if code.ends_with('\n') {
        format!("{}\n", text.trim_end_matches('\n'))
    } else {
        text.trim_end_matches('\n').to_string()
    };
    anyhow::ensure!(!text.trim().is_empty(), "生成結果が空");
    Ok(text)
}

/// 自然言語からシェルコマンドを 1 行生成する（⌘I ターミナル同型・M12-8）。
/// 生成コマンドは**挿入のみ**（実行は呼び出し側でユーザーの Enter に委ねる）。
pub fn inline_command_on(
    host: &dyn Host,
    dir: &Path,
    instruction: &str,
    template: &str,
) -> Result<String> {
    let instruction = instruction.replace(['\n', '\r'], " ");
    let payload = format!("やりたいこと: {instruction}");
    let text = oneshot_text_on(host, dir, &payload, template, INLINE_COMMAND_PROMPT)?;
    // 最初の非空行だけ（複数行で返ってきても 1 コマンドに絞る）。
    let command = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_string();
    anyhow::ensure!(!command.is_empty(), "生成結果が空");
    Ok(command)
}

/// 会話の冒頭から簡潔なスレッドタイトルを1行もらう（AI 自動命名・#6）。
/// `inline_command_on` と同型（一時ファイル経由で shell 引用を回避・host 経由なので remote でも動く）。
/// 失敗（CLI 未導入・空応答）は `Err`。呼び出し側は静かに既定名のままにする。
pub fn name_thread_on(
    host: &dyn Host,
    dir: &Path,
    excerpt: &str,
    template: &str,
) -> Result<String> {
    oneshot_line_on(host, dir, excerpt, template, THREAD_TITLE_PROMPT, 24)
}

// necoder が自分の用事で既定のエージェントの CLI（`claude -p` / `codex exec`）に渡す決まった指示。
// 引用符 / $ / バッククォートを含めない（sh -c の二重引用符に素で埋めるため）。

/// インライン編集（[`inline_rewrite_on`]）の指示。
const INLINE_REWRITE_PROMPT: &str =
    "入力の最初の行にある指示に従って、対象コードの区切り行より後のコードを書き換えて。\
    出力は書き換え後のコード全体だけ。前置き・説明・コードフェンスは出力しない。\
    インデントと空行は元のスタイルを保つ。";

/// コマンド生成（[`inline_command_on`]）の指示。
const INLINE_COMMAND_PROMPT: &str = "入力のやりたいことを実現するシェルコマンドを1行だけ出力して。\
    対象は macOS の zsh。説明・前置き・コードフェンスは出力しない。";

/// AI コミットメッセージ（[`ai_commit_message_on`]）の指示。
const COMMIT_MESSAGE_PROMPT: &str =
    "この git diff を読んで簡潔なコミットメッセージを日本語で1本だけ出力して。\
    1行目に要約、変更が複数なら空行のあと箇条書きで本文。\
    前置き・説明・引用符・コードブロックは付けず、メッセージ本文だけを出力して。";

/// スレッドの自動命名（[`name_thread_on`]）の指示。
const THREAD_TITLE_PROMPT: &str = "入力はエージェントとの会話の冒頭です。この会話に短いタイトルを付けて。\
    日本語・18文字以内・体言止め・記号や引用符や句読点や番号は付けない・タイトルだけを1行で出力して。";

/// necoder が自分の用事（インライン編集・コマンド生成・命名・コミットメッセージ・今日の計画）で
/// エージェントの CLI に渡す指示。これらの会話はエージェントの会話の一覧（ACP `session/list`）にも
/// 載るので、履歴ビューはこの頭で見分けて出さない（O15）。
pub fn helper_prompts() -> [&'static str; 5] {
    [
        INLINE_REWRITE_PROMPT,
        INLINE_COMMAND_PROMPT,
        THREAD_TITLE_PROMPT,
        COMMIT_MESSAGE_PROMPT,
        todos::DAILY_PLAN_PROMPT,
    ]
}

/// 汎用の 1 行生成（スレッド命名・Tier 2 遷移スナップショット要約が共用・FLEET-CONTROL-PLAN P4）。
/// [`oneshot_text_on`] の結果から最初の非空行を取り、引用符を外して `max_chars` で切る。
pub fn oneshot_line_on(
    host: &dyn Host,
    dir: &Path,
    input: &str,
    template: &str,
    prompt: &str,
    max_chars: usize,
) -> Result<String> {
    let text = oneshot_text_on(host, dir, input, template, prompt)?;
    // 最初の非空行・前後の引用符/括弧/空白を除去・max_chars で clamp（LLM の饒舌さ対策）。
    let line: String = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '「' | '」' | '『' | '』' | '　' | ' '))
        .chars()
        .take(max_chars)
        .collect();
    anyhow::ensure!(!line.trim().is_empty(), "oneshot の結果が空");
    Ok(line.trim().to_string())
}

/// 汎用の一発生成（コミットメッセージ・インライン編集・コマンド生成・今日の計画・命名・要約が共用）。
/// `input` を一時ファイルに書いて既定のエージェントの CLI の stdin に流し、出力の全文を返す
/// （``` フェンスは外す）。
///
/// `template` = 既定のエージェントごとの shell テンプレート（`AgentKind::oneshot`・{prompt}=指示・
/// {excerpt}=入力ファイル・{out}=最終メッセージ出力先）。stdout にクリーンな結果が載るよう各 CLI 差を
/// 吸収する（claude -p は素で stdout・codex exec は agent 実行で stdout が汚いため --output-last-message + cat）。
/// `prompt` に引用符 / $ / バッククォートを含めないこと（sh -c の二重引用符に素で埋める）。
pub fn oneshot_text_on(
    host: &dyn Host,
    dir: &Path,
    input: &str,
    template: &str,
    prompt: &str,
) -> Result<String> {
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let temp = PathBuf::from(format!("/tmp/necoder-oneshot-{unix_ms}.txt"));
    let out = PathBuf::from(format!("/tmp/necoder-oneshot-{unix_ms}.out"));
    host.write_file(&temp, input.as_bytes(), host::WriteCondition::Any)
        .context("oneshot の一時ファイル作成に失敗")?;
    let body = template
        .replace("{prompt}", prompt)
        .replace("{excerpt}", &temp.display().to_string())
        .replace("{out}", &out.display().to_string());
    let script = format!(
        "{body}; status=$?; rm -f {temp} {out}; exit $status",
        temp = temp.display(),
        out = out.display()
    );
    // スクリプト本体が POSIX 構文（パイプ・`$?`・`rm -f`）なので、シェルを差し替えるだけでは動かない。
    // Windows ローカルでは明示的に断る（WINDOWS-PORT.md §D3）。
    anyhow::ensure!(
        host.has_posix_shell(),
        "この機能は POSIX シェル前提のため Windows ではまだ使えません"
    );
    let output = host
        .run_command(&host.shell_script(script.as_str(), dir))
        .context("生成の実行に失敗（既定のエージェントの CLI 未導入？）")?;
    anyhow::ensure!(
        output.success(),
        "生成に失敗: {}",
        git_fail_message(&output)
    );
    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    // Claude Code は API の失敗を終了コード 0 のまま stdout に書く。答えとして使わない。
    anyhow::ensure!(
        !raw.trim_start().starts_with("API Error:"),
        "生成に失敗: {}",
        raw.trim()
    );
    Ok(strip_code_fence(&raw))
}

/// 出力が ``` フェンスで包まれていたら中身だけ取り出す（そのままなら素通し）。
fn strip_code_fence(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.starts_with("```") {
        return trimmed.to_string();
    }
    let mut lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() >= 2 && lines.last().is_some_and(|line| line.trim() == "```") {
        lines.pop();
        lines.remove(0);
        return lines.join("\n");
    }
    trimmed.to_string()
}

/// コミットパネル用の 1 変更（staged / unstaged を分離して持つ。同一ファイルが両方に出得る）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingChange {
    pub path: PathBuf,
    /// index 側（staged）の状態。変更なしは `None`。
    pub staged: Option<StatusKind>,
    /// worktree 側（unstaged）の状態。変更なしは `None`。
    pub unstaged: Option<StatusKind>,
}

/// working-tree の変更を staged / unstaged 別に読む（コミットパネル用）。返すパスは**絶対**。
/// `git_status` は色分け用に XY を 1 状態へ畳むが、こちらは index / worktree を分けて持つ。
pub fn git_changes(dir: &Path) -> Vec<WorkingChange> {
    git_changes_on(&LocalHost, dir)
}

/// `base` から作業ツリーまでに変わったファイル 1 件（Task の「変更」ペインと `+N −M` 用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    /// **絶対**パス（`git_changes` と同じ流儀。開く側が worktree を知らなくてよい）。
    pub path: PathBuf,
    pub kind: StatusKind,
    /// 増減行数。バイナリは 0/0（git が `-` を返す）。
    pub added: usize,
    pub deleted: usize,
}

/// `base` から作業ツリーまでの変更ファイル一覧（`git diff --numstat` + `--name-status`）。
/// コミット済みの分も未コミットの分も含む＝「この Task が base から何を変えたか」。untracked は
/// git の diff に出ないので含まない（呼び出し側が `git_status` の Untracked を足す）。取れなければ `None`。
pub fn git_diff_files_on(host: &dyn Host, dir: &Path, base: &str) -> Option<Vec<DiffFile>> {
    let repo = git_repo_root_on(host, dir)?;
    let run = |format: &str| {
        run_git(
            host,
            &repo,
            ["--no-optional-locks", "diff", format, "--no-renames", "-z", base],
        )
        .ok()
        .filter(|output| output.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).to_string())
    };
    let counts = parse_numstat(&run("--numstat")?);
    let kinds = parse_name_status(&run("--name-status")?);
    Some(
        kinds
            .into_iter()
            .map(|(kind, path)| {
                let (added, deleted) = counts
                    .iter()
                    .find(|(_, _, candidate)| candidate == &path)
                    .map_or((0, 0), |(added, deleted, _)| (*added, *deleted));
                DiffFile {
                    path: repo.join(&path),
                    kind,
                    added,
                    deleted,
                }
            })
            .collect(),
    )
}

/// `--numstat -z`: `<added>\t<deleted>\t<path>\0` の繰り返し。バイナリは `-\t-\t<path>`（0/0 で持つ）。
fn parse_numstat(text: &str) -> Vec<(usize, usize, String)> {
    text.split('\0')
        .filter_map(|entry| {
            let mut fields = entry.splitn(3, '\t');
            let added = fields.next()?;
            let deleted = fields.next()?;
            let path = fields.next()?;
            Some((
                added.parse().unwrap_or(0),
                deleted.parse().unwrap_or(0),
                path.to_string(),
            ))
        })
        .collect()
}

/// `--name-status -z`: `<letter>\0<path>\0` の繰り返し（`--no-renames` なので 1 件 = 2 要素）。
fn parse_name_status(text: &str) -> Vec<(StatusKind, String)> {
    let mut fields = text.split('\0');
    let mut files = Vec::new();
    while let (Some(letter), Some(path)) = (fields.next(), fields.next()) {
        let kind = match letter.chars().next() {
            Some('A') => StatusKind::Added,
            Some('D') => StatusKind::Deleted,
            Some('U') => StatusKind::Conflicted,
            Some(_) => StatusKind::Modified,
            None => continue,
        };
        files.push((kind, path.to_string()));
    }
    files
}

pub fn git_changes_on(host: &dyn Host, dir: &Path) -> Vec<WorkingChange> {
    let Some(repo) = git_repo_root_on(host, dir) else {
        return Vec::new();
    };
    let output = run_git(
        host,
        &repo,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--no-renames",
            "-z",
        ],
    );
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut changes = Vec::new();
    for entry in stdout.split('\0') {
        if entry.len() < 4 || &entry[2..3] != " " {
            continue;
        }
        let path = &entry[3..];
        if path.ends_with('/') {
            continue; // untracked ディレクトリは配下ファイルで拾う
        }
        let bytes = entry.as_bytes();
        let staged = index_status(bytes[0]);
        let unstaged = worktree_status(bytes[1]);
        if staged.is_none() && unstaged.is_none() {
            continue;
        }
        changes.push(WorkingChange {
            path: repo.join(path),
            staged,
            unstaged,
        });
    }
    changes
}

/// index 側 1 文字を `StatusKind` へ（' ' と '?' は「index に変更なし」→ `None`）。
fn index_status(x: u8) -> Option<StatusKind> {
    match x {
        b' ' | b'?' => None,
        b'A' => Some(StatusKind::Added),
        b'D' => Some(StatusKind::Deleted),
        b'U' => Some(StatusKind::Conflicted),
        _ => Some(StatusKind::Modified),
    }
}

/// worktree 側 1 文字を `StatusKind` へ（' ' は `None`、'?' は Untracked）。
fn worktree_status(y: u8) -> Option<StatusKind> {
    match y {
        b' ' => None,
        b'?' => Some(StatusKind::Untracked),
        b'A' => Some(StatusKind::Added),
        b'D' => Some(StatusKind::Deleted),
        b'U' => Some(StatusKind::Conflicted),
        _ => Some(StatusKind::Modified),
    }
}

// ── git graph（M8: コミットグラフ。色による方向感覚＝レーン色をパレットに乗せる） ──

/// git graph の 1 行（ログ + レーン割当済み）。描画は右角（railway）方式で線＝矩形に落とす。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCommit {
    pub short_hash: String,
    pub summary: String,
    /// ref ラベル（`HEAD -> main`, `origin/main`, タグ等）。
    pub refs: Vec<String>,
    /// コミットの点が乗るレーン。
    pub dot_lane: usize,
    /// この行の上半分に伸びる縦線のレーン（上の行から降りてくる線）。
    pub lanes_in: Vec<usize>,
    /// この行の下半分に伸びる縦線のレーン（下の行へ降りる線）。
    pub lanes_out: Vec<usize>,
    /// 点（dot_lane）と横で結ぶ相手レーン（分岐＝第2親 / 合流＝子の収束）。
    pub connectors: Vec<usize>,
}

/// ログ解析前の生コミット（親・要約・ref）。レーン割当の入力。
struct RawCommit {
    hash: String,
    parents: Vec<String>,
    summary: String,
    refs: Vec<String>,
}

/// 直近 `limit` 件のコミットグラフを返す（`git log` → レーン割当）。repo 外は空。
pub fn git_log_graph(dir: &Path, limit: usize) -> Vec<GraphCommit> {
    git_log_graph_on(&LocalHost, dir, limit)
}

pub fn git_log_graph_on(host: &dyn Host, dir: &Path, limit: usize) -> Vec<GraphCommit> {
    let count = format!("-n{limit}");
    let output = run_git(
        host,
        dir,
        [
            "--no-optional-locks",
            "log",
            count.as_str(),
            // topo 順で「子は必ず親より前」を保証（レーン割当の前提）＝ git log --graph と同じ並び。
            "--topo-order",
            // %h=短縮hash %p=短縮親 %s=要約 %D=ref名。0x1f 区切り・行=コミット。
            "--pretty=format:%h%x1f%p%x1f%s%x1f%D",
        ],
    );
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut raws = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\u{1f}');
        let hash = match parts.next() {
            Some(hash) if !hash.is_empty() => hash.to_string(),
            _ => continue,
        };
        let parents = parts
            .next()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let summary = parts.next().unwrap_or("").to_string();
        let refs = parts
            .next()
            .unwrap_or("")
            .split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
        raws.push(RawCommit {
            hash,
            parents,
            summary,
            refs,
        });
    }
    layout_graph(&raws)
}

/// レーン割当（git log --graph 相当の縦レーン + 分岐/合流コネクタ）。テスト可能な純関数。
fn layout_graph(raws: &[RawCommit]) -> Vec<GraphCommit> {
    // lanes[l] = そのレーンが次に描くのを待っている commit hash（無ければ空）。
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut result = Vec::with_capacity(raws.len());

    for raw in raws {
        let lanes_in: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, lane)| lane.as_ref().map(|_| i))
            .collect();

        // 点のレーン: このコミットを待っているレーン。無ければ空きレーン（＝ブランチ先端）。
        let dot_lane = match lanes
            .iter()
            .position(|lane| lane.as_deref() == Some(raw.hash.as_str()))
        {
            Some(lane) => lane,
            None => match lanes.iter().position(Option::is_none) {
                Some(lane) => lane,
                None => {
                    lanes.push(None);
                    lanes.len() - 1
                }
            },
        };

        let mut connectors = Vec::new();

        // 同じ hash を待つ他レーンを dot_lane へ畳む（複数の子が合流）。
        for (index, lane) in lanes.iter_mut().enumerate() {
            if index != dot_lane && lane.as_deref() == Some(raw.hash.as_str()) {
                *lane = None;
                connectors.push(index);
            }
        }

        // 第1親は同じレーンを継続。親が無ければ根（レーンを空ける）。
        match raw.parents.first() {
            Some(first) => lanes[dot_lane] = Some(first.clone()),
            None => lanes[dot_lane] = None,
        }
        // 第2親以降は別レーンへ（既に待っていれば再利用・無ければ空き・無ければ新設）。
        for parent in raw.parents.iter().skip(1) {
            let target = lanes
                .iter()
                .position(|lane| lane.as_deref() == Some(parent.as_str()))
                .or_else(|| lanes.iter().position(Option::is_none))
                .unwrap_or_else(|| {
                    lanes.push(None);
                    lanes.len() - 1
                });
            lanes[target] = Some(parent.clone());
            connectors.push(target);
        }

        // 末尾の空きレーンを畳む（幅を詰める。中間の空きは位置維持のため残す）。
        while lanes.last() == Some(&None) {
            lanes.pop();
        }

        let lanes_out: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, lane)| lane.as_ref().map(|_| i))
            .collect();

        result.push(GraphCommit {
            short_hash: raw.hash.clone(),
            summary: raw.summary.clone(),
            refs: raw.refs.clone(),
            dot_lane,
            lanes_in,
            lanes_out,
            connectors,
        });
    }
    result
}

/// gutter diff の 1 ハンク種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Modified,
    Removed,
}

/// gutter diff の 1 ハンク。`new_range` は**現在バッファ側の行範囲**（0 始まり半開）＝ガター描画のキー。
/// `Removed` は `new_range` が空（`n..n`）＝行 n の境界に削除マーカーを出す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_range: std::ops::Range<u32>,
    pub new_range: std::ops::Range<u32>,
    pub kind: HunkKind,
}

/// `file`（絶対パス）の HEAD 版テキスト。`HEAD:./<name>`（cwd 相対）で subdir でも正しく引く。
/// HEAD に無い（新規/未追跡）or repo 外なら `None`。
fn head_blob_on(host: &dyn Host, dir: &Path, name: &OsStr) -> Option<String> {
    blob_at_on(host, dir, "HEAD", Path::new(name))
}

/// `rev` 時点の `dir/<relative>` のテキスト（`git show <rev>:./<relative>`・cwd 相対）。
/// その rev に無い・repo 外・`rev` がオプションに見える（`-` 始まり）なら `None`。
fn blob_at_on(host: &dyn Host, dir: &Path, rev: &str, relative: &Path) -> Option<String> {
    if rev.is_empty() || rev.starts_with('-') {
        return None;
    }
    let spec = format!("{rev}:./{}", relative_display(relative));
    let output = run_git(host, dir, ["--no-optional-locks", "show", spec.as_str()]).ok()?;
    output
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `file`（絶対パス）の HEAD 版 vs 現在テキストを行単位で diff。HEAD が無ければ空
/// （新規/未追跡は tree/tab の色で示すのでガターは静かにする）。
pub fn buffer_diff(file: &Path, current: &str) -> Vec<DiffHunk> {
    buffer_diff_on(&LocalHost, file, current)
}

pub fn buffer_diff_on(host: &dyn Host, file: &Path, current: &str) -> Vec<DiffHunk> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Vec::new();
    };
    match head_blob_on(host, dir, name) {
        Some(head) => diff_hunks(&head, current),
        None => Vec::new(),
    }
}

/// HEAD テキスト vs 現在テキストの行 diff（imara-diff・Histogram）。テスト可能な純関数。
pub fn diff_hunks(head_text: &str, current: &str) -> Vec<DiffHunk> {
    use imara_diff::intern::InternedInput;
    use imara_diff::sources::lines_with_terminator;
    use imara_diff::Algorithm;
    // CRLF を LF へ正規化（さもないと改行差だけで全行 Modified になる）。
    let head = normalize_newlines(head_text);
    let current = normalize_newlines(current);
    let input = InternedInput::new(
        lines_with_terminator(head.as_str()),
        lines_with_terminator(current.as_str()),
    );
    imara_diff::diff(Algorithm::Histogram, &input, HunkCollector::default())
}

fn normalize_newlines(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n")
    } else {
        text.to_string()
    }
}

/// [`Worktree::all_files`] の host 直呼び版（背景スレッド用・Worktree は Rc なので Send できない）。
/// 表示・絞り込み用の相対パス文字列。**Windows でも `/` 区切りに揃える**。
///
/// この文字列は ⌘P の絞り込み・タブの表示・検索結果の見出しに出る。ユーザーは `/` で打つし、
/// mac / Linux と同じ文字列になるので設定やスナップショットも揃う（VSCode と同じ流儀）。
/// `PathBuf::from("src/main.rs")` は Windows でも正しく解決されるため、戻す側の心配も要らない。
fn relative_display(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

pub fn all_files_on(host: &dyn Host, root: &Path, limit: usize) -> Vec<(PathBuf, String)> {
    let mut files = host
        .list_files(root, limit)
        .unwrap_or_default()
        .into_iter()
        .map(|path| {
            let relative = relative_display(path.strip_prefix(root).unwrap_or(&path));
            (path, relative)
        })
        .collect::<Vec<_>>();
    // ツリーと同じ自然順（`item2` < `item10`・D16）。⌘P の空クエリと同点の並びがこれになる。
    files.sort_by(|a, b| natural_name_cmp(&a.1, &b.1));
    files
}

/// ⌘P の 2 回目（D19）: [`all_files_on`] が返さなかったファイル（主に gitignore で隠れたもの）を、
/// **浅いものから順に**（幅優先）最大 `limit` 件集める。`listed` = 1 回目で出したパス（除く）。
///
/// `node_modules` や `target` のような巨大な無視フォルダの奥まで同じ重さで辿ると、`.env` や
/// `build/` 直下のような「たまに開きたいもの」へ届く前に上限を使い切るので、深さ順にする。
/// `.git` とシンボリックリンクは辿らない（循環を避ける）。local のみ。
pub fn ignored_files_local(
    root: &Path,
    listed: &std::collections::HashSet<PathBuf>,
    limit: usize,
) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(directory) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue; // 読めないフォルダ（権限など）は飛ばす
        };
        let mut entries = entries.flatten().collect::<Vec<_>>();
        entries.sort_by(|left, right| {
            natural_name_cmp(
                &left.file_name().to_string_lossy(),
                &right.file_name().to_string_lossy(),
            )
        });
        for entry in entries {
            if entry.file_name() == ".git" {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                queue.push_back(path);
            } else if kind.is_file() && !listed.contains(&path) {
                let relative = relative_display(path.strip_prefix(root).unwrap_or(&path));
                found.push((path, relative));
                if found.len() >= limit {
                    return found;
                }
            }
        }
    }
    found
}

/// HEAD のファイル内容（テキスト）。無ければ None（新規ファイル等）。M11 diff タブ/hunk 操作用。
pub fn head_text_on(host: &dyn Host, file: &Path) -> Option<String> {
    let (dir, name) = (file.parent()?, file.file_name()?);
    head_blob_on(host, dir, name)
}

/// `file`（絶対パス）の `rev` 時点のテキスト（`git show <rev>:<path>` 相当）。その rev に無い・
/// repo 外・読めないなら `None`。親フォルダごと消えていても、残っている祖先から引く
/// （削除されたファイルの diff を出すため）。
pub fn rev_text_on(host: &dyn Host, file: &Path, rev: &str) -> Option<String> {
    let mut anchor = file.parent()?;
    while !host.metadata(anchor).is_ok_and(|metadata| metadata.is_dir) {
        anchor = anchor.parent()?;
    }
    let relative = file.strip_prefix(anchor).ok()?;
    blob_at_on(host, anchor, rev, relative)
}

/// diff タブの比較相手（左側）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffBase {
    /// HEAD（ソース管理パネルの行・開いているファイルの diff）。
    Head,
    /// 任意の commit。Fleet の Task は worktree を切った時点の commit（`TaskSpace.base_oid`）と比べる
    /// ＝エージェントがコミット済みの変更も出る。
    Commit(String),
}

impl DiffBase {
    /// git に渡す rev。
    pub fn rev(&self) -> &str {
        match self {
            DiffBase::Head => "HEAD",
            DiffBase::Commit(oid) => oid,
        }
    }

    /// 見出し・タブ題名に出す比較相手（`HEAD` / 短い SHA）。
    pub fn label(&self) -> String {
        match self {
            DiffBase::Head => "HEAD".to_string(),
            DiffBase::Commit(oid) => oid.chars().take(7).collect(),
        }
    }
}

/// 1 ファイルを base と作業ツリー（またはバッファ）で比べた結果（diff タブの中身の元）。
/// 本文は `@@` 行から始まる unified diff。見出し行（`---` / `+++`）は UI が自分の言葉で付ける
/// （この crate は i18n を知らない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDiff {
    /// 両方に在って中身が違う。
    Modified(String),
    /// base に無く、今は在る（全行が追加）。
    Added(String),
    /// base に在って、作業ツリーから消えた（全行が削除）。
    Deleted(String),
    /// base と同じ（改行コードの違いだけも同じ扱い）。
    Unchanged,
    /// base にも作業ツリーにも無い。
    Missing,
}

/// `file` を `base` 時点と比べる。`current` は今の中身で、`None` は「作業ツリーから消えている」。
pub fn diff_file_on(
    host: &dyn Host,
    file: &Path,
    base: &DiffBase,
    current: Option<&str>,
) -> FileDiff {
    match (rev_text_on(host, file, base.rev()), current) {
        (None, None) => FileDiff::Missing,
        (Some(old), None) => FileDiff::Deleted(unified_diff_body(&old, "").unwrap_or_default()),
        (None, Some(new)) => FileDiff::Added(unified_diff_body("", new).unwrap_or_default()),
        (Some(old), Some(new)) => match unified_diff_body(&old, new) {
            Some(body) => FileDiff::Modified(body),
            None => FileDiff::Unchanged,
        },
    }
}

/// テキスト同士の unified diff の本文（`@@` hunk 列・見出し行なし）。差分なしは None。
/// 改行コード（CRLF / LF）の違いだけでは差分にしない。
pub fn unified_diff_body(old_text: &str, new_text: &str) -> Option<String> {
    use imara_diff::intern::InternedInput;
    use imara_diff::sources::lines_with_terminator;
    use imara_diff::{Algorithm, UnifiedDiffBuilder};
    if old_text == new_text {
        return None;
    }
    let old_normalized = normalize_newlines(old_text);
    let new_normalized = normalize_newlines(new_text);
    let input = InternedInput::new(
        lines_with_terminator(old_normalized.as_str()),
        lines_with_terminator(new_normalized.as_str()),
    );
    let body = imara_diff::diff(
        Algorithm::Histogram,
        &input,
        UnifiedDiffBuilder::new(&input),
    );
    // imara-diff 0.1.8 の `UnifiedDiffBuilder` は各行の後ろに `\n` を足すが、`lines_with_terminator`
    // の行は改行を含むので、diff タブで 1 行おきに空行が挟まっていた。末尾の改行だけの変更も
    // 差分として拾いたいので入力は改行込みのまま、出力の二重改行だけを畳む（行は途中に改行を含まない）。
    let body = body.replace("\n\n", "\n");
    (!body.is_empty()).then_some(body)
}

/// 任意テキスト同士の unified diff（エージェント承認カードの「エディタで開く」・M12-6）。
/// 差分なしは None。
pub fn unified_diff_texts(old_text: &str, new_text: &str, name: &str) -> Option<String> {
    let body = unified_diff_body(old_text, new_text)?;
    Some(format!(
        "--- a/{name}（現在）\n+++ b/{name}（提案）\n{body}"
    ))
}

/// 任意テキスト同士の unified diff を、見出し（`---` / `+++` の行）を指定して作る
/// （`ne --diff <a> <b>` の 2 ファイル比較）。差分なしは None。
pub fn unified_diff_labeled(
    old_text: &str,
    new_text: &str,
    old_label: &str,
    new_label: &str,
) -> Option<String> {
    let body = unified_diff_body(old_text, new_text)?;
    Some(format!("--- {old_label}\n+++ {new_label}\n{body}"))
}

/// 1 hunk 分の unified diff（`git apply --cached` に食わせる形・M11-10 hunk stage）。
/// パスはリポジトリルート相対で書く。
pub fn hunk_patch_text(
    relative_path: &str,
    head_lines: &[&str],
    current_lines: &[&str],
    hunk: &DiffHunk,
) -> String {
    let old_start = hunk.old_range.start as usize;
    let old_len = hunk.old_range.len();
    let new_start = hunk.new_range.start as usize;
    let new_len = hunk.new_range.len();
    let mut body = String::new();
    for line in head_lines.iter().skip(old_start).take(old_len) {
        body.push('-');
        body.push_str(line);
        body.push('\n');
    }
    for line in current_lines.iter().skip(new_start).take(new_len) {
        body.push('+');
        body.push_str(line);
        body.push('\n');
    }
    format!(
        "--- a/{relative_path}\n+++ b/{relative_path}\n@@ -{},{} +{},{} @@\n{body}",
        old_start + 1,
        old_len,
        new_start + 1,
        new_len,
    )
}

/// パッチを index へ適用する（hunk 単位 stage・M11-10）。パッチは一時ファイル経由（host 汎用）。
pub fn apply_patch_to_index_on(host: &dyn Host, repo_root: &Path, patch: &str) -> Result<()> {
    let temp = repo_root.join(".git/necoder-hunk.patch");
    host.write_file(&temp, patch.as_bytes(), host::WriteCondition::Any)
        .context("パッチの書き込みに失敗")?;
    let temp_arg = temp.to_string_lossy().to_string();
    let result = run_git(
        host,
        repo_root,
        ["apply", "--cached", "--unidiff-zero", temp_arg.as_str()],
    );
    // 一時ファイルは成否に関わらず消す（remove_file は local のみ有効・失敗は無視）。
    let _ = std::fs::remove_file(&temp);
    result.map(|_| ()).context("git apply --cached に失敗")
}

/// [`blame_line_on`] の 1 行分。「未コミット」の文言は UI 側で i18n する
/// （この crate は依存方向の規律で i18n を知らない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlameLine {
    /// まだどのコミットにも属さない行。
    Uncommitted,
    /// "作者, YYYY-MM-DD • 要旨" の合成済みテキスト。
    Commit(String),
}

/// 1 行の blame（作者・日付・要旨・M11-11）。`line` は 1 始まり。
/// dirty バッファでは行ずれの近似になる（HEAD 基準）。失敗は None（表示しない）。
pub fn blame_line_on(host: &dyn Host, file: &Path, line: u32) -> Option<BlameLine> {
    let dir = file.parent()?;
    let repo = git_repo_root_on(host, dir)?;
    let file_arg = file.to_string_lossy().to_string();
    let range = format!("{line},{line}");
    let output = run_git(
        host,
        &repo,
        [
            "blame",
            "--porcelain",
            "-L",
            range.as_str(),
            "--",
            file_arg.as_str(),
        ],
    )
    .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    if text.starts_with("0000000") {
        return Some(BlameLine::Uncommitted);
    }
    let mut author = None;
    let mut time = None;
    let mut summary = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("author ") {
            author = Some(value.to_string());
        } else if let Some(value) = line.strip_prefix("author-time ") {
            time = value.parse::<i64>().ok();
        } else if let Some(value) = line.strip_prefix("summary ") {
            summary = Some(value.to_string());
        }
    }
    let (author, summary) = (author?, summary?);
    let date = time.map(format_unix_date).unwrap_or_default();
    Some(BlameLine::Commit(format!("{author}, {date} • {summary}")))
}

/// unix 秒 → "YYYY-MM-DD"（依存なしの civil 変換・Howard Hinnant のアルゴリズム）。
fn format_unix_date(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}")
}

// ── ツリーのファイル操作（M10・local のみ。remote 版は M13 の Host 拡張と一緒に） ──

/// 空ファイルを作る（既存ならエラー＝上書きしない）。
pub fn create_file_local(path: &Path) -> Result<()> {
    anyhow::ensure!(!path.exists(), "既に存在する: {}", path.display());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("親フォルダを作れない: {}", parent.display()))?;
    }
    std::fs::write(path, b"").with_context(|| format!("作成に失敗: {}", path.display()))
}

/// フォルダを作る（既存ならエラー）。
pub fn create_dir_local(path: &Path) -> Result<()> {
    anyhow::ensure!(!path.exists(), "既に存在する: {}", path.display());
    std::fs::create_dir_all(path).with_context(|| format!("作成に失敗: {}", path.display()))
}

/// リネーム/移動（移動先が既存ならエラー＝上書きしない）。
pub fn rename_local(from: &Path, to: &Path) -> Result<()> {
    anyhow::ensure!(!to.exists(), "移動先が既に存在する: {}", to.display());
    std::fs::rename(from, to)
        .with_context(|| format!("リネームに失敗: {} → {}", from.display(), to.display()))
}

/// 外部（Finder D&D 等）から `target_dir` の中へコピーする（ファイル/フォルダ再帰・
/// 同名が既に居ればエラー＝上書きしない）。元は動かさない（移動ではなくコピー＝安全側）。
pub fn copy_into_local(source: &Path, target_dir: &Path) -> Result<PathBuf> {
    let name = source
        .file_name()
        .with_context(|| format!("名前が取れない: {}", source.display()))?;
    let destination = target_dir.join(name);
    anyhow::ensure!(
        !destination.exists(),
        "既に存在する: {}",
        destination.display()
    );
    if source.is_dir() {
        copy_dir_recursive(source, &destination)?;
    } else {
        std::fs::copy(source, &destination)
            .with_context(|| format!("コピーに失敗: {}", source.display()))?;
    }
    Ok(destination)
}

/// 複製する。`name.ext` → `name copy.ext`（衝突したら `name copy 2.ext`…）。フォルダは再帰コピー。
pub fn duplicate_local(path: &Path) -> Result<PathBuf> {
    let parent = path.parent().context("親フォルダが無い")?;
    let stem = path.file_stem().and_then(OsStr::to_str).unwrap_or("copy");
    let extension = path.extension().and_then(OsStr::to_str);
    let mut candidate = None;
    for index in 0..100 {
        let name = match (index, extension) {
            (0, Some(ext)) => format!("{stem} copy.{ext}"),
            (0, None) => format!("{stem} copy"),
            (n, Some(ext)) => format!("{stem} copy {}.{ext}", n + 1),
            (n, None) => format!("{stem} copy {}", n + 1),
        };
        let target = parent.join(name);
        if !target.exists() {
            candidate = Some(target);
            break;
        }
    }
    let target = candidate.context("複製先の名前を決められない（copy が多すぎる）")?;
    if path.is_dir() {
        copy_dir_recursive(path, &target)?;
    } else {
        std::fs::copy(path, &target).with_context(|| format!("複製に失敗: {}", path.display()))?;
    }
    Ok(target)
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// OS のゴミ箱へ入れる（macOS: `/usr/bin/trash`、無ければ Finder 経由）。完全削除はしない。
pub fn trash_local(path: &Path) -> Result<()> {
    move_to_trash_local(path).map(|_location| ())
}

/// [`trash_local`] と同じくゴミ箱へ入れ、**ゴミ箱の中での場所**を返す（⌘Z で戻すため・H30）。
///
/// macOS 15 からの `/usr/bin/trash` は `NSFileManager trashItemAtURL:resultingItemURL:` を呼び、
/// `-v` を付けると標準出力へ `# Moved "<元>" to "<ゴミ箱の中>"` を書く（名前が重なると
/// ゴミ箱側で別名になるので、場所は出力から読むしかない）。Finder 経由（それより古い macOS）は
/// `delete` が返す項目から読む。どちらも読めなければ `None`（ゴミ箱には入ったが戻せない）。
pub fn move_to_trash_local(path: &Path) -> Result<Option<PathBuf>> {
    anyhow::ensure!(
        path.symlink_metadata().is_ok(),
        "存在しない: {}",
        path.display()
    );
    if Path::new("/usr/bin/trash").exists() {
        let output = child_process::command("/usr/bin/trash")
            .arg("-v")
            .arg(path)
            .output()
            .context("trash コマンドの起動に失敗")?;
        anyhow::ensure!(output.status.success(), "trash が失敗: {}", path.display());
        let printed = String::from_utf8_lossy(&output.stdout);
        return Ok(parse_trash_destination(&printed, path)
            .filter(|location| location.symlink_metadata().is_ok()));
    }
    // フォールバック: Finder に頼む（AppleScript）。戻り値（ゴミ箱の中の項目）のパスを出力させる。
    // パスの取り出しに失敗しても、ゴミ箱へ入れること自体は成功として扱う（`try` で包む）。
    let quoted = path
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let output = child_process::command("/usr/bin/osascript")
        .args([
            "-e",
            &format!(
                "tell application \"Finder\" to set trashedItem to delete POSIX file \"{quoted}\""
            ),
            "-e",
            "try",
            "-e",
            "return POSIX path of (trashedItem as alias)",
            "-e",
            "on error",
            "-e",
            "return \"\"",
            "-e",
            "end try",
        ])
        .output()
        .context("osascript の起動に失敗")?;
    anyhow::ensure!(
        output.status.success(),
        "Finder でのゴミ箱移動が失敗: {}",
        path.display()
    );
    let printed = String::from_utf8_lossy(&output.stdout);
    let location = printed.trim().trim_end_matches('/');
    Ok((!location.is_empty())
        .then(|| PathBuf::from(location))
        .filter(|location| location.symlink_metadata().is_ok()))
}

/// `/usr/bin/trash -v` の出力からゴミ箱の中での場所を読む。書式は `# Moved "<元>" to "<先>"`
/// （引用符はエスケープされない）。元のパスが分かっているので、その後ろを切り出す。
fn parse_trash_destination(printed: &str, original: &Path) -> Option<PathBuf> {
    let prefix = format!("# Moved \"{}\" to \"", original.display());
    printed.lines().find_map(|line| {
        let destination = match line.strip_prefix(prefix.as_str()) {
            Some(rest) => rest.strip_suffix('"')?,
            // 元の綴りが変わって出た場合（正規化など）は最後の `" to "` で切る。
            None => line
                .strip_prefix("# Moved \"")?
                .rsplit_once("\" to \"")?
                .1
                .strip_suffix('"')?,
        };
        (!destination.is_empty()).then(|| PathBuf::from(destination))
    })
}

/// [`reveal_in_finder_local`] のメニュー文言のキー（macOS = Finder / Windows = エクスプローラー）。
pub const REVEAL_LABEL_KEY: &str = if cfg!(target_os = "windows") {
    "explorer.ctx_reveal_windows"
} else {
    "explorer.ctx_reveal"
};

/// [`reveal_in_finder_local`] へ誘うトーストの文言のキー（[`REVEAL_LABEL_KEY`] と同じ出し分け）。
pub const REVEAL_TOAST_KEY: &str = if cfg!(target_os = "windows") {
    "toast.reveal_windows"
} else {
    "toast.reveal"
};

/// Finder で対象を表示（親フォルダを開いて選択状態にする）。macOS の `open -R` / Windows の
/// `explorer /select,`。
pub fn reveal_in_finder_local(path: &Path) -> Result<()> {
    anyhow::ensure!(path.exists(), "存在しない: {}", path.display());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        // explorer は `/select,"<パス>"` を 1 つの塊として読む。Rust の既定の引用では引数ごと
        // `"/select,C:\a b"` と包まれ、空白を含むパスが選択されないので、生のまま渡す。
        let path = windows_shell_path(path);
        child_process::command("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .status()
            .context("explorer の起動に失敗")?;
        // explorer は成功しても終了コード 1 を返すので、起動できたかだけを見る。
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let status = child_process::command("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .status()
            .context("open の起動に失敗")?;
        anyhow::ensure!(status.success(), "Finder 表示が失敗: {}", path.display());
        Ok(())
    }
}

/// OS の既定アプリで開く（ファイル=関連付けアプリ / フォルダ=Finder・エクスプローラー）。macOS の
/// `open` / Windows の `explorer`。
pub fn open_with_default_app_local(path: &Path) -> Result<()> {
    anyhow::ensure!(path.exists(), "存在しない: {}", path.display());
    #[cfg(target_os = "windows")]
    {
        child_process::command("explorer.exe")
            .arg(windows_shell_path(path))
            .status()
            .context("explorer の起動に失敗")?;
        // explorer は成功しても終了コード 1 を返すので、起動できたかだけを見る。
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let status = child_process::command("/usr/bin/open")
            .arg(path)
            .status()
            .context("open の起動に失敗")?;
        anyhow::ensure!(
            status.success(),
            "既定アプリでの起動が失敗: {}",
            path.display()
        );
        Ok(())
    }
}

/// explorer に渡すパス。エージェントが書いた `C:/Users/...` のような `/` 区切りを explorer は
/// 読めない（別の場所を開く）ので `\` に揃える。
#[cfg(target_os = "windows")]
fn windows_shell_path(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().replace('/', "\\"))
}

// ── ファイル監視（watch 基盤・M10） ──

/// worktree の再帰監視ハンドル。drop すると監視停止。
/// local は notify（FSEvents）、remote は Host 経由の poll（daemon push）。型は外に漏らさない。
pub struct Watch {
    _inner: WatchInner,
}

enum WatchInner {
    /// notify watcher は drop で監視停止するため保持のみ（read しない）。
    #[allow(dead_code)]
    Local(notify::RecommendedWatcher),
    /// remote: pump スレッドが HostWatch を所有。drop で stop を立てるとスレッドが抜け、
    /// HostWatch も drop されて daemon 側の監視も止まる。
    Remote {
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let WatchInner::Remote { stop } = &self._inner {
            stop.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

/// `root` 以下を再帰監視し、変化したパス群（**絶対パス**）をコールバックへ渡す。
/// - local: notify（macOS は FSEvents）。呼び出しは watcher スレッド。
/// - remote: Host の watch（M13・daemon poll → Event push）。相対パスを `root` 基準で絶対化して
///   渡す＝local と同じく開バッファのパスと突き合わせられる。
/// イベント種別は使わない（「そのパスで何かが起きた」の粒度）。UI 側は channel で受けて executor へ。
pub fn watch_root(
    host: &std::sync::Arc<dyn Host>,
    root: &Path,
    on_paths: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> Result<Watch> {
    if host.is_remote() {
        let host_watch = host
            .clone()
            .watch()
            .context("remote watch の開始に失敗")?
            .context("remote host が watch を返さない")?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pump_stop = stop.clone();
        let root = root.to_path_buf();
        std::thread::Builder::new()
            .name("necoder-remote-watch-pump".to_string())
            .spawn(move || {
                use std::sync::atomic::Ordering::Acquire;
                while !pump_stop.load(Acquire) {
                    match host_watch.recv_timeout(std::time::Duration::from_millis(500)) {
                        Ok(relative) => {
                            let absolute: Vec<PathBuf> =
                                relative.into_iter().map(|path| root.join(path)).collect();
                            if !absolute.is_empty() {
                                on_paths(absolute);
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        // sender が drop された後は recv_timeout が待機せず即時に返る。
                        // 切断を無視するとここが 1 core を使い切る busy loop になる。
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .context("remote watch pump thread spawn")?;
        return Ok(Watch {
            _inner: WatchInner::Remote { stop },
        });
    }

    use notify::Watcher as _;
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        if let Ok(event) = result {
            if !event.paths.is_empty() {
                on_paths(event.paths);
            }
        }
    })
    .context("ファイル監視の初期化に失敗")?;
    watcher
        .watch(root, notify::RecursiveMode::Recursive)
        .with_context(|| format!("ファイル監視を開始できない: {}", root.display()))?;
    Ok(Watch {
        _inner: WatchInner::Local(watcher),
    })
}

#[derive(Default)]
struct HunkCollector {
    hunks: Vec<DiffHunk>,
}

impl imara_diff::Sink for HunkCollector {
    type Out = Vec<DiffHunk>;
    fn process_change(&mut self, before: std::ops::Range<u32>, after: std::ops::Range<u32>) {
        let kind = if after.is_empty() {
            HunkKind::Removed
        } else if before.is_empty() {
            HunkKind::Added
        } else {
            HunkKind::Modified
        };
        self.hunks.push(DiffHunk {
            old_range: before,
            new_range: after,
            kind,
        });
    }
    fn finish(self) -> Self::Out {
        self.hunks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// watch イベントは無視ディレクトリ**配下のファイル**のパスで来る（`target/debug/x.d` 等）。
    /// ディレクトリ規則 `/target/` はそのパス自体には当たらないので、親を辿って判定する。
    /// 当たらないと cargo build のたびにツリー再構築 + git status が連打される（Windows で顕著）。
    #[test]
    fn is_ignored_covers_files_under_ignored_directories() {
        let root = std::env::temp_dir().join("necoder-is-ignored-test");
        let worktree = Worktree::trusted(LocalHost::shared(), root.clone());
        worktree.set_ignore_source("/target/\n*.log\n");
        assert!(worktree.is_ignored(&root.join("target")));
        assert!(worktree.is_ignored(&root.join("target").join("debug").join("deps").join("x.d")));
        assert!(worktree.is_ignored(&root.join("src").join("a.log")));
        assert!(!worktree.is_ignored(&root.join("src").join("main.rs")));
        // ルート外のパス（別ドライブ・兄弟ディレクトリ）でも panic しない。
        assert!(!worktree.is_ignored(&std::env::temp_dir().join("elsewhere").join("x.rs")));
    }

    /// diff タブの本文は 1 行 = 1 行（UnifiedDiffBuilder は行ごとに改行を足すので、改行つきの行を
    /// 渡すと全行の後ろに空行が挟まっていた）。承認カードの diff と `ne --diff` が同じ関数を通る。
    #[test]
    fn unified_diff_has_one_line_per_diff_line() {
        let diff = unified_diff_labeled("same\nold\n", "same\nnew\n", "a/left", "b/right")
            .expect("差分がある");
        assert_eq!(
            diff,
            "--- a/left\n+++ b/right\n@@ -1,2 +1,2 @@\n same\n-old\n+new\n"
        );
        // CRLF も同じ形になる（行末の \r を本文へ持ち込まない）。
        assert_eq!(
            unified_diff_labeled("same\r\nold\r\n", "same\r\nnew\r\n", "a/left", "b/right"),
            Some(diff)
        );
        assert_eq!(unified_diff_labeled("x\n", "x\n", "a", "b"), None);
    }

    #[test]
    fn numstat_and_name_status_parse_nul_separated_output() {
        let counts = parse_numstat("148\t71\tcrates/a/buffer.rs\0-\t-\tassets/icon.png\0");
        assert_eq!(
            counts,
            vec![
                (148, 71, "crates/a/buffer.rs".to_string()),
                (0, 0, "assets/icon.png".to_string()),
            ]
        );
        let kinds = parse_name_status("M\0crates/a/buffer.rs\0A\0docs/new file.md\0D\0old.rs\0");
        assert_eq!(
            kinds,
            vec![
                (StatusKind::Modified, "crates/a/buffer.rs".to_string()),
                (StatusKind::Added, "docs/new file.md".to_string()),
                (StatusKind::Deleted, "old.rs".to_string()),
            ]
        );
        assert!(parse_numstat("").is_empty());
        assert!(parse_name_status("").is_empty());
    }

    #[test]
    fn status_branch_parses_ahead_behind_dirty() {
        // ahead/behind + dirty。
        let both = "## main...origin/main [ahead 3, behind 1]\n M src/a.rs\n?? new.txt\n";
        assert_eq!(
            parse_status_branch(both),
            WorktreeStatus {
                ahead: 3,
                behind: 1,
                dirty: true
            }
        );
        // upstream 無し・クリーン。
        assert_eq!(
            parse_status_branch("## feature\n"),
            WorktreeStatus::default()
        );
        // ahead のみ。
        let ahead = "## main...origin/main [ahead 2]\n";
        assert_eq!(
            parse_status_branch(ahead),
            WorktreeStatus {
                ahead: 2,
                behind: 0,
                dirty: false
            }
        );
    }

    #[test]
    fn strip_code_fence_unwraps_and_passes_through() {
        // フェンス付き（言語タグあり）→ 中身だけ。
        assert_eq!(strip_code_fence("```rust\nfn a() {}\n```"), "fn a() {}");
        // フェンス無し → trim だけして素通し。
        assert_eq!(strip_code_fence("  fn a() {}\n"), "fn a() {}");
        // 閉じフェンスが無い壊れた出力 → 素通し（安全側）。
        assert_eq!(strip_code_fence("```\nfn a() {}"), "```\nfn a() {}");
    }

    #[test]
    fn blame_line_reads_real_history() {
        // この repo 自身の committed ファイルで実 blame（作者・日付・要旨の合成を検証）。
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let readme = repo.join("README.md");
        if !readme.exists() {
            return; // 環境依存の保険
        }
        let result = blame_line_on(host::LocalHost::shared().as_ref(), &readme, 1);
        let Some(line) = result else {
            return; // shallow clone 等では blame が引けないことがある
        };
        // "作者, YYYY-MM-DD • 要旨" か Uncommitted のどちらか。
        assert!(
            match &line {
                BlameLine::Uncommitted => true,
                BlameLine::Commit(text) => text.contains(" • ") && text.contains("-"),
            },
            "{line:?}"
        );
    }

    #[test]
    fn unix_date_formats_known_values() {
        assert_eq!(format_unix_date(0), "1970-01-01");
        assert_eq!(format_unix_date(86_400), "1970-01-02");
        assert_eq!(format_unix_date(1_752_710_400), "2025-07-17"); // 2025-07-17T00:00:00Z
    }

    #[test]
    fn hunk_stage_round_trip_on_temp_repo() {
        let dir = std::env::temp_dir().join(format!("necoder_hunk_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap()
        };
        run(&["init", "-q"]);
        run(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        let file = dir.join("a.txt");
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        run(&["add", "."]);
        run(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "base",
        ]);
        // 2 hunk 作る: 先頭に追記 + 末尾を変更
        let current = "zero\none\ntwo\nTHREE\n";
        std::fs::write(&file, current).unwrap();
        let host = host::LocalHost::shared();
        let hunks = buffer_diff_on(host.as_ref(), &file, current);
        assert_eq!(hunks.len(), 2, "hunks: {hunks:?}");
        // 1 個目（zero 追加）だけ stage
        let head = head_text_on(host.as_ref(), &file).unwrap();
        let head_lines: Vec<&str> = head.lines().collect();
        let current_lines: Vec<&str> = current.lines().collect();
        let patch = hunk_patch_text("a.txt", &head_lines, &current_lines, &hunks[0]);
        apply_patch_to_index_on(host.as_ref(), &dir, &patch).expect("stage できる");
        // index には zero 追加のみ・THREE は未 stage のはず
        let staged = String::from_utf8(run(&["diff", "--cached"]).stdout).unwrap();
        assert!(staged.contains("+zero"), "staged: {staged}");
        assert!(!staged.contains("+THREE"), "staged: {staged}");
        let unstaged = String::from_utf8(run(&["diff"]).stdout).unwrap();
        assert!(unstaged.contains("+THREE"), "unstaged: {unstaged}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_operations_create_rename_duplicate() {
        let dir = std::env::temp_dir().join(format!("necoder_fileops_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let folder = dir.join("sub");
        create_dir_local(&folder).unwrap();
        assert!(folder.is_dir());
        assert!(create_dir_local(&folder).is_err()); // 既存はエラー

        let file = folder.join("a.rs");
        create_file_local(&file).unwrap();
        assert!(file.is_file());
        assert!(create_file_local(&file).is_err());

        let renamed = folder.join("b.rs");
        rename_local(&file, &renamed).unwrap();
        assert!(renamed.exists() && !file.exists());
        std::fs::write(&renamed, "x").unwrap();
        let copy1 = duplicate_local(&renamed).unwrap();
        assert_eq!(copy1.file_name().unwrap().to_str().unwrap(), "b copy.rs");
        let copy2 = duplicate_local(&renamed).unwrap();
        assert_eq!(copy2.file_name().unwrap().to_str().unwrap(), "b copy 2.rs");
        // 上書き拒否
        assert!(rename_local(&copy1, &copy2).is_err());

        // 外部からのコピー（Finder D&D）: ファイル・フォルダ再帰・同名は拒否。
        let inbox = dir.join("inbox");
        create_dir_local(&inbox).unwrap();
        let copied = copy_into_local(&renamed, &inbox).unwrap();
        assert_eq!(copied, inbox.join("b.rs"));
        assert!(copied.is_file() && renamed.is_file()); // 元は残る（移動ではなくコピー）
        assert!(copy_into_local(&renamed, &inbox).is_err()); // 同名は上書きしない
        let copied_dir = copy_into_local(&folder, &inbox).unwrap();
        assert!(copied_dir.join("b.rs").is_file()); // フォルダは中身ごと

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("necoder_project_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// 本体チェックアウトは `task/*` に居ても linked worktree ではない（レールから消さない判定の土台）。
    #[test]
    fn linked_worktree_is_distinguished_from_main_checkout() {
        let base = scratch("linked-worktree");
        let main = base.join("main");
        std::fs::create_dir_all(&main).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&main, &["init", "-q", "-b", "main"]).status.success() {
            return; // git 無し環境はスキップ
        }
        git(&main, &["config", "user.email", "t@example.com"]);
        git(&main, &["config", "user.name", "tester"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&main, &["switch", "-q", "-c", "task/in-main"]);
        let linked = base.join("linked");
        let linked_arg = linked.to_string_lossy().to_string();
        git(
            &main,
            &["worktree", "add", "-q", "-b", "task/linked", &linked_arg],
        );

        assert!(!is_linked_worktree_on(&LocalHost, &main));
        assert!(is_linked_worktree_on(&LocalHost, &linked));
        assert!(
            !is_linked_worktree_on(&LocalHost, &base),
            "repo 外は false"
        );
        // linked worktree からメインの作業ツリーを引ける（子 Task の置き場所の基準）。
        let canonical_main = paths::canonicalize(&main).unwrap();
        let from_linked = main_worktree_root_on(&LocalHost, &linked)
            .map(|root| paths::canonicalize(&root).unwrap_or(root));
        assert_eq!(from_linked, Some(canonical_main.clone()));
        let from_main = main_worktree_root_on(&LocalHost, &main)
            .map(|root| paths::canonicalize(&root).unwrap_or(root));
        assert_eq!(from_main, Some(canonical_main));
        assert_eq!(main_worktree_root_on(&LocalHost, &base), None);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scans_sorted_and_marks_gitignore_dimmed() {
        let root = scratch("scan");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("main.rs"), "").unwrap();
        std::fs::write(root.join("build.log"), "").unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();

        let worktree = Worktree::new(&root).unwrap();
        let entries = worktree.read_root().unwrap();
        let find = |name: &str| entries.iter().find(|entry| entry.name == name);

        // 追跡対象は ignored=false
        assert_eq!(find("src").map(|entry| entry.ignored), Some(false));
        assert_eq!(find("main.rs").map(|entry| entry.ignored), Some(false));
        // gitignore 対象は除外せず ignored=true（薄字で見える）
        assert_eq!(
            find("target").map(|entry| entry.ignored),
            Some(true),
            "無視 dir も表示・薄字"
        );
        assert_eq!(
            find("build.log").map(|entry| entry.ignored),
            Some(true),
            "無視 glob も表示・薄字"
        );
        // .git は常に除外
        assert!(find(".git").is_none(), ".git を除外");
        // ディレクトリが先頭（src と target の 2 つ、名前順で src が先）
        assert_eq!(
            entries.first().map(|entry| entry.name.as_str()),
            Some("src")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn name_is_root_basename() {
        let root = scratch("name");
        std::fs::create_dir_all(&root).unwrap();
        let worktree = Worktree::new(&root).unwrap();
        assert!(worktree.name().starts_with("necoder_project_name_"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn all_files_walks_recursively_respecting_gitignore() {
        let root = scratch("allfiles");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        std::fs::write(root.join("target/out.o"), "").unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();

        let worktree = Worktree::new(&root).unwrap();
        let relatives: Vec<String> = worktree
            .all_files(1000)
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        assert!(relatives.contains(&"src/main.rs".to_string()));
        assert!(relatives.contains(&"README.md".to_string()));
        assert!(
            !relatives.iter().any(|r| r.contains("target")),
            "gitignore の target を除外"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn natural_order_compares_numbers_by_value() {
        let mut names = vec![
            "file10.rs",
            "file2.rs",
            "File1.rs",
            "100",
            "99",
            "9",
            "a",
            "a01",
            "a1",
            "b",
        ];
        names.sort_by(|left, right| natural_name_cmp(left, right));
        assert_eq!(
            names,
            vec![
                "9",
                "99",
                "100",
                "a",
                "a1",
                "a01",
                "b",
                "File1.rs",
                "file2.rs",
                "file10.rs"
            ]
        );
        // 大文字小文字だけが違う名前も順序が決まる（読み直しで揺れない）。
        assert_eq!(
            natural_name_cmp("README", "readme"),
            std::cmp::Ordering::Less
        );
        // u64 に収まらない桁でも比べられる。
        assert_eq!(
            natural_name_cmp("v99999999999999999999", "v100000000000000000000"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn tree_lists_folders_first_in_natural_order() {
        let root = scratch("natural");
        std::fs::create_dir_all(root.join("dir10")).unwrap();
        std::fs::create_dir_all(root.join("dir9")).unwrap();
        for name in ["file10.rs", "file2.rs", "file1.rs"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        let worktree = Worktree::new(&root).unwrap();
        let names: Vec<String> = worktree
            .read_root()
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(
            names,
            vec!["dir9", "dir10", "file1.rs", "file2.rs", "file10.rs"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_output_parser_reads_the_destination() {
        let original = Path::new("/tmp/a \"quoted\" name.txt");
        let printed = "# Moved \"/tmp/a \"quoted\" name.txt\" to \"/Users/me/.Trash/a \"quoted\" name 2.txt\"\n";
        assert_eq!(
            parse_trash_destination(printed, original),
            Some(PathBuf::from("/Users/me/.Trash/a \"quoted\" name 2.txt"))
        );
        // 元の綴りが違って出ても最後の ` to ` で拾う。
        assert_eq!(
            parse_trash_destination(
                "# Moved \"/private/tmp/b.txt\" to \"/Users/me/.Trash/b.txt\"",
                Path::new("/tmp/b.txt")
            ),
            Some(PathBuf::from("/Users/me/.Trash/b.txt"))
        );
        assert_eq!(parse_trash_destination("", original), None);
    }

    #[test]
    fn discard_restores_tracked_files_and_hands_back_untracked_ones() {
        let root = scratch("discard");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git 実行")
        };
        // git が無い環境ではスキップ（CI 等）。
        if !git(&["init", "-q"]).status.success() {
            return;
        }
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "tester"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("tracked.txt"), "one\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-q", "-m", "init"]);

        // 変更（staged + unstaged の両方）→ HEAD へ戻る。
        std::fs::write(root.join("tracked.txt"), "two\n").unwrap();
        git(&["add", "tracked.txt"]);
        std::fs::write(root.join("tracked.txt"), "three\n").unwrap();
        let tracked = root.join("tracked.txt");
        assert_eq!(
            discard_path_on(&LocalHost, &root, &tracked).unwrap(),
            DiscardOutcome::Restored
        );
        assert_eq!(std::fs::read_to_string(&tracked).unwrap(), "one\n");
        assert!(
            git_status(&root).is_empty(),
            "index も作業ツリーも HEAD と同じ"
        );

        // 未追跡 → 片付けは呼び出し側（ファイルはまだある）。
        let untracked = root.join("new.txt");
        std::fs::write(&untracked, "x\n").unwrap();
        assert_eq!(
            discard_path_on(&LocalHost, &root, &untracked).unwrap(),
            DiscardOutcome::Untracked
        );
        assert!(untracked.exists());

        // add しただけ（HEAD に無い）→ index から外れて未追跡に戻る。
        git(&["add", "new.txt"]);
        assert_eq!(
            discard_path_on(&LocalHost, &root, &untracked).unwrap(),
            DiscardOutcome::Untracked
        );
        let status: std::collections::HashMap<PathBuf, StatusKind> =
            git_status(&root).into_iter().collect();
        let canonical = paths::canonicalize(&untracked).unwrap();
        assert_eq!(status.get(&canonical), Some(&StatusKind::Untracked));

        // 変更の無いファイルは断る。
        assert!(discard_path_on(&LocalHost, &root, &tracked).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ⌘P の 2 回目: 1 回目（gitignore 準拠）に出なかったファイルだけが、浅い順に出る。
    #[test]
    fn ignored_files_appear_only_in_the_second_pass() {
        let root = scratch("ignored-pass");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("build/deep/deeper")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        std::fs::write(root.join(".env"), "").unwrap();
        std::fs::write(root.join("app.log"), "").unwrap();
        std::fs::write(root.join("build/deep/deeper/out.js"), "").unwrap();
        std::fs::write(root.join(".git/HEAD"), "").unwrap();
        std::fs::write(root.join(".gitignore"), ".env\n*.log\nbuild/\n").unwrap();

        let first = all_files_on(&LocalHost, &root, 1000);
        let first_relatives: Vec<&str> = first
            .iter()
            .map(|(_, relative)| relative.as_str())
            .collect();
        assert!(first_relatives.contains(&"src/main.rs"));
        for ignored in [".env", "app.log", "build/deep/deeper/out.js"] {
            assert!(
                !first_relatives.contains(&ignored),
                "1 回目に無視ファイル {ignored} を出さない"
            );
        }

        let listed: std::collections::HashSet<PathBuf> =
            first.into_iter().map(|(path, _)| path).collect();
        let second: Vec<String> = ignored_files_local(&root, &listed, 1000)
            .into_iter()
            .map(|(_, relative)| relative)
            .collect();
        assert_eq!(
            second,
            vec![".env", "app.log", "build/deep/deeper/out.js"],
            "無視ファイルだけ・浅い順（.git は辿らない）"
        );
        assert_eq!(ignored_files_local(&root, &listed, 1).len(), 1, "上限");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_directory_errors() {
        assert!(Worktree::new("/no/such/dir/necoder-xyz").is_err());
    }

    #[test]
    fn diff_hunks_classifies_add_modify_remove() {
        // 同一 → ハンク無し
        assert!(diff_hunks("a\nb\n", "a\nb\n").is_empty());
        // 変更（b→B）→ Modified・現在行 0..1
        let modified = diff_hunks("a\n", "b\n");
        assert_eq!(modified.len(), 1);
        assert_eq!(modified[0].kind, HunkKind::Modified);
        assert_eq!(modified[0].new_range, 0..1);
        // 追加（b を挿入）→ Added・現在行 1..2
        let added = diff_hunks("a\n", "a\nb\n");
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].kind, HunkKind::Added);
        assert_eq!(added[0].new_range, 1..2);
        // 削除（b を除去）→ Removed・現在行 1..1（境界）
        let removed = diff_hunks("a\nb\n", "a\n");
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].kind, HunkKind::Removed);
        assert_eq!(removed[0].new_range, 1..1);
    }

    /// [`sync_current_branch_on`] の実挙動: ローカル bare を upstream に見立て、
    /// ①behind → 早送り ②最新 → UpToDate ③dirty → スキップ（fetch 止まり）を固定する。
    /// ネットワーク不要（file:// 相当のローカル remote）。
    #[test]
    fn sync_current_branch_fast_forwards_and_skips_safely() {
        let base = scratch("branch-sync");
        let origin = base.join("origin.git");
        let upstream_work = base.join("upstream-work");
        let clone = base.join("clone");
        std::fs::create_dir_all(&base).unwrap();
        let git_in = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(args)
                .output()
                .expect("git 実行")
        };
        // git が無い環境ではスキップ（CI 等）。bare にも `-b main` — 既定ブランチが master の
        // 環境（CI は init.defaultBranch 未設定）だと HEAD が存在しない master を指し、
        // clone が unborn HEAD になって Skipped("head") に化ける。
        if !git_in(&base, &["init", "-q", "-b", "main", "--bare", "origin.git"])
            .status
            .success()
        {
            return;
        }
        // upstream 側の作業 repo → origin へ 1 コミット push。
        git_in(&base, &["init", "-q", "-b", "main", "upstream-work"]);
        let config = |dir: &Path| {
            git_in(dir, &["config", "user.email", "t@example.com"]);
            git_in(dir, &["config", "user.name", "tester"]);
        };
        config(&upstream_work);
        std::fs::write(upstream_work.join("a.txt"), "one\n").unwrap();
        git_in(&upstream_work, &["add", "a.txt"]);
        git_in(&upstream_work, &["commit", "-q", "-m", "c1"]);
        git_in(
            &upstream_work,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_in(&upstream_work, &["push", "-q", "-u", "origin", "main"]);
        // clone（同期対象）。
        git_in(
            &base,
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        config(&clone);
        let host = LocalHost;
        // ①最新なら UpToDate。
        assert_eq!(
            sync_current_branch_on(&host, &clone),
            BranchSyncOutcome::UpToDate
        );
        // upstream 側で 2 コミット進める → clone は behind 2。
        std::fs::write(upstream_work.join("a.txt"), "two\n").unwrap();
        git_in(&upstream_work, &["commit", "-q", "-am", "c2"]);
        std::fs::write(upstream_work.join("a.txt"), "three\n").unwrap();
        git_in(&upstream_work, &["commit", "-q", "-am", "c3"]);
        git_in(&upstream_work, &["push", "-q"]);
        // ②behind → 早送り 2 コミット。作業ツリーも追従している。
        assert_eq!(
            sync_current_branch_on(&host, &clone),
            BranchSyncOutcome::FastForwarded {
                branch: "main".to_string(),
                commits: 2
            }
        );
        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "three\n"
        );
        // ③dirty なら作業ツリーに触らない（スキップ）。
        std::fs::write(upstream_work.join("a.txt"), "four\n").unwrap();
        git_in(&upstream_work, &["commit", "-q", "-am", "c4"]);
        git_in(&upstream_work, &["push", "-q"]);
        std::fs::write(clone.join("a.txt"), "local edit\n").unwrap();
        assert_eq!(
            sync_current_branch_on(&host, &clone),
            BranchSyncOutcome::Skipped("dirty")
        );
        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "local edit\n"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn git_status_and_buffer_diff_on_temp_repo() {
        let root = scratch("gitstatus");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git 実行")
        };
        // git が無い環境ではスキップ（CI 等）。
        if !git(&["init", "-q"]).status.success() {
            return;
        }
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "tester"]);
        // 改行変換を切る。Windows の Git は既定で core.autocrlf=true（インストーラ既定）なので、
        // 切らないと checkout したファイルが CRLF になり「書いた内容と読んだ内容が違う」で落ちる。
        // このテストが見たいのは merge/status であって改行ではない（WINDOWS-PORT.md §4）。
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("tracked.txt"), "one\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-q", "-m", "init"]);
        // 追跡ファイルを変更 + 未追跡ファイルを追加
        std::fs::write(root.join("tracked.txt"), "two\n").unwrap();
        std::fs::write(root.join("new.txt"), "x\n").unwrap();

        let status: std::collections::HashMap<PathBuf, StatusKind> =
            git_status(&root).into_iter().collect();
        // git は toplevel を realpath で返すので比較側も canonicalize（macOS の /var→/private/var）。
        let tracked = paths::canonicalize(root.join("tracked.txt")).unwrap();
        let new = paths::canonicalize(root.join("new.txt")).unwrap();
        assert_eq!(status.get(&tracked), Some(&StatusKind::Modified));
        assert_eq!(status.get(&new), Some(&StatusKind::Untracked));

        // buffer_diff: HEAD="one\n" vs 現在 "two\n" → 1 行 Modified
        let hunks = buffer_diff(&tracked, "two\n");
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].kind, HunkKind::Modified);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// **gutter が「全行 Modified」にならないこと**（WINDOWS-PORT.md §W4 の受入条件）。
    ///
    /// Windows の Git はインストーラ既定が `core.autocrlf=true` なので、
    /// **index は LF・作業ツリーは CRLF** という状態が普通に起きる。素朴に突き合わせると
    /// 全行が違って見え、**変更していないファイルの gutter が真っ赤になる**。
    ///
    /// `.gitattributes` での回避は「necoder が開くのは他人のリポジトリ」なので採れない
    /// （§4）。だから **necoder 側が比較前に LF 正規化する**のが唯一の道であり、
    /// それをこのテストで固定する。
    ///
    /// mac / Linux でも同じ状況は作れる（autocrlf を明示的に立てる）ので、
    /// **プラットフォームを問わず走る**ようにしてある。
    #[test]
    fn gutter_ignores_line_ending_differences_but_not_real_edits() {
        let root = scratch("crlf-gutter");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&["init", "-q"]).status.success() {
            return; // git 無し環境はスキップ
        }
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "tester"]);
        // **この罠を再現するために、あえて Windows の既定と同じ true にする。**
        git(&["config", "core.autocrlf", "true"]);

        // index には LF で入る（autocrlf=true が commit 時に CRLF→LF する）。
        let file = root.join("note.txt");
        std::fs::write(&file, "alpha\nbeta\ngamma\n").unwrap();
        git(&["add", "note.txt"]);
        git(&["commit", "-q", "-m", "init"]);

        // 作業ツリーを CRLF にする（checkout が autocrlf=true でやることと同じ）。
        std::fs::write(&file, "alpha\r\nbeta\r\ngamma\r\n").unwrap();
        let working = std::fs::read_to_string(&file).unwrap();
        assert!(working.contains("\r\n"), "作業ツリーが CRLF になっていない");

        let tracked = paths::canonicalize(&file).unwrap();

        // ① 改行しか違わない ＝ gutter は 1 本も出ない（これが本命）。
        assert!(
            buffer_diff(&tracked, &working).is_empty(),
            "改行の違いだけで gutter が出た（全行 Modified の再現）"
        );

        // ② 正規化が**本物の変更まで隠していない**こと。CRLF のまま 1 行だけ変える。
        let edited = "alpha\r\nBETA\r\ngamma\r\n";
        let hunks = buffer_diff(&tracked, edited);
        assert_eq!(hunks.len(), 1, "本物の変更が 1 hunk として出ない");
        assert_eq!(hunks[0].kind, HunkKind::Modified);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn git_ops_stage_commit_branch_on_temp_repo() {
        let root = scratch("gitops");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&["init", "-q"]).status.success() {
            return; // git 無し環境はスキップ
        }
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "tester"]);
        // 改行変換を切る。Windows の Git は既定で core.autocrlf=true（インストーラ既定）なので、
        // 切らないと checkout したファイルが CRLF になり「書いた内容と読んだ内容が違う」で落ちる。
        // このテストが見たいのは merge/status であって改行ではない（WINDOWS-PORT.md §4）。
        git(&["config", "core.autocrlf", "false"]);

        // 新規ファイル → stage 前は unstaged=Untracked
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        let a = paths::canonicalize(root.join("a.txt")).unwrap();
        let before = git_changes(&root);
        let entry = before
            .iter()
            .find(|c| c.path == a)
            .expect("a.txt が変更に出る");
        assert_eq!(entry.unstaged, Some(StatusKind::Untracked));
        assert_eq!(entry.staged, None);

        // stage → staged=Added
        stage_all(&root).unwrap();
        let staged = git_changes(&root);
        let entry = staged
            .iter()
            .find(|c| c.path == a)
            .expect("a.txt が staged に出る");
        assert_eq!(entry.staged, Some(StatusKind::Added));

        // commit → working-tree クリーン
        commit(&root, "add a").unwrap();
        assert!(git_changes(&root).is_empty(), "commit 後は変更なし");

        // 新規ブランチ作成 → 現在ブランチが feature
        create_branch(&root, "feature").unwrap();
        assert_eq!(git_current_branch(&root).as_deref(), Some("feature"));

        // feature 上で編集 → stage_path → commit
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        stage_path(&root, &root.join("a.txt")).unwrap();
        commit(&root, "edit a").unwrap();

        // 既定ブランチへ戻る（名前は環境依存 main/master なので feature 以外を拾う）
        let base = git_branches(&root)
            .into_iter()
            .find(|branch| branch != "feature")
            .expect("base ブランチ");
        switch_branch(&root, &base).unwrap();

        // feature を削除（未マージなので force）
        delete_branch(&root, "feature", true).unwrap();
        assert!(!git_branches(&root).contains(&"feature".to_string()));

        // 空メッセージ commit は失敗
        assert!(commit(&root, "   ").is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worktree_add_remove_and_branch_delete_guard() {
        let root = scratch("worktree");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&["init", "-q"]).status.success() {
            return; // git 無し環境はスキップ
        }
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "tester"]);
        // 改行変換を切る。Windows の Git は既定で core.autocrlf=true（インストーラ既定）なので、
        // 切らないと checkout したファイルが CRLF になり「書いた内容と読んだ内容が違う」で落ちる。
        // このテストが見たいのは merge/status であって改行ではない（WINDOWS-PORT.md §4）。
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        stage_all(&root).unwrap();
        commit(&root, "init").unwrap();

        // feature ブランチを作って base に戻る（feature は未チェックアウト状態にする）。
        create_branch(&root, "feature").unwrap();
        let base = git_branches(&root)
            .into_iter()
            .find(|branch| branch != "feature")
            .expect("base ブランチ");
        switch_branch(&root, &base).unwrap();

        // feature を worktree として隣に開く。
        let wt = root
            .parent()
            .unwrap()
            .join(format!("wt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&wt);
        add_worktree(&root, &wt, "feature").unwrap();
        assert!(
            git_worktrees(&root)
                .iter()
                .any(|worktree| worktree.branch.as_deref() == Some("feature")),
            "worktree 一覧に feature が出る"
        );

        // worktree に checkout 中のブランチは削除できない（git が拒否＝バグ報告の状況）。
        assert!(
            delete_branch(&root, "feature", true).is_err(),
            "worktree 使用中のブランチ削除は失敗する"
        );

        // worktree を削除 → 一覧から消える。
        remove_worktree(&root, &wt, true).unwrap();
        assert!(
            !git_worktrees(&root)
                .iter()
                .any(|worktree| worktree.branch.as_deref() == Some("feature")),
            "remove 後は feature worktree が消える"
        );

        // worktree が無くなればブランチ削除は通る。
        delete_branch(&root, "feature", true).unwrap();
        assert!(!git_branches(&root).contains(&"feature".to_string()));

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn task_worktree_preview_and_explicit_integration() {
        let root = scratch("task_integration");
        let wt = scratch("task_integration_wt");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&wt);
        std::fs::create_dir_all(&root).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&root, &["init", "-q"]).status.success() {
            return;
        }
        git(&root, &["config", "user.email", "t@example.com"]);
        git(&root, &["config", "user.name", "tester"]);
        // 改行変換を切る（Windows の Git 既定 core.autocrlf=true 対策・WINDOWS-PORT.md §4）。
        git(&root, &["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "base"]);

        create_task_worktree_on(&LocalHost, &root, &wt, "task/preview").unwrap();
        std::fs::write(wt.join("task.txt"), "done\n").unwrap();
        git(&wt, &["add", "-A"]);
        git(&wt, &["commit", "-q", "-m", "task result"]);

        let preview = preview_merge_on(&LocalHost, &root, "task/preview").unwrap();
        assert!(
            preview.clean,
            "独立変更は conflict radar を通る: {}",
            preview.detail
        );
        let before = git_head_oid_on(&LocalHost, &root).unwrap();
        let after = integrate_branch_on(&LocalHost, &root, "task/preview").unwrap();
        assert_ne!(before, after);
        assert_eq!(
            std::fs::read_to_string(root.join("task.txt")).unwrap(),
            "done\n"
        );

        remove_worktree(&root, &wt, true).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&wt);
    }

    /// O19: 統合先と同じ行を変えた Task は下見で止まり、エラーに競合したファイルが載る（統合先は触らない）。
    #[test]
    fn conflicting_integration_names_the_conflicted_files() {
        let root = scratch("task_conflict");
        let wt = scratch("task_conflict_wt");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&wt);
        std::fs::create_dir_all(&root).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args([
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "user.name=t",
                    "-c",
                    "core.autocrlf=false",
                ])
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&root, &["init", "-q"]).status.success() {
            return;
        }
        std::fs::write(root.join("a.txt"), "base\n").unwrap();
        std::fs::write(root.join("b.txt"), "base\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "base"]);
        create_task_worktree_on(&LocalHost, &root, &wt, "task/conflict").unwrap();
        std::fs::write(wt.join("a.txt"), "task\n").unwrap();
        std::fs::write(wt.join("c.txt"), "new\n").unwrap();
        git(&wt, &["add", "-A"]);
        git(&wt, &["commit", "-q", "-m", "task"]);
        std::fs::write(root.join("a.txt"), "main\n").unwrap();
        git(&root, &["commit", "-qam", "main"]);
        let before = git_head_oid_on(&LocalHost, &root).unwrap();

        let error = integrate_branch_on(&LocalHost, &root, "task/conflict").unwrap_err();
        let conflicts = error
            .downcast_ref::<MergeConflicts>()
            .unwrap_or_else(|| panic!("競合として返る: {error:#}"));
        assert_eq!(
            conflicts.paths,
            vec!["a.txt".to_string()],
            "競合したファイルだけ"
        );
        assert!(error.to_string().starts_with("競合のため統合できません"));
        assert_eq!(
            git_head_oid_on(&LocalHost, &root).unwrap(),
            before,
            "統合先は触らない"
        );
        assert!(git_status_on(&LocalHost, &root).is_empty());

        remove_worktree(&root, &wt, true).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn merge_tree_output_lists_each_conflicted_file_once() {
        let stdout =
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904\na.txt\nsrc/lib.rs\n\nAuto-merging a.txt\n";
        assert_eq!(merge_tree_conflicts(stdout), vec!["a.txt", "src/lib.rs"]);
        assert!(merge_tree_conflicts("4b825dc642cb6eb9a060e54bf8d69288fbee4904\n").is_empty());
        assert!(merge_tree_conflicts("").is_empty());
    }

    /// 統合の試験で使う git（作者と改行変換を固定する）。
    fn integration_git(dir: &Path, args: &[&str]) -> std::process::Output {
        child_process::command("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .output()
            .expect("git 実行")
    }

    /// 統合の試験の土台: 統合先 `root`（`base` の中身で 1 コミット）と、そこから切った Task の worktree
    /// （ブランチ `task/<tag>`）。`task` を Task 側に書いて（`None` は消す）コミットする。git が無ければ `None`。
    fn integration_fixture(
        tag: &str,
        base: &[(&str, &[u8])],
        task: &[(&str, Option<&[u8]>)],
    ) -> Option<(PathBuf, PathBuf, String)> {
        let root = scratch(&format!("{tag}_main"));
        let worktree = scratch(&format!("{tag}_wt"));
        std::fs::create_dir_all(&root).unwrap();
        if !integration_git(&root, &["init", "-q", "-b", "main"])
            .status
            .success()
        {
            return None;
        }
        // 統合の merge コミットは necoder の git（`-c` を付けない）で作るので、作者と改行変換は
        // リポジトリの設定に書く（git の作者が無い Windows のランナーでは、無いと merge が止まる）。
        integration_git(&root, &["config", "user.email", "t@t"]);
        integration_git(&root, &["config", "user.name", "t"]);
        integration_git(&root, &["config", "core.autocrlf", "false"]);
        let write = |dir: &Path, path: &str, content: &[u8]| {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        };
        for (path, content) in base {
            write(&root, path, content);
        }
        integration_git(&root, &["add", "-A"]);
        integration_git(&root, &["commit", "-qm", "base"]);
        let branch = format!("task/{tag}");
        create_task_worktree_on(&LocalHost, &root, &worktree, &branch).unwrap();
        for (path, content) in task {
            match content {
                Some(content) => write(&worktree, path, content),
                None => std::fs::remove_file(worktree.join(path)).unwrap(),
            }
        }
        integration_git(&worktree, &["add", "-A"]);
        integration_git(&worktree, &["commit", "-qm", "task"]);
        Some((root, worktree, branch))
    }

    fn integration_cleanup(root: &Path, worktree: &Path) {
        remove_worktree(root, worktree, true).unwrap();
        std::fs::remove_dir_all(root).ok();
        std::fs::remove_dir_all(worktree).ok();
    }

    /// 統合先の手元の変更を今の `git status` から読み直す（試験の前後の比較用）。
    fn local_changes_now(root: &Path) -> LocalChanges {
        local_changes_on(&LocalHost, root).unwrap()
    }

    /// 2026-10-03: 統合先に、統合と重ならない手元の変更（追跡しているファイルの作業ツリーだけの変更）と
    /// 未追跡のファイル・フォルダがあっても統合する。統合の後も、どちらもバイト単位で元のまま残り、
    /// merge のコミットには入らない（本人の main と同じ形: CLAUDE.md の変更 + 公開しない未追跡のフォルダ）。
    #[test]
    fn integration_keeps_local_changes_that_do_not_overlap() {
        let Some((root, worktree, branch)) = integration_fixture(
            "keep_local",
            &[
                ("CLAUDE.md", b"# guide\n"),
                ("a.txt", b"base\n"),
                ("docs/x.md", b"x\n"),
            ],
            &[
                ("a.txt", Some(b"task\n")),
                ("src/new.rs", Some(b"fn new() {}\n")),
            ],
        ) else {
            return;
        };
        // CRLF・日本語・UTF-8 でないバイト・末尾の改行なし（どこかで読み書きし直したら崩れる中身）。
        let edited: &[u8] = b"# guide\r\nlocal line \xe6\x97\xa5\r\n\xff\xfe";
        std::fs::write(root.join("CLAUDE.md"), edited).unwrap();
        let untracked: [(&str, &[u8]); 4] = [
            ("docs/necoder-router.md", b"router\r\n"),
            ("reports/2026-10.md", b"report \xe2\x9c\x93"),
            ("research_notes/deep/notes.txt", b"\x00\x01binary"),
            ("promo/banner.svg", b"<svg/>"),
        ];
        for (path, content) in untracked {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
        let local_before = local_changes_now(&root);
        assert_eq!(local_before.unstaged, vec!["CLAUDE.md".to_string()]);
        assert_eq!(local_before.untracked.len(), 4, "{local_before:?}");
        let before = git_head_oid_on(&LocalHost, &root).unwrap();

        let after = integrate_branch_on(&LocalHost, &root, &branch)
            .unwrap_or_else(|error| panic!("重ならない手元の変更では統合する: {error:#}"));

        assert_ne!(before, after);
        let parent = |spec: &str| {
            String::from_utf8(integration_git(&root, &["rev-parse", spec]).stdout)
                .unwrap()
                .trim()
                .to_string()
        };
        assert_eq!(parent("HEAD^1"), before, "統合先の前の HEAD が 1 本目の親");
        assert_eq!(
            parent("HEAD^2"),
            parent(&branch),
            "Task の先端が 2 本目の親"
        );
        assert_eq!(std::fs::read(root.join("a.txt")).unwrap(), b"task\n");
        assert_eq!(
            std::fs::read(root.join("src/new.rs")).unwrap(),
            b"fn new() {}\n"
        );
        assert_eq!(
            std::fs::read(root.join("CLAUDE.md")).unwrap(),
            edited,
            "手元の変更はバイト単位で元のまま"
        );
        for (path, content) in untracked {
            assert_eq!(
                std::fs::read(root.join(path)).unwrap(),
                content,
                "未追跡のファイルはバイト単位で元のまま: {path}"
            );
        }
        assert_eq!(
            integration_git(&root, &["show", "HEAD:CLAUDE.md"]).stdout,
            b"# guide\n",
            "手元の変更は merge のコミットに入らない"
        );
        assert_eq!(
            local_changes_now(&root),
            local_before,
            "統合の後も手元の変更は同じ形で残る"
        );

        integration_cleanup(&root, &worktree);
    }

    /// 2026-10-03: 統合が触るファイルを手元で変えて（消して）いたら断り、そのファイルだけを名指しする。
    /// 統合先は HEAD も手元の変更も触らない。
    #[test]
    fn integration_refuses_local_edits_to_files_it_touches() {
        let Some((root, worktree, branch)) = integration_fixture(
            "overlap",
            &[("a.txt", b"base\n"), ("b.txt", b"b\n"), ("d.txt", b"d\n")],
            &[
                ("a.txt", Some(b"task\n")),
                ("d.txt", Some(b"task d\n")),
                ("c.txt", Some(b"new\n")),
            ],
        ) else {
            return;
        };
        std::fs::write(root.join("a.txt"), b"mine\r\n").unwrap();
        std::fs::write(root.join("b.txt"), b"unrelated\n").unwrap();
        std::fs::remove_file(root.join("d.txt")).unwrap();
        std::fs::write(root.join("notes.md"), b"memo\n").unwrap();
        let local_before = local_changes_now(&root);
        let before = git_head_oid_on(&LocalHost, &root).unwrap();

        let error = integrate_branch_on(&LocalHost, &root, &branch).unwrap_err();
        let blocking = error
            .downcast_ref::<BlockingLocalChanges>()
            .unwrap_or_else(|| panic!("手元の変更として返る: {error:#}"));
        assert_eq!(blocking.reason, BlockingReason::Overlapping);
        assert_eq!(
            blocking.paths,
            vec!["a.txt".to_string(), "d.txt".to_string()],
            "統合が触るファイルの変更・削除だけ（b.txt と notes.md は統合と関係ない）"
        );
        let message = error.to_string();
        assert!(
            message.contains("a.txt") && message.contains("d.txt"),
            "{message}"
        );
        assert_eq!(git_head_oid_on(&LocalHost, &root).unwrap(), before);
        assert_eq!(std::fs::read(root.join("a.txt")).unwrap(), b"mine\r\n");
        assert!(!root.join("c.txt").exists(), "統合しない");
        assert_eq!(local_changes_now(&root), local_before);

        integration_cleanup(&root, &worktree);
    }

    /// 2026-10-03: 統合がファイルを足すパスに未追跡のファイルがあれば断る。同じフォルダの別のファイルや、
    /// 統合と関係ない未追跡のファイルは名指ししない。
    #[test]
    fn integration_refuses_untracked_files_where_it_adds_one() {
        let Some((root, worktree, branch)) = integration_fixture(
            "untracked",
            &[("a.txt", b"base\n")],
            &[
                ("new.txt", Some(b"task\n")),
                ("dir/added.txt", Some(b"task\n")),
            ],
        ) else {
            return;
        };
        std::fs::write(root.join("new.txt"), b"mine\n").unwrap();
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(root.join("dir/mine.txt"), b"mine\n").unwrap();
        std::fs::write(root.join("other.txt"), b"other\n").unwrap();
        let before = git_head_oid_on(&LocalHost, &root).unwrap();

        let error = integrate_branch_on(&LocalHost, &root, &branch).unwrap_err();
        let blocking = error
            .downcast_ref::<BlockingLocalChanges>()
            .unwrap_or_else(|| panic!("手元の変更として返る: {error:#}"));
        assert_eq!(blocking.reason, BlockingReason::Overlapping);
        assert_eq!(blocking.paths, vec!["new.txt".to_string()]);
        assert!(error.to_string().contains("new.txt"));
        assert_eq!(git_head_oid_on(&LocalHost, &root).unwrap(), before);
        assert_eq!(std::fs::read(root.join("new.txt")).unwrap(), b"mine\n");
        assert!(!root.join("dir/added.txt").exists(), "統合しない");

        integration_cleanup(&root, &worktree);
    }

    /// 2026-10-03: ステージした変更があれば、統合と重ならなくても断る（統合が途中で失敗した時の中止で
    /// 戻せないことがあるため）。ステージした中身もそのまま残す。
    #[test]
    fn integration_refuses_staged_changes() {
        let Some((root, worktree, branch)) = integration_fixture(
            "staged",
            &[("a.txt", b"base\n"), ("b.txt", b"b\n")],
            &[("a.txt", Some(b"task\n"))],
        ) else {
            return;
        };
        std::fs::write(root.join("b.txt"), b"staged\n").unwrap();
        integration_git(&root, &["add", "b.txt"]);
        let local_before = local_changes_now(&root);
        assert_eq!(local_before.staged, vec!["b.txt".to_string()]);
        let before = git_head_oid_on(&LocalHost, &root).unwrap();

        let error = integrate_branch_on(&LocalHost, &root, &branch).unwrap_err();
        let blocking = error
            .downcast_ref::<BlockingLocalChanges>()
            .unwrap_or_else(|| panic!("手元の変更として返る: {error:#}"));
        assert_eq!(blocking.reason, BlockingReason::Staged);
        assert_eq!(blocking.paths, vec!["b.txt".to_string()]);
        assert!(error.to_string().contains("b.txt"));
        assert_eq!(git_head_oid_on(&LocalHost, &root).unwrap(), before);
        assert_eq!(std::fs::read(root.join("a.txt")).unwrap(), b"base\n");
        assert_eq!(local_changes_now(&root), local_before, "ステージもそのまま");
        assert_eq!(
            integration_git(&root, &["show", ":b.txt"]).stdout,
            b"staged\n"
        );

        integration_cleanup(&root, &worktree);
    }

    /// 重なりの線（2026-10-03）: status の XY の分け方と、未追跡のファイルは「統合が足すパス」とだけ
    /// 比べること（同じパス・ファイルとフォルダの取り合い）。
    #[test]
    fn overlap_is_drawn_where_git_merge_refuses() {
        let local = parse_local_changes(
            "?? u.txt\0 M m.txt\0 D d.txt\0 T t.txt\0M  s.txt\0MM both.txt\0 A ita.txt\0UU c.txt\0!! ignored\0",
        );
        assert_eq!(local.staged, ["s.txt", "both.txt", "ita.txt", "c.txt"]);
        assert_eq!(local.unstaged, ["m.txt", "d.txt", "t.txt"]);
        assert_eq!(local.untracked, ["u.txt"]);

        let touches = IntegrationTouches {
            paths: [
                "m.txt",
                "modified.txt",
                "added.txt",
                "dir/new.txt",
                "file",
                "nested/README.md",
            ]
            .map(String::from)
            .into(),
            added: ["added.txt", "dir/new.txt", "file", "nested/README.md"]
                .map(String::from)
                .into(),
        };
        let local = LocalChanges {
            staged: Vec::new(),
            unstaged: vec!["m.txt".into(), "d.txt".into()],
            untracked: [
                "added.txt",      // 統合が同じパスにファイルを足す
                "dir",            // 統合が `dir/` を作る場所にファイルがある
                "file/inner.txt", // 統合がファイルを足す場所にフォルダがある
                "nested/",        // 入れ子のリポジトリ（フォルダで出る）の中に統合がファイルを足す
                "dir/mine.txt",   // 同じフォルダの別のファイル
                "di",             // 名前の頭が同じだけ
                "other-nested/",  // 統合と関係ない入れ子のリポジトリ
                "modified.txt",   // 統合が足すのではなく変えるパス
            ]
            .map(String::from)
            .into(),
        };
        assert_eq!(
            overlapping_local_changes(&local, &touches),
            ["added.txt", "dir", "file/inner.txt", "m.txt", "nested/"]
        );
    }

    #[test]
    fn push_sets_upstream_to_local_bare_remote() {
        let root = scratch("gitpush");
        let bare = scratch("gitpush_remote");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&bare).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&root, &["init", "-q"]).status.success() {
            return; // git 無し環境はスキップ
        }
        git(&bare, &["init", "-q", "--bare"]);
        git(&root, &["config", "user.email", "t@example.com"]);
        git(&root, &["config", "user.name", "tester"]);
        // 改行変換を切る（Windows の Git 既定 core.autocrlf=true 対策・WINDOWS-PORT.md §4）。
        git(&root, &["config", "core.autocrlf", "false"]);
        git(&root, &["remote", "add", "origin", &bare.to_string_lossy()]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);

        // upstream 未設定 → push が set-upstream 経由で通る
        push(&root).unwrap();
        // 2 回目（upstream 設定済み・up-to-date）も成功
        push(&root).unwrap();

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&bare);
    }

    #[test]
    fn layout_graph_diamond_merge() {
        let raw = |hash: &str, parents: &[&str]| RawCommit {
            hash: hash.to_string(),
            parents: parents.iter().map(|parent| parent.to_string()).collect(),
            summary: String::new(),
            refs: Vec::new(),
        };
        // C(merge B,D) / B(A) / D(A) / A(root) → ダイヤモンド
        let rows = layout_graph(&[
            raw("C", &["B", "D"]),
            raw("B", &["A"]),
            raw("D", &["A"]),
            raw("A", &[]),
        ]);
        assert_eq!(rows.len(), 4);
        // C はレーン0、D 用にレーン1へ分岐
        assert_eq!(rows[0].dot_lane, 0);
        assert!(rows[0].connectors.contains(&1), "C→D の分岐コネクタ");
        // D はレーン1
        assert_eq!(rows[2].dot_lane, 1);
        // A で 2 レーンが合流（レーン1→0）
        assert_eq!(rows[3].dot_lane, 0);
        assert!(rows[3].connectors.contains(&1), "D 側レーンが A で合流");
        // A は根（下へ伸びる線は無い）
        assert!(rows[3].lanes_out.is_empty());
    }

    #[test]
    fn git_log_graph_linear_on_temp_repo() {
        let root = scratch("gitgraph");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&["init", "-q"]).status.success() {
            return;
        }
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "tester"]);
        // 改行変換を切る。Windows の Git は既定で core.autocrlf=true（インストーラ既定）なので、
        // 切らないと checkout したファイルが CRLF になり「書いた内容と読んだ内容が違う」で落ちる。
        // このテストが見たいのは merge/status であって改行ではない（WINDOWS-PORT.md §4）。
        git(&["config", "core.autocrlf", "false"]);
        for name in ["one", "two", "three"] {
            std::fs::write(root.join("a.txt"), format!("{name}\n")).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", name]);
        }
        let graph = git_log_graph(&root, 10);
        assert_eq!(graph.len(), 3);
        // 直線履歴 → 全部レーン0・要約は新しい順（three → two → one）
        assert!(graph.iter().all(|commit| commit.dot_lane == 0));
        assert_eq!(graph[0].summary, "three");
        assert_eq!(graph[2].summary, "one");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_github_slug_handles_https_and_ssh() {
        assert_eq!(
            parse_github_slug("https://github.com/iKora128/necoder.git").as_deref(),
            Some("iKora128/necoder")
        );
        assert_eq!(
            parse_github_slug("git@github.com:iKora128/necoder.git").as_deref(),
            Some("iKora128/necoder")
        );
        assert_eq!(
            parse_github_slug("https://github.com/owner/repo").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(
            parse_github_slug("ssh://git@github.com/owner/repo.git").as_deref(),
            Some("owner/repo")
        );
        // GitHub 以外・段数不一致は None
        assert_eq!(parse_github_slug("https://gitlab.com/owner/repo.git"), None);
        assert_eq!(
            parse_github_slug("git@github.com:owner/repo/extra.git"),
            None
        );
        assert_eq!(parse_github_slug("git@github.com:owner"), None);
    }

    /// O23（A23）: 自動で名付けたブランチを改名する。同じ名前があれば番号を付け、人が切り替えた
    /// worktree と push 済みのブランチは断る。
    #[test]
    fn auto_named_task_branches_are_renamed_only_when_safe() {
        let base = scratch("rename_branch");
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&repo, &["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(repo.join("a.txt"), "1\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "first"]);
        git(&repo, &["branch", "task/fix-login"]);
        let task = base.join("task");
        let task_str = task.to_string_lossy().to_string();
        assert!(git(
            &repo,
            &["worktree", "add", "-q", "-b", "task/task", &task_str]
        )
        .status
        .success());

        let renamed = rename_task_branch_on(&LocalHost, &task, "task/task", "fix-login").unwrap();
        assert_eq!(renamed, "task/fix-login-2", "同じ名前は避ける");
        let head = git(&task, &["symbolic-ref", "--short", "HEAD"]);
        assert_eq!(
            String::from_utf8_lossy(&head.stdout).trim(),
            "task/fix-login-2"
        );
        assert!(
            rename_task_branch_on(&LocalHost, &task, "task/task", "other").is_err(),
            "もう元の名前に居ない"
        );

        // 起点を追跡しているだけなら改名する（追跡の設定ごと運ぶ）。
        git(&task, &["config", "branch.task/fix-login-2.remote", "."]);
        git(
            &task,
            &["config", "branch.task/fix-login-2.merge", "refs/heads/main"],
        );
        let renamed =
            rename_task_branch_on(&LocalHost, &task, "task/fix-login-2", "again").unwrap();
        assert_eq!(renamed, "task/again");
        let merge = git(&task, &["config", "--get", "branch.task/again.merge"]);
        assert_eq!(
            String::from_utf8_lossy(&merge.stdout).trim(),
            "refs/heads/main"
        );

        // 同じ名前で push した（`git push -u` の追跡）なら断る。
        git(
            &task,
            &["config", "branch.task/again.merge", "refs/heads/task/again"],
        );
        assert!(rename_task_branch_on(&LocalHost, &task, "task/again", "later").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn task_slug_is_ascii_first_line_and_never_empty() {
        // 1 行目だけ・小文字 ASCII・区切りは '-' に畳む（FLEET-V2 §4.1）。
        assert_eq!(task_slug("Rope 設計 (undo)\n2 行目は無視"), "rope-undo");
        assert_eq!(task_slug("  --Fix:  Login!!  "), "fix-login");
        // 40 字で切り、末尾の '-' は残さない。
        let long = task_slug(&"abcdefghij-".repeat(6));
        assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
        // ASCII が 1 文字も無ければ既定名（branch 名が空にならない）。
        assert_eq!(task_slug("設計"), "task");
        assert_eq!(task_slug(""), "task");
    }

    /// O22: worktree の大きさ。自前で歩く方はファイルの長さの合計、`du` の方は少なくともそれ以上。
    #[test]
    fn worktree_sizes_are_measured() {
        let base = scratch("disk_usage");
        std::fs::create_dir_all(base.join("nested/deeper")).unwrap();
        std::fs::write(base.join("a.bin"), vec![0u8; 64 * 1024]).unwrap();
        std::fs::write(base.join("nested/deeper/b.bin"), vec![0u8; 32 * 1024]).unwrap();
        assert_eq!(local_tree_size(&base), 96 * 1024);
        let measured = disk_usage_on(&LocalHost, &base).expect("測れる");
        assert!(measured >= 96 * 1024, "{measured}");
        assert_eq!(
            disk_usage_on(&LocalHost, &base.join("nowhere")),
            None,
            "無いフォルダは測れない"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// O20: ＋ Task の「詳細」— 名前を決める / 起点を決める / 既にあるブランチの worktree を作る。
    #[test]
    fn tasks_can_start_from_a_chosen_branch_or_base() {
        let base = scratch("task_start");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join("a.txt"), "1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let first = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();
        std::fs::write(root.join("a.txt"), "2\n").unwrap();
        git(&["commit", "-qam", "second"]);
        git(&["branch", "feature/existing"]);
        let head_of = |dir: &Path| {
            let output = child_process::command("git")
                .current_dir(dir)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        let start = |branch: &str, base: &str| TaskStart {
            branch: (!branch.is_empty()).then(|| branch.to_string()),
            base: (!base.is_empty()).then(|| base.to_string()),
            skip_setup: false,
        };

        // 名前も起点も空 = 従来どおり task/<slug> を HEAD から。
        let (target, branch, _) =
            create_task_with_on(&LocalHost, &root, "Fix the parser", &start("", "")).unwrap();
        assert_eq!(branch, "task/fix-the-parser");
        assert_eq!(head_of(&target), head_of(&root));

        // 名前を決め、1 つ前のコミットから切る。
        let (target, branch, _) =
            create_task_with_on(&LocalHost, &root, "x", &start("feature/new", &first)).unwrap();
        assert_eq!(branch, "feature/new");
        assert!(target.ends_with("feature-new"));
        assert_eq!(head_of(&target), first, "起点から切れる");

        // 既にあるブランチ = その worktree を作る（新しいブランチは切らない）。
        let (target, branch, _) =
            create_task_with_on(&LocalHost, &root, "x", &start("feature/existing", "")).unwrap();
        assert_eq!(branch, "feature/existing");
        assert_eq!(head_of(&target), head_of(&root));
        assert_eq!(
            git_branches_on(&LocalHost, &root)
                .iter()
                .filter(|known| known.as_str() == "feature/existing")
                .count(),
            1
        );

        // 起点だけ = 名前は自動。
        let (target, branch, _) =
            create_task_with_on(&LocalHost, &root, "Old base", &start("", &first)).unwrap();
        assert_eq!(branch, "task/old-base");
        assert_eq!(head_of(&target), first);

        // 使えない名前は断る。
        assert!(create_task_with_on(&LocalHost, &root, "x", &start("bad..name", "")).is_err());

        // repo ごとの既定の起点（`.necoder/settings.json` の task_base）: 起点を指定しない新しい
        // ブランチはそこから切る。指定した起点・既にあるブランチはそちらが勝つ。
        std::fs::create_dir_all(root.join(".necoder")).unwrap();
        std::fs::write(
            root.join(".necoder/settings.json"),
            format!(r#"{{ "task_base": " {first} " }}"#),
        )
        .unwrap();
        assert_eq!(
            repository_task_base_on(&LocalHost, &root).as_deref(),
            Some(first.as_str())
        );
        let (target, branch, _) =
            create_task_with_on(&LocalHost, &root, "From default", &start("", "")).unwrap();
        assert_eq!(branch, "task/from-default");
        assert_eq!(head_of(&target), first, "名前も起点も空 = repo の既定から");
        let (target, _, _) =
            create_task_with_on(&LocalHost, &root, "x", &start("feature/named", "")).unwrap();
        assert_eq!(head_of(&target), first, "名前だけ = repo の既定から");
        let (target, _, _) =
            create_task_with_on(&LocalHost, &root, "Explicit", &start("", "HEAD")).unwrap();
        assert_eq!(head_of(&target), head_of(&root), "指定した起点が勝つ");
        let (target, _, _) = create_named_task_on(&LocalHost, &root, "CLI", false).unwrap();
        assert_eq!(head_of(&target), first, "ne fleet create も同じ既定");
        std::fs::write(root.join(".necoder/settings.json"), r#"{ "task_base": "" }"#).unwrap();
        assert_eq!(repository_task_base_on(&LocalHost, &root), None, "空は無いのと同じ");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Remote SSH のプロジェクトでも Task の worktree は手元と同じ `<project>-worktrees/<名前>` に作り、その中の
    /// 読み書き・準備スクリプト・`.worktreeinclude`・git が通る。SSH の host（daemon は開いた project の外を断る）
    /// は project root とその置き場の worktree だけを扱い、それ以外のパスは今までどおり断る（2026-12-03）。
    #[cfg(unix)]
    #[test]
    fn remote_task_worktrees_are_made_next_to_the_project_and_nothing_else_is_reachable() {
        let base = scratch("remote_task");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let base = paths::canonicalize(&base).unwrap();
        let root = base.join("repo");
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join("a.txt"), "1\n").unwrap();
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(root.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(root.join(".worktreeinclude"), ".env\n").unwrap();
        std::fs::create_dir_all(root.join(".necoder")).unwrap();
        std::fs::write(
            root.join(".necoder/worktree-setup.sh"),
            "#!/bin/sh\npwd > setup-ran.txt\n",
        )
        .unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let remote: std::sync::Arc<dyn Host> = host::RemoteHost::connect_in_process(&root).unwrap();
        let worktrees = base.join("repo-worktrees");

        // ＋ Task と同じ作り方: 置き場に worktree とブランチ、持ち込みと準備スクリプトも通る。
        let (target, branch, failure) = create_task_with_on(
            remote.as_ref(),
            &root,
            "Fix the parser",
            &TaskStart::default(),
        )
        .unwrap();
        assert_eq!(failure, None);
        assert_eq!(target, worktrees.join("fix-the-parser"));
        assert_eq!(branch, "task/fix-the-parser");
        assert!(git_branches_on(remote.as_ref(), &root).contains(&branch));
        assert_eq!(
            std::fs::read_to_string(target.join(".env")).unwrap(),
            "SECRET=1\n"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("setup-ran.txt"))
                .unwrap()
                .trim(),
            target.display().to_string(),
            "準備スクリプトは worktree を cwd に走る"
        );

        // 開いた worktree の中で読み書き・git ができる（Task の画面と担当が使う口）。
        let worktree = Worktree::with_host(remote.clone(), &target).unwrap();
        assert_eq!(worktree.root(), target);
        assert!(worktree.is_remote());
        let host = worktree.host().clone();
        let file = target.join("a.txt");
        let content = host.read_file(&file).unwrap();
        host.write_file(
            &file,
            b"2\n",
            host::WriteCondition::Matches(content.revision),
        )
        .unwrap();
        let commit = run_git(host.as_ref(), &target, ["commit", "-qam", "edit"]).unwrap();
        assert!(commit.success(), "{}", git_fail_message(&commit));
        let branch_head = git(&["rev-parse", "task/fix-the-parser"]);
        assert_eq!(
            git_head_oid_on(remote.as_ref(), &target),
            Some(
                String::from_utf8_lossy(&branch_head.stdout)
                    .trim()
                    .to_string()
            ),
            "root の host からも worktree の git に届く"
        );

        // Captain の行の作り方（決めてから作る・既にあれば使う）も同じ置き場。
        let (planned, planned_branch) =
            plan_task_target_on(remote.as_ref(), &root, "Write README").unwrap();
        assert_eq!(planned, worktrees.join("write-readme"));
        let made =
            ensure_planned_task_worktree_on(remote.as_ref(), &root, &planned, &planned_branch)
                .unwrap();
        assert!(made.created_worktree && planned.join("a.txt").is_file());
        // 置き場に worktree でない物がある時は、SSH 先でも「既にある」と分かって断る。
        let (stray, stray_branch) = plan_task_target_on(remote.as_ref(), &root, "Stray").unwrap();
        std::fs::create_dir_all(&stray).unwrap();
        assert!(
            ensure_planned_task_worktree_on(remote.as_ref(), &root, &stray, &stray_branch).is_err()
        );

        // それ以外は今までどおり断る: root の隣の別フォルダ・置き場そのもの・`..` で抜ける書き方。
        std::fs::create_dir_all(base.join("other")).unwrap();
        std::fs::write(base.join("other/secret"), "x").unwrap();
        for path in [
            base.join("other/secret"),
            worktrees.clone(),
            target.join("../../other/secret"),
        ] {
            let error = format!("{:#}", remote.read_file(&path).unwrap_err());
            assert!(error.contains("path is outside remote project"), "{error}");
        }
        assert!(run_git(remote.as_ref(), &base.join("other"), ["status"]).is_err());
        assert!(remote
            .write_file(
                &base.join("other/new"),
                b"x",
                host::WriteCondition::NotExists
            )
            .is_err());
        assert!(!base.join("other/new").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// SSH の Task worktree を消す（レールの「ワークツリーを外す」・片付け）。worktree を開いた host は
    /// root = その worktree なので、本体作業ツリーを cwd にした `git worktree remove` / `git branch -D` は
    /// daemon が「path is outside remote project」で断る（2026-12-08 の不具合の再現）。本体の root を開いた host
    /// に持ち替える [`remove_worktree_from_main_on`] なら worktree もブランチも消え、root 外は引き続き断られる。
    #[cfg(unix)]
    #[test]
    fn remote_task_worktrees_are_removed_from_the_main_worktree_host() {
        let base = scratch("remote_remove");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let base = paths::canonicalize(&base).unwrap();
        let root = base.join("repo");
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join("a.txt"), "1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let remote: Arc<dyn Host> = host::RemoteHost::connect_in_process(&root).unwrap();
        let (target, branch, failure) =
            create_task_with_on(remote.as_ref(), &root, "Remove me", &TaskStart::default())
                .unwrap();
        assert_eq!(failure, None);

        // レールのスロットと同じ: worktree を開いた host（root = worktree）。
        let worktree = Worktree::with_host(remote.clone(), &target).unwrap();
        let scoped = worktree.host().clone();
        let main = main_worktree_of_on(scoped.as_ref(), &target).expect("本体が見つかる");
        assert_eq!(main, root);

        // 不具合の再現: 対象の host のまま本体を cwd にすると root の外として断られる。
        for result in [
            remove_worktree_on(scoped.as_ref(), &main, &target, true),
            delete_branch_on(scoped.as_ref(), &main, &branch, true),
        ] {
            let error = format!("{:#}", result.unwrap_err());
            assert!(error.contains("path is outside remote project"), "{error}");
        }
        assert!(target.is_dir(), "断られたので残っている");

        // root 外（本体でも置き場でもない場所）は持ち替えた後も断る。
        std::fs::create_dir_all(base.join("other")).unwrap();
        let main_host = scoped.host_for_project(&main).unwrap();
        assert!(run_git(main_host.as_ref(), &base.join("other"), ["status"]).is_err());
        assert!(run_git(scoped.as_ref(), &base.join("other"), ["status"]).is_err());

        // 修正後: 本体の root の host で worktree とブランチを消せる。
        remove_worktree_from_main_on(scoped.as_ref(), &main, &target, Some(&branch)).unwrap();
        assert!(!target.exists());
        assert!(!git_branches_on(remote.as_ref(), &root).contains(&branch));
        assert!(git_worktrees_on(remote.as_ref(), &root)
            .iter()
            .all(|worktree| worktree.path != target));
        std::fs::remove_dir_all(&base).ok();
    }

    /// R09: Captain の分解案の行は名前と場所を先に決め（`plan_task_target_on`）、作る時は既にある物を使う。
    /// 前の起動で作ってあった worktree・ブランチだけ・何も無い、のどれでも 2 本目を作らない。取り違えそうな時
    /// （その場所に別のブランチの worktree・worktree でない物・そのブランチを別の場所で使っている）は断る。
    #[test]
    fn planned_task_worktrees_are_reused_instead_of_made_twice() {
        let base = scratch("planned_task");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join("a.txt"), "1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let task_branches = || {
            git_branches_on(&LocalHost, &root)
                .into_iter()
                .filter(|branch| branch.starts_with("task/"))
                .collect::<Vec<_>>()
        };

        // 何も無い: 決めた名前と場所で作る。
        let (target, branch) = plan_task_target_on(&LocalHost, &root, "Fix the parser").unwrap();
        assert_eq!(branch, "task/fix-the-parser");
        assert!(target.ends_with("fix-the-parser"));
        assert!(!target.exists(), "決めるだけで作らない");
        let made = ensure_planned_task_worktree_on(&LocalHost, &root, &target, &branch).unwrap();
        assert!(made.created_branch && made.created_worktree);
        assert!(target.join("a.txt").exists());

        // 前の起動で作ってあった（記録を書く前に落ちた）: 作り直さずに使う。
        let again = ensure_planned_task_worktree_on(&LocalHost, &root, &target, &branch).unwrap();
        assert!(!again.created_branch && !again.created_worktree);
        assert_eq!(task_branches(), vec![branch.clone()], "2 本目のブランチを切らない");
        assert_eq!(git_worktrees_on(&LocalHost, &root).len(), 2, "統合先 + 1 本");

        // ブランチだけあった（ブランチを切った所で落ちた）: そのブランチの worktree を作る。
        let (readme_target, readme_branch) =
            plan_task_target_on(&LocalHost, &root, "README").unwrap();
        git(&["branch", &readme_branch]);
        let made =
            ensure_planned_task_worktree_on(&LocalHost, &root, &readme_target, &readme_branch)
                .unwrap();
        assert!(!made.created_branch && made.created_worktree);
        assert!(readme_target.join("a.txt").exists());

        // 取り違えそうな時は作らずに断る。
        let (stray, stray_branch) = plan_task_target_on(&LocalHost, &root, "Stray").unwrap();
        std::fs::create_dir_all(stray.join("notes")).unwrap();
        assert!(
            ensure_planned_task_worktree_on(&LocalHost, &root, &stray, &stray_branch).is_err(),
            "worktree でない物がある"
        );
        assert!(
            ensure_planned_task_worktree_on(&LocalHost, &root, &target, "task/other").is_err(),
            "その場所に別のブランチの worktree"
        );
        let elsewhere = target.with_file_name("elsewhere");
        assert!(
            ensure_planned_task_worktree_on(&LocalHost, &root, &elsewhere, &branch).is_err(),
            "そのブランチを別の場所で使っている"
        );
        assert!(!elsewhere.exists());
        assert_eq!(
            task_branches(),
            vec![branch, readme_branch],
            "断った時はブランチを切らない"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// O20 / A24: リポジトリの `task_sparse` があれば、新しい Task はそのフォルダ（と根のファイル）だけを
    /// 取り出す。統合先はそのまま。既にあるブランチの worktree も同じ。変な書き方は捨てる。
    #[test]
    fn task_worktrees_follow_the_repository_sparse_list() {
        let base = scratch("task_sparse");
        let root = base.join("repo");
        for dir in ["web/src", "api/src", "docs", ".necoder"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join("web/src/a.txt"), "a\n").unwrap();
        std::fs::write(root.join("api/src/b.txt"), "b\n").unwrap();
        std::fs::write(root.join("docs/c.md"), "c\n").unwrap();
        std::fs::write(root.join("README.md"), "r\n").unwrap();
        std::fs::write(
            root.join(".necoder/settings.json"),
            r#"{ "task_sparse": ["web", "/docs/", "../evil", "-x", " "] }"#,
        )
        .unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        assert_eq!(
            repository_task_sparse_on(&LocalHost, &root),
            vec!["web".to_string(), "docs".to_string()],
            "前後の / は落とし、.. と - で始まる物と空は捨てる"
        );

        let (target, _, failure) =
            create_task_with_on(&LocalHost, &root, "Sparse", &TaskStart::default()).unwrap();
        assert_eq!(failure, None);
        assert!(target.join("web/src/a.txt").exists());
        assert!(target.join("docs/c.md").exists());
        assert!(target.join("README.md").exists(), "根のファイルは取り出す");
        assert!(!target.join("api").exists(), "書いていないフォルダは取り出さない");
        assert!(root.join("api/src/b.txt").exists(), "統合先はそのまま");
        let status = child_process::command("git")
            .current_dir(&target)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        assert!(status.stdout.is_empty(), "取り出した後は clean");

        git(&["branch", "feature/old"]);
        let existing = TaskStart {
            branch: Some("feature/old".to_string()),
            ..TaskStart::default()
        };
        let (target, _, _) = create_task_with_on(&LocalHost, &root, "x", &existing).unwrap();
        assert!(target.join("web/src/a.txt").exists());
        assert!(!target.join("api").exists(), "既にあるブランチも同じ");
        std::fs::remove_dir_all(&base).ok();
    }

    /// O20: `.worktreeinclude` に書かれ、かつ git が無視しているファイルだけを新しい Task へ持ち込む。
    #[test]
    fn worktree_include_brings_ignored_files_into_new_tasks() {
        let base = scratch("worktree_include");
        let root = base.join("repo");
        std::fs::create_dir_all(root.join("secrets")).unwrap();
        std::fs::create_dir_all(root.join("build")).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join(".gitignore"), ".env\nsecrets/\nbuild/\n*.log\n").unwrap();
        std::fs::write(
            root.join(".worktreeinclude"),
            // `.gitignore` と同じ約束: 否定で戻すなら親はディレクトリごとでなく `secrets/*` と書く。
            "# Task へ持ち込む\n.env\nsecrets/*\nnotes.txt\n!secrets/skip.json\n",
        )
        .unwrap();
        std::fs::write(root.join("a.txt"), "1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        std::fs::write(root.join(".env"), "TOKEN=local\n").unwrap();
        std::fs::write(root.join("secrets/key.json"), "{}\n").unwrap();
        std::fs::write(root.join("secrets/skip.json"), "{}\n").unwrap();
        std::fs::write(root.join("build/out.bin"), "bin").unwrap();
        std::fs::write(root.join("debug.log"), "log").unwrap();
        // 無視されていない追跡外（書きかけ）は、`.worktreeinclude` に書いてあっても持ち込まない。
        std::fs::write(root.join("notes.txt"), "draft").unwrap();

        let (target, _branch, failure) =
            create_task_with_on(&LocalHost, &root, "Use env", &TaskStart::default()).unwrap();
        assert_eq!(failure, None);
        assert_eq!(
            std::fs::read_to_string(target.join(".env")).unwrap(),
            "TOKEN=local\n"
        );
        assert!(target.join("secrets/key.json").exists());
        assert!(
            !target.join("secrets/skip.json").exists(),
            "否定（!）も効く"
        );
        assert!(
            !target.join("build/out.bin").exists(),
            "書いていない物は写さない"
        );
        assert!(!target.join("debug.log").exists());
        assert!(
            !target.join("notes.txt").exists(),
            "無視されていない物は写さない"
        );

        // 既にある物は上書きしない・上限を超えた分は数えて写さない。
        let second = base.join("second");
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(second.join(".env"), "TOKEN=mine\n").unwrap();
        let result =
            copy_worktree_includes_within_on(&LocalHost, &root, &second, 1, u64::MAX).unwrap();
        assert_eq!(result.already_there, 1);
        assert_eq!(result.copied, vec![PathBuf::from("secrets/key.json")]);
        assert_eq!(result.over_limit, 0);
        assert_eq!(
            std::fs::read_to_string(second.join(".env")).unwrap(),
            "TOKEN=mine\n"
        );
        let third = base.join("third");
        std::fs::create_dir_all(&third).unwrap();
        let result =
            copy_worktree_includes_within_on(&LocalHost, &root, &third, 1, u64::MAX).unwrap();
        assert_eq!(result.copied.len(), 1);
        assert_eq!(result.over_limit, 1, "件数の上限");

        // `.worktreeinclude` が無ければ何もしない。
        std::fs::remove_file(root.join(".worktreeinclude")).unwrap();
        let fourth = base.join("fourth");
        std::fs::create_dir_all(&fourth).unwrap();
        assert_eq!(
            copy_worktree_includes_on(&LocalHost, &root, &fourth).unwrap(),
            WorktreeIncludes::default()
        );
        std::fs::remove_dir_all(&base).ok();
    }

    /// O20・A05: `task_shared` のフォルダは、統合先の同じフォルダへのリンクとして新しい Task に置く。
    /// `node_modules/` の書き方ではリンクは無視されないので `info/exclude` で無視させ、Task の
    /// `git status` を汚さない。やり直しても同じ。git が無視しないリンクは残さない。worktree を消しても
    /// 統合先の中身は残る。シンボリックリンクを使うので unix だけ（Windows は権限が要る）。
    #[cfg(unix)]
    #[test]
    fn shared_folders_are_linked_into_new_tasks_and_kept_out_of_git() {
        let base = scratch("task_shared");
        let root = base.join("repo");
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("tracked")).unwrap();
        std::fs::create_dir_all(root.join(".necoder")).unwrap();
        let git_in = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git_in(&root, &["init", "-q", "-b", "main"])
            .status
            .success()
        {
            return;
        }
        std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::write(
            root.join(".necoder/settings.json"),
            r#"{ "task_shared": ["node_modules", "tracked", "missing", "../evil", ".git/hooks"] }"#,
        )
        .unwrap();
        std::fs::write(root.join("tracked/a.txt"), "1\n").unwrap();
        git_in(&root, &["add", "-A"]);
        git_in(&root, &["commit", "-qm", "first"]);
        std::fs::write(
            root.join("node_modules/pkg/index.js"),
            "module.exports = 1;\n",
        )
        .unwrap();
        assert_eq!(
            repository_task_shared_on(&LocalHost, &root),
            vec!["node_modules", "tracked", "missing"],
            "`..` と `.git` の中は読まない"
        );

        let (target, branch, failure) =
            create_task_with_on(&LocalHost, &root, "Share deps", &TaskStart::default()).unwrap();
        assert_eq!(failure, None);
        let link = target.join("node_modules");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            root.join("node_modules")
        );
        assert_eq!(
            std::fs::read_to_string(link.join("pkg/index.js")).unwrap(),
            "module.exports = 1;\n",
            "統合先と同じ中身"
        );
        assert!(
            !target
                .join("tracked")
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink(),
            "追跡しているフォルダは checkout の物のまま"
        );
        assert!(!target.join("missing").exists());
        let status = git_in(&target, &["status", "--porcelain"]);
        assert_eq!(
            String::from_utf8_lossy(&status.stdout),
            "",
            "リンクは git status に出ない（commit されない）"
        );

        // やり直し（準備をやり直す）: 置き直さず、info/exclude にも 2 度書かない。
        prepare_task_worktree_on(&LocalHost, &root, &target, &branch, false).unwrap();
        let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(exclude.matches("/node_modules").count(), 1);
        assert_eq!(exclude.matches(SHARED_EXCLUDE_HEADER).count(), 1);

        // `.gitignore` の `!` が勝って無視できないなら、リンクを残さずにエラー。
        std::fs::write(root.join(".gitignore"), "!node_modules\nnode_modules/\n").unwrap();
        git_in(&root, &["commit", "-qam", "negate"]);
        let (other, _, failure) =
            create_task_with_on(&LocalHost, &root, "Negated", &TaskStart::default()).unwrap();
        assert!(
            failure.is_some_and(|failure| failure.contains("task_shared")),
            "失敗として知らせる"
        );
        assert!(
            other.join("node_modules").symlink_metadata().is_err(),
            "git が無視しないリンクは残さない"
        );

        // リンクは無視されているので、force なしの削除（片付けと同じ）で消せる。リンク先（統合先の中身）は残る。
        remove_worktree_on(&LocalHost, &root, &target, false).expect("汚れていない扱い");
        assert!(root.join("node_modules/pkg/index.js").exists());
        std::fs::remove_dir_all(&base).ok();
    }

    /// SSH の host と同じく、開いた根の外を cwd にしたコマンド・根の外への書き込み・たどった先が根の外に
    /// なる metadata を断る手元の host。`ln` を 1 つだけわざと失敗させられる（途中で失敗した時の後始末を見る）。
    #[cfg(unix)]
    struct ScopedHost {
        root: PathBuf,
        failing_link: Option<&'static str>,
    }

    #[cfg(unix)]
    impl ScopedHost {
        fn inside(&self, path: &Path) -> Result<()> {
            anyhow::ensure!(
                path.starts_with(&self.root),
                "path is outside remote project: {}",
                path.display()
            );
            Ok(())
        }
    }

    #[cfg(unix)]
    impl Host for ScopedHost {
        fn id(&self) -> &str {
            "scoped"
        }
        fn display_name(&self) -> &str {
            "scoped"
        }
        fn is_remote(&self) -> bool {
            true
        }
        fn host_for_project(&self, path: &Path) -> Result<std::sync::Arc<dyn Host>> {
            Ok(std::sync::Arc::new(ScopedHost {
                root: path.to_path_buf(),
                failing_link: self.failing_link,
            }))
        }
        fn canonicalize(&self, path: &Path) -> Result<PathBuf> {
            LocalHost.canonicalize(path)
        }
        fn metadata(&self, path: &Path) -> Result<host::HostMetadata> {
            // 接続先と同じく、リンクをたどった先で根の内か外かを見る。
            self.inside(&std::fs::canonicalize(path)?)?;
            LocalHost.metadata(path)
        }
        fn read_dir(&self, path: &Path) -> Result<Vec<host::HostEntry>> {
            self.inside(path)?;
            LocalHost.read_dir(path)
        }
        fn read_file(&self, path: &Path) -> Result<host::FileContent> {
            self.inside(path)?;
            LocalHost.read_file(path)
        }
        fn write_file(
            &self,
            path: &Path,
            bytes: &[u8],
            condition: host::WriteCondition,
        ) -> Result<host::FileRevision> {
            self.inside(path)?;
            LocalHost.write_file(path, bytes, condition)
        }
        fn list_files(&self, root: &Path, limit: usize) -> Result<Vec<PathBuf>> {
            self.inside(root)?;
            LocalHost.list_files(root, limit)
        }
        fn search_project(
            &self,
            root: &Path,
            spec: &host::TextSearchSpec,
            file_limit: usize,
        ) -> Result<Vec<host::TextSearchHit>> {
            self.inside(root)?;
            LocalHost.search_project(root, spec, file_limit)
        }
        fn run_command(&self, spec: &CommandSpec) -> Result<CommandOutput> {
            self.inside(&spec.cwd)?;
            if let Some(name) = self.failing_link {
                if spec.program == "ln" && spec.args.iter().any(|arg| arg.ends_with(name)) {
                    anyhow::bail!("わざと失敗: ln {name}");
                }
            }
            LocalHost.run_command(spec)
        }
        fn spawn_process(&self, spec: &CommandSpec) -> Result<host::HostProcess> {
            self.inside(&spec.cwd)?;
            LocalHost.spawn_process(spec)
        }
        fn terminal_launch(&self, cwd: &Path) -> Result<Option<host::TerminalLaunch>> {
            LocalHost.terminal_launch(cwd)
        }
    }

    /// O20: SSH の repo でも Task の準備が通る（Task の worktree の中のコマンドは Task の host で・
    /// `info/exclude` は統合先の host で）。1 つのリンクが途中で失敗しても、置けたリンクは git に無視させて
    /// から失敗を返す。やり直しは置いたリンクを見つけて（たどらずに）重ねて置かない。
    #[cfg(unix)]
    #[test]
    fn task_preparation_works_through_a_host_scoped_to_the_repository() {
        let base = scratch("scoped_prepare");
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let root = base.join("repo");
        for folder in ["node_modules/pkg", "cache", "web", "api", ".necoder"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let git_in = |dir: &Path, args: &[&str]| {
            child_process::command("git")
                .current_dir(dir)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git_in(&root, &["init", "-q", "-b", "main"])
            .status
            .success()
        {
            return;
        }
        // 準備スクリプトの印（setup-ran）も無視させる（git status はリンクだけを見たい）。
        std::fs::write(
            root.join(".gitignore"),
            "node_modules/\ncache/\nsetup-ran\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".necoder/settings.json"),
            r#"{ "task_shared": ["node_modules", "cache"], "task_sparse": ["web"] }"#,
        )
        .unwrap();
        std::fs::write(
            root.join(".necoder/worktree-setup.sh"),
            "echo ran > \"$NECODER_TASK_ROOT/web/setup-ran\"\n",
        )
        .unwrap();
        std::fs::write(root.join("web/a.txt"), "1\n").unwrap();
        std::fs::write(root.join("api/b.txt"), "2\n").unwrap();
        git_in(&root, &["add", "-A"]);
        git_in(&root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("node_modules/pkg/index.js"), "1\n").unwrap();

        let host = ScopedHost {
            root: root.clone(),
            failing_link: Some("cache"),
        };
        let (target, branch, failure) =
            create_task_with_on(&host, &root, "Scoped", &TaskStart::default()).unwrap();
        assert!(
            target.join("web/a.txt").exists(),
            "sparse も Task の host で"
        );
        assert!(!target.join("api").exists());
        assert!(
            target.join("web/setup-ran").exists(),
            "準備スクリプトも流れる"
        );
        let failure = failure.expect("cache のリンクは失敗として残る");
        assert!(failure.contains("わざと失敗"), "{failure}");
        assert!(target
            .join("node_modules")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());
        let status = git_in(&target, &["status", "--porcelain"]);
        assert_eq!(
            String::from_utf8_lossy(&status.stdout),
            "",
            "失敗があっても、置けたリンクは git に無視させてある"
        );

        // やり直し（失敗が消えた後）: node_modules は置き直さず、cache を置く。
        let host = ScopedHost {
            root: root.clone(),
            failing_link: None,
        };
        prepare_task_worktree_on(&host, &root, &target, &branch, false).expect("やり直せる");
        assert!(target
            .join("cache")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            String::from_utf8_lossy(&git_in(&target, &["status", "--porcelain"]).stdout),
            ""
        );
        assert!(
            !root.join("node_modules/node_modules").exists(),
            "リンクの中へ重ねて置かない"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    /// O20: 準備スクリプトは今回だけ飛ばせる。失敗した準備は直してからやり直せる。
    /// 準備スクリプトは POSIX shell で流す物なので unix だけ（Windows のローカルは
    /// `has_posix_shell` が false で、流さずに「shell が要る」を返す）。
    #[cfg(unix)]
    #[test]
    fn setup_can_be_skipped_and_retried() {
        let base = scratch("setup_retry");
        let root = base.join("repo");
        std::fs::create_dir_all(root.join(".necoder")).unwrap();
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return;
        }
        std::fs::write(root.join("a.txt"), "1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let script = worktree_setup_script(&root);
        std::fs::write(&script, "touch \"$NECODER_TASK_ROOT/prepared\"\n").unwrap();

        let skip = TaskStart {
            skip_setup: true,
            ..TaskStart::default()
        };
        let (target, _, failure) = create_task_with_on(&LocalHost, &root, "Quick", &skip).unwrap();
        assert_eq!(failure, None);
        assert!(!target.join("prepared").exists(), "飛ばした");

        let (target, branch, failure) =
            create_task_with_on(&LocalHost, &root, "Normal", &TaskStart::default()).unwrap();
        assert_eq!(failure, None);
        assert!(target.join("prepared").exists(), "既定は流す");

        std::fs::write(&script, "echo broken >&2\nexit 3\n").unwrap();
        let (target, branch_failed, failure) =
            create_task_with_on(&LocalHost, &root, "Broken", &TaskStart::default()).unwrap();
        let failure = failure.expect("準備の失敗を返す");
        assert!(failure.contains("broken"), "{failure}");
        // 直してからやり直す。
        std::fs::write(&script, "touch \"$NECODER_TASK_ROOT/prepared\"\n").unwrap();
        prepare_task_worktree_on(&LocalHost, &root, &target, &branch_failed, true).unwrap();
        assert!(target.join("prepared").exists());
        assert!(!branch.is_empty());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn task_worktrees_sit_beside_the_repository() {
        let dir = task_worktree_dir(Path::new("/work/necoder")).unwrap();
        assert_eq!(dir, PathBuf::from("/work/necoder-worktrees"));
        assert_eq!(worktree_setup_script(Path::new("/work/necoder")), PathBuf::from("/work/necoder/.necoder/worktree-setup.sh"));
        assert!(task_worktree_dir(Path::new("/")).is_none(), "親が無ければ作れない");
    }

    /// 検査用の一時 repo（git が無い環境では None＝スキップ）。フックは `hooks/` に置く
    /// （repo-local の `core.hooksPath` で指す＝利用者のグローバル設定に左右されない）。
    fn hook_repo(tag: &str) -> Option<PathBuf> {
        let root = scratch(tag);
        std::fs::create_dir_all(root.join("hooks")).ok()?;
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&root)
                .args(args)
                .output()
                .ok()
                .filter(|output| output.status.success())
        };
        git(&["init", "-q"])?;
        for (key, value) in [
            ("user.email", "t@example.com"),
            ("user.name", "tester"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "hooks"),
        ] {
            git(&["config", key, value])?;
        }
        Some(root)
    }

    /// 実行可能なフックを書く（unix のみ・Windows の Git は sh で走らせるが権限の付け方が違う）。
    #[cfg(unix)]
    fn write_hook(root: &Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = root.join("hooks").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // 使うのはフックを走らせるテスト（`#[cfg(unix)]`）だけ。Windows の `-D warnings` で未使用にしない。
    #[cfg(unix)]
    fn commit_count(root: &Path) -> usize {
        let output = child_process::command("git")
            .current_dir(root)
            .args(["rev-list", "--count", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    }

    #[test]
    fn unified_diff_body_has_one_line_per_diff_line() {
        let body = unified_diff_body("a\n\nb\n", "a\n\nc\n").unwrap();
        assert_eq!(
            body.lines().collect::<Vec<_>>(),
            ["@@ -1,3 +1,3 @@", " a", " ", "-b", "+c"]
        );
        // 末尾の改行だけの違いも差分として出る（1 行の入れ替え）。
        let body = unified_diff_body("a\n", "a").unwrap();
        assert_eq!(
            body.lines().collect::<Vec<_>>(),
            ["@@ -1,1 +1,1 @@", "-a", "+a"]
        );
        assert_eq!(
            unified_diff_body("a\r\nb\r\n", "a\nb\n"),
            None,
            "改行コードだけは差分にしない"
        );
    }

    #[test]
    fn automatic_git_disables_hooks_but_user_actions_keep_them() {
        // 自動で走る git（status 等）は hooksPath も封じる。
        assert_eq!(
            git_command_args(GitTrigger::Automatic, ["status", "--porcelain"]),
            [
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.ext.allow=never",
                "status",
                "--porcelain",
            ]
        );
        // 明示のコミット / push はフックを残す。fsmonitor と ext:: は両方の経路で封じる。
        let user = git_command_args(GitTrigger::UserAction, ["commit", "-m", "x"]);
        assert!(
            !user.iter().any(|arg| arg.starts_with("core.hooksPath")),
            "{user:?}"
        );
        assert!(user.contains(&"core.fsmonitor=false".to_string()));
        assert!(user.contains(&"protocol.ext.allow=never".to_string()));
        assert_eq!(user[user.len() - 3..], ["commit", "-m", "x"]);
    }

    #[test]
    fn failure_output_keeps_the_command_output_apart_from_the_headline() {
        let output = CommandOutput {
            status_code: Some(1),
            stdout: b"ignored".to_vec(),
            stderr: b"pre-commit: trailing whitespace\n".to_vec(),
        };
        let error = ensure_command_success(&output, "コミットに失敗").unwrap_err();
        assert_eq!(failure_output(&error), "pre-commit: trailing whitespace");
        // 従来のログ表記（見出し: 出力）は変わらない。
        assert_eq!(
            format!("{error:#}"),
            "コミットに失敗: pre-commit: trailing whitespace"
        );
        // git を起動できなかった等は、連鎖全体を理由にする。
        let spawn = anyhow::anyhow!("No such file or directory").context("git の実行に失敗");
        assert_eq!(
            failure_output(&spawn),
            "git の実行に失敗: No such file or directory"
        );
    }

    /// パネルからのコミットはフックを走らせ、止められたらフックの出力を返す。
    /// 自動で走る git（worktree 作成）はフックを走らせない。
    #[cfg(unix)]
    #[test]
    fn commit_runs_hooks_and_reports_their_output() {
        let Some(root) = hook_repo("hooks_commit") else {
            return; // git 無し環境はスキップ
        };
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        stage_all(&root).unwrap();
        commit(&root, "init").unwrap();

        write_hook(
            &root,
            "pre-commit",
            "echo 'pre-commit: 末尾に空白があります' >&2\nexit 1",
        );
        std::fs::write(root.join("a.txt"), "two \n").unwrap();
        stage_all(&root).unwrap();
        let error = commit(&root, "blocked").unwrap_err();
        assert!(
            failure_output(&error).contains("pre-commit: 末尾に空白があります"),
            "{error:#}"
        );
        assert_eq!(commit_count(&root), 1, "フックが止めたらコミットされない");

        write_hook(&root, "pre-commit", "touch pre-commit-ran\nexit 0");
        write_hook(
            &root,
            "commit-msg",
            "grep -q '^fix' \"$1\" || { echo 'commit-msg: fix で始めてください' >&2; exit 1; }",
        );
        let error = commit(&root, "tidy").unwrap_err();
        assert!(
            failure_output(&error).contains("commit-msg: fix で始めてください"),
            "{error:#}"
        );
        commit(&root, "fix: trailing space").unwrap();
        assert!(root.join("pre-commit-ran").exists(), "pre-commit が走った");
        assert_eq!(commit_count(&root), 2);

        // 自動の git は hooksPath を /dev/null に向けるので post-checkout は走らない。
        write_hook(&root, "post-checkout", "touch post-checkout-ran");
        let worktree = scratch("hooks_commit_worktree");
        create_task_worktree_on(&LocalHost, &root, &worktree, "task/hooks").unwrap();
        assert!(
            !root.join("post-checkout-ran").exists()
                && !worktree.join("post-checkout-ran").exists(),
            "自動の git でフックが走った"
        );
        remove_worktree(&root, &worktree, true).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// パネルからの push は pre-push を走らせ、止められたらその出力を返す。
    #[cfg(unix)]
    #[test]
    fn push_runs_the_pre_push_hook() {
        let Some(root) = hook_repo("hooks_push") else {
            return;
        };
        let bare = scratch("hooks_push_remote");
        std::fs::create_dir_all(&bare).unwrap();
        let bare_init = child_process::command("git")
            .current_dir(&bare)
            .args(["init", "-q", "--bare"])
            .output()
            .unwrap();
        assert!(bare_init.status.success());
        child_process::command("git")
            .current_dir(&root)
            .args(["remote", "add", "origin", &bare.to_string_lossy()])
            .output()
            .unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        stage_all(&root).unwrap();
        commit(&root, "init").unwrap();
        push(&root).unwrap(); // upstream 未設定 → set-upstream で通る（フック無し）

        write_hook(
            &root,
            "pre-push",
            "echo 'pre-push: テストが落ちています' >&2\nexit 1",
        );
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        stage_all(&root).unwrap();
        commit(&root, "second").unwrap();
        let error = push(&root).unwrap_err();
        assert!(
            failure_output(&error).contains("pre-push: テストが落ちています"),
            "{error:#}"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&bare);
    }

    /// Fleet の「変更」から開く diff は Task の base と比べる。エージェントがコミット済みの変更は
    /// HEAD 比較では消えるが、base 比較なら出る。削除・新規・フォルダごとの削除も区別する。
    #[test]
    fn diff_against_a_base_commit_shows_committed_deleted_and_new_files() {
        let Some(root) = hook_repo("diff_base") else {
            return;
        };
        let host = LocalHost::shared();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("gone.txt"), "bye\n").unwrap();
        std::fs::write(root.join("sub").join("deep.txt"), "deep\n").unwrap();
        stage_all(&root).unwrap();
        commit(&root, "base").unwrap();
        let base = git_head_oid_on(host.as_ref(), &root).unwrap();

        // エージェントのコミット（base より後）＋作業ツリーの削除・新規。
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        stage_all(&root).unwrap();
        commit(&root, "agent").unwrap();
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        std::fs::remove_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("new.txt"), "new\n").unwrap();

        let a = root.join("a.txt");
        let task_base = DiffBase::Commit(base.clone());
        assert_eq!(
            diff_file_on(host.as_ref(), &a, &DiffBase::Head, Some("two\n")),
            FileDiff::Unchanged,
            "HEAD 比較ではコミット済みの変更が消える（直した不具合の再現）"
        );
        match diff_file_on(host.as_ref(), &a, &task_base, Some("two\n")) {
            FileDiff::Modified(body) => {
                assert!(body.contains("-one") && body.contains("+two"), "{body}")
            }
            other => panic!("base 比較なら中身が出る: {other:?}"),
        }
        match diff_file_on(host.as_ref(), &root.join("gone.txt"), &task_base, None) {
            FileDiff::Deleted(body) => assert!(body.contains("-bye"), "{body}"),
            other => panic!("削除は削除として出る: {other:?}"),
        }
        match diff_file_on(
            host.as_ref(),
            &root.join("sub").join("deep.txt"),
            &task_base,
            None,
        ) {
            FileDiff::Deleted(body) => assert!(body.contains("-deep"), "{body}"),
            other => panic!("フォルダごと消えても削除として出る: {other:?}"),
        }
        match diff_file_on(
            host.as_ref(),
            &root.join("new.txt"),
            &task_base,
            Some("new\n"),
        ) {
            FileDiff::Added(body) => assert!(body.contains("+new"), "{body}"),
            other => panic!("base に無いファイルは新規: {other:?}"),
        }
        assert_eq!(
            diff_file_on(host.as_ref(), &root.join("never.txt"), &task_base, None),
            FileDiff::Missing
        );

        assert_eq!(
            rev_text_on(host.as_ref(), &a, &base).as_deref(),
            Some("one\n")
        );
        assert_eq!(
            rev_text_on(host.as_ref(), &root.join("new.txt"), &base),
            None
        );
        assert_eq!(
            rev_text_on(host.as_ref(), &a, "--output=/tmp/necoder-probe"),
            None,
            "オプションに見える rev は git に渡さない"
        );
        assert_eq!(task_base.label(), base[..7]);
        assert_eq!(DiffBase::Head.label(), "HEAD");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// GUI / CLI 共通の Task 作成先。タイトルは表示用、branch は安全な ASCII slug に分ける。
pub fn task_slug(title: &str) -> String {
    let text: String = title.lines().next().unwrap_or("").chars().map(|c| {
        if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }
    }).collect();
    let slug = text.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
    let slug = slug.chars().take(40).collect::<String>().trim_end_matches('-').to_string();
    if slug.is_empty() { "task".to_string() } else { slug }
}

/// Task の worktree を置く親フォルダ `<repo の親>/<repo 名>-worktrees`（FLEET-V2 §4.1・§6.1）。
/// ダイアログの表示と実際の作成が同じ場所を指すよう、計算はここ 1 か所に置く。
/// SSH の host が root の外でも扱えるのはこの直下の worktree だけ（[`host::task_worktree_dir`] と同じ）。
pub fn task_worktree_dir(root: &Path) -> Option<PathBuf> {
    host::task_worktree_dir(root)
}

/// 準備スクリプトの置き場所（統合先の worktree 基準・§6.2）。
pub fn worktree_setup_script(root: &Path) -> PathBuf {
    root.join(".necoder/worktree-setup.sh")
}

/// 「作る」ボタンが書く準備スクリプトのテンプレ（§6.2 の 3 用途そのまま）。
/// necoder に言語の知識を持たせない — Rust 固有の `CARGO_TARGET_DIR` 共有はスクリプト側の判断。
pub const WORKTREE_SETUP_TEMPLATE: &str = r#"#!/bin/sh
# necoder の Task worktree 準備スクリプト。worktree 作成直後に 1 回、その worktree を cwd にして走る。
# 環境: NECODER_MAIN_ROOT（統合先）/ NECODER_TASK_ROOT（新 worktree）/ NECODER_TASK_BRANCH
set -e
# 1) 追跡外ファイルを持ち込む（worktree には commit 済みしか入らない）
for f in .env .env.local .necoder/settings.local.json; do
  if [ -f "$NECODER_MAIN_ROOT/$f" ]; then
    mkdir -p "$(dirname "$NECODER_TASK_ROOT/$f")"
    cp "$NECODER_MAIN_ROOT/$f" "$NECODER_TASK_ROOT/$f"
  fi
done
# 2) Task のプロセス（ACP・ターミナル）に渡す環境変数（KEY=VALUE を 1 行ずつ・.gitignore 推奨）
mkdir -p "$NECODER_TASK_ROOT/.necoder"
cat > "$NECODER_TASK_ROOT/.necoder/task.env" <<ENV
CARGO_TARGET_DIR=$NECODER_MAIN_ROOT/target
ENV
# 3) 依存の準備（言語ごと・任意）
# pnpm install --prefer-offline
"#;

/// Task の worktree のディスク上の大きさ（バイト・O22 の片付けで並べる）。背景で呼ぶ。
/// POSIX のシェルがあれば `du -sk`（リモートも同じ・ブロック単位なので消した時に空く量に近い）、
/// 無ければ（Windows のローカル）ファイルの長さを歩いて足す。読めなければ None。
/// 読めないフォルダがあって `du` が失敗を返しても、合計が出ていればそれを使う。
pub fn disk_usage_on(host: &dyn Host, root: &Path) -> Option<u64> {
    // 無いフォルダは測れない。どの OS でも同じ答えにする（自前で歩く方は無くても 0 を返してしまう）。
    if !host.metadata(root).is_ok_and(|metadata| metadata.is_dir) {
        return None;
    }
    if host.has_posix_shell() {
        let output = host.run_command(&host.shell_script("du -sk .", root)).ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let kib: u64 = text.lines().last()?.split_whitespace().next()?.parse().ok()?;
        return Some(kib * 1024);
    }
    if host.is_remote() {
        return None;
    }
    Some(local_tree_size(root))
}

/// ローカルのフォルダの中のファイルの長さの合計（シンボリックリンクはたどらない）。
fn local_tree_size(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            // DirEntry の metadata はリンクをたどらない（リンク先を二重に数えない）。
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                total += metadata.len();
            }
        }
    }
    total
}

/// リポジトリの既定の起点（O20）: 統合先の `.necoder/settings.json` の `task_base`
/// （例 `"origin/develop"`）。＋ Task・fan-out・`ne fleet create` が起点を指定せずに**新しいブランチを
/// 切る**時に使う。無い・読めない・空 = 統合先の HEAD。Host 越しに読む（SSH の先の repo でも同じ）。
pub fn repository_task_base_on(host: &dyn Host, root: &Path) -> Option<String> {
    let content = host
        .read_file(&root.join(".necoder").join("settings.json"))
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&content.bytes).ok()?;
    value
        .get("task_base")?
        .as_str()
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .map(str::to_string)
}

/// worktree を作って準備を一度だけ実行する。準備失敗でも作成済み worktree を返し、台帳に failed を残せる。
/// 起点はリポジトリの既定（[`repository_task_base_on`]）、無ければ統合先の HEAD。
pub fn create_named_task_on(host: &dyn Host, root: &Path, title: &str, run_setup: bool) -> Result<(PathBuf, String, Option<String>)> {
    let worktrees = task_worktree_dir(root).context("worktree の作成先がありません")?;
    let stem = task_slug(title);
    let used = git_branches_on(host, root);
    let mut number = 1;
    let (branch, target) = loop {
        let suffix = if number == 1 { stem.clone() } else { format!("{stem}-{number}") };
        let branch = format!("task/{suffix}");
        let target = worktrees.join(&suffix);
        if !used.contains(&branch) && host.metadata(&target).is_err() { break (branch, target); }
        number += 1;
    };
    match repository_task_base_on(host, root) {
        Some(base) => create_task_worktree_from_on(host, root, &target, &branch, &base)?,
        None => create_task_worktree_on(host, root, &target, &branch)?,
    }
    let failure = prepare_task_worktree_on(host, root, &target, &branch, run_setup).err().map(|error| format!("{error:#}"));
    Ok((target, branch, failure))
}

/// ＋ Task の作り方（O20・ダイアログの「詳細」）。どちらも空なら [`create_named_task_on`] と同じ。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskStart {
    /// ブランチ名。空 = 1 行目から `task/<slug>`。**既にあるローカルブランチ名なら、そのブランチの
    /// worktree を作る**（新しいブランチは切らない・起点は使わない）。
    pub branch: Option<String>,
    /// 新しいブランチを切る起点（ブランチ / タグ / コミット）。空 = リポジトリの既定
    /// （[`repository_task_base_on`]）、それも無ければ統合先の HEAD。
    pub base: Option<String>,
    /// 準備スクリプトを今回は流さない（`.worktreeinclude` の持ち込みはする・O20）。
    pub skip_setup: bool,
}

/// [`TaskStart`] に従って Task の worktree を作り、準備スクリプトを流す（O20）。
/// 返すのは `(worktree, ブランチ, 準備の失敗)`。
pub fn create_task_with_on(
    host: &dyn Host,
    root: &Path,
    title: &str,
    start: &TaskStart,
) -> Result<(PathBuf, String, Option<String>)> {
    let branch = start
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|branch| !branch.is_empty());
    let base = start
        .base
        .as_deref()
        .map(str::trim)
        .filter(|base| !base.is_empty());
    let run_setup = !start.skip_setup;
    // 起点の指定が無ければリポジトリの既定（O20）。名前も起点も空なら下の create_named_task_on が読む。
    let repository_base = if base.is_none() && branch.is_some() {
        repository_task_base_on(host, root)
    } else {
        None
    };
    let base = base.or(repository_base.as_deref());
    let Some(branch) = branch else {
        if base.is_none() {
            return create_named_task_on(host, root, title, run_setup);
        }
        // 名前は自動・起点だけ指定。
        let (target, branch) = free_task_target(host, root, &task_slug(title))?;
        create_task_worktree_from_on(host, root, &target, &branch, base.unwrap_or("HEAD"))?;
        let failure = prepare_task_worktree_on(host, root, &target, &branch, run_setup)
            .err()
            .map(|error| format!("{error:#}"));
        return Ok((target, branch, failure));
    };
    let worktrees = task_worktree_dir(root).context("worktree の作成先がありません")?;
    let folder = branch.replace('/', "-");
    let mut target = worktrees.join(&folder);
    let mut number = 2;
    while host.metadata(&target).is_ok() {
        target = worktrees.join(format!("{folder}-{number}"));
        number += 1;
    }
    if git_branches_on(host, root).iter().any(|known| known == branch) {
        // 既にあるブランチ = その worktree を作る（別の worktree で使っていれば git が断る）。
        add_task_worktree_on(host, root, &target, None, branch)?;
    } else {
        let valid = run_git(host, root, ["check-ref-format", "--branch", branch])
            .is_ok_and(|output| output.success());
        anyhow::ensure!(valid, "ブランチ名に使えない文字があります: {branch}");
        create_task_worktree_from_on(host, root, &target, branch, base.unwrap_or("HEAD"))?;
    }
    let failure = prepare_task_worktree_on(host, root, &target, branch, run_setup)
        .err()
        .map(|error| format!("{error:#}"));
    Ok((target, branch.to_string(), failure))
}

/// 作業の中身から git のブランチ名の元（英語の短い句）を 1 行もらう（O23・A23）。呼ぶ側が
/// [`task_slug`] で整える。失敗（CLI 未導入・空応答）は `Err`（名前は変えない）。
pub fn name_branch_on(
    host: &dyn Host,
    dir: &Path,
    excerpt: &str,
    template: &str,
) -> Result<String> {
    // 引用符 / $ / バッククォートを含めない（sh -c の二重引用符に素で埋めるため）。
    let prompt = "入力はエージェントに頼んだ作業の説明です。この作業の git ブランチ名を付けて。\
        英語の小文字の単語を 2〜5 個ハイフンでつなぐ・記号やスラッシュや引用符は付けない・\
        ブランチ名だけを1行で出力して。";
    oneshot_line_on(host, dir, excerpt, template, prompt, 48)
}

/// 自動で名付けた Task のブランチ（`old`）を `task/<stem>` へ改名する（O23・A23）。同じ名前が
/// あれば `-2`・`-3`… を付ける。`dir` は Task の worktree。**断る**: その worktree がもう `old` に
/// 居ない（人が切り替えた・改名した）・`old` を同じ名前で push した（`git push -u` の追跡か、
/// どこかのリモートに同じ名前がある＝向こうの名前とずれる）。起点（`origin/main` など）を追跡して
/// いるだけなら push ではないので改名する（git は改名で追跡の設定も運ぶ）。
/// 返すのは改名した後の名前（空いている名前が `old` 自身ならそのまま）。
pub fn rename_task_branch_on(host: &dyn Host, dir: &Path, old: &str, stem: &str) -> Result<String> {
    let head = run_git(host, dir, ["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    anyhow::ensure!(
        head.success() && String::from_utf8_lossy(&head.stdout).trim() == old,
        "worktree がもう {old} に居ない"
    );
    let merge_key = format!("branch.{old}.merge");
    let merge = run_git(host, dir, ["config", "--get", merge_key.as_str()])?;
    let pushed_as_itself = merge.success()
        && String::from_utf8_lossy(&merge.stdout).trim() == format!("refs/heads/{old}");
    let remotes = run_git(
        host,
        dir,
        ["for-each-ref", "--format=%(refname:short)", "refs/remotes"],
    )?;
    let on_a_remote = String::from_utf8_lossy(&remotes.stdout)
        .lines()
        .any(|remote| remote.trim().ends_with(&format!("/{old}")));
    anyhow::ensure!(
        !pushed_as_itself && !on_a_remote,
        "{old} は push 済み（改名すると向こうの名前とずれる）"
    );
    let known = git_branches_on(host, dir);
    let mut candidate = format!("task/{stem}");
    let mut number = 2;
    while candidate != old && known.iter().any(|branch| *branch == candidate) {
        candidate = format!("task/{stem}-{number}");
        number += 1;
    }
    if candidate == old {
        return Ok(candidate);
    }
    let valid = run_git(
        host,
        dir,
        ["check-ref-format", "--branch", candidate.as_str()],
    )
    .is_ok_and(|output| output.success());
    anyhow::ensure!(valid, "ブランチ名に使えない文字があります: {candidate}");
    let renamed = run_git(host, dir, ["branch", "-m", old, candidate.as_str()])?;
    anyhow::ensure!(
        renamed.success(),
        "ブランチを改名できない: {}",
        git_fail_message(&renamed)
    );
    Ok(candidate)
}

/// Task のブランチ名（`task/<slug>`）と worktree の場所を、**作らずに**決める（[`create_named_task_on`] と同じ
/// 決め方）。Captain の分解案の行はこれを記録してから作る（R09・再開で同じ名前を使い、2 本目を作らない）。
/// 返すのは `(worktree の場所, ブランチ名)`。
pub fn plan_task_target_on(host: &dyn Host, root: &Path, title: &str) -> Result<(PathBuf, String)> {
    free_task_target(host, root, &task_slug(title))
}

/// 決めてあった名前と場所で用意した Task の worktree（[`ensure_planned_task_worktree_on`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedTaskWorktree {
    /// worktree の場所（git の一覧にある物を使った時はその表記）。
    pub path: PathBuf,
    /// このブランチを今切った（取り消したら消してよい）。
    pub created_branch: bool,
    /// worktree を今作った（前の起動で作ってあった物を使った時は false）。
    pub created_worktree: bool,
}

/// 決めてあった名前（`branch`）と場所（`target`）で Task の worktree を用意する（R09）。**既にあれば作らずに使う**:
/// その場所にそのブランチの worktree があればそれ、ブランチだけあればその worktree を作る（＋ Task の「既にある
/// ブランチ」と同じ）、どちらも無ければ起点（リポジトリの既定・無ければ統合先の HEAD）から新しく切る。
/// 取り違えそうな時は作らずに断る: その場所に別のブランチの worktree・worktree でない物がある、そのブランチを
/// 別の場所の worktree が使っている。準備（リンク・`.worktreeinclude`・準備スクリプト）はしない。
pub fn ensure_planned_task_worktree_on(
    host: &dyn Host,
    root: &Path,
    target: &Path,
    branch: &str,
) -> Result<PlannedTaskWorktree> {
    // git の一覧は正規化した綴りで出ることがある（macOS の /var と /private/var）。手元なら正規化して比べる。
    let canonical_target = if host.is_remote() {
        None
    } else {
        paths::canonicalize(target).ok()
    };
    let same_place = |listed: &Path| {
        listed == target
            || canonical_target
                .as_deref()
                .is_some_and(|canonical| paths::canonicalize(listed).ok().as_deref() == Some(canonical))
    };
    let worktrees = git_worktrees_on(host, root);
    if let Some(existing) = worktrees.iter().find(|worktree| same_place(&worktree.path)) {
        anyhow::ensure!(
            existing.branch.as_deref() == Some(branch),
            "{} には別のブランチ（{}）の worktree があります",
            target.display(),
            existing.branch.as_deref().unwrap_or("detached")
        );
        return Ok(PlannedTaskWorktree {
            path: existing.path.clone(),
            created_branch: false,
            created_worktree: false,
        });
    }
    if let Some(elsewhere) = worktrees
        .iter()
        .find(|worktree| worktree.branch.as_deref() == Some(branch))
    {
        anyhow::bail!(
            "{branch} は別の場所の worktree（{}）で使われています",
            elsewhere.path.display()
        );
    }
    anyhow::ensure!(
        host.metadata(target).is_err(),
        "{} が既にあります（worktree ではありません）",
        target.display()
    );
    if git_branches_on(host, root).iter().any(|known| known == branch) {
        add_task_worktree_on(host, root, target, None, branch)?;
        return Ok(PlannedTaskWorktree {
            path: target.to_path_buf(),
            created_branch: false,
            created_worktree: true,
        });
    }
    let valid = run_git(host, root, ["check-ref-format", "--branch", branch])
        .is_ok_and(|output| output.success());
    anyhow::ensure!(valid, "ブランチ名に使えない文字があります: {branch}");
    let base = repository_task_base_on(host, root);
    create_task_worktree_from_on(host, root, target, branch, base.as_deref().unwrap_or("HEAD"))?;
    Ok(PlannedTaskWorktree {
        path: target.to_path_buf(),
        created_branch: true,
        created_worktree: true,
    })
}

/// 空いている `task/<slug>`（と worktree の置き場）を探す（[`create_named_task_on`] と同じ決め方）。
fn free_task_target(host: &dyn Host, root: &Path, stem: &str) -> Result<(PathBuf, String)> {
    let worktrees = task_worktree_dir(root).context("worktree の作成先がありません")?;
    let used = git_branches_on(host, root);
    let mut number = 1;
    loop {
        let suffix = if number == 1 {
            stem.to_string()
        } else {
            format!("{stem}-{number}")
        };
        let branch = format!("task/{suffix}");
        let target = worktrees.join(&suffix);
        if !used.contains(&branch) && host.metadata(&target).is_err() {
            return Ok((target, branch));
        }
        number += 1;
    }
}

/// 起点 `base` から新しいブランチと worktree を作る（`git worktree add -b <branch> <path> <base>`）。
pub fn create_task_worktree_from_on(
    host: &dyn Host,
    dir: &Path,
    path: &Path,
    branch: &str,
    base: &str,
) -> Result<()> {
    anyhow::ensure!(!base.starts_with('-'), "起点に使えない名前です: {base}");
    add_task_worktree_on(host, dir, path, Some(branch), base)
}

/// `.worktreeinclude`（統合先のルート・`.gitignore` と同じ書き方）の置き場所（O20・A05）。
pub fn worktree_include_file(root: &Path) -> PathBuf {
    root.join(".worktreeinclude")
}

/// `.worktreeinclude` で持ち込む量の上限（件数・合計バイト）。`node_modules` のような大物を
/// 1 ファイルずつ写さない（それは準備スクリプトの `pnpm install` や symlink の仕事）。
pub const WORKTREE_INCLUDE_MAX_FILES: usize = 500;
pub const WORKTREE_INCLUDE_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// `.worktreeinclude` で持ち込んだ結果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WorktreeIncludes {
    /// 写したファイル（統合先からの相対パス）。
    pub copied: Vec<PathBuf>,
    /// 新しい worktree に既にあったので写さなかった数（上書きしない）。
    pub already_there: usize,
    /// 上限を超えたので写さなかった数。
    pub over_limit: usize,
}

/// `.worktreeinclude` に書かれ、**かつ git が無視している**追跡外のファイルを、統合先 `main` から
/// 新しい worktree `target` へ写す（Claude Code・Orca と同じ約束。`.env` のように commit しない
/// 物を Task へ持ち込む）。追跡中のファイルは checkout で既に入り、無視されていない追跡外の
/// ファイル（書きかけのソース）は持ち込まない。`.worktreeinclude` が無ければ何もしない。
///
/// 一致の判定は git 自身（`git ls-files --others --ignored`）に任せる＝否定（`!`）やディレクトリの
/// 書き方も `.gitignore` とまったく同じに効く。書き込みは `target` を開き直した host で行う
/// （SSH の host は project の外へ書けない）。
pub fn copy_worktree_includes_on(
    host: &dyn Host,
    main: &Path,
    target: &Path,
) -> Result<WorktreeIncludes> {
    copy_worktree_includes_within_on(
        host,
        main,
        target,
        WORKTREE_INCLUDE_MAX_FILES,
        WORKTREE_INCLUDE_MAX_BYTES,
    )
}

fn copy_worktree_includes_within_on(
    host: &dyn Host,
    main: &Path,
    target: &Path,
    max_files: usize,
    max_bytes: u64,
) -> Result<WorktreeIncludes> {
    let include = worktree_include_file(main);
    if host.metadata(&include).is_err() {
        return Ok(WorktreeIncludes::default());
    }
    let list = |extra: &str| -> Result<Vec<PathBuf>> {
        let output = run_git(
            host,
            main,
            ["ls-files", "-z", "--others", "--ignored", extra],
        )?;
        anyhow::ensure!(
            output.success(),
            "git ls-files に失敗: {}",
            git_fail_message(&output)
        );
        Ok(output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| PathBuf::from(String::from_utf8_lossy(entry).into_owned()))
            .collect())
    };
    let wanted = list(&format!("--exclude-from={}", include.to_string_lossy()))?;
    if wanted.is_empty() {
        return Ok(WorktreeIncludes::default());
    }
    let ignored: std::collections::HashSet<PathBuf> =
        list("--exclude-standard")?.into_iter().collect();
    let mut files: Vec<PathBuf> = wanted
        .into_iter()
        .filter(|relative| ignored.contains(relative))
        .collect();
    files.sort();
    let target_host = host.host_for_project(target)?;
    let mut result = WorktreeIncludes::default();
    let mut total = 0u64;
    for relative in files {
        let source = main.join(&relative);
        let destination = target.join(&relative);
        if target_host.metadata(&destination).is_ok() {
            result.already_there += 1;
            continue;
        }
        let size = host.metadata(&source).map(|metadata| metadata.len)?;
        if result.copied.len() >= max_files || total + size > max_bytes {
            result.over_limit += 1;
            continue;
        }
        let content = host
            .read_file(&source)
            .with_context(|| format!("読めない: {}", source.display()))?;
        target_host
            .write_file(
                &destination,
                &content.bytes,
                host::WriteCondition::NotExists,
            )
            .with_context(|| format!("書けない: {}", destination.display()))?;
        total += size;
        result.copied.push(relative);
    }
    Ok(result)
}

/// `task_shared` でリンクを置いた結果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SharedFolders {
    /// リンクを置いたフォルダ（根からの相対パス）。
    pub linked: Vec<String>,
    /// 置かなかったフォルダと理由（統合先に無い・git が無視していない・Task に既にある・親が無い）。
    pub skipped: Vec<(String, &'static str)>,
}

/// `info/exclude` に足す行の見出し（同じ見出しは 2 度書かない）。
const SHARED_EXCLUDE_HEADER: &str =
    "# necoder: task_shared で Task に置いたフォルダへのリンク（git にはファイルに見えるのでここで無視する）";

/// `task_shared`（[`repository_task_shared_on`]）のフォルダを、新しい worktree `target` に統合先 `main` の
/// 同じフォルダへのリンクとして置く（O20・A05。Orca の `sharedDirectories`）。中身は統合先と同じ物で、
/// Task の中で `npm install` すれば統合先のも変わる。
///
/// 置くのは、統合先にフォルダがあり、**統合先で git が無視している**物だけ（追跡しているフォルダは checkout で
/// 入る）。Task に既にある物・親のフォルダが無い物（sparse の外）は置かない（上書きしない）。
///
/// リンクは git にはフォルダでなくファイルに見えるので、`node_modules/` のような書き方では無視されず、
/// そのままだと `git add -A` でリンクが commit される。git が無視しないリンクは、共有の `info/exclude` に
/// `/<フォルダ>` を足して無視させる。それでも無視されない（`.gitignore` の `!` が勝つ等）リンクは消して
/// エラーにする＝ git が無視しないリンクは残さない。途中でリンクを置けなかった物があっても、置けた物の
/// この確かめは必ず済ませてからエラーを返す。前の回（やり直す前）に置いたリンクも確かめ直す
/// （無視させられなければ知らせるだけで、消しはしない）。
///
/// Task の中のコマンド・リンクは Task を開き直した host で、`info/exclude`（統合先の `.git` の中）は
/// 統合先の host で書く（SSH の host は開いた project の外を cwd にも書き先にもできない）。
pub fn link_shared_folders_on(
    host: &dyn Host,
    main: &Path,
    target: &Path,
) -> Result<SharedFolders> {
    let entries = repository_task_shared_on(host, main);
    let mut result = SharedFolders::default();
    if entries.is_empty() {
        return Ok(result);
    }
    let target_host = host.host_for_project(target)?;
    let target_host = target_host.as_ref();
    let mut failures = Vec::new();
    let mut earlier = Vec::new();
    for entry in entries {
        let source = main.join(&entry);
        let destination = target.join(&entry);
        if !host.metadata(&source).is_ok_and(|metadata| metadata.is_dir) {
            result.skipped.push((entry, "統合先にフォルダが無い"));
            continue;
        }
        match git_ignores_on(host, main, &entry) {
            Ok(true) => {}
            Ok(false) => {
                result.skipped.push((
                    entry,
                    "統合先で git が無視していない（追跡している物は checkout で入る）",
                ));
                continue;
            }
            Err(error) => {
                eprintln!("task_shared: {entry}: {error:#}");
                result.skipped.push((
                    entry,
                    "git が無視しているか分からない（サブモジュールの中など）",
                ));
                continue;
            }
        }
        // 置いてあるかはリンクをたどらずに見る（SSH の host の metadata はたどって、Task の外を指す
        // リンクを「無い」と答える＝やり直しで重ねて置こうとしてしまう）。
        if let Some(existing) = entry_without_following(target_host, &destination) {
            if existing.is_symlink {
                earlier.push(entry.clone());
            }
            result.skipped.push((entry, "Task に既にある"));
            continue;
        }
        let has_parent = destination.parent().is_some_and(|parent| {
            target_host
                .metadata(parent)
                .is_ok_and(|metadata| metadata.is_dir)
        });
        if !has_parent {
            result
                .skipped
                .push((entry, "Task に親のフォルダが無い（task_sparse の外）"));
            continue;
        }
        match create_folder_link_on(target_host, &source, &destination) {
            Ok(()) => result.linked.push(entry),
            Err(error) => failures.push(format!("{error:#}")),
        }
    }
    let seen_by_git = |entry: &String| !git_ignores_on(target_host, target, entry).unwrap_or(false);
    let unignored: Vec<String> = result
        .linked
        .iter()
        .chain(&earlier)
        .filter(|entry| seen_by_git(entry))
        .cloned()
        .collect();
    if !unignored.is_empty() {
        let excluded = exclude_locally_on(host, main, &unignored);
        let reason = match &excluded {
            Err(error) => format!("info/exclude に書けない: {error:#}"),
            Ok(()) => "`.gitignore` の `!` などで無視されない".to_string(),
        };
        let (placed_now, from_before): (Vec<String>, Vec<String>) = unignored
            .into_iter()
            .filter(|entry| excluded.is_err() || seen_by_git(entry))
            .partition(|entry| result.linked.contains(entry));
        for entry in &placed_now {
            if let Err(error) = remove_folder_link_on(target_host, &target.join(entry)) {
                failures.push(format!("{error:#}"));
            }
        }
        result.linked.retain(|entry| !placed_now.contains(entry));
        if !placed_now.is_empty() {
            failures.push(format!(
                "task_shared: git が無視しないのでリンクを置きませんでした（commit されないように）: {}（{reason}）",
                placed_now.join(", ")
            ));
        }
        if !from_before.is_empty() {
            failures.push(format!(
                "task_shared: 前に置いたリンクを git が無視していません。commit しないよう、消すか .gitignore に足してください: {}（{reason}）",
                from_before.join(", ")
            ));
        }
    }
    if failures.is_empty() {
        Ok(result)
    } else {
        Err(anyhow::anyhow!(failures.join("\n")))
    }
}

/// `path` の項目を、リンクをたどらずに親のフォルダの一覧から探す（無ければ `None`）。
fn entry_without_following(host: &dyn Host, path: &Path) -> Option<host::HostEntry> {
    let name = path.file_name()?.to_string_lossy();
    host.read_dir(path.parent()?)
        .ok()?
        .into_iter()
        .find(|entry| entry.name == name)
}

/// `dir` の git が `entry`（`dir` からの相対パス）を無視しているか（`git check-ignore`）。
fn git_ignores_on(host: &dyn Host, dir: &Path, entry: &str) -> Result<bool> {
    let output = run_git(host, dir, ["check-ignore", "-q", "--", entry])?;
    match output.status_code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!("git check-ignore に失敗: {}", git_fail_message(&output)),
    }
}

/// 統合先 `main` のリポジトリの共有の `info/exclude`（linked worktree からも同じ物）に `/<entry>` を
/// 足す（無い行だけ・見出しは 1 度だけ）。commit されない、その機械だけの無視（`.gitignore` は変えない）。
/// 書くのは `main` の host（`info/exclude` は統合先の `.git` の中）。
fn exclude_locally_on(host: &dyn Host, main: &Path, entries: &[String]) -> Result<()> {
    // `--path-format` は git 2.31 から。古い git は相対（`.git`）で返るので `main` から辿る。
    let absolute = run_git(
        host,
        main,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let output = if absolute.success() {
        absolute
    } else {
        run_git(host, main, ["rev-parse", "--git-common-dir"])?
    };
    anyhow::ensure!(
        output.success(),
        "git rev-parse に失敗: {}",
        git_fail_message(&output)
    );
    let common = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let common = if common.is_absolute() {
        common
    } else {
        main.join(common)
    };
    let exclude = common.join("info").join("exclude");
    let existing = if host.metadata(&exclude).is_ok() {
        Some(host.read_file(&exclude)?)
    } else {
        None
    };
    let mut text = existing
        .as_ref()
        .map(|content| String::from_utf8_lossy(&content.bytes).into_owned())
        .unwrap_or_default();
    let present: std::collections::HashSet<String> =
        text.lines().map(|line| line.trim().to_string()).collect();
    let missing: Vec<String> = entries
        .iter()
        .map(|entry| format!("/{entry}"))
        .filter(|line| !present.contains(line))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !present.contains(SHARED_EXCLUDE_HEADER) {
        text.push_str(SHARED_EXCLUDE_HEADER);
        text.push('\n');
    }
    for line in missing {
        text.push_str(&line);
        text.push('\n');
    }
    let condition = match existing {
        Some(content) => host::WriteCondition::Matches(content.revision),
        None => host::WriteCondition::NotExists,
    };
    host.write_file(&exclude, text.as_bytes(), condition)?;
    Ok(())
}

/// `destination` に `source`（フォルダ）へのリンクを置く。SSH 先は `ln -s`。Windows のローカルは
/// シンボリックリンク（開発者モードか管理者の権限が要る。無ければエラーで知らせる）。
fn create_folder_link_on(host: &dyn Host, source: &Path, destination: &Path) -> Result<()> {
    if host.is_remote() {
        let parent = destination.parent().context("リンクの置き場が無い")?;
        // `-n`: 置き場に既にフォルダへのリンクがあっても、その中へ置かない（失敗させる）。
        let spec = CommandSpec::new("ln", parent).args([
            "-s".to_string(),
            "-n".to_string(),
            "--".to_string(),
            source.to_string_lossy().into_owned(),
            destination.to_string_lossy().into_owned(),
        ]);
        let output = host.run_command(&spec)?;
        anyhow::ensure!(
            output.success(),
            "リンクを置けない: {}: {}",
            destination.display(),
            git_fail_message(&output)
        );
        return Ok(());
    }
    let hint = if cfg!(windows) {
        "（Windows は開発者モードか管理者の権限が要る）"
    } else {
        ""
    };
    symlink_folder(source, destination)
        .with_context(|| format!("リンクを置けない{hint}: {}", destination.display()))
}

#[cfg(windows)]
fn symlink_folder(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(source, destination)
}

#[cfg(not(windows))]
fn symlink_folder(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

/// [`create_folder_link_on`] で置いたリンクを消す（リンクだけ・リンク先の中身には触れない）。
fn remove_folder_link_on(host: &dyn Host, link: &Path) -> Result<()> {
    if host.is_remote() {
        let parent = link.parent().context("リンクの置き場が無い")?;
        let spec = CommandSpec::new("rm", parent)
            .args(["--".to_string(), link.to_string_lossy().into_owned()]);
        let output = host.run_command(&spec)?;
        anyhow::ensure!(
            output.success(),
            "リンクを消せない: {}: {}",
            link.display(),
            git_fail_message(&output)
        );
        return Ok(());
    }
    // Windows のフォルダへのリンクはフォルダとして消す（どちらも中身はたどらない）。
    let removed = if cfg!(windows) {
        std::fs::remove_dir(link)
    } else {
        std::fs::remove_file(link)
    };
    removed.with_context(|| format!("リンクを消せない: {}", link.display()))
}

/// 作ったばかりの Task worktree を使える状態にする: `task_shared` のリンク → `.worktreeinclude` の持ち込み →
/// 準備スクリプト（スクリプトはリンクと持ち込んだファイルを前提にできる・`run_setup = false` なら流さない）。
/// リンクや持ち込みに失敗しても準備は走らせ、失敗をまとめて返す（台帳の failed に残る）。上限で写さなかった分・
/// 置かなかったリンクは失敗にしない（標準エラーに残す）。失敗した準備をやり直す時も同じ関数を呼ぶ（既にある
/// 物は写さない・置き直さない）。
pub fn prepare_task_worktree_on(
    host: &dyn Host,
    main: &Path,
    target: &Path,
    branch: &str,
    run_setup: bool,
) -> Result<()> {
    // リンクを先に置く（`.worktreeinclude` がリンクの中へ 1 つずつ写さないように）。
    let shared = link_shared_folders_on(host, main, target);
    if let Ok(shared) = &shared {
        for (entry, reason) in &shared.skipped {
            eprintln!(
                "task_shared: {entry} は置きませんでした（{reason}）: {}",
                target.display()
            );
        }
    }
    let includes = copy_worktree_includes_on(host, main, target);
    if let Ok(includes) = &includes {
        if includes.over_limit > 0 {
            eprintln!(
                ".worktreeinclude: 上限（{WORKTREE_INCLUDE_MAX_FILES} 件・{} MiB）を超えた {} 件は写していません: {}",
                WORKTREE_INCLUDE_MAX_BYTES / (1024 * 1024),
                includes.over_limit,
                target.display()
            );
        }
    }
    let setup = if run_setup {
        run_task_setup_on(host, main, target, branch)
    } else {
        Ok(())
    };
    let failures: Vec<String> = [
        shared.err().map(|error| format!("{error:#}")),
        includes
            .err()
            .map(|error| format!(".worktreeinclude のファイルを持ち込めませんでした: {error:#}")),
        setup.err().map(|error| format!("{error:#}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(failures.join("\n")))
    }
}

/// 準備スクリプト（§6.2）を新 worktree を cwd に 1 回流す。無ければ何もしない。新 worktree を開き直した
/// host で流す（SSH の host は開いた project の外を cwd にできない）。
pub fn run_task_setup_on(host: &dyn Host, main: &Path, target: &Path, branch: &str) -> Result<()> {
    let script = worktree_setup_script(main);
    if host.metadata(&script).is_err() { return Ok(()); }
    let target_host = host.host_for_project(target)?;
    anyhow::ensure!(target_host.has_posix_shell(), "worktree-setup.sh には POSIX shell が必要です");
    let spec = host::CommandSpec::new("sh", target).args([script.to_string_lossy().into_owned()])
        .envs([
            ("NECODER_MAIN_ROOT", main.to_string_lossy().into_owned()),
            ("NECODER_TASK_ROOT", target.to_string_lossy().into_owned()),
            ("NECODER_TASK_BRANCH", branch.to_string()),
        ]);
    let output = target_host.run_command(&spec)?;
    anyhow::ensure!(output.success(), "準備スクリプトに失敗しました: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    Ok(())
}
