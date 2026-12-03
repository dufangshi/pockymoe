// A sandbox's git state as an admin sees it (design §7): only the coarse
// summary the sandbox reports. Its assignee gets the live state and controls
// from the shared setup panel (`../deviceSetup/GitSetupSection`).
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { type SandboxStatus } from '../../lib/sandboxApi';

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
