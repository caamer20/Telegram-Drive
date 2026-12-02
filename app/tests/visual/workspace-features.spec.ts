import { expect, test, type Page } from '@playwright/test';
import { writeFile } from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

async function measureSearchRss(page: Page) {
    const browser = page.context().browser();
    if (!browser || browser.browserType().name() !== 'chromium' || process.platform !== 'darwin') {
        throw new Error('Search RSS measurement requires local Chromium on macOS');
    }
    const session = await browser.newBrowserCDPSession();
    const run = promisify(execFile);
    const samples: {elapsedMs: number, bytes: number, processes: number}[] = [];
    const started = performance.now();
    async function sample() {
        const { processInfo } = await session.send('SystemInfo.getProcessInfo');
        const ids = [...new Set(processInfo.map(entry => entry.id))];
        const { stdout } = await run('/bin/ps', ['-o', 'rss=', '-p', ids.join(',')]);
        const sizes = stdout.trim().split(/\s+/).map(Number);
        if (!sizes.length || sizes.some(size => !Number.isSafeInteger(size) || size <= 0)) {
            throw new Error('Chromium RSS unavailable');
        }
        samples.push({elapsedMs: Math.round(performance.now() - started),
            bytes: sizes.reduce((total, kib) => total + kib, 0) * 1024, processes: sizes.length});
    }
    await sample();
    let active = true;
    let samplingError: unknown;
    const periodic = (async () => {
        while (active) {
            await new Promise(resolve => setTimeout(resolve, 100));
            if (active) await sample();
        }
    })().catch(error => { samplingError = error; });
    return async () => {
        active = false;
        try {
            await periodic;
            if (samplingError) throw samplingError;
            await sample();
        } finally {
            await session.detach();
        }
        return {browserVersion: browser.version(), samples,
            sampledPeakBytes: Math.max(...samples.map(entry => entry.bytes))};
    };
}


async function fixture(page: Page, mode: 'hub' | 'gallery', pageSize = 256, searchPageSize = 256) {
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
                            && (!query.type || query.type==='all' || (query.type==='image'?file.file_ext==='jpg':query.type==='document'?file.file_ext==='pdf':false)));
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

