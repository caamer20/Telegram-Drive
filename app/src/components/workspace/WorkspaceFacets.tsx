import { X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { FileSearchFilters } from '../../services/fileSearch';
import type { Collection } from '../../services/workspace';
import type { TelegramFolder } from '../../types';
import { sanitizeDisplayName } from '../../utils/displayName';

const control = 'app-select min-h-11 max-w-full rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm';

interface Facets {
    folderKey: string | null;
    collectionId: string | null;
    filters: FileSearchFilters;
    tags: string[];
    favoritesOnly: boolean;
}

export function scopeAvailable(rule: Pick<Facets, 'folderKey' | 'collectionId'>, folders: TelegramFolder[], collections: Collection[]) {
    return (rule.folderKey == null || rule.folderKey === 'saved' || folders.some(folder => String(folder.id) === rule.folderKey))
        && (rule.collectionId == null || collections.some(collection => collection.id === rule.collectionId));
}

export function WorkspaceFacets({ rule, folders, collections, tags, onChange, timeline }: {
    rule: Facets;
    folders: TelegramFolder[];
    collections?: Collection[];
    tags: string[];
    onChange: (patch: Partial<Facets>) => void;
    timeline?: boolean;
}) {
    const { t } = useTranslation();
    const filters = rule.filters;
    const patch = (change: Partial<FileSearchFilters>) => onChange({ filters: { ...filters, ...change } });
    const missingFolder = rule.folderKey != null && rule.folderKey !== 'saved' && !folders.some(folder => String(folder.id) === rule.folderKey);
    const missingCollection = rule.collectionId != null && !collections?.some(item => item.id === rule.collectionId);
    const favorites = <label className={`flex min-h-11 items-center gap-2 rounded-xl border px-3 text-sm ${rule.favoritesOnly ? 'border-telegram-primary text-telegram-primary' : 'border-telegram-border bg-telegram-surface'}`}>
        <input type="checkbox" checked={rule.favoritesOnly} onChange={event => onChange({ favoritesOnly: event.target.checked })} />{t('common.favorites')}
    </label>;
    return <div className="space-y-2">
        {timeline && <div className="flex flex-wrap items-center gap-2">
            <div role="group" aria-label={t('workspace.file_type')} className="flex flex-wrap rounded-xl bg-telegram-hover/70 p-1">
                {([['all', t('v5Workspace.allMedia')], ['image', t('v5Workspace.photos')], ['video', t('workspace.types.video')]] as const).map(([value, label]) =>
                    <button type="button" key={value} aria-pressed={filters.type === value} onClick={() => patch({ type: value })}
                        className={`min-h-10 rounded-lg px-4 text-sm font-medium ${filters.type === value ? 'bg-telegram-surface text-telegram-primary shadow-sm' : 'text-telegram-subtext'}`}>{label}</button>)}
            </div>
            {favorites}
        </div>}
        <div className="flex flex-wrap gap-2">
            <select aria-label={t('common.folders')} className={control} value={missingFolder ? 'missing' : rule.folderKey ?? 'all'}
                onChange={event => onChange({ folderKey: event.target.value === 'all' ? null : event.target.value })}>
                {missingFolder && <option value="missing" disabled>{t('v5Workspace.missingFolder')}</option>}
                <option value="all">{t('workspace.all_folders')}</option>
                <option value="saved">{t('common.saved_messages')}</option>
                {folders.map(folder => <option key={folder.id} value={folder.id} dir="auto">{sanitizeDisplayName(folder.name)}</option>)}
            </select>
            {collections && <select aria-label={t('workspace.collections')} className={control}
                value={missingCollection ? 'missing' : rule.collectionId ?? ''}
                onChange={event => onChange({ collectionId: event.target.value || null })}>
                {missingCollection && <option value="missing" disabled>{t('v5Workspace.missingCollection')}</option>}
                <option value="">{t('v5Workspace.anyCollection')}</option>
                {collections.map(item => <option key={item.id} value={item.id} dir="auto">{sanitizeDisplayName(item.name)}</option>)}
            </select>}
            {!timeline && <select aria-label={t('workspace.file_type')} className={control} value={filters.type} onChange={event => patch({ type: event.target.value as FileSearchFilters['type'] })}>
                {['all', 'image', 'video', 'audio', 'document', 'archive', 'other'].map(type => <option key={type} value={type}>{t(`workspace.types.${type}`)}</option>)}
            </select>}
            <select aria-label={t('common.size')} className={control} value={filters.size} onChange={event => patch({ size: event.target.value as FileSearchFilters['size'] })}>
                {['any', 'small', 'medium', 'large'].map(size => <option key={size} value={size}>{t(`workspace.sizes.${size}`)}</option>)}
            </select>
            <select aria-label={t('common.date')} className={control} value={filters.date} onChange={event => patch({ date: event.target.value as FileSearchFilters['date'] })}>
                {['any', '7d', '30d', '1y'].map(date => <option key={date} value={date}>{t(`workspace.dates.${date}`)}</option>)}
            </select>
            <select aria-label={t('workspace.tags')} className={control} value="" onChange={event => { if (event.target.value) onChange({ tags: [...rule.tags, event.target.value] }); }}>
                <option value="">{t('workspace.add_tag_filter')}</option>
                {tags.filter(tag => !rule.tags.includes(tag)).map(tag => <option key={tag}>{tag}</option>)}
            </select>
            {rule.tags.map(tag => <button key={tag} type="button" className="flex min-h-11 max-w-full items-center gap-1 rounded-full bg-telegram-primary/10 px-3 text-sm text-telegram-primary"
                aria-label={t('workspace.remove_tag_filter', { tag })} onClick={() => onChange({ tags: rule.tags.filter(value => value !== tag) })}>
                <bdi className="truncate">{tag}</bdi><X className="h-3.5 w-3.5" />
            </button>)}
            <select aria-label={t('workspace.protection')} className={control} value={filters.protection ?? 'any'} onChange={event => patch({ protection: event.target.value as FileSearchFilters['protection'] })}>
                <option value="any">{t('workspace.protection')} · {t('common.all')}</option><option value="plain">{t('workspace.protection_plain')}</option>
                <option value="protected">{t('settings.protected')}</option><option value="locked">{t('workspace.protection_locked')}</option><option value="unlocked">{t('workspace.protection_unlocked')}</option>
            </select>
            {!timeline && favorites}
        </div>
    </div>;
}
