import { getLocale } from '@pockymoe/thread-ui/i18n';

// Web-owned settings copy (Preferences, Notifications, Device) that follows the
// shared locale without changing the pinned shared UI bundle.
const messages = {
  portsHint: ['管理这台设备上的 HTTP 服务和访客链接。', 'Manage HTTP services and guest links on this device.'],
  portsLifecycle: ['仅转发 HTTP 和 WebSocket。服务停止或端口被其他进程接管后，映射会自动关闭。', 'HTTP and WebSocket only. Mappings close automatically when a service stops or its listener changes.'],
  portsShort: ['端口', 'Ports'],
  portsCount: ['端口映射 · 已启用 {count} 个', 'Port mappings · {count} enabled'],
  portsOutdated: ['更新设备以启用公开分享与自动探活。', 'Update the device to enable public sharing and automatic health checks.'],
  portsUnsupported: ['更新设备以启用端口映射。', 'Update the device to enable port mappings.'],
  portsUpdate: ['更新设备', 'Update device'],
  portOptional: ['名称（可选）', 'Name (optional)'],
  portCheck: ['立即探测', 'Check now'],
  portChecked: ['上次探测', 'Last checked'],
  portOnline: ['在线', 'Online'],
  portStarting: ['等待启动', 'Waiting'],
  portChecking: ['探测中', 'Checking'],
  portUnreachable: ['未响应', 'No response'],
  portAccess: ['访客访问', 'Guest access'],
  portPrivate: ['私有', 'Private'],
  portPublic: ['公开', 'Public'],
  portPassword: ['口令', 'Passphrase'],
  portRestriction: ['仅已获授权的 Pockymoe 用户可访问。', 'Only authorized Pockymoe users can open this service.'],
  portWarn: ['任何拿到链接的人都能访问整个服务，包括写操作。请勿分享管理后台或含敏感数据的服务。', 'Anyone with the link can use the entire service, including write operations. Never share admin panels or sensitive data.'],
  portProtected: ['拿到链接并知道口令的人能访问整个服务，包括写操作。请单独发送口令。', 'Anyone with the link and passphrase can use the entire service, including write operations. Send the passphrase separately.'],
  portLifetime: ['链接有效期 8 小时。重新生成或重启设备端后，旧链接失效。', 'Valid for 8 hours. Replacing the link or restarting Supervisor invalidates the old link.'],
  portSecret: ['访问口令（至少 8 个字符）', 'Passphrase (at least 8 characters)'],
  portCopy: ['复制私有地址', 'Copy private address'],
  portGuestCopy: ['复制访客链接', 'Copy guest link'],
  portExpires: ['访客链接到期时间', 'Guest link expires'],
  portRevoke: ['撤销访客链接', 'Revoke guest link'],
  portGenerate: ['生成访客链接', 'Create guest link'],
  portReplace: ['替换访客链接', 'Replace guest link'],
  portWorking: ['正在保存…', 'Saving…'],
  portStop: ['关闭端口映射？', 'Stop mapping?'],
  portStopHint: ['现有连接将断开，私有地址和访客链接都会失效。本地服务仍会运行。', 'Disconnect current sessions and invalidate both addresses. The local service will keep running.'],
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
