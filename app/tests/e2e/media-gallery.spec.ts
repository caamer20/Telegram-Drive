import { expect, test, type Page } from '@playwright/test';
import { desktopFixture } from './desktop-fixture';
import { workspaceFixture } from './workspace-fixture';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

test('organize from the desktop preserves the requested folder identity through the Library handoff', async ({ page }) => {
    const rows = [9, null].map(folder => ({
        key: (folder ?? 'saved') + ':42', id: 42, folder_id: folder, folderName: folder ? 'Photos' : 'Saved Messages',
        name: folder ? 'Holiday folder photo.jpg' : 'Holiday saved photo.jpg', mime_type: 'image/jpeg', file_ext: 'jpg',
        size: 1024, tags: [], collectionIds: [], created_at: '2026-01-02T12:00:00Z', encryption_state: 'plain',
    }));
    await desktopFixture(page, { workspaceFiles: rows });
    await page.goto('/');
    await button(page, 'Actions for Holiday folder photo.jpg').click();
    await button(page, 'Collections & tags').click();
    const hub = page.getByTestId('workspace-hub');
    await hub.getByText('1 file selected', { exact: true }).click();
    await expect(hub.locator('details[open] li')).toHaveText(['Holiday folder photo.jpg']);
    await expect(hub.getByRole('button', { name: 'Select Holiday saved photo.jpg' })).toHaveAttribute('aria-pressed', 'false');
    await hub.getByRole('button', { name: 'Photo timeline' }).click();
    await hub.getByRole('button', { name: 'Videos', exact: true }).click();
    await expect(hub.getByRole('button', { name: 'Prepare offline pack' })).toHaveCount(0);
    await expect(hub.getByRole('button', { name: 'Add tag' })).toHaveCount(0);
    await expect(hub.getByRole('button', { name: 'Add to collection' })).toHaveCount(0);
    await hub.getByRole('button', { name: 'Offline packs', exact: true }).click();
    await expect(hub.getByRole('region', { name: 'Offline trip packs' })).toBeVisible();
    await expect(hub.getByText('Review selected files')).toHaveCount(0);
});

test('Gallery keeps loaded selections through pagination and presents their original order offline', async ({ page }) => {
    await workspaceFixture(page, 'hub', 1, 1);
    await button(page, 'Photo timeline').click();
    await button(page, 'Photos').click();
    await button(page, 'Select Saved photo.jpg').click();
    await button(page, 'Show more files').click();
    await expect(button(page, 'Select Saved photo.jpg')).toHaveAttribute('aria-pressed', 'true');
    await button(page, 'Select Travel photo.jpg').click();
    await button(page, 'Offline packs').click();
    await page.getByText('Review selected files', { exact: true }).click();
    await expect(page.locator('details[open] li')).toContainText(['Saved photo.jpg', 'Travel photo.jpg']);
});

for (const timeline of [true, false]) test(`${timeline ? 'Gallery' : 'Library'} filters exclude hidden selections from tags, collections and offline packs`, async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await page.evaluate(() => {
        const snapshot = (window as any).__workspaceTest.snapshot;
        Object.assign(snapshot.files[1], { name: 'Travel clip.mp4', file_ext: 'mp4', mime_type: 'video/mp4' });
        snapshot.collections = [{ id: 'album', name: 'Trip', color: 'blue', icon: 'folder', coverKey: null }];
        localStorage.setItem('workspace-ui-test', JSON.stringify(snapshot));
    });
    await page.reload();
    if (timeline) await button(page, 'Photo timeline').click();
    await button(page, 'Select Saved photo.jpg').click();
    await button(page, 'Select Travel clip.mp4').click();
    await expect(page.getByText('2 files selected', { exact: true })).toBeVisible();
    if (timeline) await button(page, 'Videos').click();
    else await page.getByLabel('File type', { exact: true }).selectOption('video');
    await expect(button(page, 'Open Travel clip.mp4')).toBeVisible();
    await expect(button(page, 'Open Saved photo.jpg')).toHaveCount(0);
    await page.getByLabel('Tag name', { exact: true }).fill('Trip');
    await button(page, 'Add tag').click();
    const mutations = () => page.evaluate(() => (window as any).__workspaceTest.calls
        .filter((call: any) => call.command === 'cmd_workspace_mutate')
        .map((call: any) => [call.args.mutation.type, call.args.mutation.keys]));
    await expect.poll(mutations).toEqual([['tag', ['9:42']]]);
    await expect(page.getByText('1 file selected', { exact: true })).toBeVisible();
    await page.getByLabel('Choose collection', { exact: true }).selectOption('album');
    await button(page, 'Add to collection').click();
    await expect.poll(mutations).toEqual([['tag', ['9:42']], ['assign', ['9:42']]]);
    await button(page, 'Prepare offline pack').click();
    await page.getByText('Review selected files', { exact: true }).click();
    await expect(page.locator('details[open] li')).toHaveCount(1);
    await expect(page.locator('details[open] li')).toContainText('Travel clip.mp4');
    await button(page, timeline ? 'Photo timeline' : 'Collections & files').click();
    if (timeline) await button(page, 'All media').click();
    else await page.getByLabel('File type', { exact: true }).selectOption('all');
    await expect(button(page, 'Select Saved photo.jpg')).toHaveAttribute('aria-pressed', 'false');
    await expect(button(page, 'Select Travel clip.mp4')).toHaveAttribute('aria-pressed', 'true');
});

