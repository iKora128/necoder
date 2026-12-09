//! 端末ごとのリレーとの WebSocket（旧 bridge.mjs の `connect` / `send` と、ws の再接続・心拍）。
//!
//! 端末 1 台につきスレッドを 2 本持つ。
//! - **通信のスレッド**: WebSocket を張り、受け取った文字列を処理のスレッドへ渡し、積まれたフレームを送る。
//!   25 秒ごとに `ping` を送り、65 秒 `pong` が無ければ切る。切れたら 1, 2, 4 … 最大 30 秒（+ 0〜0.7 秒）
//!   待って張り直す。停止・失効・期限切れの未使用 QR では張り直さない
//! - **処理のスレッド**: 受け取ったメッセージを 1 つずつ順に処理する（ws の inbound の鎖と同じ）。GUI への
//!   IPC や Push で待っても、通信のスレッドの送信と心拍は止まらない
//!
//! 送るフレームは「どの暗号チャネルで封じたか」を持ち、送る時点でチャネルが替わっていたら捨てる
//! （再握手の前に封じた物を、新しい welcome の後ろへ流さない）。

use crate::bridge::Bridge;
use crate::channel::{Channel, Welcome};
use crate::{lock, net};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::CloseFrame;
use tungstenite::Message;

/// 受け取るメッセージの上限（ws の `maxPayload`・リレーのフレーム上限と同じ）。
const MAX_PAYLOAD: usize = 2_800_000;
/// 接続と握手の待ち時間（ws の `handshakeTimeout`）。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 心拍の間隔と、`pong` が来ないと見なすまでの時間。
const HEARTBEAT: Duration = Duration::from_secs(25);
const PONG_TIMEOUT: Duration = Duration::from_secs(65);
/// 受信を待つ刻み（この間に送信と心拍と停止の確認を挟む）。
const READ_SLICE: Duration = Duration::from_millis(100);
/// 送り切れていない量がこれを超えたら、読まない相手として切る（ws の `bufferedAmount` の判定）。
const SLOW_READER: usize = 3_000_000;
/// こちらから閉じた後、相手の close を待つ上限。
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// 通信のスレッドへ渡す物。
enum Outgoing {
    /// 平文のまま送る（握手の welcome）。
    Plain(String),
    /// 封じたフレーム。送る時点で `epoch` のチャネルでなくなっていたら捨てる。
    Sealed { epoch: u64, text: String },
    /// 閉じる。
    Close { code: u16, reason: &'static str },
}

/// 開いている 1 本の WebSocket。
struct Session {
    generation: u64,
    outbound: mpsc::Sender<Outgoing>,
    /// 積んだがまだ送っていないバイト数。
    queued: Arc<AtomicUsize>,
    /// こちらから閉じ始めた（ws の readyState が CLOSING）。
    closing: bool,
}

#[derive(Default)]
struct LinkState {
    session: Option<Session>,
    /// 最後に始めた接続の番号（古い接続で受けたメッセージを新しい接続へ混ぜない）。
    generation: u64,
    /// 認証済みの暗号チャネル（hello の検証が済むまで無い）。
    channel: Option<Channel>,
    /// チャネルを替えるたびに増える。
    channel_epoch: u64,
    /// スマホが開いているスレッド（poll がその中身を追って送る）。
    selection: Option<Value>,
    /// 最後に送ったスレッドの中身。
    last_thread: Option<Value>,
}

/// 端末 1 台ぶんの経路。
pub(crate) struct Link {
    pub(crate) room: String,
    state: Mutex<LinkState>,
    /// 再接続の待ち（`signal` と組）。状態の Mutex とは分け、待っている間に状態を塞がない。
    waiting: Mutex<()>,
    /// 再接続の待ちを、停止・失効で起こす。
    signal: Condvar,
}

impl Link {
    pub(crate) fn new(room: String) -> Link {
        Link {
            room,
            state: Mutex::new(LinkState::default()),
            waiting: Mutex::new(()),
            signal: Condvar::new(),
        }
    }

    /// 認証済みの経路が開いているか（設定画面の「接続中」）。
    pub(crate) fn is_online(&self) -> bool {
        let state = lock(&self.state);
        state.channel.is_some()
            && state
                .session
                .as_ref()
                .is_some_and(|session| !session.closing)
    }

