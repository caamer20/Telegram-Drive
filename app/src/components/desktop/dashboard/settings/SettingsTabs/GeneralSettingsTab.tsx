import i18n from '../../../../../i18n';
import { lazy, useCallback } from 'react';
import { Download, Upload, Globe, RefreshCw, Folder, FolderArchive, Zap, Gauge, Sparkles, Monitor, Languages, Play, Tag } from 'lucide-react';
import { toast } from 'sonner';
import { useSettings } from '../../../../../context/SettingsContext';
import { useTranslation } from 'react-i18next';
import { LANGUAGES, type LanguagePreference } from '../../../../../i18n/languages';
import { SettingsRow, SettingsStepper, SettingsToggle } from '../SettingsControls';
import { DesktopBehaviorSettings } from '../DesktopBehaviorSettings';
import { useUpdates } from '../../../../../context/UpdateContext';
import { useMotionPolicy } from '../../../../../context/MotionContext';
import { LazyFeatureBoundary } from '../../../../shared/LazyFeatureBoundary';
import type { UploadDedupMode } from '../../../../../types/settings';
import CacheSettingsSection from './CacheSettingsSection';

const ApiSettingsTab = lazy(() => import('./ApiSettingsTab'));

export default function GeneralSettingsTab({ showGeneralAdvanced, openAdvanced, openAccessInfo }: {
    showGeneralAdvanced: boolean;
    openAdvanced: () => void;
    openAccessInfo: () => void;
}) {
    const { t } = useTranslation();
    const { settings, updateSetting } = useSettings();
    const { reducedMotion } = useMotionPolicy();
    const {
        checking: updateChecking,
        available: updateAvailable,
        version: updateVersion,
        downloading: updateDownloading,
        progress: updateProgress,
        managedByPackageManager,
        checkForUpdates,
        downloadAndInstall,
    } = useUpdates();

    const handleCheckForUpdates = useCallback(async () => {
        const result = await checkForUpdates();
        if (result.error) {
            if (result.error.includes('dev') || result.error.includes('no current version')) {
                toast.info(t('settings.update_prod_only_toast'));
            } else {
                toast.error(t('settings.update_check_failed_toast', { error: result.error }));
            }
        } else if (result.version) {
            toast.success(t('settings.update_available_toast', { version: result.version }));
        } else {
            toast.success(t('settings.latest_version_toast'));
        }
    }, [checkForUpdates, t]);

    const handleInstallUpdate = useCallback(async () => {
        const result = await downloadAndInstall();
        if (result.error) toast.error(t('settings.update_failed_toast', { error: result.error }));
    }, [downloadAndInstall, t]);

    return (
        <div className="w-full space-y-6">
            <section className="settings-group">
                <h3 className="flex items-center gap-2"><Languages className="h-3.5 w-3.5" aria-hidden="true" />{t('settings.language_region')}</h3>
                <SettingsRow icon={<Globe className="h-4 w-4" />} title={t('settings.app_language')} description={t('settings.choose_language')} control={(
                    <select value={settings.language} onChange={event => updateSetting('language', event.target.value as LanguagePreference)} aria-label={t('settings.app_language')} className="settings-select">
                        {LANGUAGES.map(lang => <option key={lang.code} value={lang.code}>{lang.nativeLabel}</option>)}
                    </select>
                )} />
            </section>
            <div className="settings-group p-4"><DesktopBehaviorSettings /></div>
            <section className="settings-group">
                <h3 className="flex items-center gap-2"><Zap className="h-3.5 w-3.5" aria-hidden="true" />{t('settings.performance_mode')}</h3>
                <SettingsRow icon={<Zap className="h-4 w-4 text-telegram-subtext" />} title={t('settings.performance_mode')} description={t('settings.performance_mode_desc')} control={<SettingsToggle checked={settings.performanceMode} label={t('settings.performance_mode')} onChange={() => updateSetting('performanceMode', !settings.performanceMode)} />} />
                <SettingsRow icon={<Monitor className="h-4 w-4 text-telegram-subtext" />} title={t('settings.linux_rendering_fix')} description={t('settings.linux_rendering_desc')} control={<SettingsToggle checked={settings.linuxRenderingFix} label={t('settings.linux_rendering_fix')} onChange={() => { updateSetting('linuxRenderingFix', !settings.linuxRenderingFix); toast.info(t('settings.restart_app_toast'), { duration: 5000 }); }} />} />
            </section>
            {/* Transfers Section */}
            <section className="settings-group">
                <h3 className="text-xs font-semibold text-telegram-subtext uppercase tracking-wider flex items-center gap-2">
                    <Upload className="w-3.5 h-3.5" />
                    {t('settings.transfers')}
                </h3>

                <SettingsRow
                    title={t('settings.strict_upload_order')}
                    description={t('settings.strict_upload_order_desc')}
                    control={<SettingsToggle checked={settings.strictUploadOrder} label={t('settings.strict_upload_order')} onChange={() => updateSetting('strictUploadOrder', !settings.strictUploadOrder)} />}
                />

                {!settings.strictUploadOrder && (
                    <SettingsRow
                        icon={<Upload className="h-4 w-4 text-telegram-subtext" />}
                        title={t('settings.concurrent_uploads')}
                        description={t('settings.max_uploads_desc')}
                        control={<SettingsStepper value={settings.maxConcurrentUploads} minimum={1} maximum={10} label={t('settings.concurrent_uploads')} onChange={value => updateSetting('maxConcurrentUploads', value)} />}
                    />
                )}

                <SettingsRow
                    icon={<Download className="h-4 w-4 text-telegram-subtext" />}
                    title={t('settings.concurrent_downloads')}
                    description={t('settings.max_downloads_desc')}
                    control={<SettingsStepper value={settings.maxConcurrentDownloads} minimum={1} maximum={10} label={t('settings.concurrent_downloads')} onChange={value => updateSetting('maxConcurrentDownloads', value)} />}
                />

                <SettingsRow
                    title={t('settings.dedup_mode')}
                    description={t('settings.dedup_help')}
                    control={(
                        <select
                            value={settings.dedupMode}
                            aria-label={t('settings.dedup_mode')}
                            onChange={event => updateSetting('dedupMode', event.target.value as UploadDedupMode)}
                            className="settings-select"
                        >
                            <option value="off">{t('settings.off')}</option>
                            <option value="skip">{t('downloadCollision.skip')}</option>
                            <option value="instant_copy">{t('settings.dedup_copy')}</option>
                        </select>
                    )}
                />

                <SettingsRow icon={<FolderArchive className="h-4 w-4 text-telegram-subtext" />} title={t('settings.zip_before_upload')} description={t('settings.zip_folders_desc')} control={<SettingsToggle checked={settings.zipFolders} label={t('settings.zip_before_upload')} onChange={() => updateSetting('zipFolders', !settings.zipFolders)} />} />

                <SettingsRow
                    icon={<Play className="h-4 w-4 text-telegram-subtext" />}
                    title={t('settings.video_upload_default')}
                    description={t('settings.video_upload_desc')}
                    control={(
                        <select
                            value={settings.videoUploadMode}
                            onChange={event => updateSetting('videoUploadMode', event.target.value as 'file' | 'media')}
                            aria-label={t('settings.video_upload_default')}
                            className="settings-select"
                        >
                            <option value="file">{t('settings.video_upload_file')}</option>
                            <option value="media">{t('settings.video_upload_media')}</option>
                        </select>
                    )}
                />

                <SettingsRow icon={<Play className="h-4 w-4" />} title={t('settings.videoFilenameCaption')} description={t('settings.videoFilenameCaptionDesc')} control={<SettingsToggle checked={settings.videoFilenameCaption} label={t('settings.videoFilenameCaption')} onChange={() => updateSetting('videoFilenameCaption', !settings.videoFilenameCaption)} />} />
            </section>
            <section className="settings-group" aria-labelledby="general-folders-title">
                <h3 id="general-folders-title" className="flex items-center gap-2">
                    <Folder className="h-3.5 w-3.5" aria-hidden="true" />{t('common.folders')}
                </h3>
                <SettingsRow icon={<Tag className="h-4 w-4 text-telegram-subtext" />} title={t('common.hide_groups')} description={t('common.hide_groups_desc')} control={<SettingsToggle checked={settings.hideGroups} label={t('common.hide_groups')} onChange={() => updateSetting('hideGroups', !settings.hideGroups)} />} />
                <SettingsRow
                    title={t('settings.show_existing_folder_tip')}
                    description={t('settings.show_existing_folder_tip_desc')}
                    control={<SettingsToggle
                        checked={settings.showExistingFolderTip}
                        label={t('settings.show_existing_folder_tip')}
                        onChange={() => updateSetting('showExistingFolderTip', !settings.showExistingFolderTip)}
                    />}
                />
            </section>

            {!showGeneralAdvanced && (
                <button type="button" onClick={openAdvanced} className="quiet-surface flex w-full items-center justify-between p-4 text-start hover:border-app-accent/30 hover:bg-app-hover"><span><strong className="block text-sm text-app-text">{i18n.t('ui_copy.advanced_settings')}</strong><span className="mt-1 block text-xs text-app-text-secondary">REST API, WebDAV, proxy, VPN, and network tuning</span></span><Gauge className="h-5 w-5 text-app-accent" /></button>
            )}

            {showGeneralAdvanced && (
                <LazyFeatureBoundary>
                    <ApiSettingsTab openAccessInfo={openAccessInfo} />
                </LazyFeatureBoundary>
            )}
            <CacheSettingsSection />

            {/* Updates Section */}
            <section className="space-y-3">
                <h3 className="text-xs font-semibold text-telegram-subtext uppercase tracking-wider flex items-center gap-2">
                    <Sparkles className="w-3.5 h-3.5" />
                    {t('settings.updates')}
                </h3>

                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-3">
                    <div className="flex items-center justify-between">
                        <div className="flex items-center gap-2">
                            <Download className="w-4 h-4 text-telegram-subtext" />
                            <div>
                                <p className="text-sm text-telegram-text font-medium">{t('settings.check_for_updates')}</p>
                                <p className="text-xs text-telegram-subtext">
                                    {updateVersion ? t('settings.update_available', { version: updateVersion }) : t('settings.check_updates_desc')}
                                </p>
                            </div>
                        </div>
                        {updateAvailable && !updateDownloading ? (
                            <button
                                onClick={handleInstallUpdate}
                                className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-app-accent text-app-accent-contrast hover:bg-app-accent-hover transition"
                            >
                                <Download className="w-3 h-3" />
                                {managedByPackageManager ? t('files.open') : t('settings.update_restart')}
                            </button>
                        ) : updateDownloading ? (
                            <div className="flex items-center gap-2">
                                <RefreshCw className="w-3.5 h-3.5 text-telegram-primary animate-spin" />
                                <span className="text-xs text-telegram-primary font-mono">{updateProgress}%</span>
                            </div>
                        ) : (
                            <button
                                onClick={handleCheckForUpdates}
                                disabled={updateChecking}
                                className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-telegram-primary/10 text-telegram-primary hover:bg-telegram-primary/20 transition disabled:opacity-50"
                            >
                                <RefreshCw className={`w-3 h-3 ${updateChecking ? 'animate-spin' : ''}`} />
                                {updateChecking ? t('settings.checking') : t('settings.check_now')}
                            </button>
                        )}
                    </div>
                    {updateDownloading && (
                        <div className="w-full h-1.5 bg-telegram-border rounded-full overflow-hidden">
                            <div
                                className="h-full bg-app-accent rounded-full"
                                style={{ width: `${updateProgress}%`, transition: reducedMotion ? 'none' : 'width 120ms linear' }}
                            />
                        </div>
                    )}
                </div>
            </section>
        </div>
    );
}
