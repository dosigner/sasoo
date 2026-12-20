// Disposable CI packages use their own registry key and never point to a public update feed.
const base = require('./electron-builder-internal');
const { version } = require('../package.json');

module.exports = {
  ...base,
  appId: 'com.dosigner.sasoo.internal.wincheck',
  productName: 'SasooRustCI',
  extraMetadata: {
    ...base.extraMetadata,
    version: process.env.SASOO_WIN_BASELINE === '1' ? '0.0.1' : version,
  },
  directories: { ...base.directories, output: 'dist/internal-win' },
  nsis: {
    ...base.nsis,
    runAfterFinish: false,
    createDesktopShortcut: false,
    createStartMenuShortcut: false,
    allowElevation: false,
  },
  publish: [{ provider: 'generic', url: 'http://127.0.0.1:1/' }],
};
