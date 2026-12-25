import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { ArrowUpRight, Camera, MapPin, Square, Undo2 } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { threadFileLabel } from '../lib/threadFilesI18n';

type Point = { left: number; top: number };
type Shape = 'Point' | 'Box' | 'Arrow';
type Mark = { shape: Shape; start: Point; end: Point };
const clamp = (value: number, max: number) => Math.round(Math.min(max, Math.max(0, value)));
const pair = (point: Point) => `(${point.left}, ${point.top})`;

function draw(mark: Mark, index: number) {
  const { start, end, shape } = mark;
  const angle = Math.atan2(end.top - start.top, end.left - start.left);
  const tip = (offset: number) =>
    `${end.left - 18 * Math.cos(angle + offset)},${end.top - 18 * Math.sin(angle + offset)}`;
  return (
    <g key={index} fill="none" stroke="#de344b" strokeWidth="4">
      {shape === 'Box' && (
        <rect
          x={Math.min(start.left, end.left)}
          y={Math.min(start.top, end.top)}
          width={Math.abs(start.left - end.left)}
          height={Math.abs(start.top - end.top)}
        />
      )}
      {shape === 'Arrow' && (
        <>
          <line x1={start.left} x2={end.left} y1={start.top} y2={end.top} />
          <polyline points={`${tip(0.5)} ${end.left},${end.top} ${tip(-0.5)}`} />
        </>
      )}
      <circle cx={start.left} cy={start.top} r="14" fill="#de344b" stroke="white" strokeWidth="2" />
      <text x={start.left} y={start.top + 5} fontSize="14" textAnchor="middle" fill="white" stroke="none">
        {index + 1}
      </text>
    </g>
  );
}

async function loadImage(url: string) {
  const image = new Image();
  image.src = url;
  await image.decode();
  return image;
}

