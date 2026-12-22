import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

// Exercise the shipped sign-in UI. Only native/Telegram responses are scripted.
async function start(page: Page, mode: 'password' | 'delayed' | 'expired' | 'pending' | 'held-start' | 'retry') {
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
        if (scenario === 'held-start') {
          await new Promise<void>(resolve => window.addEventListener('fixture-ready', () => resolve(), { once: true }));
        }
        if (scenario === 'retry' && attempt === 1) throw new Error('Telegram did not respond to the QR login request.');
        return scenario === 'password' ? result : { status: 'pending', url: result, attempt };
      }
      if (command !== 'cmd_auth_qr_poll') return result;
      if (scenario === 'pending') return { status: 'pending', attempt };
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
  const code = page.getByRole('img', { name: 'QR Code', exact: true });
  await expect(code).toBeVisible();
  const password = page.getByLabel('Cloud Password', { exact: true });
  await expect(password).toBeVisible({ timeout: 10_000 });
  await expect(code).toHaveCount(0);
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

test('refresh discards a delayed scan and accepts only the next code', async ({ page }) => {
  await start(page, 'delayed');
  const attempts = async () => (await nativeCalls(page, 'cmd_auth_qr_poll')).map(call => call.args.attempt);
  await expect.poll(attempts, { timeout: 10_000 }).toEqual([1]);
  await page.getByRole('button', { name: 'Refresh QR Code', exact: true }).click();
  await page.evaluate(() => window.dispatchEvent(new Event('fixture-scan')));
  await expect.poll(attempts, { timeout: 10_000 }).toEqual([1, 2]);
  await expect(page.getByRole('img', { name: 'QR Code', exact: true })).toBeVisible();
  await expect(page.getByLabel('Cloud Password', { exact: true })).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new Event('fixture-scan')));
  await expect(page.getByLabel('Cloud Password', { exact: true })).toBeVisible();
});

test('expiration refreshes the QR code and polls only its new attempt', async ({ page }) => {
  await start(page, 'expired');
  await expect(page.getByLabel('Cloud Password', { exact: true })).toBeVisible({ timeout: 15_000 });
  const calls = await nativeCalls(page, 'cmd_auth_qr_poll');
  expect(calls.map(call => call.args.attempt)).toEqual([1, 2]);
});

test('selecting the active QR tab does not duplicate or rotate a pending sign-in', async ({ page }) => {
  await start(page, 'held-start');
  const qr = page.getByRole('button', { name: 'QR Code', exact: true });
  await qr.click();
  expect(await nativeCalls(page, 'cmd_auth_qr_login')).toHaveLength(1);
  await page.evaluate(() => window.dispatchEvent(new Event('fixture-ready')));
  await expect(page.getByText('Waiting for scan...', { exact: true })).toBeVisible();
  await qr.click();
  expect(await nativeCalls(page, 'cmd_auth_qr_login')).toHaveLength(1);
});

test('repeated QR and phone switches keep one visible code and allow a clean exit to setup', async ({ page }) => {
  await start(page, 'pending');
  const waiting = page.getByText('Waiting for scan...', { exact: true });
  for (let i = 0; i < 10; i++) {
    await expect(waiting).toBeVisible();
    await expect(page.getByRole('img', { name: 'QR Code', exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Phone Number', exact: true }).click();
    await expect(page.getByLabel('Phone Number', { exact: true })).toBeVisible();
    await expect(waiting).toHaveCount(0);
    await expect(page.getByRole('img', { name: 'QR Code', exact: true })).toHaveCount(0);
    await page.getByRole('button', { name: 'QR Code', exact: true }).click();
  }
  await expect(waiting).toBeVisible();
  await page.getByRole('button', { name: 'Back to Configuration', exact: true }).click();
  await expect(page.getByLabel('API ID', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_auth_cancel_code')).toHaveLength(11);
  expect(await nativeCalls(page, 'cmd_auth_qr_login')).toHaveLength(11);
});

test('an unavailable QR request offers explicit refresh and leaves phone sign-in accessible', async ({ page }) => {
  await start(page, 'retry');
  await expect(page.getByRole('button', { name: 'Phone Number', exact: true })).toBeEnabled();
  await page.getByRole('button', { name: 'Refresh QR Code', exact: true }).click();
  await expect(page.getByText('Waiting for scan...', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_auth_qr_login')).toHaveLength(2);
});
