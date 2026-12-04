/** Judge a socket by a foreground probe, not the age of a suspended tab's pong. */
export const SUPERVISOR_HEARTBEAT_TIMEOUT_MS = 30_000;

export class SupervisorHeartbeat {
  private deadline: number | null = null;
  private lastCheck: number | null = null;
  private receivedResponse = false;

  /** `timeoutMs` covers a few ping intervals: the thread page pings every 2 s,
   *  the account index every 15 s (docs/web-live-updates.md). */
  constructor(private readonly timeoutMs = SUPERVISOR_HEARTBEAT_TIMEOUT_MS) {}

  reset() {
    this.deadline = this.lastCheck = null;
    this.receivedResponse = false;
  }

  probe(now: number) {
    this.deadline = now + this.timeoutMs;
    this.lastCheck = now;
  }

  receive(now: number) {
    this.receivedResponse = true;
    this.probe(now);
  }

  timedOut(now: number) {
    // Mobile browsers can freeze timers without delivering visibilitychange.
    if (this.deadline === null || (this.lastCheck !== null && now - this.lastCheck > this.timeoutMs)) {
      this.probe(now);
    }
    this.lastCheck = now;
    return now >= this.deadline!;
  }

  responsive(now: number) {
    return this.receivedResponse && this.deadline !== null && now < this.deadline;
  }
}