    pub(crate) fn has_channel(&self) -> bool {
        lock(&self.state).channel.is_some()
    }

    /// hello の検証が済んだ: welcome を平文で送り、以後このチャネルで封じる。
    pub(crate) fn authenticate(
        &self,
        generation: u64,
        channel: Channel,
        welcome: &Welcome,
    ) -> Result<()> {
        let text = serde_json::to_string(welcome)?;
        let mut state = lock(&self.state);
        let LinkState {
            session,
            channel: current,
            channel_epoch,
            ..
        } = &mut *state;
        let Some(session) = session
            .as_ref()
            .filter(|session| session.generation == generation && !session.closing)
        else {
            return Err(anyhow!("websocket_not_open"));
        };
        *current = Some(channel);
        *channel_epoch += 1;
        session
            .outbound
            .send(Outgoing::Plain(text))
            .map_err(|_| anyhow!("websocket_not_open"))
    }

    /// リレーの `peer` 通知: 認証をやり直させる（リレーが作る通知なので認証済みとはみなさない）。
    pub(crate) fn reset(&self) {
        let mut state = lock(&self.state);
        state.channel = None;
        state.selection = None;
    }

    /// 封じられたフレームを開く。
    pub(crate) fn open_frame(&self, frame: &Value) -> Result<Value> {
        lock(&self.state)
            .channel
            .as_mut()
            .ok_or_else(|| anyhow!("authentication_required"))?
            .open(frame)
    }

    /// 封じて送る（旧 bridge.mjs の `send`）。チャネルが無い・閉じている時は黙って捨てる。
    pub(crate) fn send(&self, value: &Value) -> Result<()> {
        let mut state = lock(&self.state);
        let LinkState {
            session,
            channel,
            channel_epoch,
            ..
        } = &mut *state;
        let (Some(session), Some(channel)) = (session.as_mut(), channel.as_mut()) else {
            return Ok(());
        };
        if session.closing {
            return Ok(());
        }
        if session.queued.load(Ordering::SeqCst) > SLOW_READER {
            close_session(session, 1008, "slow_reader");
            return Ok(());
        }
        let frame = match channel
            .seal(value)
            .and_then(|frame| Ok(serde_json::to_string(&frame)?))
        {
            Ok(frame) => frame,
            Err(error) => {
                close_session(session, 1011, "send_failed");
                return Err(error);
            }
        };
        session.queued.fetch_add(frame.len(), Ordering::SeqCst);
        if session
            .outbound
            .send(Outgoing::Sealed {
                epoch: *channel_epoch,
                text: frame,
            })
            .is_err()
        {
            // 通信のスレッドが既に畳んだ（切断の処理が後から追いつく）。
            session.closing = true;
        }
        Ok(())
    }

    /// 今の接続を閉じる（失効・停止）。
    pub(crate) fn close(&self, code: u16, reason: &'static str) {
        let mut state = lock(&self.state);
        if let Some(session) = state.session.as_mut() {
            close_session(session, code, reason);
        }
        drop(state);
        self.wake();
    }

    /// `generation` の接続がまだ開いていれば閉じる（受けたメッセージが不正だった）。
    fn close_generation(&self, generation: u64, code: u16, reason: &'static str) {
        let mut state = lock(&self.state);
        if let Some(session) = state
            .session
            .as_mut()
            .filter(|session| session.generation == generation)
        {
            close_session(session, code, reason);
        }
    }

    /// 停止・失効を待ちから起こす。
    pub(crate) fn wake(&self) {
        let _waiting = lock(&self.waiting);
        self.signal.notify_all();
    }

    pub(crate) fn selection(&self) -> Option<Value> {
        lock(&self.state).selection.clone()
    }

    pub(crate) fn clear_selection(&self) {
        lock(&self.state).selection = None;
    }

    /// スマホがスレッドを開いた（以後 poll がその中身の変化を送る）。
    pub(crate) fn select_thread(&self, selection: Value, detail: Value) {
        let mut state = lock(&self.state);
        state.selection = Some(selection);
        state.last_thread = Some(detail);
    }

