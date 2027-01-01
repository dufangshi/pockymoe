// Pockymoe bridge inside the ACP-owned DSH process (inserted with --patch).
// ACP keeps prompts, tools, permissions and cancellation. This reverse channel
// carries startup metadata, an allowlisted subset of DSH's own Remote API,
// session projection views, live assistant text and human questions. It never
// writes stdout and never exports plugin configuration, environment or secrets.
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { createServer, request as httpRequest } from 'node:http';
import { pipeline } from 'node:stream';
import { connect } from 'node:net';
import { randomUUID } from 'node:crypto';
import { dirname, join } from 'node:path';

export const name = 'remote-codex-bridge';
export const inject = ['llm', 'appReady'];

export const PROTOCOL = 1;
// DSH release range verified against the bridge's gateway and service contracts.
export const TESTED_VERSION_MIN = '0.2.0-rc.2';
export const TESTED_VERSION_MAX = '0.3.0-rc.4';
export const TESTED_VERSION_RANGE = `${TESTED_VERSION_MIN} – ${TESTED_VERSION_MAX}`;
const MAX_LINE = 1 << 20;
const MAX_ERROR_MESSAGE = 500;
const STREAM_FLUSH_MS = 40;
const PROJECTIONS = ['plan', 'goal', 'todos', 'permissions', 'agentPreset'];
const CONTEXT_PROJECTIONS = ['contextBreakdown', 'contextPressure'];
const COMMAND = /^\/([a-z][a-z0-9_-]*)(?=$|\s)/;
// The native console proxy answers loopback authorities only; Relay port
// previews already present 127.0.0.1:<port> (DNS-rebound names get 403).
const CONSOLE_HOST = /^(127\.0\.0\.1|localhost|\[::1\]):\d+$/i;
const REMOTES = new Set([
  'commands/list', 'goals/get', 'goals/pause', 'goals/resume', 'goals/clear',
  'permissionPresets/catalog', 'pluginManager/listPlugins', 'pluginManager/listBundles',
  'pluginManager/setPluginEnabled', 'pluginManager/setBundleEnabled', 'llm/listConfigurableProviders',
]);
const MUTATIONS = new Set(['pluginManager/setPluginEnabled', 'pluginManager/setBundleEnabled']);
// Another application bundle in the ACP profile would stop every session from starting.
const APP_BUNDLE = /^@deepseek-ai\/dsh-(base|acp-app|web-app|headless|sdk-app|sdk-minimal)$/;
const BACKUPS_KEPT = 10;
// Profile settings the panel may change, with their value types. Values must
// be JSON scalars: `!!js` strings and `__jsExpr` objects would execute in DSH.
const SETTINGS = {
  permission: { defaultPreset: 'string' },
  'agent-loop': { maxParallelToolCalls: 'number' },
  subagent: { maxDepth: 'number', maxActiveSubagents: 'number' },
  'bash-sandbox': { timeoutMs: 'number', maxOutputBytes: 'number' },
  'llm-deepseek': { reasoningEffort: 'string', maxTokens: 'number' },
  'session-log-deepseek': { enabled: 'boolean' },
};
const COMPACTION_WRAPPER = Symbol('pockymoe.compactionWrapper');

export function routeSwitchCompaction(engine) {
  const compact = engine?.compactPressure;
  if (typeof compact !== 'function' || typeof engine.summarize !== 'function' ||
      !Array.isArray(engine.config?.modelPolicies) || !Object.isExtensible(engine)) return;
  if (compact[COMPACTION_WRAPPER]) return () => {};
  const own = Object.getOwnPropertyDescriptor(engine, 'compactPressure');
  if (own && !own.configurable) return;
  function compactPressure(agent, header, signal, switching) {
    const target = header?.config;
    const previous = switching === true && agent.session.requestHeader()?.config;
    if (!previous || !target?.provider || !target.model ||
        (previous.provider === target.provider && previous.model === target.model)) {
      return compact.apply(this, arguments);
    }
    const policy = route => this.config.modelPolicies.find(entry =>
      entry.provider === route.provider && entry.model === route.model);
    const current = policy(previous);
    const next = policy(target);
    if (current?.summarizationProvider ?? this.config.summarizationProvider) {
      return compact.apply(this, arguments);
    }
    const summary = {
      summarizationProvider: next?.summarizationProvider || target.provider,
      summarizationModel: next?.summarizationModel || target.model,
    };
    const config = { ...this.config, ...summary,
      modelPolicies: this.config.modelPolicies.map(entry => entry === current ? { ...entry, ...summary } : entry),
    };
    const scoped = Object.create(this, { config: { value: config } });
    return compact.apply(scoped, arguments);
  }
  Object.defineProperty(compactPressure, COMPACTION_WRAPPER, {
    configurable: false,
    value: true,
  });
  Object.defineProperty(engine, 'compactPressure', { configurable: true, writable: true, value: compactPressure });
  return () => {
    if (Object.getOwnPropertyDescriptor(engine, 'compactPressure')?.value !== compactPressure) return;
    if (own) Object.defineProperty(engine, 'compactPressure', own);
    else delete engine.compactPressure;
  };
}

