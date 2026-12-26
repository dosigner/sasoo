import { execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { promisify } from 'node:util';

export const rustRecovery = 'Rust 서버를 시작하지 못했습니다. 자동으로 다른 서버를 실행하지 않았습니다. 같은 격리 폴더를 지정하고 SASOO_BACKEND=python으로 다시 실행해 주세요.';
export const publicRustRecovery = 'Rust 분석 서버를 시작하지 못했습니다. 자동으로 다른 서버로 전환하지 않았습니다. 아래 버튼으로 이전 Python 서버로 전환해 다시 시작하거나, 앱을 닫고 문제를 확인해 주세요.';
export const publicPythonRecovery = '이전 Python 서버를 시작하지 못했습니다. 아래 버튼으로 Rust 서버로 돌아가 다시 시작하거나, 앱을 닫고 문제를 확인해 주세요.';

export type Backend = 'rust' | 'python';

/** The Rust binary exits with this code when the saved library folder is missing (`main.rs`). */
export const libraryUnavailableExitCode = 78;
export class LibraryUnavailableError extends Error {}

/** Ask until the user wants to start again or closes the app. The other backend needs the same folder. */
export async function recoverLibraryFolder(
  reason: string,
  actions: {
    ask: (reason: string) => 'retry' | 'choose' | 'close';
    pick: () => string | undefined;
    save: (folder: string) => Promise<void>;
  },
): Promise<boolean> {
  let shown = reason;
  for (;;) {
    const answer = actions.ask(shown);
    if (answer !== 'choose') return answer === 'retry';
    const folder = actions.pick();
    if (!folder) continue;
    try {
      await actions.save(folder);
      return true;
    } catch (error) {
      shown = error instanceof Error ? error.message : reason;
    }
  }
}

/** Both directions need a way back: the saved choice survives a restart. */
export function handlePublicStartupFailure(
  choiceIndex: number,
  profile: string,
  target: Backend,
  actions: { relaunch: () => void; exit: (code: number) => void; quit: () => void },
): 'switched' | 'closed' {
  if (choiceIndex === 0) {
    saveNextBackend(profile, target);
    actions.relaunch();
    actions.exit(0);
    return 'switched';
  }
  actions.quit();
  return 'closed';
}

export function candidateEnabled(metadata: { sasooInternal?: unknown; sasooRustDefault?: unknown }): boolean {
  return metadata.sasooInternal === true && metadata.sasooRustDefault === true;
}

export function publicRustEnabled(metadata: { sasooInternal?: unknown; sasooRustPublicDefault?: unknown }): boolean {
  return metadata.sasooInternal !== true && metadata.sasooRustPublicDefault === true;
}

export function resolvePublicBackend(env: NodeJS.ProcessEnv, profile: string): Backend {
  if (env.SASOO_BACKEND !== undefined) {
    if (env.SASOO_BACKEND !== 'rust' && env.SASOO_BACKEND !== 'python') {
      throw new Error('SASOO_BACKEND에는 rust 또는 python을 지정해 주세요.');
    }
    return env.SASOO_BACKEND;
  }
  return readNextBackend(profile);
}

// The isolated Electron profile survives switching database owners.
export function readNextBackend(profile: string): Backend {
  const file = path.join(profile, 'next-backend');
  const stat = fs.lstatSync(file, { throwIfNoEntry: false });
  if (!stat) return 'rust';
  if (stat.isFile() && stat.nlink === 1 && stat.size <= 6) {
    const value = fs.readFileSync(file, 'utf8');
    if (value === 'rust' || value === 'python') return value;
  }
  throw new Error('저장된 서버 설정을 읽을 수 없습니다. SASOO_BACKEND=python으로 실행한 후 서버를 다시 선택해 주세요.');
}

export function saveNextBackend(profile: string, value: unknown): Backend {
  if (value !== 'rust' && value !== 'python') throw new Error('잘못된 서버 선택입니다.');
  fs.mkdirSync(profile, { recursive: true, mode: 0o700 });
  const temporary = path.join(profile, 'next-backend-' + randomUUID());
  fs.writeFileSync(temporary, value, { flag: 'wx', mode: 0o600 });
  try {
    fs.renameSync(temporary, path.join(profile, 'next-backend'));
  } finally {
    fs.rmSync(temporary, { force: true });
  }
  return value;
}

export function internalBackend(
  env: NodeJS.ProcessEnv, isDev: boolean, internalBuild: boolean,
): 'rust' | 'python' | undefined {
  if (!internalBuild) {
    if (!isDev) return;
    const legacyDev = env.SASOO_DEV_BACKEND !== undefined;
    if (env.SASOO_BACKEND === undefined && (legacyDev || !env.SASOO_RUST_ISOLATED_ROOT)) return;
  }
  if (env.SASOO_DEV_BACKEND !== undefined) {
    throw new Error('SASOO_DEV_BACKEND 설정을 해제한 뒤 다시 실행해 주세요.');
  }
  const choice = env.SASOO_BACKEND ?? 'python';
  if (choice !== 'rust' && choice !== 'python') {
    throw new Error('SASOO_BACKEND에는 rust 또는 python을 지정해 주세요.');
  }
  return choice;
}

export function internalRoot(candidate: string | undefined): string {
  if (!candidate || !path.isAbsolute(candidate) || !fs.lstatSync(candidate).isDirectory()) {
    throw new Error('SASOO_RUST_ISOLATED_ROOT에 격리 폴더의 절대 경로를 지정해 주세요.');
  }
  const root = fs.realpathSync(candidate);
  for (const [name, expected] of [
    ['.sasoo-rust-development', 'isolated-replay-v1\n'],
    ['.sasoo-rust-isolated-fixture', 'synthetic-only\n'],
  ]) {
    const file = path.join(root, name);
    if (!fs.lstatSync(file).isFile() || fs.readFileSync(file, 'utf8') !== expected) {
      throw new Error('격리 폴더의 개발용 표시 파일을 확인해 주세요.');
    }
  }
  for (const name of ['sasoo.db', 'sasoo.db-wal', 'sasoo.db-shm', 'sasoo.db-journal', 'library', '.electron-profile']) {
    const stat = fs.lstatSync(path.join(root, name), { throwIfNoEntry: false });
    if (stat && (name.startsWith('sasoo.db') ? !stat.isFile() || stat.nlink !== 1 : !stat.isDirectory())) {
      throw new Error('격리 폴더에 연결된 파일 또는 잘못된 경로가 있습니다.');
    }
  }
  return root;
}

export function isolatedEnvironment(root: string): NodeJS.ProcessEnv {
  return {
    PATH: process.env.PATH, SystemRoot: process.env.SystemRoot,
    TMPDIR: process.env.TMPDIR, TEMP: process.env.TEMP, TMP: process.env.TMP,
    LANG: process.env.LANG, HOME: root, USERPROFILE: root,
    SASOO_ENV: 'development', SASOO_RUST_ISOLATED_ROOT: root,
  };
}

export function productionRustEnvironment(baseEnv: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...baseEnv };
  env.SASOO_ENV = 'production';
  env.SASOO_RUST_PRODUCTION = '1';
  delete env.SASOO_RUST_ISOLATED_ROOT;
  delete env.SASOO_RUST_DEV_RUNTIME;
  delete env.SASOO_RUST_SYNTHETIC_REPLAY;
  delete env.SASOO_RUST_VALIDATION_RESULTS;
  delete env.SASOO_RUST_PDF_CANDIDATE;
  return env;
}

