import type { AutomationDto } from '@pockymoe/shared';
import type {
  NativeSubagentDto,
  ThreadDto,
  ThreadHistoryItemDto,
  ThreadTurnDto,
  WorkspaceDto,
} from '@pockymoe/shared';
import { translate } from '@pockymoe/thread-ui/i18n';
import { TOUR_HELPER_THREAD, TOUR_MAIN_THREAD } from './tourDevice';

/** The tour's sample project: two workspaces, three conversations and their files. */

export const SAMPLE_ROOT = '/home/you/projects';
export const DEMO_WORKSPACE = 'b1f3c6d0-7a2e-4c51-9a10-5a3f0e2c7d01';
export const DOCS_WORKSPACE = 'b1f3c6d0-7a2e-4c51-9a10-5a3f0e2c7d02';
export const MAIN_THREAD = TOUR_MAIN_THREAD;
export const HELPER_THREAD = TOUR_HELPER_THREAD;
export const DOCS_THREAD = 'c27d9e41-5b8a-4f3c-8e61-2d4b7a9c1e03';
export const SAMPLE_USER = { id: 'tour-user', username: 'you', email: 'you@example.com' };

const minutes = (count: number) => new Date(Date.now() - count * 60_000).toISOString();

export function sampleWorkspaces(): WorkspaceDto[] {
  return [
    { id: DEMO_WORKSPACE, hostId: 'tour', label: 'pockymoe-demo', absPath: `${SAMPLE_ROOT}/pockymoe-demo`, isFavorite: true, createdAt: minutes(60 * 24 * 3), lastOpenedAt: minutes(4) },
    { id: DOCS_WORKSPACE, hostId: 'tour', label: 'docs-site', absPath: `${SAMPLE_ROOT}/docs-site`, isFavorite: false, createdAt: minutes(60 * 24 * 2), lastOpenedAt: minutes(90) },
  ];
}

export function sampleFiles(): Record<string, Record<string, string>> {
  return {
    [DEMO_WORKSPACE]: {
      'README.md': '# pockymoe-demo\n\nA small sample project for the Pockymoe tour.\n\n- `src/auth/login.ts`: sign-in with retries\n- `src/app.ts`: the entry point\n- `tests/login.test.ts`: written by a helper agent\n',
      'package.json': '{\n  "name": "pockymoe-demo",\n  "private": true,\n  "scripts": {\n    "test": "vitest run"\n  }\n}\n',
      'src/app.ts': "import { login } from './auth/login';\n\nexport async function main() {\n  const session = await login({ user: 'demo', password: 'demo' });\n  console.log(`Signed in as ${session.user}`);\n}\n",
      'src/auth/login.ts': "import { request } from '../http';\n\nconst RETRIES = 2;\n\n/** Signs in, retrying once on a server error. */\nexport async function login(input: { user: string; password: string }) {\n  for (let attempt = 0; ; attempt += 1) {\n    const response = await request('/session', { method: 'POST', body: input });\n    if (response.ok) return response.json() as Promise<{ user: string; token: string }>;\n    if (response.status < 500 || attempt >= RETRIES) throw new Error(`login failed: ${response.status}`);\n  }\n}\n",
      'src/http.ts': "export function request(path: string, init: { method: string; body?: unknown }) {\n  return fetch(path, { method: init.method, body: JSON.stringify(init.body) });\n}\n",
      'tests/login.test.ts': "import { describe, expect, it, vi } from 'vitest';\nimport { login } from '../src/auth/login';\n\ndescribe('login', () => {\n  it('retries a server error', async () => {\n    const fetch = vi.fn()\n      .mockResolvedValueOnce({ ok: false, status: 500 })\n      .mockResolvedValueOnce({ ok: true, json: async () => ({ user: 'demo', token: 't' }) });\n    vi.stubGlobal('fetch', fetch);\n    await expect(login({ user: 'demo', password: 'demo' })).resolves.toMatchObject({ user: 'demo' });\n    expect(fetch).toHaveBeenCalledTimes(2);\n  });\n});\n",
      'docs/notes.md': '# Notes\n\nEdit this file in the tour: it lives only in this browser tab.\n',
    },
    [DOCS_WORKSPACE]: {
      'index.md': '# Docs\n\nWelcome to the sample documentation site.\n',
      'guide/getting-started.md': '# Getting started\n\n1. Add a device.\n2. Add a workspace.\n3. Start a conversation.\n',
    },
  };
}

