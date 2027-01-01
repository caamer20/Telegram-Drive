import { invoke } from '@tauri-apps/api/core';
import type { TelegramFile } from '../types';
import { DEFAULT_SEARCH_FILTERS, type FileSearchFilters } from './fileSearch';
import { normalizeListedFile } from './fileListRefresh';

export interface WorkspaceFile extends TelegramFile {
    key: string;
    folder_id: number | null;
    folderName: string;
    tags: string[];
    collectionIds: string[];
}
export interface Collection { id: string; name: string; color: string; icon: string; coverKey: string | null }
export interface SavedSearch {
    id: string; name: string; query: string; filters: FileSearchFilters; tags: string[];
    folderKey?: string | null; collectionId?: string | null; favoritesOnly?: boolean;
}
export interface WorkspaceSnapshot {
    ownerId: string;
    files: WorkspaceFile[];
    collections: Collection[];
    searches: SavedSearch[];
    scans: { folderId: number | null; folderName: string; complete: boolean; updatedAt: number }[];
}
export type WorkspaceMutation =
    | { type: 'save_collection'; collection: Collection }
    | { type: 'remove_collection'; id: string }
    | { type: 'assign'; keys: string[]; collection: string; add: boolean }
    | { type: 'tag'; keys: string[]; tag: string; add: boolean }
    | { type: 'save_search'; search: SavedSearch }
    | { type: 'remove_search'; id: string }
    | { type: 'favorite'; key: string; value: boolean };

function normalize(snapshot: WorkspaceSnapshot, ownerId: string): WorkspaceSnapshot {
    if (snapshot.ownerId !== ownerId) throw new Error('ACCOUNT_CHANGED');
    return { ...snapshot,
        files: snapshot.files.map(file => ({ ...file, ...normalizeListedFile(file) })),
        searches: snapshot.searches.map(search => ({ ...search,
            filters: { ...DEFAULT_SEARCH_FILTERS, ...search.filters }, tags: search.tags ?? [],
            folderKey: search.folderKey ?? null, collectionId: search.collectionId ?? null,
            favoritesOnly: search.favoritesOnly ?? false,
        })),
    };
}
interface WorkspacePage extends WorkspaceSnapshot { nextCursor?: string | null; totalFiles?: number }
function checkSession(current: () => boolean) {
    if (!current()) throw new Error('WORKSPACE_SESSION_RETIRED');
}
async function collectPages(ownerId: string, first: WorkspacePage, current: () => boolean): Promise<WorkspaceSnapshot> {
    checkSession(current);
    const snapshot = normalize(first, ownerId);
    let cursor = first.nextCursor;
    const seen = new Set<string>();
    while (cursor) {
        if (seen.has(cursor)) throw new Error('WORKSPACE_PAGE_INVALID');
        seen.add(cursor);
        const page = await invoke<WorkspacePage>('cmd_workspace_read', { ownerId, cursor, limit: 256 });
        checkSession(current);
        if (page.ownerId !== ownerId || (first.totalFiles !== undefined && page.totalFiles !== first.totalFiles)) throw new Error('ACCOUNT_CHANGED');
        if (page.nextCursor && page.files.length === 0) throw new Error('WORKSPACE_PAGE_INVALID');
        snapshot.files.push(...normalize(page, ownerId).files);
        cursor = page.nextCursor;
    }
    if (first.totalFiles !== undefined && snapshot.files.length !== first.totalFiles) throw new Error('WORKSPACE_PAGE_INVALID');
    return snapshot;
}
async function freshWorkspace(ownerId: string, current: () => boolean): Promise<WorkspaceSnapshot> {
    for (let attempt = 0; ; attempt++) {
        checkSession(current);
        try { return await collectPages(ownerId, await invoke<WorkspacePage>('cmd_workspace_read', { ownerId, limit: 256 }), current); }
        catch (error) { if (attempt > 0 || !String(error).includes('WORKSPACE_PAGE_EXPIRED')) throw error; }
    }
}
const mutations = new Map<string, Promise<WorkspaceSnapshot>>();
export async function readWorkspace(ownerId: string, current: () => boolean): Promise<WorkspaceSnapshot> {
    await mutations.get(ownerId)?.catch(() => undefined);
    return freshWorkspace(ownerId, current);
}
export function mutateWorkspace(ownerId: string, mutation: WorkspaceMutation, current: () => boolean): Promise<WorkspaceSnapshot> {
    const operation = (mutations.get(ownerId) ?? Promise.resolve()).catch(() => undefined)
        .then(async () => {
            // A queued command may outlive the account or vault session that requested it.
            checkSession(current);
            return collectPages(ownerId, await invoke<WorkspacePage>('cmd_workspace_mutate', { ownerId, mutation }), current);
        });
    mutations.set(ownerId, operation);
    void operation.finally(() => { if (mutations.get(ownerId) === operation) mutations.delete(ownerId); }).catch(() => undefined);
    return operation;
}
export async function indexWorkspace(ownerId: string, folderIds: (number | null)[], current: () => boolean): Promise<WorkspaceSnapshot> {
    checkSession(current);
    return collectPages(ownerId, await invoke<WorkspacePage>('cmd_workspace_index', { ownerId, folderIds }), current);
}
export function savedSearchFolder(search: SavedSearch): number | null | 'all' | 'unavailable' {
    if (search.folderKey === 'saved') return null;
    if (search.folderKey == null) return 'all';
    const id = Number(search.folderKey);
    return Number.isSafeInteger(id) && id > 0 && String(id) === search.folderKey ? id : 'unavailable';
}
export function workspaceFileKey(file: Pick<TelegramFile, 'id' | 'folder_id'>, fallback: number | null = null): string {
    const folder = file.folder_id === undefined ? fallback : file.folder_id;
    return `${folder === null ? 'saved' : folder}:${file.id}`;
}
function timelineMonth(file: TelegramFile): string {
    const date = new Date(file.created_at || '');
    return Number.isFinite(date.valueOf()) ? `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}` : 'unknown';
}
export function groupTimeline(files: WorkspaceFile[]): { month: string; files: WorkspaceFile[] }[] {
    const groups = new Map<string, WorkspaceFile[]>();
    for (const file of [...files].sort((a, b) => (Date.parse(b.created_at || '') || 0) - (Date.parse(a.created_at || '') || 0))) {
        const month = timelineMonth(file);
        const group = groups.get(month);
        if (group) group.push(file);
        else groups.set(month, [file]);
    }
    return [...groups].map(([month, files]) => ({ month, files }));
}

export const ORGANIZE_FILES_EVENT = 'workspace-organize-files';
export function requestFileOrganization(file: TelegramFile, folder: number | null): void {
    window.dispatchEvent(new CustomEvent(ORGANIZE_FILES_EVENT, { detail: { keys: [workspaceFileKey(file, folder)] } }));
}
