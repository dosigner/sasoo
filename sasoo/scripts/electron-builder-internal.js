// The private build has its own app ID and opens only an isolated folder.
const path = require('node:path');
const fs = require('node:fs');
const { build } = require('../package.json');
const binary = process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend';
const rust = 'backend-rust/target/internal';
fs.accessSync(path.join(__dirname, '..', rust, binary), fs.constants.X_OK);

module.exports = {
  ...build,
  appId: 'com.dosigner.sasoo.internal',
  productName: 'Sasoo Internal',
  extraMetadata: { sasooInternal: true },
  directories: { ...build.directories, output: 'dist/internal' },
  files: ['dist-electron/**/*.js', 'frontend/dist/**/*'],
  extraResources: [{ from: rust, to: 'backend-rust', filter: [binary] }],
  publish: null,
};
