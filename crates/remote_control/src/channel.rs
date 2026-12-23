//! PWA と共有する E2E の通信契約（`relay/public/crypto.mjs` の Rust 版・GLOSSARY の「封」）。
//!
//! 接続ごとに使い捨ての ECDH（P-256）で鍵を作る。ペアリングの秘密（長期鍵）は HMAC-SHA256 での相互認証と
//! HKDF の salt に使い、送受信の鍵と連番は方向ごとに分ける。
//!
//! **値の一致は `testdata/vectors.json` で固定している**（`relay/scripts/remote-vectors.mjs` が crypto.mjs
//! そのものを、乱数と使い捨て鍵だけ固定して動かして作る）。ここを変える時は crypto.mjs も同じに変え、
//! `cargo test -p remote_control` と relay の `npm test` の両方を通すこと。片方だけ変えると PWA と繋がらない。
//!
//! JSON の組み立て（握手の transcript・HKDF の info・AAD）は JavaScript の `JSON.stringify` と同じ文字列に
//! なる必要がある。serde_json の compact 出力は、ここで使う値（文字列・整数・配列）について一致する。

use aes_gcm::aead::{Aead as _, KeyInit as _, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, bail, Result};
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::{alphabet, Engine as _};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::ToSec1Point as _;
use p256::{PublicKey, SecretKey};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

/// 通信契約の版（握手と封の AAD に入る）。
pub(crate) const VERSION: u64 = 1;
/// 封じる平文の上限（UTF-8 のバイト数）。
pub(crate) const MAX_PLAIN: usize = 2_000_000;
/// 受け取る暗号文（base64url）の長さの上限（JavaScript の文字列長 = UTF-16 の単位数）。
const MAX_CIPHERTEXT: usize = 2_700_000;
/// JavaScript の `Number.MAX_SAFE_INTEGER`。連番がこれを超えたら封を止める（crypto.mjs と同じ）。
pub(crate) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// base64url（`=` なし）。読む側は `atob` と同じく末尾の余りビットを見ない。
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

