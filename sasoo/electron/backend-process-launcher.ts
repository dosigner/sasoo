import { type ChildProcess, spawn } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import { isolatedEnvironment, productionRustEnvironment } from './internal-backend';

type BackendProcessLaunchConfig = {
  readonly backendPath: string;
  readonly port: number;
  readonly isDev: boolean;
  readonly pythonPath: string;
  readonly backendMode?: 'python' | 'rust' | 'rust-synthetic' | 'rust-validation-results' | 'rust-upload-preflight' | 'rust-upload-once';
  readonly internalMode?: boolean;
  readonly productionRust?: boolean;
  readonly rustRoot?: string;
  readonly rustBinary?: string;
};

type BackendProcessCredentials = {
  readonly apiToken: string;
  readonly shutdownToken: string;
};

function getBundledBackendPath(backendPath: string): string | null {
  const possiblePaths = [
    path.join(backendPath, 'sasoo-backend', 'sasoo-backend.exe'),
    path.join(backendPath, 'sasoo-backend', 'sasoo-backend'),
  ];

  for (const exePath of possiblePaths) {
    if (fs.existsSync(exePath)) {
      console.log(`[PythonManager] Found bundled backend at: ${exePath}`);
      return exePath;
    }
  }

  return null;
}

function resolvePythonPath(config: BackendProcessLaunchConfig): string {
  if (config.pythonPath) {
    return config.pythonPath;
  }

  const venvPaths = [
    path.join(config.backendPath, '.venv', 'bin', 'python'),
    path.join(config.backendPath, '.venv', 'Scripts', 'python.exe'),
    path.join(config.backendPath, 'venv', 'bin', 'python'),
    path.join(config.backendPath, 'venv', 'Scripts', 'python.exe'),
  ];

  for (const venvPath of venvPaths) {
    if (fs.existsSync(venvPath)) {
      console.log(`[PythonManager] Found venv python at: ${venvPath}`);
      return venvPath;
    }
  }

  const systemPython = process.platform === 'win32' ? 'python' : 'python3';
  console.log(`[PythonManager] Using system python: ${systemPython}`);
  return systemPython;
}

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
  if (config.internalMode && (!config.rustRoot || !config.rustBinary ||
      (config.backendMode !== 'rust' && config.backendMode !== 'python'))) {
    throw new Error('Internal launch requires an isolated root, binary and backend choice');
  }
  const upload = config.backendMode === 'rust-upload-preflight' || config.backendMode === 'rust-upload-once';
  if (upload || config.backendMode === 'rust' || config.backendMode === 'rust-synthetic' || config.backendMode === 'rust-validation-results') {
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
  console.log('[PythonManager] Config:', JSON.stringify(config, null, 2));
  console.log('[PythonManager] Backend path:', config.backendPath);
  console.log('[PythonManager] isDev:', config.isDev);

  const bundledBackend = getBundledBackendPath(config.backendPath);
  console.log('[PythonManager] Bundled backend path:', bundledBackend);

  const pythonEnv = config.internalMode && config.rustRoot ? {
    ...isolatedEnvironment(config.rustRoot),
    SASOO_APP_DATA_ROOT: config.rustRoot,
    SASOO_USE_FILE_KEY: '1',
    PYTHON_DOTENV_DISABLED: '1',
    PYTHON_KEYRING_BACKEND: 'keyring.backends.null.Keyring',
  } : process.env;
  if (config.internalMode && !config.isDev && !bundledBackend) {
    throw new Error('Internal Python bundle is missing');
  }
  if (config.productionRust === true && config.backendMode === 'python' && !bundledBackend) {
    throw new Error('Bundled Python fallback backend is missing');
  }

  if (bundledBackend && !config.isDev) {
    console.log(`[PythonManager] Starting bundled backend on port ${config.port}`);
    console.log(`[PythonManager] Executable: ${bundledBackend}`);

    return spawn(bundledBackend, [
      '--host', '127.0.0.1',
      '--port', String(config.port),
    ], {
      cwd: path.dirname(bundledBackend),
      stdio: ['pipe', 'pipe', 'pipe'],
      // The PyInstaller backend is a console executable; without this a black
      // console window pops up alongside the app on Windows.
      windowsHide: true,
      env: {
        ...pythonEnv,
        PYTHONUTF8: '1',
        PYTHONUNBUFFERED: '1',
        SASOO_PORT: String(config.port),
        SASOO_ENV: 'production',
        SASOO_API_TOKEN: credentials.apiToken,
        SASOO_SHUTDOWN_TOKEN: credentials.shutdownToken,
        SASOO_ANALYSIS_SUBPROCESS: '1',
      },
    });
  }

  const pythonPath = resolvePythonPath(config);
  console.log(`[PythonManager] Starting FastAPI server on port ${config.port}`);
  console.log(`[PythonManager] Python: ${pythonPath}`);
  console.log(`[PythonManager] Backend path: ${config.backendPath}`);

  const args = [
    'main.py',
    '--host', '127.0.0.1',
    '--port', String(config.port),
  ];

  return spawn(pythonPath, args, {
    cwd: config.backendPath,
    stdio: ['pipe', 'pipe', 'pipe'],
    // Suppress the console window uvicorn/python would otherwise open on Windows.
    windowsHide: true,
    env: {
      ...pythonEnv,
      PYTHONUTF8: '1',
      PYTHONUNBUFFERED: '1',
      SASOO_PORT: String(config.port),
      SASOO_ENV: config.isDev && !config.internalMode ? 'development' : 'production',
      SASOO_API_TOKEN: credentials.apiToken,
      SASOO_SHUTDOWN_TOKEN: credentials.shutdownToken,
      SASOO_ANALYSIS_SUBPROCESS: '1',
    },
  });
}
