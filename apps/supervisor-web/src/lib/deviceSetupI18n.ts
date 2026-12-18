import { getLocale } from '@pockymoe/thread-ui/i18n';

// Words of the add-device (pairing) window and device pages that the shared catalogue does not have yet.
const text = {
  runOn: ['在「{name}」上运行这条命令', 'Run this command on {name}'],
  missingHint: ['它可能已被移除，或这个账号无法访问它。', 'It may have been removed, or this account cannot reach it.'],
} as const;

export type DeviceSetupTextKey = keyof typeof text;

export function deviceSetupText(key: DeviceSetupTextKey, values: Record<string, string | number> = {}) {
  const template: string = text[key][getLocale().startsWith('zh') ? 0 : 1];
  return template.replace(/\{(\w+)\}/g, (match, name: string) => (name in values ? String(values[name]) : match));
}
