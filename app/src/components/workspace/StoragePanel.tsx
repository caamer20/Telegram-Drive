import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { HardDrive, RefreshCw, ShieldCheck, Trash2 } from 'lucide-react';
import { useActionScope } from '../../hooks/useActionScope';
import { clearDeviceStorage, readDeviceStorage, saveStorageLimits, type StorageCategory, type StorageLimits } from '../../services/deviceStorage';
import { formatBytes } from '../../utils';
import { DeviceBreakdown, IndexedStorage, type AnalyticsProps } from './StorageAnalytics';
import { HelpTip } from '../desktop/dashboard/HelpTip';

const MIB = 1024 * 1024;
const button = 'min-h-11 rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm disabled:opacity-40';
const ranges = [['previews', 256, 51200, 256], ['thumbnails', 32, 2048, 32], ['converted', 256, 102400, 256]] as const;
type Notice = 'busy' | 'error' | 'changed' | 'cleared' | 'saved';

const eligible = (category: StorageCategory) => category.measured !== false && category.reclaimableBytes > 0
    && ['previews', 'thumbnails', 'nativePreviews', 'converted', 'staging'].includes(category.id);

export function StoragePanel(props: AnalyticsProps) {
    return <OwnerStorage key={props.ownerId} {...props} />;
}

