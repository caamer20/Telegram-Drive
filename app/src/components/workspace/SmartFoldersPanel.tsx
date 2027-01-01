import { useEffect, useMemo, useRef, useState } from 'react';
import { Copy, FileText, Film, FolderSearch, Image, Pencil, Plus, Search, Trash2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useRuleRemoval } from './useRuleRemoval';
import { useLocalFileSearch } from '../../hooks/useGlobalFileSearch';
import { DEFAULT_SEARCH_FILTERS } from '../../services/fileSearch';
import type { SavedSearch, WorkspaceFile, WorkspaceMutation, WorkspaceSnapshot } from '../../services/workspace';
import type { TelegramFile, TelegramFolder } from '../../types';
import { sanitizeDisplayName } from '../../utils/displayName';
import { MediaTimeline } from './MediaTimeline';
import { WorkspaceCoverage } from './WorkspaceCoverage';
import { WorkspaceFacets, scopeAvailable } from './WorkspaceFacets';
import { WorkspaceSelection } from './WorkspaceSelection';

const control = 'inline-flex min-h-11 max-w-full items-center gap-2 rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm hover:bg-telegram-hover disabled:opacity-50';

interface SmartFoldersProps {
    data: WorkspaceSnapshot;
    folders: TelegramFolder[];
    tags: string[];
    mutate: (mutation: WorkspaceMutation) => Promise<void>;
    onOpen: (file: TelegramFile, ordered?: TelegramFile[]) => void;
    onFolder: (id: number | null) => void;
    onShowInFolder?: (file: TelegramFile) => void;
    previewOpen?: boolean;
    suspended?: boolean;
}

// Keep the original SavedSearch record as the only source of truth outside the editor.
function normalized(search: SavedSearch) {
    return { ...search, folderKey: search.folderKey ?? null, collectionId: search.collectionId ?? null, favoritesOnly: search.favoritesOnly ?? false };
}
type Rule = ReturnType<typeof normalized>;

