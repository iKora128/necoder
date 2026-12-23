// 本物のホスト（Rust・crates/remote_control の example `remote_host` = `necoder remote` と同じ物）を、
// 隔離した状態の置き場と偽の GUI で動かす。ブラウザ試験（fixture.mjs）・PWA の撮影（preview.mjs）・
// 本番リレーの疎通確認（production-smoke.mjs）が使う。実ユーザーの socket / 設定 / 端末には触らない。
//
// ホストは cargo で作る（necoder 本体の GPUI はビルドしない）。作り済みの物を使うなら
// `NECODER_REMOTE_HOST_BINARY` に実行ファイルを渡す（例: target/debug/necoder を使う時は使えない —
// necoder は `remote` を挟むので、`NECODER_REMOTE_HOST_PREFIX=remote` も渡す）。
import net from 'node:net';
import { execFile, spawn } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import path from 'node:path';

const root = fileURLToPath(new URL('../..', import.meta.url));
const binary = process.env.NECODER_REMOTE_HOST_BINARY
  || path.join(root, 'target', 'debug', 'examples', process.platform === 'win32' ? 'remote_host.exe' : 'remote_host');
const prefix = process.env.NECODER_REMOTE_HOST_PREFIX ? [process.env.NECODER_REMOTE_HOST_PREFIX] : [];
const sleep = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));

/// ホストを cargo で作る（済んでいれば数秒で終わる）。
export async function buildHost() {
  if (process.env.NECODER_REMOTE_HOST_BINARY) return;
  await promisify(execFile)('cargo', ['build', '-p', 'remote_control', '--example', 'remote_host'],
    { cwd: root, maxBuffer: 64 * 1024 * 1024 });
}

/// 1 行 JSON の要求を 1 つ送る（GUI の制御 IPC とホストの管理用の口に共通の形）。
export function ipc(socketPath, method, params = {}, timeout = 12_000, auth) {
  return new Promise((resolve, reject) => {
    const socket = net.createConnection(socketPath);
    let data = '', done = false;
    const finish = (error, result) => {
      if (done) return;
      done = true; socket.destroy();
      error ? reject(error) : resolve(result);
    };
    socket.setEncoding('utf8');
    socket.setTimeout(timeout, () => finish(new Error('ipc_timeout_outcome_unknown')));
    socket.on('error', error => finish(error));
    socket.on('end', () => finish(new Error('ipc_closed_outcome_unknown')));
    socket.on('connect', () => socket.write(JSON.stringify({ method, params, auth }) + '\n'));
    socket.on('data', chunk => {
      data += chunk;
      const newline = data.indexOf('\n');
      if (newline < 0) return;
      try {
        const response = JSON.parse(data.slice(0, newline));
        if (!response.ok) throw new Error(response.error || 'ipc_failed');
        finish(null, response.result);
      } catch (error) { finish(error); }
    });
  });
}

/// 偽の GUI。`handler(method, params)` の戻り値を結果として返す（throw したら `ok: false`）。
function fakeGui(socketPath, handler) {
  const server = net.createServer(socket => {
    let data = '';
    socket.setEncoding('utf8');
    socket.on('error', () => {});
    socket.on('data', async chunk => {
      data += chunk;
      const newline = data.indexOf('\n');
      if (newline < 0) return;
      let response;
      try {
        const { method, params = {} } = JSON.parse(data.slice(0, newline));
        response = { ok: true, result: await handler(method, params) };
      } catch (error) { response = { ok: false, error: error.message }; }
      socket.end(JSON.stringify(response) + '\n');
    });
  });
  return new Promise((resolve, reject) => { server.once('error', reject); server.listen(socketPath, () => resolve(server)); });
}

/// ホストを起動する。`origin` はリレー、`gui(method, params)` は偽の GUI、`name` はスマホに見せる PC の名前。
export async function startHost({ origin, gui, name = 'Test Mac' }) {
  await buildHost();
  // unix socket のパスは短くする（macOS の SUN_LEN は ~104 バイト）。
  const directory = await mkdtemp(path.join(process.platform === 'win32' ? tmpdir() : '/tmp', 'ncr-'));
  const guiSocket = process.platform === 'win32' ? `\\\\.\\pipe\\necoder-test-gui-${process.pid}-${Date.now()}`
    : path.join(directory, 'gui.sock');
  const env = { ...process.env, NECODER_REMOTE_HOME: path.join(directory, 'state'), NECODER_GUI_SOCK: guiSocket };
  const server = await fakeGui(guiSocket, gui);
  const run = async (...args) => (await promisify(execFile)(binary, [...prefix, ...args],
    { env, timeout: 30_000, windowsHide: true })).stdout;
  await run('init', origin);
  // スマホに見せる名前（init はこの PC のホスト名を入れる）。
  const configPath = path.join(env.NECODER_REMOTE_HOME, 'config.json');
  const config = JSON.parse(await readFile(configPath, 'utf8'));
  await writeFile(configPath, JSON.stringify({ ...config, name }));
  let child = null, restarting = Promise.resolve();
  const serve = async () => {
    child = spawn(binary, [...prefix, 'serve'], { env, stdio: ['ignore', 'inherit', 'inherit'], windowsHide: true });
    for (let attempt = 0; attempt < 100; attempt++) {
      try { return JSON.parse(await run('status')); } catch { await sleep(100); }
      if (child.exitCode !== null) throw new Error(`host exited (${child.exitCode})`);
    }
    throw new Error('host did not start');
  };
  await serve();
  return {
    env, directory,
    /// QR を発行する（`ne remote pair-json` と同じ物を返す）。
    pair: async (deviceName, tasks = []) => JSON.parse(await run('pair-json', deviceName, ...tasks)),
    revoke: async room => JSON.parse(await run('revoke', room)),
    /// 回線断を作る: ホストを強制終了し、`gap` ミリ秒おいて裏で起こし直す（保存済みの端末で繋ぎ直す）。
    /// 落としたところで返す（スマホが「PC に接続できません」になるのを試験が見られるように）。
    disconnect: async (gap = 2000) => {
      const exited = new Promise(resolve => child.once('exit', resolve));
      child.kill('SIGKILL');
      await exited;
      restarting = sleep(gap).then(serve);
      restarting.catch(error => console.error('host restart failed:', error.message));
    },
    stop: async () => {
      await restarting.catch(() => {});
      // 止まり切るまで待ってから片付ける（動いているホストの状態の置き場を消さない）。
      const exited = child.exitCode === null ? new Promise(resolve => child.once('exit', resolve)) : null;
      await run('stop').catch(() => {});
      if (exited && !await Promise.race([exited.then(() => true), sleep(10_000).then(() => false)])) child.kill('SIGKILL');
      server.close();
      await rm(directory, { recursive: true, force: true }).catch(() => {});
    },
  };
}
