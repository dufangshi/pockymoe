import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:net';
import { createServer as createHttpServer, request as httpRequest } from 'node:http';
import { once } from 'node:events';
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { apply, routeSwitchCompaction } from '../crates/runtime/src/acp/deepseek-bridge.mjs';

test('DSH switch compaction uses the destination while keeping session and policy isolation', async () => {
  const previous = Object.freeze({ provider: 'retired', model: 'deepseek-v4.1-flash-1017' });
  const agent = { session: { requestHeader: () => ({ config: previous }) } };
  const target = { provider: 'active', model: 'deepseek-v4.1-flash-1214' };
  const engine = {
    config: { modelPolicies: [], summarizationProvider: '', summarizationModel: '' },
    async compactPressure(owner, header, signal) {
      await Promise.resolve();
      signal.throwIfAborted();
      return this.summarize(owner);
    },
    summarize(owner) {
      const old = owner.session.requestHeader().config;
      const rule = this.config.modelPolicies.find(entry => entry.provider === old.provider && entry.model === old.model);
      const provider = rule?.summarizationProvider ?? this.config.summarizationProvider;
      const model = rule?.summarizationModel ?? this.config.summarizationModel;
      if (!provider) throw Error('404 model_not_found');
      return { provider, model };
    },
  };
  const original = engine.compactPressure;
  const restore = routeSwitchCompaction(engine);
  const run = (config, switching = true, signal = new AbortController().signal) =>
    engine.compactPressure(agent, { config }, signal, switching);
  const other = { provider: 'another', model: 'other' };
  assert.deepEqual(await Promise.all([run(target), run(other)]), [target, other]);
  assert.equal(agent.session.requestHeader().config, previous);
  await assert.rejects(run(target, false), /404/);
  await assert.rejects(run(previous), /404/);
  await assert.rejects(run(target, true, AbortSignal.abort()), { name: 'AbortError' });
  engine.config.modelPolicies = [{ ...previous, summarizationProvider: '', summarizationModel: '' }];
  assert.deepEqual(await run(target), target);
  engine.config.modelPolicies = [{ ...previous, summarizationProvider: 'pinned', summarizationModel: 'small' }];
  assert.deepEqual(await run(target), { provider: 'pinned', model: 'small' });
  restore();
  assert.equal(engine.compactPressure, original);
  assert.equal(routeSwitchCompaction({}), undefined);
});

test('DSH switch compaction does not wrap an already patched engine again', async () => {
  const previous = { provider: 'old', model: 'old-model' };
  const target = { provider: 'next', model: 'next-model' };
  const compactPressure = function (agent) {
    return this.summarize(agent);
  };
  const engine = {
    config: { modelPolicies: [], summarizationProvider: '', summarizationModel: '' },
    compactPressure,
    summarize(agent) {
      return this.config.summarizationModel || agent.session.requestHeader().config.model;
    },
  };
  const firstRestore = routeSwitchCompaction(engine);
  const installed = engine.compactPressure;
  const secondRestore = routeSwitchCompaction(engine);
  assert.equal(engine.compactPressure, installed);
  assert.deepEqual(
    engine.compactPressure(
      { session: { requestHeader: () => ({ config: previous }) } },
      { config: target },
      undefined,
      true,
    ),
    target.model,
  );
  secondRestore();
  assert.equal(engine.compactPressure, installed);
  firstRestore();
  assert.equal(engine.compactPressure, compactPressure);
});

// A minimal DSH context: event listeners, injected services and appReady.
function fakeDsh(overrides = {}) {
  const listeners = new Map();
  let ready;
  const agent = { id: 'session-1', session: { id: 'session-1' } };
  const calls = [];
  const services = {
    agents: {
      roots: () => [agent],
      list: () => [agent],
      isOwnedBy: () => false,
      get: id => (id === agent.id ? agent : undefined),
    },
    sessionProjections: {
      onChanged: () => () => {},
      snapshot: () => ({ values: { plan: { active: false, pending: false }, permissions: { currentValue: 'workspace-write' } } }),
    },
    typertGateway: {
      invoke: async ({ namespace, method, args }) => {
        calls.push(`${namespace}/${method}`);
        if (namespace === 'pluginManager' && method === 'listPlugins') {
          return [
            { entryId: 'include', moduleName: 'cordis:include', enabled: true, readOnlyReason: 'unaddressable' },
            { entryId: 'include:llm', moduleName: '@deepseek-ai/dsh-llm', enabled: true, fiberPhase: 'active',
              meta: { title: 'LLM', description: 'Provider-neutral' }, patchId: 'llm', config: { apiKey: 'never-export-this' } },
          ];
        }
        if (namespace === 'permissionPresets') return { options: [{ value: 'read-only' }, { value: 'workspace-write' }], defaultPreset: 'workspace-write' };
        if (namespace === 'commands' && method === 'list') {
          return [{ name: 'plan', description: 'Plan' }, { name: 'review', description: 'Review', input: { hint: '<path>' } }];
        }
        if (namespace === 'commands' && method === 'execute') return { commandId: 'c1', result: { kind: 'success', text: args.line } };
        return [];
      },
    },
    commands: {},
    goals: {},
    ...overrides,
  };
  const ctx = {
    appReady: { onReady: fn => { ready = fn; return () => {}; } },
    on: (event, fn) => { listeners.set(event, fn); },
    inject: (deps, fn) => fn(ctx),
    get: name => services[name],
    loader: { entries: () => [] },
    llm: {
      listProviders: () => [{ id: 'custom', name: 'Custom' }],
      listModels: async () => [{ id: 'with-reasoning', name: 'Reasoning' }, { id: 'plain', name: 'Plain' }],
      resolveModelInfo: async (_, model) => (model === 'plain' ? {} : { reasoning: { efforts: [{ id: 'xhigh', name: 'Xhigh' }] } }),
    },
    ...services,
  };
  return { ctx, listeners, agent, calls, ready: () => ready() };
}

async function supervisor() {
  const server = createServer();
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const connection = new Promise(resolve => server.once('connection', resolve));
  return { server, port: server.address().port, connection };
}

// The plugin's dispose effect closes its socket; then the server can close.
async function stop(server, dsh) {
  dsh?.listeners.get('dispose')?.();
  await new Promise(resolve => server.close(resolve));
}

function lines(socket) {
  const queue = [];
  const waiters = [];
  let buffer = '';
  socket.on('data', data => {
    buffer += data;
    let index;
    while ((index = buffer.indexOf('\n')) >= 0) {
      const message = JSON.parse(buffer.slice(0, index));
      buffer = buffer.slice(index + 1);
      const waiter = waiters.shift();
      if (waiter) waiter(message); else queue.push(message);
    }
  });
  return () => (queue.length ? Promise.resolve(queue.shift()) : new Promise(resolve => waiters.push(resolve)));
}

