import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';

export interface OrganizationGraph {
    collections: { id: string; name: string; color: string; icon: string; coverKey?: string | null }[];
    searches: { id: string; name: string; query: string; tags: string[]; filters: Record<string, string>; folderKey?: string | null; collectionId?: string | null; favoritesOnly: boolean }[];
    files: { key: string; favorite: boolean; pinned: boolean; tags: string[]; collections: string[] }[];
}

/** Every authenticated record remains reviewable; only one bounded page is mounted. */
export default function OrganizationPreviewGraph({ graph, total, offset, nextOffset, previousOffset, labels, disabled, onOffset }: {
    graph: OrganizationGraph; total: number; offset: number; nextOffset?: number | null; previousOffset?: number;
    labels: Record<string,string>; disabled: boolean; onOffset: (offset: number) => void;
}) {
    const { t } = useTranslation();
    const names = useMemo(() => new Map([...Object.entries(labels), ...graph.collections.map(value => [value.id, value.name] as const)]), [graph, labels]);
    const count = graph.collections.length + graph.searches.length + graph.files.length;
    const start = offset;
    const end = offset + count;
    const flags = (favorite: boolean, pinned?: boolean) => <div className="flex flex-wrap gap-3">
        <label className="inline-flex items-center gap-1"><input type="checkbox" checked={favorite} disabled />{t('common.favorites')}</label>
        {pinned !== undefined && <label className="inline-flex items-center gap-1"><input type="checkbox" checked={pinned} disabled />{t('common.pinned')}</label>}
    </div>;
    const rows = [];
    for (let index = 0; index < count; index++) {
        if (index < graph.collections.length) {
            const value = graph.collections[index];
            rows.push(<li key={`collection:${value.id}`} className="space-y-1 rounded-lg border border-telegram-border p-3">
                <p className="font-medium">{t('workspace.collections')} · {value.name}</p><p className="break-all text-xs text-telegram-subtext">{value.id}</p>
                <p>{t('workspace.colors.' + value.color)} · {t('workspace.icons.' + value.icon)}</p>
                {value.coverKey && <p className="break-all">{t('workspace.cover_selected')}: {value.coverKey}</p>}
            </li>);
        } else if (index < graph.collections.length + graph.searches.length) {
            const value = graph.searches[index - graph.collections.length];
            const protection = value.filters.protection ?? 'any';
            const protectionLabel = protection === 'any' ? t('common.all') : protection === 'protected' ? t('settings.protected') : t('workspace.protection_' + protection);
            rows.push(<li key={`search:${value.id}`} className="space-y-1 rounded-lg border border-telegram-border p-3">
                <p className="font-medium">{t('workspace.saved_searches')} · {value.name}</p><p className="break-all text-xs text-telegram-subtext">{value.id}</p>
                <p className="break-words">{value.query}</p>
                <p>{t('common.search_filters')}: {t('workspace.types.' + value.filters.type)} · {t('workspace.sizes.' + value.filters.size)} · {t('workspace.dates.' + value.filters.date)} · {protectionLabel}</p>
                <p className="break-all">{value.filters.scope === 'all' ? t('workspace.all_folders') : `${t('common.folders')}${value.folderKey ? ': ' + value.folderKey : ''}`}</p>
                {value.collectionId && <p>{t('workspace.collections')}: {names.get(value.collectionId) ?? value.collectionId}</p>}
                {value.tags.length > 0 && <p>{t('workspace.tags')}: {value.tags.join(' · ')}</p>}
                {flags(value.favoritesOnly)}
            </li>);
        } else {
            const value = graph.files[index - graph.collections.length - graph.searches.length];
            rows.push(<li key={`file:${value.key}`} className="space-y-1 rounded-lg border border-telegram-border p-3">
                <p className="break-all font-medium">{t('common.files')} · {value.key}</p>
                {flags(value.favorite, value.pinned)}
                {value.tags.length > 0 && <p>{t('workspace.tags')}: {value.tags.join(' · ')}</p>}
                {value.collections.length > 0 && <p>{t('workspace.collections')}: {value.collections.map(id => names.get(id) ?? id).join(' · ')}</p>}
            </li>);
        }
    }
    return <section aria-label={t('organization.file')} className="space-y-2 text-sm">
        <ul className="space-y-2">{rows}</ul>
        {total > count && <div className="flex items-center justify-between gap-2">
            <button type="button" disabled={disabled || previousOffset === undefined} onClick={() => previousOffset !== undefined && onOffset(previousOffset)} className="min-h-11 rounded-lg border border-telegram-border px-3 disabled:opacity-50">{t('workspace.previous')}</button>
            <span>{start + 1}–{end} / {total}</span>
            <button type="button" disabled={disabled || nextOffset == null} onClick={() => nextOffset != null && onOffset(nextOffset)} className="min-h-11 rounded-lg border border-telegram-border px-3 disabled:opacity-50">{t('workspace.next')}</button>
        </div>}
    </section>;
}