export default function SmartFoldersPanel({ data, folders, tags, mutate, onOpen, onFolder, onShowInFolder, previewOpen, suspended }: SmartFoldersProps) {
    const { t } = useTranslation();
    const confirmRemoval = useRuleRemoval(data.searches);
    const [activeId, setActiveId] = useState<string | null>(null);
    const [draft, setDraft] = useState<Rule | null>(null);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState(false);
    const [selected, setSelected] = useState<Set<string>>(() => new Set());
    const selectionControls = useRef<HTMLDivElement>(null);
    const lifecycle = useRef<AbortController | null>(null);
    const active = data.searches.find(item => item.id === activeId);
    const observed = useRef<string | undefined>(undefined);
    const rule = draft ?? (active && normalized(active));
    const valid = Boolean(rule && scopeAvailable(rule, folders, data.collections));
    const request = rule ? { ...rule.filters, query: rule.query, collectionId: rule.collectionId, tags: rule.tags, favoritesOnly: rule.favoritesOnly, folderKey: rule.folderKey } : { query: '' };
    const search = useLocalFileSearch(request, data.ownerId, valid, data, suspended);
    const visible = useMemo(() => search.results.filter(file => selected.has(file.key)), [search.results, selected]);
    const isNew = draft != null && activeId == null;

    useEffect(() => {
        const guard = new AbortController();
        lifecycle.current = guard;
        return () => guard.abort();
    }, []);
    useEffect(() => {
        // The mutation may resolve before React Query publishes its snapshot.
        // Only retire an existing record when it disappears from a later read.
        if (activeId && observed.current === activeId && !active) {
            setActiveId(null);
            setDraft(null);
            setSelected(new Set());
        }
        observed.current = active?.id;
    }, [activeId, active]);
    useEffect(() => {
        if (!search.reply || search.isSearching || search.error || selected.size === visible.length) return;
        setSelected(new Set(visible.map(file => file.key)));
    }, [search.reply, search.isSearching, search.error, selected.size, visible]);
    const choose = (id: string | null, next: Rule | null = null) => {
        setActiveId(id);
        setDraft(next);
        setError(false);
        setSelected(new Set());
    };
    const update = (change: Partial<Rule>) => {
        if (draft) setDraft({ ...draft, ...change });
        setSelected(new Set());
    };
    const apply = async (mutation: WorkspaceMutation) => {
        if (busy || lifecycle.current?.signal.aborted) return;
        setBusy(true);
        setError(false);
        try {
            await mutate(mutation);
            if (lifecycle.current?.signal.aborted) return;
            if (mutation.type === 'save_search') choose(mutation.search.id);
            if (mutation.type === 'remove_search') choose(null);
        } catch { setError(true); }
        finally { setBusy(false); }
    };
    const remove = async (item: SavedSearch) => {
        if (busy || !await confirmRemoval(item)) return;
        await apply({ type: 'remove_search', id: item.id });
    };
    const templates = [
        { label: t('v5Workspace.favoritePhotos'), icon: Image, filters: { type: 'image' }, favorite: true },
        { label: t('v5Workspace.largeVideos'), icon: Film, filters: { type: 'video', size: 'large' } },
        { label: t('v5Workspace.recentDocuments'), icon: FileText, filters: { type: 'document', date: '30d' } },
        { label: t('v5Workspace.new'), icon: Plus, filters: {} },
    ] as const;
    const create = (template: typeof templates[number]) => choose(null, normalized({
        id: crypto.randomUUID(), query: '', tags: [], name: template.icon === Plus ? '' : template.label,
        filters: { ...DEFAULT_SEARCH_FILTERS, scope: 'all', ...template.filters },
        favoritesOnly: 'favorite' in template && template.favorite,
    }));
    const organize = (file: WorkspaceFile) => {
        setSelected(new Set([file.key]));
        requestAnimationFrame(() => {
            selectionControls.current?.scrollIntoView({ block: 'nearest' });
            selectionControls.current?.focus();
        });
    };
    const source = rule?.folderKey == null ? t('workspace.all_folders') : rule.folderKey === 'saved' ? t('common.saved_messages')
        : folders.find(folder => String(folder.id) === rule.folderKey)?.name;
    const criteria = rule && [
        source, rule.query, rule.filters.type !== 'all' && t(`workspace.types.${rule.filters.type}`),
        rule.filters.date !== 'any' && t(`workspace.dates.${rule.filters.date}`),
        rule.filters.size !== 'any' && t(`workspace.sizes.${rule.filters.size}`),
        rule.favoritesOnly && t('workspace.favorites_only'),
        data.collections.find(item => item.id === rule.collectionId)?.name, ...rule.tags,
        rule.filters.protection === 'plain' && t('workspace.protection_plain'),
        rule.filters.protection === 'protected' && t('settings.protected'),
        rule.filters.protection === 'locked' && t('workspace.protection_locked'),
        rule.filters.protection === 'unlocked' && t('workspace.protection_unlocked'),
    ];
    const nameValid = draft != null && draft.name.trim().length > 0 && new TextEncoder().encode(draft.name.trim()).length <= 120;
    return <div className="grid min-w-0 gap-5 md:grid-cols-[250px_minmax(0,1fr)]">
        <aside className="min-w-0 space-y-3 self-start rounded-2xl border border-telegram-border bg-telegram-surface/40 p-3">
            <h2 className="flex items-center gap-2 text-sm font-semibold"><FolderSearch className="h-4 w-4 text-telegram-primary" />{t('v5Workspace.smart')}</h2>
            <p className="text-xs leading-relaxed text-telegram-subtext">{t('v5Workspace.description')}</p>
            {data.searches.length > 0 && <ul className="space-y-1">{data.searches.map(item =>
                <li key={item.id}><button type="button" disabled={busy} aria-pressed={item.id === activeId} onClick={() => choose(item.id)}
                    className={`min-h-11 w-full truncate rounded-lg px-3 text-start text-sm ${activeId === item.id ? 'bg-telegram-primary/15 text-telegram-primary' : 'hover:bg-telegram-hover'}`}>
                    <bdi>{sanitizeDisplayName(item.name)}</bdi>
                </button></li>)}</ul>}
            <h3 className="border-t border-telegram-border pt-3 text-xs font-medium text-telegram-subtext">{t('v5Workspace.templates')}</h3>
            <div className="flex flex-wrap gap-1">{templates.map(template =>
                <button type="button" disabled={busy} key={template.label} onClick={() => create(template)} className="flex min-h-11 items-center gap-2 rounded-lg px-3 text-start text-sm hover:bg-telegram-hover md:w-full">
                    <template.icon className="h-4 w-4 shrink-0 text-telegram-primary" />{template.label}
                </button>)}</div>
        </aside>
        <section className="min-w-0 space-y-4">
            {error && <p role="alert" className="text-sm text-red-400">{t('workspace.error_operation')}</p>}
            {!rule && <div className="rounded-2xl border border-dashed border-telegram-border p-8 text-center">
                <FolderSearch className="mx-auto mb-3 h-9 w-9 text-telegram-primary" />
                <h2 className="text-lg font-semibold">{t('v5Workspace.pick')}</h2>
                <p className="mt-2 text-sm text-telegram-subtext">{t('v5Workspace.hint')}</p>
            </div>}
            {draft && <form className="space-y-3 rounded-2xl border border-telegram-border bg-telegram-surface/40 p-4"
                onSubmit={event => {
                    event.preventDefault();
                    if (!valid || !nameValid || (!isNew && !active)) return;
                    void apply({ type: 'save_search', search: { ...draft, name: draft.name.trim() } });
                }}>
                <fieldset disabled={busy} className="min-w-0 space-y-3">
                    <label className="block text-xs font-medium">{t('v5Workspace.name')}
                        <input required autoFocus maxLength={120} value={draft.name} onChange={event => update({ name: event.target.value })}
                            className="mt-1 block min-h-11 w-full rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm" />
                    </label>
                    <label className="flex min-h-11 items-center gap-2 rounded-xl border border-telegram-border bg-telegram-surface px-3">
                        <Search className="h-4 w-4 text-telegram-subtext" />
                        <input type="search" aria-label={t('common.search_placeholder')} placeholder={t('common.search_placeholder')} maxLength={500}
                            value={draft.query} onChange={event => update({ query: event.target.value })} className="min-h-11 min-w-0 flex-1 bg-transparent text-sm" />
                    </label>
                    <WorkspaceFacets rule={draft} onChange={update} tags={tags} folders={folders} collections={data.collections} />
                    <div className="flex flex-wrap gap-2">
                        <button disabled={!valid || !nameValid} className="min-h-11 rounded-xl bg-telegram-primary px-4 text-sm font-medium text-black disabled:opacity-40">{t('v5Workspace.save')}</button>
                        <button type="button" className={control} onClick={() => choose(activeId)}>{t('common.cancel')}</button>
                    </div>
                </fieldset>
            </form>}
            {!draft && active && <div className="space-y-3">
                <h2 className="break-words text-xl font-semibold"><bdi>{sanitizeDisplayName(active.name)}</bdi></h2>
                {valid && <div className="flex flex-wrap gap-2">{criteria?.map((value, index) => value &&
                    <bdi key={index} className="max-w-full truncate rounded-full bg-telegram-primary/10 px-3 py-1 text-xs text-telegram-primary">{sanitizeDisplayName(value)}</bdi>)}</div>}
                <div className="flex flex-wrap gap-2">
                    <button type="button" disabled={busy} className={control} onClick={() => choose(active.id, normalized(active))}><Pencil className="h-4 w-4" />{t('v5Workspace.edit')}</button>
                    <button type="button" disabled={busy} className={control} onClick={() => choose(null, { ...normalized(active), id: crypto.randomUUID(),
                        name: t('v5Workspace.copyName', { name: active.name }).slice(0, 120) })}><Copy className="h-4 w-4" />{t('v5Workspace.duplicate')}</button>
                    <button type="button" disabled={busy} className={control} onClick={() => void remove(active)}><Trash2 className="h-4 w-4" />{t('v5Workspace.remove')}</button>
                </div>
            </div>}
            {rule && !valid && <p role="alert" className="text-sm text-amber-500">{t('v5Workspace.unavailable')}</p>}
            {valid && rule && <>
                <WorkspaceCoverage search={search} />
                {visible.length > 0 && <div className="space-y-2">
                    <button type="button" className={control} onClick={() => setSelected(new Set())}>{t('workspace.clear_selection')}</button>
                    <WorkspaceSelection container={selectionControls} files={visible} collections={data.collections} busy={busy} onMutate={mutation => void apply(mutation)} />
                </div>}
                <MediaTimeline gallery={false} ownerId={data.ownerId} filterIdentity={JSON.stringify([rule.id, request])} suspended={suspended} search={search}
                    selected={selected} onSelect={key => setSelected(current => {
                        const next = new Set(current);
                        if (next.has(key)) next.delete(key); else next.add(key);
                        return next;
                    })}
                    files={search.results} onOpen={onOpen} onFolder={onFolder} onShowInFolder={onShowInFolder} previewOpen={previewOpen}
                    onFavorite={file => void apply({ type: 'favorite', key: file.key, value: !file.is_favorite })}
                    onOrganize={organize} incomplete={!search.reply?.complete || search.more}
                    onLoadMore={search.more ? search.loadMore : undefined} loadingMore={search.isSearching} />
            </>}
        </section>
    </div>;
}
