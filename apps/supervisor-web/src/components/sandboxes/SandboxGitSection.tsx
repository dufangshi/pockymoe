// A sandbox's git state (design §7): for its assignee, the live state from the
// sandbox itself (identity, GitHub CLI and a pasted token, SSH keys, and the
// repositories); for an admin, only the coarse summary the sandbox reports.
import { CopyButton, ErrorMark, MiddleName, PathChip, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ArrowRight, KeyRound } from 'lucide-react';
import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { Link } from 'react-router-dom';
import { gitStateApi, type GitState } from '../../lib/gitStateApi';
import { threadsHref } from '../../lib/relayRoutes';
import { sandboxErrorText, type SandboxStatus } from '../../lib/sandboxApi';

const KINDS = { githubCli: 'sandboxes.credGithubCli', ssh: 'sandboxes.credSsh', credentialHelper: 'sandboxes.credHelper', savedToken: 'sandboxes.credSavedToken' } as const;

/** What an admin sees: whether an identity is set, which kinds of credential exist, how many repositories. No names. */
export function GitSummary({ status }: { status: SandboxStatus | null }) {
  useI18n();
  if (!status) return <p className="orgs-muted">{translate('sandboxes.statusUnknown')}</p>;
  const { git } = status;
  return <dl className="sandbox-facts" data-testid="sandbox-git-summary">
    <div className="sandbox-fact"><dt>{translate('sandboxes.gitIdentity')}</dt><dd>{translate(git.identity ? 'sandboxes.gitIdentitySet' : 'sandboxes.gitIdentityMissing')}</dd></div>
    <div className="sandbox-fact"><dt>{translate('sandboxes.gitCredentials')}</dt><dd>{git.credentials.length ? git.credentials.map((k) => translate(KINDS[k])).join(translate('sandboxes.listSeparator')) : translate('sandboxes.gitNoCredentials')}</dd></div>
    <div className="sandbox-fact"><dt>{translate('sandboxes.gitRepositories')}</dt><dd>{translate('sandboxes.repositoryCount', { count: git.repositories })}</dd></div>
  </dl>;
}

function IdentityForm({ deviceId, state, onSaved }: { deviceId: string; state: GitState; onSaved: () => void }) {
  useI18n();
  const [name, setName] = useState(state.identity.name ?? '');
  const [email, setEmail] = useState(state.identity.email ?? '');
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string>();
  // A reload after saving brings the device's values; the form follows them and keeps its "Saved".
  useEffect(() => { setName(state.identity.name ?? ''); setEmail(state.identity.email ?? ''); }, [state.identity.name, state.identity.email]);
  const changed = name.trim() !== (state.identity.name ?? '') || email.trim() !== (state.identity.email ?? '');
  const valid = ![name, email].some((v) => /[<>\r\n]/.test(v));
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!changed || !valid) return;
    setBusy(true); setError(undefined); setSaved(false);
    void gitStateApi.setIdentity(deviceId, { name: name.trim(), email: email.trim() }).then(() => { setSaved(true); onSaved(); })
      .catch((e: unknown) => setError(sandboxErrorText(e))).finally(() => setBusy(false));
  };
  return <form className="sandbox-form" onSubmit={submit} data-testid="sandbox-git-identity">
    <label>{translate('sandboxes.gitName')}<input className="relay-input" value={name} autoComplete="name" onChange={(e) => { setName(e.target.value); setSaved(false); }} /></label>
    <label>{translate('sandboxes.gitEmail')}<input className="relay-input" type="email" value={email} autoComplete="email" onChange={(e) => { setEmail(e.target.value); setSaved(false); }} /></label>
    {!valid ? <small className="sandbox-field-error">{translate('sandboxes.gitIdentityInvalid')}</small> : null}
    <div className="sandbox-form-actions">
      {saved ? <span className="orgs-saved" role="status">{translate('sandboxes.saved')}</span> : null}
      {error ? <ErrorMark message={error} /> : null}
      <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || !changed || !valid}>{translate('sandboxes.save')}</button>
    </div>
  </form>;
}

