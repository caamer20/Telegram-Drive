import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('packaged folder startup checks signed-out file and Saved Messages commands separately from QR', async ({ page }) => {
  await desktopFixture(page, { packagedProbe: 'folder' });
  await page.goto('/');
  await expect.poll(async () => (await nativeCalls(page, 'cmd_get_startup_health')).some(
    call => call.args.packagedProbeReady === 'folder')).toBe(true);
  for (const command of [
    'cmd_get_files', 'cmd_get_file_encryption_info', 'cmd_scan_folders', 'cmd_download_file',
    'cmd_upload_from_url', 'cmd_upload_file', 'cmd_export_selected_files', 'cmd_list_saved_links',
  ]) {
    expect(await nativeCalls(page, command), command).toHaveLength(1);
  }
  for (const command of ['cmd_connect', 'cmd_auth_qr_login', 'cmd_auth_qr_poll']) {
    expect(await nativeCalls(page, command)).toHaveLength(0);
  }
});

test('packaged QR startup dispatches start and poll before confirming readiness without a session', async ({ page }) => {
  await desktopFixture(page, { packagedProbe: 'qr' });
  await page.goto('/');
  await expect.poll(async () => (await nativeCalls(page, 'cmd_get_startup_health')).some(
    call => call.args.packagedProbeReady === 'qr'), { timeout: 5000 }).toBe(true);
  for (const command of ['cmd_auth_qr_login', 'cmd_auth_qr_poll']) {
    const calls = await nativeCalls(page, command);
    expect(calls).toHaveLength(1);
    expect(calls[0].args).toMatchObject({ apiId: 0, apiHash: '' });
  }
  expect((await nativeCalls(page, 'cmd_auth_qr_poll'))[0].args.attempt).toBe(0);
  for (const command of ['cmd_connect', 'cmd_get_files', 'cmd_store_api_hash']) {
    expect(await nativeCalls(page, command)).toHaveLength(0);
  }
});

test('an invalid packaged QR dispatch cannot acknowledge startup or trigger a connection', async ({ page }) => {
  await desktopFixture(page, { packagedProbe: 'invalid-qr' });
  await page.goto('/');
  await expect(page.getByLabel('API ID', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_auth_qr_poll')).toHaveLength(1);
  expect((await nativeCalls(page, 'cmd_get_startup_health')).some(call => call.args.packagedProbeReady)).toBe(false);
  expect(await nativeCalls(page, 'cmd_connect')).toHaveLength(0);
});
