import { test, expect, type APIRequestContext, type Locator, type Page } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { mkdir, readdir, readFile } from 'node:fs/promises';
import path from 'node:path';

async function openComposer(page: Page, request: APIRequestContext) {
  await page.addInitScript(() => {
    localStorage.setItem(`pockymoe.onboarding.v1:${JSON.stringify([location.origin, 'local:owner'])}`, JSON.stringify({ welcomeDismissed: true, completed: [] }));
  });
  const base = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
  const absPath = path.resolve(process.env.E2E_WORKSPACE_ROOT!, randomUUID());
  await mkdir(absPath, { recursive: true });
  const workspace = await (await request.post(`${base}/api/workspaces`, { data: { absPath, label: 'Dictation regression' } })).json();
  const response = await request.post(`${base}/api/threads/start`, { data: { workspaceId: workspace.id, title: 'Dictation regression', provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' } });
  expect(response.ok()).toBeTruthy();
  const value = await response.json();
  const id = value.id ?? value.thread.id;
  await page.goto(`/threads/${id}`);
  const editor = page.getByRole('textbox', { name: 'Prompt', exact: true });
  await expect(editor).toBeEditable();
  await expect(editor).toHaveAttribute('contenteditable', 'plaintext-only');
  const tiles = editor.locator('[data-segment-type="attachment"]');
  const read = () => editor.evaluate(element => element.innerText);
  return { editor, base, id, absPath, tiles, read };
}

test('an inline photo stays between the words, not in a separate tray or a text label', async ({ page, request }) => {
  const { editor, tiles, read } = await openComposer(page, request);
  await editor.focus();
  await page.keyboard.insertText('左边右边');
  await editor.press('ArrowLeft');
  await editor.press('ArrowLeft');
  await page.locator('input[type=file][accept]').setInputFiles({
    name: 'sky.png', mimeType: 'image/png', buffer: await readFile('apps/supervisor-web/public/favicon-32x32.png'),
  });
  await expect(tiles.locator('img')).toBeVisible();
  expect(await read()).not.toContain('[PHOTO ');
  const position = await tiles.evaluate(tile => {
    const line = tile.closest('[role="textbox"]');
    if (!line) return null;
    const range = document.createRange();
    range.selectNodeContents(line);
    range.setEndBefore(tile);
    const before = range.getBoundingClientRect();
    range.selectNodeContents(line);
    range.setStartAfter(tile);
    const after = range.getBoundingClientRect();
    const box = tile.getBoundingClientRect();
    return {
      between: before.right <= box.left + 1 && box.right <= after.left + 1,
      aligned: Math.max(before.top, box.top, after.top) < Math.min(before.bottom, box.bottom, after.bottom),
    };
  });
  expect(position).toEqual({ between: true, aligned: true });
  await tiles.click();
  await expect(page.locator('.attachment-card')).toContainText('sky.png');
});

test('dictation can revise a suffix then retract the full streamed sentence', async ({ page, request }) => {
  const { editor, read } = await openComposer(page, request);
  await editor.focus();
  await editor.evaluate(field => {
    const key = (type: string, key: string, keyCode: number) =>
      field.dispatchEvent(new KeyboardEvent(type, { key, keyCode, bubbles: true }));
    const edit = (data: string | null) => {
      const inputType = data === null ? 'deleteContentBackward' : 'insertText';
      if (field.dispatchEvent(new InputEvent('beforeinput', { inputType, data, cancelable: true, bubbles: true }))) {
        document.execCommand(data === null ? 'delete' : 'insertText', false, data ?? '');
      }
    };
    const insert = (text: string) => {
      key('keydown', text, 229);
      edit(text);
      key('keyup', text, 229);
    };
    const retract = (text: string) => {
      key('keydown', 'Backspace', 8);
      for (let index = 0; index < text.length; index++) edit(null);
      key('keyup', 'Backspace', 8);
    };
    for (const character of '再试一次，对吧') insert(character);
    retract('，对吧');
    insert('对吧？');
    retract('再试一次对吧？');
    insert('再试一次，对吧？');
  });
  expect(await read()).toBe('再试一次，对吧？');
});

async function retractDictation(editor: Locator, length: number) {
  await editor.evaluate((field, count) => {
    const key = { key: 'Backspace', keyCode: 8, bubbles: true };
    field.dispatchEvent(new KeyboardEvent('keydown', key));
    for (let i = 0; i < count; i++) {
      const init = { inputType: 'deleteContentBackward', cancelable: true, bubbles: true };
      if (field.dispatchEvent(new InputEvent('beforeinput', init))) document.execCommand('delete');
    }
    field.dispatchEvent(new KeyboardEvent('keyup', key));
  }, length);
}

test('third-paragraph dictation survives a caret reset and excess backward deletes', async ({ page, request }) => {
  const { editor, read } = await openComposer(page, request);
  await editor.focus();
  for (const paragraph of ['第一段', '第二段']) {
    await page.keyboard.insertText(paragraph);
    await editor.press('Shift+Enter');
  }
  await page.keyboard.insertText('草稿');
  // Reproduce a native retraction where the DOM changes at the end but
  // the browser reports its new caret at the start of the editing host.
  await editor.evaluate(field => {
    const selection = getSelection()!;
    const node = selection.focusNode as Text;
    const init = { inputType: 'deleteContentBackward', bubbles: true };
    field.dispatchEvent(new InputEvent('beforeinput', init));
    node.deleteData(selection.focusOffset - 1, 1);
    selection.collapse(field, 0);
    field.dispatchEvent(new InputEvent('input', init));
  });
  await page.keyboard.insertText('案');
  expect(await read()).toBe('第一段\n第二段\n草案');
  await retractDictation(editor, 12);
  await page.keyboard.insertText('第三段');
  expect(await read()).toBe('第一段\n第二段\n第三段');
});

test('mixed dictation can retract a whole sentence after correcting an English word', async ({ page, request }) => {
  const { editor, read } = await openComposer(page, request);
  await editor.focus();
  await page.keyboard.insertText('第一段');
  await editor.press('Shift+Enter');
  await page.keyboard.insertText('我发现这个 Bug');
  await editor.evaluate(field => {
    const selection = getSelection()!;
    const text = selection.focusNode as Text;
    const end = selection.focusOffset;
    const init = { inputType: 'insertReplacementText', data: 'bug', bubbles: true };
    field.dispatchEvent(new InputEvent('beforeinput', init));
    text.replaceData(end - 3, 3, 'bug');
    selection.collapse(text, end);
    field.dispatchEvent(new InputEvent('input', init));
  });
  await page.keyboard.insertText(' 在中英混说时特别容易');
  const interim = '我发现这个 bug 在中英混说时特别容易';
  expect(await read()).toBe('第一段\n' + interim);
  await retractDictation(editor, interim.length);
  await page.keyboard.insertText(interim + '触发。');
  expect(await read()).toBe('第一段\n' + interim + '触发。');
});

test('iOS orders delayed dictation inserts before their backspaces', async ({ page, request }) => {
  test.skip(test.info().project.name !== 'mobile-webkit', 'iOS keyboard ordering');
  const { editor } = await openComposer(page, request);
  await editor.fill('保留前文');
  const result = await editor.evaluate(element => {
    if (!element.isContentEditable) throw new Error('Expected an editable prompt');
    const key = (key: string, type = 'keydown') => element.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true }));
    const before = (inputType: string, data: string | null = null) => element.dispatchEvent(new InputEvent('beforeinput', { inputType, data, cancelable: true, bubbles: true }));
    const insert = (text: string) => { if (before('insertText', text)) document.execCommand('insertText', false, text); };
    getSelection()!.collapse(element, element.childNodes.length);
    insert('前句');
    key('未落笔');
    key('Backspace');
    for (let index = 0; index < 5; index++) if (before('deleteContentBackward')) document.execCommand('delete');
    const boundary = element.innerText;
    insert('未落笔');
    key('未落笔', 'keyup');
    key('Backspace', 'keyup');
    insert('全新表述');
    return { boundary, final: element.innerText };
  });
  expect(result).toEqual({ boundary: '保留前文', final: '保留前文全新表述' });
});

