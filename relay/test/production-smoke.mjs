// 公開 relay の疎通確認。本物のホスト（Rust・`necoder remote` と同じ物・test/rust-host.mjs）を隔離した状態と
// ダミーのプロジェクトで動かし、スマホ側は PWA と同じ crypto.mjs で握手する。実 GUI や登録済みの端末は触らない。
// 一時 room を作り、最後に削除する。`NECODER_RELAY_ORIGIN` で相手を替えられる（既定は本番）。
import assert from 'node:assert/strict';
import WebSocket from 'ws';
import { startHost } from './rust-host.mjs';
import { initiate, finish, random } from '../public/crypto.mjs';

const origin = process.env.NECODER_RELAY_ORIGIN || 'https://control.necoder.com';
const host = await startHost({ origin, name: 'Smoke test',
  gui: async method => {
    if (method === 'remote_device_added') return null;
    assert.equal(method, 'remote_snapshot');
    return { instance_id: 'smoke-only', projects: [{ id: 'smoke', name: 'Smoke test', threads: [] }] };
  },
});
let socket, room;
try {
  const pairing = await host.pair('Temporary deployment check', ['smoke']);
  const params = new URLSearchParams(new URL(pairing.url).hash.slice(1));
  room = params.get('room');
  const url = new URL(`/api/rooms/${room}/ws`, origin);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  socket = new WebSocket(url, ['necoder-v1', `auth.${params.get('token')}`], { origin });
  let initial, channel, chain = Promise.resolve();
  await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error('production handshake timed out')), 25000);
    socket.once('error', reject);
    socket.on('message', data => {
      chain = chain.then(async () => {
        const message = JSON.parse(String(data));
        if (message.type === 'peer') {
          if (message.online) { initial = await initiate(params.get('secret'), room); socket.send(JSON.stringify(initial.hello)); }
          return;
        }
        if (message.type === 'welcome') { channel = await finish(params.get('secret'), room, initial, message); return; }
        const value = await channel.open(message);
        if (value.type === 'paired') {
          assert.notEqual(value.secret, params.get('secret'));
          socket.send(JSON.stringify(await channel.seal({ type: 'confirm' })));
        } else if (value.type === 'snapshot') {
          assert.equal(value.snapshot.instance_id, 'smoke-only');
          socket.send(JSON.stringify(await channel.seal({ type: 'request', id: random(), method: 'shell', expires_at: Date.now() + 25000 })));
        } else if (value.type === 'response') {
          assert.equal(value.ok, false); assert.equal(value.error, 'invalid_request');
          clearTimeout(timeout); resolve();
        }
      }).catch(error => { clearTimeout(timeout); reject(error); });
    });
  });
  console.log('Production relay: encrypted pairing, rotated key, authenticated snapshot, forbidden command rejection passed.');
} finally {
  socket?.close();
  if (room) { const result = await host.revoke(room); assert.ok(result.relay_deleted, 'temporary room deleted'); }
  await host.stop();
}
