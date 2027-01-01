import { getLocale } from '@pockymoe/thread-ui/i18n';
import type { TemplateProblem } from './threadTemplates';

// Web-owned copy for Settings → Templates (docs/thread-interaction.md,
// "Device templates"). Follows the shared locale.
const messages = {
  templatesScope: ['模板不指定线程名或任务。通过命令行创建的线程使用完全访问权限。', 'Templates don’t set the thread name or task. Threads created from the CLI use full access.'],
  templateEmpty: ['此设备还没有模板。', 'No templates on this device yet.'],
  templateAdd: ['新建模板', 'New template'],
  templateEdit: ['编辑模板', 'Edit template'],
  templateDelete: ['删除模板', 'Delete template'],
  templateDeleteHint: ['只从此设备删除，不影响已创建的线程。', 'Remove it from this device only. Existing threads won’t change.'],
  templateName: ['模板名', 'Template name'],
  templateDescription: ['一句话描述用途', 'One-line description'],
  templateAgent: ['选择 Harness', 'Choose a harness'],
  templateRefresh: ['刷新模板', 'Refresh templates'],
  templateSource: ['从其他设备同步', 'Sync from another device'],
  templateSyncHint: ['选择自己的在线设备，逐个复制模板。模型、插件和登录信息不会同步。', 'Choose one of your online devices to copy individual templates. Models, plugins and sign-ins aren’t copied.'],
  templateReplace: ['替换同名模板？', 'Replace the existing template?'],
  templateReplaceHint: ['将覆盖此设备上的同名模板，不影响已创建的线程。', 'This replaces the template on this device. Existing threads won’t change.'],
  templateSynced: ['已同步', 'Up to date'],
  templateRemoved: ['已删除', 'Deleted'],
  templateOffline: ['离线', 'Offline'],
  templatePrompt: ['预设提示词', 'Preset prompt'],
  templatePromptHint: ['线程开始第一个任务时，智能体先读一次。对话里不显示。', 'The agent reads it once, before the thread’s first task. It isn’t shown in the conversation.'],
  templatePromptOutdated: ['更新此设备后才能使用预设提示词。', 'Update this device to use preset prompts.'],
  templateFrom: ['来自 {device}', 'From {device}'],
  templateSaved: ['已保存', 'Saved'],
  templateCopied: ['已同步“{name}”', 'Synced “{name}”'],
  templateCopiedAs: ['此设备已有同名模板，已另存为“{name}”', 'This device already had that name, so it was saved as “{name}”'],
  templateKept: ['保留了此设备的版本', 'Kept this device’s version'],
  templateCompareBoth: ['两台设备都改过', 'Edited on both devices'],
  templateCompareHere: ['只在此设备改过', 'Edited only on this device'],
  templateCompareHint: ['选择“{name}”保留哪个版本。已创建的线程不受影响。', 'Choose which version of “{name}” to keep. Existing threads won’t change.'],
  templateHere: ['此设备', 'This device'],
  templateKeepHere: ['保留此设备的', 'Keep this device’s'],
  templateUseSource: ['使用 {device} 的', 'Use {device}’s'],
  templateNone: ['未设置', 'Not set'],
  templateProblem: ['{device}缺少模板“{name}”指定的{field} {value}。', '{device} doesn’t have the {field} {value} that template “{name}” uses.'],
  templateUnavailable: ['{device}无法使用模板“{name}”指定的{field} {value}：{detail}', '{device} can’t use the {field} {value} that template “{name}” uses: {detail}'],
  templateAvailable: ['可用：{list}。', 'Available: {list}.'],
  templateMissing: ['此设备没有', 'Not on this device'],
  templateBroken: ['目前不能用', 'Can’t be used right now'],
  templateFixPlugin: ['安装对应插件，或编辑模板后重试。', 'Install its plugin, or edit the template, then retry.'],
  templateFixOther: ['在此设备上补齐，或编辑模板后重试。', 'Set it up on this device, or edit the template, then retry.'],
  templateFieldDescription: ['描述', 'Description'],
  templateFieldModel: ['模型', 'model'],
  templateFieldEffort: ['推理强度', 'reasoning effort'],
  templateFieldMode: ['DSH 运行模式', 'DSH run mode'],
} as const;

export type TemplatesMessage = keyof typeof messages;

export function templatesText(key: TemplatesMessage, values: Record<string, string> = {}): string {
  const text: string = messages[key][getLocale() === 'zh-CN' ? 0 : 1];
  return text.replace(/\{(\w+)\}/g, (match, name: string) => values[name] ?? match);
}

export function templateFieldName(field: string): string {
  switch (field) {
    case 'agentId': return 'Harness';
    case 'model': return templatesText('templateFieldModel');
    case 'reasoningEffort': return templatesText('templateFieldEffort');
    case 'runMode': return templatesText('templateFieldMode');
    case 'prompt': return templatesText('templatePrompt');
    case 'provider': return 'Provider';
    default: return templatesText('templateFieldDescription');
  }
}

/** What the device lacks to run the template, and what to do about it. */
export function templateProblemText(device: string, name: string, problem: TemplateProblem): string {
  const values = { device, name, field: templateFieldName(problem.field), value: problem.value, detail: problem.detail ?? '' };
  const shown = problem.available.slice(0, 8);
  const more = problem.available.length > shown.length ? '…' : '';
  return [
    templatesText(problem.state === 'unavailable' ? 'templateUnavailable' : 'templateProblem', values),
    shown.length > 0 && templatesText('templateAvailable', { list: shown.join(', ') + more }),
    templatesText(problem.field === 'runMode' ? 'templateFixPlugin' : 'templateFixOther'),
  ].filter(Boolean).join(' ');
}
