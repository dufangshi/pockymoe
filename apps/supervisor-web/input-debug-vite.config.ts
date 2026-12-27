import fs from 'node:fs';
import path from 'node:path';
import { defineConfig, mergeConfig, type Plugin } from 'vite';
import base from './vite.config';

const endpoint = '/__pockymoe_input_debug__/events';
const logRoot = path.resolve(__dirname, '../../.scratch/input-debug-preview');

function inputDebugPersistence(): Plugin {
  const sessionName = `session-${new Date().toISOString().replace(/[:.]/g, '-')}-${process.pid}.jsonl`;
  const logPath = path.join(logRoot, sessionName);
  const relativeLogPath = path.relative(path.resolve(__dirname, '../..'), logPath);

  return {
    name: 'pockymoe-input-debug-persistence',
    configureServer(server) {
      fs.mkdirSync(logRoot, { recursive: true });
      fs.writeFileSync(logPath, JSON.stringify({ kind: 'session', startedAt: new Date().toISOString(), path: relativeLogPath }) + '\n');
      server.middlewares.use(endpoint, (request, response, next) => {
        if (request.method === 'GET') {
          response.statusCode = 200;
          response.setHeader('content-type', 'application/json; charset=utf-8');
          response.end(JSON.stringify({ path: relativeLogPath }));
          return;
        }
        if (request.method === 'DELETE') {
          fs.writeFileSync(logPath, JSON.stringify({ kind: 'cleared', at: new Date().toISOString(), path: relativeLogPath }) + '\n');
          response.statusCode = 204;
          response.end();
          return;
        }
        if (request.method !== 'POST') {
          next();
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
    },
  };
}

export default defineConfig(async env => mergeConfig(
  await (typeof base === 'function' ? base(env) : base),
  { plugins: [inputDebugPersistence()] },
));