export function apply(ctx, config) {
  ctx.inject(['compaction'], child => {
    const restore = routeSwitchCompaction(child.get('compaction'));
    if (restore) child.on('dispose', restore);
  });
  const presetHooks = new Map();
  function releasePreset(agent) {
    const hook = presetHooks.get(agent);
    if (!hook) return;
    presetHooks.delete(agent);
    if (![...presetHooks.values()].includes(hook)) hook.restore();
  }
  function bindPreset(agent, registry) {
    const engine = registry.serviceFor?.(agent, 'compaction');
    if (presetHooks.get(agent)?.engine === engine) return;
    releasePreset(agent);
    if (!engine) return;
    const shared = [...presetHooks.values()].find(hook => hook.engine === engine);
    if (shared) return presetHooks.set(agent, shared);
    const restore = routeSwitchCompaction(engine);
    if (restore) presetHooks.set(agent, { engine, restore });
  }
  const inspectContext = config.contextInspection === true;
  const contextReader = createContextReader(ctx);
  const invoker = createRemoteInvoker(ctx);
  let socket = null;
  let questionId = 0;
  const questions = new Map();
  const streams = new Map();
  const changed = new Map();
  const send = message => {
    if (socket && !socket.destroyed) socket.write(JSON.stringify(message) + '\n');
  };
  // DSH 0.2.0 – 0.2.1 expose root/ownership on `agents` (`roots()`, `isOwnedBy()`).
  // DSH 0.2.2+ moved subagent ancestry onto `subagents.rootOf(agent)` and removed
  // both methods from `agents`.
  const liveList = () => {
    const agents = ctx.get('agents');
    if (typeof agents?.list === 'function') return agents.list();
    if (typeof agents?.roots === 'function') return agents.roots();
    return [];
  };
  const rootOf = agent => {
    if (!agent) return undefined;
    const agents = ctx.get('agents');
    if (!agents) return undefined;
    const subagents = ctx.get('subagents');
    if (typeof subagents?.rootOf === 'function') {
      try {
        const top = subagents.rootOf(agent);
        if (top && (typeof agents.get !== 'function' || agents.get(top.id) === top)) return top;
      } catch { /* not live or unowned delegated child */ }
      return undefined;
    }
    if (typeof agents.roots === 'function') {
      const topLevel = agents.roots();
      const list = liveList();
      const owns = typeof agents.isOwnedBy === 'function'
        ? (owner, id) => agents.isOwnedBy(id, owner)
        : () => false;
      for (let current = agent, depth = 0; current && depth < 32; depth += 1) {
        if (topLevel.includes(current)) return current;
        current = list.find(candidate => owns(candidate, current.id));
      }
      return undefined;
    }
    const isLive = typeof agents.get === 'function'
      ? agents.get(agent.id) === agent
      : liveList().includes(agent);
    if (!isLive || agent.session?.header?.origin === 'subagent') return undefined;
    return agent;
  };
  const roots = () => {
    const agents = ctx.get('agents');
    if (!agents) return [];
    if (typeof agents.roots === 'function') return agents.roots();
    return liveList().filter(candidate => rootOf(candidate) === candidate);
  };
  const root = agent => Boolean(agent && rootOf(agent) === agent);
  const started = new WeakMap();
  const external = new Map();
  const activity = (top, changedAgent, changedStatus) => {
    const running = member => (member === changedAgent ? changedStatus : member.status) === 'running';
    const rootRunning = running(top);
    const activeSubagents = [];
    for (const member of liveList()) {
      if (member === top || !running(member) || rootOf(member) !== top) continue;
      if (!started.has(member)) started.set(member, new Date().toISOString());
      let name;
      try { name = ctx.get('subagents')?.namesOf?.(member)?.self; } catch { /* older or disposing agent */ }
      activeSubagents.push({ id: String(member.id), name: name || String(member.id),
        status: 'running', startedAt: started.get(member), isBackground: true });
    }
    for (const run of external.values()) {
      if (run.top === top) activeSubagents.push(run.agent);
    }
    return { running: rootRunning || activeSubagents.length > 0, rootRunning, activeSubagents };
  };
  // Run modes: the native Web composition moves model tools into agent presets,
  // and ACP creates agents without one. Bind before the session is published.
  ctx.on('agent/created', async ({ agent }) => {
    const registry = ctx.get('agentPresets');
    const projections = ctx.get('sessionProjections');
    if (!registry || !projections || !root(agent)) return;
    const recorded = projections.snapshot(agent.session, ['agentPreset']).values.agentPreset ?? null;
    if (recorded || turnStarted(projections, agent)) {
      await registry.recompose(agent.ctx, recorded || registry.defaultId);
    } else {
      await registry.select(agent, config.preset || registry.defaultId);
    }
    bindPreset(agent, registry);
  });
  const turnWatches = new WeakMap();
  const turnNumber = value => {
    if (Number.isInteger(value)) return value;
    if (typeof value === 'string' && /^\d+$/.test(value.trim())) return Number(value);
    return null;
  };
  const reportFailure = (agent, turn, error) => {
    const watch = turnWatches.get(agent);
    if (!watch || !root(agent)) return;
    const number = turnNumber(turn);
    if (watch.turn !== null && number !== null && watch.turn !== number) return;
    if (number !== null) watch.turn = number;
    turnWatches.delete(agent);
    const { message } = remoteErrorInfo('turn', error);
    send({ event: 'turnFailed', sessionId: String(agent.id), turnId: watch.turnId, message });
  };
  ctx.on('agent/error', ({ agent, turn, error }) => reportFailure(agent, turn, error));
  // Billing usage: DSH's ACP reports only context occupancy. Each model
  // call's tokens count toward the root session's turn, subagents included.
  let usageReports = 0;
  ctx.on('session/event', (session, event) => {
    if (event?.type === 'turn/start' || event?.type === 'turn/end') {
      const owner = liveList().find(agent => agent.session === session);
      const watch = turnWatches.get(owner);
      const turn = turnNumber(event.data?.turn);
      if (!watch || turn === null) return;
      if (event.type === 'turn/start') watch.turn = turn;
      else if (event.data.reason?.kind === 'error') reportFailure(owner, turn, event.data.reason.error);
      else if (watch.turn === turn) watch.turn = null;
      return;
    }
    const usage = event?.type === 'assistant/message' ? event.data?.usage : undefined;
    if (!usage) return;
    const owner = liveList().find(agent => agent.session === session);
    const top = owner && rootOf(owner);
    if (!top) return;
    usageReports += 1;
    send({
      event: 'usage',
      sessionId: top.id,
      reportId: `${session.id}:${event.seq ?? `n${usageReports}`}`,
      parent: owner === top,
      usage,
    });
  });
  let consoleServer = null;
  const busy = new WeakMap();
  const report = (top, changedAgent, changedStatus) => {
    const { running, rootRunning, activeSubagents } = activity(top, changedAgent, changedStatus);
    const key = JSON.stringify([rootRunning, activeSubagents]);
    if (busy.get(top) === key) return;
    busy.set(top, key);
    send({ event: 'status', sessionId: String(top.id), status: running ? 'running' : 'idle',
      rootRunning, activeSubagents });
  };
  ctx.on('subagent/start', info => {
    if (info.local !== false || !info.runId || !info.id) return;
    const top = rootOf(ctx.get('agents')?.get?.(info.parentSessionId));
    if (!top) return;
    external.set(info.runId, { top, agent: { id: String(info.id), name: String(info.provider || info.id),
      status: 'running', startedAt: new Date().toISOString(), isBackground: true } });
    report(top);
  });
  ctx.on('subagent/end', info => {
    const run = external.get(info.runId);
    if (!run) return;
    external.delete(info.runId);
    report(run.top);
  });

  const flush = attemptId => {
    const stream = streams.get(attemptId);
    if (!stream?.text) return;
    send({ event: 'stream', sessionId: stream.sessionId, attemptId, kind: stream.kind, text: stream.text });
    stream.text = '';
  };
  ctx.on('agent/assistant-stream', ({ agent, frame }) => {
    if (!root(agent)) return;
    const sessionId = String(agent.id);
    if (frame.type === 'start') {
      streams.set(frame.attemptId, { sessionId, kind: null, text: '', timer: null });
      send({ event: 'stream', sessionId, attemptId: frame.attemptId, kind: 'start', step: frame.step });
    } else if (frame.type === 'chunk') {
      const kind = { 'text-delta': 'text', 'reasoning-delta': 'reasoning' }[frame.chunk.type];
      const stream = streams.get(frame.attemptId);
      if (!kind || !stream) return;
      if (stream.kind !== kind) flush(frame.attemptId);
      stream.kind = kind;
      stream.text += frame.chunk.text;
      stream.timer ??= setTimeout(() => { stream.timer = null; flush(frame.attemptId); }, STREAM_FLUSH_MS);
    } else if (frame.type === 'end') {
      const stream = streams.get(frame.attemptId);
      if (stream?.timer) clearTimeout(stream.timer);
      flush(frame.attemptId);
      streams.delete(frame.attemptId);
      const outcome = frame.outcome.kind === 'committed' && frame.outcome.eventType === 'assistant/message'
        ? 'committed' : 'discarded';
      send({ event: 'stream', sessionId, attemptId: frame.attemptId, kind: 'end', outcome });
    }
  });
  ctx.on('agent/status', ({ agent, status }) => {
    if (status !== 'running') started.delete(agent);
    const top = rootOf(agent);
    if (top) report(top, agent, status);
  });
  ctx.on('agent/disposed', ({ agent }) => {
    releasePreset(agent);
    for (const [id, run] of external) if (run.top === agent) external.delete(id);
    for (const top of roots()) if (top !== agent) report(top, agent, 'idle');
  });
  ctx.inject(['sessionProjections'], projectionCtx => {
    projectionCtx.sessionProjections.onChanged((session, key) => {
      if (!PROJECTIONS.includes(key) && !(inspectContext && CONTEXT_PROJECTIONS.includes(key))) return;
      // Coalesce one committed event's units; send validated client views.
      if (!changed.has(session)) queueMicrotask(() => {
        const keys = [...(changed.get(session) ?? [])];
        changed.delete(session);
        const agent = roots().find(candidate => candidate.session === session);
        if (!agent) return;
        const { values } = projectionCtx.sessionProjections.snapshot(session, keys);
        for (const [key, value] of Object.entries(values)) {
          if (CONTEXT_PROJECTIONS.includes(key)) continue;
          send({ event: 'projection', sessionId: String(agent.id), key, value: value ?? null });
        }
        if (inspectContext && keys.some(key => CONTEXT_PROJECTIONS.includes(key))) {
          // Diagnostic failures never fail a model call or suppress other projections.
          try {
            const value = contextReader(agent);
            if (value) send({ event: 'context', sessionId: String(agent.id), value });
          } catch { /* unsupported token-meter versions keep ordinary ACP usage */ }
        }
      });
      changed.set(session, (changed.get(session) ?? new Set()).add(key));
    });
  });
  // Questions and tool approvals for a session or its subagents go to the
  // Pockymoe turn. DSH's Web host would otherwise hold them for a Web
  // client that is not there, and the session would wait forever.
  const ask = (signal, message) => new Promise((resolve, reject) => {
    const id = ++questionId;
    const abort = () => {
      questions.delete(id);
      send({ event: 'question-cancelled', questionId: id });
      reject(signal.reason ?? new Error('question aborted'));
    };
    if (signal?.aborted) return abort();
    signal?.addEventListener('abort', abort, { once: true });
    questions.set(id, {
      resolve: value => { signal?.removeEventListener('abort', abort); resolve(value); },
      reject: error => { signal?.removeEventListener('abort', abort); reject(error); },
    });
    send({ ...message, questionId: id });
  });
  const answerable = agent => socket && !socket.destroyed && agent ? rootOf(agent) : undefined;
  // Without an answerer, DSH rejects plan reviews and questions as NO_PROVIDER.
  ctx.on('user-questions/request', (request, next) => {
    const top = answerable(request.agent);
    if (!top) return next();
    return ask(request.signal, { event: 'question', sessionId: String(top.id), questions: request.questions });
  });
  ctx.on('approval/request', (request, next) => {
    const top = answerable(request.agent);
    if (!top) return next();
    return ask(request.signal, {
      event: 'approval',
      sessionId: String(top.id),
      request: {
        toolName: request.toolName,
        callId: request.callId ?? null,
        reason: request.displayReason?.en ?? request.reason ?? null,
        subagent: request.agent !== top,
      },
    }).then(outcome => (outcome === 'allowed-once' ? 'allowed-once' : 'rejected'), () => 'cancelled');
  });

  const dispose = ctx.appReady.onReady(() => {
    void snapshot(ctx, invoker).then(data => {
      socket = connect({ host: '127.0.0.1', port: config.port });
      // Decode across reads: a split UTF-8 character must not become U+FFFD.
      socket.setEncoding('utf8');
      socket.on('error', () => {});
      socket.on('close', () => {
        for (const question of questions.values()) question.reject(new Error('Pockymoe disconnected'));
        questions.clear();
      });
      socket.on('connect', () => send({ token: config.token, hello: data }));
      let buffer = '';
      socket.on('data', chunk => {
        buffer += chunk;
        if (buffer.length > MAX_LINE && !buffer.includes('\n')) return socket.destroy();
        let index;
        while ((index = buffer.indexOf('\n')) >= 0) {
          const line = buffer.slice(0, index);
          buffer = buffer.slice(index + 1);
          let message;
          try { message = JSON.parse(line); } catch { continue; }
          receive(message);
        }
      });
    }, error => {
      // Connect only to report the failure; the supervisor rejects the session.
      socket = connect({ host: '127.0.0.1', port: config.port });
      socket.on('error', () => {});
      socket.on('connect', () => socket.end(JSON.stringify({ token: config.token, error: String(error?.message ?? error) }) + '\n'));
    });
  });
  ctx.on('dispose', () => {
    for (const hook of new Set(presetHooks.values())) hook.restore();
    presetHooks.clear();
    dispose();
    invoker.dispose();
    socket?.destroy();
    void consoleServer?.then(server => server.shutdown(), () => {});
  });

  function receive(message) {
    if (message.answer !== undefined) {
      const question = questions.get(message.answer);
      questions.delete(message.answer);
      if (!question) return;
      if (message.error) question.reject(new Error(String(message.error)));
      else question.resolve(message.result);
      return;
    }
    if (message.id === undefined) return;
    void call(message.method, message.params ?? {}).then(
      result => send({ id: message.id, result: result ?? null }),
      error => send({ id: message.id, error: { message: String(error?.message ?? error), code: error?.code ?? null } }),
    );
  }

  async function call(method, params) {
    switch (method) {
      case 'steer': {
        const agent = liveRoot(params.sessionId);
        if (typeof agent.inject !== 'function') throw new Error('This DSH agent does not support steering');
        if (typeof params.prompt !== 'string' || !params.prompt.trim()) throw new Error('Steering requires a text prompt');
        const watch = turnWatches.get(agent);
        if (params.turnId != null && watch?.turnId !== params.turnId) {
          return { outcome: 'promptRequired', reason: 'turnChanged' };
        }
        // DSH keeps session/prompt in flight while descendants run. Only wake
        // that prompt's idle root, never submit a second ACP prompt.
        const wake = agent.status === 'idle' && params.turnId != null && watch?.turnId === params.turnId
          && activity(agent).activeSubagents.length > 0;
        if (!wake && agent.status !== 'running') return { outcome: 'promptRequired', reason: 'noRunningTurn' };
        if (wake && typeof agent.steer !== 'function') throw new Error('This DSH version cannot wake a waiting agent');
        try {
          const message = Object.freeze({ id: randomUUID(), role: 'user', source: Object.freeze({ kind: 'user' }),
            content: Object.freeze([Object.freeze({ type: 'text', text: params.prompt })]) });
          if (wake) agent.steer(message);
          else agent.inject(message);
        } catch (error) {
          reportFailure(agent, null, error);
          throw error;
        }
        return { outcome: wake ? 'awakened' : 'injected' };
      }
      case 'snapshot': return snapshot(ctx, invoker);
      case 'runModes': return registeredModes(ctx);
      case 'watchTurn': {
        const agent = liveRoot(params.sessionId);
        turnWatches.set(agent, { turnId: params.turnId, turn: null });
        return {};
      }
      case 'session': return session(params.sessionId);
      case 'context': return inspectContext ? contextReader(liveRoot(params.sessionId)) : null;
      case 'invoke': {
        const endpoint = `${params.namespace}/${params.method}`;
        if (!REMOTES.has(endpoint)) throw new Error(`Remote ${endpoint} is not available through Pockymoe`);
        if (endpoint === 'pluginManager/setBundleEnabled' && APP_BUNDLE.test(String(params.args?.name))) {
          throw new Error(`${params.args.name} is an application bundle; this profile cannot switch it`);
        }
        if (MUTATIONS.has(endpoint)) backupProfile(ctx);
        return invoker.invoke(params.namespace, params.method, params.args ?? {});
      }
      case 'command': {
        // Any command DSH registered for this session, including plugin commands.
        const line = String(params.line ?? '').trim();
        const name = COMMAND.exec(line)?.[1];
        const registered = await invoker.invoke('commands', 'list', { agentId: params.sessionId });
        if (!name || !registered.some(command => command.name === name)) {
          throw new Error(`DSH has no command ${line.split(/\s/)[0] || line}`);
        }
        const response = await invoker.invoke('commands', 'execute', { agentId: params.sessionId, line, submittedAttachments: [] });
        if (line === '/compact' && response?.result?.kind === 'success') {
          // Basic occupancy needs no event history, token meter or detailed inspection.
          try {
            const session = liveRoot(params.sessionId).session;
            const pressure = ctx.get('sessionProjections')?.snapshot(session, ['contextPressure'])?.values?.contextPressure;
            const used = pressure?.projectedTokens;
            const size = pressure?.contextWindow;
            if (Number.isSafeInteger(used) && used >= 0 && Number.isSafeInteger(size) && size > 0) {
              return { ...response, contextUsage: { used, size } };
            }
          } catch {
            // A missing projection cannot undo an already completed command.
          }
        }
        return response;
      }
      case 'selectPreset': {
        const agent = liveRoot(params.sessionId);
        const modes = await registeredModes(ctx, params.preset);
        const registry = ctx.get('agentPresets');
        if (!registry) throw new Error('This DSH composition has no run modes');
        const mode = modes.find(entry => entry.id === params.preset);
        if (!mode) throw new Error(`Unknown DSH run mode: ${params.preset}`);
        if (mode.broken) throw new Error(`Unavailable DSH run mode ${mode.id}: ${mode.broken}`);
        const agentPreset = await registry.select(agent, mode.id);
        bindPreset(agent, registry);
        return { agentPreset };
      }
      case 'console': return openConsole();
      case 'rename': {
        // An explicit title pins it: DSH stops generating one from the prompt.
        const titles = ctx.get('sessionTitle');
        if (typeof titles?.rename !== 'function') throw new Error('This DSH composition has no session titles');
        const { session } = liveRoot(params.sessionId);
        const title = String(params.title ?? '').trim();
        if (titles.get?.(session)?.title === title) return { title };
        return { title: titles.rename(session, title).title };
      }
      case 'settings': return settings(ctx);
      case 'updateSetting': return updateSetting(ctx, params);
      case 'fork': return fork(ctx, params);
      default: throw new Error(`Unknown bridge method ${method}`);
    }
  }

  function liveRoot(sessionId) {
    const agent = ctx.get('agents')?.get(sessionId);
    if (!agent || !root(agent)) throw new Error(`DSH session ${sessionId} is not live`);
    return agent;
  }

  async function session(sessionId) {
    const agent = liveRoot(sessionId);
    const projector = ctx.get('sessionProjections');
    const projections = projector?.snapshot(agent.session, PROJECTIONS).values ?? {};
    const errors = {};
    // Unknown (null) rather than empty when DSH cannot list them right now;
    // record the reason so the Supervisor and panel report it instead of failing quietly.
    let commands = null;
    try {
      commands = await invoker.invoke('commands', 'list', { agentId: sessionId });
    } catch (error) {
      errors.commands = remoteErrorInfo('commands/list', error);
    }
    return {
      projections,
      ...activity(agent),
      presetLocked: projector ? turnStarted(projector, agent) : true,
      commands: commands?.map(({ name, description, input }) => ({
        name, description: description ?? '', hint: input?.hint ?? null,
      })) ?? null,
      errors,
    };
  }

  // The same-process native Web UI, reached through a device-side loopback proxy.
  // The proxy exchanges DSH's one-time launch token internally and holds/injects
  // DSH's auth cookie on every forwarded HTTP and WebSocket request so neither
  // the token nor the DSH cookie ever leaves the device or reaches the browser.
  async function openConsole() {
    const portNumber = ctx.get('webServer')?.port;
    if (!portNumber) {
      throw new Error('This DSH composition has no native console');
    }
    // One proxy per process, even when two panels ask at once.
    consoleServer ??= startConsoleProxy(portNumber, ctx).catch(error => { consoleServer = null; throw error; });
    const port = (await consoleServer).address().port;
    return { port, path: '/' };
  }
}

