import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';

const label = 'Read protected files while unlocked';
async function webDav(page: Page) {
    await openSettings(page);
    const settings = page.getByRole('dialog').first();
    await settings.getByRole('button', { name: 'Advanced', exact: true }).click();
    await settings.getByRole('button', { name: /^WebDAV/ }).click();
    return settings.getByRole('switch', { name: label });
}

test('protected WebDAV access requires explicit consent and does not change file-write permissions', async ({ page }) => {
    await desktopFixture(page, { networkEnabled: true });
    await page.goto('/');
    let exposure = await webDav(page);
    await expect(exposure).toBeEnabled();
    await expect(exposure).toHaveAttribute('aria-checked', 'false');
    await exposure.click();
    const consent = page.getByRole('dialog', { name: label });
    await expect(consent).toContainText('read-only');
    await expect(consent).toContainText('RAM');
    await expect(consent).toContainText('keep names and data');
    await consent.getByRole('button', { name: 'Cancel' }).click();
    expect(await nativeCalls(page, 'cmd_update_webdav_settings')).toHaveLength(0);
    await exposure.click();
    await consent.getByRole('button', { name: 'Confirm' }).click();
    await expect(exposure).toHaveAttribute('aria-checked', 'true');
    await page.keyboard.press('Escape');
    exposure = await webDav(page);
    await expect(exposure).toHaveAttribute('aria-checked', 'true');
    const port = page.getByRole('spinbutton', { name: 'Port' });
    await port.fill('14204');
    await port.press('Enter');
    await expect(port).toHaveValue('14204');
    await exposure.click();
    await expect(exposure).toHaveAttribute('aria-checked', 'false');
    expect((await nativeCalls(page, 'cmd_update_webdav_settings')).map((call: any) => call.args)).toEqual([
        { enabled: true, port: 14202, writeEnabled: true, exposeUnlockedEncrypted: true },
        { enabled: true, port: 14204, writeEnabled: true },
        { enabled: true, port: 14204, writeEnabled: true, exposeUnlockedEncrypted: false },
    ]);
});

// The browser controls the native rename reply and vault-lock event. The
// native journeys verify encrypted storage and unchanged Telegram captions.
test('a local protected alias is hidden on lock, including an open editor and a late rename reply', async ({ page }) => {
    await desktopFixture(page, { protectedAlias: true, encryptionReady: true, vaultState: 'unlocked' });
    await page.goto('/');
    const edit = async (name: string, next: string) => {
        await page.getByRole('button', { name: 'Actions for ' + name }).click();
        await page.getByRole('button', { name: 'Rename', exact: true }).click();
        const dialog = page.getByRole('dialog', { name: 'Rename File' });
        await expect(dialog).toContainText('display name on this device');
        await dialog.getByRole('textbox').fill(next);
        await dialog.getByRole('textbox').press('Enter');
    };
    await edit('original-secret.txt', 'private-alias.txt');
    await expect(page.getByText('private-alias.txt', { exact: true })).toBeVisible();
    await page.evaluate(() => { (window as any).__desktopTest.aliasControl.hold = true; });
    await edit('private-alias.txt', 'late-alias.txt');
    await expect.poll(async () => (await nativeCalls(page, 'cmd_rename_file')).length).toBe(2);
    await page.evaluate(() => {
        const state = (window as any).__desktopTest;
        state.vaultLocked = true;
        state.emit('vault-locked', 'manual');
    });
    await expect(page.getByRole('dialog', { name: 'Rename File' })).toHaveCount(0);
    await expect(page.getByText('Protected file.tdenc', { exact: true })).toBeVisible();
    await page.evaluate(() => (window as any).__desktopTest.aliasControl.release());
    await page.getByRole('button', { name: 'Actions for Protected file.tdenc' }).click();
    await expect(page.getByRole('button', { name: 'Rename', exact: true })).toHaveCount(0);
    await expect(page.locator('body')).not.toContainText(/private-alias|late-alias|original-secret/);
    expect((await nativeCalls(page, 'cmd_rename_file')).map((call: any) => call.args)).toEqual([
        { ownerId: '101', messageId: 71, folderId: null, localOnly: true, newName: 'private-alias.txt' },
        { ownerId: '101', messageId: 71, folderId: null, localOnly: true, newName: 'late-alias.txt' },
    ]);
});
