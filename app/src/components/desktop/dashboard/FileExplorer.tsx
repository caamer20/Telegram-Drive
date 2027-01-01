import { sanitizeDisplayName } from '../../../utils/displayName';
import { desktopLayout } from '../../../services/desktopLayout';
import { workspaceFileKey } from '../../../services/workspace';
import { sourceFolder } from '../../../services/fileIdentity';
import { lazy, useState, useMemo, useCallback, useEffect, useLayoutEffect, useRef } from 'react';
import { Plus, ArrowUpDown, ArrowUp, ArrowDown, FolderUp } from 'lucide-react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { useTranslation } from 'react-i18next';
import { useSettings } from '../../../context/SettingsContext';
import { FileCard } from './FileCard';
import { EmptyState } from './EmptyState';
import { TelegramFile, TelegramFolder } from '../../../types';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';
import { fileListColumns } from './FileListItem';
import { Skeleton } from '../../ui';
import { quietMetrics } from '../../../design/contracts';

export type SortField = 'name' | 'size' | 'date';
export type SortDirection = 'asc' | 'desc';

const ContextMenu = lazy(() => import('./ContextMenu').then(module => ({default:module.ContextMenu})));
const GRID_GAP = quietMetrics.fileGrid.gap;
const MIN_CARD_WIDTH = quietMetrics.fileGrid.minimumCardWidth;
const MIN_CARD_HEIGHT = quietMetrics.fileGrid.minimumCardHeight;
// Give the preview in each list row the same space as our touch targets.
const LIST_ROW_HEIGHT = quietMetrics.listRowHeight.touch;

interface FileExplorerProps {
    files: TelegramFile[];
    loading: boolean;
    showEmptyFolder?: boolean;
    viewMode: 'grid' | 'list';
    selectedIds: number[];
    activeFolderId: number | null;
    onFileClick: (e: React.MouseEvent, file: TelegramFile, orderedFiles: TelegramFile[]) => void;
    onDelete: (file: TelegramFile) => void;
    onDownload: (file: TelegramFile) => void;
    onPreview: (file: TelegramFile, orderedFiles?: TelegramFile[]) => void;
    onManualUpload: () => void;
    onFolderUpload: () => void;
    showFolderUpload: boolean;
    onToggleSelection: (id: number) => void;
    onShare?: (file: TelegramFile) => void;
    onRename?: (file: TelegramFile) => void;
    onFileMove?: (file: TelegramFile) => void;
    folders?: TelegramFolder[];
    cardScale: number;
    sortField: SortField;
    sortDirection: SortDirection;
    onSortChange: (field: SortField) => void;
    onToggleFavorite?: (file: TelegramFile) => void;
    onTogglePinned?: (file: TelegramFile) => void;
    syncProgress?: { active: boolean; count: number };
    selectionDisabled?: boolean;
    onShowInFolder?: (file:TelegramFile)=>void;
    focusFile?: {key:string; offset?:number};
    onFocused?: () => void;
}


function useGridWidth(container: HTMLDivElement | null) {
    const [width, setWidth] = useState(800);

    useEffect(() => {
        if (!container) return;
        // The file panel stays mounted while Links is visible. Keep its measured
        // column width until the panel has a real content box again.
        const observer = new ResizeObserver(([entry]) => {
            if (entry.contentRect.width > 0) setWidth(entry.contentRect.width);
        });
        observer.observe(container);
        return () => observer.disconnect();
    }, [container]);

    return width;
}