test('desktop library keeps every destination and the first gallery row reachable at 1000 by 700', async ({ page }) => {
    await page.setViewportSize({ width: 1000, height: 700 });
    await workspaceFixture(page, 'hub');
    const nav = page.getByRole('navigation', { name: 'Library views' });
    await expect(nav.getByRole('button', { name: 'Device storage' })).toBeInViewport();
    await button(page, 'Photo timeline').click();
    await expect(button(page, 'Open Saved photo.jpg')).toBeInViewport();
    await page.locator('html').evaluate(el => { el.dir = 'rtl'; });
    await expect(button(page, 'Open Travel photo.jpg')).toBeInViewport();
    await expect(nav.getByRole('button', { name: 'Collections & files' })).toBeInViewport();
    await expect.poll(() => page.getByTestId('workspace-hub').evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test('a preview survives reflow across thousands of virtualized tiles', async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await page.evaluate(() => {
        const { snapshot, galleryFiles } = (window as any).__workspaceTest;
        localStorage.setItem('workspace-ui-test', JSON.stringify({ ...snapshot, files: galleryFiles }));
    });
    await page.reload();
    await button(page, 'Photo timeline').click();
    await page.getByLabel('Jump to month', { exact: true }).selectOption('2026-04');
    const target = button(page, 'Open Photo 02501.jpg');
    await target.click();
    await expect(page.getByRole('dialog').getByRole('img')).toHaveAttribute('alt', 'Photo 02501.jpg');
    await page.setViewportSize({width: 1000, height: 700});
    await page.keyboard.press('Escape');
    await expect(target).toBeFocused();
    await expect(target).toBeInViewport();
    await page.getByLabel('Gallery size', { exact: true }).selectOption('large');
    await expect(target).toBeInViewport();
    expect(await page.locator('article[data-file-key]').count()).toBeLessThan(100);
});

test('gallery keeps source identity, loaded months and photo selection across paging and resize', async ({ page }) => {
    await workspaceFixture(page, 'hub', 1, 1);
    await page.evaluate(() => {
        const snapshot = (window as any).__workspaceTest.snapshot;
        snapshot.files[0].created_at = '2026-01-12T00:00:00Z';
        snapshot.files[1].created_at = '';
        snapshot.files.push({ ...snapshot.files[0], id: 51, key: 'saved:51', name: 'Hill.heic', file_ext: 'heic', created_at: '2026-03-06T00:00:00Z' });
        localStorage.setItem('workspace-ui-test', JSON.stringify(snapshot));
    });
    await page.reload();
    await button(page, 'Photo timeline').click();
    await button(page, 'Photos').click();
    await expect(page.getByText(/1 of 3 indexed/i)).toBeVisible();
    await expect(page.getByLabel('Jump to month', { exact: true })).toContainText('January 2026');
    await button(page, 'Show more files').click();
    await expect(page.getByLabel('Jump to month', { exact: true })).toContainText('Unknown date');
    await button(page, 'Show more files').click();
    await page.getByLabel('Jump to month', { exact: true }).selectOption('2026-03');
    await page.getByLabel('Gallery size', { exact: true }).selectOption('large');
    await expect(page.locator('[data-file-key="9:42"]')).toHaveCount(1);
    await expect(page.locator('[data-file-key="saved:42"]')).toHaveCount(1);
    expect(await page.evaluate(() => (window as any).__workspaceTest.calls.filter((c: any) =>
        c.command === 'cmd_workspace_asset' && !c.args.thumbnail))).toHaveLength(0);
    await button(page, 'Open Hill.heic').click();
    await expect(page.getByRole('dialog').getByRole('img')).toHaveAttribute('alt', 'Hill.heic');
    await expect(page.getByRole('dialog').getByRole('button', {name: 'Play', exact: true})).toHaveAttribute('aria-pressed', 'false');
    await page.setViewportSize({ width: 720, height: 760 });
    await page.keyboard.press('Escape');
    await expect(button(page, 'Open Hill.heic')).toBeFocused();
    await button(page, 'Select Hill.heic').click();
    await button(page, 'Select Travel photo.jpg').click();
    await button(page, 'Photo slideshow').click();
    await expect(page.getByRole('dialog')).toContainText('1 / 2');
    await page.keyboard.press('Escape');
    await page.getByLabel('Favorites', { exact: true }).check();
    await expect(page.getByText(/1 of 2 indexed/i)).toBeVisible();
    await expect(button(page, 'Open Travel photo.jpg')).toHaveCount(0);
});

test('an unavailable frame can be skipped and a vault change cancels outstanding thumbnails', async ({ page }) => {
    await workspaceFixture(page, 'hub');
    await page.evaluate(() => {
        const host = window as any, invoke = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command: string, args: any) => {
            if (command === 'cmd_workspace_asset' && !args.thumbnail && args.key === 'saved:42') throw new Error('Unavailable');
            if (command === 'cmd_workspace_asset' && args.thumbnail) {
                await new Promise<void>(resolve => { host.__workspaceTest.releaseImage = resolve; });
            }
            return invoke(command, args);
        };
    });
    await button(page, 'Photo timeline').click();
    await button(page, 'Open Saved photo.jpg').click();
    await expect(button(page, 'Retry preview')).toBeVisible();
    await button(page, 'Skip photo').click();
    await expect(page.getByRole('dialog').getByRole('img')).toHaveAttribute('alt', 'Travel photo.jpg');
    await page.keyboard.press('Escape');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__workspaceTest.releaseImage)).toEqual('function');
    await page.evaluate(() => {
        const state = (window as any).__workspaceTest;
        state.snapshot.files = [];
        state.emit('vault-locked');
        state.releaseImage();
    });
    await expect(page.locator('[data-file-key]')).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => (window as any).__workspaceTest.calls
        .some((call: any) => call.command === 'cmd_workspace_cancel_asset'))).toBe(true);
});

