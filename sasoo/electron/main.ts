import { app, BrowserWindow, ipcMain, dialog, shell, nativeTheme } from 'electron';
import * as path from 'path';
import * as fs from 'fs';
import * as net from 'net';
import * as crypto from 'crypto';
import * as os from 'os';
import { registerGracefulBackendQuit } from './app-quit-handler';
import { installStdioEpipeGuard } from './stdio-epipe-guard';
import { candidateEnabled, readNextBackend, saveNextBackend, internalBackend, internalRoot, preparePythonRollback, rustRecovery } from './internal-backend';
import { PythonManager } from './python-manager';
import {
  BACKEND_FALLBACK_PORT_RANGE,
  BACKEND_FALLBACK_PORT_START,
  BACKEND_PORT,
  FRONTEND_DEV_URL,
} from './config';
import { initAutoUpdater } from './updater';

// Concurrently can close stdio before app shutdown finishes. Ignore EPIPE so
// the guarded quit path can stop the backend instead of leaving an orphan.
installStdioEpipeGuard();

const isDev = !app.isPackaged;
const isMac = process.platform === 'darwin';
const metadata = isDev ? {} : JSON.parse(
  fs.readFileSync(path.join(app.getAppPath(), 'package.json'), 'utf8'),
);
const internalBuild = metadata.sasooInternal === true;
const candidate = candidateEnabled(metadata);
let internalMode: 'rust' | 'python' | undefined;
let internalData: string | undefined;
let selectionError: string | undefined;
try {
  internalMode = internalBackend(process.env, isDev, internalBuild);
  if (internalMode) {
    internalData = internalRoot(process.env.SASOO_RUST_ISOLATED_ROOT);
    const profile = path.join(internalData, '.electron-profile');
    fs.mkdirSync(profile, { recursive: true, mode: 0o700 });
    app.setPath('userData', profile);
    if (candidate && process.env.SASOO_BACKEND === undefined) {
      internalMode = readNextBackend(profile);
    }
  }
} catch (error) {
  selectionError = error instanceof Error && !('code' in error)
    ? error.message : 'SASOO_RUST_ISOLATED_ROOT 경로와 두 개발용 표시 파일을 확인해 주세요.';
  app.setPath('userData', fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-invalid-selection-')));
}
const savedResultsDev = isDev && process.env.SASOO_DEV_BACKEND === 'rust-validation-results';
const requestedBackend = process.env.SASOO_DEV_BACKEND;
const uploadMode = isDev && (requestedBackend === 'rust-upload-once' || requestedBackend === 'rust-upload-preflight') ? requestedBackend : undefined;
const normalRustDev = isDev && requestedBackend === 'rust';
const rustDev = normalRustDev || !!uploadMode || savedResultsDev || (isDev && process.env.SASOO_DEV_BACKEND === 'rust-synthetic');
let rustProfileReady = false;
if (!selectionError && savedResultsDev) {
  app.setPath('userData', path.join(app.getPath('appData'), 'Sasoo-Rust-Results'));
} else if (!selectionError && rustDev) {
  const root = process.env.SASOO_RUST_ISOLATED_ROOT;
  const marker = root && path.join(root, '.sasoo-rust-development');
  let profile: string | undefined;
  if (normalRustDev && root && path.isAbsolute(root) && marker) {
    try {
      if (!fs.lstatSync(marker).isSymbolicLink() && fs.readFileSync(marker, 'utf8') === 'isolated-replay-v1\n') {
        const candidate = path.join(fs.realpathSync(root), '.electron-profile');
        if (!fs.existsSync(candidate)) fs.mkdirSync(candidate, { mode: 0o700 });
        if (fs.lstatSync(candidate).isDirectory() && !fs.lstatSync(candidate).isSymbolicLink()) profile = candidate;
      }
    } catch {
      // The startup check reports an invalid runtime root.
    }
  }
  rustProfileReady = profile !== undefined;
  app.setPath('userData', profile ?? fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-rust-electron-')));
}
const hasSingleInstanceLock = app.requestSingleInstanceLock();

let mainWindow: BrowserWindow | null = null;
let backendReady = false;
let pythonManager: PythonManager | null = null;
let currentBackendPort = BACKEND_PORT;

function getPreloadPath(): string {
  return path.join(__dirname, 'preload.js');
}

function getIconPath(): string | undefined {
  const iconName = process.platform === 'win32' ? 'icon.ico' : 'icon.png';
  const iconPath = path.join(__dirname, '..', 'build', iconName);
  return fs.existsSync(iconPath) ? iconPath : undefined;
}

// 시스템 "투명도 감소"가 켜져 있으면 OS 재질 자체를 해제한다. CSS 폴백만으로는
// 창 배경이 투명하게 비워진 상태가 남는다.
function syncVibrancy(): void {
  if (!isMac || !mainWindow) return;
  mainWindow.setVibrancy(nativeTheme.prefersReducedTransparency ? null : 'under-window');
}

async function createWindow(): Promise<void> {
  mainWindow = new BrowserWindow({
    width: 1400,
    height: 900,
    minWidth: 1024,
    minHeight: 680,
    icon: getIconPath(),
    title: 'Sasoo',
    show: false,
    // darwin은 frame을 유지한다. frameless 창에는 NSVisualEffectView가 붙지
    // 않아 vibrancy가 통째로 사라진다(실측: macOS 26.5). 트래픽 라이트를 남기고
    // 타이틀바만 감추는 건 hiddenInset 하나로 충분하다. backgroundColor도 주지
    // 않는다 — 재질이 곧 창 배경이다.
    ...(isMac
      ? {
          titleBarStyle: 'hiddenInset' as const,
          vibrancy: 'under-window' as const,
          visualEffectState: 'followWindow' as const,
        }
      : { frame: false, backgroundColor: '#0a0a0b' }),
    webPreferences: {
      preload: getPreloadPath(),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
      additionalArguments: [
        `--sasoo-backend-port=${currentBackendPort}`,
      ],
    },
  });

  syncVibrancy();

  mainWindow.on('ready-to-show', () => {
    mainWindow?.show();
  });

  mainWindow.on('closed', () => {
    mainWindow = null;
  });

  mainWindow.on('maximize', () => {
    mainWindow?.webContents.send('window:maximizeChanged', true);
  });

  mainWindow.on('unmaximize', () => {
    mainWindow?.webContents.send('window:maximizeChanged', false);
  });

  if (isDev && !internalMode && !savedResultsDev && !uploadMode && !normalRustDev) {
    await mainWindow.loadURL(FRONTEND_DEV_URL);
    mainWindow.webContents.openDevTools({ mode: 'detach' });
  } else {
    const indexPath = path.join(__dirname, '..', 'frontend', 'dist', 'index.html');
    await mainWindow.loadFile(indexPath);
  }
}

function getBackendPath(): string {
  if (isDev) {
    return path.join(__dirname, '..', 'backend');
  }
  return path.join(process.resourcesPath, 'backend');
}

async function isPortAvailable(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const server = net.createServer();

    server.once('error', () => {
      resolve(false);
    });

    server.once('listening', () => {
      server.close(() => resolve(true));
    });

    server.listen(port, '127.0.0.1');
  });
}

