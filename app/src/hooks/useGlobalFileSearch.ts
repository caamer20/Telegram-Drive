import { usePagedFileSearch } from './usePagedFileSearch';
import { invoke } from '@tauri-apps/api/core';
import { normalizeListedFile } from '../services/fileListRefresh';
import { useRef } from 'react';
import { type LocalSearchQuery, type LocalSearchReply } from '../services/localSearch';
import type { WorkspaceFile } from '../services/workspace';
import type { FileSearchFilters } from '../services/fileSearch';

export function useLocalFileSearch(query: LocalSearchQuery, ownerId: string | null, enabled: boolean, metadataVersion?: unknown) {
    const metadata = useRef({ value: metadataVersion, revision: 0 });
    if (metadata.current.value !== metadataVersion) metadata.current = { value: metadataVersion, revision: metadata.current.revision + 1 };
    const key = ownerId && enabled ? JSON.stringify([ownerId, query, metadata.current.revision]) : null;
    type Cursor = { offset: number; indexId: string; total: number };
    const search = usePagedFileSearch<Cursor, WorkspaceFile>(key, async (cursor, current) => {
        const deadline = Date.now() + 12 * 60_000;
        for (let attempt = 0; ; attempt++) {
            try {
                if (!ownerId || !current()) throw new Error('ACCOUNT_CHANGED');
                const offset = cursor?.offset ?? 0;
                const page = await invoke<LocalSearchReply>('cmd_search_local', {
                    ownerId,
                    query: { ...query, offset, limit: 256, indexId: cursor?.indexId },
                });
                if (!current()) throw new Error('SEARCH_CHANGED');
                if (cursor && (page.indexId !== cursor.indexId || page.total !== cursor.total)) throw new Error('SEARCH_CHANGED');
                const end = offset + page.files.length;
                if ((page.nextOffset !== null && (page.nextOffset !== end || !page.files.length))
                    || (page.nextOffset === null && end !== page.total)) throw new Error('SEARCH_CHANGED');
                const next = page.nextOffset === null ? null : { offset: page.nextOffset, indexId: page.indexId, total: page.total };
                return { files: page.files.map(file => ({ ...file, ...normalizeListedFile(file) })), next, total: page.total, complete: page.complete, offline: page.offline };
            } catch (error) {
                const building = String(error).includes('INVENTORY_BUILDING');
                if (!building || !current() || Date.now() >= deadline || attempt >= 600) throw error;
                await new Promise(resolve => window.setTimeout(resolve, 2000));
            }
        }
    });
    const reply = search.total === undefined ? undefined : {
        total: search.total,
        complete: search.complete,
        offline: search.offline,
    };
    return {
        results: search.results,
        isSearching: search.busy,
        reply,
        error: search.error,
        more: search.more,
        loadMore: search.request,
    };
}
export function useGlobalFileSearch(query: string, filters: FileSearchFilters, ownerId: string | null) {
    const term = query.trim();
    const key = ownerId && filters.scope === 'all' ? JSON.stringify([ownerId, term, filters]) : null;
    type Cursor = { offset: number; indexId: string; total: number };
    return usePagedFileSearch<Cursor>(key, async (cursor, current) => {
        const deadline = Date.now() + 12 * 60_000;
        for (;;) {
            try {
                const page = await invoke<LocalSearchReply>('cmd_search_local', { ownerId, query: {
                    ...filters, query: term, limit: 256, offset: cursor?.offset ?? 0, indexId: cursor?.indexId,
                } });
                if (cursor && (cursor.indexId !== page.indexId || cursor.total !== page.total)) throw new Error('SEARCH_CHANGED');
                const end = (cursor?.offset ?? 0) + page.files.length;
                if (page.nextOffset !== null && (page.nextOffset !== end || !page.files.length)) throw new Error('SEARCH_CHANGED');
                if (page.nextOffset === null && end !== page.total) throw new Error('SEARCH_CHANGED');
                const next = page.nextOffset === null ? null : { offset: page.nextOffset, indexId: page.indexId, total: page.total };
                return { files: page.files.map(normalizeListedFile), next, total: page.total, complete: page.complete, offline: page.offline };
            } catch (error) {
                if (!String(error).includes('INVENTORY_BUILDING') || !current() || Date.now() >= deadline) throw error;
                await new Promise(resolve => window.setTimeout(resolve, 2000));
                if (!current()) throw error;
            }
        }
    });
}
