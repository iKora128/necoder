import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createPublicKey, verify } from 'node:crypto';
import { generateVectors, VECTORS_PATH } from '../scripts/remote-vectors.mjs';

// Rust のホスト（crates/remote_control）は同じファイルで互換を確かめる。ここが落ちたら crypto.mjs が
// 通信契約を変えている＝ホストと PWA が繋がらなくなる。意図した変更なら、ベクタを作り直して
// `cargo test -p remote_control` も通るようにしてから入れる。
test('PWA の暗号（crypto.mjs）が Rust ホストと共有するテストベクタと同じ値を出す', async () => {
  const committed = JSON.parse(await readFile(VECTORS_PATH, 'utf8'));
  const fresh = await generateVectors();
  // VAPID の ES256 署名は毎回変わる。署名より前（ヘッダと本文）は決まった値になる。
  const signed = authorization => authorization.slice(0, authorization.lastIndexOf('.'));
  assert.equal(signed(fresh.web_push.vapid.authorization), signed(committed.web_push.vapid.authorization));
  delete fresh.web_push.vapid.authorization;
  const { authorization } = committed.web_push.vapid;
  delete committed.web_push.vapid.authorization;
  assert.deepEqual(fresh, committed);
  // 保存済みの JWT が VAPID の公開鍵で検証できる（Rust は同じ値を検証し、自分の署名も同じ形で作る）。
  const token = authorization.match(/^vapid t=([^,]+), k=(.+)$/);
  assert.ok(token, 'authorization header shape');
  const [header, payload, signature] = token[1].split('.');
  const point = Buffer.from(committed.web_push.vapid.public_key, 'base64url');
  const key = createPublicKey({ key: { kty: 'EC', crv: 'P-256', x: point.subarray(1, 33).toString('base64url'),
    y: point.subarray(33).toString('base64url') }, format: 'jwk' });
  assert.ok(verify('sha256', Buffer.from(`${header}.${payload}`), { key, dsaEncoding: 'ieee-p1363' }, Buffer.from(signature, 'base64url')));
  assert.equal(token[2], committed.web_push.vapid.public_key);
});