fn is_base64url(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// バイト列 → base64url（crypto.mjs の `base64`）。
pub(crate) fn base64(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

/// base64url → バイト列（crypto.mjs の `unbase64`）。形が違えば `invalid_encoding`。
pub(crate) fn unbase64(value: &str) -> Result<Vec<u8>> {
    if value.is_empty() || !value.bytes().all(is_base64url) {
        bail!("invalid_encoding");
    }
    BASE64
        .decode(value)
        .map_err(|_| anyhow!("invalid_encoding"))
}

/// OS の乱数で作った `size` バイトの base64url（crypto.mjs の `random`）。
pub(crate) fn random(size: usize) -> Result<String> {
    let mut bytes = vec![0_u8; size];
    getrandom::fill(&mut bytes).map_err(|error| anyhow!("random_unavailable: {error}"))?;
    Ok(base64(&bytes))
}

/// 32 バイトの秘密の base64url（43 文字）か（crypto.mjs の `validSecret`）。
pub(crate) fn valid_secret(value: &str) -> bool {
    value.len() == 43 && value.bytes().all(is_base64url)
}

/// SHA-256 の base64url（crypto.mjs の `digest`）。
pub(crate) fn digest(value: &str) -> String {
    base64(&Sha256::digest(value.as_bytes()))
}

fn hmac_key(secret: &str) -> Result<Hmac<Sha256>> {
    if !valid_secret(secret) {
        bail!("invalid_key");
    }
    <Hmac<Sha256> as Mac>::new_from_slice(&unbase64(secret)?).map_err(|_| anyhow!("invalid_key"))
}

/// HMAC-SHA256 の base64url（crypto.mjs の `sign`）。
pub(crate) fn sign(secret: &str, value: &str) -> Result<String> {
    let mut mac = hmac_key(secret)?;
    mac.update(value.as_bytes());
    Ok(base64(&mac.finalize().into_bytes()))
}

/// HMAC の検証（定数時間・crypto.mjs の `verify`）。証明が文字列でなければ `invalid_encoding`。
fn verify(secret: &str, value: &str, proof: Option<&Value>) -> Result<bool> {
    let mut mac = hmac_key(secret)?;
    let proof = unbase64(proof.and_then(Value::as_str).unwrap_or(""))?;
    mac.update(value.as_bytes());
    Ok(mac.verify_slice(&proof).is_ok())
}

/// 使い捨ての P-256 秘密鍵（OS の乱数から。範囲外を引いたら引き直す）。
pub(crate) fn ephemeral() -> Result<SecretKey> {
    for _ in 0..64 {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| anyhow!("random_unavailable: {error}"))?;
        if let Ok(key) = SecretKey::from_slice(&bytes) {
            return Ok(key);
        }
    }
    bail!("random_unavailable")
}

/// 公開鍵の raw（非圧縮 65 バイト）の base64url。WebCrypto の `exportKey('raw')` と同じ形。
pub(crate) fn public_key(secret: &SecretKey) -> String {
    base64(secret.public_key().to_sec1_point(false).as_bytes())
}

/// 握手の transcript（`JSON.stringify(['necoder-control', VERSION, room, nonce, publicKey])`）。
/// 相手が送ってきた値は文字列とは限らないので、受け取った JSON のまま入れる（無ければ null）。
fn transcript(room: &str, nonce: Option<&Value>, public_key: Option<&Value>) -> String {
    json!([
        "necoder-control",
        VERSION,
        room,
        nonce.cloned().unwrap_or(Value::Null),
        public_key.cloned().unwrap_or(Value::Null)
    ])
    .to_string()
}

/// 握手の前提: `type` と版が合い、nonce が 32 バイトの base64url か。
fn valid_greeting(message: &Value, kind: &str) -> bool {
    message.get("type").and_then(Value::as_str) == Some(kind)
        && message.get("version").and_then(Value::as_f64) == Some(VERSION as f64)
        && message
            .get("nonce")
            .and_then(Value::as_str)
            .is_some_and(valid_secret)
}

/// ホストが返す握手の応答（平文のまま送る）。
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Welcome {
    #[serde(rename = "type")]
    kind: &'static str,
    version: u64,
    nonce: String,
    #[serde(rename = "publicKey")]
    public_key: String,
    proof: String,
}

/// 封じたフレーム（GLOSSARY の `SealedFrame`）。
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SealedFrame {
    #[serde(rename = "type")]
    kind: &'static str,
    session: String,
    sequence: u64,
    ciphertext: String,
}

/// 握手に成功した結果: 送り返す welcome と、この接続の暗号チャネル。
pub(crate) struct Accepted {
    pub(crate) welcome: Welcome,
    pub(crate) channel: Channel,
}

/// スマホの hello を検証し、welcome と暗号チャネルを作る（crypto.mjs の `accept`）。
pub(crate) fn accept(secret: &str, room: &str, hello: &Value) -> Result<Accepted> {
    accept_with(secret, room, hello, &ephemeral()?, random(32)?)
}

/// [`accept`] の本体。使い捨て鍵と nonce を外から渡す（テストベクタで値を固定するため）。
pub(crate) fn accept_with(
    secret: &str,
    room: &str,
    hello: &Value,
    private: &SecretKey,
    nonce: String,
) -> Result<Accepted> {
    if !valid_greeting(hello, "hello") {
        bail!("invalid_hello");
    }
    let value = transcript(room, hello.get("nonce"), hello.get("publicKey"));
    if !verify(secret, &value, hello.get("proof"))? {
        bail!("authentication_failed");
    }
    let public_key = public_key(private);
    let context = json!([value, nonce, public_key]).to_string();
    let proof = sign(secret, &context)?;
    let channel = Channel::new(
        secret,
        room,
        private,
        hello.get("publicKey"),
        &context,
        Role::Host,
    )?;
    Ok(Accepted {
        welcome: Welcome {
            kind: "welcome",
            version: VERSION,
            nonce,
            public_key,
            proof,
        },
        channel,
    })
}

/// どちら側の鍵で封じるか（方向ごとに鍵と連番を分ける）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Host,
    #[cfg_attr(not(test), allow(dead_code))]
    Phone,
}

/// 認証済みの 1 接続ぶんの暗号チャネル（crypto.mjs の `channel` が返す物）。
pub(crate) struct Channel {
    session: String,
    room: String,
    send_key: Aes256Gcm,
    receive_key: Aes256Gcm,
    send_direction: &'static str,
    receive_direction: &'static str,
    sent: u64,
    received: u64,
}

