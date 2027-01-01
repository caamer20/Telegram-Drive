import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import type { TelegramFile } from '../types';

interface SearchPage<Cursor, File extends TelegramFile = TelegramFile> {
    files: File[];
    next: Cursor | null;
    complete: boolean;
    offline?: boolean;
    total?: number;
    indexId?: string;
}
type SearchView<File extends TelegramFile = TelegramFile> = {
    key: string | null;
    results: File[];
    busy: boolean;
    error: boolean;
    more: boolean;
    complete: boolean;
    offline?: boolean;
    total?: number;
    indexId?: string;
};
const idle: SearchView = { key: null, results: [], busy: false, error: false, more: false, complete: false };
const resultKey = (file: TelegramFile) => JSON.stringify([file.folder_id ?? null, file.id]);

export function usePagedFileSearch<Cursor, File extends TelegramFile = TelegramFile>(
    key: string | null,
    readPage: (cursor: Cursor | null, current: () => boolean, resumeIndex?: string) => Promise<SearchPage<Cursor, File>>,
    resumeIndex?: string,
    suspended = false,
) {
    const [view, setView] = useState<SearchView<File>>({ ...idle, results: [] });
    const read = useRef(readPage);
    read.current = readPage;
    // This is a one-shot hint for mounting an existing result set. Clearing a
    // completed return must not change the query key or cause another search.
    const resume = useRef(resumeIndex);
    resume.current = resumeIndex;
    const currentKey = useRef(key);
    currentKey.current = key;
    const action = useRef<() => void>(() => {});
    const setSuspended = useRef<(hidden: boolean) => void>(() => {});
    const currentRows = useRef<Map<string, File> | null>(null);
    const updateResult = useCallback((file: File, patch: Partial<Pick<File, 'is_favorite' | 'is_pinned'>>) => {
        const rows = currentRows.current;
        const id = resultKey(file);
        // A new account, inventory generation or query may reuse both IDs.
        // Only patch the exact row that initiated the completed operation.
        if (!rows || rows.get(id) !== file) return;
        rows.set(id, { ...file, ...patch });
        const results = [...rows.values()];
        setView(previous => ({ ...previous, results }));
    }, []);

    useEffect(() => {
        if (!key) { setView({ key: null, results: [], busy: false, error: false, more: false, complete: false }); return; }
        let generation = 0;
        let pending = false;
        let hidden = false;
        let deferred = false;
        let next: Cursor | null = null;
        let firstIndex = resume.current;
        const rows = new Map<string, File>();
        currentRows.current = rows;
        const load = async () => {
            if (pending || currentKey.current !== key) return;
            if (hidden) {
                deferred = true;
                return;
            }
            const ticket = generation;
            const current = () => ticket === generation && currentKey.current === key;
            pending = true;
            setView(prev => ({ ...prev, key, busy: true, error: false }));
            try {
                let page: SearchPage<Cursor, File>;
                try {
                    page = await read.current(next, current, firstIndex);
                } catch (error) {
                    // A retired inventory cannot be resumed. Retry just its
                    // first page, with a new generation and no stale rows.
                    if (!current() || !firstIndex || next !== null || !String(error).includes('SEARCH_CHANGED')) throw error;
                    firstIndex = undefined;
                    page = await read.current(null, current);
                }
                if (!current()) return;
                firstIndex = undefined;
                for (const file of page.files) rows.set(resultKey(file), file);
                next = page.next;
                setView({ key, results: [...rows.values()], busy: false, error: false,
                    more: next !== null, indexId: page.indexId, complete: page.complete, offline: page.offline, total: page.total });
            } catch (error) {
                if (!current()) return;
                if (String(error).includes('SEARCH_CHANGED') || String(error).includes('ACCOUNT_CHANGED')) {
                    firstIndex = undefined;
                    next = null;
                    rows.clear();
                }
                setView(prev => ({ ...prev, results: [...rows.values()], busy: false, error: true, complete: false }));
            } finally {
                if (current()) pending = false;
            }
        };
        const reset = () => {
            generation++;
            pending = false;
            next = null;
            rows.clear();
            setView({ key, results: [], busy: true, error: false, more: false, complete: false });
        };
        reset();
        action.current = () => { void load(); };
        let timer = window.setTimeout(action.current, 350);
        // Retain completed pages and their cursor across Home. An invalidation still
        // drops stale rows immediately, but the replacement read waits until Back.
        setSuspended.current = value => {
            hidden = value;
            if (hidden && pending) {
                generation++;
                pending = false;
                deferred = true;
            }
            if (!hidden && deferred) {
                deferred = false;
                clearTimeout(timer);
                void load();
            }
        };
        let disposed = false;
        const refresh = () => {
            if (disposed || currentKey.current !== key) return;
            clearTimeout(timer);
            firstIndex = undefined;
            reset();
            timer = window.setTimeout(action.current, 0);
        };
        const listeners = ['vault-locked', 'vault-unlocked', 'file-inventory-changed'].map(event => listen(event, refresh));
        return () => {
            disposed = true;
            generation++;
            clearTimeout(timer);
            action.current = () => {};
            setSuspended.current = () => {};
            currentRows.current = null;
            listeners.forEach(value => void value.then(dispose => dispose()).catch(() => undefined));
        };
    }, [key]);
    useEffect(() => { setSuspended.current(suspended); }, [key, suspended]);
    const visible: SearchView<File> = key && view.key === key ? view : { ...idle, results: [] as File[], busy: Boolean(key) };
    return { ...visible, enabled: key !== null, request: () => action.current(), updateResult };
}
