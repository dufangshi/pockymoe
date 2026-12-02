import { readFileSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const WEB_SRC = path.resolve(__dirname, '..');
const REPO_ROOT = path.resolve(WEB_SRC, '..', '..', '..');

const PAIR_FILES = [
  { name: 'gitI18n.ts', file: path.join(WEB_SRC, 'lib/gitI18n.ts') },
  { name: 'pr/text.ts', file: path.join(WEB_SRC, 'components/git/pr/text.ts') },
  { name: 'pr/review/reviewText.ts', file: path.join(WEB_SRC, 'components/git/pr/review/reviewText.ts') },
] as const;

const WORKBENCH_ZH = path.join(REPO_ROOT, 'pockymoe-thread-ui/packages/thread-ui/src/i18n/workbench.zh-CN.ts');
const WORKBENCH_EN = path.join(REPO_ROOT, 'pockymoe-thread-ui/packages/thread-ui/src/i18n/workbench.en.ts');

interface Entry {
  source: string;
  key: string;
  zh: string;
  en: string;
}

function parseTupleMessages(sourceName: string, filePath: string): Entry[] {
  const src = readFileSync(filePath, 'utf8');
  const entries: Entry[] = [];
  const re = /(\w+)\s*:\s*\[\s*'((?:\\'|[^'])*)'\s*,\s*'((?:\\'|[^'])*)'\s*\]/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(src)) !== null) {
    entries.push({
      source: sourceName,
      key: match[1]!,
      zh: match[2]!.replace(/\\'/g, "'"),
      en: match[3]!.replace(/\\'/g, "'"),
    });
  }
  return entries;
}

function parseWorkbenchGitEntries(): Entry[] {
  const zhSrc = readFileSync(WORKBENCH_ZH, 'utf8');
  const enSrc = readFileSync(WORKBENCH_EN, 'utf8');
  const parse = (src: string) => {
    const map = new Map<string, string>();
    const re = /"(workbench\.git[^"]+)"\s*:\s*"((?:\\"|[^"])*)"/g;
    let match: RegExpExecArray | null;
    while ((match = re.exec(src)) !== null) {
      map.set(match[1]!, match[2]!.replace(/\\"/g, '"'));
    }
    return map;
  };
  const zhMap = parse(zhSrc);
  const enMap = parse(enSrc);
  const entries: Entry[] = [];
  for (const [key, zh] of zhMap) {
    entries.push({ source: 'workbench.git*', key, zh, en: enMap.get(key) ?? '' });
  }
  return entries;
}

describe('Git / PR terminology consistency guard (G2-10)', () => {
  const allEntries = [
    ...PAIR_FILES.flatMap(({ name, file }) => parseTupleMessages(name, file)),
    ...parseWorkbenchGitEntries(),
  ];

  it('extracts entries from every Git, PR, and workbench.git* i18n file', () => {
    expect(allEntries.length).toBeGreaterThan(250);
    for (const { name } of PAIR_FILES) {
      expect(allEntries.some(e => e.source === name)).toBe(true);
    }
    expect(allEntries.some(e => e.source === 'workbench.git*')).toBe(true);
  });

  it('forbids banned Chinese synonyms across all 12 terminology groups', () => {
    const violations: string[] = [];

    // Exact allowlists for legitimate non-banned contexts:
    const WORKSPACE_ZH_KEYS = new Set([
      'gitI18n.ts:workspaceRepoBadge',
      // The Pockymoe workspace (the folder the owner chose), not a Git checkout.
      'gitI18n.ts:workspaceNotGitRepo',
      'gitI18n.ts:workspaceReposHeading',
      'gitI18n.ts:workspaceRepoSource',
      'pr/text.ts:cloneDesc',
      'pr/review/reviewText.ts:noRepositories',
      'pr/review/reviewText.ts:guideWorkspace',
    ]);
    const WORKTREE_PAREN_KEYS = new Set([
      'gitI18n.ts:graphWorktreeOverview',
      'gitI18n.ts:graphWorktreesHeader',
    ]);
    const PULL_REQUEST_HEADING_KEYS = new Set([
      'pr/text.ts:title',
      'pr/review/reviewText.ts:page',
    ]);

    const alwaysBannedZh: Array<[string, RegExp]> = [
      ['分离头指针 / 分离 HEAD / 分离的 HEAD (use 游离 HEAD)', /分离头指针|分离的?\s*HEAD/],
      ['工作副本 / 主副本 / 该副本 / 同一个副本 / 本地检出 (use 工作目录)', /工作副本|主副本|该副本|同一个副本|本地检出/],
      ['暂存到储藏区 / 恢复储藏 (use 储藏 / 弹出储藏)', /暂存到储藏|恢复储藏/],
      ['审阅 (use 评审)', /审阅/],
      ['提交 ID (use 提交哈希)', /提交\s*ID/],
      ['更改 (use 改动)', /更改/],
      ['未暂存的?修改 / 已修改文件 (use 改动)', /未暂存的?修改|已修改文件|手动做的修改|未提交的修改/],
      ['强制推送（带租约）(use 安全强制推送（--force-with-lease）)', /强制推送（带租约）/],
      ['正文 (use 描述)', /正文/],
      ['在托管服务上打开 (use 在浏览器打开)', /在托管服务上打开/],
      ['基准版本 (use 基准分支)', /基准版本/],
    ];

    for (const entry of allEntries) {
      const id = `${entry.source}:${entry.key}`;
      for (const [rule, pattern] of alwaysBannedZh) {
        if (pattern.test(entry.zh)) {
          violations.push(`${id}: "${entry.zh}" violates ${rule}`);
        }
      }
      if (/工作区/.test(entry.zh) && !WORKSPACE_ZH_KEYS.has(id)) {
        violations.push(`${id}: "${entry.zh}" uses 工作区 for a Git working directory (use 工作目录)`);
      }
      if (/worktree/i.test(entry.zh) && !WORKTREE_PAREN_KEYS.has(id)) {
        violations.push(`${id}: "${entry.zh}" leaks "worktree" outside the History overview title`);
      }
      if (/拉取请求/.test(entry.zh) && !PULL_REQUEST_HEADING_KEYS.has(id)) {
        violations.push(`${id}: "${entry.zh}" uses 拉取请求 outside the first heading (use PR)`);
      }
      // PR open state must be 开放中 (not bare 开放 or verb 打开).
      if (['pr/text.ts:open', 'pr/text.ts:stateOpen', 'pr/review/reviewText.ts:open', 'pr/review/reviewText.ts:stateOpenFilter'].includes(id)) {
        if (entry.zh !== '开放中') {
          violations.push(`${id}: "${entry.zh}" must be 开放中`);
        }
      }
    }

    expect(violations).toEqual([]);
  });

  it('forbids banned English synonyms across Git, PR, and workbench.git* strings', () => {
    const violations: string[] = [];
    const WORKTREE_EN_KEYS = new Set([
      'gitI18n.ts:graphWorktreeOverview',
      'gitI18n.ts:graphWorktreesHeader',
    ]);
    const PULL_REQUEST_EN_ALLOWED = new Set([
      'pr/text.ts:title',
      'pr/text.ts:tokenScopesGithub',
      'pr/review/reviewText.ts:page',
    ]);

    const alwaysBannedEn: Array<[string, RegExp]> = [
      ['working copy / working tree / local checkout (use working directory)', /\b(working copy|working copies|working tree|local checkout)\b/i],
      ['commit ID / commit SHA (use commit hash)', /\b(commit ID|commit SHA)\b/],
      ['Base revision (use Base branch)', /\bBase revision\b/],
      ['Open on host (use Open in browser)', /\bOpen on host\b/],
      ['force-pushes them with a lease (use --force-with-lease)', /with a lease/i],
    ];

    for (const entry of allEntries) {
      const id = `${entry.source}:${entry.key}`;
      for (const [rule, pattern] of alwaysBannedEn) {
        if (pattern.test(entry.en)) {
          violations.push(`${id}: "${entry.en}" violates ${rule}`);
        }
      }
      if (/\bworktrees?\b/i.test(entry.en) && !WORKTREE_EN_KEYS.has(id)) {
        violations.push(`${id}: "${entry.en}" uses worktree outside the History overview title`);
      }
      if (/\bpull requests?\b/i.test(entry.en) && !PULL_REQUEST_EN_ALLOWED.has(id)) {
        violations.push(`${id}: "${entry.en}" uses pull request outside the first heading (use PR)`);
      }
    }

    expect(violations).toEqual([]);
  });
});
