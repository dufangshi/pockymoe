import { expect, it } from 'vitest';
import { localTemplate, templateChanges, templateUpToDate, type ThreadTemplate } from './threadTemplates';

const item: ThreadTemplate = { id: 'a', name: 'Research', description: '', prompt: '', provider: 'acp', agentId: 'codex', model: 'default', reasoningEffort: null, runMode: null };

it('treats an absent field from an older device as not set', () => {
  const older = { ...item };
  delete older.prompt;
  expect(templateChanges(older, item)).toEqual({});
  expect(templateChanges({ ...item, prompt: 'x', model: 'm' }, item)).toEqual({ prompt: null, model: 'default' });
});

it('finds the copy, the original or the same template, and never an unrelated one of that name', () => {
  const copy = { ...item, id: 'copy', name: 'Mine', source: { deviceId: 'away', deviceName: 'Away', templateId: 'a' } };
  const unrelated = { ...item, id: 'other', model: 'else' };
  const list = (templates: ThreadTemplate[]) => ({ deviceId: 'here', templates });
  expect(localTemplate(list([unrelated, copy]), item, 'away')).toBe(copy);
  expect(templateUpToDate(copy, item)).toBe(true);
  expect(localTemplate(list([unrelated]), item, 'away')).toBeUndefined();
  expect(localTemplate(list([unrelated]), { ...item, source: { deviceId: 'here', deviceName: 'Here', templateId: 'other' } }, 'away')).toBe(unrelated);
  const twin = { ...item, id: 'twin' };
  expect(localTemplate(list([twin]), item, 'away')).toBe(twin);
});
