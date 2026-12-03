// Channels between projects of one org (docs/orgs-and-projects.md#project-messaging):
// admins open one (signed in this browser over the verified head), see every
// channel with its status, and revoke one after a confirmation; members see
// the live channels of their projects.
import { ErrorMark, Select, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowLeftRight, ArrowRight, Plus, Unplug } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { FormDialog } from '../../components/FormDialog';
import { ManagedObjectMenu, type ManagedAction } from '../../components/managed/ManagedObjectMenu';
import { channelEnds, openChannel, resignChannel, revokeChannel, sameChannel, type ChannelDirection } from '../../lib/orgActions';
import { orgErrorText, type OrgChannel, type OrgProject } from '../../lib/orgApi';
import type { OrgData } from './useOrgs';
import '../../components/projects/projects.css';

const name = (id: string, given: string | null, projects: OrgProject[]) => given ?? projects.find((p) => p.id === id)?.name ?? id.slice(0, 8);

/** "Web ↔ API" or "Web → API", with the words a screen reader and a phone need. */
export function channelText(c: Pick<OrgChannel, 'projectA' | 'projectB' | 'direction'> & { projectAName?: string | null; projectBName?: string | null }, projects: OrgProject[]) {
  const a = name(c.projectA, c.projectAName ?? null, projects), b = name(c.projectB, c.projectBName ?? null, projects);
  return c.direction === 'both'
    ? { title: translate('orgs.channelSummaryBoth', { a, b }), detail: translate('orgs.channelBothShort') }
    : { title: translate('orgs.channelSummaryOneWay', { a, b }), detail: translate('orgs.channelOneWayShort', { b }) };
}

/** What the chosen direction means, said before anything is signed. */
export function directionHint(direction: ChannelDirection, a: string, b: string) {
  return direction === 'both' ? translate('orgs.channelBothHint', { a, b }) : translate('orgs.channelOneWayHint', { a, b });
}

export function OpenChannelDialog({ data, onClose }: { data: OrgData; onClose: () => void }) {
  useI18n();
  const open = data.projects.filter((p) => !p.closedAt);
  const [from, setFrom] = useState(open[0]?.id ?? '');
  const [to, setTo] = useState(open.find((p) => p.id !== open[0]?.id)?.id ?? '');
  const [direction, setDirection] = useState<ChannelDirection>('both');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const a = open.find((p) => p.id === from)?.name ?? '', b = open.find((p) => p.id === to)?.name ?? '';
  const same = !!from && from === to;
  const exists = !same && !!from && !!to && !!sameChannel(data.trust.channels, channelEnds(from, to, direction), direction);
  const valid = !!from && !!to && !same && !exists;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!valid) return;
    setBusy(true); setError(undefined);
    void openChannel(data.org.id, from, to, direction).then(onClose).catch((e: unknown) => { setError(orgErrorText(e)); setBusy(false); });
  };
  const options = open.map((p) => ({ value: p.id, label: p.name }));
  return <FormDialog secondary className="sm:!max-w-lg" title={translate('orgs.openChannelTitle')} onClose={onClose} busy={busy}>
    <form className="orgs-form" onSubmit={submit} data-testid="open-channel">
      <p className="orgs-text">{translate('orgs.openChannelLead')}</p>
      <div className="orgs-field"><span className="orgs-field-label">{translate('orgs.channelProjectA')}</span>
        <Select aria-label={translate('orgs.channelProjectA')} value={from} onValueChange={setFrom} options={options} /></div>
      <div className="orgs-field"><span className="orgs-field-label">{translate('orgs.channelProjectB')}</span>
        <Select aria-label={translate('orgs.channelProjectB')} value={to} onValueChange={setTo} options={options} /></div>
      <div className="orgs-field">
        <span className="orgs-field-label" id="channel-direction">{translate('orgs.channelDirection')}</span>
        <span className="product-segmented" role="radiogroup" aria-labelledby="channel-direction">
          {(['both', 'aToB'] as const).map((d) => <button key={d} type="button" role="radio" className="product-segment" aria-checked={direction === d} onClick={() => setDirection(d)}>
            {d === 'both' ? translate('orgs.channelBoth') : translate('orgs.channelOneWay', { a: a || '…', b: b || '…' })}</button>)}
        </span>
        {valid || exists ? <p className="orgs-muted" data-testid="channel-direction-hint" data-direction={direction}>{directionHint(direction, a, b)}</p> : null}
      </div>
      {same ? <p className="orgs-member-note" data-tone="warn" data-testid="channel-same">{translate('orgs.error.channel_same_project')}</p> : null}
      {exists ? <p className="orgs-member-note" data-tone="warn" data-testid="channel-exists">{translate('orgs.error.channel_exists')}</p> : null}
      <p className="orgs-muted">{translate('orgs.openChannelSigns')}</p>
      <div className="form-dialog-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>{translate('orgs.cancel')}</button>
        {error ? <ErrorMark message={error} /> : null}
        <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!valid || busy}>{busy ? translate('orgs.signing') : translate('orgs.openChannelSign')}</button>
      </div>
    </form>
  </FormDialog>;
}

