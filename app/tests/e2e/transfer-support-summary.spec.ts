import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('transfer support summary previews useful states and excludes sentinel private fields', async ({ page }) => {
  const sentinels = ['SENTINEL_PRIVATE_NAME', '/Users/SENTINEL_PRIVATE_PATH', 'https://sentinel.invalid/token', 'ACCOUNT_SENTINEL_731', 'RAW_SENTINEL_ERROR', 'SENTINEL_PRIVATE_PASSPHRASE'];
  await desktopFixture(page, {
    activityJobs: [{
      id: 'sentinel-job', ownerId: '101', direction: 'upload', kind: 'local_upload', status: 'failed',
      filename: sentinels[0], path: sentinels[1], url: sentinels[2], accountId: sentinels[3], error: sentinels[4], messageId: 937496121, passphrase: sentinels[5],
      errorCategory: 'network', progress: 42, persistencePending: false, createdAt: Date.now(),
    }],
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Your library', exact: true }).click();
  const tabs = page.getByRole('navigation', { name: 'Library views', exact: true });
  await tabs.getByRole('button', { name: 'Activity', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Transfer activity', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Preview diagnostic report', exact: true }).click();
  const preview = page.getByRole('textbox', { name: 'Diagnostic report preview', exact: true });
  await expect(preview).toContainText('"status": "failed"');
  await expect(preview).toContainText('"errorCategory": "network"');
  const report = await preview.inputValue();
  const body = JSON.parse(report);
  expect(body.appVersion).toMatch(/^\d+\.\d+\.\d+$/);
  expect(body.operatingSystem).toEqual({ platform: 'windows', version: '11' });
  expect(body.coverage).toEqual({ status: 'complete', reported: 1, total: 1 });
  expect(body.counts).toMatchObject({ uploads: 1, downloads: 0, failed: 1 });
  expect(await nativeCalls(page, 'plugin:clipboard-manager|write_text')).toHaveLength(0);
  await page.getByRole('button', { name: 'Copy diagnostic report', exact: true }).click();
  const copies = await nativeCalls(page, 'plugin:clipboard-manager|write_text');
  expect(copies.at(-1)?.args.text).toBe(report);
  await page.getByRole('button', { name: 'Transfer troubleshooting guide', exact: true }).click();
  // The click handler lazy-loads the native opener before issuing the request.
  await expect.poll(async () => (await nativeCalls(page, 'plugin:opener|open_url')).at(-1)?.args.url)
    .toBe('https://github.com/caamer20/Telegram-Drive/blob/main/Docs/INCIDENT_AND_RELEASE_RECOVERY.md#interrupted-transfers-sync-conflicts-or-unexpected-deletions');
  for (const sentinel of sentinels) expect(report).not.toContain(sentinel);
  expect(report).not.toContain('sentinel-job');
  expect(report).not.toContain('937496121');
  expect(report).not.toContain('ownerId');
});

for (const total of [500, 501]) {
  test(`the transfer report identifies coverage for ${total} account transfers`, async ({ page }) => {
    const activityJobs = Array.from({ length: total }, (_, i) => ({
      id: `bounded-job-${i}`, ownerId: '101', filename: 'private upload', direction: 'upload',
      kind: 'local_upload', status: 'completed', progress: 100, createdAt: 1,
    }));
    await desktopFixture(page, { activityJobs });
    await page.goto('/');
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    await page.getByRole('navigation', { name: 'Library views' }).getByRole('button', { name: 'Activity' }).click();
    await page.getByRole('button', { name: 'Preview diagnostic report' }).click();
    const body = JSON.parse(await page.getByRole('textbox', { name: 'Diagnostic report preview' }).inputValue());
    expect(body.coverage).toEqual({ status: total === 500 ? 'complete' : 'partial', reported: 500, total });
    expect(body.counts).toMatchObject({ uploads: 500, downloads: 0, failed: 0 });
    expect(body.transfers).toHaveLength(500);
  });
}