export function FileExplorer({
    files, loading, showEmptyFolder = true, viewMode, selectedIds, activeFolderId,
    onFileClick, onDelete, onDownload, onPreview, onManualUpload, onFolderUpload, showFolderUpload, onToggleSelection, onShare, onRename, onFileMove,
    folders, cardScale, sortField, sortDirection, onSortChange, onToggleFavorite, onTogglePinned, syncProgress, selectionDisabled = false, onShowInFolder, focusFile, onFocused
}: FileExplorerProps) {
    const [contextMenu, setContextMenu] = useState<{ x: number; y: number; file: TelegramFile; trigger: HTMLElement } | null>(null);
    useLayoutEffect(() => {
        if (!contextMenu) return;
        const escape = (event: KeyboardEvent) => {
            if (event.key !== 'Escape' || event.defaultPrevented) return;
            event.preventDefault();
            setContextMenu(null);
            if (contextMenu.trigger.isConnected) contextMenu.trigger.focus({preventScroll:true});
        };
        document.addEventListener('keydown',escape,true);
        return () => document.removeEventListener('keydown',escape,true);
    },[contextMenu]);
    const { t } = useTranslation();
    const { settings } = useSettings();

    const [container, setContainer] = useState<HTMLDivElement | null>(null);
    const containerWidth = useGridWidth(container);
    const grid = viewMode === 'grid';
    const { density } = desktopLayout(settings.layoutV1);
    const gap = grid ? density === 'compact' ? 8 : density === 'comfortable' ? 18 : GRID_GAP : 0;
    const baseColumns = Math.min(6, Math.round((containerWidth + gap) / 250));

    // Scale columns by cardScale: higher scale = fewer columns = larger cards.
    // Keep a compact protected footprint so 50–75% zoom can add columns while
    // long names, metadata, thumbnails, and actions remain clipped per card.
    const desiredColumns = Math.max(1, Math.round(baseColumns / cardScale));
    const safeColumns = Math.max(1, Math.floor((containerWidth + gap) / (MIN_CARD_WIDTH + gap)));
    const columns = grid ? Math.min(desiredColumns, safeColumns) : 1;

    const cardWidth = (containerWidth - (gap * (columns - 1))) / columns;
    const height = density === 'compact' ? 46 : density === 'comfortable' ? 66 : LIST_ROW_HEIGHT;
    const rowHeight = grid ? Math.max(MIN_CARD_HEIGHT, cardWidth * 0.75) : height;

    const handleContextMenu = useCallback((e: React.MouseEvent, file: TelegramFile) => {
        e.preventDefault();
        e.stopPropagation();
        const anchor = e.type === 'click' && e.detail === 0 ? e.currentTarget.getBoundingClientRect() : null;
        setContextMenu({ trigger:e.currentTarget as HTMLElement, x: anchor?.left ?? e.clientX, y: anchor?.bottom ?? e.clientY, file });
    }, []);

    // Drop stale actions (and any decrypted name) when a vault lock or
    // inventory refresh removes the exact row that opened the menu.
    if (contextMenu && !files.includes(contextMenu.file)) setContextMenu(null);

    const sortedFiles = useMemo(() => {
        return [...files].sort((a, b) => {
            let comparison = 0;
            switch (sortField) {
                case 'name':
                    comparison = a.name.localeCompare(b.name, settings.language, { numeric: true, sensitivity: 'base' });
                    break;
                case 'size':
                    comparison = (a.size || 0) - (b.size || 0);
                    break;
                case 'date':
                    comparison = (a.created_at || '').localeCompare(b.created_at || '');
                    break;
            }
            return sortDirection === 'asc' ? comparison : -comparison;
        });
    }, [files, settings.language, sortField, sortDirection]);

    const handlePreviewRequest = useCallback((file: TelegramFile) => {
        onPreview(file, sortedFiles);
    }, [onPreview, sortedFiles]);

    const items = useMemo(() => {
        const entries: (TelegramFile | 'upload' | 'upload-folder')[] = [...sortedFiles, 'upload'];
        if (showFolderUpload) entries.push('upload-folder');
        return entries;
    }, [sortedFiles, showFolderUpload]);

    const virtualizer = useVirtualizer({
        count: Math.ceil(items.length / columns),
        getScrollElement: () => container,
        estimateSize: useCallback(() => rowHeight, [rowHeight]),
        overscan: grid ? 2 : 5,
        gap,
    });

    const previous = useRef({folder:activeFolderId, columns, stride:rowHeight+gap, files:sortedFiles});
    useLayoutEffect(() => {
        const old = previous.current;
        previous.current = {folder:activeFolderId,columns,stride:rowHeight+gap,files:sortedFiles};
        if (!container) return;
        if (old.folder !== activeFolderId) virtualizer.scrollToOffset(0);
        if (old.columns !== columns || old.stride !== rowHeight + gap) {
            const first = old.files[Math.floor(container.scrollTop / old.stride) * old.columns];
            virtualizer.measure();
            if (first && old.folder === activeFolderId) {
                const index = sortedFiles.findIndex(item => workspaceFileKey(item) === workspaceFileKey(first));
                if (index >= 0) virtualizer.scrollToIndex(Math.floor(index / columns), {align:'start'});
            }
        }
    }, [activeFolderId, columns, rowHeight, gap, sortedFiles, container, virtualizer]);

    useLayoutEffect(() => {
        if (!container || !focusFile || !sortedFiles.length) return;
        const index = sortedFiles.findIndex(file => workspaceFileKey(file) === focusFile.key);
        if(index < 0) return;
        if (focusFile.offset !== undefined) virtualizer.scrollToOffset(focusFile.offset);
        virtualizer.scrollToIndex(Math.floor(index/columns), {align:'auto'});
        let frame = 0;
        const focus = () => {
            const item = container.querySelector<HTMLElement>('[data-drive-file="'+focusFile.key+'"]');
            if (item) {item.focus({preventScroll:true}); onFocused?.();}
        };
        const observer = new MutationObserver(focus);
        observer.observe(container,{childList:true,subtree:true});
        frame = requestAnimationFrame(focus);
        return () => { observer.disconnect(); cancelAnimationFrame(frame); };
    },[container,focusFile,sortedFiles,columns,virtualizer,onFocused]);

    const SortIcon = ({ field }: { field: SortField }) => {
        if (sortField !== field) return <ArrowUpDown className="h-3 w-3 opacity-40" />;
        return sortDirection === 'asc'
            ? <ArrowUp className="h-3 w-3 text-app-accent" />
            : <ArrowDown className="h-3 w-3 text-app-accent" />;
    };

    if (loading) {
        return (
            <div className="custom-scrollbar flex-1 overflow-hidden p-3 lg:px-5" aria-label={t('common.loading')}>
                {viewMode === 'grid' ? (
                    <div className="grid grid-cols-[repeat(auto-fill,minmax(200px,1fr))] gap-3">
                        {Array.from({ length: 12 }, (_, index) => (
                            <div key={index} className="overflow-hidden rounded-container border border-app-border bg-app-surface p-3">
                                <Skeleton className="h-24 w-full" />
                                <Skeleton className="mt-5 h-3 w-4/5" />
                                <Skeleton className="mt-2 h-2.5 w-2/5" />
                            </div>
                        ))}
                    </div>
                ) : (
                    <div className="border-y border-app-border-subtle">
                        {Array.from({ length: 10 }, (_, index) => (
                            <div key={index} className="flex h-14 items-center gap-3 border-b border-app-border-subtle px-1 last:border-b-0">
                                <Skeleton className="h-10 w-12" />
                                <Skeleton className="h-3 w-[min(22rem,55%)]" />
                                <Skeleton className="ms-auto h-3 w-16" />
                            </div>
                        ))}
                    </div>
                )}
            </div>
        );
    }


    if (files.length === 0) {
        if (!showEmptyFolder) return null;
        return (
            <div className="flex-1 overflow-auto p-3">
                <EmptyState onUpload={onManualUpload} />
            </div>
        );
    }

    return (
        <div
            ref={setContainer}
            data-testid="file-explorer" data-file-menu-open={contextMenu ? true : undefined}
            className="custom-scrollbar flex-1 overflow-auto px-3 py-4 lg:px-5"
        >
            {syncProgress?.active && syncProgress.count > 0 && (
                <div className="sticky top-0 z-10 mx-auto mb-3 flex w-fit items-center gap-2 rounded-full border border-app-accent/20 bg-app-surface-raised px-3 py-1.5 text-xs text-app-text-secondary shadow-lg" role="status" aria-live="polite">
                    <span className="h-2 w-2 animate-pulse rounded-full bg-app-accent" />
                    Syncing {syncProgress.count.toLocaleString()} messages…
                </div>
            )}
            {!grid && (
                <div className={`${fileListColumns} h-8 border-b border-app-border text-metadata font-medium text-app-text-secondary select-none`}>
                    <div aria-hidden="true" />
                    {(['name', 'size', 'date'] as const).map(field => (
                        <button key={field} onClick={() => onSortChange(field)}
                            className={`items-center gap-1 transition-colors hover:text-app-text ${field === 'name' ? 'flex' : 'hidden justify-end md:flex'}`}>
                            {t(`common.${field}`)} <SortIcon field={field} />
                        </button>
                    ))}
                </div>
            )}
            <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
                {virtualizer.getVirtualItems().map(virtualRow => {
                    const start = virtualRow.index * columns;
                    return (
                        <div
                            key={virtualRow.key}
                            className="absolute start-0 top-0 grid w-full"
                            style={{
                                height: rowHeight,
                                transform: `translateY(${virtualRow.start}px)`,
                                gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
                                gap,
                            }}
                        >
                            {items.slice(start, start + columns).map(file => {
                                if (typeof file === 'string') {
                                    const folder = file === 'upload-folder';
                                    const Icon = folder ? FolderUp : Plus;
                                    return (
                                        <button
                                            key={file}
                                            onClick={e => { e.stopPropagation(); if (folder) onFolderUpload(); else onManualUpload(); }}
                                            className={`flex h-full min-w-0 items-center gap-2 overflow-hidden border-dashed border-app-border text-ui font-medium text-app-text-secondary hover:bg-app-hover hover:text-app-accent ${grid
                                                ? 'flex-col justify-center rounded-container border bg-app-surface/25 hover:border-app-accent/45'
                                                : 'border-b px-1'}`}
                                        >
                                            <Icon className={grid ? 'h-6 w-6' : 'h-5 w-12'} />
                                            {folder ? t('common.upload_folder') : t('common.upload_file')}{!grid && '...'}
                                        </button>
                                    );
                                }
                                return (
                                    <FileCard
                                        key={`${file.folder_id ?? 'home'}:${file.id}`}
                                        grid={grid}
                                        source={onShowInFolder ? (file.folder_id===null ? t('common.saved_messages')
                                            : sanitizeDisplayName(folders?.find(folder=>folder.id===file.folder_id)?.name || t('v5.unavailable'))) : undefined}
                                        file={file}
                                        isSelected={selectedIds.includes(file.id)}
                                        onClick={e => onFileClick(e, file, sortedFiles)}
                                        onContextMenu={e => handleContextMenu(e, file)}
                                        onDelete={() => onDelete(file)}
                                        onDownload={() => onDownload(file)}
                                        onPreview={() => handlePreviewRequest(file)}
                                        activeFolderId={sourceFolder(file, activeFolderId)}
                                        onToggleSelection={selectionDisabled ? undefined : () => onToggleSelection(file.id)}
                                        onShare={onShare ? () => onShare(file) : undefined}
                                        onToggleFavorite={onToggleFavorite ? () => onToggleFavorite(file) : undefined}
                                        selectedIds={selectedIds}
                                        disableDrag={selectionDisabled}
                                    />
                                );
                            })}
                        </div>
                    );
                })}
            </div>

            {contextMenu && (
                <LazyFeatureBoundary nonModal><ContextMenu
                    x={contextMenu.x}
                    y={contextMenu.y}
                    file={contextMenu.file}
                    onShowInFolder={onShowInFolder ? () => { onShowInFolder(contextMenu.file); setContextMenu(null); } : undefined}
                    onClose={() => setContextMenu(null)}
                    onDownload={() => {
                        onDownload(contextMenu.file);
                        setContextMenu(null);
                    }}
                    onDelete={() => {
                        onDelete(contextMenu.file);
                        setContextMenu(null);
                    }}
                    onPreview={() => {
                        if (contextMenu.file.type === 'folder') {
                             onFileClick({ preventDefault: () => { }, stopPropagation: () => { } } as React.MouseEvent, contextMenu.file, sortedFiles);
                        } else {
                            handlePreviewRequest(contextMenu.file);
                        }
                        setContextMenu(null);
                    }}
                    onShare={onShare ? () => {
                        onShare(contextMenu.file);
                        setContextMenu(null);
                    } : undefined}
                    onRename={onRename ? () => {
                        onRename(contextMenu.file);
                        setContextMenu(null);
                    } : undefined}
                    onMove={onFileMove ? () => {
                        onFileMove(contextMenu.file);
                        setContextMenu(null);
                    } : undefined}
                    folders={folders}
                    activeFolderId={selectionDisabled ? undefined : activeFolderId}
                    onToggleFavorite={onToggleFavorite ? () => {
                        onToggleFavorite(contextMenu.file);
                        setContextMenu(null);
                    } : undefined}
                    onTogglePinned={onTogglePinned ? () => {
                        onTogglePinned(contextMenu.file);
                        setContextMenu(null);
                    } : undefined}
                /></LazyFeatureBoundary>
            )}
        </div>
    )
}
