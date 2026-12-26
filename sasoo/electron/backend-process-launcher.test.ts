import { ChildProcess, spawn } from 'child_process';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { launchBackendProcess } from './backend-process-launcher';

vi.mock('child_process', async (importOriginal) => {
  const original = await importOriginal<typeof import('child_process')>();
  return {
    ...original,
    spawn: vi.fn(),
  };
});

describe('backend process launcher', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('starts main.py so development uses the authenticated shutdown server', () => {
    const child = new ChildProcess();
    vi.mocked(spawn).mockReturnValue(child);

    launchBackendProcess({
      backendPath: '/tmp/sasoo-backend',
      port: 8765,
      isDev: true,
      pythonPath: '/usr/bin/python3',
    }, {
      apiToken: 'api-token',
      shutdownToken: 'shutdown-token',
    });

    expect(spawn).toHaveBeenCalledWith(
      '/usr/bin/python3',
      ['main.py', '--host', '127.0.0.1', '--port', '8765'],
      expect.objectContaining({
        cwd: '/tmp/sasoo-backend',
        env: expect.objectContaining({
          SASOO_ENV: 'development',
          SASOO_API_TOKEN: 'api-token',
          SASOO_SHUTDOWN_TOKEN: 'shutdown-token',
        }),
      }),
    );
  });

  it.each([
    ['rust-upload-preflight', '--upload-preflight'],
    ['rust-upload-once', '--approved-openai-upload-once'],
  ] as const)('starts %s with its own upload scope', (backendMode, flag) => {
    vi.mocked(spawn).mockReturnValue(new ChildProcess());
    launchBackendProcess({
      backendPath: '/tmp/backend', port: 8765, isDev: true, pythonPath: '',
      backendMode, rustRoot: '/tmp/validation/new', rustBinary: '/tmp/bin/sasoo-backend',
    }, { apiToken: 'test', shutdownToken: 'test-stop' });
    const [program, args, options] = vi.mocked(spawn).mock.calls.at(-1)!;
    expect(String(program)).toMatch(/approved_openai_run(?:\.exe)?$/);
    expect(args).toEqual([flag, '/tmp/validation/new', '/tmp/bin/sasoo-backend', '8765']);
    expect(options).toMatchObject({ cwd: '/tmp/validation' });
  });

  it('launches the normal Rust server with its isolated runtime enabled', () => {
    vi.mocked(spawn).mockReturnValue(new ChildProcess());
    launchBackendProcess({
      backendPath: '/tmp/backend', port: 8765, isDev: true, pythonPath: '',
      backendMode: 'rust', rustRoot: '/tmp/runtime', rustBinary: '/tmp/bin/sasoo-backend',
    }, { apiToken: 'test', shutdownToken: 'test-stop' });
    const [program, args, options] = vi.mocked(spawn).mock.calls.at(-1)!;
    expect(program).toBe('/tmp/bin/sasoo-backend');
    expect(args).toEqual(['--host', '127.0.0.1', '--port', '8765']);
    expect(options?.env).toMatchObject({ SASOO_RUST_DEV_RUNTIME: '1' });
    expect(options?.env).not.toHaveProperty('SASOO_RUST_VALIDATION_RESULTS');
  });

  it('selects the isolated Rust binary without forwarding ambient credentials', () => {
    const child = new ChildProcess();
    vi.mocked(spawn).mockReturnValue(child);
    process.env.SASOO_GEMINI_API_KEY = 'ambient-test-value';
    try {
      launchBackendProcess({
        backendPath: '/tmp/sasoo-backend',
        port: 8765,
        isDev: true,
        pythonPath: '',
        backendMode: 'rust-synthetic',
        rustRoot: '/tmp/sasoo-fixture',
        rustBinary: '/tmp/sasoo-rust',
      }, { apiToken: 'api-token', shutdownToken: 'shutdown-token' });

      expect(spawn).toHaveBeenCalledWith('/tmp/sasoo-rust',
        ['--host', '127.0.0.1', '--port', '8765'],
        expect.objectContaining({
          cwd: '/tmp/sasoo-fixture',
          env: expect.objectContaining({
            SASOO_RUST_ISOLATED_ROOT: '/tmp/sasoo-fixture',
            SASOO_RUST_SYNTHETIC_REPLAY: '1',
            SASOO_API_TOKEN: 'api-token',
            SASOO_SHUTDOWN_TOKEN: 'shutdown-token',
          }),
        }));
      expect(vi.mocked(spawn).mock.calls.at(-1)?.[2]?.env).not.toHaveProperty('SASOO_GEMINI_API_KEY');
    } finally {
      delete process.env.SASOO_GEMINI_API_KEY;
    }
  });
});

