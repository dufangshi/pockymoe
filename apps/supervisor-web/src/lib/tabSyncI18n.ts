import { getLocale } from '@pockymoe/thread-ui/i18n';

// Why tab sync could not do something, following the shared locale. The
// setting's own copy is in preferencesI18n.ts.
const messages = {
  changed: ['标签刚有改动，没有恢复。请重新查看后再试。', 'The tabs have just changed, so nothing was restored. Check them and try again.'],
  waiting: ['此浏览器还有修改没有同步。', 'This browser still has changes to sync.'],
  offline: ['连接不上 Relay。', 'The Relay cannot be reached.'],
  failed: ['Relay 没有完成这个操作。', 'The Relay did not complete this.'],
  full: ['账号里的标签已达上限。关闭一些标签后再试。', 'The account holds as many tabs as it can. Close some and try again.'],
  missing: ['这个布局已不在历史里。', 'This layout is no longer in the history.'],
  account: ['登录状态已变化。请刷新页面。', 'The signed-in account has changed. Reload the page.'],
  unavailable: ['这个 Relay 还不支持标签同步。', 'This Relay does not support tab sync yet.'],
} as const;

export type TabSyncErrorMessage = keyof typeof messages;
export function tabSyncErrorText(key: TabSyncErrorMessage): string {
  return messages[key][getLocale() === 'zh-CN' ? 0 : 1];
}
