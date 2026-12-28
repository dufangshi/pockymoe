import { relayUrl } from '../lib/relayOrigin';
import { LanguageSwitcher } from '@pockymoe/thread-ui/i18n';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useLayoutEffect, useMemo, useState } from 'react';
import { decryptPublicImages, decryptPublicSnapshot, PublicLinkKeyError, type PublicImages } from '../lib/publicLinkCrypto';
import { BASE_THEME_ID, pinTheme, useThemeRegistry } from '../lib/themePacks';
import { useParams } from 'react-router-dom';
import {
  PublicTranscript,
  type PublicTranscriptSnapshot,
} from '@pockymoe/thread-ui';

export function PublicThreadPage() {
  useI18n();
  const { id } = useParams();
  const [snapshot, setSnapshot] = useState<PublicTranscriptSnapshot | null>(
    null,
  );
  const [fragment, setFragment] = useState(location.hash);
  useEffect(() => {
    const changed = () => setFragment(location.hash);
    window.addEventListener('hashchange', changed);
    return () => window.removeEventListener('hashchange', changed);
  }, []);
  const [error, setError] = useState('');
  // Every reader sees a share in the base styles, in the sharer's light or dark: the
  // reader's own pack is pinned away while the page is shown, without touching
  // the stored choice, and comes back when it unmounts (docs/theme-packs.md).
  useLayoutEffect(() => pinTheme(BASE_THEME_ID), []);
  // Re-run the document effect below after the app's own theme effect, which a
  // pin can trigger (a single-mode pack stops fixing the mode).
  const themeRegistry = useThemeRegistry();
  const shown = useMemo(
    () => snapshot && { ...snapshot, theme: snapshot.theme ?? 'dark' },
    [snapshot],
  );
  useEffect(() => {
    const robots = document.createElement('meta');
    robots.name = 'robots';
    robots.content = 'noindex, nofollow, noarchive';
    document.head.appendChild(robots);
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let cached: { revision: string; copies: PublicImages } | undefined;
    setSnapshot(null);
    setError('');
    async function refresh() {
      try {
        const response = await fetch(relayUrl(`relay/public-links/${encodeURIComponent(id ?? '')}`), {
          signal: controller.signal,
          // Public links never identify the visitor, on either origin layout.
          credentials: 'omit',
          cache: 'no-store',
        });
        if (!response.ok)
          throw new Error(
            response.status === 404
              ? translate("sharing.thisShareLinkIsUnavailableOrHas")
              : translate("sharing.unableToLoadThisSharedThread"),
          );
        const envelope = await response.json();
        const value = await decryptPublicSnapshot(envelope, fragment);
        if (controller.signal.aborted) return;
        setError('');
        const revision = value.live && envelope.version === 2 && envelope.imageRevision;
        if (id && typeof revision === 'string' && /^[a-f0-9]{32}$/.test(revision)) {
          if (cached?.revision !== revision) {
            cached = undefined;
            setSnapshot(value);
            try {
              const images = await fetch(relayUrl(`relay/public-links/${encodeURIComponent(id)}/images/${revision}`), {
                signal: controller.signal, credentials: 'omit', cache: 'no-store',
              });
              if (images.ok) cached = { revision, copies: await decryptPublicImages(id, await images.json(), fragment) };
            } catch {
              cached = undefined;
            }
            if (controller.signal.aborted) return;
          }
          if (cached) setSnapshot({ ...value, images: { ...cached.copies.images, ...value.images }, imageAliases: { ...cached.copies.imageAliases, ...value.imageAliases } });
        } else {
          cached = undefined;
          setSnapshot(value);
        }
        if (value.live) timer = setTimeout(refresh, 5000);
      } catch (error) {
        if (!controller.signal.aborted) {
          setSnapshot(null);
          setError(error instanceof PublicLinkKeyError
            ? translate(error.reason === 'missing' ? "sharing.publicLinkKeyMissing" : "sharing.publicLinkKeyWrong")
            : error instanceof Error ? error.message : translate("sharing.unableToLoadThisSharedThread"));
          if (!(error instanceof PublicLinkKeyError)) timer = setTimeout(refresh, 5000);
        }
      }
    }
    void refresh();
    return () => {
      controller.abort();
      clearTimeout(timer);
      robots.remove();
    };
  }, [id, fragment]);
  const theme = shown?.theme;
  useEffect(() => {
    if (!theme) return;
    const root = document.documentElement;
    const previous = root.getAttribute('data-theme-effective');
    const previousScheme = root.style.colorScheme;
    root.setAttribute('data-theme-effective', theme);
    root.style.colorScheme = theme;
    return () => {
      if (previous) root.setAttribute('data-theme-effective', previous);
      else root.removeAttribute('data-theme-effective');
      root.style.colorScheme = previousScheme;
    };
  }, [theme, themeRegistry]);
  return (
    <div className="thread-ui-shell public-thread-page min-h-screen bg-[var(--theme-bg)] text-[var(--theme-fg)]" data-theme-effective={theme}>
      <div className="px-4 py-3"><LanguageSwitcher /></div>
      {shown ? (
        <PublicTranscript snapshot={shown} navigation />
      ) : (
        <p role="status" className="p-8 text-center">
          {error || translate("sharing.loadingSharedThread")}
        </p>
      )}
    </div>
  );
}
