import { expect, test, type Page } from '@playwright/test';
import { readFile } from 'node:fs/promises';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';

const trigger = (page: Page, label: string) => page.getByRole('button', { name: 'Help · ' + label, exact: true });
const usage = async (page: Page) => (await nativeCalls(page, 'plugin:store|set'))
    .filter(call => call.args.key === 'settings');

test('voluntary tour restarts at Home and paused transfer help leaves a dismissed account guide intact', async ({ page }) => {
    const prior = { startedAt: 1789852800, dismissed: true, downloaded: false, opened: false };
    await desktopFixture(page, {
        settings: { driveTourSeen: true, driveGuideByAccount: { '101': prior } },
        transfers: [{ id: 'paused-1', direction: 'upload', kind: 'local_upload', status: 'paused', filename: 'Private example.bin' }],
    });
    await page.goto('/');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    const writes = await usage(page);
    const help = page.getByRole('dialog', { name: 'Help & FAQ', exact: true });
    await page.getByRole('button', { name: 'Help & guide', exact: true }).click();
    const tour = help.getByRole('button', { name: 'Take a tour' });
    await tour.click();
    await expect(help.getByRole('heading', { name: 'Home' })).toBeVisible();
    await help.getByRole('button', { name: 'Next', exact: true }).click();
    await expect(help.getByRole('heading', { name: 'Smart folders' })).toBeVisible();
    await help.getByRole('button', { name: 'Skip tour' }).click();
    await expect(tour).toBeFocused();
    await tour.press('Enter');
    await expect(help.getByRole('heading', { name: 'Home' })).toBeVisible();
    await help.getByRole('button', { name: 'Next', exact: true }).click();
    await help.getByRole('button', { name: 'Next', exact: true }).click();
    await expect(help.getByRole('heading', { name: 'Transfers' })).toBeVisible();
    await help.getByRole('button', { name: 'Finish', exact: true }).click();
    await expect(tour).toBeFocused();
    await page.keyboard.press('Escape');
    const pauseHelp = trigger(page, 'Paused transfers');
    await pauseHelp.click();
    const tip = page.getByRole('dialog', { name: 'Help · Paused transfers', exact: true });
    await expect(tip).toContainText('Resume');
    await expect(tip).not.toContainText('Private example.bin');
    await page.keyboard.press('Escape');
    await expect(pauseHelp).toBeFocused();
    expect(await usage(page)).toEqual(writes);
    expect(await page.evaluate(() => (window as any).__desktopTest.stores['settings.json'].settings.driveGuideByAccount['101'])).toEqual(prior);
    for (const command of ['cmd_transfer_resume', 'cmd_transfer_resume_all', 'cmd_transfer_enqueue_many', 'cmd_begin_supporter_checkout', 'plugin:shell|open']) {
        expect(await nativeCalls(page, command)).toHaveLength(0);
    }
});

