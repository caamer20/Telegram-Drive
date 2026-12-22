import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import type { TelegramFile } from '../types';

interface SearchPage<Cursor, File extends TelegramFile = TelegramFile> {
    files: File[];
    next: Cursor | null;
    complete: boolean;
    offline?: boolean;
    total?: number;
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
};
const idle: SearchView = { key: null, results: [], busy: false, error: false, more: false, complete: false };
const resultKey = (file: TelegramFile) => JSON.stringify([file.folder_id ?? null, file.id]);

export function usePagedFileSearch<Cursor, File extends TelegramFile = TelegramFile>(
    key: string | null,
    readPage: (cursor: Cursor | null, current: () => boolean) => Promise<SearchPage<Cursor, File>>,
) {
    const [view, setView] = useState<SearchView<File>>({ ...idle, results: [] });
    const read = useRef(readPage);
    read.current = readPage;
    const currentKey = useRef(key);
    currentKey.current = key;
    const action = useRef<() => void>(() => {});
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
        let next: Cursor | null = null;
        const rows = new Map<string, File>();
        currentRows.current = rows;
        const load = async () => {
            if (pending || currentKey.current !== key) return;
            const ticket = generation;
            const current = () => ticket === generation && currentKey.current === key;
            pending = true;
            setView(prev => ({ ...prev, key, busy: true, error: false }));
            try {
                const page = await read.current(next, current);
                if (!current()) return;
                for (const file of page.files) rows.set(resultKey(file), file);
                next = page.next;
                setView({ key, results: [...rows.values()], busy: false, error: false,
                    more: next !== null, complete: page.complete, offline: page.offline, total: page.total });
            } catch (error) {
                if (!current()) return;
                if (String(error).includes('SEARCH_CHANGED') || String(error).includes('ACCOUNT_CHANGED')) {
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
        let disposed = false;
        const refresh = () => {
            if (disposed || currentKey.current !== key) return;
            clearTimeout(timer);
            reset();
            timer = window.setTimeout(action.current, 0);
        };
        const listeners = ['vault-locked', 'vault-unlocked', 'file-inventory-changed'].map(event => listen(event, refresh));
        return () => {
            disposed = true;
            generation++;
            clearTimeout(timer);
            action.current = () => {};
            currentRows.current = null;
            listeners.forEach(value => void value.then(dispose => dispose()).catch(() => undefined));
        };
    }, [key]);
    const visible: SearchView<File> = key && view.key === key ? view : { ...idle, results: [] as File[], busy: Boolean(key) };
    return { ...visible, enabled: key !== null, request: () => action.current(), updateResult };
}
