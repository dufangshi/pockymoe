import { localFileHref, relativeWorkspacePath, type PublicTranscriptSnapshot } from '@pockymoe/thread-ui';
import { fromMarkdown } from 'mdast-util-from-markdown';
import { downloadThreadImage, downloadWorkspaceFile } from './api';

function markdownImages(text: string) {
  const paths = new Set<string>();
  const definitions = new Map<string, string>();
  const references = new Set<string>();
  const collect = (url: string) => {
    const path = localFileHref(url.split('#')[0]!);
    if (path && /\.(?:png|jpe?g|gif|webp|avif|bmp)$/i.test(path)) paths.add(path);
  };
  const nodes = [...fromMarkdown(text).children];
  while (nodes.length) {
    const node = nodes.pop()!;
    if ('children' in node) for (const child of node.children) nodes.push(child);
    if (node.type === 'image' || node.type === 'link') collect(node.url);
    if (node.type === 'definition') definitions.set(node.identifier, node.url);
    if (node.type === 'imageReference' || node.type === 'linkReference') references.add(node.identifier);
  }
  for (const name of references) collect(definitions.get(name) ?? '');
  return paths;
}

export function transcriptImagePaths(snapshot: PublicTranscriptSnapshot, root: string) {
  const files = new Map<string, Set<string>>();
  for (const turn of snapshot.turns) for (const message of turn.messages) {
    if (message.role !== 'assistant' || !message.text.includes('[')) continue;
    for (const path of markdownImages(message.text)) {
      const relative = relativeWorkspacePath(path, root);
      if (!relative || relative.includes('\0')) continue;
      const aliases = files.get(relative) ?? new Set<string>();
      aliases.add(path);
      files.set(relative, aliases);
    }
  }
  return files;
}

function rasterType(header: string) {
  if (header.startsWith('\x89PNG\r\n\x1a\n')) return 'image/png';
  if (header.startsWith('\xff\xd8\xff')) return 'image/jpeg';
  if (/^GIF8[79]a/.test(header)) return 'image/gif';
  if (header.startsWith('RIFF') && header.slice(8, 12) === 'WEBP') return 'image/webp';
  if (/^ftypavi[fs]$/.test(header.slice(4, 12))) return 'image/avif';
  if (header.startsWith('BM') && header.slice(6, 10) === '\0\0\0\0') return 'image/bmp';
  return null;
}

export async function downloadTranscriptImage(threadId: string, workspaceId: string, path: string, remaining: number) {
  if (remaining <= 0) return null;
  if (/^\.temp\/threads\//i.test(path)) return downloadThreadImage(threadId, `./${path}`);
  const controller = new AbortController();
  const { blob } = await downloadWorkspaceFile(workspaceId, { path }, undefined, controller.signal, threadId, (loaded, total) => {
    if (Math.max(loaded, total ?? 0) > remaining) controller.abort();
  });
  if (blob.size > remaining) return null;
  const bytes = await new Promise<ArrayBuffer>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as ArrayBuffer);
    reader.onerror = () => reject(reader.error);
    reader.readAsArrayBuffer(blob.slice(0, 16));
  });
  const type = rasterType(String.fromCharCode(...new Uint8Array(bytes)));
  return type ? blob.slice(0, blob.size, type) : null;
}