function OwnerStorage({ ownerId, onStorageView, onReviewCleanup }: AnalyticsProps) {
    const { t } = useTranslation();
    const capture = useActionScope(ownerId);
    const query = useQuery({
        queryKey: ['device-storage', ownerId], gcTime: 0, retry: false,
        networkMode: 'always', refetchOnWindowFocus: false, refetchOnReconnect: false,
        queryFn: async ({ signal }) => {
            const result = await readDeviceStorage(ownerId);
            signal.throwIfAborted();
            return result;
        },
    });
    const data = query.data?.ownerId === ownerId ? query.data : undefined;
    const [draft, setDraft] = useState<StorageLimits | null>(null);
    const limits = draft ?? data?.limits;
    const [confirm, setConfirm] = useState<StorageCategory | null>(null);
    const [busy, setBusy] = useState(false);
    const [message, setMessage] = useState<Notice | null>(null);
    const [change, setChange] = useState<{ id: StorageCategory['id']; before: number; after: number } | null>(null);
    const confirmation = useRef<HTMLElement>(null);
    const feedback = useRef<HTMLParagraphElement>(null);
    const trigger = useRef<HTMLButtonElement | null>(null);
    const label = (id: StorageCategory['id']) => id === 'nativePreviews'
        ? t('v5Storage.native') : t(`storage.categories.${id}`);
    const review = (id: StorageCategory['id']) => {
        const card = document.getElementById(`device-category-${id}`);
        card?.scrollIntoView({ block: 'center' });
        card?.focus({ preventScroll: true });
    };
    useEffect(() => {
        if (confirm) {
            confirmation.current?.scrollIntoView({ block: 'center' });
            confirmation.current?.focus({ preventScroll: true });
        }
    }, [confirm]);
    useEffect(() => {
        if (message || query.isError) {
            feedback.current?.scrollIntoView({ block: 'center' });
            feedback.current?.focus({ preventScroll: true });
        }
    }, [message, query.isError, confirm]);

    const dismiss = () => {
        setConfirm(null);
        setMessage(null);
        if (trigger.current?.isConnected) trigger.current.focus();
    };
    const run = async (category?: StorageCategory) => {
        if (busy || query.isFetching || query.isError || !limits) return;
        const current = capture();
        if (!current()) return;
        setBusy(true);
        setMessage(null);
        setChange(null);
        try {
            if (category) {
                // Check again after the user reviews the estimate. Transfers and
                // conversions can change eligibility while the prompt is open.
                const fresh = await query.refetch({ throwOnError: true });
                if (!current()) return;
                const item = fresh.data?.categories.find(candidate => candidate.id === category.id);
                if (!item || !eligible(item) || item.bytes !== category.bytes
                    || item.fileCount !== category.fileCount || item.reclaimableBytes !== category.reclaimableBytes) {
                    setConfirm(null);
                    setMessage('changed');
                    return;
                }
                await clearDeviceStorage(ownerId, item.id);
            } else {
                await saveStorageLimits(ownerId, limits);
                if (current()) setDraft(null);
            }
            if (!current()) return;
            setConfirm(null);
            const refreshed = await query.refetch({ throwOnError: true });
            if (!current()) return;
            if (category) {
                const item = refreshed.data?.categories.find(value => value.id === category.id);
                if (item && item.measured !== false) setChange({ id: category.id, before: category.bytes, after: item.bytes });
            }
            setMessage(category ? 'cleared' : 'saved');
        } catch (reason) {
            if (current()) setMessage(String(reason).includes('CACHE_BUSY') ? 'busy' : 'error');
        } finally {
            if (current()) setBusy(false);
        }
    };
    const isError = query.isError || message === 'busy' || message === 'error' || message === 'changed';
    const notice = (message || query.isError) && <p ref={feedback} tabIndex={-1} role={isError ? 'alert' : 'status'}
        className={`rounded-xl border p-3 text-sm outline-none ${isError ? 'border-red-500/30 text-red-400' : 'border-telegram-border'}`}>
        {query.isError && data ? t('v5Storage.stale')
            : message === 'changed' ? t('v5Storage.changed')
            : t(`storage.${query.isError ? 'error' : message}`)}
    </p>;
    const blocked = busy || query.isFetching || query.isError;

    return <section className="space-y-5">
        <header className="space-y-2">
            <div className="flex flex-wrap items-center gap-2">
                <h2 className="flex items-center gap-2 text-xl font-semibold">
                    <HardDrive className="h-6 w-6 shrink-0 text-telegram-primary" aria-hidden="true" />
                    {t('workspace.tabs.storage')}
                </h2>
                <HelpTip topic="storage" />
                <button type="button" className={`${button} ms-auto flex items-center gap-2`} disabled={busy || query.isFetching}
                    onClick={() => { setMessage(null); setChange(null); void query.refetch(); }}>
                    <RefreshCw className={`h-4 w-4 ${query.isFetching ? 'animate-spin' : ''}`} />{t('storage.refresh')}
                </button>
            </div>
            <p className="text-sm text-telegram-subtext">{t('storage.description')}</p>
        </header>
        {!confirm && notice}
        {change && <p className="text-sm">{label(change.id)} · <bdi>{formatBytes(change.before)} → {formatBytes(change.after)}</bdi></p>}
        {query.isLoading && <p role="status">{t('common.loading')}</p>}
        {data && <>
            <p className="text-lg font-medium">{data.freeBytes === null ? t('storage.free_unknown')
                : t('storage.free', { size: formatBytes(data.freeBytes) })}</p>
            <DeviceBreakdown snapshot={data} measuredAt={query.dataUpdatedAt} label={label} review={review} />
        </>}
        <IndexedStorage ownerId={ownerId} onStorageView={onStorageView} onReviewCleanup={onReviewCleanup} />
        {data && <>
            <p className="max-w-4xl text-sm leading-relaxed text-telegram-subtext">{t('storage.cache_explanation')}</p>
            <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
                {data.categories.map(category => <article key={category.id} id={`device-category-${category.id}`} tabIndex={-1}
                    className="flex flex-col gap-3 rounded-2xl border border-telegram-border bg-telegram-surface p-4">
                    <h3 className="font-medium">{label(category.id)}</h3>
                    <div className="flex flex-wrap items-baseline justify-between gap-2">
                        <strong className="text-2xl">{category.measured === false ? t('storage.unavailable') : formatBytes(category.bytes)}</strong>
                        {category.measured !== false && <span className="text-xs text-telegram-subtext">{t('storage.files', { count: category.fileCount })}</span>}
                    </div>
                    <div className="mt-auto">
                        {['kept', 'downloads'].includes(category.id)
                            ? <p className="flex min-h-11 items-center gap-2 text-sm text-telegram-subtext">
                                <ShieldCheck className="h-4 w-4" />{t('storage.protected')}</p>
                            : <button type="button" disabled={blocked || !eligible(category)} onClick={event => {
                                trigger.current = event.currentTarget;
                                setMessage(null);
                                setChange(null);
                                setConfirm(category);
                            }} className={`${button} flex w-full items-center justify-center gap-2`}>
                                <Trash2 className="h-4 w-4" />
                                {t(eligible(category) ? 'storage.clear' : 'storage.no_disposable', { size: formatBytes(category.reclaimableBytes) })}
                            </button>}
                    </div>
                </article>)}
            </div>
            <p className="max-w-4xl text-xs leading-relaxed text-telegram-subtext">{t('storage.staging_note')} {t('storage.accounting')}</p>
            {confirm && <section ref={confirmation} tabIndex={-1} role="alertdialog" aria-labelledby="storage-clear-title"
                className="space-y-3 rounded-2xl border border-telegram-primary/50 p-4 outline-none">
                <h3 id="storage-clear-title" className="font-semibold">{t('storage.clear_title', { category: label(confirm.id) })}</h3>
                <p className="text-sm text-telegram-subtext">{t('storage.clear_description', { size: formatBytes(confirm.reclaimableBytes) })}</p>
                {notice}
                <div className="flex gap-3">
                    <button type="button" disabled={blocked} className={`${button} text-telegram-primary`} onClick={() => void run(confirm)}>{t('storage.confirm_clear')}</button>
                    <button type="button" disabled={busy} className={button} onClick={dismiss}>{t('common.cancel')}</button>
                </div>
            </section>}
            {limits && <form onSubmit={event => { event.preventDefault(); if (!confirm) void run(); }}
                className="space-y-4 rounded-2xl border border-telegram-border p-4">
                <h3 className="font-semibold">{t('storage.limits')}</h3>
                {ranges.map(([key, min, max, step]) => <label key={key} className="block max-w-2xl space-y-2 text-sm">
                    <span className="flex justify-between gap-4"><span>{t(`storage.${key}_limit`)}</span><span>{formatBytes(limits[key])}</span></span>
                    <input type="range" min={min} max={max} step={step} value={limits[key] / MIB} disabled={busy}
                        onChange={event => setDraft({ ...limits, [key]: Number(event.target.value) * MIB })}
                        className="min-h-11 w-full accent-telegram-primary" />
                </label>)}
                <p className="max-w-3xl text-xs leading-relaxed text-telegram-subtext">{t('storage.limit_explanation')}</p>
                <button type="submit" disabled={blocked || !!confirm} className={`${button} text-telegram-primary`}>{t('storage.save_limits')}</button>
            </form>}
        </>}
    </section>;
}
