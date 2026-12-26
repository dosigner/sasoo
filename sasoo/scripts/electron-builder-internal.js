// Only the private, unpacked build carries the second server and the selector.
const path = require('node:path');
const fs = require('node:fs');
const { build } = require('../package.json');
const binary = process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend';
const rust = 'backend-rust/target/internal';
for (const dir of ['backend/dist/sasoo-backend', rust]) {
  fs.accessSync(path.join(__dirname, '..', dir, binary), fs.constants.X_OK);
}

module.exports = {
  ...build,
  appId: 'com.dosigner.sasoo.internal',
  productName: 'Sasoo Internal',
  extraMetadata: {
    sasooInternal: true,
    sasooRustDefault: process.env.SASOO_INTERNAL_RUST_DEFAULT === '1',
    sasooRustPublicDefault: false,
  },
  directories: { ...build.directories, output: 'dist/internal' },
  files: ['dist-electron/**/*.js', 'frontend/dist/**/*'],
  extraResources: [
    ...build.extraResources.filter((entry) => entry.to !== 'backend-rust'),
    { from: rust, to: 'backend-rust', filter: [binary] },
  ],
  publish: null,
};
