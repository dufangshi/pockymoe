import { getLocale } from '@pockymoe/thread-ui/i18n';

// Web-owned copy for "which device does a sharing action need, and why"
// (docs/account-key-trust.md#sharing). Follows the shared locale.
const text = {
  deviceOffline: ['{device} 离线，等它在线后再试。', '{device} is offline. Try again when it is online.'],
  deviceNotAnswering: ['{device} 没有响应，等它在线后再试。', '{device} is not answering. Try again when it is online.'],
  editNeedsDevice: ['{device} 离线。修改这次共享的权限需要它在线。', '{device} is offline. Changing this share\'s permissions needs it online.'],
  signNeedsDevice: ['{device} 离线。把这次共享签到设备上需要它在线。', '{device} is offline. Signing this share onto it needs it online.'],
  revokeNeedsDevices: ['停止共享会先从账号里每台受保护的设备上删除它。现在连不上：{devices}。', 'Stopping a share first removes it from every protected device on your account. Not reachable now: {devices}.'],
  unlistedDevice: ['未列出的设备 {id}', 'unlisted device {id}'],
  deviceById: ['设备 {id}', 'device {id}'],
  checkUnavailableOn: ['无法在 {device} 上检查', 'Can\'t check on {device}'],
  accountLocked: ['这个浏览器还没解锁你的账号，暂时无法检查或修改受保护设备上的共享。', 'This browser hasn\'t unlocked your account, so shares on protected devices can\'t be checked or changed yet.'],
} as const;

export type SharingDeviceTextKey = keyof typeof text;

export function sharingDeviceText(key: SharingDeviceTextKey, values: Record<string, string | number> = {}) {
  const template: string = text[key][getLocale().startsWith('zh') ? 0 : 1];
  return template.replace(/\{(\w+)\}/g, (match, name: string) => (name in values ? String(values[name]) : match));
}

/** A device's display name. A vault device the relay does not list is
    "unlisted" with its short ID; without the relay's list, just its short ID. */
export function sharingDeviceName(deviceId: string, devices: ReadonlyArray<{ id: string; name: string }> | undefined) {
  const id = deviceId.slice(0, 8);
  if (!devices) return sharingDeviceText('deviceById', { id });
  return devices.find((device) => device.id === deviceId)?.name ?? sharingDeviceText('unlistedDevice', { id });
}
