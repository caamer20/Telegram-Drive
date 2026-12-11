import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('a new desktop session completes phone, code and two-factor recovery and survives restart', async ({ page }) => {
  await desktopFixture(page, { signedOut: true });
  await page.goto('/');
  await page.getByLabel('API ID', { exact: true }).fill('12345');
  await page.getByLabel('API Hash', { exact: true }).fill('fixture-client-hash');
  await page.getByRole('button', { name: 'Continue to QR sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Phone Number', exact: true }).click();
  await page.getByLabel('Phone Number', { exact: true }).fill('+15555550123');
  await page.getByRole('button', { name: 'Continue', exact: true }).click();
  await page.getByLabel('Telegram Code', { exact: true }).fill('12345');
  await page.getByRole('button', { name: 'Sign In', exact: true }).click();
  const password = page.getByLabel('Cloud Password', { exact: true });
  await password.fill('incorrect-fixture-password');
  await page.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(page.getByText('That two-step verification password is incorrect. Check it and try again.', { exact: true })).toBeVisible();
  await password.fill('correct-fixture-password');
  await page.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_store_api_hash')).toHaveLength(1);
  const stored = await page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['config.json']);
  expect(stored.api_id).toBe('12345');
  expect(stored.api_hash).toBeUndefined();
  await page.reload();
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
});

const interruptedRestores = [
  ['the startup health check fails', 'cmd_get_startup_health'],
  ['Telegram is offline', 'cmd_connect'],
  ['the session check fails', 'cmd_check_connection'],
  ['the saved session is unauthorized', 'unauthorized'],
] as const;

for (const [reason, outcome] of interruptedRestores) {
  test(`a restart retains setup and requires sign-in when ${reason}`, async ({ page }) => {
    await desktopFixture(page, { signedOut: true, credentialRestart: outcome });
    await page.goto('/');
    const id = page.getByLabel('API ID', { exact: true });
    const hash = page.getByLabel('API Hash', { exact: true });
    await id.fill('45921');
    await hash.fill('synthetic-restart-fixture');
    await page.getByRole('button', { name: 'Continue to QR sign in', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Phone Number', exact: true })).toBeVisible();

    await page.evaluate(() => sessionStorage.setItem('fixture-interrupt-restore', 'true'));
    await page.reload();
    await expect(id).toHaveValue('45921');
    await expect(hash).toHaveValue('synthetic-restart-fixture');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toHaveCount(0);
    const config = await page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['config.json']);
    expect(config.api_id).toBe('45921');
    expect(config.api_hash).toBeUndefined();

    await page.reload();
    await expect(id).toHaveValue('45921');
    await expect(hash).toHaveValue('synthetic-restart-fixture');
    await page.evaluate(() => sessionStorage.removeItem('fixture-interrupt-restore'));
    await page.getByRole('button', { name: 'Continue to QR sign in', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Phone Number', exact: true })).toBeVisible();
  });
}

test('credential help scopes privacy to Telegram sign-in and offers the full privacy policy', async ({page}) => {
  await desktopFixture(page, {signedOut: true});
  await page.goto('/');
  await page.getByRole('button', {name: 'How do I get my API credentials?'}).click();
  await expect(page.getByText(/Your Telegram credentials are stored/)).toBeVisible();
  await expect(page.getByText(/All data goes directly/)).toHaveCount(0);
  await page.getByRole('button', {name: 'Privacy', exact: true}).click();
  await expect.poll(() => nativeCalls(page, 'plugin:shell|open')).toContainEqual(expect.objectContaining({
    args: expect.objectContaining({path: 'https://github.com/caamer20/Telegram-Drive/blob/main/PRIVACY.md'}),
  }));
});
