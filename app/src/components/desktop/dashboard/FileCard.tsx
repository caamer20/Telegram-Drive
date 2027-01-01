import { sanitizeDisplayName } from '../../../utils/displayName';
import { useTranslation } from 'react-i18next';
import { sourceFolder } from '../../../services/fileIdentity';
import { useCallback, useState, useEffect, useMemo, useSyncExternalStore } from 'react';
import { Folder, Eye, Trash2, Link, Check, Download, MoreHorizontal, Pin, Star, Lock, Play } from 'lucide-react';
import { useDraggable, useDroppable } from '@dnd-kit/core';
import { TelegramFile } from '../../../types';
import { forgetThumbnail, getCachedThumbnail, loadThumbnail, subscribeImageCache, imageCacheVersion } from '../../../services/imagePreviewCache';
import { FileTypeIcon } from '../../shared/FileTypeIcon';
import { useVideoMetadata } from '../../../hooks/useVideoMetadata';
import { useCachedVariants } from '../../../hooks/useCachedVariants';
import { VideoMetaBadge } from '../../shared/VideoMetaBadge';
import { Skeleton } from '../../ui';
import { requestFileOrganization } from '../../../services/workspace';
import { EncryptionBadge } from '../../shared/EncryptionBadge';
import { describeFileActions } from './fileActionDescriptors';
import { FileListItem, fileListColumns } from './FileListItem';

interface FileCardProps {
    file: TelegramFile;
    onDelete: () => void;
    onDownload: () => void;
    onPreview?: () => void;
    onShare?: () => void;
    isSelected: boolean;
    onClick?: (e: React.MouseEvent) => void;
    onContextMenu?: (e: React.MouseEvent) => void;
    activeFolderId?: number | null;
    grid: boolean;
    onToggleFavorite?: () => void;
    onToggleSelection?: () => void;
    selectedIds?: number[];
    disableDrag?: boolean;
    source?: string;
}

// Check if file is an image type that can have a thumbnail
function hasThumbnail(filename: string): boolean {
    const ext = filename.split('.').pop()?.toLowerCase() || '';
    return ['jpg', 'jpeg', 'png', 'gif', 'webp', 'bmp', 'mp4', 'mkv', 'webm', 'mov', 'avi', 'm4v'].includes(ext);
}


