import { CloneRepository } from './RepositoryActions';
import { ReviewSettings } from './review/ReviewSettings';
import { useEffect, useRef, useState } from 'react';
import { useLocation } from 'react-router-dom';
import { ExternalLink, RefreshCw } from 'lucide-react';
import { Select, ErrorMark } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { request, relayModeActive } from '../../../lib/api';
import { relayDeviceIdFromPath } from '../../../lib/relayRoutes';
import { useDeviceResource } from '../../../lib/useDeviceResource';
import { iconButton } from '../../ConnectionCatalog';
import { SettingsSkeleton } from '../../SettingsSkeleton';
import { sourceRoot, type HostSettings, type SourceSettings } from './api';
import { prText as t } from './text';
import './pr.css';

const EMPTY_SETTINGS: SourceSettings = { hosts: [], writingInstructions: '' };
const WRITING_MAX_CHARS = 16000;

function hostKindLabel(kind: string): string {
  if (kind === 'github') return 'GitHub';
  if (kind === 'gitlab') return 'GitLab';
  return 'Forgejo / Gitea';
}

function hostAuthDisplay(host: HostSettings): { label: string; tone: 'ok' | 'warn' | 'neutral'; consequence?: string } {
  if (host.hasToken) {
    if (host.authenticated === false) {
      return { label: t('authTokenFailed'), tone: 'warn', consequence: t('authFailedToken') };
    }
    return { label: t('configured'), tone: 'ok' };
  }
  if (host.kind === 'github') {
    if (host.authenticated === true) return { label: t('authGh'), tone: 'ok' };
    if (host.authenticated === false) return { label: t('signedOut'), tone: 'warn', consequence: t('authMissingGh') };
    return { label: t('authGhDefault'), tone: 'neutral' };
  }
  if (host.kind === 'gitlab') {
    if (host.authenticated === true) return { label: t('authGlab'), tone: 'ok' };
    if (host.authenticated === false) return { label: t('signedOut'), tone: 'warn', consequence: t('authMissingGlab') };
    return { label: t('authGlabDefault'), tone: 'neutral' };
  }
  return { label: t('signedOut'), tone: 'warn', consequence: t('authMissingForgejo') };
}

