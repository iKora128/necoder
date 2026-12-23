// PWA（public/crypto.mjs）と Rust のホスト（crates/remote_control）の暗号の互換を固定するテストベクタ。
//
// crypto.mjs そのものを動かして作る。乱数（crypto.getRandomValues）と使い捨て鍵（crypto.subtle.generateKey）
// だけを決まった値に差し替え、握手・封（seal / open）・HMAC・ダイジェストの出力をそのまま書き出す。
// Web Push は旧ホストが使っていた web-push と同じ http_ece（aes128gcm）と、VAPID の JWT。
//
//   node scripts/remote-vectors.mjs   … crates/remote_control/testdata/vectors.json を書き直す
//   npm test                          … 今の crypto.mjs が同じ値を出すか（test/remote-vectors.test.mjs）
//
// Rust 側は同じファイルを読み、同じ値を出すことを `cargo test -p remote_control` で確かめる。
// どちらかの実装を変えたら、両方のテストが通ることを確かめてから書き直すこと（片方だけ変えると PWA と繋がらない）。
import { createECDH, createHash } from 'node:crypto';
import { writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import ece from 'http_ece';
import QRCode from 'qrcode';
import vapid from 'web-push/src/vapid-helper.js';
import * as channel from '../public/crypto.mjs';

export const VECTORS_PATH = fileURLToPath(new URL('../../crates/remote_control/testdata/vectors.json', import.meta.url));

/// ラベルから決まるバイト列（SHA-256 の先頭）。テストベクタの入力はすべてここから作る。
function bytes(label, size = 32) {
  return new Uint8Array(createHash('sha256').update(`necoder-vector|${label}`).digest().subarray(0, size));
}
const encode = value => Buffer.from(value).toString('base64url');
const hex = value => Buffer.from(value).toString('hex');

/// 決まった秘密鍵の P-256 鍵（Node の ECDH で公開鍵を出す）。
function keyPair(label) {
  const curve = createECDH('prime256v1');
  curve.setPrivateKey(Buffer.from(bytes(label)));
  return { privateKey: curve.getPrivateKey(), publicKey: curve.getPublicKey(), curve };
}

/// WebCrypto の CryptoKeyPair（crypto.mjs の ephemeral() が受け取る形）。
async function webCryptoPair(pair) {
  const x = encode(pair.publicKey.subarray(1, 33)), y = encode(pair.publicKey.subarray(33, 65));
  const algorithm = { name: 'ECDH', namedCurve: 'P-256' };
  return {
    privateKey: await crypto.subtle.importKey('jwk', { kty: 'EC', crv: 'P-256', x, y, d: encode(pair.privateKey) }, algorithm, false, ['deriveBits']),
    publicKey: await crypto.subtle.importKey('jwk', { kty: 'EC', crv: 'P-256', x, y }, algorithm, true, []),
  };
}

/// crypto.mjs の乱数と鍵生成を、渡した順に決まった値を返す物へ差し替えて `run` を回す。
async function deterministic(randoms, keys, run) {
  const original = { getRandomValues: crypto.getRandomValues, generateKey: crypto.subtle.generateKey };
  crypto.getRandomValues = array => {
    const next = randoms.shift();
    if (!next || next.length !== array.length) throw new Error('vector: unexpected random request');
    array.set(next);
    return array;
  };
  crypto.subtle.generateKey = async () => {
    const next = keys.shift();
    if (!next) throw new Error('vector: unexpected key generation');
    return next;
  };
  try { return await run(); } finally {
    crypto.getRandomValues = original.getRandomValues;
    crypto.subtle.generateKey = original.generateKey;
  }
}

/// HKDF で方向別の鍵を取り出す（crypto.mjs は抽出不可の鍵にするので、確認用に同じ入力で bits を出す）。
async function directionKey(shared, secret, room, session, direction) {
  const material = await crypto.subtle.importKey('raw', shared, 'HKDF', false, ['deriveBits']);
  return new Uint8Array(await crypto.subtle.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt: channel.unbase64(secret),
    info: new TextEncoder().encode(JSON.stringify([room, session, direction])) }, material, 256));
}

