import { Trash2, HardDrive, RefreshCw, Database } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { useSettings } from '../../../../../context/SettingsContext';
import { useConfirm } from '../../../../../context/ConfirmContext';
import { useTranslation } from 'react-i18next';
import { CacheEntry } from '../../../../../types';
import { clearImageMemoryCaches } from '../../../../../services/imagePreviewCache';
import { formatBytes } from '../../../../../utils';
import { FfmpegInstallNotice } from '../../../../shared/FfmpegInstallNotice';
import { useCacheSettingsTab } from './useCacheSettingsTab';

export default function CacheSettingsSection() {
    const { t } = useTranslation();
    const { settings, updateSetting } = useSettings();
    const { confirm } = useConfirm();
    const {
        capture, clearing, setClearing, transcodeCache, cacheLoading, cacheError,
        transcodeCapabilities, offlineCache, offlineCacheLoading, setOfflineCacheLoading,
        offlineCacheError, clearingVariant, setClearingVariant, fetchTranscodeCache,
        fetchOfflineCache
    } = useCacheSettingsTab();

    return (
        <section className="space-y-3">
            <h3 className="text-xs font-semibold text-telegram-subtext uppercase tracking-wider flex items-center gap-2">
                <HardDrive className="w-3.5 h-3.5" />
                {t('settings.storage')}
            </h3>

            {/* Transcode Cache Size */}
            <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                        <HardDrive className="w-4 h-4 text-telegram-subtext" />
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.transcode_cache_limit')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.transcode_cache_desc')}</p>
                        </div>
                    </div>
                    <span className="text-sm text-telegram-primary font-mono font-medium">{settings.transcodeCacheMaxGb} GB</span>
                </div>
                <input type="range" min="1" max="50" step="1" value={settings.transcodeCacheMaxGb}
                    aria-label={t('settings.transcode_cache_limit')}
                    onChange={e => {
                        const gb = parseInt(e.target.value);
                        updateSetting('transcodeCacheMaxGb', gb);
                        invoke('cmd_set_transcode_cache_limit', { maxGb: gb }).catch(() => {});
                    }}
                    className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
            </div>

            <div className="flex items-center justify-between gap-3 rounded-lg bg-telegram-hover/50 p-3">
                <div className="flex min-w-0 items-center gap-2">
                    <Database className="h-4 w-4 shrink-0 text-telegram-subtext" />
                    <div className="min-w-0">
                        <p className="text-sm font-medium text-telegram-text">{t('common.offline_files')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.offline_cache_desc')}</p>
                        <p className="mt-1 text-xs font-mono text-telegram-primary">
                            {offlineCacheError
                                ? <span role="alert" className="text-red-400">{t('settings.failed_prefix', { error: offlineCacheError })}</span>
                                : offlineCache
                                ? t('settings.offline_cache_usage', {
                                    count: offlineCache.file_count,
                                    used: formatBytes(offlineCache.total_bytes),
                                    limit: formatBytes(offlineCache.max_bytes),
                                })
                                : t('common.loading')}
                        </p>
                    </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                    <button
                        type="button"
                        onClick={fetchOfflineCache}
                        disabled={offlineCacheLoading}
                        className="rounded-md p-1.5 text-telegram-subtext transition hover:bg-telegram-hover hover:text-telegram-text disabled:opacity-50"
                        title={t('settings.refresh_offline_cache')}
                    >
                        <RefreshCw className={`h-3.5 w-3.5 ${offlineCacheLoading ? 'animate-spin' : ''}`} />
                    </button>
                    <button
                        type="button"
                        disabled={offlineCacheLoading || !offlineCache || offlineCache.file_count === 0}
                        onClick={async () => {
                            const current = capture();
                            const ok = await confirm({
                                title: t('settings.clear_offline_cache_title'),
                                message: t('settings.clear_offline_cache_desc'),
                                confirmText: t('settings.clear'),
                                variant: 'danger',
                            });
                            if (!ok || !current()) return;
                            setOfflineCacheLoading(true);
                            try {
                                await invoke('cmd_clean_preview_cache');
                                clearImageMemoryCaches();
                                await fetchOfflineCache();
                                toast.success(t('settings.offline_cache_cleared'));
                            } catch {
                                toast.error(t('settings.cache_clear_failed'));
                            } finally {
                                setOfflineCacheLoading(false);
                            }
                        }}
                        className="rounded-lg bg-red-500/10 px-3 py-1.5 text-xs font-medium text-red-400 transition hover:bg-red-500/20 disabled:cursor-not-allowed disabled:opacity-50"
                    >
                        {t('settings.clear')}
                    </button>
                </div>
            </div>

            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div className="flex items-center gap-2">
                    <Trash2 className="w-4 h-4 text-telegram-subtext" />
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.clear_local_cache')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.clear_local_cache_desc')}</p>
                    </div>
                </div>
                <button
                    disabled={clearing}
                    onClick={async () => {
                        const current = capture();
                        const ok = await confirm({
                            title: t('settings.clear_cache_title'),
                            message: t('settings.clear_cache_desc'),
                            confirmText: t('settings.clear'),
                            variant: 'danger',
                        });
                        if (!ok || !current()) return;
                        setClearing(true);
                        try {
                            await invoke('cmd_clean_cache');
                            clearImageMemoryCaches();
                            await fetchOfflineCache();
                            toast.success(t('settings.cache_cleared'));
                        } catch {
                            toast.error(t('settings.cache_clear_failed'));
                        } finally {
                            setClearing(false);
                        }
                    }}
                    className="px-3 py-1.5 rounded-lg text-xs font-medium bg-red-500/10 text-red-400 hover:bg-red-500/20 transition disabled:opacity-50 disabled:cursor-not-allowed"
                >
                    {clearing ? t('settings.clearing') : t('settings.clear')}
                </button>
            </div>

            {/* Transcode Cache */}
            <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-3">
                <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                        <HardDrive className="w-4 h-4 text-telegram-subtext" />
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.transcode_cache')}</p>
                            <p className="text-xs text-telegram-subtext">
                                {transcodeCache
                                    ? `${(transcodeCache.total_bytes / 1048576).toFixed(1)} MB / ${(transcodeCache.max_bytes / 1073741824).toFixed(1)} GB${transcodeCache.scan_in_progress ? ' · Inspecting…' : ''}`
                                    : cacheLoading
                                        ? t('common.loading')
                                        : cacheError
                                            ? t('settings.failed_prefix', { error: cacheError })
                                            : t('settings.no_transcoded_cached')}
                            </p>
                        </div>
                    </div>
                    <div className="flex items-center gap-1.5">
                        <button
                            onClick={() => void fetchTranscodeCache(true)}
                            disabled={cacheLoading || transcodeCache?.scan_in_progress || clearingVariant !== null}
                            className="p-1.5 rounded-md hover:bg-telegram-hover text-telegram-subtext hover:text-telegram-text transition"
                            title={t('settings.refresh_links')}
                        >
                            <RefreshCw className={`w-3 h-3 ${cacheLoading || transcodeCache?.scan_in_progress ? 'animate-spin' : ''}`} />
                        </button>
                        <button
                            disabled={cacheLoading || clearingVariant !== null || (!cacheError && (!transcodeCache || transcodeCache.entries.length === 0))}
                            onClick={async () => {
                                const current = capture();
                                const ok = await confirm({
                                    title: t('settings.clear_transcode_title'),
                                    message: t('settings.clear_transcode_message'),
                                    confirmText: t('settings.clear_all'),
                                    variant: 'danger',
                                });
                                if (!ok || !current()) return;
                                setClearingVariant('__all__');
                                try {
                                    const msg = await invoke<string>('cmd_clear_transcode_cache', {});
                                    toast.success(msg);
                                    await fetchTranscodeCache(true);
                                } catch (e) {
                                    toast.error(t('settings.failed_prefix', { error: e }));
                                } finally {
                                    setClearingVariant(null);
                                }
                            }}
                            className="px-2.5 py-1 rounded-md text-[10px] font-medium bg-red-500/10 text-red-400 hover:bg-red-500/20 transition disabled:opacity-50 disabled:cursor-not-allowed"
                        >
                            {clearingVariant === '__all__' ? t('settings.clearing') : t('settings.clear_all')}
                        </button>
                    </div>
                </div>

                <FfmpegInstallNotice available={transcodeCapabilities?.available} />

                {/* Cache entries list */}
                {cacheLoading && !transcodeCache ? (
                    <div className="flex items-center justify-center py-2" role="status" aria-label={t('common.loading')}>
                        <RefreshCw className="w-3 h-3 text-telegram-subtext animate-spin" />
                    </div>
                ) : cacheError ? (
                    <div className="rounded-md border border-red-500/20 bg-red-500/5 p-2.5 text-center" role="alert">
                        <p className="break-words text-[11px] text-red-300">{t('settings.failed_prefix', { error: cacheError })}</p>
                        <button type="button" onClick={() => void fetchTranscodeCache(true)} className="quiet-control mt-2 px-2.5 py-1 text-[10px] text-app-text">
                            <RefreshCw className="h-3 w-3" />
                            {t('settings.retry_encryption_check')}
                        </button>
                    </div>
                ) : transcodeCache && transcodeCache.entries.length > 0 ? (
                    <div className="space-y-1.5 max-h-[200px] overflow-y-auto pr-1 custom-scrollbar">
                        {/* Group HLS variants by file_key (exclude originals, which are cleared via per-file Clear or Clear All) */}
                        {(() => {
                            const grouped: Record<string, CacheEntry[]> = {};
                            for (const e of transcodeCache.entries) {
                                // Skip original entries — they're cleared via per-file or Clear All only
                                if (e.quality === 'original') continue;
                                if (!grouped[e.file_key]) grouped[e.file_key] = [];
                                grouped[e.file_key].push(e);
                            }
                            return Object.entries(grouped).map(([fileKey, entries]) => (
                                <div key={fileKey} className="p-2 rounded bg-telegram-bg/50 border border-telegram-border/30">
                                    <div className="flex items-center justify-between mb-1">
                                        <span className="text-[10px] font-mono text-telegram-subtext truncate max-w-[180px]" title={fileKey}>
                                            {fileKey}
                                        </span>
                                        <button
                                            disabled={clearingVariant !== null}
                                            onClick={async () => {
                                                setClearingVariant(fileKey);
                                                try {
                                                    const msg = await invoke<string>('cmd_clear_transcode_cache', { fileKey });
                                                    toast.success(msg);
                                                    await fetchTranscodeCache();
                                                } catch (e) {
                                                    toast.error(t('settings.failed_prefix', { error: e }));
                                                } finally {
                                                    setClearingVariant(null);
                                                }
                                            }}
                                            className="text-[9px] text-red-400/60 hover:text-red-400 transition px-1 py-0.5 rounded hover:bg-red-500/10 disabled:opacity-30"
                                            title={t('settings.clear_variants_for', { key: fileKey })}
                                        >
                                            {clearingVariant === fileKey ? '...' : t('settings.clear')}
                                        </button>
                                    </div>
                                    <div className="flex flex-wrap gap-1">
                                        {entries.map(e => (
                                            <button
                                                key={`${e.file_key}:${e.quality}`}
                                                disabled={clearingVariant !== null}
                                                onClick={async () => {
                                                    const variantKey = `${e.file_key}:${e.quality}`;
                                                    setClearingVariant(variantKey);
                                                    try {
                                                        const msg = await invoke<string>('cmd_clear_transcode_cache', { fileKey: e.file_key, quality: e.quality });
                                                        toast.success(msg);
                                                        await fetchTranscodeCache();
                                                    } catch (err) {
                                                        toast.error(t('settings.failed_prefix', { error: err }));
                                                    } finally {
                                                        setClearingVariant(null);
                                                    }
                                                }}
                                                className={`flex items-center gap-1 px-1.5 py-0.5 rounded text-[9px] font-medium transition ${
                                                    e.playlist_exists
                                                        ? 'bg-emerald-500/10 text-emerald-400 hover:bg-red-500/10 hover:text-red-400 border border-emerald-500/20'
                                                        : 'bg-amber-500/10 text-amber-400/60 border border-amber-500/20'
                                                } disabled:opacity-30`}
                                                title={`${e.quality} — ${(e.size_bytes / 1048576).toFixed(2)} MB${e.playlist_exists ? ' (ready)' : ' (partial)'}`}
                                            >
                                                    {e.quality === 'original' ? t('settings.original') : e.quality}
                                                <span className="text-[8px] opacity-60">{e.playlist_exists ? '✓' : '~'}</span>
                                            </button>
                                        ))}
                                    </div>
                                </div>
                            ));
                        })()}
                    </div>
                ) : transcodeCache && transcodeCache.entries.length === 0 ? (
                    <p className="text-[11px] text-telegram-subtext/50 text-center py-2">{t('settings.no_transcoded_cached')}</p>
                ) : null}
            </div>
        </section>
    );
}
