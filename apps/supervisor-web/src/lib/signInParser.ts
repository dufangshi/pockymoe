export type SignInProvider = 'github' | 'microsoft';
export type PasteKind = 'code' | 'codeOrUrl' | 'url';

export interface ParsedSignInState {
  /** Verified HTTPS sign-in URL matching the provider's known host allowlist. */
  url: string | null;
  /** True when a non-HTTPS or non-allowlisted URL appeared in terminal output without a trusted URL. */
  hasUntrustedUrl: boolean;
  /** One-time / device code to enter in the browser (e.g. EG5M-8MQVY, 1A2B-3C4D). */
  code: string | null;
  /** Expiration duration in seconds when stated by the CLI (e.g. "expires in 15 minutes" -> 900). */
  expiresInSeconds: number | null;
  /** True when the CLI is waiting for the user to paste an authorization code or redirect URL into stdin. */
  needsPaste: boolean;
  /** Hint for what the CLI asked the user to paste. */
  pasteKind: PasteKind | null;
  /** True when the CLI waits for Enter before polling (e.g. `gh auth login --web`). */
  needsEnter: boolean;
  /** True when structured card controls can guide the user; false keeps the raw terminal open as fallback. */
  recognized: boolean;
  /** Clean ANSI-stripped terminal lines. */
  lines: string[];
  /** Last meaningful non-empty output lines (for failure reporting). */
  tailLines: string[];
}

interface HostRule {
  exact?: readonly string[];
  suffix?: readonly string[];
}

const GITHUB_HOSTS: HostRule = { exact: ['github.com'] };
const MICROSOFT_HOSTS: HostRule = {
  exact: [
    'microsoft.com',
    'www.microsoft.com',
    'login.microsoftonline.com',
    'login.live.com',
    'aka.ms',
  ],
};

const TRUSTED_HOSTS: Readonly<Record<string, HostRule>> = {
  codex: {
    exact: ['auth.openai.com', 'platform.openai.com', 'chatgpt.com'],
  },
  claude: {
    exact: [
      'claude.ai',
      'console.anthropic.com',
      'platform.claude.com',
      'auth.anthropic.com',
    ],
  },
  antigravity: {
    exact: ['accounts.google.com', 'antigravity.google', 'oauth2.googleapis.com'],
  },
  gemini: {
    exact: ['accounts.google.com', 'aistudio.google.com', 'oauth2.googleapis.com'],
  },
  copilot: GITHUB_HOSTS,
  grok: {
    exact: ['auth.x.ai', 'accounts.x.ai', 'console.x.ai', 'x.ai'],
  },
  cursor: {
    exact: ['cursor.com', 'www.cursor.com', 'authenticator.cursor.sh', 'api2.cursor.sh'],
  },
  opencode: {
    exact: [
      'opencode.ai',
      'auth.openai.com',
      'chatgpt.com',
      'claude.ai',
      'console.anthropic.com',
      'github.com',
      'accounts.google.com',
      'openrouter.ai',
      'auth.x.ai',
      'accounts.x.ai',
    ],
    suffix: ['.opencode.ai'],
  },
  'github-cli': GITHUB_HOSTS,
};

function matchesHostRule(hostname: string, rule: HostRule): boolean {
  if (rule.exact?.includes(hostname)) return true;
  if (rule.suffix?.some((s) => hostname.endsWith(s) && hostname.length > s.length)) return true;
  return false;
}

/**
 * Only HTTPS URLs on the provider's known auth host(s) may become the primary
 * sign-in button. Untrusted or non-HTTPS URLs remain in the terminal only.
 */
export function isTrustedSignInUrl(
  rawUrl: string,
  agentId: string,
  provider?: SignInProvider,
): boolean {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (parsed.protocol !== 'https:') return false;
  if (parsed.username || parsed.password) return false;
  const host = parsed.hostname.toLowerCase();
  if (!host) return false;

  if (agentId === 'vscode-tunnel') {
    if (provider === 'github') return matchesHostRule(host, GITHUB_HOSTS);
    if (provider === 'microsoft') return matchesHostRule(host, MICROSOFT_HOSTS);
    return matchesHostRule(host, GITHUB_HOSTS) || matchesHostRule(host, MICROSOFT_HOSTS);
  }

  const rule = TRUSTED_HOSTS[agentId];
  if (!rule) return false;
  return matchesHostRule(host, rule);
}

/** Formats a trusted URL into a concise readable host + path preview. */
export function displaySignInUrl(rawUrl: string): string {
  try {
    const parsed = new URL(rawUrl);
    const path = parsed.pathname === '/' ? '' : parsed.pathname;
    const compact = `${parsed.host}${path}`;
    return compact.length > 64 ? `${compact.slice(0, 61)}…` : compact;
  } catch {
    return rawUrl;
  }
}

