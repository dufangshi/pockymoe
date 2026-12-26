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
  templates: ['模板', 'Templates'],
  templatesHint: ['管理此设备上供智能体创建线程的运行配置。', 'Manage settings agents can use to start threads on this device.'],
  templatesScope: ['模板不指定线程名或任务。通过命令行创建的线程使用完全访问权限。', 'Templates don’t set the thread name or task. Threads created from the CLI use full access.'],
  templateEmpty: ['此设备还没有模板。', 'No templates on this device yet.'],
  templateAdd: ['新建模板', 'New template'],
  templateEdit: ['编辑模板', 'Edit template'],
  templateDelete: ['删除模板', 'Delete template'],
  templateDeleteHint: ['只从此设备删除，不影响已创建的线程。', 'Remove it from this device only. Existing threads won’t change.'],
  templateName: ['模板名', 'Template name'],
  templateDescription: ['一句话描述用途', 'One-line description'],
  templateAgent: ['选择 Harness', 'Choose a harness'],
  templateMissing: ['此设备未提供所选配置，请重新选择。', 'This device doesn’t offer the saved selection. Choose another option.'],
  templateRefresh: ['刷新模板', 'Refresh templates'],
  templateSource: ['从其他设备同步', 'Sync from another device'],
  templateSyncHint: ['选择自己的在线设备，逐个复制模板。模型、插件和登录信息不会同步。', 'Choose one of your online devices to copy individual templates. Models, plugins and sign-ins aren’t copied.'],
  templateReplace: ['替换同名模板？', 'Replace the existing template?'],
  templateReplaceHint: ['将覆盖此设备上的同名模板，不影响已创建的线程。', 'This replaces the template on this device. Existing threads won’t change.'],
  templateSynced: ['已同步', 'Up to date'],
  templateRemoved: ['已删除', 'Deleted'],
  templateOffline: ['离线', 'Offline'],
} as const;

export type PreferencesMessage = keyof typeof messages;
export function preferencesText(key: PreferencesMessage): string {
  return messages[key][getLocale() === 'zh-CN' ? 0 : 1];
}
