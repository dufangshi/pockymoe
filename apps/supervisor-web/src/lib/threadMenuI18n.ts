import { getLocale } from '@pockymoe/thread-ui/i18n';

// Web-owned additions to the shared `workbench.*` thread menu copy, following the shared locale.
const messages = {
  ownerOnly: ['只有线程的主人可以共享、重命名或删除它。', 'Only the thread’s owner can share, rename or delete it.'],
} as const;

export function threadMenuText(key: keyof typeof messages): string {
  return messages[key][getLocale() === 'zh-CN' ? 0 : 1];
}
