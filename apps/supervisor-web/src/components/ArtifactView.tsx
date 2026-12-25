import { lazy, Suspense, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Eye, Frame, Hand, MapPin, Maximize, Minus, Monitor, Plus, Smartphone, ScanSearch } from 'lucide-react';
import { CanvasMarks } from './CanvasMarks';
import type { HtmlSource } from './HtmlInspector';
import { MiddleName } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { threadFileLabel } from '../lib/threadFilesI18n';

interface ArtifactProps {
  canvas: boolean;
  path: string | null;
  children: ReactNode;
  chooseFile(): void;
  addToDraft?: ((text: string, image?:File) => void) | undefined;
  html?: HtmlSource | undefined;
  canAttach?: boolean;
}

const HtmlInspector = lazy(() => import('./HtmlInspector').then(module => ({default:module.HtmlInspector})));

export function ArtifactView({ canvas, path, children, chooseFile, addToDraft, html, canAttach }: ArtifactProps) {
  const { locale } = useI18n();
  const label = threadFileLabel(locale);
  const area = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [phone, setPhone] = useState(false);
  const [zoom, setZoom] = useState<number | null>(null);
  const [tool, setTool] = useState<'pan' | 'mark' | 'inspect' | null>(null);
  const [toolbar,setToolbar] = useState<HTMLDivElement | null>(null);
  const drag = useRef<{ left: number; top: number } | null>(null);
  const width = phone ? 390 : 1440;
  const height = phone ? 844 : 900;
  const fit = Math.min(1, (size.width - 40) / width, (size.height - 40) / height);
  const scale = Math.max(.1, zoom ?? fit);
  const ready = Boolean(children && path);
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
  };
  const action = (name: string, icon: ReactNode, run: () => void, pressed?: boolean, disabled = false) => (
    <button type="button" title={name} aria-label={name} aria-pressed={pressed} disabled={disabled} onClick={run}>{icon}</button>
  );
  return <div className="artifact-view" onKeyDown={event => {
    if (event.key === 'Escape' && tool) { event.stopPropagation(); setTool(null); }
  }}>
    <div className="artifact-bar">
      <strong title={path}><MiddleName name={path.split(/[\\/]/).at(-1) || path} /></strong>
      {html && html.source.length <= 512000 && addToDraft && action(label('Inspect HTML'), <ScanSearch />, () => setTool(tool==='inspect' ? null : 'inspect'),tool==='inspect')}
      {canvas && <>
        <span>{width} × {height}</span>
        {action(label('Desktop'), <Monitor />, () => changeSize(false), !phone)}
        {action(label('Phone'), <Smartphone />, () => changeSize(true), phone)}
      </>}
    </div>
    {tool === 'inspect' && html && addToDraft ? <Suspense fallback={<div className="product-skeleton" />}><HtmlInspector html={html} path={path} add={addToDraft} review={chooseFile} close={() => setTool(null)} /></Suspense> : !canvas ? <div className="artifact-document">{children}</div> : <>
      <div className="artifact-space" ref={area}>
        <div className="artifact-world">
          <div className="artifact-board" style={{ width: width * scale, height: height * scale }}>
            <div className="artifact-document" inert={tool !== null} style={{ width, height, transform: `scale(${scale})` }}>{children}</div>
            {tool === 'mark' && <CanvasMarks path={path} width={width} height={height} toolbar={toolbar}
              canAttach={!!canAttach && /\.(html?|png|jpe?g|webp|gif)$/i.test(path)} cancel={() => setTool(null)}
              insert={(text,image) => {addToDraft?.(text,image);setTool(null);}} />}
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
      <div className="artifact-foot"><div className="artifact-bar" ref={setToolbar}>
        {tool !== 'mark' && <>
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
