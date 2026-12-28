import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { THEME_AGENT_KEYS } from '@pockymoe/thread-ui';
import { describe, expect, it } from 'vitest';

import { compileThemePack, readThemePackArchive, validatePackFiles } from './pack';

const themesRoot = path.resolve(__dirname, '../../../../../themes');
const archive = path.join(themesRoot, 'archive');
const terminalRoot = path.join(themesRoot, 'terminal');
function files(dir: string, prefix = ''): [string, Uint8Array][] {
  return readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    return statSync(full).isDirectory() ? files(full, `${prefix}${name}/`) : [[`${prefix}${name}`, new Uint8Array(readFileSync(full))] as [string, Uint8Array]];
  });
}

// Archived packs are not maintained; that they can still be imported is all this keeps.
describe('archived packs', () => {
  it.each(readdirSync(archive))('%s can be imported', async (name) => {
    const pack = await readThemePackArchive(new Uint8Array(readFileSync(path.join(archive, name))));
    expect(`${pack.manifest.id}.pockytheme`).toBe(name);
    expect(readdirSync(themesRoot)).not.toContain(pack.manifest.id);
    expect(compileThemePack(pack, () => 'about:invalid')).toContain(`:root[data-theme-preset="${pack.manifest.id}"]`);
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
