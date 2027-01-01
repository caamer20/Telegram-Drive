import { expect, test, type Page } from '@playwright/test';
import { workspaceFixture } from './workspace-fixture';
import { desktopFixture, nativeCalls } from './desktop-fixture';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const searches = (page: Page) => page.evaluate(() => (window as any).__workspaceTest.snapshot.searches);

test('Show in folder and Back restore the exact saved message and rule page across duplicate IDs', async ({ page }) => {
    await page.clock.install();
    await desktopFixture(page);
    await page.goto('/');
    await page.evaluate(() => {
        const host = window as any;
        const state = host.__desktopTest;
        state.searchDuplicateIds = true;
        state.searchPageSize = 1;
        const invoke = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command: string, args: any) => {
            const result = await invoke(command, args);
            if (command === 'cmd_workspace_read') return { ...result, searches: [{
                id: 'holiday', name: 'Holiday rule', query: 'Holiday', filters: {scope: 'all', date: '7d'}, tags: [],
            }] };
            if (command === 'cmd_search_local') {
                if (state.changed && args.query.indexId) throw new Error('SEARCH_CHANGED');
                if (!args.query.indexId) state.window = 'window-' + Math.floor(Date.now() / 1000);
                return { ...result, indexId: state.changed ? 'different-index' : state.window,
                    files: result.files.map((item: any) => ({ ...item, key: (item.folder_id ?? 'saved') + ':' + item.id })) };
            }
            return result;
        };
    });
    await button(page, 'Smart folders').click();
    await button(page, 'Holiday rule').click();
    await button(page, 'Show more files').click();
    const hub = page.getByTestId('workspace-hub');
    const reveal = async () => {
        await button(page, 'Actions for Holiday saved photo.jpg').click();
        await page.getByRole('menuitem', { name: 'Show in folder' }).click();
        await expect(hub).toBeHidden();
        await expect(button(page, 'Back to results')).toBeVisible();
        await expect(page.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
    };
    await reveal();
    expect((await nativeCalls(page, 'cmd_get_files')).at(-1)?.args.folderId).toBeNull();
    const calls = (await nativeCalls(page, 'cmd_search_local')).length;
    const original = (await nativeCalls(page, 'cmd_search_local')).at(-1)?.args.query.indexId;
    await page.clock.fastForward(3500);
    await page.evaluate(() => (window as any).__desktopTest.emit('file-inventory-changed', {}));
    await button(page, 'Back to results').click();
    await expect(button(page, 'Open Holiday saved photo.jpg')).toBeFocused();
    await expect(button(page, 'Holiday rule')).toHaveAttribute('aria-pressed', 'true');
    const later = (await nativeCalls(page, 'cmd_search_local')).slice(calls);
    expect(later.map(({ args }) => args.query.offset)).toEqual([0, 1]);
    expect(later.map(({ args }) => args.query.indexId)).toEqual([original, original]);
    await reveal();
    await page.evaluate(() => { (window as any).__desktopTest.changed = true; });
    await button(page, 'Back to results').click();
    await expect(page.getByText('Search results changed. Showing the latest matches.')).toBeVisible();
    await expect(button(page, 'Open Holiday folder photo.jpg')).toBeFocused();
    await expect(button(page, 'Show more files')).toBeVisible();
    const restart = (await nativeCalls(page, 'cmd_search_local')).slice(-2);
    expect(restart.map(({ args }) => [args.query.offset, args.query.indexId])).toEqual([[0, original], [0, undefined]]);

    // A new launch discards the suspended smart folder. Only Back should resume it.
    await hub.getByRole('button', {name: 'Actions for Holiday folder photo.jpg', exact: true}).click();
    await page.getByRole('menuitem', { name: 'Show in folder' }).click();
    await expect(button(page, 'Back to results')).toBeVisible();
    await button(page, 'Gallery').click();
    await expect(hub.getByLabel('Gallery size', { exact: true })).toBeVisible();
    await expect(button(page, 'Back to results')).toHaveCount(0);
});

