import '../lib/themePacks/anchor';
import { I18nProvider, initializeI18n } from '@pockymoe/thread-ui/i18n';
import {
  AppShellNavContext,
  ThreadDetailSurface,
  type AppShellNavContextValue,
  type PromptAttachmentUpload,
  type ThreadDetailUiAdapter,
} from '@pockymoe/thread-ui';
import type {
  AgentProviderCapabilitiesDto,
  ModelOptionDto,
  ThreadDetailDto,
  ThreadDto,
  ThreadHistoryItemDto,
  ThreadTurnDto,
  WorkspaceDto,
} from '@pockymoe/shared';
import { Bug, ChevronDown, ChevronUp, Eraser } from 'lucide-react';
import { StrictMode, useCallback, useEffect, useMemo, useState, type SetStateAction } from 'react';
import ReactDOM from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import '../index.css';
import { defaultAgentBackendId } from '@pockymoe/shared';
import { THEME_PRESET_KEY, initializeThemePacks } from '../lib/themePacks';
import './inputDebugPreview.css';

type Draft = { prompt: string; attachments: PromptAttachmentUpload[] };

type DebugEvent = {
  id: number;
  at: string;
  elapsedMs: number;
  phase: 'dom' | 'state' | 'watch';
  event: string;
  inputType?: string;
  data?: string | null;
  composing: boolean;
  selection: string;
  content: string;
  previousContent: string;
  change: string;
};

type PersistenceStatus = 'connecting' | 'saved' | 'offline';

function readEditorContent(editor: HTMLElement) {
  return (editor.innerText || editor.textContent || '').replace(/\u00a0/g, '');
}

function measureSelection(editor: HTMLElement) {
  const selection = window.getSelection();
  if (!selection || selection.rangeCount === 0) return 'none';
  const range = selection.getRangeAt(0);
  if (!editor.contains(range.startContainer) || !editor.contains(range.endContainer)) return 'outside';
  const prefix = document.createRange();
  prefix.selectNodeContents(editor);
  try {
    prefix.setEnd(range.startContainer, range.startOffset);
  } catch {
    return 'unknown';
  }
  const start = (prefix.cloneContents().textContent ?? '').length;
  if (range.collapsed) return String(start);
  const selected = (range.cloneContents().textContent ?? '').length;
  return `${start}-${start + selected}`;
}

function diffText(previous: string, next: string) {
  if (previous === next) return 'unchanged';
  let start = 0;
  while (start < previous.length && start < next.length && previous[start] === next[start]) start += 1;
  let previousEnd = previous.length;
  let nextEnd = next.length;
  while (previousEnd > start && nextEnd > start && previous[previousEnd - 1] === next[nextEnd - 1]) {
    previousEnd -= 1;
    nextEnd -= 1;
  }
  return `at ${start}: -${JSON.stringify(previous.slice(start, previousEnd))} +${JSON.stringify(next.slice(start, nextEnd))}`;
}

class PromptDebugRecorder {
  private entries: DebugEvent[] = [];
  private listeners = new Set<() => void>();
  private startedAt = performance.now();
  private sequence = 0;
  private lastContent = '';
  private editor: HTMLElement | null = null;
  private detach: (() => void) | null = null;
  private persistQueue: DebugEvent[] = [];
  private persistTimer: number | null = null;
  private persistenceStatus: PersistenceStatus = 'connecting';
  private logPath = '';

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  get entriesSnapshot() {
    return this.entries;
  }

  get currentContent() {
    return this.lastContent;
  }

  get persistence() {
    return { status: this.persistenceStatus, path: this.logPath };
  }

  private notify() {
    this.listeners.forEach(listener => listener());
  }

  private async connectPersistence() {
    try {
      const response = await fetch('/__pockymoe_input_debug__/events');
      if (!response.ok) throw new Error('debug persistence unavailable');
      const payload = await response.json() as { path?: string };
      this.logPath = payload.path ?? '';
      this.persistenceStatus = 'saved';
    } catch {
      this.persistenceStatus = 'offline';
    }
    this.notify();
    if (this.persistQueue.length > 0) this.schedulePersist();
  }

