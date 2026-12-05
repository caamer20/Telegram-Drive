import { test, expect, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './e2e/desktop-fixture';
import { bluePagePdf } from './e2e/pdf-fixture';

// Telegram identity and native events are controlled. Both accounts reuse
// message ID 77, while the real dashboard, provider tree and PDF viewer run.
async function launch(page: Page, options: { transfers?: boolean; arabic?: boolean } = {}) {
    await desktopFixture(page, {
        multipleProfiles: true, pdfBase64: bluePagePdf(), populatedTransfers: options.transfers,
        settings: { viewMode: 'grid', language: options.arabic ? 'ar' : 'en' },
    });
    await page.goto('/');
    await expect(page.getByText('secret-a.pdf', { exact: true })).toBeVisible();
}
async function openAccounts(page: Page, name: 'Alice' | 'Bob' | '' = 'Alice') {
    const trigger = page.getByRole('button', { name: new RegExp('^Accounts.*' + name) });
    await expect(trigger).toBeVisible();
    await trigger.click();
    return page.getByRole('dialog', { name: 'Accounts', exact: true });
}

test('switching clears old files and binds workspace, cleanup and packs to the new account', async ({ page }) => {
    await launch(page);
    const menu = await openAccounts(page);
    await expect(menu).toContainText('@bob');
    const bob = menu.getByRole('group', { name: /Bob/ });
    await bob.getByRole('button', { name: /^Switch/ }).click();
    await expect(page.getByText('work-b.pdf', { exact: true })).toBeVisible();
    await expect(page.getByText('secret-a.pdf', { exact: true })).toHaveCount(0);
    await expect(page.getByRole('button', { name: /^Accounts.*Bob/ })).toBeVisible();
    await expect(page.getByText('Private A folder', { exact: true })).toHaveCount(0);
    await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
    await expect.poll(async () => (await nativeCalls(page, 'cmd_get_files')).at(-1)?.args.ownerId).toBe('202');
    const requests = (await nativeCalls(page, 'cmd_get_files')).filter((call: any) => call.args.ownerId === '202');
    expect(requests.length).toBeGreaterThan(0);
    expect(requests.every((call: any) => call.args.folderId === null)).toBe(true);
    expect(await nativeCalls(page, 'cmd_switch_profile')).toEqual([
        { command: 'cmd_switch_profile', args: { ownerId: '202' } },
    ]);
    await openSettings(page);
    await expect(page.getByRole('button', { name: 'Lifetime license purchased' })).toBeVisible();
    await expect(page.locator('iframe[title="Sponsored"]')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    const hub = page.getByTestId('workspace-hub');
    await hub.getByRole('button', { name: 'Cleanup', exact: true }).click();
    await expect(hub.getByRole('heading', { name: 'Review and clean up' })).toBeVisible();
    await hub.getByRole('button', { name: 'Offline packs', exact: true }).click();
    for (const command of ['cmd_workspace_read', 'cmd_cleanup_duplicates', 'cmd_offline_packs_list']) {
        await expect.poll(async () => (await nativeCalls(page, command)).at(-1)?.args.ownerId).toBe('202');
    }
});

test('a native account switch closes a visible PDF before the new inventory arrives', async ({ page }) => {
    await launch(page);
    await page.getByRole('group', { name: 'secret-a.pdf' }).hover();
    await page.getByRole('button', { name: 'Preview secret-a.pdf' }).click();
    const viewer = page.getByRole('dialog', { name: 'secret-a.pdf' });
    await expect(viewer.locator('canvas').first()).toBeVisible();
    // A modal viewer covers the sidebar. Reproduce the same native event
    // from outside this window without clicking through the modal.
    await page.evaluate(() => {
        const bridge = (window as any).__desktopTest.accountControl;
        bridge.holdFilesB = true;
        bridge.select(202);
    });
    await expect(viewer).toHaveCount(0);
    await expect(page.getByText('secret-a.pdf', { exact: true })).toHaveCount(0);
    await expect(page.getByText('work-b.pdf', { exact: true })).toHaveCount(0);
    await page.evaluate(() => (window as any).__desktopTest.accountControl.releaseFilesB());
    await expect(page.getByText('work-b.pdf', { exact: true })).toBeVisible();
    const menu = await openAccounts(page, 'Bob');
    await menu.getByRole('group', { name: /Alice/ }).getByRole('button', { name: /^Switch/ }).click();
    await expect(page.getByText('secret-a.pdf', { exact: true })).toBeVisible();
    await expect(viewer).toHaveCount(0);
});

test('active transfers require confirmation and a pending switch cannot be submitted twice', async ({ page }) => {
    await launch(page, { transfers: true });
    const menu = await openAccounts(page);
    const select = menu.getByRole('button', { name: /^Switch/ });
    await select.click();
    const warning = page.getByRole('dialog', { name: /^Switch/ });
    await expect(warning).toContainText(/transfers/i);
    await warning.getByRole('button', { name: 'Cancel' }).click();
    expect(await nativeCalls(page, 'cmd_switch_profile')).toHaveLength(0);
    await page.evaluate(() => { (window as any).__desktopTest.accountControl.holdSwitch = true; });
    await select.click();
    await warning.getByRole('button', { name: 'Switch' }).click();
    await expect(select).toBeDisabled();
    await expect(menu.getByRole('button', { name: 'Add account' })).toBeDisabled();
    await page.keyboard.press('Enter');
    await page.keyboard.press('Escape');
    await expect(menu).toBeVisible();
    expect(await nativeCalls(page, 'cmd_switch_profile')).toHaveLength(1);
    await page.evaluate(() => (window as any).__desktopTest.accountControl.releaseSwitch());
    await expect(page.getByText('work-b.pdf', { exact: true })).toBeVisible();
});

test('a draft can return to a saved account and inactive removal warns before deleting local data', async ({ page }) => {
    await launch(page);
    let menu = await openAccounts(page);
    await menu.getByRole('group', { name: /Alice/ }).getByRole('button', { name: 'Sign Out' }).click();
    const signOut = page.getByRole('dialog', { name: 'Sign Out' });
    await expect(signOut).toContainText(/vault/i);
    await signOut.getByRole('button', { name: 'Cancel' }).click();
    expect(await nativeCalls(page, 'cmd_logout')).toHaveLength(0);
    await menu.getByRole('button', { name: 'Add account' }).click();
    await expect(page.getByText('secret-a.pdf', { exact: true })).toHaveCount(0);
    expect(await nativeCalls(page, 'cmd_begin_add_profile')).toHaveLength(1);
    menu = await openAccounts(page, '');
    await expect(menu.getByRole('button', { name: 'Add account' })).toBeDisabled();
    await menu.getByRole('group', { name: /Alice/ }).getByRole('button', { name: /^Switch/ }).click();
    await expect(page.getByText('secret-a.pdf', { exact: true })).toBeVisible();
    menu = await openAccounts(page);
    const remove = menu.getByRole('group', { name: /Bob/ }).getByRole('button', { name: /^Remove/ });
    await remove.click();
    const warning = page.getByRole('dialog', { name: /^Remove/ });
    await expect(warning).toContainText(/permanent/i);
    await expect(warning).toContainText(/vault/i);
    await expect(warning).toContainText(/database/i);
    await page.keyboard.press('Escape');
    expect(await nativeCalls(page, 'cmd_remove_profile')).toHaveLength(0);
    await remove.click();
    await warning.getByRole('button', { name: /^Remove/ }).click();
    await expect(menu.getByRole('group', { name: /Bob/ })).toHaveCount(0);
    await expect(menu.getByRole('group', { name: /Alice/ })).toBeVisible();
    expect(await nativeCalls(page, 'cmd_remove_profile')).toEqual([
        { command: 'cmd_remove_profile', args: { ownerId: '202' } },
    ]);
    expect(await nativeCalls(page, 'cmd_logout')).toHaveLength(0);
});

test('Arabic accounts dialog sanitizes bidi controls and supports keyboard entry, focus trapping and Escape', async ({ page }) => {
    await launch(page, { arabic: true });
    await expect(page.locator('html')).toHaveAttribute('dir', 'rtl');
    const trigger = page.getByRole('button', { name: /Alice/ });
    await expect(trigger).toBeVisible();
    await trigger.press('Enter');
    const menu = page.getByRole('dialog', { name: /حساب/ });
    await expect(menu).toBeVisible();
    await expect(menu).toHaveCSS('direction', 'rtl');
    await expect(menu.getByRole('group', { name: /Bob/ })).toContainText('@bob');
    expect(await menu.textContent()).not.toMatch(/[\u202a-\u202e\u2066-\u2069]/);
    for (let i = 0; i < 8; i++) {
        await page.keyboard.press('Tab');
        expect(await menu.evaluate(node => node.contains(document.activeElement))).toBe(true);
    }
    await page.keyboard.press('Escape');
    await expect(trigger).toBeFocused();
    expect(await nativeCalls(page, 'cmd_switch_profile')).toHaveLength(0);
    await page.keyboard.press('Enter');
    const select = menu.getByRole('group', { name: /Bob/ }).getByRole('button', { name: 'تبديل' });
    await expect(select).toBeEnabled();
    for (let i = 0; i < 8 && !(await select.evaluate(el => el === document.activeElement)); i++) {
        await page.keyboard.press('Tab');
    }
    await expect(select).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: /Bob @bob/ })).toBeVisible();
    await expect(page.getByText('work-b.pdf', { exact: true })).toBeVisible();
});
