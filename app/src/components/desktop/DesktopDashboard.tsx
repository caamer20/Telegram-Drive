import { ProxyStatusProvider } from './dashboard/ProxyStatus';
import { sanitizeDisplayName } from '../../utils/displayName';
import { clearImageMemoryCaches } from '../../services/imagePreviewCache';
import { renameKind, sourceFolder } from '../../services/fileIdentity';
import { lazy, useState, useEffect, useLayoutEffect, useCallback, useMemo, useRef } from 'react';
import { ORGANIZE_FILES_EVENT, workspaceFileKey } from '../../services/workspace';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import { useTranslation } from 'react-i18next';
import {
    closestCenter,
    DndContext,
    DragEndEvent,
    DragOverlay,
    DragStartEvent,
    KeyboardSensor,
    PointerSensor,
    useSensor,
    useSensors,
} from '@dnd-kit/core';
import { arrayMove, sortableKeyboardCoordinates } from '@dnd-kit/sortable';

import { TelegramFile, BandwidthStats, type SmartView, type StorageInsightResult, type DriveGuideAccountProgress, type DriveGuideFileRef } from '../../types';
import type { DriveGuideRecovery } from '../../services/driveGuide';
import { isProtectedTransfer, type TransferItem } from '../../services/transferAttention';
import type { WorkspaceHubTab } from '../workspace/WorkspaceHub';
import { formatBytes, isPdfFile, isArchiveFile, copyToClipboard } from '../../utils';
import { fileTypeFacet, isPlaybackFile } from '../../services/searchPolicy';

// Components
import { HelpTip } from './dashboard/HelpTip';
import { NotificationBell } from './dashboard/NotificationBell';
import { SidebarDivider } from './dashboard/SidebarDivider';
import { desktopLayout, canEditLayout, layoutEdit, sidebarMode, type SidebarMode } from '../../services/desktopLayout';
import { Sidebar } from './dashboard/Sidebar';
import { TopBar } from './dashboard/TopBar';
import { SavedMessagesTabs } from './dashboard/SavedMessagesTabs';
import { FileExplorer, type SortDirection, type SortField } from './dashboard/FileExplorer';
import { ExternalDropBlocker } from './dashboard/ExternalDropBlocker';
import type { SettingsTab } from './dashboard/SettingsModal';
import { DesktopAdBanner } from './dashboard/DesktopAdBanner';
import { LazyFeatureBoundary } from '../shared/LazyFeatureBoundary';
import { SyncDashboard } from './sync/SyncDashboard';
import { Files } from 'lucide-react';

// Hooks
import { useTelegramConnection } from '../../hooks/useTelegramConnection';
import { useFileOperations } from '../../hooks/useFileOperations';
import { useFileUpload } from '../../hooks/useFileUpload';
import { TelegramCooldownBanner } from '../shared/TelegramCooldownBanner';
import { useFileDownload } from '../../hooks/useFileDownload';
import { useFileSharing } from '../../hooks/useFileSharing';
import { useKeyboardShortcuts } from '../../hooks/useKeyboardShortcuts';
import { useGlobalFileSearch } from '../../hooks/useGlobalFileSearch';
import { useSettings } from '../../context/SettingsContext';
import { useActionScope } from '../../hooks/useActionScope';
import { useSupporter } from '../../context/SupporterContext';
import { DEFAULT_SEARCH_FILTERS, filterAndRankFiles, hasActiveFileFilters, type FileSearchFilters } from '../../services/fileSearch';
import { useSupporterPrompt } from '../../hooks/useSupporterPrompt';
import { type SupporterPromptTrigger } from '../../services/supporterVisibility';
import { driveGuideProgressFor, newDriveGuideProgress, sameDriveGuideFile } from '../../services/driveGuide';
import { markDesktopFrontendReady, markDesktopFrontendUnready, type DesktopNavigationRequest } from '../../services/desktopLifecycle';
import { isPartialListing, fileQueryKey, invalidateFolderFileQueries, refreshFolderFiles, updateFileQueryData } from '../../services/fileListRefresh';
import { getAdjacentPreview, previewFileKey, samePreviewFile as sameFile } from '../../services/previewNavigation';
import i18n from '../../i18n';

const CreateFolderDialog = lazy(() => import('./dashboard/CreateFolderDialog').then(module => ({default:module.CreateFolderDialog})));
const LazyCommands = lazy(() => import('./dashboard/CommandPalette'));
const LazyHome = lazy(() => import('./dashboard/HomeDashboard').then(module => ({default: module.HomeDashboard})));
const LazyDestination = lazy(() => import('./dashboard/HomeDashboard').then(module => ({default: module.HomeUpload})));
const LazyTransferCenter = lazy(() => import('./dashboard/TransferCenter').then(module => ({ default: module.TransferCenter })));
const LazySavedLinks = lazy(() => import('./dashboard/SavedLinks'));
const LazyBulkShareResults = lazy(() => import('./dashboard/BulkShareResults').then(module => ({ default: module.BulkShareResults })));
const LazyRenameFolderModal = lazy(() => import('./dashboard/RenameFolderModal').then(module => ({ default: module.RenameFolderModal })));
const LazyShareDialog = lazy(() => import('./dashboard/ShareDialog').then(module => ({ default: module.ShareDialog })));
const RemoteUploadModal = lazy(() => import('./dashboard/RemoteUploadModal').then(module => ({ default: module.RemoteUploadModal })));
const LazyPreviewModal = lazy(() => import('./dashboard/PreviewModal').then((module) => ({ default: module.PreviewModal })));
const LazyMediaPlayer = lazy(() => import('./dashboard/MediaPlayer').then((module) => ({ default: module.MediaPlayer })));
const LazyPdfViewer = lazy(() => import('./dashboard/PdfViewer').then((module) => ({ default: module.PdfViewer })));
const LazyArchiveViewerModal = lazy(() => import('./dashboard/ArchiveViewerModal').then((module) => ({ default: module.ArchiveViewerModal })));
const LazySettingsModal = lazy(() => import('./dashboard/SettingsModal').then((module) => ({ default: module.SettingsModal })));
const SupporterOfferDialog = lazy(() => import('../shared/SupporterOfferDialog').then(module => ({ default: module.SupporterOfferDialog })));
const LazyHelpCenterDialog = lazy(() => import('./dashboard/HelpCenterDialog').then((module) => ({ default: module.HelpCenterDialog })));
const LazyWorkspaceHub = lazy(() => import('../workspace/WorkspaceHub').then(module => ({ default: module.WorkspaceHub })));
const LazyMoveToFolderModal = lazy(() => import('./dashboard/MoveToFolderModal').then(module => ({ default: module.MoveToFolderModal })));
const LazyRenameFileModal = lazy(() => import('./dashboard/RenameFileModal').then(module => ({ default: module.RenameFileModal })));
const LazyKeyboardShortcutsDialog = lazy(() => import('./dashboard/KeyboardShortcutsDialog').then(module => ({ default: module.KeyboardShortcutsDialog })));
const LazyDriveConceptTour = lazy(() => import('./dashboard/DriveConceptTour').then(module => ({ default: module.DriveConceptTour })));
const LazyFirstFileGuide = lazy(() => import('./dashboard/FirstFileGuide').then(module => ({ default: module.FirstFileGuide })));

// Coverage follows the cached listing across view switches and expires with it.
const partialInsights = new WeakMap<object, number>();

function guideFileName(item?: TransferItem) {
    if (!item || isProtectedTransfer(item)) return undefined;
    return 'filename' in item ? item.filename : item.path.split(/[\\/]/).pop();
}

type UploadSource = { kind: 'files' } | { kind: 'folder' } | { kind: 'drop'; paths: string[] };