test('a contextual settings tip preserves an unsaved draft, restores focus and does not operate on storage', async ({ page }) => {
    await desktopFixture(page);
    await page.goto('/');
    await openSettings(page);
    const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
    await settings.getByRole('button', { name: 'Themes', exact: true }).click();
    const mode = settings.getByLabel('Sidebar mode');
    await mode.selectOption('hidden');
    const before = await usage(page);
    const opener = trigger(page, 'Settings');
    await opener.click();
    const help = page.getByRole('dialog', { name: 'Help · Settings', exact: true });
    await expect(help).toContainText('Apply layout');
    await page.keyboard.press('Escape');
    await expect(opener).toBeFocused();
    await expect(mode).toHaveValue('hidden');
    expect(await usage(page)).toEqual(before);
    await page.keyboard.press('Escape');
    await expect(settings).toHaveCount(0);
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    const views = page.getByRole('navigation', { name: 'Library views' });
    await views.getByRole('button', { name: 'Device storage' }).click();
    const device = trigger(page, 'Device storage');
    await device.click();
    await expect(page.getByRole('dialog', { name: 'Help · Device storage' })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(device).toBeFocused();
    expect(await nativeCalls(page, 'cmd_storage_clear')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_storage_limits')).toHaveLength(0);
    await views.getByRole('button', { name: 'Offline packs' }).click();
    const offline = trigger(page, 'Offline packs');
    await offline.click();
    await expect(page.getByRole('dialog', { name: 'Help · Offline packs' })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(offline).toBeFocused();
    expect(await nativeCalls(page, 'cmd_offline_pack_action')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_offline_pack_create')).toHaveLength(0);
});

for (const partial of [false, true]) {
    test(`folder help returns to its original control without retry or upload, partial=${partial}`, async ({ page }) => {
        await desktopFixture(page, { emptySavedMessages: true });
        await page.goto('/');
        await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
        if (partial) await page.evaluate(() => {
            const bridge = (window as any).__TAURI_INTERNALS__;
            const invoke = bridge.invoke;
            bridge.invoke = async (name: string, args: any) => {
                const result = await invoke(name, args);
                return name === 'cmd_get_files' && args.folderId === null ? { ...result, complete: false } : result;
            };
        });
        await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
        const label = partial ? 'Partial inventory' : 'Empty folder';
        const tip = trigger(page, label);
        await tip.click();
        const help = page.getByRole('dialog', { name: 'Help · ' + label });
        await expect(help).toContainText(partial ? 'Retry' : 'Upload');
        const before = await nativeCalls(page, 'cmd_get_files');
        await help.getByRole('button', { name: 'Back', exact: true }).click();
        await expect(tip).toBeFocused();
        expect(await nativeCalls(page, 'cmd_get_files')).toEqual(before);
        expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
    });
}

test('RTL orientation stays localized offline without dismissing the first-file guide or requesting support', async ({ page }) => {
    const ar = JSON.parse(await readFile(new URL('../../src/i18n/locales/ar.json', import.meta.url), 'utf8'));
    await desktopFixture(page, { settings: { language: 'ar' } });
    await page.setViewportSize({ width: 1000, height: 700 });
    await page.goto('/');
    const opener = page.getByRole('button', { name: ar.v5.help, exact: true });
    await opener.click();
    const help = page.getByRole('dialog', { name: ar.ui_copy.help_faq });
    await expect(help).toBeVisible();
    await page.context().setOffline(true);
    await help.getByRole('button', { name: ar.v5Storage.tour }).click();
    await expect(help).toContainText(ar.v5Storage.tourHome);
    await help.getByRole('button', { name: ar.workspace.next, exact: true }).click();
    await expect(help).toContainText(ar.v5Storage.tourSmart);
    await help.getByRole('button', { name: ar.workspace.back, exact: true }).click();
    await expect(help).toContainText(ar.v5Storage.tourHome);
    await page.keyboard.press('Escape');
    await expect(opener).toBeFocused();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    expect(await nativeCalls(page, 'plugin:shell|open')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
});

test('contextual help leaves a free account’s sponsor cycle and reminder history intact', async ({ page }) => {
    const now = Date.now();
    await page.clock.install({ time: now });
    const requests: string[] = [];
    page.on('request', request => { if (request.url().includes('/ad-banner')) requests.push(request.url()); });
    await desktopFixture(page, {
        emptySavedMessages: true, supporterState: 'inactive', settings: { supporterPromptLastShownAt: now },
    });
    await page.goto('/');
    await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
    const banner = page.getByRole('complementary', { name: /Sponsored advertisement/ });
    await expect(banner.locator('iframe')).toBeVisible();
    const before = [...requests];
    expect(before.length).toBeGreaterThan(0);
    const opener = trigger(page, 'Empty folder');
    await opener.click();
    await expect(page.getByRole('dialog', { name: 'Help · Empty folder' })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(opener).toBeFocused();
    await expect(banner.locator('iframe')).toBeVisible();
    expect(requests).toEqual(before);
    await page.clock.runFor(25_000);
    await expect(banner).toHaveCount(0);
    expect(await page.evaluate(() => (window as any).__desktopTest.stores['settings.json'].settings.supporterPromptLastShownAt)).toBe(now);
    expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
});