async function handshake() {
  const secret = encode(bytes('secret')), room = encode(bytes('room'));
  const phone = keyPair('phone-ephemeral'), host = keyPair('host-ephemeral');
  const phoneNonce = bytes('phone-nonce'), hostNonce = bytes('host-nonce');
  const keys = [await webCryptoPair(phone), await webCryptoPair(host)];
  const result = await deterministic([phoneNonce, hostNonce], keys, async () => {
    const initial = await channel.initiate(secret, room);
    const accepted = await channel.accept(secret, room, initial.hello);
    const phoneChannel = await channel.finish(secret, room, initial, accepted.welcome);
    return { initial, accepted, phoneChannel };
  });
  const { initial, accepted, phoneChannel } = result;
  const hostChannel = accepted.channel;
  const context = JSON.stringify([initial.value, accepted.welcome.nonce, accepted.welcome.publicKey]);
  const shared = host.curve.computeSecret(phone.publicKey);
  const session = hostChannel.session;
  // 改行・サロゲートペア・U+2028・制御文字を含む本文（JSON の書き方と UTF-8 の扱いを両側で揃える）。
  const fromPhone = [
    { type: 'confirm', model: 'iPhone' },
    { type: 'request', id: encode(bytes('request-id')), method: 'send_message', expires_at: 1_765_000_025_000,
      params: { instance_id: 'instance-a', task_id: 'project-a', thread_id: 'thread-a', message: '日本語と絵文字 🔐\n改行 と\u0001' } },
    { type: 'heartbeat' },
  ];
  const fromHost = [
    { type: 'paired', secret: encode(bytes('rotated-secret')), name: 'Test Mac', room },
    { type: 'snapshot', online: true, snapshot: { instance_id: 'instance-a', projects: [{ id: 'project-a', name: 'necoder', threads: [] }] },
      name: 'Test Mac', vapid: 'BOv', push_subscribed: false, now: 1_765_000_000_000 },
    { type: 'response', id: encode(bytes('request-id')), ok: false, error: 'project_not_shared' },
  ];
  const phoneFrames = [];
  for (const value of fromPhone) {
    const frame = await phoneChannel.seal(value);
    assertEqual(await hostChannel.open(frame), value);
    phoneFrames.push({ plain: JSON.stringify(value), frame });
  }
  const hostFrames = [];
  for (const value of fromHost) {
    const frame = await hostChannel.seal(value);
    assertEqual(await phoneChannel.open(frame), value);
    hostFrames.push({ plain: JSON.stringify(value), frame });
  }
  return {
    secret, room,
    phone: { private_key: encode(phone.privateKey), public_key: encode(phone.publicKey), nonce: encode(phoneNonce) },
    host: { private_key: encode(host.privateKey), public_key: encode(host.publicKey), nonce: encode(hostNonce) },
    transcript: initial.value, hello: initial.hello, context, welcome: accepted.welcome,
    shared: encode(shared), session,
    keys: {
      'phone-host': encode(await directionKey(shared, secret, room, session, 'phone-host')),
      'host-phone': encode(await directionKey(shared, secret, room, session, 'host-phone')),
    },
    phone_frames: phoneFrames, host_frames: hostFrames,
  };
}

function assertEqual(actual, expected) {
  if (JSON.stringify(actual) !== JSON.stringify(expected)) throw new Error(`vector: mismatch ${JSON.stringify(actual)}`);
}

async function primitives() {
  const secret = encode(bytes('hmac-secret'));
  const inputs = ['', 'necoder', '["necoder-control",1,"room","nonce","key"]', '日本語 🔐  '];
  const digests = [];
  for (const input of inputs) digests.push({ input, output: await channel.digest(input) });
  // crypto.mjs の sign は外に出していないので、verify と同じ HMAC-SHA256 を WebCrypto で直接出す。
  const key = await crypto.subtle.importKey('raw', channel.unbase64(secret), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const macs = [];
  for (const input of inputs) {
    macs.push({ secret, input, output: encode(new Uint8Array(await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(input)))) });
  }
  const encodings = [0, 1, 2, 3, 8, 31, 32, 33].map(size => {
    const value = bytes(`base64-${size}`).subarray(0, size);
    return { hex: hex(value), base64url: channel.base64(value) };
  });
  // atob と同じく、末尾の余りビットは見ない（PWA から来る値は正規形だが、受け取り側の寛容さを揃える）。
  const lenient = ['AB', 'AQ', 'AR', 'Zm9vYg', 'Zm9vYh'].map(value => ({ base64url: value, hex: hex(channel.unbase64(value)) }));
  const random = await deterministic([bytes('random-8', 8), bytes('random-32')], [], async () => [channel.random(8), channel.random()]);
  return { digests, macs, encodings, lenient, random: [
    { hex: hex(bytes('random-8', 8)), value: random[0] },
    { hex: hex(bytes('random-32')), value: random[1] },
  ] };
}

