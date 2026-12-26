// Stage the release Rust backend (with native PDF extraction) separately from debug/internal builds.
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const root = path.join(__dirname, '..', 'backend-rust');
const target = path.join(root, 'target');
const stageDir = path.join(target, 'release-stage');
const binary = process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend';

const args = [
  'build',
  '--release',
  '--locked',
  '--features',
  'pdf-xberg-native',
  '--target-dir',
  target,
  '--bin',
  'sasoo-backend',
];
if (process.env.SASOO_CARGO_OFFLINE === '1') {
  args.push('--offline');
}

execFileSync('cargo', args, { cwd: root, stdio: 'inherit' });

const built = path.join(target, 'release', binary);
const staged = path.join(stageDir, binary);
fs.rmSync(stageDir, { recursive: true, force: true });
fs.mkdirSync(stageDir, { recursive: true });
fs.copyFileSync(built, staged);
if (process.platform !== 'win32') {
  fs.chmodSync(staged, 0o755);
}
const stat = fs.statSync(staged);
if (stat.size <= 0) {
  throw new Error(`Staged release Rust binary is empty: ${staged}`);
}
if (process.platform !== 'win32') {
  fs.accessSync(staged, fs.constants.X_OK);
}
console.log(`[stage-release-rust] Staged ${staged} (${(stat.size / 1024 / 1024).toFixed(2)} MB)`);