test('dictation can retract one queued key delivered in two input events without deleting intended repetition', async ({ page, request }) => {
  const { editor, read } = await openComposer(page, request);
  await editor.focus();
  await page.keyboard.insertText('正文。');
  await editor.evaluate(async field => {
    const key = (key: string, type = 'keydown') => field.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true }));
    const before = (inputType: string, data: string | null = null) => field.dispatchEvent(new InputEvent('beforeinput', { inputType, data, cancelable: true, bubbles: true }));
    const interim = '听写片段';
    key(interim);
    key('Backspace');
    for (const _letter of interim) if (before('deleteContentBackward')) document.execCommand('delete');
    await new Promise(requestAnimationFrame);
    for (const chunk of ['听写', '片段']) if (before('insertText', chunk)) document.execCommand('insertText', false, chunk);
    key(interim, 'keyup');
    key('Backspace', 'keyup');
  });
  await page.keyboard.insertText('很好。');
  await page.keyboard.insertText('很好。');
  expect(await read()).toBe('正文。很好。很好。');
});

test('a scrolled prompt stays steady between frames of a last-line edit', async ({ page, request }) => {
  const { editor, read } = await openComposer(page, request);
  await editor.focus();
  await expect(editor.locator('xpath=ancestor::form')).toHaveAttribute('data-composer-layout', 'expanded');
  await editor.fill('长段落\n'.repeat(16) + '候选');
  const offsets = await editor.evaluate(async element => {
    const frame = () => new Promise(requestAnimationFrame);
    const text = document.createTextNode(element.innerText);
    element.replaceChildren(text);
    const selectEnd = () => getSelection()!.collapse(text, text.length);
    selectEnd();
    await frame();
    element.scrollTop = element.scrollHeight;
    const samples = [element.scrollTop];
    element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    for (const candidate of ['zhong', '中']) {
      const edit = { inputType: 'insertCompositionText', bubbles: true, isComposing: true, data: candidate };
      element.dispatchEvent(new CompositionEvent('compositionupdate', edit));
      element.dispatchEvent(new InputEvent('beforeinput', edit));
      text.deleteData(text.data.lastIndexOf('\n'), text.length);
      selectEnd();
      if (candidate === '中') {
        element.dispatchEvent(new InputEvent('input', { bubbles: true, isComposing: true, inputType: 'deleteCompositionText' }));
      }
      await frame();
      await frame();
      samples.push(element.scrollTop);
      text.appendData('\n' + candidate);
      selectEnd();
      element.dispatchEvent(new InputEvent('input', edit));
      await frame();
      samples.push(element.scrollTop);
    }
    element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '中' }));
    await frame();
    samples.push(element.scrollTop);
    return samples;
  });
  expect(offsets[0]).toBeGreaterThan(0);
  expect(offsets).toEqual(offsets.map(() => offsets[0]));
  await page.keyboard.insertText('文');
  await expect.poll(read).toContain('中文');
  await editor.press('Backspace');
  expect(await editor.evaluate(element => element.scrollTop)).toBe(offsets[0]);
  await editor.press('Backspace');
  await editor.press('Backspace');
  await expect.poll(() => editor.evaluate(element => element.scrollTop)).toBeLessThan(offsets[0]);
});

