// Delegates on other devices, end to end (docs/cross-device-peer.zh.md §18): a real
// relay, three devices of one owner and one of another, all with the fake runtime.
// Usage: cargo build -p pockymoe && node scripts/remote-delegates-live.mjs [path/to/pockymoe]
// OLD_POCKYMOE=path/to/older/pockymoe also checks a device that was not updated yet.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { account, api, boot, device, lab, owner, rc, step, stop, until } from './peer-lab.mjs';

const SLOW = 'Please inspect this repository'; // The fake harness works on it for 25 s.
const presence = spec => api(spec.token, `${spec.prefix}/presence`);

async function project(spec) {
  const git = (...args) => execFileSync('git', ['-C', spec.workspace, '-c', 'user.name=t', '-c', 'user.email=t@example.test', ...args]);
  git('init', '-q');
  writeFileSync(join(spec.workspace, 'README.md'), 'lab\n');
  git('add', '.');
  git('commit', '-qm', 'init');
  const { id } = await owner(spec, '/api/workspaces', { label: spec.name, absPath: spec.workspace });
  return id;
}
async function thread(spec, workspaceId) {
  const created = await owner(spec, '/api/threads/start', { workspaceId, model: 'fake' });
  return created.thread?.id ?? created.id;
}
async function refused(spec, args, from, pattern) {
  const result = await rc(spec, args, { from, allowFailure: true });
  const text = result.stdout + result.stderr;
  assert(!result.ok, `${args.join(' ')} was accepted: ${text}`);
  assert.match(text, pattern);
  return text;
}

