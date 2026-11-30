import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ErrorMark, formatShortcut, isMacPlatform } from '@pockymoe/thread-ui';
import { useAppShellNav } from './AppShellNavContext';

export function ComposerShortcutSettings() {
  useI18n();
  const nav = useAppShellNav();
  const disabled =
    !nav?.setSendShortcut || nav.sendShortcutLoading || nav.sendShortcutSaving;
  const status = (space: string) => (
    <p className={`${nav?.setSendShortcut && !nav.sendShortcutSaving && !nav.sendShortcutLoading ? 'settings-hint ' : ''}${space}text-xs text-[var(--theme-fg-muted)]`}>
      {nav?.sendShortcutSaving
        ? translate("settings.saving")
        : nav?.sendShortcutLoading
          ? translate("settings.loading")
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