// Read the native retained surface, never historical text or the family billing
// accumulator. eventAt/requestHeader avoid rescanning the whole log per update.
export function createContextReader(ctx) {
  const cursors = new WeakMap();
  return agent => {
    const session = agent.session;
    const meter = ctx.get('tokenMeter');
    const projector = ctx.get('sessionProjections');
    if (typeof meter?.measure !== 'function' || typeof projector?.snapshot !== 'function'
      || typeof session.eventAt !== 'function' || typeof session.snapshotEvents !== 'function') return null;
    const { asOfSeq, values } = projector.snapshot(session, CONTEXT_PROJECTIONS);
    const pressure = values.contextPressure;
    const breakdown = values.contextBreakdown;
    if (!pressure || !breakdown) return null;
    const measured = meter.measure(session);
    const state = cursors.get(session) ?? { cursor: 0, route: null, usageRoute: null };
    for (const event of session.snapshotEvents(state.cursor)) {
      state.cursor = event.seq + 1;
      if (event.type === 'request/context') state.route = event.data;
      if ((event.type === 'assistant/message' || event.type === 'assistant/attempt')
        && (event.data.usage || event.data.stream?.some(chunk => chunk.type === 'usage'))) {
        state.usageRoute = state.route;
      }
    }
    cursors.set(session, state);
    const header = session.requestHeader?.();
    const nodes = (measured.nodes ?? []).map(node => {
      const event = session.eventAt(node.seq);
      const message = event?.data?.message ?? event?.data;
      const source = message?.source;
      const paths = source?.kind === 'agent-instructions'
        ? (source.changes ?? []).filter(change => change.action !== 'remove').map(change => change.path).filter(Boolean) : [];
      return {
        seq: node.seq, tokens: node.heuristicTokens, system: event?.type === 'system/message',
        // Who wrote the retained message: user/message, assistant/message, tool/result.
        type: event?.type ?? null,
        kind: source?.kind ?? null, plugin: source?.plugin ?? null, form: source?.form ?? null,
        name: paths.length ? paths.join(', ') : source?.name ?? source?.sections?.map(section => section.name).join(', ') ?? source?.kind ?? null,
        ...(paths.length === 1 ? { path: paths[0] } : {}),
      };
    });
    const compaction = (ctx.get('agentPresets')?.serviceFor?.(agent, 'compaction') ?? ctx.get('compaction'))?.config;
    const policy = compaction?.modelPolicies?.find(policy => policy.provider === state.route?.provider && policy.model === state.route?.model);
    const compactRatio = policy?.thresholdRatio ?? compaction?.thresholdRatio;
    const routeKey = route => route ? JSON.stringify([route.provider, route.model, route.contextWindow]) : null;
    return {
      asOfSeq, breakdown, pressure, nodes,
      model: state.route?.model ?? header?.config?.model ?? null,
      route: state.route ? { provider: state.route.provider, model: state.route.model } : null,
      stale: routeKey(state.route) !== routeKey(state.usageRoute),
      // Individual schemas use the native four-character heuristic. Framing
      // and rounding mean their sum need not equal the native tools total.
      tools: (header?.tools ?? []).map(tool => ({ name: tool.name, tokens: Math.ceil(JSON.stringify(tool).length / 4) })),
      autoCompactEnabled: typeof compaction?.auto === 'boolean' ? compaction.auto : null,
      autoCompactRatio: typeof compactRatio === 'number' ? compactRatio : null,
    };
  };
}

