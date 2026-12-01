import { expect, test } from '@playwright/test';
import { desktopFixture } from './desktop-fixture';

test('transfer support summary previews useful states and excludes sentinel private fields', async ({ page }) => {
  const sentinels = ['SENTINEL_PRIVATE_NAME', '/Users/SENTINEL_PRIVATE_PATH', 'https://sentinel.invalid/token', 'ACCOUNT_SENTINEL_731', 'RAW_SENTINEL_ERROR'];
  await desktopFixture(page, {
    activityJobs: [{
      id: 'sentinel-job', ownerId: '101', direction: 'upload', kind: 'local_upload', status: 'failed',
      filename: sentinels[0], path: sentinels[1], url: sentinels[2], accountId: sentinels[3], error: sentinels[4],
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
  for (const sentinel of sentinels) expect(report).not.toContain(sentinel);
  expect(report).not.toContain('sentinel-job');
  expect(report).not.toContain('ownerId');
});
