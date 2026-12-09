//! Web Push（旧ホストの web-push 3.6 と同じ要求）。
//!
//! - 本文の暗号化は RFC 8291 / RFC 8188 の aes128gcm（http_ece と同じ: レコード 4096・最後の区切り 0x02・
//!   keyid に送り手の使い捨て公開鍵）
//! - 認可は VAPID（RFC 8292）: ES256 の JWT（`aud` = 送り先の origin・`exp` = 12 時間後・`sub` = リレーの
//!   origin）を `Authorization: vapid t=<JWT>, k=<公開鍵>` で送る
//! - 見出し: `TTL` / `Content-Encoding: aes128gcm` / `Content-Type: application/octet-stream` / `Urgency`
//!
//! 値の一致は `testdata/vectors.json`（http_ece と web-push で作る・RFC 8291 付録 A を含む）で固定している。

use crate::channel::{base64, ephemeral};
use crate::net;
use aes_gcm::aead::{Aead as _, KeyInit as _};
use aes_gcm::{Aes128Gcm, Nonce};
use anyhow::{anyhow, bail, Result};
use hkdf::Hkdf;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::sec1::ToSec1Point as _;
use p256::{PublicKey, SecretKey};
use serde_json::Value;
use sha2::Sha256;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// レコードの大きさ（http_ece の既定）。
const RECORD_SIZE: u32 = 4096;
/// VAPID の JWT の有効期間（web-push の既定 12 時間）。
const VAPID_LIFETIME_SECONDS: i64 = 12 * 60 * 60;

/// VAPID の鍵と連絡先（`config.vapid` と リレーの origin）。
pub(crate) struct Vapid<'a> {
    pub(crate) subject: &'a str,
    pub(crate) public_key: &'a str,
    pub(crate) private_key: &'a str,
}

/// 送れなかった理由。
#[derive(Debug)]
pub(crate) enum PushFailure {
    /// Push サービスが 2xx 以外を返した（404 / 410 = 購読が無効になった）。
    Status(u16),
    /// 届かなかった・検査に落ちた。
    Network(anyhow::Error),
}

/// 新しい VAPID の鍵（web-push の `generateVAPIDKeys` と同じ形: 公開鍵は非圧縮 65 バイト、
/// 秘密鍵は 32 バイトの base64url）。
pub(crate) fn generate_vapid_keys() -> Result<(String, String)> {
    let secret = ephemeral()?;
    Ok((
        base64(secret.public_key().to_sec1_point(false).as_bytes()),
        base64(&secret.to_bytes()),
    ))
}

/// Node.js の `Buffer.from(value, 'base64url')` と同じく寛容に読む（購読の鍵は保存前に形を検査済み）。
fn decode_lenient(value: &str) -> Vec<u8> {
    let filtered: String = value
        .chars()
        .map(|character| match character {
            '+' => '-',
            '/' => '_',
            other => other,
        })
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '-' || *character == '_'
        })
        .collect();
    crate::channel::unbase64(&filtered).unwrap_or_default()
}

/// aes128gcm の本文（見出し + 1 レコード）。`sender` と `salt` を外から渡す（テストベクタで固定するため）。
pub(crate) fn encrypt_with(
    payload: &[u8],
    receiver_public_key: &[u8],
    auth_secret: &[u8],
    sender: &SecretKey,
    salt: &[u8; 16],
) -> Result<Vec<u8>> {
    // 1 レコードに収まる大きさだけ（区切り 1 バイトと認証タグ 16 バイトを除いた分）。
    if payload.len() > RECORD_SIZE as usize - 17 {
        bail!("push_payload_too_large");
    }
    let receiver = PublicKey::from_sec1_bytes(receiver_public_key)
        .map_err(|_| anyhow!("invalid_subscription_key"))?;
    let shared = p256::ecdh::diffie_hellman(sender.to_nonzero_scalar(), receiver.as_affine());
    let sender_public = sender.public_key().to_sec1_point(false);
    let receiver_public = receiver.to_sec1_point(false);
    // IKM = HKDF(auth, ECDH, "WebPush: info\0" || 受け手の公開鍵 || 送り手の公開鍵)
    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(receiver_public.as_bytes());
    info.extend_from_slice(sender_public.as_bytes());
    let mut ikm = [0_u8; 32];
    Hkdf::<Sha256>::new(Some(auth_secret), shared.raw_secret_bytes())
        .expand(&info, &mut ikm)
        .map_err(|_| anyhow!("hkdf"))?;
    let content = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut key = [0_u8; 16];
    let mut nonce = [0_u8; 12];
    content
        .expand(b"Content-Encoding: aes128gcm\0", &mut key)
        .map_err(|_| anyhow!("hkdf"))?;
    content
        .expand(b"Content-Encoding: nonce\0", &mut nonce)
        .map_err(|_| anyhow!("hkdf"))?;
    let mut record = payload.to_vec();
    record.push(2); // 最後のレコードの区切り
    let ciphertext = Aes128Gcm::new_from_slice(&key)
        .map_err(|_| anyhow!("aes"))?
        .encrypt(Nonce::from_slice(&nonce), record.as_slice())
        .map_err(|_| anyhow!("encryption_failed"))?;
    let mut body = salt.to_vec();
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    let keyid = sender_public.as_bytes();
    body.push(u8::try_from(keyid.len()).map_err(|_| anyhow!("keyid"))?);
    body.extend_from_slice(keyid);
    body.extend_from_slice(&ciphertext);
    Ok(body)
}

