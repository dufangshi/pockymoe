import type {
  AgentSubscriptionUsageDto,
  ContextInspectionSnapshotDto,
  ThreadContextInspectionDto,
  ThreadContextUsageDto,
} from '../../../../packages/shared/src/index';

/** Recorded from real sessions: Claude CLI 2.1.316 at 32.9k of 1M (paths anonymized)
    and Codex 0.165.0 at 57.2k of 828.4k. Each scenario's title says what is recorded
    and what is demo data: `high`, `moved-on` and `unsupported` have made-up numbers,
    to reach what those sessions did not. */
const ago = (seconds: number) => new Date(Date.now() - seconds * 1000).toISOString();
const claudeUsed = [
  { id: 'system_prompt', label: 'System prompt', kind: 'used', tokens: 2334 },
  { id: 'system_tools', label: 'System tools', kind: 'used', tokens: 9961 },
  { id: 'mcp_instructions', label: 'MCP server instructions', kind: 'used', tokens: 717 },
  { id: 'memory_files', label: 'Memory files', kind: 'used', tokens: 1529 },
  { id: 'skills', label: 'Skills', kind: 'used', tokens: 2309 },
  { id: 'messages', label: 'Messages', kind: 'used', tokens: 16048 },
] as const;
const claudeGroups: ContextInspectionSnapshotDto['groups'] = [
  { id: 'mcp_tools', label: 'MCP tools', items: [
    { name: "mcp__claude_ai_Claude_Docs__batch", tokens: 162, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__create", tokens: 252, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__delete", tokens: 326, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__export", tokens: 496, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__guide", tokens: 206, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__query", tokens: 179, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__read", tokens: 320, source: "claude_ai_Claude_Docs", loaded: false },
    { name: "mcp__claude_ai_Claude_Docs__update", tokens: 293, source: "claude_ai_Claude_Docs", loaded: false },
  ] },
  { id: 'memory_files', label: 'Memory files', items: [
    { name: "/home/me/my-project/CLAUDE.md", path: "/home/me/my-project/CLAUDE.md", tokens: 1347, source: "Project" },
    { name: "/home/me/my-project/packages/app/CLAUDE.md", path: "/home/me/my-project/packages/app/CLAUDE.md", tokens: 49, source: "Project" },
    { name: "/home/me/.claude/projects/my-project/memory/MEMORY.md", path: "/home/me/.claude/projects/my-project/memory/MEMORY.md", tokens: 133, source: "AutoMem" },
  ] },
  { id: 'mcp_instructions', label: 'MCP instructions', items: [
    { name: "claude.ai Claude Docs", tokens: 717 },
  ] },
  { id: 'skills', label: 'Skills', items: [
    { name: "context-probe", tokens: 28, source: "projectSettings" },
    { name: "dataviz", tokens: 482, source: "built-in" },
    { name: "update-config", tokens: 236, source: "built-in" },
    { name: "keybindings-help", tokens: 83, source: "built-in" },
    { name: "code-review", tokens: 402, source: "built-in" },
    { name: "simplify", tokens: 63, source: "built-in" },
    { name: "fewer-permission-prompts", tokens: 64, source: "built-in" },
    { name: "loop", tokens: 115, source: "built-in" },
    { name: "schedule", tokens: 127, source: "built-in" },
    { name: "claude-api", tokens: 361, source: "built-in" },
    { name: "workflow-authoring", tokens: 84, source: "built-in" },
    { name: "run", tokens: 123, source: "built-in" },
    { name: "plugin-authoring", tokens: 89, source: "built-in" },
    { name: "init", tokens: 22, source: "built-in" },
    { name: "security-review", tokens: 30, source: "built-in" },
  ] },
];
const claude = (source: 'claudeSummary' | 'claudeFull'): ContextInspectionSnapshotDto => ({
  provider: 'claude',
  model: 'claude-opus-5-5',
  source,
  precision: source === 'claudeFull' ? 'reported' : 'estimated',
  usedTokens: 32898,
  windowTokens: 1_000_000,
  updatedAt: ago(14),
  autoCompactThreshold: 967_000,
  autoCompactEnabled: true,
  categories: [
    ...claudeUsed.map(entry => ({ ...entry, precision: source === 'claudeFull' ? 'reported' as const : 'estimated' as const })),
    { id: 'autocompact_buffer', label: 'Autocompact buffer', kind: 'buffer', tokens: 33000 },
    { id: 'free_space', label: 'Free space', kind: 'free', tokens: 934102 },
    { id: 'system_tools_deferred', label: 'System tools (deferred)', kind: 'deferred', tokens: 15579 },
    { id: 'mcp_tools_deferred', label: 'MCP tools (deferred)', kind: 'deferred', tokens: 2234 },
  ],
  groups: claudeGroups,
});
const codex: ContextInspectionSnapshotDto = {
  provider: 'codex',
  model: 'gpt-6.1-sol',
  source: 'codexTrace',
  precision: 'estimated',
  usedTokens: 57159,
  windowTokens: 828_400,
  updatedAt: ago(3),
  categories: [
    { id: 'messages', kind: 'used', tokens: 26050, precision: 'estimated' },
    { id: 'memory_files', kind: 'used', tokens: 874, precision: 'estimated' },
    { id: 'skills', kind: 'used', tokens: 14474, precision: 'estimated' },
    { id: 'system_prompt', kind: 'used', tokens: 5298, precision: 'estimated' },
    { id: 'system_tools', kind: 'used', tokens: 7206, precision: 'estimated' },
    { id: 'unattributed', kind: 'used', tokens: 3257, precision: 'estimated' },
    { id: 'free_space', kind: 'free', tokens: 771241 },
  ],
  groups: [{ id: 'system_tools', items: [
    { name: "functions", tokens: 4813 },
    { name: "collaboration", tokens: 1194 },
    { name: "mcp__cua_repl", tokens: 1087 },
    { name: "clock", tokens: 112 },
  ] }],
};
const high: ContextInspectionSnapshotDto = {
  ...claude('claudeFull'),
  usedTokens: 171_000,
  windowTokens: 200_000,
  autoCompactThreshold: 167_000,
  categories: [
    { id: 'system_prompt', label: 'System prompt', kind: 'used', tokens: 2334, precision: 'reported' },
    { id: 'system_tools', label: 'System tools', kind: 'used', tokens: 9961, precision: 'reported' },
    { id: 'mcp_tools', label: 'MCP tools', kind: 'used', tokens: 12340, precision: 'reported' },
    { id: 'memory_files', label: 'Memory files', kind: 'used', tokens: 6210, precision: 'reported' },
    { id: 'skills', label: 'Skills', kind: 'used', tokens: 4309, precision: 'reported' },
    { id: 'custom_agents', label: 'Custom agents', kind: 'used', tokens: 1846, precision: 'reported' },
    { id: 'messages', label: 'Messages', kind: 'used', tokens: 134000, precision: 'reported' },
    { id: 'autocompact_buffer', label: 'Autocompact buffer', kind: 'buffer', tokens: 29000, precision: 'reported' },
    { id: 'free_space', label: 'Free space', kind: 'free', tokens: 0, precision: 'reported' },
    { id: 'system_tools_deferred', label: 'System tools (deferred)', kind: 'deferred', tokens: 15579, precision: 'reported' },
  ],
};
// Synthetic regression for media-heavy Codex requests: native occupancy stays
// at 62.8% while only readable content contributes to the local categories.
const codexMedia: ContextInspectionSnapshotDto = {
  ...codex, usedTokens: 520_300,
  categories: [
    { id: 'system_prompt', kind: 'used', tokens: 5_306 },
    { id: 'system_tools', kind: 'used', tokens: 6_121 },
    { id: 'mcp_tools', kind: 'used', tokens: 2_485 },
    { id: 'memory_files', kind: 'used', tokens: 863 },
    { id: 'skills', kind: 'used', tokens: 8_046 },
    { id: 'messages', kind: 'used', tokens: 280_822 },
    { id: 'unattributed', kind: 'used', tokens: 216_657 },
    { id: 'free_space', kind: 'free', tokens: 308_100 },
  ],
};
const codexMismatch: ContextInspectionSnapshotDto = {
  ...codexMedia, compositionTokens: 540_300, attributionDeltaTokens: -20_000,
  categories: codexMedia.categories.filter(entry => entry.id !== 'unattributed')
    .map(entry => entry.id === 'messages' ? { ...entry, tokens: 517_479 } : entry),
};
// Recorded from the isolated native DSH scripted-provider integration.
const dsh: ContextInspectionSnapshotDto = {
  provider: "deepseek",
  model: "research",
  source: "dshProjection",
  precision: "estimated",
  usedTokens: 15442,
  windowTokens: 128000,
  stale: false,
  autoCompactEnabled: true,
  autoCompactThreshold: 102400,
  compositionTokens: 12937,
  attributionDeltaTokens: 2505,
  updatedAt: ago(2),
  categories: [
    {"id": "memory_files", "kind": "used", "precision": "estimated", "tokens": 966},
    {"id": "messages", "kind": "used", "precision": "estimated", "tokens": 4307},
    {"id": "runtime_context", "kind": "used", "precision": "estimated", "tokens": 106},
    {"id": "skills", "kind": "used", "precision": "estimated", "tokens": 231},
    {"id": "system_prompt", "kind": "used", "precision": "estimated", "tokens": 1140},
    {"id": "tools", "kind": "used", "precision": "estimated", "tokens": 6187},
    {"id": "free_space", "kind": "free", "tokens": 112558},
  ],
  groups: [
    { id: "memory_files", items: [
      {"name": "AGENTS.md", "path": "AGENTS.md", "tokens": 966},
    ] },
    { id: "runtime_context", items: [
      {"name": "sandbox:policy, approval:policy", "tokens": 106},
    ] },
    { id: "skills", items: [
      {"name": "skill-catalog", "tokens": 231},
    ] },
    { id: "tools", items: [
      {"name": "bash", "tokens": 811},
      {"name": "create_goal", "tokens": 175},
      {"name": "edit", "tokens": 268},
      {"name": "exit_plan_mode", "tokens": 138},
      {"name": "get_goal", "tokens": 80},
      {"name": "glob", "tokens": 231},
      {"name": "grep", "tokens": 192},
      {"name": "interrupt_agent", "tokens": 178},
      {"name": "job_kill", "tokens": 115},
      {"name": "job_list", "tokens": 42},
      {"name": "job_output", "tokens": 208},
      {"name": "list_agents", "tokens": 338},
      {"name": "ralph", "tokens": 207},
      {"name": "read", "tokens": 110},
      {"name": "read_image", "tokens": 190},
      {"name": "send_message", "tokens": 189},
      {"name": "skill", "tokens": 94},
      {"name": "subagent", "tokens": 364},
      {"name": "subagent_fork", "tokens": 282},
      {"name": "todo_write", "tokens": 336},
      {"name": "update_goal", "tokens": 286},
      {"name": "web_fetch", "tokens": 61},
      {"name": "web_search", "tokens": 100},
      {"name": "workflow", "tokens": 997},
      {"name": "write", "tokens": 194},
    ] },
  ],
};
const usage = (used: number, window: number, seconds = 14, details?: ContextInspectionSnapshotDto): ThreadContextUsageDto => ({
  availability: 'available', tokensInContextWindow: used, modelContextWindow: window,
  remainingPercent: Math.round(100 * Math.max(0, window - used) / window), updatedAt: ago(seconds), ...(details ? { details } : {}),
});
const answer = (snapshot: ContextInspectionSnapshotDto | null, extra: Partial<ThreadContextInspectionDto> = {}): ThreadContextInspectionDto =>
  ({ enabled: true, supported: true, availability: 'available', snapshot, ...extra });

