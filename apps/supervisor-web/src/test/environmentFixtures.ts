import type {
  DokployStatusDto,
  EnvironmentConnectionDto,
  EnvironmentDto,
  EnvironmentRequestDto,
  EnvironmentsDto,
  HarnessSignInOptionDto,
} from '../lib/environmentApi';

export const environmentConnection: EnvironmentConnectionDto = {
  id: 'dokploy-local', name: 'Local Dokploy', baseUrl: 'https://dokploy.example.test', configured: true,
  dokployEnvironmentId: 'development', image: 'example/agent:1.0', storageNode: 'local', dockerHost: null,
  allowedRoots: ['/projects'], cpuLimit: 2, memoryLimitBytes: 2 * 1024 ** 3, pidsLimit: 512, nofileLimit: 1024,
};
export const isolatedEnvironment: EnvironmentDto = {
  id: 'env-one', name: 'Feature worktree', connectionId: 'dokploy-local', provider: 'dokploy', threadId: 'thread-one',
  workspaceId: 'workspace-one', createdBy: 'owner',
  generation: 1, state: 'stopped', workspacePath: '/projects/pockymoe', worktreePath: '/projects/pockymoe.worktrees/feature',
  mounts: [{ source: '/projects/pockymoe.worktrees/feature', target: '/workspace', readOnly: false }],
  extraMounts: [], signInMounts: [],
  limits: { cpu: 2, memoryBytes: 2 * 1024 ** 3, pids: 512, nofile: 1024 }, observedLimits: null, diskQuotaSupported: false,
  createdAt: '2026-11-07T00:00:00Z', updatedAt: '2026-11-07T00:00:00Z',
};
export const environmentsFixture = (): EnvironmentsDto => ({
  connections: [structuredClone(environmentConnection)], environments: [structuredClone(isolatedEnvironment)],
  budget: { maxRunning: 3, maxCpu: 8, maxMemoryBytes: 8 * 1024 ** 3, reservedCpu: 1, reservedMemoryBytes: 1024 ** 3 },
});

export const dokployStatusFixture = (overrides: Partial<DokployStatusDto> = {}): DokployStatusDto => ({
  state: 'running',
  dockerAvailable: true,
  dockerError: null,
  storageDriver: 'overlayfs',
  diskQuotaSupported: false,
  hostCpus: 8,
  hostMemoryBytes: 16 * 1024 ** 3,
  version: 'v0.30.6',
  supportedVersionRange: '>=0.30.0, <0.31.0',
  recommendedVersion: 'v0.30.6',
  updateAvailable: false,
  detectedVia: 'localDocker',
  localUrl: 'http://127.0.0.1:3000',
  serviceName: 'dokploy',
  connected: true,
  connectedConnectionId: 'dokploy-local',
  defaultImage: 'pockymoe-environment-api:2026-11-07',
  defaultImagePulled: true,
  defaultAllowedRoots: ['/projects'],
  defaultLimits: { cpu: 2, memoryBytes: 2 * 1024 ** 3, pids: 512, nofile: 1024 },
  canInstall: false,
  installCommand: 'curl -sSL https://dokploy.com/install.sh | sh',
  canUpdate: true,
  updateCommand: 'docker service update --force --image dokploy/dokploy:v0.30.6 dokploy',
  pullImageCommand: 'docker image pull pockymoe-environment-api:2026-11-07',
  job: null,
  ...overrides,
});