/**
 * Paste a GitHub token. It is sent only through the encrypted device channel
 * (`gitStateApi.saveGitHubToken`); the field is cleared once it is sent.
 */
function TokenForm({ deviceId, onSaved }: { deviceId: string; onSaved: () => void }) {
  useI18n();
  const [token, setToken] = useState('');
  const [host, setHost] = useState('');
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string>();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const value = token.trim();
    if (!value) return;
    setBusy(true); setError(undefined); setSaved(false);
    void gitStateApi.saveGitHubToken(deviceId, value, host.trim() || undefined).then(() => { setToken(''); setSaved(true); onSaved(); })
      .catch((e: unknown) => setError(sandboxErrorText(e))).finally(() => setBusy(false));
  };
  return <form className="sandbox-form" onSubmit={submit} data-testid="sandbox-git-token" autoComplete="off">
    <label>{translate('sandboxes.githubToken')}<input className="relay-input" type="password" value={token} autoComplete="off" spellCheck={false} onChange={(e) => { setToken(e.target.value); setSaved(false); }} /></label>
    <label>{translate('sandboxes.githubHost')}<input className="relay-input" value={host} placeholder="github.com" spellCheck={false} onChange={(e) => setHost(e.target.value)} /></label>
    <p className="settings-note">{translate('sandboxes.githubTokenNote')}</p>
    <div className="sandbox-form-actions">
      {saved ? <span className="orgs-saved" role="status">{translate('sandboxes.saved')}</span> : null}
      {error ? <ErrorMark message={error} /> : null}
      <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy || !token.trim()}>{translate('sandboxes.saveToken')}</button>
    </div>
  </form>;
}