test('collections, covers, tags and editable saved-search rules survive reload', async ({ page }, testInfo) => {
    await fixture(page, 'hub');
    await page.getByRole('button', { name: 'Create collection' }).click();
    await page.getByLabel('Name', { exact: true }).fill('Summer');
    await page.getByRole('combobox', { name: 'Icon', exact: true }).selectOption('plane');
    await page.getByRole('button', { name: 'Save', exact: true }).click();
    await page.getByRole('button', { name: 'All', exact: true }).click();
    await page.getByRole('button', { name: 'Select Saved photo.jpg', exact: true }).click();
    await page.getByRole('button', { name: 'Select Travel photo.jpg', exact: true }).click();
    await page.getByLabel('Choose collection', { exact: true }).selectOption({ label: 'Summer' });
    await page.getByRole('button', { name: 'Add to collection', exact: true }).click();
    await page.getByLabel('Tag name', { exact: true }).fill('Holiday');
    await page.getByRole('button', { name: 'Add tag', exact: true }).click();
    await page.getByRole('button', { name: 'Summer', exact: true }).click();
    await page.getByRole('button', { name: 'Select Travel photo.jpg', exact: true }).click();
    await page.getByRole('button', { name: 'Use as album cover' }).click();
    await expect(page.locator('[data-testid^="collection-cover-"] img')).toBeVisible();
    await page.getByLabel('Folders', { exact: true }).selectOption('saved');
    await page.getByLabel('File type', { exact: true }).selectOption('image');
    await page.getByLabel('Size', { exact: true }).selectOption('small');
    await page.getByLabel('Date', { exact: true }).selectOption('30d');
    await page.getByLabel('Tags', { exact: true }).selectOption('Holiday');
    await page.getByLabel('Tags', { exact: true }).selectOption('Work');
    await page.getByLabel('Favorites', { exact: true }).check();
    await page.getByRole('searchbox').fill('photo');
    await page.getByRole('button', { name: 'Save this search', exact: true }).click();
    const editor = page.getByRole('form', { name: 'Save this search', exact: true });
    await editor.getByLabel('Name', { exact: true }).fill('Holiday favorites');
    await editor.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Holiday favorites', exact: true })).toBeVisible();
    const saved = await page.evaluate(() => (window as any).__workspaceTest.snapshot.searches[0]);
    expect(saved).toMatchObject({ folderKey: 'saved', tags: ['Holiday', 'Work'], favoritesOnly: true, query: 'photo', filters: { type: 'image', size: 'small', date: '30d' } });
    expect(saved.collectionId).toBeTruthy();
    await page.reload();
    await page.getByRole('button', { name: 'Holiday favorites', exact: true }).click();
    await expect(page.getByLabel('Folders', { exact: true })).toHaveValue('saved');
    await expect(page.getByLabel('Date', { exact: true })).toHaveValue('30d');
    await expect(page.getByLabel('Favorites', { exact: true })).toBeChecked();
    await expect(page.getByRole('button', { name: 'Remove tag filter Holiday' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Remove tag filter Work' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Open Saved photo.jpg', exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Open Travel photo.jpg', exact: true })).toHaveCount(0);
    await page.getByRole('button', { name: 'Edit saved search Holiday favorites', exact: true }).click();
    await page.getByRole('form', { name: 'Edit saved search', exact: true }).getByLabel('Name', { exact: true }).fill('Channel photos');
    await page.getByLabel('Folders', { exact: true }).selectOption('9');
    await page.getByLabel('Favorites', { exact: true }).uncheck();
    await page.getByRole('button', { name: 'Remove tag filter Work' }).click();
    await page.getByRole('form', { name: 'Edit saved search', exact: true }).getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Channel photos', exact: true })).toBeVisible();
    const edited = await page.evaluate(() => (window as any).__workspaceTest.snapshot.searches);
    expect(edited).toHaveLength(1);
    expect(edited[0]).toMatchObject({ id: saved.id, folderKey: '9', tags: ['Holiday'], favoritesOnly: false });
    await expect(page.getByRole('button', { name: 'Open Travel photo.jpg', exact: true })).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath('workspace-collections.png'), fullPage: true });
});

test('large gallery keeps virtualization, keyboard menu and composite navigation usable', async ({ page }, testInfo) => {
    await fixture(page, 'gallery');
    const first = page.getByRole('button', { name: 'Open Photo 00000.jpg', exact: true });
    await expect(first).toBeVisible();
    expect(await page.locator('article[data-file-key]').count()).toBeLessThan(100);
    await page.getByRole('button', { name: 'Select Photo 00000.jpg', exact: true }).click();
    await first.focus();
    await first.press('End');
    await expect(page.getByRole('button', { name: 'Open Photo 04999.jpg', exact: true })).toBeFocused();
    expect(await page.locator('article[data-file-key]').count()).toBeLessThan(100);
    await page.getByRole('button', { name: 'Open Photo 04999.jpg', exact: true }).press('Home');
    await expect(first).toBeFocused();
    await page.getByLabel('Jump to month', { exact: true }).selectOption('2026-04');
    await page.getByRole('button', { name: 'Select Photo 02500.jpg', exact: true }).click();
    await expect(page.getByTestId('selected-keys')).toHaveText('saved:1,9:1');
    const menuButton = page.getByRole('button', { name: 'Actions for Photo 02500.jpg', exact: true });
    await menuButton.press('Enter');
    await expect(page.getByRole('menuitem', { name: 'Collections & tags' })).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await expect(page.getByRole('menuitem', { name: 'Open original folder' })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(menuButton).toBeFocused();
    await page.screenshot({ path: testInfo.outputPath('workspace-gallery.png') });
});

test('ordinary image opening stays paused; explicit slideshows advance after image load', async ({ page }) => {
    await page.clock.install();
    await fixture(page, 'gallery');
    await page.getByRole('button', { name: 'Open Photo 00000.jpg', exact: true }).click();
    const viewer = page.getByRole('dialog', { name: 'Image viewer', exact: true });
    await expect(viewer.getByRole('img', { name: 'Photo 00000.jpg', exact: true })).toBeVisible();
    await page.clock.fastForward(12_000);
    await expect(viewer.getByRole('img', { name: 'Photo 00000.jpg', exact: true })).toBeVisible();
    await viewer.getByRole('button', { name: 'Next' }).click();
    await expect(viewer.getByRole('img', { name: 'Photo 00001.jpg', exact: true })).toBeVisible();
    await viewer.getByRole('button', { name: 'Close', exact: true }).click();
    await page.getByRole('button', { name: 'Start slideshow fixture' }).click();
    const slideshow = page.getByRole('dialog', { name: 'Photo slideshow', exact: true });
    await expect(slideshow.getByRole('img', { name: 'Photo 00000.jpg', exact: true })).toBeVisible();
    await page.clock.fastForward(6000);
    await expect(slideshow.getByRole('img', { name: 'Photo 00001.jpg', exact: true })).toBeVisible();
});

test('narrow gallery and image fullscreen keep controls usable', async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await fixture(page, 'gallery');
    const first = page.getByRole('button', { name: 'Open Photo 00000.jpg', exact: true });
    await expect(first).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
    await first.click();
    const viewer = page.getByRole('dialog', { name: 'Image viewer', exact: true });
    await expect(viewer.getByRole('img', { name: 'Photo 00000.jpg', exact: true })).toBeVisible();
    await viewer.getByRole('button', { name: 'Fullscreen', exact: true }).click();
    await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(true);
    await page.keyboard.press('Escape');
    await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(false);
    await expect(viewer).toBeVisible();
    const target = viewer.getByTestId('photo-gesture-area');
    await target.dispatchEvent('touchstart', { touches: [{ identifier: 1, clientX: 330, clientY: 300 }] });
    await target.dispatchEvent('touchend', { changedTouches: [{ identifier: 1, clientX: 40, clientY: 305 }] });
    await expect(viewer.getByRole('img', { name: 'Photo 00001.jpg', exact: true })).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath('workspace-mobile-viewer.png') });
    await viewer.getByRole('button', { name: 'Close', exact: true }).click();
    await expect(first).toBeFocused();
});

