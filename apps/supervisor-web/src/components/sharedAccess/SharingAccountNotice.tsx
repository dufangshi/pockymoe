import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { LockKeyhole } from 'lucide-react';
import { useState } from 'react';
import { AccountTrustError } from '../../lib/accountVaultState';
import { sharingDeviceText } from '../../lib/sharingDeviceI18n';
import { ensureBrowserAccess } from '../AccountUnlockPrompt';

/** The one account-wide reason my shares can't be checked or changed: this
    browser has not unlocked the account. A visible line above my shares with
    the one action, said once instead of on every share (an exception in
    docs/ui-principles.md §11: it makes every managing action unusable). */
export function SharingAccountNotice() {
  useI18n();
  const [failure, setFailure] = useState<string>();
  return (
    <p className="shared-panel-notice" role="status">
      <LockKeyhole size={14} aria-hidden="true" />
      <span>{sharingDeviceText('accountLocked')}</span>
      <button
        type="button"
        className="shared-action"
        data-tone="primary"
        onClick={() => {
          setFailure(undefined);
          // The unlock window opens in the prompt layer; closing it is not a failure.
          void ensureBrowserAccess('shared-by-me').catch((error: unknown) => {
            if (error instanceof AccountTrustError && error.code === 'accountUnlockCancelled') return;
            setFailure(error instanceof Error ? error.message : translate('auth.accountUnlockFailed'));
          });
        }}
      >
        {translate('auth.ui.unlock')}
      </button>
      {failure ? <ErrorMark message={failure} /> : null}
    </p>
  );
}
