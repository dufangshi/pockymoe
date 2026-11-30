import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { THEME_AGENT_KEYS } from '@pockymoe/thread-ui';
import { describe, expect, it } from 'vitest';

import { compileThemePack, validatePackFiles } from './pack';

const themesRoot = path.resolve(__dirname, '../../../../../themes');
const root = path.join(themesRoot, 'plum-pocket');
const terminalRoot = path.join(themesRoot, 'terminal');
function files(dir: string, prefix = ''): [string, Uint8Array][] {
  return readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    return statSync(full).isDirectory() ? files(full, `${prefix}${name}/`) : [[`${prefix}${name}`, new Uint8Array(readFileSync(full))] as [string, Uint8Array]];
  });
}

describe('built-in Plum Pocket pack', () => {
  it('validates and compiles with prefixed keyframes and fonts', () => {
    const pack = validatePackFiles(files(root));
    const css = compileThemePack(pack, (p) => `/themes/plum-pocket/${p}?v=test`);
    if (process.env.DUMP_PLUM) writeFileSync(process.env.DUMP_PLUM, css);
    expect(css).not.toContain(':theme');
    expect(css).not.toContain('asset:');
    expect(css).toContain('@keyframes plum-pocket--plum-shell-hop');
    expect(css).toContain('animation: plum-pocket--plum-shell-hop 700ms ease');
    expect(css).toContain('"plum-pocket--Nunito"');
    expect(css).toContain(':root:root:root[data-theme-preset="plum-pocket"]');
    expect(css).toContain('--theme-agent-avatar: url("/themes/plum-pocket/assets/agents/codex.webp?v=test")');
    // Antigravity, Qwen and Kimi have their own mascots; a harness the pack does not list keeps the default one.
    for (const agent of ['antigravity', 'qwen', 'kimi']) expect(css).toContain(`--theme-agent-avatar: url("/themes/plum-pocket/assets/agents/${agent}.webp?v=test")`);
    expect(css).toContain(':root[data-theme-preset="plum-pocket"], :root[data-theme-preset="plum-pocket"] [data-agent] { --theme-agent-avatar: url("/themes/plum-pocket/assets/agents/agent.webp?v=test"); --theme-agent-peek: none; }');
  });
});

describe('built-in Terminal pack', () => {
  it('validates, compiles and provides letter tiles for every canonical harness plus default', () => {
    const pack = validatePackFiles(files(terminalRoot));
    const css = compileThemePack(pack, (p) => `/themes/terminal/${p}?v=test`);
    expect(css).not.toContain(':theme');
    expect(css).not.toContain('asset:');
    expect(css).toContain(':root[data-theme-preset="terminal"], :root[data-theme-preset="terminal"] [data-agent] { --theme-agent-avatar: url("/themes/terminal/assets/agents/agent.svg?v=test"); --theme-agent-peek: none; }');
    for (const key of THEME_AGENT_KEYS) {
      expect(pack.manifest.agents[key]?.avatar).toBe(`assets/agents/${key}.svg`);
      expect(css).toContain(`:root[data-theme-preset="terminal"] [data-agent="${key}"] { --theme-agent-avatar: url("/themes/terminal/assets/agents/${key}.svg?v=test");`);
    }
  });
});
