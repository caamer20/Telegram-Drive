import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

const MIB = 1024 * 1024;

async function openStorage(page: Page) {
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  await page.evaluate(mib => {
    const state = (window as any).__desktopTest;
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    state.previewSize = 768;
    state.eligible = 256;
    state.insightCount = 23;
    bridge.invoke = async (name: string, args: any) => {
      const result = await invoke(name, args);
      if (name === 'cmd_storage_read') {
        if (state.failed) throw new Error('STORAGE_UNAVAILABLE: private-sentinel');
        const category = (id: string, size: number, count: number, reclaimable = 0, measured = true) => ({
          id, bytes: size * mib, fileCount: count, reclaimableBytes: reclaimable * mib, measured,
        });
        const snapshot = {
          ownerId: args.ownerId, freeBytes: null, limits: { previews: 1024 * mib, thumbnails: 128 * mib, converted: 2048 * mib },
          categories: [
            category('kept', 1536, 3), category('previews', state.previewSize, 8, state.eligible),
            category('thumbnails', 0, 0), category('nativePreviews', 32, 1, 32),
            category('downloads', 333, 4, 0, false), category('staging', 64, 2), category('converted', 128, 1, 128),
          ],
        };
        if (state.holdStorage && args.ownerId === '101') {
          return new Promise(resolve => { state.deliver = () => resolve(snapshot); });
        }
        return snapshot;
      }
      if (name === 'cmd_get_storage_insight') {
        const count = state.insightCount;
        const snapshot = {
          scanned_count: count, complete: false, duplicate_groups: args.view === 'duplicates' ? 1 : 0,
          files: [null, 9].map(folder_id => ({
            id: 42, folder_id, size: 160 * mib, encryption_state: 'plain', name: state.insightName ?? 'Shared report.pdf',
          })),
        };
        if (state.holdInsights && args.ownerId === '101') {
          return new Promise(resolve => { state.deliverInsights = () => resolve(snapshot); });
        }
        return snapshot;
      }
      if (name === 'cmd_cleanup_list') return [];
      return result;
    };
  }, MIB);
  await page.getByRole('button', { name: 'Your library', exact: true }).click();
  expect(await nativeCalls(page, 'cmd_storage_read')).toHaveLength(0);
  const tabs = page.getByRole('navigation', { name: 'Library views' });
  await tabs.getByRole('button', { name: 'Device storage' }).click();
  await expect(page.getByRole('heading', { name: 'Device storage', exact: true })).toBeVisible();
  return page.getByTestId('workspace-hub');
}

test('storage compares measured categories and indexed matches independently without writing on review or cancel', async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 700 });
  const hub = await openStorage(page);
  const table = hub.getByRole('table', { name: 'This device' });
  await expect(table).toBeVisible();
  await expect(hub.getByText('Available device space could not be read.')).toBeVisible();
  await expect(hub.getByText(/Last measured/)).toBeVisible();
  const previews = table.getByRole('row').filter({ hasText: 'Image and PDF previews' });
  await expect(previews).toContainText('768 MB');
  await expect(previews).toContainText('256 MB');
  await expect(previews.getByRole('meter')).toHaveAttribute('aria-valuetext', '768 MB');
  await expect(previews.getByRole('meter')).toHaveAttribute('aria-valuemax', String(1536 * MIB));
  await expect(table.getByRole('row').filter({ hasText: 'Thumbnails' })).toContainText('0 Bytes');
  const downloads = table.getByRole('row').filter({ hasText: 'Downloaded files' });
  await expect(downloads).toContainText('Not measured on this device');
  await expect(downloads).not.toContainText('333 MB');
  await expect(downloads.getByRole('meter')).toHaveCount(0);
  await table.getByRole('button', { name: 'Files', exact: true }).click();
  await expect(table.getByRole('row').nth(1)).toContainText('Image and PDF previews');
  const expand = previews.getByRole('button', { name: 'Image and PDF previews' });
  await expand.click();
  await expect(expand).toHaveAttribute('aria-expanded', 'true');
  await table.getByRole('button', { name: 'Review', exact: true }).click();
  const previewCard = hub.getByRole('article').filter({ hasText: 'Image and PDF previews' });
  await previewCard.getByRole('button', { name: 'Clear 256 MB' }).click();
  await hub.getByRole('alertdialog').getByRole('button', { name: 'Cancel' }).click();
  expect(await nativeCalls(page, 'cmd_storage_clear')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_get_storage_insight')).toHaveLength(0);

  const remote = hub.getByRole('region', { name: 'Indexed Telegram files' });
  for (const view of ['Large files', 'Old files', 'Duplicates']) {
    await remote.getByRole('button', { name: view, exact: true }).click();
    await expect(remote.getByText(/23 files scanned.*partial/i)).toBeVisible();
    await expect(remote.getByText(/2 matches/)).toBeVisible();
    await expect(remote).toContainText('320 MB');
    await expect(remote).not.toContainText('Shared report.pdf');
  }
  await expect(remote).toContainText('Duplicate groups');
  expect((await nativeCalls(page, 'cmd_get_storage_insight')).map(call => call.args)).toEqual(
    ['large', 'old', 'duplicates'].map(view => ({ view, ownerId: '101', largeThresholdBytes: 100 * MIB, oldFileDays: 365 })),
  );
  await remote.getByRole('button', { name: 'Review and clean up', exact: true }).click();
  await expect(hub.getByRole('heading', { name: 'Review and clean up', exact: true })).toBeVisible();
  for (const command of ['cmd_storage_clear', 'cmd_storage_limits', 'cmd_cleanup_schedule', 'cmd_cleanup_process']) {
    expect(await nativeCalls(page, command)).toHaveLength(0);
  }
});

