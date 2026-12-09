import { useEffect, useMemo, useState } from 'react';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';
import { currentAccount, currentBrowser } from '../../lib/accountVault';
import { ACCOUNT_CHANGED } from '../../lib/accountVaultState';
import { OWNER_UNLOCKED_EVENT } from '../../lib/ownerUnlockRecovery';
import { sharingGrantDevices } from '../../lib/sharedDeviceTrust';
import { sharingDeviceName } from '../../lib/sharingDeviceI18n';
import { onTourRoute } from '../../lib/tourSandbox/tourDevice';

/** Which devices my sharing actions need (docs/account-key-trust.md#sharing). */
export interface SharingDevices {
  /** This browser holds no account or browser key: no share on a protected
      device can be checked or changed until it unlocks. Account-wide, so the
      page says it once. */
  locked: boolean;
  /** Protected devices of the account (bound in the vault or certified here). */
  protectedIds: ReadonlySet<string>;
  /** Protected devices the relay reports offline. A revoke reads every
      protected device first, so these block stopping any share. */
  offline: Array<{ deviceId: string; name: string }>;
}

export const NO_SHARING_DEVICES: SharingDevices = { locked: false, protectedIds: new Set(), offline: [] };

/** Reads the vault once per account change or unlock; presence comes from the portal. */
export function useSharingDevices(portal: RelayPortalSummaryDto | null): SharingDevices {
  const [vault, setVault] = useState<{ locked: boolean; ids: string[] } | null>(null);
  const [revision, setRevision] = useState(0);
  const ready = portal !== null;
  useEffect(() => {
    const refresh = () => setRevision((value) => value + 1);
    window.addEventListener(OWNER_UNLOCKED_EVENT, refresh);
    window.addEventListener(ACCOUNT_CHANGED, refresh);
    return () => {
      window.removeEventListener(OWNER_UNLOCKED_EVENT, refresh);
      window.removeEventListener(ACCOUNT_CHANGED, refresh);
    };
  }, []);
  useEffect(() => {
    // The tour's sample device has nothing signed: no account is needed for it.
    if (!ready || onTourRoute()) return;
    let active = true;
    void (async () => {
      const account = await Promise.resolve().then(() => currentAccount()).catch(() => null);
      const browser = account ? await Promise.resolve().then(() => currentBrowser()).catch(() => null) : null;
      if (!account || !browser) {
        if (active) setVault({ locked: true, ids: [] });
        return;
      }
      // A certificate that fails here is reported by the leftover-grant check.
      const ids = await sharingGrantDevices().catch(() => [] as string[]);
      if (active) setVault({ locked: false, ids });
    })();
    return () => { active = false; };
  }, [ready, revision]);
  const presenceKey = portal?.devices.map((device) => `${device.id}:${device.connected}:${device.name}`).join('|') ?? '';
  return useMemo(() => {
    if (!vault) return NO_SHARING_DEVICES;
    const devices = portal?.devices ?? [];
    return {
      locked: vault.locked,
      protectedIds: new Set(vault.ids),
      offline: vault.ids
        .filter((id) => devices.some((device) => device.id === id && device.connected === false))
        .map((deviceId) => ({ deviceId, name: sharingDeviceName(deviceId, devices) })),
    };
    // Presence is keyed by content, not by each portal refresh.
  }, [vault, presenceKey]);
}
