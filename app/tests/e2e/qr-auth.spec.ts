import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

// Exercise the shipped sign-in UI. Only native/Telegram responses are scripted.
async function start(page: Page, mode: 'password' | 'delayed' | 'expired') {
  await desktopFixture(page, { signedOut: true });
  await page.goto('/');
  await page.evaluate(scenario => {
    type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
    const native = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const invoke = native.invoke;
    let attempt = 0;
    native.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (command === 'cmd_auth_qr_login') {
        attempt += 1;
        return scenario === 'password' ? result : { status: 'pending', url: result, attempt };
      }
      if (command !== 'cmd_auth_qr_poll') return result;
      if (scenario === 'delayed') {
        await new Promise<void>(resolve => window.addEventListener('fixture-scan', () => resolve(), { once: true }));
      }
      if (scenario === 'expired' && attempt === 1) return { status: 'expired' };
      return { status: 'password_required', hint: 'Synthetic cloud hint' };
    };
  }, mode);
  await page.getByLabel('API ID', { exact: true }).fill('12345');
  await page.getByLabel('API Hash', { exact: true }).fill('fixture-client-hash');
  await page.getByRole('button', { name: 'Continue to QR sign in', exact: true }).click();
}

test('a scanned QR sign-in hands off to the existing password screen and signs in', async ({ page }) => {
  await start(page, 'password');
  const password = page.getByLabel('Cloud Password', { exact: true });
  await expect(password).toBeVisible({ timeout: 10_000 });
  await expect(page.getByText('Synthetic cloud hint', { exact: true })).toBeVisible();
  await password.fill('correct-fixture-password');
  await page.getByRole('button', { name: 'Unlock', exact: true }).click();
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_auth_check_password')).toHaveLength(1);
  expect(await nativeCalls(page, 'cmd_auth_qr_poll')).toHaveLength(1);
});

test('switching to phone sign-in discards an outstanding QR result', async ({ page }) => {
  await start(page, 'delayed');
  await expect.poll(async () => (await nativeCalls(page, 'cmd_auth_qr_poll')).length, { timeout: 10_000 }).toBe(1);
  await page.getByRole('button', { name: 'Phone Number', exact: true }).click();
  await page.evaluate(() => window.dispatchEvent(new Event('fixture-scan')));
  await expect(page.getByLabel('Phone Number', { exact: true })).toBeVisible();
  await expect(page.getByText('Synthetic cloud hint')).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_auth_cancel_code')).toHaveLength(1);
});

test('expiration refreshes the QR code and polls only its new attempt', async ({ page }) => {
  await start(page, 'expired');
  await expect(page.getByLabel('Cloud Password', { exact: true })).toBeVisible({ timeout: 15_000 });
  const calls = await nativeCalls(page, 'cmd_auth_qr_poll');
  expect(calls.map(call => call.args.attempt)).toEqual([1, 2]);
});