  private schedulePersist() {
    if (this.persistTimer !== null) return;
    this.persistTimer = window.setTimeout(() => {
      this.persistTimer = null;
      void this.flushPersistence();
    }, 180);
  }

  private async flushPersistence() {
    if (this.persistQueue.length === 0) return;
    const batch = this.persistQueue.splice(0);
    try {
      const response = await fetch('/__pockymoe_input_debug__/events', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ events: batch }),
        keepalive: true,
      });
      if (!response.ok) throw new Error('debug persistence failed');
      this.persistenceStatus = 'saved';
    } catch {
      this.persistenceStatus = 'offline';
      this.persistQueue = [...batch, ...this.persistQueue].slice(-800);
    }
    this.notify();
  }

  private snapshot(
    phase: DebugEvent['phase'],
    event: string,
    detail: Partial<Pick<DebugEvent, 'inputType' | 'data'>> = {},
    content = this.editor ? readEditorContent(this.editor) : this.lastContent,
  ) {
    const previousContent = this.lastContent;
    this.lastContent = content;
    const entry: DebugEvent = {
      id: ++this.sequence,
      at: new Date().toISOString(),
      elapsedMs: Math.round(performance.now() - this.startedAt),
      phase,
      event,
      composing: Boolean(this.editor?.dataset.imeComposing === 'true'),
      selection: this.editor ? measureSelection(this.editor) : 'none',
      content,
      previousContent,
      change: diffText(previousContent, content),
    };
    if (detail.inputType !== undefined) entry.inputType = detail.inputType;
    if (detail.data !== undefined) entry.data = detail.data;
    this.entries = [...this.entries, entry].slice(-800);
    this.persistQueue.push(entry);
    this.schedulePersist();
    this.notify();
  }

  attach(editor: HTMLElement) {
    if (editor === this.editor) return;
    this.detach?.();
    this.editor = editor;
    this.lastContent = readEditorContent(editor);
    this.snapshot('watch', 'attach');
    const input = (event: Event) => {
      const inputEvent = event as InputEvent;
      this.snapshot('dom', event.type, { inputType: inputEvent.inputType, data: inputEvent.data });
    };
    const key = (event: Event) => {
      const keyEvent = event as KeyboardEvent;
      this.snapshot('dom', `keydown:${keyEvent.key}`, { data: keyEvent.key });
    };
    const plain = (event: Event) => this.snapshot('dom', event.type);
    const composition = (event: Event) => {
      const compositionEvent = event as CompositionEvent;
      editor.dataset.imeComposing = event.type === 'compositionend' ? 'false' : 'true';
      this.snapshot('dom', event.type, { data: compositionEvent.data });
    };
    const selection = () => {
      if (document.activeElement === editor) this.snapshot('watch', 'selectionchange');
    };
    const handlers: Array<[string, EventListener]> = [
      ['beforeinput', input], ['input', input], ['compositionstart', composition], ['compositionupdate', composition], ['compositionend', composition],
      ['keydown', key], ['keyup', key], ['paste', plain], ['cut', plain], ['drop', plain], ['focus', plain], ['blur', plain], ['pointerdown', plain], ['pointerup', plain],
    ];
    handlers.forEach(([name, handler]) => editor.addEventListener(name, handler, true));
    document.addEventListener('selectionchange', selection);
    const observer = new MutationObserver(() => this.snapshot('watch', 'mutation'));
    observer.observe(editor, { subtree: true, characterData: true, childList: true, attributes: true });
    const poll = window.setInterval(() => {
      const content = readEditorContent(editor);
      if (content !== this.lastContent) this.snapshot('watch', 'poll', {}, content);
    }, 80);
    this.detach = () => {
      handlers.forEach(([name, handler]) => editor.removeEventListener(name, handler, true));
      document.removeEventListener('selectionchange', selection);
      observer.disconnect();
      window.clearInterval(poll);
      this.editor = null;
    };
    this.notify();
  }

  recordState(content: string) {
    if (content !== this.lastContent) this.snapshot('state', 'draft-state', {}, content);
  }

  clear() {
    this.entries = [];
    this.persistQueue = [];
    this.startedAt = performance.now();
    this.sequence = 0;
    void fetch('/__pockymoe_input_debug__/events', { method: 'DELETE' }).catch(() => undefined);
    this.notify();
  }

  startPersistence() {
    void this.connectPersistence();
  }
}