async function resolveBackendPort(): Promise<number> {
  if (rustDev || (internalMode && process.env.SASOO_RUST_DEV_PORT !== undefined)) {
    const port = Number(process.env.SASOO_RUST_DEV_PORT);
    if (!Number.isInteger(port) || port < 1024 || port > 65535 || !await isPortAvailable(port)) {
      throw new Error('Rust development requires an available SASOO_RUST_DEV_PORT (1024-65535)');
    }
    return port;
  }
  if (isDev && !internalMode) {
    return BACKEND_PORT;
  }

  if (await isPortAvailable(BACKEND_PORT)) {
    return BACKEND_PORT;
  }

  for (let offset = 0; offset < BACKEND_FALLBACK_PORT_RANGE; offset += 1) {
    const candidate = BACKEND_FALLBACK_PORT_START + offset;
    if (await isPortAvailable(candidate)) {
      console.warn(`[Main] Preferred backend port ${BACKEND_PORT} is unavailable; using fallback port ${candidate}`);
      return candidate;
    }
  }

  console.warn(`[Main] No fallback backend port available; retrying preferred port ${BACKEND_PORT}`);
  return BACKEND_PORT;
}

function registerIpcHandlers(): void {
  const isMainWindowSender = (event: Electron.IpcMainInvokeEvent | Electron.IpcMainEvent): boolean =>
    event.sender === mainWindow?.webContents;

  // File dialog: Open directory (for library path selection)
  ipcMain.handle('dialog:openDirectory', async (_event, options?: {
    title?: string;
    defaultPath?: string;
  }) => {
    if (!mainWindow) return { canceled: true, directoryPath: undefined };

    const result = await dialog.showOpenDialog(mainWindow, {
      title: options?.title ?? 'Select Folder',
      defaultPath: options?.defaultPath,
      properties: ['openDirectory', 'createDirectory'],
    });

    if (result.canceled || result.filePaths.length === 0) {
      return { canceled: true, directoryPath: undefined };
    }

    return { canceled: false, directoryPath: result.filePaths[0] };
  });

  // Get user data path
  ipcMain.handle('app:getPath', (_event, name: 'documents' | 'home') => {
    if (name !== 'documents' && name !== 'home') {
      return null;
    }
    return app.getPath(name);
  });

  ipcMain.handle('backend:preference', (event, ...args: unknown[]) => {
    if (!candidate || !internalMode || !isMainWindowSender(event)
      || event.senderFrame !== event.sender.mainFrame) return null;
    const profile = app.getPath('userData');
    const overridden = process.env.SASOO_BACKEND !== undefined;
    let next;
    if (args.length) next = saveNextBackend(profile, args[0]);
    else {
      try {
        next = readNextBackend(profile);
      } catch (error) {
        if (!overridden) throw error;
        // An explicit launch can repair a corrupt preference.
        next = internalMode;
      }
    }
    return { active: internalMode, next, overridden };
  });

  ipcMain.handle('backend:getAuthToken', (event) => {
    if (!isMainWindowSender(event)) return null;
    return pythonManager?.getApiToken() ?? null;
  });

  ipcMain.on('backend:getAssetToken', (event, requestPath: unknown) => {
    if (!isMainWindowSender(event) || typeof requestPath !== 'string') {
      event.returnValue = null;
      return;
    }

    const isStaticAsset = requestPath.startsWith('/static/library/');
    const paperPdfId = requestPath
      .replace(/^\/api\/papers\//, '')
      .replace(/\/pdf$/, '');
    const isPaperPdf = requestPath === `/api/papers/${paperPdfId}/pdf`
      && /^\d+$/.test(paperPdfId);
    const apiToken = pythonManager?.getApiToken();
    if ((!isStaticAsset && !isPaperPdf) || !apiToken) {
      event.returnValue = null;
      return;
    }

    event.returnValue = crypto
      .createHmac('sha256', apiToken)
      .update(`sasoo-asset-v1:${requestPath}`)
      .digest('hex');
  });

  // Window control handlers (for custom titlebar)
  ipcMain.handle('window:minimize', () => {
    mainWindow?.minimize();
  });

  ipcMain.handle('window:maximize', () => {
    if (mainWindow?.isMaximized()) {
      mainWindow.unmaximize();
    } else {
      mainWindow?.maximize();
    }
  });

  ipcMain.handle('window:close', () => {
    mainWindow?.close();
  });

  ipcMain.handle('window:isMaximized', () => {
    return mainWindow?.isMaximized() ?? false;
  });

  // 앱 테마를 OS에 알려 vibrancy 재질이 같은 명암을 따르게 한다.
  ipcMain.handle('theme:set', (event, theme: unknown) => {
    if (!isMainWindowSender(event)) return;
    if (theme !== 'dark' && theme !== 'light') return;
    nativeTheme.themeSource = theme;
  });
}

async function initialize(): Promise<void> {
  try {
    if (selectionError) throw new Error(selectionError);
    currentBackendPort = await resolveBackendPort();
  } catch (error) {
    console.error('[Main] Invalid backend selection or port:', error);
    dialog.showErrorBox('Sasoo 개발 실행 오류', error instanceof Error ? error.message : 'Backend port를 확인할 수 없어요.');
    app.quit();
    return;
  }
  console.log(`[Main] Selected backend port ${currentBackendPort}`);

  let rustRoot: string | undefined;
  let rustBinary: string | undefined;
  try {
    if (internalMode && internalData) {
      rustRoot = internalData;
      rustBinary = path.join(
        isDev ? path.join(__dirname, '..', 'backend-rust', 'target', 'internal') : path.join(process.resourcesPath, 'backend-rust'),
        process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend',
      );
      if (internalMode === 'python') await preparePythonRollback(rustBinary, rustRoot);
    } else if (rustDev) {
      if (normalRustDev && !rustProfileReady) {
        throw new Error('Rust development requires a persistent profile inside the isolated root');
      }
      const requestedRoot = process.env.SASOO_RUST_ISOLATED_ROOT;
      if (!requestedRoot || !path.isAbsolute(requestedRoot)) {
        throw new Error('Rust development selection requires an absolute isolated root');
      }
      if (uploadMode) {
        if (fs.existsSync(requestedRoot)) throw new Error('An upload validation requires a new directory');
        rustRoot = path.join(fs.realpathSync(path.dirname(requestedRoot)), path.basename(requestedRoot));
      } else {
        const marker = path.join(requestedRoot, savedResultsDev ? '.sasoo-rust-validation-root' : '.sasoo-rust-isolated-fixture');
        if (fs.lstatSync(marker).isSymbolicLink() || fs.readFileSync(marker, 'utf8') !== (savedResultsDev ? 'isolated-validation-v1\n' : 'synthetic-only\n')) {
          throw new Error('Rust development selection requires a marker matching the selected Rust mode');
        }
        rustRoot = fs.realpathSync(requestedRoot);
      }
      rustBinary = path.join(__dirname, '..', 'backend-rust', 'target', 'debug',
        process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend');
      if (!fs.existsSync(rustBinary)) throw new Error('Build the Rust backend debug binary first');
    }
  } catch (error) {
    console.error('[Main] Invalid Rust development selection:', error);
    dialog.showErrorBox('Sasoo 개발 실행 오류', error instanceof Error ? error.message : 'Rust 실행 설정을 확인할 수 없어요.');
    app.quit();
    return;
  }

  pythonManager = new PythonManager({
    backendPath: getBackendPath(),
    port: currentBackendPort,
    isDev,
    internalMode: !!internalMode,
    backendMode: internalMode ?? uploadMode ?? (normalRustDev ? 'rust' : savedResultsDev ? 'rust-validation-results' : rustDev ? 'rust-synthetic' : 'python'),
    ...(uploadMode && { maxRestartAttempts: 0 }),
    rustRoot,
    rustBinary,
  });

  try {
    await pythonManager.start();
    console.log(`[Main] ${internalMode ?? uploadMode ?? (normalRustDev ? 'Rust development' : savedResultsDev ? 'Rust saved results' : rustDev ? 'Rust synthetic' : 'Python')} backend started successfully`);
  } catch (error) {
    console.error('[Main] Failed to start backend:', error);
    await pythonManager.stop();
    dialog.showErrorBox(
      'Sasoo를 시작할 수 없습니다',
      internalMode === 'rust' ? rustRecovery : '내부 분석 서버를 안전하게 시작하지 못했습니다. 앱을 다시 실행해 주세요.',
    );
    app.quit();
    return;
  }

  backendReady = true;
  registerIpcHandlers();
  nativeTheme.on('updated', syncVibrancy);
  await createWindow();

  // Forward Python backend logs to renderer DevTools console
  if (pythonManager && mainWindow) {
    pythonManager.setLogForwarder((level: string, message: string) => {
      mainWindow?.webContents.send('backend:log', level, message);
    });
  }

  // Auto-updater (production only)
  if (!isDev && !internalBuild && mainWindow) {
    initAutoUpdater(mainWindow, async () => {
      if (pythonManager) {
        await pythonManager.stop();
      }
    });
  }
}

// App lifecycle
if (!hasSingleInstanceLock) {
  app.quit();
} else {
  app.on('second-instance', () => {
    if (!mainWindow) return;
    if (mainWindow.isMinimized()) {
      mainWindow.restore();
    }
    mainWindow.show();
    mainWindow.focus();
  });
  app.whenReady().then(initialize);
}

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') {
    app.quit();
  }
});

app.on('activate', async () => {
  if (backendReady && BrowserWindow.getAllWindows().length === 0) {
    await createWindow();
  }
});

registerGracefulBackendQuit(app, () => pythonManager);

// Security: Handle external links and prevent unwanted window creation
app.on('web-contents-created', (_event, contents) => {
  contents.setWindowOpenHandler(({ url }) => {
    try {
      const target = new URL(url);
      if (target.protocol === 'https:' || target.protocol === 'http:') {
        void shell.openExternal(target.toString());
      }
    } catch {}
    return { action: 'deny' };
  });

  contents.on('will-navigate', (event, url) => {
    event.preventDefault();
    try {
      const target = new URL(url);
      if (target.protocol === 'https:' || target.protocol === 'http:') {
        void shell.openExternal(target.toString());
      }
    } catch {}
  });
});