await lab(async () => {
  const token = await account('owner');
  const alpha = await device(token, 'alpha');
  const beta = await device(token, 'beta');
  const gamma = await device(token, 'gamma');
  const foreign = await device(await account('stranger'), 'foreign');
  const devices = [alpha, beta, gamma, foreign];
  await Promise.all(devices.map(boot));
  const [workspaceA, workspaceB, workspaceC, workspaceF] = await Promise.all(devices.map(project));
  const lead = await thread(alpha, workspaceA);
  const outsider = await thread(alpha, workspaceA);
  const as = (...args) => rc(alpha, args, { from: lead }).then(r => r.json);
  const create = (workspace, target, name, ...rest) => ['thread', 'create', '--device', target, '--workspace', workspace, '--provider', 'codex', '--name', name, ...rest];

  // The target must allow access; alpha never does, and still gets its delegates' answers.
  await refused(alpha, create(workspaceB, 'beta', 'worker'), lead, /peer_access_disabled/);
  assert.equal((await as('thread', 'tree')).threads.length, 1, 'a refused create leaves nothing');
  for (const spec of [beta, gamma, foreign]) await owner(spec, '/api/config/peer-access', { enabled: true }, 'PATCH');
  await refused(alpha, create(workspaceF, foreign.id, 'worker'), lead, /not.found|unknown device/i);
  step('access');

  // Created with its first task, found by name, waited for like a local one.
  const created = await as(...create(workspaceB, 'beta', 'worker', '--worktree', '--text', 'Say hi', '--subject', 'greet'));
  const worker = created.threadId;
  assert.equal(created.parentThreadId, lead);
  assert.equal(created.deviceId, beta.id);
  const waited = await as('thread', 'wait', 'worker', '--timeout', '20');
  assert.equal(waited.done, true);
  assert.equal(waited.threads[0].outcome.kind, 'completed');
  assert(waited.threads[0].lastTurn.closingMessage, 'the closing message comes along');
  assert.equal((await as('thread', 'status', 'worker')).threadId, worker);
  const self = (await rc(beta, ['thread', 'self'], { from: worker })).json;
  assert.equal(self.remoteParent.threadId, lead);
  const names = tree => tree.threads.map(t => t.name ?? '-');
  assert.deepEqual(names(await as('thread', 'tree')), ['-', 'worker']);
  assert.deepEqual(names((await rc(beta, ['thread', 'tree'], { from: worker })).json), ['-', 'worker']);
  step('create-wait', { worker });

  // Only its ancestors control it; nobody gains that by knowing its ID.
  for (const args of [['stop', '--reason', 'x'], ['close'], ['delete'], ['queue'], ['wait', '--timeout', '1']]) {
    await refused(alpha, ['thread', args[0], `beta/${worker}`, ...args.slice(1)], outsider, /forbidden/);
  }
  step('authority');

  // A question to the parent: answered, and with nobody answering.
  const asking = rc(beta, ['thread', 'ask', 'parent', '--subject', 'Which port?', '--text', '80 or 81?', '--timeout', '30'], { from: worker });
  const question = await until(async () => (await as('inbox')).messages.find(m => m.kind === 'question'), 15000, 'question');
  assert.equal(question.replyTo, `${beta.id}/${worker}`);
  await as('thread', 'send', 'worker', '--kind', 'result', '--in-reply-to', question.id, '--text', 'use 81');
  const answer = (await asking).json;
  assert.equal(answer.answered, true);
  assert.equal(answer.reply.text, 'use 81');
  const silent = (await rc(beta, ['thread', 'ask', 'parent', '--subject', 'Again?', '--text', 'yes?', '--timeout', '1'], { from: worker })).json;
  assert.equal(silent.answered, false);
  assert.equal(silent.timedOut, true);
  assert.match(silent.message, /explicit approval/);
  const late = await as('thread', 'send', 'worker', '--kind', 'result', '--in-reply-to', silent.questionId, '--text', 'late');
  assert.equal(late.lateReply, true);
  step('ask-parent');

  // Running work: corrected, queued behind, withdrawn, stopped; then closed and reopened.
  await as('thread', 'send', 'worker', '--kind', 'task', '--text', SLOW);
  await until(async () => (await as('thread', 'status', 'worker')).status === 'running', 15000, 'running');
  await refused(alpha, ['thread', 'close', 'worker'], lead, /running|busy|"failed"/);
  await as('thread', 'send', 'worker', '--kind', 'task', '--after-turn', '--text', 'later');
  const queue = await as('thread', 'queue', 'worker');
  assert.match(JSON.stringify(queue), /later/);
  const stopped = await as('thread', 'stop', 'worker', '--clear-queue', '--reason', 'wrong branch');
  assert.equal(stopped.threadId, worker);
  const after = await as('thread', 'wait', 'worker', '--timeout', '15');
  assert.equal(after.threads[0].outcome.kind, 'interrupted');
  assert.doesNotMatch(JSON.stringify(await as('thread', 'queue', 'worker')), /later/);
  step('control');

  // A lineage over three devices has one root, one set of names and one depth limit.
  const grand = (await rc(beta, create(workspaceC, 'gamma', 'helper', '--title', 'Check the citations'), { from: worker })).json;
  assert.deepEqual(names(await as('thread', 'tree')), ['-', 'worker', 'helper']);
  assert.deepEqual(names(await as('thread', 'list', '--children')), ['worker']);
  const workers = (await rc(beta, ['thread', 'list', '--children'], { from: worker })).json;
  assert.deepEqual(names(workers), ['helper']);
  assert.equal(workers.threads[0].title, 'Check the citations');
  assert.equal(workers.threads[0].threadId, grand.threadId);
  await refused(beta, create(workspaceC, 'gamma', 'worker'), worker, /already named/);
  const deepest = (await rc(gamma, ['thread', 'create', '--workspace', workspaceC, '--provider', 'codex', '--name', 'leaf'], { from: grand.threadId })).json;
  await refused(gamma, ['thread', 'create', '--workspace', workspaceC, '--provider', 'codex', '--name', 'below'], deepest.threadId, /nesting is limited/);
  assert.deepEqual(names(await as('thread', 'tree')), ['-', 'worker', 'helper', 'leaf']);
  await as('thread', 'send', 'helper', '--kind', 'task', '--text', 'Say hi');
  assert.equal((await as('thread', 'wait', 'helper', '--timeout', '20')).done, true);
  for (const name of ['leaf', 'helper']) assert.equal((await as('thread', 'close', name)).closed.length, 1, name);
  step('three-devices');

  // The device goes away in the middle of work. The wait says so, nothing is
  // replayed, the wake stays, and the relation outlives a restart of both ends.
  await as('thread', 'send', 'worker', '--kind', 'task', '--text', SLOW);
  await until(async () => (await as('thread', 'status', 'worker')).status === 'running', 15000, 'running');
  const wake = await as('thread', 'wait', 'worker', '--wake');
  assert(wake.wakeId);
  await stop('beta');
  await until(async () => !(await presence(beta)).connected, 15000, 'beta offline');
  await refused(alpha, ['thread', 'stop', 'worker', '--reason', 'x'], lead, /offline/);
  await refused(alpha, create(workspaceB, 'beta', 'second'), lead, /offline, so nothing was created/);
  const unknown = await as('thread', 'wait', 'worker', '--timeout', '2');
  assert.equal(unknown.done, false);
  assert.equal(unknown.threads[0].state, 'unverified');
  assert(unknown.threads[0].lastConfirmedAt, 'when it was last confirmed');
  const offline = (await as('thread', 'list', '--children')).threads[0];
  assert.equal(offline.threadId, worker);
  assert(offline.title, 'an offline child still has a title');
  assert.equal(offline.state, 'unverified');
  await stop('alpha');
  await Promise.all([boot(alpha), boot(beta)]);
  const back = await as('thread', 'wait', 'worker', '--timeout', '30');
  assert.equal(back.done, true);
  assert.notEqual(back.threads[0].outcome.kind, 'completed', 'work a restart ended is not a success');
  await until(async () => (await as('thread', 'wakes')).pendingWakes.length === 0, 20000, 'the wake fires after recovery');
  assert.deepEqual(names(await as('thread', 'tree')), ['-', 'worker']);
  step('offline-recovery');

  // Closing frees the name; a closed delegate gets new work by its ID and is open again.
  await as('thread', 'close', 'worker', '--remove-worktree');
  assert.deepEqual(names(await as('thread', 'tree')), ['-']);
  assert.equal((await as('thread', 'list', '--children')).total, 0);
  assert.deepEqual(names(await as('thread', 'list', '--children', '--all')), ['worker']);
  await refused(alpha, ['thread', 'status', 'worker'], lead, /no open thread named/);
  await as('thread', 'send', `beta/${worker}`, '--kind', 'task', '--text', SLOW);
  await until(async () => (await as('thread', 'status', 'worker')).status === 'running', 15000, 'running again');
  await as('thread', 'stop', 'worker', '--reason', 'done with it');
  await as('thread', 'wait', 'worker', '--timeout', '15');
  // Deleting takes the parent's own credential, here as for a local delegate.
  await refused(alpha, ['thread', 'delete', 'worker'], lead, /managed thread credential/);
  await as('thread', 'close', 'worker');
  step('close-reopen');

  if (process.env.OLD_POCKYMOE) {
    const old = await device(token, 'old');
    old.program = process.env.OLD_POCKYMOE;
    await boot(old);
    const workspace = await project(old);
    await owner(old, '/api/config/peer-access', { enabled: true }, 'PATCH');
    await refused(alpha, create(workspace, 'old', 'vintage'), lead, /[Uu]pdate/);
    assert.equal((await rc(old, ['thread', 'list', '--all'])).json.threads.length, 0, 'no thread without a parent');
    assert.deepEqual(names(await as('thread', 'tree')), ['-']);
    // What it always could do still works, in both directions.
    const plain = await thread(old, workspace);
    assert.equal((await as('thread', 'send', `old/${plain}`, '--text', 'hello')).delivery, 'inbox');
    await rc(old, ['thread', 'send', `alpha/${lead}`, '--text', 'hi back'], { from: plain });
    step('older-device');
  }
});
