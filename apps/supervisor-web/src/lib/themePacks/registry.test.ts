import { THEME_AGENT_KEY_PATTERN } from '@pockymoe/thread-ui';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { ThemePackError } from './errors';
import { AGENT_KEY_PATTERN, validateManifest } from './manifest';
import { readThemePackArchive, validatePackFiles, writeThemePackArchive } from './pack';
import {
  BASE_THEME_ID,
  DEFAULT_THEME_ID,
  THEME_PRESET_KEY,
  applyTheme,
  configureThemeRegistryForTests,
  effectiveColorMode,
  exportThemePack,
  getThemeRegistryState,
  importThemePack,
  pinTheme,
  readStoredThemeId,
  removeThemePack,
  selectTheme,
  themeChromeColor,
  themeFixedMode,
} from './registry';
import { memoryThemePackStorage } from './storage';
import { testManifest, testPackFiles } from './testPack';
import type { BuiltinThemePack } from './types';
import { writeZip } from './zip';

const BUILTIN_CSS = ':root[data-theme-preset="builtin-demo"] { --theme-accent-solid: #abcdef; }';
const builtinFiles = testPackFiles({ manifest: testManifest({ id: 'builtin-demo' }) });
const builtin: BuiltinThemePack = {
  id: 'builtin-demo',
  hash: 'abc123',
  manifest: validateManifest(testManifest({ id: 'builtin-demo', features: ['transcript.agentByline'] })),
  files: builtinFiles.map(([name]) => name),
  base: '/themes/builtin-demo/',
  css: '/themes/builtin-demo.css?v=abc123',
};

const html = document.documentElement;
const packStyle = () => document.querySelector<HTMLStyleElement>('style[data-theme-pack]');

async function packFile(manifest = testManifest()) {
  const bytes = await writeZip(testPackFiles({ manifest }).map(([name, data]) => ({ name, bytes: data })));
  return new Blob([bytes as BlobPart], { type: 'application/zip' });
}

function blobBytes(blob: Blob) {
  return new Promise<Uint8Array>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(new Uint8Array(reader.result as ArrayBuffer));
    reader.onerror = () => reject(reader.error);
    reader.readAsArrayBuffer(blob);
  });
}

function serve(routes: Record<string, { body: string | Uint8Array; type: string }>) {
  const fetch = vi.fn(async (url: string) => {
    const route = routes[url];
    if (!route) return new Response('missing', { status: 404 });
    return new Response(route.body as BodyInit, { headers: { 'content-type': route.type } });
  });
  vi.stubGlobal('fetch', fetch);
  return fetch;
}

