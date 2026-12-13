import { useEffect, useRef, useState } from 'react';
import { MiddleName, Select } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { ChevronDown, ChevronRight, Plus, Search, Star } from 'lucide-react';
import {
  harnessProtocols,
  tokenCount,
  type ConnectionProtocol,
  type DiscoveredModel,
  type ModelOverride,
  type ModelPolicy,
} from '../lib/connections';

const action =
  'host-secondary-button inline-flex items-center justify-center gap-1 min-h-10 sm:min-h-9 rounded-lg px-2.5 border text-xs disabled:opacity-40';
const input =
  'host-input min-h-10 sm:min-h-9 min-w-0 w-full rounded-lg border border-[var(--theme-border)] bg-[var(--theme-panel)] px-2 text-xs';
const muted = 'text-[var(--theme-fg-muted)]';
const active = 'text-[var(--theme-accent-strong)]';
const windows = [128000, 200000, 272000, 400000, 500000, 872000, 1000000];
const effortLevels = [
  'none',
  'minimal',
  'low',
  'medium',
  'high',
  'xhigh',
  'max',
  'ultra',
];
export const harnessLabels: Record<string, string> = {
  codex: 'Codex',
  claude: 'Claude',
  deepseek: 'DSH',
  gemini: 'Gemini',
  grok: 'Grok',
};

export function useModelText() {
  const { locale } = useI18n();
  return (zh: string, en: string) => (locale === 'zh-CN' ? zh : en);
}

function ReasoningLevels({
  harness,
  edit,
  reported,
  onChange,
}: {
  harness: string;
  edit: ModelOverride | undefined;
  reported: DiscoveredModel['reasoning'];
  onChange: (update: ModelOverride) => void;
}) {
  const text = useModelText();
  const levels = edit?.efforts;
  const choices = effortLevels.filter(
    (level) =>
      level !== 'ultra' || harness === 'codex' || levels?.includes(level),
  );
  function setLevels(efforts: string[] | undefined) {
    const current = edit?.defaultEffort;
    onChange({
      efforts,
      defaultEffort:
        current && efforts?.includes(current) ? current : undefined,
    });
  }
  const unsupported = text('不支持', 'Unsupported');
  return (
    <fieldset className="min-w-0 space-y-1.5">
      <legend className="font-medium">
        {text('推理档位', 'Reasoning levels')}
      </legend>
      <div className="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          className={`${action} ${!levels ? active : muted}`}
          aria-pressed={!levels}
          onClick={() => setLevels(undefined)}
        >
          {text('自动', 'Auto')}
        </button>
        <button
          type="button"
          className={`${action} ${levels?.length === 0 ? active : muted}`}
          aria-pressed={levels?.length === 0}
          onClick={() => setLevels([])}
        >
          {unsupported}
        </button>
        {!!levels?.length && (
          <label className="ml-auto flex items-center gap-1.5">
            {text('默认档位', 'Default effort')}
            <Select
              className={`${input} !w-auto`}
              value={edit?.defaultEffort ?? ''}
              onValueChange={(value) =>
                onChange({ defaultEffort: value || undefined })
              }
            >
              <option value="">
                {text(`自动 (${levels[0]})`, `Auto (${levels[0]})`)}
              </option>
              {levels.map((level) => (
                <option key={level} value={level}>
                  {level}
                </option>
              ))}
            </Select>
          </label>
        )}
      </div>
      <div className="grid grid-cols-[repeat(auto-fit,minmax(5.5rem,1fr))] gap-1.5">
        {choices.map((level) => {
          const checked = levels?.includes(level) ?? false;
          return (
            <label
              key={level}
              className={`flex min-h-10 cursor-pointer items-center gap-1.5 rounded-lg border bg-[var(--theme-panel)] px-2 sm:min-h-9 ${checked ? `border-current ${active}` : 'border-[var(--theme-border)]'}`}
            >
              <input
                type="checkbox"
                checked={checked}
                onChange={() => {
                  const next = choices.filter((choice) =>
                    choice === level ? !checked : levels?.includes(choice),
                  );
                  setLevels(next.length ? next : undefined);
                }}
              />
              {level}
            </label>
          );
        })}
      </div>
      {reported && (
        <p className={muted}>
          {text('上游档位', 'Reported levels')} ·{' '}
          {reported.efforts.map((entry) => entry.reasoningEffort).join(' · ') ||
            unsupported}
        </p>
      )}
    </fieldset>
  );
}