test('library paging keeps later files available after organization and indexing', async ({ page }) => {
    await fixture(page, 'hub', 2);
    await page.getByRole('button', { name: 'All', exact: true }).click();
    const invoice = page.getByRole('button', { name: 'Open Invoice.pdf', exact: true });
    await expect(invoice).toBeVisible();
    await page.getByRole('button', { name: 'Select Invoice.pdf', exact: true }).click();
    await page.getByLabel('Tag name', { exact: true }).fill('Later page');
    await page.getByRole('button', { name: 'Add tag', exact: true }).click();
    await expect(invoice).toBeVisible();
    await expect.poll(() => page.evaluate(() => (window as any).__workspaceTest.snapshot.files.find((file: any) => file.name === 'Invoice.pdf').tags)).toContain('Later page');
    await page.getByRole('button', { name: 'Scan my folders', exact: true }).click();
    await expect(invoice).toBeVisible();
    await page.getByRole('searchbox').fill('Invoice');
    await expect(invoice).toBeVisible();
    await expect(page.getByRole('button', { name: 'Open Travel photo.jpg', exact: true })).toHaveCount(0);
    const calls = await page.evaluate(() => (window as any).__workspaceTest.calls);
    expect(calls.filter((call: any) => call.command === 'cmd_workspace_read' && call.args.cursor).length).toBeGreaterThanOrEqual(3);
    expect(calls.some((call: any) => call.command === 'cmd_workspace_mutate')).toBe(true);
    expect(calls.some((call: any) => call.command === 'cmd_workspace_index')).toBe(true);
});


