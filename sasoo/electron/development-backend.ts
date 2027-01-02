import * as fs from 'node:fs';
import * as path from 'node:path';
import { internalRoot } from './internal-backend';

const modes = ['rust', 'rust-synthetic', 'rust-validation-results', 'rust-upload-once', 'rust-upload-preflight'] as const;
export type BackendMode = typeof modes[number];

export function developmentBackend(env: NodeJS.ProcessEnv, isDev: boolean): BackendMode | undefined {
  if (!isDev) return undefined;
  const mode = modes.find((name) => name === (env.SASOO_DEV_BACKEND ?? 'rust'));
  if (!mode) throw new Error('SASOO_DEV_BACKEND 설정을 확인해 주세요.');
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
