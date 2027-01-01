import { openFromButton } from '../../shared/dialogTrigger';
import { useEffect, useId, useRef, useState } from 'react';
import { ArrowLeft, ChevronRight, Images, Play, SlidersHorizontal } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useQuery } from '@tanstack/react-query';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { TelegramFile, TelegramFolder } from '../../../types';
import { formatBytes } from '../../../utils';
import { fileTypeFacet, isGalleryFile } from '../../../services/searchPolicy';
import { sanitizeDisplayName, uploadDestinationLabel } from '../../../utils/displayName';
import { fromPlaybackFile, playbackTime, readPlayback, PLAYBACK_CHANGED } from '../../../services/playbackHistory';
import { normalizeListedFile } from '../../../services/fileListRefresh';
import type { DesktopLayout } from '../../../services/desktopLayout';
import { workspaceFileKey } from '../../../services/workspace';
import { useModalFocus } from '../../../hooks/useModalFocus';
import { WorkspaceThumbnail } from '../../workspace/MediaTimeline';
import { FileTypeIcon } from '../../shared/FileTypeIcon';

const link = 'quiet-control flex items-center gap-1.5 px-2 py-1.5 text-ui text-app-accent';
const row = 'flex items-center justify-between gap-2';

interface Props {
  ownerId: string;
  folders: TelegramFolder[];
  layout: DesktopLayout;
  transferCount: number;
  onOpen: (file: TelegramFile, files: TelegramFile[]) => void;
  onBack: () => void;
  onSettings: () => void;
  onHelp: () => void;
  onTransfers: () => void;
  onLibrary: (view: 'timeline'|'watch') => void;
  onNavigate: (view: 'recents'|'saved') => void;
}

