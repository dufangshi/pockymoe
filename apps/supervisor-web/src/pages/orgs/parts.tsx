import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Ban, CheckCircle2, CircleAlert, Hourglass, Lock, Snowflake, ShieldAlert, type LucideIcon } from 'lucide-react';
import type { ReactNode } from 'react';
import type { OrgStateName } from '../../lib/orgApi';
import type { ProjectRole } from '../../lib/orgProtocol';

/** 1–2 uppercase characters (or first CJK character) for an org monogram or user avatar. */
export function monogramOf(name: string) {
  const trimmed = name.trim();
  if (!trimmed) return '?';
  const chars = [...trimmed];
  if (chars[0] && /[\u4e00-\u9fff\u3040-\u30ff\uac00-\ud7af]/.test(chars[0])) return chars[0];
  const words = trimmed.split(/[\s._-]+/).filter(Boolean);
  if (words.length >= 2) return `${[...words[0]!][0] ?? ''}${[...words[1]!][0] ?? ''}`.toUpperCase();
  return chars.slice(0, 2).join('').toUpperCase();
}

export function OrgMonogram({ name, size = 'md' }: { name: string; size?: 'sm' | 'md' }) {
  return <span className={`orgs-monogram${size === 'sm' ? ' is-sm' : ''}`} aria-hidden="true">{monogramOf(name)}</span>;
}

export function UserAvatar({ name, size = 'md' }: { name: string; size?: 'sm' | 'md' }) {
  return <span className={`orgs-avatar${size === 'sm' ? ' is-sm' : ''}`} aria-hidden="true">{monogramOf(name)}</span>;
}

export function OrgRoleChip({ role }: { role: 'admin' | 'member' | null }) {
  useI18n();
  if (!role) return null;
  return <span className="orgs-chip" data-role={role}>{translate(role === 'admin' ? 'orgs.roleAdmin' : 'orgs.roleMember')}</span>;
}

const STATE: Record<OrgStateName, { icon: LucideIcon; label: 'orgs.stateActive' | 'orgs.stateFrozen' | 'orgs.stateClosed' | 'orgs.stateDisabled' | 'orgs.stateAwaitingGenesis' }> = {
  active: { icon: CheckCircle2, label: 'orgs.stateActive' },
  frozen: { icon: Snowflake, label: 'orgs.stateFrozen' },
  closed: { icon: Lock, label: 'orgs.stateClosed' },
  disabled: { icon: Ban, label: 'orgs.stateDisabled' },
  awaitingGenesis: { icon: Hourglass, label: 'orgs.stateAwaitingGenesis' },
};

/** An org's state: a shape and its word, never colour alone. Pass `showActive` for cards/headers. */
export function OrgStateBadge({ state, showActive = false }: { state: OrgStateName; showActive?: boolean }) {
  useI18n();
  if (state === 'active' && !showActive) return null;
  const entry = STATE[state];
  if (!entry) return null;
  const Icon = entry.icon;
  return <span className="orgs-state" data-state={state}><Icon size={12} aria-hidden />{translate(entry.label)}</span>;
}

/** A page-wide condition with what it means and what to do. */
export function OrgBanner({ tone, title, children, action, testId }: { tone: 'warn' | 'danger' | 'info'; title: string; children?: ReactNode; action?: ReactNode; testId?: string }) {
  const Icon = tone === 'danger' ? ShieldAlert : tone === 'warn' ? CircleAlert : Snowflake;
  return <section className="orgs-banner" data-tone={tone} role={tone === 'info' ? 'note' : 'alert'} aria-label={title} data-testid={testId}>
    <p className="orgs-banner-title"><Icon size={15} aria-hidden />{title}</p>
    {children ? <div className="orgs-banner-text">{children}</div> : null}
    {action ? <div className="orgs-actions">{action}</div> : null}
  </section>;
}

export const projectRoleLabel = (role: ProjectRole) => translate(role === 'contributor' ? 'orgs.contributor' : 'orgs.viewer');

/** Viewer or contributor: the shared segmented control (ui-principles §15). */
export function ProjectRoleChoice({ value, onChange, disabled, label }: { value: ProjectRole; onChange: (role: ProjectRole) => void; disabled?: boolean; label: string }) {
  useI18n();
  return <span className="product-segmented is-compact" role="radiogroup" aria-label={label}>
    {(['viewer', 'contributor'] as const).map((role) => <button key={role} type="button" role="radio" className="product-segment" aria-checked={value === role} disabled={disabled} onClick={() => { if (value !== role) onChange(role); }}>{projectRoleLabel(role)}</button>)}
  </span>;
}

/** Where the fork rules are explained (docs/orgs-and-projects.md#forks). */
export const FORKS_DOC = 'https://github.com/dufangshi/pockymoe/blob/main/docs/orgs-and-projects.md#forks';
