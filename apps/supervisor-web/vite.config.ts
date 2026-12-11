import path from 'node:path';
import { createRequire } from 'node:module';
import { copyFileSync, mkdirSync } from 'node:fs';

import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, loadEnv } from 'vite';
import { configDefaults } from 'vitest/config';
import { staticHosting } from './staticHosting';

import { themePacksPlugin } from './build/themePacksPlugin';

const require = createRequire(import.meta.url);

function packageChunk(id: string) {
  // A stylesheet assigned to a vendor chunk makes that whole chunk a static
  // dependency of its importer (the shared UI imports xterm.css eagerly), so
  // leave CSS to the default chunking.
  if (!id.includes('/node_modules/') || /\.css($|\?)/.test(id)) {
    return null;
  }

  if (
    id.includes('/node_modules/react/') ||
    id.includes('/node_modules/react-dom/') ||
    id.includes('/node_modules/react-router-dom/')
  ) {
    return 'react-vendor';
  }

  if (
    id.includes('/node_modules/xterm/') ||
    id.includes('/node_modules/@xterm/')
  ) {
    return 'terminal-vendor';
  }

  if (
    id.includes('/node_modules/react-markdown/') ||
    id.includes('/node_modules/remark-') ||
    id.includes('/node_modules/rehype-') ||
    id.includes('/node_modules/micromark') ||
    id.includes('/node_modules/unified/') ||
    id.includes('/node_modules/katex/')
  ) {
    return 'markdown-vendor';
  }

  if (
    id.includes('/node_modules/react-syntax-highlighter/') ||
    id.includes('/node_modules/refractor/') ||
    id.includes('/node_modules/prismjs/')
  ) {
    return 'syntax-vendor';
  }

  if (
    id.includes('/node_modules/@xyflow/') ||
    id.includes('/node_modules/d3-')
  ) {
    return 'graph-vendor';
  }

  if (
    id.includes('/node_modules/@radix-ui/') ||
    id.includes('/node_modules/lucide-react/')
  ) {
    return 'ui-vendor';
  }

  return null;
}