const createdAt = '2026-12-27T16:30:00.000Z';
const updatedAt = '2026-12-27T17:05:00.000Z';
const workspace: WorkspaceDto = {
  id: 'input-debug-workspace',
  hostId: 'input-debug-device',
  label: 'Prompt 输入复现工作区',
  absPath: '/workspace/prompt-input-debug',
  isFavorite: true,
  createdAt,
  lastOpenedAt: updatedAt,
};

const thread: ThreadDto = {
  id: 'input-debug-thread',
  workspaceId: workspace.id,
  provider: 'codex',
  agentId: 'codex',
  harnessProtocol: 'native',
  providerSessionId: 'input-debug-preview-session',
  source: 'supervisor',
  title: 'Prompt 输入诊断 · 引用与附件',
  model: 'gpt-5.4',
  reasoningEffort: 'high',
  fastMode: false,
  collaborationMode: 'default',
  approvalMode: 'yolo',
  sandboxMode: 'danger-full-access',
  status: 'idle',
  summaryText: '使用真实线程页面复现引用、附件和语音输入顺序问题。',
  lastError: null,
  activeTurnId: null,
  isLoaded: true,
  isPinned: true,
  createdAt,
  updatedAt,
  lastTurnStartedAt: updatedAt,
  lastTurnCompletedAt: updatedAt,
};

function historyItem(id: string, kind: ThreadHistoryItemDto['kind'], text: string, turnId: string): ThreadHistoryItemDto {
  return { id, kind, text, createdAt: updatedAt, sourceTurnId: turnId, origin: kind === 'userMessage' ? 'user' : 'agent' };
}

const turns: ThreadTurnDto[] = [
  {
    id: 'input-debug-turn-1',
    startedAt: createdAt,
    completedAt: '2026-12-27T16:34:00.000Z',
    status: 'completed',
    error: null,
    model: thread.model,
    reasoningEffort: thread.reasoningEffort,
    items: [
      historyItem('input-debug-prompt-1', 'userMessage', '我想复现 Prompt 输入区的语音顺序问题。请先说明要重点观察哪些事件。', 'input-debug-turn-1'),
      historyItem('input-debug-reply-1', 'agentMessage', '重点观察 compositionstart、compositionupdate、compositionend、beforeinput、input，以及语音键盘改写光标前后文字时的 selection 变化。还要同时记录 React 状态回写和 contenteditable DOM 的变化。', 'input-debug-turn-1'),
    ],
  },
  {
    id: 'input-debug-turn-2',
    startedAt: '2026-12-27T16:40:00.000Z',
    completedAt: '2026-12-27T16:44:00.000Z',
    status: 'completed',
    error: null,
    model: thread.model,
    reasoningEffort: thread.reasoningEffort,
    items: [
      historyItem('input-debug-prompt-2', 'userMessage', '我会先选中这段回复里的几句话，添加到输入区，再把光标放在引用中间进行语音输入。随后再测试图片、文件和文字混合的情况。', 'input-debug-turn-2'),
      historyItem('input-debug-reply-2', 'agentMessage', '可以直接在这段真实消息上拖选文字。线上线程 UI 会显示引用入口，引用被插入 Composer 后，继续使用同一个输入区测试语音输入。附件则请使用 Composer 自带的图片/文件入口或拖放操作，不要绕过它。', 'input-debug-turn-2'),
    ],
  },
];

const detail: ThreadDetailDto = {
  thread,
  workspace,
  workspacePathStatus: 'present',
  turns,
  totalTurnCount: turns.length,
  pendingRequests: [],
  pendingSteers: [],
  activeSubagents: [],
  answeredRequestNotes: [],
  activityNotes: [],
  goal: null,
  goalHistory: [],
  livePlan: null,
  liveItems: null,
};

