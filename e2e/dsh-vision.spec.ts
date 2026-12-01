import { expect, test, type APIRequestContext } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import { homedir } from 'node:os';
import path from 'node:path';

// Real DSH (`--profile web --patch dsh-acp-app` in 0.14.15+) without external model
// credentials: uses both the keyless scripted provider (`e2e-scripted/vision`,
// `e2e-scripted/scripted`) and an in-process OpenAI-compatible mock server whose
// `/v1/models` omits `input_modalities` for `deepseek-v4-1-flash-1017`.
test.skip(
  process.env.E2E_REAL_DSH !== '1' || process.env.E2E_DSH_SCRIPTED !== '1',
  'Use E2E_REAL_DSH=1 E2E_DSH_SCRIPTED=1 with an isolated E2E_DSH_HOME and dsh on PATH',
);
test.describe.configure({ mode: 'serial' });

const base = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 8787}`;
const dshHome = path.resolve(process.env.E2E_DSH_HOME ?? '.local/missing-dsh-home');
const workspaceDir = path.resolve(
  process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright',
  `dsh-vision-${Date.now()}`,
);
const TINY_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==',
  'base64',
);

let mockServer: Server | null = null;
let mockBaseUrl = '';

function inspectOpenAiMessages(messages: Array<{ role?: string; content?: unknown }> = []) {
  let imageCount = 0;
  let linkCount = 0;
  const types: string[] = [];
  for (const m of messages) {
    if (m.role !== 'user') continue;
    if (Array.isArray(m.content)) {
      for (const part of m.content as Array<{ type?: string; text?: string }>) {
        if (part.type) types.push(part.type);
        if (part.type === 'image_url' || part.type === 'input_image' || part.type === 'image') {
          imageCount += 1;
        }
        if (part.type === 'text' && String(part.text ?? '').includes('resource_link')) {
          linkCount += 1;
        }
      }
    } else if (typeof m.content === 'string') {
      types.push('string');
      if (m.content.includes('resource_link')) linkCount += 1;
    }
  }
  return { imageCount, linkCount, types };
}

function injectPlugin(patchPath: string, id: string, file: string) {
  if (!existsSync(patchPath)) return;
  const current = readFileSync(patchPath, 'utf8');
  if (current.includes(id)) return;
  const row = `- insert:\n    - id: ${id}\n      name: ${JSON.stringify(path.resolve(file))}\n`;
  const rows = current.split('\n').filter((line) => line.trim() && !line.trim().startsWith('#'));
  writeFileSync(patchPath, rows.join('').trim() === '[]' ? row : `${current.trimEnd()}\n${row}`);
}

test.beforeAll(async () => {
  if (dshHome === path.join(homedir(), '.dsh')) {
    throw new Error('E2E_DSH_HOME must not be the working DSH home');
  }
  for (const prof of ['web', 'acp']) {
    const dir = path.join(dshHome, 'profiles', prof);
    if (!existsSync(path.join(dir, 'package.json'))) {
      execFileSync('dsh', ['--profile', prof, '--dump-config'], {
        env: { ...process.env, DSH_HOME: dshHome, DSH_TELEMETRY_DISABLED: '1' },
        stdio: 'ignore',
      });
    }
    injectPlugin(
      path.join(dir, 'cordis.patch.yml'),
      'pockymoe-e2e-scripted-llm',
      'e2e/fixtures/dsh-scripted-llm.mjs',
    );
  }
  mkdirSync(workspaceDir, { recursive: true });

  mockServer = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      if (req.method === 'GET' && req.url?.endsWith('/models')) {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(
          JSON.stringify({
            object: 'list',
            data: [
              // Neither model declares `input_modalities` upstream:
              // - deepseek-v4-1-flash-1017 must inherit ["text","image"] from Pockymoe's catalog;
              // - custom-vision-model must inherit ["text","image"] from owner `modelInputs`.
              { id: 'deepseek-v4-1-flash-1017', object: 'model', name: 'DeepSeek V4.1 Flash 1017' },
              { id: 'custom-vision-model', object: 'model', name: 'Custom Vision Model' },
            ],
          }),
        );
        return;
      }
      if (req.method === 'POST' && req.url?.includes('/chat/completions')) {
        const body = JSON.parse(raw || '{}') as {
          model?: string;
          stream?: boolean;
          messages?: Array<{ role?: string; content?: unknown }>;
        };
        const info = inspectOpenAiMessages(body.messages);
        const reply = `MOCK_OPENAI model=${body.model ?? ''} IMAGES=${info.imageCount} LINKS=${info.linkCount} TYPES=${info.types.join(',')}`;
        if (body.stream) {
          res.writeHead(200, {
            'content-type': 'text/event-stream',
            'cache-control': 'no-cache',
            connection: 'keep-alive',
          });
          const id = `chatcmpl-${Date.now()}`;
          res.write(
            `data: ${JSON.stringify({
              id,
              object: 'chat.completion.chunk',
              created: Math.floor(Date.now() / 1000),
              model: body.model,
              choices: [{ index: 0, delta: { role: 'assistant', content: reply }, finish_reason: null }],
            })}\n\n`,
          );
          res.write(
            `data: ${JSON.stringify({
              id,
              object: 'chat.completion.chunk',
              created: Math.floor(Date.now() / 1000),
              model: body.model,
              choices: [{ index: 0, delta: {}, finish_reason: 'stop' }],
              usage: { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 },
            })}\n\n`,
          );
          res.write('data: [DONE]\n\n');
          res.end();
        } else {
          res.writeHead(200, { 'content-type': 'application/json' });
          res.end(
            JSON.stringify({
              id: `chatcmpl-${Date.now()}`,
              object: 'chat.completion',
              created: Math.floor(Date.now() / 1000),
              model: body.model,
              choices: [{ index: 0, message: { role: 'assistant', content: reply }, finish_reason: 'stop' }],
              usage: { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 },
            }),
          );
        }
        return;
      }
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: 'not found' }));
    });
  });
  await new Promise<void>((resolve, reject) => {
    mockServer!.once('error', reject);
    mockServer!.listen(0, '127.0.0.1', () => {
      const address = mockServer!.address();
      if (!address || typeof address === 'string') {
        reject(new Error('Failed to resolve mock server address'));
        return;
      }
      mockBaseUrl = `http://127.0.0.1:${address.port}/v1`;
      resolve();
    });
  });
});

