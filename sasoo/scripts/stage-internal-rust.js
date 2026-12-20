// Keep the internal build separate from the default-feature cargo test binary.
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const root = path.join(__dirname, '..', 'backend-rust');
const target = path.join(root, 'target');
const binary = process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend';
execFileSync('cargo', [
  'build', '--offline', '--locked', '--features', 'pdf-xberg-native',
  '--target-dir', target, '--bin', 'sasoo-backend',
], { cwd: root, stdio: 'inherit' });
fs.mkdirSync(path.join(target, 'internal'), { recursive: true });
fs.copyFileSync(path.join(target, 'debug', binary), path.join(target, 'internal', binary));
