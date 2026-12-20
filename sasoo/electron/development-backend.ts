import * as fs from 'node:fs';
import * as path from 'node:path';
import { internalRoot } from './internal-backend';

export function developmentBackend(env: NodeJS.ProcessEnv, isDev: boolean) {
  if (!isDev || env.SASOO_BACKEND !== undefined) return undefined;
  const mode = env.SASOO_DEV_BACKEND ?? 'rust';
  if (!['rust', 'python', 'rust-synthetic', 'rust-validation-results', 'rust-upload-once', 'rust-upload-preflight'].includes(mode)) {
    throw new Error('SASOO_DEV_BACKEND 설정을 확인해 주세요.');
  }
  return mode;
}

export function developmentRoot(appData: string, customRoot?: string): string {
  if (customRoot !== undefined) return internalRoot(customRoot);
  const root = path.join(appData, 'Sasoo-Rust-Development');
  // Only initialize a directory that we created. Never mark an existing library.
  if (!fs.lstatSync(root, { throwIfNoEntry: false })) {
    fs.mkdirSync(root, { mode: 0o700 });
    fs.writeFileSync(path.join(root, '.sasoo-rust-development'), 'isolated-replay-v1\n', { flag: 'wx' });
    fs.writeFileSync(path.join(root, '.sasoo-rust-isolated-fixture'), 'synthetic-only\n', { flag: 'wx' });
  }
  return internalRoot(root);
}
