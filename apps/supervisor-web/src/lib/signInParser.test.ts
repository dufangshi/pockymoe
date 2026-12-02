import { describe, expect, it } from 'vitest';
import {
  displaySignInUrl,
  isTrustedSignInUrl,
  parseSignInOutput,
  stripAnsi,
} from './signInParser';

describe('stripAnsi', () => {
  it('strips CSI colors, OSC titles, and resolves bare carriage-return spinners', () => {
    const raw =
      '\x1b]0;codex login\x07\x1b[32mStarting...\r\x1b[1mOpen\x1b[0m https://auth.openai.com/codex/device\r\n';
    expect(stripAnsi(raw)).toBe('Open https://auth.openai.com/codex/device\n');
  });

  it('preserves OSC 8 hyperlink URLs when the label hides the link', () => {
    const raw =
      'Click \x1b]8;;https://auth.openai.com/codex/device\x07Sign in here\x1b]8;;\x07 to continue';
    expect(stripAnsi(raw)).toBe(
      'Click Sign in here https://auth.openai.com/codex/device to continue',
    );
  });

  it('does not duplicate OSC 8 URLs when the label already contains the URL', () => {
    const raw =
      '\x1b]8;;https://github.com/login/device\x07https://github.com/login/device\x1b]8;;\x07';
    expect(stripAnsi(raw)).toBe('https://github.com/login/device');
  });
});

describe('isTrustedSignInUrl (anti-phishing)', () => {
  it('accepts known HTTPS provider hosts', () => {
    expect(isTrustedSignInUrl('https://auth.openai.com/codex/device', 'codex')).toBe(true);
    expect(isTrustedSignInUrl('https://claude.ai/oauth/authorize?client_id=abc', 'claude')).toBe(true);
    expect(isTrustedSignInUrl('https://accounts.google.com/o/oauth2/v2/auth?x=1', 'antigravity')).toBe(true);
    expect(isTrustedSignInUrl('https://accounts.google.com/o/oauth2/v2/auth?x=1', 'gemini')).toBe(true);
    expect(isTrustedSignInUrl('https://github.com/login/device', 'copilot')).toBe(true);
    expect(isTrustedSignInUrl('https://github.com/login/device', 'github-cli')).toBe(true);
    expect(isTrustedSignInUrl('https://auth.x.ai/oauth2/authorize', 'grok')).toBe(true);
    expect(isTrustedSignInUrl('https://authenticator.cursor.sh/login', 'cursor')).toBe(true);
    expect(isTrustedSignInUrl('https://app.opencode.ai/device', 'opencode')).toBe(true);
    expect(isTrustedSignInUrl('https://github.com/login/device', 'vscode-tunnel', 'github')).toBe(true);
    expect(isTrustedSignInUrl('https://microsoft.com/devicelogin', 'vscode-tunnel', 'microsoft')).toBe(true);
  });

  it('rejects non-HTTPS, lookalike hosts, embedded userinfo, wrong provider, and unknown harnesses', () => {
    expect(isTrustedSignInUrl('http://auth.openai.com/codex/device', 'codex')).toBe(false);
    expect(isTrustedSignInUrl('javascript:alert(1)', 'codex')).toBe(false);
    expect(isTrustedSignInUrl('https://auth.openai.com.evil.example/codex/device', 'codex')).toBe(false);
    expect(isTrustedSignInUrl('https://auth.openai.com@evil.example/codex/device', 'codex')).toBe(false);
    expect(isTrustedSignInUrl('https://evil.example/oauth/authorize', 'claude')).toBe(false);
    expect(isTrustedSignInUrl('https://github.com/login/device', 'codex')).toBe(false);
    expect(isTrustedSignInUrl('https://microsoft.com/devicelogin', 'vscode-tunnel', 'github')).toBe(false);
    expect(isTrustedSignInUrl('https://github.com/login/device', 'vscode-tunnel', 'microsoft')).toBe(false);
    expect(isTrustedSignInUrl('https://auth.openai.com/codex/device', 'unknown-agent')).toBe(false);
  });
});

