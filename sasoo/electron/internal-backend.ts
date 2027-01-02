import { execFile } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { promisify } from 'node:util';

/** The Rust binary exits with this code when the saved library folder is missing (`main.rs`). */
export const libraryUnavailableExitCode = 78;

/** Ask until the user wants to start again or closes the app. */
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