test('steering injects into the running loop without waking idle sessions or following up', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh({ agentLoop: {} });
  const received = [];
  dsh.agent.inject = message => received.push(message);
  dsh.agent.followup = () => assert.fail('steering must not queue a new turn');
  dsh.agent.steer = () => assert.fail('steering must not wake an idle loop');
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    assert.equal((await next()).hello.features.steer, true);
    const send = (id, sessionId, prompt) => socket.write(JSON.stringify({ id, method: 'steer', params: { sessionId, prompt } }) + '\n');
    dsh.agent.status = 'running';
    send(1, 'session-1', 'Change direction now');
    assert.equal((await next()).result.outcome, 'injected');
    assert.equal(received.length, 1);
    assert.equal(received[0].role, 'user');
    assert.deepEqual(received[0].source, { kind: 'user' });
    assert.deepEqual(received[0].content, [{ type: 'text', text: 'Change direction now' }]);
    assert.match(received[0].id, /^[0-9a-f-]{36}$/);
    dsh.agent.status = 'idle';
    send(2, 'session-1', 'Too late');
    assert.deepEqual((await next()).result, { outcome: 'promptRequired', reason: 'noRunningTurn' });
    assert.equal(received.length, 1);
    send(3, 'child-session', 'Wrong owner');
    assert.match((await next()).error.message, /not live/);
    dsh.agent.status = 'running';
    send(4, 'session-1', '  ');
    assert.match((await next()).error.message, /text prompt/);
    delete dsh.agent.inject;
    send(5, 'session-1', 'Unsupported');
    assert.match((await next()).error.message, /does not support steering/);
  } finally { await stop(server, dsh); }
});

test('hello carries per-model reasoning and allowlisted inventory, never plugin config', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  try {
    apply(dsh.ctx, { port, token: 'test-token' });
    dsh.ready();
    const next = lines(await connection);
    const hello = await next();
    assert.equal(hello.token, 'test-token');
    assert.equal(hello.hello.protocol, 1);
    assert.equal(hello.hello.features.steer, false);
    assert.equal(hello.hello.models[0].model, '["custom","with-reasoning"]');
    assert.deepEqual(hello.hello.models[0].supportedReasoningEfforts.map(e => e.reasoningEffort), ['', 'xhigh']);
    assert.deepEqual(hello.hello.models[1].supportedReasoningEfforts, []);
    assert.deepEqual(hello.hello.plugins.map(plugin => plugin.id), ['include:llm']);
    assert.deepEqual(hello.hello.permissionPresets, ['read-only', 'workspace-write']);
    assert.equal(hello.hello.features.commands, true);
    assert.equal(JSON.stringify(hello).includes('never-export-this'), false);
  } finally { await stop(server, dsh); }
});

test('remote calls and commands are allowlisted; settings accept scalars only', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh({ settings: { describe: () => [], mutate: async () => {} } });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const send = message => socket.write(JSON.stringify(message) + '\n');
    send({ id: 1, method: 'invoke', params: { namespace: 'credentials', method: 'set', args: {} } });
    assert.match((await next()).error.message, /not available/);
    // Any command DSH registered for the session runs, plugin commands included.
    send({ id: 2, method: 'command', params: { sessionId: 'session-1', line: '/unknown leak' } });
    assert.match((await next()).error.message, /has no command \/unknown/);
    send({ id: 9, method: 'command', params: { sessionId: 'session-1', line: 'review src' } });
    assert.match((await next()).error.message, /has no command/);
    send({ id: 10, method: 'command', params: { sessionId: 'session-1', line: '/review src' } });
    assert.equal((await next()).result.result.text, '/review src');
    send({ id: 3, method: 'command', params: { sessionId: 'session-1', line: '/plan off' } });
    assert.equal((await next()).result.result.text, '/plan off');
    send({ id: 4, method: 'updateSetting', params: { ns: 'llm-pi-ai', key: 'providers', value: 'x' } });
    assert.match((await next()).error.message, /not editable/);
    send({ id: 5, method: 'updateSetting', params: { ns: 'permission', key: 'defaultPreset', value: '!!js 1', revision: 1 } });
    assert.match((await next()).error.message, /YAML tags/);
    send({ id: 7, method: 'updateSetting', params: { ns: 'agent-loop', key: 'maxParallelToolCalls', value: '4', revision: 1 } });
    assert.match((await next()).error.message, /expects a number/);
    send({ id: 8, method: 'updateSetting', params: { ns: 'agent-loop', key: 'maxParallelToolCalls', value: 4 } });
    assert.match((await next()).error.message, /revision is required/);
    send({ id: 6, method: 'session', params: { sessionId: 'session-1' } });
    const session = (await next()).result;
    assert.deepEqual(session.commands, [
      { name: 'plan', description: 'Plan', hint: null },
      { name: 'review', description: 'Review', hint: '<path>' },
    ]);
    assert.equal(session.projections.permissions.currentValue, 'workspace-write');
  } finally { await stop(server, dsh); }
});

test('questions wait for the supervisor and coalesced stream text reaches it', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const asked = dsh.listeners.get('user-questions/request')(
      { agent: dsh.agent, questions: [{ id: 'q', question: 'Approve?', options: [{ label: 'Yes' }] }] },
      () => Promise.reject(new Error('fell through')),
    );
    const question = await next();
    assert.equal(question.event, 'question');
    assert.equal(question.sessionId, 'session-1');
    socket.write(JSON.stringify({ answer: question.questionId, result: { answers: [{ id: 'q', selected: ['Yes'] }] } }) + '\n');
    assert.deepEqual(await asked, { answers: [{ id: 'q', selected: ['Yes'] }] });

    const stream = dsh.listeners.get('agent/assistant-stream');
    stream({ agent: dsh.agent, frame: { type: 'start', attemptId: 'a1', step: 1 } });
    for (const text of ['Hel', 'lo']) {
      stream({ agent: dsh.agent, frame: { type: 'chunk', attemptId: 'a1', chunk: { type: 'text-delta', text } } });
    }
    stream({ agent: dsh.agent, frame: { type: 'end', attemptId: 'a1', outcome: { kind: 'committed', eventType: 'assistant/message' } } });
    assert.equal((await next()).kind, 'start');
    assert.deepEqual(await next(), { event: 'stream', sessionId: 'session-1', attemptId: 'a1', kind: 'text', text: 'Hello' });
    assert.equal((await next()).outcome, 'committed');
  } finally { await stop(server, dsh); }
});

test('profile edits are backed up first and application bundles stay locked', async () => {
  const { server, port, connection } = await supervisor();
  const dir = mkdtempSync(join(tmpdir(), 'dsh-profile-'));
  writeFileSync(join(dir, 'cordis.patch.yml'), '[ { id: web, disabled: true } ]\n');
  writeFileSync(join(dir, 'package.json'), '{}');
  const dsh = fakeDsh({ profileContext: { name: 'acp', dir, patchPath: join(dir, 'cordis.patch.yml'), installAnchor: join(dir, 'package.json') } });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const send = message => socket.write(JSON.stringify(message) + '\n');
    send({ id: 1, method: 'invoke', params: { namespace: 'pluginManager', method: 'setBundleEnabled', args: { name: '@deepseek-ai/dsh-headless', enabled: true } } });
    assert.match((await next()).error.message, /application bundle/);
    assert.throws(() => readdirSync(join(dir, '.remote-codex', 'backups')));
    send({ id: 2, method: 'invoke', params: { namespace: 'pluginManager', method: 'setPluginEnabled', args: { id: 'include:web', enabled: true } } });
    await next();
    const [backup] = readdirSync(join(dir, '.remote-codex', 'backups'));
    assert.equal(readFileSync(join(dir, '.remote-codex', 'backups', backup, 'cordis.patch.yml'), 'utf8'), '[ { id: web, disabled: true } ]\n');
  } finally { await stop(server, dsh); }
});