test('a live-only search result remains selectable and opens its slideshow', async ({ page }) => {
    await fixture(page,'hub');
    await page.evaluate(()=>{const state=(window as any).__workspaceTest;state.liveFiles=[{...state.snapshot.files[1],id:99,key:'9:99',name:'Live photo.jpg'}];});
    await page.getByRole('searchbox').fill('Live');
    await expect(page.getByRole('button',{name:'Open Live photo.jpg',exact:true})).toBeVisible();
    await page.getByRole('button',{name:'Select Live photo.jpg',exact:true}).click();
    await expect(page.getByText('1 file selected',{exact:true})).toBeVisible();
    await page.getByRole('button',{name:'Photo slideshow',exact:true}).click();
    await expect(page.getByRole('dialog',{name:'Photo slideshow',exact:true}).getByRole('img',{name:'Live photo.jpg',exact:true})).toBeVisible();
    expect(await page.evaluate(()=>(window as any).__workspaceTest.snapshot.files.some((file:any)=>file.key==='9:99'))).toBe(false);
    await page.getByRole('dialog',{name:'Photo slideshow',exact:true}).getByRole('button',{name:'Close',exact:true}).click();
    await page.getByRole('button',{name:'Prepare offline pack',exact:true}).click();
    await expect.poll(()=>page.evaluate(()=>(window as any).__workspaceTest.calls.filter((call:any)=>call.command==='cmd_workspace_index').length)).toBe(1);
    expect(await page.evaluate(()=>(window as any).__workspaceTest.calls.find((call:any)=>call.command==='cmd_workspace_index').args.folderIds)).toEqual([9]);

});