test('a last-line paste after a photo keeps the prompt at the caret through late scrolls', async ({ page, request }) => {
  const { editor, tiles, read } = await openComposer(page, request);
  await editor.focus();
  await expect(editor.locator('xpath=ancestor::form')).toHaveAttribute('data-composer-layout', 'expanded');
  await editor.fill('较长的中文输入内容\n'.repeat(16) + '末行');
  await editor.evaluate(element => {
    getSelection()!.collapse(element, element.childNodes.length);
    element.scrollTop = element.scrollHeight;
  });
  await page.locator('input[type=file][accept]').setInputFiles({
    name: 'image.png', mimeType: 'image/png',
    buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=', 'base64'),
  });
  await expect(tiles).toBeVisible();
  const bottomGap = () => editor.evaluate(async element => {
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
    return element.scrollHeight - element.clientHeight - element.scrollTop;
  });
  await editor.evaluate(element => {
    element.scrollTop = element.scrollHeight;
    const clipboardData = new DataTransfer();
    clipboardData.setData('text/plain', '粘贴\n第一行\n第二行\n语音输入');
    element.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
  });
  await expect.poll(read).toContain('语音输入');
  expect.soft(Math.abs(await bottomGap())).toBeLessThanOrEqual(1);
  await editor.evaluate(element => { element.scrollTop = element.scrollHeight; });
  await page.keyboard.insertText('法');
  await expect.poll(read).toContain('语音输入法');
  await bottomGap();
  await editor.evaluate(element => { element.scrollTop -= 48; });
  expect.soft(Math.abs(await bottomGap())).toBeLessThanOrEqual(1);
  await editor.evaluate(element => {
    element.dispatchEvent(new Event('touchstart', { bubbles: true }));
    element.scrollTop -= 48;
  });
  expect(await bottomGap()).toBeGreaterThan(40);
});

