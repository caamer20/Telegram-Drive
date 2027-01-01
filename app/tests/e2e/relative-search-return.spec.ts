import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('global Back to results resumes the original relative date window once, then reopens a fresh search', async ({ page }) => {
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
            if (command !== 'cmd_search_local' || args.query.date !== '7d') return result;
            if (!args.query.indexId) state.window = 'date-' + Math.floor(Date.now() / 1000);
            return { ...result, indexId: state.window };
        };
    });
    const button = (name: string) => page.getByRole('button', { name, exact: true });
    const input = page.locator('[data-file-search]');
    await input.fill('Holiday');
    await button('Search filters').click();
    await page.getByRole('combobox', { name: 'Date', exact: true }).selectOption('7d');
    await page.getByLabel('Search scope').selectOption('all');
    await button('Close').click();
    await button('Show more files').click();
    const file = page.getByRole('group', { name: 'Holiday saved photo.jpg', exact: true });
    await file.getByRole('button', { name: 'Actions for Holiday saved photo.jpg' }).click();
    await button('Show in folder').click();
    await expect(page.getByRole('region', { name: 'Saved Messages', exact: true })).toBeVisible();
    const calls = await nativeCalls(page, 'cmd_search_local');
    const firstWindow = calls.at(-1)?.args.query.indexId;
    expect(firstWindow).toMatch(/^date-/);
    await page.clock.fastForward(4000);
    await button('Back to results').click();
    await expect(file).toBeFocused();
    await page.clock.fastForward(1500);
    const returned = (await nativeCalls(page, 'cmd_search_local')).slice(calls.length);
    expect(returned.map(({ args }) => [args.query.offset, args.query.indexId])).toEqual([[0, firstWindow], [1, firstWindow]]);
    await input.fill('Holiday folder');
    await expect(file).toHaveCount(0);
    await expect.poll(async () => (await nativeCalls(page, 'cmd_search_local')).at(-1)?.args.query.query).toBe('Holiday folder');
    expect((await nativeCalls(page, 'cmd_search_local')).at(-1)?.args.query.indexId).toBeUndefined();
});