test.afterAll(async () => {
  if (mockServer) {
    await new Promise<void>((resolve) => mockServer!.close(() => resolve()));
    mockServer = null;
  }
});

async function createWorkspace(request: APIRequestContext, slug: string) {
  const absPath = path.join(workspaceDir, slug);
  mkdirSync(absPath, { recursive: true });
  const response = await request.post(`${base}/api/workspaces`, {
    data: { absPath, label: `DSH vision ${slug}` },
  });
  expect(response.ok(), await response.text()).toBeTruthy();
  return response.json();
}

async function sendPhotoTurn(request: APIRequestContext, threadId: string) {
  const before = (await (await request.get(`${base}/api/threads/${threadId}`)).json()).turns.length;
  const accepted = await request.post(`${base}/api/threads/${threadId}/prompt`, {
    multipart: {
      prompt: 'IMAGES? [PHOTO red.png]',
      attachmentManifest: JSON.stringify([
        {
          clientId: 'red',
          kind: 'photo',
          originalName: 'red.png',
          placeholder: '[PHOTO red.png]',
        },
      ]),
      attachments: { name: 'red.png', mimeType: 'image/png', buffer: TINY_PNG },
    },
  });
  expect(accepted.ok(), await accepted.text()).toBeTruthy();
  let finalText = '';
  await expect
    .poll(
      async () => {
        const current = await (await request.get(`${base}/api/threads/${threadId}`)).json();
        const turn = current.turns.at(-1);
        if (current.turns.length <= before || current.thread.status === 'running' || !turn) {
          return 'pending';
        }
        finalText = (turn.items as Array<{ text?: string }>).map((item) => item.text ?? '').join(' ');
        return `${turn.status} ${finalText}`;
      },
      { timeout: 60_000 },
    )
    .toMatch(/^completed /);
  return finalText;
}

