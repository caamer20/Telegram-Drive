import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

// The desktop entry point, query lifecycle and transfer listeners are real.
// Native history replies and Telegram acknowledgement are controlled here.
const receipt = 'Receipt.txt';
const saved = (page: Page) => page.getByRole('button', { name: 'Saved Messages', exact: true });
const row = (page: Page, name: string) => page.getByTestId('file-explorer').getByText(name, { exact: true });
const reads = async (page: Page, owner = '101') => (await nativeCalls(page, 'cmd_get_files'))
    .filter(({ args }) => args.folderId === null && args.ownerId === owner);
const moments = (page: Page) => page.evaluate(() => (window as any).__uploadMoments);

async function start(page: Page, completed = false) {
    await desktopFixture(page, {
        pickedUploadPaths: ['/synthetic/Receipt.txt'],
        settings: { uploadProtectionPreference: 'standard', viewMode: 'list' },
        transfers: completed ? [{
            id: 'finished-on-startup', ownerId: '101', folderId: null, messageId: 77,
            filename: receipt, kind: 'local_upload', direction: 'upload', status: 'completed',
            progress: 100, revision: 9,
        }] : [],
    });
    await page.addInitScript(() => {
        (window as any).__uploadMoments = 0;
        window.addEventListener('telegram-drive-supporter-value-moment', event => {
            if ((event as CustomEvent).detail.moment === 'upload_completed') (window as any).__uploadMoments++;
        });
    });
    await page.goto('/');
    await expect(row(page, 'Holiday folder photo.jpg')).toBeVisible();
}

async function upload(page: Page) {
    await page.getByRole('button', { name: 'Upload', exact: true }).click();
    const submitted = () => nativeCalls(page, 'cmd_transfer_enqueue_many');
    await expect.poll(async () => (await submitted()).length).toBe(1);
    const [{ args }] = await submitted();
    expect(args.requests).toHaveLength(1);
    expect(args.requests[0]).toMatchObject({ filename: receipt, ownerId: '101', folderId: null });
    return args.requests[0].id as string;
}

async function completeTwice(page: Page, id: string) {
    await page.evaluate(id => {
        const state = (window as any).__desktopTest;
        state.completeTransfer(id, 77);
        const completed = state.jobs.find((job: any) => job.id === id);
        state.emit('transfer-upserted', { ...completed });
        state.emit('transfer-upserted', { ...completed, revision: completed.revision + 1 });
    }, id);
    await expect(page.getByTestId('transfer-row-' + id)).toContainText('Completed');
    expect(await moments(page)).toBe(1);
}

test('Saved Messages replaces a superseded forced walk after one upload, even with repeated completion events', async ({ page }) => {
    await start(page);
    await page.evaluate(() => {
        const state = (window as any).__desktopTest;
        const native = (window as any).__TAURI_INTERNALS__;
        const invoke = native.invoke;
        native.invoke = async (command: string, args: any) => {
            if (command !== 'cmd_get_files' || args.folderId !== null || args.ownerId !== '101') return invoke(command, args);
            state.calls.push({ command, args });
            const scope = { ownerId: args.ownerId, folderId: null, requestId: args.requestId };
            const existing = { id: 42, name: 'Earlier.txt', size: 8, folder_id: null, encryption_state: 'plain' };
            if (!state.retireFirst) return new Promise((_resolve, reject) => {
                state.retireFirst = () => {
                    state.emit('folder-load-chunk', { ...scope, files: [{ ...existing, name: 'Obsolete.txt' }] });
                    reject('INVENTORY_CHANGED: Retry the folder listing');
                };
            });
            return new Promise(resolve => {
                const added = { ...existing, id: 77, name: state.extraFiles.find((file: any) => file.id === 77).name };
                state.showCurrent = () => {
                    state.emit('folder-load-chunk', { ...scope, files: [added] });
                    state.emit('folder-load-chunk', { ...scope, files: [existing, added] });
                };
                state.finishCurrent = () => resolve({ ...scope, files: [added, existing], complete: true });
            });
        };
    });
    await saved(page).click();
    await expect.poll(async () => (await reads(page)).length).toBe(1);
    const id = await upload(page);
    await completeTwice(page, id);
    await expect.poll(async () => (await reads(page)).length).toBe(2);
    const [first, current] = await reads(page);
    expect(first.args.forcePoll).toBe(true);
    expect(current.args.forcePoll).toBe(true);
    expect(current.args.requestId).not.toBe(first.args.requestId);
    await page.evaluate(() => (window as any).__desktopTest.retireFirst());
    await expect(row(page, 'Obsolete.txt')).toHaveCount(0);
    await page.evaluate(() => (window as any).__desktopTest.showCurrent());
    await expect(row(page, 'Earlier.txt')).toBeVisible();
    await expect(row(page, receipt)).toHaveCount(1);
    await page.evaluate(() => (window as any).__desktopTest.finishCurrent());
    await expect(page.getByRole('region', { name: 'Files', exact: true })).toContainText('2 files');
    await expect(row(page, receipt)).toHaveCount(1);
    await expect(row(page, 'Obsolete.txt')).toHaveCount(0);
    expect(await reads(page)).toHaveLength(2);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
});

