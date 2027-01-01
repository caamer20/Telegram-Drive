import type { SettingsTab } from '../SettingsModal';
export const sections: Partial<Record<SettingsTab, string[]>> = {
    general: ['settings.app_language', 'settings.performance_mode', 'settings.strict_upload_order', 'settings.concurrent_uploads', 'settings.concurrent_downloads', 'settings.zip_before_upload', 'settings.dedup_mode', 'settings.video_upload_default', 'settings.videoFilenameCaption', 'common.hide_groups', 'settings.show_existing_folder_tip', 'settings.enable_api_server', 'settings.transcode_cache_limit'],
    themes: ['v5.layout', 'v5.mode', 'v5.width', 'v5.density', 'v5.startup'],
    proxy: ['common.enable_proxy'],
    vpn: ['settings.vpn_mode'],
    webdav: ['settings.enable_webdav', 'settings.webdav_unlocked'],
};
export function settingAvailable(key: string, strictUploadOrder: boolean) {
    return key !== 'settings.concurrent_uploads' || !strictUploadOrder;
}

export const advanced = new Set(['settings.enable_api_server', 'settings.transcode_cache_limit']);

export function focusSetting(dialog: HTMLElement, tab: SettingsTab, text: string, layout = false) {
    let frame = 0;
    const find = () => {
        const pane = [...dialog.querySelectorAll<HTMLElement>('[data-settings-pane]')].find(
            el => el.dataset.settingsPane === tab && !el.closest('[inert],[hidden],[aria-hidden="true"]'));
        const label = layout ? pane?.querySelector<HTMLElement>('#drive-layout') :
            [...pane?.querySelectorAll<HTMLElement>('[aria-label]') ?? []].find(
                el => el.getAttribute('aria-label') === text && el.getClientRects().length);
        const control = label?.matches('input,select,button') ? label : label?.querySelector<HTMLElement>('button:not(:disabled),input,select');
        if (!control || control.matches(':disabled') || !control.getClientRects().length) return;
        cleanup();
        control.focus();
    };
    const observer = new MutationObserver(find);
    const cleanup = () => { observer.disconnect(); window.clearTimeout(timer); cancelAnimationFrame(frame); };
    const timer = window.setTimeout(cleanup, 5000);
    observer.observe(dialog, {subtree:true,childList:true,attributes:true,attributeFilter:['inert','hidden','aria-hidden','class','disabled']});
    frame = requestAnimationFrame(find);
    return cleanup;
}