function turnStarted(projections, agent) {
  // Without the turn-boundary view a session cannot be shown to be unstarted.
  if (typeof projections.stateOf !== 'function') return true;
  const boundary = projections.stateOf(agent.session, 'turnBoundary');
  return boundary !== undefined && (boundary.openTurnStartSeq !== null || boundary.lastTurn > 0);
}

const LOCAL_FRAME_ANCESTORS = "frame-ancestors 'self' http://127.0.0.1:* http://localhost:* http://[::1]:*";

function parseSetCookies(raw) {
  const cookies = new Map();
  const list = Array.isArray(raw) ? raw : raw ? [raw] : [];
  for (const header of list) {
    const first = String(header).split(';', 1)[0];
    const eq = first.indexOf('=');
    if (eq <= 0) continue;
    const name = first.slice(0, eq).trim();
    const value = first.slice(eq + 1).trim();
    if (name) cookies.set(name, value);
  }
  return cookies;
}

export function mergeCookieHeader(existing, injected) {
  const existingList = Array.isArray(existing) ? existing : existing ? [existing] : [];
  const kept = [];
  for (const line of existingList) {
    for (const part of String(line).split(';')) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      const eq = trimmed.indexOf('=');
      const name = (eq > 0 ? trimmed.slice(0, eq) : trimmed).trim();
      if (!injected.has(name)) kept.push(trimmed);
    }
  }
  for (const [name, value] of injected) {
    kept.push(`${name}=${value}`);
  }
  return kept.join('; ');
}

