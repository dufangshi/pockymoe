import { useEffect, useRef } from 'react';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { readSelectedRelayDeviceId, relayModeActive } from '../../lib/api';
import { devicesHref } from '../../lib/devicesRoute';
import { threadsHref, workspacesHref } from '../../lib/relayRoutes';
import { useCreateWindows } from './CreateWindows';

/** The device a link names, or the one this browser last used on Relay; none in local mode. */
function linkDevice(routed: string | undefined) {
  return routed ?? (relayModeActive() ? readSelectedRelayDeviceId() : null);
}

/** The page under a window a link opens: the workspace's threads, else the device's workspaces, else the devices. */
function backgroundHref(deviceId: string | null, workspaceId: string | null) {
  if (workspaceId) return threadsHref(workspaceId, deviceId);
  if (deviceId) return workspacesHref(deviceId);
  return relayModeActive() ? devicesHref() : '/workspaces';
}

const pathOf = (href: string) => href.split(/[?#]/)[0] ?? href;

/**
 * `/threads/new` and `/devices/:id/threads/new` (bookmarks, older links, a PR
 * review's prefilled question): the page under it replaces the link in the
 * history, and the new-thread window opens over it with the link's values.
 */
export function NewThreadRoute() {
  const { relayDeviceId } = useParams();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const { openNewThread } = useCreateWindows();
  const opened = useRef(false);
  useEffect(() => {
    if (opened.current) return;
    opened.current = true;
    const deviceId = linkDevice(relayDeviceId);
    const workspaceId = params.get('workspaceId');
    const anchor = backgroundHref(deviceId, workspaceId);
    openNewThread({ deviceId, workspaceId, title: params.get('title'), prompt: params.get('prompt'), anchor: pathOf(anchor) });
    navigate(anchor, { replace: true });
  }, [navigate, openNewThread, params, relayDeviceId]);
  return null;
}

/** `/workspaces/new` and `/devices/:id/workspaces/new`: the workspace window over the device's workspaces. */
export function NewWorkspaceRoute() {
  const { relayDeviceId } = useParams();
  const navigate = useNavigate();
  const { openNewWorkspace } = useCreateWindows();
  const opened = useRef(false);
  useEffect(() => {
    if (opened.current) return;
    opened.current = true;
    const deviceId = linkDevice(relayDeviceId);
    const anchor = deviceId ? workspacesHref(deviceId) : '/workspaces';
    openNewWorkspace({ deviceId, anchor });
    navigate(anchor, { replace: true });
  }, [navigate, openNewWorkspace, relayDeviceId]);
  return null;
}
