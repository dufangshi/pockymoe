// Before the app's modules: fixes the theme pack's place in the cascade.
import '../lib/themePacks/anchor';
import { I18nProvider, initializeI18n } from '@pockymoe/thread-ui/i18n';
import { StrictMode, useCallback, useMemo, useState } from 'react';
import ReactDOM from 'react-dom/client';
import '../index.css';
import { GitGraph } from '../components/git/GitGraph';
import type { GitGraphCommit, GitGraphQuery, GitGraphResponse } from '../lib/gitApi';
import { THEME_PRESET_KEY, initializeThemePacks } from '../lib/themePacks';
import { gitGraphPreviewScenarios as scenarios } from './gitGraphFixtures';

/** Dev-only preview for GitGraph:
    /git-graph-preview.html?scenario=agents&theme=classic&mode=light&lang=zh-CN&width=600
    Supports live lab API:
    /git-graph-preview.html?live=1&api=http://127.0.0.1:18972&thread=<id>&theme=terminal&mode=dark
    Add chrome=0 to hide preview controls for clean screenshots. */
const query = new URLSearchParams(location.search);
const scenario = scenarios.find(entry => entry.id === query.get('scenario')) ?? scenarios[0]!;
const theme = query.get('theme') ?? 'classic';
const mode = query.get('mode') === 'dark' ? 'dark' : 'light';
const language = query.get('lang') ?? 'zh-CN';
const widthParam = query.get('width') ?? '600';
const liveMode = query.get('live') === '1';
const apiBase = query.get('api') ?? '';
const liveThreadId = query.get('thread') ?? scenario.threadId;
const liveWorkingCopyId = query.get('workingCopyId') ?? undefined;
const hideChrome = query.get('chrome') === '0';

localStorage.setItem(THEME_PRESET_KEY, theme);
localStorage.setItem('remote-codex.locale', language);
const root = document.documentElement;
root.classList.toggle('dark', mode === 'dark');
root.dataset.themeEffective = mode;
root.dataset.themeMode = mode;