function ChannelRow({ data, channel, admin, frozen }: { data: OrgData; channel: OrgChannel; admin: boolean; frozen: boolean }) {
  useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const text = channelText(channel, data.projects);
  const trusted = data.trust.channels.find((c) => c.record.channelId === channel.channelId);
  const live = channel.status === 'live';
  const stale = admin && live && trusted?.signerCurrent === false;
  const run = (work: () => Promise<unknown>) => { setBusy(true); setError(undefined); void work().catch((e: unknown) => setError(orgErrorText(e))).finally(() => setBusy(false)); };
  const revoke = () => run(async () => {
    if (await confirmAsync({ title: translate('orgs.revokeChannelTitle', { channel: text.title }), description: translate('orgs.revokeChannelBody'), confirmLabel: translate('orgs.revokeChannel') }))
      await revokeChannel(data.org.id, channel.channelId);
  });
  const items: ManagedAction[] = admin && live ? [{ id: 'revoke', label: translate('orgs.revokeChannelMenu'), icon: <Unplug size={15} />, tone: 'danger', disabled: busy, onSelect: revoke }] : [];
  const Icon = channel.direction === 'both' ? ArrowLeftRight : ArrowRight;
  return <li className="orgs-channel-card" data-testid="org-channel" data-channel={text.title} data-status={channel.status} data-direction={channel.direction}>
    <div className="orgs-channel-main">
      <span className="orgs-channel-badge"><Icon size={14} aria-hidden /></span>
      <div className="orgs-channel-text">
        <span className="orgs-channel-title" title={text.title}>{text.title}</span>
        <span className="orgs-muted">{text.detail}</span>
      </div>
      {!live ? <span className="orgs-state" data-state={channel.status}>{translate(channel.status === 'revoked' ? 'orgs.channelRevoked' : 'orgs.channelClosed')}</span> : null}
      {error ? <ErrorMark message={error} /> : null}
      {items.length ? <ManagedObjectMenu name={text.title} items={items} className="orgs-menu" /> : null}
    </div>
    {stale ? <p className="orgs-member-note" data-tone="warn" data-state="signerNotCurrent">{translate('orgs.channelSignerNotCurrent')}
      <button type="button" className="relay-button-secondary min-h-8 px-2.5 text-xs" disabled={busy || frozen} onClick={() => run(() => resignChannel(data.org.id, channel.channelId))}>{translate('orgs.signAgain')}</button>
      {frozen ? <ErrorMark kind="unavailable" message={translate('orgs.frozenNoGrants')} /> : null}</p> : null}
  </li>;
}

/** The Projects tab's channels: who may message whom across projects. */
export function ChannelsSection({ data, admin, frozen }: { data: OrgData; admin: boolean; frozen: boolean }) {
  useI18n();
  const [opening, setOpening] = useState(false);
  const openProjects = data.projects.filter((p) => !p.closedAt).length;
  const live = data.channels.filter((c) => c.status === 'live');
  const ended = data.channels.filter((c) => c.status !== 'live');
  // Members see only the live channels of their projects; a member in no channel sees nothing of them.
  if (!admin && !live.length) return null;
  const unavailable = frozen ? translate('orgs.frozenNoGrants') : openProjects < 2 ? translate('orgs.channelNeedsTwo') : null;
  return <section className="orgs-section" aria-labelledby="org-channels" data-testid="org-channels">
    <div className="orgs-section-bar">
      <h3 id="org-channels" className="orgs-section-head">{translate('orgs.channelsTitle')}</h3>
      {admin ? <span className="orgs-actions">
        <button type="button" className="relay-button-secondary min-h-9 px-3 text-sm" disabled={!!unavailable} onClick={() => setOpening(true)}><Plus size={14} aria-hidden />{translate('orgs.openChannel')}</button>
        {unavailable ? <ErrorMark kind="unavailable" message={unavailable} /> : null}
      </span> : null}
    </div>
    <p className="orgs-text">{translate(admin ? 'orgs.channelsLead' : 'orgs.channelsMemberLead')}</p>
    {live.length ? <ul className="orgs-channels-grid">{live.map((c) => <ChannelRow key={c.channelId} data={data} channel={c} admin={admin} frozen={frozen} />)}</ul>
      : <p className="orgs-empty">{translate('orgs.noChannels')}</p>}
    {admin && ended.length ? <>
      <h4 className="orgs-section-head">{translate('orgs.endedChannels')}</h4>
      <ul className="orgs-channels-grid" data-testid="org-channels-ended">{ended.map((c) => <ChannelRow key={c.channelId} data={data} channel={c} admin={admin} frozen={frozen} />)}</ul>
    </> : null}
    {opening ? <OpenChannelDialog data={data} onClose={() => setOpening(false)} /> : null}
  </section>;
}
