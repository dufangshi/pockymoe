/** A device's thread templates as `api/management/thread-templates` returns
    them. A Supervisor before schema 2 knows no ID, revision, preset prompt or
    source, and edits by sending the whole template back. */
export interface ThreadTemplate {
  id?: string;
  revision?: number;
  name: string;
  description: string;
  prompt?: string;
  provider: string;
  agentId: string;
  model: string;
  reasoningEffort: string | null;
  runMode: string | null;
  source?: { deviceId: string; deviceName: string; templateId: string };
}

export interface TemplateList {
  schemaVersion?: number;
  deviceId?: string;
  templates: ThreadTemplate[];
  modelNames?: Record<string, string>;
}

export interface TemplateProblem {
  field: string;
  value: string;
  state: 'missing' | 'unavailable';
  detail?: string;
  available: string[];
}

export interface TemplateDifference {
  field: string;
  local: string | null;
  source: string | null;
}

export interface TemplateReply {
  template: ThreadTemplate | null;
  status?: 'created' | 'updated' | 'unchanged' | 'keptLocal' | 'conflict';
  differences?: TemplateDifference[];
  /** False when the device lacks something the template names; null when it could not tell in time. */
  runnable?: boolean | null;
  problems?: TemplateProblem[];
}

const LEGACY = ['name', 'description', 'provider', 'agentId', 'model', 'reasoningEffort', 'runMode'] as const;
const FIELDS = [...LEGACY, 'prompt'] as const;
type Field = (typeof FIELDS)[number];

const value = (item: ThreadTemplate, field: Field) => item[field] || null;

/** The fields an edit names: only what differs, null for a cleared one. */
export function templateChanges(before: ThreadTemplate, after: ThreadTemplate): Partial<Record<Field, string | null>> {
  return Object.fromEntries(FIELDS
    .filter(field => value(before, field) !== value(after, field))
    .map(field => [field, value(after, field)]));
}

/** What a Supervisor before schema 2 accepts. */
export function legacyTemplate(item: ThreadTemplate) {
  return Object.fromEntries(LEGACY.map(field => [field, item[field]])) as unknown as ThreadTemplate;
}

/** The template here that is `remote`: its copy, the original it was copied
    from, or the same template under the same name. */
export function localTemplate(local: TemplateList, remote: ThreadTemplate, remoteDeviceId: string): ThreadTemplate | undefined {
  return local.templates.find(item => item.source?.deviceId === remoteDeviceId && item.source.templateId === (remote.id ?? `name:${remote.name}`))
    ?? local.templates.find(item => Boolean(item.id) && remote.source?.deviceId === local.deviceId && item.id === remote.source?.templateId)
    ?? local.templates.find(item => item.name === remote.name && Object.keys(templateChanges(item, remote)).length === 0);
}

/** Whether syncing would change nothing. Only a linked copy may have another name. */
export function templateUpToDate(local: ThreadTemplate, remote: ThreadTemplate) {
  return Object.keys(templateChanges(local, remote)).every(field => field === 'name');
}