export function HomeDashboard({ ownerId, folders, layout, transferCount, onOpen, onBack, onSettings, onHelp, onTransfers, onLibrary, onNavigate }: Props) {
  const { t } = useTranslation();
  // A previous visit may still have an in-flight read when access changes.
  const visit = useId();
  const media = layout.sections.includes('resume');
  const activity = media || layout.sections.includes('recent');
  const recent = useQuery({
    queryKey:['home',ownerId,visit,'recents'], enabled:activity, retry:false, gcTime:0, refetchOnWindowFocus:false, networkMode:'always',
    queryFn:async () => (await invoke<TelegramFile[]>('cmd_get_file_activity',{ownerId,view:'recents',limit:24}))
      .slice(0,24).map(normalizeListedFile),
  });
  const playback = useQuery({
    queryKey:['home',ownerId,visit,'playback'], enabled:media, retry:false, gcTime:0, refetchOnWindowFocus:false, networkMode:'always',
    queryFn:() => readPlayback(ownerId),
  });
  const refresh = recent.refetch, refreshMedia = playback.refetch;
  useEffect(() => {
    if (!activity) return;
    let active = true;
    const stop = listen<{ownerId:string}>('file-inventory-changed', ({payload}) => {
      if (active && payload.ownerId === ownerId) void refresh();
    });
    const changed = (event: Event) => {
      if (media && (event as CustomEvent).detail?.ownerId === ownerId) void refreshMedia();
    };
    window.addEventListener(PLAYBACK_CHANGED, changed);
    return () => { active=false; void stop.then(dispose => dispose()).catch(() => {}); window.removeEventListener(PLAYBACK_CHANGED, changed); };
  },[ownerId,activity,media,refresh,refreshMedia]);
  const visibleFolders = new Set(folders.map(folder => folder.id));
  const safe = (file: TelegramFile) => (file.folder_id === null ||
    (file.folder_id !== undefined && visibleFolders.has(file.folder_id))) &&
    (file.encryption_state ?? file.encryption?.state ?? 'plain') === 'plain';
  // Use the same permitted set for rendering, asset requests and preview neighbors.
  const files = (recent.data ?? []).filter(safe);
  let unavailable = activity && files.length !== (recent.data?.length ?? 0);
  const folder = (file: TelegramFile) => file.folder_id === null ? t('common.saved_messages')
    : sanitizeDisplayName(folders.find(entry=>entry.id===file.folder_id)?.name ?? '');
  const entries = new Map<string,{file:TelegramFile;progress?:number}>();
  for (const item of playback.data?.items ?? []) {
    if (item.ownerId !== ownerId || item.completed || item.positionMs <= 0) continue;
    const file = fromPlaybackFile(item);
    if (!safe(file)) { unavailable = true; continue; }
    if (fileTypeFacet(file) === 'video') entries.set(workspaceFileKey(file), {file,progress:item.positionMs});
    if (entries.size === 3) break;
  }
  for (const file of files) {
    if (entries.size === 3) break;
    const key = workspaceFileKey(file);
    if (!entries.has(key) && isGalleryFile(file)) entries.set(key,{file});
  }
  const cards = [...entries.values()];
  const state = (loading:boolean,failed:boolean,retry:()=>void) => loading ? <p role="status">{t('common.loading')}</p> : failed ?
    <div className={row} role="status">{t('common.operation_failed')}<button type="button" className={link} onClick={retry}>{t('common.retry')}</button></div> : null;
  return <div className="custom-scrollbar min-h-0 flex-1 space-y-5 overflow-y-auto px-3 py-3 lg:px-5">
    <div className={row}>
      <button type="button" className={link} onClick={onBack}><ArrowLeft className="h-4 w-4 rtl:rotate-180"/>{t('v5.backFiles')}</button>
      <button type="button" className={link} onClick={openFromButton(onSettings)}><SlidersHorizontal className="h-4 w-4"/>{t('v5.customize')}</button>
    </div>
    {unavailable && <p role="status" className="text-ui text-app-text-secondary">{t('v5.unavailable')}</p>}
    {layout.sections.map(id => {
      if (id === 'resume') return cards.length || playback.isError || playback.isFetching ? <section key={id} className="space-y-3">
        <div className={row}><h2 className="text-app-title font-semibold">{t('v5.resume')}</h2>
          <div className="flex flex-wrap">
            {cards.some(item => item.progress) && <button type="button" className={link} onClick={() => onLibrary('watch')}>{t('playback.continue_watching','Continue watching')}</button>}
            <button type="button" className={link} onClick={() => onLibrary('timeline')}><Images className="h-4 w-4"/>{t('v5.openGallery')}</button>
          </div>
        </div>
        {state(playback.isFetching && !cards.length,playback.isError,()=>void refreshMedia())}
        <div className="grid grid-cols-2 gap-3 lg:grid-cols-3">
          {cards.map(({file,progress})=>{
            const key = workspaceFileKey(file);
            return <button type="button" key={key} onClick={openFromButton(() => onOpen(file,cards.map(item=>item.file)))}
              aria-label={t('v5.openFile',{name:sanitizeDisplayName(file.name)})}
              className="min-w-0 overflow-hidden rounded-container border border-app-border bg-app-surface text-start hover:border-app-accent">
              <div className="relative aspect-[2/1] overflow-hidden">
                <WorkspaceThumbnail ownerId={ownerId} file={{...file,folder_id:file.folder_id!,folderName:folder(file),key,tags:[],collectionIds:[]}} />
                {progress && <span className="absolute bottom-2 start-2 flex items-center gap-1 rounded-control bg-app-surface px-2 py-1 text-xs"><Play className="h-3 w-3"/>{playbackTime(progress)}</span>}
              </div>
              <div className="p-3"><p className="truncate text-ui font-semibold"><bdi>{sanitizeDisplayName(file.name)}</bdi></p>
                <p className="truncate text-metadata text-app-text-secondary">{folder(file)} · {formatBytes(file.size)}</p></div>
            </button>;
          })}
        </div>
      </section> : null;
      if (id === 'recent') return files.length || recent.isFetching || recent.isError ? <section key={id}>
        <div className={row}><h2 className="text-app-title font-semibold">{t('v5.recent')}</h2>
          <button type="button" className={link} onClick={() => onNavigate('recents')}>{t('v5.viewAll')}<ChevronRight className="h-4 w-4 rtl:rotate-180"/></button></div>
        {state(recent.isFetching && !files.length,recent.isError,()=>void refresh())}
        {files.slice(0,6).map(file => <button type="button" key={workspaceFileKey(file)}
          className="flex w-full min-w-0 items-center gap-3 border-b border-app-border-subtle px-2 text-start text-ui hover:bg-app-hover"
          style={{minHeight:layout.density==='compact'?42:layout.density==='comfortable'?62:52}}
          onClick={openFromButton(() => onOpen(file,files))}>
          <FileTypeIcon filename={file.name} className="h-6 w-6"/>
          <bdi className="min-w-0 flex-1 truncate font-medium">{sanitizeDisplayName(file.name)}</bdi>
          <span className="w-1/4 truncate text-metadata text-app-text-secondary">{folder(file)}</span>
          <span className="text-metadata tabular-nums text-app-text-secondary">{formatBytes(file.size)}</span>
        </button>)}
      </section> : null;
      return transferCount ? <button key={id} type="button" className={link} onClick={onTransfers}>{t('common.transfers')} · {transferCount}<ChevronRight className="h-4 w-4 rtl:rotate-180"/></button> : null;
    })}
    {media && !layout.sections.includes('recent') && recent.isError && state(false,true,()=>void refresh())}
    {!files.length && !cards.length && !recent.isFetching && !playback.isFetching &&
      <div className="flex flex-wrap justify-center gap-2 py-8">
        <button className={link} type="button" onClick={() => onNavigate('saved')}>{t('v5.openSaved')}</button>
        <button className={link} type="button" onClick={openFromButton(onHelp)}>{t('v5.help')}</button>
      </div>}
  </div>;
}

