import { Fragment, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { ChevronDown, ChevronUp, RefreshCw } from 'lucide-react';
import {
    LARGE_FILE_BYTES, OLD_FILE_DAYS, readStorageSummary,
    type StorageCategory, type StorageLimits, type StorageSnapshot, type StorageView,
} from '../../services/deviceStorage';
import { formatBytes } from '../../utils';

type Metric = 'bytes' | 'fileCount' | 'reclaimableBytes';
const action = 'min-h-11 rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm disabled:opacity-40';

interface DeviceProps {
    snapshot: StorageSnapshot;
    measuredAt: number;
    label: (id: StorageCategory['id']) => string;
    review: (id: StorageCategory['id']) => void;
}

function categoryLimit(id: StorageCategory['id'], limits: StorageLimits) {
    switch (id) {
        case 'nativePreviews':
        case 'previews': return limits.previews;
        case 'thumbnails': return limits.thumbnails;
        case 'converted': return limits.converted;
        default: return null;
    }
}

export function DeviceBreakdown({ snapshot, measuredAt, label, review }: DeviceProps) {
    const { t, i18n } = useTranslation();
    const [sort, setSort] = useState<{ metric: Metric; descending: boolean }>({ metric: 'bytes', descending: true });
    const [expanded, setExpanded] = useState<StorageCategory['id'] | null>(null);
    const categories = [...snapshot.categories].sort((a, b) => {
        // Unavailable values belong at the end in both sort directions.
        if (a.measured === false || b.measured === false) return Number(a.measured === false) - Number(b.measured === false);
        return (a[sort.metric] - b[sort.metric]) * (sort.descending ? -1 : 1);
    });
    const largest = Math.max(1, ...categories.filter(item => item.measured !== false).map(item => item.bytes));
    const count = new Intl.NumberFormat(i18n.language).format;
    const columns: [Metric, string][] = [
        ['bytes', t('common.size')],
        ['fileCount', t('common.files')],
        ['reclaimableBytes', t('v5Storage.reclaimable')],
    ];
    const date = new Date(measuredAt);
    return <section className="space-y-2">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h3 id="device-sizes" className="font-semibold">{t('v5Storage.local')}</h3>
            <time dateTime={date.toISOString()} className="text-xs text-telegram-subtext">
                {t('v5Storage.stamp', { time: date.toLocaleString(i18n.language) })}
            </time>
        </div>
        <div className="overflow-x-auto rounded-2xl border border-telegram-border">
            <table className="w-full text-start text-xs tabular-nums sm:text-sm" aria-labelledby="device-sizes">
                <thead className="bg-telegram-surface"><tr>
                    <th className="px-1 text-start font-medium sm:px-3" scope="col">{t('v5Storage.category')}</th>
                    {columns.map(([metric, title]) => <th key={metric} scope="col" className="text-end font-medium"
                        aria-sort={sort.metric === metric ? sort.descending ? 'descending' : 'ascending' : 'none'}>
                        <button type="button" className="inline-flex min-h-11 items-center gap-1 px-1 text-end sm:px-3"
                            onClick={() => setSort({ metric, descending: sort.metric !== metric || !sort.descending })}>
                            {title}
                            {sort.metric === metric && (sort.descending
                                ? <ChevronDown aria-hidden="true" className="h-4 w-4 shrink-0" />
                                : <ChevronUp aria-hidden="true" className="h-4 w-4 shrink-0" />)}
                        </button>
                    </th>)}
                </tr></thead>
                <tbody>{categories.map(category => {
                    const { id, bytes, measured, fileCount, reclaimableBytes } = category;
                    const name = label(id);
                    const limit = categoryLimit(id, snapshot.limits);
                    const open = expanded === id;
                    return <Fragment key={id}>
                        <tr className="border-t border-telegram-border">
                            <th scope="row" className="px-1 text-start font-medium sm:px-3">
                                <button type="button" className="flex min-h-11 items-center gap-1 text-start sm:gap-2"
                                    aria-expanded={open} aria-controls={open ? 'storage-detail' : undefined}
                                    onClick={() => setExpanded(open ? null : id)}>
                                    <ChevronDown aria-hidden="true" className={`h-4 w-4 shrink-0 ${open ? 'rotate-180' : ''}`} />
                                    {name}
                                </button>
                            </th>
                            {measured === false
                                ? <td colSpan={3} className="px-3 text-end text-telegram-subtext">{t('storage.unavailable')}</td>
                                : <>
                                    <td className="px-1 text-end sm:px-3">
                                        <div className="flex flex-wrap items-center justify-end gap-2">
                                            <div role="meter" aria-label={name} aria-valuemin={0} aria-valuenow={bytes}
                                                aria-valuemax={largest} aria-valuetext={formatBytes(bytes)}
                                                className="h-2 min-w-12 flex-1 overflow-hidden rounded-full bg-telegram-border">
                                                <div className="h-full rounded-full bg-telegram-primary" style={{width: `${100 * bytes / largest}%`}} />
                                            </div>
                                            <span className="min-w-16 whitespace-nowrap sm:min-w-20">{formatBytes(bytes)}</span>
                                        </div>
                                    </td>
                                    <td className="px-1 text-end sm:px-3">{count(fileCount)}</td>
                                    <td className="whitespace-nowrap px-1 text-end sm:px-3">{formatBytes(reclaimableBytes)}</td>
                                </>}
                        </tr>
                        {open && <tr id="storage-detail"><td colSpan={4} className="bg-telegram-surface px-3 py-2">
                            <div className="flex flex-wrap items-center justify-between gap-3">
                                <div className="min-w-0 flex-1 text-telegram-subtext">
                                    {limit !== null && <p>{t('v5Storage.limit', { size: formatBytes(limit) })}</p>}
                                    <p>{t(id === 'staging' ? 'storage.staging_note' : ['downloads', 'kept'].includes(id)
                                        ? 'storage.protected' : 'storage.cache_explanation')}</p>
                                </div>
                                <button type="button" className={action} onClick={() => review(id)}>{t('v5Storage.review')}</button>
                            </div>
                        </td></tr>}
                    </Fragment>;
                })}</tbody>
            </table>
        </div>
        <p className="text-xs leading-relaxed text-telegram-subtext">
            {t('v5Storage.scope')}
        </p>
    </section>;
}

export interface AnalyticsProps {
    ownerId: string;
    onStorageView?: (view: StorageView) => void;
    onReviewCleanup?: () => void;
}

export function IndexedStorage({ ownerId, onStorageView, onReviewCleanup }: AnalyticsProps) {
    const { t, i18n } = useTranslation();
    const [view, setView] = useState<StorageView | null>(null);
    const query = useQuery({
        queryKey: ['storage-summary', ownerId, view],
        enabled: view !== null, retry: false, gcTime: 0, refetchOnWindowFocus: false, refetchOnReconnect: false,
        networkMode: 'always',
        queryFn: async ({ signal }) => {
            if (!view) return null;
            const summary = await readStorageSummary(ownerId, view);
            signal.throwIfAborted();
            return summary;
        },
    });
    const summary = query.data;
    const number = new Intl.NumberFormat(i18n.language).format;
    const options: [StorageView, string][] = [
        ['large', t('common.large_files')], ['old', t('common.old_files')], ['duplicates', t('common.duplicates')],
    ];
    return <section aria-labelledby="indexed-telegram" className="space-y-3 rounded-2xl border border-telegram-border p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 id="indexed-telegram" className="font-semibold">{t('v5Storage.indexed')}</h3>
            {onReviewCleanup && <button type="button" className={action} onClick={onReviewCleanup}>{t('cleanup.title')}</button>}
        </div>
        <div className="flex flex-wrap items-center gap-2">
            {options.map(([id, title]) => <button type="button" key={id} aria-pressed={view === id}
                className={`${action} ${view === id ? 'text-telegram-primary' : ''}`} onClick={() => setView(id)}>{title}</button>)}
            {view && <button type="button" className={`${action} flex items-center gap-2`} disabled={query.isFetching}
                onClick={() => void query.refetch()}><RefreshCw className="h-4 w-4" aria-hidden="true" />{t('v5Storage.refresh')}</button>}
        </div>
        <p className="text-sm text-telegram-subtext">{t('v5Storage.thresholds', {
            size: formatBytes(LARGE_FILE_BYTES), days: number(OLD_FILE_DAYS),
        })}</p>
        {query.isFetching && <p role="status">{t('common.loading')}</p>}
        {query.isError && <p role="alert">{t('workspace.error_operation')}</p>}
        {summary && view && !query.isError && <div aria-live="polite" className="flex flex-wrap items-center justify-between gap-3">
            <div className="space-y-1 text-sm">
                <p className="font-medium">{t('v5Storage.matches', {
                    shown: number(summary.shown), size: formatBytes(summary.bytes),
                })}</p>
                {view === 'duplicates' && <p>{t('v5Storage.groups')} · {number(summary.groups)}</p>}
                <p className="text-telegram-subtext">
                    {t('v5Storage.scanned', { scanned: number(summary.scanned) })} · {' '}
                    {summary.complete ? t('v5Storage.complete') : t('v5Storage.partial')}
                </p>
                {summary.shown >= 1000 && <p>{t('v5Storage.cap')}</p>}
            </div>
            {onStorageView && summary.shown > 0 && <button type="button" className={action} disabled={query.isFetching}
                onClick={() => onStorageView(view)}>{t('v5Storage.inspect')}</button>}
        </div>}
    </section>;
}
