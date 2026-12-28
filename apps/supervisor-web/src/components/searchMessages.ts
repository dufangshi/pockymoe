import { useI18n } from '@pockymoe/thread-ui/i18n';

/** Search copy uses the same locale store and paired resources as the workbench. */
export function useSearchMessages() {
  const { t } = useI18n();
  return {
    trigger: t('search.trigger'),
    input: t('search.input'),
    close: t('search.close'),
    placeholder: t('search.placeholder'),
    globalPlaceholder: t('search.globalPlaceholder'),
    scope: t('search.scope'),
    thread: t('search.thread'),
    workspace: t('search.workspace'),
    device: t('search.device'),
    results: t('search.results'),
    matches: t('search.matches'),
    opening: t('search.opening'),
    searching: t('search.searching'),
    empty: t('search.empty'),
    failed: t('search.failed'),
    scopeUnavailable: t('search.scopeUnavailable'),
    openFailed: t('search.openFailed'),
    more: t('search.more'),
    previous: t('search.previous'),
    refine: (count: number) => t('search.refine', { count }),
    localScope: t('search.localScope'),
    you: t('search.you'),
    assistant: t('search.assistant'),
    title: t('search.title'),
    localDevice: t('search.localDevice'),
    recents: t('search.recents'),
    actions: t('search.actions'),
    threads: t('search.threads'),
    messages: t('search.messages'),
    next: t('search.next'),
    prev: t('search.prev'),
    nothing: t('search.nothing'),
    palettePlaceholder: t('search.palettePlaceholder'),
    position: (index: number, count: number, more: boolean) => t('search.position', { index, count, more: more ? '+' : '' }),
    count: (count: number, more: boolean) => t('search.count', { count, more: more ? '+' : '' }),
  };
}