test('background subagents keep their root session busy', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  const child = { id: 'child-1', status: 'idle' };
  dsh.agent.status = 'idle';
  dsh.ctx.agents.list = () => [dsh.agent, child];
  dsh.ctx.agents.isOwnedBy = (id, owner) => id === 'child-1' && owner === dsh.agent;
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const next = lines(await connection);
    await next();
    const status = dsh.listeners.get('agent/status');
    status({ agent: dsh.agent, status: 'running' });
    assert.deepEqual(await next(), { event: 'status', sessionId: 'session-1', status: 'running', rootRunning: true, activeSubagents: [] });
    // The root goes idle while its background child still runs: still busy.
    child.status = 'running';
    status({ agent: dsh.agent, status: 'idle' });
    const waiting = await next();
    assert.equal(waiting.status, 'running');
    assert.equal(waiting.rootRunning, false);
    assert.equal(waiting.activeSubagents[0].id, child.id);
    assert.equal(waiting.activeSubagents[0].isBackground, true);
    status({ agent: child, status: 'idle' });
    assert.deepEqual(await next(), { event: 'status', sessionId: 'session-1', status: 'idle', rootRunning: false, activeSubagents: [] });
  } finally { await stop(server, dsh); }
});

test('steering wakes only the watched root with live descendants and keeps its running children visible', async () => {
  const { server, port, connection } = await supervisor();
  const root = { id: 'parent', status: 'running' };
  const child = { id: 'helper', status: 'idle' };
  const other = { id: 'other', status: 'running' };
  const agents = [root, child, other];
  const dsh = fakeDsh({
    agents: { list: () => agents, get: id => agents.find(agent => agent.id === id) },
    subagents: { rootOf: agent => agent === child ? root : agent, namesOf: () => ({ self: 'reviewer' }) },
  });
  const delivered = [];
  const status = (agent, status) => {
    agent.status = status;
    dsh.listeners.get('agent/status')({ agent, status });
  };
  root.inject = message => delivered.push(['inject', message.content[0].text]);
  root.steer = message => {
    delivered.push(['wake', message.content[0].text]);
    status(root, 'running');
  };
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const send = (id, method, turnId = 'current') => socket.write(JSON.stringify({
      id, method, params: { sessionId: root.id, turnId, prompt: 'correction' },
    }) + '\n');
    send(1, 'watchTurn');
    await next();
    status(child, 'running');
    const concurrent = await next();
    assert.equal(concurrent.rootRunning, true);
    assert.equal(concurrent.activeSubagents.length, 1);
    assert.equal(concurrent.activeSubagents[0].name, 'reviewer');
    status(root, 'idle');
    const wait = await next();
    assert.equal(wait.rootRunning, false);
    assert.deepEqual(wait.activeSubagents, concurrent.activeSubagents);
    send(2, 'session');
    assert.deepEqual((await next()).result.activeSubagents, wait.activeSubagents);
    send(3, 'steer', 'previous');
    assert.equal((await next()).result.reason, 'turnChanged');
    send(4, 'steer');
    assert.deepEqual(await next(), concurrent);
    assert.equal((await next()).result.outcome, 'awakened');
    send(5, 'steer');
    assert.equal((await next()).result.outcome, 'injected');
    status(child, 'idle');
    assert.deepEqual((await next()).activeSubagents, []);
    status(root, 'idle');
    assert.equal((await next()).status, 'idle');
    send(6, 'steer');
    assert.equal((await next()).result.reason, 'noRunningTurn');
    assert.deepEqual(delivered, [['wake', 'correction'], ['inject', 'correction']]);
  } finally { await stop(server, dsh); }
});

test('external DSH runs stay attributed to their parent until their own end event', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  dsh.agent.status = 'idle';
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const next = lines(await connection);
    await next();
    const start = dsh.listeners.get('subagent/start');
    const end = dsh.listeners.get('subagent/end');
    const child = { local: false, provider: 'external', parentSessionId: dsh.agent.id, id: 'helper', runId: 'one' };
    start({ ...child, parentSessionId: 'unrelated', id: 'other', runId: 'unrelated' });
    start(child);
    assert.deepEqual((await next()).activeSubagents.map(agent => agent.id), ['helper']);
    start({ ...child, id: 'another', runId: 'two' });
    assert.equal((await next()).activeSubagents.length, 2);
    end({ runId: 'stale' });
    end(child);
    assert.deepEqual((await next()).activeSubagents.map(agent => agent.id), ['another']);
    end({ runId: 'two' });
    assert.equal((await next()).status, 'idle');
  } finally { await stop(server, dsh); }
});

test('only terminal root failures cross the bridge, without raw upstream payloads', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  const child = { id: 'child-1', session: { id: 'child-session' } };
  dsh.ctx.agents.list = () => [dsh.agent, child];
  dsh.ctx.agents.isOwnedBy = (id, owner) => id === child.id && owner === dsh.agent;
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const onError = dsh.listeners.get('agent/error');
    const onEvent = dsh.listeners.get('session/event');
    const watch = async turnId => {
      socket.write(JSON.stringify({ id: 1, method: 'watchTurn', params: { sessionId: dsh.agent.id, turnId } }) + '\n');
      assert.deepEqual(await next(), { id: 1, result: {} });
    };
    const start = turn => onEvent(dsh.agent.session, { type: 'turn/start', data: { turn } });
    const fail = { kind: 'error', error: { message: 'model not found', details: 'private' } };
    start(0);
    onError({ agent: dsh.agent, turn: 0, error: fail.error });
    await watch('first');
    start(1);
    onError({ agent: child, turn: 1, error: fail.error });
    onEvent(child.session, { type: 'turn/end', data: { turn: 1, reason: fail } });
    onEvent(dsh.agent.session, { type: 'turn/end', data: { turn: 1, reason: { kind: 'aborted' } } });
    await watch('second');
    start(2);
    onError({ agent: dsh.agent, turn: 1, error: fail.error });
    onEvent({ id: 'unknown' }, { type: 'turn/end', data: { turn: 2, reason: fail } });
    onEvent(dsh.agent.session, { type: 'turn/end', data: { turn: 2, reason: fail } });
    assert.deepEqual(await next(), { event: 'turnFailed', sessionId: 'session-1', turnId: 'second', message: 'model not found' });
    await watch('third');
    start(3);
    onError({ agent: dsh.agent, turn: 3, error: new Error('upstream failed') });
    onEvent(dsh.agent.session, { type: 'turn/end', data: { turn: 3, reason: fail } });
    assert.equal((await next()).message, 'upstream failed');
    await watch('fourth');
    start(4);
    onError({ agent: dsh.agent, turn: 4, error: new Error('x'.repeat(900)) });
    assert.equal((await next()).message.length, 501);
    await watch('fifth');
    onError({ agent: dsh.agent, turn: '5', error: new Error('string turn') });
    assert.deepEqual(await next(), { event: 'turnFailed', sessionId: 'session-1', turnId: 'fifth', message: 'string turn' });
    await watch('sixth');
    onError({ agent: dsh.agent, error: new Error('before turn start') });
    assert.deepEqual(await next(), { event: 'turnFailed', sessionId: 'session-1', turnId: 'sixth', message: 'before turn start' });
    await watch('seventh');
    onEvent(dsh.agent.session, { type: 'turn/end', data: { turn: '7', reason: fail } });
    assert.deepEqual(await next(), { event: 'turnFailed', sessionId: 'session-1', turnId: 'seventh', message: 'model not found' });
  } finally { await stop(server, dsh); }
});

test('steering injection failures finish the watched turn', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh({ agentLoop: {} });
  dsh.agent.status = 'running';
  dsh.agent.inject = () => { throw new Error('steering rejected'); };
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    socket.write(JSON.stringify({ id: 1, method: 'watchTurn', params: { sessionId: 'session-1', turnId: 'steered' } }) + '\n');
    assert.deepEqual(await next(), { id: 1, result: {} });
    socket.write(JSON.stringify({ id: 2, method: 'steer', params: { sessionId: 'session-1', prompt: 'Continue' } }) + '\n');
    const messages = [await next(), await next()];
    assert.ok(messages.some(message => /steering rejected/.test(message.error?.message ?? '')));
    assert.ok(messages.some(message => message.event === 'turnFailed'
      && message.sessionId === 'session-1'
      && message.turnId === 'steered'
      && message.message === 'steering rejected'));
  } finally { await stop(server, dsh); }
});