export function Dashboard({ onLogout }: { onLogout: () => void }) {
    const queryClient = useQueryClient();
    const { t } = useTranslation();
    const [accessRevision, setAccessRevision] = useState(0);
    const [notificationsOpen,setNotificationsOpen] = useState(false);
    const [initialPack,setInitialPack] = useState<{ ownerId:string; id:string }>();
    const [returnPoint,setReturnPoint] = useState<{
        owner:string;access:number;view:SmartView|null;folder:number|null;term:string;filters:FileSearchFilters;
        sort: {field: SortField; direction: SortDirection};
        depth:number;index?:string;key:string;offset:number;workspace:boolean;returning:boolean;
    } | null>(null);
    const [focusFile,setFocusFile] = useState<{key:string; offset?:number}>();
    const fileFocused = useCallback(() => setFocusFile(undefined),[]);
    const [workspaceKeys, setWorkspaceKeys] = useState<string[] | null>(null);
    // Only Back resumes the suspended workspace. A new launch can share the same React batch.
    const [workspaceLaunch, setWorkspaceLaunch] = useState(0);
    const [workspaceInitialTab, setWorkspaceInitialTab] = useState<WorkspaceHubTab>('library');
    const [workspaceInitialQuery, setWorkspaceInitialQuery] = useState('');
    useEffect(() => {
        const organize = (event: Event) => {
            setReturnPoint(null);
            setFocusFile(undefined);
            setInitialPack(undefined);
            setWorkspaceLaunch(value => value + 1);
            setWorkspaceInitialTab('library');
            setWorkspaceInitialQuery('');
            setWorkspaceKeys((event as CustomEvent<{ keys: string[] }>).detail.keys);
        };
        window.addEventListener(ORGANIZE_FILES_EVENT, organize);
        return () => window.removeEventListener(ORGANIZE_FILES_EVENT, organize);
    }, []);


    const {
        store, folders, groups, activeFolderId, setActiveFolderId, isSyncing, isConnected,
        handleLogout, handleSyncFolders, handleCreateFolder, handleFolderDelete,
        handleFolderRename, handleFolderToggleVisibility, handleExportFolderInvite,
        handleCreateGroup, handleDeleteGroup, handleUpdateGroup, handleAssignFolderToGroup,
        handleReorderFolders, handleUpdateGroupOrder,
        accountId,
    } = useTelegramConnection(onLogout);


    useEffect(() => {
        let closed = false;
        let stop: (() => void) | undefined;
        void listen<{ ownerId: string; folderId: number | null }>('file-inventory-changed', ({ payload }) => {
            if (closed || payload.ownerId !== accountId) return;
            clearImageMemoryCaches();
            void queryClient.invalidateQueries({ queryKey: fileQueryKey(payload.ownerId, payload.folderId), exact: true });
        }).then(unlisten => { if (closed) unlisten(); else stop = unlisten; });
        return () => { closed = true; stop?.(); };
    }, [accountId, queryClient]);

    const { settings, updateSetting, updateSettings, isLoaded: settingsLoaded, hasStoredSettings } = useSettings();
    const layout = desktopLayout(settings.layoutV1);
    const railMode = sidebarMode(settings);
    const [homeOwner,setHomeOwner] = useState<string | null>(null);
    const [destinationRequest,setDestinationRequest] = useState<{ owner: string; current: () => boolean; source: UploadSource } | null>(null);
    const startedFor = useRef<string | null>(null);
    // Resolve the initial destination before the listing observer starts a Recents read.
    const home = !!accountId && (homeOwner === accountId ||
        (hasStoredSettings && settingsLoaded && startedFor.current !== accountId && layout.startup === 'home'));
    useLayoutEffect(() => {
        if (!hasStoredSettings || !settingsLoaded || startedFor.current === accountId) return;
        startedFor.current = accountId;
        setHomeOwner(layout.startup === 'home' ? accountId : null);
    },[accountId,settingsLoaded,hasStoredSettings,layout.startup]);
    const changeRail = (mode: SidebarMode) => {
        if (!hasStoredSettings || !canEditLayout(settings.layoutV1)) {
            toast.error(t('common.operation_failed'));
            return;
        }
        if (document.getElementById('drive-sidebar')?.contains(document.activeElement)) {
            document.querySelector<HTMLButtonElement>('.drive-divider')?.focus({ preventScroll:true });
        }
        updateSettings(layoutEdit(settings, mode));
    };
    const driveGuideByAccountRef = useRef(settings.driveGuideByAccount);
    driveGuideByAccountRef.current = settings.driveGuideByAccount;
    const accountIdRef = useRef(accountId);
    accountIdRef.current = accountId;
    const updateDriveGuide = useCallback((ownerId: string, update: (progress: DriveGuideAccountProgress) => DriveGuideAccountProgress) => {
        // A fallback map from an unread store must never replace other accounts' progress on Retry.
        if (!hasStoredSettings || accountIdRef.current !== ownerId) return;
        const previous = driveGuideByAccountRef.current ?? {};
        const progress = previous[ownerId] ?? newDriveGuideProgress();
        const next = { ...previous, [ownerId]: update(progress) };
        driveGuideByAccountRef.current = next;
        updateSetting('driveGuideByAccount', next);
    }, [hasStoredSettings, updateSetting]);
    const guideProgress = accountId ? driveGuideProgressFor(settings, accountId) : undefined;
    const showFirstFileGuide = Boolean(guideProgress && !guideProgress.dismissed);
    const captureMutationScope = useActionScope(accountId);
    const { status: supporterStatus } = useSupporter();

    useEffect(() => {
        if (sessionStorage.getItem('telegram-drive-recovered-session') !== 'true') return;
        sessionStorage.removeItem('telegram-drive-recovered-session');
        const timer = window.setTimeout(() => {
            toast.success('We recovered your session — transfers are still queued.');
        }, 500);
        return () => window.clearTimeout(timer);
    }, []);
    const viewMode = settings.viewMode;
    const setViewMode = (mode: 'grid' | 'list') => updateSetting('viewMode', mode);

    const [previewFile, setPreviewFile] = useState<TelegramFile | null>(null);
    const [selection, setSelectedIds] = useState<number[]>([]);
    const [moveRequest, setMoveRequest] = useState<{ ownerId: string; files: TelegramFile[]; bulk?: boolean } | null>(null);
    const showMoveModal = moveRequest?.ownerId === accountId;
    const [showSettings, setShowSettings] = useState(false);
    const [requestedSettings, setRequestedSettings] = useState<SettingsTab>();
    const settingsModuleRequested = useRef(false);
    if (showSettings) settingsModuleRequested.current = true;
    const [settingsTarget,setSettingsTarget] = useState<string>();
    const [commandScope,setCommandScope] = useState<string | null>(null);
    const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTab>('general');
    const [focusSupporter, setFocusSupporter] = useState(false);
    const [transferCenterOpenRequest, setTransferCenterOpenRequest] = useState(0);
    const [showShortcuts, setShowShortcuts] = useState(false);
    const [showHelp, setShowHelp] = useState(false);
    const [pendingGuideAction, setPendingGuideAction] = useState<{ ownerId: string; file: DriveGuideFileRef; action: 'open' } | null>(null);
    const [guideActionBusy, setGuideActionBusy] = useState(false);
    const [supporterOfferTrigger, setSupporterOfferTrigger] = useState<SupporterPromptTrigger | null>(null);
    const [creatingFor, setCreatingFor] = useState<string | null>(null);
    const requestNewFolder = () => setCreatingFor(accountId);
    const [activeSmartView, setActiveSmartView] = useState<SmartView | null>('recents');
    const [linksOwner, setLinksOwner] = useState<string | null>(null);
    const savedMessages = !!accountId && activeFolderId === null && activeSmartView === null;
    const viewingLinks = !home && savedMessages && linksOwner === accountId;
    const listingHidden = home || viewingLinks;
    const [linkToolbar, setLinkToolbar] = useState<HTMLDivElement | null>(null);
    const [linkView, setLinkView] = useState<'list' | 'grid'>('list');
    const [searchTerm, setSearchTerm] = useState("");
    const [searchFilters, setSearchFilters] = useState<FileSearchFilters>(DEFAULT_SEARCH_FILTERS);
    const restoringSearch = returnPoint?.returning && !returnPoint.workspace && returnPoint.owner === accountId &&
        returnPoint.access === accessRevision && returnPoint.term === searchTerm && returnPoint.filters === searchFilters;
    const search = useGlobalFileSearch(searchTerm, searchFilters, accountId, restoringSearch ? returnPoint.index : undefined, listingHidden);
    const searchResults = search.results;
    const updateSearchResult = search.updateResult;
    const [folderSyncProgress, setFolderSyncProgress] = useState({ active: false, count: 0 });
    const fileLoadSequenceRef = useRef(0);
    const fileLoadScope = JSON.stringify([accountId, activeSmartView, activeFolderId]);
    const fileLoadScopeRef = useRef({ key: fileLoadScope, generation: 0 });
    if (fileLoadScopeRef.current.key !== fileLoadScope) {
        fileLoadScopeRef.current = { key: fileLoadScope, generation: fileLoadScopeRef.current.generation + 1 };
    }
    useEffect(() => {
        setFolderSyncProgress({ active: false, count: 0 });
        return () => { fileLoadSequenceRef.current++; };
    }, [fileLoadScope]);
    useEffect(() => {
        if (!accountId || activeSmartView || listingHidden) return;
        let disposed = false;
        const touch = () => {
            void invoke<boolean>('cmd_touch_file_inventory', { ownerId: accountId, folderId: activeFolderId }).then(present => {
                if (!present && !disposed) void invalidateFolderFileQueries(queryClient, activeFolderId, accountId);
            }).catch(() => {});
        };
        touch();
        const timer = window.setInterval(touch, 60_000);
        return () => { disposed = true; window.clearInterval(timer); };
    }, [accountId, activeFolderId, activeSmartView, queryClient, listingHidden]);
    useEffect(() => {
        let disposed = false;
        let revision = 0;
        const refreshAccess = () => {
            if (disposed) return;
            const request = ++revision;
            clearImageMemoryCaches();
            setAccessRevision(value => value + 1);
            setNotificationsOpen(false);
            setReturnPoint(null); setFocusFile(undefined);
            setDestinationRequest(null);
            setShowRemoteUpload(false);
            setInitialPack(undefined);
            setWorkspaceKeys(null);
            setGuideActionBusy(false);
            fileLoadScopeRef.current.generation++;
            fileLoadSequenceRef.current++;
            const keepPlain = (file: TelegramFile | null) => file?.encryption_state === 'encrypted_unlocked' ? null : file;
            setPreviewFile(keepPlain);
            setPlayingFile(keepPlain);
            setPdfFile(keepPlain);
            setArchiveViewFile(keepPlain);
            setPreviewContextFiles(files => files.some(file => !keepPlain(file)) ? [] : files);
            setInternalDrag(null);
            setRenameRequest(request => request && renameKind(request.file) === 'alias' ? null : request);
            setMoveRequest(null);
            setFolderSyncProgress({ active: false, count: 0 });
            void queryClient.cancelQueries({ queryKey: ['files'] }).then(() => {
                if (disposed || revision !== request) return;
                queryClient.setQueriesData<TelegramFile[]>({ queryKey: ['files'] }, files =>
                    files?.filter(file => file.encryption_state !== 'encrypted_unlocked'));
                void queryClient.invalidateQueries({ queryKey: ['files'] });
            });
        };
        // Import can replace an already unlocked vault. The boolean alone cannot detect that.
        const listeners = ['vault-locked', 'vault-unlocked'].map(event => listen(event, refreshAccess));
        return () => {
            disposed = true;
            listeners.forEach(listener => void listener.then(stop => stop()));
        };
    }, [accountId, queryClient]);
    const [cardScale, setCardScale] = useState(1.0);
    const [restoredSort, setRestoredSort] = useState<{field: SortField; direction: SortDirection}>();
    const sortField: SortField = restoredSort?.field ?? settings.fileSortField;
    const sortDirection: SortDirection = restoredSort?.direction ?? settings.fileSortDirection;
    const [internalDrag, setInternalDrag] = useState<{ ownerId: string; fileIds: number[]; files: TelegramFile[]; label: string; isCurrent: () => boolean } | null>(null);
    const [sortingSidebar, setSortingSidebar] = useState(false);
    const dragSensors = useSensors(
        useSensor(PointerSensor, { activationConstraint: { distance: 8 } }),
        useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
    );

    const handleSortChange = (field: SortField) => {
        setRestoredSort(undefined);
        if (field === sortField) {
            updateSettings({
                fileSortField: field,
                fileSortDirection: sortDirection === 'asc' ? 'desc' : 'asc',
            });
            return;
        }
        updateSettings({ fileSortField: field, fileSortDirection: 'asc' });
    };
    const [showRemoteUpload, setShowRemoteUpload] = useState(false);
    const [playingFile, setPlayingFile] = useState<TelegramFile | null>(null);
    const [localPreview, setLocalPreview] = useState<{ key: string; path: string } | null>(null);
    const [pdfFile, setPdfFile] = useState<TelegramFile | null>(null);
    const [archiveViewFile, setArchiveViewFile] = useState<TelegramFile | null>(null);
    const {
        shareFile, shareOwnerId, setShareFile, bulkShareLinks, bulkShareLoading, bulkShareCopied,
        setBulkShareLinks, createBulkShares, handleCopyBulkLink, handleNativeShareBulkLink,
    } = useFileSharing(accountId, activeFolderId);
    const [previewContextFiles, setPreviewContextFiles] = useState<TelegramFile[]>([]);
    const [previewContextIndex, setPreviewContextIndex] = useState(-1);
    const [renameFolder, setRenameFolder] = useState<{ id: number; name: string } | null>(null);
    const [renameRequest, setRenameRequest] = useState<{ ownerId: string; file: TelegramFile } | null>(null);
    const renameFileTarget = renameRequest?.ownerId === accountId ? renameRequest.file : null;
    const moveFileTarget = showMoveModal && moveRequest?.files.length === 1 ? moveRequest.files[0] : null;
    useLayoutEffect(() => {
        setInitialPack(undefined);
        setWorkspaceKeys(null);
        setNotificationsOpen(false);
        setSortingSidebar(false);
        setRequestedSettings(undefined);
        setRestoredSort(undefined);
        setReturnPoint(null); setFocusFile(undefined);
        setDestinationRequest(null);
        setShowRemoteUpload(false);
        setGuideActionBusy(false);
    }, [accountId]);
    useEffect(() => { setCreatingFor(null); setSelectedIds([]); setMoveRequest(null); setRenameRequest(null); setInternalDrag(null); }, [accountId]);

    const openExternalSettings = useCallback((tab: SettingsTab) => {
        // Desktop navigation can arrive while the shell is handling a shortcut or a drop.
        setCommandScope(null);
        setNotificationsOpen(false);
        setShowHelp(false);
        setShowShortcuts(false);
        setDestinationRequest(null);
        setRequestedSettings(tab);
    }, []);

    useEffect(() => {
        if (!requestedSettings || showRemoteUpload) return;
        // Let a draft or confirmation keep its keyboard focus until the user closes it.
        const open = () => {
            if (!showSettings && document.querySelector('[aria-modal="true"]')) return false;
            setSettingsTarget(undefined);
            setSettingsInitialTab(requestedSettings);
            setRequestedSettings(undefined);
            setShowSettings(true);
            return true;
        };
        if (open()) return;
        const observer = new MutationObserver(() => { if (open()) observer.disconnect(); });
        observer.observe(document.body, { childList: true, subtree: true });
        return () => observer.disconnect();
    }, [requestedSettings, showRemoteUpload, showSettings]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | undefined;
        let unlistenBackgroundHint: (() => void) | undefined;
        const initializeBridge = async () => {
            const [disposeNavigation, disposeBackgroundHint] = await Promise.all([
                listen<DesktopNavigationRequest>('desktop-navigation-request', ({ payload }) => {
                    if (payload.target === 'transfers') {
                        setTransferCenterOpenRequest(value => value + 1);
                    } else if (payload.target === 'settings') {
                        openExternalSettings('general');
                    }
                }),
                listen('desktop-background-hint', () => {
                    toast.info(t('settings.desktop_background_hint'));
                }),
            ]);
            if (cancelled) {
                disposeNavigation();
                disposeBackgroundHint();
                return;
            }
            unlisten = disposeNavigation;
            unlistenBackgroundHint = disposeBackgroundHint;
            await markDesktopFrontendReady();
        };
        void initializeBridge().catch(() => {
            // Browser previews do not expose the desktop event or command bridge.
        });
        return () => {
            cancelled = true;
            unlisten?.();
            unlistenBackgroundHint?.();
            void markDesktopFrontendUnready().catch(() => {});
        };
    }, [t, openExternalSettings]);

    useEffect(() => {
        const openSettings = (event: Event) => {
            const tab = (event as CustomEvent<{ tab?: SettingsTab }>).detail?.tab ?? 'general';
            openExternalSettings(tab);
        };
        window.addEventListener('telegram-drive-open-settings', openSettings);
        return () => window.removeEventListener('telegram-drive-open-settings', openSettings);
    }, [openExternalSettings]);

    const listingKey = fileQueryKey(accountId, activeFolderId, activeSmartView ?? 'folder');
    const storageView = activeSmartView === 'large' || activeSmartView === 'old' || activeSmartView === 'duplicates';
    const { data: allFiles = [], isLoading, isFetching, error, refetch } = useQuery({
        queryKey: listingKey,
        queryFn: async ({ signal }) => {
            if (!accountId) throw new Error('ACCOUNT_REQUIRED');
            const requestSequence = ++fileLoadSequenceRef.current;
            const generation = fileLoadScopeRef.current.generation;
            const isCurrent = () => !signal.aborted
                && fileLoadScopeRef.current.generation === generation
                && fileLoadSequenceRef.current === requestSequence;
            const check = () => { if (!isCurrent()) throw new DOMException('File refresh was cancelled', 'AbortError'); };
            if (activeSmartView) {
                let localFiles: TelegramFile[];
                if (activeSmartView === 'offline') {
                    localFiles = await invoke<TelegramFile[]>('cmd_get_offline_files', { ownerId: accountId, limit: 250 });
                } else if (storageView) {
                    const insight = await invoke<StorageInsightResult>('cmd_get_storage_insight', {
                        view: activeSmartView,
                        ownerId: accountId,
                        largeThresholdBytes: 100 * 1024 * 1024,
                        oldFileDays: 365,
                    });
                    check();
                    const query = queryClient.getQueryCache().find({ queryKey: listingKey, exact: true })!;
                    if (insight.complete) partialInsights.delete(query);
                    else partialInsights.set(query, insight.scanned_count);
                    localFiles = insight.files;
                } else {
                    localFiles = await invoke<TelegramFile[]>('cmd_get_file_activity', { ownerId: accountId, view: activeSmartView, limit: 250 });
                }
                check();
                return localFiles.map((file) => ({ ...file, sizeStr: formatBytes(file.size), type: 'file' as const }));
            }
            const queryKey = fileQueryKey(accountId, activeFolderId);
            return refreshFolderFiles({
                query: queryClient.getQueryCache().find({ queryKey, exact: true })!,
                ownerId: accountId,
                folderId: activeFolderId,
                requestId: `desktop-${crypto.randomUUID()}`,
                signal,
                isCurrent,
                cachedFiles: queryClient.getQueryData<TelegramFile[]>(queryKey),
                onFiles: files => queryClient.setQueryData(queryKey, files),
                onProgress: setFolderSyncProgress,
            });
        },
        enabled: !!store && !!accountId && settingsLoaded && !listingHidden,
        // All smart views read this account's local index or preview cache.
        networkMode: activeSmartView ? 'always' : 'online',
        staleTime: 5 * 60_000,
        refetchOnWindowFocus: false,
        refetchOnReconnect: false,
    });

    useEffect(() => {
        if (!listingHidden || !accountId || activeSmartView) return;
        const key = fileQueryKey(accountId, activeFolderId);
        if (!queryClient.isFetching({ queryKey: key, exact: true })) return;
        // Disabling a query stops new reads, but an existing inventory build
        // can still be waiting to retry. Abort just that folder and revalidate
        // on return without promoting any partial chunks to a complete result.
        fileLoadSequenceRef.current++;
        void queryClient.cancelQueries({ queryKey: key, exact: true });
        void queryClient.invalidateQueries({ queryKey: key, exact: true, refetchType: 'none' });
        setFolderSyncProgress({ active: false, count: 0 });
    }, [accountId, activeFolderId, activeSmartView, listingHidden, queryClient]);

    const filteringFiles = searchTerm.trim().length > 0 || hasActiveFileFilters(searchFilters);
    const displayedFiles = useMemo(() => {
        if (searchFilters.scope === 'all') return searchResults;
        if (error) return [];
        return filterAndRankFiles(allFiles, searchTerm, searchFilters);
    }, [allFiles, searchResults, searchTerm, searchFilters, error]);
    // An empty cache can arrive while the folder request is still in flight.
    // Keep the header and the explorer on the same loading state.
    const filesLoading = displayedFiles.length === 0 && (search.enabled
        ? search.busy
        : !error && (isFetching || folderSyncProgress.active));
    const filesFailed = search.enabled ? search.error : !!error;
    const isCrossFolderView = activeSmartView !== null
        || searchFilters.scope === 'all';
    const listingQuery = queryClient.getQueryCache().find({ queryKey: listingKey, exact: true });
    const partial = !search.enabled && !activeSmartView && !error && isPartialListing(listingQuery);
    const insightCount = !search.enabled && storageView && !error && listingQuery ? partialInsights.get(listingQuery) : undefined;
    const [slowListing, setSlowListing] = useState(false);
    useEffect(() => {
        setSlowListing(false);
        if (!filesLoading || search.enabled || activeSmartView) return;
        const timer = window.setTimeout(() => setSlowListing(true), 10_000);
        return () => window.clearTimeout(timer);
    }, [filesLoading, search.enabled, fileLoadScope]);
    const listingPanel = useRef<HTMLDivElement>(null);
    const retryListing = async () => {
        if (isFetching) return;
        const revision = fileLoadScopeRef.current.generation;
        const result = await refetch({ cancelRefetch: false });
        if (result.isSuccess && fileLoadScopeRef.current.generation === revision) {
            requestAnimationFrame(() => {
                if (fileLoadScopeRef.current.generation === revision) listingPanel.current?.focus({ preventScroll: true });
            });
        }
    };

    const anchorId = useRef<number | null>(null);
    const eligibleIds = useMemo(() => new Set(isCrossFolderView ? [] : displayedFiles.map(file => file.id)), [displayedFiles, isCrossFolderView]);
    const selectedIds = useMemo(() => selection.every(id => eligibleIds.has(id))
        ? selection : selection.filter(id => eligibleIds.has(id)), [selection, eligibleIds]);
    useLayoutEffect(() => {
        if (anchorId.current !== null && !eligibleIds.has(anchorId.current)) anchorId.current = null;
        if (selection.length !== selectedIds.length) setSelectedIds(selectedIds);
    }, [eligibleIds, selectedIds, selection]);

    const suspended = !!returnPoint?.workspace && workspaceKeys !== null;
    const workspaceOpen = workspaceKeys !== null && !suspended;
    const showInFolder = (file:TelegramFile) => {
        if (!accountId || accountIdRef.current !== accountId || file.folder_id === undefined ||
            (file.folder_id !== null && !folders.some(folder => folder.id === file.folder_id))) {
            toast.error(t('v5.missingSource'));
            return;
        }
        const key = workspaceFileKey(file);
        if (search.enabled || workspaceOpen || activeSmartView || filteringFiles) {
            setReturnPoint({owner:accountId, access:accessRevision, view:activeSmartView,folder:activeFolderId,
                term:searchTerm,filters:searchFilters,sort:{field:sortField,direction:sortDirection},depth:search.results.length,index:search.indexId,key,workspace:workspaceOpen,
                offset:listingPanel.current?.querySelector('[data-testid="file-explorer"]')?.scrollTop ?? 0, returning:false});
        }
        setHomeOwner(null); setLinksOwner(null); setSearchTerm(''); setSearchFilters(DEFAULT_SEARCH_FILTERS);
        setActiveSmartView(null);
        setActiveFolderId(file.folder_id);
        setRestoredSort(undefined);
        setFocusFile({key});
    };
    const backToResults = () => {
        if (!returnPoint || returnPoint.owner!==accountId || returnPoint.access!==accessRevision) return;
        setFocusFile(undefined);
        setRestoredSort(returnPoint.sort);
        setSearchTerm(returnPoint.term);
        setSearchFilters(returnPoint.filters);
        setActiveSmartView(returnPoint.view);
        setActiveFolderId(returnPoint.folder);
        setReturnPoint({...returnPoint,returning:true});
    };
    useEffect(() => {
        if (!returnPoint?.returning || returnPoint.owner!==accountId || returnPoint.access!==accessRevision) return;
        if (returnPoint.workspace) {setReturnPoint(null);return;}
        if (search.enabled ? search.busy || search.error : isFetching || error) return;
        const changed = search.enabled && returnPoint.index !== search.indexId;
        if (!changed && search.enabled && search.more && search.results.length < returnPoint.depth) {
            search.request();
            return;
        }
        if (changed) toast.info(t('v5.indexChanged'));
        const existing = displayedFiles.find(file=>workspaceFileKey(file)===returnPoint.key);
        const match = existing ?? displayedFiles[0];
        if (match) setFocusFile({key:workspaceFileKey(match),offset:existing && !changed ? returnPoint.offset : 0});
        else listingPanel.current?.focus();
        setReturnPoint(null);
    },[returnPoint,accountId,accessRevision,search,isFetching,error,displayedFiles,t]);
    const abandonResults = () => {
        setRestoredSort(undefined);
        if (suspended) {setWorkspaceKeys(null);setGuideActionBusy(false);}
        setReturnPoint(null);setFocusFile(undefined);
    };
    const handleManualSync = useCallback(async () => {
        await handleSyncFolders();
        if (activeSmartView === null) {
            await queryClient.invalidateQueries({
                queryKey: fileQueryKey(accountId, activeFolderId),
                exact: true,
            });
        }
    }, [accountId, activeFolderId, activeSmartView, handleSyncFolders, queryClient]);

    const { data: bandwidth, isError: accountingUnavailable } = useQuery({
        queryKey: ['bandwidth'],
        queryFn: () => invoke<BandwidthStats>('cmd_get_bandwidth'),
        retry: false,
        refetchInterval: 5000,
        enabled: !!store
    });


    const { uploadQueue, uploadTo, handleManualUpload, handleFolderUpload, handleDropUpload, handleUrlUpload, clearFinished: clearUploads, cancelAll: cancelUploads, pauseAll: pauseUploads, resumeAll: resumeUploads, cancelItem: cancelUploadItem, retryItem: retryUploadItem, retryFailed: retryFailedUploads, retryingFailed: retryingFailedUploads } = useFileUpload(activeFolderId, store, undefined, undefined, accountId ?? undefined);
    const { downloadQueue, queueDownload, queueBulkDownload, clearFinished: clearDownloads, cancelAll: cancelDownloads, pauseAll: pauseDownloads, resumeAll: resumeDownloads, cancelItem: cancelDownloadItem, retryItem: retryDownloadItem } = useFileDownload(store, undefined, undefined, accountId ?? undefined);

    // Keep the user's sort and expanded state across empty queues. Native
    // navigation can also request the panel before any transfers arrive.
    const transferCenterRequested = useRef(false);
    if (transferCenterOpenRequest || uploadQueue.length || downloadQueue.length) transferCenterRequested.current = true;

    useEffect(() => {
        if (!hasStoredSettings || !settingsLoaded || !accountId || driveGuideProgressFor(settings, accountId)) return;
        // Before 4.3, driveTourSeen recorded a completed onboarding tour.
        // Preserve those returning profiles without introducing a blocking guide.
        updateDriveGuide(accountId, progress => settings.driveTourSeen ? { ...progress, dismissed: true } : progress);
    }, [settingsLoaded, hasStoredSettings, accountId, settings.driveTourSeen, settings.driveGuideByAccount, updateDriveGuide]);

    useEffect(() => {
        if (!accountId || !guideProgress || guideProgress.uploadedFile) return;
        const upload = uploadQueue
            .filter(item => item.ownerId === accountId && item.status === 'success' && item.origin !== 'folder_sync'
                && Number.isSafeInteger(item.messageId) && (item.messageId ?? 0) > 0 && (item.createdAt ?? 0) >= guideProgress.startedAt)
            .sort((left, right) => (right.createdAt ?? 0) - (left.createdAt ?? 0))[0];
        if (!upload || upload.messageId === undefined) return;
        const file = { folderId: upload.folderId ?? null, messageId: upload.messageId };
        updateDriveGuide(accountId, progress => progress.uploadedFile ? progress : { ...progress, uploadedFile: file });
    }, [accountId, guideProgress?.startedAt, guideProgress?.uploadedFile?.messageId, uploadQueue, updateDriveGuide]);

    useEffect(() => {
        if (!accountId || !guideProgress?.uploadedFile || guideProgress.downloaded) return;
        const downloaded = downloadQueue.some(item => item.ownerId === accountId && item.status === 'success'
            && (item.createdAt ?? 0) >= guideProgress.startedAt
            && sameDriveGuideFile(guideProgress.uploadedFile, { folderId: item.folderId ?? null, messageId: item.messageId }));
        if (downloaded) updateDriveGuide(accountId, progress => progress.downloaded ? progress : { ...progress, downloaded: true });
    }, [accountId, guideProgress?.startedAt, guideProgress?.uploadedFile?.messageId, guideProgress?.downloaded, downloadQueue, updateDriveGuide]);

    useEffect(() => {
        if (!accountId || !guideProgress?.uploadedFile || !guideProgress.downloaded || guideProgress.opened) return;
        const openedFile = previewFile ?? playingFile ?? pdfFile ?? archiveViewFile;
        if (!openedFile) return;
        const opened = { folderId: sourceFolder(openedFile, activeFolderId), messageId: openedFile.id };
        if (sameDriveGuideFile(guideProgress.uploadedFile, opened)) {
            updateDriveGuide(accountId, progress => progress.opened ? progress : { ...progress, opened: true });
            if (guideActionBusy) setGuideActionBusy(false);
        }
    }, [accountId, activeFolderId, guideProgress?.uploadedFile?.messageId, guideProgress?.downloaded, guideProgress?.opened,
        previewFile, playingFile, pdfFile, archiveViewFile, guideActionBusy, updateDriveGuide]);

    const showSupporterOffer = useSupporterPrompt(
        Boolean(!accountId || isLoading || isSyncing || previewFile || playingFile || pdfFile || archiveViewFile
            || localPreview || showSettings || showMoveModal || shareFile || showRemoteUpload || showHelp
            || showShortcuts || showFirstFileGuide || renameFolder || renameFileTarget || bulkShareLinks || bulkShareLoading
            || internalDrag || selectedIds.length || workspaceOpen || searchTerm
            || uploadQueue.some(item => ['pending', 'cooldown', 'uploading', 'downloading', 'encrypting', 'verifying'].includes(item.status))
            || downloadQueue.some(item => ['pending', 'cooldown', 'downloading', 'decrypting', 'verifying'].includes(item.status))),
        setSupporterOfferTrigger,
    );

    const {
        handleDelete, handleBulkDelete, handleBulkDownload,
        handleMoveFiles, handleRenameFile: renameOwnedFile, handleDownloadFolder

    } = useFileOperations(activeFolderId, selectedIds, setSelectedIds, displayedFiles, queueBulkDownload, accountId);

    const selectedIdSet = useMemo(() => new Set(selectedIds), [selectedIds]);
    const handleBulkShare = useCallback(() => createBulkShares(
        displayedFiles.filter(file => selectedIdSet.has(file.id) && file.type !== 'folder'),
        () => setSelectedIds([]),
    ), [createBulkShares, displayedFiles, selectedIdSet]);

    const handleSelectAll = useCallback(() => {
        if (isCrossFolderView) {
            toast.info('Open a folder to select multiple files safely.');
            return;
        }
        setSelectedIds(displayedFiles.map(f => f.id));
    }, [displayedFiles, isCrossFolderView]);

    const handleKeyboardDelete = useCallback(() => {
        if (selectedIds.length > 0) {
            handleBulkDelete();
        }
    }, [selectedIds, handleBulkDelete]);

    const handleEscape = useCallback(() => {
        anchorId.current = null;
        setSelectedIds([]);
        setSearchTerm("");
        setPreviewFile(null);
        setPlayingFile(null);
        setPdfFile(null);
        setArchiveViewFile(null);
    }, []);

    const handleFocusSearch = useCallback(() => {
        const searchInput = document.querySelector('input[data-file-search]') as HTMLInputElement;
        if (searchInput) {
            searchInput.focus();
            searchInput.select();
        }
    }, []);

    const handleEnter = useCallback(() => {
        if (selectedIds.length === 1) {
            const selected = displayedFiles.find(f => f.id === selectedIds[0]);
            if (selected) {
                if (selected.type === 'folder') {
                    setActiveFolderId(selected.id);
                } else {
                    handlePreview(selected, displayedFiles);
                }
            }
        }
    }, [selectedIds, displayedFiles, setActiveFolderId]);


    useLayoutEffect(() => {
        anchorId.current = null;
        setLinksOwner(null);
        setSelectedIds([]);
        setMoveRequest(null);
        if (!returnPoint?.returning) setSearchTerm("");
        setPreviewFile(null);
        setPlayingFile(null);
        setPdfFile(null);
        setPreviewContextFiles([]);
        setPreviewContextIndex(-1);
        setArchiveViewFile(null);
    }, [accountId, activeFolderId, activeSmartView]);




    const clearSelection = useCallback(() => {
        anchorId.current = null;
        setSelectedIds([]);
    }, []);

    const handleFileClick = (e: React.MouseEvent, file: TelegramFile, orderedFiles: TelegramFile[] = []) => {
        e.stopPropagation();
        const filesSource = orderedFiles.length > 0 ? orderedFiles : displayedFiles;
        if (isCrossFolderView) {
            clearSelection();
            if (file.type === 'folder') {
                setActiveSmartView(null);
                setActiveFolderId(file.id);
            } else {
                handlePreview(file, filesSource);
            }
            return;
        }

        const id = file.id;
        const currentIndex = filesSource.findIndex(candidate => sameFile(candidate, file));

        const anchor = e.shiftKey ? filesSource.findIndex(item => item.id === anchorId.current) : -1;
        if (anchor >= 0 && currentIndex >= 0) {
            // Shift+Click: range select from last clicked to current
            const start = Math.min(anchor, currentIndex);
            const end = Math.max(anchor, currentIndex);
            const rangeIds = filesSource.slice(start, end + 1).map(f => f.id);
            setSelectedIds(rangeIds);
        } else if (e.metaKey || e.ctrlKey) {
            // Ctrl/Cmd+Click: toggle individual file
            anchorId.current = id;
            setSelectedIds(ids => ids.includes(id) ? ids.filter(i => i !== id) : [...ids, id]);
        } else {
            // Plain click: select single file
            anchorId.current = id;
            setSelectedIds([id]);
        }
    }

    const handleToggleSelection = useCallback((id: number) => {
        anchorId.current = id;
        setSelectedIds(ids => ids.includes(id) ? ids.filter(i => i !== id) : [...ids, id]);
    }, []);

    const handleFileMove = useCallback((file: TelegramFile) => {
        if (!accountId || !captureMutationScope()()) return;
        setMoveRequest({ ownerId: accountId, files: [{ ...file, folder_id: sourceFolder(file, activeFolderId) }] });
    }, [accountId, activeFolderId, captureMutationScope]);

    const handleOpenBulkMove = useCallback(() => {
        if (!accountId || !captureMutationScope()()) return;
        const files = displayedFiles.filter(file => selectedIdSet.has(file.id))
            .map(file => ({ ...file, folder_id: sourceFolder(file, activeFolderId) }));
        if (files.length && files.length === selectedIds.length) setMoveRequest({ ownerId: accountId, files, bulk: true });
    }, [accountId, activeFolderId, captureMutationScope, displayedFiles, selectedIdSet, selectedIds.length]);

    const handleRename = useCallback((file: TelegramFile) => {
        if (!accountId || !captureMutationScope()()) return;
        if (!renameKind(file)) return;
        setRenameRequest({ ownerId: accountId, file: { ...file, folder_id: sourceFolder(file, activeFolderId) } });
    }, [accountId, activeFolderId, captureMutationScope]);

    const handleRenameSubmit = useCallback(async (newName: string) => {
        if (!renameRequest || renameRequest.ownerId !== accountId || !captureMutationScope()()) return;
        if (!await renameOwnedFile(renameRequest.file, newName)) throw new Error('ACCOUNT_CHANGED');
    }, [accountId, captureMutationScope, renameOwnedFile, renameRequest]);

    const handleKeyboardDownload = useCallback(() => {
        if (selectedIds.length > 0) {
            handleBulkDownload();
        }
    }, [selectedIds, handleBulkDownload]);

    const handleKeyboardShare = useCallback(() => {
        if (selectedIds.length > 0) {
            handleBulkShare();
        }
    }, [selectedIds, handleBulkShare]);

    const handleKeyboardRename = useCallback(() => {
        if (selectedIds.length === 1) {
            const selected = displayedFiles.find(f => f.id === selectedIds[0]);
            if (selected && selected.type !== 'folder') {
                handleRename(selected);
            }
        }
    }, [selectedIds, displayedFiles, handleRename]);

    // Smart views keep the previous folder for navigation. Its channel name
    // is hidden here, so never implicitly publish to a public or missing target.
    const activeFolder = folders.find(folder => folder.id === activeFolderId);
    const requireDestination = home || (activeFolderId !== null &&
        (!activeFolder || (activeSmartView !== null && Boolean(activeFolder.is_public || activeFolder.username))));
    const askDestination = (source: UploadSource = { kind: 'files' }) => {
        if (!accountId || destinationRequest || showRemoteUpload) return;
        const owns = captureMutationScope();
        const revision = fileLoadScopeRef.current.generation;
        setDestinationRequest({ owner: accountId, source, current: () => owns() && revision === fileLoadScopeRef.current.generation });
    };
    const startUpload = requireDestination ? () => askDestination() : handleManualUpload;
    const startFolderUpload = () => requireDestination ? askDestination({ kind: 'folder' }) : handleFolderUpload();
    const actionFile = !home && !viewingLinks && selectedIds.length===1 ? displayedFiles.find(file => file.id === selectedIds[0]) : undefined;
    const commandKey = JSON.stringify([fileLoadScope, fileLoadScopeRef.current.generation, accessRevision, home, viewingLinks,
        actionFile?.id, actionFile?.encryption_state, actionFile?.encryption?.state]);
    const showCommands = commandScope !== null && commandScope === commandKey;
    useLayoutEffect(() => { if (commandScope !== null && !showCommands) setCommandScope(null); },[showCommands,commandScope]);
    const openCommands = () => setCommandScope(commandKey);
    const shellKeys = !showCommands && !destinationRequest && !notificationsOpen && !previewFile && !playingFile && !pdfFile && !archiveViewFile && !showMoveModal &&
        !showSettings && !showShortcuts && !showHelp && !supporterOfferTrigger && !workspaceOpen &&
        !showRemoteUpload && !shareFile && !bulkShareLinks && !internalDrag && !sortingSidebar && !renameRequest && !renameFolder &&
        !creatingFor && settings.driveTourSeen && !showFirstFileGuide;
    useKeyboardShortcuts({
        onCommands: shellKeys ? openCommands : undefined,
        onCycleSidebar: shellKeys ? () => changeRail(railMode === 'expanded' ? 'compact' : railMode === 'compact' ? 'hidden' : 'expanded') : undefined,
        onSelectAll: handleSelectAll,
        onDelete: handleKeyboardDelete,
        onEscape: handleEscape,
        onSearch: handleFocusSearch,
        onEnter: handleEnter,
        onDownload: handleKeyboardDownload,
        onShare: handleKeyboardShare,
        onRename: handleKeyboardRename,
        onShowShortcuts: () => setShowShortcuts(true),
        enabled: shellKeys && !viewingLinks,
        navigationOnly: home,
    });

    const handlePreview = (file: TelegramFile, orderedFiles?: TelegramFile[], localPath?: string) => {
        setLocalPreview(localPath ? { key: previewFileKey(file), path: localPath } : null);
        if (localPath && !isPlaybackFile(file) && !isPdfFile(file.name) && fileTypeFacet(file) !== 'image') {
            setPlayingFile(null); setPreviewFile(null); setPdfFile(null); setArchiveViewFile(null);
            void invoke('cmd_open_file_externally', { path: localPath }).catch(() => toast.error(t('workspace.preview_failed')));
            return;
        }
        const sourceFolderId = sourceFolder(file, activeFolderId);
        const openedOwner = accountId;
        const openedGeneration = fileLoadScopeRef.current.generation;
        if (openedOwner) void invoke('cmd_record_file_opened', {
            ownerId: openedOwner,
            folderId: sourceFolderId,
            messageId: file.id,
            fileName: file.name,
            fileSize: file.size,
            mimeType: file.mime_type ?? null,
            fileExt: file.file_ext ?? null,
            createdAt: file.created_at ?? null,
            encryptionState: file.encryption_state ?? 'plain',
        }).then(() => {
            if (fileLoadScopeRef.current.generation === openedGeneration) return queryClient.invalidateQueries({
                queryKey: ['files', 'recents'], predicate: query => query.queryKey[query.queryKey.length - 1] === openedOwner,
            });
        }).catch(() => {});
        const contextFiles = (localPath ? [file] : orderedFiles || displayedFiles).filter((f) => f.type !== 'folder');
        const contextIndex = contextFiles.findIndex((candidate) => sameFile(candidate, file));

        setPreviewContextFiles(contextFiles);
        setPreviewContextIndex(contextIndex);

        const isPdf = isPdfFile(file.name);
        const isMedia = !isPdf && isPlaybackFile(file);
        const isArchive = isArchiveFile(file.name);

        if (isArchive) {
            setArchiveViewFile(file);
            setPreviewFile(null);
            setPlayingFile(null);
            setPdfFile(null);
        } else if (isMedia) {
            setPlayingFile(file);
            setPreviewFile(null);
            setPdfFile(null);
            setArchiveViewFile(null);
        } else if (isPdf) {
            setPdfFile(file);
            setPreviewFile(null);
            setPlayingFile(null);
            setArchiveViewFile(null);
        } else {
            setPreviewFile(file);
            setPlayingFile(null);
            setPdfFile(null);
            setArchiveViewFile(null);
        }
    };

    const runFirstFileGuideAction = (action: 'download' | 'open') => {
        if (!accountId || !guideProgress?.uploadedFile || guideActionBusy) return;
        setLinksOwner(null);
        const fileRef = guideProgress.uploadedFile;
        setGuideActionBusy(true);
        if (action === 'download') {
            const matchingUpload = uploadQueue.find(item => item.ownerId === accountId && item.messageId === fileRef.messageId
                && (item.folderId ?? null) === fileRef.folderId);
            const filename = guideFileName(matchingUpload) || `telegram-file-${fileRef.messageId}`;
            void queueDownload(fileRef.messageId, filename, fileRef.folderId, matchingUpload?.totalBytes)
                .finally(() => setGuideActionBusy(false));
            return;
        }
        setPendingGuideAction({ ownerId: accountId, file: fileRef, action });
        setHomeOwner(null);
        setSearchTerm('');
        setSearchFilters(DEFAULT_SEARCH_FILTERS);
        setActiveSmartView(null);
        setActiveFolderId(fileRef.folderId);
    };

    useEffect(() => {
        if (!pendingGuideAction) return;
        if (pendingGuideAction.ownerId !== accountId || listingHidden || filteringFiles
            || activeSmartView !== null || activeFolderId !== pendingGuideAction.file.folderId) {
            setPendingGuideAction(null);
            setGuideActionBusy(false);
            return;
        }
        const file = displayedFiles.find(candidate => candidate.id === pendingGuideAction.file.messageId
            && sourceFolder(candidate, activeFolderId) === pendingGuideAction.file.folderId);
        // A cached or partial listing may arrive before the requested file.
        if (!file && !error && (isFetching || folderSyncProgress.active)) return;
        setPendingGuideAction(null);
        if (file) {
            handlePreview(file, displayedFiles);
        } else {
            setGuideActionBusy(false);
            toast.error(t('workspace.preview_failed'));
        }
    }, [pendingGuideAction, accountId, listingHidden, filteringFiles, activeSmartView, activeFolderId,
        displayedFiles, error, isFetching, folderSyncProgress.active, handlePreview, t]);

    useEffect(() => {
        setPendingGuideAction(null);
        setGuideActionBusy(false);
    }, [accountId]);

    const guideRecovery = useMemo(() => {
        if (!accountId || !guideProgress) return undefined;
        const issue = [...uploadQueue, ...downloadQueue]
            .filter(item => item.ownerId === accountId && (item.createdAt ?? 0) >= guideProgress.startedAt)
            .sort((left, right) => (right.createdAt ?? 0) - (left.createdAt ?? 0))
            .find(item => ['error', 'cancelled', 'waiting_for_network', 'waiting_for_unlock', 'cooldown'].includes(item.status)
                || (!('filename' in item) && item.status === 'verifying'));
        if (!issue) return undefined;
        const category = issue.errorCategory;
        const recovery: DriveGuideRecovery = issue.status === 'verifying' ? 'verification'
            : issue.status === 'cooldown' || category === 'rate_limit' || (issue.retryAt ?? 0) > Date.now() ? 'backoff'
                : issue.status === 'waiting_for_network' || category === 'network' ? 'network'
                    : issue.status === 'waiting_for_unlock' || category === 'unlock' ? 'unlock'
                        : category === 'source_missing' ? 'source_missing'
                            : category === 'storage' ? 'storage'
                                : category === 'interrupted' ? 'interrupted' : 'other';
        return { kind: recovery, retryAt: issue.retryAt, search: recovery === 'interrupted' ? guideFileName(issue) : undefined };
    }, [accountId, guideProgress?.startedAt, uploadQueue, downloadQueue]);

    const dismissFirstFileGuide = () => {
        if (accountId) updateDriveGuide(accountId, progress => ({ ...progress, dismissed: true }));
        updateSetting('driveTourSeen', true);
    };

    const openHelpFromGuide = () => {
        dismissFirstFileGuide();
        setShowHelp(true);
    };

    const openGuideSettings = (tab: SettingsTab, target?: string) => {
        setSettingsTarget(target);
        setGuideActionBusy(true);
        setSettingsInitialTab(tab);
        setShowSettings(true);
    };

    const openGuideWorkspace = (tab: WorkspaceHubTab, query = '', pack?: { ownerId: string; id: string }) => {
        abandonResults();
        setInitialPack(pack);
        setWorkspaceLaunch(value => value + 1);
        setGuideActionBusy(true);
        setWorkspaceInitialTab(tab);
        setWorkspaceInitialQuery(query);
        setWorkspaceKeys([]);
    };

    const openGuideTransfers = () => {
        dismissFirstFileGuide();
        setTransferCenterOpenRequest(value => value + 1);
    };

    const handleFirstFileGuideUpload = async () => {
        if (guideActionBusy) return;
        setGuideActionBusy(true);
        if (requireDestination) { askDestination(); return; }
        try { await handleManualUpload(); }
        finally { setGuideActionBusy(false); }
    };

    const resumeFirstFileGuide = () => {
        if (!accountId) return;
        updateDriveGuide(accountId, progress => ({ ...progress, dismissed: false }));
        updateSetting('driveTourSeen', true);
        setShowHelp(false);
    };

    const navigatePreview = useCallback((step: 1 | -1) => {
        const next = getAdjacentPreview(
            previewContextFiles,
            previewFile ?? playingFile ?? pdfFile ?? archiveViewFile,
            step,
        );
        if (!next) return;
        const nextFile = next.file;
        setPreviewContextIndex(next.index);

        const isPdf = isPdfFile(nextFile.name);
        const isMedia = !isPdf && isPlaybackFile(nextFile);
        const isArchive = isArchiveFile(nextFile.name);

        if (isArchive) {
            setArchiveViewFile(nextFile);
            setPreviewFile(null);
            setPlayingFile(null);
            setPdfFile(null);
        } else if (isMedia) {
            setPlayingFile(nextFile);
            setPreviewFile(null);
            setPdfFile(null);
            setArchiveViewFile(null);
        } else if (isPdf) {
            setPdfFile(nextFile);
            setPreviewFile(null);
            setPlayingFile(null);
            setArchiveViewFile(null);
        } else {
            setPreviewFile(nextFile);
            setPlayingFile(null);
            setPdfFile(null);
            setArchiveViewFile(null);
        }
    }, [previewContextFiles, previewFile, playingFile, pdfFile, archiveViewFile]);

    const handleNextPreview = useCallback(() => {
        navigatePreview(1);
    }, [navigatePreview]);

    const handlePrevPreview = useCallback(() => {
        navigatePreview(-1);
    }, [navigatePreview]);

    const previewNeighborFiles = useCallback(() => {
        if (previewContextFiles.length === 0) {
            return { nextFile: null as TelegramFile | null, prevFile: null as TelegramFile | null };
        }

        const currentFile = previewFile ?? playingFile ?? pdfFile ?? archiveViewFile;
        if (!currentFile) {
            return { nextFile: null as TelegramFile | null, prevFile: null as TelegramFile | null };
        }

        const currentIdx = previewContextFiles.findIndex((file) => sameFile(file, currentFile));
        if (currentIdx === -1) {
            return { nextFile: null as TelegramFile | null, prevFile: null as TelegramFile | null };
        }

        const nextIdx = (currentIdx + 1) % previewContextFiles.length;
        const prevIdx = (currentIdx - 1 + previewContextFiles.length) % previewContextFiles.length;

        return {
            nextFile: previewContextFiles[nextIdx] || null,
            prevFile: previewContextFiles[prevIdx] || null,
        };
    }, [previewContextFiles, previewFile, playingFile, pdfFile, archiveViewFile]);

    const handleInternalDragStart = (event: DragStartEvent) => {
        const kind = event.active.data.current?.kind;
        setSortingSidebar(kind === 'sidebar-folder' || kind === 'sidebar-group');
        const isCurrent = captureMutationScope();
        if (!accountId || !isCurrent() || event.active.data.current?.kind !== 'telegram-files') return;
        const fileIds = event.active.data.current.fileIds;
        if (!Array.isArray(fileIds) || fileIds.length === 0) return;
        const ids = fileIds.filter((id): id is number => typeof id === 'number');
        const draggedIds = new Set(ids);
        const files = displayedFiles.filter(file => draggedIds.has(file.id))
            .map(file => ({ ...file, folder_id: sourceFolder(file, activeFolderId) }));
        if (files.length !== ids.length) return;
        setInternalDrag({ ownerId: accountId, fileIds: ids, files, isCurrent, label: String(event.active.data.current.label || '') });
    };

    const handleInternalDragEnd = async (event: DragEndEvent) => {
        const { active, over } = event;
        setSortingSidebar(false);
        const drag = internalDrag;
        setInternalDrag(null);
        if (!over || !captureMutationScope()()) return;

        const activeKind = active.data.current?.kind;
        const overKind = over.data.current?.kind;

        if (activeKind === 'telegram-files') {
            if (!drag || drag.ownerId !== accountId || !drag.isCurrent()) return;
            const fileIds = drag.fileIds;
            const targetFolderId = over.data.current?.folderId;
            const isFolderTarget = overKind === 'sidebar-folder' || overKind === 'content-folder';
            if (isFolderTarget && Array.isArray(fileIds) && (targetFolderId === null || typeof targetFolderId === 'number')) {
                await handleMoveFiles(drag.files, targetFolderId, () => setSelectedIds([]), true);
            }
            return;
        }

        if (activeKind === 'sidebar-folder') {
            const draggedFolderId = active.data.current?.folderId;
            if (typeof draggedFolderId !== 'number') return;

            if (overKind === 'sidebar-group') {
                const groupId = over.data.current?.groupId;
                await handleAssignFolderToGroup(draggedFolderId, typeof groupId === 'number' ? groupId : null);
                return;
            }

            if (overKind === 'sidebar-folder') {
                const overFolderId = over.data.current?.folderId;
                if (typeof overFolderId !== 'number' || draggedFolderId === overFolderId) return;
                const oldIndex = folders.findIndex(folder => folder.id === draggedFolderId);
                const newIndex = folders.findIndex(folder => folder.id === overFolderId);
                if (oldIndex !== -1 && newIndex !== -1) {
                    await handleReorderFolders(arrayMove(folders, oldIndex, newIndex));
                }
            }
            return;
        }

        if (activeKind === 'sidebar-group' && overKind === 'sidebar-group') {
            const draggedGroupId = active.data.current?.groupId;
            const overGroupId = over.data.current?.groupId;
            if (typeof draggedGroupId !== 'number' || typeof overGroupId !== 'number' || draggedGroupId === overGroupId) return;
            const oldIndex = groups.findIndex(group => group.id === draggedGroupId);
            const newIndex = groups.findIndex(group => group.id === overGroupId);
            if (oldIndex !== -1 && newIndex !== -1) {
                await handleUpdateGroupOrder(arrayMove(groups, oldIndex, newIndex));
            }
        }
    };

    const currentFolderName = activeFolderId === null
        ? t('common.saved_messages')
        : activeFolder?.name || t('common.folders');
    const currentViewName = home ? t('v5.home') : activeSmartView
        ? ({
            recents: t('common.recents'),
            favorites: t('common.favorites'),
            pinned: t('common.pinned'),
            offline: t('common.offline_files'),
            large: t('common.large_files'),
            old: t('common.old_files'),
            duplicates: t('common.duplicates'),
        } as const)[activeSmartView]
        : sanitizeDisplayName(currentFolderName);

    const updateActivityFlag = useCallback(async (file: TelegramFile, flag: 'favorite' | 'pinned') => {
        if (!accountId) return;
        const generation = fileLoadScopeRef.current.generation;
        const nextValue = flag === 'favorite' ? !file.is_favorite : !file.is_pinned;
        try {
        await invoke('cmd_set_file_activity_flag', {
            ownerId: accountId,
            folderId: sourceFolder(file, activeFolderId),
            messageId: file.id,
            fileName: file.name,
            fileSize: file.size,
            mimeType: file.mime_type ?? null,
            fileExt: file.file_ext ?? null,
            createdAt: file.created_at ?? null,
            encryptionState: file.encryption_state ?? 'plain',
            flag,
            value: nextValue,
        });
        if (generation !== fileLoadScopeRef.current.generation) return;
        const patch = flag === 'favorite' ? { is_favorite: nextValue } : { is_pinned: nextValue };
        updateSearchResult(file, patch);
        updateFileQueryData(
            queryClient,
            sourceFolder(file, activeFolderId),
            new Set([file.id]),
            current => ({ ...current, ...patch }),
            accountId,
        );
        await queryClient.invalidateQueries({
            queryKey: ['files', flag === 'favorite' ? 'favorites' : 'pinned'],
            predicate: query => query.queryKey[query.queryKey.length - 1] === accountId,
        });
        toast.success(flag === 'favorite'
            ? (nextValue ? i18n.t('navigation_copy.favorite_added') : i18n.t('navigation_copy.favorite_removed'))
            : (nextValue ? i18n.t("common.pinned") : i18n.t('navigation_copy.unpinned')));
        } catch {
            if (generation === fileLoadScopeRef.current.generation) toast.error(t('common.operation_failed'));
        }
    }, [accountId, activeFolderId, queryClient, t, updateSearchResult]);


    const previewNeighbors = previewNeighborFiles();

    return (
        <ProxyStatusProvider key={accountId ?? 'signed-out'}>
          <DndContext
            sensors={dragSensors}
            collisionDetection={closestCenter}
            onDragStart={handleInternalDragStart}
            onDragCancel={() => { setSortingSidebar(false); setInternalDrag(null); }}
            onDragEnd={handleInternalDragEnd}
          >
            <div className="desktop-shell relative flex h-screen w-full overflow-hidden bg-app-canvas">
                <SyncDashboard ownerId={accountId} />
                {accountId && <TelegramCooldownBanner key={accountId} ownerId={accountId} uploads={uploadQueue} downloads={downloadQueue} />}

            <ExternalDropBlocker
                currentFolderName={requireDestination ? null : sanitizeDisplayName(currentFolderName)}
                enabled={isConnected && !viewingLinks}
                blocked={!!destinationRequest || workspaceOpen}
                allowReplacement={!requireDestination}
                onFilesDropped={paths => {
                    if (!requireDestination) return handleDropUpload(paths);
                    askDestination({ kind: 'drop', paths });
                    return { queued:0, rejected:[] };
                }}
                onUploadClick={startUpload}
            />

            <>
                {showMoveModal && moveRequest && (
                    <LazyFeatureBoundary><LazyMoveToFolderModal
                        folders={folders}
                        fileName={moveFileTarget?.name}
                        onClose={() => setMoveRequest(current => current === moveRequest ? null : current)}
                        canCopy={moveFileTarget?.is_multipart}
                        onSelect={(targetFolderId, copy) => {
                            if (moveRequest.ownerId !== accountId || !captureMutationScope()()) return;
                            if (moveRequest.bulk && (moveRequest.files.length !== selectedIds.length ||
                                moveRequest.files.some(file => !selectedIdSet.has(file.id) || file.folder_id !== activeFolderId))) {
                                setMoveRequest(null);
                                toast.error(t('common.operation_failed'));
                                return;
                            }
                            if (moveRequest.files.some(file => file.is_multipart)) setMoveRequest(null);
                            void handleMoveFiles(moveRequest.files, targetFolderId, () => {
                                setSelectedIds([]);
                                setMoveRequest(current => current === moveRequest ? null : current);
                            }, false, copy);
                        }}
                        activeFolderId={sourceFolder(moveRequest.files[0], activeFolderId)}
                        key={`move:${moveRequest.ownerId}`}
                    /></LazyFeatureBoundary>
                )}
                {playingFile && (
                    <LazyFeatureBoundary key={`media:${previewFileKey(playingFile)}`}>
                        <LazyMediaPlayer
                            file={playingFile}
                            onClose={() => setPlayingFile(null)}
                            onPlayFile={file => handlePreview(file, previewContextFiles)}
                            onNext={handleNextPreview}
                            onPrev={handlePrevPreview}
                            currentIndex={previewContextIndex}
                            totalItems={previewContextFiles.length}
                            activeFolderId={sourceFolder(playingFile, activeFolderId)}
                            localPath={localPreview?.key === previewFileKey(playingFile) ? localPreview.path : undefined}
                        />
                    </LazyFeatureBoundary>
                )}
                {pdfFile && (
                    <LazyFeatureBoundary key={`pdf:${previewFileKey(pdfFile)}`}>
                        <LazyPdfViewer
                            file={pdfFile}
                            onClose={() => setPdfFile(null)}
                            onNext={handleNextPreview}
                            onPrev={handlePrevPreview}
                            currentIndex={previewContextIndex}
                            totalItems={previewContextFiles.length}
                            activeFolderId={sourceFolder(pdfFile, activeFolderId)}
                            localPath={localPreview?.key === previewFileKey(pdfFile) ? localPreview.path : undefined}
                        />
                    </LazyFeatureBoundary>
                )}
                {showRemoteUpload && (
                    <LazyFeatureBoundary>
                        <RemoteUploadModal
                            isOpen={showRemoteUpload} requireDestination={requireDestination}
                            onClose={() => setShowRemoteUpload(false)}
                            folders={folders}
                            onUpload={handleUrlUpload}
                            key="remote-upload-modal"
                        />
                    </LazyFeatureBoundary>
                )}
            </>

            {destinationRequest && destinationRequest.owner === accountId && <LazyFeatureBoundary>
                <LazyDestination folders={folders} onClose={() => {setDestinationRequest(null);setGuideActionBusy(false);}} onConfirm={folderId => {
                    if (!destinationRequest.current()) { setDestinationRequest(null); setGuideActionBusy(false); return; }
                    setDestinationRequest(null);
                    const { source } = destinationRequest;
                    const task = source.kind === 'drop' ? handleDropUpload(source.paths, folderId)
                        : source.kind === 'folder' ? handleFolderUpload(folderId) : uploadTo(folderId);
                    void task.catch(() => { if (destinationRequest.current()) toast.error(t('common.operation_failed')); })
                        .finally(() => { if (destinationRequest.current()) setGuideActionBusy(false); });
                }} />
            </LazyFeatureBoundary>}
            {creatingFor && creatingFor === accountId &&
                <LazyFeatureBoundary><CreateFolderDialog onClose={() => setCreatingFor(null)} onCreate={handleCreateFolder} /></LazyFeatureBoundary>}
            <Sidebar
                hidden={railMode === 'hidden'}
                home={home} onHome={() => {abandonResults();setHomeOwner(accountId);}} onHelp={() => setShowHelp(true)}
                onWorkspace={openGuideWorkspace}
                onPreferences={appearance => openGuideSettings(appearance ? 'themes' : 'general', appearance ? 'v5.layout' : undefined)}
                ownerId={accountId}
                folders={folders}
                groups={groups}
                activeFolderId={activeFolderId}
                setActiveFolderId={setActiveFolderId}
                onDelete={handleFolderDelete}
                onRename={(id, name) => setRenameFolder({ id, name })}
                onToggleVisibility={async (id, _name, isPublic) => {
                    try {
                        await handleFolderToggleVisibility(id, !isPublic);
                        queryClient.invalidateQueries({ queryKey: ['folders'] });
                    } catch { /* toast handled in hook */ }
                }}
                onExportInvite={async (id, _name) => {
                    try {
                        const info = await handleExportFolderInvite(id);
                        try {
                            await copyToClipboard(info.link);
                            toast.success(i18n.t('navigation_copy.invite_copied', { link: info.link }));
                        } catch (e) {
                            toast.error(i18n.t('navigation_copy.clipboard_error', { error: String(e) }));
                        }
                    } catch { /* backend error already toasted in hook */ }
                }}
                onCreate={requestNewFolder}
                isSyncing={isSyncing}
                isConnected={isConnected}
                onSync={() => void handleManualSync()}
                onLogout={handleLogout}
                bandwidth={accountingUnavailable ? null : bandwidth ?? null}
                accountingUnavailable={accountingUnavailable}
                onAssignFolderToGroup={handleAssignFolderToGroup}
                onCreateGroup={handleCreateGroup}
                onUpdateGroup={handleUpdateGroup}
                onDeleteGroup={handleDeleteGroup}
                activeSmartView={activeSmartView}
                onSmartViewChange={view => { abandonResults(); setHomeOwner(null); setLinksOwner(null); setActiveSmartView(view); }}
            />

            {/* Keep the covered file pane and its upload shortcuts out of the library's tab order. */}
            <section inert={workspaceOpen} aria-label={currentViewName} className="drive-content relative flex min-w-0 flex-1 flex-col" data-sidebar={railMode}>
                <SidebarDivider toggle={() => changeRail(railMode === 'hidden' ? (settings.sidebarCollapsed ? 'compact' : 'expanded') : 'hidden')} />
                <TopBar home={home} onCommands={openCommands}
                    notifications={accountId && <NotificationBell key={accountId + ':' + accessRevision} ownerId={accountId} uploads={uploadQueue} downloads={downloadQueue}
                        open={notificationsOpen} onOpenChange={setNotificationsOpen} onOpenActivity={() => openGuideWorkspace('activity')}
                        onOpenOffline={pack => {
                            if (pack && pack.ownerId !== accountIdRef.current) return;
                            openGuideWorkspace('offline', '', pack);
                        }} />}
                    onOpenLibrary={() => openGuideWorkspace('library')}
                    linkTools={viewingLinks ? <div className="flex min-w-0 flex-1 items-center gap-2" ref={setLinkToolbar} /> : null}
                    tabs={!home && savedMessages && <SavedMessagesTabs links={viewingLinks} onChange={links => {
                        if (links) {
                            clearSelection();
                            setInternalDrag(null);
                            setPendingGuideAction(null);
                            setGuideActionBusy(false);
                        }
                        setLinksOwner(links ? accountId : null);
                    }} />}
                    currentFolderName={currentViewName}
                    fileCount={home || filesFailed || filesLoading || partial ? undefined : displayedFiles.length}
                    filesLoading={!home && filesLoading && !search.enabled}
                    selectedIds={selectedIds}
                    onShowMoveModal={handleOpenBulkMove}
                    onBulkDownload={handleBulkDownload}
                    onBulkDelete={handleBulkDelete}
                    onBulkShare={handleBulkShare}
                    onDownloadFolder={handleDownloadFolder}
                    onClearSelection={clearSelection}
                    onUploadClick={startUpload}
                    viewMode={viewingLinks ? linkView : viewMode}
                    setViewMode={viewingLinks ? setLinkView : setViewMode}
                    cardScale={cardScale}
                    onCardScaleChange={setCardScale}
                    sortField={sortField}
                    sortDirection={sortDirection}
                    onSortChange={handleSortChange}
                    searchTerm={home ? '' : searchTerm}
                    onSearchChange={text => { setHomeOwner(null); setLinksOwner(null); setSearchTerm(text); }}
                    searchFilters={searchFilters}
                    onSearchFiltersChange={filters => { setHomeOwner(null); setLinksOwner(null); setSearchFilters(filters); }}
                    onSettingsClick={() => setShowSettings(true)}
                    onRemoteUploadClick={() => setShowRemoteUpload(true)}
                    onNewFolderClick={requestNewFolder}
                    onShowShortcuts={() => setShowShortcuts(true)}
                    onShowHelp={() => setShowHelp(true)}
                />
                {home && <LazyFeatureBoundary nonModal><LazyHome key={accountId + ':' + accessRevision}
                    ownerId={accountId} layout={layout} folders={folders} transferCount={uploadQueue.length+downloadQueue.length}
                    onBack={() => setHomeOwner(null)} onSettings={() => openGuideSettings('themes','v5.layout')} onHelp={() => setShowHelp(true)}
                    onTransfers={() => setTransferCenterOpenRequest(value => value+1)} onLibrary={openGuideWorkspace}
                    onOpen={handlePreview} onNavigate={destination => {
                        setHomeOwner(null); setLinksOwner(null); setSearchTerm(''); setSearchFilters(DEFAULT_SEARCH_FILTERS);
                        setActiveSmartView(destination === 'saved' ? null : 'recents');
                        if (destination === 'saved') setActiveFolderId(null);
                    }} /></LazyFeatureBoundary>}
                {!home && savedMessages && <div id="saved-links-panel" role="tabpanel" aria-labelledby="saved-links-tab"
                    className={viewingLinks ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
                    {viewingLinks && linkToolbar && <LazyFeatureBoundary nonModal>
                        <LazySavedLinks key={accountId} ownerId={accountId} connected={isConnected} toolbar={linkToolbar} view={linkView} />
                    </LazyFeatureBoundary>}
                </div>}
                {/* Keep the file virtualizer and its scroll position while Links is open. */}
                <div ref={listingPanel} tabIndex={-1} className={listingHidden ? 'hidden' : 'flex min-h-0 flex-1 flex-col'} inert={listingHidden}
                    {...(savedMessages ? { role: 'tabpanel', id: 'saved-files-panel', 'aria-labelledby': 'saved-files-tab' } : {})}>
                {returnPoint && !returnPoint.returning && <div className="flex items-center gap-2 px-3 py-1 text-ui">
                    <button type="button" className="quiet-control px-2 py-1 text-app-accent" onClick={backToResults}>{t('v5.backResults')}</button>
                    {focusFile && !filesLoading && !partial && !error && !displayedFiles.some(file=>workspaceFileKey(file)===focusFile.key) &&
                        <span role="status">{t('v5.unavailable')}</span>}
                </div>}
                {filesLoading && slowListing && <p className="px-3 text-ui text-app-text-secondary" role="status">{t('v5.checking')}</p>}
                {!search.enabled && (partial || error) && <div className="flex items-center justify-center gap-2 p-3 text-ui" role="status">
                    <span>{error ? t('v5.loadingError') : t('v5.incomplete')}</span>
                    <button type="button" className="quiet-control" disabled={isFetching} onClick={retryListing}>{t('common.retry')}</button>
                    {partial && <HelpTip topic="partial" />}
                </div>}
                {!search.enabled && !partial && filteringFiles && !displayedFiles.length && !filesLoading && !filesFailed && (
                    <div className="flex items-center justify-center gap-2 p-3 text-ui">
                        <span role="status">{t('v5.noMatch')}</span>
                        <button type="button" className="quiet-control" onClick={() => { setSearchTerm(''); setSearchFilters(DEFAULT_SEARCH_FILTERS); }}>{t('files.clear_selection')}</button>
                    </div>
                )}
                {!search.enabled && filteringFiles && !filesLoading && !filesFailed && (
                    <div className="px-3 pb-0 pt-3">
                        <h2 className="text-ui font-medium text-app-text-secondary">
                            {displayedFiles.length.toLocaleString()} result{displayedFiles.length === 1 ? '' : 's'}{searchTerm.trim() ? <> for <span className="text-app-accent">"{searchTerm}"</span></> : null}
                        </h2>
                    </div>
                )}
                {insightCount !== undefined && <p role="status" className="px-3 text-xs text-app-text-secondary">{t('workspace.search_partial', { count: insightCount })}</p>}
                {search.enabled && (
                    <div className="flex items-center gap-2 px-3 text-ui text-app-text-secondary">
                        {search.error ? <span role="alert">{t('workspace.error_operation')}</span> :
                            <span role="status">{search.busy ? t('common.loading') :
                                !displayedFiles.length && search.complete && !search.more ? t('workspace.no_matches') :
                                t(search.complete ? 'workspace.search_complete' : 'workspace.search_partial', { count: search.total }) + (search.offline ? ' · ' + t('settings.offline') : '')}</span>}
                        {(search.more || search.error) && <button type="button" className="quiet-control" disabled={search.busy} onClick={search.request}>
                            {t(search.error ? 'common.retry' : 'workspace.show_more')}
                        </button>}
                    </div>
                )}
                <FileExplorer
                    key={accountId ?? 'signed-out'}
                    folders={folders}
                    files={displayedFiles}
                    loading={filesLoading}
                    showEmptyFolder={!error && !partial && !filteringFiles && !search.enabled}
                    viewMode={viewMode}
                    selectedIds={selectedIds}
                    activeFolderId={activeFolderId}
                    onFileClick={handleFileClick}
                    onDelete={handleDelete}
                    onDownload={(file) => queueDownload(file.id, file.name, sourceFolder(file, activeFolderId), file.size, file.encryption_state ?? file.encryption?.state)}
                    onPreview={handlePreview}
                    onManualUpload={startUpload}
                    onFolderUpload={startFolderUpload}
                    showFolderUpload={settings.zipFolders}
                    onToggleSelection={handleToggleSelection}
                    onShare={setShareFile}
                    onRename={handleRename}
                    onFileMove={handleFileMove}
                    cardScale={cardScale}
                    sortField={sortField}
                    sortDirection={sortDirection}
                    onSortChange={handleSortChange}
                    onToggleFavorite={(file) => void updateActivityFlag(file, 'favorite')}
                    onTogglePinned={(file) => void updateActivityFlag(file, 'pinned')}
                    syncProgress={search.enabled ? undefined : folderSyncProgress}
                    selectionDisabled={isCrossFolderView}
                    onShowInFolder={isCrossFolderView ? showInFolder : undefined}
                    focusFile={focusFile} onFocused={fileFocused}
                />
                </div>
                {transferCenterRequested.current && (
                    <LazyFeatureBoundary nonModal>
                        <LazyTransferCenter key={accountId} ownerId={accountId ?? undefined}
                            openRequest={transferCenterOpenRequest}
                            strictOrder={settings.strictUploadOrder}
                            uploads={uploadQueue}
                            downloads={downloadQueue}
                            folders={folders}
                            onClearUploads={clearUploads}
                            onCancelUploads={cancelUploads}
                            onPauseUploads={pauseUploads}
                            onResumeUploads={resumeUploads}
                            onCancelUpload={cancelUploadItem}
                            onRetryUpload={retryUploadItem}
                            onRetryFailedUploads={() => void retryFailedUploads()}
                            retryingFailedUploads={retryingFailedUploads}
                            onClearDownloads={clearDownloads}
                            onCancelDownloads={cancelDownloads}
                            onPauseDownloads={pauseDownloads}
                            onResumeDownloads={resumeDownloads}
                            onCancelDownload={cancelDownloadItem}
                            onRetryDownload={retryDownloadItem}
                        />
                    </LazyFeatureBoundary>
                )}
            </section>

            {workspaceKeys !== null && <LazyFeatureBoundary><LazyWorkspaceHub suspended={suspended} onShowInFolder={showInFolder} key={accountId + ':' + accessRevision + ':' + workspaceLaunch} folders={folders} initialPack={initialPack}
                previewOpen={Boolean(previewFile || playingFile || pdfFile || archiveViewFile)}
                onStorageView={view => {
                    if (!accountId || accountIdRef.current !== accountId) return;
                    // The summary is a fresh read, even if this listing is already visible.
                    void queryClient.invalidateQueries({ queryKey: fileQueryKey(accountId, activeFolderId, view), exact: true });
                    setWorkspaceKeys(null); setInitialPack(undefined); setGuideActionBusy(false); setLinksOwner(null);
                    setHomeOwner(null); setSearchFilters(DEFAULT_SEARCH_FILTERS); setSearchTerm(''); setActiveSmartView(view);
                }}
                initialKeys={workspaceKeys} initialTab={workspaceInitialTab} initialQuery={workspaceInitialQuery}
                onClose={() => { setWorkspaceKeys(null); setInitialPack(undefined); setGuideActionBusy(false); }}
                onOpen={(file, orderedFiles, localPath) => handlePreview(file, orderedFiles, localPath)}
                onFolder={id => { setHomeOwner(null); setInitialPack(undefined); setWorkspaceKeys(null); setGuideActionBusy(false); setLinksOwner(null); setActiveSmartView(null); setActiveFolderId(id); }} /></LazyFeatureBoundary>}

            {previewFile && (
                <LazyFeatureBoundary key={`preview:${previewFileKey(previewFile)}`}>
                    <LazyPreviewModal
                        file={previewFile}
                        onDownload={() => queueDownload(previewFile.id, previewFile.name, sourceFolder(previewFile, activeFolderId), previewFile.size, previewFile.encryption_state ?? previewFile.encryption?.state)}
                        activeFolderId={sourceFolder(previewFile, activeFolderId)}
                        localPath={localPreview?.key === previewFileKey(previewFile) ? localPreview.path : undefined}
                        onClose={() => setPreviewFile(null)}
                        onNext={handleNextPreview}
                        onPrev={handlePrevPreview}
                        currentIndex={previewContextIndex}
                        totalItems={previewContextFiles.length}
                        nextFile={previewNeighbors.nextFile}
                        prevFile={previewNeighbors.prevFile}
                    />
                </LazyFeatureBoundary>
            )}

            {archiveViewFile && (
                <LazyFeatureBoundary key={`archive:${previewFileKey(archiveViewFile)}`}>
                    <LazyArchiveViewerModal
                        file={archiveViewFile}
                        activeFolderId={sourceFolder(archiveViewFile, activeFolderId)}
                        folders={folders}
                        onClose={() => setArchiveViewFile(null)}
                        onNext={handleNextPreview}
                        onPrev={handlePrevPreview}
                        currentIndex={previewContextIndex}
                        totalItems={previewContextFiles.length}
                        nextFile={previewNeighbors.nextFile}
                        prevFile={previewNeighbors.prevFile}
                    />
                </LazyFeatureBoundary>
            )}


            {showCommands && <LazyFeatureBoundary><LazyCommands
                file={actionFile} close={() => setCommandScope(null)}
                valid={captureMutationScope()}
                navigate={view => {
                    abandonResults();
                    if (view==='home') { setHomeOwner(accountId); return; }
                    setHomeOwner(null); setLinksOwner(null); setSearchTerm(''); setSearchFilters(DEFAULT_SEARCH_FILTERS);
                    setActiveSmartView(view==='saved'?null:view);
                    if(view==='saved') setActiveFolderId(null);
                }}
                mode={changeRail} library={openGuideWorkspace} settings={openGuideSettings}
                preview={handleEnter}
                download={() => { if (actionFile) void queueDownload(actionFile.id,actionFile.name,sourceFolder(actionFile,activeFolderId),actionFile.size,actionFile.encryption_state ?? actionFile.encryption?.state); }}
                reveal={() => { if(actionFile) showInFolder(actionFile); }}
                transfers={() => setTransferCenterOpenRequest(value=>value+1)}
                help={() => setShowHelp(true)} shortcuts={() => setShowShortcuts(true)}
            /></LazyFeatureBoundary>}
            {settingsModuleRequested.current && (
                <LazyFeatureBoundary>
                    <LazySettingsModal
                        ownerId={accountId}
                        isOpen={showSettings}
                        onClose={() => { setSettingsTarget(undefined); setShowSettings(false); setFocusSupporter(false); setGuideActionBusy(false); }}
                        initialTab={settingsInitialTab} target={settingsTarget}
                        focusSupporter={focusSupporter}
                    />
                </LazyFeatureBoundary>
            )}

            {showShortcuts && <LazyFeatureBoundary><LazyKeyboardShortcutsDialog onClose={() => setShowShortcuts(false)} /></LazyFeatureBoundary>}

            {settingsLoaded && supporterStatus.state !== 'loading' && !settings.driveTourSeen && (
                <LazyFeatureBoundary>
                    <LazyDriveConceptTour
                        onFinish={() => updateSetting('driveTourSeen', true)}
                        onSkip={dismissFirstFileGuide}
                        onOpenHelp={openHelpFromGuide}
                    />
                </LazyFeatureBoundary>
            )}

            {settingsLoaded && settings.driveTourSeen && accountId && guideProgress && !guideProgress.dismissed && !guideActionBusy && (
                <LazyFeatureBoundary>
                    <LazyFirstFileGuide
                        progress={guideProgress}
                        recovery={guideRecovery?.kind}
                        retryAt={guideRecovery?.retryAt}
                        actionPending={guideActionBusy}
                        onUpload={handleFirstFileGuideUpload}
                        onDownload={() => runFirstFileGuideAction('download')}
                        onOpen={() => runFirstFileGuideAction('open')}
                        onDismiss={dismissFirstFileGuide}
                        onHelp={openHelpFromGuide}
                        onOpenProxySettings={() => openGuideSettings('proxy')}
                        onOpenEncryptionSettings={() => openGuideSettings('encryption')}
                        onOpenDeviceStorage={() => openGuideWorkspace('storage')}
                        onReviewLibrary={() => openGuideWorkspace('library', guideRecovery?.search ?? '')}
                        onOpenTransfers={openGuideTransfers}
                    />
                </LazyFeatureBoundary>
            )}

            {showHelp && <LazyFeatureBoundary><LazyHelpCenterDialog onClose={() => setShowHelp(false)} onResumeGuide={resumeFirstFileGuide} /></LazyFeatureBoundary>}

            {supporterOfferTrigger && (
                <LazyFeatureBoundary><SupporterOfferDialog
                    trigger={supporterOfferTrigger}
                    onClose={() => setSupporterOfferTrigger(null)}
                    onOpenSupporter={() => { setSupporterOfferTrigger(null); setSettingsInitialTab('license'); setFocusSupporter(true); setShowSettings(true); }}
                /></LazyFeatureBoundary>
            )}

            <DesktopAdBanner
                suppressed={
                    uploadQueue.some(item => ['pending', 'cooldown', 'uploading', 'downloading', 'encrypting', 'verifying'].includes(item.status))
                    || downloadQueue.some(item => ['pending', 'cooldown', 'downloading', 'decrypting', 'verifying'].includes(item.status))
                    || Boolean(previewFile || playingFile || pdfFile || archiveViewFile || showSettings || showMoveModal || shareFile || showRemoteUpload || showHelp || supporterOfferTrigger || !settings.driveTourSeen)
                }
                onSupport={() => { setSettingsInitialTab('license'); setFocusSupporter(true); setShowSettings(true); }}
                onManualDismiss={() => showSupporterOffer('ad_dismissed')}
            />

            {shareFile && shareOwnerId && (
                <LazyFeatureBoundary>
                    <LazyShareDialog
                        ownerId={shareOwnerId}
                        file={shareFile}
                        onClose={() => setShareFile(null)}
                        folders={folders}
                        activeFolderId={activeFolderId}
                        onOpenSettings={() => { setShareFile(null); setSettingsInitialTab('webdav'); setShowSettings(true); }}
                    />
                </LazyFeatureBoundary>
            )}

            {renameFolder && (
                <LazyFeatureBoundary>
                    <LazyRenameFolderModal
                        folderId={renameFolder.id}
                        currentName={renameFolder.name}
                        onRename={handleFolderRename}
                        onClose={() => setRenameFolder(null)}
                    />
                </LazyFeatureBoundary>
            )}

            {renameFileTarget && (
                <LazyFeatureBoundary><LazyRenameFileModal
                    fileName={renameFileTarget.name}
                    localOnly={renameKind(renameFileTarget) === 'alias'}
                    onRename={handleRenameSubmit}
                    onClose={() => setRenameRequest(current => current === renameRequest ? null : current)}
                /></LazyFeatureBoundary>
            )}

            {bulkShareLinks && (
                <LazyFeatureBoundary>
                    <LazyBulkShareResults
                        links={bulkShareLinks}
                        loading={bulkShareLoading}
                        copied={bulkShareCopied}
                        onClose={() => setBulkShareLinks(null)}
                        onCopy={handleCopyBulkLink}
                        onShare={handleNativeShareBulkLink}
                    />
                </LazyFeatureBoundary>
            )}
                <DragOverlay dropAnimation={null}>
                    {internalDrag && internalDrag.ownerId === accountId && (
                        <div className="flex max-w-xs items-center gap-2 rounded-lg border border-app-accent/40 bg-app-surface px-3 py-2 text-sm font-medium text-app-text shadow-2xl">
                            <Files className="h-4 w-4 shrink-0 text-app-accent" />
                            <span className="truncate"><bdi dir="auto">{sanitizeDisplayName(internalDrag.label)}</bdi></span>
                            {internalDrag.fileIds.length > 1 && (
                                <span className="rounded-full bg-app-accent px-1.5 py-0.5 text-[10px] font-bold text-app-accent-contrast">
                                    {internalDrag.fileIds.length}
                                </span>
                            )}
                        </div>
                    )}
                </DragOverlay>
            </div>
          </DndContext>
        </ProxyStatusProvider>
    );
}
