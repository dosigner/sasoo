import { defineConfig, mergeConfig } from 'vite';
import base from '../../vite.config.ts';

// Local synthetic server only. This config is never used by the packaged app.
export default mergeConfig(base, defineConfig({
  server: {
    host: '127.0.0.1', port: 5179, strictPort: true,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:19871', changeOrigin: true,
        headers: { Authorization: 'Bearer synthetic-token' },
      },
    },
  },
}));