describe('internal binary isolation', () => {
  const config = {
    backendPath: '/tmp/backend', port: 8765, isDev: false, pythonPath: '',
    internalMode: true, rustRoot: '/tmp/runtime', rustBinary: '/tmp/bin/sasoo-backend',
  };
  const credentials = { apiToken: 'test', shutdownToken: 'test-stop' };

  it('starts only an explicitly selected internal Rust server in a package', () => {
    vi.mocked(spawn).mockReturnValue(new ChildProcess());
    expect(() => launchBackendProcess({ ...config, internalMode: false, backendMode: 'rust' }, credentials)).toThrow();
    expect(() => launchBackendProcess({ ...config, backendMode: 'rust-synthetic' }, credentials)).toThrow();
    launchBackendProcess({ ...config, backendMode: 'rust' }, credentials);
    const [program, , options] = vi.mocked(spawn).mock.calls.at(-1)!;
    expect(program).toBe(config.rustBinary);
    expect(options?.env).toMatchObject({
      SASOO_ELECTRON_PARENT: '1', SASOO_RUST_DEV_RUNTIME: '1',
      SASOO_RUST_ISOLATED_ROOT: config.rustRoot,
    });
  });

  it('pins Python to the same isolated library even in development', () => {
    vi.mocked(spawn).mockReturnValue(new ChildProcess());
    launchBackendProcess({ ...config, isDev: true, backendMode: 'python' }, credentials);
    const [, , options] = vi.mocked(spawn).mock.calls.at(-1)!;
    expect(options?.env).toMatchObject({
      SASOO_ENV: 'production', SASOO_APP_DATA_ROOT: config.rustRoot,
      PYTHON_DOTENV_DISABLED: '1', HOME: config.rustRoot,
    });
    expect(options?.env).not.toHaveProperty('SASOO_RUST_DEV_RUNTIME');
  });
});

describe('public stage 2 production launch', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    delete process.env.SASOO_RUST_ISOLATED_ROOT;
    delete process.env.SASOO_RUST_DEV_RUNTIME;
    delete process.env.SASOO_RUST_SYNTHETIC_REPLAY;
    delete process.env.SASOO_RUST_VALIDATION_RESULTS;
    delete process.env.SASOO_RUST_PDF_CANDIDATE;
  });

  const base = {
    backendPath: '/tmp/nonexistent-backend',
    port: 8765,
    isDev: false,
    internalMode: false,
    productionRust: true,
    pythonPath: '',
    rustBinary: '/tmp/resources/backend-rust/sasoo-backend',
  };
  const credentials = { apiToken: 'prod-token', shutdownToken: 'prod-stop' };

  it('spawns packaged production Rust with stripped dev/isolated flags', () => {
    vi.mocked(spawn).mockReturnValue(new ChildProcess());
    process.env.SASOO_RUST_ISOLATED_ROOT = '/tmp/dev';
    process.env.SASOO_RUST_DEV_RUNTIME = '1';
    process.env.SASOO_RUST_SYNTHETIC_REPLAY = '1';
    process.env.SASOO_RUST_VALIDATION_RESULTS = '1';
    process.env.SASOO_RUST_PDF_CANDIDATE = '1';

    launchBackendProcess({ ...base, backendMode: 'rust' }, credentials);
    const [program, args, options] = vi.mocked(spawn).mock.calls.at(-1)!;
    expect(program).toBe(base.rustBinary);
    expect(args).toEqual(['--host', '127.0.0.1', '--port', '8765']);
    expect(options?.env).toMatchObject({
      SASOO_ENV: 'production',
      SASOO_RUST_PRODUCTION: '1',
      SASOO_ELECTRON_PARENT: '1',
      SASOO_API_TOKEN: 'prod-token',
      SASOO_SHUTDOWN_TOKEN: 'prod-stop',
    });
    expect(options?.env).not.toHaveProperty('SASOO_RUST_ISOLATED_ROOT');
    expect(options?.env).not.toHaveProperty('SASOO_RUST_DEV_RUNTIME');
    expect(options?.env).not.toHaveProperty('SASOO_RUST_SYNTHETIC_REPLAY');
    expect(options?.env).not.toHaveProperty('SASOO_RUST_VALIDATION_RESULTS');
    expect(options?.env).not.toHaveProperty('SASOO_RUST_PDF_CANDIDATE');
  });

  it('refuses invalid production Rust launches', () => {
    expect(() => launchBackendProcess({ ...base, isDev: true, backendMode: 'rust' }, credentials)).toThrow();
    expect(() => launchBackendProcess({ ...base, internalMode: true, backendMode: 'rust' }, credentials)).toThrow();
    expect(() => launchBackendProcess({ ...base, rustBinary: undefined, backendMode: 'rust' }, credentials)).toThrow();
  });

  it('fails closed when public Python rollback bundle is missing', () => {
    expect(() => launchBackendProcess({ ...base, backendMode: 'python' }, credentials)).toThrow('Bundled Python fallback backend is missing');
  });
});