    /// 最後に送った中身と違えば覚え直して true。
    pub(crate) fn replace_last_thread(&self, detail: &Value) -> bool {
        let mut state = lock(&self.state);
        if state.last_thread.as_ref() == Some(detail) {
            return false;
        }
        state.last_thread = Some(detail.clone());
        true
    }

    /// `generation` の接続で受けたメッセージを、まだ処理してよいか（もっと新しい接続が始まっていないか）。
    fn is_current(&self, generation: u64) -> bool {
        lock(&self.state).generation == generation
    }

    fn begin(&self, outbound: mpsc::Sender<Outgoing>, queued: Arc<AtomicUsize>) -> u64 {
        let mut state = lock(&self.state);
        state.generation += 1;
        let generation = state.generation;
        state.session = Some(Session {
            generation,
            outbound,
            queued,
            closing: false,
        });
        state.channel = None;
        generation
    }

    fn end(&self, generation: u64) {
        let mut state = lock(&self.state);
        if state
            .session
            .as_ref()
            .is_some_and(|session| session.generation == generation)
        {
            state.session = None;
            state.channel = None;
        }
    }

    fn channel_epoch(&self) -> Option<u64> {
        let state = lock(&self.state);
        state.channel.as_ref().map(|_| state.channel_epoch)
    }