beforeEach(async () => {
  localStorage.clear();
  delete html.dataset.themePreset;
  delete html.dataset.themeFeatures;
  delete html.dataset.themeEffective;
  html.style.colorScheme = '';
  packStyle()?.remove();
  vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  await configureThemeRegistryForTests({ storage: memoryThemePackStorage(), builtins: [builtin] });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('theme registry', () => {
  it('lists the built-in packs, and not the base styles', () => {
    expect(getThemeRegistryState().entries.map((entry) => [entry.id, entry.source])).toEqual([
      ['builtin-demo', 'builtin'],
    ]);
  });

  it('applies a built-in pack: stylesheet, preset, feature flags and chrome color', async () => {
    serve({ [builtin.css]: { body: BUILTIN_CSS, type: 'text/css; charset=utf-8' } });
    await selectTheme('builtin-demo');
    expect(localStorage.getItem(THEME_PRESET_KEY)).toBe('builtin-demo');
    expect(packStyle()?.textContent).toBe(BUILTIN_CSS);
    expect(packStyle()?.dataset.themePack).toBe('builtin-demo');
    expect(html.dataset.themePreset).toBe('builtin-demo');
    expect(html.dataset.themeFeatures).toBe('transcript.agentByline');
    expect(getThemeRegistryState()).toMatchObject({ selected: 'builtin-demo', applied: 'builtin-demo' });
    expect(themeChromeColor('light')).toBe('#112233');

    await applyTheme(BASE_THEME_ID);
    expect(packStyle()?.textContent).toBe('');
    expect(html.dataset.themePreset).toBe('classic');
    expect(html.dataset.themeFeatures).toBe('');
    expect(themeChromeColor('dark')).toBe('#171713');
  });

  it('pins the base for one screen without changing the choice, and puts the choice back', async () => {
    serve({ [builtin.css]: { body: BUILTIN_CSS, type: 'text/css; charset=utf-8' } });
    await selectTheme('builtin-demo');
    const release = pinTheme(BASE_THEME_ID);
    // The base applies at once, before the next paint.
    expect(html.dataset.themePreset).toBe('classic');
    expect(packStyle()?.textContent).toBe('');
    expect(html.dataset.themeFeatures).toBe('');
    expect(getThemeRegistryState()).toMatchObject({ selected: 'builtin-demo', applied: 'classic', fixedMode: null });
    expect(localStorage.getItem(THEME_PRESET_KEY)).toBe('builtin-demo');
    // Another tab choosing a pack while the pin holds does not show through.
    await applyTheme('builtin-demo');
    expect(html.dataset.themePreset).toBe('classic');
    release();
    await vi.waitFor(() => expect(html.dataset.themePreset).toBe('builtin-demo'));
    expect(packStyle()?.textContent).toBe(BUILTIN_CSS);
    // Releasing twice changes nothing.
    release();
    expect(html.dataset.themePreset).toBe('builtin-demo');
  });

  it('starts with the default theme, also for a browser that had chosen Classic', async () => {
    expect(DEFAULT_THEME_ID).toBe('studio');
    expect(readStoredThemeId()).toBe(DEFAULT_THEME_ID);
    localStorage.setItem(THEME_PRESET_KEY, 'classic');
    expect(readStoredThemeId()).toBe(DEFAULT_THEME_ID);
  });

  it('gives an archived or removed theme way to the default, and brings it back once imported', async () => {
    const studio: BuiltinThemePack = { ...builtin, id: DEFAULT_THEME_ID, css: '/themes/studio.css?v=1', manifest: validateManifest(testManifest({ id: DEFAULT_THEME_ID })) };
    localStorage.setItem(THEME_PRESET_KEY, 'test-pack');
    await configureThemeRegistryForTests({ storage: memoryThemePackStorage(), builtins: [studio, builtin] });
    serve({ [studio.css]: { body: ':root { --x: 1; }', type: 'text/css' } });
    await applyTheme('test-pack');
    expect(html.dataset.themePreset).toBe(DEFAULT_THEME_ID);
    expect(localStorage.getItem(THEME_PRESET_KEY)).toBe('test-pack');
    await importThemePack(await packFile());
    expect(html.dataset.themePreset).toBe('test-pack');
  });

  it('falls back to the base when the default cannot be loaded either', async () => {
    await applyTheme('nowhere');
    expect(html.dataset.themePreset).toBe('classic');
    // The SPA fallback answers a missing file with index.html.
    serve({ [builtin.css]: { body: '<!doctype html>', type: 'text/html; charset=utf-8' } });
    await applyTheme('builtin-demo');
    expect(html.dataset.themePreset).toBe('classic');
    expect(getThemeRegistryState().applied).toBe('classic');
  });

  it('imports, applies with local asset URLs, exports and removes a pack', async () => {
    const manifest = await importThemePack(await packFile());
    expect(manifest.id).toBe('test-pack');
    expect(getThemeRegistryState().entries.at(-1)).toMatchObject({ id: 'test-pack', source: 'imported' });

    await selectTheme('test-pack');
    const css = packStyle()!.textContent!;
    expect(html.dataset.themePreset).toBe('test-pack');
    expect(html.dataset.themeFeatures).toBe('composer.richMenus future.flag');
    expect(css).toContain(':root[data-theme-preset="test-pack"] .brand');
    expect(css).toMatch(/url\("blob:[^"]+"\) center \/ cover/);
    // Fonts are data: URLs: the relay's CSP allows fonts from data: but not blob:.
    expect(css).toContain('src: url("data:font/woff2;base64,');
    expect(css).not.toContain('asset:');

    const exported = await exportThemePack('test-pack');
    expect(exported.fileName).toBe('test-pack.pockytheme');
    const roundTrip = await readThemePackArchive(await blobBytes(exported.blob));
    expect(roundTrip.manifest).toEqual(manifest);

    await removeThemePack('test-pack');
    expect(getThemeRegistryState().entries.some((entry) => entry.id === 'test-pack')).toBe(false);
    expect(html.dataset.themePreset).toBe('classic');
    expect(localStorage.getItem(THEME_PRESET_KEY)).toBe(DEFAULT_THEME_ID);
  });

  it('replaces an imported pack with the same id and re-applies it', async () => {
    await importThemePack(await packFile());
    await selectTheme('test-pack');
    await importThemePack(await packFile(testManifest({ version: '1.1.0', features: [] })));
    expect(getThemeRegistryState().entries.filter((entry) => entry.id === 'test-pack')).toHaveLength(1);
    expect(getThemeRegistryState().entries.at(-1)!.manifest.version).toBe('1.1.0');
    expect(html.dataset.themeFeatures).toBe('');
  });

  it('fixes the color mode while a single-mode pack is applied and keeps the preference otherwise', async () => {
    expect(themeFixedMode(validateManifest(testManifest()))).toBeNull();
    expect(themeFixedMode(validateManifest(testManifest({ modes: ['dark'] })))).toBe('dark');
    // The app is dark; the pack only has a light mode.
    html.dataset.themeEffective = 'dark';
    await importThemePack(await packFile(testManifest({ modes: ['light'], chrome: { light: '#fdf2f6' } })));
    await selectTheme('test-pack');
    expect(getThemeRegistryState().fixedMode).toBe('light');
    expect(effectiveColorMode('dark')).toBe('light');
    // Set with the stylesheet, before the app re-renders.
    expect(html.dataset.themeEffective).toBe('light');
    expect(html.style.colorScheme).toBe('light');
    expect(themeChromeColor(effectiveColorMode('dark'))).toBe('#fdf2f6');

    await applyTheme(BASE_THEME_ID);
    expect(getThemeRegistryState().fixedMode).toBeNull();
    expect(effectiveColorMode('dark')).toBe('dark');
    expect(themeChromeColor(effectiveColorMode('dark'))).toBe('#171713');

    // Re-importing the applied pack with both modes releases the fixed mode.
    await selectTheme('test-pack');
    await importThemePack(await packFile(testManifest({ modes: ['light', 'dark'] })));
    expect(getThemeRegistryState().fixedMode).toBeNull();
    expect(effectiveColorMode('dark')).toBe('dark');
  });

  it('refuses to import over a built-in pack or the base and never removes them', async () => {
    await expect(importThemePack(await packFile(testManifest({ id: 'builtin-demo' })))).rejects.toMatchObject({ code: 'reserved' });
    await expect(importThemePack(await packFile(testManifest({ id: 'classic' })))).rejects.toBeInstanceOf(ThemePackError);
    await expect(removeThemePack('builtin-demo')).rejects.toThrow(/not an imported theme/);
    await expect(removeThemePack(BASE_THEME_ID)).rejects.toThrow(/not an imported theme/);
  });

  it('rejects a pack whose CSS reaches the network and stores nothing', async () => {
    const bytes = await writeThemePackArchive(validatePackFiles(testPackFiles({ css: ':theme { background: url(https://evil.example/x.png); }' })));
    await expect(importThemePack(new Blob([bytes as BlobPart]))).rejects.toMatchObject({ code: 'css' });
    expect(getThemeRegistryState().entries.some((entry) => entry.id === 'test-pack')).toBe(false);
  });

  it('exports a built-in pack from its published files', async () => {
    const routes = Object.fromEntries(builtinFiles.map(([name, body]) => [`${builtin.base}${name}?v=${builtin.hash}`, { body, type: 'application/octet-stream' }]));
    serve(routes);
    const exported = await exportThemePack('builtin-demo');
    const pack = await readThemePackArchive(await blobBytes(exported.blob));
    expect(pack.manifest.id).toBe('builtin-demo');
    expect([...pack.files.keys()].sort()).toEqual(builtin.files.slice().sort());
  });

  it('shares the agent key format with the shared UI', () => {
    expect(AGENT_KEY_PATTERN.source).toBe(THEME_AGENT_KEY_PATTERN.source);
  });
});