type Props = {
  protocols: ConnectionProtocol[];
  initialHarness: string;
  discovered: DiscoveredModel[];
  policies: Record<string, ModelPolicy>;
  onChange: (policies: Record<string, ModelPolicy>) => void;
  defaultId: string;
};

export function ConnectionModels({
  protocols,
  initialHarness,
  discovered,
  policies,
  onChange,
  defaultId,
}: Props) {
  const text = useModelText();
  const options = Object.keys(harnessLabels).filter((key) =>
    harnessProtocols[key]?.some((protocol) => protocols.includes(protocol)),
  );
  const [picked, setPicked] = useState(initialHarness);
  const harness = options.includes(picked) ? picked : (options[0] ?? '');
  const [search, setSearch] = useState('');
  const [filter, setFilter] = useState('all');
  const [expanded, setExpanded] = useState('');
  const expandedRow = useRef<HTMLDivElement>(null);
  const results = useRef<HTMLDivElement>(null);
  useEffect(() => {
    expandedRow.current?.scrollIntoView?.({ block: 'nearest' });
  }, [expanded]);
  const [adding, setAdding] = useState(false);
  const [batch, setBatch] = useState('1000000');
  const policy = policies[harness];
  const selected = policy?.modelIds ?? [];
  const supportsWindow = ['codex', 'deepseek', 'grok'].includes(harness);
  const facts = new Map(discovered.map((model) => [model.id, model]));
  const all = [
    ...new Set([
      ...facts.keys(),
      ...selected,
      ...(defaultId ? [defaultId] : []),
    ]),
  ];
  const visible = all.filter((id) => {
    if (filter === 'selected' && !selected.includes(id)) return false;
    if (filter === 'changed' && !policy?.overrides[id]) return false;
    if (filter === 'missing' && facts.has(id)) return false;
    return [id, facts.get(id)?.name, policy?.overrides[id]?.displayName]
      .join(' ')
      .toLowerCase()
      .includes(search.trim().toLowerCase());
  });
  const activeRows = visible.filter((id) => selected.includes(id));
  function change(next: ModelPolicy) {
    onChange({ ...policies, [harness]: next });
  }
  function select(ids: string[]) {
    const modelIds = [...new Set(ids)];
    const nextDefault = policy?.defaultModel || defaultId;
    change({
      modelIds,
      defaultModel: modelIds.includes(nextDefault)
        ? nextDefault
        : (modelIds[0] ?? ''),
      overrides: Object.fromEntries(
        Object.entries(policy?.overrides ?? {}).filter(([id]) =>
          modelIds.includes(id),
        ),
      ),
      subagentModel: modelIds.find((id) => id === policy?.subagentModel),
      reviewModel: modelIds.find((id) => id === policy?.reviewModel),
    });
  }
  function patch(ids: string[], update: ModelOverride) {
    if (!policy) return;
    const overrides = { ...policy.overrides };
    for (const id of ids) {
      const next = { ...overrides[id], ...update };
      if (Object.values(next).every((value) => value === undefined))
        delete overrides[id];
      else overrides[id] = next;
    }
    change({ ...policy, overrides });
  }
  if (!harness) return null;
  const auto = text('自动', 'Auto');
  const defaultLabel = text('设为默认', 'Set default');
  const context = text('上下文', 'Window');
  const manualId = search.trim();
  const canAdd =
    !!manualId &&
    !/\s/.test(manualId) &&
    !manualId.startsWith('pmroute-') &&
    new TextEncoder().encode(manualId).length <= 200 &&
    !selected.includes(manualId) &&
    selected.length < 200;
  function addModel() {
    if (!canAdd) return;
    select([...selected, manualId]);
    setFilter('all');
    setExpanded(manualId);
    setAdding(false);
  }
  return (
    <div className="min-w-0 space-y-3 text-xs" data-testid="connection-models">
      <div className="flex flex-wrap gap-1.5">
        {options.map((key) => (
          <button
            key={key}
            type="button"
            aria-pressed={harness === key}
            className={`${action} ${harness === key ? active : muted}`}
            onClick={() => {
              setPicked(key);
              setFilter('all');
              setSearch('');
              setAdding(false);
              setExpanded('');
            }}
          >
            {harnessLabels[key]} {policies[key]?.modelIds.length ?? ''}
          </button>
        ))}
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <strong className="text-sm">
          {text(
            `已选 ${selected.length} 个 · 发现 ${discovered.length} 个`,
            `${selected.length} selected · ${discovered.length} found`,
          )}
        </strong>
        <Select
          className={`${input} !w-auto`}
          aria-label={text('模型范围', 'Model scope')}
          value={policy ? 'selected' : 'auto'}
          onValueChange={(mode) => {
            if (mode === 'auto') {
              const next = { ...policies };
              delete next[harness];
              onChange(next);
              setFilter('all');
            } else select(defaultId ? [defaultId] : all.slice(0, 1));
          }}
        >
          <option value="auto">
            {text('自动发现全部', 'Automatic discovery')}
          </option>
          <option value="selected">
            {text('仅使用选中模型', 'Selected models only')}
          </option>
        </Select>
      </div>
      {!policy && (
        <p className={muted}>
          {text(
            '当前使用自动发现。勾选后，此 Harness 只显示选中的模型。',
            'Automatic discovery is on. Check models to limit this harness to your selection.',
          )}
        </p>
      )}
      {policy && !selected.length && (
        <p role="status">
          {text(
            '请选择至少一个模型，或切回自动发现。',
            'Select a model or switch back to automatic discovery.',
          )}
        </p>
      )}
      <div className="connection-model-search flex gap-2">
        <label className="relative min-w-0 flex-1">
          <Search
            size={14}
            className={`absolute left-2 top-1/2 -translate-y-1/2 ${muted}`}
          />
          <input
            type="search"
            className={`${input} !pl-7`}
            value={search}
            onChange={(event) => {
              setSearch(event.target.value);
              results.current?.scrollIntoView?.({ block: 'nearest' });
            }}
            onKeyDown={(event) => {
              if (event.key !== 'Enter' || event.nativeEvent.isComposing)
                return;
              event.preventDefault();
              if (adding) addModel();
            }}
            placeholder={
              adding
                ? text('手动输入模型 ID', 'Enter a model ID')
                : text('搜索名称或模型 ID', 'Search name or model ID')
            }
          />
        </label>
        {adding ? (
          <button
            type="button"
            disabled={!canAdd}
            className={action}
            onClick={addModel}
          >
            {text('添加', 'Add')}
          </button>
        ) : (
          <Select
            aria-label={text('筛选', 'Filter')}
            value={filter}
            className={`${input} !w-auto`}
            onValueChange={(value) => {
              setFilter(value);
              results.current?.scrollIntoView?.({ block: 'nearest' });
            }}
          >
            <option value="all">{text('全部', 'All')}</option>
            <option value="selected">{text('已选', 'Selected')}</option>
            <option value="changed">{text('已覆写', 'Overrides')}</option>
            <option value="missing">{text('未发现', 'Missing')}</option>
          </Select>
        )}
        <button
          type="button"
          className={action}
          aria-label={text('手动添加模型', 'Add model manually')}
          aria-pressed={adding}
          onClick={(event) => {
            setAdding(!adding);
            event.currentTarget.parentElement?.querySelector('input')?.focus();
          }}
        >
          <Plus className={adding ? 'rotate-45' : ''} size={16} />
        </button>
      </div>
      <div ref={results} className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          className={action}
          disabled={
            !visible.length || new Set([...selected, ...visible]).size > 200
          }
          onClick={() => select([...selected, ...visible])}
        >
          {text('全选结果', 'Select results')}
        </button>
        {supportsWindow && activeRows.length > 0 && (
          <>
            <Select
              className={`${input} !w-auto`}
              aria-label={text('批量设置上下文', 'Batch window')}
              value={batch}
              onValueChange={setBatch}
            >
              <option value="auto">{auto}</option>
              {windows.map((size) => (
                <option key={size} value={String(size)}>
                  {tokenCount(size)}
                </option>
              ))}
            </Select>
            <button
              type="button"
              className={action}
              onClick={() =>
                patch(activeRows, {
                  contextWindow: batch === 'auto' ? undefined : Number(batch),
                })
              }
            >
              {text(
                `设置 ${activeRows.length} 个窗口`,
                `Set ${activeRows.length} windows`,
              )}
            </button>
          </>
        )}
      </div>
      <div className="divide-y divide-[var(--theme-border)] rounded-xl border border-[var(--theme-border)]">
        {visible.map((id) => {
          const model = facts.get(id);
          const checked = selected.includes(id);
          const edit = policy?.overrides[id];
          const name = edit?.displayName || model?.name || id;
          const open = expanded === id;
          const size = edit?.contextWindow ?? model?.contextWindow;
          return (
            <div key={id} ref={open ? expandedRow : null}>
              <div className="flex min-w-0 items-center gap-1 px-1.5">
                <label className="flex min-h-11 w-8 shrink-0 cursor-pointer items-center justify-center">
                  <input
                    type="checkbox"
                    aria-label={id}
                    checked={checked}
                    disabled={!checked && selected.length >= 200}
                    onChange={() =>
                      select(
                        checked
                          ? selected.filter((value) => value !== id)
                          : [...selected, id],
                      )
                    }
                  />
                </label>
                <button
                  type="button"
                  className="flex min-h-12 min-w-0 flex-1 items-center gap-1.5 text-left"
                  aria-label={[
                    name,
                    name !== id && id,
                    size && tokenCount(size),
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                  aria-expanded={open}
                  onClick={() => setExpanded(open ? '' : id)}
                >
                  <span className="min-w-0 flex-1 py-2 font-medium">
                    <MiddleName name={name} />
                    {name !== id && (
                      <span className={`block font-mono text-[10px] ${muted}`}>
                        <MiddleName name={id} />
                      </span>
                    )}
                  </span>
                  {!model && (
                    <span className={muted}>{text('手动', 'Manual')}</span>
                  )}
                  <span
                    className={`tabular-nums ${edit?.contextWindow ? active : muted}`}
                  >
                    {size ? tokenCount(size) : auto}
                  </span>
                  {open ? (
                    <ChevronDown size={14} />
                  ) : (
                    <ChevronRight size={14} />
                  )}
                </button>
                <button
                  type="button"
                  className={`flex min-h-10 w-9 items-center justify-center disabled:opacity-25 ${policy?.defaultModel === id ? active : muted}`}
                  aria-label={`${defaultLabel} ${id}`}
                  aria-pressed={policy?.defaultModel === id}
                  disabled={!checked}
                  onClick={() =>
                    policy && change({ ...policy, defaultModel: id })
                  }
                >
                  <Star
                    size={16}
                    fill={policy?.defaultModel === id ? 'currentColor' : 'none'}
                  />
                </button>
              </div>
              {open && (
                <div className="space-y-2 bg-[var(--theme-hover)] p-3">
                  <p className="break-all font-mono">{id}</p>
                  {!checked ? (
                    <button
                      className={action}
                      disabled={selected.length >= 200}
                      type="button"
                      onClick={() => select([...selected, id])}
                    >
                      {text('加入列表后编辑能力', 'Add to edit capabilities')}
                    </button>
                  ) : (
                    <>
                      <div className="grid gap-2 sm:grid-cols-2">
                        <label>
                          {text('显示名称', 'Display name')}
                          <input
                            className={input}
                            value={edit?.displayName ?? ''}
                            placeholder={model?.name || id}
                            onChange={(event) =>
                              patch([id], {
                                displayName: event.target.value || undefined,
                              })
                            }
                          />
                        </label>
                        {supportsWindow && (
                          <label>
                            {context}
                            <input
                              type="number"
                              className={input}
                              min={1024}
                              max={100000000}
                              value={edit?.contextWindow ?? ''}
                              placeholder={
                                model?.contextWindow?.toString() ?? auto
                              }
                              onChange={(event) =>
                                patch([id], {
                                  contextWindow: event.target.value
                                    ? Number(event.target.value)
                                    : undefined,
                                })
                              }
                            />
                          </label>
                        )}
                        <label>
                          {text('图片输入', 'Image input')}
                          <Select
                            className={input}
                            value={
                              edit?.acceptsImages === undefined
                                ? 'auto'
                                : String(edit.acceptsImages)
                            }
                            onValueChange={(value) =>
                              patch([id], {
                                acceptsImages:
                                  value === 'auto'
                                    ? undefined
                                    : value === 'true',
                              })
                            }
                          >
                            <option value="auto">{auto}</option>
                            <option value="true">
                              {text('支持', 'Supported')}
                            </option>
                            <option value="false">
                              {text('不支持', 'Unsupported')}
                            </option>
                          </Select>
                        </label>
                      </div>
                      <ReasoningLevels
                        harness={harness}
                        edit={edit}
                        reported={model?.reasoning}
                        onChange={(update) => patch([id], update)}
                      />
                      <div className="flex flex-wrap items-center justify-between gap-1">
                        <span className={muted}>
                          {text('上游窗口', 'Reported window')}{' '}
                          {model?.contextWindow ?? '—'}
                        </span>
                        <button
                          className={action}
                          type="button"
                          disabled={!edit}
                          onClick={() =>
                            patch([id], {
                              contextWindow: undefined,
                              displayName: undefined,
                              efforts: undefined,
                              defaultEffort: undefined,
                              acceptsImages: undefined,
                            })
                          }
                        >
                          {text('恢复自动', 'Reset overrides')}
                        </button>
                      </div>
                    </>
                  )}
                </div>
              )}
            </div>
          );
        })}
        {!visible.length && (
          <p className={`p-4 text-center ${muted}`}>
            {text('没有匹配的模型', 'No matching models')}
          </p>
        )}
      </div>
      {policy && ['codex', 'claude'].includes(harness) && (
        <div className="grid gap-2 sm:grid-cols-2">
          {(['subagentModel', 'reviewModel'] as const)
            .filter((key) => key !== 'reviewModel' || harness === 'codex')
            .map((key) => (
              <label className="min-w-0" key={key}>
                {key === 'reviewModel'
                  ? text('审查模型', 'Review model')
                  : text('子代理模型', 'Subagent model')}
                <Select
                  className={input}
                  value={policy[key] ?? ''}
                  onValueChange={(value) =>
                    change({ ...policy, [key]: value || undefined })
                  }
                >
                  <option value="">{auto}</option>
                  {selected.map((id) => (
                    <option key={id} value={id}>
                      {id}
                    </option>
                  ))}
                </Select>
              </label>
            ))}
        </div>
      )}
      {Object.values(policy?.overrides ?? {}).some(
        (edit) => edit.contextWindow,
      ) && (
        <p className={`leading-5 ${muted}`}>
          {text(
            '覆写会改变客户端的上下文预算。请确认上游支持此长度，过长的请求可能失败或产生额外费用。',
            'Overrides change the client budget. Verify the upstream limit to avoid rejected requests or extra costs.',
          )}
        </p>
      )}
    </div>
  );
}