export async function saveProductionLibrary(
  binary: string,
  folder: string,
  baseEnv: NodeJS.ProcessEnv = process.env,
): Promise<void> {
  try {
    await promisify(execFile)(binary, ['--set-library', folder], {
      cwd: path.dirname(binary),
      env: productionRustEnvironment(baseEnv),
      windowsHide: true,
      timeout: 30_000,
    });
  } catch (error) {
    const reason = String((error as { stderr?: unknown }).stderr ?? '').trim().slice(-500);
    throw new Error([`선택한 폴더를 보관함으로 저장하지 못했습니다: ${folder}`, reason].filter(Boolean).join('\n\n'));
  }
}

export async function prepareProductionPythonRollback(
  binary: string,
  appDataRoot: string,
  baseEnv: NodeJS.ProcessEnv = process.env,
): Promise<void> {
  if (!fs.existsSync(path.join(appDataRoot, 'sasoo.db'))) return;
  try {
    await promisify(execFile)(binary, ['--prepare-python-rollback'], {
      cwd: path.dirname(binary),
      env: productionRustEnvironment(baseEnv),
      windowsHide: true,
      timeout: 120_000,
    });
  } catch (error) {
    const reason = String((error as { stderr?: unknown }).stderr ?? '').trim().slice(-500);
    if ((error as { code?: unknown }).code === libraryUnavailableExitCode) throw new LibraryUnavailableError(reason);
    throw new Error(['Python 복귀 전 백업 또는 호환성 검사를 완료하지 못했습니다. 실행 중인 서버, 라이브러리 경로와 디스크 공간을 확인해 주세요.', reason].filter(Boolean).join('\n\n'));
  }
}

export async function preparePythonRollback(binary: string, root: string): Promise<void> {
  if (!fs.existsSync(path.join(root, 'sasoo.db'))) return;
  try {
    await promisify(execFile)(binary, ['--prepare-python-rollback'], {
      cwd: root, env: isolatedEnvironment(root), windowsHide: true, timeout: 120_000,
    });
  } catch {
    throw new Error('Python 복귀 전 백업 또는 호환성 검사를 완료하지 못했습니다. 실행 중인 서버, 복사본의 라이브러리 경로와 디스크 공간을 확인해 주세요.');
  }
}
