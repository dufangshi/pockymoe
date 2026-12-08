import { getLocale } from '@pockymoe/thread-ui/i18n';

const text = {
  title: ['注册链接', 'Registration links'],
  invalid: ['此注册链接已失效或已被使用。', 'This registration link has expired or already been used.'],
} as const;

export function registrationLinkText(key: keyof typeof text) {
  return text[key][getLocale().startsWith('zh') ? 0 : 1];
}

export function registrationLinkWords() {
  return getLocale().startsWith('zh')
    ? { create: '生成注册链接', copy: '复制注册链接', hint: '每条链接有效 24 小时，仅能注册一个普通账号。', empty: '还没有注册链接。', available: '未使用', used: '已使用', revoked: '已撤销', expired: '已过期', revoke: '撤销链接', confirm: '撤销后，收到链接的人将无法用它注册。', created: '创建于', expires: '到期于' }
    : { create: 'Create registration link', copy: 'Copy registration link', hint: 'Each link is valid for 24 hours and creates one regular account.', empty: 'No registration links yet.', available: 'Unused', used: 'Used', revoked: 'Revoked', expired: 'Expired', revoke: 'Revoke link', confirm: 'Anyone with this link will lose the ability to register with it.', created: 'Created', expires: 'Expires' };
}