test('stale local sizes are labeled and a change in eligibility before confirmation cannot clear a cache', async ({ page }) => {
  const hub = await openStorage(page);
  const refresh = hub.getByRole('button', { name: 'Refresh sizes', exact: true });
  const preview = hub.getByRole('article').filter({ hasText: 'Image and PDF previews' });
  await preview.getByRole('button', { name: 'Clear 256 MB' }).click();
  await page.evaluate(() => { (window as any).__desktopTest.eligible = 0; });
  await hub.getByRole('alertdialog').getByRole('button', { name: 'Clear cache' }).click();
  await expect(hub.getByRole('alert')).toContainText('Storage changed');
  await expect(preview.getByRole('button')).toBeDisabled();
  expect(await nativeCalls(page, 'cmd_storage_clear')).toHaveLength(0);
  await page.evaluate(() => { (window as any).__desktopTest.failed = true; });
  await refresh.click();
  await expect(hub.getByRole('alert')).toContainText('out of date');
  await expect(hub.getByText(/Last measured/)).toBeVisible();
  await expect(preview).toContainText('768 MB');
  await expect(hub).not.toContainText('private-sentinel');
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.failed = false; state.previewSize = 512;
  });
  await refresh.click();
  await expect(preview).toContainText('512 MB');
  await expect(hub.getByRole('alert')).toHaveCount(0);
});

test('reviewing Telegram matches opens the existing scoped results without a cleanup mutation', async ({ page }) => {
  const hub = await openStorage(page);
  const remote = hub.getByRole('region', { name: 'Indexed Telegram files' });
  await remote.getByRole('button', { name: 'Large files', exact: true }).click();
  await remote.getByRole('button', { name: 'Review matches', exact: true }).click();
  await expect(hub).toHaveCount(0);
  await expect(page.getByText('Shared report.pdf', { exact: true })).toHaveCount(2);
  expect((await nativeCalls(page, 'cmd_get_storage_insight')).every(call => call.args.view === 'large' && call.args.ownerId === '101')).toBe(true);
  expect(await nativeCalls(page, 'cmd_cleanup_schedule')).toHaveLength(0);
});

