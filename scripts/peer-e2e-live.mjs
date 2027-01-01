// Cross-device peer acceptance (docs/cross-device-peer.zh.md §15): a relay and two
// fake-runtime supervisors owned by one user, plus a third device of another user.
// Real binaries, loopback ports and a temporary HOME.
// Usage: cargo build -p pockymoe && node scripts/peer-e2e-live.mjs [path/to/pockymoe]
import assert from 'node:assert/strict';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { account, api, binary, boot, device, lab, owner, rc, root, step, stop, until } from './peer-lab.mjs';

const sha256 = data => createHash('sha256').update(data).digest('hex');

// Run a fixed scenario inside a fake harness. Use its thread credential, never
// the owner config, for delegated operations. No credentials leave that process.
async function exerciseDelegation(alpha, betaWorkspace, workspaceId, threadId, driver) {
  const report = join(root, 'delegation.json');
  const config = { binary, threadId, betaWorkspace, workspaceId, report };
  writeFileSync(driver, '#!/usr/bin/env node\n(' + delegationScenario.toString() + ')(' + JSON.stringify(config) + ');\n', { mode: 0o700 });
  await owner(alpha, '/api/config/peer-access', { enabled: true }, 'PATCH');
  await owner(alpha, `/api/threads/${threadId}/prompt`, { prompt: 'Exercise peer delegation', clientRequestId: randomUUID() });
  const done = await until(() => existsSync(report) && JSON.parse(readFileSync(report, 'utf8')), 230000, 'delegation driver');
  assert.equal(done.ok, true, JSON.stringify(done));
  step('delegation', { checks: done.checks });
}

