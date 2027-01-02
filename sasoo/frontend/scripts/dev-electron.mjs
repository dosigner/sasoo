import process from 'node:process';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer as createSocket } from 'node:net';
import { createServer } from 'vite';
import electron from 'electron';
import { developmentBackend } from '../../dist-electron/development-backend.js';

const mode = developmentBackend(process.env, true);
if (mode !== 'rust') {
  execFileSync(process.execPath, [process.env.npm_execpath, 'dev:validation'], { stdio: 'inherit' });
} else {
  execFileSync('cargo', ['build', '--locked', '--manifest-path', 'backend-rust/Cargo.toml',
    '--features', 'pdf-xberg-native', '--target-dir', 'backend-rust/target'], { stdio: 'inherit' });

  // Electron checks the port again before starting the Rust process.
  if (process.env.SASOO_RUST_DEV_PORT === undefined) {
    const socket = createSocket().listen(0, '127.0.0.1');
    await once(socket, 'listening');
    process.env.SASOO_RUST_DEV_PORT = String(socket.address().port);
    socket.close();
    await once(socket, 'close');
  }
  process.env.SASOO_DEV_BACKEND = mode;
  const server = await createServer({ root: 'frontend', server: { strictPort: false } });
  try {
    await server.listen();
    server.printUrls();
    const child = spawn(electron, ['.', '--disable-gpu', ...process.argv.slice(2)], {
      stdio: 'inherit',
      env: { ...process.env, SASOO_VITE_PORT: String(server.httpServer.address().port) },
    });
    const [code] = await once(child, 'exit');
    process.exitCode = code ?? 1;
  } finally {
    await server.close();
  }
}
