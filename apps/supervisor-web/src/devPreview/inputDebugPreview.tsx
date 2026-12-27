import '../lib/themePacks/anchor';
import { I18nProvider, initializeI18n } from '@pockymoe/thread-ui/i18n';
import { ThreadComposer, type PromptAttachmentUpload } from '@pockymoe/thread-ui';
import { Copy, Download, Eraser, MessageSquareText } from 'lucide-react';
import { StrictMode, useCallback, useEffect, useMemo, useState, type SetStateAction } from 'react';
import ReactDOM from 'react-dom/client';
import '../index.css';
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

function queryValue(name: string, fallback: string) {
  return new URLSearchParams(location.search).get(name) ?? fallback;
}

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
  const removed = previous.slice(start, previousEnd);
  const added = next.slice(start, nextEnd);
  return `at ${start}: -${JSON.stringify(removed)} +${JSON.stringify(added)}`;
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

  private snapshot(phase: DebugEvent['phase'], event: string, detail: Partial<Pick<DebugEvent, 'inputType' | 'data'>> = {}, content = this.editor ? readEditorContent(this.editor) : this.lastContent) {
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
      this.snapshot('dom', event.type, { data: compositionEvent.data });
    };
    const selection = () => {
      if (document.activeElement === editor) this.snapshot('watch', 'selectionchange');
    };
    const handlers: Array<[string, EventListener]> = [
      ['beforeinput', input], ['input', input], ['compositionstart', composition], ['compositionupdate', composition], ['compositionend', composition],
      ['keydown', key], ['keyup', key], ['paste', plain], ['cut', plain], ['drop', plain], ['focus', plain], ['blur', plain], ['pointerdown', plain], ['pointerup', plain],
      ['scroll', plain],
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

  report() {
    return JSON.stringify({
      name: 'pockymoe prompt input debug',
      createdAt: new Date().toISOString(),
      location: location.href,
      userAgent: navigator.userAgent,
      currentContent: this.currentContent,
      events: this.entries,
    }, null, 2);
  }
}

function Message({ role, name, time, children }: { role: 'user' | 'agent'; name: string; time: string; children: string }) {
  return <article className={`input-debug-preview-message is-${role}`}>
    <div className="input-debug-preview-message-meta"><strong>{name}</strong><span>{time}</span></div>
    <div className="input-debug-preview-message-body">{children}</div>
  </article>;
}