test('a building then partial post-upload listing retains known rows until one verified refresh', async ({ page }) => {
    await start(page);
    await saved(page).click();
    const earlier = row(page, 'Holiday saved photo.jpg');
    await expect(earlier).toBeVisible();
    const id = await upload(page);
    await page.evaluate(() => {
        const state = (window as any).__desktopTest;
        const native = (window as any).__TAURI_INTERNALS__;
        const invoke = native.invoke;
        let attempt = 0;
        native.invoke = async (command: string, args: any) => {
            if (command !== 'cmd_get_files' || args.folderId !== null || args.ownerId !== '101' || ++attempt > 2) {
                return invoke(command, args);
            }
            state.calls.push({ command, args });
            if (attempt === 1) throw new Error('INVENTORY_BUILDING: Reconciliation continues');
            const added = state.extraFiles.find((file: any) => file.id === 77);
            return { ownerId: args.ownerId, folderId: null, requestId: args.requestId, files: [added], complete: false };
        };
    });
    await completeTwice(page, id);
    const partial = page.getByText('Some files may be missing', { exact: true });
    await expect(partial).toBeVisible({ timeout: 10_000 });
    await expect(earlier).toBeVisible();
    await expect(row(page, receipt)).toHaveCount(1);
    const beforeRetry = await reads(page);
    expect(beforeRetry).toHaveLength(3);
    expect(beforeRetry[2].args.requestId).toBe(beforeRetry[1].args.requestId);
    await page.getByRole('button', { name: 'Retry', exact: true }).click();
    await expect(partial).toHaveCount(0);
    await expect(earlier).toBeVisible();
    await expect(row(page, receipt)).toHaveCount(1);
    const verified = await reads(page);
    expect(verified).toHaveLength(4);
    expect(verified[3].args.requestId).not.toBe(verified[2].args.requestId);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
    expect(await moments(page)).toBe(1);
});

test('an already completed startup upload is listed on demand without replaying completion or submitting it again', async ({ page }) => {
    await start(page, true);
    for (const restart of [false, true]) {
        if (restart) await page.reload();
        await expect(page.getByTestId('transfer-row-finished-on-startup')).toContainText('Completed');
        expect(await reads(page)).toHaveLength(0);
        await page.evaluate(() => {
            const state = (window as any).__desktopTest;
            state.extraFiles.push({
                id: 77, folder_id: null, ownerId: '101', name: 'Receipt.txt', size: 8, file_ext: 'txt', encryption_state: 'plain',
            });
        });
        await saved(page).click();
        await expect(row(page, receipt)).toHaveCount(1);
        expect(await reads(page)).toHaveLength(1);
        expect(await moments(page)).toBe(0);
        expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
    }
});

test('a completion while in Links refreshes Files on return without opening links or changing the filter', async ({ page }) => {
    await start(page);
    await saved(page).click();
    await expect(row(page, 'Holiday saved photo.jpg')).toBeVisible();
    const id = await upload(page);
    await page.evaluate(() => {
        const native = (window as any).__TAURI_INTERNALS__;
        const invoke = native.invoke;
        native.invoke = async (command: string, args: any) => {
            const result = await invoke(command, args);
            return command === 'cmd_list_saved_links' ? {
                items: [{ messageId: 77, url: 'https://example.invalid/', title: 'Map', createdAt: 1789852800, source: 'message' }],
                nextBeforeId: null,
            } : result;
        };
    });
    await page.getByRole('tab', { name: 'Links', exact: true }).click();
    const filter = page.getByRole('searchbox', { name: 'Filter this page' });
    await filter.fill('map');
    const before = await reads(page);
    await completeTwice(page, id);
    await expect(filter).toHaveValue('map');
    expect(await reads(page)).toEqual(before);
    await page.getByRole('tab', { name: 'Files', exact: true }).click();
    await expect(row(page, receipt)).toHaveCount(1);
    expect(await reads(page)).toHaveLength(before.length + 1);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
    expect(await nativeCalls(page, 'cmd_list_saved_links')).toHaveLength(1);
    expect(await nativeCalls(page, 'plugin:opener|open_url')).toHaveLength(0);
});

test('switching owners cancels a pending post-upload listing and rejects old chunks with the same message number', async ({ page }) => {
    await start(page);
    await saved(page).click();
    await expect(row(page, 'Holiday saved photo.jpg')).toBeVisible();
    await page.evaluate(() => { (window as any).__desktopTest.holdFiles = true; });
    const id = await upload(page);
    await completeTwice(page, id);
    await expect.poll(async () => (await reads(page)).length).toBe(2);
    await page.evaluate(() => {
        const state = (window as any).__desktopTest;
        state.owner = '202';
        state.extraFiles.push({ id: 77, folder_id: null, ownerId: '202', name: 'Work.txt', size: 6, file_ext: 'txt', encryption_state: 'plain' });
        document.dispatchEvent(new Event('visibilitychange'));
    });
    await expect(row(page, 'Work.txt')).toBeVisible();
    await page.evaluate(() => (window as any).__desktopTest.releaseFiles());
    await expect.poll(() => page.evaluate(() => (window as any).__desktopTest.completedFileRequests
        .filter((read: any) => read.ownerId === '101').length)).toBe(2);
    await expect(row(page, receipt)).toHaveCount(0);
    await expect(row(page, 'Holiday saved photo.jpg')).toHaveCount(0);
    await expect(row(page, 'Work.txt')).toHaveCount(1);
    expect(await reads(page, '202')).toHaveLength(1);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
});
