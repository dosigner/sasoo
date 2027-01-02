import { afterEach, describe, expect, it, vi } from 'vitest';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as os from 'node:os';

import {
  internalRoot,
  productionRustEnvironment,
  recoverLibraryFolder,
  saveProductionLibrary,
} from './internal-backend';

describe('isolated root', () => {
  const roots: string[] = [];
  afterEach(() => {
    for (const dir of roots.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
  });

  function fixture() {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-switch-'));
    roots.push(dir);
    fs.writeFileSync(path.join(dir, '.sasoo-rust-development'), 'isolated-replay-v1\n');
    fs.writeFileSync(path.join(dir, '.sasoo-rust-isolated-fixture'), 'synthetic-only\n');
    return dir;
  }

  it('requires both isolation markers and rejects shared databases', () => {
    expect(() => internalRoot(undefined)).toThrow();
    expect(() => internalRoot('relative')).toThrow();
    const root = fixture();
    expect(internalRoot(root)).toBe(fs.realpathSync(root));
    fs.linkSync(path.join(root, '.sasoo-rust-development'), path.join(root, 'sasoo.db'));
    expect(() => internalRoot(root)).toThrow();
    const other = fixture();
    fs.writeFileSync(path.join(other, '.sasoo-rust-isolated-fixture'), 'invalid');
    expect(() => internalRoot(other)).toThrow();
  });
});

describe('production backend', () => {
  const roots: string[] = [];
  afterEach(() => {
    for (const dir of roots.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
  });

  function profileDir() {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-public-switch-'));
    roots.push(dir);
    return dir;
  }

  it('sets production Rust flags and strips all dev/isolated env vars', () => {
    const env = productionRustEnvironment({
      PATH: '/usr/bin',
      SASOO_APP_DATA_ROOT: '/tmp/app-data',
      SASOO_ENV: 'development',
      SASOO_RUST_ISOLATED_ROOT: '/tmp/isolated',
      SASOO_RUST_DEV_RUNTIME: '1',
      SASOO_RUST_SYNTHETIC_REPLAY: '1',
      SASOO_RUST_VALIDATION_RESULTS: '1',
      SASOO_RUST_PDF_CANDIDATE: '1',
    });
    expect(env.PATH).toBe('/usr/bin');
    expect(env.SASOO_APP_DATA_ROOT).toBe('/tmp/app-data');
    expect(env.SASOO_ENV).toBe('production');
    expect(env.SASOO_RUST_PRODUCTION).toBe('1');
    expect(env).not.toHaveProperty('SASOO_RUST_ISOLATED_ROOT');
    expect(env).not.toHaveProperty('SASOO_RUST_DEV_RUNTIME');
    expect(env).not.toHaveProperty('SASOO_RUST_SYNTHETIC_REPLAY');
    expect(env).not.toHaveProperty('SASOO_RUST_VALIDATION_RESULTS');
    expect(env).not.toHaveProperty('SASOO_RUST_PDF_CANDIDATE');
  });

  it.runIf(process.platform !== 'win32')('passes the selected folder to the backend unchanged', async () => {
    const root = profileDir();
    const binary = path.join(root, 'backend');
    fs.writeFileSync(binary, '#!/bin/sh\nprintf "%s|" "$SASOO_RUST_PRODUCTION" "$@" > args\n[ "$2" != /bad ] || { echo "사용할 수 없음" >&2; exit 1; }\n', { mode: 0o700 });
    await saveProductionLibrary(binary, '/Volumes/논문 "보관함"');
    expect(fs.readFileSync(path.join(root, 'args'), 'utf8')).toBe('1|--set-library|/Volumes/논문 "보관함"|');
    await expect(saveProductionLibrary(binary, '/bad')).rejects.toThrow('사용할 수 없음');
  });

  it('starts again after a retry or a saved folder, and asks again otherwise', async () => {
    const run = async (answers: ('retry' | 'choose' | 'close')[], folders: (string | undefined)[] = []) => {
      const ask = vi.fn((_reason: string) => answers.shift()!);
      const save = vi.fn(async (folder: string) => {
        if (folder === '/bad') throw new Error('저장 실패');
      });
      const again = await recoverLibraryFolder('폴더 없음', { ask, pick: () => folders.shift(), save });
      return { again, asked: ask.mock.calls.flat(), saved: save.mock.calls.flat() };
    };

    expect(await run(['retry'])).toEqual({ again: true, asked: ['폴더 없음'], saved: [] });
    expect(await run(['close'])).toEqual({ again: false, asked: ['폴더 없음'], saved: [] });
    expect(await run(['choose', 'choose', 'choose'], [undefined, '/bad', '/good'])).toEqual({
      again: true, asked: ['폴더 없음', '폴더 없음', '저장 실패'], saved: ['/bad', '/good'],
    });
  });
});