test('replies keep multibyte text split across reads', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const asked = dsh.listeners.get('user-questions/request')(
      { agent: dsh.agent, questions: [{ id: 'q', question: '继续?' }] },
      () => Promise.reject(new Error('fell through')),
    );
    const question = await next();
    const reply = Buffer.from(JSON.stringify({ answer: question.questionId, result: { answers: [{ id: 'q', selected: [], custom: '先写测试' }] } }) + '\n');
    const cut = reply.indexOf(Buffer.from('写')) + 1;
    socket.write(reply.subarray(0, cut));
    await new Promise(resolve => setTimeout(resolve, 20));
    socket.write(reply.subarray(cut));
    assert.equal((await asked).answers[0].custom, '先写测试');
  } finally { await stop(server, dsh); }
});

// Agent presets as the native Web composition registers them.
function presets(selected) {
  return {
    defaultId: 'standard',
    list: async () => [{ id: 'standard' }, { id: 'minimal', name: 'Minimal' }, { id: 'draft', broken: 'missing plugin' }],
    select: async (agent, id) => { selected.push(['select', agent.id, id]); return id; },
    recompose: async (_ctx, id) => { selected.push(['recompose', id]); },
  };
}

test('native Web presets use their isolated compactor for resume, switching and shared agents', async () => {
  const { server, port, connection } = await supervisor();
  const previous = { provider: 'old', model: 'deepseek-v4.1-flash-1017' };
  const target = { provider: 'next', model: 'deepseek-v4.1-flash-1214' };
  const compactPressure = function (agent) {
    return this.summarize(agent);
  };
  const engine = () => ({
    config: { modelPolicies: [], summarizationProvider: '', summarizationModel: '' },
    compactPressure,
    summarize(agent) {
      return this.config.summarizationModel || agent.session.requestHeader().config.model;
    },
  });
  const modes = { standard: engine(), minimal: engine() };
  const bound = new Map();
  const dsh = fakeDsh({
    agentPresets: {
      ...presets([]),
      async recompose(ctx, id) { bound.set(ctx, modes[id]); },
      async select(agent, id) { bound.set(agent.ctx, modes[id]); return id; },
      serviceFor(agent, name) { if (name === 'compaction') return bound.get(agent.ctx); },
    },
    sessionProjections: {
      onChanged: () => () => {},
      snapshot: () => ({ values: { agentPreset: 'standard' } }),
    },
  });
  dsh.agent.ctx = {};
  dsh.agent.session.requestHeader = () => ({ config: previous });
  const second = { ...dsh.agent, id: 'session-2', ctx: {} };
  dsh.ctx.agents.roots = () => [dsh.agent, second];
  const run = agent => bound.get(agent.ctx).compactPressure(agent, { config: target }, undefined, true);
  try {
    apply(dsh.ctx, { port, token: 'local' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const created = dsh.listeners.get('agent/created');
    await created({ agent: dsh.agent });
    assert.equal(run(dsh.agent), target.model);
    const installed = modes.standard.compactPressure;
    await created({ agent: second });
    assert.equal(modes.standard.compactPressure, installed);
    socket.write(JSON.stringify({ id: 1, method: 'selectPreset', params: { sessionId: 'session-1', preset: 'minimal' } }) + '\n');
    assert.deepEqual((await next()).result, { agentPreset: 'minimal' });
    assert.equal(run(dsh.agent), target.model);
    assert.equal(run(second), target.model);
    dsh.listeners.get('agent/disposed')({ agent: second });
    assert.equal(modes.standard.compactPressure, compactPressure);
    assert.equal(run(dsh.agent), target.model);
  } finally { await stop(server, dsh); }
  assert.equal(modes.minimal.compactPressure, compactPressure);
});

test('run mode discovery and selection include plugins registered after appReady', async () => {
  const { server, port, connection } = await supervisor();
  const selected = [];
  const registry = presets(selected);
  const rows = await registry.list();
  registry.list = async () => rows;
  const dsh = fakeDsh({ agentPresets: registry });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const send = (id, method, preset) => socket.write(JSON.stringify({ id, method, params: { sessionId: 'session-1', preset } }) + '\n');
    send(1, 'runModes');
    setTimeout(() => rows.push({ id: 'plugin:notes', name: 'Notes' }), 200);
    assert.equal((await next()).result.at(-1).id, 'plugin:notes');
    send(2, 'selectPreset', 'plugin:later');
    setTimeout(() => rows.push({ id: 'plugin:later' }), 200);
    assert.deepEqual((await next()).result, { agentPreset: 'plugin:later' });
    send(3, 'selectPreset', 'draft');
    assert.match((await next()).error.message, /missing plugin/);
    assert.deepEqual(selected, [['select', 'session-1', 'plugin:later']]);
  } finally { await stop(server, dsh); }
});

test('run modes bind before the first turn and are fixed after it', async () => {
  const { server, port, connection } = await supervisor();
  const selected = [];
  let recorded = null;
  let boundary;
  const dsh = fakeDsh({
    agentPresets: presets(selected),
    sessionProjections: {
      onChanged: () => () => {},
      snapshot: () => ({ values: { agentPreset: recorded } }),
      stateOf: () => boundary,
    },
  });
  try {
    apply(dsh.ctx, { port, token: 't', preset: 'minimal' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    const { hello } = await next();
    assert.deepEqual(hello.runModes.map(({ id, isDefault, broken }) => [id, isDefault, broken]),
      [['standard', true, null], ['minimal', false, null], ['draft', false, 'missing plugin']]);
    assert.equal(hello.features.runModes, true);
    const created = dsh.listeners.get('agent/created');
    // A new session takes the launch preset; a recorded one keeps its own.
    await created({ agent: dsh.agent });
    recorded = 'standard';
    await created({ agent: dsh.agent });
    // A session from before run modes keeps its log and gets the default tools.
    recorded = null;
    boundary = { openTurnStartSeq: null, lastTurn: 2 };
    await created({ agent: dsh.agent });
    // Subagents keep whatever their parent gave them.
    await created({ agent: { id: 'child' } });
    assert.deepEqual(selected, [['select', 'session-1', 'minimal'], ['recompose', 'standard'], ['recompose', 'standard']]);

    const send = message => socket.write(JSON.stringify(message) + '\n');
    boundary = undefined;
    send({ id: 1, method: 'session', params: { sessionId: 'session-1' } });
    assert.equal((await next()).result.presetLocked, false);
    send({ id: 2, method: 'selectPreset', params: { sessionId: 'session-1', preset: 'minimal' } });
    assert.deepEqual((await next()).result, { agentPreset: 'minimal' });
    boundary = { openTurnStartSeq: 7, lastTurn: 0 };
    send({ id: 3, method: 'session', params: { sessionId: 'session-1' } });
    assert.equal((await next()).result.presetLocked, true);
    send({ id: 4, method: 'selectPreset', params: { sessionId: 'nobody', preset: 'minimal' } });
    assert.match((await next()).error.message, /not live/);
  } finally { await stop(server, dsh); }
});

function get(port, headers, path = '/') {
  return new Promise((resolve, reject) => {
    const req = httpRequest({ host: '127.0.0.1', port, path, headers }, res => {
      let body = '';
      res.setEncoding('utf8');
      res.on('data', chunk => { body += chunk; });
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body }));
    });
    req.on('error', reject);
    req.end();
  });
}