export interface ContextPreviewScenario {
  id: string;
  title: string;
  model: { id: string; name: string; agent: string };
  usage: ThreadContextUsageDto | null;
  subscriptionUsage?: AgentSubscriptionUsageDto | null;
  /** What GET /context answers, by `detail`; `pending` never answers, `error` is a 500. */
  summary: ThreadContextInspectionDto | 'pending' | 'error';
  full?: ThreadContextInspectionDto | 'error';
  settingsEnabled?: boolean;
}

const claudeModel = { id: 'claude-opus-5-5', name: 'Opus 5.5', agent: 'claude' };
const codexModel = { id: 'gpt-6.1-sol', name: 'GPT-6.1 Sol', agent: 'codex' };
const antigravitySubscription: AgentSubscriptionUsageDto = {
  provider: 'antigravity',
  authKind: 'subscription',
  observedAt: ago(15),
  stale: false,
  groups: [
    {
      id: 'gemini',
      label: 'Gemini Models',
      models: ['Gemini 4 Neon', 'Gemini 4 Carbon', 'Gemini 4 Argon', 'Gemini 4 Hydrogen', 'Orchestrator (Neon)', 'Orchestrator (Carbon)', 'Orchestrator (Argon)', 'Gemini 3.8 Flash'],
    },
    {
      id: '3p',
      label: 'Claude and GPT models',
      models: ['Claude Opus 5.5', 'Claude Sonnet 5.5', 'GPT-OSS 120B'],
    },
  ],
  windows: [
    { id: 'gemini-5h', durationMinutes: 300, label: '5h', usedPercent: 18, resetsAt: new Date(Date.now() + (4 * 60 + 46) * 60_000).toISOString(), group: 'gemini', groupLabel: 'Gemini Models' },
    { id: 'gemini-weekly', durationMinutes: 10080, label: '7d', usedPercent: 3, resetsAt: new Date(Date.now() + (6 * 24 + 23) * 3_600_000).toISOString(), group: 'gemini', groupLabel: 'Gemini Models' },
    { id: '3p-5h', durationMinutes: 300, label: '5h', usedPercent: 0, resetsAt: null, group: '3p', groupLabel: 'Claude and GPT models' },
    { id: '3p-weekly', durationMinutes: 10080, label: '7d', usedPercent: 0, resetsAt: null, group: '3p', groupLabel: 'Claude and GPT models' },
  ],
};
export const contextPreviewScenarios: ContextPreviewScenario[] = [
  { id: 'antigravity', title: 'Antigravity · Grouped subscription usage (Gemini active)', model: { id: 'gemini-4-neon', name: 'Gemini 4 Neon', agent: 'antigravity' }, usage: usage(42_000, 1_000_000, 6), subscriptionUsage: antigravitySubscription, summary: answer(null), settingsEnabled: true },
  { id: 'antigravity-3p', title: 'Antigravity · Grouped subscription usage (Claude and GPT active)', model: { id: 'claude-opus-5-5', name: 'Claude Opus 5.5', agent: 'antigravity' }, usage: usage(42_000, 1_000_000, 6), subscriptionUsage: antigravitySubscription, summary: answer(null), settingsEnabled: true },
  { id: 'codex-media', title: 'Regression demo · Codex media bytes excluded, native occupancy 62.8%', model: codexModel, usage: usage(520_300, 828_400, 3, codexMedia), summary: answer(codexMedia), settingsEnabled: true },
  { id: 'codex-mismatch', title: 'Regression demo · Codex tokenizer mismatch kept separate', model: codexModel, usage: usage(520_300, 828_400, 3, codexMismatch), summary: answer(codexMismatch), settingsEnabled: true },
  { id: 'dsh', title: 'Recorded · DSH native composition and projected occupancy (scripted provider)', model: { id: '["context-research","research"]', name: 'DSH · Research', agent: 'deepseek' }, usage: usage(dsh.usedTokens, dsh.windowTokens, 2, dsh), summary: answer(dsh), settingsEnabled: true },
  { id: 'claude-summary', title: 'Recorded · Claude summary, Full count available', model: claudeModel, usage: usage(32898, 1_000_000, 14, claude('claudeSummary')), summary: answer(claude('claudeSummary')), full: answer({ ...claude('claudeFull'), updatedAt: ago(0) }), settingsEnabled: true },
  { id: 'claude-full', title: 'Recorded · Claude full count', model: claudeModel, usage: usage(32898, 1_000_000, 14, claude('claudeFull')), summary: answer(claude('claudeFull')), full: answer({ ...claude('claudeFull'), updatedAt: ago(0) }), settingsEnabled: true },
  { id: 'codex', title: 'Recorded · Codex local estimate with unattributed', model: codexModel, usage: usage(57159, 828_400, 3, codex), summary: answer(codex), settingsEnabled: true },
  { id: 'high', title: 'Demo data · Claude 86%, past the auto-compact mark', model: claudeModel, usage: usage(171_000, 200_000, 8, high), summary: answer(high), settingsEnabled: true },
  { id: 'waiting', title: 'Demo state, recorded total · On, no request analyzed yet', model: codexModel, usage: usage(45391, 828_400), summary: answer(null), settingsEnabled: true },
  { id: 'stale', title: 'Demo state, recorded data · Harness released, last result marked stale', model: claudeModel, usage: usage(32898, 1_000_000, 3600), summary: answer({ ...claude('claudeSummary'), stale: true, updatedAt: ago(3600) }, { availability: 'unavailable', reason: 'The harness for this thread is not loaded.' }), settingsEnabled: true },
  { id: 'moved-on', title: 'Demo data · Compacted since the analysis, categories older than the total', model: claudeModel, usage: usage(9200, 200_000, 2, { ...high, updatedAt: ago(90) }), summary: answer({ ...high, updatedAt: ago(90) }), settingsEnabled: true },
  { id: 'disabled', title: 'Demo state, recorded total · Setting off', model: codexModel, usage: usage(57159, 828_400), summary: { enabled: false, supported: true, availability: 'disabled', snapshot: null }, settingsEnabled: false },
  { id: 'unsupported', title: 'Demo data · Other harness, total only', model: { id: 'grok-4', name: 'Grok 4', agent: 'grok' }, usage: usage(18400, 256_000), summary: { enabled: true, supported: false, availability: 'unavailable', snapshot: null, reason: 'ACP Grok reports totals only.' }, settingsEnabled: true },
  { id: 'loading', title: 'Demo state, recorded total · Reading', model: claudeModel, usage: usage(32898, 1_000_000), summary: 'pending', settingsEnabled: true },
  { id: 'failed', title: 'Demo state, recorded total · Read failed, with Retry', model: claudeModel, usage: usage(32898, 1_000_000), summary: 'error', settingsEnabled: true },
  { id: 'refresh-failed', title: 'Demo state, recorded data · Full count fails, last result stays', model: claudeModel, usage: usage(32898, 1_000_000, 14, claude('claudeSummary')), summary: answer(claude('claudeSummary')), full: 'error', settingsEnabled: true },
  { id: 'empty', title: 'Demo state · New thread, nothing reported', model: claudeModel, usage: null, summary: answer(null), settingsEnabled: true },
];
