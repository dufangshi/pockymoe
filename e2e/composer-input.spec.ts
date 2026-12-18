import { test, expect, type APIRequestContext, type Page } from '@playwright/test';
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
  await expect(editor).toHaveAttribute('contenteditable', 'plaintext-only');
  return { editor, base, id, absPath };
}

test('a scrolled prompt stays steady between frames of a last-line edit', async ({ page, request }) => {
  const { editor } = await openComposer(page, request);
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
  await expect(editor).toContainText('中文');
  await editor.press('Backspace');
  expect(await editor.evaluate(element => element.scrollTop)).toBe(offsets[0]);
  await editor.press('Backspace');
  await editor.press('Backspace');
  await expect.poll(() => editor.evaluate(element => element.scrollTop)).toBeLessThan(offsets[0]);
});

test('a last-line paste after a photo keeps the prompt at the caret through late scrolls', async ({ page, request }) => {
  const { editor } = await openComposer(page, request);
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
  await expect(editor.locator('[data-segment-type="attachment"]')).toBeVisible();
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
  await expect(editor).toContainText('语音输入');
  expect.soft(Math.abs(await bottomGap())).toBeLessThanOrEqual(1);
  await editor.evaluate(element => { element.scrollTop = element.scrollHeight; });
  await page.keyboard.insertText('法');
  await expect(editor).toContainText('语音输入法');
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
  const { editor, base, id, absPath } = await openComposer(page, request);
  const picker = page.locator('input[type=file][accept]');
  const tile = editor.locator('[data-segment-type="attachment"]');
  const send = editor.locator('xpath=ancestor::form').locator('button[type=submit]');
  await editor.fill('Check this receipt');
  await editor.press('End');
  await picker.setInputFiles({ name: 'scan.png', mimeType: 'image/png', buffer: Buffer.alloc(0) });
  await expect(tile).toBeVisible();
  await send.click();
  await page.locator('.composer-send-error').click();
  await expect(page.locator('.error-mark-detail')).toContainText('scan.png');
  await expect(editor).toContainText('Check this receipt');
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
  await expect(editor).toBeEmpty();
  const directory = path.join(absPath, '.temp', 'threads', id);
  const files = await readdir(directory);
  expect(files).toHaveLength(1);
  expect(await readFile(path.join(directory, files[0]!))).toEqual(replacement);
  const detail = await (await request.get(`${base}/api/threads/${id}`)).json();
  const prompt = detail.turns[0].items.find((item: { kind: string }) => item.kind === 'userMessage').text as string;
  expect(prompt.split(`[PHOTO ./.temp/threads/${id}/${files[0]}]`).map(part => part.trim())).toEqual(['Check this receipt', '']);
});

test('plain-text composition and dictation replacements preserve inline attachment order and native text nodes', async ({ page, request }) => {
  const { editor, base, id } = await openComposer(page, request);
  await page.clock.install();
  await editor.fill('前文');
  await editor.press('End');
  await page.locator('input[type=file][accept]').setInputFiles({ name: 'order.png', mimeType: 'image/png', buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aQ1sAAAAASUVORK5CYII=', 'base64') });
  await expect(editor.locator('[data-segment-type="attachment"] img')).toBeVisible();
  await editor.evaluate(element => {
    element.focus();
    const span = document.createElement('span');
    // Some dictation engines wrap their provisional replacement in a span.
    span.style.color = 'inherit';
    const text = document.createTextNode('初稿 后文');
    span.append(text); element.append(span);
    (window as Window & { dictationText?: Text }).dictationText = text;
    const selection = window.getSelection()!;
    selection.setPosition(text, 2);
    element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    element.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertCompositionText', data: '初稿', isComposing: true }));
  });
  await editor.evaluate(element => element.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, isComposing: true })));
  await expect(editor).toContainText('初稿 后文');
  expect((await (await request.get(`${base}/api/threads/${id}`)).json()).turns).toHaveLength(0);
  await editor.evaluate(element => element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true })));
  await expect(editor).toContainText('初稿 后文');
  for (const phrase of ['听写第一版', '听写修正完成']) {
    await editor.evaluate((element, phrase) => {
      const text = (window as Window & { dictationText?: Text }).dictationText!;
      expectLiveNode(text, element);
      text.data = `${phrase} 后文`;
      window.getSelection()!.setPosition(text, phrase.length);
      element.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertReplacementText', data: phrase }));
      function expectLiveNode(text: Text, editor: Element) { if (!editor.contains(text)) throw new Error('Native dictation node was replaced'); }
    }, phrase);
    await expect(editor).toContainText(`${phrase} 后文`);
    // Wait for the parent draft persistence echo, the old race boundary.
    await page.clock.runFor(250);
    await expect.poll(() => editor.evaluate(element => element.contains((window as Window & { dictationText?: Text }).dictationText!))).toBe(true);
  }
  await page.keyboard.insertText('追加');
  await expect(editor).toContainText('听写修正完成追加 后文');
  await editor.press('Control+b');
  expect(await editor.locator('b,strong').count()).toBe(0);
  // Insert a file at the caret inside the dictation wrapper, before the suffix.
  await page.locator('input[type=file]:not([accept])').setInputFiles({ name: 'note.txt', mimeType: 'text/plain', buffer: Buffer.from('file-order-test') });
  await expect(editor.locator('[data-segment-type="attachment"]')).toHaveCount(2);
  await editor.press('Control+End');
  await editor.press('Shift+Enter');
  await page.keyboard.insertText('第二行');
  await page.getByRole('button', { name: 'Send Prompt', exact: true }).click();
  await expect(editor).toHaveText('');
  await expect.poll(async () => (await (await request.get(`${base}/api/threads/${id}`)).json()).turns.length).toBe(1);
  const detail = await (await request.get(`${base}/api/threads/${id}`)).json();
  const prompt = detail.turns[0].items.find((item: { kind: string }) => item.kind === 'userMessage').text as string;
  // Multipart FormData normalizes line endings to CRLF on the wire.
  expect(prompt).toMatch(/^前文\s*\[PHOTO [^\]]+\]\s*听写修正完成追加\s*\[FILE [^\]]+\] 后文\r?\n第二行$/);
  expect(prompt).not.toContain('初稿');
  expect(prompt).not.toContain('第一版');
});