export function stripAuthSetCookies(raw, authNames) {
  if (!raw) return undefined;
  const list = Array.isArray(raw) ? raw : [raw];
  const kept = list.filter(header => {
    const first = String(header).split(';', 1)[0];
    const eq = first.indexOf('=');
    const name = (eq > 0 ? first.slice(0, eq) : first).trim();
    return name && !authNames.has(name);
  });
  return kept.length ? kept : undefined;
}

function rewriteConsoleResponseHeaders(rawHeaders, authNames) {
  const headers = { ...rawHeaders };
  delete headers['x-frame-options'];
  if ('set-cookie' in headers) {
    const kept = stripAuthSetCookies(headers['set-cookie'], authNames);
    if (kept) headers['set-cookie'] = kept;
    else delete headers['set-cookie'];
  }
  const csp = headers['content-security-policy'];
  if (csp) {
    const policies = (Array.isArray(csp) ? csp : [csp]).map(policy => {
      const directives = String(policy)
        .split(';')
        .map(d => d.trim())
        .filter(d => d && !d.toLowerCase().startsWith('frame-ancestors'));
      directives.push(LOCAL_FRAME_ANCESTORS);
      return directives.join('; ');
    });
    headers['content-security-policy'] = policies.length === 1 ? policies[0] : policies;
  } else {
    headers['content-security-policy'] = LOCAL_FRAME_ANCESTORS;
  }
  return headers;
}

function consoleEntry(ctx, targetPort) {
  const web = ctx.get('webServer');
  const connection = ctx.get('connection');
  if (!targetPort || web?.port !== targetPort || !connection) return null;
  const base = `http://127.0.0.1:${targetPort}/`;
  const entries = [];
  try {
    if (typeof connection.authenticatedUrl === 'function') {
      entries.push({ url: connection.authenticatedUrl(base), open: true });
    } else {
      ctx.emit(web, 'webserver/entry-url', base, entries);
    }
  } catch { return null; }
  for (const entry of entries) {
    if (!entry?.open || typeof entry.url !== 'string' || !URL.canParse(entry.url)) continue;
    const url = new URL(entry.url);
    if (`${url.origin}${url.pathname}` === base && url.searchParams.get('token')) return url;
  }
  return null;
}

async function exchangeLaunchCookie(targetPort, ctx) {
  const authority = `127.0.0.1:${targetPort}`;
  const url = consoleEntry(ctx, targetPort);
  if (!url) throw new Error('This DSH composition has no native console');
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        host: '127.0.0.1',
        port: targetPort,
        method: 'GET',
        path: `${url.pathname}${url.search}`,
        headers: { host: authority },
      },
      reply => {
        const cookies = parseSetCookies(reply.headers['set-cookie']);
        reply.destroy();
        if (!cookies.size) reject(new Error('DSH console sign-in failed'));
        else resolve(cookies);
      },
    );
    req.on('error', reject);
    req.end();
  });
}

