import type { Page } from '@playwright/test';

export async function workspaceFixture(page: Page, mode: 'hub' | 'gallery', pageSize = 256, searchPageSize = 256) {
    await page.addInitScript(({ pageSize, searchPageSize }) => {
        const oneDay = 86_400_000;
        const file = (id: number, folder: number | null, name: string) => ({
            id, folder_id: folder, key: `${folder ?? 'saved'}:${id}`, name,
            size: 1024, sizeStr: '1 KB', created_at: new Date(Date.now() - oneDay).toISOString(),
            folderName: folder === null ? 'Saved Messages' : 'Travel', tags: ['Work', 'Receipt'], collectionIds: [],
            mime_type: 'image/jpeg', file_ext: 'jpg', encryption_state: 'plain', is_favorite: folder === null,
        });
        let nextId = 1;
        const callbacks = new Map<number, (value: unknown) => void>();
        const listeners = new Map<number, { event: string; handler: number }>();
        const initial = { ownerId: '1', collections: [], searches: [], scans: [], files: [file(42, null, 'Saved photo.jpg'), file(42, 9, 'Travel photo.jpg'), { ...file(7, 9, 'Invoice.pdf'), mime_type: 'application/pdf', file_ext: 'pdf' }] };
        const state = {
            snapshot: JSON.parse(localStorage.getItem('workspace-ui-test') || JSON.stringify(initial)),
            liveFiles: [] as any[],
            calls: [] as { command: string; args: any }[],
            delayNextSearchPage: false,
            searchLatencyMs: 0,
            pendingSearchPages: 0,
            holdPage: false,
            releasePage: undefined as (() => void) | undefined,
            emit(event: string) {
                for (const [id, listener] of listeners) {
                    if (listener.event === event) callbacks.get(listener.handler)?.({event, id, payload:null});
                }
            },
            galleryFiles: Array.from({ length: 5000 }, (_, index) => ({
                ...file(index % 2500 + 1, index < 2500 ? null : 9, `Photo ${String(index).padStart(5, '0')}.jpg`),
                created_at: new Date(Date.UTC(2026, 8 - Math.floor(index / 500), 15, 12)).toISOString(),
            })),
        };
        const pages = new Map<string, typeof initial>();
        const pageReply = (cursor?: string) => {
            const id = cursor?.split(':')[0] ?? crypto.randomUUID();
            const offset = cursor ? Number(cursor.split(':')[1]) : 0;
            if (!cursor) pages.set(id, structuredClone(state.snapshot));
            const snapshot = pages.get(id)!;
            const nextOffset = offset + pageSize;
            const nextCursor = nextOffset < snapshot.files.length ? `${id}:${nextOffset}` : null;
            if (!nextCursor) pages.delete(id);
            return { ...structuredClone(snapshot), files: structuredClone(snapshot.files.slice(offset, nextOffset)), nextCursor, totalFiles: snapshot.files.length };
        };
        const image = `data:image/svg+xml,${encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600"><rect width="800" height="600" fill="#1e3a5f"/><circle cx="400" cy="300" r="170" fill="#58a6cc"/></svg>')}`;
        Object.assign(window, {
            __workspaceTest: state,
            __TAURI_OS_PLUGIN_INTERNALS__: { os_type: 'macos', platform: 'macos', arch: 'aarch64', version: '15', family: 'unix' },
            __TAURI_INTERNALS__: {
                metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
                transformCallback(callback: (value: unknown) => void) { const id = nextId++; callbacks.set(id, callback); return id; },
                unregisterCallback: (id: number) => callbacks.delete(id),
                convertFileSrc: (path: string) => path,
                invoke: async (command: string, args: any = {}) => {
                    state.calls.push({ command, args });
                    if (command === 'plugin:event|listen') { const id = nextId++; listeners.set(id, {event:args.event,handler:args.handler}); return id; }
                    if (command === 'plugin:event|unlisten') { listeners.delete(args.eventId); return; }
                    if (command === 'plugin:store|load') return 'settings';
                    if (command === 'plugin:store|get') return [undefined, false];
                    if (command.startsWith('plugin:store|')) return;
                    if (command === 'cmd_workspace_account') return state.snapshot.ownerId;
                    if (command === 'cmd_workspace_asset') return image;
                    if (command === 'cmd_workspace_cancel_asset') return;
                    if (command === 'cmd_workspace_index') { state.snapshot.files=[...state.snapshot.files,...state.liveFiles.filter(file=>args.folderIds.includes(file.folder_id))];state.liveFiles=[];return pageReply(); }
                    if (command === 'cmd_workspace_read') return pageReply(args.cursor);
                    if (command === 'cmd_search_local') {
                        if (state.searchLatencyMs) await new Promise(resolve => setTimeout(resolve, state.searchLatencyMs));
                        const query=args.query;
                        const files=[...state.snapshot.files,...state.liveFiles].filter((file:any)=>(!query.query || file.name.toLowerCase().includes(query.query.toLowerCase()))
                            && (!query.folderKey || query.folderKey===String(file.folder_id??'saved')) && (!query.collectionId || file.collectionIds.includes(query.collectionId))
                            && (!query.favoritesOnly || file.is_favorite) && (query.tags??[]).every((tag:string)=>file.tags.some((value:string)=>value.toLowerCase()===tag.toLowerCase()))
                            && (!query.type || query.type==='all' || (query.type==='image'?['jpg', 'heic'].includes(file.file_ext):query.type==='document'?file.file_ext==='pdf':query.type==='video'?file.file_ext==='mp4':false)));
                        if ((query.offset ?? 0) > 0 && state.holdPage) {
                            state.holdPage = false;
                            await new Promise<void>(resolve => { state.releasePage = resolve; });
                        }
                        if ((query.offset ?? 0) > 0 && state.delayNextSearchPage) {
                            state.delayNextSearchPage = false;
                            state.pendingSearchPages++;
                            await new Promise(resolve => setTimeout(resolve, 200));
                            state.pendingSearchPages--;
                        }
                        const offset = query.offset ?? 0;
                        const page = structuredClone(files.slice(offset, offset + Math.min(query.limit ?? 256, searchPageSize)));
                        const nextOffset = offset + page.length < files.length ? offset + page.length : null;
                        return {files:page,total:files.length,indexId:'fixture',nextOffset,indexed:true,complete:true,offline:false};
                    }

                    if (command === 'cmd_workspace_mutate') {
                        const mutation = args.mutation;
                        if (mutation.type === 'save_collection') state.snapshot.collections = [...state.snapshot.collections.filter((item: any) => item.id !== mutation.collection.id), mutation.collection];
                        if (mutation.type === 'remove_collection') {
                            state.snapshot.collections = state.snapshot.collections.filter((item: any) => item.id !== mutation.id);
                            state.snapshot.files.forEach((file: any) => { file.collectionIds = file.collectionIds.filter((id: string) => id !== mutation.id); });
                        }
                        if (mutation.type === 'assign') state.snapshot.files.filter((file: any) => mutation.keys.includes(file.key)).forEach((file: any) => {
                            file.collectionIds = mutation.add ? [...new Set([...file.collectionIds, mutation.collection])] : file.collectionIds.filter((id: string) => id !== mutation.collection);
                        });
                        if (mutation.type === 'tag') state.snapshot.files.filter((file: any) => mutation.keys.includes(file.key)).forEach((file: any) => {
                            file.tags = mutation.add ? [...new Set([...file.tags, mutation.tag])] : file.tags.filter((tag: string) => tag !== mutation.tag);
                        });
                        if (mutation.type === 'save_search') state.snapshot.searches = [...state.snapshot.searches.filter((item: any) => item.id !== mutation.search.id), mutation.search];
                        if (mutation.type === 'remove_search') state.snapshot.searches = state.snapshot.searches.filter((item: any) => item.id !== mutation.id);
                        if (mutation.type === 'favorite') state.snapshot.files.find((file: any) => file.key === mutation.key).is_favorite = mutation.value;
                        localStorage.setItem('workspace-ui-test', JSON.stringify(state.snapshot));
                        return pageReply();
                    }
                    if (command === 'cmd_playback_read') return { ownerId: '1', items: [], queue: [], preferences: { volume: 1, speed: 1 } };
                    return null;
                },
            },
        });
    }, { pageSize, searchPageSize });
    await page.route('**/__workspace_browser**', route => route.fulfill({
        contentType: 'text/html', body: '<!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1" /></head><body><div id="workspace-browser-fixture"></div><script type="module">import RefreshRuntime from "/@react-refresh";RefreshRuntime.injectIntoGlobalHook(window);window.$RefreshReg$=()=>{};window.$RefreshSig$=()=>(type)=>type;window.__vite_plugin_react_preamble_installed__=true;</script><script type="module" src="/src/components/dev/WorkspaceBrowserFixture.tsx"></script></body></html>',
    }));
    await page.goto(`/__workspace_browser?mode=${mode}`);
}