for (const contract of ['connection', 'entry-url'])
test(`the native console proxy (${contract}) holds DSH cookie device-side, injects on HTTP & WS, strips Set-Cookie, and fences hosts`, async () => {
  const { server, port, connection } = await supervisor();
  const seen = [];
  const wsSeen = [];
  const web = createHttpServer((req, res) => {
    seen.push({
      host: req.headers.host,
      origin: req.headers.origin ?? null,
      cookie: req.headers.cookie ?? null,
      url: req.url,
    });
    if (req.url === '/?token=launch-token') {
      res.writeHead(303, { location: './', 'set-cookie': 'dsh_session=secret-cookie-value; Path=/; HttpOnly; SameSite=Strict' }).end();
      return;
    }
    res.writeHead(200, {
      'content-type': 'text/html',
      'x-frame-options': 'DENY',
      'set-cookie': ['dsh_session=secret-cookie-value; Path=/; HttpOnly', 'theme=dark; Path=/'],
    }).end('ok');
  });
  web.on('upgrade', (req, socket) => {
    wsSeen.push({ host: req.headers.host, origin: req.headers.origin ?? null, cookie: req.headers.cookie ?? null, url: req.url });
    socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n');
    socket.end();
  });
  web.listen(0, '127.0.0.1');
  await once(web, 'listening');
  const webPort = web.address().port;
  const dsh = fakeDsh({
    webServer: { port: webPort },
    connection: contract === 'connection' ? { authenticatedUrl: base => `${base}?token=launch-token` } : {},
    emit(web, event, base, entries) {
      assert.equal(web, this.webServer);
      assert.equal(event, 'webserver/entry-url');
      entries.push({ open: true, url: 'https://other.invalid/?token=other' },
        { open: true, url: `${base}?token=launch-token` });
    },
  });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    assert.equal((await next()).hello.features.console, true);
    socket.write(JSON.stringify({ id: 1, method: 'console', params: {} }) + '\n');
    const { port: proxy, path } = (await next()).result;
    // Launch token stays on the device; browser gets clean root path '/'.
    assert.equal(path, '/');
    assert.equal(seen[0].url, '/?token=launch-token');
    assert.equal(seen[0].host, `127.0.0.1:${webPort}`);

    const self = `127.0.0.1:${proxy}`;
    const ok = await get(proxy, { host: self, origin: `http://${self}`, cookie: 'dsh_session=spoofed; ui=1' }, '/');
    assert.equal(ok.status, 200);
    // DSH auth cookie is injected on the device (overriding any browser value) and NEVER returned via Set-Cookie.
    assert.equal(seen.at(-1).cookie, 'ui=1; dsh_session=secret-cookie-value');
    assert.equal(seen.at(-1).host, `127.0.0.1:${webPort}`);
    assert.equal(seen.at(-1).origin, `http://127.0.0.1:${webPort}`);
    assert.equal(JSON.stringify(ok.headers['set-cookie'] ?? '').includes('secret-cookie-value'), false);
    assert.deepEqual(ok.headers['set-cookie'], ['theme=dark; Path=/']);
    // Framing headers let loopback Pockymoe embed it (Relay overrides with its own policy).
    assert.equal(ok.headers['x-frame-options'], undefined);
    assert.match(String(ok.headers['content-security-policy']), /frame-ancestors 'self' http:\/\/127\.0\.0\.1:\*/);

    // WebSocket upgrade also receives the device-side DSH auth cookie.
    await new Promise((resolve, reject) => {
      const wsReq = httpRequest({
        host: '127.0.0.1',
        port: proxy,
        path: '/ws',
        headers: {
          host: self,
          origin: `http://${self}`,
          connection: 'Upgrade',
          upgrade: 'websocket',
          'sec-websocket-key': 'dGhlIHNhbXBsZSBub25jZQ==',
          'sec-websocket-version': '13',
        },
      });
      wsReq.on('upgrade', (_res, wsSocket) => { wsSocket.destroy(); resolve(); });
      wsReq.on('error', reject);
      wsReq.end();
    });
    assert.equal(wsSeen.length, 1);
    assert.equal(wsSeen[0].cookie, 'dsh_session=secret-cookie-value');
    assert.equal(wsSeen[0].host, `127.0.0.1:${webPort}`);
    assert.equal(wsSeen[0].origin, `http://127.0.0.1:${webPort}`);

    // A cross-origin page keeps its Origin, so DSH's own fence refuses it.
    await get(proxy, { host: self, origin: 'http://evil.example' }, '/api/test');
    assert.equal(seen.at(-1).origin, 'http://evil.example');
    // DNS-rebound or public names never reach DSH.
    const count = seen.length;
    for (const host of ['evil.example', `p-${'a'.repeat(32)}.example.com`, `127.0.0.1.evil.example:${proxy}`]) {
      assert.equal((await get(proxy, { host })).status, 403);
    }
    assert.equal(seen.length, count);
    // Reopening reuses the proxy.
    socket.write(JSON.stringify({ id: 2, method: 'console', params: {} }) + '\n');
    assert.equal((await next()).result.port, proxy);
  } finally {
    await stop(server, dsh);
    await new Promise(resolve => web.close(resolve));
  }
});

for (const services of [{}, { webServer: { port: 1234 }, connection: {}, emit() {} }])
test(`compositions without ${services.webServer ? 'a login entry' : 'a Web host'} report no console or run modes`, async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh(services);
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    const { hello } = await next();
    assert.equal(hello.features.console, false);
    assert.equal(hello.features.runModes, false);
    assert.deepEqual(hello.runModes, []);
    socket.write(JSON.stringify({ id: 1, method: 'console', params: {} }) + '\n');
    assert.match((await next()).error.message, /no native console/);
    socket.write(JSON.stringify({ id: 2, method: 'selectPreset', params: { sessionId: 'session-1', preset: 'minimal' } }) + '\n');
    assert.match((await next()).error.message, /no run modes/);
  } finally { await stop(server, dsh); }
});

test('thread titles replace the prompt-derived DSH title once', async () => {
  const { server, port, connection } = await supervisor();
  const titles = new Map();
  const renamed = [];
  const dsh = fakeDsh({
    sessionTitle: {
      get: session => titles.get(session.id),
      rename: (session, title) => {
        renamed.push(title);
        titles.set(session.id, { title });
        return { title };
      },
    },
  });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const send = message => socket.write(JSON.stringify(message) + '\n');
    send({ id: 1, method: 'rename', params: { sessionId: 'session-1', title: ' Fix the parser ' } });
    assert.deepEqual((await next()).result, { title: 'Fix the parser' });
    send({ id: 2, method: 'rename', params: { sessionId: 'session-1', title: 'Fix the parser' } });
    await next();
    assert.deepEqual(renamed, ['Fix the parser']);
    send({ id: 3, method: 'rename', params: { sessionId: 'gone', title: 'x' } });
    assert.match((await next()).error.message, /not live/);
  } finally { await stop(server, dsh); }
});

