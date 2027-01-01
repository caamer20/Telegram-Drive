import { useLocalFileSearch } from '../../hooks/useGlobalFileSearch';
import { Activity as Visibility, lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Activity, ArrowLeft, Download, FolderSearch, HardDrive, Image, Library, Loader2, Play, RefreshCw, Search, Trash2, X } from 'lucide-react';
import { useWorkspace } from '../../hooks/useWorkspace';
import { DEFAULT_SEARCH_FILTERS, type FileSearchFilters } from '../../services/fileSearch';
import { savedSearchFolder, type WorkspaceFile, type SavedSearch } from '../../services/workspace';
import type { TelegramFile, TelegramFolder } from '../../types';
import { fileTypeFacet, isGalleryFile, isPlaybackFile } from '../../services/searchPolicy';
import { WorkspaceSelection } from './WorkspaceSelection';
import { WorkspaceFacets, scopeAvailable } from './WorkspaceFacets';
import { WorkspaceCoverage } from './WorkspaceCoverage';
import { CollectionsPanel } from './CollectionsPanel';
import { MediaTimeline, WorkspaceThumbnail } from './MediaTimeline';
import { PhotoSlideshow } from './PhotoSlideshow';
import { mutatePlayback, toPlaybackFile } from '../../services/playbackHistory';

const ContinueWatchingShelf = lazy(() => import('../desktop/playback/ContinueWatchingShelf').then(module => ({ default: module.ContinueWatchingShelf })));
const OfflinePacksPanel = lazy(() => import('./OfflinePacksPanel').then(module => ({ default: module.OfflinePacksPanel })));
const CleanupPanel = lazy(() => import('./CleanupPanel').then(module => ({ default: module.CleanupPanel })));
const StoragePanel = lazy(() => import('./StoragePanel').then(module => ({ default: module.StoragePanel })));
const ActivityPanel = lazy(() => import('./ActivityPanel').then(module => ({ default: module.ActivityPanel })));
const SmartFoldersPanel = lazy(() => import('./SmartFoldersPanel'));
const control = 'min-h-11 rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm';

export type WorkspaceHubTab = 'library' | 'smart' | 'timeline' | 'watch' | 'offline' | 'cleanup' | 'activity' | 'storage';
interface WorkspaceHubProps {
    folders: TelegramFolder[];
    initialKeys?: string[];
    initialTab?: WorkspaceHubTab;
    initialQuery?: string;
    initialPack?: { ownerId: string; id: string };
    previewOpen?: boolean;
    suspended?: boolean;
    onShowInFolder?: (file: TelegramFile) => void;
    onStorageView?: (view: 'large' | 'old' | 'duplicates') => void;
    onClose: () => void;
    onOpen: (file: TelegramFile, orderedFiles?: TelegramFile[], localPath?: string) => void;
    onFolder: (id: number | null) => void;
}

export function WorkspaceHub(props: WorkspaceHubProps) {
    const workspace = useWorkspace(props.suspended);
    const initialOwner = useRef<string | null>(null);
    if (workspace.ownerId) initialOwner.current ??= workspace.ownerId;
    const original = workspace.ownerId === initialOwner.current && workspace.accessRevision === 0;
    return <WorkspaceView {...props} key={workspace.accessRevision} workspace={workspace}
        initialKeys={original ? props.initialKeys : undefined} initialQuery={original ? props.initialQuery : undefined} />;
}