describe('parseSignInOutput across real CLI wordings', () => {
  it('parses Codex device-auth wording from the owner screenshot', () => {
    const output = [
      'Welcome to Codex [v0.117.0]',
      'OpenAI\'s command-line coding agent',
      '',
      'Follow these steps to sign in with ChatGPT using device code authorization:',
      '',
      '1. Open this link in your browser and sign in to your account',
      '   \x1b[36mhttps://auth.openai.com/codex/device\x1b[0m',
      '',
      '2. Enter this one-time code \x1b[2m(expires in 15 minutes)\x1b[0m',
      '   \x1b[1;33mEG5M-8MQVY\x1b[0m',
      '',
      'Device codes are a common phishing target. Never share this code.',
    ].join('\r\n');

    const parsed = parseSignInOutput(output, 'codex');
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe('https://auth.openai.com/codex/device');
    expect(parsed.hasUntrustedUrl).toBe(false);
    expect(parsed.code).toBe('EG5M-8MQVY');
    expect(parsed.expiresInSeconds).toBe(900);
    expect(parsed.needsPaste).toBe(false);
    expect(parsed.needsEnter).toBe(false);
  });

  it('parses Claude Code wrapped OAuth URL and paste prompt', () => {
    const part1 = 'https://claude.ai/oauth/authorize?code=true&client_id=9d1c250a-e61b-44d9-88ed-';
    const part2 = '5944d1962f5e&response_type=code&redirect_uri=https%3A%2F%2Fconsole.anthropic.com';
    const part3 = '%2Foauth%2Fcode%2Fcallback&scope=org%3Acreate_api_key&state=xyz123';
    const output = [
      "Browser didn't open? Use the URL below to sign in",
      '',
      part1,
      part2,
      part3,
      '',
      'Paste code here if prompted >',
    ].join('\n');

    const parsed = parseSignInOutput(output, 'claude');
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe(`${part1}${part2}${part3}`);
    expect(parsed.code).toBeNull();
    expect(parsed.needsPaste).toBe(true);
    expect(parsed.pasteKind).toBe('code');
  });

  it('parses Antigravity (`agy acp --login`) Google OAuth URL and code-or-URL paste prompt', () => {
    const output = [
      'Open the following URL in your local browser to authenticate:',
      'https://accounts.google.com/o/oauth2/v2/auth?client_id=12345.apps.googleusercontent.com&redirect_uri=http%3A%2F%2Flocalhost%3A8085&response_type=code',
      '',
      'Then paste the authorization code, or the full URL of the page you land on, and press Enter:',
    ].join('\n');

    const parsed = parseSignInOutput(output, 'antigravity');
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe(
      'https://accounts.google.com/o/oauth2/v2/auth?client_id=12345.apps.googleusercontent.com&redirect_uri=http%3A%2F%2Flocalhost%3A8085&response_type=code',
    );
    expect(parsed.code).toBeNull();
    expect(parsed.needsPaste).toBe(true);
    expect(parsed.pasteKind).toBe('codeOrUrl');
  });

  it('parses Gemini CLI (`NO_BROWSER=true gemini`) Google OAuth URL and authorization code prompt', () => {
    const output = [
      'Please visit the following URL to authorize the application:',
      'https://accounts.google.com/o/oauth2/v2/auth?access_type=offline&client_id=681255809395&response_type=code',
      'Enter the authorization code:',
    ].join('\n');

    const parsed = parseSignInOutput(output, 'gemini');
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe(
      'https://accounts.google.com/o/oauth2/v2/auth?access_type=offline&client_id=681255809395&response_type=code',
    );
    expect(parsed.needsPaste).toBe(true);
    expect(parsed.pasteKind).toBe('code');
  });

  it('parses GitHub CLI (`gh auth login --web`) code, URL, and Enter requirement', () => {
    const output = [
      '! First copy your one-time code: 1A2B-3C4D',
      'Press Enter to open https://github.com/login/device in your browser...',
    ].join('\n');

    const parsed = parseSignInOutput(output, 'github-cli');
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe('https://github.com/login/device');
    expect(parsed.code).toBe('1A2B-3C4D');
    expect(parsed.needsEnter).toBe(true);
    expect(parsed.needsPaste).toBe(false);

    // Once Enter was sent and gh moved on to waiting/opening, needsEnter clears.
    const afterEnter = `${output}\nFailed opening a web browser at https://github.com/login/device\nPlease try entering the URL in your browser manually`;
    expect(parseSignInOutput(afterEnter, 'github-cli').needsEnter).toBe(false);
  });

  it('parses GitHub Copilot CLI device flow', () => {
    const output =
      'To sign in, use a web browser to open the page https://github.com/login/device and enter the code F4C9-82A1 to authenticate.';
    const parsed = parseSignInOutput(output, 'copilot');
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe('https://github.com/login/device');
    expect(parsed.code).toBe('F4C9-82A1');
    expect(parsed.needsPaste).toBe(false);
  });

  it('parses Grok device-code and OIDC URL-paste fallback flows', () => {
    const device = parseSignInOutput(
      'Visit https://auth.x.ai/device and enter user code: XK92-4MNP (expires in 10 minutes)',
      'grok',
    );
    expect(device.url).toBe('https://auth.x.ai/device');
    expect(device.code).toBe('XK92-4MNP');
    expect(device.expiresInSeconds).toBe(600);
    expect(device.needsPaste).toBe(false);

    const oidc = parseSignInOutput(
      [
        'Open this URL to sign in:',
        'https://auth.x.ai/oauth2/authorize?client_id=grok&state=abc',
        "Paste the URL here if it doesn't connect:",
      ].join('\n'),
      'grok',
    );
    expect(oidc.url).toBe('https://auth.x.ai/oauth2/authorize?client_id=grok&state=abc');
    expect(oidc.needsPaste).toBe(true);
    expect(oidc.pasteKind).toBe('url');
  });

  it('parses Cursor sign-in URL cleanly', () => {
    const parsed = parseSignInOutput(
      'Open this link to sign in to Cursor:\nhttps://authenticator.cursor.sh/login?challenge=abc123',
      'cursor',
    );
    expect(parsed.recognized).toBe(true);
    expect(parsed.url).toBe('https://authenticator.cursor.sh/login?challenge=abc123');
    expect(parsed.code).toBeNull();
  });

  it('parses VS Code tunnel for both GitHub and Microsoft device logins', () => {
    const gh = parseSignInOutput(
      'To grant access to the server, please log into https://github.com/login/device and use code 9F2E-1B4C',
      'vscode-tunnel',
      'github',
    );
    expect(gh.url).toBe('https://github.com/login/device');
    expect(gh.code).toBe('9F2E-1B4C');

    const ms = parseSignInOutput(
      'To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code AB12CD34E to authenticate.',
      'vscode-tunnel',
      'microsoft',
    );
    expect(ms.url).toBe('https://microsoft.com/devicelogin');
    expect(ms.code).toBe('AB12CD34E');
  });

  it('handles OpenCode interactive menu as unrecognized fallback, then recognizes provider device flow', () => {
    const menu = parseSignInOutput(
      'Select provider\n> OpenAI\n  Anthropic\n  GitHub Copilot\n',
      'opencode',
    );
    expect(menu.recognized).toBe(false);
    expect(menu.url).toBeNull();
    expect(menu.code).toBeNull();
    expect(menu.hasUntrustedUrl).toBe(false);

    const afterSelect = parseSignInOutput(
      'Go to: https://auth.openai.com/codex/device\nEnter code: Q7W8-9E2R\n',
      'opencode',
    );
    expect(afterSelect.recognized).toBe(true);
    expect(afterSelect.url).toBe('https://auth.openai.com/codex/device');
    expect(afterSelect.code).toBe('Q7W8-9E2R');
  });

  it('handles codes framed inside Unicode box-drawing borders', () => {
    const boxed = [
      '┌──────────────────────────────────────────┐',
      '│ https://auth.openai.com/codex/device     │',
      '│ Enter this one-time code:                │',
      '│   EG5M-8MQVY                             │',
      '└──────────────────────────────────────────┘',
    ].join('\n');
    const parsed = parseSignInOutput(boxed, 'codex');
    expect(parsed.url).toBe('https://auth.openai.com/codex/device');
    expect(parsed.code).toBe('EG5M-8MQVY');
  });

  it('refuses to promote untrusted or non-HTTPS URLs and flags hasUntrustedUrl', () => {
    const httpOnly = parseSignInOutput(
      'Open http://auth.openai.com/codex/device to sign in.',
      'codex',
    );
    expect(httpOnly.url).toBeNull();
    expect(httpOnly.hasUntrustedUrl).toBe(true);
    expect(httpOnly.recognized).toBe(false);

    const phishing = parseSignInOutput(
      'Open https://evil-phish.example/codex/device to sign in.',
      'codex',
    );
    expect(phishing.url).toBeNull();
    expect(phishing.hasUntrustedUrl).toBe(true);
    expect(phishing.recognized).toBe(false);
  });

  it('extracts meaningful tailLines without decorative separator rules', () => {
    const output = [
      'Starting login...',
      '────────────────────',
      'Error: network timeout contacting auth.openai.com',
      'Exit status 1',
      '',
    ].join('\n');
    const parsed = parseSignInOutput(output, 'codex');
    expect(parsed.tailLines).toEqual([
      'Starting login...',
      'Error: network timeout contacting auth.openai.com',
      'Exit status 1',
    ]);
  });
});

describe('displaySignInUrl', () => {
  it('shows host and path concisely without noisy query parameters', () => {
    expect(displaySignInUrl('https://auth.openai.com/codex/device')).toBe(
      'auth.openai.com/codex/device',
    );
    expect(
      displaySignInUrl(
        'https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&scope=email',
      ),
    ).toBe('accounts.google.com/o/oauth2/v2/auth');
  });
});