function thread(input: Partial<ThreadDto> & Pick<ThreadDto, 'id' | 'workspaceId' | 'title'>): ThreadDto {
  return {
    provider: 'codex',
    providerSessionId: null,
    source: 'supervisor',
    model: 'gpt-5.4',
    reasoningEffort: 'medium',
    collaborationMode: 'default',
    approvalMode: 'yolo',
    status: 'idle',
    summaryText: null,
    lastError: null,
    activeTurnId: null,
    isLoaded: true,
    isPinned: false,
    createdAt: minutes(60 * 5),
    updatedAt: minutes(5),
    lastTurnStartedAt: minutes(12),
    lastTurnCompletedAt: minutes(5),
    lineageDepth: 0,
    ...input,
  } as ThreadDto;
}

export function sampleThreads(): ThreadDto[] {
  return [
    thread({ id: MAIN_THREAD, workspaceId: DEMO_WORKSPACE, title: translate('tour.sample.mainTitle'), descendantCount: 1 } as Partial<ThreadDto> & Pick<ThreadDto, 'id' | 'workspaceId' | 'title'>),
    thread({
      id: HELPER_THREAD, workspaceId: DEMO_WORKSPACE, title: translate('tour.sample.helperTitle'),
      provider: 'claude', model: 'claude-sonnet-5-5', parentThreadId: MAIN_THREAD, rootThreadId: MAIN_THREAD,
      lineageDepth: 1, agentName: 'tester', createdAt: minutes(11), lastTurnStartedAt: minutes(11), lastTurnCompletedAt: minutes(7), updatedAt: minutes(7),
    } as Partial<ThreadDto> & Pick<ThreadDto, 'id' | 'workspaceId' | 'title'>),
    thread({ id: DOCS_THREAD, workspaceId: DOCS_WORKSPACE, title: translate('tour.sample.docsTitle'), createdAt: minutes(60 * 30), lastTurnStartedAt: minutes(95), lastTurnCompletedAt: minutes(90), updatedAt: minutes(90) }),
  ];
}

const output = (command: string, text: string) =>
  `Tool: exec_command\n\nKind: execute\n\nStatus: completed\n\nInput:\n${JSON.stringify({ cmd: command })}\n\nOutput:\n${JSON.stringify(text)}`;

function command(id: string, cmd: string, out: string, at: string): ThreadHistoryItemDto {
  return { id, kind: 'commandExecution', status: 'completed', text: cmd, detailText: output(cmd, out), createdAt: at };
}

const LOGIN_DIFF = `--- a/src/auth/login.ts
+++ b/src/auth/login.ts
@@ -1,9 +1,12 @@
 import { request } from '../http';

+const RETRIES = 2;
+
-/** Signs in. */
+/** Signs in, retrying once on a server error. */
 export async function login(input: { user: string; password: string }) {
-  const response = await request('/session', { method: 'POST', body: input });
-  if (!response.ok) throw new Error('login failed');
-  return response.json();
+  for (let attempt = 0; ; attempt += 1) {
+    const response = await request('/session', { method: 'POST', body: input });
+    if (response.ok) return response.json() as Promise<{ user: string; token: string }>;
+    if (response.status < 500 || attempt >= RETRIES) throw new Error(\`login failed: \${response.status}\`);
+  }
 }`;

const WAKE_HEADER = '[Pockymoe wake: the delegates you registered a wake for have settled]\n';

