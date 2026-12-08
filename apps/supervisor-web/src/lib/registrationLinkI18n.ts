import { getLocale } from '@pockymoe/thread-ui/i18n';

const text = {
  title: ['注册链接', 'Registration links'],
  invalid: ['此注册链接已失效或已被使用。', 'This registration link has expired or already been used.'],
  hint: ['每条链接有效 24 小时，仅能注册一个普通账号。', 'Each link is valid for 24 hours and creates one regular account.'],
  create: ['生成注册链接', 'Create registration link'],
  createdTitle: ['注册链接已生成', 'Registration link created'],
  linkTitle: ['注册链接', 'Registration link'],
  validUntil: ['{time} 前有效，仅能注册一个普通账号。', 'Works until {time} for one regular account.'],
  copyAgainHint: ['之后可在列表行的 ⋯ 里再次复制。', 'You can copy it again from the row’s ⋯ menu.'],
  copy: ['复制链接', 'Copy link'],
  copyMenu: ['复制链接…', 'Copy link…'],
  loadingLink: ['正在读取链接…', 'Loading the link…'],
  unavailable: ['无法读取这条链接', 'The link cannot be shown'],
  legacy: ['无法再次复制：这条链接创建于支持再次复制之前。', 'Cannot be copied again: this link was created before links could be copied again.'],
  available: ['有效', 'Active'],
  used: ['已使用', 'Used'],
  revoked: ['已撤销', 'Revoked'],
  expired: ['已过期', 'Expired'],
  link: ['链接', 'Link'],
  created: ['创建时间', 'Created'],
  expires: ['到期时间', 'Expires'],
  usedBy: ['注册的账号', 'Used by'],
  expiresRelative: ['{time}到期', 'Expires {time}'],
  createdRelative: ['{time}创建', 'Created {time}'],
  search: ['搜索链接 ID 或账号', 'Search link ID or account'],
  filter: ['筛选注册链接', 'Filter registration links'],
  empty: ['还没有注册链接。', 'No registration links yet.'],
  noMatch: ['没有符合条件的注册链接。', 'No registration links match.'],
  revoke: ['撤销链接', 'Revoke link'],
  revokeMenu: ['撤销链接…', 'Revoke link…'],
  confirm: ['撤销后，收到链接的人将无法用它注册。', 'Anyone with this link will lose the ability to register with it.'],
  rowActions: ['链接 {id} 的操作', 'Actions for link {id}'],
  actionCreated: ['生成了注册链接', 'Registration link created'],
  actionRevealed: ['再次复制了注册链接', 'Registration link copied again'],
  actionRevoked: ['撤销了注册链接', 'Registration link revoked'],
} as const;

export type RegistrationLinkTextKey = keyof typeof text;

export function registrationLinkText(key: RegistrationLinkTextKey, values: Record<string, string | number> = {}) {
  const template: string = text[key][getLocale().startsWith('zh') ? 0 : 1];
  return template.replace(/\{(\w+)\}/g, (match, name: string) => (name in values ? String(values[name]) : match));
}
