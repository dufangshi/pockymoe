// "Their own sign-ins" in the device share and grant permission windows
// (docs/device-profiles.md). The shared thread and workspace window draws the
// same option itself (`ThreadActionsDialog`'s `ownProfileOffer`).
import { ErrorMark, type OwnProfileOffer } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useId } from 'react';

/** Shown only for a shape that can carry it; greyed with the reason on a device that cannot give it. */
export function OwnProfileOption({ offer, checked, onChange }: {
  offer: OwnProfileOffer | undefined;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  useI18n();
  const hintId = useId();
  return <div className="text-sm text-[var(--theme-fg-soft)]" data-testid="share-own-profile">
    <label className="flex min-h-11 items-center justify-between gap-3">
      <span className="inline-flex items-center gap-1">
        {translate('profiles.shareOption')}
        {offer && !offer.available ? <ErrorMark kind="unavailable" message={offer.reason} /> : null}
      </span>
      <input
        aria-describedby={hintId}
        checked={checked}
        className="h-4 w-4 accent-[var(--theme-accent)]"
        // Unticking is always allowed, even when the device could not be asked; ticking needs it.
        disabled={!offer?.available && !checked}
        onChange={(event) => onChange(event.target.checked)}
        type="checkbox"
      />
    </label>
    <p id={hintId} className="mt-1 text-xs text-[var(--theme-fg-muted)]">{translate('profiles.shareOptionHint')}</p>
  </div>;
}