function helperReport() {
  return translate('tour.sample.helperReport');
}

export function sampleTurns(): Record<string, ThreadTurnDto[]> {
  const ask = translate('tour.sample.mainPrompt');
  const taskText = translate('tour.sample.helperTask');
  const create = `pockymoe thread create --provider claude --title "${translate('tour.sample.helperTitle')}" --text-file task.md --wake`;
  const delegated = `{"threadId":"${HELPER_THREAD}","title":"${translate('tour.sample.helperTitle')}","status":"running","wake":"registered"}`;
  const task: ThreadTurnDto = {
    id: 'tour-turn-task', status: 'completed', startedAt: minutes(13), completedAt: minutes(10), error: null, model: 'gpt-5.4',
    items: [
      { id: 'tour-turn-task:user', kind: 'userMessage', origin: 'user', text: ask, createdAt: minutes(13) },
      { id: 'tour-turn-task:plan', kind: 'agentMessage', responsePhase: 'commentary', status: 'completed', text: translate('tour.sample.readCurrentCode'), createdAt: minutes(13) },
      command('tour-turn-task:rg', 'rg -n "login" src', 'src/app.ts:1:import { login } from \'./auth/login\';\nsrc/auth/login.ts:4:export async function login(', minutes(13)),
      { id: 'tour-turn-task:edit', kind: 'fileChange', status: 'completed', text: 'src/auth/login.ts', previewText: 'src/auth/login.ts', changedFiles: 1, addedLines: 7, removedLines: 4, detailText: LOGIN_DIFF, createdAt: minutes(12) },
      command('tour-turn-task:delegate', create, delegated, minutes(11)),
      { id: 'tour-turn-task:handoff', kind: 'agentMessage', responsePhase: 'commentary', status: 'completed', text: translate('tour.sample.handedOff'), createdAt: minutes(11) },
    ],
  };
  const report = helperReport();
  const envelope = `${WAKE_HEADER}- tester (${HELPER_THREAD}): idle\n  closing message: ${report}\n\nVerify results before acting on them. Full transcripts: pockymoe transcript ID --limit 1`;
  const wake: ThreadTurnDto = {
    id: 'tour-turn-wake', status: 'completed', startedAt: minutes(7), completedAt: minutes(5), error: null, model: 'gpt-5.4',
    items: [
      { id: 'tour-turn-wake:user', kind: 'userMessage', origin: 'peer', text: envelope, createdAt: minutes(7),
        peerWork: { taskTurnId: task.id, messages: [{ id: 'tour-wake:tester', name: 'tester', fromThreadId: HELPER_THREAD, kind: 'result', subject: 'idle', text: report }] } },
      { id: 'tour-turn-wake:check', kind: 'agentMessage', responsePhase: 'commentary', status: 'completed', text: translate('tour.sample.checkReport'), createdAt: minutes(6) },
      command('tour-turn-wake:test', 'npm test', ' ✓ tests/login.test.ts (3 tests) 12ms\n\n Test Files  1 passed (1)\n      Tests  3 passed (3)', minutes(6)),
      { id: 'tour-turn-wake:final', kind: 'agentMessage', responsePhase: 'final', status: 'completed', createdAt: minutes(5), text: translate('tour.sample.mainFinal') },
    ],
  };
  const helper: ThreadTurnDto = {
    id: 'tour-turn-helper', status: 'completed', startedAt: minutes(11), completedAt: minutes(7), error: null, model: 'claude-sonnet-5-5',
    items: [
      { id: 'tour-turn-helper:user', kind: 'userMessage', origin: 'peer', createdAt: minutes(11),
        text: `[Pockymoe task from thread ${MAIN_THREAD} | ${translate('tour.sample.helperTaskTitle')}]\n${taskText}` },
      command('tour-turn-helper:read', 'cat src/auth/login.ts', 'export async function login(input) { … }', minutes(10)),
      { id: 'tour-turn-helper:edit', kind: 'fileChange', status: 'completed', text: 'tests/login.test.ts', previewText: 'tests/login.test.ts', changedFiles: 1, addedLines: 14, removedLines: 0,
        detailText: '--- /dev/null\n+++ b/tests/login.test.ts\n@@ -0,0 +1,14 @@\n+import { describe, expect, it, vi } from \'vitest\';\n+import { login } from \'../src/auth/login\';\n+\n+describe(\'login\', () => {\n+  it(\'retries a server error\', async () => {\n+    …\n+  });\n+});', createdAt: minutes(9) },
      command('tour-turn-helper:test', 'npx vitest run', ' Test Files  1 passed (1)\n      Tests  3 passed (3)', minutes(8)),
      { id: 'tour-turn-helper:final', kind: 'agentMessage', responsePhase: 'final', status: 'completed', text: report, createdAt: minutes(7) },
    ],
  };
  const docs: ThreadTurnDto = {
    id: 'tour-turn-docs', status: 'completed', startedAt: minutes(95), completedAt: minutes(90), error: null, model: 'gpt-5.4',
    items: [
      { id: 'tour-turn-docs:user', kind: 'userMessage', origin: 'user', text: translate('tour.sample.docsPrompt'), createdAt: minutes(95) },
      { id: 'tour-turn-docs:edit', kind: 'fileChange', status: 'completed', text: 'guide/getting-started.md', previewText: 'guide/getting-started.md', changedFiles: 1, addedLines: 5, removedLines: 0, detailText: '--- /dev/null\n+++ b/guide/getting-started.md\n@@ -0,0 +1,5 @@\n+# Getting started\n+\n+1. Add a device.\n+2. Add a workspace.\n+3. Start a conversation.', createdAt: minutes(92) },
      { id: 'tour-turn-docs:final', kind: 'agentMessage', responsePhase: 'final', status: 'completed', text: translate('tour.sample.docsFinal'), createdAt: minutes(90) },
    ],
  };
  return { [MAIN_THREAD]: [task, wake], [HELPER_THREAD]: [helper], [DOCS_THREAD]: [docs] };
}