test('DSH web profile delivers inline images for catalog deepseek-v4-1-flash-1017 and owner-marked models', async ({
  request,
}) => {
  // 1. Save an OpenAI-compatible upstream whose /models omits input_modalities for both models,
  //    and mark only `custom-vision-model` via owner `modelInputs`.
  const savedResp = await request.post(`${base}/api/management/connections`, {
    data: {
      name: 'DSH Vision Mock',
      protocol: 'openai_chat',
      baseUrl: mockBaseUrl,
      apiKey: 'synthetic-vision-key',
      model: 'deepseek-v4-1-flash-1017',
      modelInputs: { 'custom-vision-model': ['text', 'image'] },
    },
  });
  expect(savedResp.ok(), await savedResp.text()).toBeTruthy();
  const conn = await savedResp.json();

  // Discover models so both models enter the connection catalog.
  const discResp = await request.post(`${base}/api/management/connections/models`, {
    data: {
      id: conn.id,
      revision: conn.revision,
      name: conn.name,
      protocol: conn.protocol,
      baseUrl: conn.baseUrl,
      model: conn.model,
    },
  });
  expect(discResp.ok(), await discResp.text()).toBeTruthy();
  const discovered = await discResp.json();
  const flashInCatalog = discovered.models.find(
    (m: { id: string }) => m.id === 'deepseek-v4-1-flash-1017',
  );
  expect(flashInCatalog?.input).toEqual(['text', 'image']);

  // Apply to DeepSeek Harness.
  const applyResp = await request.post(`${base}/api/management/connections/${conn.id}/apply`, {
    data: { harness: 'deepseek', model: 'deepseek-v4-1-flash-1017' },
  });
  expect(applyResp.ok(), await applyResp.text()).toBeTruthy();

  const workspace = await createWorkspace(request, 'catalog-and-override');

  // Verify default-route thread (model: null) ALSO sees inline image on web profile!
  const defaultThreadResp = await request.post(`${base}/api/threads/start`, {
    data: {
      workspaceId: workspace.id,
      provider: 'acp',
      agentId: 'deepseek',
      model: '',
      title: 'DSH default flash vision',
      approvalMode: 'guarded',
    },
  });
  expect(defaultThreadResp.ok(), await defaultThreadResp.text()).toBeTruthy();
  const defaultThread = await defaultThreadResp.json();
  const defaultReply = await sendPhotoTurn(request, defaultThread.id);
  expect(defaultReply).toMatch(/model=deepseek-v4-1-flash-1017 IMAGES=1 LINKS=0/);

  // Verify the owner-marked `custom-vision-model` route sees inline image too.
  const modelsResp = await request.get(`${base}/api/agent-runtimes/acp/models`, {
    params: { agentId: 'deepseek', cwd: workspace.absPath },
  });
  expect(modelsResp.ok(), await modelsResp.text()).toBeTruthy();
  const acpModels = (await modelsResp.json()) as Array<{ model: string; input?: string[] }>;
  const customRoute = acpModels.find((m) => m.model.includes('"custom-vision-model"'));
  expect(customRoute?.input).toEqual(['text', 'image']);

  const customThread = await (
    await request.post(`${base}/api/threads/start`, {
      data: {
        workspaceId: workspace.id,
        provider: 'acp',
        agentId: 'deepseek',
        model: customRoute!.model,
        title: 'DSH owner override vision',
        approvalMode: 'guarded',
      },
    })
  ).json();
  const customReply = await sendPhotoTurn(request, customThread.id);
  expect(customReply).toMatch(/model=custom-vision-model IMAGES=1 LINKS=0/);
});