async function delegationScenario({ binary, threadId, betaWorkspace, workspaceId, report }) {
  const me = process.env.POCKYMOE_THREAD_ID;
  const { spawnSync } = await import('node:child_process');
  const { writeFileSync, renameSync, existsSync } = await import('node:fs');
  const { default: assert } = await import('node:assert/strict');
  if (me !== threadId) {
    // A designated child asks a real question from inside the harness.
    if (existsSync(report + '.' + me)) {
      const reply = spawnSync(binary, ['thread', 'ask', 'parent', 'Which region?', '--timeout', '15'], { encoding: 'utf8', timeout: 25000 });
      const answered = reply.status === 0 && JSON.parse(reply.stdout).answered === true && reply.stdout.includes('Europe');
      writeFileSync(report + '.' + me + '.done', JSON.stringify({ answered }));
    }
    return;
  }
  let checks = 0;
  const results = {};
  try {
    function run(argv, input, expectError = false) {
      checks++;
      const { status, stdout, stderr } = spawnSync(binary, argv, { input, encoding: 'utf8', timeout: 55000 });
      assert.notEqual(status, null, 'CLI timed out');
      if ((status !== 0) !== expectError) throw new Error(`${argv.slice(0, 2).join(' ')} status ${status} ${(stderr || stdout).slice(-330)}`);
      return stdout.trim() ? JSON.parse(stdout) : null;
    }
    const self = run(['thread', 'status']);
    assert.equal(self.threadId ?? self.id, threadId);
    // Use the same CLI and Supervisor that supply instructions to the agent.
    const skill = spawnSync(binary, ['skill'], { encoding: 'utf8', timeout: 10000 });
    assert.equal(skill.status, 0);
    assert(skill.stdout.includes('pockymoe thread create --agent codex "TASK"'));
    assert(skill.stdout.includes('thread list --children'));
    const models = run(['thread', 'capabilities', '--agent', 'codex', '--view', 'models']);
    const catalog = run(['model', 'list', '--agent', 'codex']);
    const choices = catalog.sources.flatMap(s => s.models).flatMap(m => m.selectableBy)
      .filter(o => o.agent === 'codex').map(o => o.selectionId);
    assert(choices.includes('ios-e2e-stream'));
    assert.deepEqual(new Set(choices), new Set(models.filter(m => !m.hidden).map(m => m.model)));
    const helper = run(['thread', 'create', '--agent', 'codex', 'Check a citation']);
    const entry = run(['thread', 'list', '--children']).threads.find(t => t.threadId === helper.threadId);
    assert(entry?.title, 'an unnamed Codex child needs a title');
    assert(!run(['thread', 'wait', helper.threadId, '--timeout', '15']).timedOut);
    run(['thread', 'close', helper.threadId]);
    assert(!run(['thread', 'list', '--children']).threads.some(t => t.threadId === helper.threadId));
    assert(run(['thread', 'list', '--children', '--all']).threads.some(t => t.threadId === helper.threadId));
    // Exercise the management grant with a synthetic key and no model calls.
    const secret = (await import('node:crypto')).randomBytes(20).toString('hex');
    const createGateway = ['model', 'create', '--name', 'Paper', '--protocol', 'openai_chat', '--base-url', 'https://example.invalid/v1', '--model', 'fixture', '--api-key-stdin'];
    run(['model', 'allow', '--manage'], undefined, true);
    run(createGateway, secret);
    run(['model', 'allow', 'Paper']);
    run(['model', 'sync', 'Paper', '--to-device', 'beta'], undefined, true);
    const remoteCatalog = run(['model', 'list', '--device', 'beta']);
    assert(Array.isArray(remoteCatalog.sources));
    assert(!JSON.stringify(remoteCatalog).includes(secret), 'source data exposed the key');
    run(['model', 'deny', 'Paper']);
    run(['model', 'delete', 'Paper']);
    // Check that the template and prompt survive a patch and sync.
    const tpl = (...args) => run(['thread', 'template', ...args]);
    tpl('create', '研究者', '--agent', 'codex', '--model', 'ios-e2e-stream', '--prompt', 'Check citations');
    tpl('update', '研究者', '--description', 'Check sources');
    for (let i = 0; i < 2; ++i) tpl('sync', '研究者', '--device', 'beta');
    const local = tpl('list').templates;
    assert.equal(local.length, 2);
    assert.equal(local.find(t => t.name === '研究者').prompt, 'Check citations');
    assert.equal(local.find(t => t.name === '研究者（beta）').prompt, 'Compare sources');
    for (const remote of [false, true]) {
      const where = remote ? ['--device', 'beta', '--workspace', betaWorkspace] : ['--workspace', workspaceId];
      const name = remote ? 'remote-child' : 'local-child';
      const create = ['thread', 'create', ...where, '--template', '研究者'];
      const title = `Review evidence (${name})`;
      const child = run([...create, '--name', name, '--title', title]);
      const mine = run(['thread', 'list', '--children']);
      assert(mine.threads.some(t => t.threadId === child.threadId && t.title === title && t.name === name), 'missing child title ' + name);
      assert(child.threadId);
      const status = run(['thread', 'status', name]);
      assert.equal(status.threadId ?? status.id, child.threadId);
      assert.equal(run(['thread', 'send', name, 'information']).delivery, 'inbox');
      const signal = report + '.' + child.threadId;
      writeFileSync(signal, 'ask');
      run(['thread', 'send', name, '--task', 'run this job']);
      const blocked = run(['thread', 'wait', name, '--timeout', '12']);
      const q = blocked.questions?.find(item => item.threadId === child.threadId);
      assert(q?.id && blocked.blocked, 'parent wait needs an actionable question from ' + name);
      assert(q.answerCommand.includes('--in-reply-to ' + q.id));
      if (remote) assert(q.answerCommand.includes('/' + child.threadId));
      run(['thread', 'send', name, '--in-reply-to', q.id, 'Europe']);
      const { readFileSync } = await import('node:fs');
      for (let i = 0; i < 200 && !existsSync(signal + '.done'); i++) await new Promise(resolve => setTimeout(resolve, 100));
      assert(JSON.parse(readFileSync(signal + '.done', 'utf8')).answered, 'missing answer in ' + name);
      run(['thread', 'stop', name, '--reason', 'Question was delivered']);
      const wait = run(['thread', 'wait', name, '--timeout', '45']);
      assert.equal(wait.threads[0].threadId ?? wait.threads[0].id, child.threadId);
      assert(!wait.timedOut);
      run(['thread', 'close', name]);

      const tasks = [...create, '--tasks-file', '-', '--request-id', `team-${name}`];
      const input = JSON.stringify([1,2,3,4,5].map(n => ({ name: `${name}-${n}`, task: n === 2 ? '' : `job ${n}` })));
      const members = run(tasks, input, true).members;
      assert.equal(members.length, 5);
      assert.equal(members.filter(m => m.threadId).length, 4);
      assert.deepEqual(run(tasks, input, true).members.map(m => m.threadId), members.map(m => m.threadId));
      run(tasks, '[{"task":"conflicting input"}]', true);
      const aliases = members.filter(m => m.threadId).map(m => m.name);
      const joined = run(['thread', 'wait', ...aliases, '--timeout', '45']);
      assert.equal(joined.threads.length, 4);
      assert(!joined.timedOut);
      for (const alias of aliases) run(['thread', 'delete', alias]);
    }
    // Two teams in the same tree must never receive the same aliases.
    const team = ['thread', 'create', '--template', '研究者', '--count', '5'];
    const here = run(team).members;
    const there = run([...team, '--device', 'beta', '--workspace', betaWorkspace]).members;
    const both = [...here, ...there];
    assert.equal(here.length, 5);
    assert.equal(there.length, 5);
    assert.equal(new Set(both.map(m => m.name)).size, 10);
    const listed = run(['thread', 'list', '--children']);
    for (const member of both) {
      const row = listed.threads.find(t => t.threadId === member.threadId);
      assert(row?.title && row.name === member.name, 'each idle member needs a title and name');
    }
    const closed = run(['thread', 'close', ...both.map(m => m.name)]);
    assert.equal(closed.closed.length, 10);
    results.ok = true;
  } catch (err) {
    results.error = String(err.message).slice(0, 360);
  }
  writeFileSync(report + '.part', JSON.stringify({ checks, ...results }));
  renameSync(report + '.part', report);
}

