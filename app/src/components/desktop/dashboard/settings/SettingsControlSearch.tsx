import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import type { SettingsTab } from '../SettingsModal';

const sections: Partial<Record<SettingsTab, string[]>> = {
    general: ['settings.app_language', 'settings.performance_mode', 'settings.strict_upload_order', 'settings.concurrent_uploads', 'settings.concurrent_downloads', 'settings.zip_before_upload', 'settings.dedup_mode', 'settings.video_upload_default', 'settings.videoFilenameCaption', 'common.hide_groups', 'settings.show_existing_folder_tip', 'settings.enable_api_server', 'settings.transcode_cache_limit'],
    proxy: ['common.enable_proxy'],
    vpn: ['settings.vpn_mode'],
    webdav: ['settings.enable_webdav', 'settings.webdav_unlocked'],
};
const advanced = new Set(['settings.enable_api_server', 'settings.transcode_cache_limit']);

export default function SettingsControlSearch({ query, noCategory, openTab }: {
    query: string;
    noCategory: boolean;
    openTab: (tab: SettingsTab, advanced: boolean) => void;
}) {
    const { t, i18n } = useTranslation();
    const results = useRef<HTMLDivElement>(null);
    const cleanup = useRef<() => void>(() => {});
    useEffect(() => () => cleanup.current(), []);
    const fold = (value: string) => value.toLocaleLowerCase(i18n.resolvedLanguage).normalize('NFKC');
    const matches = Object.entries(sections).flatMap(([section, keys]) =>
        keys.filter(key => fold(t(key)).includes(fold(query.trim()))).map(key => ({key, tab:section as SettingsTab})));
    function focus(tab: SettingsTab, key: string) {
        cleanup.current();
        const dialog = results.current?.closest('[role=dialog]');
        if (!dialog) return;
        const find = () => {
            const pane = [...dialog.querySelectorAll<HTMLElement>('[data-ui-motion][aria-label]')].find(
                el => el.dataset.settingsPane === tab && !el.closest('[inert],[hidden],[aria-hidden="true"]'));
            const label = [...pane?.querySelectorAll<HTMLElement>('[aria-label]') ?? []].find(
                el => el.getAttribute('aria-label') === t(key) && el.getClientRects().length);
            const control = label?.matches('input,select,button') ? label : label?.querySelector<HTMLElement>('button:not(:disabled),input,select');
            if (!control || control.matches(':disabled')) return;
            cleanup.current();
            control.focus();
        };
        const observer = new MutationObserver(find);
        observer.observe(dialog, {subtree:true,childList:true,attributes:true,attributeFilter:['inert','hidden','aria-hidden','class','disabled']});
        const timeout = window.setTimeout(() => observer.disconnect(), 2500);
        cleanup.current = () => { observer.disconnect(); window.clearTimeout(timeout); };
        openTab(tab, advanced.has(key));
        requestAnimationFrame(find);
    }
    return <div ref={results}>{matches.map(({key,tab}) => <button key={key} type="button" onClick={() => focus(tab,key)}
        className="quiet-control mb-0.5 block w-full px-3 py-2 text-start text-sm text-app-text-secondary">{t(key)}</button>)}
        {noCategory && !matches.length && <p role="status" className="px-2 py-3 text-metadata text-app-text-secondary">{t('settings.no_categories')}</p>}
    </div>;
}
