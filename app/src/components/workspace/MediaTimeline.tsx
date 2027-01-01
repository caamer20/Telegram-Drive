import { sanitizeDisplayName } from '../../utils/displayName';
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import type { useLocalFileSearch } from '../../hooks/useGlobalFileSearch';
import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { useTranslation } from 'react-i18next';
import { Image, Play, Star, FolderOpen, Check, MoreHorizontal, Loader2 } from 'lucide-react';
import { groupTimeline, type WorkspaceFile } from '../../services/workspace';
import { formatBytes } from '../../utils';
import { fileTypeFacet, isGalleryFile } from '../../services/searchPolicy';
import { FileTypeIcon } from '../shared/FileTypeIcon';
import { isTabKey } from '../../utils/isTabKey';

export function WorkspaceThumbnail({ ownerId, file }: { ownerId: string; file: WorkspaceFile }) {
    const target = useRef<HTMLDivElement>(null);
    const identity = `${ownerId}:${file.key}:${file.encryption_state ?? 'plain'}`;
    const [asset, setAsset] = useState<{ identity: string; source: string } | null>(null);
    useEffect(() => {
        let active = true;
        let pending: string | undefined;
        let settled = false;
        setAsset(null);
        const cancel = () => {
            if (!pending) return;
            const requestId = pending;
            pending = undefined;
            void invoke('cmd_workspace_cancel_asset', { ownerId, requestId }).catch(() => undefined);
        };
        const request = () => {
            if (!active || pending || settled || file.encryption_state && file.encryption_state !== 'plain') return;
            const requestId = crypto.randomUUID();
            pending = requestId;
            void invoke<string>('cmd_workspace_asset', { ownerId, key: file.key, thumbnail: true, requestId })
                .then(path => { if (active && pending === requestId && path) setAsset({ identity, source: convertFileSrc(path) }); })
                .catch(() => undefined).finally(() => {
                    if (pending === requestId) { settled = true; pending = undefined; }
                });
        };
        const observer = typeof IntersectionObserver === 'undefined' ? null : new IntersectionObserver(entries => {
            if (entries[entries.length - 1]?.isIntersecting) request();
            else cancel();
        }, { rootMargin: '80px' });
        if (observer && target.current) observer.observe(target.current); else request();
        return () => {
            active = false; observer?.disconnect();
            cancel();
        };
    }, [file.key, file.encryption_state, ownerId, identity]);
    const source = asset?.identity === identity ? asset.source : null;
    return <div ref={target} className="flex h-full w-full items-center justify-center overflow-hidden bg-telegram-hover/40">{source ? <img src={source} alt="" loading="lazy" decoding="async" className="h-full w-full object-cover" onError={() => setAsset(null)} /> : <FileTypeIcon filename={file.name} className="h-10 w-10 opacity-60" />}</div>;
}