test('video preview opens the matching source and returns to the focused tile after resizing', async ({ page }) => {
    const clips = [null, 9].map(folder => ({
        key: (folder ?? 'saved')+':42', id: 42, folder_id: folder, folderName: folder ? 'Photos' : 'Saved Messages',
        name: folder ? 'Travel clip.mp4' : 'Saved clip.mp4', mime_type: 'video/mp4', file_ext: 'mp4', size: 2048,
        tags: [], collectionIds: [], created_at: '2026-01-02T12:00:00Z', encryption_state: 'plain',
    }));
    await desktopFixture(page, { workspaceFiles: clips, video: true });
    await page.goto('/');
    await page.evaluate(rows => {
        const host = window as any, invoke = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command: string, args: any) => {
            if (command === 'cmd_search_local' && args.query.type === 'video') {
                const offset = args.query.offset;
                return { files: [rows[offset]], indexId: 'video-index', nextOffset: offset ? null : 1,
                    total: 2, complete: false, offline: true, indexed: true };
            }
            return invoke(command, args);
        };
    }, clips);
    await button(page, 'Your library').click();
    await button(page, 'Photo timeline').click();
    await button(page, 'Videos').click();
    await button(page, 'Show more files').click();
    await expect(page.getByText(/partial inventory.*offline/i)).toBeVisible();
    await page.setViewportSize({width: 1000, height: 700});
    const opener = button(page, 'Open Travel clip.mp4');
    await opener.click();
    await expect(page.getByRole('dialog', {name: 'Travel clip.mp4'})).toBeVisible();
    await page.setViewportSize({width: 1300, height: 800});
    await page.keyboard.press('Escape');
    await expect(opener).toBeFocused();
});