function webPush() {
  // RFC 8291 Appendix A の入力（本文は http_ece で作り、RFC の値と突き合わせる）。
  const rfc = {
    plaintext: 'V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24',
    as_private: 'yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw',
    ua_public: 'BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4',
    auth: 'BTBZMqHH6r4Tts7J_aSIgg',
    salt: 'DGv6ra1nlYgDCS1FRnbzlw',
  };
  const curve = createECDH('prime256v1');
  curve.setPrivateKey(Buffer.from(rfc.as_private, 'base64url'));
  const body = ece.encrypt(Buffer.from(rfc.plaintext, 'base64url'), { version: 'aes128gcm', dh: rfc.ua_public,
    privateKey: curve, salt: rfc.salt, authSecret: rfc.auth });
  // ホストが実際に送る本文（種類だけ）。購読側の鍵・送り手の使い捨て鍵・salt を固定する。
  const subscriber = keyPair('push-subscriber');
  const sender = keyPair('push-sender');
  const notification = {
    payload: JSON.stringify({ type: 'attention' }),
    p256dh: encode(subscriber.publicKey), subscriber_private: encode(subscriber.privateKey),
    auth: encode(bytes('push-auth', 16)), sender_private: encode(sender.privateKey), salt: encode(bytes('push-salt', 16)),
  };
  notification.body = encode(ece.encrypt(Buffer.from(notification.payload), { version: 'aes128gcm', dh: notification.p256dh,
    privateKey: sender.curve, salt: notification.salt, authSecret: notification.auth }));
  // VAPID（web-push の getVapidHeaders そのもの）。ES256 の署名は毎回変わるので、確かめるのは検証が通ること。
  const signer = keyPair('vapid');
  const vapidVector = { public_key: encode(signer.publicKey), private_key: encode(signer.privateKey),
    audience: 'https://web.push.apple.com', subject: 'https://control.necoder.com', expiration: 1_765_043_200 };
  vapidVector.authorization = vapid.getVapidHeaders(vapidVector.audience, vapidVector.subject, vapidVector.public_key,
    vapidVector.private_key, 'aes128gcm', vapidVector.expiration).Authorization;
  return { rfc8291: { ...rfc, body: encode(body) }, notification, vapid: vapidVector };
}

/// SHA-256 の先頭の連続するゼロ bit 数（Worker の provenWork と同じ数え方）。
function leadingZeroBits(digest) {
  let bits = 0;
  for (const byte of digest) {
    if (byte === 0) { bits += 8; continue; }
    return bits + Math.clz32(byte) - 24;
  }
  return bits;
}

function proofOfWork() {
  const room = encode(bytes('pow-room'));
  const cases = [];
  // 決まった順に nonce を試し、ゼロ bit 数が 0〜4 ちょうどの物と、8 以上・12 以上の物を 1 つずつ拾う。
  const exact = new Set([0, 1, 2, 3, 4]);
  const atLeast = [8, 12];
  for (let counter = 0; (exact.size || atLeast.length) && counter < 1_000_000; counter++) {
    const nonce = encode(bytes(`pow-nonce-${counter}`, 8));
    const digest = createHash('sha256').update(`necoder-room|${room}|${nonce}`).digest();
    const bits = leadingZeroBits(digest);
    if (exact.delete(bits)) cases.push({ nonce, digest: hex(digest), bits });
    else if (atLeast.length && bits >= atLeast[0]) { atLeast.shift(); cases.push({ nonce, digest: hex(digest), bits }); }
  }
  return { room, cases };
}

/// `ne remote pair` が端末に描く QR（旧ホストの `QRCode.toString(url, { type: 'terminal', small: true })`）。
async function qrTerminal() {
  const text = 'https://control.necoder.com/#room=vector&token=terminal';
  const qr = QRCode.create(text, { errorCorrectionLevel: 'M' });
  return { text, size: qr.modules.size, modules: Array.from(qr.modules.data).join(''),
    terminal: await QRCode.toString(text, { type: 'terminal', small: true }) };
}

export async function generateVectors() {
  return {
    comment: 'relay/scripts/remote-vectors.mjs が public/crypto.mjs と http_ece / web-push / qrcode から作る。手で直さない。',
    primitives: await primitives(),
    handshake: await handshake(),
    web_push: webPush(),
    proof_of_work: proofOfWork(),
    qr_terminal: await qrTerminal(),
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const vectors = await generateVectors();
  await writeFile(VECTORS_PATH, JSON.stringify(vectors, null, 2) + '\n');
  console.log('wrote', VECTORS_PATH);
}
