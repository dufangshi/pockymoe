import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ErrorMark, formatShortcut, isMacPlatform } from '@pockymoe/thread-ui';
import { useEffect, useRef, useState } from 'react';
import { useAppShellNav } from './AppShellNavContext';
import { preferencesText } from '../lib/preferencesI18n';

const SAVED_VISIBLE_MS = 4000;

// Web-side field of the shell context (the shared type is pinned): the first account
// read failed, so the choices stay locked until Retry reads them (useComposerPreferences).
type ShortcutNav = (NonNullable<ReturnType<typeof useAppShellNav>> & { sendShortcutUnread?: boolean }) | null;

export function ComposerShortcutSettings() {
  useI18n();
  const nav: ShortcutNav = useAppShellNav();
  const unread = Boolean(nav?.sendShortcutUnread);
  // Only the first read holds the choices; a save moves the choice at once and
  // the next one waits for it to finish.
  const disabled =
    !nav?.setSendShortcut || nav.sendShortcutLoading || nav.sendShortcutSaving || unread;
  // An account save that finished without an error says so in place (§15).
  const saving = Boolean(nav?.sendShortcutSaving);
  const failed = Boolean(nav?.sendShortcutError);
  const [saved, setSaved] = useState(false);
  const wasSaving = useRef(false);
  useEffect(() => {
    if (saving) setSaved(false);
    else if (wasSaving.current && !failed) setSaved(true);
    wasSaving.current = saving;
  }, [saving, failed]);
  // The confirmation gives the line back to the steer hint after a moment.
  useEffect(() => {
    if (!saved) return;
    const timer = window.setTimeout(() => setSaved(false), SAVED_VISIBLE_MS);
    return () => window.clearTimeout(timer);
  }, [saved]);
  const status = (space: string) => (
    // Saving and saved are states, not help: never hidden by a pack's hint rule.
    <p role="status" aria-live="polite" className={`${nav?.setSendShortcut && !nav.sendShortcutSaving && !nav.sendShortcutLoading && !unread && !(saved && !failed) ? 'settings-hint ' : ''}${space}text-xs text-[var(--theme-fg-muted)]`}>
      {nav?.sendShortcutSaving
        ? translate("settings.saving")
        : saved && !failed
          ? preferencesText('shortcutSaved')
          : nav?.sendShortcutLoading
          ? translate("settings.loading")
          : unread
          ? preferencesText('shortcutUnread')
          : !nav?.setSendShortcut
            ? translate("settings.signInThroughRelayToChangeYour")
            : translate("settings.steerDeliversToTheRunningTurnImmediately")}
    </p>
  );
  return (
    <fieldset className="settings-shortcuts settings-section">
      <legend className="settings-section-title">{translate("settings.messageShortcuts")}</legend>
      {/* Where the choice is saved (§15): the account, or this browser in local
          mode. A note, never hidden by a pack. */}
      <p className="settings-note settings-section-desc">
        {translate(nav?.sendShortcutScope === 'browser' ? "settings.savedInThisBrowserShortcut" : "settings.savedToYourAccountAndAppliedAcross",
          // The keys are written as this platform has them (§19); send takes Ctrl or ⌘ on both.
          { keys: translate(isMacPlatform() ? "settings.sendKeysOnMac" : "settings.sendKeysElsewhere") })}</p>
      <div className="settings-choice-group space-y-2">
        {(
          [
            {
              value: 'ctrlEnter',
              label: translate("settings.ctrlEnterToSend", { shortcut: formatShortcut('Mod+Enter') }),
              description:
                translate("settings.enterInsertsANewLineCtrlShift", { steer: formatShortcut('Mod+Shift+Enter') }),
            },
            {
              value: 'enter',
              label: translate("settings.enterToSend"),
              description:
                translate("settings.shiftEnterInsertsANewLineCtrl", { newline: formatShortcut('Shift+Enter'), steer: formatShortcut('Mod+Enter') }),
            },
          ] as const
        ).map((option) => (
          <label
            key={option.value}
            // A choice that cannot change right now looks it (§11), not only its radio.
            className="settings-choice flex min-h-11 items-start gap-3 rounded-lg border border-[var(--theme-border)] p-3 has-[:disabled]:cursor-not-allowed has-[:disabled]:opacity-60"
          >
            <input
              type="radio"
              name="settings-send-shortcut"
              value={option.value}
              checked={(nav?.sendShortcut ?? 'ctrlEnter') === option.value}
              disabled={disabled}
              onChange={() => {
                void nav?.setSendShortcut?.(option.value);
              }}
              className="mt-0.5 shrink-0"
            />
            <span>
              <span className="block text-[13px] font-medium">{option.label}</span>
              <span className="settings-hint mt-0.5 block text-xs text-[var(--theme-fg-muted)]">
                {option.description}
              </span>
            </span>
          </label>
        ))}
      </div>
      {/* The mark sits beside the hint, not inside it: some themes hide hints visually. */}
      {nav?.sendShortcutError ? (
        <div className="flex items-center gap-1">
          {status('')}
          <ErrorMark
            message={nav.sendShortcutError}
            onRetry={() => {
              void nav.refreshSendShortcut?.();
            }}
            retryLabel={translate("settings.retry")}
          />
        </div>
      ) : status('')}
    </fieldset>
  );
}