const modelOption: ModelOptionDto = {
  id: 'gpt-5.4',
  model: 'gpt-5.4',
  displayName: 'GPT-5.4',
  description: '本地输入调试模型占位项',
  isDefault: true,
  hidden: false,
  input: ['text', 'image', 'audio', 'pdf'],
  defaultReasoningEffort: 'high',
  supportedReasoningEfforts: [
    { reasoningEffort: 'medium', description: '' },
    { reasoningEffort: 'high', description: '' },
  ],
};

const capabilities: AgentProviderCapabilitiesDto = {
  sessions: { list: false, read: false, resume: false, importLocal: false },
  turns: { start: true, streamInput: false, steer: false, interrupt: false, compact: false },
  branching: { fork: false, hardRollback: false, resumeAt: false, rewindFiles: false },
  controls: { planMode: false, permissionRequests: false, sandboxMode: false, performanceMode: false, goals: false },
  management: { models: true, mcpStatus: false, skills: false, hooks: false, hookTrust: false, hostConfigFiles: false, providerSettings: false },
  usage: { contextWindow: false, tokenUsage: false, costUsd: false },
};

function DebugPanel({ recorder }: { recorder: PromptDebugRecorder }) {
  const [, refresh] = useState(0);
  const [collapsed, setCollapsed] = useState(() => window.matchMedia('(max-width: 640px)').matches);
  useEffect(() => recorder.subscribe(() => refresh(value => value + 1)), [recorder]);
  const entries = recorder.entriesSnapshot;
  const persistence = recorder.persistence;
  return <aside className={`input-debug-preview-debug ${collapsed ? 'is-collapsed' : ''}`} aria-label="Prompt 输入调试日志">
    <header className="input-debug-preview-debug-header">
      <div className="input-debug-preview-debug-title"><Bug size={15} aria-hidden="true" /><div><strong>Prompt 输入调试</strong><span>真实线程 UI · 事件自动落盘</span></div></div>
      <div className="input-debug-preview-debug-actions">
        <button type="button" onClick={() => recorder.clear()} title="清空本机会话日志"><Eraser size={13} aria-hidden="true" /></button>
        <button type="button" onClick={() => setCollapsed(value => !value)} title={collapsed ? '展开日志' : '收起日志'}>{collapsed ? <ChevronDown size={14} /> : <ChevronUp size={14} />}</button>
      </div>
    </header>
    {!collapsed && <>
      <div className="input-debug-preview-debug-storage" role="status">
        <span className={`input-debug-preview-debug-storage-dot is-${persistence.status}`} aria-hidden="true" />
        {persistence.status === 'saved' ? `自动落盘 · ${persistence.path}` : persistence.status === 'connecting' ? '正在连接本机日志文件…' : '日志服务暂不可用，事件暂存页面队列'}
      </div>
      <div className="input-debug-preview-debug-guide">请在真实消息上拖选文字并点击引用入口，再在同一个 Composer 中输入或语音输入；附件请使用 Composer 自带按钮或拖放。这里记录 DOM、状态、selection、composition 和完整内容快照。</div>
      <section className="input-debug-preview-debug-current"><h3>当前内容 · {entries.length} 条日志</h3><pre>{recorder.currentContent || '（空）'}</pre></section>
      <section className="input-debug-preview-debug-list" aria-live="polite">
        <h3>变动日志</h3>
        {entries.length === 0 ? <p className="input-debug-preview-empty">等待你在真实 Prompt Composer 中操作。</p> : [...entries].reverse().map(entry => <article className="input-debug-preview-event" key={entry.id}>
          <div className="input-debug-preview-event-summary"><strong>{entry.phase} · {entry.event}</strong><time>+{entry.elapsedMs}ms · #{entry.id}</time></div>
          <p className="input-debug-preview-event-detail">{[entry.inputType && `inputType=${entry.inputType}`, entry.data != null && `data=${JSON.stringify(entry.data)}`, `composing=${entry.composing}`, `selection=${entry.selection}`, entry.change].filter(Boolean).join(' · ')}</p>
          <p className="input-debug-preview-event-content">{entry.content || '（空）'}</p>
        </article>)}
      </section>
    </>}
  </aside>;
}

