import { beforeEach, expect, it, vi } from 'vitest';
import { loadExportSnapshot, loadExportSnapshotReport } from './transcriptExport';
import { downloadThreadImage, downloadWorkspaceFile, fetchThreadDetail, fetchThreadTurnDetail } from './api';

vi.mock('./api', () => ({ downloadThreadImage: vi.fn(), downloadWorkspaceFile: vi.fn(), fetchThreadDetail: vi.fn(), fetchThreadTurnDetail: vi.fn() }));
beforeEach(() => vi.clearAllMocks());

it.each([false, true])('copies only local raster images from visible Markdown, once per file (prose %s)', async prose => {
  const text = [
    '![plot](/work/report/plot%201.png) [zoom](./plot%201.png) [other][file]',
    '[file]: other.jpg',
    '`[example](secret.png)` [outside](../private.png) [web](https://example.org/file.png)',
    '```md\n![sample](secret.png)\n```',
    '[unused]: private.png',
    '[document](notes.md) [missing](missing.png) [invalid](invalid.png) [remote](//server/a.png)',
  ].join('\n\n');
  vi.mocked(fetchThreadDetail).mockResolvedValue({ workspace: { id: 'ws', absPath: '/work/report' }, thread: { title: 'Plots' }, turns: [
    { id: 'turn', status: 'completed', items: [
      { kind: 'commandExecution', text: '![hidden](hidden.png)' },
      { kind: 'agentMessage', id: 'note', text: '[progress](progress.png)' },
      { kind: 'agentMessage', id: 'final', text },
    ] },
  ] } as never);
  vi.mocked(downloadWorkspaceFile).mockImplementation(async (_workspace, { path }) => {
    if (path === 'missing.png') throw new Error('gone');
    const bytes = path === 'invalid.png' ? [65] : path === 'other.jpg' ? [255,216,255] : [137,80,78,71,13,10,26,10];
    return { blob: new Blob([new Uint8Array(bytes)]), filename: path };
  });
  const { snapshot, omittedImages } = await loadExportSnapshotReport('thread', { mode: 'latest' }, false, { prose });
  const calls = vi.mocked(downloadWorkspaceFile).mock.calls;
  expect(calls.map(args => args[1].path).sort()).toEqual(['invalid.png', 'missing.png', 'other.jpg', 'plot 1.png', ...(prose ? ['progress.png'] : [])]);
  expect(calls.every(args => args[0] === 'ws' && args[4] === 'thread')).toBe(true);
  expect(omittedImages).toBe(2);
  expect(snapshot.images?.['other.jpg']).toMatch(/^data:image\/jpeg;base64,/);
  expect(Object.values(snapshot.images!)).toHaveLength(prose ? 3 : 2);
  expect(Object.values(snapshot.imageAliases!)).toHaveLength(1);
});

it('keeps later small files when a workspace image exceeds the sharing budget', async () => {
  vi.mocked(fetchThreadDetail).mockResolvedValue({ workspace: { id: 'ws', absPath: '/work' }, thread: { title: 'Plots' }, turns: [
    { id: 'turn', status: 'completed', items: [{ kind: 'agentMessage', id: 'final', text: '[small](small.png) ![large](large.png)' }] },
  ] } as never);
  vi.mocked(downloadWorkspaceFile).mockImplementation(async (_workspace, { path }, _device, signal, _thread, progress) => {
    if (path === 'large.png') {
      progress?.(0, 11 * 1024 * 1024);
      if (signal?.aborted) throw new Error('cancelled');
    }
    return { blob: new Blob([new Uint8Array([137,80,78,71,13,10,26,10])]), filename: path };
  });
  const report = await loadExportSnapshotReport('thread', { mode: 'latest' }, false, { prose: true });
  expect(report.omittedImages).toBe(1);
  expect(Object.keys(report.snapshot.images!)).toEqual(['small.png']);
});