impl Channel {
    fn new(
        secret: &str,
        room: &str,
        private: &SecretKey,
        peer_public_key: Option<&Value>,
        context: &str,
        role: Role,
    ) -> Result<Channel> {
        let peer = unbase64(peer_public_key.and_then(Value::as_str).unwrap_or(""))?;
        let peer = PublicKey::from_sec1_bytes(&peer).map_err(|_| anyhow!("invalid_public_key"))?;
        let shared = p256::ecdh::diffie_hellman(private.to_nonzero_scalar(), peer.as_affine());
        let session = digest(context);
        let salt = unbase64(secret)?;
        let (send_direction, receive_direction) = match role {
            Role::Phone => ("phone-host", "host-phone"),
            Role::Host => ("host-phone", "phone-host"),
        };
        let key = |direction: &str| -> Result<Aes256Gcm> {
            let bytes = direction_key(&salt, shared.raw_secret_bytes(), room, &session, direction)?;
            Aes256Gcm::new_from_slice(&bytes).map_err(|_| anyhow!("invalid_key"))
        };
        Ok(Channel {
            send_key: key(send_direction)?,
            receive_key: key(receive_direction)?,
            session,
            room: room.to_owned(),
            send_direction,
            receive_direction,
            sent: 0,
            received: 0,
        })
    }

    /// この接続の識別子（context の SHA-256）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn session(&self) -> &str {
        &self.session
    }

    /// 平文のバイト列を封じる（crypto.mjs の `seal` は `JSON.stringify(value)` をここへ渡す）。
    pub(crate) fn seal_bytes(&mut self, plain: &[u8]) -> Result<SealedFrame> {
        if plain.len() > MAX_PLAIN {
            bail!("message_too_large");
        }
        let sequence = self.sent + 1;
        if sequence > MAX_SAFE_INTEGER {
            bail!("session_exhausted");
        }
        self.sent = sequence;
        let aad = aad(&self.room, &self.session, self.send_direction, sequence);
        let ciphertext = self
            .send_key
            .encrypt(
                &iv(sequence),
                Payload {
                    msg: plain,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("encryption_failed"))?;
        Ok(SealedFrame {
            kind: "sealed",
            session: self.session.clone(),
            sequence,
            ciphertext: base64(&ciphertext),
        })
    }

    /// JSON の値を封じる。
    pub(crate) fn seal(&mut self, value: &Value) -> Result<SealedFrame> {
        self.seal_bytes(&serde_json::to_vec(value)?)
    }

    /// 受け取ったフレームを開く（crypto.mjs の `open`）。連番は 1 つずつしか進めない（再送・反射・
    /// 別の接続からの流用を拒否する）。
    pub(crate) fn open(&mut self, frame: &Value) -> Result<Value> {
        let sequence = self.received + 1;
        let ciphertext = frame.get("ciphertext").and_then(Value::as_str);
        let valid = frame.get("type").and_then(Value::as_str) == Some("sealed")
            && frame.get("session").and_then(Value::as_str) == Some(self.session.as_str())
            && frame.get("sequence").and_then(Value::as_f64) == Some(sequence as f64)
            && ciphertext.is_some_and(|text| within_javascript_length(text, MAX_CIPHERTEXT));
        let Some(ciphertext) = ciphertext.filter(|_| valid) else {
            bail!("invalid_frame");
        };
        let aad = aad(&self.room, &self.session, self.receive_direction, sequence);
        let plain = self
            .receive_key
            .decrypt(
                &iv(sequence),
                Payload {
                    msg: &unbase64(ciphertext)?,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("decryption_failed"))?;
        // crypto.mjs と同じく、復号できた時点で連番を進める（中身が JSON でなくても戻さない）。
        self.received = sequence;
        let text = std::str::from_utf8(&plain).map_err(|_| anyhow!("invalid_utf8"))?;
        Ok(serde_json::from_str(text)?)
    }
}

/// 方向ごとの AES-256-GCM 鍵（HKDF-SHA256・salt = ペアリングの秘密・info = `[room, session, direction]`）。
fn direction_key(
    salt: &[u8],
    shared: &[u8],
    room: &str,
    session: &str,
    direction: &str,
) -> Result<[u8; 32]> {
    let mut key = [0_u8; 32];
    Hkdf::<Sha256>::new(Some(salt), shared)
        .expand(
            json!([room, session, direction]).to_string().as_bytes(),
            &mut key,
        )
        .map_err(|_| anyhow!("invalid_key"))?;
    Ok(key)
}

/// 連番から作る 96 bit の IV（先頭 4 バイトは 0・後ろ 8 バイトが big-endian の連番）。
fn iv(sequence: u64) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut bytes = [0_u8; 12];
    bytes[4..].copy_from_slice(&sequence.to_be_bytes());
    Nonce::from(bytes)
}