    /// `delay` だけ待つ。`interrupted` が true になったら早く起きて true を返す。
    fn wait(&self, delay: Duration, interrupted: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + delay;
        let mut waiting = lock(&self.waiting);
        loop {
            if interrupted() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            waiting = match self.signal.wait_timeout(waiting, deadline - now) {
                Ok((waiting, _)) => waiting,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }

    /// テスト用: 通信のスレッドの代わりに、積まれた物を受け取る口を付ける。
    #[cfg(test)]
    pub(crate) fn attach_for_test(&self) -> (u64, TestOutbox) {
        let (sender, receiver) = mpsc::channel();
        let generation = self.begin(sender, Arc::new(AtomicUsize::new(0)));
        (generation, TestOutbox(receiver))
    }
}

fn close_session(session: &mut Session, code: u16, reason: &'static str) {
    if session.closing {
        return;
    }
    session.closing = true;
    if session
        .outbound
        .send(Outgoing::Close { code, reason })
        .is_err()
    {
        // 通信のスレッドが既に畳んでいる。
    }
}

/// テスト用: リンクから送られた物。
#[cfg(test)]
pub(crate) struct TestOutbox(mpsc::Receiver<Outgoing>);

#[cfg(test)]
impl TestOutbox {
    /// 送られた文字列（平文と封じたフレーム）。閉じる要求は `close:<code>` で表す。
    pub(crate) fn drain(&self) -> Vec<String> {
        self.0
            .try_iter()
            .map(|outgoing| match outgoing {
                Outgoing::Plain(text) | Outgoing::Sealed { text, .. } => text,
                Outgoing::Close { code, .. } => format!("close:{code}"),
            })
            .collect()
    }
}

/// 端末の通信と処理のスレッドを起こす。
pub(crate) fn spawn(bridge: Arc<Bridge>, link: Arc<Link>) -> Result<()> {
    let (inbound, received) = mpsc::channel::<(u64, String)>();
    let handler_bridge = bridge.clone();
    let handler_link = link.clone();
    std::thread::Builder::new()
        .name("remote-handler".to_owned())
        .spawn(move || {
            for (generation, text) in received {
                if !handler_link.is_current(generation) {
                    continue;
                }
                if let Err(error) = handler_bridge.handle_message(&handler_link, generation, &text)
                {
                    eprintln!("Remote connection rejected: {error}");
                    handler_link.close_generation(generation, 1008, "invalid_session");
                }
            }
        })?;
    std::thread::Builder::new()
        .name("remote-link".to_owned())
        .spawn(move || run(&bridge, &link, &inbound))?;
    Ok(())
}

/// 通信のスレッド: 張る → 使う → 切れたら待って張り直す。
fn run(bridge: &Arc<Bridge>, link: &Arc<Link>, inbound: &mpsc::Sender<(u64, String)>) {
    let mut attempt: u32 = 0;
    loop {
        let Some((url, token)) = bridge.connection_target(&link.room) else {
            return;
        };
        match bridge.open_websocket(&url, &token, MAX_PAYLOAD, HANDSHAKE_TIMEOUT) {
            Ok(socket) => {
                attempt = 0;
                session(bridge, link, socket, inbound);
            }
            // ws と同じく、失敗の理由は再接続の判断に使わない（close の後と同じに張り直す）。
            Err(error) => eprintln!("Remote connection failed: {error}"),
        }
        if bridge.connection_target(&link.room).is_none() {
            return;
        }
        let delay = Duration::from_millis(1000 * 2_u64.pow(attempt.min(5)))
            .min(Duration::from_secs(30))
            + jitter();
        attempt = attempt.saturating_add(1);
        if link.wait(delay, || bridge.connection_target(&link.room).is_none()) {
            return;
        }
    }
}

/// 0〜700 ミリ秒の揺らぎ（端末が一斉に張り直さないように）。
fn jitter() -> Duration {
    let mut bytes = [0_u8; 2];
    match getrandom::fill(&mut bytes) {
        Ok(()) => Duration::from_millis(u64::from(u16::from_le_bytes(bytes)) % 700),
        Err(_) => Duration::from_millis(350),
    }
}

/// 1 本の WebSocket を使い切る。
fn session(
    bridge: &Arc<Bridge>,
    link: &Arc<Link>,
    mut socket: tungstenite::WebSocket<net::Stream>,
    inbound: &mpsc::Sender<(u64, String)>,
) {
    let (outbound, pending) = mpsc::channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let generation = link.begin(outbound, queued.clone());
    if let Err(error) = socket.get_ref().set_read_timeout(Some(READ_SLICE)) {
        eprintln!("Remote connection: {error}");
    }
    let mut last_pong = Instant::now();
    let mut next_heartbeat = Instant::now() + HEARTBEAT;
    let mut closing_since: Option<Instant> = None;
    'session: loop {
        // 停止・失効は閉じる要求として積む（積んだ物を先に送ってから閉じる）。
        if closing_since.is_none() {
            if bridge.is_stopped() {
                link.close(1000, "host_stopped");
            } else if bridge.is_revoked(&link.room) {
                link.close(4003, "revoked");
            }
        }
        while let Ok(outgoing) = pending.try_recv() {
            let result = match outgoing {
                Outgoing::Plain(text) => socket.write(Message::text(text)),
                Outgoing::Sealed { epoch, text } => {
                    queued.fetch_sub(text.len(), Ordering::SeqCst);
                    if link.channel_epoch() != Some(epoch) {
                        continue;
                    }
                    socket.write(Message::text(text))
                }
                Outgoing::Close { code, reason } => {
                    if closing_since.is_none() {
                        closing_since = Some(Instant::now());
                    }
                    socket.close(Some(CloseFrame {
                        code: CloseCode::from(code),
                        reason: reason.into(),
                    }))
                }
            };
            if let Err(error) = result {
                if !would_block(&error) {
                    break 'session;
                }
            }
        }
        if let Err(error) = socket.flush() {
            if !would_block(&error) {
                break 'session;
            }
        }
        if let Some(since) = closing_since {
            if since.elapsed() > CLOSE_TIMEOUT {
                break 'session;
            }
        } else if Instant::now() >= next_heartbeat {
            next_heartbeat = Instant::now() + HEARTBEAT;
            if last_pong.elapsed() > PONG_TIMEOUT {
                break 'session; // ws の terminate と同じ（close を待たずに切る）
            }
            if let Err(error) = socket.send(Message::text("ping")) {
                if !would_block(&error) {
                    break 'session;
                }
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if text.as_str() == "pong" {
                    last_pong = Instant::now();
                } else if inbound
                    .send((generation, text.as_str().to_owned()))
                    .is_err()
                {
                    break 'session;
                }
            }
            Ok(_) => {}
            Err(error) if would_block(&error) => {}
            Err(_) => break 'session,
        }
    }
    socket.get_ref().shutdown();
    link.end(generation);
}

fn would_block(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(error)
        if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}
