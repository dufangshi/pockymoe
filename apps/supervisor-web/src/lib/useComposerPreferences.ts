import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { ComposerSendShortcut } from '@pockymoe/thread-ui';
import { relayModeActive } from './api';
import {
  fetchComposerPreferences,
  saveComposerPreferences,
} from './composerPreferences';

/** Without a Relay account (local mode) the choice lives in this browser. */
const LOCAL_SHORTCUT_KEY = 'pockymoe.composer.sendShortcut';
function readLocalShortcut(): ComposerSendShortcut {
  try { return localStorage.getItem(LOCAL_SHORTCUT_KEY) === 'enter' ? 'enter' : 'ctrlEnter'; } catch { return 'ctrlEnter'; }
}

export function useComposerPreferences() {
  useI18n();
  const enabled = relayModeActive();
  const [sendShortcut, setShortcut] =
    useState<ComposerSendShortcut>(() => (enabled ? 'ctrlEnter' : readLocalShortcut()));
  const [loading, setLoading] = useState(enabled);
  const [ready, setReady] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const revision = useRef(0);
  const savingRef = useRef(false);
  const loadedRef = useRef(false);
  const shortcutRef = useRef(sendShortcut);
  shortcutRef.current = sendShortcut;

  const refresh = useCallback(async () => {
    if (!enabled || savingRef.current) return;
    const current = ++revision.current;
    // Only the first read shows "Loading…" and holds the choices; a refresh on
    // focus or visibility runs quietly behind the choices already shown.
    // A retry after a failed first read shows "Loading…" again, not the old failure.
    if (!loadedRef.current) {
      setLoading(true);
      setError(null);
    }
    try {
      const preferences = await fetchComposerPreferences();
      if (current !== revision.current) return;
      setShortcut(preferences.sendShortcut);
      setReady(true);
      loadedRef.current = true;
      setError(null);
    } catch (caught) {
      // A refresh on focus that fails (a weak network) keeps what was loaded.
      if (current !== revision.current || loadedRef.current) return;
      setError(
        caught instanceof Error
          ? caught.message
          : translate("settings.unableToLoadYourMessageShortcuts"),
      );
    } finally {
      if (current === revision.current) setLoading(false);
    }
  }, [enabled]);

  useEffect(() => {
    void refresh();
    const onFocus = () => {
      void refresh();
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') void refresh();
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      revision.current += 1;
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [refresh]);

  const save = useCallback(
    async (shortcut: ComposerSendShortcut) => {
      if (!enabled || !ready || savingRef.current) return;
      const current = ++revision.current;
      const previous = shortcutRef.current;
      savingRef.current = true;
      setLoading(false);
      setSaving(true);
      setError(null);
      // The choice moves at once; a refused save puts the saved one back.
      setShortcut(shortcut);
      try {
        const preferences = await saveComposerPreferences(shortcut);
        if (current === revision.current) {
          setShortcut(preferences.sendShortcut);
        }
      } catch (caught) {
        if (current === revision.current) {
          setShortcut(previous);
          setError(
            caught instanceof Error
              ? caught.message
              : translate("settings.unableToSaveYourMessageShortcuts"),
          );
        }
      } finally {
        savingRef.current = false;
        if (current === revision.current) setSaving(false);
      }
    },
    [enabled, ready],
  );

  const saveLocal = useCallback(async (shortcut: ComposerSendShortcut) => {
    setShortcut(shortcut);
    try { localStorage.setItem(LOCAL_SHORTCUT_KEY, shortcut); } catch { /* private mode: this page only */ }
  }, []);

  return {
    sendShortcut,
    sendShortcutScope: enabled ? 'account' as const : 'browser' as const,
    ...(enabled ? { setSendShortcut: save, refreshSendShortcut: refresh } : { setSendShortcut: saveLocal }),
    // A first read that failed is not loading: it waits for Retry (sendShortcutUnread).
    sendShortcutLoading: enabled && (loading || (!ready && !error)),
    sendShortcutUnread: enabled && !ready && !loading && Boolean(error),
    sendShortcutSaving: saving,
    sendShortcutError: error,
  };
}