/// AES-GCM の追加認証データ（`[VERSION, room, session, direction, sequence]`）。
fn aad(room: &str, session: &str, direction: &str, sequence: u64) -> String {
    json!([VERSION, room, session, direction, sequence]).to_string()
}

/// JavaScript の文字列長（UTF-16 の単位数）が `limit` 以下か。UTF-16 の単位数は UTF-8 のバイト数を
/// 超えないので、バイト数で収まっていれば数えない。
pub(crate) fn within_javascript_length(text: &str, limit: usize) -> bool {
    text.len() <= limit || text.encode_utf16().count() <= limit
}

/// スマホ側の握手（crypto.mjs の `initiate` / `finish`）。ホストは使わない — テストでスマホを演じるため。
#[cfg(test)]
pub(crate) mod phone {
    use super::*;

    pub(crate) struct Initiation {
        pub(crate) hello: Value,
        pub(crate) value: String,
        private: SecretKey,
    }

    pub(crate) fn initiate(secret: &str, room: &str) -> Result<Initiation> {
        initiate_with(secret, room, ephemeral()?, random(32)?)
    }

    pub(crate) fn initiate_with(
        secret: &str,
        room: &str,
        private: SecretKey,
        nonce: String,
    ) -> Result<Initiation> {
        let public_key = public_key(&private);
        let value = transcript(
            room,
            Some(&Value::String(nonce.clone())),
            Some(&Value::String(public_key.clone())),
        );
        let proof = sign(secret, &value)?;
        Ok(Initiation {
            hello: json!({ "type": "hello", "version": VERSION, "nonce": nonce,
                "publicKey": public_key, "proof": proof }),
            value,
            private,
        })
    }

