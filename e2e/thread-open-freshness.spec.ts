import { expect, test, type Page, type Request, type Response } from '@playwright/test';
import { spawn } from 'node:child_process';
import { browserRequest, fixture, ok, type Device } from './helpers/account-key-fixture';

interface RequestRecord {
  method: string;
  path: string;
  startMs: number;
  endMs?: number;
  durationMs?: number;
  status?: number;
  responseBytes?: number;
}

function runDeviceSql(dbPath: string, script: string, params: Record<string, unknown> = {}) {
  return new Promise<void>((done, fail) => {
    let stderr = '';
    const child = spawn(
      'python3',
      [
        '-c',
        'import json,sqlite3,sys,datetime,uuid,hashlib\n' +
          'p=json.load(sys.stdin)\n' +
          'c=sqlite3.connect(p["db"],timeout=15)\n' +
          'c.execute("PRAGMA busy_timeout=15000")\n' +
          'c.create_function("search_body", 3, lambda text, kind, source: text if kind in ("userMessage", "agentMessage") else None)\n' +
          'c.create_function("search_fold", 1, lambda text: text.lower() if isinstance(text, str) else "")\n' +
          script +
          '\nc.commit()\nc.close()\n',
      ],
      { stdio: ['pipe', 'pipe', 'pipe'] },
    );
    child.stdin.end(JSON.stringify({ db: dbPath, ...params }));
    child.stderr.on('data', (d) => {
      stderr += String(d);
    });
    child.once('error', fail);
    child.once('exit', (code) => {
      if (code !== 0) fail(new Error(`SQLite seed failed (${code}): ${stderr}`));
      else done();
    });
  });
}

class RelayTimelineRecorder {
  private t0 = 0;
  private inFlight = new Map<Request, RequestRecord>();
  requests: RequestRecord[] = [];
  private reqHandler: (req: Request) => void;
  private resHandler: (res: Response) => void;

  constructor(private page: Page) {
    this.reqHandler = (req: Request) => {
      const url = req.url();
      if (!url.includes('/relay/devices/')) return;
      const u = new URL(url);
      const rec: RequestRecord = {
        method: req.method(),
        path: u.pathname.replace(/^\/relay\/devices\/[^/]+/, '') + u.search,
        startMs: Math.round(Date.now() - this.t0),
      };
      this.inFlight.set(req, rec);
      this.requests.push(rec);
    };
    this.resHandler = async (res: Response) => {
      const rec = this.inFlight.get(res.request());
      if (!rec) return;
      rec.status = res.status();
      try {
        rec.responseBytes = (await res.body()).byteLength;
      } catch {
        const len = res.headers()['content-length'];
        if (len) rec.responseBytes = Number(len);
      }
      rec.endMs = Math.round(Date.now() - this.t0);
      rec.durationMs = rec.endMs - rec.startMs;
    };
    this.page.on('request', this.reqHandler);
    this.page.on('response', this.resHandler);
  }

  reset() {
    this.t0 = Date.now();
    this.inFlight.clear();
    this.requests = [];
  }

  dispose() {
    this.page.off('request', this.reqHandler);
    this.page.off('response', this.resHandler);
  }
}