test('a late measurement and pending confirmation cannot clear or display data for another owner', async ({ page }) => {
  const hub = await openStorage(page);
  const remote = hub.getByRole('region', { name: 'Indexed Telegram files' });
  const preview = hub.getByRole('article').filter({ hasText: 'Image and PDF previews' });
  await expect(preview).toContainText('768 MB');
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.holdStorage = true;
    state.holdInsights = true;
  });
  await remote.getByRole('button', { name: 'Old files', exact: true }).click();
  await preview.getByRole('button', { name: 'Clear 256 MB' }).click();
  await hub.getByRole('alertdialog').getByRole('button', { name: 'Clear cache' }).click();
  await expect.poll(() => page.evaluate(() => {
    const state = (window as any).__desktopTest;
    return !!state.deliver && !!state.deliverInsights;
  })).toBe(true);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.owner = '202'; state.previewSize = 384; state.insightCount = 9;
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(hub).toHaveCount(0);
  await expect(page.getByText('Work folder photo.jpg', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Your library', exact: true }).click();
  await hub.getByRole('navigation', { name: 'Library views' }).getByRole('button', { name: 'Device storage' }).click();
  await expect(preview).toContainText('384 MB');
  await remote.getByRole('button', { name: 'Old files', exact: true }).click();
  await expect(remote).toContainText('9 files scanned');
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.deliver();
    state.deliverInsights();
  });
  await expect(hub.getByRole('alertdialog')).toHaveCount(0);
  await expect(preview).not.toContainText('768 MB');
  await expect(remote).not.toContainText('23 files scanned');
  expect(await nativeCalls(page, 'cmd_storage_clear')).toHaveLength(0);
});

test('reviewing the active storage view again uses the latest matches and coverage', async ({ page }) => {
  const hub = await openStorage(page);
  const remote = hub.getByRole('region', { name: 'Indexed Telegram files' });
  const large = remote.getByRole('button', { name: 'Large files', exact: true });
  const review = remote.getByRole('button', { name: 'Review matches', exact: true });
  await large.click();
  await review.click();
  await expect(page.getByText('Shared report.pdf', { exact: true })).toHaveCount(2);
  await expect(page.getByText('23 indexed results · partial inventory', { exact: true })).toBeVisible();
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.insightName = 'Updated report.pdf';
    state.insightCount = 29;
  });
  await page.getByRole('button', { name: 'Your library', exact: true }).click();
  await hub.getByRole('navigation', { name: 'Library views' }).getByRole('button', { name: 'Device storage' }).click();
  await large.click();
  await expect(remote).toContainText('29 files scanned');
  await review.click();
  await expect(page.getByText('Updated report.pdf', { exact: true })).toHaveCount(2);
  await expect(page.getByText('Shared report.pdf', { exact: true })).toHaveCount(0);
  await expect(page.getByText('29 indexed results · partial inventory', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_cleanup_schedule')).toHaveLength(0);
});

test('returning to a cached storage view restores its own partial inventory warning', async ({ page }) => {
  const hub = await openStorage(page);
  const remote = hub.getByRole('region', { name: 'Indexed Telegram files' });
  await remote.getByRole('button', { name: 'Large files', exact: true }).click();
  await remote.getByRole('button', { name: 'Review matches', exact: true }).click();
  await expect(hub).toHaveCount(0);
  const large = page.getByRole('button', { name: 'Large files', exact: true });
  const coverage = page.getByText('23 indexed results · partial inventory', { exact: true });
  await expect(coverage).toBeVisible();
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.insightCount = 31;
    state.insightName = 'Older report.pdf';
  });
  await page.getByRole('button', { name: 'Old files', exact: true }).click();
  await expect(page.getByText('31 indexed results · partial inventory', { exact: true })).toBeVisible();
  await large.click();
  await expect(page.getByText('Shared report.pdf', { exact: true })).toHaveCount(2);
  await expect(coverage).toBeVisible();
  expect((await nativeCalls(page, 'cmd_get_storage_insight')).map(call => call.args.view)).toEqual(['large', 'large', 'old']);
});

test('indexed storage matches remain available after losing connectivity', async ({ page }) => {
  const hub = await openStorage(page);
  await page.evaluate(() => window.dispatchEvent(new Event('offline')));
  const remote = hub.getByRole('region', { name: 'Indexed Telegram files' });
  await remote.getByRole('button', { name: 'Large files', exact: true }).click();
  await expect(remote).toContainText('23 files scanned');
  await remote.getByRole('button', { name: 'Review matches', exact: true }).click();
  await expect(page.getByText('Shared report.pdf', { exact: true })).toHaveCount(2);
  await expect(page.getByText('23 indexed results · partial inventory', { exact: true })).toBeVisible();
});