await lab(async () => {
  const ownerToken = await account('owner');
  const otherToken = await account('stranger');
  const alpha = await device(ownerToken, 'alpha');
  const beta = await device(ownerToken, 'beta');
  const gamma = await device(otherToken, 'gamma');
  const driver = join(root, 'agent.cjs');
  writeFileSync(driver, '#!/bin/sh\nexit 0\n', { mode: 0o700 });
  alpha.env.POCKYMOE_E2E_FAKE_CLI_DRIVER = driver;
  beta.env.POCKYMOE_E2E_FAKE_CLI_DRIVER = driver;
  for (const spec of [alpha, beta, gamma]) await boot(spec);
  step('booted', { alpha: alpha.id, beta: beta.id, gamma: gamma.id });

  const workspaceA = await owner(alpha, '/api/workspaces', { label: 'alpha', absPath: alpha.workspace });
  const workspaceB = await owner(beta, '/api/workspaces', { label: 'beta', absPath: beta.workspace });
  const threadId = created => created.thread?.id ?? created.id;
  const caller = threadId(await owner(alpha, '/api/threads/start', { workspaceId: workspaceA.id, model: 'fake' }));
  const target = threadId(await owner(beta, '/api/threads/start', { workspaceId: workspaceB.id, model: 'fake' }));

  // Directory and identity.
  const info = (await rc(alpha, ['thread', 'self'], { from: caller })).json;
  assert(info, 'thread self returns JSON');
  const devices = (await rc(alpha, ['device', 'list'])).json;
  const rows = devices.devices ?? devices;
  assert(rows.some(d => d.deviceId === alpha.id && d.self), 'directory marks this device');
  assert(rows.some(d => d.deviceId === beta.id && d.online), 'directory lists the other device online');
  assert(!rows.some(d => d.deviceId === gamma.id), 'directory never lists another owner');
  step('directory', { devices: rows.length });

  // Only the target opts in. Alpha keeps peer access off until the delegation checks, so
  // beta's replies and completion notifications below come in as answers.
  const offTarget = await rc(alpha, ['thread', 'list', '--device', 'beta'], { allowFailure: true });
  assert(!offTarget.ok && /peer_access_disabled|disabled/i.test(offTarget.stderr + offTarget.stdout), 'target opt-in required');
  await owner(beta, '/api/config/peer-access', { enabled: true }, 'PATCH');
  const unsolicited = await rc(beta, ['thread', 'list', '--device', 'alpha'], { allowFailure: true });
  assert(!unsolicited.ok && /peer_access_disabled|disabled/i.test(unsolicited.stderr + unsolicited.stdout), 'caller with access off takes only answers');
  const listed = (await rc(alpha, ['thread', 'list', '--device', 'beta'])).json;
  assert(JSON.stringify(listed).includes(target), 'remote list shows the target thread');
  step('opt-in');

  // Another owner's device is indistinguishable from a missing one.
  const stranger = await rc(alpha, ['thread', 'list', '--device', gamma.id], { allowFailure: true });
  assert(!stranger.ok && /not.found|unknown device|device_not_found/i.test(stranger.stderr + stranger.stdout), 'other owner is not reachable');
  step('owner-boundary');

  // Status, passive mail with remote attribution, and URL addressing.
  const status = (await rc(alpha, ['thread', 'status', `beta/${target}`])).json;
  assert.equal(status.threadId ?? status.id, target);
  const mail = (await rc(alpha, ['thread', 'send', `beta/${target}`, '--text', 'hello from alpha', '--subject', 'greeting'], { from: caller })).json;
  assert.equal(mail.delivery, 'inbox');
  const inboxB = (await rc(beta, ['inbox', '--thread', target])).json;
  const greeting = inboxB.messages.find(m => m.subject === 'greeting');
  assert(greeting && greeting.fromDeviceId === alpha.id && greeting.replyTo === `${alpha.id}/${caller}`, 'remote sender recorded');
  const viaUrl = (await rc(alpha, ['thread', 'status', `https://example.test/devices/${beta.id}/threads/${target}`])).json;
  assert.equal(viaUrl.threadId ?? viaUrl.id, target);
  const selfUrl = (await rc(alpha, ['thread', 'status', `https://example.test/devices/${alpha.id}/threads/${caller}`])).json;
  assert.equal(selfUrl.threadId ?? selfUrl.id, caller, 'a URL for this device stays local');
  step('mail');
  // The receiver answers through the address its mail carried.
  await rc(beta, ['thread', 'send', greeting.replyTo, '--text', 'reply from beta', '--subject', 'reply', '--in-reply-to', greeting.id], { from: target });
  const reply = (await rc(alpha, ['inbox', '--thread', caller])).json.messages.find(m => m.subject === 'reply');
  assert(reply && reply.fromDeviceId === beta.id && reply.inReplyTo === greeting.id, 'reply routed back with attribution');
  step('reply');

  // Execution with a completion notification delivered back to the caller's inbox.
  await rc(alpha, ['thread', 'send', `beta/${target}`, '--delivery', 'queue', '--kind', 'task', '--notify-on-complete', '--text', 'run the remote task'], { from: caller });
  const result = await until(async () => {
    const inbox = (await rc(alpha, ['inbox', '--thread', caller])).json;
    return inbox.messages.find(m => m.kind === 'result' && m.fromDeviceId === beta.id);
  }, 60000, 'remote completion notification');
  const transcript = (await rc(alpha, ['transcript', `beta/${target}`])).json;
  assert(JSON.stringify(transcript).includes('run the remote task'), 'remote transcript shows the prompt');
  step('notify-on-complete', { message: result.id });

  // Remote creation.
  const createdRemote = (await rc(alpha, ['thread', 'create', '--device', 'beta', '--workspace', workspaceB.id, '--provider', 'codex', '--title', 'remote helper', '--text', 'start remotely'], { from: caller })).json;
  assert(createdRemote.threadId, 'remote create returns the new thread');
  step('remote-create', { thread: createdRemote.threadId });

  // Attachments: text, a directory, and a binary larger than one 16 MiB frame.
  const files = join(root, 'outgoing');
  mkdirSync(join(files, 'docs'), { recursive: true });
  writeFileSync(join(files, 'notes.md'), '# notes\n');
  writeFileSync(join(files, 'docs', 'a.txt'), 'a\n');
  const big = randomBytes(20 * 1024 * 1024);
  writeFileSync(join(files, 'big.bin'), big);
  const sent = (await rc(alpha, ['thread', 'send', `beta/${target}`, '--text', 'files attached', '--subject', 'files',
    '--attach', join(files, 'notes.md'), '--attach', join(files, 'docs'), '--attach', join(files, 'big.bin')], { from: caller })).json;
  const attachments = sent.attachments ?? [];
  assert.equal(attachments.length, 3, 'three attachments committed');
  const bigCopy = attachments.find(a => a.name === 'big.bin');
  assert(bigCopy && bigCopy.sha256 === sha256(big) && existsSync(bigCopy.path), 'big attachment verified on the target');
  assert.equal(sha256(readFileSync(bigCopy.path)), sha256(big));
  assert(attachments.some(a => a.name.endsWith('.zip')), 'directory travels as a zip');
  step('attachments', { names: attachments.map(a => a.name) });

  // Read-only pull from the remote workspace.
  writeFileSync(join(beta.workspace, 'report.txt'), 'remote report\n');
  // Exercise the retained peer file transport, independently of the retired CLI.
  const peerFile = async (operation, args) => {
    const { url, token } = JSON.parse(readFileSync(alpha.cli, 'utf8'));
    assert.equal(new URL(url).hostname, '127.0.0.1');
    return fetch(`${url}/api/cli`, {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(30000),
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: JSON.stringify({ operation, deviceId: 'beta', workspaceId: workspaceB.id, ...args }),
    });
  };
  const listing = await peerFile('fsList', { path: '.' });
  assert(listing.ok && (await listing.text()).includes('report.txt'), 'remote listing');
  const out = join(root, 'pulled.txt');
  assert((await peerFile('fsGet', { path: 'report.txt', out })).ok);
  assert.equal(readFileSync(out, 'utf8'), 'remote report\n');
  const escape = await peerFile('fsGet', { path: '../alpha.sqlite', out: join(root, 'x') });
  assert(!escape.ok, 'workspace confinement');
  step('fs');

  // Offline target: inbox mail waits in the caller's outbox and is delivered later.
  await stop('beta');
  await until(async () => !(await api(beta.token, `${beta.prefix}/presence`)).connected, 15000, 'beta offline');
  const queued = (await rc(alpha, ['thread', 'send', `beta/${target}`, '--text', 'sent while offline', '--subject', 'offline'], { from: caller })).json;
  assert.equal(queued.delivery, 'outboxed');
  assert((await rc(alpha, ['outbox'])).stdout.includes(queued.outboxId), 'outbox lists the pending message');
  await boot(beta);
  await until(async () => {
    const inbox = (await rc(beta, ['inbox', '--thread', target])).json;
    return inbox.messages.some(m => m.subject === 'offline');
  }, 45000, 'outbox delivery after reconnect');
  step('outbox');

  // A browser-style upload above one default WebSocket frame no longer drops the tunnel.
  const before = (await owner(beta, '/healthz')).processId;
  const form = new FormData();
  form.append('file', new Blob([randomBytes(20 * 1024 * 1024)]), 'large.bin');
  await owner(beta, `/api/workspaces/${workspaceB.id}/files/upload`, form);
  assert((await api(beta.token, `${beta.prefix}/presence`)).connected, 'tunnel survived');
  assert.equal((await owner(beta, '/healthz')).processId, before);
  step('large-upload');
  // Template scenario. Both devices already have an independent copy.
  for (const spec of [alpha, beta]) await rc(spec, ['model', 'allow', '--manage']);
  await rc(beta, ['thread', 'template', 'create', '研究者', '--agent', 'codex', '--model', 'ios-e2e-stream', '--prompt', 'Compare sources']);
  await exerciseDelegation(alpha, workspaceB.id, workspaceA.id, caller, driver);
});