test('an empty photo keeps the draft until the user replaces it', async ({ page, request }) => {
  const { editor, base, id, absPath, tiles: tile, read } = await openComposer(page, request);
  const picker = page.locator('input[type=file][accept]');
  const send = editor.locator('xpath=ancestor::form').locator('button[type=submit]');
  await editor.fill('Check this receipt');
  await editor.press('End');
  await picker.setInputFiles({ name: 'scan.png', mimeType: 'image/png', buffer: Buffer.alloc(0) });
  await expect(tile).toBeVisible();
  await send.click();
  await page.locator('.composer-send-error').click();
  await expect(page.locator('.error-mark-detail')).toContainText('scan.png');
  await expect.poll(read).toContain('Check this receipt');
  expect((await (await request.get(`${base}/api/threads/${id}`)).json()).turns).toHaveLength(0);
  await page.keyboard.press('Escape');
  await tile.click();
  await page.locator('.attachment-card-actions .is-danger').click();
  await expect(tile).toHaveCount(0);
  const replacement = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aQ1sAAAAASUVORK5CYII=', 'base64');
  await picker.setInputFiles({ name: 'scan.png', mimeType: 'image/png', buffer: replacement });
  await expect(tile).toBeVisible();
  await send.click();
  await expect.poll(async () => (await (await request.get(`${base}/api/threads/${id}`)).json()).turns.length).toBe(1);
  await expect.poll(read).toBe('');
  const directory = path.join(absPath, '.temp', 'threads', id);
  const files = await readdir(directory);
  expect(files).toHaveLength(1);
  expect(await readFile(path.join(directory, files[0]!))).toEqual(replacement);
  const detail = await (await request.get(`${base}/api/threads/${id}`)).json();
  const prompt = detail.turns[0].items.find((item: { kind: string }) => item.kind === 'userMessage').text as string;
  expect(prompt.split(`[PHOTO ./.temp/threads/${id}/${files[0]}]`).map(part => part.trim())).toEqual(['Check this receipt', '']);
});

test('plain-text composition and dictation replacements preserve inline attachment order and native text nodes', async ({ page, request }) => {
  const { editor, base, id, tiles, read } = await openComposer(page, request);
  await page.clock.install();
  await editor.fill('前文');
  await editor.press('End');
  await page.locator('input[type=file][accept]').setInputFiles({ name: 'order.png', mimeType: 'image/png', buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aQ1sAAAAASUVORK5CYII=', 'base64') });
  await expect(tiles.locator('img')).toBeVisible();
  await editor.evaluate(element => {
    element.focus();
    const span = document.createElement('span');
    // Some dictation engines wrap their provisional replacement in a span.
    span.style.color = 'inherit';
    const text = document.createTextNode('初稿 后文');
    span.append(text); element.append(span);
    (window as Window & { dictationText?: Text }).dictationText = text;
    window.getSelection()!.setPosition(text, 2);
    element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    element.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertCompositionText', data: '初稿', isComposing: true }));
  });
  await editor.evaluate(element => element.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, isComposing: true })));
  await expect.poll(read).toContain('初稿 后文');
  expect((await (await request.get(`${base}/api/threads/${id}`)).json()).turns).toHaveLength(0);
  await editor.evaluate(element => element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true })));
  await expect.poll(read).toContain('初稿 后文');
  for (const phrase of ['听写第一版', '听写修正完成']) {
    await editor.evaluate((element, phrase) => {
      const text = (window as Window & { dictationText?: Text }).dictationText!;
      if (!element.contains(text)) throw new Error('Native dictation node was replaced');
      text.data = `${phrase} 后文`;
      window.getSelection()!.setPosition(text, phrase.length);
      element.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertReplacementText', data: phrase }));
    }, phrase);
    await expect.poll(read).toContain(`${phrase} 后文`);
    // Wait for the parent draft persistence echo, the old race boundary.
    await page.clock.runFor(250);
    expect(await editor.evaluate(element => {
      const text = (window as Window & { dictationText?: Text }).dictationText!;
      const caret = window.getSelection()!;
      return element.contains(text) && caret.focusNode === text ? text.data.slice(caret.focusOffset) : null;
    })).toBe(' 后文');
  }
  await page.keyboard.insertText('追加');
  await expect.poll(read).toContain('听写修正完成追加 后文');
  await editor.press('Control+b');
  expect(await editor.locator('b,strong').count()).toBe(0);
  // Insert a file at the caret inside the dictation wrapper, before the suffix.
  await page.locator('input[type=file]:not([accept])').setInputFiles({ name: 'note.txt', mimeType: 'text/plain', buffer: Buffer.from('file-order-test') });
  await expect(tiles).toHaveCount(2);
  await editor.press('Control+End');
  await editor.press('Shift+Enter');
  await page.keyboard.insertText('第二行');
  await page.getByRole('button', { name: 'Send Prompt', exact: true }).click();
  await expect.poll(read).toBe('');
  await expect.poll(async () => (await (await request.get(`${base}/api/threads/${id}`)).json()).turns.length).toBe(1);
  const detail = await (await request.get(`${base}/api/threads/${id}`)).json();
  const prompt = detail.turns[0].items.find((item: { kind: string }) => item.kind === 'userMessage').text as string;
  // Multipart FormData normalizes line endings to CRLF on the wire.
  expect(prompt).toMatch(/^前文\s*\[PHOTO [^\]]+\]\s*听写修正完成追加\s*\[FILE [^\]]+\] 后文\r?\n第二行$/);
  expect(prompt).not.toContain('初稿');
  expect(prompt).not.toContain('第一版');
});