async function observeOpenTimeline(
  page: Page,
  options: { cachedMarker: string; newestMarker: string; timeoutMs?: number },
) {
  return page.evaluate(
    async ({ cachedMarker, newestMarker, timeoutMs }) => {
      const t0 = performance.now();
      let cachedMarkerSeenMs: number | null = null;
      let staleQuietLabelSeen: string | null = null;
      let refreshingIndicatorSeen = false;
      let newestMarkerSeenMs: number | null = null;

      const scan = () => {
        const elapsed = Math.round(performance.now() - t0);
        const text = document.body.innerText || '';
        if (cachedMarkerSeenMs === null && text.includes(cachedMarker)) {
          cachedMarkerSeenMs = elapsed;
        }
        if (staleQuietLabelSeen === null) {
          const quietEl = document.querySelector('.thread-progress-quiet');
          if (quietEl?.textContent?.trim()) {
            staleQuietLabelSeen = quietEl.textContent.trim();
          }
        }
        if (document.querySelector('[data-testid="thread-refreshing-indicator"]')) {
          refreshingIndicatorSeen = true;
        }
        if (newestMarkerSeenMs === null && text.includes(newestMarker)) {
          newestMarkerSeenMs = elapsed;
          return true;
        }
        return false;
      };

      if (scan()) {
        return { cachedMarkerSeenMs, staleQuietLabelSeen, refreshingIndicatorSeen, newestMarkerSeenMs };
      }

      return new Promise<{
        cachedMarkerSeenMs: number | null;
        staleQuietLabelSeen: string | null;
        refreshingIndicatorSeen: boolean;
        newestMarkerSeenMs: number | null;
      }>((resolve) => {
        let settled = false;
        const finish = () => {
          if (settled) return;
          settled = true;
          observer.disconnect();
          clearInterval(poll);
          clearTimeout(timer);
          resolve({ cachedMarkerSeenMs, staleQuietLabelSeen, refreshingIndicatorSeen, newestMarkerSeenMs });
        };
        const observer = new MutationObserver(() => {
          if (scan()) finish();
        });
        observer.observe(document.body, { childList: true, subtree: true, characterData: true });
        const poll = setInterval(() => {
          if (scan()) finish();
        }, 20);
        const timer = setTimeout(() => {
          scan();
          finish();
        }, timeoutMs);
      });
    },
    { ...options, timeoutMs: options.timeoutMs ?? 15_000 },
  );
}

