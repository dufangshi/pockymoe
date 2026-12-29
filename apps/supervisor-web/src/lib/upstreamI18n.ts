import { useI18n } from '@pockymoe/thread-ui/i18n';

const messages = {
  deviceDefault: ['本机默认', 'Device default'],
  threadSources: ['线程可选上游', 'Thread upstreams'],
  threadSourceAdd: ['添加上游', 'Add upstream'],
  threadSourceRemove: ['从线程可选上游中移除「{name}」', 'Remove {name} from thread upstreams'],
  threadSourceLimit: ['最多可添加 17 个上游', 'Up to 17 upstreams'],
  threadSourceHint: ['在模型菜单里按线程选择。切换后，对话历史将发给所选上游，不改变本机默认。', 'Choose in each thread’s model menu. Its history goes to the selected upstream without changing the device default.'],
  threadSourceMissing: ['请先选择模型', 'Select models first'],
  threadSourceUpdate: ['使用新版本', 'Use latest revision'],
  threadSourceSave: ['保存上游列表', 'Save upstreams'],
  threadSourceSaved: ['已保存，在线程的模型菜单中选择上游。', 'Saved. Choose an upstream in the thread’s model menu.'],
  threadSourceError: ['无法保存上游列表', 'Could not save upstreams'],
  threadSourceRestore: ['恢复原生登录作为本机默认，就能和下方上游一起使用。', 'Restore native sign-in as the device default to use it alongside these upstreams.'],
  threadSourceRevoke: ['移除或更新后，正在使用旧版本的会话需要重新加载或另选上游。', 'Sessions using a removed or replaced revision must reload or choose a different upstream.'],
  unsupported: ['不支持', 'Unsupported'],
  levels: ['推理档位', 'Reasoning levels'],
  auto: ['自动', 'Auto'],
  defaultEffort: ['默认档位', 'Default effort'],
  autoEffort: ['自动 ({level})', 'Auto ({level})'],
  reportedLevels: ['上游档位', 'Reported levels'],
  catalogLevels: ['参考档位', 'Catalog levels'],
  referenceRates: ['每百万 token 参考价（输入 / 输出）', 'Reference per 1M tokens (in / out)'],
  dshLegacy: [
    '此设备的 Supervisor 需要在「模型 → DSH」单独设置图片和推理档位。',
    'This Supervisor needs image and reasoning settings under Models → DSH.',
  ],
  setDefault: ['设为默认', 'Set default'],
  window: ['上下文', 'Window'],
  selection: [
    '已选 {selected} 个 · 发现 {found} 个',
    '{selected} selected · {found} found',
  ],
  scope: ['模型范围', 'Model scope'],
  discover: ['自动发现全部', 'Automatic discovery'],
  selectedOnly: ['仅使用选中模型', 'Selected models only'],
  automaticHint: [
    '当前使用自动发现。勾选后，此 Harness 只显示选中的模型。',
    'Automatic discovery is on. Check models to limit this harness to your selection.',
  ],
  selectOne: [
    '请选择至少一个模型，或切回自动发现。',
    'Select a model or switch back to automatic discovery.',
  ],
  enterModel: ['手动输入模型 ID', 'Enter a model ID'],
  search: ['搜索名称或模型 ID', 'Search name or model ID'],
  add: ['添加', 'Add'],
  filter: ['筛选', 'Filter'],
  all: ['全部', 'All'],
  selected: ['已选', 'Selected'],
  overrides: ['已覆写', 'Overrides'],
  missing: ['未发现', 'Missing'],
  manualAdd: ['手动添加模型', 'Add model manually'],
  selectResults: ['全选结果', 'Select results'],
  batchWindow: ['批量设置上下文', 'Batch window'],
  setWindows: ['设置 {count} 个窗口', 'Set {count} windows'],
  manual: ['手动', 'Manual'],
  addToEdit: ['加入列表后编辑能力', 'Add to edit capabilities'],
  displayName: ['显示名称', 'Display name'],
  imageInput: ['图片输入', 'Image input'],
  supported: ['支持', 'Supported'],
  reportedWindow: ['上游窗口', 'Reported window'],
  reset: ['恢复自动', 'Reset overrides'],
  noMatches: ['没有匹配的模型', 'No matching models'],
  review: ['审查模型', 'Review model'],
  subagent: ['子代理模型', 'Subagent model'],
  windowHint: [
    '覆写会改变客户端的上下文预算。请确认上游支持此长度，过长的请求可能失败或产生额外费用。',
    'Overrides change the client budget. Verify the upstream limit to avoid rejected requests or extra costs.',
  ],
  modelsTab: ['模型管理', 'Models'],
  connectionTab: ['连接设置', 'Connection'],
  loading: ['获取中…', 'Loading…'],
  fetchModels: ['获取模型', 'Fetch models'],
  enterCredentials: [
    '请先在连接设置中填写地址和密钥。',
    'Enter the URL and key in Connection first.',
  ],
  partialList: [
    '上游列表仅显示部分结果。可手动添加缺少的模型 ID。',
    'Only part of the upstream list is shown. Add missing IDs manually.',
  ],
  found: ['发现 {count} 个模型', '{count} models found'],
  selectedCount: ['已选', 'selected'],
  overridesCount: ['覆写', 'overrides'],
  usage: ['聚合用量', 'Routed usage'],
  requests: ['次请求', 'requests'],
  estimated: ['约', 'est.'],
  unpriced: ['（{count} 次未计价）', '({count} unpriced)'],
  manageModels: ['管理模型', 'Models'],
  allConnections: ['全部连接', 'All connections'],
  defaultModel: ['默认模型', 'Default model'],
  includeOthers: ['聚合其他上游', 'Include other connections'],
  models: ['个模型', 'models'],
  shareHint: [
    '选用其他来源的模型时，对话内容会发给该来源。聚合期间需要此设备的 Supervisor 在线。',
    'Selecting a model sends the conversation to its source. Keep this Supervisor running while grouped.',
  ],
  includeHint: [
    '在其他兼容连接中选择模型后，可在这里加入聚合。',
    'Select models on another compatible connection to include it here.',
  ],
  preview: ['应用预览', 'Preview'],
  sources: [
    '{sources} 个来源，{count} 个模型',
    '{sources} sources, {count} models',
  ],
  limit: [
    '最多可聚合 17 个来源、200 个模型。请减少选择。',
    'Select at most 17 sources and 200 models.',
  ],
  defaultLabel: ['默认', 'default'],
  noReasoning: ['不支持推理', 'No reasoning'],
  codexHint: [
    '同一配置目录下的 Codex CLI 也会使用此目录。原有全局窗口和压缩阈值会暂时停用。',
    'Applies to Codex CLI sharing this home. Global window and compaction overrides will be suspended.',
  ],
} as const;

export function useModelText() {
  const { locale } = useI18n();
  return (
    key: keyof typeof messages,
    vars?: Record<string, string | number>,
  ) => {
    const text = messages[key][locale === 'zh-CN' ? 0 : 1];
    return vars
      ? text.replace(/\{(\w+)\}/g, (match, name: string) =>
          name in vars ? String(vars[name]) : match,
        )
      : text;
  };
}