function Preview() {
  const query = new URLSearchParams(location.search);
  const theme = query.get('theme') ?? 'classic';
  const mode = query.get('mode') === 'dark' ? 'dark' : 'light';
  localStorage.setItem(THEME_PRESET_KEY, theme);
  localStorage.setItem('remote-codex.locale', 'zh-CN');
  const root = document.documentElement;
  root.classList.toggle('dark', mode === 'dark');
  root.dataset.themeEffective = mode;
  root.dataset.themeMode = mode;

  const recorder = useMemo(() => new PromptDebugRecorder(), []);
  const [draft, setDraft] = useState<Draft>({ prompt: '', attachments: [] });
  const setDebugDraft = useCallback((next: SetStateAction<Draft>) => {
    setDraft(current => {
      const resolved = typeof next === 'function' ? next(current) : next;
      recorder.recordState(resolved.prompt);
      return resolved;
    });
  }, [recorder]);

  useEffect(() => {
    recorder.startPersistence();
    const timer = window.setInterval(() => {
      const editor = document.querySelector<HTMLElement>('[role="textbox"][contenteditable]');
      if (editor) recorder.attach(editor);
    }, 100);
    return () => window.clearInterval(timer);
  }, [recorder]);

  const adapter = useMemo<ThreadDetailUiAdapter>(() => ({
    openThread: () => undefined,
    getThreadHref: threadId => `/threads/${threadId}`,
    getNewThreadHref: () => '/threads/new',
    sendPrompt: () => true,
    loadTurnDetail: turnId => turns.find(turn => turn.id === turnId) ?? turns[0]!,
    loadHistoryItemDetail: itemId => {
      const item = turns.flatMap(turn => turn.items).find(entry => entry.id === itemId);
      return { id: itemId, kind: item?.kind ?? 'generic', title: '输入调试历史消息', text: item?.text ?? '' };
    },
    describeThread: threadId => ({ id: threadId, title: thread.title }),
  }), []);

  const navValue = useMemo<AppShellNavContextValue>(() => ({
    navOpen: false,
    openNav: () => undefined,
    toggleNav: () => undefined,
    closeNav: () => undefined,
    settingsOpen: false,
    openSettings: () => undefined,
    closeSettings: () => undefined,
    themeMode: mode,
    setThemeMode: () => undefined,
    effectiveTheme: mode,
    defaultBackend: defaultAgentBackendId,
    setDefaultBackend: () => undefined,
    showReasoningSummaries: true,
    sendShortcut: 'ctrlEnter',
  }), [mode]);

  const composerProps = useMemo(() => ({
    sendShortcut: 'ctrlEnter' as const,
    busy: false,
    settingsBusy: false,
    error: null,
    model: thread.model,
    agentLabel: 'codex',
    reasoningEffort: thread.reasoningEffort,
    fastMode: false,
    collaborationMode: 'default' as const,
    modelOptions: [modelOption],
    capabilities,
    negotiatedImageCapable: true,
    toolboxItems: [],
    followTail: true,
    threadConnected: true,
    shellAvailable: false,
    disabled: false,
    draftPrompt: draft.prompt,
    draftAttachments: draft.attachments,
    onDraftChange: setDebugDraft,
  }), [draft.attachments, draft.prompt, setDebugDraft]);

  return <AppShellNavContext.Provider value={navValue}>
    <MemoryRouter>
      <div className="input-debug-preview thread-ui-shell" data-theme-effective={mode} data-theme-mode={mode}>
        <main className="input-debug-preview-app">
          <ThreadDetailSurface
            threads={[thread]}
            detail={detail}
            loading={false}
            error={null}
            status={null}
            adapter={adapter}
            composerProps={composerProps}
            currentThreadId={thread.id}
            currentWorkspaceId={workspace.id}
            currentWorkspaceLabel={workspace.label}
            presentation="workspace"
          />
        </main>
        <DebugPanel recorder={recorder} />
      </div>
    </MemoryRouter>
  </AppShellNavContext.Provider>;
}

initializeI18n();
void initializeThemePacks({ timeoutMs: 1500 }).finally(() => {
  ReactDOM.createRoot(document.getElementById('root')!).render(<StrictMode><I18nProvider><Preview /></I18nProvider></StrictMode>);
});
