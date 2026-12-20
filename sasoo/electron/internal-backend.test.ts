import { afterEach, describe, expect, it } from 'vitest';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as os from 'node:os';

import { candidateEnabled, readNextBackend, saveNextBackend, internalBackend, internalRoot, preparePythonRollback } from './internal-backend';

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
