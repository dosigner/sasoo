'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { version } = require('../package.json');

// NSIS writes the per-user uninstall registry. Never run on a developer's machine.
assert.equal(process.platform, 'win32');
assert.equal(process.env.SASOO_HOSTED_RUNNER, 'github-hosted');
assert.equal(process.env.GITHUB_ACTIONS, 'true');
const root = path.resolve(__dirname, '..');
const receipts = path.join(root, 'dist', 'internal-win-receipts');
const temporary = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP, 'sasoo-win-'));
const install = path.join(temporary, 'SasooRustCI');
const resources = path.join(install, 'resources');
const rust = path.join(resources, 'backend-rust', 'sasoo-backend.exe');
const staged = path.join(root, 'backend-rust/target/internal/sasoo-backend.exe');
const hash = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
fs.mkdirSync(receipts, { recursive: true });
const steps = [];
const failures = [];

for (const baseline of [true, false]) {
  const expected = baseline ? '0.0.1' : version;
  const stage = baseline ? 'install' : 'upgrade';
  // Windows can keep the installer directory locked after NSIS returns.
  const output = path.join(root, 'dist', 'internal-win', stage);
  execFileSync(process.execPath, [
    require.resolve('electron-builder/cli.js'), '--config', 'scripts/electron-builder-internal-win.js',
    '--win', 'nsis', '--x64', '--publish', 'never', '--config.directories.output=dist/internal-win/' + stage,
  ], { cwd: root, stdio: 'inherit', env: { ...process.env, SASOO_WIN_BASELINE: baseline ? '1' : '0' } });
  execFileSync(process.execPath, ['scripts/verify-win-artifacts.js', '--internal-win', stage],
    { cwd: root, stdio: 'inherit' });
  const installer = path.join(output, 'SasooRustCI-Setup-' + expected + '.exe');
  assert.ok(fs.statSync(installer + '.blockmap').size > 0);
  // Only pass /D for the first install. The upgrade must find the existing app itself.
  execFileSync(installer, baseline ? ['/S', '/D=' + install] : ['/S', '--updated'],
    { timeout: 240000, stdio: 'inherit' });
  assert.ok(fs.statSync(path.join(install, 'SasooRustCI.exe')).size > 0);
  assert.ok(fs.statSync(path.join(resources, 'backend/sasoo-backend/sasoo-backend.exe')).size > 0);
  assert.equal(hash(rust), hash(staged));
  const app = hash(path.join(resources, 'app.asar'));
  assert.equal(app, hash(path.join(output, 'win-unpacked/resources/app.asar')));
  if (!baseline) assert.notEqual(app, steps[0].app);
  const step = { stage, version: expected, app, rust: hash(rust), installer: hash(installer) };
  // Keep the upgrade observable if the first server cannot start its sandbox.
  for (const probe of ['native', 'http']) {
    try {
      const args = [path.join(root, 'scripts/verify-installed-rust.py'),
        '--binary', rust, '--out', path.join(receipts, stage, probe)];
      if (probe === 'http') args.push('--http');
      execFileSync('python', args, { cwd: temporary, stdio: 'inherit', timeout: 120000 });
      step[probe] = 'passed';
    } catch (error) {
      step[probe] = 'failed';
      failures.push(new Error(stage + ' ' + probe + ' failed', { cause: error }));
    }
  }
  steps.push(step);
}

fs.writeFileSync(path.join(receipts, 'verification.json'), JSON.stringify(steps, null, 2));
console.log(steps);
if (failures.length) throw new AggregateError(failures, 'Installed Windows checks failed');