/** Simulates bare `\r` carriage-return overwrites on a single line (spinners, progress bars). */
function applyCarriageReturn(line: string): string {
  if (!line.includes('\r')) return line;
  const segments = line.split('\r');
  let buffer: string[] = [];
  for (const segment of segments) {
    if (!segment) continue;
    const chars = [...segment];
    for (let i = 0; i < chars.length; i++) {
      buffer[i] = chars[i]!;
    }
  }
  return buffer.join('');
}

/**
 * Strips ANSI escape codes (CSI, OSC, DCS, 2-byte ESC) while preserving OSC 8
 * hyperlink URLs and resolving bare carriage returns cleanly.
 */
export function stripAnsi(raw: string): string {
  // Preserve OSC 8 hyperlink URLs when the link text doesn't already contain the URL.
  let text = raw.replace(
    /\x1b]8;[^;\x07\x1b]*;([^\x07\x1b]+)(?:\x07|\x1b\\)([\s\S]*?)\x1b]8;;(?:\x07|\x1b\\)/g,
    (_full, uri: string, label: string) => {
      const cleanUri = uri.trim();
      const cleanLabel = label.trim();
      if (!cleanUri) return label;
      if (cleanLabel.includes(cleanUri)) return label;
      return cleanLabel ? `${cleanLabel} ${cleanUri}` : cleanUri;
    },
  );
  // Remove remaining OSC sequences (titles, clipboard, colors).
  text = text.replace(/\x1b\][\s\S]*?(?:\x07|\x1b\\)/g, '');
  // Remove DCS / SOS / PM / APC strings.
  text = text.replace(/\x1b[PX^_][\s\S]*?\x1b\\/g, '');
  // Replace CSI cursor-forward (e.g. `\x1b[1C`) with a single space to avoid fusing words.
  text = text.replace(/\x1b\[\d*C/g, ' ');
  // Remove all remaining CSI sequences.
  text = text.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, '');
  // Remove 2-byte ESC sequences.
  text = text.replace(/\x1b[@-Z\\-_]/g, '');
  // Normalize CRLF -> LF, resolve bare CR overwrites per line, strip remaining C0 controls.
  text = text.replace(/\r\n/g, '\n');
  const lines = text.split('\n').map((line) =>
    applyCarriageReturn(line)
      // eslint-disable-next-line no-control-regex
      .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, '')
      .replace(/\s+$/g, ''),
  );
  return lines.join('\n');
}