test('workspace search loads matching pages on demand, keeps selection, and rejects a stale page', async ({ page }) => {
    await fixture(page, 'hub', 256, 1);
    const search = page.getByRole('searchbox');
    await search.fill('photo');
    await expect(page.getByRole('button', { name: 'Open Saved photo.jpg', exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Open Travel photo.jpg', exact: true })).toHaveCount(0);
    const more = page.getByRole('button', { name: 'Show more files', exact: true });
    await expect(more).toBeVisible();
    await page.getByRole('button', { name: 'Select Saved photo.jpg', exact: true }).click();

    await page.evaluate(() => { (window as any).__workspaceTest.delayNextSearchPage = true; });
    await more.click();
    await expect.poll(() => page.evaluate(() => (window as any).__workspaceTest.pendingSearchPages)).toBe(1);
    await search.fill('Invoice');
    await expect(page.getByRole('button', { name: 'Open Invoice.pdf', exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Show more files', exact: true })).toHaveCount(0);
    await expect(page.getByText('1 file selected', { exact: true })).toBeVisible();
    await expect.poll(() => page.evaluate(() => (window as any).__workspaceTest.pendingSearchPages)).toBe(0);
    await expect(page.getByRole('button', { name: 'Open Travel photo.jpg', exact: true })).toHaveCount(0);

    const searchCalls = await page.evaluate(() => (window as any).__workspaceTest.calls.filter((call: any) => call.command === 'cmd_search_local'));
    expect(searchCalls.some((call: any) => call.args.query.offset === 0)).toBe(true);
    expect(searchCalls.some((call: any) => call.args.query.offset === 1)).toBe(true);
});

test('bulk tagging applies to the displayed selection when a live search match leaves the result', async ({ page }) => {
    await fixture(page, 'hub');
    await page.getByRole('button', { name: 'Select Saved photo.jpg', exact: true }).click();
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        state.liveFiles = [{ ...state.snapshot.files[0], folder_id: 9, id: 99, key: '9:99', name: 'Live photo.jpg' }];
    });
    const search = page.getByRole('searchbox');
    await search.fill('Live');
    await page.getByRole('button', { name: 'Select Live photo.jpg', exact: true }).click();
    await expect(page.getByText('2 files selected', { exact: true })).toBeVisible();
    await search.fill('Invoice');
    await expect(page.getByRole('button', { name: 'Open Invoice.pdf', exact: true })).toBeVisible();
    await expect(page.getByText('1 file selected', { exact: true })).toBeVisible();
    await page.getByText('1 file selected', { exact: true }).click();
    await expect(page.locator('details[open] li')).toHaveText(['Saved photo.jpg']);
    await page.getByLabel('Tag name', { exact: true }).fill('Reviewed');
    await page.getByRole('button', { name: 'Add tag', exact: true }).click();
    const keys = await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        return state.calls.findLast((call: any) => call.args?.mutation?.type === 'tag')?.args.mutation.keys;
    });
    expect(keys).toEqual(['saved:42']);
});

test('the first matching library item becomes visible in a controlled large search', async ({ page }, testInfo) => {
    const files = Number(process.env.TD_WORKSPACE_MEASURE_FILES || 10000);
    if (![10000, 50000, 50001].includes(files)) throw new Error('Unsupported synthetic corpus size');
    await fixture(page, 'hub');
    await page.evaluate(count => {
        const state = (window as any).__workspaceTest;
        const example = state.snapshot.files[0];
        state.liveFiles = Array.from({length: Math.min(50000, count)}, (_, index) => ({
            ...example, key: '9:' + (1000 + index), id: 1000 + index, folder_id: 9,
            name: 'Measure ' + String(index + 1).padStart(6, '0') + '.jpg',
        }));
        state.searchLatencyMs = 20;
    }, files);
    const finishRss = process.env.TD_WORKSPACE_MEASURE_RSS === '1' ? await measureSearchRss(page) : null;
    let evidence;
    let rss;
    try {
        const started = await page.evaluate(() => performance.now());
        await page.getByRole('searchbox').fill('Measure');
        await expect(page.getByRole('button', {name:'Open Measure 000001.jpg', exact:true})).toBeVisible({timeout:45_000});
        evidence = await page.evaluate(start => {
            const state = (window as any).__workspaceTest;
            return {visibleMs:performance.now() - start,
                searchCalls:state.calls.filter((c: any) => c.command === 'cmd_search_local' && c.args.query.query === 'Measure').length};
        }, started);
    } finally {
        rss = finishRss ? await finishRss() : undefined;
    }
    const path = testInfo.outputPath('workspace-first-visible.json');
    await writeFile(path, JSON.stringify({files, fixturePageLatencyMs:20, ...evidence, rss}, null, 2));
    await testInfo.attach('workspace-first-visible', {path, contentType:'application/json'});
});

test('vault locking clears protected names from pending pages and another account can reuse the same file identity', async ({ page }) => {
    await fixture(page, 'hub', 256, 1);
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        state.liveFiles = [41,42].map(id => ({...state.snapshot.files[0], folder_id:99, id, key:'99:'+id,
            name:'Vault-only '+id+'.jpg', encryption_state:'encrypted_unlocked'}));
    });
    const search = page.getByRole('searchbox');
    await search.fill('Vault-only');
    await page.getByRole('button', {name:'Select Vault-only 41.jpg',exact:true}).click();
    await page.evaluate(() => { (window as any).__workspaceTest.holdPage = true; });
    await page.getByRole('button',{name:'Show more files',exact:true}).click();
    await expect.poll(() => page.evaluate(() => typeof (window as any).__workspaceTest.releasePage)).toBe('function');
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        state.liveFiles = [];
        state.emit('vault-locked');
    });
    await expect(page.getByRole('button',{name:'Open Vault-only 41.jpg',exact:true})).toHaveCount(0);
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        const newFile = {...state.snapshot.files[0], folder_id:99, id:41, key:'99:41', name:'Second owner.jpg'};
        state.snapshot = {...state.snapshot,ownerId:'2',files:[newFile]};
        document.dispatchEvent(new Event('visibilitychange'));
        state.releasePage();
    });
    await search.fill('Second owner');
    await expect(page.getByRole('button',{name:'Open Second owner.jpg',exact:true})).toBeVisible();
    await expect(page.getByText('1 file selected',{exact:true})).toHaveCount(0);
    await expect(page.getByRole('button',{name:/Vault-only/})).toHaveCount(0);
});