// eslint-disable-next-line react-refresh/only-export-components
function Preview() {
  const [selected, setSelected] = useState<GitGraphCommit | null>(null);
  const [openedChangesWc, setOpenedChangesWc] = useState<string | null>(null);
  const [timingMs, setTimingMs] = useState<number | null>(null);

  const loadGraph = useCallback(async (params: GitGraphQuery, signal?: AbortSignal): Promise<GitGraphResponse> => {
    const t0 = performance.now();
    if (liveMode) {
      const sp = new URLSearchParams();
      if (params.workingCopyId) sp.set('workingCopyId', params.workingCopyId);
      if (params.refs) sp.set('refs', params.refs);
      if (params.remotes !== undefined) sp.set('remotes', params.remotes ? '1' : '0');
      if (params.limit !== undefined) sp.set('limit', String(params.limit));
      if (params.cursor) sp.set('cursor', params.cursor);
      const prefix = apiBase ? apiBase.replace(/\/+$/, '') : '';
      const url = `${prefix}/api/threads/${encodeURIComponent(liveThreadId)}/git/graph?${sp}`;
      const res = await fetch(url, { cache: 'no-store', ...(signal ? { signal } : {}) });
      if (!res.ok) throw new Error(`HTTP ${res.status}: ${await res.text()}`);
      const data = (await res.json()) as GitGraphResponse;
      setTimingMs(Math.round((performance.now() - t0) * 10) / 10);
      return data;
    }
    const data = scenario.load(params);
    setTimingMs(Math.round((performance.now() - t0) * 10) / 10);
    return data;
  }, []);

  const dockWidth = useMemo(() => {
    if (widthParam === 'phone' || widthParam === 'full') return '100%';
    const parsed = Number.parseInt(widthParam, 10);
    return Number.isFinite(parsed) && parsed >= 320 ? `${parsed}px` : '600px';
  }, []);

  const link = (patch: Record<string, string>) => {
    const next = new URLSearchParams(location.search);
    Object.entries(patch).forEach(([key, value]) => next.set(key, value));
    return `?${next}`;
  };

  return (
    <div
      className={`thread-ui-shell ${mode === 'dark' ? 'thread-ui-theme-dark dark' : ''}`}
      data-theme-effective={mode}
      data-theme-mode={mode}
      style={{
        minHeight: '100dvh',
        display: 'flex',
        flexDirection: 'column',
        alignItems: widthParam === 'phone' || widthParam === 'full' ? 'stretch' : 'center',
        background: 'var(--theme-bg)',
        color: 'var(--theme-fg)',
        padding: hideChrome ? (widthParam === 'phone' ? 0 : 16) : 12,
        gap: 10,
      }}
    >
      {!hideChrome && (
        <nav style={{ display: 'flex', flexWrap: 'wrap', gap: 8, fontSize: 12, alignItems: 'center' }}>
          {scenarios.map(entry => (
            <a key={entry.id} href={link({ scenario: entry.id, live: '0' })} style={{ fontWeight: !liveMode && entry === scenario ? 700 : 400, textDecoration: 'underline' }}>
              {entry.id}
            </a>
          ))}
          <span>·</span>
          {['classic', 'plum-pocket', 'terminal'].map(id => (
            <a key={id} href={link({ theme: id })} style={{ fontWeight: id === theme ? 700 : 400, textDecoration: 'underline' }}>
              {id}
            </a>
          ))}
          <span>·</span>
          {['light', 'dark'].map(id => (
            <a key={id} href={link({ mode: id })} style={{ fontWeight: id === mode ? 700 : 400, textDecoration: 'underline' }}>
              {id}
            </a>
          ))}
          <span>·</span>
          {['600', '420', 'phone'].map(w => (
            <a key={w} href={link({ width: w })} style={{ fontWeight: w === widthParam ? 700 : 400, textDecoration: 'underline' }}>
              {w === 'phone' ? 'phone' : `${w}px`}
            </a>
          ))}
          <span>·</span>
          {['zh-CN', 'en'].map(id => (
            <a key={id} href={link({ lang: id })} style={{ fontWeight: id === language ? 700 : 400, textDecoration: 'underline' }}>
              {id}
            </a>
          ))}
          {timingMs !== null && <span data-testid="graph-api-ms">({timingMs} ms)</span>}
        </nav>
      )}
      <div
        data-preview-dock=""
        style={{
          width: dockWidth,
          maxWidth: '100%',
          height: widthParam === 'phone' ? '100dvh' : 'min(680px, calc(100dvh - 56px))',
          display: 'flex',
          flexDirection: 'column',
          border: widthParam === 'phone' ? 'none' : '1px solid var(--theme-border)',
          borderRadius: widthParam === 'phone' ? 0 : 'calc(var(--git-graph-radius, 8px) + 2px)',
          overflow: 'hidden',
          background: 'var(--theme-panel)',
        }}
      >
        <GitGraph
          threadId={liveThreadId}
          workingCopyId={liveWorkingCopyId}
          selectedOid={selected?.oid}
          onSelectCommit={commit => { setSelected(commit); setOpenedChangesWc(null); }}
          onOpenChanges={wcId => { setOpenedChangesWc(wcId); setSelected(null); }}
          loadGraph={loadGraph}
        />
        {!hideChrome && (selected || openedChangesWc) && (
          <div style={{ padding: '6px 12px', borderTop: '1px solid var(--theme-border)', fontSize: 12, color: 'var(--theme-fg-muted)' }}>
            {selected ? `Selected commit: ${selected.oid.slice(0, 7)} — ${selected.subject}` : `Opened Changes for working copy: ${openedChangesWc}`}
          </div>
        )}
      </div>
    </div>
  );
}

initializeI18n();
void initializeThemePacks({ timeoutMs: 1500 }).finally(() => {
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <I18nProvider>
        <Preview />
      </I18nProvider>
    </StrictMode>,
  );
});