/** The assignee's live view, read from the sandbox (owner-only routes). */
export function SandboxGitSection({ deviceId, onSignIn }: { deviceId: string; onSignIn: () => void }) {
  useI18n();
  const [state, setState] = useState<GitState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [busy, setBusy] = useState(false);
  const [keyError, setKeyError] = useState<string>();
  const reload = useCallback(() => setRevision((r) => r + 1), []);
  useEffect(() => {
    let active = true;
    gitStateApi.get(deviceId).then((next) => { if (active) { setState(next); setError(null); } }, (e: unknown) => { if (active) setError(sandboxErrorText(e)); });
    return () => { active = false; };
  }, [deviceId, revision]);
  if (!state) return error ? <p className="orgs-note">{translate('sandboxes.unavailable')}<ErrorMark message={error} onRetry={reload} /></p> : <div className="product-skeleton h-24 w-full" role="status" aria-busy="true" />;
  const generate = async (replace: boolean) => {
    if (replace && !await confirmAsync({ title: translate('sandboxes.replaceKeyTitle'), description: translate('sandboxes.replaceKeyBody'), confirmLabel: translate('sandboxes.replaceKey') })) return;
    setBusy(true); setKeyError(undefined);
    try { await gitStateApi.generateSshKey(deviceId, { comment: 'pockymoe-sandbox', ...(replace ? { replace } : {}) }); reload(); }
    catch (e) { setKeyError(sandboxErrorText(e)); }
    finally { setBusy(false); }
  };
  const gh = state.githubCli;
  const defaultKey = state.sshKeys.find((k) => k.path?.endsWith('id_ed25519.pub'));
  return <div className="sandbox-git" data-testid="sandbox-git-live">
    <div className="sandbox-subsection">
      <h4>{translate('sandboxes.gitIdentity')}</h4>
      <IdentityForm deviceId={deviceId} state={state} onSaved={reload} />
    </div>
    <div className="sandbox-subsection">
      <h4>{translate('sandboxes.githubTitle')}</h4>
      {gh.accounts.length ? <ul className="sandbox-list">{gh.accounts.map((a) => <li key={`${a.host}/${a.login}`} className="sandbox-list-row">
        <span className="sandbox-list-name">{a.login}</span><span className="orgs-muted">{a.host}</span>
        <span className="sandbox-signin" data-state={a.state === 'success' || a.active ? 'signedIn' : 'needed'}>{translate(a.active ? 'sandboxes.ghActive' : 'sandboxes.ghInactive')}</span>
      </li>)}</ul> : <p className="orgs-muted">{translate('sandboxes.ghNone')}</p>}
      <div className="sandbox-actions">
        <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" disabled={!gh.installed} onClick={onSignIn}>{translate('sandboxes.ghSignIn')}</button>
        {!gh.installed ? <ErrorMark kind="unavailable" message={translate('sandboxes.ghNotInstalled')} /> : null}
      </div>
      <details className="sandbox-token"><summary className="settings-summary">{translate('sandboxes.githubTokenToggle')}</summary><TokenForm deviceId={deviceId} onSaved={reload} /></details>
    </div>
    <div className="sandbox-subsection">
      <h4>{translate('sandboxes.sshTitle')}</h4>
      {state.sshKeys.length ? <ul className="sandbox-list">{state.sshKeys.map((k) => <li key={k.fingerprint} className="sandbox-list-row sandbox-key" data-testid="sandbox-ssh-key">
        <KeyRound size={14} aria-hidden className="orgs-muted" />
        <span className="sandbox-list-name">{k.comment || k.type}</span>
        <code className="sandbox-fingerprint" title={k.fingerprint}>{k.fingerprint}</code>
        <CopyButton value={k.publicKey} label={translate('sandboxes.copyPublicKey')} />
      </li>)}</ul> : <p className="orgs-muted">{translate('sandboxes.sshNone')}</p>}
      <div className="sandbox-actions">
        <button type="button" className={defaultKey ? 'relay-button-secondary min-h-10 px-4 text-sm' : 'relay-button-primary min-h-10 px-4 text-sm'} disabled={busy} onClick={() => void generate(!!defaultKey)}>
          {translate(defaultKey ? 'sandboxes.replaceKeyMenu' : 'sandboxes.generateKey')}</button>
        {keyError ? <ErrorMark message={keyError} /> : null}
      </div>
      <p className="settings-hint">{translate('sandboxes.sshHint')}</p>
    </div>
    <div className="sandbox-subsection">
      <h4>{translate('sandboxes.gitRepositories')}</h4>
      {state.repositories.length ? <ul className="sandbox-list sandbox-repos">{state.repositories.map((r) => <li key={r.path} className="sandbox-repo" data-testid="sandbox-repo">
        <div className="sandbox-repo-head">
          <MiddleName className="sandbox-list-name" name={r.label || r.path.split('/').pop() || r.path} />
          {r.branch ? <span className="orgs-chip">{r.branch}</span> : null}
          {r.readable === false ? <span className="orgs-muted">{translate('sandboxes.repoUnreadable')}</span> : <span className="orgs-muted">{repoStatus(r)}</span>}
          {r.workspaceId ? <Link className="orgs-link sandbox-repo-open" to={threadsHref(r.workspaceId, deviceId)}>{translate('devices.manageOpen')}<ArrowRight size={12} aria-hidden /></Link> : null}
        </div>
        <PathChip path={r.path} />
      </li>)}</ul> : <p className="orgs-muted">{translate('sandboxes.noRepositories')}</p>}
      {state.repositoriesTruncated ? <p className="settings-hint">{translate('sandboxes.repositoriesTruncated')}</p> : null}
    </div>
  </div>;
}

function repoStatus(r: GitState['repositories'][number]) {
  const parts: string[] = [];
  if (r.upstream) parts.push(translate('sandboxes.repoAheadBehind', { ahead: r.ahead ?? 0, behind: r.behind ?? 0 }));
  else parts.push(translate('sandboxes.repoNoUpstream'));
  if (r.dirty) parts.push(translate('sandboxes.repoDirty', { count: r.dirty }));
  if (r.lastCommitAt) parts.push(new Date(r.lastCommitAt).toLocaleDateString());
  return parts.join(' · ');
}
