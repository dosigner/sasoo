import { app, BrowserWindow, ipcMain, dialog, shell, nativeTheme } from 'electron';
import * as path from 'path';
import * as fs from 'fs';
import * as net from 'net';
import * as crypto from 'crypto';
import * as os from 'os';
import { registerGracefulBackendQuit } from './app-quit-handler';
import { installStdioEpipeGuard } from './stdio-epipe-guard';
import {
  candidateEnabled,
  handlePublicStartupFailure,
  readNextBackend,
  saveNextBackend,
  internalBackend,
  internalRoot,
  libraryUnavailableExitCode,
  LibraryUnavailableError,
  preparePythonRollback,
  prepareProductionPythonRollback,
  publicPythonRecovery,
  publicRustEnabled,
  publicRustRecovery,
  recoverLibraryFolder,
  resolvePublicBackend,
  rustRecovery,
  saveProductionLibrary,
} from './internal-backend';
import { developmentBackend, developmentRoot } from './development-backend';
import { PythonManager } from './python-manager';
import {
  BACKEND_FALLBACK_PORT_RANGE,
  BACKEND_FALLBACK_PORT_START,
  BACKEND_PORT,
  FRONTEND_DEV_URL,
} from './config';
import { initAutoUpdater } from './updater';
import { attachContextMenu } from './context-menu';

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
const publicStage2 = !isDev && publicRustEnabled(metadata);
let publicMode: 'rust' | 'python' | undefined;
let internalMode: 'rust' | 'python' | undefined;
let internalData: string | undefined;
let selectionError: string | undefined;
let requestedBackend: string | undefined;
let devRoot: string | undefined;
try {
  if (publicStage2) {
    publicMode = resolvePublicBackend(process.env, app.getPath('userData'));
  } else {
    requestedBackend = developmentBackend(process.env, isDev);
    if (requestedBackend === 'rust') {
      devRoot = developmentRoot(app.getPath('appData'), process.env.SASOO_RUST_ISOLATED_ROOT);
    } else {
      internalMode = internalBackend(process.env, isDev, internalBuild);
    }
    if (internalMode) {
      internalData = internalRoot(process.env.SASOO_RUST_ISOLATED_ROOT);
    }
    const profileRoot = devRoot ?? internalData;
    if (profileRoot) {
      const profile = path.join(profileRoot, '.electron-profile');
      fs.mkdirSync(profile, { recursive: true, mode: 0o700 });
      app.setPath('userData', profile);
      if (candidate && process.env.SASOO_BACKEND === undefined) {
        internalMode = readNextBackend(profile);
      }
    }
  }
} catch (error) {
  selectionError = error instanceof Error && !('code' in error)
    ? error.message
    : publicStage2
      ? '분석 서버 설정을 확인할 수 없어요.'
      : 'SASOO_RUST_ISOLATED_ROOT 경로와 두 개발용 표시 파일을 확인해 주세요.';
  app.setPath('userData', fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-invalid-selection-')));
}
const savedResultsDev = requestedBackend === 'rust-validation-results';
const uploadMode = isDev && (requestedBackend === 'rust-upload-once' || requestedBackend === 'rust-upload-preflight') ? requestedBackend : undefined;
const normalRustDev = requestedBackend === 'rust';
const rustDev = normalRustDev || !!uploadMode || savedResultsDev || requestedBackend === 'rust-synthetic';
if (!selectionError && savedResultsDev) {
  app.setPath('userData', path.join(app.getPath('appData'), 'Sasoo-Rust-Results'));
} else if (!selectionError && rustDev && !devRoot) {
  app.setPath('userData', fs.mkdtempSync(path.join(os.tmpdir(), 'sasoo-rust-electron-')));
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

  if (isDev && normalRustDev && process.env.SASOO_VITE_PORT) {
    const port = Number(process.env.SASOO_VITE_PORT);
    if (!Number.isInteger(port) || port < 1024 || port > 65535) throw new Error('Invalid Vite port');
    await mainWindow.loadURL('http://127.0.0.1:' + port);
  } else if (isDev && !internalMode && !savedResultsDev && !uploadMode && !normalRustDev) {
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
  const requiresPort = rustDev && !normalRustDev;
  const hasOverride = (normalRustDev || internalMode) && process.env.SASOO_RUST_DEV_PORT !== undefined;
  if (requiresPort || hasOverride) {
    const port = Number(process.env.SASOO_RUST_DEV_PORT);
    if (!Number.isInteger(port) || port < 1024 || port > 65535 || !await isPortAvailable(port)) {
      throw new Error('Rust development requires an available SASOO_RUST_DEV_PORT (1024-65535)');
    }
    return port;
  }
  if (isDev && !internalMode && !normalRustDev) {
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
    const activeBackend = publicMode ?? (candidate ? internalMode : undefined);
    if (!activeBackend || !isMainWindowSender(event)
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
        next = activeBackend;
      }
    }
    return { active: activeBackend, next, overridden };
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

/** Show why the selected backend did not start and offer the other one. */
function offerOtherBackend(failed: 'rust' | 'python', reason: string): void {
  const target = failed === 'rust' ? 'python' : 'rust';
  const name = { rust: 'Rust', python: 'Python' };
  const choice = dialog.showMessageBoxSync({
    type: 'error',
    title: 'Sasoo를 시작할 수 없습니다',
    message: `${name[failed]} 분석 서버를 시작하지 못했습니다.`,
    detail: [reason, failed === 'rust' ? publicRustRecovery : publicPythonRecovery].filter(Boolean).join('\n\n'),
    buttons: [`${name[target]} 서버로 전환 후 재시작`, '닫기'],
    defaultId: 0,
    cancelId: 1,
  });
  try {
    handlePublicStartupFailure(choice, app.getPath('userData'), target, {
      relaunch: () => app.relaunch(),
      exit: (code) => app.exit(code),
      quit: () => app.quit(),
    });
  } catch (switchError) {
    console.error(`[Main] Failed to switch backend to ${name[target]}:`, switchError);
    dialog.showErrorBox(
      'Sasoo를 시작할 수 없습니다',
      `${name[target]} 서버 설정을 저장하지 못했습니다. SASOO_BACKEND=${target} 환경 변수로 다시 실행해 주세요.`,
    );
    app.quit();
  }
}

/** The library folder is missing, for example on an unplugged drive. */
async function offerLibraryFolder(binary: string, reason: string): Promise<void> {
  const answers = ['retry', 'choose', 'close'] as const;
  const again = await recoverLibraryFolder(reason, {
    ask: (shown) => answers[dialog.showMessageBoxSync({
      type: 'error',
      title: 'Sasoo를 시작할 수 없습니다',
      message: '보관함 폴더를 열지 못했습니다.',
      detail: `${shown}\n\n외장 드라이브라면 연결한 뒤 다시 시도해 주세요. 폴더를 옮겼다면 새 위치를 선택해 주세요. 논문 파일은 자동으로 옮기지 않습니다.`,
      buttons: ['다시 시도', '폴더 다시 선택', '닫기'],
      defaultId: 0,
      cancelId: 2,
      noLink: true,
    })],
    pick: () => dialog.showOpenDialogSync({
      title: '보관함 폴더 선택',
      properties: ['openDirectory', 'createDirectory'],
    })?.[0],
    save: (folder) => saveProductionLibrary(binary, folder),
  });
  if (again) return initialize();
  app.quit();
}

async function initialize(): Promise<void> {
  try {
    if (selectionError) throw new Error(selectionError);
    currentBackendPort = await resolveBackendPort();
  } catch (error) {
    console.error('[Main] Invalid backend selection or port:', error);
    dialog.showErrorBox(publicStage2 ? 'Sasoo 시작 오류' : 'Sasoo 개발 실행 오류', error instanceof Error ? error.message : 'Backend port를 확인할 수 없어요.');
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
    } else if (publicMode) {
      rustBinary = path.join(
        process.resourcesPath,
        'backend-rust',
        process.platform === 'win32' ? 'sasoo-backend.exe' : 'sasoo-backend',
      );
      if (!fs.existsSync(rustBinary)) {
        throw new Error('패키지에 Rust 분석 서버 바이너리가 포함되어 있지 않습니다.');
      }
      if (publicMode === 'python') {
        const appDataRoot = process.env.SASOO_APP_DATA_ROOT || path.join(app.getPath('appData'), 'Sasoo');
        await prepareProductionPythonRollback(rustBinary, appDataRoot);
      }
    } else if (rustDev) {
      const requestedRoot = devRoot ?? process.env.SASOO_RUST_ISOLATED_ROOT;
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
    if (rustBinary && error instanceof LibraryUnavailableError) {
      return offerLibraryFolder(rustBinary, error.message);
    }
    if (publicMode === 'python') {
      offerOtherBackend('python', error instanceof Error ? error.message : '');
      return;
    }
    dialog.showErrorBox(publicStage2 ? 'Sasoo 시작 오류' : 'Sasoo 개발 실행 오류', error instanceof Error ? error.message : 'Rust 실행 설정을 확인할 수 없어요.');
    app.quit();
    return;
  }

  const activeBackendMode = publicMode ?? internalMode ?? uploadMode ?? (normalRustDev ? 'rust' : savedResultsDev ? 'rust-validation-results' : rustDev ? 'rust-synthetic' : 'python');
  pythonManager = new PythonManager({
    backendPath: getBackendPath(),
    port: currentBackendPort,
    isDev,
    internalMode: !!internalMode,
    productionRust: !!publicMode,
    backendMode: activeBackendMode,
    ...(uploadMode && { maxRestartAttempts: 0 }),
    rustRoot,
    rustBinary,
  });

  try {
    await pythonManager.start();
    console.log(`[Main] ${publicMode ? `Production ${publicMode}` : internalMode ?? uploadMode ?? (normalRustDev ? 'Rust development' : savedResultsDev ? 'Rust saved results' : rustDev ? 'Rust synthetic' : 'Python')} backend started successfully`);
  } catch (error) {
    console.error('[Main] Failed to start backend:', error);
    await pythonManager.stop();
    if (publicMode === 'rust' && rustBinary && pythonManager.getLastExitCode() === libraryUnavailableExitCode) {
      return offerLibraryFolder(rustBinary, pythonManager.getLastErrorOutput());
    }
    if (publicMode) {
      offerOtherBackend(publicMode, pythonManager.getLastErrorOutput());
      return;
    }
    dialog.showErrorBox(
      'Sasoo를 시작할 수 없습니다',
      internalMode === 'rust'
        ? rustRecovery
        : '내부 분석 서버를 안전하게 시작하지 못했습니다. 앱을 다시 실행해 주세요.',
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
  attachContextMenu(contents);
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
