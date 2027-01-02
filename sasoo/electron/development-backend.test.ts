import { describe, expect, it } from 'vitest';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { developmentBackend, developmentRoot } from './development-backend';

describe('development backend', () => {
  it('defaults only ordinary development to Rust', () => {
    expect(developmentBackend({}, true)).toBe('rust');
    expect(developmentBackend({ SASOO_DEV_BACKEND: 'rust' }, false)).toBeUndefined();
    expect(developmentBackend({}, false)).toBeUndefined();
    for (const mode of ['rust', 'rust-synthetic', 'rust-validation-results', 'rust-upload-preflight', 'rust-upload-once']) {
      expect(developmentBackend({ SASOO_DEV_BACKEND: mode }, true)).toBe(mode);
    }
    for (const mode of ['ruts', 'python']) expect(() => developmentBackend({ SASOO_DEV_BACKEND: mode }, true)).toThrow();
  });

  it('creates only a new private root and never adopts an unmarked library', () => {
    const parent = fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-dev-'));
    try {
      const root = developmentRoot(parent);
      fs.writeFileSync(path.join(root, 'sasoo.db'), 'keep');
      expect(developmentRoot(parent)).toBe(root);
      expect(fs.readFileSync(path.join(root, 'sasoo.db'), 'utf8')).toBe('keep');
      expect(() => developmentRoot(parent, parent)).toThrow();
      expect(fs.existsSync(path.join(parent, '.sasoo-rust-development'))).toBe(false);
      fs.unlinkSync(path.join(root, '.sasoo-rust-development'));
      expect(() => developmentRoot(parent)).toThrow();
    } finally {
      fs.rmSync(parent, { recursive: true, force: true });
    }
  });
});