async function startConsoleProxy(targetPort, ctx) {
  const authority = `127.0.0.1:${targetPort}`;
  // Device-side auth cookie store: never sent to the browser, never logged.
  let authCookies = new Map();
  let authPending = null;
  const ensureAuthCookies = async (force = false) => {
    if (!force && authCookies.size > 0) return authCookies;
    if (!authPending) {
      authPending = exchangeLaunchCookie(targetPort, ctx)
        .then(cookies => {
          authCookies = cookies;
          return authCookies;
        })
        .finally(() => {
          authPending = null;
        });
    }
    return authPending;
  };
  await ensureAuthCookies(true);

  const forward = (headers, cookies) => {
    if (!CONSOLE_HOST.test(String(headers.host ?? ''))) return null;
    const next = { ...headers, host: authority };
    // DSH requires Origin == Host. Rewrite same-origin requests only; a page
    // from another origin keeps its Origin and is refused by DSH.
    if (headers.origin) {
      try {
        if (new URL(headers.origin).host === headers.host) next.origin = `http://${authority}`;
      } catch { /* a malformed Origin stays as sent and fails DSH's check */ }
    }
    if (cookies.size > 0) {
      next.cookie = mergeCookieHeader(headers.cookie, cookies);
    }
    return next;
  };
  const sameOriginRequest = headers => {
    if (!headers.origin) return true;
    try {
      return new URL(headers.origin).host === headers.host;
    } catch {
      return false;
    }
  };
  const sockets = new Set();
  const track = socket => { sockets.add(socket); socket.once('close', () => sockets.delete(socket)); };
  const server = createServer((req, res) => {
    const canRetry = (req.method === 'GET' || req.method === 'HEAD') && sameOriginRequest(req.headers);
    const sendUpstream = async (attempt) => {
      let cookies;
      try {
        cookies = await ensureAuthCookies(attempt > 0);
      } catch {
        if (!res.headersSent) res.writeHead(502).end();
        return;
      }
      const headers = forward(req.headers, cookies);
      if (!headers) return res.writeHead(403).end();
      const upstream = httpRequest(
        { host: '127.0.0.1', port: targetPort, method: req.method, path: req.url, headers },
        reply => {
          if (reply.statusCode === 401 && attempt === 0 && canRetry) {
            reply.resume();
            void sendUpstream(1);
            return;
          }
          const outHeaders = rewriteConsoleResponseHeaders(reply.headers, authCookies);
          res.writeHead(reply.statusCode ?? 502, outHeaders);
          // A failed or abandoned body ends both sides (e.g. EventSource streams).
          pipeline(reply, res, () => {});
        },
      );
      upstream.on('error', () => { if (!res.headersSent) res.writeHead(502).end(); else res.destroy(); });
      res.on('close', () => upstream.destroy());
      if (req.method === 'GET' || req.method === 'HEAD') upstream.end();
      else pipeline(req, upstream, () => {});
    };
    void sendUpstream(0);
  });
  server.on('upgrade', (req, client, head) => {
    if (!CONSOLE_HOST.test(String(req.headers.host ?? ''))) return client.destroy();
    track(client);
    client.pause();
    void ensureAuthCookies().then(cookies => {
      if (client.destroyed) return;
      const headers = forward(req.headers, cookies);
      if (!headers) return client.destroy();
      const upstream = connect({ host: '127.0.0.1', port: targetPort }, () => {
        const lines = Object.entries(headers).flatMap(([key, value]) =>
          (Array.isArray(value) ? value : [value]).map(item => `${key}: ${item}`));
        upstream.write(`${req.method} ${req.url} HTTP/${req.httpVersion}\r\n${lines.join('\r\n')}\r\n\r\n`);
        if (head?.length) upstream.write(head);
        client.resume();
        upstream.pipe(client);
        client.pipe(upstream);
      });
      track(upstream);
      upstream.on('error', () => client.destroy());
      upstream.on('close', () => client.destroy());
      client.on('error', () => upstream.destroy());
      client.on('close', () => upstream.destroy());
    }, () => client.destroy());
  });
  server.shutdown = () => {
    authCookies = new Map();
    server.close();
    server.closeAllConnections();
    for (const socket of sockets) socket.destroy();
  };
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => resolve(server));
  });
}

// Fork the way DSH's session controller does (an exact event prefix seeds a
// new root session), but without its parent link: DSH's ACP resumes only
// sessions without one. The new session is released at once so the fork's own
// process can open it. A rollback drops that many of the latest user turns:
// Pockymoe's turns are DSH turns carrying a user message, while goal
// continuations, compaction and restart context add no Pockymoe turn.
async function fork(ctx, { sessionId, rollbackCount = 0 }) {
  const query = ctx.get('sessionQuery');
  const agents = ctx.get('agents');
  if (!query || typeof agents?.create !== 'function') throw new Error('This DSH composition cannot fork sessions');
  const observed = await query.observeSession(sessionId);
  try {
    const events = observed.events;
    const boundary = forkBoundary(events, Number(rollbackCount) || 0, sessionId);
    const seed = await forkSeed(events, boundary);
    const preset = observed.projections?.values?.agentPreset ?? undefined;
    const selection = ctx.get('agentDefaultModel')?.currentSelection?.();
    const child = randomUUID();
    const handle = await agents.create({
      sessionId: child,
      seed,
      inheritedEventCount: boundary + 1,
      meta: {
        ...(observed.header?.cwd === undefined ? {} : { cwd: observed.header.cwd }),
        isSeeded: true,
        ...(preset === undefined ? {} : { agentPreset: preset }),
      },
      ...(selection?.provider && selection?.model
        ? { agentOptions: { provider: selection.provider, model: selection.model } } : {}),
    });
    await handle.dispose();
    return { sessionId: child };
  } finally {
    observed[Symbol.dispose]?.();
  }
}

/** The inclusive event seq a fork keeps: the end of the chosen user turn and
    what closes it, up to the next prompt (as DSH's latest-turn fork keeps). */
function forkBoundary(events, rollback, sessionId) {
  const turns = [];
  let open = null;
  for (const event of events) {
    if (event.type === 'turn/start') open = { user: false };
    else if (open && event.type === 'user/message' && event.surfaceOp === 'append'
      && event.data?.source?.kind === 'user') open.user = true;
    else if (open && event.type === 'turn/end') {
      if (open.user) turns.push(event.seq);
      open = null;
    }
  }
  const end = turns[turns.length - 1 - rollback];
  if (end === undefined) throw new Error(`DSH session ${sessionId} has no turn ${turns.length - rollback} to fork from`);
  let boundary = end;
  for (const next of events.slice(events.findIndex(event => event.seq === end) + 1)) {
    if (next.type === 'turn/start' || (next.type === 'user/message' && next.surfaceOp === 'append')
      || next.type === 'agent/inbox/spliced') break;
    boundary = next.seq;
  }
  return boundary;
}

/** DSH's own seed builder when the installed release exports it; a cut after
    a closed turn needs no synthetic closers, so the fallback only marks it. */
async function forkSeed(events, boundary) {
  try {
    const { buildForkSeed } = await import('@deepseek-ai/dsh-session/fork');
    return buildForkSeed(events, boundary);
  } catch {
    return [...events.slice(0, boundary + 1), {
      type: 'session/end-seed', seq: boundary + 1, time: events[boundary].time, data: { inherited: true },
    }];
  }
}

// Gateway Peer contracts spoken by this bridge:
// - 'peer-required' (DSH >= 0.2.1): `typertGateway.invoke` requires an explicit
//   live `PeerScope` (`assertPeerLive`), matching DSH's own Web client
//   (`connection.createPeer({ principal: { kind: 'owner' }, interactions: 'none' })`,
//   or `connection.browserPeer`). Using `interactions: 'none'` keeps the unary-only
//   bridge from claiming forwarded `$events` waterfall streams.
// - 'operator-default' (DSH 0.2.0): `typertGateway.operatorPeer()` supplies the
//   default operator Peer (or `connection.operator` when Connection is mounted).
export function detectGatewayContract(ctx) {
  const gateway = ctx.get('typertGateway');
  if (!gateway || typeof gateway.invoke !== 'function') return 'unavailable';
  const connection = ctx.get('connection');
  if (typeof connection?.createPeer === 'function' || isLivePeerScope(connection?.browserPeer)) {
    return 'peer-required';
  }
  if (typeof gateway.operatorPeer === 'function' || (connection?.operator && !isLivePeerScope(connection.operator))) {
    return 'operator-default';
  }
  return 'peer-required';
}

function isLivePeerScope(candidate) {
  return Boolean(
    candidate
    && typeof candidate === 'object'
    && candidate.signal
    && candidate.signal.aborted !== true
    && candidate.principal
    && typeof candidate.principal.kind === 'string',
  );
}

/**
 * Create a Remote caller that adapts to DSH's 0.2.0 (`operator-default`) and
 * 0.2.1+ (`peer-required`) Typert Gateway contracts without ever granting more
 * than the local owner principal (`{ kind: 'owner' }`).
 */