test('export shows numbered selections, verifies the direct copy and cancels the chosen pack operation', async ({ page }) => {
    await fixture(page, 'hub');
    await page.getByRole('button', { name: 'Select Saved photo.jpg', exact: true }).click();
    await page.evaluate(() => {
        const host = window as any;
        const original = host.__TAURI_INTERNALS__.invoke;
        const state = host.__workspaceTest;
        const source = state.snapshot.files[0];
        const files = Array.from({ length: 52 }, (_, index) => ({
            file: {
                ...source, id: index + 1, key: 'saved:' + (index + 1),
                name: index < 2 ? 'duplicate.jpg' : index === 51 ? 'private title sentinel' : 'photo ' + (index + 1),
                encryption_state: index === 51 ? 'encrypted_unlocked' : 'plain',
            },
            status: index === 51 ? 'unsupported' : 'ready', downloadedBytes: index === 51 ? 0 : 1024, error: null,
        }));
        const pack = { id: 'review-pack', ownerId: '1', name: 'Saved travel copies', status: 'ready', files };
        let stop: (() => void) | undefined;
        state.exports = [];
        host.__TAURI_INTERNALS__.invoke = async (command: string, args: any = {}) => {
            if (command === 'cmd_offline_packs_list') return {ownerId: '1', packs: [pack], freeBytes: 1e9, reserveBytes: 0};
            if (command === 'plugin:dialog|open') return '/chosen-directory';
            if (command === 'cmd_export_selected_files') {
                state.exports.push({ command, ...args });
                return '/chosen-directory/copies/telegram-drive-export.json';
            }
            if (command === 'cmd_verify_file_export') return new Promise(resolve => {
                state.finishCopyVerification = () => resolve([{ file: '00001-Saved photo.jpg', status: 'verified' }]);
            });
            if (command === 'cmd_export_offline_pack') {
                state.exports.push({ command, ...args });
                if (state.exports.filter((record: any) => record.command === command).length === 1) {
                    return new Promise((_resolve, reject) => { stop = () => reject('CANCELLED'); });
                }
                throw new Error('INSUFFICIENT_SPACE');
            }
            if (command === 'cmd_cancel_file_export') { state.exports.push({ command, ...args }); stop?.(); return; }
            return original(command, args);
        };
    });
    await page.getByRole('button', { name: 'Prepare offline pack', exact: true }).click();
    const panel = page.getByRole('region', { name: 'Offline trip packs' });
    const selected = panel.getByRole('button', { name: /Export file copies/ }).first();
    await selected.click();
    await expect.poll(() => page.evaluate(() => typeof (window as any).__workspaceTest.finishCopyVerification)).toBe('function');
    await expect(panel.getByRole('status')).toHaveText('Verifying file');
    await expect(panel.getByRole('button', { name: 'Cancel', exact: true })).toHaveCount(0);
    await page.evaluate(() => (window as any).__workspaceTest.finishCopyVerification());
    await expect(panel.getByRole('button', { name: 'Open 00001-Saved photo.jpg' })).toBeVisible();
    const pack = panel.getByRole('article').filter({ hasText: 'Saved travel copies' });
    await pack.getByText('52 files selected', { exact: true }).click();
    const list = pack.locator('details ol');
    await expect(list.getByRole('listitem')).toHaveCount(50);
    await pack.getByRole('button', { name: 'Show more files' }).click();
    await expect(list.getByRole('listitem')).toHaveCount(52);
    await expect(list.getByRole('listitem').last()).toHaveText('Protected');
    await expect(list).not.toContainText('private title sentinel');
    await expect(pack.getByText('Copies with the same name will be numbered.')).toBeVisible();
    const exportPack = pack.getByRole('button', { name: /Export file copies/ });
    await exportPack.click();
    await pack.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(exportPack).toBeEnabled();
    await expect(pack.getByRole('alert')).toHaveCount(0);
    const operations = await page.evaluate(() => (window as any).__workspaceTest.exports);
    expect(operations).toEqual([
        { command: 'cmd_export_selected_files', ownerId: '1', keys: ['saved:42'], id: expect.any(String), destination: '/chosen-directory' },
        { command: 'cmd_export_offline_pack', ownerId: '1', packId: 'review-pack', id: expect.any(String), destination: '/chosen-directory' },
        { command: 'cmd_cancel_file_export', ownerId: '1', id: operations[1].id },
    ]);
    await exportPack.click();
    await expect(pack.getByRole('alert')).toBeVisible();
});
