import { getLocale } from '@pockymoe/thread-ui/i18n';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { confirmAsync, ErrorMark } from '@pockymoe/thread-ui';
import { useEffect, useState } from 'react';
import type { ThreadExportTurnOptionDto } from '@pockymoe/shared';
import { Copy, Link2, Trash2, Check, ImageOff, Images } from 'lucide-react';
import { request, fetchThreadDetail, fetchThreadExportTurns } from '../lib/api';
import { createPublicLinkKey, decryptPublicSnapshot, encryptPublicImages, encryptPublicSnapshot, rememberPublicLinkKey, forgetPublicLinkKey, publicLinkUrl, type PublicLinkEnvelope } from '../lib/publicLinkCrypto';
import { copyWorkspaceImages, loadExportSnapshotReport } from '../lib/transcriptExport';
import { transcriptImagePaths } from '../lib/transcriptImages';
interface SnapshotLink {
  id: string;
  createdAt: string;
  turnCount?: number | null;
  version?: number;
  publicationToken?: string | null;
  live?: boolean;
}
export function ThreadPublicLinks({
  deviceId,
  threadId,
}: {
  deviceId: string;
  threadId: string;
}) {
  useI18n();
  const [links, setLinks] = useState<SnapshotLink[]>([]);
  const [pending, setBusy] = useState(false);
  const [syncing, setSyncing] = useState('');
  const [synced, setSynced] = useState<{ id: string; count: number; omitted: number }>();
  const busy = pending || !!syncing;
  // A failure is a mark after what failed (`at`): loading the links or the
  // turns, Create, or one link's Copy/Revoke.
  const [error, setError] = useState<{ at: string; message: string } | null>(null);
  const [attempt, setAttempt] = useState({ links: 0, turns: 0 });
  const [copied, setCopied] = useState('');
  const [turns, setTurns] = useState<ThreadExportTurnOptionDto[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [scope, setScope] = useState('all');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [liveUpdates, setLiveUpdates] = useState(false);
  // Images of the last created link that could not be read and were left out.
  const [omittedImages, setOmittedImages] = useState(0);
  const path = `relay/thread-links?${new URLSearchParams({ deviceId, threadId })}`;
  useEffect(() => {
    let live = true;
    request<SnapshotLink[]>(path)
      .then((value) => {
        if (live) setLinks((current) => [...current, ...value.filter((link) => !current.some((existing) => existing.id === link.id))]);
      })
      .catch((e) => {
        if (live) setError({ at: 'links', message: e.message });
      });
    return () => {
      live = false;
    };
  }, [path, attempt.links]);
  useEffect(() => {
    let active = true;
    setLoaded(false);
    fetchThreadExportTurns(threadId).then(value => {
      if (active) { setTurns(value.turns); setSelected(new Set(value.turns.map(turn => turn.turnId))); setLoaded(true); }
    }).catch(error => { if (active) setError({ at: 'turns', message: error.message }); });
    return () => { active = false; };
  }, [threadId, attempt.turns]);
  const mark = (at: string) => error?.at === at
    ? <ErrorMark
        message={error.message}
        onRetry={at === 'links' || at === 'turns'
          ? () => { setError(null); setAttempt(value => ({ ...value, [at]: value[at] + 1 })); }
          : undefined}
      />
    : null;
  async function copy(link: SnapshotLink, at = `copy:${link.id}`) {
    try {
      const url = publicLinkUrl(link.id, link.version);
      if (!url) throw new Error();
      await navigator.clipboard.writeText(url);
      setCopied(link.id);
    } catch {
      setError({ at, message: translate("sharing.linkCreatedCopyItUsingTheCopy") });
    }
  }
  async function syncImages(link: SnapshotLink) {
    const url = publicLinkUrl(link.id, 2);
    if (!url) return;
    const fragment = new URL(url).hash;
    const key = new URLSearchParams(fragment.slice(1)).get('k');
    if (!key) return;
    setSyncing(link.id);
    setSynced(undefined);
    setError(null);
    setCopied('');
    setOmittedImages(0);
    try {
      const endpoint = `relay/public-links/${encodeURIComponent(link.id)}`;
      const envelope = await request<PublicLinkEnvelope>(endpoint, { cache: 'no-store' });
      if (envelope.version !== 2) throw new Error(translate('sharing.thisShareLinkIsUnavailableOrHas'));
      const snapshot = await decryptPublicSnapshot(envelope, fragment);
      if (!snapshot.live) throw new Error(translate('sharing.thisShareLinkIsUnavailableOrHas'));
      const { workspace } = await fetchThreadDetail(threadId, { limit: 1 });
      const paths = workspace?.absPath && transcriptImagePaths(snapshot, workspace.absPath);
      if (!workspace || !paths || !paths.size) {
        setSynced({ id: link.id, count: 0, omitted: 0 });
        return;
      }
      if (!await confirmAsync({
        title: translate('sharing.syncImages'),
        description: `${translate('sharing.syncImagesConfirm')}\n\n${[...paths.keys()].join('\n')}`,
        confirmLabel: translate('sharing.publishImages'),
        tone: 'primary',
      })) return;
      const promptBytes = Object.values(snapshot.images ?? {}).reduce((size, src) => size + Math.floor(src.slice(src.indexOf(',') + 1).replace(/=+$/, '').length * 3 / 4), 0);
      const { payload, omittedImages } = await copyWorkspaceImages(threadId, workspace.id, paths, 10 * 1024 * 1024 - promptBytes);
      const count = Object.keys(payload.images ?? {}).length;
      if (!count) throw new Error(translate('sharing.noImagesRead'));
      const encrypted = await encryptPublicImages(link.id, payload, key);
      await request(`${endpoint}/images`, { method: 'PUT', body: JSON.stringify(encrypted) });
      setSynced({ id: link.id, count, omitted: omittedImages });
    } catch (error) {
      setError({ at: `sync:${link.id}`, message: error instanceof Error ? error.message : translate('sharing.noImagesRead') });
    } finally {
      setSyncing('');
    }
  }
  async function create() {
    setBusy(true);
    setError(null);
    setOmittedImages(0);
    let publicationToken: string | undefined;
    let omitted = 0;
    try {
      const turnIds = scope === 'all' ? turns.map(turn => turn.turnId) : [...selected];
      if (!turnIds.length) throw new Error(translate("sharing.selectAtLeastOneTurn"));
      const theme = document.querySelector('.thread-ui-shell')?.getAttribute('data-theme-effective') === 'light' ? 'light' : 'dark';
      const encryptionKey = createPublicLinkKey();
      let snapshot;
      if (liveUpdates) {
        try {
          const publication = await request<{ token: string; snapshot: unknown; omittedImages?: number }>(`api/threads/${threadId}/publications`, { method: 'POST', body: JSON.stringify({ turnIds, theme, encryptionKey }) });
          publicationToken = publication.token;
          omitted = publication.omittedImages ?? 0;
          if (!publication.snapshot || (publication.snapshot as { version?: number }).version !== 2)
            throw new Error(translate("sharing.encryptedLiveLinkRequiresDeviceUpdate"));
          // The relay reads the ciphertext capability; do not forward the device
          // response as a snapshot (older devices may still return plaintext).
        } catch (error) {
          throw new Error(translate("sharing.unableToEnableLiveSharingMakeSure", { value1: error instanceof Error ? error.message : '' }));
        }
      } else {
        const { snapshot: projection, omittedImages } = await loadExportSnapshotReport(threadId, { mode: 'selected', turnIds }, false, { prose: true });
        omitted = omittedImages;
        snapshot = await encryptPublicSnapshot({ ...projection, theme }, encryptionKey);
      }
      const link = await request<SnapshotLink>('relay/thread-links', {
        method: 'POST',
        body: JSON.stringify({
          deviceId,
          threadId,
          snapshot,
          publicationToken,
        }),
      });
      rememberPublicLinkKey(link.id, encryptionKey);
      link.version = 2;
      if (publicationToken) link.publicationToken = publicationToken;
      publicationToken = undefined;
      setLinks((current) => [link, ...current]);
      setOmittedImages(omitted);
      await copy(link, 'create');
    } catch (e) {
      if (publicationToken) await request(`api/publications/${publicationToken}`, { method: 'DELETE' }).catch(() => {});
      setError({ at: 'create', message: e instanceof Error ? e.message : translate("sharing.unableToCreateLink") });
    } finally {
      setBusy(false);
    }
  }
  async function revoke(link: SnapshotLink) {
    const id = link.id;
    setBusy(true);
    setError(null);
    try {
      await request(`relay/public-links/${id}`, { method: 'DELETE' });
      forgetPublicLinkKey(id);
      setLinks((current) => current.filter((link) => link.id !== id));
      // A strict device needs the encrypted owner request to revoke its capability.
      if (link.publicationToken) await request(`api/publications/${link.publicationToken}`, { method: 'DELETE' });
    } catch (e) {
      setError({ at: `revoke:${id}`, message: e instanceof Error ? e.message : translate("sharing.unableToRevokeLink") });
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="thread-public-links space-y-4">
      <p className="thread-export-dialog-subtitle text-sm">
        {translate("sharing.anyoneWithTheLinkCanReadThe")}</p>
      <p className="thread-export-dialog-subtitle text-sm">{translate("sharing.encryptedLinkKeysStayInThisBrowser")}</p>
      <fieldset className="thread-public-link-options" disabled={busy}>
        <legend>{translate("sharing.turnsToShare")}</legend>
        <div className="thread-public-link-scope">
          <label><input type="radio" name="public-link-scope" checked={scope === 'all'} onChange={() => setScope('all')} />{translate("sharing.allCurrentTurns")} {loaded ? `(${turns.length})` : ''}</label>
          <label><input type="radio" name="public-link-scope" checked={scope === 'selected'} onChange={() => setScope('selected')} />{translate("sharing.chooseTurns")}</label>
        </div>
        {!loaded && (error?.at === 'turns'
          ? <p className="flex items-center gap-1.5">{translate("devices.unavailable")}{mark('turns')}</p>
          : <p role="status">{translate("sharing.loadingTurns")}</p>)}
        {scope === 'selected' && loaded && <div className="thread-public-link-turns" aria-label={translate("sharing.turnsToShare")}>
          <div className="thread-public-link-selection"><span>{selected.size} {translate("sharing.selected")}</span><button type="button" onClick={() => setSelected(new Set())}>{translate("sharing.clearSelection")}</button></div>
          {turns.map(turn => <label key={turn.turnId}>
            <input type="checkbox" checked={selected.has(turn.turnId)} aria-label={translate("sharing.shareTurn", { value1: turn.turnNumber })} onChange={event => setSelected(current => { const next = new Set(current); if (event.target.checked) next.add(turn.turnId); else next.delete(turn.turnId); return next; })} />
            <span><strong>{translate("sharing.turn")} {turn.turnNumber}</strong><span>{turn.userPromptPreview || translate("sharing.noPromptText")}</span></span>
          </label>)}
        </div>}
        <label className="thread-public-link-live"><input type="checkbox" checked={liveUpdates} onChange={event => setLiveUpdates(event.target.checked)} /><span><strong>{translate("sharing.keepUpdatedWithNewTurns")}</strong><span>{liveUpdates ? translate("sharing.alsoPublishesFutureTurnsAutomaticallyEvenAfter") : translate("sharing.saveAFixedSnapshotLaterMessagesWill")}</span></span></label>
      </fieldset>
      <div className="flex items-center gap-2">
        <button
          type="button"
          disabled={busy || !loaded || !(scope === 'all' ? turns.length : selected.size)}
          onClick={() => void create()}
          className="thread-public-link-create matter-dialog-primary flex items-center gap-2 rounded-lg border px-4 py-2 text-sm"
        >
          <Link2 size={17} />
          {pending ? translate("sharing.creatingLink") : translate("sharing.createCopyLink")}
        </button>
        {mark('create')}
      </div>
      {copied && <p role="status" className="thread-export-dialog-subtitle flex items-center gap-2"><Check size={14} />{translate("sharing.readOnlyLinkCopied")}</p>}
      {omittedImages > 0 && <p role="status" className="thread-public-link-omitted thread-export-dialog-subtitle flex items-center gap-2"><ImageOff size={14} className="shrink-0" aria-hidden="true" />{translate("sharing.imagesLeftOut", { count: omittedImages })}</p>}
      {!links.length && error?.at === 'links' && (
        <p className="thread-export-dialog-subtitle flex items-center gap-1.5 text-sm">{translate("devices.unavailable")}{mark('links')}</p>
      )}
      {links.map((link) => (
        <div
          key={link.id}
          className="thread-export-dialog-box rounded-lg border p-3"
        >
          <div className="mb-2 flex items-center justify-between gap-2">
            <span className="text-xs">
              {link.live ? translate("sharing.live") : translate("sharing.snapshot")} · {link.turnCount != null && <>{link.turnCount} {translate("sharing.turns")} </>}{' '}
              {new Date(link.createdAt).toLocaleString(getLocale())}
            </span>
            <span className="flex shrink-0 items-center gap-1">
              <button
                className="inline-flex h-10 w-10 shrink-0 items-center justify-center rounded-lg hover:bg-[var(--theme-bg)]"
                aria-label={translate("sharing.revokeShareLink")}
                title={translate("sharing.revokeLink")}
                disabled={busy}
                onClick={() => void revoke(link)}
              >
                <Trash2 size={16} />
              </button>
              {mark(`revoke:${link.id}`)}
            </span>
          </div>
          <div className="flex items-center gap-2">
            <input
              readOnly
              aria-label={translate("sharing.publicShareURL")}
              className="min-w-0 flex-1 rounded border border-[var(--theme-border)] bg-transparent p-2 text-xs"
              value={publicLinkUrl(link.id, link.version) ?? translate("sharing.linkKeyUnavailableInThisBrowser")}
            />
            <button
              className="inline-flex h-10 w-10 shrink-0 items-center justify-center rounded-lg hover:bg-[var(--theme-bg)]"
              aria-label={translate("sharing.copyShareLink")}
              disabled={!publicLinkUrl(link.id, link.version)}
              onClick={() => void copy(link)}
            >
              {copied === link.id ? <Check size={18} /> : <Copy size={18} />}
            </button>
            {mark(`copy:${link.id}`)}
          </div>
          {link.live && link.version === 2 && publicLinkUrl(link.id, 2) && <div className="mt-2 flex flex-wrap items-center gap-2 text-xs">
            <button type="button" className="inline-flex min-h-10 items-center gap-2 rounded-lg border border-[var(--theme-border)] px-3 hover:bg-[var(--theme-bg)]" disabled={busy} onClick={() => void syncImages(link)}>
              <Images size={16} />{syncing === link.id ? translate('sharing.checkingImages') : translate('sharing.syncImages')}
            </button>
            {mark(`sync:${link.id}`)}
            {synced?.id === link.id && <span role="status">
              {synced.count ? translate('sharing.imagesSynced', { count: synced.count }) : translate('sharing.noWorkspaceImages')}
              {synced.omitted > 0 && <> {translate('sharing.imagesLeftOut', { count: synced.omitted })}</>}
            </span>}
          </div>}
        </div>
      ))}
    </section>
  );
}