test('the console proxy closes DSH streams with the browser and on dispose', async () => {
  const { server, port, connection } = await supervisor();
  let open = 0;
  const web = createHttpServer((req, res) => {
    if (req.url === '/?token=t') {
      res.writeHead(303, { location: './', 'set-cookie': 'dsh_session=tok; Path=/; HttpOnly' }).end();
      return;
    }
    open += 1;
    req.socket.once('close', () => { open -= 1; });
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    res.write('data: hello\n\n');
  });
  web.listen(0, '127.0.0.1');
  await once(web, 'listening');
  const dsh = fakeDsh({
    webServer: { port: web.address().port },
    connection: { authenticatedUrl: base => `${base}?token=t` },
  });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    // Two panels asking at once share one proxy.
    socket.write(JSON.stringify({ id: 1, method: 'console', params: {} }) + '\n');
    socket.write(JSON.stringify({ id: 2, method: 'console', params: {} }) + '\n');
    const [a, b] = [await next(), await next()];
    assert.equal(a.result.port, b.result.port);
    const proxy = a.result.port;
    const stream = () => new Promise(resolve => {
      const req = httpRequest({ host: '127.0.0.1', port: proxy, path: '/plugins/events', headers: { host: `127.0.0.1:${proxy}` } },
        res => res.once('data', () => resolve(req)));
      req.end();
    });
    const first = await stream();
    await stream();
    assert.equal(open, 2);
    first.destroy();
    await new Promise(resolve => setTimeout(resolve, 100));
    assert.equal(open, 1, 'a closed browser stream must close its DSH stream');
    dsh.listeners.get('dispose')();
    await new Promise(resolve => setTimeout(resolve, 100));
    assert.equal(open, 0, 'dispose must close every proxied stream');
  } finally {
    await new Promise(resolve => server.close(resolve));
    web.closeAllConnections();
    await new Promise(resolve => web.close(resolve));
  }
});

test('model-call usage is reported for the root session, subagents included', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  const child = { id: 'child-1', session: { id: 'child-session' } };
  dsh.ctx.agents.list = () => [dsh.agent, child];
  dsh.ctx.agents.isOwnedBy = (id, owner) => id === 'child-1' && owner === dsh.agent;
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const next = lines(await connection);
    await next();
    const onEvent = dsh.listeners.get('session/event');
    const usage = { inputTokens: 10, outputTokens: 5, cacheReadTokens: 90 };
    onEvent(child.session, { type: 'assistant/message', seq: 4, data: { usage } });
    assert.deepEqual(await next(), { event: 'usage', sessionId: 'session-1', reportId: 'child-session:4', parent: false, usage });
    // Other events and messages without usage report nothing.
    onEvent(dsh.agent.session, { type: 'tool/result', seq: 5, data: {} });
    onEvent(dsh.agent.session, { type: 'assistant/message', seq: 6, data: {} });
    onEvent(dsh.agent.session, { type: 'assistant/message', seq: 7, data: { usage } });
    assert.equal((await next()).reportId, 'session-1:7');
  } finally { await stop(server, dsh); }
});

test('tool approvals reach Pockymoe for the root session and fail closed', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  const child = { id: 'child-1', session: { id: 'child-session' } };
  dsh.ctx.agents.list = () => [dsh.agent, child];
  dsh.ctx.agents.isOwnedBy = (id, owner) => id === 'child-1' && owner === dsh.agent;
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    const approve = dsh.listeners.get('approval/request');
    const fallthrough = () => Promise.resolve('unavailable');
    // A subagent's approval belongs to its root session's turn.
    const allowed = approve({ agent: child, toolName: 'bash', callId: 'c1', reason: 'write the report' }, fallthrough);
    const asked = await next();
    assert.equal(asked.event, 'approval');
    assert.equal(asked.sessionId, 'session-1');
    assert.deepEqual(asked.request, { toolName: 'bash', callId: 'c1', reason: 'write the report', subagent: true });
    socket.write(JSON.stringify({ answer: asked.questionId, result: 'allowed-once' }) + '\n');
    assert.equal(await allowed, 'allowed-once');
    // Anything but an explicit allow is a rejection.
    const rejected = approve({ agent: dsh.agent, toolName: 'bash' }, fallthrough);
    socket.write(JSON.stringify({ answer: (await next()).questionId, result: 'maybe' }) + '\n');
    assert.equal(await rejected, 'rejected');
    // An aborted approval is cancelled and withdrawn.
    const controller = new AbortController();
    const cancelled = approve({ agent: dsh.agent, toolName: 'bash', signal: controller.signal }, fallthrough);
    await next();
    controller.abort();
    assert.equal(await cancelled, 'cancelled');
    assert.equal((await next()).event, 'question-cancelled');
  } finally { await stop(server, dsh); }
});


function contextFixture() {
  let notify;
  const events = [
    { seq: 0, type: 'request/context', data: { provider: 'route', model: 'm1', contextWindow: 1000 } },
    { seq: 1, type: 'system/message', data: { content: [{ text: 'private-system-text' }] } },
    { seq: 2, type: 'user/message', data: { source: { kind: 'agent-instructions', changes: [{ action: 'add', path: '/repo/AGENTS.md' }] }, content: [{ text: 'private-instructions' }] } },
    { seq: 3, type: 'assistant/message', data: { usage: { inputTokens: 200 }, content: [{ text: 'private-response' }] } },
  ];
  const values = { contextBreakdown: { systemTokens: 10, toolsTokens: 40, messageTokens: 50 }, contextPressure: { projectedTokens: 210, pressureTokens: 200, contextWindow: 1000 } };
  const measurement = { nodes: [{ seq: 1, heuristicTokens: 10 }, { seq: 2, heuristicTokens: 30 }, { seq: 3, heuristicTokens: 20 }] };
  const dsh = fakeDsh({
    tokenMeter: { measure: () => measurement },
    compaction: { config: { auto: true, thresholdRatio: 0.75, modelPolicies: [{ provider: 'route', model: 'm2', thresholdRatio: 0.6 }] } },
    sessionProjections: {
      onChanged: fn => { notify = fn; },
      snapshot: () => ({ asOfSeq: events.length - 1, values }),
    },
  });
  Object.assign(dsh.agent.session, {
    snapshotEvents: from => events.slice(from), eventAt: seq => events[seq],
    requestHeader: () => ({ config: { model: 'm1' }, tools: [{ name: 'mcp__docs__lookup', description: 'private-schema' }] }),
  });
  return { dsh, events, values, measurement, notify: (...args) => notify(...args) };
}

test('manual compact reads only occupancy without context inspection and tolerates missing measurements', async () => {
  const { server, port, connection } = await supervisor();
  const { dsh, values } = contextFixture();
  const invoke = dsh.ctx.typertGateway.invoke;
  dsh.ctx.typertGateway.invoke = request => request.namespace === 'commands' && request.method === 'list'
    ? [{ name: 'compact' }] : invoke(request);
  const reads = [];
  try {
    apply(dsh.ctx, { port, token: 't', contextInspection: false });
    dsh.ready();
    const socket = await connection, next = lines(socket);
    await next();
    dsh.ctx.sessionProjections.snapshot = (session, keys) => {
      reads.push([session.id, keys]);
      if (reads.length === 3) throw new Error('projection unavailable');
      return { values };
    };
    for (const id of [1, 2, 3]) {
      socket.write(JSON.stringify({ id, method: 'command', params: { sessionId: 'session-1', line: '/compact' } }) + '\n');
      const reply = await next();
      assert.deepEqual(reply.result, {
        commandId: 'c1', result: { kind: 'success', text: '/compact' },
        ...(id === 1 ? { contextUsage: { used: 210, size: 1000 } } : {}),
      });
      values.contextPressure.projectedTokens = -1;
    }
    assert.deepEqual(reads, Array(3).fill(['session-1', ['contextPressure']]));
  } finally { await stop(server, dsh); }
});

