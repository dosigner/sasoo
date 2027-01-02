import type { ChildProcess } from 'child_process';
import * as crypto from 'crypto';

import { launchBackendProcess } from './backend-process-launcher';
import type { BackendMode } from './development-backend';
import { forceKillBackendProcess, stopBackendProcess } from './backend-process-stopper';
import { LogBatcher } from './log-batcher';

export interface BackendManagerConfig {
  port: number;
  isDev: boolean;
  backendMode: BackendMode;
  internalMode?: boolean;
  productionRust?: boolean;
  rustRoot?: string;
  rustBinary?: string;
  maxRestartAttempts?: number;
  healthCheckIntervalMs?: number;
  healthCheckTimeoutMs?: number;
  startupTimeoutMs?: number;
}

export class BackendManager {
  private process: ChildProcess | null = null;
  private config: Required<BackendManagerConfig>;
  private restartCount: number = 0;
  private isShuttingDown: boolean = false;
  private healthCheckTimer: ReturnType<typeof setInterval> | null = null;
  private shutdownToken: string = '';
  private apiToken: string = '';
  private lastErrorOutput: string = '';
  private lastExitCode: number | null = null;
  private logForwarder: ((level: string, message: string) => void) | null = null;
  // One IPC message per backend log line scales with request volume, so lines
  // are batched before crossing to the renderer.
  private logBatcher = new LogBatcher((level, message) => {
    this.logForwarder?.(level, message);
  });

  /** Set a callback to forward backend logs to the renderer process. */
  setLogForwarder(fn: (level: string, message: string) => void): void {
    this.logForwarder = fn;
  }

  constructor(config: BackendManagerConfig) {
    this.config = {
      internalMode: false,
      productionRust: false,
      rustRoot: '',
      rustBinary: '',
      maxRestartAttempts: 5,
      healthCheckIntervalMs: 30000,
      healthCheckTimeoutMs: 5000,
      startupTimeoutMs: 30000,
      ...config,
    };
  }

  /** The last thing the backend wrote to stderr, for the startup failure dialog. */
  getLastErrorOutput(): string {
    return this.lastErrorOutput;
  }

  getLastExitCode(): number | null {
    return this.lastExitCode;
  }

  getApiToken(): string {
    return this.apiToken;
  }

  /**
   * Start the backend server.
   */
  async start(): Promise<void> {
    if (this.process) {
      console.log('[BackendManager] Process already running');
      return;
    }

    this.isShuttingDown = false;
    this.lastErrorOutput = '';
    this.lastExitCode = null;
    const launchApiToken = crypto.randomBytes(32).toString('hex');
    this.apiToken = launchApiToken;
    this.shutdownToken = crypto.randomBytes(32).toString('hex');

    const child = launchBackendProcess(this.config, {
      apiToken: launchApiToken,
      shutdownToken: this.shutdownToken,
    });
    this.process = child;
    let launchReady = false;

    // Log stdout — forward to renderer DevTools via IPC (batched)
    child.stdout?.on('data', (data: Buffer) => {
      const message = data.toString().trim();
      if (message) {
        console.log(`[Backend] ${message}`);
        this.logBatcher.push('info', message);
      }
    });

    // Log stderr — forward to renderer DevTools via IPC (batched)
    child.stderr?.on('data', (data: Buffer) => {
      const message = data.toString().trim();
      if (message) {
        console.error(`[Backend:err] ${message}`);
        this.lastErrorOutput = message.slice(-500);
        this.logBatcher.push('error', message);
      }
    });

    // Handle process exit
    child.on('exit', (code, signal) => {
      console.log(`[BackendManager] Process exited with code ${code}, signal ${signal}`);
      // The lines just before death (panics) must reach the renderer now,
      // not one batch interval later.
      this.logBatcher.flush();
      if (this.process !== child) {
        return;
      }
      this.lastExitCode = code;
      this.stopHealthChecks();
      this.process = null;
      if (launchReady) {
        this.handleUnexpectedExit(code);
      }
    });

    child.on('error', (error) => {
      console.error(`[BackendManager] Process error:`, error);
      if (this.process !== child) {
        return;
      }
      this.stopHealthChecks();
      this.process = null;

      if (!this.isShuttingDown && launchReady) {
        this.handleUnexpectedExit(1);
      }
    });

    // Wait for server to become healthy
    const started = await this.waitForStartup(child, launchApiToken);
    if (
      !started
      || this.process !== child
      || child.exitCode !== null
      || child.signalCode !== null
    ) {
      this.stopHealthChecks();
      if (
        this.process === child
        && child.exitCode === null
        && child.signalCode === null
      ) {
        const wasShuttingDown = this.isShuttingDown;
        try {
          await this.stop();
        } finally {
          this.isShuttingDown = wasShuttingDown;
        }
      }
      throw new Error(`Backend server failed to start within ${this.config.startupTimeoutMs}ms`);
    }

    // Start periodic health checks
    launchReady = true;
    this.startHealthChecks();

    console.log('[BackendManager] Backend server is ready');
  }