const URL_TOKEN_RE = /https?:\/\/[^\s"'<>`\u2500-\u257f]+/gi;
const URL_CONT_LINE_RE = /^[A-Za-z0-9\-._~:/?#[\]@!$&'()*+,;=%]+$/;
const HYPHEN_CODE_RE = /^[A-Z0-9]{4,5}-[A-Z0-9]{4,5}$/;
const CODE_FRAME_TRIM_RE = /^[\s│┃|`"'[\]()*]+|[\s│┃|`"'[\]()*]+$/g;

function stripCodeFrame(token: string): string {
  return token.replace(CODE_FRAME_TRIM_RE, '');
}

function isLikelyDeviceCode(token: string): boolean {
  const clean = token.trim();
  if (HYPHEN_CODE_RE.test(clean)) {
    // Require at least one digit so hyphenated English words like "ONE-TIME" never match.
    return /\d/.test(clean);
  }
  return false;
}

function isLikelyUnhyphenatedCode(token: string): boolean {
  const clean = token.trim();
  if (!/^[A-Z0-9]{6,12}$/.test(clean)) return false;
  // Require both letters and digits (e.g. Microsoft device codes like AB12CD34E).
  return /[A-Z]/.test(clean) && /\d/.test(clean);
}

/** Joins long OAuth URLs wrapped across consecutive PTY lines (e.g. 80-column Claude/Google URLs). */
function unwrapTerminalUrls(lines: readonly string[]): string[] {
  const result: string[] = [];
  for (let i = 0; i < lines.length; i++) {
    let line = lines[i]!;
    const match = line.match(/(https?:\/\/[^\s"'<>`]+)$/);
    if (match) {
      const urlPart = match[1]!;
      const canWrap =
        line.length >= 60 ||
        urlPart.includes('?') ||
        urlPart.includes('&') ||
        urlPart.includes('%') ||
        urlPart.includes('=');
      if (canWrap) {
        while (i + 1 < lines.length) {
          const next = lines[i + 1]!;
          if (
            !next ||
            /^\s/.test(next) ||
            /\s/.test(next) ||
            /^https?:\/\//i.test(next) ||
            isLikelyDeviceCode(next) ||
            !URL_CONT_LINE_RE.test(next)
          ) {
            break;
          }
          // Stop if the next line looks like a plain prose word or short punctuation.
          if (/^[A-Za-z]+[:.!?]?$/.test(next) && next.length < 18 && !line.endsWith('=') && !line.endsWith('&') && !line.endsWith('%')) {
            break;
          }
          line += next;
          i += 1;
        }
      }
    }
    result.push(line);
  }
  return result;
}

function cleanExtractedUrl(raw: string): string {
  let url = raw.trim();
  while (/[.,;:!?'"`>]$/.test(url)) {
    url = url.slice(0, -1);
  }
  // Strip unmatched trailing closing parens/brackets.
  while (url.endsWith(')') && (url.match(/\(/g)?.length ?? 0) < (url.match(/\)/g)?.length ?? 0)) {
    url = url.slice(0, -1);
  }
  while (url.endsWith(']') && (url.match(/\[/g)?.length ?? 0) < (url.match(/\]/g)?.length ?? 0)) {
    url = url.slice(0, -1);
  }
  return url;
}

function scoreAuthUrl(url: string, agentId: string): number {
  const lower = url.toLowerCase();
  let score = 0;
  if (lower.includes('/codex/device')) score += 20;
  if (lower.includes('/login/device')) score += 20;
  if (lower.includes('/devicelogin')) score += 20;
  if (lower.includes('/device')) score += 12;
  if (lower.includes('/oauth2/') || lower.includes('/oauth/')) score += 15;
  if (lower.includes('authorize')) score += 10;
  if (lower.includes('login') || lower.includes('auth')) score += 6;
  if (agentId === 'codex' && lower.includes('auth.openai.com')) score += 10;
  if (agentId === 'claude' && lower.includes('claude.ai')) score += 10;
  if ((agentId === 'antigravity' || agentId === 'gemini') && lower.includes('accounts.google.com')) score += 10;
  if (agentId === 'grok' && lower.includes('auth.x.ai')) score += 10;
  return score;
}

function extractUrls(
  unwrappedLines: readonly string[],
  agentId: string,
  provider?: SignInProvider,
): { url: string | null; hasUntrustedUrl: boolean } {
  const trusted: string[] = [];
  let sawUntrusted = false;

  for (const line of unwrappedLines) {
    const matches = line.match(URL_TOKEN_RE);
    if (!matches) continue;
    for (const raw of matches) {
      const url = cleanExtractedUrl(raw);
      if (!url) continue;
      if (isTrustedSignInUrl(url, agentId, provider)) {
        if (!trusted.includes(url)) trusted.push(url);
      } else {
        sawUntrusted = true;
      }
    }
  }

  if (trusted.length === 0) {
    return { url: null, hasUntrustedUrl: sawUntrusted };
  }

  // Pick the highest-scoring auth URL (prefer latest on tie so retries/refreshes win).
  let best = trusted[0]!;
  let bestScore = scoreAuthUrl(best, agentId);
  for (let i = 1; i < trusted.length; i++) {
    const candidate = trusted[i]!;
    const score = scoreAuthUrl(candidate, agentId);
    if (score >= bestScore) {
      best = candidate;
      bestScore = score;
    }
  }
  return { url: best, hasUntrustedUrl: false };
}

const LABELED_CODE_PATTERNS: readonly RegExp[] = [
  // Codex / GitHub CLI / Copilot / Grok / generic explicit one-time or device code
  /(?:one-time code|device code|user code|verification code)\s*(?:\([^)]*\))?\s*[:\-]?\s*[`"'\[\(*]*([A-Z0-9]{4,5}-[A-Z0-9]{4,5}|[A-Z0-9]{6,12})\b/i,
  // VS Code tunnel / Microsoft / Copilot: "enter the code AB12CD34E" or "use code 1234-5678"
  /(?:enter (?:the |this )?code|use code|with code)\s*[:\-]?\s*[`"'\[\(*]*([A-Z0-9]{4,5}-[A-Z0-9]{4,5}|[A-Z0-9]{6,12})\b/i,
];

const CODE_PROMPT_LINE_RE =
  /(?:one-time code|device code|user code|verification code|enter (?:the |this )?(?:one-time )?code|copy your (?:one-time )?code)/i;

function extractCode(lines: readonly string[]): string | null {
  // 1. Explicit same-line labeled code (prefer latest occurrence).
  let found: string | null = null;
  for (const line of lines) {
    for (const pattern of LABELED_CODE_PATTERNS) {
      const match = line.match(pattern);
      if (!match) continue;
      const candidate = stripCodeFrame(match[1]!);
      if (isLikelyDeviceCode(candidate) || isLikelyUnhyphenatedCode(candidate)) {
        found = candidate;
      }
    }
  }
  if (found) return found;

  // 2. Prompt line followed within 2 non-empty lines by a standalone code (e.g. Codex).
  for (let i = 0; i < lines.length; i++) {
    if (!CODE_PROMPT_LINE_RE.test(lines[i]!)) continue;
    let checked = 0;
    for (let j = i + 1; j < lines.length && checked < 2; j++) {
      const candidate = stripCodeFrame(lines[j]!);
      if (!candidate) continue;
      checked += 1;
      if (isLikelyDeviceCode(candidate) || isLikelyUnhyphenatedCode(candidate)) {
        return candidate;
      }
    }
  }

  // 3. Generic fallback: standalone hyphenated device code line (e.g. `EG5M-8MQVY`).
  for (let i = lines.length - 1; i >= 0; i--) {
    const candidate = stripCodeFrame(lines[i]!);
    if (isLikelyDeviceCode(candidate)) {
      return candidate;
    }
  }

  return null;
}

function extractExpiresInSeconds(text: string): number | null {
  const match = text.match(
    /expires?\s+in\s+(\d+)\s*(hours?|hrs?|h|minutes?|mins?|m|seconds?|secs?|s)\b/i,
  );
  if (!match) return null;
  const amount = Number(match[1]);
  if (!Number.isFinite(amount) || amount <= 0) return null;
  const unit = match[2]!.toLowerCase();
  if (unit.startsWith('h')) return amount * 3600;
  if (unit.startsWith('m')) return amount * 60;
  return amount;
}

const DEVICE_CODE_CONTEXT_RE =
  /(?:one-time code|device code|user code|to authenticate|use code|enter this one-time)/i;

function extractPastePrompt(lines: readonly string[]): { needsPaste: boolean; pasteKind: PasteKind | null } {
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]!.trim();
    if (!line) continue;

    // Antigravity: "Then paste the authorization code, or the full URL of the page you land on, and press Enter:"
    if (/paste.*authorization code.*full url|code.*or.*full url/i.test(line)) {
      return { needsPaste: true, pasteKind: 'codeOrUrl' };
    }
    // Grok OIDC fallback: "Paste the URL here if it doesn't connect:"
    if (/paste\s+(?:the\s+)?(?:full\s+|redirect\s+|callback\s+)?url(?:\s+here)?/i.test(line)) {
      return { needsPaste: true, pasteKind: 'url' };
    }
    // Claude Code ("Paste code here >", "Paste code here if prompted >"),
    // Antigravity ("Then paste the authorization code from the page:")
    if (/paste\s+(?:the\s+)?(?:authorization\s+|auth\s+|authentication\s+)?code(?:\s+here)?/i.test(line)) {
      return { needsPaste: true, pasteKind: 'code' };
    }
    // Gemini CLI ("Enter the authorization code:") — ignore lines describing browser-side device codes.
    if (
      !DEVICE_CODE_CONTEXT_RE.test(line) &&
      /enter\s+(?:the\s+)?(?:authorization|auth|authentication)\s+code/i.test(line)
    ) {
      return { needsPaste: true, pasteKind: 'code' };
    }
  }
  return { needsPaste: false, pasteKind: null };
}

function extractNeedsEnter(lines: readonly string[]): boolean {
  let sawPressEnter = false;
  for (const line of lines) {
    if (/press\s+enter\s+to\s+open/i.test(line)) {
      sawPressEnter = true;
    } else if (
      sawPressEnter &&
      /(?:open this url|failed opening|waiting for|authentication complete|logged in)/i.test(line)
    ) {
      sawPressEnter = false;
    }
  }
  return sawPressEnter;
}

function extractTailLines(lines: readonly string[], limit = 6): string[] {
  const meaningful = lines
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !/^[-=_~─━═*•·]+$/.test(line));
  return meaningful.slice(-limit);
}

/**
 * Parses raw PTY output from any supported harness or CLI sign-in command into
 * structured card steps, enforcing strict HTTPS + per-provider host validation.
 */
export function parseSignInOutput(
  raw: string,
  agentId: string,
  provider?: SignInProvider,
): ParsedSignInState {
  const clean = stripAnsi(raw);
  const rawLines = clean.split('\n');
  const unwrappedLines = unwrapTerminalUrls(rawLines);

  const { url, hasUntrustedUrl } = extractUrls(unwrappedLines, agentId, provider);
  const code = extractCode(unwrappedLines);
  const expiresInSeconds = extractExpiresInSeconds(clean);
  const { needsPaste, pasteKind } = extractPastePrompt(unwrappedLines);
  const needsEnter = extractNeedsEnter(unwrappedLines);
  const tailLines = extractTailLines(rawLines);

  // Only mark recognized when we have at least one safe interactive control
  // (a verified sign-in URL, a one-time code, or a paste-code prompt).
  const recognized = Boolean(url || code || needsPaste);

  return {
    url,
    hasUntrustedUrl,
    code,
    expiresInSeconds,
    needsPaste,
    pasteKind,
    needsEnter,
    recognized,
    lines: rawLines,
    tailLines,
  };
}