export function HomeUpload({folders,onClose,onConfirm}:{folders:TelegramFolder[];onClose:()=>void;onConfirm:(destination:number|null)=>void}) {
  const { t } = useTranslation();
  const dialog = useRef<HTMLFormElement>(null);
  const [selected,setSelected] = useState('');
  const ready = selected === 'saved' || folders.some(folder => String(folder.id) === selected);
  useModalFocus(dialog,onClose);
  return <div className="fixed inset-0 z-[220] grid place-items-center bg-app-overlay p-4" onMouseDown={onClose}>
    <form ref={dialog} role="dialog" aria-modal="true" aria-labelledby="home-destination" className="quiet-raised w-full max-w-sm space-y-4 p-5"
      onMouseDown={event=>event.stopPropagation()} onSubmit={event=>{event.preventDefault();if(ready)onConfirm(selected==='saved'?null:Number(selected));}}>
      <h2 id="home-destination" className="text-app-title font-semibold">{t('v5.uploadDestination')}</h2>
      <select data-modal-autofocus aria-labelledby="home-destination" className="quiet-control w-full bg-app-surface p-2" value={selected} onChange={e=>setSelected(e.target.value)}>
        <option disabled value="">{t('v5.chooseFolder')}</option>
        <option value="saved">{t('common.saved_messages')}</option>
        {folders.map(folder=><option key={folder.id} value={folder.id}>{uploadDestinationLabel(folder, t('settings.public'))}</option>)}
      </select>
      <div className="flex justify-end gap-2">
        <button type="button" className={link} onClick={onClose}>{t('common.cancel')}</button>
        <button type="submit" className="quiet-control bg-app-accent px-3 py-2 text-app-accent-contrast disabled:opacity-50" disabled={!ready}>{t('v5.continue')}</button>
      </div>
    </form>
  </div>;
}