type TimelineRow = { key: string; month: string; files?: WorkspaceFile[] };
type FileMenu = { file: WorkspaceFile; x: number; y: number; trigger: HTMLElement | null };
type TileAnchor = { scope: string; fileKey: string; index: number; offset: number };
type FolderReturn = TileAnchor & { depth: number; indexId?: string; suspended: boolean };
const gallerySize = {
    small: { width: 162, height: 104 },
    medium: { width: 210, height: 128 },
    large: { width: 298, height: 202 },
};
export function MediaTimeline({ ownerId, files, selected, onSelect, onOpen, onFolder, onFavorite, onOrganize, gallery, onLoadMore, loadingMore, previewOpen, filterIdentity, incomplete, onShowInFolder, suspended, search }: {
    ownerId: string; files: WorkspaceFile[]; selected: Set<string>; onSelect: (key: string) => void;
    onOpen: (file: WorkspaceFile, orderedFiles?: WorkspaceFile[]) => void; onFolder: (folder: number | null) => void;
    onFavorite: (file: WorkspaceFile) => void; onOrganize: (file: WorkspaceFile) => void; gallery: boolean;
    onLoadMore?: () => void; loadingMore?: boolean;
    previewOpen?: boolean;
    filterIdentity?: string;
    incomplete?: boolean;
    onShowInFolder?: (file: WorkspaceFile) => void;
    suspended?: boolean;
    search?: ReturnType<typeof useLocalFileSearch>;
}) {
    const { t, i18n } = useTranslation();
    const container = useRef<HTMLDivElement>(null);
    const menu = useRef<HTMLDivElement>(null);
    const menuId = useId();
    const [size, setSize] = useState<keyof typeof gallerySize>('medium');
    const [width, setWidth] = useState(630);
    const columns = Math.max(1, Math.min(8, Math.floor(width / gallerySize[size].width)));
    const scope = JSON.stringify([ownerId, filterIdentity, gallery]);
    const previewAnchor = useRef<TileAnchor | null>(null);
    const resizeAnchor = useRef<TileAnchor | null>(null);
    const wasOpen = useRef(false);
    const folderReturn = useRef<FolderReturn | null>(null);
    const [indexChanged, setIndexChanged] = useState(false);
    const focusFrame = useRef(0);
    const [context, setContext] = useState<FileMenu | null>(null);
    const months = useMemo(() => groupTimeline(files), [files]);
    const orderedFiles = useMemo(() => gallery ? months.flatMap(group => group.files) : files, [files, months, gallery]);
    const rows = useMemo<TimelineRow[]>(() => gallery ? months.flatMap(group => [
        { key: `month:${group.month}`, month: group.month },
        ...Array.from({ length: Math.ceil(group.files.length / columns) }, (_, index) => {
            const files = group.files.slice(index * columns, (index + 1) * columns);
            return { key: `files:${files[0].key}`, month: group.month, files };
        }),
    ]) : files.map(file => ({ key: file.key, month: '', files: [file] })), [months, files, columns, gallery]);
    const itemCount = rows.length + (onLoadMore ? 1 : 0);
    const virtual = useVirtualizer({
        count: itemCount, getScrollElement: () => container.current, enabled: !suspended,
        estimateSize: index => index >= rows.length ? 64 : !rows[index].files ? 48 : gallery ? gallerySize[size].height + 97 : 88,
        getItemKey: index => rows[index]?.key ?? 'workspace-search-load-more', overscan: 3,
    });
    const captureFirst = useRef<() => void>(() => undefined);
    captureFirst.current = () => {
        const top = container.current?.scrollTop ?? 0;
        const row = virtual.getVirtualItems().find(item => item.end > top && rows[item.index]?.files?.length);
        const file = row && rows[row.index]?.files?.[0];
        if (row && file) resizeAnchor.current = { scope, fileKey: file.key, index: orderedFiles.indexOf(file), offset: row.start - top };
    };
    const capture = (file: WorkspaceFile): TileAnchor => {
        const row = virtual.getVirtualItems().find(item => rows[item.index]?.files?.some(value => value.key === file.key));
        return { scope, fileKey: file.key, index: orderedFiles.indexOf(file), offset: (row?.start ?? 0) - (container.current?.scrollTop ?? 0) };
    };
    const open = (file: WorkspaceFile) => {
        previewAnchor.current = capture(file);
        onOpen(file, orderedFiles);
    };
    const reveal = (file: WorkspaceFile) => {
        folderReturn.current = { ...capture(file), depth: search?.results.length ?? 0, indexId: search?.reply?.indexId, suspended: false };
        setIndexChanged(false);
        onShowInFolder?.(file);
    };
    useEffect(() => {
        if (suspended || !container.current || typeof ResizeObserver === 'undefined') return;
        const observer = new ResizeObserver(entries => {
            const entry = entries[0];
            if (entry) {
                captureFirst.current();
                setWidth(entry.contentRect.width);
            }
        });
        observer.observe(container.current);
        return () => observer.disconnect();
    }, [suspended]);
    useLayoutEffect(() => {
        previewAnchor.current = null;
        resizeAnchor.current = null;
        folderReturn.current = null;
        setIndexChanged(false);
        virtual.scrollToOffset(0);
        setContext(null);
        return () => cancelAnimationFrame(focusFrame.current);
    }, [scope, virtual]);
    useLayoutEffect(() => { virtual.measure(); }, [gallery, columns, size, virtual]);
    useLayoutEffect(() => {
        const point = folderReturn.current;
        if (suspended) {
            if (point) point.suspended = true;
            cancelAnimationFrame(focusFrame.current);
            return;
        }
        const fromFolder = point?.suspended && point.scope === scope;
        if (fromFolder && (search?.isSearching || search?.error)) return;
        const changed = Boolean(fromFolder && point.indexId !== search?.reply?.indexId);
        if (fromFolder && !changed && search?.more && !search.error && search.results.length < point.depth) {
            search.loadMore();
            return;
        }
        if (fromFolder) {
            folderReturn.current = null;
            setIndexChanged(changed);
        }
        const returning = fromFolder || (wasOpen.current && !previewOpen);
        wasOpen.current = Boolean(previewOpen);
        if (previewOpen) return;
        const anchor = fromFolder ? point : returning ? previewAnchor.current : resizeAnchor.current;
        resizeAnchor.current = null;
        if (!anchor || anchor.scope !== scope) return;
        if (returning) previewAnchor.current = null;
        const target = orderedFiles.find(file => file.key === anchor.fileKey) ?? orderedFiles[changed ? 0 : Math.min(anchor.index, orderedFiles.length - 1)];
        if (!target) {
            if (returning) container.current?.focus({ preventScroll: true });
            return;
        }
        const row = rows.findIndex(item => item.files?.some(value => value.key === target.key));
        const at = virtual.getOffsetForIndex(row, 'start');
        if (at) virtual.scrollToOffset(Math.max(0, at[0] - anchor.offset));
        if (!returning) return;
        cancelAnimationFrame(focusFrame.current);
        const focus = (retries: number) => {
            const tile = Array.from(container.current?.querySelectorAll<HTMLButtonElement>('[data-workspace-open]') ?? [])
                .find(button => button.dataset.workspaceOpen === target.key);
            if (tile) {
                tile.focus({ preventScroll: true });
                tile.scrollIntoView({ block: 'nearest' });
            } else if (retries) {
                virtual.scrollToIndex(row, { align: 'auto' });
                focusFrame.current = requestAnimationFrame(() => focus(retries - 1));
            } else container.current?.focus({ preventScroll: true });
        };
        focusFrame.current = requestAnimationFrame(() => focus(3));
    }, [previewOpen, scope, rows, orderedFiles, size, width, virtual, suspended, search]);
    const closeContext = useCallback(() => setContext(null), []);
    useEffect(() => {
        if (!context) return;
        menu.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus();
        const outside = (event: Event) => { if (!menu.current?.contains(event.target as Node)) closeContext(); };
        const escape = (event: globalThis.KeyboardEvent) => {
            if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeContext(); }
        };
        window.addEventListener('pointerdown', outside, true);
        window.addEventListener('keydown', escape);
        window.addEventListener('resize', closeContext);
        container.current?.addEventListener('scroll', closeContext);
        const scrollElement = container.current;
        return () => {
            window.removeEventListener('pointerdown', outside, true);
            window.removeEventListener('keydown', escape);
            window.removeEventListener('resize', closeContext);
            scrollElement?.removeEventListener('scroll', closeContext);
            if (context.trigger?.isConnected) context.trigger.focus({ preventScroll: true });
        };
    }, [context, closeContext]);
    const openContext = (event: MouseEvent<HTMLElement>, file: WorkspaceFile) => {
        event.preventDefault(); event.stopPropagation();
        const trigger = event.currentTarget.closest('article')?.querySelector<HTMLElement>('[aria-haspopup="menu"]') ?? event.currentTarget;
        const rect = trigger.getBoundingClientRect();
        const keyboard = event.clientX === 0 && event.clientY === 0;
        setContext({ file, trigger, x: Math.max(8, Math.min(keyboard ? rect.left : event.clientX, window.innerWidth - 232)), y: Math.max(8, Math.min(keyboard ? rect.bottom : event.clientY, window.innerHeight - (onShowInFolder ? 204 : 160))) });
    };
    const moveFocus = (event: KeyboardEvent<HTMLButtonElement>, file: WorkspaceFile) => {
        if (!gallery || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        const delta = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowDown' ? columns : event.key === 'ArrowUp' ? -columns : null;
        if (delta === null && event.key !== 'Home' && event.key !== 'End') return;
        event.preventDefault();
        const current = orderedFiles.findIndex(item => item.key === file.key);
        const nextIndex = event.key === 'Home' ? 0 : event.key === 'End' ? orderedFiles.length - 1 : Math.max(0, Math.min(orderedFiles.length - 1, current + (delta ?? 0)));
        const next = orderedFiles[nextIndex];
        if (!next) return;
        virtual.scrollToIndex(rows.findIndex(row => row.files?.some(file => file.key === next.key)), { align: 'auto' });
        const focus = () => Array.from(container.current?.querySelectorAll<HTMLButtonElement>('[data-workspace-open]') ?? []).find(button => button.dataset.workspaceOpen === next.key)?.focus({ preventScroll: true });
        requestAnimationFrame(() => { focus(); requestAnimationFrame(focus); });
    };
    const menuKey = (event: KeyboardEvent<HTMLDivElement>) => {
        const items = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
        const current = items.indexOf(document.activeElement as HTMLButtonElement);
        if (isTabKey(event)) { event.preventDefault(); closeContext(); return; }
        if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key) || items.length === 0) return;
        event.preventDefault();
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (current + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
        items[next].focus();
    };
    const monthLabel = (month: string) => month === 'unknown' ? t('workspace.unknown_date') : new Intl.DateTimeFormat(i18n.language, { month: 'long', year: 'numeric' }).format(new Date(`${month}-15T12:00:00`));
    const activate = (action: (file: WorkspaceFile) => void) => {
        const current = files.find(file => file.key === context?.file.key);
        if (current) action(current);
        closeContext();
    };
    const datedMonths = months.filter(group => group.month !== 'unknown');
    return <section className="min-w-0 space-y-3">
        {indexChanged && <p role="status" className="text-sm text-telegram-subtext">{t('v5.indexChanged')}</p>}
        {gallery && <div className="flex flex-wrap items-center gap-3">
            <div className="min-w-36 flex-1 text-xs text-telegram-subtext">
                {datedMonths.length > 0 && <p className="mb-1 font-medium text-telegram-text">
                    {t('v5Workspace.loadedMonths')} · {monthLabel(datedMonths[datedMonths.length - 1].month)}
                    {datedMonths.length > 1 && <> – {monthLabel(datedMonths[0].month)}</>}
                </p>}
                {t('workspace.upload_dates')}
            </div>
            <label className="flex flex-wrap items-center gap-2 text-xs">{t('workspace.jump_month')}
                <select aria-label={t('workspace.jump_month')} className="app-select min-h-11 max-w-full rounded-xl border border-telegram-border bg-telegram-surface px-3" value="" onChange={event => {
                    const index = rows.findIndex(row => row.month === event.target.value);
                    if (index >= 0) {
                        virtual.scrollToIndex(index, { align: 'start' });
                        container.current?.scrollIntoView({ block: 'nearest' });
                    }
                }}>
                    <option value="" disabled>{t('common.date')}</option>
                    {months.map(group => <option key={group.month} value={group.month}>{monthLabel(group.month)}</option>)}
                </select>
            </label>
            <label className="flex flex-wrap items-center gap-2 text-xs">{t('v5Workspace.gallerySize')}
                <select aria-label={t('v5Workspace.gallerySize')} value={size} className="app-select min-h-11 rounded-xl border border-telegram-border bg-telegram-surface px-3"
                    onChange={event => { captureFirst.current(); setSize(event.target.value as keyof typeof gallerySize); }}>
                    <option value="small">{t('v5Workspace.small')}</option>
                    <option value="medium">{t('v5Workspace.medium')}</option>
                    <option value="large">{t('v5Workspace.large')}</option>
                </select>
            </label>
        </div>}
        {!files.length && !incomplete && <div className="rounded-2xl border border-dashed border-telegram-border p-10 text-center"><Image className="mx-auto mb-3 h-9 w-9 text-telegram-subtext" /><p className="text-sm">{t('workspace.no_matches')}</p></div>}
        <div ref={container} role="region" tabIndex={0} className="relative h-[min(65vh,850px)] min-h-64 overflow-auto" aria-label={t(gallery ? 'workspace.timeline' : 'common.files')}>
            <div style={{ height: virtual.getTotalSize(), position: 'relative', width: '100%' }}>
                {virtual.getVirtualItems().map(item => {
                    const row = rows[item.index];
                    return <div key={item.key} data-index={item.index} style={{ position: 'absolute', top: 0, left: 0, width: '100%', transform: `translateY(${item.start}px)`, height: item.size }}>
                        {item.index >= rows.length ? <div className="flex justify-center py-2"><button type="button" data-testid="workspace-search-load-more" onClick={onLoadMore} disabled={loadingMore} aria-busy={loadingMore} className="flex min-h-11 items-center gap-2 rounded-xl border border-telegram-border px-4 text-sm hover:bg-telegram-hover disabled:opacity-60">{loadingMore && <Loader2 className="h-4 w-4 animate-spin" />}{t(loadingMore ? 'common.loading' : 'workspace.show_more')}</button></div>
                            : !row.files ? <h3 className="pt-4 text-sm font-semibold">{monthLabel(row.month)}</h3> : <div className={gallery ? 'grid gap-3 pb-3' : 'pb-2'} style={gallery ? { gridTemplateColumns: `repeat(${columns},minmax(0,1fr))` } : undefined}>{row.files.map(file => <article key={file.key} data-file-key={file.key} className={`group relative min-w-0 overflow-hidden rounded-2xl border ${selected.has(file.key) ? 'border-telegram-primary bg-telegram-primary/10' : 'border-telegram-border bg-telegram-surface/50'} ${gallery ? '' : 'flex h-20 items-center gap-3 p-2'}`} onContextMenu={event => openContext(event, file)}>
                            <button type="button" data-workspace-open={file.key} onClick={() => open(file)} onKeyDown={event => moveFocus(event, file)} aria-label={t('workspace.open_file', { name: sanitizeDisplayName(file.name) })} style={gallery ? { height: gallerySize[size].height } : undefined} className={gallery ? 'relative block w-full' : 'h-14 w-14 shrink-0 overflow-hidden rounded-xl'}>
                                {isGalleryFile(file) ? <WorkspaceThumbnail ownerId={ownerId} file={file} /> : <FileTypeIcon filename={file.name} className="mx-auto h-8 w-8" />}
                                {gallery && fileTypeFacet(file) === 'video' && <Play className="absolute bottom-2 right-2 h-6 w-6 rounded-full bg-black/60 p-1 text-white" />}
                            </button>
                            <button type="button" onClick={() => onSelect(file.key)} aria-label={t('workspace.select_file', { name: sanitizeDisplayName(file.name) })} aria-pressed={selected.has(file.key)} className={gallery ? 'absolute start-2 top-2 flex min-h-11 min-w-11 items-center justify-center rounded-lg border border-white/70 bg-black/50 text-white' : 'flex min-h-11 min-w-11 items-center justify-center rounded-xl border border-telegram-border'}>{selected.has(file.key) ? <Check className="h-4 w-4" /> : <span className="h-3 w-3 rounded border border-current" />}</button>
                            <div className={gallery ? 'px-3 py-2 pe-14' : 'min-w-0 flex-1'}><button type="button" onClick={() => open(file)} className="block max-w-full truncate text-start text-sm font-medium"><bdi dir="auto">{sanitizeDisplayName(file.name)}</bdi></button><button type="button" onClick={() => onFolder(file.folder_id)} className="mt-1 block max-w-full truncate text-start text-xs text-telegram-subtext hover:text-telegram-primary"><bdi dir="auto">{sanitizeDisplayName(file.folderName)}</bdi> · {formatBytes(file.size)}</button><div className="mt-1 flex gap-1 overflow-hidden">{file.tags.slice(0, 3).map(tag => <span key={tag} className="truncate rounded bg-telegram-hover px-1.5 text-[10px] text-telegram-subtext">{tag}</span>)}</div></div>
                            <button type="button" onClick={() => onFavorite(file)} aria-label={t('workspace.favorite_file', { name: sanitizeDisplayName(file.name) })} aria-pressed={file.is_favorite} className={gallery ? 'absolute end-2 top-2 flex min-h-11 min-w-11 items-center justify-center rounded-lg bg-black/50 text-white' : 'min-h-11 min-w-11 rounded-xl hover:bg-telegram-hover'}><Star className={`mx-auto h-4 w-4 ${file.is_favorite ? 'fill-amber-400 text-amber-400' : ''}`} /></button>
                            <button type="button" aria-haspopup="menu" aria-controls={context?.file.key === file.key ? menuId : undefined} aria-expanded={context?.file.key === file.key} aria-label={t('workspace.file_actions', { name: sanitizeDisplayName(file.name) })} onClick={event => openContext(event, file)} className={gallery ? 'absolute end-2 bottom-2 min-h-11 min-w-11 rounded-xl hover:bg-telegram-hover' : 'min-h-11 min-w-11 rounded-xl hover:bg-telegram-hover'}><MoreHorizontal className="mx-auto h-5 w-5" /></button>
                        </article>)}</div>}
                    </div>;
                })}
            </div>
        </div>
        {context && <div id={menuId} ref={menu} role="menu" aria-label={t('workspace.file_actions', { name: sanitizeDisplayName(context.file.name) })} onKeyDown={menuKey} className="fixed z-[80] w-56 rounded-xl border border-telegram-border bg-telegram-surface p-1.5 shadow-2xl" style={{ left: context.x, top: context.y }}>
            <button role="menuitem" tabIndex={-1} type="button" onClick={() => activate(onOrganize)} className="min-h-11 w-full rounded-lg px-3 text-start text-sm hover:bg-telegram-hover">{t('workspace.organize_file')}</button>
            <button role="menuitem" tabIndex={-1} type="button" onClick={() => activate(file => onFolder(file.folder_id))} className="flex min-h-11 w-full items-center gap-2 rounded-lg px-3 text-start text-sm hover:bg-telegram-hover"><FolderOpen className="h-4 w-4" />{t('workspace.open_original')}</button>
            {onShowInFolder && <button role="menuitem" tabIndex={-1} type="button" onClick={() => activate(reveal)} className="min-h-11 w-full rounded-lg px-3 text-start text-sm hover:bg-telegram-hover">{t('common.show_in_folder')}</button>}
            <button role="menuitem" tabIndex={-1} type="button" onClick={() => activate(onFavorite)} className="min-h-11 w-full rounded-lg px-3 text-start text-sm hover:bg-telegram-hover">{t('common.favorites')}</button>
        </div>}
    </section>;
}