  /**
   * Wait for the server to respond to health checks.
   */
  private waitForStartup(child: ChildProcess, launchApiToken: string): Promise<boolean> {
    return new Promise((resolve) => {
      const startTime = Date.now();

      const check = async () => {
        if (Date.now() - startTime > this.config.startupTimeoutMs) {
          console.error('[BackendManager] Startup timeout exceeded');
          resolve(false);
          return;
        }

        if (this.process !== child || child.exitCode !== null || child.signalCode !== null) {
          resolve(false);
          return;
        }

        const healthy = await this.checkHealth(launchApiToken);
        if (this.process !== child || child.exitCode !== null || child.signalCode !== null) {
          resolve(false);
          return;
        }
        if (healthy) {
          resolve(true);
          return;
        }

        setTimeout(check, 500);
      };

      // Give the process a moment to start before first check
      setTimeout(check, 1000);
    });
  }

  /**
   * Check if the backend server is responding.
   */
  async checkHealth(apiToken: string = this.apiToken): Promise<boolean> {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), this.config.healthCheckTimeoutMs);
    try {
      const response = await fetch(`http://127.0.0.1:${this.config.port}/health`, {
        signal: controller.signal,
      });

      if (!response.ok || !apiToken) {
        return false;
      }

      const body = await response.json() as { instance_proof?: unknown };
      const expectedProof = crypto
        .createHmac('sha256', apiToken)
        .update('sasoo-health-v1')
        .digest('hex');
      const actualProof = typeof body.instance_proof === 'string' ? body.instance_proof : '';
      if (actualProof.length !== expectedProof.length) {
        return false;
      }
      return crypto.timingSafeEqual(
        Buffer.from(actualProof, 'utf8'),
        Buffer.from(expectedProof, 'utf8'),
      );
    } catch {
      return false;
    } finally {
      clearTimeout(timeout);
    }
  }

  /**
   * Start periodic health monitoring.
   */
  private startHealthChecks(): void {
    this.stopHealthChecks();

    this.healthCheckTimer = setInterval(async () => {
      if (this.isShuttingDown) return;

      const checkedProcess = this.process;
      if (!checkedProcess) return;
      const healthy = await this.checkHealth();
      if (healthy && this.process === checkedProcess) {
        this.restartCount = 0;
        return;
      }
      if (!healthy && !this.isShuttingDown && this.process === checkedProcess) {
        console.warn('[BackendManager] Health check failed');
        void this.recoverUnhealthyProcess(checkedProcess);
      }
    }, this.config.healthCheckIntervalMs);
  }

  private async recoverUnhealthyProcess(child: ChildProcess): Promise<void> {
    if (this.isShuttingDown || this.process !== child) return;
    this.stopHealthChecks();
    try {
      await this.stop();
    } catch (error) {
      if (error instanceof Error) {
        console.error('[BackendManager] Unhealthy backend shutdown failed:', error.message);
      } else {
        console.error('[BackendManager] Unhealthy backend shutdown failed with an unknown error');
      }
      this.isShuttingDown = false;
      if (this.process === child) {
        this.startHealthChecks();
      }
      return;
    }
    this.isShuttingDown = false;
    await this.handleCrash();
  }

  /**
   * Stop the periodic health check timer.
   */
  private stopHealthChecks(): void {
    if (this.healthCheckTimer) {
      clearInterval(this.healthCheckTimer);
      this.healthCheckTimer = null;
    }
  }

  private handleUnexpectedExit(code: number | null): void {
    if (this.isShuttingDown || code === 0) return;
    void this.handleCrash();
  }

  /**
   * Handle unexpected process termination with auto-restart.
   */
  private async handleCrash(): Promise<void> {
    if (this.isShuttingDown) return;

    this.restartCount++;
    console.warn(`[BackendManager] Crash detected (attempt ${this.restartCount}/${this.config.maxRestartAttempts})`);

    if (this.restartCount > this.config.maxRestartAttempts) {
      console.error('[BackendManager] Max restart attempts exceeded. Giving up.');
      this.stopHealthChecks();
      return;
    }

    // Exponential backoff: 1s, 2s, 4s, 8s, 16s
    const delay = Math.min(1000 * Math.pow(2, this.restartCount - 1), 16000);
    console.log(`[BackendManager] Restarting in ${delay}ms...`);

    await new Promise((resolve) => setTimeout(resolve, delay));

    if (this.isShuttingDown) return;

    try {
      await this.start();
      console.log('[BackendManager] Successfully restarted after crash');
    } catch (error) {
      console.error('[BackendManager] Restart failed:', error);
      if (!this.isShuttingDown && !this.process) {
        void this.handleCrash();
      }
    }
  }

  /** Gracefully stop the backend server, escalating only after bounded waits. */
  async stop(): Promise<void> {
    this.isShuttingDown = true;
    this.stopHealthChecks();
    this.logBatcher.flush();

    if (!this.process) {
      console.log('[BackendManager] No process to stop');
      return;
    }

    console.log('[BackendManager] Stopping backend server...');
    const child = this.process;
    await stopBackendProcess(child, {
      port: this.config.port,
      apiToken: this.apiToken,
      shutdownToken: this.shutdownToken,
    });
    if (this.process === child) {
      this.process = null;
    }
    console.log('[BackendManager] Backend server stopped');
  }

  async forceStop(): Promise<void> {
    const child = this.process;
    if (!child) {
      return;
    }
    this.isShuttingDown = true;
    this.stopHealthChecks();
    this.logBatcher.flush();
    await forceKillBackendProcess(child);
    if (this.process === child) {
      this.process = null;
    }
  }

  /**
   * Restart the server.
   */
  async restart(): Promise<void> {
    await this.stop();
    this.isShuttingDown = false;
    this.restartCount = 0;
    await this.start();
  }

}
