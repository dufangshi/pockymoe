// Whose sign-ins a thread runs with (docs/device-profiles.md#who-may-drive-a-thread):
// the header chip on a thread pinned to a person's setup, the composer's
// standing note when someone other than that person drives it, and the
// read-only state the device enforces (`profile_mismatch`, `profile_disabled`).
import type { RelayEffectiveAccessDto } from '@pockymoe/shared';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { KeyRound } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { mySetupHref } from '../../lib/devicesRoute';
import { fetchOwnedProfiles, fetchProfile, type OwnedProfile } from '../../lib/profileApi';
import { AnchoredPopover } from '../AnchoredPopover';
import './profiles.css';

/**
 * What the reader needs to know about the thread's setup:
 * - `owner`: the thread runs with the device owner's sign-ins; `holderReading`
 *   when the reader has their own setup here (they spend the owner's);
 * - `person`: pinned to someone's setup. `mine` when that is the reader,
 *   `driver` says who reads it (the owner, that person, or someone else),
 *   `state` is the setup's (`unknown` when the reader cannot see it).
 */
export type ThreadProfile =
  | { kind: 'owner'; holderReading: boolean }
  | { kind: 'person'; driver: 'owner' | 'holder' | 'other'; name: string | null; state: 'active' | 'disabled' | 'deleted' | 'unknown' };

// The owner's list per device, read at most every 30 seconds for thread pages.
const owned = new Map<string, { at: number; value: Promise<OwnedProfile[] | null> }>();
function ownedProfiles(deviceId: string) {
  const held = owned.get(deviceId);
  if (held && Date.now() - held.at < 30_000) return held.value;
  const value = fetchOwnedProfiles(deviceId).catch(() => null);
  owned.set(deviceId, { at: Date.now(), value });
  return value;
}
// The holder's own user ID per device: it does not change while the page lives.
const mine = new Map<string, Promise<string | null>>();
function myProfileUser(deviceId: string) {
  let value = mine.get(deviceId);
  if (!value) {
    value = fetchProfile(deviceId).then((summary) => summary.userId ?? null);
    mine.set(deviceId, value);
    value.catch(() => mine.delete(deviceId));
  }
  return value.catch(() => null);
}
/** Tests start from nothing. */
export function forgetThreadProfiles() { owned.clear(); mine.clear(); }

/** Pure: the profile from what the page knows. */
export function threadProfileFrom(input: {
  profileUserId: string | null | undefined;
  owner: boolean;
  /** The reader's access gives them their own setup here. */
  holder: boolean;
  /** The holder's own user ID on the device, once known. */
  myUserId: string | null;
  /** The owner's list (`null`: not read or not readable). */
  list: OwnedProfile[] | null;
}): ThreadProfile | null {
  const { profileUserId, owner, holder, myUserId, list } = input;
  if (!profileUserId) return holder && !owner ? { kind: 'owner', holderReading: true } : null;
  if (owner) {
    const entry = list?.find((p) => p.userId === profileUserId);
    return {
      kind: 'person', driver: 'owner', name: entry?.label ?? null,
      state: !list ? 'unknown' : !entry ? 'deleted' : entry.state === 'active' && !entry.keyMismatch ? 'active' : 'disabled',
    };
  }
  // A recipient reads it: their own, or another person's they may not drive.
  if (holder && myUserId === profileUserId) return { kind: 'person', driver: 'holder', name: null, state: 'active' };
  // Not known yet (or not readable): say nothing rather than guess; the device decides anyway.
  if (holder && myUserId === null) return null;
  return { kind: 'person', driver: 'other', name: null, state: 'unknown' };
}

export function useThreadProfile({ deviceId, profileUserId, access, owner }: {
  deviceId: string | null;
  profileUserId: string | null | undefined;
  access: RelayEffectiveAccessDto | null;
  owner: boolean;
}): ThreadProfile | null {
  const holder = access?.kind === 'shared' && access.ownProfile === true;
  const [list, setList] = useState<OwnedProfile[] | null>(null);
  const [myUserId, setMyUserId] = useState<string | null>(null);
  useEffect(() => {
    setList(null);
    if (!deviceId || !owner || !profileUserId) return;
    let active = true;
    void ownedProfiles(deviceId).then((value) => { if (active) setList(value); });
    return () => { active = false; };
  }, [deviceId, owner, profileUserId]);
  useEffect(() => {
    setMyUserId(null);
    if (!deviceId || !holder || !profileUserId) return;
    let active = true;
    void myProfileUser(deviceId).then((value) => { if (active) setMyUserId(value); });
    return () => { active = false; };
  }, [deviceId, holder, profileUserId]);
  return useMemo(() => (deviceId ? threadProfileFrom({ profileUserId, owner, holder, myUserId, list }) : null),
    [deviceId, profileUserId, owner, holder, myUserId, list]);
}

/** The composer: why it is read-only, and the standing line for a driver who is not the setup's holder. */
export function threadProfileComposer(profile: ThreadProfile | null): { disabledReason: string | null; notice: string | null } {
  if (!profile) return { disabledReason: null, notice: null };
  if (profile.kind === 'owner') return { disabledReason: null, notice: translate('profiles.holderOnOwnerNotice') };
  const name = profile.name;
  const say = (named: 'profiles.readOnlyDisabled' | 'profiles.readOnlyDeleted' | 'profiles.readOnlyMismatch' | 'profiles.ownerNotice') =>
    name ? translate(named, { name }) : translate(`${named}Unnamed`);
  if (profile.state === 'disabled') return { disabledReason: say('profiles.readOnlyDisabled'), notice: null };
  if (profile.state === 'deleted') return { disabledReason: say('profiles.readOnlyDeleted'), notice: null };
  if (profile.driver === 'other') return { disabledReason: say('profiles.readOnlyMismatch'), notice: null };
  if (profile.driver === 'owner') return { disabledReason: null, notice: say('profiles.ownerNotice') };
  return { disabledReason: null, notice: null };
}

/** The header chip: "Bob's sign-ins", with the full sentence on tap (hover is only an enhancement, ui-principles §8). */
export function ThreadProfileChip({ profile, deviceId }: { profile: ThreadProfile | null; deviceId: string | null }) {
  useI18n();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  if (!profile || profile.kind !== 'person') return null;
  const yours = profile.driver === 'holder';
  const label = yours ? translate('profiles.chipYours')
    : profile.name ? translate('profiles.chipNamed', { name: profile.name }) : translate('profiles.chipSomeone');
  const sentence = yours ? translate('profiles.chipTitleYours')
    : profile.name ? translate('profiles.chipTitleNamed', { name: profile.name }) : translate('profiles.chipTitleSomeone');
  return <>
    <button ref={trigger} type="button" className="thread-profile-chip host-secondary-button rounded-full border px-2.5 py-1 text-[11px] font-medium"
      data-testid="thread-profile-chip" data-state={profile.state} aria-label={label} title={sentence}
      aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
      <KeyRound size={12} aria-hidden /><span>{label}</span>
    </button>
    <AnchoredPopover anchor={trigger} label={label} onClose={() => setOpen(false)} open={open} width={300}>
      <p className="text-[var(--theme-fg)]">{sentence}</p>
      {yours && deviceId ? <p className="mt-2"><Link className="orgs-link" to={mySetupHref(deviceId)} onClick={() => setOpen(false)}>{translate('profiles.mySetup')}</Link></p> : null}
    </AnchoredPopover>
  </>;
}