it('hydrates deferred messages and embeds each attachment through the authenticated download API', async () => {
  vi.mocked(fetchThreadDetail).mockResolvedValue({ thread: { title: 'Photo review' }, totalTurnCount: 1,
    turns: [{ id: 'turn', hasDeferredItems: true, items: [] }] } as never);
  vi.mocked(fetchThreadTurnDetail).mockResolvedValue({ id: 'turn', status: 'completed', items: [
    { id: 'prompt', kind: 'userMessage', text: '[PHOTO ./photo.png] [PHOTO ./photo.png]' },
    { id: 'reply', kind: 'agentMessage', text: 'The image looks good.' },
  ] } as never);
  vi.mocked(downloadThreadImage).mockResolvedValue(new Blob(['image'], { type: 'image/png' }));
  const snapshot = await loadExportSnapshot('thread', { format: 'html', mode: 'latest', limit: 10 });
  expect(fetchThreadTurnDetail).toHaveBeenCalledWith('thread', 'turn');
  expect(downloadThreadImage).toHaveBeenCalledExactlyOnceWith('thread', './photo.png');
  expect(snapshot.images?.['./photo.png']).toBe('data:image/png;base64,aW1hZ2U=');
  expect(snapshot.turns[0]?.messages.map(m => m.text)).toContain('The image looks good.');
});

it('does not download PHOTO syntax examples in assistant replies as attachments', async () => {
  const reply = 'Use `[PHOTO …]` or `[PHOTO ./.temp/threads/…/image.png]` to describe the syntax.';
  vi.mocked(fetchThreadDetail).mockResolvedValue({ thread: { title: 'Photo syntax' }, totalTurnCount: 1,
    turns: [{ id: 'turn', status: 'completed', items: [
      { id: 'prompt', kind: 'userMessage', text: 'Explain photos [PHOTO ./real.png]' },
      { id: 'reply', kind: 'agentMessage', text: reply },
    ] }] } as never);
  vi.mocked(downloadThreadImage).mockResolvedValue(new Blob(['image'], { type: 'image/png' }));
  const snapshot = await loadExportSnapshot('thread', { mode: 'latest', limit: 10 });
  expect(downloadThreadImage).toHaveBeenCalledExactlyOnceWith('thread', './real.png');
  expect(Object.keys(snapshot.images!)).toEqual(['./real.png']);
  expect(snapshot.turns[0]?.messages[1]?.text).toBe(reply);
});

it.each(['turn',null])('exports every standalone switch anchored at %s', async (anchor) => {
  const switches = ['one','two'].map(id => ({id,kind:'harnessSwitch',text:'switch',afterTurnId:anchor,harnessSwitch:{fromAgentId:'codex',agentId:'claude',turns:1}}));
  vi.mocked(fetchThreadDetail).mockResolvedValue({thread:{title:'Switches'},turns:anchor ? [{id:'turn',status:'completed',items:[]}] : [],harnessSwitches:switches} as never);
  const snapshot=await loadExportSnapshot('thread',{mode:'latest',limit:10});
  expect(snapshot.harnessSwitches).toEqual(switches);
  expect(snapshot.turnCount).toBe(anchor ? 1 : 0);
});

it('leaves out images that cannot be read and counts them instead of failing', async () => {
  vi.mocked(fetchThreadDetail).mockResolvedValue({ thread: { title: 'Fork' }, totalTurnCount: 1,
    turns: [{ id: 'turn', status: 'completed', items: [
      { id: 'prompt', kind: 'userMessage', text: '[PHOTO ./.temp/threads/other/a.png] [PHOTO ./.temp/threads/own/b.png]' },
    ] }] } as never);
  vi.mocked(downloadThreadImage).mockImplementation(async (_id, path) => {
    if (path.includes('/other/')) throw new Error('image is not an attachment of this thread');
    return new Blob(['image'], { type: 'image/png' });
  });
  const { snapshot, omittedImages } = await loadExportSnapshotReport('thread', { mode: 'latest', limit: 10 });
  expect(omittedImages).toBe(1);
  expect(Object.keys(snapshot.images!)).toEqual(['./.temp/threads/own/b.png']);
});
