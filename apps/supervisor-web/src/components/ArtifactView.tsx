import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Eye, Frame, Hand, MapPin, Maximize, Minus, Monitor, Plus, Smartphone } from 'lucide-react';
import { MiddleName } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { threadFileLabel } from '../lib/threadFilesI18n';

interface ArtifactProps {
  canvas: boolean;
  path: string | null;
  children: ReactNode;
  chooseFile(): void;
  addToDraft?: ((text: string) => void) | undefined;
}

const clamp = (value: number, max: number) => Math.min(max, Math.max(0, value));

export function ArtifactView({ canvas, path, children, chooseFile, addToDraft }: ArtifactProps) {
  const { locale } = useI18n();
  const label = threadFileLabel(locale);
  const area = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [phone, setPhone] = useState(false);
  const [zoom, setZoom] = useState<number | null>(null);
  const [tool, setTool] = useState<'pan' | 'mark' | null>(null);
  const [point, setPoint] = useState({ left: 50, top: 50 });
  const drag = useRef<{ left: number; top: number } | null>(null);
  const width = phone ? 390 : 1440;
  const height = phone ? 844 : 900;
  const fit = Math.min(1, (size.width - 40) / width, (size.height - 40) / height);
  const scale = Math.max(.1, zoom ?? fit);
  const ready = Boolean(children && path);
  const marker = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (tool === 'mark') marker.current?.focus({ preventScroll: true });
  }, [tool]);
  useLayoutEffect(() => {
    if (!canvas || !ready || !area.current) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setSize({ width: entry.contentRect.width, height: entry.contentRect.height });
    });
    observer.observe(area.current);
    return () => observer.disconnect();
  }, [canvas, ready]);
  if (!children || !path) return <div className="artifact-empty">
    {canvas ? <Frame /> : <Eye />}
    <p>{label('Select an HTML, Markdown, diagram, PDF or image file.')}</p>
    <button type="button" className="host-secondary-button" onClick={chooseFile}>{label('Choose file')}</button>
  </div>;
  const changeSize = (mobile: boolean) => {
    setPhone(mobile);
    setZoom(null);
    setTool(null);
    setPoint({ left: 50, top: 50 });
  };
  const coordinates = `${Math.round(point.left * width / 100)}, ${Math.round(point.top * height / 100)}`;
  const insert = () => {
    const target = `${path} · ${width} × ${height} · (${coordinates})`;
    addToDraft?.(locale === 'zh-CN' ? `请调整 ${target} 附近的内容（相对当前可见区域左上角）：` : `Please adjust ${target} near this point (from the visible viewport’s top left): `);
    setTool(null);
  };
  const action = (name: string, icon: ReactNode, run: () => void, pressed?: boolean, disabled = false) => (
    <button type="button" title={name} aria-label={name} aria-pressed={pressed} disabled={disabled} onClick={run}>{icon}</button>
  );
  return <div className="artifact-view" onKeyDown={event => {
    if (event.key === 'Escape' && tool) { event.stopPropagation(); setTool(null); }
  }}>
    <div className="artifact-bar">
      <strong title={path}><MiddleName name={path.split(/[\\/]/).at(-1) || path} /></strong>
      {canvas && <>
        <span>{width} × {height}</span>
        {action(label('Desktop'), <Monitor />, () => changeSize(false), !phone)}
        {action(label('Phone'), <Smartphone />, () => changeSize(true), phone)}
      </>}
    </div>
    {!canvas ? <div className="artifact-document">{children}</div> : <>
      <div className="artifact-space" ref={area}>
        <div className="artifact-world">
          <div className="artifact-board" style={{ width: width * scale, height: height * scale }}>
            <div className="artifact-document" inert={tool !== null} style={{ width, height, transform: `scale(${scale})` }}>{children}</div>
            {tool === 'mark' && <button ref={marker} type="button" className="artifact-mark" aria-label={label('Click to mark, or use arrow keys and Enter.')}
              onClick={event => {
                if (!event.detail) { insert(); return; }
                const bounds = event.currentTarget.getBoundingClientRect();
                setPoint({ left: 100 * (event.clientX - bounds.left) / bounds.width, top: 100 * (event.clientY - bounds.top) / bounds.height });
              }} onKeyDown={event => {
                const step = event.shiftKey ? 10 : 1;
                if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key)) return;
                event.preventDefault();
                setPoint({ left: clamp(point.left + (event.key === 'ArrowRight' ? step : event.key === 'ArrowLeft' ? -step : 0), 100),
                  top: clamp(point.top + (event.key === 'ArrowDown' ? step : event.key === 'ArrowUp' ? -step : 0), 100) });
              }}><MapPin aria-hidden="true" style={{ left: `${point.left}%`, top: `${point.top}%` }} /></button>}
          </div>
          {tool === 'pan' && <div className="artifact-pan" onPointerDown={event => {
            if (!area.current || !event.isPrimary) return;
            event.currentTarget.setPointerCapture(event.pointerId);
            drag.current = { left: area.current.scrollLeft + event.clientX, top: area.current.scrollTop + event.clientY };
          }} onPointerMove={event => {
            if (drag.current && area.current && event.isPrimary) area.current.scrollTo(drag.current.left - event.clientX, drag.current.top - event.clientY);
          }} onLostPointerCapture={() => { drag.current = null; }} />}
        </div>
      </div>
      <div className="artifact-foot"><div className="artifact-bar">
        {tool === 'mark' ? <>
          <span aria-live="polite">{coordinates}</span>
          <button type="button" onClick={() => setTool(null)}>{label('Cancel')}</button>
          <button type="button" className="artifact-insert" onClick={insert}>{label('Add to draft')}</button>
        </> : <>
          {action(label('Pan'), <Hand />, () => setTool(tool === 'pan' ? null : 'pan'), tool === 'pan')}
          {action(label('Zoom out'), <Minus />, () => setZoom(Math.max(.1, scale / 1.25)), undefined, scale <= .1)}
          <span>{Math.round(scale * 100)}%</span>
          {action(label('Zoom in'), <Plus />, () => setZoom(Math.min(2, scale * 1.25)), undefined, scale >= 2)}
          {action(label('Fit to panel'), <Maximize />, () => setZoom(null))}
          {addToDraft && action(label('Mark a point'), <MapPin />, () => setTool('mark'))}
        </>}
      </div></div>
    </>}
  </div>;
}
