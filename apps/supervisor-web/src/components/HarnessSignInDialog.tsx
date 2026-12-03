import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent } from 'react';
import {
  CheckCircle2,
  ChevronRight,
  ClipboardPaste,
  ExternalLink,
  RotateCw,
  TriangleAlert,
} from 'lucide-react';
import {
  CopyButton,
  ErrorMark,
  MiddleName,
  SingleShellTerminal,
  StatusMark,
  useVisibleClock,
} from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { ShellEventEnvelope, ShellSessionDto } from '@pockymoe/shared';
import { connectShellSocket, request } from '../lib/api';
import { displaySignInUrl, parseSignInOutput, type PasteKind } from '../lib/signInParser';
import type { ProfileSummary, SignInRoute } from '../lib/profileApi';
import { FormDialog } from './FormDialog';
import './harness-sign-in.css';

/** A device's API root: this Supervisor (`null`) or a relay device. */
export function deviceApiRoot(deviceId: string | null) {
  return deviceId ? `relay/devices/${encodeURIComponent(deviceId)}/api` : 'api';
}

type SignInJob = {
  state?: string;
  action?: string;
  signedIn?: boolean;
  message?: string;
  error?: string;
};

type Phase =
  | { at: 'starting' }
  | { at: 'failed'; message: string }
  | { at: 'running'; shell: ShellSessionDto; command: string }
  | { at: 'checking'; shell: ShellSessionDto; command: string }
  | { at: 'checked'; shell: ShellSessionDto; command: string; job: SignInJob };

const MAX_CAPTURED_CHARS = 262_144;
const STREAM_COLS = 120;
const STREAM_ROWS = 30;
const STREAM_RECONNECT_MS = 800;
const UNRECOGNIZED_FALLBACK_MS = 800;
const UNTRUSTED_FALLBACK_MS = 300;

function effectiveTheme(): 'light' | 'dark' {
  const root = document.documentElement;
  return root.dataset.themeEffective === 'dark' || root.classList.contains('dark') ? 'dark' : 'light';
}