    pub(crate) fn finish(
        secret: &str,
        room: &str,
        initiation: &Initiation,
        welcome: &Value,
    ) -> Result<Channel> {
        if !valid_greeting(welcome, "welcome") {
            bail!("invalid_welcome");
        }
        let context = json!([
            initiation.value,
            welcome.get("nonce").cloned().unwrap_or(Value::Null),
            welcome.get("publicKey").cloned().unwrap_or(Value::Null)
        ])
        .to_string();
        if !verify(secret, &context, welcome.get("proof"))? {
            bail!("authentication_failed");
        }
        Channel::new(
            secret,
            room,
            &initiation.private,
            welcome.get("publicKey"),
            &context,
            Role::Phone,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::phone::{finish, initiate, initiate_with};
    use super::*;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../testdata/vectors.json")).expect("vectors.json")
    }

    fn text<'a>(value: &'a Value, key: &str) -> &'a str {
        value[key]
            .as_str()
            .unwrap_or_else(|| panic!("{key} が文字列でない"))
    }

    fn secret_key(encoded: &str) -> SecretKey {
        SecretKey::from_slice(&unbase64(encoded).expect("base64url")).expect("P-256 の秘密鍵")
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn base64url_digest_and_hmac_match_crypto_mjs() {
        let vectors = vectors();
        let primitives = &vectors["primitives"];
        for case in primitives["encodings"].as_array().expect("encodings") {
            let bytes: Vec<u8> = (0..text(case, "hex").len() / 2)
                .map(|index| {
                    u8::from_str_radix(&text(case, "hex")[index * 2..index * 2 + 2], 16)
                        .expect("hex")
                })
                .collect();
            assert_eq!(base64(&bytes), text(case, "base64url"));
            if !bytes.is_empty() {
                assert_eq!(unbase64(text(case, "base64url")).expect("decode"), bytes);
            }
        }
        // atob と同じく末尾の余りビットは見ない。
        for case in primitives["lenient"].as_array().expect("lenient") {
            assert_eq!(
                hex(&unbase64(text(case, "base64url")).expect("decode")),
                text(case, "hex")
            );
        }
        for case in primitives["random"].as_array().expect("random") {
            let value = text(case, "value");
            assert_eq!(hex(&unbase64(value).expect("decode")), text(case, "hex"));
        }
        for case in primitives["digests"].as_array().expect("digests") {
            assert_eq!(digest(text(case, "input")), text(case, "output"));
        }
        for case in primitives["macs"].as_array().expect("macs") {
            let proof = sign(text(case, "secret"), text(case, "input")).expect("sign");
            assert_eq!(proof, text(case, "output"));
            assert!(verify(
                text(case, "secret"),
                text(case, "input"),
                Some(&Value::String(proof))
            )
            .expect("verify"));
        }
        assert!(valid_secret(&random(32).expect("random")));
        assert_eq!(random(8).expect("random").len(), 11);
        for invalid in ["", "a=", "a b", "あ", "A"] {
            assert!(unbase64(invalid).is_err(), "{invalid:?} を受け付けた");
        }
    }

    #[test]
    fn handshake_and_frames_match_crypto_mjs() {
        let vectors = vectors();
        let handshake = &vectors["handshake"];
        let secret = text(handshake, "secret");
        let room = text(handshake, "room");
        let phone_key = secret_key(text(&handshake["phone"], "private_key"));
        let host_key = secret_key(text(&handshake["host"], "private_key"));
        assert_eq!(
            public_key(&phone_key),
            text(&handshake["phone"], "public_key")
        );
        assert_eq!(
            public_key(&host_key),
            text(&handshake["host"], "public_key")
        );

        // スマホの hello（同じ鍵と nonce なら同じ証明になる）。
        let initiation = initiate_with(
            secret,
            room,
            phone_key,
            text(&handshake["phone"], "nonce").to_owned(),
        )
        .expect("initiate");
        assert_eq!(initiation.hello, handshake["hello"]);
        assert_eq!(initiation.value, text(handshake, "transcript"));

        // ホストの welcome。
        let accepted = accept_with(
            secret,
            room,
            &handshake["hello"],
            &host_key,
            text(&handshake["host"], "nonce").to_owned(),
        )
        .expect("accept");
        assert_eq!(
            serde_json::to_value(&accepted.welcome).expect("welcome"),
            handshake["welcome"]
        );
        let mut host = accepted.channel;
        assert_eq!(host.session(), text(handshake, "session"));
        assert_eq!(
            digest(text(handshake, "context")),
            text(handshake, "session")
        );

        // 共有鍵と方向別の鍵（HKDF）。
        let peer = PublicKey::from_sec1_bytes(
            &unbase64(text(&handshake["phone"], "public_key")).expect("public key"),
        )
        .expect("point");
        let shared = p256::ecdh::diffie_hellman(host_key.to_nonzero_scalar(), peer.as_affine());
        assert_eq!(base64(shared.raw_secret_bytes()), text(handshake, "shared"));
        for direction in ["phone-host", "host-phone"] {
            let key = direction_key(
                &unbase64(secret).expect("secret"),
                shared.raw_secret_bytes(),
                room,
                text(handshake, "session"),
                direction,
            )
            .expect("hkdf");
            assert_eq!(base64(&key), text(&handshake["keys"], direction));
        }

        let mut phone = finish(secret, room, &initiation, &handshake["welcome"]).expect("finish");
        assert_eq!(phone.session(), host.session());

        // スマホ → ホスト: PWA が封じた物を開け、同じ平文から同じ暗号文を作れる。
        for case in handshake["phone_frames"].as_array().expect("phone_frames") {
            let plain = text(case, "plain");
            let opened = host.open(&case["frame"]).expect("open phone frame");
            assert_eq!(opened, serde_json::from_str::<Value>(plain).expect("plain"));
            let sealed = phone.seal_bytes(plain.as_bytes()).expect("seal");
            assert_eq!(serde_json::to_value(&sealed).expect("frame"), case["frame"]);
        }
        // ホスト → スマホ。
        for case in handshake["host_frames"].as_array().expect("host_frames") {
            let plain = text(case, "plain");
            let sealed = host.seal_bytes(plain.as_bytes()).expect("seal");
            assert_eq!(serde_json::to_value(&sealed).expect("frame"), case["frame"]);
            let opened = phone.open(&case["frame"]).expect("open host frame");
            assert_eq!(opened, serde_json::from_str::<Value>(plain).expect("plain"));
        }
    }

    fn pair(secret: &str, room: &str) -> (Channel, Channel) {
        let initiation = initiate(secret, room).expect("initiate");
        let accepted = accept(secret, room, &initiation.hello).expect("accept");
        let welcome = serde_json::to_value(&accepted.welcome).expect("welcome");
        let phone = finish(secret, room, &initiation, &welcome).expect("finish");
        (phone, accepted.channel)
    }

    /// crypto.test.mjs と同じ: 双方向の暗号化、連番、再送と反射を拒否。
    #[test]
    fn rejects_replay_and_reflection() {
        let secret = random(32).expect("random");
        let room = random(32).expect("random");
        let (mut phone, mut host) = pair(&secret, &room);
        let message = json!({ "text": "秘密の変更内容 🔐" });
        let frame = serde_json::to_value(phone.seal(&message).expect("seal")).expect("frame");
        assert!(!frame.to_string().contains("秘密"));
        assert!(
            phone.open(&frame).is_err(),
            "自分の送った物を開けてしまう（反射）"
        );
        assert_eq!(host.open(&frame).expect("open"), message);
        assert!(
            host.open(&frame).is_err(),
            "同じ物を 2 度開けてしまう（再送）"
        );
        let reply =
            serde_json::to_value(host.seal(&json!({ "ok": true })).expect("seal")).expect("frame");
        assert_eq!(phone.open(&reply).expect("open"), json!({ "ok": true }));
    }

    /// crypto.test.mjs と同じ: 違う鍵・部屋・改ざんされた握手を拒否。
    #[test]
    fn rejects_wrong_keys_rooms_and_tampered_handshakes() {
        let secret = random(32).expect("random");
        let room = random(32).expect("random");
        let initiation = initiate(&secret, &room).expect("initiate");
        assert!(accept(&random(32).expect("random"), &room, &initiation.hello).is_err());
        assert!(accept(&secret, &random(32).expect("random"), &initiation.hello).is_err());
        let accepted = accept(&secret, &room, &initiation.hello).expect("accept");
        let mut welcome = serde_json::to_value(&accepted.welcome).expect("welcome");
        welcome["nonce"] = Value::String(random(32).expect("random"));
        assert!(finish(&secret, &room, &initiation, &welcome).is_err());
        // 形の崩れた hello。
        let mut hello = initiation.hello.clone();
        hello["version"] = json!(2);
        assert_eq!(
            accept(&secret, &room, &hello)
                .err()
                .map(|error| error.to_string()),
            Some("invalid_hello".to_owned())
        );
        let mut hello = initiation.hello.clone();
        hello["proof"] = json!(42);
        assert_eq!(
            accept(&secret, &room, &hello)
                .err()
                .map(|error| error.to_string()),
            Some("invalid_encoding".to_owned())
        );
    }

    /// crypto.test.mjs と同じ: 再接続で鍵が変わり、古いフレームと改ざんを拒否。
    #[test]
    fn reconnecting_changes_keys_and_rejects_old_or_tampered_frames() {
        let secret = random(32).expect("random");
        let room = random(32).expect("random");
        let (mut old_phone, _old_host) = pair(&secret, &room);
        let (mut phone, mut host) = pair(&secret, &room);
        assert_ne!(old_phone.session(), phone.session());
        let stale =
            serde_json::to_value(old_phone.seal(&json!({ "command": "send" })).expect("seal"))
                .expect("frame");
        assert!(host.open(&stale).is_err());
        let frame = serde_json::to_value(phone.seal(&json!({ "command": "send" })).expect("seal"))
            .expect("frame");
        let mut tampered = frame.clone();
        let ciphertext = text(&frame, "ciphertext");
        let first = if ciphertext.starts_with('A') {
            "B"
        } else {
            "A"
        };
        tampered["ciphertext"] = Value::String(format!("{first}{}", &ciphertext[1..]));
        assert!(host.open(&tampered).is_err());
        assert_eq!(
            host.open(&frame).expect("open"),
            json!({ "command": "send" })
        );
    }

    #[test]
    fn refuses_oversized_messages() {
        let secret = random(32).expect("random");
        let room = random(32).expect("random");
        let (mut phone, _host) = pair(&secret, &room);
        let large = vec![b'a'; MAX_PLAIN + 1];
        assert_eq!(
            phone
                .seal_bytes(&large)
                .err()
                .map(|error| error.to_string()),
            Some("message_too_large".to_owned())
        );
    }
}