test('context is opt-in, root-only, coalesced, and exports counts and provenance only', async () => {
  for (const enabled of [false, true]) {
    const { server, port, connection } = await supervisor();
    const { dsh, notify } = contextFixture();
    try {
      apply(dsh.ctx, { port, token: 't', contextInspection: enabled });
      dsh.ready();
      const socket = await connection, next = lines(socket);
      assert.equal((await next()).hello.features.contextInspection, true);
      notify({ id: 'child' }, 'contextPressure');
      notify(dsh.agent.session, 'contextBreakdown');
      notify(dsh.agent.session, 'contextPressure');
      // The command reply fences the queued microtask, so disabled mode must
      // produce no context notification and enabled mode exactly one.
      socket.write(JSON.stringify({ id: 1, method: 'context', params: { sessionId: 'session-1' } }) + '\n');
      if (enabled) {
        const event = await next();
        assert.equal(event.event, 'context');
        assert.equal(event.sessionId, 'session-1');
        assert.equal(event.value.pressure.projectedTokens, 210);
      }
      const reply = await next();
      assert.equal(reply.id, 1);
      if (!enabled) assert.equal(reply.result, null);
      else {
        assert.equal(reply.result.nodes[1].path, '/repo/AGENTS.md');
        assert.equal(reply.result.stale, false);
        assert.equal(reply.result.autoCompactRatio, 0.75);
        assert.equal(JSON.stringify(reply).includes('private-'), false);
      }
    } finally { await stop(server, dsh); }
  }
});

test('context follows native replacement and waits for usage on a changed route', async () => {
  const { createContextReader } = await import('../crates/runtime/src/acp/deepseek-bridge.mjs');
  const { dsh, events, values, measurement } = contextFixture();
  const read = createContextReader(dsh.ctx);
  assert.equal(read(dsh.agent).stale, false);
  events.push({ seq: 4, type: 'request/context', data: { provider: 'route', model: 'm2', contextWindow: 2000 } });
  values.contextPressure.contextWindow = 2000;
  assert.equal(read(dsh.agent).stale, true);
  assert.equal(read(dsh.agent).model, 'm2');
  assert.equal(read(dsh.agent).autoCompactRatio, 0.6);
  events.push({ seq: 5, type: 'assistant/attempt', data: { stream: [{ type: 'usage', usage: { inputTokens: 50 } }] } });
  assert.equal(read(dsh.agent).stale, false);
  // The native meter chooses retained nodes after replacement. The bridge
  // must not resurrect the instruction file from the historical event log.
  measurement.nodes = [{ seq: 1, heuristicTokens: 10 }, { seq: 5, heuristicTokens: 5 }];
  values.contextBreakdown.messageTokens = 5;
  values.contextPressure.projectedTokens = 55;
  const compacted = read(dsh.agent);
  assert.equal(compacted.pressure.projectedTokens, 55);
  assert.equal(compacted.nodes.some(n => n.path), false);
  assert.deepEqual(compacted.nodes.map(n => n.seq), [1, 5]);
});

test('gateway contract adapts between DSH 0.2.0 (operator-default) and 0.2.1+ (peer-required)', async () => {
  const {
    createRemoteInvoker,
    detectGatewayContract,
  } = await import('../crates/runtime/src/acp/deepseek-bridge.mjs');

  // 1. DSH 0.2.0 native composition: connection.operator + gateway.operatorPeer()
  const calls020 = [];
  const opPeer = { id: 'op-020' };
  const ctx020Native = {
    get: name => ({
      typertGateway: {
        operatorPeer: () => opPeer,
        invoke: async req => { calls020.push(req); return 'ok-020-native'; },
      },
      connection: { operator: opPeer },
    })[name],
  };
  assert.equal(detectGatewayContract(ctx020Native), 'operator-default');
  const inv020Native = createRemoteInvoker(ctx020Native);
  assert.equal(await inv020Native.invoke('commands', 'list', { agentId: 's1' }), 'ok-020-native');
  assert.equal(calls020[0].peer, opPeer);
  inv020Native.dispose();

  // 2. DSH 0.2.0 plain ACP: gateway.operatorPeer() without connection omits peer
  const calls020Plain = [];
  const ctx020Plain = {
    get: name => ({
      typertGateway: {
        operatorPeer: () => ({ id: 'default-op' }),
        invoke: async req => { calls020Plain.push(req); return 'ok-020-plain'; },
      },
    })[name],
  };
  assert.equal(detectGatewayContract(ctx020Plain), 'operator-default');
  const inv020Plain = createRemoteInvoker(ctx020Plain);
  assert.equal(await inv020Plain.invoke('pluginManager', 'listPlugins', {}), 'ok-020-plain');
  assert.equal(Object.hasOwn(calls020Plain[0], 'peer'), false);
  inv020Plain.dispose();

  // 3. DSH 0.2.1+ native composition: connection.createPeer({ principal: { kind: 'owner' }, interactions: 'none' })
  const createdPeers = [];
  const calls021 = [];
  let peerDisposed = 0;
  const ctx021Native = {
    get: name => ({
      typertGateway: {
        invoke: async req => {
          if (!req.peer || req.peer.signal?.aborted) throw new Error('Peer is missing or disposed');
          if (req.peer.principal?.kind !== 'owner') throw new Error('Owner principal required');
          calls021.push(req);
          return 'ok-021-native';
        },
      },
      connection: {
        createPeer: opts => {
          createdPeers.push(opts);
          const ac = new AbortController();
          return {
            id: 'peer-1',
            principal: opts.principal,
            interactions: opts.interactions,
            signal: ac.signal,
            dispose: async () => { peerDisposed += 1; ac.abort(); },
          };
        },
      },
    })[name],
  };
  assert.equal(detectGatewayContract(ctx021Native), 'peer-required');
  const inv021Native = createRemoteInvoker(ctx021Native);
  assert.equal(await inv021Native.invoke('commands', 'list', { agentId: 's1' }), 'ok-021-native');
  assert.equal(await inv021Native.invoke('pluginManager', 'listPlugins', {}), 'ok-021-native');
  assert.equal(createdPeers.length, 1, 'reuses one live owner peer per session');
  assert.deepEqual(createdPeers[0], { principal: { kind: 'owner' }, interactions: 'none' });
  assert.equal(calls021[0].peer, calls021[1].peer);
  inv021Native.dispose();
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(peerDisposed, 1, 'disposing the invoker disposes its owned peer');
  await assert.rejects(() => inv021Native.invoke('commands', 'list', {}), /disposed/);

  // 4. DSH 0.2.1+ with browserPeer only (no createPeer)
  const acBrowser = new AbortController();
  const browserPeer = { id: 'bp', principal: { kind: 'owner' }, signal: acBrowser.signal };
  const callsBrowser = [];
  const ctx021Browser = {
    get: name => ({
      typertGateway: { invoke: async req => { callsBrowser.push(req); return 'ok-browser'; } },
      connection: { browserPeer },
    })[name],
  };
  assert.equal(detectGatewayContract(ctx021Browser), 'peer-required');
  const invBrowser = createRemoteInvoker(ctx021Browser);
  assert.equal(await invBrowser.invoke('llm', 'listConfigurableProviders', {}), 'ok-browser');
  assert.equal(callsBrowser[0].peer, browserPeer);
  invBrowser.dispose();

  // 5. DSH 0.2.1+ plain ACP (no connection): Cordis-lifetime owner fallback PeerScope
  const calls021Plain = [];
  const ctx021Plain = {
    get: name => ({
      typertGateway: {
        invoke: async req => {
          if (!req.peer || req.peer.signal?.aborted) throw new Error('Peer missing or aborted');
          calls021Plain.push(req);
          return 'ok-021-plain';
        },
      },
    })[name],
  };
  assert.equal(detectGatewayContract(ctx021Plain), 'peer-required');
  const inv021Plain = createRemoteInvoker(ctx021Plain);
  assert.equal(await inv021Plain.invoke('permissionPresets', 'catalog', {}), 'ok-021-plain');
  assert.deepEqual(calls021Plain[0].peer.principal, { kind: 'owner' });
  assert.equal(calls021Plain[0].peer.interactions, 'none');
  assert.equal(calls021Plain[0].peer.signal.aborted, false);
  const fallbackPeer = calls021Plain[0].peer;
  inv021Plain.dispose();
  assert.equal(fallbackPeer.signal.aborted, true, 'disposing aborts the fallback owner peer');
});

