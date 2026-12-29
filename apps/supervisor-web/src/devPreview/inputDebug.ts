import { type PromptEditor, measureSelectionOffset, serializeEditorPrompt, snapshotEditorSelection } from '../../../../pockymoe-thread-ui/packages/thread-ui/src/components/composer/contentEditablePrompt';
import { TOUR_DEVICE_ID, TOUR_MAIN_THREAD, onTourRoute } from '../lib/tourSandbox/tourDevice';

if (location.pathname === '/' || location.pathname === '/input-debug-preview.html') {
  history.replaceState(null, '', `/devices/${TOUR_DEVICE_ID}/threads/${TOUR_MAIN_THREAD}${location.search}`);
}
localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [] }));
if (!localStorage.getItem('remote-codex.locale')) localStorage.setItem('remote-codex.locale', 'zh-CN');

const endpoint = '/__pockymoe_input_debug__/events';
const pageId = crypto.randomUUID();
const queue: string[] = [];
let sequence = 0;
let sending = false;
let timer: number | undefined;

function record(event: string, detail: Record<string, unknown>) {
  queue.push(JSON.stringify({ pageId, id: ++sequence, at: new Date().toISOString(), elapsedMs: performance.now(), event, ...detail }));
  if (!sending && timer === undefined) timer = window.setTimeout(flush, 180);
}

async function flush() {
  window.clearTimeout(timer);
  timer = undefined;
  if (sending || !queue.length) return;
  sending = true;
  let count = 0;
  let size = 0;
  while (count < queue.length && size < 120_000) size += queue[count++]!.length;
  const body = `{"events":[${queue.slice(0, count).join(',')}]}`;
  try {
    const response = await fetch(endpoint, {
      method: 'POST', headers: { 'content-type': 'application/json' }, body,
      keepalive: new Blob([body]).size < 60_000,
    });
    if (!response.ok) throw new Error(`Log storage: ${response.status}`);
    queue.splice(0, count);
  } catch {
    timer = window.setTimeout(flush, 1500);
  } finally {
    sending = false;
    if (queue.length && timer === undefined) void flush();
  }
}

const selector = '.thread-graph-composer-shell [role="textbox"]:is([contenteditable], textarea)';
const previous = new WeakMap<PromptEditor, string>();
const editors = new Map<PromptEditor, MutationObserver>();
let nextEditorId = 0;
const editorIds = new WeakMap<PromptEditor, number>();

function change(previous: string, current: string) {
  if (previous === current) return null;
  let start = 0;
  while (start < previous.length && previous[start] === current[start]) start++;
  let end = previous.length;
  let nextEnd = current.length;
  while (end > start && nextEnd > start && previous[end - 1] === current[nextEnd - 1]) {
    end--;
    nextEnd--;
  }
  return { start, removed: previous.slice(start, end), inserted: current.slice(start, nextEnd) };
}

function snapshot(editor: PromptEditor, event: string, detail: Record<string, unknown> = {}) {
  const content = serializeEditorPrompt(editor);
  const previousContent = previous.get(editor) ?? '';
  previous.set(editor, content);
  record(event, {
    editorId: editorIds.get(editor), content, previousContent, change: change(previousContent, content),
    selection: snapshotEditorSelection(editor), focused: document.activeElement === editor,
    composing: editor.dataset.imeComposing === 'true', ...detail,
  });
}

function observe(editor: PromptEditor) {
  if (editors.has(editor)) return;
  editorIds.set(editor, ++nextEditorId);
  snapshot(editor, 'attach', {
    control: editor.localName,
    theme: document.documentElement.dataset.themePreset, mode: document.documentElement.dataset.themeEffective,
    width: innerWidth, height: innerHeight, embedded: window.self !== window.top, userAgent: navigator.userAgent,
  });
  const observer = new MutationObserver(records => snapshot(editor, 'mutation', {
    changes: records.map(change => ({ type: change.type, added: change.addedNodes.length, removed: change.removedNodes.length })),
  }));
  observer.observe(editor, { subtree: true, childList: true, characterData: true });
  editors.set(editor, observer);
}

function capture(event: Event) {
  if (!onTourRoute()) return;
  const target = event.type === 'selectionchange' ? document.activeElement : event.target;
  const editor = target instanceof Element ? target.closest<PromptEditor>(selector) : null;
  if (!editor) return;
  observe(editor);
  const detail: Record<string, unknown> = { trusted: event.isTrusted };
  if (event instanceof InputEvent) {
    detail.inputType = event.inputType;
    detail.cancelable = event.cancelable;
    detail.isComposing = event.isComposing;
    detail.data = event.data;
    detail.ranges = event.getTargetRanges?.().map(range => ({
      start: measureSelectionOffset(editor, range.startContainer, range.startOffset),
      end: measureSelectionOffset(editor, range.endContainer, range.endOffset),
    }));
  } else if (event instanceof CompositionEvent) detail.data = event.data;
  else if (event instanceof KeyboardEvent) {
    detail.key = event.key;
    detail.code = event.code;
    detail.isComposing = event.isComposing;
    detail.keyCode = event.keyCode;
  }
  snapshot(editor, event.type, detail);
  if (editor instanceof HTMLTextAreaElement && event.type === 'input') {
    queueMicrotask(() => {
      if (previous.get(editor) !== editor.value) snapshot(editor, 'after-input');
    });
  }
}

document.addEventListener('beforeinput', event => {
  if (!event.defaultPrevented || !onTourRoute()) return;
  const editor = event.target instanceof Element ? event.target.closest<PromptEditor>(selector) : null;
  if (editor) snapshot(editor, 'prevented', { inputType: event.inputType });
});

for (const name of ['beforeinput', 'input', 'compositionstart', 'compositionupdate', 'compositionend', 'selectionchange',
  'keydown', 'keyup', 'focus', 'blur', 'paste', 'cut', 'drop', 'pointerdown', 'pointerup', 'prompt-sync']) {
  document.addEventListener(name, capture, { capture: true, passive: true });
}

let lastDrafts: string | null = null;
function sample() {
  for (const [editor, observer] of editors) {
    if (editor.isConnected) continue;
    observer.disconnect();
    editors.delete(editor);
    snapshot(editor, 'detach');
  }
  if (!onTourRoute()) return;
  document.querySelectorAll<PromptEditor>(selector).forEach(observe);
  const drafts = sessionStorage.getItem('pockymoe.threadDrafts.v1');
  if (drafts !== lastDrafts) {
    lastDrafts = drafts;
    record('stored-drafts', { drafts: JSON.parse(drafts ?? '{}') });
  }
}
window.setInterval(sample, 100);
window.addEventListener('pagehide', () => { sample(); void flush(); });
document.addEventListener('visibilitychange', () => {
  record('visibility', { visibility: document.visibilityState });
  if (document.hidden) void flush();
});
