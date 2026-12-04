import { useEffect, useMemo, useState } from 'react';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';
import { fetchRelayPortal, relayModeActive } from '../../lib/api';
import { SHARING_CHANGED_EVENT } from '../../lib/sharePending';
import { useDocumentVisible } from '../../lib/useDocumentVisible';
import { sharedItems } from './model';
import { useShareAttention } from './useShareAttention';

export const SHARE_ATTENTION_REFRESH_MS = 30_000;

/** Rail and Devices use the same outgoing-share checks, including pending codes.
 *  The portal is read every 30 s while the page is visible, and again on return. */
export function useAccountShareAttention() {
  const [portal, setPortal] = useState<RelayPortalSummaryDto | null>(null);
  const visible = useDocumentVisible();
  useEffect(() => {
    if (!relayModeActive() || !visible) return;
    let active = true;
    const refresh = () => { void fetchRelayPortal().then(value => { if (active) setPortal(value); }).catch(() => {}); };
    refresh();
    window.addEventListener(SHARING_CHANGED_EVENT, refresh);
    window.addEventListener('focus', refresh);
    const timer = setInterval(refresh, SHARE_ATTENTION_REFRESH_MS);
    return () => { active = false; clearInterval(timer); window.removeEventListener(SHARING_CHANGED_EVENT, refresh); window.removeEventListener('focus', refresh); };
  }, [visible]);
  const items = useMemo(() => sharedItems(portal, 'out'), [portal]);
  return { ...useShareAttention(items), portal };
}
