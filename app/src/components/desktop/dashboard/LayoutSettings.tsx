import { useState } from 'react';
import { ArrowDown, ArrowUp, GripVertical } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useSettings } from '../../../context/SettingsContext';
import { canEditLayout, defaultLayout, desktopLayout, layoutEdit, sidebarMode, type HomeSection, type SidebarMode } from '../../../services/desktopLayout';

const field = 'quiet-control border border-app-border bg-app-surface px-2 py-1.5 text-ui';
const button = 'quiet-control px-2 py-1.5 text-ui';
const line = 'flex flex-wrap items-center justify-between gap-2';

export function LayoutSettings() {
  const { t } = useTranslation();
  const { settings, updateSettings, persistenceStatus, retryPersistence, hasStoredSettings } = useSettings();
  const [draft, setDraft] = useState(() => desktopLayout(settings.layoutV1));
  const [mode,setMode] = useState(() => sidebarMode(settings));
  const [width, setWidth] = useState(String(draft.sidebarWidth));
  const [drag,setDrag] = useState<HomeSection>();
  const labels = {
    resume: t('v5.resume'), recent:t('v5.recent'), transfers:t('common.transfers'),
  };
  const order = [...draft.sections, ...defaultLayout.sections.filter(id => !draft.sections.includes(id))];
  const move = (id: HomeSection, to: number) => {
    const sections = draft.sections.filter(item => item !== id);
    sections.splice(to, 0, id);
    setDraft({ ...draft, sections });
  };
  const validWidth = Number.isInteger(Number(width)) && Number(width) >= 184 && Number(width) <= 360;
  const reset = (restore: boolean) => {
    const next = restore ? defaultLayout : desktopLayout(settings.layoutV1);
    setDraft(next);
    setWidth(String(next.sidebarWidth));
    setMode(restore ? (settings.sidebarCollapsed ? 'compact' : 'expanded') : sidebarMode(settings));
  };
  const supported = canEditLayout(settings.layoutV1);
  return <fieldset id="drive-layout" tabIndex={-1} className="space-y-3 border-t border-app-border-subtle pt-3">
    <legend className="pe-3 text-ui font-semibold">{t('v5.layout')}</legend>
    <div className="grid grid-cols-1 items-center gap-4 lg:grid-cols-2">
      <div className="space-y-2">
        <label className={line}>{t('v5.mode')}
          <select aria-label={t('v5.mode')} className={field} value={mode} onChange={e => setMode(e.target.value as SidebarMode)}>
            <option value="expanded">{t('v5.expanded')}</option>
            <option value="compact">{t('v5.compact')}</option>
            <option value="hidden">{t('v5.hidden')}</option>
          </select>
        </label>
        <label className={line}>{t('v5.width')}
          <input aria-label={t('v5.width')} className={field + ' w-24'} type="number" min="184" max="360" value={width} aria-invalid={!validWidth}
            onChange={event => setWidth(event.target.value)} />
        </label>
        {!validWidth && <p role="alert" className="text-xs">{t('v5.widthRange')}</p>}
        <label className={line}>{t('v5.density')}
          <select aria-label={t('v5.density')} className={field} value={draft.density} onChange={e => setDraft({...draft,density:e.target.value as typeof draft.density})}>
            <option value="classic">{t('v5.classic')}</option>
            <option value="comfortable">{t('v5.comfortable')}</option>
            <option value="compact">{t('v5.compact')}</option>
          </select>
        </label>
        <label className={line}>{t('v5.startup')}
          <select aria-label={t('v5.startup')} className={field} value={draft.startup} onChange={e => setDraft({...draft,startup:e.target.value as typeof draft.startup})}>
            <option value="recents">{t('common.recents')}</option>
            <option value="home">{t('v5.home')}</option>
          </select>
        </label>
      </div>
      <div aria-hidden="true" className="flex min-h-32 overflow-hidden rounded-container border border-app-border bg-app-canvas text-xs">
        {mode !== 'hidden' && <div className="flex flex-col gap-2 bg-app-sidebar p-2"
          style={{width:mode==='expanded' ? Math.min(50,Math.max(25,Number(width)/7))+'%' : 22}}>
          {[0,1,2,3].map(id => <span key={id} className="h-2 rounded-control bg-app-border-strong" />)}
        </div>}
        <div className="min-w-0 flex-1 p-2">
          <b>{t('v5.home')}</b>
          {draft.sections.map(id => <div key={id} className="truncate border-b border-app-border-subtle"
            style={{paddingBlock: draft.density==='compact'?2:draft.density==='classic'?5:9}}>{labels[id]}</div>)}
        </div>
      </div>
    </div>
    <h4 className="text-ui font-semibold">{t('v5.sections')}</h4>
    <ul>
      {order.map((id,index) => {
        const active = draft.sections.includes(id);
        return <li key={id} className="flex items-center gap-2 text-ui" draggable={active}
          onDragStart={event => {event.dataTransfer.effectAllowed='move'; setDrag(id);}} onDragEnd={() => setDrag(undefined)}
          onDragOver={event => {if(drag && active) event.preventDefault();}}
          onDrop={event => {if(drag && active){event.preventDefault(); move(drag,index); setDrag(undefined);}}}>
          <GripVertical aria-hidden="true" className="h-4 w-4 text-app-text-secondary" />
          <label className="flex flex-1 items-center gap-2"><input type="checkbox" checked={active}
            onChange={() => setDraft({...draft,sections:active ? draft.sections.filter(v => v!==id) : [...draft.sections,id]})} />
            {labels[id]}</label>
          <button type="button" className={button} disabled={!active || !index} onClick={() => move(id,index-1)}
            aria-label={t('v5.up')+' · '+labels[id]}><ArrowUp className="h-4 w-4" /></button>
          <button type="button" className={button} disabled={!active || index===draft.sections.length-1} onClick={() => move(id,index+1)}
            aria-label={t('v5.down')+' · '+labels[id]}><ArrowDown className="h-4 w-4" /></button>
        </li>;
      })}
    </ul>
    {!supported && <p role="status">{t('v5.newer')}</p>}
    {persistenceStatus==='error' && <div role="alert" className={line}>
      {t('common.operation_failed')}
      <button type="button" className={button} onClick={() => void retryPersistence().catch(() => {})}>{t('common.retry')}</button>
    </div>}
    <div className="flex flex-wrap items-center gap-2">
      <button type="button" className={button + ' me-auto'} onClick={() => reset(true)}>{t('v5.restore')}</button>
      <button type="button" className={button} onClick={() => reset(false)}>{t('common.cancel')}</button>
      <button type="button" className={button+' bg-app-accent text-app-accent-contrast disabled:opacity-50'}
        disabled={!supported || !hasStoredSettings || !validWidth}
        onClick={() => updateSettings(layoutEdit(settings,mode,{...draft,sidebarWidth:Number(width)}))}>{t('v5.apply')}</button>
    </div>
  </fieldset>;
}