test('failed remote calls are reported in snapshot and session instead of failing silently', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh({
    typertGateway: {
      invoke: async ({ namespace, method, peer }) => {
        assert.deepEqual(peer.principal, { kind: 'owner' });
        if (namespace === 'pluginManager' && method === 'listPlugins') {
          const err = new Error('Peer is missing or disposed for pluginManager/listPlugins');
          err.code = 'FORBIDDEN';
          throw err;
        }
        if (namespace === 'commands' && method === 'list') {
          throw new Error('commands service denied peer');
        }
        if (namespace === 'permissionPresets') return { options: [{ value: 'workspace-write' }], defaultPreset: 'workspace-write' };
        if (namespace === 'pluginManager' && method === 'listBundles') {
          return [{ name: '@test/bundle', version: '1.0.0', meta: { description: { en: 'Bundle text' } }, enabled: true }];
        }
        return [];
      },
    },
  });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    const { hello } = await next();
    assert.equal(hello.gatewayContract, 'peer-required');
    assert.deepEqual(hello.errors.plugins, {
      endpoint: 'pluginManager/listPlugins',
      message: 'Peer is missing or disposed for pluginManager/listPlugins',
      code: 'FORBIDDEN',
    });
    assert.equal(hello.errors.bundles, undefined);
    assert.equal(hello.bundles[0].description, 'Bundle text');

    socket.write(JSON.stringify({ id: 1, method: 'session', params: { sessionId: 'session-1' } }) + '\n');
    const session = (await next()).result;
    assert.equal(session.commands, null);
    assert.deepEqual(session.errors.commands, {
      endpoint: 'commands/list',
      message: 'commands service denied peer',
      code: null,
    });
  } finally { await stop(server, dsh); }
});

test('version check classifies tested, newer, older and unknown DSH releases', async () => {
  const {
    checkVersionCompatibility,
    compareSemver,
    TESTED_VERSION_MAX,
    TESTED_VERSION_MIN,
  } = await import('../crates/runtime/src/acp/deepseek-bridge.mjs');

  assert.equal(compareSemver('0.2.0-rc.2', '0.2.1-rc.2'), -1);
  assert.equal(compareSemver('0.2.2-rc.5', '0.2.2-rc.5'), 0);
  assert.equal(compareSemver('0.2.2', '0.2.2-rc.5'), 1);
  assert.equal(compareSemver('0.2.3-alpha.1', '0.2.2-rc.5'), 1);
  assert.equal(compareSemver('not-a-version', '0.2.2-rc.5'), null);

  assert.equal(checkVersionCompatibility(TESTED_VERSION_MIN, 'operator-default').status, 'supported');
  assert.equal(checkVersionCompatibility('0.2.1-rc.2', 'peer-required').status, 'supported');
  assert.equal(checkVersionCompatibility(TESTED_VERSION_MAX, 'peer-required').status, 'supported');
  assert.equal(checkVersionCompatibility('0.2.2', 'peer-required').status, 'supported');
  assert.equal(checkVersionCompatibility('0.3.0-rc.4', 'peer-required').status, 'supported');
  assert.equal(checkVersionCompatibility('0.3.0-rc.5', 'peer-required').status, 'newer');
  assert.equal(checkVersionCompatibility('0.3.0', 'peer-required').status, 'newer');
  assert.equal(checkVersionCompatibility('0.1.9', 'operator-default').status, 'older');
  assert.equal(checkVersionCompatibility(null, 'peer-required').status, 'unknown');
});

test('DSH 0.2.2+ subagents.rootOf resolves root and child agents without agents.roots or isOwnedBy', async () => {
  const { server, port, connection } = await supervisor();
  const rootAgent = { id: 'session-1', status: 'idle', session: { id: 'session-1', header: { origin: 'acp' } } };
  const childAgent = { id: 'child-1', status: 'idle', session: { id: 'child-session', header: { origin: 'subagent' } } };
  const byId = new Map([['session-1', rootAgent], ['child-1', childAgent]]);
  const dsh = fakeDsh({
    agents: {
      list: () => [rootAgent, childAgent],
      get: id => byId.get(id),
    },
    subagents: {
      rootOf: agent => {
        if (agent === rootAgent || agent === childAgent) return rootAgent;
        throw new Error('not live');
      },
    },
  });
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const socket = await connection;
    const next = lines(socket);
    await next();
    // Root status follows subagent activity via subagents.rootOf.
    const status = dsh.listeners.get('agent/status');
    status({ agent: rootAgent, status: 'running' });
    assert.deepEqual(await next(), { event: 'status', sessionId: 'session-1', status: 'running', rootRunning: true, activeSubagents: [] });
    childAgent.status = 'running';
    status({ agent: rootAgent, status: 'idle' });
    assert.equal((await next()).activeSubagents[0].id, childAgent.id);
    childAgent.status = 'idle';
    status({ agent: childAgent, status: 'idle' });
    assert.deepEqual(await next(), { event: 'status', sessionId: 'session-1', status: 'idle', rootRunning: false, activeSubagents: [] });
    // Child usage attributes to root session.
    const onEvent = dsh.listeners.get('session/event');
    const usage = { inputTokens: 12, outputTokens: 6 };
    onEvent(childAgent.session, { type: 'assistant/message', seq: 2, data: { usage } });
    assert.deepEqual(await next(), { event: 'usage', sessionId: 'session-1', reportId: 'child-session:2', parent: false, usage });
    // Session lookup works for root and rejects child.
    socket.write(JSON.stringify({ id: 1, method: 'session', params: { sessionId: 'session-1' } }) + '\n');
    assert.equal((await next()).result.running, false);
    socket.write(JSON.stringify({ id: 2, method: 'session', params: { sessionId: 'child-1' } }) + '\n');
    assert.match((await next()).error.message, /not live/);
  } finally { await stop(server, dsh); }
});

test('hello models include declared inputModalities and default absent ones to text-only', async () => {
  const { server, port, connection } = await supervisor();
  const dsh = fakeDsh();
  dsh.ctx.llm = {
    listProviders: () => [{ id: 'custom', name: 'Custom' }],
    listModels: async () => [
      { id: 'vision-from-info', name: 'Vision Info' },
      { id: 'vision-from-model', name: 'Vision Model', inputModalities: ['text', 'image'] },
      { id: 'plain-text', name: 'Plain Text' },
    ],
    resolveModelInfo: async (_, model) =>
      model === 'vision-from-info' ? { inputModalities: ['text', 'image'] } : {},
  };
  try {
    apply(dsh.ctx, { port, token: 't' });
    dsh.ready();
    const next = lines(await connection);
    const { hello } = await next();
    assert.deepEqual(
      hello.models.map(m => ({ model: m.model, input: m.input })),
      [
        { model: '["custom","vision-from-info"]', input: ['text', 'image'] },
        { model: '["custom","vision-from-model"]', input: ['text', 'image'] },
        { model: '["custom","plain-text"]', input: ['text'] },
      ],
    );
  } finally { await stop(server, dsh); }
});