test('switching mid-thread from a text-only DSH model to a vision model delivers inline images', async ({
  request,
}) => {
  const workspace = await createWorkspace(request, 'mid-thread-switch');
  const thread = await (
    await request.post(`${base}/api/threads/start`, {
      data: {
        workspaceId: workspace.id,
        provider: 'acp',
        agentId: 'deepseek',
        model: '["e2e-scripted","scripted"]',
        title: 'DSH switch to vision',
        approvalMode: 'guarded',
      },
    })
  ).json();

  // First turn boots the session on text-only `e2e-scripted/scripted`.
  const firstAccepted = await request.post(`${base}/api/threads/${thread.id}/prompt`, {
    data: { prompt: 'hello on text-only model' },
  });
  expect(firstAccepted.ok(), await firstAccepted.text()).toBeTruthy();
  await expect
    .poll(
      async () => {
        const current = await (await request.get(`${base}/api/threads/${thread.id}`)).json();
        return current.turns.length >= 1 && current.thread.status !== 'running'
          ? current.turns.at(-1).status
          : 'pending';
      },
      { timeout: 60_000 },
    )
    .toBe('completed');

  const capsBefore = await (await request.get(`${base}/api/threads/${thread.id}/capabilities`)).json();
  expect(capsBefore.negotiated?.promptCapabilities?.image).toBe(false);

  // Switch the thread mid-flight (while idle) to `e2e-scripted/vision`, then send a photo.
  const switched = await request.patch(`${base}/api/threads/${thread.id}/settings`, {
    data: { model: '["e2e-scripted","vision"]' },
  });
  expect(switched.ok(), await switched.text()).toBeTruthy();

  const reply = await sendPhotoTurn(request, thread.id);
  expect(reply).toMatch(/IMAGES=1 LINKS=0 TYPES=image\/png/);

  const capsAfter = await (await request.get(`${base}/api/threads/${thread.id}/capabilities`)).json();
  expect(capsAfter.negotiated?.promptCapabilities?.image).toBe(true);
});

test('composer warns before sending a photo on a non-vision model and clears when switched to vision', async ({
  page,
  request,
}) => {
  const workspace = await createWorkspace(request, 'composer-warning');
  const thread = await (
    await request.post(`${base}/api/threads/start`, {
      data: {
        workspaceId: workspace.id,
        provider: 'acp',
        agentId: 'deepseek',
        model: '["e2e-scripted","scripted"]',
        title: 'DSH composer warning',
        approvalMode: 'guarded',
      },
    })
  ).json();

  await page.goto(`/threads/${thread.id}`);
  const later = page.getByRole('button', { name: 'Later', exact: true });
  if (await later.isVisible({ timeout: 2000 }).catch(() => false)) {
    await later.click();
  }
  const composer = page.getByTestId('chat-composer');
  await expect(composer).toBeVisible();

  // Focus the prompt to expand the composer and wait for model metadata to load.
  await composer.getByRole('textbox', { name: 'Prompt' }).click();
  const modelButton = composer.getByRole('button', { name: /Scripted/i });
  await expect(modelButton).toBeVisible();

  // Attach a PNG photo without sending (hidden inputs live in ComposerFrame outside the form).
  const photoInput = page.locator('input[type="file"][accept="image/*"]').first();
  await photoInput.setInputFiles({
    name: 'sample.png',
    mimeType: 'image/png',
    buffer: TINY_PNG,
  });

  const notice = composer.locator('[data-composer-image-unsupported]');
  await expect(notice).toBeVisible();
  await expect(notice).toContainText('Not sent: this model does not read images');
  await expect(notice).toContainText('Settings → Upstreams');

  const photoChip = composer.locator('[data-segment-type="attachment"][data-kind="photo"]');
  await expect(photoChip).toHaveAttribute('data-image-unsupported', 'true');
  await expect(photoChip).toContainText('Not sent');

  // Tapping the chip opens its card with the same warning notice.
  await photoChip.click();
  const cardNotice = page.locator('.attachment-card-notice');
  await expect(cardNotice).toBeVisible();
  await expect(cardNotice).toContainText('Not sent: this model does not read images');
  await page.keyboard.press('Escape');

  // Switch the model via the composer model picker to `Scripted Vision`: warning clears immediately!
  await modelButton.click();
  await page.getByRole('menuitemradio', { name: /Scripted Vision/i }).click();

  await expect(notice).toHaveCount(0);
  await expect(photoChip).not.toHaveAttribute('data-image-unsupported', 'true');
  await expect(photoChip).not.toContainText('Not sent');
});