export const signInOptionsFixture = (): HarnessSignInOptionDto[] => [
  {
    id: 'codex',
    name: 'Codex',
    installed: true,
    supported: true,
    available: true,
    sourcePath: '/home/owner/.codex',
    targetPath: '/credentials/codex',
    readOnlySufficient: true,
    readOnlyMode: true,
    readOnlyOptionAvailable: true,
    readOnlySourcePath: '/home/owner/.codex/auth.json',
    readOnlyTargetPath: '/pockymoe/state/codex/auth.json',
    environmentVariables: ['CODEX_HOME'],
    egressHosts: [],
    inDefaultImage: true,
    noteKey: 'codexSignIn',
    detail: null,
  },
  {
    id: 'claude',
    name: 'Claude Code',
    installed: true,
    supported: true,
    available: true,
    sourcePath: '/home/owner/.claude',
    targetPath: '/credentials/claude',
    readOnlySufficient: true,
    readOnlyMode: true,
    readOnlyOptionAvailable: true,
    readOnlySourcePath: '/home/owner/.claude/.credentials.json',
    readOnlyTargetPath: '/pockymoe/state/claude/.credentials.json',
    environmentVariables: ['CLAUDE_CONFIG_DIR'],
    egressHosts: [],
    inDefaultImage: true,
    noteKey: 'claudeSignIn',
    detail: null,
  },
  {
    id: 'antigravity',
    name: 'Antigravity',
    installed: true,
    supported: false,
    available: false,
    sourcePath: null,
    targetPath: null,
    readOnlySufficient: false,
    readOnlyMode: false,
    readOnlyOptionAvailable: false,
    readOnlySourcePath: null,
    readOnlyTargetPath: null,
    environmentVariables: [],
    egressHosts: [],
    inDefaultImage: false,
    noteKey: 'keyringUnsupported',
    detail: 'Antigravity stores sign-in tokens in the OS keyring/Keychain.',
  },
];

const sshOption = (name: string, overrides: Partial<HarnessSignInOptionDto> = {}): HarnessSignInOptionDto => ({
  id: 'ssh',
  name: 'SSH key',
  installed: true,
  supported: true,
  available: true,
  sourcePath: `/home/owner/.ssh/${name}`,
  targetPath: '/credentials/ssh/id',
  readOnlySufficient: true,
  readOnlyMode: true,
  readOnlyOptionAvailable: false,
  readOnlySourcePath: `/home/owner/.ssh/${name}`,
  readOnlyTargetPath: '/credentials/ssh/id',
  environmentVariables: [],
  egressHosts: [],
  inDefaultImage: true,
  noteKey: 'sshKey',
  detail: null,
  keyPath: `/home/owner/.ssh/${name}`,
  fingerprint: `SHA256:${name}Fingerprint0123456789abcdefABCDEF012345`,
  ...overrides,
});

/** Two usable keys and one with loose permissions, as discovery lists them. */
export const sshSignInOptionsFixture = (): HarnessSignInOptionDto[] => [
  sshOption('id_ed25519'),
  sshOption('id_ecdsa'),
  sshOption('id_rsa', {
    available: false,
    noteKey: 'sshKeyUnusable',
    readOnlySourcePath: null,
    detail: 'the SSH key can be read by other users; run chmod 600 on it first',
  }),
];

/** No key in ~/.ssh: one unavailable option. */
export const sshMissingSignInOptionFixture = (): HarnessSignInOptionDto[] => [
  sshOption('', { available: false, noteKey: 'sshKeyMissing', sourcePath: '/home/owner/.ssh', readOnlySourcePath: null, keyPath: null, fingerprint: null }),
];

export function requestFixture(): EnvironmentRequestDto {
  return { id: 'request-one', threadId: 'thread-one', digest: 'a'.repeat(64), state: 'pending', environmentId: null, lastError: null, approvedAt: null, continuationQueued: false, createdAt: '2026-11-07T00:00:00Z', updatedAt: '2026-11-07T00:00:00Z',
    spec: { connection: environmentConnection, threadId: 'thread-one', workspaceId: 'workspace-one', workspacePath: '/projects/original', workingPath: '/outside/linked-worktree', harness: 'codex', model: 'preserved-model', reasoningEffort: 'max', name: 'Agent proposal', limits: isolatedEnvironment.limits, egressHosts: [], authentication: { codex: 'nativeFile', claude: 'apiBroker' },
      credentialMounts: [{ source: '/private/native-codex', target: '/credentials/codex', readOnly: false, purpose: 'codex', environment: { CODEX_HOME: '/credentials/codex' } }, { source: '/private/service-file', target: '/credentials/service-file', readOnly: true, purpose: 'generic', environment: {} }], credentialMountKinds: ['directory', 'file'], handoff: 'Keep the original owner constraint. Continue the unfinished work.', migration: 'sameThreadFreshSession' } };
}
