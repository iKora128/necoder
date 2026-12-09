import { build } from 'esbuild';
import sharp from 'sharp';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
const root = fileURLToPath(new URL('..', import.meta.url));
// PC 側のホスト（`ne remote`）は necoder 本体に入っている（crates/remote_control・2026-12-10 に Node.js 版の
// host/ から移した）。ここで作るのはリレーと PWA が配る物だけ。
// QR デコーダ（Apache-2.0）はブラウザへ配る静的資産として吐く。スキャンを開いた時だけ
// 動的 import されるので、通常の起動では読み込まれない。
await build({ absWorkingDir: root, stdin: { contents: "export { default } from 'jsqr';", resolveDir: root, loader: 'js' },
  outfile: 'public/jsqr.mjs', bundle: true, platform: 'browser', format: 'esm', target: 'safari16', minify: true });
for (const size of [192, 512]) await sharp(path.join(root, 'public/icon.svg')).resize(size, size).png().toFile(path.join(root, `public/icon-${size}.png`));
// AGPL の対応ソース。秘密/開発状態/node_modules を含めず、公開するリレーの全ソースを同梱
// （PC 側のホストの対応ソースは necoder 本体のリポジトリ）。
execFileSync('tar', ['--exclude=public/source.tar.gz', '-czf', path.join(root, 'public/source.tar.gz'),
  '-C', root, 'src', 'public', 'scripts', 'test', 'package.json', 'package-lock.json', 'cloudflare.config.ts', 'vite.config.js', 'tsconfig.json', 'playwright.config.mjs', 'README.md',
  '-C', path.dirname(root), 'LICENSE'], { stdio: 'inherit' });
console.log('Built the QR decoder, icons and corresponding source archive.');
