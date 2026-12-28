import fs from 'node:fs';
import path from 'node:path';
import { defineConfig, mergeConfig, type Plugin, type PreviewServer, type ViteDevServer } from 'vite';
import base from './vite.config';

const endpoint = '/__pockymoe_input_debug__/events';
const logRoot = path.resolve(__dirname, '../../.scratch/input-debug-preview');

function inputDebugPersistence(): Plugin {
  const sessionName = `session-${new Date().toISOString().replace(/[:.]/g, '-')}-${process.pid}.jsonl`;
  const logPath = path.join(logRoot, sessionName);
  const relativeLogPath = path.relative(path.resolve(__dirname, '../..'), logPath);

  function configure(server: PreviewServer | ViteDevServer) {
    fs.mkdirSync(logRoot, { recursive: true, mode: 0o700 });
    fs.writeFileSync(logPath, JSON.stringify({ kind: 'session', startedAt: new Date().toISOString(), path: relativeLogPath }) + '\n', { mode: 0o600 });
    server.middlewares.use((request, response, next) => {
      const pathname = request.url?.split('?')[0];
      if (pathname === '/input-debug-preview.html') request.url = '/';
      if (pathname === '/api/auth/session' && request.method === 'GET') {
        response.setHeader('content-type', 'application/json');
        response.end(JSON.stringify({ authenticated: true, authRequired: false, username: 'owner', mode: 'local' }));
        return;
      }
      if (/^\/(api|relay|ws|healthz)(\/|$)/.test(pathname ?? '')) {
        response.statusCode = 404;
        response.end();
        return;
      }
      next();
    });
    server.middlewares.use(endpoint, (request, response) => {
      if (request.method === 'GET') {
        response.statusCode = 200;
        response.setHeader('content-type', 'application/json; charset=utf-8');
        response.end(JSON.stringify({ path: relativeLogPath }));
        return;
      }
      if (request.method !== 'POST' || !request.headers['content-type']?.startsWith('application/json')) {
        response.statusCode = 405;
        response.end();
        return;
      }

      const chunks: Buffer[] = [];
      let size = 0;
      request.on('data', chunk => {
        const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        size += buffer.length;
        if (size <= 8 * 1024 * 1024) chunks.push(buffer);
      });
      request.on('end', () => {
        if (size > 8 * 1024 * 1024) {
          response.statusCode = 413;
          response.end('input debug batch too large');
          return;
        }
        try {
          const payload = JSON.parse(Buffer.concat(chunks).toString('utf8')) as { events?: unknown[] };
          const events = Array.isArray(payload.events) ? payload.events : [];
          const receivedAt = new Date().toISOString();
          if (events.length > 0) {
            fs.appendFileSync(logPath, events.map(event => JSON.stringify({ receivedAt, event }) + '\n').join(''));
          }
          response.statusCode = 204;
          response.end();
        } catch {
          response.statusCode = 400;
          response.end('invalid input debug JSON');
        }
      });
      request.on('error', () => {
        response.statusCode = 400;
        response.end('input debug request failed');
      });
    });
  }
  return {
    name: 'pockymoe-input-debug-persistence',
    configureServer: configure,
    configurePreviewServer: configure,
    transformIndexHtml: {
      order: 'pre',
      handler: html => html
        .replace(' data-pockymoe-base', '')
        .replace('</head>', '<script type="module" src="/src/devPreview/inputDebug.ts"></script></head>'),
    },
  };
}

export default defineConfig(async env => {
  const config = mergeConfig(await (typeof base === 'function' ? base(env) : base), {
    base: '/',
    server: { fs: { deny: ['.env', '.env.*', '*.{crt,pem}', '**/.git/**', '**/.scratch/**'] } },
    build: { outDir: '../../.scratch/input-debug-preview/web', emptyOutDir: true },
    define: { 'import.meta.env.VITE_POCKYMOE_RELAY_ORIGIN': JSON.stringify('') },
    plugins: [inputDebugPersistence()],
  });
  if (config.server) delete config.server.proxy;
  return config;
});