function formatCountdown(totalSeconds: number): string {
  const clamped = Math.max(0, Math.floor(totalSeconds));
  const hours = Math.floor(clamped / 3600);
  const minutes = Math.floor((clamped % 3600) / 60);
  const seconds = clamped % 60;
  const pad = (n: number) => String(n).padStart(2, '0');
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds)}` : `${minutes}:${pad(seconds)}`;
}

function pastePlaceholder(kind: PasteKind | null): string {
  if (kind === 'codeOrUrl') return translate('devices.signInPastePlaceholderCodeOrUrl');
  if (kind === 'url') return translate('devices.signInPastePlaceholderUrl');
  return translate('devices.signInPastePlaceholderCode');
}

/**
 * Keeps an active WebSocket attachment to the sign-in shell independent of
 * whether the raw terminal inside Details is expanded. That lets the card parse
 * URLs, codes, paste prompts, and exit events immediately while Details stays
 * folded, and lets Paste/Submit write directly into the running PTY.
 */
function useSignInShellStream({
  shellId,
  running,
  deviceId,
  onOutput,
  onExit,
}: {
  shellId: string | null;
  running: boolean;
  deviceId: string | null;
  onOutput: (raw: string) => void;
  onExit: () => void;
}) {
  const [connected, setConnected] = useState(false);
  const [reconnectTick, setReconnectTick] = useState(0);
  const rawBufferRef = useRef('');
  const viewerIdRef = useRef<string | null>(null);
  const connectionRef = useRef<ReturnType<typeof connectShellSocket> | null>(null);
  const onOutputRef = useRef(onOutput);
  const onExitRef = useRef(onExit);
  onOutputRef.current = onOutput;
  onExitRef.current = onExit;

  // Reset captured buffer whenever a new sign-in shell starts.
  useEffect(() => {
    rawBufferRef.current = '';
    setConnected(false);
  }, [shellId]);

  useEffect(() => {
    if (!shellId || !running) {
      setConnected(false);
      return;
    }

    let intentionalClose = false;
    let exited = false;
    let reconnectTimer: number | null = null;
    viewerIdRef.current = null;

    const connection = connectShellSocket(
      {
        onConnected: () => {
          if (intentionalClose || exited) return;
          connection?.send({
            type: 'shell.attach',
            shellId,
            cols: STREAM_COLS,
            rows: STREAM_ROWS,
          });
        },
        onShellEvent: (event: ShellEventEnvelope) => {
          if (intentionalClose || event.shellId !== shellId) return;
          if (event.type === 'shell.connected') {
            viewerIdRef.current = event.payload.viewerId;
            setConnected(true);
            return;
          }
          if (event.type === 'shell.output') {
            const chunk = event.payload.data;
            const next =
              event.payload.replace || event.payload.replay
                ? chunk
                : rawBufferRef.current + chunk;
            rawBufferRef.current =
              next.length > MAX_CAPTURED_CHARS ? next.slice(-MAX_CAPTURED_CHARS) : next;
            onOutputRef.current(rawBufferRef.current);
            return;
          }
          if (event.type === 'shell.exited') {
            exited = true;
            viewerIdRef.current = null;
            setConnected(false);
            onExitRef.current();
            connection?.socket?.close();
            return;
          }
          if (
            event.type === 'shell.error' &&
            (event.payload.code === 'shell_not_found' || event.payload.code === 'not_found')
          ) {
            exited = true;
            viewerIdRef.current = null;
            setConnected(false);
            onExitRef.current();
            connection?.socket?.close();
          }
        },
      },
      { deviceId, threadId: null },
    );

    if (!connection) {
      return;
    }

    connectionRef.current = connection;

    const handleClose = () => {
      if (connectionRef.current === connection) {
        connectionRef.current = null;
      }
      viewerIdRef.current = null;
      setConnected(false);
      if (!intentionalClose && !exited) {
        reconnectTimer = window.setTimeout(() => {
          setReconnectTick((tick) => tick + 1);
        }, STREAM_RECONNECT_MS);
      }
    };
    connection.socket?.addEventListener?.('close', handleClose);

    return () => {
      intentionalClose = true;
      if (reconnectTimer !== null) {
        window.clearTimeout(reconnectTimer);
      }
      connection.socket?.removeEventListener?.('close', handleClose);
      const viewerId = viewerIdRef.current;
      viewerIdRef.current = null;
      if (
        viewerId &&
        connection.socket?.readyState === WebSocket.OPEN
      ) {
        try {
          connection.send({ type: 'shell.detach', shellId, viewerId });
        } catch {
          // Ignore detach errors during teardown.
        }
      }
      try {
        connection.socket?.close?.();
      } catch {
        // Ignore close errors during teardown.
      }
      if (connectionRef.current === connection) {
        connectionRef.current = null;
      }
    };
  }, [shellId, running, deviceId, reconnectTick]);

  const sendInput = useCallback(
    (data: string): boolean => {
      const connection = connectionRef.current;
      const viewerId = viewerIdRef.current;
      if (!connection || !viewerId || !shellId) return false;
      try {
        connection.send({
          type: 'shell.input',
          shellId,
          viewerId,
          data,
        });
        return true;
      } catch {
        return false;
      }
    },
    [shellId],
  );

  return { connected, sendInput };
}

/**
 * Sign in to a harness from the Web (issue #178): runs the harness's own
 * sign-in command from the device's catalog and turns its terminal output into
 * guided steps (open verified HTTPS link, copy one-time code with countdown,
 * paste authorization code back into the CLI, and status / retry), while
 * keeping the raw terminal folded under Details (or open automatically when
 * output is unrecognized or an unverified URL appears).
 */
export function HarnessSignInDialog({
  deviceId,
  agentId,
  provider,
  name,
  onClose,
  route = 'device',
}: {
  deviceId: string | null;
  agentId: string;
  /**
   * `profile`: the caller's own setup (`/api/profile/sign-in`), the one
   * terminal a recipient with their own sign-ins reaches; its result is read
   * from `GET /api/profile` (docs/device-profiles.md#sign-in-terminal).
   */
  route?: SignInRoute;
  /** The VS Code tunnel's account: `github` or `microsoft`. */
  provider?: 'github' | 'microsoft';
  name: string;
  onClose: () => void;
}) {
  useI18n();
  const detailsPanelId = useId();
  const apiRoot = deviceApiRoot(deviceId);
  const [attempt, setAttempt] = useState(0);
  const [phase, setPhase] = useState<Phase>({ at: 'starting' });
  const [rawOutput, setRawOutput] = useState('');
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [pasteValue, setPasteValue] = useState('');
  const [pasteError, setPasteError] = useState<string | null>(null);
  const [submittedPaste, setSubmittedPaste] = useState(false);
  const [codeExpiry, setCodeExpiry] = useState<{ key: string; expiresAt: number } | null>(null);

  const live = useRef<string | null>(null);
  const theme = useRef(effectiveTheme());
  const pasteInputRef = useRef<HTMLInputElement>(null);
  const doneButtonRef = useRef<HTMLButtonElement>(null);
  const retryButtonRef = useRef<HTMLButtonElement>(null);
  const userToggledDetailsRef = useRef(false);
  const sentEnterRef = useRef(false);

  type Started = { shell: ShellSessionDto; command: string };
  // One sign-in request per attempt, even when React runs effects twice in Strict Mode.
  const started = useRef<{ attempt: number; promise: Promise<Started> } | null>(null);
  const mounted = useRef(false);
  // The command ended, or Close already ended it.
  const finished = useRef(false);

  const terminate = useCallback(
    (id: string) =>
      (route === 'profile'
        ? request(`${apiRoot}/profile/sign-in/${encodeURIComponent(id)}`, { method: 'DELETE' })
        : request(`${apiRoot}/shells/${encodeURIComponent(id)}/terminate`, { method: 'POST' })
      ).catch(() => undefined),
    [apiRoot, route],
  );

  useEffect(() => {
    mounted.current = true;
    if (!started.current || started.current.attempt !== attempt) {
      started.current = {
        attempt,
        promise: request<Started>(route === 'profile' ? `${apiRoot}/profile/sign-in` : `${apiRoot}/shells/sign-in`, {
          method: 'POST',
          body: JSON.stringify(provider ? { agentId, provider } : { agentId }),
        }),
      };
    }
    const currentRequest = started.current.promise;
    let active = true;
    currentRequest.then(
      ({ shell, command }) => {
        if (!active) return;
        live.current = shell.id;
        setPhase((current) =>
          current.at === 'starting' ? { at: 'running', shell, command } : current,
        );
      },
      (error: unknown) => {
        if (active) {
          setPhase({
            at: 'failed',
            message:
              error instanceof Error ? error.message : translate('devices.signInUnavailable'),
          });
        }
      },
    );
    return () => {
      active = false;
      mounted.current = false;
      // Leaving the page ends the sign-in like closing the window; a Strict
      // Mode remount sets `mounted` again before this runs.
      const pending = started.current?.promise;
      window.setTimeout(() => {
        if (mounted.current || !pending || finished.current) return;
        void pending.then(({ shell }) => terminate(shell.id), () => undefined);
      }, 0);
    };
  }, [apiRoot, agentId, provider, attempt, terminate, route]);

  const handleShellExit = useCallback(() => {
    finished.current = true;
    live.current = null;
    setPhase((current) => (current.at === 'running' ? { ...current, at: 'checking' } : current));
  }, []);

  const runningShellId = phase.at === 'running' ? phase.shell.id : null;
  const { connected: streamConnected, sendInput } = useSignInShellStream({
    shellId: runningShellId,
    running: phase.at === 'running',
    deviceId,
    onOutput: setRawOutput,
    onExit: handleShellExit,
  });

  const parsed = useMemo(
    () => parseSignInOutput(rawOutput, agentId, provider),
    [rawOutput, agentId, provider],
  );

  // Track countdown deadline when the CLI states an expiration window.
  const codeExpiryKey =
    parsed.code && parsed.expiresInSeconds
      ? `${attempt}:${parsed.code}:${parsed.expiresInSeconds}`
      : null;
  useEffect(() => {
    if (!codeExpiryKey || !parsed.expiresInSeconds) return;
    setCodeExpiry((current) =>
      current?.key === codeExpiryKey
        ? current
        : { key: codeExpiryKey, expiresAt: Date.now() + parsed.expiresInSeconds! * 1000 },
    );
  }, [codeExpiryKey, parsed.expiresInSeconds]);

  const countdownActive = Boolean(codeExpiry && phase.at === 'running');
  const now = useVisibleClock(countdownActive, 1000);
  const remainingSeconds =
    codeExpiry && phase.at === 'running'
      ? Math.max(0, Math.ceil((codeExpiry.expiresAt - now) / 1000))
      : null;
  const codeExpired = remainingSeconds === 0;

  // Fallback: when output arrives that we cannot turn into safe card steps
  // (e.g. an interactive provider menu or an unverified URL), open Details so
  // the user sees the raw terminal without extra clicks.
  const hasMeaningfulOutput = parsed.tailLines.length > 0;
  useEffect(() => {
    if (phase.at !== 'running' || !hasMeaningfulOutput || userToggledDetailsRef.current) return;
    if (parsed.hasUntrustedUrl && !parsed.url) {
      const timer = window.setTimeout(() => {
        if (!userToggledDetailsRef.current) setDetailsOpen(true);
      }, UNTRUSTED_FALLBACK_MS);
      return () => window.clearTimeout(timer);
    }
    if (!parsed.recognized) {
      const timer = window.setTimeout(() => {
        if (!userToggledDetailsRef.current) setDetailsOpen(true);
      }, UNRECOGNIZED_FALLBACK_MS);
      return () => window.clearTimeout(timer);
    }
    return undefined;
  }, [phase.at, hasMeaningfulOutput, parsed.recognized, parsed.hasUntrustedUrl, parsed.url]);

  // The device records the check as the harness's `signIn` job.
  useEffect(() => {
    if (phase.at !== 'checking') return;
    let stopped = false;
    const poll = async () => {
      try {
        // A setup's results are its own (`<harness>@<pid>`); the device reports them with the setup.
        const job = route === 'profile'
          ? await request<ProfileSummary>(`${apiRoot}/profile`, { cache: 'no-store' }).then((summary) =>
            agentId === 'github-cli' ? summary.githubCliJob : summary.harnesses.find((h) => h.id === agentId)?.job)
          : (await request<Record<string, SignInJob>>(`${apiRoot}/management/jobs`, {
            cache: 'no-store',
          }))[agentId];
        if (!stopped && job?.action === 'signIn' && job.state !== 'running') {
          setPhase((current) =>
            current.at === 'checking' ? { ...current, at: 'checked', job } : current,
          );
          return;
        }
      } catch {
        /* Keep asking; the window still closes normally. */
      }
      if (!stopped) timer = window.setTimeout(() => void poll(), 1000);
    };
    let timer = window.setTimeout(() => void poll(), 300);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [phase.at, apiRoot, agentId, route]);

  const terminalAdapter = useMemo(
    () => ({
      connectSocket: (handlers: Parameters<typeof connectShellSocket>[0]) =>
        connectShellSocket(handlers, { deviceId, threadId: null }),
    }),
    [deviceId],
  );

  function close() {
    finished.current = phase.at !== 'starting';
    if (live.current) void terminate(live.current);
    live.current = null;
    onClose();
  }

  function retry() {
    if (live.current) {
      void terminate(live.current);
      live.current = null;
    }
    finished.current = false;
    userToggledDetailsRef.current = false;
    sentEnterRef.current = false;
    setRawOutput('');
    setCodeExpiry(null);
    setPasteValue('');
    setPasteError(null);
    setSubmittedPaste(false);
    setDetailsOpen(false);
    setPhase({ at: 'starting' });
    setAttempt((current) => current + 1);
  }

  function toggleDetails() {
    userToggledDetailsRef.current = true;
    setDetailsOpen((open) => !open);
  }

  function handleOpenLink() {
    // CLIs like `gh auth login --web` wait for Enter before polling the device endpoint.
    if (parsed.needsEnter && !sentEnterRef.current) {
      if (sendInput('\r')) {
        sentEnterRef.current = true;
      }
    }
  }

  async function handlePasteFromClipboard() {
    setPasteError(null);
    try {
      if (!navigator.clipboard?.readText) {
        throw new Error('clipboard_unavailable');
      }
      const text = (await navigator.clipboard.readText()).trim();
      if (text) {
        setPasteValue(text);
      }
      pasteInputRef.current?.focus();
    } catch {
      setPasteError(translate('devices.signInPastePermissionHint'));
      pasteInputRef.current?.focus();
    }
  }

  function handleSubmitPaste(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = pasteValue.trim();
    if (!trimmed) return;
    if (sendInput(`${trimmed}\r`)) {
      setPasteValue('');
      setPasteError(null);
      setSubmittedPaste(true);
    }
  }

  const isSuccess =
    phase.at === 'checked' && phase.job.state !== 'failed' && Boolean(phase.job.signedIn);
  const isCheckFailed = phase.at === 'checked' && phase.job.state === 'failed';
  const isNotSignedIn = phase.at === 'checked' && !isCheckFailed && !phase.job.signedIn;
  const showRetry = phase.at === 'failed' || isCheckFailed || isNotSignedIn || codeExpired;

  // Move focus to the primary resolution button when the sign-in finishes so
  // unmounting an expanded terminal never drops focus back on the dialog box.
  useEffect(() => {
    if (isSuccess) {
      doneButtonRef.current?.focus();
    } else if (isCheckFailed || isNotSignedIn) {
      retryButtonRef.current?.focus();
    }
  }, [isSuccess, isCheckFailed, isNotSignedIn]);

  // Dynamic step numbers for whichever guided steps apply to this CLI.
  let stepCounter = 0;
  const openStepNumber = parsed.url ? ++stepCounter : 0;
  const codeStepNumber = parsed.code ? ++stepCounter : 0;
  const pasteStepNumber = parsed.needsPaste ? ++stepCounter : 0;

  const capturedLog = parsed.lines.join('\n').trim();

  return (
    <FormDialog
      title={translate('devices.signInTo', { value1: name })}
      description={translate('devices.signInCardDescription')}
      className="harness-sign-in-dialog sm:!max-w-[38rem]"
      secondary
      fullScreenOnPhone
      onClose={close}
    >
      <div className="harness-sign-in-scroll">
        {phase.at === 'starting' && (
          <div role="status" className="harness-sign-in-status">
            <StatusMark status="running" label={translate('devices.signInStarting')} />
            <span>{translate('devices.signInStarting')}</span>
          </div>
        )}

        {phase.at === 'failed' && (
          <div role="alert" className="harness-sign-in-result" data-tone="failed">
            <div className="harness-sign-in-result-head">
              <TriangleAlert size={18} className="harness-sign-in-result-icon" aria-hidden="true" />
              <div className="harness-sign-in-result-copy">
                <p className="harness-sign-in-result-title">
                  {translate('devices.signInUnavailable')}{' '}
                  <ErrorMark message={phase.message} />
                </p>
                {phase.message && phase.message !== translate('devices.signInUnavailable') && (
                  <p className="harness-sign-in-result-body">{phase.message}</p>
                )}
              </div>
            </div>
          </div>
        )}

        {phase.at === 'running' && (
          <>
            {parsed.hasUntrustedUrl && !parsed.url && (
              <div role="alert" className="harness-sign-in-warning" data-testid="harness-sign-in-untrusted-warning">
                <TriangleAlert size={16} aria-hidden="true" />
                <span>{translate('devices.signInUnverifiedLinkHint', { value1: name })}</span>
              </div>
            )}

            {parsed.recognized ? (
              <div className="harness-sign-in-steps" data-testid="harness-sign-in-steps">
                {parsed.url && (
                  <section className="harness-sign-in-step" data-testid="harness-sign-in-step-open">
                    <div className="harness-sign-in-step-head">
                      <div className="harness-sign-in-step-title-wrap">
                        <span className="harness-sign-in-step-num" aria-hidden="true">
                          {openStepNumber}
                        </span>
                        <h3 className="harness-sign-in-step-title">
                          {translate('devices.signInStepOpenTitle')}
                        </h3>
                      </div>
                    </div>
                    <p className="harness-sign-in-url-preview" title={parsed.url}>
                      {displaySignInUrl(parsed.url)}
                    </p>
                    <div className="harness-sign-in-action-row">
                      <a
                        href={parsed.url}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="relay-button-primary harness-sign-in-open-btn"
                        onClick={handleOpenLink}
                      >
                        <ExternalLink size={15} aria-hidden="true" />
                        <span>{translate('devices.signInOpenPage')}</span>
                      </a>
                      <CopyButton
                        value={parsed.url}
                        label={translate('devices.signInCopyLink')}
                        className="harness-sign-in-copy-btn"
                      />
                    </div>
                  </section>
                )}

                {parsed.code && (
                  <section className="harness-sign-in-step" data-testid="harness-sign-in-step-code">
                    <div className="harness-sign-in-step-head">
                      <div className="harness-sign-in-step-title-wrap">
                        <span className="harness-sign-in-step-num" aria-hidden="true">
                          {codeStepNumber}
                        </span>
                        <h3 className="harness-sign-in-step-title">
                          {translate('devices.signInStepCodeTitle')}
                        </h3>
                      </div>
                      {remainingSeconds !== null && remainingSeconds > 0 && (
                        <span
                          className="harness-sign-in-countdown"
                          data-urgent={remainingSeconds <= 60 ? 'true' : undefined}
                          data-testid="harness-sign-in-countdown"
                        >
                          {translate('devices.signInExpiresIn', {
                            time: formatCountdown(remainingSeconds),
                          })}
                        </span>
                      )}
                    </div>
                    <div className="harness-sign-in-code-box">
                      <code className="harness-sign-in-code" data-testid="harness-sign-in-code">
                        {parsed.code}
                      </code>
                      <CopyButton
                        value={parsed.code}
                        label={translate('devices.signInCopyCode')}
                        className="harness-sign-in-copy-btn"
                      />
                    </div>
                    {codeExpired && (
                      <p role="status" className="harness-sign-in-expired">
                        {translate('devices.signInCodeExpired')}
                      </p>
                    )}
                  </section>
                )}

                {parsed.needsPaste && (
                  <section className="harness-sign-in-step" data-testid="harness-sign-in-step-paste">
                    <div className="harness-sign-in-step-head">
                      <div className="harness-sign-in-step-title-wrap">
                        <span className="harness-sign-in-step-num" aria-hidden="true">
                          {pasteStepNumber}
                        </span>
                        <h3 className="harness-sign-in-step-title">
                          {translate('devices.signInStepPasteTitle')}
                        </h3>
                      </div>
                    </div>
                    <form className="harness-sign-in-paste-form" onSubmit={handleSubmitPaste}>
                      <input
                        ref={pasteInputRef}
                        type="text"
                        className="harness-sign-in-paste-input"
                        value={pasteValue}
                        onChange={(event) => {
                          setPasteValue(event.target.value);
                          if (pasteError) setPasteError(null);
                        }}
                        placeholder={pastePlaceholder(parsed.pasteKind)}
                        aria-label={translate('devices.signInStepPasteTitle')}
                        autoComplete="off"
                        autoCorrect="off"
                        autoCapitalize="off"
                        spellCheck={false}
                      />
                      <div className="harness-sign-in-paste-actions">
                        <button
                          type="button"
                          className="host-secondary-button harness-sign-in-paste-btn rounded-md border"
                          onClick={() => void handlePasteFromClipboard()}
                        >
                          <ClipboardPaste size={15} aria-hidden="true" />
                          <span>{translate('devices.signInPasteButton')}</span>
                        </button>
                        <button
                          type="submit"
                          className="relay-button-primary harness-sign-in-submit-btn"
                          disabled={!pasteValue.trim() || !streamConnected}
                        >
                          {translate('devices.signInSubmitCode')}
                        </button>
                      </div>
                      {pasteError && (
                        <p role="status" className="harness-sign-in-paste-hint">
                          {pasteError}
                        </p>
                      )}
                    </form>
                  </section>
                )}

                {!codeExpired && (
                  <div role="status" className="harness-sign-in-status">
                    <StatusMark status="waiting" />
                    <span>
                      {submittedPaste
                        ? translate('devices.signInSubmittedWaiting')
                        : translate('devices.signInWaitingBrowser')}
                    </span>
                  </div>
                )}
              </div>
            ) : (
              !parsed.hasUntrustedUrl && (
                <div role="status" className="harness-sign-in-status">
                  <StatusMark status="waiting" />
                  <span>{translate('devices.signInWaitingForLink')}</span>
                </div>
              )
            )}
          </>
        )}

        {phase.at === 'checking' && (
          <div role="status" className="harness-sign-in-status">
            <StatusMark status="running" label={translate('devices.checkingSignIn')} />
            <span>
              {translate('devices.signInEnded')} {translate('devices.checkingSignIn')}
            </span>
          </div>
        )}

        {isSuccess && (
          <div
            role="status"
            className="harness-sign-in-result"
            data-tone="done"
            data-testid="harness-sign-in-success"
          >
            <div className="harness-sign-in-result-head">
              <CheckCircle2 size={20} className="harness-sign-in-result-icon" aria-hidden="true" />
              <div className="harness-sign-in-result-copy">
                <p className="harness-sign-in-result-title">
                  {translate('devices.signInSuccessTitle', { value1: name })}
                </p>
                <p className="harness-sign-in-result-body">
                  {translate('devices.signInSuccessBody')}
                </p>
              </div>
            </div>
          </div>
        )}

        {(isCheckFailed || isNotSignedIn) && (
          <div
            role="status"
            className="harness-sign-in-result"
            data-tone={isCheckFailed ? 'failed' : 'warning'}
            data-testid="harness-sign-in-failure"
          >
            <div className="harness-sign-in-result-head">
              <TriangleAlert size={18} className="harness-sign-in-result-icon" aria-hidden="true" />
              <div className="harness-sign-in-result-copy">
                <p className="harness-sign-in-result-title">
                  {isCheckFailed
                    ? translate('devices.signInCheckFailed', { value1: phase.job.error ?? '' })
                    : translate('devices.signInFailedTitle')}
                </p>
                {isNotSignedIn && (
                  <p className="harness-sign-in-result-body">
                    {phase.job.message || translate('devices.notSignedInYet')}
                  </p>
                )}
              </div>
            </div>
            {parsed.tailLines.length > 0 && (
              <div className="harness-sign-in-tail-wrap">
                <p className="harness-sign-in-tail-label">{translate('devices.signInLastLines')}</p>
                <pre className="harness-sign-in-tail" data-testid="harness-sign-in-tail">
                  {parsed.tailLines.join('\n')}
                </pre>
              </div>
            )}
          </div>
        )}

        {'shell' in phase && (
          <section className="harness-sign-in-details">
            <button
              type="button"
              className="harness-sign-in-details-toggle"
              aria-expanded={detailsOpen}
              aria-controls={detailsPanelId}
              onClick={toggleDetails}
            >
              <ChevronRight size={15} className="harness-sign-in-details-chevron" aria-hidden="true" />
              <span>{translate('devices.signInDetails')}</span>
              <span className="harness-sign-in-details-cmd" title={phase.command}>
                <MiddleName name={phase.command} />
              </span>
            </button>
            {detailsOpen && (
              <div id={detailsPanelId} className="harness-sign-in-details-panel">
                {phase.at === 'running' ? (
                  <div className="harness-sign-in-terminal" data-testid="harness-sign-in-terminal">
                    <SingleShellTerminal
                      shell={phase.shell}
                      effectiveTheme={theme.current}
                      shellAdapter={terminalAdapter}
                      onExit={handleShellExit}
                    />
                  </div>
                ) : (
                  <pre className="harness-sign-in-log" data-testid="harness-sign-in-log">
                    {capturedLog || translate('devices.signInDetailsEnded')}
                  </pre>
                )}
              </div>
            )}
          </section>
        )}
      </div>

      <div className="form-dialog-actions harness-sign-in-footer">
        {isSuccess ? (
          <button
            ref={doneButtonRef}
            type="button"
            className="relay-button-primary harness-sign-in-footer-btn"
            data-dialog-cancel
            onClick={close}
          >
            {translate('devices.signInDone')}
          </button>
        ) : (
          <>
            <button
              type="button"
              className="host-secondary-button harness-sign-in-footer-btn rounded-md border"
              data-dialog-cancel
              onClick={close}
            >
              {translate('devices.close')}
            </button>
            {showRetry && (
              <button
                ref={retryButtonRef}
                type="button"
                className="relay-button-primary harness-sign-in-footer-btn"
                onClick={retry}
              >
                <RotateCw size={15} aria-hidden="true" />
                <span>{translate('devices.signInRetry')}</span>
              </button>
            )}
          </>
        )}
      </div>
    </FormDialog>
  );
}
