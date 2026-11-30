import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { ExternalLink, X } from 'lucide-react';
import { ErrorMark, StatusMark, navigationStatusLabel, TokenUsageCost, useModalFocus } from '@pockymoe/thread-ui';
import { useDesktopSelector, useDesktopStore } from './data';
import { useDesktopSurface } from './context';
import { formatRunTime } from './duration';
import { resolveRequest } from './integration';
import { useOpeningThreadKey } from '../lib/openingThread';
import { workbenchThreadStatus } from '../pages/useWorkbenchNavigation';

export function QuickLook({ threadKey, onClose, onOpen }: { threadKey: string; onClose(): void; onOpen(key: string, newWindow?: boolean): void }) {
  useI18n();
  const store = useDesktopStore();
  const surface = useDesktopSurface();
  const openingKey = useOpeningThreadKey();
  const thread = useDesktopSelector(index => index.threads.find(thread => thread.key === threadKey));
  const activity = useDesktopSelector(index => thread ? index.activity[thread.deviceId]?.threads.find(item => item.threadId === thread.id) : undefined);
  const dialog = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: 24, top: 72 });
  const [error, setError] = useState(''); const [busy, setBusy] = useState(false);
  useModalFocus(dialog, true, onClose, '[data-quicklook-close]');
  const deviceId = thread?.deviceId, threadId = thread?.id;
  useEffect(() => {
    if (!deviceId || !threadId) return;
    let alive = true;
    void store.loadDetail(deviceId, threadId).catch(error => { if (alive) setError(error instanceof Error ? error.message : String(error)); });
    return () => { alive = false; };
  }, [store, deviceId, threadId]);
  useEffect(() => {
    let frame = 0;
    let disposed = false;
    const follow = () => {
      const anchor = document.querySelector<HTMLElement>(`[data-map-id="thread:${CSS.escape(threadKey)}"]`);
      const rect = anchor?.getBoundingClientRect();
      if (!rect || rect.bottom <= 0 || rect.top >= innerHeight || rect.right <= 0 || rect.left >= innerWidth) { onClose(); return; }
      const width = dialog.current?.offsetWidth ?? 420, height = dialog.current?.offsetHeight ?? 480;
      const left = rect.right + width + 12 < innerWidth ? rect.right + 12 : rect.left - width - 12 >= 12 ? rect.left - width - 12 : Math.max(12, Math.min(rect.right - width - 12, innerWidth - width - 12));
      const top = Math.max(12, Math.min(rect.top, innerHeight - height - 12));
      setPosition(old => old.left === left && old.top === top ? old : { left, top });
    };
    const schedule = () => { if (disposed) return; cancelAnimationFrame(frame); frame = requestAnimationFrame(follow); };
    const map = document.querySelector('.desktop-map-scene .thread-map');
    const resize = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule);
    if (map) resize?.observe(map);
    if (dialog.current) resize?.observe(dialog.current);
    // Map layout changes move the anchor without necessarily resizing it.
    const geometryChanged = () => {
      schedule();
      // A map FLIP animation changes the visual bounds without resizing the
      // tile. Reposition again at its finite end, without an idle frame loop.
      for (const animation of map?.getAnimations?.({ subtree: true }) ?? []) {
        if (animation.effect?.getTiming().iterations !== Infinity) void animation.finished.then(schedule, () => undefined);
      }
    };
    const mutations = new MutationObserver(geometryChanged);
    if (map) mutations.observe(map, { subtree: true, childList: true, attributes: true, attributeFilter: ['style', 'class'] });
    window.addEventListener('resize', schedule);
    window.addEventListener('scroll', schedule, true);
    window.visualViewport?.addEventListener('resize', schedule);
    window.visualViewport?.addEventListener('scroll', schedule);
    schedule();
    return () => {
      disposed = true;
      cancelAnimationFrame(frame); resize?.disconnect(); mutations.disconnect();
      window.removeEventListener('resize', schedule);
      window.removeEventListener('scroll', schedule, true);
      window.visualViewport?.removeEventListener('resize', schedule);
      window.visualViewport?.removeEventListener('scroll', schedule);
    };
  }, [threadKey, onClose]);
  if (!thread) return null;
  const opening = openingKey === thread.key;
  const state = thread.requests.length ? 'waiting' : workbenchThreadStatus(thread, thread.lastViewedAt ?? thread.firstIndexedCompletedAt);
  const decide = async (decision: 'approve' | 'deny') => {
    const request = thread.requests[0]; if (!request) return;
    setBusy(true); setError('');
    try { await resolveRequest(thread.deviceId, thread.id, request.id, decision, { store }); }
    catch (error) { setError(error instanceof Error ? error.message : String(error)); }
    finally { setBusy(false); }
  };
  const bars = activity?.hourlyMs ?? Array.from({ length: 24 }, () => 0);
  return createPortal(<div className="desktop-quicklook-layer" onPointerDown={event => { if (event.target === event.currentTarget) onClose(); }}>
    <div ref={dialog} role="dialog" aria-modal="true" aria-label={translate('desktopShell.quickLookLabel', { title: thread.title })} tabIndex={-1} className="thread-ui-shell thread-graph-dialog desktop-quicklook" data-theme-effective={document.documentElement.dataset.themeEffective} style={position}>
      <header><StatusMark status={state} /><h2>{thread.title}</h2><button data-quicklook-close className="thread-icon-button" aria-label={translate('desktopShell.closeDetails')} onClick={onClose}><X data-icon="close" size={16} /></button></header>
      <div className="desktop-quicklook-body">
        {thread.requests[0] ? <section className="desktop-quicklook-request"><h3>{thread.requests[0].kind === 'approval' ? translate('desktopShell.waitingApproval') : translate('desktopShell.waitingInput')}</h3><p>{thread.requests[0].summary}</p>{thread.requests[0].kind === 'approval' ? <div className="desktop-decision-buttons"><button className="relay-button-primary" disabled={busy} onClick={() => { void decide('approve'); }}>{busy ? translate('desktopShell.processing') : translate('desktopShell.approve')}</button><button className="relay-button-secondary" disabled={busy} onClick={() => { void decide('deny'); }}>{translate('desktopShell.deny')}</button></div> : <button className="relay-button-secondary" onClick={() => onOpen(thread.key)}>{translate('desktopShell.openToAnswer')}</button>}</section> : null}
        <section><h3>{translate('desktopShell.latestPrompt')}</h3><p>{activity?.lastPrompt || translate('desktopShell.noActivitySummary')}</p></section>
        <dl><div><dt>{translate('desktopShell.model')}</dt><dd>{thread.model || '—'}</dd></div><div><dt>{translate('desktopShell.turns')}</dt><dd>{activity ? formatNumber(activity.turns) : '—'}</dd></div><div><dt>{translate('desktopShell.totalRuntime')}</dt><dd>{activity ? formatRunTime(activity.totalMs) : '—'}</dd></div><div><dt>{translate('desktopShell.currentStatus')}</dt><dd>{navigationStatusLabel(state)}</dd></div></dl>
        <section><h3>{translate('desktopShell.last24Hours')}</h3><svg className="desktop-quicklook-bars" role="img" aria-label={translate('desktopShell.hourlyRuntime')} viewBox="0 0 336 48">{bars.map((ms, i) => { const height = Math.max(1, Math.min(40, ms / 3600000 * 40)); return <rect key={i} x={i * 14} y={44 - height} width={10} height={height}><title>{translate('desktopShell.hourRuntime', { hours: formatNumber(24 - i), duration: formatRunTime(ms) })}</title></rect>; })}</svg></section>
        <TokenUsageCost usage={activity?.tokenUsage ?? null} price={activity?.priceEstimate ?? null} {...(activity?.pricePartial ? { detailsNote: translate('desktopShell.partialPrices') } : {})} />
        {error ? <ErrorMark message={error} onRetry={() => { setError(''); void store.loadDetail(thread.deviceId, thread.id, true).catch(error => setError(String(error))); }} /> : null}
      </div>
      <footer><button className="relay-button-primary" disabled={opening} aria-busy={opening || undefined} onClick={() => onOpen(thread.key)}>{opening ? <><span className="thread-opening-ring" aria-hidden="true" />{translate('workbench.openingThread')}</> : translate('desktopShell.openThread')}</button><button className="relay-button-secondary" disabled={!surface?.multiWindow} onClick={() => onOpen(thread.key, true)}><ExternalLink size={13} data-icon="open" />{translate('desktopShell.openNewWindow')}</button>{!surface?.multiWindow ? <ErrorMark kind="unavailable" message={translate('desktopShell.multiWindowUnavailable')} /> : null}</footer>
    </div>
  </div>, document.body);
}
