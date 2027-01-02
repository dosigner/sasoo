import { type ChildProcess, spawn } from 'child_process';
import * as path from 'path';
import type { BackendMode } from './development-backend';
import { isolatedEnvironment, productionRustEnvironment } from './internal-backend';

type BackendProcessLaunchConfig = {
  readonly port: number;
  readonly isDev: boolean;
  readonly backendMode: BackendMode;
  readonly internalMode?: boolean;
  readonly productionRust?: boolean;
  readonly rustRoot?: string;
  readonly rustBinary?: string;
};

type BackendProcessCredentials = {
  readonly apiToken: string;
  readonly shutdownToken: string;
};

export function launchBackendProcess(
  config: BackendProcessLaunchConfig,
  credentials: BackendProcessCredentials,
): ChildProcess {
  if (config.productionRust === true && config.backendMode === 'rust') {
    if (config.isDev || config.internalMode || !config.rustBinary) {
      throw new Error('Production Rust launch requires a packaged non-internal Rust binary');
    }
    return spawn(config.rustBinary, ['--host', '127.0.0.1', '--port', String(config.port)], {
      cwd: path.dirname(config.rustBinary),
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
      env: {
        ...productionRustEnvironment(process.env),
        SASOO_ELECTRON_PARENT: '1',
        SASOO_API_TOKEN: credentials.apiToken,
        SASOO_SHUTDOWN_TOKEN: credentials.shutdownToken,
      },
    });
  }
  if (config.internalMode && config.backendMode !== 'rust') {
    throw new Error('Internal launch requires the normal Rust mode');
  }
  const upload = config.backendMode === 'rust-upload-preflight' || config.backendMode === 'rust-upload-once';
  if ((!config.isDev && !config.internalMode) || !config.rustRoot || !config.rustBinary) {
    throw new Error('Rust backend requires an explicit development root and binary');
  }
  const program = upload ? path.join(path.dirname(config.rustBinary), 'examples', process.platform === 'win32' ? 'approved_openai_run.exe' : 'approved_openai_run') : config.rustBinary;
  const args = upload
    ? [config.backendMode === 'rust-upload-once' ? '--approved-openai-upload-once' : '--upload-preflight', config.rustRoot, config.rustBinary, String(config.port)]
    : ['--host', '127.0.0.1', '--port', String(config.port)];
  return spawn(program, args, {
    cwd: upload ? path.dirname(config.rustRoot) : config.rustRoot,
    stdio: ['pipe', 'pipe', 'pipe'],
    windowsHide: true,
    env: {
      PATH: process.env.PATH,
      SystemRoot: process.env.SystemRoot,
      TMPDIR: process.env.TMPDIR,
      LANG: process.env.LANG,
      SASOO_ENV: 'development',
      SASOO_RUST_ISOLATED_ROOT: config.rustRoot,
      ...(config.internalMode && isolatedEnvironment(config.rustRoot)),
      ...(config.backendMode === 'rust' && { SASOO_RUST_DEV_RUNTIME: '1', SASOO_ELECTRON_PARENT: '1' }),
      ...(config.backendMode === 'rust-synthetic' && { SASOO_RUST_SYNTHETIC_REPLAY: '1' }),
      ...(config.backendMode === 'rust-validation-results' && { SASOO_RUST_VALIDATION_RESULTS: '1' }),
      SASOO_API_TOKEN: credentials.apiToken,
      SASOO_SHUTDOWN_TOKEN: credentials.shutdownToken,
    },
  });
}