test('a smart folder stays live, distinguishes duplicate IDs and edits the same saved search', async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await page.evaluate(() => {
        const snapshot = (window as any).__workspaceTest.snapshot;
        snapshot.files = snapshot.files.slice(0, 2).map((item: any) => ({
            ...item, is_favorite: true, file_ext: 'pdf', mime_type: 'application/pdf',
            name: item.folder_id === null ? 'Saved invoice.pdf' : 'Travel invoice.pdf',
        }));
        localStorage.setItem('workspace-ui-test', JSON.stringify(snapshot));
    });
    await page.reload();
    await button(page, 'Smart folders').click();
    await button(page, 'Recent documents').click();
    await expect(page.getByLabel('Date', { exact: true })).toHaveValue('30d');
    await page.getByLabel('Folders', { exact: true }).selectOption('saved');
    await page.getByLabel('Tags', { exact: true }).selectOption('Work');
    await page.getByLabel('Favorites', { exact: true }).check();
    await page.getByLabel('Smart folder name').fill('My invoices');
    await expect(button(page, 'Open Saved invoice.pdf')).toBeVisible();
    await expect(button(page, 'Open Travel invoice.pdf')).toHaveCount(0);
    await button(page, 'Save rule').click();
    await button(page, 'Select Saved invoice.pdf').click();
    await page.getByLabel('Tag name', { exact: true }).fill('Work');
    await button(page, 'Remove tag').click();
    await expect(button(page, 'Open Saved invoice.pdf')).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => (window as any).__workspaceTest.snapshot.files[0].tags)).not.toContain('Work');
    const [original] = await searches(page);
    expect(original).toMatchObject({ name: 'My invoices', folderKey: 'saved', favoritesOnly: true,
        tags: ['Work'], filters: { type: 'document', date: '30d' } });
    await page.reload();
    await page.evaluate(() => {
        const host = window as any;
        host.__workspaceTest.liveFiles = [{...host.__workspaceTest.snapshot.files[0], id: 43, key: 'saved:43',
            tags: ['Work'], name: 'New invoice.pdf'}];
        const invoke = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command: string, args: unknown) => {
            const reply = await invoke(command, args);
            return command === 'cmd_search_local' ? { ...reply, offline: true, complete: false } : reply;
        };
    });
    await button(page, 'Smart folders').click();
    await button(page, 'My invoices').click();
    await expect(button(page, 'Open New invoice.pdf')).toBeVisible();
    await expect(page.getByText(/partial inventory.*Offline/i)).toBeVisible();
    await button(page, 'Edit rule').click();
    await page.getByLabel('Smart folder name').fill('Reports');
    await button(page, 'Save rule').click();
    await expect.poll(() => searches(page)).toEqual([{ ...original, name: 'Reports' }]);
    await button(page, 'Duplicate rule').click();
    await page.getByLabel('Smart folder name').fill('Reports copy');
    await button(page, 'Save rule').click();
    await expect.poll(() => searches(page)).toHaveLength(2);
    const copy = (await searches(page))[1];
    expect(copy.id).not.toBe(original.id);
    await button(page, 'Remove rule').click();
    await expect(page.getByText(/Reports copy.*files/i)).toBeVisible();
    await button(page, 'Cancel').click();
    expect(await searches(page)).toHaveLength(2);
    await button(page, 'Remove rule').click();
    await button(page, 'Remove smart folder').click();
    await expect.poll(() => searches(page)).toEqual([{ ...original, name: 'Reports' }]);
    await button(page, 'Collections & files').click();
    await expect(button(page, 'Reports')).toHaveCount(1);
    await button(page, 'Remove saved search Reports').click();
    await expect(page.getByText(/Reports.*files stay/i)).toBeVisible();
    await button(page, 'Cancel').click();
    const state = await page.evaluate(() => (window as any).__workspaceTest.snapshot);
    expect(state.searches).toEqual([{ ...original, name: 'Reports' }]);
    expect(state.files.map((file: any) => file.key)).toEqual(['saved:42', '9:42']);
    expect(state.files[1].tags).toContain('Work');
});

test('a pending rule confirmation cannot cross account generations', async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await button(page, 'Smart folders').click();
    await button(page, 'Favorite photos').click();
    await page.getByLabel('Smart folder name').fill('Private photos');
    await button(page, 'Save rule').click();
    await button(page, 'Remove rule').click();
    await expect(button(page, 'Remove smart folder')).toBeVisible();
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        state.snapshot = { ...state.snapshot, ownerId: '2', searches: [{...state.snapshot.searches[0], name: 'Other owner'}], files: [] };
        state.emit('account-switched');
    });
    await expect(button(page, 'Remove smart folder')).toHaveCount(0);
    await button(page, 'Smart folders').click();
    await expect(button(page, 'Other owner')).toBeVisible();
    await expect(page.getByText(/Private photos/)).toHaveCount(0);
    expect(await page.evaluate(() => (window as any).__workspaceTest.calls
        .some((call: any) => call.args?.mutation?.type === 'remove_search'))).toBe(false);
});