export function createRemoteInvoker(ctx) {
  let ownedPeer = null;
  let fallbackController = null;
  let fallbackPeer = null;
  let disposed = false;

  const peerFor = (contract) => {
    const connection = ctx.get('connection');
    if (contract === 'operator-default') {
      // Match DSH 0.2.0's Web client (`connection.operator`); omit when absent
      // so `gateway.operatorPeer()` provides its own in-process operator scope.
      return connection?.operator ? { peer: connection.operator } : {};
    }
    if (disposed) throw new Error('Pockymoe DSH bridge peer has been disposed');
    if (typeof connection?.createPeer === 'function') {
      if (!isLivePeerScope(ownedPeer)) {
        ownedPeer = connection.createPeer({
          principal: Object.freeze({ kind: 'owner' }),
          interactions: 'none',
        });
      }
      return { peer: ownedPeer };
    }
    if (isLivePeerScope(connection?.browserPeer)) {
      return { peer: connection.browserPeer };
    }
    // Plain ACP composition mounts `typertGateway` without `connection`. Build
    // a Cordis-lifetime owner PeerScope (`interactions: 'none'`) matching DSH's Peer.
    if (!fallbackPeer || fallbackController?.signal.aborted) {
      fallbackController = new AbortController();
      const signal = fallbackController.signal;
      fallbackPeer = Object.freeze({
        id: randomUUID(),
        ctx,
        principal: Object.freeze({ kind: 'owner' }),
        interactions: 'none',
        signal,
        dispose: async () => {
          if (!fallbackController.signal.aborted) {
            fallbackController.abort(new Error('Pockymoe DSH bridge peer disposed'));
          }
        },
      });
    }
    return { peer: fallbackPeer };
  };

  return {
    contract: () => detectGatewayContract(ctx),
    async invoke(namespace, method, args = {}) {
      const gateway = ctx.get('typertGateway');
      if (!gateway || typeof gateway.invoke !== 'function') {
        throw new Error('DSH Remote gateway is unavailable');
      }
      const contract = detectGatewayContract(ctx);
      return gateway.invoke({ namespace, method, args, ...peerFor(contract) });
    },
    dispose() {
      disposed = true;
      const peer = ownedPeer;
      ownedPeer = null;
      if (typeof peer?.dispose === 'function') {
        void Promise.resolve().then(() => peer.dispose()).catch(() => {});
      }
      if (fallbackController && !fallbackController.signal.aborted) {
        fallbackController.abort(new Error('Pockymoe DSH bridge peer disposed'));
      }
      fallbackPeer = null;
      fallbackController = null;
    },
  };
}

/** Format a failed Remote or service call as a bounded, secret-free diagnostic. */
export function remoteErrorInfo(endpoint, error) {
  const raw = String(error?.message ?? error ?? 'Unknown DSH error').trim() || 'Unknown DSH error';
  const message = raw.length > MAX_ERROR_MESSAGE ? `${raw.slice(0, MAX_ERROR_MESSAGE)}…` : raw;
  const code = typeof error?.code === 'string' && error.code.trim() ? error.code.trim() : null;
  return { endpoint, message, code };
}

function parseSemver(version) {
  if (typeof version !== 'string') return null;
  const match = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/.exec(version.trim());
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    pre: match[4] ? match[4].split('.').map(part => (/^\d+$/.test(part) ? Number(part) : part)) : [],
  };
}

/** Standard SemVer 2.0.0 comparison (-1, 0, 1); returns null if either input is unparseable. */
export function compareSemver(left, right) {
  const a = parseSemver(left);
  const b = parseSemver(right);
  if (!a || !b) return null;
  for (const key of ['major', 'minor', 'patch']) {
    if (a[key] !== b[key]) return a[key] < b[key] ? -1 : 1;
  }
  if (a.pre.length === 0 && b.pre.length === 0) return 0;
  if (a.pre.length === 0) return 1;
  if (b.pre.length === 0) return -1;
  const len = Math.max(a.pre.length, b.pre.length);
  for (let i = 0; i < len; i += 1) {
    if (i >= a.pre.length) return -1;
    if (i >= b.pre.length) return 1;
    const x = a.pre[i];
    const y = b.pre[i];
    if (x === y) continue;
    if (typeof x === 'number' && typeof y === 'number') return x < y ? -1 : 1;
    if (typeof x === 'number') return -1;
    if (typeof y === 'number') return 1;
    return x < y ? -1 : 1;
  }
  return 0;
}

/** Classify the running DSH version against the bridge's tested release range. */
export function checkVersionCompatibility(version, gatewayContract) {
  const base = {
    testedMin: TESTED_VERSION_MIN,
    testedMax: TESTED_VERSION_MAX,
    testedRange: TESTED_VERSION_RANGE,
    gatewayContract,
  };
  const aboveMax = compareSemver(version, TESTED_VERSION_MAX);
  const belowMin = compareSemver(version, TESTED_VERSION_MIN);
  if (aboveMax === null || belowMin === null) return { status: 'unknown', ...base };
  if (aboveMax > 0) return { status: 'newer', ...base };
  if (belowMin < 0) return { status: 'older', ...base };
  return { status: 'supported', ...base };
}

function displayText(value, fallback = '') {
  if (typeof value === 'string') return value;
  if (value && typeof value === 'object') {
    if (typeof value.en === 'string') return value.en;
    if (typeof value.default === 'string') return value.default;
    const first = Object.values(value).find(entry => typeof entry === 'string');
    if (typeof first === 'string') return first;
  }
  return fallback;
}

async function listModes(registry) {
  return (await registry.list()).map(mode => ({
    id: mode.id, name: displayText(mode.name, null), description: displayText(mode.description, null),
    isDefault: mode.id === registry.defaultId,
    broken: mode.broken ?? (mode.id === 'ptc' && !process.features?.typescript ? 'needs Node.js with TypeScript support' : null),
  }));
}

async function registeredModes(ctx, wanted) {
  const deadline = Date.now() + 5000;
  let stableSince = Date.now();
  let previous;
  for (;;) {
    const registry = ctx.get('agentPresets');
    const modes = registry ? await listModes(registry) : [];
    const now = Date.now();
    const ids = JSON.stringify(modes.map(mode => mode.id));
    if (ids !== previous) stableSince = now;
    previous = ids;
    if (wanted ? modes.some(mode => mode.id === wanted) : now - stableSince >= 1200) return modes;
    if (now >= deadline) return modes;
    await new Promise(resolve => setTimeout(resolve, 150));
  }
}

