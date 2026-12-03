// What a share or grant window offers for "Their own sign-ins"
// (docs/device-profiles.md, docs/ui-principles.md §11): the option exists only
// for a workspace or device grant with control and new threads; on a device
// that cannot give it, it stays greyed with the reason after it.
import type { OwnProfileOffer } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useState } from 'react';
import { deviceOwnProfileSupport } from './sharedDeviceTrust';

/** May a grant of this shape carry `ownProfile` (`access::own_profile_shape`)? */
export function ownProfileShape(input: { scope?: string | null; threadAccess?: string | null; canCreateThreads?: boolean | null }) {
  return (input.scope === 'workspace' || input.scope === 'device') && input.threadAccess === 'control' && input.canCreateThreads === true;
}

/**
 * The `ownProfile` a grant create or edit sends: false unless the shape allows
 * it, so an edit that narrows the grant also takes the setup away (the relay
 * refuses a narrowed grant that keeps it).
 */
export function ownProfileField(input: { scope?: string | null; threadAccess?: string | null; canCreateThreads?: boolean | null; ownProfile?: boolean | null }) {
  return { ownProfile: ownProfileShape(input) && input.ownProfile === true };
}

const known = new Map<string, Promise<'available' | 'unprotected' | 'update'>>();

function support(deviceId: string) {
  let pending = known.get(deviceId);
  if (!pending) {
    pending = deviceOwnProfileSupport(deviceId);
    known.set(deviceId, pending);
    // A failure (offline, a relay error) is asked again next time.
    pending.catch(() => known.delete(deviceId));
  }
  return pending;
}

/** Tests start from nothing. */
export function forgetOwnProfileSupport() { known.clear(); }

export function ownProfileOfferFor(result: 'available' | 'unprotected' | 'update'): OwnProfileOffer {
  if (result === 'available') return { available: true };
  return { available: false, reason: translate(result === 'unprotected' ? 'profiles.shareUnprotected' : 'profiles.shareUpdateDevice') };
}

/** The offer for a share window on `deviceId`; `null` while the window is closed or there is no device. */
export function useOwnProfileOffer(deviceId: string | null | undefined, open = true): OwnProfileOffer | undefined {
  useI18n();
  const [offer, setOffer] = useState<OwnProfileOffer | undefined>(undefined);
  useEffect(() => {
    if (!deviceId || !open) { setOffer(undefined); return; }
    let active = true;
    setOffer({ available: false, reason: translate('profiles.shareChecking') });
    support(deviceId).then(
      (result) => { if (active) setOffer(ownProfileOfferFor(result)); },
      (error: unknown) => { if (active) setOffer({ available: false, reason: error instanceof Error && error.message ? error.message : translate('sharing.protectedOnline') }); },
    );
    return () => { active = false; };
  }, [deviceId, open]);
  return offer;
}
