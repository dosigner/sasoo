import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'path';
import { readFileSync } from 'node:fs';

const rustProxy = process.env.SASOO_DEV_BACKEND === 'rust-synthetic'
  || (process.env.SASOO_DEV_BACKEND === 'rust' && process.env.SASOO_RUST_DEV_PORT !== undefined);
const BACKEND_PORT = rustProxy
  ? Number(process.env.SASOO_RUST_DEV_PORT)
  : 8000;
if (!Number.isInteger(BACKEND_PORT) || BACKEND_PORT < 1 || BACKEND_PORT > 65535) {
  throw new Error('Rust development requires a valid SASOO_RUST_DEV_PORT');
}
const BACKEND_TARGET = `http://127.0.0.1:${BACKEND_PORT}`;

function embedPdfWasmAssets(): Plugin {
  const wasmPath = path.resolve(
    import.meta.dirname,
    'node_modules/@embedpdf/snippet/dist/pdfium.wasm',
  );
  return {
    name: 'embedpdf-wasm-assets',
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const pathname = new URL(request.url ?? '', 'http://localhost').pathname;
        if (pathname !== '/embedpdf/pdfium.wasm') return next();
        response.setHeader('Content-Type', 'application/wasm');
        response.end(readFileSync(wasmPath));
      });
    },
    generateBundle() {
      this.emitFile({
        type: 'asset',
        fileName: 'embedpdf/pdfium.wasm',
        source: readFileSync(wasmPath),
      });
    },
  };
}

export default defineConfig({
  plugins: [react(), embedPdfWasmAssets()],
  resolve: {
    alias: {
      // Vite 8이 __dirname을 쓰는 설정에 경고를 낸다. configLoader가 'native'로
      // 기본 전환되면 동작하지 않는다. import.meta.dirname은 Node 20.11+에서 쓸 수 있고
      // CI는 Node 24다.
      '@': path.resolve(import.meta.dirname, './src'),
    },
  },
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
    proxy: {
      '/api': {
        target: BACKEND_TARGET,
        changeOrigin: true,
        secure: false,
      },
      '/static': {
        target: BACKEND_TARGET,
        changeOrigin: true,
        secure: false,
      },
      '/health': {
        target: BACKEND_TARGET,
        changeOrigin: true,
        secure: false,
      },
      '/ws': {
        target: `ws://127.0.0.1:${BACKEND_PORT}`,
        ws: true,
        changeOrigin: true,
      },
    },
  },
  build: {
    target: 'es2022',
    outDir: 'dist',
    sourcemap: true,
    manifest: true,
    chunkSizeWarningLimit: 1600,
    rollupOptions: {
      onwarn(warning, warn) {
        if (
          warning.code === 'EVAL' &&
          typeof warning.id === 'string' &&
          /pdfjs-dist\/(?:legacy\/)?build\/pdf\.mjs$/.test(warning.id)
        ) {
          return;
        }
        warn(warning);
      },
      output: {
        manualChunks(id) {
          if (id.includes('node_modules')) {
            if (id.includes('@embedpdf') || id.includes('pdfjs-dist')) return 'pdf';
            if (
              id.includes('react-markdown') ||
              id.includes('remark-gfm') ||
              id.includes('remark-math') ||
              id.includes('rehype-highlight') ||
              id.includes('rehype-katex') ||
              id.includes('katex')
            ) {
              return 'markdown';
            }
            if (
              id.includes('react-router-dom') ||
              id.includes('react-dom') ||
              id.includes('/node_modules/react/')
            ) {
              return 'vendor';
            }
          }

          if (
            id.includes('/src/pages/Workbench') ||
            id.includes('/src/components/PdfViewer') ||
            id.includes('/src/components/AnalysisPanel') ||
            id.includes('/src/components/ChatPanel') ||
            id.includes('/src/components/FigureGallery') ||
            id.includes('/src/components/TableGallery') ||
            id.includes('/src/hooks/useAnalysis')
          ) {
            return 'workbench';
          }
        },
      },
    },
  },
  optimizeDeps: {
    include: ['react', 'react-dom', 'react-router', 'lucide-react'],
  },
  base: './',
});