test('switching threads over relay stays fresh without resume blocking, stall lies, or refresh livelock', async ({
  browser,
}, info) => {
  test.setTimeout(180_000);
  const f = await fixture(browser, info);
  const supervisorPort = String(
    process.env.E2E_SUPERVISOR_PORT ?? Number(process.env.E2E_API_PORT ?? 19991) + 1,
  );

  try {
    const owner = await f.account('threadopenfresh');
    const device: Device = await f.device(owner, 1, {
      PORT: supervisorPort,
      POCKYMOE_RELAY_SUPERVISOR_PORT: supervisorPort,
    });

    const workspaceId = ok(
      await f.api(`${device.api}/threads/${device.thread}?view=summary&limit=1`, 'GET', undefined, owner.cookie),
      'read initial thread',
    ).thread.workspaceId;

    const createThread = async (title: string) => {
      const res = ok(
        await f.api(`${device.api}/threads/start`, 'POST', { workspaceId, model: 'ios-e2e-stream', title }, owner.cookie),
        `create ${title}`,
      );
      return (res.thread?.id ?? res.id) as string;
    };

    const threadA = await createThread('Long Running Thread A');
    const threadB = await createThread('Released Thread B');
    const threadB2 = await createThread('Released Thread B2');
    const threadC = await createThread('Neutral Thread C');

    await runDeviceSql(
      device.db,
      `
now = datetime.datetime.now(datetime.timezone.utc)
def varied(seed, chunks=24):
    return " ".join(hashlib.sha256(f"{seed}:{j}".encode()).hexdigest()[:16] for j in range(chunks))

def seed_turns(thread_id, count, prefix, offset_min):
    for i in range(1, count + 1):
        tid = f"{prefix}-turn-{i}"
        t_start = (now - datetime.timedelta(minutes=offset_min + (count - i) * 2)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
        t_end = (now - datetime.timedelta(minutes=offset_min + (count - i) * 2) + datetime.timedelta(seconds=45)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
        c.execute(
            "INSERT INTO thread_turns(id,thread_id,status,model,display_prompt,started_at,completed_at,ordinal) VALUES(?,?,'completed','ios-e2e-stream',?,?,?,?)",
            (tid, thread_id, f"Prompt {i}", t_start, t_end, i),
        )
        u = json.dumps({"id": f"{tid}:user", "kind": "userMessage", "text": f"Prompt {i} on {prefix}", "createdAt": t_start})
        cmd = json.dumps({"id": f"{tid}:cmd", "kind": "commandExecution", "text": f"cargo test step_{i}", "status": "completed", "detailText": varied(f"{prefix}:{i}:cmd", 20), "createdAt": t_start})
        a = json.dumps({"id": f"{tid}:assistant", "kind": "agentMessage", "text": f"Completed step {i} on {prefix}. " + varied(f"{prefix}:{i}:ans", 10), "status": "completed", "createdAt": t_end})
        for iid, raw, ts in [(f"{tid}:user", u, t_start), (f"{tid}:cmd", cmd, t_start), (f"{tid}:assistant", a, t_end)]:
            c.execute(
                "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)",
                (str(uuid.uuid4()), thread_id, tid, iid, raw, ts, ts),
            )
    c.execute("UPDATE threads SET updated_at=? WHERE id=?", ((now - datetime.timedelta(minutes=offset_min)).strftime("%Y-%m-%dT%H:%M:%S.000Z"), thread_id))

seed_turns(p["threadA"], 260, "A", 40)
seed_turns(p["threadB"], 200, "B", 35)
seed_turns(p["threadB2"], 20, "B2", 35)
c.execute("UPDATE threads SET source='local_provider_import' WHERE id IN (?,?)", (p["threadB"], p["threadB2"]))
b_ts = (now - datetime.timedelta(minutes=34)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
c.execute(
    "UPDATE thread_history_items SET item_json=? WHERE thread_id=? AND turn_id='B-turn-200' AND item_id='B-turn-200:assistant'",
    (json.dumps({"id": "B-turn-200:assistant", "kind": "agentMessage", "text": "B-OLD-CACHED-REPLY", "status": "completed", "createdAt": b_ts}), p["threadB"]),
)
`,
      { threadA, threadB, threadB2 },
    );

    const startedA = ok(
      await f.api(`${device.api}/e2e/events`, 'POST', { type: 'start', threadId: threadA }, owner.cookie),
      'start controlled turn on A',
    );
    const activeTurnA = startedA.turnId as string;

    await runDeviceSql(
      device.db,
      `
now = datetime.datetime.now(datetime.timezone.utc)
def varied(seed, chunks):
    return " ".join(hashlib.sha256(f"{seed}:{j}".encode()).hexdigest()[:16] for j in range(chunks))

t_start = (now - datetime.timedelta(minutes=35)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
t_last_old = (now - datetime.timedelta(minutes=32)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
c.execute("UPDATE thread_turns SET started_at=? WHERE thread_id=? AND id=?", (t_start, p["threadA"], p["turnId"]))
c.execute("UPDATE thread_history_items SET created_at=?, updated_at=? WHERE thread_id=? AND turn_id=?", (t_start, t_start, p["threadA"], p["turnId"]))
row = c.execute("SELECT item_id, item_json FROM thread_history_items WHERE thread_id=? AND turn_id=?", (p["threadA"], p["turnId"])).fetchone()
if row:
    obj = json.loads(row[1])
    obj["createdAt"] = t_start
    c.execute("UPDATE thread_history_items SET item_json=? WHERE thread_id=? AND turn_id=? AND item_id=?", (json.dumps(obj), p["threadA"], p["turnId"], row[0]))

for i in range(1, 201):
    ts = (now - datetime.timedelta(minutes=35) + datetime.timedelta(seconds=i * 0.9)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    if i % 5 == 0:
        iid = f"a-old-msg-{i}"
        body = f"Old narration paragraph {i}: " + varied(f"oldmsg:{i}", 60)
        if i == 5:
            body = "A-EARLIER-TURN-ITEM-MARKER: earliest narration inside the running turn."
        if i == 200:
            body = "A-OLD-CACHED-MARKER: last cached output 32 minutes ago."
            ts = t_last_old
        raw = json.dumps({"id": iid, "kind": "agentMessage", "text": body, "status": "completed", "responsePhase": "commentary", "createdAt": ts})
    else:
        iid = f"a-old-cmd-{i}"
        raw = json.dumps({
            "id": iid,
            "kind": "commandExecution",
            "text": f"cargo check --package crate_{i} --test suite_{i}",
            "status": "completed",
            "detailText": varied(f"oldcmd:{i}", 120),
            "createdAt": ts,
        })
    c.execute(
        "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)",
        (str(uuid.uuid4()), p["threadA"], p["turnId"], iid, raw, ts, ts),
    )
c.execute("UPDATE threads SET updated_at=? WHERE id=?", (t_last_old, p["threadA"]))
`,
      { threadA, turnId: activeTurnA },
    );

    ok(await f.api(`${device.api}/threads/${threadB}/release`, 'POST', {}, owner.cookie), 'release thread B');
    ok(await f.api(`${device.api}/threads/${threadB2}/release`, 'POST', {}, owner.cookie), 'release thread B2');

    await f.bind(owner, device);
    const ctrlPage = await owner.context.newPage();
    await ctrlPage.goto(`${f.base}/relay-account`);
    await expect(ctrlPage.getByRole('heading', { name: /^(Security|Sign-in and security)$/, exact: true })).toBeVisible();

    const page = owner.page;
    const recorder = new RelayTimelineRecorder(page);

    // Warm Thread A in cache with 32-minute-old state.
    await page.goto(`${f.base}/devices/${device.id}/threads/${threadA}`);
    await expect(page.getByText('A-OLD-CACHED-MARKER', { exact: false })).toBeVisible();

    // 1. Long running Thread A: 400 items total, 32-min stale cache -> refreshing shown, no stall lie, compact payloads, on-demand earlier steps.
    await page.locator(`a[href*="/threads/${threadC}"]`).first().click();
    await expect(page).toHaveURL(new RegExp(`/threads/${threadC}$`));
    await expect(page.getByText('A-OLD-CACHED-MARKER', { exact: false })).toHaveCount(0);

    await runDeviceSql(
      device.db,
      `
now = datetime.datetime.now(datetime.timezone.utc)
def varied(seed, chunks):
    return " ".join(hashlib.sha256(f"{seed}:{j}".encode()).hexdigest()[:16] for j in range(chunks))

for i in range(1, 201):
    ts = (now - datetime.timedelta(seconds=(201 - i) * 0.1)).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"
    if i % 5 == 0:
        iid = f"a-s1-msg-{i}"
        body = f"Fresh narration S1-{i}: " + varied(f"s1msg:{i}", 60)
        if i == 200:
            body = "A-NEWEST-S1-MARKER: fresh output produced while away!"
        raw = json.dumps({"id": iid, "kind": "agentMessage", "text": body, "status": "completed", "responsePhase": "commentary", "createdAt": ts})
    else:
        iid = f"a-s1-cmd-{i}"
        raw = json.dumps({
            "id": iid,
            "kind": "commandExecution",
            "text": f"pytest suite_s1_{i}",
            "status": "completed",
            "detailText": varied(f"s1cmd:{i}", 120),
            "createdAt": ts,
        })
    c.execute(
        "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)",
        (str(uuid.uuid4()), p["threadA"], p["turnId"], iid, raw, ts, ts),
    )
c.execute("UPDATE threads SET updated_at=? WHERE id=?", (now.strftime("%Y-%m-%dT%H:%M:%S.000Z"), p["threadA"]))
`,
      { threadA, turnId: activeTurnA },
    );

    recorder.reset();
    const s1Promise = observeOpenTimeline(page, {
      cachedMarker: 'A-OLD-CACHED-MARKER',
      newestMarker: 'A-NEWEST-S1-MARKER',
    });
    await page.locator(`a[href*="/threads/${threadA}"]`).first().click();
    const s1 = await s1Promise;
    await expect(page.getByTestId('thread-earlier-turn-items')).toContainText('370');

    expect(s1.refreshingIndicatorSeen, 'cached open must show refreshing indicator').toBe(true);
    expect(s1.staleQuietLabelSeen, 'stale cached turn must not show false quiet/stall label').toBeNull();
    expect(s1.newestMarkerSeenMs, 'newest item on long running thread must appear within 2s').not.toBeNull();
    expect(s1.newestMarkerSeenMs!).toBeLessThanOrEqual(2_000);

    await expect
      .poll(() => {
        const summary = recorder.requests.find(
          (r) => r.method === 'GET' && r.path.endsWith(`/api/threads/${threadA}`) && (r.responseBytes ?? 0) > 0,
        );
        const turnDetail = recorder.requests.find(
          (r) => r.method === 'GET' && r.path.includes(`/api/threads/${threadA}/turns/`) && (r.responseBytes ?? 0) > 0,
        );
        return Boolean(summary && turnDetail);
      })
      .toBe(true);
    const aSummaryReqs = recorder.requests.filter(
      (r) => r.method === 'GET' && r.path.endsWith(`/api/threads/${threadA}`) && (r.responseBytes ?? 0) > 0,
    );
    const aTurnDetailReqs = recorder.requests.filter(
      (r) => r.method === 'GET' && r.path.includes(`/api/threads/${threadA}/turns/`) && (r.responseBytes ?? 0) > 0,
    );
    expect(aSummaryReqs[0].responseBytes!, 'running-turn summary payload must stay compact').toBeLessThan(25_000);
    expect(aTurnDetailReqs[0].responseBytes!, 'initial bounded-tail turn detail must stay compact').toBeLessThan(15_000);

    // Earlier items (and pre-tail narration) of the running turn are omitted up front and loaded on demand.
    await expect(page.getByText('A-EARLIER-TURN-ITEM-MARKER', { exact: false })).toHaveCount(0);
    await expect(page.getByText('Fresh narration S1-145:', { exact: false })).toHaveCount(0);
    const earlierBtn = page.getByTestId('thread-earlier-turn-items');
    await earlierBtn.scrollIntoViewIfNeeded();
    await earlierBtn.click();
    await expect(page.getByText('A-EARLIER-TURN-ITEM-MARKER', { exact: false })).toBeVisible();
    await expect(page.getByTestId('thread-earlier-turn-items')).toHaveCount(0);

    // 2. Released Thread B: cached isLoaded=false, 5s slow POST /resume runs in parallel with GET /threads/B.
    let resumeBFinishedResolve!: () => void;
    const resumeBFinished = new Promise<void>((r) => {
      resumeBFinishedResolve = r;
    });
    await page.route(`**/relay/devices/${device.id}/api/threads/${threadB}/resume`, async (route) => {
      await new Promise((r) => setTimeout(r, 5_000));
      await route.continue();
      resumeBFinishedResolve();
    });

    ok(await browserRequest(ctrlPage, `${device.api}/threads/${threadB}/release`, 'POST', {}), 'ensure B unloaded');
    const linkB = page.locator(`a[href*="/threads/${threadB}"]`).first();
    await linkB.dispatchEvent('pointerdown');
    await page.waitForTimeout(300);

    await runDeviceSql(
      device.db,
      `
now = datetime.datetime.now(datetime.timezone.utc)
ts = now.strftime("%Y-%m-%dT%H:%M:%S.000Z")
tid = "B-turn-201"
c.execute("INSERT INTO thread_turns(id,thread_id,status,model,display_prompt,started_at,completed_at,ordinal) VALUES(?,?,'completed','ios-e2e-stream','Fresh B prompt',?,?,201)", (tid, p["threadB"], ts, ts))
for iid, kind, text in [(f"{tid}:user", "userMessage", "Fresh B prompt"), (f"{tid}:assistant", "agentMessage", "B-NEWEST-RELEASED-MARKER: fresh reply on released thread!")]:
    c.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)", (str(uuid.uuid4()), p["threadB"], tid, iid, json.dumps({"id": iid, "kind": kind, "text": text, "status": "completed", "createdAt": ts}), ts, ts))
c.execute("UPDATE threads SET updated_at=? WHERE id=?", (ts, p["threadB"]))
`,
      { threadB },
    );

    recorder.reset();
    const s2Promise = observeOpenTimeline(page, {
      cachedMarker: 'B-OLD-CACHED-REPLY',
      newestMarker: 'B-NEWEST-RELEASED-MARKER',
    });
    await linkB.click();
    const s2 = await s2Promise;

    expect(s2.newestMarkerSeenMs, 'released thread must render fresh detail without waiting for 5s resume').not.toBeNull();
    expect(s2.newestMarkerSeenMs!).toBeLessThanOrEqual(2_000);
    await resumeBFinished;
    await expect(page.getByText('B-NEWEST-RELEASED-MARKER', { exact: false })).toBeVisible();

    // 3. Switching away from resuming Thread B2 (5s POST /resume in flight) back to cached Running Thread A.
    let resumeB2StartedResolve!: () => void;
    const resumeB2Started = new Promise<void>((r) => {
      resumeB2StartedResolve = r;
    });
    let resumeB2DoneResolve!: () => void;
    const resumeB2Done = new Promise<void>((r) => {
      resumeB2DoneResolve = r;
    });
    await page.route(`**/relay/devices/${device.id}/api/threads/${threadB2}/resume`, async (route) => {
      resumeB2StartedResolve();
      await new Promise((r) => setTimeout(r, 5_000));
      await route.continue();
      resumeB2DoneResolve();
    });

    await runDeviceSql(
      device.db,
      `
now = datetime.datetime.now(datetime.timezone.utc)
ts = now.strftime("%Y-%m-%dT%H:%M:%S.000Z")
tid = "A-turn-s3-new"
c.execute("INSERT INTO thread_turns(id,thread_id,status,model,display_prompt,started_at,completed_at,ordinal) VALUES(?,?,'completed','ios-e2e-stream','Fresh turn during B2 resume',?,?,262)", (tid, p["threadA"], ts, ts))
for iid, kind, text in [(f"{tid}:user", "userMessage", "Fresh turn during B2 resume"), (f"{tid}:assistant", "agentMessage", "A-NEWEST-S3-MARKER: new turn created while B2 was resuming!")]:
    c.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)", (str(uuid.uuid4()), p["threadA"], tid, iid, json.dumps({"id": iid, "kind": kind, "text": text, "status": "completed", "createdAt": ts}), ts, ts))
c.execute("UPDATE threads SET updated_at=? WHERE id=?", (ts, p["threadA"]))
`,
      { threadA },
    );

    await page.locator(`a[href*="/threads/${threadB2}"]`).first().click();
    await resumeB2Started;

    recorder.reset();
    const s3Promise = observeOpenTimeline(page, {
      cachedMarker: 'A-NEWEST-S1-MARKER',
      newestMarker: 'A-NEWEST-S3-MARKER',
    });
    await page.locator(`a[href*="/threads/${threadA}"]`).first().click();
    const s3 = await s3Promise;

    expect(s3.newestMarkerSeenMs, 'another thread resuming must never block Thread A detail read').not.toBeNull();
    expect(s3.newestMarkerSeenMs!).toBeLessThanOrEqual(2_000);
    await resumeB2Done;

    // 4. Running Thread A under 450ms relay RTT + live event burst every 200ms -> no discard livelock.
    await page.locator(`a[href*="/threads/${threadC}"]`).first().click();
    await expect(page).toHaveURL(new RegExp(`/threads/${threadC}$`));
    await expect(page.getByText('A-NEWEST-S3-MARKER', { exact: false })).toHaveCount(0);

    let delayThreadAReads = true;
    await page.route(`**/relay/devices/${device.id}/api/threads/${threadA}**`, async (route) => {
      if (delayThreadAReads && route.request().method() === 'GET') {
        await new Promise((r) => setTimeout(r, 450));
      }
      await route.continue();
    });

    await runDeviceSql(
      device.db,
      `
now = datetime.datetime.now(datetime.timezone.utc)
ts = now.strftime("%Y-%m-%dT%H:%M:%S.000Z")
tid = "A-turn-s4-new"
c.execute("INSERT INTO thread_turns(id,thread_id,status,model,display_prompt,started_at,completed_at,ordinal) VALUES(?,?,'completed','ios-e2e-stream','Fresh turn under RTT+events',?,?,263)", (tid, p["threadA"], ts, ts))
for iid, kind, text in [(f"{tid}:user", "userMessage", "Fresh turn under RTT+events"), (f"{tid}:assistant", "agentMessage", "A-NEWEST-S4-MARKER: fresh turn under relay RTT + live events!")]:
    c.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?,?,?,?,?,?,?)", (str(uuid.uuid4()), p["threadA"], tid, iid, json.dumps({"id": iid, "kind": kind, "text": text, "status": "completed", "createdAt": ts}), ts, ts))
c.execute("UPDATE threads SET updated_at=? WHERE id=?", (ts, p["threadA"]))
`,
      { threadA },
    );

    recorder.reset();
    const s4Promise = observeOpenTimeline(page, {
      cachedMarker: 'A-NEWEST-S3-MARKER',
      newestMarker: 'A-NEWEST-S4-MARKER',
    });
    await page.locator(`a[href*="/threads/${threadA}"]`).first().click();
    const burst = (async () => {
      for (let k = 0; k < 10; k++) {
        await new Promise((r) => setTimeout(r, 200));
        await browserRequest(ctrlPage, `${device.api}/e2e/events`, 'POST', {
          type: 'approval',
          threadId: threadA,
          text: `Approve step ${k}?`,
        }).catch(() => {});
      }
    })();
    const s4 = await s4Promise;
    await burst;
    delayThreadAReads = false;

    expect(s4.staleQuietLabelSeen, 'stale quiet label must not appear under relay RTT').toBeNull();
    expect(s4.newestMarkerSeenMs, 'live event burst under 450ms RTT must not livelock detail read').not.toBeNull();
    expect(s4.newestMarkerSeenMs!).toBeLessThanOrEqual(2_000);

    recorder.dispose();
  } finally {
    await f.close();
  }
});
