import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

for (const direction of ['upload', 'download'] as const) {
  test(`completed-only ${direction} clear never includes a late failure`, async ({ page }) => {
    await desktopFixture(page, { populatedTransfers: true, transfers: [
      { id: 'finished', direction, kind: direction === 'upload' ? 'local_upload' : 'download',
        filename: 'finished.bin', status: 'completed' },
      { id: 'live', direction, kind: direction === 'upload' ? 'local_upload' : 'download',
        filename: 'live.bin', status: 'pending' },
    ] });
    await page.goto('/');
    const center = page.getByTestId('transfer-center');
    await expect(center.getByTestId('transfer-row-live')).toBeVisible();
    // Inject the event after the last snapshot, at the native command boundary.
    await page.evaluate(() => {
      const state = (window as any).__desktopTest;
      const api = (window as any).__TAURI_INTERNALS__;
      const invoke = api.invoke;
      api.invoke = (command: string, args: any) => {
        if (command === 'cmd_transfer_clear_terminal') {
          const live = state.jobs.find((row: any) => row.id === 'live');
          live.status = 'failed';
          live.revision++;
          state.emit('transfer-upserted', { ...live });
        }
        return invoke(command, args);
      };
    });
    await center.getByRole('button', { name: 'Clear', exact: true }).click();
    await expect(center.getByTestId('transfer-row-finished')).toHaveCount(0);
    await expect(center.getByTestId('transfer-row-live')).toContainText('Failed');
    expect((await nativeCalls(page, 'cmd_transfer_clear_terminal')).map(call => call.args)).toEqual([
      { direction, includeFailedAndCancelled: false, ownerId: '101', approvedRecords: [['finished','completed']] },
    ]);
  });

  test(`confirmed ${direction} clear asks again if work finishes after the final recheck`, async ({ page }) => {
    await desktopFixture(page, { populatedTransfers: true, transfers: [
      { id: 'broken', direction, kind: direction === 'upload' ? 'local_upload' : 'download',
        filename: 'broken.bin', status: 'failed' },
      { id: 'live', direction, kind: direction === 'upload' ? 'local_upload' : 'download',
        filename: 'live.bin', status: 'pending' },
    ] });
    await page.goto('/');
    const center = page.getByTestId('transfer-center');
    await center.getByRole('button', {name:'Clear', exact:true}).click();
    const dialog = page.getByRole('dialog', {name:`Clear ${direction} records?`});
    await expect(dialog).toContainText('Completed: 0');
    await page.evaluate(() => {
      const state = (window as any).__desktopTest;
      const api = (window as any).__TAURI_INTERNALS__;
      const invoke = api.invoke;
      api.invoke = (command: string, args: any) => {
        if (command === 'cmd_transfer_clear_terminal') {
          api.invoke = invoke;
          state.completeTransfer('live', 85);
        }
        return invoke(command, args);
      };
    });
    await dialog.getByRole('button',{name:'Clear records'}).click();
    await expect(dialog).toContainText('Completed: 1');
    await expect(dialog).toContainText('The queue changed');
    await dialog.getByRole('button',{name:'Cancel',exact:true}).click();
    await expect(center.getByTestId('transfer-row-live')).toContainText('Completed');
    await expect(center.getByTestId('transfer-row-broken')).toContainText('Failed');
    expect((await nativeCalls(page, 'cmd_transfer_clear_terminal')).map(call => call.args)).toEqual([
      { direction, includeFailedAndCancelled: true, ownerId: '101', approvedRecords: [['broken','failed']] },
    ]);
  });

  test(`Clear finished removes completed, failed and cancelled ${direction}s without clearing live work`, async ({ page }) => {
    await desktopFixture(page, { populatedTransfers: true });
    await page.goto('/');
    const center = page.getByRole('complementary', { name: 'Transfer activity', exact: true });
    const original = `Fixture ${direction}.bin`;
    await expect(center.getByText(original, { exact: true })).toBeVisible();

    const terminal = ['completed', 'failed', 'cancelled'];
    const retained = ['pending', 'paused', 'waiting_for_network', 'waiting_for_unlock', 'cooldown',
      direction === 'upload' ? 'uploading' : 'downloading'];
    await page.evaluate(({ direction, statuses }) => {
      const state = (window as any).__desktopTest;
      for (const [index, status] of [...statuses, 'foreign', 'persisting'].entries()) {
        const filename = `clear-${direction}-${status}.bin`;
        const job = { id: `clear-${direction}-${status}`, direction,
          kind: direction === 'upload' ? 'local_upload' : 'download',
          status: status === 'foreign' ? 'failed' : status === 'persisting' ? 'cancelled' : status,
          persistencePending: status === 'persisting', filename, path: `/fixture/${filename}`,
          messageId: 100 + index, ownerId: status === 'foreign' ? '202' : '101', folderId: 9,
          progress: 40, transferredBytes: 400, totalBytes: 1000, queuePosition: 10 + index,
          revision: 1, createdAt: Date.now(), updatedAt: Date.now() };
        state.jobs.push(job);
        state.emit('transfer-upserted', job);
      }
    }, { direction, statuses: [...terminal, ...retained] });
    for (const status of [...terminal, ...retained]) {
      const row = center.getByTestId(`transfer-row-clear-${direction}-${status}`);
      await expect(row.getByText(status === 'waiting_for_unlock' ? 'Protected' : `clear-${direction}-${status}.bin`, { exact: true })).toBeVisible();
      if (status === 'waiting_for_unlock') await expect(row).not.toContainText(`clear-${direction}-${status}.bin`);
    }
    await expect(center.getByText(`clear-${direction}-foreign.bin`, { exact: true })).toHaveCount(0);
    await expect(center.getByText(`clear-${direction}-persisting.bin`, { exact: true })).toBeVisible();

    await center.getByRole('button', {
      name: `Cancel ${original}`,
      exact: true,
    }).click();
    const cancelledRow = center.locator('article').filter({ has: page.getByText(original, { exact: true }) });
    await expect(cancelledRow).toContainText('Cancelled');
    const section = center.locator('section').filter({ has: page.getByText(direction === 'upload' ? 'Uploads' : 'Downloads', { exact: true }) });
    await section.getByRole('button', { name: 'Clear', exact: true }).click();
    const review = page.getByRole('dialog', {name:`Clear ${direction} records?`});
    await expect(review).toContainText('Cancelled: 2');
    await expect(review).toContainText(direction === 'upload' ? 'Failed: 2' : 'Completed: 2');
    expect(await nativeCalls(page, 'cmd_transfer_clear_terminal')).toHaveLength(0);
    await review.getByRole('button', { name: 'Clear records', exact: true }).click();

    for (const status of terminal) {
      await expect(center.getByText(`clear-${direction}-${status}.bin`, { exact: true })).toHaveCount(0);
    }
    await expect(center.getByText(original, { exact: true })).toHaveCount(0);
    if (direction === 'upload') await expect(center.getByText('Fixture retry.bin', { exact: true })).toHaveCount(0);
    else await expect(center.getByText('Fixture finished.bin', { exact: true })).toHaveCount(0);
    for (const status of retained) {
      await expect(center.getByTestId(`transfer-row-clear-${direction}-${status}`).getByText(status === 'waiting_for_unlock' ? 'Protected' : `clear-${direction}-${status}.bin`, { exact: true })).toBeVisible();
    }
    const otherDirection = direction === 'upload' ? 'download' : 'upload';
    await expect(center.getByText(`Fixture ${otherDirection}.bin`, { exact: true })).toBeVisible();
    await expect(center.getByText(direction === 'upload' ? 'Fixture finished.bin' : 'Fixture retry.bin', { exact: true })).toBeVisible();
    expect((await nativeCalls(page, 'cmd_transfer_clear_terminal')).map(call => call.args)).toEqual([
      { direction, includeFailedAndCancelled: true, ownerId: '101', approvedRecords: [
        [`clear-${direction}-cancelled`, 'cancelled'],
        [`clear-${direction}-completed`, 'completed'],
        [`clear-${direction}-failed`, 'failed'],
        [`${direction}-active`, 'cancelled'],
        direction === 'upload' ? ['upload-error', 'failed'] : ['download-done', 'completed'],
      ] },
    ]);
    const remaining = await page.evaluate(() => (window as any).__desktopTest.jobs.map((job: any) => job.id));
    expect(remaining).toContain(`clear-${direction}-foreign`);
    expect(remaining).toContain(`clear-${direction}-persisting`);
    await expect(center.getByText(`clear-${direction}-persisting.bin`, { exact: true })).toBeVisible();
    for (const status of retained) expect(remaining).toContain(`clear-${direction}-${status}`);
    for (const status of terminal) expect(remaining).not.toContain(`clear-${direction}-${status}`);

    // Only the not-yet-persisted terminal job remains. It cannot be cleared.
    await expect(section.getByRole('button', { name: 'Clear', exact: true })).toBeDisabled();
    expect(await nativeCalls(page, 'cmd_transfer_clear_terminal')).toHaveLength(1);
    expect(await page.evaluate(() => (window as any).__desktopTest.jobs.map((job: any) => job.id))).toEqual(remaining);
  });
}
