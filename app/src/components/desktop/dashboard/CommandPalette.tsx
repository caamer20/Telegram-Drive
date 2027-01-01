import { useLayoutEffect, useRef, useState } from 'react';
import { Search, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { TelegramFile } from '../../../types';
import type { SidebarMode } from '../../../services/desktopLayout';
import { useModalFocus } from '../../../hooks/useModalFocus';
import type { WorkspaceHubTab } from '../../workspace/WorkspaceHub';
import type { SettingsTab } from './SettingsModal';
import { useSettings } from '../../../context/SettingsContext';
import { settingAvailable, sections } from './settings/settingsTargets';
import { describeFileActions } from './fileActionDescriptors';

type Props = {
  file?: TelegramFile;
  navigate: (view: 'home'|'saved'|'recents'|'favorites') => void;
  library: (tab: WorkspaceHubTab) => void;
  settings: (tab: SettingsTab, focus?:string) => void;
  mode: (mode: SidebarMode) => void;
  preview: () => void;
  download: () => void;
  reveal: () => void;
  transfers: () => void;
  help: () => void;
  shortcuts: () => void;
  close: () => void;
  valid: () => boolean;
};

export default function CommandPalette(props: Props) {
  const { t, i18n } = useTranslation();
  const { settings } = useSettings();
  const panel = useRef<HTMLDivElement>(null);
  const sent = useRef(false);
  const [query,setQuery] = useState('');
  const [index,setIndex] = useState(0);
  useModalFocus(panel,props.close);
  const nav = t('v5.navigate'), preferences = t('common.settings'), selected = t('v5.selected');
  const transfers = t('common.transfers'), help = t('v5.help');
  const items: {id:string;group:string;label:string;run:()=>void;hint?:string;keywords?:string;disabled?:boolean}[] = [];
  const add = (group:string,id:string,label:string,run:()=>void,keywords?:string,hint?:string,disabled?:boolean) =>
    items.push({group,id,label,run,keywords,hint,disabled});
  add(nav,'home',t('v5.home'),()=>props.navigate('home'),'dashboard recent');
  add(nav,'saved',t('common.saved_messages'),()=>props.navigate('saved'),'saved self');
  add(nav,'recents',t('common.recents'),()=>props.navigate('recents'));
  add(nav,'favorites',t('common.favorites'),()=>props.navigate('favorites'),'starred');
  add(nav,'smart',t('v5Workspace.smart'),()=>props.library('smart'),'saved searches rules');
  add(nav,'gallery',t('v5.gallery'),()=>props.library('timeline'),t('workspace.tabs.timeline')+' photos videos');
  add(nav,'storage',t('v5.storage'),()=>props.library('storage'),'disk usage');
  add(nav,'offline',t('workspace.tabs.offline'),()=>props.library('offline'));
  add(nav,'notifications',t('v5Activity.notifications'),()=>document.getElementById('desktop-notifications')?.click(),'alerts inbox');
  add(nav,'expanded',t('v5.showExpanded'),()=>props.mode('expanded'),'sidebar','⌘/Ctrl B');
  add(nav,'compact',t('v5.showCompact'),()=>props.mode('compact'),'sidebar','⌘/Ctrl B');
  add(nav,'hidden',t('v5.hide'),()=>props.mode('hidden'),'sidebar','⌘/Ctrl B');
  const absent = !props.file || describeFileActions(props.file).isFolder;
  const reason = absent ? t('v5.selectOne') : undefined;
  add(selected,'preview',t('files.preview'),props.preview,'open',reason ?? 'Enter',absent);
  add(selected,'download',t('files.download'),props.download,'save',reason ?? '⌘/Ctrl D',absent);
  add(selected,'reveal',t('common.show_in_folder'),props.reveal,'locate',reason,absent);
  add(transfers,'queue',transfers,props.transfers,'queue upload download');
  add(transfers,'activity',t('workspace.tabs.activity'),()=>props.library('activity'),'history');
  for (const tab of ['general','themes','privacy','encryption','sharing','sync','advanced','proxy','vpn','webdav','license','about'] as const) {
    const label = t(tab === 'license' ? 'supporter_license.nav_title' : 'settings.tab_'+tab);
    add(preferences,tab,label,()=>props.settings(tab),tab);
    for (const key of sections[tab] ?? []) {
      if (!settingAvailable(key, settings.strictUploadOrder)) continue;
      add(preferences,key,t(key),()=>props.settings(tab,key),key === 'v5.layout' ? 'appearance density sidebar' : key.replace(/_/g,' '),label);
    }
  }
  add(help,'help',help,props.help,'tour guide support');
  add(help,'shortcuts',t('ui_copy.keyboard_shortcuts'),props.shortcuts,'hotkeys','?');
  const fold = (text:string) => text.normalize('NFKC').toLocaleLowerCase(i18n.resolvedLanguage);
  const words = fold(query.trim()).split(/\s+/);
  const matches = items.filter(item=>{
    const target = fold([item.label,item.group,item.keywords].join(' '));
    return words.every(word=>target.includes(word));
  });
  const active = matches[index];
  const run = (item:typeof active) => {
    if (!item || item.disabled || sent.current) return;
    sent.current=true;
    props.close();
    if (props.valid()) item.run();
  };
  useLayoutEffect(() => {
    panel.current?.querySelector('[aria-selected=true]')?.scrollIntoView({block:'nearest'});
  },[index,query]);
  const title = t('v5.commands');
  return <div className="fixed inset-0 z-[230] flex items-start justify-center bg-app-overlay px-4 pt-16" onMouseDown={props.close}>
    <div ref={panel} onKeyDown={event=>{
      if (event.nativeEvent.isComposing || !matches.length) return;
      if (event.key==='Enter' && (event.target instanceof HTMLInputElement || event.target===event.currentTarget.querySelector('#drive-actions'))) {
        event.preventDefault();
        if (!event.repeat) run(active);
      }
      if (event.key==='ArrowDown' || event.key==='ArrowUp') {
        event.preventDefault();
        const step = event.key==='ArrowDown' ? 1 : -1;
        setIndex(value=>(value+step+matches.length)%matches.length);
      }
    }} role="dialog" aria-modal="true" aria-label={title} tabIndex={-1} className="quiet-raised w-full max-w-xl overflow-hidden" onMouseDown={event=>event.stopPropagation()}>
      <div className="flex items-center gap-3 border-b border-app-border p-3">
        <Search aria-hidden="true" className="h-4 w-4"/>
        <input type="search" data-modal-autofocus className="min-w-0 flex-1 bg-transparent text-app-text" placeholder={title}
          aria-label={title} aria-controls="drive-actions" aria-activedescendant={active && 'action-'+active.id}
          value={query} onChange={event=>{setQuery(event.target.value);setIndex(0);}}
        />
        <button className="quiet-control p-2" type="button" onClick={props.close} aria-label={t('common.close')}><X className="h-4 w-4"/></button>
      </div>
      <div id="drive-actions" role="listbox" tabIndex={0} aria-activedescendant={active && 'action-'+active.id} aria-label={title} className="custom-scrollbar max-h-[65vh] overflow-y-auto p-2">
        {matches.map((item,at)=><div key={item.id} role="presentation">
          {matches[at-1]?.group!==item.group && <p className="px-3 pb-1 pt-3 text-metadata font-medium text-app-text-secondary">{item.group}</p>}
          <button type="button" id={'action-'+item.id} role="option" aria-selected={at===index} tabIndex={-1}
            disabled={item.disabled} onMouseDown={event=>event.preventDefault()} onClick={()=>run(item)}
            className={'quiet-control flex w-full items-center justify-between gap-3 px-3 py-2 text-start text-ui disabled:opacity-60 '+(at===index?'bg-app-selected text-app-accent':'')}>
            {item.label}{item.hint && <span className="text-end text-metadata text-app-text-secondary">{item.hint}</span>}
          </button>
        </div>)}
      </div>
      {!matches.length && <p role="status" className="p-4 text-center text-ui">{t('v5.noCommands')}</p>}
    </div>
  </div>;
}
