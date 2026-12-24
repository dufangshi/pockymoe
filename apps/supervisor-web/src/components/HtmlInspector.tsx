import { useMemo, useState } from 'react';
import { parse, type DefaultTreeAdapterTypes } from 'parse5';
import { GraphHtmlPreview, Select } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { threadFileLabel } from '../lib/threadFilesI18n';

export interface HtmlSource {
  source: string;
  edit?: (next: string) => void;
}

function textElements(source: string) {
  const result: { label: string; text: string; start: number; end: number; line: number; column: number }[] = [];
  const stack: DefaultTreeAdapterTypes.Node[] = [parse(source, { sourceCodeLocationInfo: true })];
  while (stack.length && result.length < 400) {
    const node = stack.pop()!;
    if (
      'tagName' in node &&
      /^(?:script|style|template|noscript|head|textarea|title|iframe|xmp|plaintext|svg|math)$/i.test(node.tagName)
    )
      continue;
    if ('childNodes' in node) {
      for (let index = node.childNodes.length - 1; index >= 0; index--) stack.push(node.childNodes[index]!);
    }
    if (!('value' in node) || !node.value.trim() || !node.parentNode || !('tagName' in node.parentNode)) continue;
    const parent = node.parentNode;
    const location = node.sourceCodeLocation;
    if (!location || !parent.sourceCodeLocation?.startTag || parent.namespaceURI !== 'http://www.w3.org/1999/xhtml')
      continue;
    const id = parent.attrs.find((attr) => attr.name === 'id')?.value;
    result.push({
      label: `${parent.tagName}${id ? `#${id.slice(0, 64)}` : ''} · ${location.startLine}:${location.startCol}`,
      text: node.value,
      start: location.startOffset,
      end: location.endOffset,
      line: location.startLine,
      column: location.startCol,
    });
  }
  return result;
}

export function HtmlInspector({
  html,
  path,
  add,
  review,
  close,
}: {
  html: HtmlSource;
  path: string;
  add(text: string): void;
  review(): void;
  close(): void;
}) {
  const label = threadFileLabel(useI18n().locale);
  const elements = useMemo(() => textElements(html.source), [html.source]);
  const [index, setIndex] = useState(0);
  const [replacement, setReplacement] = useState<string>();
  const selected = elements[index];
  const value = replacement ?? selected?.text ?? '';
  const escaped = value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
  const update = (content: string) =>
    selected ? html.source.slice(0, selected.start) + content + html.source.slice(selected.end) : html.source;
  return (
    <>
      <div className="artifact-bar element-tools">
        <Select
          aria-label={label('Select an element')}
          value={index}
          onValueChange={(next) => {
            setIndex(Number(next));
            setReplacement(undefined);
          }}
        >
          {!elements.length && <option>—</option>}
          {elements.map((item, position) => (
            <option key={item.start} value={position}>
              {item.label} · {item.text.trim().slice(0, 80)}
            </option>
          ))}
        </Select>
        {selected && html.edit && (
          <input
            type="text"
            aria-label={label('Edit text')}
            value={value}
            maxLength={4096}
            onChange={(event) => setReplacement(event.target.value)}
          />
        )}
        <button type="button" onClick={close}>
          {label('Cancel')}
        </button>
        {selected && (
          <button
            type="button"
            onClick={() => {
              add(
                `${path}:${selected.line}:${selected.column} · ${selected.label}\n${selected.text.slice(0, 1000)}${replacement !== undefined ? ` → ${value}` : ''}`
              );
              close();
            }}
          >
            {label('Add to draft')}
          </button>
        )}
        {selected && html.edit && (
          <button
            type="button"
            disabled={value === selected.text}
            onClick={() => {
              html.edit?.(update(escaped));
              review();
            }}
          >
            {label('Review in editor')}
          </button>
        )}
      </div>
      <GraphHtmlPreview content={update(`<mark>${escaped}</mark>`)} name={path} path={null} truncated={false} />
    </>
  );
}