function WorkspaceView({ folders, initialKeys = [], initialTab = 'library', initialQuery = '', initialPack, previewOpen, suspended, onStorageView, onClose, onOpen, onFolder, onShowInFolder, workspace }: WorkspaceHubProps & { workspace: ReturnType<typeof useWorkspace> }) {
    const { t } = useTranslation();
    const [tab, setTab] = useState<WorkspaceHubTab>(initialTab);
    const [collection, setCollection] = useState<string | null>(null);
    const [query, setQuery] = useState(initialQuery);
    const [filters, setFilters] = useState<FileSearchFilters>({ ...DEFAULT_SEARCH_FILTERS, scope: 'all' });
    const [folder, setFolder] = useState<ReturnType<typeof savedSearchFolder>>('all');
    const [tagFilters, setTagFilters] = useState<string[]>([]);
    const [favoritesOnly, setFavoritesOnly] = useState(false);
    const [selected, setSelected] = useState<Set<string>>(() => new Set(initialKeys));
    const [savedName, setSavedName] = useState('');
    const [saveSearchOpen, setSaveSearchOpen] = useState(false);
    const [editingSearchId, setEditingSearchId] = useState<string | null>(null);
    const [slideshow, setSlideshow] = useState<{ key?: string; keys: string[]; autoPlay: boolean } | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [busy, setBusy] = useState(false);
    const selectionControls = useRef<HTMLDivElement>(null);
    const owner = workspace.ownerId;
    const currentOwner=useRef(owner);currentOwner.current=owner;
    const data = workspace.data?.ownerId === owner ? workspace.data : undefined;
    const hasFacet = Boolean(collection || tagFilters.length || favoritesOnly || folder !== 'all' || filters.type !== 'all' || filters.size !== 'any' || filters.date !== 'any' || filters.protection && filters.protection !== 'any');
    const searching = hasFacet || Boolean(query.trim());
    const folderKey = folder === 'all' ? null : folder === null ? 'saved' : String(folder);
    const available = Boolean(data && scopeAvailable({ folderKey, collectionId: collection }, folders, data.collections));
    const browsing = tab === 'library' || tab === 'timeline';
    const request = { ...filters, query, collectionId: collection, tags: tagFilters, favoritesOnly, folderKey };
    const localSearch = useLocalFileSearch(request, owner, searching && browsing && available, data, suspended);
    const sourceFiles = available ? searching ? localSearch.results : data?.files : undefined;
    const files = useMemo(() => (sourceFiles || []).filter(file => tab !== 'timeline' || isGalleryFile(file)), [sourceFiles, tab]);
    const photos = useMemo(() => files.filter(file => fileTypeFacet(file) === 'image' && (!file.encryption_state || file.encryption_state === 'plain')), [files]);
    const pickedPhotos = photos.filter(file => selected.has(file.key));
    const slides = tab === 'timeline' && pickedPhotos.length ? pickedPhotos : photos;
    const knownFiles = useMemo(() => [...new Map([...(data?.files || []), ...localSearch.results].map(file => [file.key, file])).values()], [data?.files, localSearch.results]);
    // Library text searches keep an explicit selection tray across queries.
    // Gallery and faceted views instead operate on the loaded result set,
    // including offscreen rows, never on every file in the workspace index.
    const scopedSelection = tab === 'timeline' || (tab === 'library' && hasFacet);
    const filterIdentity = JSON.stringify([tab, request]);
    const visibleKeys = useMemo(() => scopedSelection && selected.size ? new Set(files.map(file => file.key)) : null,
        [scopedSelection, files, selected.size]);
    const selectedFiles = useMemo(() => knownFiles.filter(file => selected.has(file.key) && (!visibleKeys || visibleKeys.has(file.key))),
        [knownFiles, selected, visibleKeys]);
    const appliedFilter = useRef<string | null>(null);
    useLayoutEffect(() => {
        if (!browsing || suspended || !data || localSearch.isSearching || localSearch.error) return;
        const changed = appliedFilter.current !== filterIdentity;
        appliedFilter.current = filterIdentity;
        // A metadata refresh can temporarily reset a paged query to page one.
        // Do not discard its later selections while more pages remain.
        if (!scopedSelection || (!changed && localSearch.more) || selectedFiles.length === selected.size) return;
        setSelected(new Set(selectedFiles.map(file => file.key)));
    }, [browsing, suspended, data, localSearch.isSearching, localSearch.error, localSearch.more, filterIdentity, scopedSelection, selectedFiles, selected.size]);
    const navigate = (destination: WorkspaceHubTab) => {
        if (tab === destination) return;
        // Handoff only the actionable files before disabling the search observer.
        if (scopedSelection) setSelected(new Set(selectedFiles.map(file => file.key)));
        setTab(destination);
    };
    const tags = useMemo(() => [...new Set(data?.files.flatMap(file => file.tags) || [])].sort(), [data?.files]);
    const reportError = (reason: unknown) => {
        const message = String(reason);
        setError(t(message.includes('ACCOUNT_') ? 'workspace.error_account' : message.includes('NETWORK_') ? 'workspace.error_network' : message.includes('STORAGE_') ? 'workspace.error_storage' : message.includes('ENCRYPTED_') ? 'workspace.error_protected' : 'workspace.error_operation'));
    };
    const perform = async (action: () => Promise<unknown>) => { setBusy(true); setError(null); try { await action(); } catch (reason) { reportError(reason); } finally { setBusy(false); } };
    useEffect(() => { setSelected(new Set(initialKeys)); }, [initialKeys.join('|'), owner]);
    const open = (file: WorkspaceFile, orderedFiles: WorkspaceFile[] = files) => {
        if (fileTypeFacet(file) === 'image' && (!file.encryption_state || file.encryption_state === 'plain')) {
            setSlideshow({ key: file.key, keys: orderedFiles.filter(item => fileTypeFacet(item) === 'image' && (!item.encryption_state || item.encryption_state === 'plain')).map(item => item.key), autoPlay: false });
            return;
        }
        onOpen(file, orderedFiles);
    };
    const favorite = (file: WorkspaceFile) => { void perform(() => workspace.mutate({ type: 'favorite', key: file.key, value: !file.is_favorite })); };
    const select = (key: string) => setSelected(current => { const next = new Set(current); if (next.has(key)) next.delete(key); else next.add(key); return next; });
    const selectSearch = (search: SavedSearch) => {
        setQuery(search.query); setFilters({ ...DEFAULT_SEARCH_FILTERS, ...search.filters });
        setTagFilters(search.tags ?? []); setFolder(savedSearchFolder(search));
        setCollection(search.collectionId ?? null); setFavoritesOnly(search.favoritesOnly ?? false);
    };
    const editSearch = (search: SavedSearch) => {
        selectSearch(search); setEditingSearchId(search.id); setSavedName(search.name); setSaveSearchOpen(true);
    };
    const slideshowFiles = useMemo(() => {
        const byKey = new Map(knownFiles.map(file => [file.key, file]));
        return slideshow?.keys.flatMap(key => { const file = byKey.get(key); return file ? [file] : []; }) ?? [];
    }, [knownFiles, slideshow]);
    const prepareOffline = async () => {
        const expectedOwner=owner;
        const stored=new Set(data?.files.map(file=>file.key));
        const folders=[...new Set(selectedFiles.filter(file=>!stored.has(file.key)).map(file=>file.folder_id))];
        if (folders.length) await workspace.index(folders);
        if (currentOwner.current===expectedOwner) navigate('offline');
    };
    const addQueue = async () => {
        if (!owner) return;
        const media = selectedFiles.filter(isPlaybackFile);
        await mutatePlayback(owner, { type: 'enqueue', files: media.map(file => toPlaybackFile(file)) });
    };

    return <div hidden={suspended} inert={suspended} className="fixed inset-0 z-40 overflow-y-auto bg-telegram-bg text-telegram-text" data-testid="workspace-hub">
        <header className="sticky top-0 z-20 border-b border-telegram-border bg-telegram-bg/95 px-4 pt-[max(1rem,env(safe-area-inset-top))] backdrop-blur">
            <div className="mx-auto flex max-w-[1600px] flex-wrap items-center gap-3 pb-3"><button type="button" aria-label={t('workspace.back')} onClick={onClose} className="min-h-11 min-w-11 rounded-xl hover:bg-telegram-hover"><ArrowLeft className="mx-auto h-5 w-5" /></button><div className="min-w-0 flex-1"><h1 className="text-xl font-semibold">{t('workspace.title')}</h1><p className="mt-1 text-xs text-telegram-subtext">{t('workspace.subtitle')}</p></div><button type="button" disabled={!owner || workspace.indexing || busy} onClick={() => void perform(() => workspace.index([null, ...folders.map(folder => folder.id)]))} className={`${control} flex items-center gap-2 disabled:opacity-50`}><RefreshCw className={`h-4 w-4 ${workspace.indexing ? 'animate-spin' : ''}`} />{t(workspace.indexing ? 'workspace.scanning' : 'workspace.scan')}</button></div>
            <nav className="mx-auto flex max-w-[1600px] gap-1 overflow-x-auto md:flex-wrap" aria-label={t('workspace.views')}>
                {([['library', Library], ['smart', FolderSearch], ['timeline', Image], ['watch', Play], ['offline', Download], ['cleanup', Trash2], ['activity', Activity], ['storage', HardDrive]] as const).map(([value, Icon]) =>
                    <button key={value} type="button" aria-current={tab === value ? 'page' : undefined} onClick={() => navigate(value)} className={`flex min-h-12 shrink-0 items-center gap-2 border-b-2 px-2 text-sm xl:px-4 ${tab === value ? 'border-telegram-primary text-telegram-primary' : 'border-transparent text-telegram-subtext'}`}>
                        <Icon className="hidden h-4 w-4 xl:block" />{value === 'smart' ? t('v5Workspace.smart') : t(`workspace.tabs.${value}`)}
                    </button>)}
            </nav>
        </header>
        <main className="mx-auto max-w-[1600px] space-y-4 p-4 pb-[max(2rem,env(safe-area-inset-bottom))] md:p-6">
            {(error || workspace.accountError || workspace.error) && <div role="alert" className="flex items-center justify-between gap-3 rounded-xl border border-red-500/30 bg-red-500/10 p-3 text-sm"><p>{error || t(workspace.accountError ? 'workspace.error_account' : 'workspace.error_operation')}</p><button type="button" aria-label={t('common.close')} onClick={() => setError(null)} className="min-h-11 min-w-11"><X className="mx-auto h-4 w-4" /></button></div>}
            {(workspace.isLoading || busy) && <p role="status" className="flex items-center gap-2 text-sm text-telegram-subtext"><Loader2 className="h-4 w-4 animate-spin" />{t('common.loading')}</p>}
            {workspace.indexing && <p role="status" className="text-sm text-telegram-subtext">{t('workspace.scan_progress', { count: data?.files.length || 0 })}</p>}
            {owner && tab === 'watch' && <Suspense fallback={<p>{t('common.loading')}</p>}><ContinueWatchingShelf ownerId={owner} onPlay={file => onOpen(file)} /></Suspense>}
            {owner && tab === 'offline' && <Suspense fallback={<p>{t('common.loading')}</p>}><OfflinePacksPanel ownerId={owner} initialPackId={initialPack?.ownerId === owner ? initialPack.id : undefined} selectedFiles={selectedFiles} collectionName={data?.collections.find(item => item.id === collection)?.name} onOpen={(file,path,isCurrent) => { if (!isCurrent || isCurrent()) onOpen(file,undefined,path); }} /></Suspense>}
            {owner && data && tab === 'cleanup' && <Suspense fallback={<p>{t('common.loading')}</p>}><CleanupPanel ownerId={owner} files={data.files} onOpen={file => open(file)} onFolder={onFolder} /></Suspense>}
            {owner && tab === 'storage' && <Suspense fallback={<p>{t('common.loading')}</p>}><StoragePanel key={owner} ownerId={owner} onStorageView={onStorageView} onReviewCleanup={data ? () => setTab('cleanup') : undefined} /></Suspense>}
            {owner && tab === 'activity' && <Suspense fallback={<p>{t('common.loading')}</p>}><ActivityPanel ownerId={owner}/></Suspense>}
            {owner && data && tab === 'smart' && <Suspense fallback={<p>{t('common.loading')}</p>}>
                <SmartFoldersPanel data={data} folders={folders} tags={tags} mutate={workspace.mutate}
                    onOpen={onOpen} onFolder={onFolder} onShowInFolder={onShowInFolder} previewOpen={previewOpen} suspended={suspended} />
            </Suspense>}
            {owner && data && browsing && <div className="grid min-w-0 gap-5 md:grid-cols-[250px_minmax(0,1fr)]">
                <Visibility mode={suspended ? 'hidden' : 'visible'}>
                    <CollectionsPanel ownerId={owner} files={data.files} collections={data.collections} searches={data.searches} active={collection} onSelect={setCollection} onSearch={selectSearch} onEditSearch={editSearch} mutate={workspace.mutate} reportError={reportError} />
                </Visibility>
                <div className="min-w-0 space-y-4">
                    <div className="flex flex-wrap items-center gap-2"><div className="flex min-w-48 flex-1 items-center gap-2 rounded-xl border border-telegram-border bg-telegram-surface px-3"><Search className="h-4 w-4 text-telegram-subtext" /><input type="search" aria-label={t('common.search_placeholder')} placeholder={t('common.search_placeholder')} value={query} onChange={event => setQuery(event.target.value)} className="min-h-12 min-w-0 flex-1 bg-transparent text-sm outline-none" /></div><button type="button" onClick={() => { setEditingSearchId(null); setSavedName(''); setSaveSearchOpen(value => !value); }} className={control}>{t('workspace.save_search')}</button>{slides.length > 0 && <button type="button" onClick={() => setSlideshow({ keys: slides.map(file => file.key), autoPlay: true })} className={`${control} flex items-center gap-2`}><Play className="h-4 w-4" />{t('workspace.slideshow')}</button>}</div>
                    <WorkspaceFacets rule={{ filters, folderKey, tags: tagFilters, collectionId: collection, favoritesOnly }}
                        tags={tags} folders={folders} timeline={tab === 'timeline'} onChange={patch => {
                            if (patch.filters) setFilters(patch.filters);
                            if ('folderKey' in patch) setFolder(patch.folderKey == null ? 'all' : patch.folderKey === 'saved' ? null : Number(patch.folderKey));
                            if (patch.tags) setTagFilters(patch.tags);
                            if (patch.favoritesOnly !== undefined) setFavoritesOnly(patch.favoritesOnly);
                        }} />
                    {!available && <p role="alert" className="text-sm text-amber-500">{t('v5Workspace.unavailable')}</p>}
                    {saveSearchOpen && <form aria-label={t(editingSearchId ? 'workspace.edit_saved_search' : 'workspace.save_search')} className="flex flex-wrap gap-2 rounded-xl border border-telegram-border p-3" onSubmit={event => { event.preventDefault(); if (!available) return; void perform(async () => { await workspace.mutate({ type: 'save_search', search: { id: editingSearchId ?? crypto.randomUUID(), name: savedName.trim(), query, filters, tags: tagFilters, folderKey, collectionId: collection, favoritesOnly } }); setSavedName(''); setSaveSearchOpen(false); setEditingSearchId(null); }); }}><label className="flex min-w-48 flex-1 items-center gap-2 text-sm">{t('common.name')}<input required maxLength={120} value={savedName} onChange={event => setSavedName(event.target.value)} className={`${control} min-w-0 flex-1`} /></label><button className={`${control} text-telegram-primary`} disabled={busy || !available}>{t('common.save')}</button><button type="button" className={control} onClick={() => { setSaveSearchOpen(false); setEditingSearchId(null); }}>{t('common.cancel')}</button><p className="w-full text-xs text-telegram-subtext">{t('workspace.search_rules', { query: query || '*', type: t(`workspace.types.${filters.type}`), size: t(`workspace.sizes.${filters.size}`), date: t(`workspace.dates.${filters.date}`), tags: tagFilters.join(', ') || '*', folder: folder === 'all' ? t('workspace.all_folders') : folder === null ? t('common.saved_messages') : folders.find(item => item.id === folder)?.name ?? String(folder), collection: data.collections.find(item => item.id === collection)?.name ?? t('common.all'), favorites: t(favoritesOnly ? 'workspace.favorites_only' : 'common.all') })}</p></form>}
                    {searching && available && <WorkspaceCoverage search={localSearch} />}
                    {!searching && tab === 'timeline' && (!data.scans.length || data.scans.some(scan => !scan.complete)) &&
                        <p role="status" className="text-xs text-telegram-subtext">{t('v5Workspace.scanned')}</p>}
                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-telegram-subtext"><span>{t('workspace.result_count', { count: files.length })}</span><div className="flex gap-2"><button type="button" onClick={() => setSelected(new Set(files.map(file => file.key)))} className="min-h-11 rounded-lg px-3 hover:bg-telegram-hover">{t('workspace.select_all')}</button><button type="button" onClick={() => setSelected(new Set())} className="min-h-11 rounded-lg px-3 hover:bg-telegram-hover">{t('workspace.clear_selection')}</button></div></div>
                    {available && selected.size > 0 && <WorkspaceSelection container={selectionControls} files={selectedFiles}
                        collections={data.collections} busy={busy} onMutate={mutation => void perform(() => workspace.mutate(mutation))}
                        before={<button type="button" onClick={() => void perform(prepareOffline)} disabled={busy || workspace.indexing} className={`${control} flex items-center gap-2 text-telegram-primary`}>
                            <Download className="h-4 w-4"/>{t('workspace.prepare_offline')}
                        </button>}
                        after={collection && selectedFiles.length === 1 && fileTypeFacet(selectedFiles[0]) === 'image' && <button type="button" disabled={busy}
                            onClick={() => void perform(() => workspace.mutate({ type: 'save_collection', collection: { ...data.collections.find(c => c.id === collection)!, coverKey: selectedFiles[0].key } }))} className={control}>{t('workspace.use_cover')}</button>}
                        queue={selectedFiles.some(isPlaybackFile) && <button type="button" disabled={busy} onClick={() => void perform(addQueue)} className={control}>{t('workspace.add_queue')}</button>}
                    />}
                    {!suspended && collection && (() => { const album = data.collections.find(c => c.id === collection); const cover = data.files.find(file => file.key === album?.coverKey); return cover ? <div className="flex items-center gap-4 rounded-2xl border border-telegram-border p-3"><div className="h-20 w-28 overflow-hidden rounded-xl"><WorkspaceThumbnail ownerId={owner} file={cover} /></div><div><h2 className="text-lg font-semibold">{album?.name}</h2><p className="text-xs text-telegram-subtext">{t('workspace.cover_selected')}</p></div></div> : null; })()}
                    {available && <MediaTimeline ownerId={owner} previewOpen={Boolean(slideshow || previewOpen)} onShowInFolder={onShowInFolder}
                        suspended={suspended} search={searching ? localSearch : undefined}
                        filterIdentity={filterIdentity} incomplete={searching && (!localSearch.reply?.complete || localSearch.more)} files={files} selected={selected} onSelect={select} onOpen={open} onFolder={onFolder} onFavorite={favorite} onOrganize={file => { setSelected(new Set([file.key])); requestAnimationFrame(() => { selectionControls.current?.scrollIntoView({ block: 'nearest' }); selectionControls.current?.focus(); }); }} gallery={tab === 'timeline'} onLoadMore={searching && localSearch.more ? localSearch.loadMore : undefined} loadingMore={localSearch.isSearching && localSearch.results.length > 0} />}
                </div>
            </div>}
        </main>
        {slideshow && owner && <PhotoSlideshow ownerId={owner} files={slideshowFiles} initialKey={slideshow.key} autoPlay={slideshow.autoPlay} onClose={() => setSlideshow(null)} onFavorite={favorite} />}
    </div>;
}
