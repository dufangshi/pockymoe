import { getLocale } from '@pockymoe/thread-ui/i18n';

// Web-owned settings copy (Preferences, Notifications, Device) that follows the
// shared locale without changing the pinned shared UI bundle.
const messages = {
  // Text size is kept in localStorage: this browser, not the device (§15 save scope).
  textSizeHint: ['调整对话、输入框和活动文字的大小，立即生效。', 'Adjust conversation, composer and activity text. Changes apply immediately.'],
  textSizeScope: ['保存在此浏览器。', 'Saved in this browser.'],
  // §13: the agent is 「智能体」 in Chinese copy.
  timelineHint: ['已完成的轮次只显示回答。关闭后保留智能体的过程叙述，操作仍折叠。', "Fold completed turns to their answer. Off: keep the agent's narration, with its work folded."],
  shortcutSaved: ['已保存', 'Saved'],
  // The first account read failed: the choices stay locked until Retry reads them.
  shortcutUnread: ['没有读到账号里的选择。', "Couldn't read your account's choice."],
  // Shared devices are set by their owners: the scope is the reader's own devices.
  noDevicesYet: ['还没有自己的设备', 'No devices of your own yet'],
  passcodeMinimum: ['至少 4 个字符。', 'At least 4 characters.'],
} as const;

export type PreferencesMessage = keyof typeof messages;
export function preferencesText(key: PreferencesMessage): string {
  return messages[key][getLocale() === 'zh-CN' ? 0 : 1];
}