test('an unissued workspace mutation does not carry over to a replacement session of the same owner', async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await page.evaluate(() => {
        const host = window as any, state = host.__workspaceTest, invoke = host.__TAURI_INTERNALS__.invoke;
        state.sent = [];
        host.__TAURI_INTERNALS__.invoke = async (command: string, args: any) => {
            if (command === 'cmd_workspace_mutate') {
                state.sent.push(args.mutation.key);
                if (state.sent.length === 1) await new Promise<void>(resolve => { state.releaseMutation = resolve; });
            }
            return invoke(command, args);
        };
    });
    await button(page, 'Favorite Saved photo.jpg').click();
    await expect.poll(() => page.evaluate(() => typeof (window as any).__workspaceTest.releaseMutation)).toBe('function');
    await button(page, 'Favorite Travel photo.jpg').click();
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        state.emit('account-switched');
        state.releaseMutation();
    });
    await expect(button(page, 'Favorite Saved photo.jpg')).toHaveAttribute('aria-pressed', 'false');
    await expect(button(page, 'Favorite Travel photo.jpg')).toHaveAttribute('aria-pressed', 'false');
    expect(await page.evaluate(() => (window as any).__workspaceTest.sent)).toEqual(['saved:42']);
});

test('missing, malformed or removed scopes cannot turn into a global search', async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await page.evaluate(() => {
        const snapshot = (window as any).__workspaceTest.snapshot;
        snapshot.searches = [{ folderKey: '88' }, { folderKey: 'invalid' }, { collectionId: 'gone' }].map((scope, i) => ({
            ...scope, id: 'r'+i, name: 'Unavailable '+i, query: 'photo', filters: {}, tags: [],
        }));
        localStorage.setItem('workspace-ui-test', JSON.stringify(snapshot));
    });
    await page.reload();
    await button(page, 'Smart folders').click();
    for (const id of [0, 1, 2]) {
        await button(page, 'Unavailable '+id).click();
        await expect(page.getByRole('alert')).toContainText('unavailable');
        await expect(page.locator('[data-file-key]')).toHaveCount(0);
        await expect(button(page, 'Edit rule')).toBeEnabled();
    }
    await button(page, 'Collections & files').click();
    await button(page, 'Unavailable 1').click();
    await expect(page.getByRole('alert')).toContainText('unavailable');
    await expect(page.locator('[data-file-key]')).toHaveCount(0);
    await expect(page.getByRole('searchbox')).toHaveValue('photo');
    await page.getByLabel('Folders', { exact: true }).selectOption('saved');
    await expect(button(page, 'Open Saved photo.jpg')).toBeVisible();
    const queries = await page.evaluate(() => (window as any).__workspaceTest.calls
        .filter((call: any) => call.command === 'cmd_search_local').map((call: any) => call.args.query.folderKey));
    expect(queries).toEqual(['saved']);
});

test('an offline desktop can open a local smart folder and its Gallery without waiting for reconnection', async ({ page }) => {
    await desktopFixture(page);
    await page.goto('/');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    await page.evaluate(() => {
        const bridge = (window as any).__TAURI_INTERNALS__;
        const invoke = bridge.invoke;
        bridge.invoke = async (command: string, args: unknown) => {
            const data = await invoke(command, args);
            return command === 'cmd_workspace_read' ? { ...data, searches: [{
                id: 'holiday', name: 'Holiday rule', query: 'Holiday', filters: { scope: 'all' }, tags: [],
            }] } : data;
        };
        // The desktop WebView still has local assets and IPC when network access drops.
        window.dispatchEvent(new Event('offline'));
    });
    await button(page, 'Smart folders').click();
    const hub = page.getByTestId('workspace-hub');
    const local = (name: string) => hub.getByRole('button', { name, exact: true });
    await expect(local('Holiday rule')).toBeVisible();
    await local('Holiday rule').click();
    await expect(local('Open Holiday folder photo.jpg')).toBeVisible();
    await local('Photo timeline').click();
    await local('Photos').click();
    await expect(hub.locator('[data-file-key="9:42"]')).toBeVisible();
    await expect(hub.getByText(/partial inventory.*offline/i)).toBeVisible();
});
