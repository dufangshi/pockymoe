import type { MatterWorkbenchOptions } from '@pockymoe/thread-ui';
import { loadThreadGlance } from './threadGlance';
import { appPathname, appUrl } from './webBase';

// Shared components render plain anchors. Supply browser hrefs at the host
// boundary, then turn callbacks back into logical React Router destinations.
export function workbenchUrls(options: MatterWorkbenchOptions): MatterWorkbenchOptions {
  return {
    loadThreadGlance,
    ...options,
    threads: options.threads.map(thread => ({ ...thread, href: appUrl(thread.href) })),
    ...(options.workspaceThreads ? {
      workspaceThreads: options.workspaceThreads.map(thread => ({ ...thread, href: appUrl(thread.href) })),
    } : {}),
    ...(options.activeThreads ? {
      activeThreads: options.activeThreads.map(thread => ({ ...thread, href: appUrl(thread.href) })),
    } : {}),
    notifications: options.notifications.map(notification => ({ ...notification, href: appUrl(notification.href) })),
    onNavigate: href => options.onNavigate(appPathname(href)),
    ...(options.onPrefetchThread ? { onPrefetchThread: (href: string) => options.onPrefetchThread!(appPathname(href)) } : {}),
    ...(options.openTabs ? {
      openTabs: options.openTabs.map(thread => ({
        ...thread, href: appUrl(thread.href),
        ...(thread.files ? { files: thread.files.map(file => ({ ...file, href: appUrl(file.href) })) } : {}),
      })),
    } : {}),
    ...(options.renderThreadMenu ? {
      // The context (a right-click's place) passes through untouched.
      renderThreadMenu: (thread, context, row) => options.renderThreadMenu!({ ...thread, href: appPathname(thread.href) }, context, row),
    } : {}),
  };
}