export function sampleAutomations(): Record<string, AutomationDto[]> {
  return {
    [MAIN_THREAD]: [{
      id: 'tour-automation-nightly', threadId: MAIN_THREAD, sourceKind: 'supervisor',
      definition: { name: translate('tour.sample.nightlyTests'), trigger: { kind: 'interval', everySeconds: 86_400 }, action: { kind: 'prompt', text: translate('tour.sample.nightlyPrompt') } },
      state: 'enabled', nextRunAt: new Date(Date.now() + 6 * 3_600_000).toISOString(), createdAt: minutes(60 * 24), updatedAt: minutes(60 * 24), pendingCount: 0, missedCount: 0, error: null,
    }],
  };
}

export function sampleSubagents(): Record<string, NativeSubagentDto[]> {
  return {
    [MAIN_THREAD]: [{
      id: 'tour-subagent-explore', name: 'explore', status: 'completed', startedAt: minutes(13), completedAt: minutes(12), parentToolCallId: null,
      provider: 'codex', nativeSessionId: null, model: 'gpt-5.4-mini', prompt: translate('tour.sample.subagentPrompt'),
      updatedAt: minutes(12), latestActivity: translate('tour.sample.subagentActivity'), tokenUsage: null, priceEstimate: null, activityCount: 3, detailsAvailable: false,
    }],
  };
}

/** What the sample agent answers a new prompt with: progress, one command, a reply. */
export function scriptedReply(prompt: string) {
  return {
    commentary: translate('tour.sample.agentCommentary'),
    command: 'ls src',
    commandOutput: 'app.ts  auth  http.ts',
    answer: translate('tour.sample.agentReply', { prompt: prompt.slice(0, 80) }),
  };
}
