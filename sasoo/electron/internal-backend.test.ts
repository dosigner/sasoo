import { afterEach, describe, expect, it, vi } from 'vitest';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as os from 'node:os';

import {
  candidateEnabled,
  handlePublicStartupFailure,
  LibraryUnavailableError,
  readNextBackend,
  saveNextBackend,
  internalBackend,
  internalRoot,
  preparePythonRollback,
  publicRustEnabled,
  resolvePublicBackend,
  productionRustEnvironment,
  prepareProductionPythonRollback,
  recoverLibraryFolder,
  saveProductionLibrary,
} from './internal-backend';

describe('internal backend switch', () => {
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

  it('leaves public builds and legacy dev modes unchanged', () => {
    expect(internalBackend({ SASOO_BACKEND: 'rust' }, false, false)).toBeUndefined();
    expect(internalBackend({}, true, false)).toBeUndefined();
    expect(internalBackend({ SASOO_DEV_BACKEND: 'rust', SASOO_RUST_ISOLATED_ROOT: 'fixture' }, true, false)).toBeUndefined();
  });

  it('defaults to Python in private builds and rejects ambiguous choices', () => {
    expect(internalBackend({}, false, true)).toBe('python');
    expect(internalBackend({ SASOO_RUST_ISOLATED_ROOT: 'fixture' }, true, false)).toBe('python');
    expect(internalBackend({ SASOO_BACKEND: 'rust' }, false, true)).toBe('rust');
    expect(internalBackend({ SASOO_BACKEND: 'python' }, false, true)).toBe('python');
    expect(() => internalBackend({ SASOO_BACKEND: 'rust2' }, false, true)).toThrow();
    expect(() => internalBackend({ SASOO_BACKEND: 'python', SASOO_DEV_BACKEND: 'rust' }, true, false)).toThrow();
  });

  it('requires both private build flags before offering a Rust default', () => {
    expect(candidateEnabled({})).toBe(false);
    expect(candidateEnabled({ sasooInternal: true })).toBe(false);
    expect(candidateEnabled({ sasooRustDefault: true })).toBe(false);
    expect(candidateEnabled({ sasooInternal: true, sasooRustDefault: true })).toBe(true);
  });

  it('persists the selected backend only in the candidate profile', () => {
    const profile = fixture();
    expect(readNextBackend(profile)).toBe('rust');
    saveNextBackend(profile, 'python');
    expect(readNextBackend(profile)).toBe('python');
    expect(readNextBackend(fixture())).toBe('rust');
    expect(() => saveNextBackend(profile, 'python2')).toThrow();
    expect(readNextBackend(profile)).toBe('python');
    saveNextBackend(profile, 'rust');
    expect(readNextBackend(profile)).toBe('rust');
    fs.writeFileSync(path.join(profile, 'next-backend'), 'other');
    expect(() => readNextBackend(profile)).toThrow();
  });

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

  it('requires the rollback command to succeed before opening existing data with Python', async () => {
    const root = fixture();
    const binary = path.join(root, 'missing');
    await expect(preparePythonRollback(binary, root)).resolves.toBeUndefined();
    fs.writeFileSync(path.join(root, 'sasoo.db'), '');
    await expect(preparePythonRollback(binary, root)).rejects.toThrow('Python 복귀');
  });
});

describe('public stage 2 backend switch', () => {
  const roots: string[] = [];
  afterEach(() => {
    for (const dir of roots.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
  });

  function profileDir() {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-public-switch-'));
    roots.push(dir);
    return dir;
  }

  it('enables public Rust default only for non-internal builds', () => {
    expect(publicRustEnabled({})).toBe(false);
    expect(publicRustEnabled({ sasooRustPublicDefault: true })).toBe(true);
    expect(publicRustEnabled({ sasooInternal: true, sasooRustPublicDefault: true })).toBe(false);
    expect(publicRustEnabled({ sasooInternal: false, sasooRustPublicDefault: true })).toBe(true);
  });

  it('defaults to rust, persists python selection, and honors SASOO_BACKEND override', () => {
    const profile = profileDir();
    expect(resolvePublicBackend({}, profile)).toBe('rust');
    saveNextBackend(profile, 'python');
    expect(resolvePublicBackend({}, profile)).toBe('python');
    expect(resolvePublicBackend({ SASOO_BACKEND: 'rust' }, profile)).toBe('rust');
    expect(() => resolvePublicBackend({ SASOO_BACKEND: 'invalid' }, profile)).toThrow('SASOO_BACKEND');

    const nested = path.join(profile, 'new', 'profile');
    saveNextBackend(nested, 'python');
    expect(readNextBackend(nested)).toBe('python');
  });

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

  it('skips rollback backup on fresh install and fails closed when sasoo.db exists', async () => {
    const root = profileDir();
    const binary = path.join(root, 'missing');
    await expect(prepareProductionPythonRollback(binary, root)).resolves.toBeUndefined();
    fs.writeFileSync(path.join(root, 'sasoo.db'), '');
    await expect(prepareProductionPythonRollback(binary, root)).rejects.toThrow('Python 복귀');
  });

  it.runIf(process.platform !== 'win32')('shows why the Python switch was refused', async () => {
    const root = profileDir();
    const binary = path.join(root, 'refuse');
    fs.writeFileSync(binary, '#!/bin/sh\necho "보관함 폴더를 찾을 수 없습니다" >&2\nexit 1\n', { mode: 0o700 });
    fs.writeFileSync(path.join(root, 'sasoo.db'), '');
    await expect(prepareProductionPythonRollback(binary, root)).rejects.toThrow('보관함 폴더를 찾을 수 없습니다');
  });

  it.runIf(process.platform !== 'win32')('tells a missing library folder apart from other refusals', async () => {
    const root = profileDir();
    const binary = path.join(root, 'backend');
    fs.writeFileSync(path.join(root, 'sasoo.db'), '');
    fs.writeFileSync(binary, '#!/bin/sh\necho "폴더 없음" >&2\nexit 78\n', { mode: 0o700 });
    const missing = prepareProductionPythonRollback(binary, root);
    await expect(missing).rejects.toBeInstanceOf(LibraryUnavailableError);
    await expect(missing).rejects.toThrow(/^폴더 없음$/);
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

  it.each([['rust', 'python'], ['python', 'rust']] as const)(
    'switches from a failed %s server to %s only when the user asks',
    (failed, target) => {
      const profile = profileDir();
      saveNextBackend(profile, failed);
      const actions = { relaunch: vi.fn(), exit: vi.fn(), quit: vi.fn() };

      expect(handlePublicStartupFailure(1, profile, target, actions)).toBe('closed');
      expect(readNextBackend(profile)).toBe(failed);
      expect(actions.relaunch).not.toHaveBeenCalled();
      expect(actions.quit).toHaveBeenCalledOnce();

      expect(handlePublicStartupFailure(0, profile, target, actions)).toBe('switched');
      expect(readNextBackend(profile)).toBe(target);
      expect(actions.relaunch).toHaveBeenCalledOnce();
      expect(actions.exit).toHaveBeenCalledWith(0);
      expect(actions.quit).toHaveBeenCalledOnce();
    },
  );
});