async function renderMarks(overlay: SVGSVGElement, width: number, height: number) {
  const board = overlay.closest('.artifact-board');
  const html = board?.querySelector('iframe[sandbox=""]')?.getAttribute('srcdoc');
  const image = board?.querySelector<HTMLImageElement>('.artifact-document img');
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext('2d')!;
  context.fillStyle = 'white';
  context.fillRect(0, 0, width, height);
  const svg = (body: string) =>
    loadImage(
      `data:image/svg+xml;charset=utf-8,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">${body}</svg>`)}`
    );
  if (html) {
    const doc = document.implementation.createHTMLDocument('');
    doc.documentElement.innerHTML = html;
    const documentXml = new XMLSerializer().serializeToString(doc.documentElement);
    context.drawImage(await svg(`<foreignObject width="100%" height="100%">${documentXml}</foreignObject>`), 0, 0);
  } else if (image && board) {
    const bounds = board.getBoundingClientRect();
    const rect = image.getBoundingClientRect();
    const scale = width / bounds.width;
    context.drawImage(
      image,
      (rect.left - bounds.left) * scale,
      (rect.top - bounds.top) * scale,
      rect.width * scale,
      rect.height * scale
    );
  } else throw new Error();
  context.drawImage(await svg(overlay.innerHTML), 0, 0);
  const blob = await new Promise<Blob>((resolve, reject) =>
    canvas.toBlob((value) => (value ? resolve(value) : reject()))
  );
  return new File([blob], 'canvas.png', { type: 'image/png' });
}

export function CanvasMarks({
  width,
  height,
  path,
  toolbar,
  canAttach,
  cancel,
  insert,
}: {
  width: number;
  height: number;
  path: string;
  toolbar: HTMLDivElement | null;
  canAttach: boolean;
  cancel(): void;
  insert(text: string, file?: File): void;
}) {
  const label = threadFileLabel(useI18n().locale);
  const [shape, setShape] = useState<Shape>('Point');
  const [marks, setMarks] = useState<Mark[]>([]);
  const [cursor, setCursor] = useState<Point>({ left: width / 2, top: height / 2 });
  const [start, setStart] = useState<Point | null>(null);
  const [attach, setAttach] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const overlay = useRef<SVGSVGElement>(null);
  const marker = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    marker.current?.focus({ preventScroll: true });
  }, []);
  const visible = start || !marks.length ? [...marks, { shape, start: start ?? cursor, end: cursor }] : marks;
  const place = (point: Point) => {
    if (marks.length >= 20) return;
    setCursor(point);
    if (shape !== 'Point' && !start) {
      setStart(point);
      return;
    }
    setMarks([...marks, { shape, start: start ?? point, end: point }]);
    setStart(null);
  };
  async function submit() {
    if (busy || !overlay.current || start || (!marks.length && shape !== 'Point')) return;
    setBusy(true);
    const positions = visible
      .map(
        (mark, index) =>
          `${index + 1}. ${label(mark.shape)} ${pair(mark.start)}${mark.shape === 'Point' ? '' : ` → ${pair(mark.end)}`}`
      )
      .join('\n');
    try {
      const image = attach ? await renderMarks(overlay.current, width, height) : undefined;
      const single = visible.length === 1 && visible[0]?.shape === 'Point';
      const target = `${path} · ${width} × ${height}${single ? ` · ${pair(visible[0]!.start)}` : ''}`;
      if (overlay.current)
        insert(
          label('Please adjust {target} near this point (from the visible viewport’s top left): ').replace(
            '{target}',
            () => target
          ) + (single ? '' : `\n${positions}`),
          image
        );
    } catch {
      setError(true);
      setAttach(false);
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <button
        ref={marker}
        type="button"
        className="artifact-mark"
        disabled={busy}
        aria-label={label('Click to mark, or use arrow keys and Enter.')}
        onClick={(event) => {
          if (!event.detail) {
            if (shape === 'Point' && !start) void submit();
            else place(cursor);
            return;
          }
          const rect = event.currentTarget.getBoundingClientRect();
          place({
            left: clamp(((event.clientX - rect.left) * width) / rect.width, width),
            top: clamp(((event.clientY - rect.top) * height) / rect.height, height),
          });
        }}
        onKeyDown={(event) => {
          if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key)) return;
          event.preventDefault();
          const step =
            ((event.shiftKey ? 5 : 1) * (event.key === 'ArrowRight' || event.key === 'ArrowLeft' ? width : height)) /
            100;
          const next = {
            left: clamp(
              cursor.left + (event.key === 'ArrowRight' ? step : event.key === 'ArrowLeft' ? -step : 0),
              width
            ),
            top: clamp(cursor.top + (event.key === 'ArrowDown' ? step : event.key === 'ArrowUp' ? -step : 0), height),
          };
          setCursor(next);
          if (marks.length && shape === 'Point' && marks.at(-1)?.shape === 'Point')
            setMarks([...marks.slice(0, -1), { shape, start: next, end: next }]);
        }}
      >
        <svg ref={overlay} aria-hidden="true" viewBox={`0 0 ${width} ${height}`}>
          {visible.map(draw)}
        </svg>
      </button>
      {toolbar &&
        createPortal(
          <>
            {(['Point', 'Box', 'Arrow'] as const).map((kind) => (
              <button
                type="button"
                key={kind}
                aria-label={label(kind)}
                title={label(kind)}
                aria-pressed={shape === kind}
                onClick={() => {
                  setShape(kind);
                  setStart(null);
                  marker.current?.focus();
                }}
              >
                {kind === 'Point' ? <MapPin /> : kind === 'Box' ? <Square /> : <ArrowUpRight />}
              </button>
            ))}
            <button
              type="button"
              aria-label={label('Undo')}
              title={label('Undo')}
              disabled={!marks.length && !start}
              onClick={() => (start ? setStart(null) : setMarks(marks.slice(0, -1)))}
            >
              <Undo2 />
            </button>
            {canAttach && (
              <button
                type="button"
                aria-label={label('Attach annotated image')}
                title={`${label('Attach annotated image')} · ${label('Rendered from static HTML, not a screen capture.')}`}
                aria-pressed={attach}
                onClick={() => {
                  setError(false);
                  setAttach(!attach);
                }}
              >
                <Camera />
              </button>
            )}
            <span aria-live="polite">
              {pair(cursor)}
              {start ? ' → …' : ''}
            </span>
            <button type="button" onClick={cancel}>
              {label('Cancel')}
            </button>
            <button
              type="button"
              className="artifact-insert"
              disabled={busy || !!start || (!marks.length && shape !== 'Point')}
              onClick={() => void submit()}
            >
              {label('Add to draft')}
            </button>
            {error && <ErrorMark message={label('Cannot render this image. Add the coordinates instead.')} />}
          </>,
          toolbar
        )}
    </>
  );
}