export async function snapshot(ctx, invoker = createRemoteInvoker(ctx), version = dshVersion()) {
  const errors = {};
  const capture = (part, endpoint, promise) => promise.then(
    value => value,
    error => {
      errors[part] = remoteErrorInfo(endpoint, error);
      return null;
    },
  );
  const registry = ctx.get('agentPresets');
  const [models, presets, plugins, bundles, providers, runModes] = await Promise.all([
    discoverModels(ctx),
    capture('permissionPresets', 'permissionPresets/catalog', invoker.invoke('permissionPresets', 'catalog')),
    capture('plugins', 'pluginManager/listPlugins', invoker.invoke('pluginManager', 'listPlugins')),
    capture('bundles', 'pluginManager/listBundles', invoker.invoke('pluginManager', 'listBundles')),
    capture('providers', 'llm/listConfigurableProviders', invoker.invoke('llm', 'listConfigurableProviders')),
    registry ? capture('runModes', 'agentPresets/list', listModes(registry)) : null,
  ]);
  const gatewayContract = invoker.contract();
  return {
    protocol: PROTOCOL,
    version,
    profile: ctx.get('profileContext')?.name ?? 'acp',
    gatewayContract,
    compatibility: checkVersionCompatibility(version, gatewayContract),
    errors,
    models,
    permissionPresets: presets?.options?.map(option => option.value) ?? [],
    defaultPermissionPreset: presets?.defaultPreset ?? null,
    plugins: plugins ? plugins.filter(plugin => plugin.moduleName !== 'cordis:include').map(plugin => ({
      id: plugin.entryId,
      name: displayText(plugin.meta?.title, plugin.moduleName),
      module: plugin.moduleName,
      description: displayText(plugin.meta?.description, ''),
      enabled: plugin.enabled,
      active: plugin.fiberPhase === 'active',
      readOnly: plugin.readOnlyReason ?? null,
    })) : loaderPlugins(ctx),
    bundles: (bundles ?? []).map(bundle => ({
      name: bundle.name, version: bundle.version ?? null,
      description: displayText(bundle.description ?? bundle.meta?.description, ''),
      enabled: bundle.enabled, removable: Boolean(bundle.removable),
      readOnly: bundle.readOnlyReason ?? (APP_BUNDLE.test(bundle.name) ? 'application-bundle' : null),
    })),
    providers: (providers ?? []).map(provider => ({
      id: provider.provider, name: provider.displayName, declared: provider.declared !== false,
    })),
    runModes: runModes ?? [],
    features: {
      steer: Boolean(ctx.get('agentLoop')),
      stream: true,
      questions: true,
      projections: Boolean(ctx.get('sessionProjections')),
      commands: Boolean(ctx.get('commands') && ctx.get('typertGateway')),
      goals: Boolean(ctx.get('goals')),
      permissions: Boolean(presets),
      pluginManager: Boolean(plugins),
      settings: Boolean(ctx.get('settings')),
      runModes: Boolean(registry),
      console: Boolean(consoleEntry(ctx, ctx.get('webServer')?.port)),
      fork: typeof ctx.get('agents')?.create === 'function' && Boolean(ctx.get('sessionQuery')),
      contextInspection: typeof ctx.get('tokenMeter')?.measure === 'function'
        && typeof ctx.get('sessionProjections')?.snapshot === 'function',
    },
  };
}

async function discoverModels(ctx) {
  const models = [];
  for (const provider of ctx.llm?.listProviders?.() ?? []) {
    for (const model of await ctx.llm.listModels(provider.id)) {
      const info = await ctx.llm.resolveModelInfo(provider.id, model.id);
      const reasoning = info?.reasoning;
      const efforts = (reasoning?.efforts ?? []).map(effort => ({
        reasoningEffort: String(effort.id), description: effort.description ?? effort.name ?? String(effort.id),
      }));
      if (reasoning && reasoning.defaultEffort === undefined) {
        efforts.unshift({ reasoningEffort: '', description: 'Provider default' });
      }
      const rawInput = Array.isArray(info?.inputModalities) && info.inputModalities.length
        ? info.inputModalities
        : Array.isArray(model.inputModalities) && model.inputModalities.length
          ? model.inputModalities
          : ['text'];
      const input = rawInput.filter(kind => typeof kind === 'string' && kind.trim()).map(kind => kind.trim().toLowerCase());
      const value = JSON.stringify([provider.id, model.id]);
      models.push({ id: value, model: value, displayName: `${provider.name} · ${model.name}`,
        description: model.description ?? '', isDefault: false, hidden: false,
        supportedReasoningEfforts: efforts,
        defaultReasoningEffort: reasoning ? String(reasoning.defaultEffort ?? '') : null,
        input: input.length ? input : ['text'],
        selectionKind: 'model', acpAgent: null });
    }
  }
  return models;
}

function loaderPlugins(ctx) {
  // Pre-plugin-manager DSH: an explicit allowlist of loader entry fields.
  return [...(ctx.loader?.entries() ?? [])].filter(entry => !entry.options.group).map(entry => ({
    id: entry.id, name: entry.options.name, module: entry.options.name, description: '',
    enabled: !entry.disabled, active: !entry.disabled, readOnly: 'unmanaged',
  }));
}

function settings(ctx) {
  const views = ctx.get('settings')?.describe({ redactSecrets: true }) ?? [];
  return views.filter(view => SETTINGS[view.ns]).map(view => ({
    ns: view.ns,
    revision: view.revision,
    fields: Object.entries(SETTINGS[view.ns]).map(([key, type]) => ({
      key,
      type,
      value: scalar(view.value?.[key]),
      overridden: Boolean(view.user && Object.hasOwn(view.user, key)),
    })),
  }));
}

async function updateSetting(ctx, { ns, key, value, revision }) {
  const type = Object.hasOwn(SETTINGS, ns) && Object.hasOwn(SETTINGS[ns], key) ? SETTINGS[ns][key] : null;
  if (!type) throw new Error(`Setting ${ns}.${key} is not editable through Pockymoe`);
  if (value !== null && typeof value !== type) throw new Error(`Setting ${ns}.${key} expects a ${type}`);
  if (type === 'number' && value !== null && !Number.isFinite(value)) throw new Error(`Setting ${ns}.${key} expects a finite number`);
  if (typeof value === 'string' && value.trimStart().startsWith('!!')) throw new Error('YAML tags are not accepted');
  // DSH skips its conflict check only for an absent revision; always send one.
  if (!Number.isSafeInteger(revision)) throw new Error('A settings revision is required');
  const forms = ctx.get('settings');
  if (!forms) throw new Error('DSH settings are unavailable in this profile');
  backupProfile(ctx);
  const op = value === null ? { op: 'unset', path: [key] } : { op: 'set', path: [key], value };
  await forms.mutate(ns, [op], revision);
  return settings(ctx).find(view => view.ns === ns) ?? null;
}

// A profile edit that breaks startup must stay recoverable outside DSH.
function backupProfile(ctx) {
  const profile = ctx.get('profileContext');
  if (!profile?.dir) throw new Error('DSH profile location is unknown; refusing to change it');
  const root = join(profile.dir, '.remote-codex', 'backups');
  const target = join(root, new Date().toISOString().replace(/[:.]/g, '-'));
  mkdirSync(target, { recursive: true, mode: 0o700 });
  for (const file of [profile.patchPath, profile.installAnchor]) {
    if (file && existsSync(file)) copyFileSync(file, join(target, file.split(/[\\/]/).pop()));
  }
  for (const stale of readdirSync(root).sort().slice(0, -BACKUPS_KEPT)) {
    rmSync(join(root, stale), { recursive: true, force: true });
  }
}

function scalar(value) {
  return value === null || ['string', 'number', 'boolean'].includes(typeof value) ? value : null;
}

function dshVersion() {
  try {
    let directory = dirname(realpathSync(process.argv[1]));
    for (let depth = 0; depth < 4; depth += 1, directory = dirname(directory)) {
      try {
        const manifest = JSON.parse(readFileSync(join(directory, 'package.json'), 'utf8'));
        if (manifest.name === '@deepseek-ai/dsh') return manifest.version;
      } catch { /* no manifest at this level; keep walking toward the package root */ }
    }
  } catch { /* argv[1] is not a resolvable launcher path */ }
  return null;
}