/// VAPID の `Authorization` 見出し（web-push の `getVapidHeaders` の aes128gcm と同じ形）。
pub(crate) fn vapid_authorization(
    audience: &str,
    vapid: &Vapid<'_>,
    expiration: i64,
) -> Result<String> {
    // web-push と同じ検査: sub は https: か mailto: の URL、鍵は 65 / 32 バイト。
    let subject = Url::parse(vapid.subject).map_err(|_| anyhow!("vapid_subject_invalid"))?;
    if !matches!(subject.scheme(), "https" | "mailto") {
        bail!("vapid_subject_not_https_or_mailto");
    }
    if decode_lenient(vapid.public_key).len() != 65 {
        bail!("vapid_public_key_invalid");
    }
    let private_key = decode_lenient(vapid.private_key);
    if private_key.len() != 32 {
        bail!("vapid_private_key_invalid");
    }
    let signing_key =
        SigningKey::from_slice(&private_key).map_err(|_| anyhow!("vapid_private_key_invalid"))?;
    let header = base64(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = format!(
        r#"{{"aud":{},"exp":{expiration},"sub":{}}}"#,
        Value::String(audience.to_owned()),
        Value::String(vapid.subject.to_owned())
    );
    let signing_input = format!("{header}.{}", base64(claims.as_bytes()));
    let signature: Signature = signing_key.sign(signing_input.as_bytes());
    Ok(format!(
        "vapid t={signing_input}.{}, k={}",
        base64(&signature.to_bytes()),
        vapid.public_key
    ))
}

/// 購読（PWA の `PushSubscription.toJSON()`）へ 1 通送る。本文は呼び手が決める（種類だけ）。
pub(crate) fn send(
    subscription: &Value,
    payload: &[u8],
    vapid: &Vapid<'_>,
    tls: &Arc<rustls::ClientConfig>,
) -> Result<(), PushFailure> {
    let failure = PushFailure::Network;
    let endpoint = subscription
        .get("endpoint")
        .and_then(Value::as_str)
        .filter(|endpoint| !endpoint.is_empty())
        .ok_or_else(|| failure(anyhow!("subscription_endpoint_missing")))?;
    let keys = subscription.get("keys");
    let receiver = keys
        .and_then(|keys| keys.get("p256dh"))
        .and_then(Value::as_str)
        .map(decode_lenient)
        .filter(|key| key.len() == 65)
        .ok_or_else(|| failure(anyhow!("subscription_p256dh_invalid")))?;
    let auth = keys
        .and_then(|keys| keys.get("auth"))
        .and_then(Value::as_str)
        .map(decode_lenient)
        .filter(|auth| auth.len() >= 16)
        .ok_or_else(|| failure(anyhow!("subscription_auth_invalid")))?;
    let url = Url::parse(endpoint).map_err(|error| failure(error.into()))?;
    if url.scheme() != "https" {
        return Err(failure(anyhow!("subscription_endpoint_not_https")));
    }
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(|error| failure(anyhow!("random_unavailable: {error}")))?;
    let sender = ephemeral().map_err(failure)?;
    let body = encrypt_with(payload, &receiver, &auth, &sender, &salt).map_err(failure)?;
    let audience = url.origin().ascii_serialization();
    let expiration = crate::now_ms() / 1000 + VAPID_LIFETIME_SECONDS;
    let authorization = vapid_authorization(&audience, vapid, expiration).map_err(failure)?;
    let request = net::Request {
        method: "POST",
        url: &url,
        headers: vec![
            ("TTL", "300".to_owned()),
            ("Content-Type", "application/octet-stream".to_owned()),
            ("Content-Encoding", "aes128gcm".to_owned()),
            ("Authorization", authorization),
            ("Urgency", "normal".to_owned()),
        ],
        body,
        timeout: Duration::from_secs(10),
    };
    let response = net::fetch(&request, tls).map_err(failure)?;
    if !response.ok() {
        return Err(PushFailure::Status(response.status));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::unbase64;
    use p256::ecdsa::signature::Verifier as _;
    use p256::ecdsa::VerifyingKey;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../testdata/vectors.json")).expect("vectors.json")
    }

    fn decode(value: &Value) -> Vec<u8> {
        unbase64(value.as_str().expect("文字列")).expect("base64url")
    }

    fn salt(value: &Value) -> [u8; 16] {
        decode(value).try_into().expect("16 バイト")
    }

    /// RFC 8291 付録 A と、ホストが実際に送る本文（http_ece で作った物）を同じ値で作れる。
    #[test]
    fn encrypts_like_http_ece_and_rfc_8291() {
        let vectors = vectors();
        let rfc = &vectors["web_push"]["rfc8291"];
        let body = encrypt_with(
            &decode(&rfc["plaintext"]),
            &decode(&rfc["ua_public"]),
            &decode(&rfc["auth"]),
            &SecretKey::from_slice(&decode(&rfc["as_private"])).expect("key"),
            &salt(&rfc["salt"]),
        )
        .expect("encrypt");
        assert_eq!(base64(&body), rfc["body"].as_str().expect("body"));

        let notification = &vectors["web_push"]["notification"];
        let body = encrypt_with(
            notification["payload"]
                .as_str()
                .expect("payload")
                .as_bytes(),
            &decode(&notification["p256dh"]),
            &decode(&notification["auth"]),
            &SecretKey::from_slice(&decode(&notification["sender_private"])).expect("key"),
            &salt(&notification["salt"]),
        )
        .expect("encrypt");
        assert_eq!(base64(&body), notification["body"].as_str().expect("body"));
    }

    fn split_authorization(authorization: &str) -> (String, String, String) {
        let rest = authorization.strip_prefix("vapid t=").expect("vapid t=");
        let (token, key) = rest.split_once(", k=").expect(", k=");
        let (signing_input, signature) = token.rsplit_once('.').expect("JWT");
        (
            signing_input.to_owned(),
            signature.to_owned(),
            key.to_owned(),
        )
    }

    /// web-push が作った JWT を検証でき、自分の JWT もヘッダと本文が同じで、署名が検証できる。
    #[test]
    fn vapid_tokens_match_web_push() {
        let vectors = vectors();
        let vector = &vectors["web_push"]["vapid"];
        let public_key = vector["public_key"].as_str().expect("public");
        let verifying =
            VerifyingKey::from_sec1_bytes(&unbase64(public_key).expect("key")).expect("point");
        let check = |authorization: &str| {
            let (signing_input, signature, key) = split_authorization(authorization);
            let signature =
                Signature::from_slice(&unbase64(&signature).expect("sig")).expect("sig");
            verifying
                .verify(signing_input.as_bytes(), &signature)
                .expect("ES256 の署名を検証できない");
            assert_eq!(key, public_key);
            signing_input
        };
        let theirs = check(vector["authorization"].as_str().expect("authorization"));
        let vapid = Vapid {
            subject: vector["subject"].as_str().expect("subject"),
            public_key,
            private_key: vector["private_key"].as_str().expect("private"),
        };
        let ours = vapid_authorization(
            vector["audience"].as_str().expect("audience"),
            &vapid,
            vector["expiration"].as_i64().expect("expiration"),
        )
        .expect("authorization");
        assert_eq!(check(&ours), theirs);
        // web-push と同じく、http: の連絡先は受け付けない。
        let local = Vapid {
            subject: "http://127.0.0.1:8791",
            ..vapid
        };
        assert!(vapid_authorization("https://web.push.apple.com", &local, 0).is_err());
    }

    #[test]
    fn generated_vapid_keys_have_the_web_push_shape() {
        let (public_key, private_key) = generate_vapid_keys().expect("keys");
        assert_eq!(public_key.len(), 87);
        assert_eq!(private_key.len(), 43);
        let secret = SecretKey::from_slice(&unbase64(&private_key).expect("private")).expect("key");
        assert_eq!(
            base64(secret.public_key().to_sec1_point(false).as_bytes()),
            public_key
        );
    }
}