export default defineConfig(({ mode }) => {
  if (process.env.VITEST || mode === 'test') {
    process.env.NODE_ENV = 'test';
  }

  const env = loadEnv(mode, __dirname, 'VITE_');
  const staticWeb = mode === 'static';
  const runtimeRelease = process.env.POCKYMOE_RUNTIME_RELEASE === '1';
  const apiProxyTarget = process.env.VITE_API_PROXY_TARGET ?? 'http://127.0.0.1:8787';
  const wsProxyTarget = process.env.VITE_WS_PROXY_TARGET ?? 'ws://127.0.0.1:8787';
  const threadUiRoot = path.resolve(__dirname, '../../pockymoe-thread-ui');
  // One lucide-react copy for the app and the shared UI. Use its ES module
  // build: the CommonJS entry cannot be tree-shaken and ships every icon.
  const lucideReactPackage = require.resolve('lucide-react/package.json', { paths: [__dirname] });
  const lucideReactEntry = path.join(
    path.dirname(lucideReactPackage),
    (require(lucideReactPackage) as { module: string }).module,
  );
  const threeDmolEntry = require.resolve('3dmol', { paths: [__dirname] });
  const threeDmolSource = require.resolve('3dmol/build/3Dmol-min.js', {
    paths: [__dirname],
  });

  return {
    base: staticWeb ? '/' : './',
    worker: {
      format: 'es',
      rollupOptions: { output: {
        entryFileNames: (chunk: { name: string }) => chunk.name === 'relayServiceWorker'
          ? 'relayServiceWorker.js' : 'assets/[name]-[hash].js',
      } },
    },
    // Portable release assets must not inherit a hosted deployment's .env or CI origin.
    define: {
      ...(staticWeb ? { 'import.meta.env.VITE_POCKYMOE_STATIC_WEB': JSON.stringify('true') } : {}),
      ...(runtimeRelease ? { 'import.meta.env.VITE_POCKYMOE_RELAY_ORIGIN': JSON.stringify('') } : {}),
    },
    plugins: [
      {
        name: 'runtime-web-base',
        transformIndexHtml: {
          order: 'post',
          handler(html, context) {
            return staticWeb ? html.replace('<base href="/" data-pockymoe-base />', '') : context.bundle
              ? html.replace('<base href="/" data-pockymoe-base />', '<base href="./" data-pockymoe-base />')
              : html;
          },
        },
      },
      {
        // The entry decides what to open and then imports the app. Without
        // these hints the browser learns about the app's chunks (megabytes)
        // only after it has downloaded and run the entry: two round trips in
        // a row on a cold load. They are fetched, not run, until imported.
        name: 'preload-app-chunks',
        apply: 'build',
        transformIndexHtml: {
          order: 'post',
          handler(html, context) {
            type Chunk = { type: string; name?: string; fileName: string; imports?: string[]; facadeModuleId?: string | null; viteMetadata?: { importedCss?: Set<string> } };
            const chunks = (Object.values(context.bundle ?? {}) as Chunk[]).filter(item => item.type === 'chunk');
            const app = chunks.find(chunk => chunk.name === 'renderApp' || chunk.facadeModuleId?.replace(/\\/g, '/').endsWith('/src/renderApp.tsx'));
            if (!app) return html;
            const files = [app.fileName, ...(app.imports ?? [])].filter(file => !html.includes(file));
            const css = [...(app.viteMetadata?.importedCss ?? [])];
            // The same prefix as the entry's own tag: absolute on the static
            // site, relative to <base> in a release.
            const prefix = /<script[^>]*\ssrc="([^"]*?)assets\//.exec(html)?.[1] ?? './';
            const links = [
              ...files.map(file => `<link rel="modulepreload" crossorigin href="${prefix}${file}">`),
              ...css.map(file => `<link rel="preload" as="style" crossorigin href="${prefix}${file}">`),
            ].join('\n    ');
            return html.replace('</head>', `  ${links}\n  </head>`);
          },
        },
      },
      ...(staticWeb ? [staticHosting(
        env.VITE_POCKYMOE_RELAY_ORIGIN ?? process.env.VITE_POCKYMOE_RELAY_ORIGIN ?? '',
        process.env.POCKYMOE_WEB_DOMAIN ?? '',
        process.env.POCKYMOE_PORT_PREVIEW_BASE_URL ?? '',
      )] : []),
      react(),
      tailwindcss(),
      themePacksPlugin({ themesDir: path.resolve(__dirname, '../../themes') }),
      {
        name: 'copy-3dmol-runtime',
        apply: 'build',
        writeBundle(options) {
          const outputDir =
            typeof options.dir === 'string'
              ? options.dir
              : path.resolve(__dirname, 'dist');
          const vendorDir = path.join(outputDir, 'vendor');
          mkdirSync(vendorDir, { recursive: true });
          copyFileSync(threeDmolSource, path.join(vendorDir, '3Dmol-min.js'));
          if (staticWeb) {
            copyFileSync(path.resolve(__dirname, '../../scripts/setup.sh'), path.join(outputDir, 'setup.sh'));
            copyFileSync(path.resolve(__dirname, '../../scripts/setup.ps1'), path.join(outputDir, 'setup.ps1'));
          }
        },
      },
    ],
    resolve: {
      alias: {
        '3dmol': threeDmolEntry,
        'lucide-react': lucideReactEntry,
      },
    },
    optimizeDeps: {
      include: [
        'xterm',
        '@xterm/addon-fit',
        '@pockymoe/thread-ui',
        'use-sync-external-store/shim/with-selector',
      ],
    },
    server: {
      host: '0.0.0.0',
      allowedHosts: [
        'fonshs-macbook-pro.tailaf4fa.ts.net',
        ...(process.env.POCKYMOE_DEV_ALLOWED_HOSTS ?? '').split(',').map(host => host.trim()).filter(Boolean),
      ],
      fs: {
        allow: [
          path.resolve(__dirname, '../..'),
          threadUiRoot,
        ]
      },
      proxy: {
        '/api': apiProxyTarget,
        '/healthz': apiProxyTarget,
        '/ws': {
          target: wsProxyTarget,
          ws: true
        }
      }
    },
    preview: {
      host: '0.0.0.0'
    },
    test: {
      environment: 'jsdom',
      // Browser suites use Playwright's explicit config and project selection.
      exclude: [...configDefaults.exclude, 'e2e/**'],
      setupFiles: './src/test/setup.ts',
      // Many suites drive whole panels through jsdom. On a 4-vCPU CI runner
      // running four test workers they take 2-4x their idle time, and the
      // 5 s default failed tests that pass in 1-2 s idle. A real hang still
      // fails, just later.
      testTimeout: 20_000,
      hookTimeout: 20_000,
      // In CI only, a failed test runs once more (as nextest does for Rust);
      // one that then passes is listed by the flaky reporter as a warning
      // annotation and in the job summary so it gets fixed, not ignored.
      retry: process.env.CI ? 1 : 0,
      reporters: process.env.GITHUB_ACTIONS === 'true'
        ? ['default', 'github-actions', './src/test/flakyReporter.ts']
        : ['default'],
      server: {
        deps: {
          inline: [
            '@pockymoe/thread-ui',
            '@pockymoe/plugin-runtime',
            '@pockymoe/plugin-terminal',
          ],
        },
      },
      env: {
        NODE_ENV: 'test',
      },
    },
    build: {
      chunkSizeWarningLimit: 550,
      rollupOptions: {
        ...(process.env.POCKYMOE_STATUS_AUDIT === '1' ? { input: {
          app: path.resolve(__dirname, 'index.html'),
          status: path.resolve(__dirname, 'e2e/fixtures/built-status.html'),
        } } : {}),
        output: {
          // The shared UI is left to the default chunking so its lazy imports
          // (Monaco editor and diff, workspace panel, graph view, xterm, mermaid)
          // stay separate chunks instead of joining the first-paint bundle.
          manualChunks(id) {
            return packageChunk(id);
          },
        },
      },
    },
  };
});
