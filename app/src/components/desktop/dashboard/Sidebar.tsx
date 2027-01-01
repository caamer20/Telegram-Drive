import { openFromButton } from '../../shared/dialogTrigger';
import { isTabKey } from '../../../utils/isTabKey';
import { sanitizeDisplayName } from '../../../utils/displayName';
import i18n from '../../../i18n';
import { lazy, Suspense, useState } from 'react';
import { House, CircleHelp, Images, Folders, Palette, Settings, ChartPie, Bookmark, HardDrive, Folder, Plus, RefreshCw, LogOut, ChevronLeft, ChevronRight, Settings2, Trash2, Check, X, Eye, EyeOff, Clock3, Star, Pin, FileWarning, CalendarClock, Copy, type LucideIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { SidebarItem, sidebarRowClass } from './SidebarItem';
import { BandwidthWidget } from './BandwidthWidget';
import { TelegramFolder, BandwidthStats, FolderGroup, type SmartView } from '../../../types';
import { useSettings } from '../../../context/SettingsContext';
import {
    SortableContext,
    verticalListSortingStrategy,
    horizontalListSortingStrategy,
    useSortable,
} from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import { quietMetrics } from '../../../design/contracts';
import { desktopLayout } from '../../../services/desktopLayout';
import type { WorkspaceHubTab } from '../../workspace/WorkspaceHub';
import { SyncStatusBadge } from '../sync/SyncStatusBadge';

const AccountTrigger = lazy(() => import('./AccountTrigger').then(module => ({ default: module.AccountTrigger })));
const ExistingChannelHelp = lazy(() => import('./ExistingChannelHelp'));

const sectionTitle = 'px-2.5 text-[10px] font-semibold uppercase tracking-wider text-app-text-secondary';

const PRESET_COLORS = [
    '#3B82F6', // Blue
    '#10B981', // Green
    '#8B5CF6', // Purple
    '#EC4899', // Pink
    '#F59E0B', // Orange
    '#14B8A6', // Teal
    '#06B6D4', // Cyan
    '#EF4444', // Red
];

interface GroupTabProps {
    id: string;
    groupId: number | null | 'all';
    label: string;
    colorHex?: string;
    active: boolean;
    onClick: () => void;
    onEdit?: () => void;
    isSortable?: boolean;
}

function GroupTab({ id, groupId, label, colorHex, active, onClick, onEdit, isSortable = true }: GroupTabProps) {
    const { t } = useTranslation();
    const {
        attributes,
        listeners,
        setNodeRef,
        setActivatorNodeRef,
        transform,
        transition,
        isDragging,
    } = useSortable({
        id,
        data: { kind: 'sidebar-group', groupId },
        disabled: !isSortable ? { draggable: true, droppable: false } : false,
    });

    const style = {
        transform: CSS.Transform.toString(transform),
        transition,
        opacity: isDragging ? 0.5 : undefined,
    };

    return (
        <div
            ref={setNodeRef}
            style={style}
            onKeyDown={event => {
                // WebKit can skip both buttons. Only handle the step within this pair.
                if (!isTabKey(event) || event.defaultPrevented || isDragging
                    || event.altKey || event.ctrlKey || event.metaKey) return;
                const button = event.target;
                if (!(button instanceof HTMLButtonElement)) return;
                const next = event.shiftKey ? button.previousElementSibling : button.nextElementSibling;
                if (next instanceof HTMLButtonElement && !next.disabled) {
                    event.preventDefault();
                    next.focus();
                }
            }}
            className={`quiet-control flex h-7 flex-shrink-0 cursor-pointer select-none items-center gap-1 border text-badge font-medium ${
                active
                    ? 'border-app-accent/30 bg-app-selected text-app-accent'
                    : 'border-app-border bg-app-surface text-app-text-secondary hover:border-app-border-strong hover:text-app-text'
            }`}
        >
            <button
                type="button"
                ref={setActivatorNodeRef}
                {...(isSortable ? attributes : {})}
                {...listeners}
                aria-pressed={active}
                onKeyDown={event => {
                    // Enter selects a group. Space remains the keyboard drag handle.
                    if (event.key !== 'Enter' || isDragging) listeners?.onKeyDown?.(event);
                }}
                onClick={onClick}
                className="flex h-full items-center gap-1.5 px-2"
            >
                {colorHex && <span className="h-2 w-2 flex-shrink-0 rounded-full" style={{ backgroundColor: colorHex }} />}
                <span className="max-w-[80px] truncate"><bdi dir="auto">{label}</bdi></span>
            </button>
            {onEdit && active && groupId !== 'all' && groupId !== null && (
                <button
                    type="button"
                    aria-label={t('common.edit_group_name')}
                    onClick={onEdit}
                    className="me-1 rounded p-0.5 text-app-text-secondary hover:bg-app-hover hover:text-app-text"
                >
                    <Settings2 className="w-3 h-3" />
                </button>
            )}
        </div>
    );
}

interface SidebarProps {
    ownerId: string | null;
    folders: TelegramFolder[];
    groups: FolderGroup[];
    activeFolderId: number | null;
    setActiveFolderId: (id: number | null) => void;
    onDelete: (id: number, name: string) => void;
    onRename: (id: number, name: string) => void;
    onToggleVisibility: (id: number, name: string, isPublic: boolean) => void;
    onExportInvite: (id: number, name: string) => void;
    onCreate: () => void;
    onWorkspace?: (tab: WorkspaceHubTab) => void;
    onPreferences?: (appearance: boolean) => void;
    hidden?: boolean;
    home?: boolean;
    onHome?: () => void;
    onHelp?: () => void;
    isSyncing: boolean;
    isConnected: boolean;
    onSync: () => void;
    onLogout: () => void;
    bandwidth: BandwidthStats | null;
    accountingUnavailable?: boolean;
    onAssignFolderToGroup: (folderId: number, groupId: number | null) => Promise<void>;
    onCreateGroup: (name: string, colorHex: string) => Promise<void>;
    onUpdateGroup: (groupId: number, name: string, colorHex: string) => Promise<void>;
    onDeleteGroup: (group: FolderGroup) => Promise<boolean>;
    activeSmartView?: SmartView | null;
    onSmartViewChange?: (view: SmartView | null) => void;
}

export function Sidebar({
    folders, groups = [], activeFolderId, setActiveFolderId, onDelete, onRename, onToggleVisibility, onExportInvite, onCreate,
    isSyncing, isConnected, onSync, onLogout, ownerId, bandwidth, accountingUnavailable,
    onAssignFolderToGroup, onCreateGroup, onUpdateGroup, onDeleteGroup, hidden, home, onHome, onHelp, onPreferences, onWorkspace, activeSmartView = null, onSmartViewChange
}: SidebarProps) {

    const { t } = useTranslation();
    const { settings, updateSetting, hasStoredSettings } = useSettings();

    // Grouping States
    const [activeGroupId, setActiveGroupId] = useState<number | null | 'all'>('all');
    const [showGroupEditor, setShowGroupEditor] = useState(false);
    const [editingGroup, setEditingGroup] = useState<FolderGroup | null>(null); // null means creating
    const [groupName, setGroupName] = useState("");
    const [groupColor, setGroupColor] = useState("#3B82F6");


    const handleSaveGroup = async () => {
        if (!groupName.trim()) return;
        if (editingGroup) {
            await onUpdateGroup(editingGroup.id, groupName, groupColor);
        } else {
            await onCreateGroup(groupName, groupColor);
        }
        setShowGroupEditor(false);
        setEditingGroup(null);
        setGroupName("");
        setGroupColor("#3B82F6");
    };

    const handleDeleteGroupClick = async (group: FolderGroup) => {
        if (!await onDeleteGroup(group)) return;
        if (activeGroupId === group.id) {
            setActiveGroupId('all');
        }
        setShowGroupEditor(false);
        setEditingGroup(null);
        setGroupName("");
        setGroupColor("#3B82F6");
    };

    const filteredFolders = folders.filter(folder => {
        if (settings.hideGroups || activeGroupId === 'all') return true;
        if (activeGroupId === null) return folder.group_id === null || folder.group_id === undefined;
        return folder.group_id === activeGroupId;
    });

    const groupColors = new Map(groups.map(group => [group.id, group.color_hex]));
    const renderSmartViewButton = ([view, Icon, label]: readonly [SmartView, LucideIcon, string]) => (
        <button
            key={view}
            type="button"
            onClick={() => onSmartViewChange?.(view)}
            title={label}
            aria-current={!home && activeSmartView === view ? 'page' : undefined}
            className={sidebarRowClass(!home && activeSmartView === view, settings.sidebarCollapsed)}
        >
            <Icon className="h-4 w-4 shrink-0" />
            {!settings.sidebarCollapsed && <span className="truncate">{label}</span>}
        </button>
    );

    const shortcut = (Icon: LucideIcon, label: string, action: () => void) => (
        <button type="button" title={label} aria-label={label} onClick={action} className={sidebarRowClass(false, settings.sidebarCollapsed)}>
            <Icon className="h-4 w-4 shrink-0" />
            {!settings.sidebarCollapsed && <span className="truncate">{label}</span>}
        </button>
    );
    return (
        <aside id="drive-sidebar" hidden={hidden} inert={hidden}
            className="flex shrink-0 flex-col border-e border-app-border-subtle bg-app-sidebar transition-[width] duration-[var(--motion-slow)]"
            style={{ display: hidden ? 'none' : undefined, width: settings.sidebarCollapsed ? quietMetrics.sidebarWidth.collapsed
                : 'min(' + desktopLayout(settings.layoutV1).sidebarWidth + 'px, max(184px, 100vw - 752px))' }}
            onClick={e => e.stopPropagation()}
        >
            <div className={`desktop-chrome-row bg-app-canvas ${settings.sidebarCollapsed ? 'flex-col justify-center gap-px' : 'justify-between'}`}>
                <div className="flex min-w-0 items-center gap-2.5">
                    <img src="/logo.svg" className={settings.sidebarCollapsed ? 'h-[22px] w-[22px]' : 'size-[30px] shrink-0'} alt={t('common.app_title')} />
                    {!settings.sidebarCollapsed && (
                        <span aria-hidden="true" className="truncate text-app-title font-bold tracking-tight text-app-text">{t('common.app_title')}</span>
                    )}
                </div>
                <button
                    onClick={() => updateSetting('sidebarCollapsed', !settings.sidebarCollapsed)}
                    className={`quiet-control flex shrink-0 items-center justify-center text-app-text-secondary hover:text-app-text rtl:rotate-180 ${settings.sidebarCollapsed ? 'h-5 w-6' : 'h-7 w-7'}`}
                    aria-expanded={!settings.sidebarCollapsed}
                    title={settings.sidebarCollapsed ? t('common.expand_sidebar') : t('common.collapse_sidebar')}
                >
                    {settings.sidebarCollapsed ? <ChevronRight className="h-3.5 w-3.5" /> : <ChevronLeft className="h-3.5 w-3.5" />}
                </button>
            </div>

            <nav className="min-h-0 flex-1 scroll-pt-12 space-y-0.5 overflow-y-auto px-2 py-3">
                <SidebarItem
                    icon={Bookmark}
                    label={t('common.saved_messages')}
                    active={!home && activeFolderId === null && !activeSmartView}
                    onClick={() => { onSmartViewChange?.(null); setActiveFolderId(null); }}
                    folderId={null}
                    collapsed={settings.sidebarCollapsed}
                />
                {onHome && <button type="button" className={sidebarRowClass(Boolean(home),settings.sidebarCollapsed)}
                    title={t('v5.home')} aria-current={home ? 'page' : undefined} onClick={onHome}>
                    <House className="h-4 w-4 shrink-0" />
                    {!settings.sidebarCollapsed && <span>{t('v5.home')}</span>}
                </button>}
                {([
                    ['recents', Clock3, t('common.recents')],
                    ['favorites', Star, t('common.favorites')],
                    ['pinned', Pin, t('common.pinned')],
                    ['offline', HardDrive, t('common.offline_files')],
                ] as const).map(renderSmartViewButton)}

                {!settings.sidebarCollapsed && onWorkspace && <p className={sectionTitle + ' pt-3'}>{t('workspace.title')}</p>}
                {onWorkspace && <>
                    {shortcut(Images,t('v5.gallery'),() => onWorkspace('timeline'))}
                    {shortcut(Folders,t('v5Workspace.smart'),() => onWorkspace('smart'))}
                    {shortcut(ChartPie,t('v5.storage'),() => onWorkspace('storage'))}
                </>}
                {!settings.sidebarCollapsed && (
                    <>
                        <div className="flex items-center justify-between pt-3">
                            <span className={sectionTitle}>
                                {settings.hideGroups ? t('common.folders') : t('common.groups')}
                            </span>
                            <div className="flex items-center gap-1">
                                <button
                                    onClick={() => updateSetting('hideGroups', !settings.hideGroups)}
                                    aria-expanded={!settings.hideGroups}
                                    className="quiet-control flex h-7 w-7 items-center justify-center text-app-text-tertiary hover:text-app-text"
                                    title={settings.hideGroups ? t('common.show_groups') : t('common.hide_groups')}
                                >
                                    {settings.hideGroups ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
                                </button>
                                {!settings.hideGroups && (
                                    <button
                                        onClick={() => {
                                            setEditingGroup(null);
                                            setGroupName("");
                                            setGroupColor("#3B82F6");
                                            setShowGroupEditor(true);
                                        }}
                                        className="quiet-control flex h-7 w-7 items-center justify-center text-app-text-tertiary hover:text-app-text"
                                        title={t('common.create_group')}
                                    >
                                        <Plus className="w-3.5 h-3.5" />
                                    </button>
                                )}
                            </div>
                        </div>

                        {!settings.hideGroups && showGroupEditor && (
                            <div className="quiet-surface mb-2.5 flex flex-col gap-2.5 p-2.5 ui-enter">
                                <div>
                                    <label htmlFor="sidebar-group-name" className="mb-1 block text-badge font-medium text-app-text-secondary">
                                        {editingGroup ? t('common.edit_group_name') : t('common.new_group_name')}
                                    </label>
                                    <input
                                        autoFocus
                                        id="sidebar-group-name"
                                        type="text"
                                        className="quiet-control h-8 w-full border border-app-border bg-app-surface-sunken/50 px-2 text-ui text-app-text outline-none"
                                        placeholder={t('common.enter_group_name')}
                                        value={sanitizeDisplayName(groupName)}
                                        onChange={e => setGroupName(e.target.value)}
                                    />
                                </div>

                                <div>
                                    <label className="mb-1 block text-badge font-medium text-app-text-secondary">
                                        {t('common.theme_color')}
                                    </label>
                                    <div className="flex flex-wrap gap-1.5">
                                        {PRESET_COLORS.map(color => (
                                            <button
                                                key={color}
                                                aria-pressed={groupColor === color}
                                                aria-label={t('common.theme_color') + ' ' + color}
                                                onClick={() => setGroupColor(color)}
                                                className={`w-5 h-5 rounded-full border transition-all ${
                                                    groupColor === color
                                                        ? 'border-white scale-110 shadow-md ring-1 ring-telegram-primary'
                                                        : 'border-transparent hover:scale-105'
                                                }`}
                                                style={{ backgroundColor: color }}
                                            />
                                        ))}
                                    </div>
                                </div>

                                <div className="mt-1 flex flex-wrap justify-end gap-2">
                                    {editingGroup && (
                                        <button
                                            onClick={() => handleDeleteGroupClick(editingGroup)}
                                            className="me-auto rounded p-1.5 text-app-danger transition-colors hover:bg-app-danger/10"
                                            title={t('common.delete_group')}
                                            aria-label={t('common.delete_group')}
                                        >
                                            <Trash2 className="w-3.5 h-3.5" />
                                        </button>
                                    )}
                                    <button
                                        onClick={() => {
                                            setShowGroupEditor(false);
                                            setEditingGroup(null);
                                        }}
                                        className="quiet-control flex h-7 items-center gap-1 px-2 text-badge font-medium text-app-text-secondary hover:text-app-text"
                                    >
                                        <X className="w-3 h-3" />
                                        {t('common.cancel')}
                                    </button>
                                    <button
                                        onClick={handleSaveGroup}
                                        disabled={!groupName.trim()}
                                        className="quiet-control flex h-7 items-center gap-1 bg-app-accent px-2.5 text-badge font-medium text-app-accent-contrast hover:bg-app-accent-hover disabled:opacity-50"
                                    >
                                        <Check className="w-3 h-3" />
                                        {t('common.save')}
                                    </button>
                                </div>
                            </div>
                        )}

                        {!settings.hideGroups && (
                            <div
                                className="group-tabs-scroll sticky top-0 z-10 flex items-center gap-1.5 overflow-x-auto bg-app-sidebar px-1 py-1.5"
                                style={{ scrollbarWidth: 'thin' }}
                            >
                                <GroupTab
                                    id="group-tab-all"
                                    groupId="all"
                                    label={t('common.all')}
                                    active={activeGroupId === 'all'}
                                    onClick={() => setActiveGroupId('all')}
                                    isSortable={false}
                                />
                                <GroupTab
                                    id="group-tab-unassigned"
                                    groupId={null}
                                    label={t('common.unassigned')}
                                    active={activeGroupId === null}
                                    onClick={() => setActiveGroupId(null)}
                                    isSortable={false}
                                />
                                <SortableContext
                                    items={groups.map(g => `group-tab-${g.id}`)}
                                    strategy={horizontalListSortingStrategy}
                                >
                                    {groups.map(group => (
                                        <GroupTab
                                            key={group.id}
                                            id={`group-tab-${group.id}`}
                                            groupId={group.id}
                                            label={sanitizeDisplayName(group.name)}
                                            colorHex={group.color_hex}
                                            active={activeGroupId === group.id}
                                            onClick={() => setActiveGroupId(group.id)}
                                            onEdit={() => {
                                                setEditingGroup(group);
                                                setGroupName(group.name);
                                                setGroupColor(group.color_hex || "#3B82F6");
                                                setShowGroupEditor(true);
                                            }}
                                        />
                                    ))}
                                </SortableContext>
                            </div>
                        )}
                        {!settings.hideGroups && filteredFolders.length > 0 && (
                            <p className={`${sectionTitle} pt-2`}>{t('common.folders')}</p>
                        )}
                    </>
                )}
                <SortableContext
                    items={filteredFolders.map(folder => `folder-${folder.id}`)}
                    strategy={verticalListSortingStrategy}
                >
                    {filteredFolders.map(folder => (
                        <SidebarItem
                            key={folder.id}
                            icon={Folder}
                            color={settings.hideGroups || folder.group_id == null ? undefined : groupColors.get(folder.group_id)}
                            label={sanitizeDisplayName(folder.name)}
                            active={!home && activeFolderId === folder.id && !activeSmartView}
                            onClick={() => { onSmartViewChange?.(null); setActiveFolderId(folder.id); }}
                            onDelete={() => onDelete(folder.id, folder.name)}
                            onRename={() => onRename(folder.id, folder.name)}
                            onToggleVisibility={() => onToggleVisibility(folder.id, folder.name, !!(folder.is_public || folder.username))}
                            onExportInvite={() => onExportInvite(folder.id, folder.name)}
                            folderId={folder.id}
                            isPublic={!!(folder.is_public || folder.username)}
                            collapsed={settings.sidebarCollapsed}
                            groups={groups}
                            onAssignFolderToGroup={onAssignFolderToGroup}
                        />
                    ))}
                </SortableContext>
                {!settings.sidebarCollapsed && <p className={`${sectionTitle} pb-1 pt-3`}>{t('common.storage_insights')}</p>}
                {([
                    ['large', FileWarning, t('common.large_files')],
                    ['old', CalendarClock, t('common.old_files')],
                    ['duplicates', Copy, t('common.duplicates')],
                ] as const).map(renderSmartViewButton)}
            </nav>
            {onPreferences && (
                <div className={`flex shrink-0 items-center gap-1 border-t border-app-border-subtle px-2 py-1 ${settings.sidebarCollapsed ? 'flex-col' : ''}`}>
                    <button type="button" title={t('common.settings')} aria-label={t('common.settings') + ' · ' + t('v5.sidebar')}
                        onClick={openFromButton(() => onPreferences(false))}
                        className={`${sidebarRowClass(false, settings.sidebarCollapsed)} min-w-0 flex-1`}>
                        <Settings className="h-4 w-4 shrink-0" />
                        {!settings.sidebarCollapsed && <span className="truncate">{t('common.settings')}</span>}
                    </button>
                    <button type="button" title={t('v5.appearance')} aria-label={t('v5.appearance')}
                        className="quiet-control flex h-8 w-8 shrink-0 items-center justify-center text-app-text-secondary hover:text-app-text"
                        onClick={openFromButton(() => onPreferences(true))}>
                        <Palette className="h-4 w-4" />
                    </button>
                    {onHelp && <button type="button" title={t('v5.help')} aria-label={t('v5.help')}
                        className="quiet-control flex h-8 w-8 shrink-0 items-center justify-center text-app-text-secondary hover:text-app-text"
                        onClick={openFromButton(onHelp)}>
                        <CircleHelp className="h-4 w-4" />
                    </button>}
                </div>
            )}
            {/* Sticky Create Folder section — always visible above the footer */}
            {!settings.sidebarCollapsed && (
                <div className="shrink-0 overflow-y-auto border-t border-app-border-subtle p-2" style={{ maxHeight: '30%' }}>
                    <button
                        onClick={onCreate}
                        className="quiet-control flex min-h-9 w-full items-center gap-2 border border-app-border bg-app-surface px-2.5 text-start text-ui font-medium text-app-text hover:border-app-border-strong"
                    >
                        <Plus className="h-4 w-4 shrink-0 text-app-accent" />
                        {t('common.create_folder')}
                    </button>
                    {hasStoredSettings && settings.showExistingFolderTip && (
                        <Suspense fallback={<div className="min-h-11" aria-hidden="true" />}>
                            <ExistingChannelHelp />
                        </Suspense>
                    )}
                </div>
            )}


            <div className={`flex max-h-[45%] shrink-0 flex-col gap-1.5 overflow-y-auto border-t border-app-border-subtle py-2 ${settings.sidebarCollapsed ? 'items-center px-2' : 'px-3'}`}>
                {ownerId && <Suspense fallback={null}>
                    <AccountTrigger key={ownerId} ownerId={ownerId} collapsed={settings.sidebarCollapsed} onLogout={onLogout} />
                </Suspense>}
                <SyncStatusBadge collapsed={settings.sidebarCollapsed} />
                {settings.sidebarCollapsed ? (
                    <>
                        <div
                            className={`h-2 w-2 flex-shrink-0 rounded-full ${isConnected ? 'bg-app-success' : 'bg-app-danger'}`}
                            title={isConnected ? t('common.connected_telegram') : t('common.disconnected_telegram')}
                        />
                        <button
                            onClick={onSync}
                            disabled={isSyncing}
                            className={`quiet-control sidebar-sync-action p-2 text-app-accent ${isSyncing ? 'cursor-not-allowed opacity-50' : ''}`}
                            title={isSyncing ? t('common.syncing') : t('common.sync')}
                        >
                            <RefreshCw className={`w-4 h-4 ${isSyncing ? 'animate-spin' : ''}`} />
                        </button>
                        <button
                            onClick={onLogout}
                            className="quiet-control sidebar-logout-action p-2 text-app-danger"
                            title={t('common.logout')}
                        >
                            <LogOut className="w-4 h-4" />
                        </button>
                    </>
                ) : (
                    <>
                        <div className="flex items-center gap-3 px-3 pb-1 text-metadata text-app-text-secondary">
                            <div className={`h-2 w-2 shrink-0 rounded-full ${isConnected ? 'bg-app-success' : 'bg-app-danger'}`}></div>
                            <span>{isConnected ? t('common.connected_telegram') : t('common.disconnected_telegram')}</span>
                        </div>

                        <div className="flex gap-2">
                            <button
                                onClick={onSync}
                                disabled={isSyncing}
                                className={`quiet-control sidebar-sync-action flex min-h-[30px] flex-1 items-center justify-center gap-1.5 px-2 text-badge font-medium text-app-accent ${isSyncing ? 'cursor-not-allowed opacity-50' : ''}`}
                                title={i18n.t('workspace.scan')}
                            >
                                <RefreshCw className={`w-3 h-3 ${isSyncing ? 'animate-spin' : ''}`} />
                                {isSyncing ? t('common.syncing') : t('common.sync')}
                            </button>
                            <button
                                onClick={onLogout}
                                className="quiet-control sidebar-logout-action flex min-h-[30px] flex-1 items-center justify-center gap-1.5 px-2 text-badge font-medium text-app-danger"
                                title={i18n.t('common.sign_out')}
                            >
                                <LogOut className="w-3 h-3" />
                                {t('common.logout')}
                            </button>
                        </div>

                        {(bandwidth || accountingUnavailable) && <BandwidthWidget bandwidth={bandwidth} onOpen={() => window.dispatchEvent(
                            new CustomEvent('telegram-drive-open-settings', { detail: { tab: 'vpn' } }),
                        )} />}
                    </>
                )}
            </div>
        </aside>
    );
}