export function FileCard({ file, onDelete, onDownload, onPreview, onShare, isSelected, onClick, onContextMenu, activeFolderId, grid, onToggleFavorite, onToggleSelection, selectedIds, source, disableDrag = false }: FileCardProps) {
    const { t, i18n } = useTranslation();
    const name = sanitizeDisplayName(file.name);
    const sourceFolderId = sourceFolder(file, activeFolderId ?? null);
    const thumbnailVersion = useSyncExternalStore(subscribeImageCache, imageCacheVersion, imageCacheVersion);
    const actions = describeFileActions(file);
    const { isFolder } = actions;
    const [cachedImage, setThumbnail] = useState<string | null>(null);
    const protection = file.encryption_state ?? file.encryption?.state ?? 'plain';
    const locked = protection !== 'plain' && protection !== 'encrypted_unlocked';
    const showParts = file.is_multipart && file.part_count
        && (file.encryption_state === 'plain' || file.encryption_state === 'encrypted_unlocked');
    const previewName = file.is_multipart || locked || isFolder ? '' : file.name;
    const canLoadThumbnail = hasThumbnail(previewName);
    const thumbnail = canLoadThumbnail ? cachedImage : null;
    const [thumbnailLoading, setThumbnailLoading] = useState(false);
    const [thumbnailReady, setThumbnailReady] = useState(false);
    const fileIds = selectedIds?.includes(file.id) ? selectedIds : [file.id];
    const {
        attributes,
        listeners,
        setNodeRef: setDraggableNodeRef,
        isDragging,
    } = useDraggable({
        id: `telegram-file-${file.folder_id ?? 'home'}-${file.id}`,
        disabled: isFolder || disableDrag,
        data: { kind: 'telegram-files', fileIds, label: name },
    });
    const {
        setNodeRef: setDroppableNodeRef,
        isOver,
        active: dragActive,
    } = useDroppable({
        id: `content-folder-${file.id}`,
        disabled: !isFolder,
        data: { kind: 'content-folder', folderId: file.id },
    });
    const setNodeRef = useCallback((node: HTMLDivElement | null) => {
        setDraggableNodeRef(node);
        setDroppableNodeRef(node);
    }, [setDraggableNodeRef, setDroppableNodeRef]);
    const isFileDragOver = isFolder && isOver && dragActive?.data.current?.kind === 'telegram-files';

    // Lazy video metadata badge (.mp4 only)
    const { data: videoMeta, isLoading: videoMetaLoading } = useVideoMetadata(
        file.id,
        sourceFolderId,
        previewName,
    );

    // Cached HLS variants
    const { data: cachedVariants } = useCachedVariants(
        file.id,
        sourceFolderId,
        previewName,
    );
    const cachedQualities = (cachedVariants || []).filter(v => v.available).map(v => v.quality);

    // List browsing must not trigger Telegram downloads. It can reuse the
    // current account's grid thumbnails, falling back to the file icon.
    useEffect(() => {
        const cached = canLoadThumbnail ? getCachedThumbnail(file.id, sourceFolderId) : null;
        setThumbnail(cached);
        setThumbnailLoading(grid && canLoadThumbnail && !cached);
        setThumbnailReady(Boolean(cached));
        if (!grid || !canLoadThumbnail || cached) return;

        let cancelled = false;
        loadThumbnail(file.id, sourceFolderId).then((result) => {
            if (!cancelled && result) {
                setThumbnail(result);
            }
        }).catch(() => {
            // Silently fail - will show icon instead
        }).finally(() => {
            if (!cancelled) setThumbnailLoading(false);
        });

        return () => { cancelled = true; };
    }, [file.id, sourceFolderId, canLoadThumbnail, thumbnailVersion, grid]);

    const dateLabel = useMemo(() => {
        const date = Date.parse(file.created_at || '');
        return Number.isFinite(date)
            ? new Date(date).toLocaleDateString(i18n.resolvedLanguage, { month: 'short', day: 'numeric', year: grid ? undefined : 'numeric' })
            : file.created_at || '';
    }, [file.created_at, i18n.resolvedLanguage, grid]);
    const size = file.is_multipart && !showParts ? 'TDMP1' : file.sizeStr;
    const icon = (className: string) => isFolder
        ? <Folder className={`${className} text-app-accent`} strokeWidth={1.6} />
        : locked
            ? <Lock className={`${className} text-app-accent`} />
            : <FileTypeIcon filename={file.name} className={className} />;

    const art = thumbnail ? (
        <>
            {!thumbnailReady && <Skeleton className="absolute inset-0 rounded-none" />}
            <img
                src={thumbnail}
                alt={name}
                loading="lazy"
                decoding="async"
                className={`h-full w-full object-cover transition-opacity duration-300 motion-reduce:transition-none ${thumbnailReady ? 'opacity-100' : 'opacity-0'}`}
                onLoad={() => setThumbnailReady(true)}
                onError={() => {
                    forgetThumbnail(file.id, sourceFolderId);
                    setThumbnail(null);
                    setThumbnailReady(false);
                }}
            />
            {grid && actions.previewAction === 'play' && (
                <span className="pointer-events-none absolute flex h-8 w-8 items-center justify-center rounded-full border border-white/50 bg-black/45 text-white">
                    <Play className="h-4 w-4 fill-current" />
                </span>
            )}
        </>
    ) : thumbnailLoading && canLoadThumbnail ? (
        <Skeleton className="h-full w-full" />
    ) : icon(grid ? 'file-cover-symbol max-h-full max-w-full' : 'h-5 w-5');

    const badges = (
        <>
            <EncryptionBadge state={protection} onOpenLibrary={() => requestFileOrganization(file, sourceFolderId)} className="shrink-0" />
            {showParts ? (
                <span className="shrink-0 rounded bg-app-accent-soft px-1 text-badge font-medium text-app-accent">
                    {t('files.multipart_count', { count: file.part_count })}
                </span>
            ) : null}
            {previewName && cachedQualities.map(q => (
                <span key={q} className="inline-flex items-center gap-0.5 rounded bg-app-success/10 px-1 text-badge font-medium text-app-success">
                    <Check className="h-2.5 w-2.5" />
                    {q}
                </span>
            ))}
        </>
    );
    const video = previewName && <VideoMetaBadge metadata={videoMeta} isLoading={videoMetaLoading} />;
    const menu = (
        <button type="button" onClick={onContextMenu} aria-label={t('workspace.file_actions', { name })}
            className="quiet-control flex h-7 w-7 shrink-0 items-center justify-center text-app-text-secondary hover:text-app-text">
            <MoreHorizontal className="h-4 w-4" />
        </button>
    );
    const favorite = !grid && !isFolder && onToggleFavorite && (
        <button type="button" aria-pressed={!!file.is_favorite} aria-label={t('workspace.favorite_file', { name })}
            title={t(file.is_favorite ? 'navigation_copy.favorite_remove' : 'navigation_copy.favorite_add')}
            onClick={e => { e.stopPropagation(); onToggleFavorite(); }}
            className="quiet-control flex h-7 w-7 items-center justify-center text-app-text-secondary hover:text-app-warning">
            <Star className={`h-4 w-4 ${file.is_favorite ? 'fill-current text-amber-400' : ''}`} />
        </button>
    );
    const pin = file.is_pinned && (
        <span title={t('common.pinned')} className={grid
            ? 'pointer-events-none absolute start-2 top-2 flex h-6 w-6 items-center justify-center rounded-control bg-black/55 text-white group-hover:hidden group-focus-within:hidden'
            : 'text-app-accent'}>
            <Pin className="h-3.5 w-3.5" />
        </span>
    );
    const quickAction = (title: string, Icon: typeof Eye, action?: () => void) => (
        <button type="button" aria-label={t('common.action_name', { action: title, name })} title={title}
            onClick={e => { e.stopPropagation(); action?.(); }}
            className="quiet-control file-action-btn flex h-7 w-7 items-center justify-center text-white hover:bg-white/10">
            <Icon className="h-3.5 w-3.5" />
        </button>
    );

    return (
        <div
            ref={setNodeRef}
            data-file-row={!grid || undefined}
            data-drive-file={(file.folder_id ?? 'saved') + ':' + file.id}
            className={`group relative h-full min-w-0 cursor-pointer transition-colors ${grid
                ? 'file-card-container flex flex-col overflow-hidden rounded-container border'
                : fileListColumns + ' border-b'}
                ${isSelected || isFileDragOver ? 'border-app-accent bg-app-selected ring-1 ring-inset ring-app-accent'
                    : grid ? 'border-app-border bg-app-surface hover:border-app-accent/45' : 'border-app-border-subtle hover:bg-app-hover'}`}
            style={{ opacity: isDragging ? 0.45 : undefined }}
            {...(!isFolder ? attributes : {})}
            {...(!isFolder ? listeners : {})}
            onKeyDown={event => { if (!isFolder && event.target === event.currentTarget) listeners?.onKeyDown?.(event); }}
            aria-disabled={undefined}
            role="group"
            aria-label={name}
            onContextMenu={onContextMenu}
            onClick={onClick}
        >
            {grid ? (
                <>
                    <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden border-b border-app-border bg-gradient-to-br from-app-accent-soft to-app-surface-sunken">
                        {art}
                        {pin}
                        {file.is_favorite && (
                            <span title={t('common.favorites')} className="absolute end-2 top-2 rounded-control bg-black/55 p-1.5 text-amber-400 group-hover:hidden group-focus-within:hidden">
                                <Star className="h-3.5 w-3.5 fill-current" />
                            </span>
                        )}
                        {video && videoMeta && <span className="absolute bottom-1.5 end-1.5 flex max-w-full overflow-hidden rounded bg-app-surface-raised px-1.5 py-0.5">{video}</span>}
                    </div>
                    <button
                        type="button"
                        aria-label={t('workspace.select_file', { name })}
                        aria-pressed={isSelected}
                        disabled={!onToggleSelection}
                        onClick={e => { e.stopPropagation(); onToggleSelection?.(); }}
                        className={`absolute start-2 top-2 z-10 flex h-6 w-6 items-center justify-center rounded-full border transition-opacity ${isSelected ? 'border-app-accent bg-app-accent text-app-accent-contrast' : 'border-white/55 bg-black/35 text-white opacity-0 enabled:group-hover:opacity-100 focus-visible:opacity-100'}`}
                    >
                        {isSelected && <Check className="h-3.5 w-3.5" />}
                    </button>
                    <div className="file-card-info flex shrink-0 items-start gap-1.5 py-2.5 ps-3 pe-1.5">
                        {!locked && icon('mt-0.5 hidden h-4 w-4 shrink-0 @[190px]:block')}
                        <div className="min-w-0 flex-1">
                            <h2 className="truncate text-ui font-semibold text-app-text" title={name}><bdi dir="auto">{name}</bdi></h2>
                            <div className="file-card-metadata mt-0.5 flex h-4 items-center gap-1.5 overflow-hidden whitespace-nowrap text-metadata text-app-text-secondary">
                                {source && <bdi className="truncate" title={source}>{source}</bdi>}
                                <span className="shrink-0">{size}</span>
                                {badges}
                                {dateLabel && <span className="truncate" title={file.created_at}>· {dateLabel}</span>}
                            </div>
                        </div>
                        {menu}
                    </div>
                    <div className="file-card-actions absolute end-2 top-2 z-10 flex max-w-[calc(100%-2.75rem)] overflow-hidden rounded-control bg-black/60 p-0.5 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                        {quickAction(t('files.preview'), Eye, onPreview)}
                        {quickAction(t('files.download'), Download, onDownload)}
                        {actions.canShare && onShare && quickAction(t('files.share'), Link, onShare)}
                        {quickAction(t('files.delete'), Trash2, onDelete)}
                    </div>
                </>
            ) : (
                <FileListItem file={file} name={name} size={size} date={dateLabel} art={art}
                    badges={<>{source && <bdi className="truncate" title={source}>{source}</bdi>}{pin}{badges}{video}</>} actions={<>{favorite}{menu}</>} />
            )}
        </div>
    );
}
