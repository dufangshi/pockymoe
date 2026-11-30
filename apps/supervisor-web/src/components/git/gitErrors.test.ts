import { describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ApiError } from '../../lib/api';
import { cleanGitStderr, formatGitError, isDeviceOfflineError } from './gitErrors';

describe('gitErrors', () => {
  it('detects relay/network offline errors and translates them cleanly', () => {
    setLocale('zh-CN');
    const err = new ApiError(503, { code: 'service_unavailable', message: 'Device is offline' });
    expect(isDeviceOfflineError(err)).toBe(true);
    const formatted = formatGitError(err, { deviceLabel: 'MacBook Pro' });
    expect(formatted.kind).toBe('offline');
    expect(formatted.title).toBe('设备「MacBook Pro」已离线');
    expect(formatted.title).not.toContain('Error:');
    expect(formatted.details).toBe('Device is offline');
  });

  it('maps rejected push (including after partial commit), diverged pull, worktree conflict, hook, and generate failures without duplicating stderr', () => {
    setLocale('zh-CN');
    const rejected = formatGitError(
      new Error('Git operation failed: To /home/ubuntu/origin.git\n ! [rejected] main -> main (fetch first)'),
      { action: 'commitAndPush', commitSucceededOid: 'b635c001234' },
    );
    expect(rejected.kind).toBe('rejectedPush');
    expect(rejected.title).toBe('本地提交已完成（b635c00），但推送被远程拒绝');
    expect(rejected.title).not.toContain('/home/ubuntu');
    expect(rejected.details).toContain('[rejected]');

    const diverged = formatGitError(new Error('Error: Git operation failed: fatal: Not possible to fast-forward, aborting.'));
    expect(diverged.kind).toBe('diverged');
    expect(diverged.title).toBe('无法快进拉取');

    const wt = formatGitError(new Error("fatal: 'feat/search' is already used by worktree at '/tmp/wt'"));
    expect(wt.kind).toBe('worktreeInUse');
    expect(wt.title).toBe('分支已在其他工作目录中检出');

    const gen = formatGitError(new Error('one-shot text generation failed'), { action: 'generate' });
    expect(gen.kind).toBe('generate');
    expect(gen.title).toBe('生成提交说明失败');

    expect(cleanGitStderr('Error: Error: Git operation failed: bad ref')).toBe('bad ref');
  });

  it('G2-03: formats stash pop conflict in plain language while keeping raw stdout in details', () => {
    const raw = 'Git operation failed: Auto-merging src/app.ts\nCONFLICT (content): Merge conflict in src/app.ts\nOn branch main\nThe stash entry is kept in case you need it again.';
    setLocale('zh-CN');
    const zh = formatGitError(new Error(raw), { action: 'stashPop' });
    expect(zh.kind).toBe('stashPopConflict');
    expect(zh.title).toContain('拉取已完成');
    expect(zh.body).toContain('储藏');
    expect(zh.body).toContain('冲突');
    expect(zh.details).toContain('CONFLICT (content)');
    expect(zh.details).toContain('The stash entry is kept');

    setLocale('en');
    const en = formatGitError(new Error(raw), { action: 'stashPop' });
    expect(en.kind).toBe('stashPopConflict');
    expect(en.title).toContain('conflicted');
    expect(en.body).toContain('safely kept in the stash');
    expect(en.details).toContain('CONFLICT (content)');
  });
});