function cleanHostname(raw: string): string | null {
  const candidate = raw.trim().replace(/^https?:\/\//i, '').replace(/\/.*$/, '');
  return /^[a-z0-9.-]+(?::\d+)?$/i.test(candidate) && candidate.includes('.') ? candidate : null;
}

function tokenCreationGuide(kind: string, rawHost: string): { url: string; linkLabel: string; scopes: string } {
  const entered = cleanHostname(rawHost);
  if (kind === 'gitlab') {
    const target = entered && entered !== 'github.com' ? entered : 'gitlab.com';
    return {
      url: `https://${target}/-/user_settings/personal_access_tokens`,
      linkLabel: t('tokenCreateLinkGitlab', { host: target }),
      scopes: t('tokenScopesGitlab'),
    };
  }
  if (kind === 'forgejo') {
    const target = entered && entered !== 'github.com' && entered !== 'gitlab.com' ? entered : 'codeberg.org';
    return {
      url: `https://${target}/user/settings/applications`,
      linkLabel: t('tokenCreateLinkForgejo', { host: target }),
      scopes: t('tokenScopesForgejo'),
    };
  }
  const target = entered && entered !== 'gitlab.com' ? entered : 'github.com';
  return {
    url: `https://${target}/settings/personal-access-tokens/new`,
    linkLabel: t('tokenCreateLinkGithub', { host: target }),
    scopes: t('tokenScopesGithub'),
  };
}

/** `deviceId` names the device whose settings show (a device page passes it); without it the route's device. */
export function SourceControlSettings({ deviceId: explicitDeviceId }: { deviceId?: string | null } = {}) {
  useI18n();
  const { pathname } = useLocation();
  const deviceId = explicitDeviceId !== undefined ? explicitDeviceId : relayDeviceIdFromPath(pathname);
  if (relayModeActive() && !deviceId) return <p>{t('chooseDevice')}</p>;
  return <Settings key={deviceId ?? 'local'} deviceId={deviceId ?? null} apiRoot={sourceRoot(deviceId)} />;
}

function Settings({ deviceId, apiRoot }: { deviceId: string | null; apiRoot: string }) {
  const resource = useDeviceResource<SourceSettings>(
    deviceId,
    'source-control/settings',
    () => request<SourceSettings>(`${apiRoot}/source-control/settings`),
  );
  const settings = resource.data ?? EMPTY_SETTINGS;
  const [instructions, setInstructions] = useState(() => resource.data?.writingInstructions ?? '');
  const instructionsDirty = useRef(false);
  const [host, setHost] = useState('github.com');
  const [kind, setKind] = useState('github');
  const [token, setToken] = useState('');
  const [actionError, setActionError] = useState('');
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (resource.data && !instructionsDirty.current) setInstructions(resource.data.writingInstructions);
  }, [resource.data]);

  const error = actionError || (resource.error ? String(resource.error) : '');
  const matchedHost = settings.hosts.find(item => item.host.toLowerCase() === host.trim().toLowerCase());
  const tokenGuide = tokenCreationGuide(kind, host);

  const load = async () => {
    setBusy(true);
    setActionError('');
    try {
      const v = await request<SourceSettings>(`${apiRoot}/source-control/scan`, { method: 'POST', body: '{}' });
      resource.set(v);
      if (!instructionsDirty.current) setInstructions(v.writingInstructions);
    } catch (e) {
      setActionError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const save = async (input: Record<string, unknown>) => {
    setBusy(true);
    setActionError('');
    setSaved(false);
    try {
      const next = await request<SourceSettings>(`${apiRoot}/source-control/settings`, {
        method: 'PUT',
        body: JSON.stringify(input),
      });
      resource.set(next);
      if ('writingInstructions' in input) {
        instructionsDirty.current = false;
        setInstructions(next.writingInstructions);
      }
      setToken('');
      setSaved(true);
    } catch (e) {
      setActionError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="pr-settings settings-sections" aria-label={t('sourceControl')}>
      <section className="settings-section">
        <div className="settings-section-head">
          <div className="settings-section-head-row">
            <h4 className="settings-section-title">{t('hostsHeading')}</h4>
            <div className="flex items-center gap-2">
              {saved && <span role="status" className="text-xs text-[var(--status-success-fg)]">{t('saved')}</span>}
              {error && <ErrorMark message={error} onRetry={() => void load()} />}
              <button
                type="button"
                className={iconButton}
                aria-label={t('refresh')}
                title={t('refresh')}
                disabled={busy}
                onClick={() => { void load(); }}
              >
                <RefreshCw size={14} aria-hidden />
              </button>
            </div>
          </div>
          <div className="pr-settings-intro">
            <p className="settings-note">{t('settingsIntroApi')}</p>
            <p className="settings-note pr-settings-intro-git">{t('settingsIntroGit')}</p>
          </div>
        </div>

        {resource.loading && !resource.data ? (
          <SettingsSkeleton rows={3} />
        ) : (
          <>
            {settings.hosts.length > 0 ? (
              <div className="settings-card settings-card-rows">
                {settings.hosts.map(item => {
                  const auth = hostAuthDisplay(item);
                  return (
                    <div key={item.host} className="settings-row is-toggle">
                      <div className="settings-row-copy">
                        <div className="settings-row-label">
                          <button
                            type="button"
                            className="pr-host-select"
                            onClick={() => {
                              setHost(item.host);
                              setKind(item.kind);
                              setToken('');
                            }}
                          >
                            <span className="pr-host-name">{item.host}</span>
                            <span className="pr-host-kind">{hostKindLabel(item.kind)}</span>
                          </button>
                          <span className="pr-host-status" data-tone={auth.tone}>{auth.label}</span>
                        </div>
                        {auth.consequence && (
                          <p className="settings-note settings-row-desc pr-host-consequence">{auth.consequence}</p>
                        )}
                      </div>
                      <label className="settings-row-control cursor-pointer">
                        <span className="sr-only">{`${item.host} ${t('enabled')}`}</span>
                        <input
                          type="checkbox"
                          data-switch=""
                          checked={item.enabled}
                          disabled={busy}
                          onChange={e => { void save({ host: item.host, kind: item.kind, enabled: e.target.checked }); }}
                        />
                      </label>
                    </div>
                  );
                })}
              </div>
            ) : (
              <p className="settings-note text-xs text-[var(--theme-fg-muted)]">{t('hostsEmpty')}</p>
            )}

            <p className="settings-hint text-xs text-[var(--theme-fg-muted)]">{t('hostsDesc')}</p>

            <form
              className="settings-card"
              onSubmit={e => {
                e.preventDefault();
                void save({ host: host.trim(), kind, ...(token ? { token } : {}) });
              }}
            >
              <div className="settings-card-body">
                <div className="settings-form-grid">
                  <label className="settings-form-field">
                    <span className="settings-form-label">{t('host')}</span>
                    <input
                      className="relay-input rounded-md"
                      required
                      spellCheck={false}
                      autoCapitalize="off"
                      value={host}
                      onChange={e => setHost(e.target.value)}
                    />
                  </label>
                  <label className="settings-form-field">
                    <span className="settings-form-label">{t('kind')}</span>
                    <Select
                      value={kind}
                      onValueChange={setKind}
                      options={[
                        { value: 'github', label: 'GitHub' },
                        { value: 'gitlab', label: 'GitLab' },
                        { value: 'forgejo', label: 'Forgejo / Gitea' },
                      ]}
                    />
                  </label>
                </div>

                <div className="settings-form-field">
                  <div className="settings-form-label">
                    <label htmlFor="source-control-token-input">{t('token')}</label>
                    {matchedHost?.hasToken && <span className="settings-secret-badge">{t('saved')}</span>}
                  </div>
                  <input
                    id="source-control-token-input"
                    className="relay-input rounded-md"
                    type="password"
                    autoComplete="new-password"
                    placeholder={matchedHost?.hasToken ? t('tokenKeepPlaceholder') : undefined}
                    value={token}
                    onChange={e => setToken(e.target.value)}
                  />
                </div>

                <div className="pr-token-help">
                  <a
                    className="pr-token-link"
                    href={tokenGuide.url}
                    target="_blank"
                    rel="noopener noreferrer"
                  >
                    <span>{tokenGuide.linkLabel}</span>
                    <ExternalLink size={12} aria-hidden="true" />
                  </a>
                  <p className="settings-note m-0">{tokenGuide.scopes}</p>
                </div>
              </div>
              <div className="settings-form-footer">
                <span className="settings-note settings-form-footer-note">{t('secretHint')}</span>
                <button
                  type="submit"
                  className="relay-button-primary min-h-9 rounded-md px-4"
                  disabled={busy || !host.trim()}
                >
                  {t('save')}
                </button>
              </div>
            </form>
          </>
        )}
      </section>

      {!resource.loading || resource.data ? (
        <>
          <CloneRepository apiRoot={apiRoot} />

          <section className="settings-section">
            <div className="settings-row">
              <div className="settings-row-copy">
                <h4 className="settings-section-title">{t('generationSource')}</h4>
                <p className="settings-note settings-row-desc">{t('generationSourceDesc')}</p>
              </div>
              <div className="settings-row-control">
                <Select
                  aria-label={t('generationSource')}
                  value={settings.generation?.source || 'auto'}
                  onValueChange={source => { void save({ generation: { ...settings.generation, source } }); }}
                  options={[
                    { value: 'auto', label: t('automatic') },
                    { value: 'codex', label: 'Codex' },
                    { value: 'claude', label: 'Claude' },
                  ]}
                />
              </div>
            </div>
          </section>

          <section className="settings-section">
            <div className="settings-section-head">
              <h4 className="settings-section-title">{t('writingHeading')}</h4>
              <p className="settings-note settings-section-desc">{t('writingDesc')}</p>
            </div>
            <form
              className="settings-card"
              onSubmit={e => {
                e.preventDefault();
                void save({ writingInstructions: instructions });
              }}
            >
              <div className="settings-card-body">
                <label className="settings-form-field">
                  <span className="settings-form-label">{t('instructions')}</span>
                  <textarea
                    className="pr-long-textarea"
                    rows={4}
                    maxLength={WRITING_MAX_CHARS}
                    value={instructions}
                    onChange={e => {
                      instructionsDirty.current = true;
                      setInstructions(e.target.value);
                    }}
                  />
                  <span className="settings-char-hint">
                    <span>{t('instructionsHint')}</span>
                    <span>{formatNumber(instructions.length)} / {formatNumber(WRITING_MAX_CHARS)}</span>
                  </span>
                </label>
              </div>
              <div className="settings-form-footer">
                <button
                  type="submit"
                  className="relay-button-primary min-h-9 rounded-md px-4"
                  disabled={busy || instructions === settings.writingInstructions}
                >
                  {t('save')}
                </button>
              </div>
            </form>
          </section>

          {settings.review && <ReviewSettings apiRoot={apiRoot} value={settings.review} busy={busy} save={save} />}
        </>
      ) : null}
    </div>
  );
}