function DebugPanel({ recorder }: { recorder: PromptDebugRecorder }) {
  const [, refresh] = useState(0);
  useEffect(() => recorder.subscribe(() => refresh(value => value + 1)), [recorder]);
  const entries = recorder.entriesSnapshot;
  const persistence = recorder.persistence;
  const copy = useCallback(async () => {
    await navigator.clipboard?.writeText(recorder.report());
  }, [recorder]);
  const download = useCallback(() => {
    const blob = new Blob([recorder.report()], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = `pockymoe-prompt-debug-${new Date().toISOString().replaceAll(':', '-')}.json`;
    anchor.click();
    URL.revokeObjectURL(url);
  }, [recorder]);
  return <aside className="input-debug-preview-debug" aria-label="Prompt 输入调试日志">
    <header className="input-debug-preview-debug-header">
      <div>
        <h2>Prompt 输入调试</h2>
        <p>每条事件自动落盘到本机 JSONL；无需复制。记录内容、事件顺序、光标与 React 状态回写。</p>
      </div>
      <div className="input-debug-preview-debug-actions">
        <button type="button" onClick={() => void copy}><Copy size={13} aria-hidden="true" /> 复制</button>
        <button type="button" onClick={download}><Download size={13} aria-hidden="true" /> 下载</button>
        <button type="button" onClick={() => recorder.clear()}><Eraser size={13} aria-hidden="true" /> 清空</button>
      </div>
    </header>
    <div className="input-debug-preview-debug-storage" role="status">
      <span className={`input-debug-preview-debug-storage-dot is-${persistence.status}`} aria-hidden="true" />
      {persistence.status === 'saved' ? `自动落盘 · ${persistence.path}` : persistence.status === 'connecting' ? '正在连接本机日志文件…' : '本机日志服务暂不可用，当前仅保存在页面内'}
    </div>
    <section className="input-debug-preview-debug-current">
      <h3>当前内容 · {entries.length} 条日志</h3>
      <pre>{recorder.currentContent || '（空）'}</pre>
    </section>
    <section className="input-debug-preview-debug-list" aria-live="polite">
      <h3>变动日志</h3>
      {entries.length === 0 ? <p className="input-debug-preview-empty">点击输入区并开始键入或使用语音输入。这里会记录 beforeinput、input、composition、selection、DOM 变动和状态回写。</p> : [...entries].reverse().map(entry => <article className="input-debug-preview-event" key={entry.id}>
        <div className="input-debug-preview-event-summary"><strong>{entry.phase} · {entry.event}</strong><time>+{entry.elapsedMs}ms · #{entry.id}</time></div>
        <p className="input-debug-preview-event-detail">{[entry.inputType && `inputType=${entry.inputType}`, entry.data != null && `data=${JSON.stringify(entry.data)}`, `composing=${entry.composing}`, `selection=${entry.selection}`, entry.change].filter(Boolean).join(' · ')}</p>
        <p className="input-debug-preview-event-content">{entry.content || '（空）'}</p>
      </article>)}
    </section>
  </aside>;
}

function Preview() {
  const theme = queryValue('theme', 'classic');
  const mode = queryValue('mode', 'light') === 'dark' ? 'dark' : 'light';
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
    return () => { window.clearInterval(timer); };
  }, [recorder]);
  const modelOption = useMemo(() => ({ id: 'gpt-5.4', model: 'gpt-5.4', displayName: 'GPT-5.4', description: '', isDefault: true, hidden: false, defaultReasoningEffort: 'high' as const, supportedReasoningEfforts: [{ reasoningEffort: 'medium' as const, description: '' }, { reasoningEffort: 'high' as const, description: '' }] }), []);
  return <div className="input-debug-preview thread-ui-shell" data-theme-effective={mode} data-theme-mode={mode}>
    <div className="input-debug-preview-shell">
      <section className="input-debug-preview-thread" aria-label="研究线程">
        <header className="input-debug-preview-header">
          <div className="input-debug-preview-title">
            <h1>研究计划：验证语音输入顺序</h1>
            <p>研究者 · GPT-5.4 · 这是一个不会发送消息的本地复现线程</p>
          </div>
          <span className="input-debug-preview-status">输入调试已开启</span>
        </header>
        <div className="input-debug-preview-history">
          <span className="input-debug-preview-day">今天 10:24</span>
          <Message role="user" name="你" time="10:24">请先整理一下语音输入可能造成文字顺序错乱的几种情况，并告诉我需要记录哪些浏览器事件。</Message>
          <Message role="agent" name="研究者 · GPT-5.4" time="10:25">重点观察 compositionstart / compositionupdate / compositionend、beforeinput、input，以及语音键盘在光标前后执行替换时的 selection 变化。还要记录 React 状态回写是否在键盘的中间步骤覆盖了 DOM。</Message>
          <Message role="user" name="你" time="10:26">好的。我会在下面输入区里先打字，再点手机键盘的语音按钮，故意连续说两三句，观察日志。</Message>
          <Message role="agent" name="研究者 · GPT-5.4" time="10:26">可以。这里不会真的发送或调用模型；输入区仍然使用生产环境的 contenteditable Composer。每条事件会自动落盘到本机，复现后直接告诉我即可。</Message>
          <p className="input-debug-preview-hint"><MessageSquareText size={14} aria-hidden="true" /> 你可以从已有文字中间开始语音输入，也可以先移动光标后再说话。</p>
        </div>
        <div className="input-debug-preview-composer">
          <p className="input-debug-preview-composer-note">只调试输入，不会发送；日志默认包含你输入的完整文字，并自动保存到本机。</p>
          <ThreadComposer
            sendShortcut="ctrlEnter"
            draftPrompt={draft.prompt}
            draftAttachments={draft.attachments}
            onDraftChange={setDebugDraft}
            model="gpt-5.4"
            agentLabel="codex"
            reasoningEffort="high"
            modelOptions={[modelOption]}
            capabilities={{ controls: {}, turns: {}, branching: {}, management: {} } as never}
            threadConnected
            shellAvailable={false}
            activeView="chat"
            followTail
            onSubmit={() => undefined}
          />
        </div>
      </section>
      <DebugPanel recorder={recorder} />
    </div>
  </div>;
}

initializeI18n();
void initializeThemePacks({ timeoutMs: 1500 }).finally(() => {
  ReactDOM.createRoot(document.getElementById('root')!).render(<StrictMode><I18nProvider><Preview /></I18nProvider></StrictMode>);
});
