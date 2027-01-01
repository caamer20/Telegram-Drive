import { expect, test, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { desktopFixture, nativeCalls } from './desktop-413-fixture';

// All journeys use the shipped App/provider tree. Only native/Tauri transport
// and Telegram responses are controlled; these are not real-transfer tests.
const transfer = (id: string, direction: 'upload' | 'download', status: string, extra: Record<string, unknown> = {}) => ({
  id, direction, kind: direction === 'upload' ? 'local_upload' : 'download', status,
  folderId: 9, messageId: 70, path: `/fixtures/${id}.zip`, filename: `${id}.zip`,
  progress: 0, transferredBytes: 0, totalBytes: 0, speedBytesPerSec: 0,
  queuePosition: 0, createdAt: 1, updatedAt: 1, ...extra,
});

async function ready(page: Page) {
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
}

test('desktop transfer sorting changes display order while preserving live transfers and file actions', async ({ page }) => {
  const picked = ['01', '02', '03', '04', '05'].map(n => `Batch ${n}.txt`);
  const dropped = ['08', '06', '10', '09', '07'].map(n => `Batch ${n}.txt`);
  await desktopFixture(page, { nativeDrag: true, pickedUploadPaths: picked.map(name => `/fixtures/${name}`),
    settings: { uploadProtectionPreference: 'standard' }, transfers: [
    transfer('upload-new', 'upload', 'uploading', { createdAt: 3000, updatedAt: 3000, progress: 25 }),
    transfer('upload-tie-b', 'upload', 'paused', { createdAt: 2000, queuePosition: 1 }),
    transfer('upload-old', 'upload', 'failed', { createdAt: 1000, updatedAt: 9000 }),
    transfer('upload-tie-a', 'upload', 'completed', { createdAt: 2000, queuePosition: 2 }),
    transfer('legacy-tie-z', 'upload', 'paused', { createdAt: 2000, queuePosition: undefined }),
    transfer('legacy-tie-a', 'upload', 'paused', { createdAt: 2000, queuePosition: undefined }),
    transfer('upload-legacy', 'upload', 'paused', { createdAt: undefined }),
    transfer('upload-invalid', 'upload', 'paused', { createdAt: -1 }),
    transfer('download-new', 'download', 'downloading', { createdAt: 4000 }),
    transfer('download-old', 'download', 'paused', { createdAt: 500 }),
  ] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  const sort = center.getByRole('combobox', { name: 'Sort transfers', exact: true });
  const uploads = center.getByRole('region', { name: 'Uploads', exact: true });
  const downloads = center.getByRole('region', { name: 'Downloads', exact: true });
  const uploadIds = () => uploads.locator('[data-testid^="transfer-row-"]').evaluateAll(rows => rows.map(row => row.getAttribute('data-testid')?.replace('transfer-row-', '')));
  const downloadIds = () => downloads.locator('[data-testid^="transfer-row-"]').evaluateAll(rows => rows.map(row => row.getAttribute('data-testid')?.replace('transfer-row-', '')));
  await expect(sort.locator('option:checked')).toHaveText('Oldest to newest');
  await expect.poll(uploadIds).toEqual(['upload-old', 'upload-tie-b', 'upload-tie-a', 'legacy-tie-a', 'legacy-tie-z', 'upload-new', 'upload-invalid', 'upload-legacy']);
  await expect.poll(downloadIds).toEqual(['download-old', 'download-new']);
  const queueBefore = await page.evaluate(() => (window as any).__desktopTest.transfers);
  const transferCallsBefore = await page.evaluate(() => (window as any).__desktopTest.calls.filter((call: any) => call.command.startsWith('cmd_transfer_')));
  await center.getByRole('button', { name: 'Close Transfers', exact: true }).focus();
  await page.keyboard.press('Tab');
  await expect(sort).toBeFocused();
  // Native select type-ahead exercises keyboard selection without opening an OS popup.
  await page.keyboard.press('n');
  await expect(sort.locator('option:checked')).toHaveText('Newest to oldest');
  await expect.poll(uploadIds).toEqual(['upload-new', 'upload-tie-a', 'upload-tie-b', 'legacy-tie-a', 'legacy-tie-z', 'upload-old', 'upload-invalid', 'upload-legacy']);
  await expect.poll(downloadIds).toEqual(['download-new', 'download-old']);
  expect(await page.evaluate(() => (window as any).__desktopTest.transfers)).toEqual(queueBefore);
  expect(await page.evaluate(() => (window as any).__desktopTest.calls.filter((call: any) => call.command.startsWith('cmd_transfer_')))).toEqual(transferCallsBefore);

  await page.evaluate(() => (window as any).__desktopTest.upsertTransfer('upload-new', { progress: 70 }));
  await expect(page.getByTestId('transfer-row-upload-new').getByRole('progressbar')).toHaveAttribute('aria-valuenow', '70');
  await page.getByTestId('transfer-row-upload-old').getByRole('button', { name: /Retry this file/ }).click();
  await expect(page.getByTestId('transfer-row-upload-old')).toContainText('Queued');
  expect((await nativeCalls(page, 'cmd_transfer_retry')).at(-1)?.args).toEqual({ id: 'upload-old', ownerId: '101' });
  await expect.poll(uploadIds).toEqual(['upload-new', 'upload-tie-a', 'upload-tie-b', 'legacy-tie-a', 'legacy-tie-z', 'upload-old', 'upload-invalid', 'upload-legacy']);
  await page.getByTestId('transfer-row-download-new').getByRole('button', { name: /^Cancel/ }).click();
  await expect(page.getByTestId('transfer-row-download-new')).toContainText('Cancelled');
  expect((await nativeCalls(page, 'cmd_transfer_cancel')).at(-1)?.args).toEqual({ id: 'download-new', ownerId: '101' });
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    const job = { ...state.transfers.find((item: any) => item.id === 'upload-new'), id: 'upload-incoming', path: '/fixtures/upload-incoming.zip', filename: 'upload-incoming.zip', createdAt: 5000, updatedAt: 5000, revision: 1, status: 'paused' };
    state.transfers.push(job);
    state.emit('transfer-upserted', job);
  });
  await expect.poll(uploadIds).toEqual(['upload-incoming', 'upload-new', 'upload-tie-a', 'upload-tie-b', 'legacy-tie-a', 'legacy-tie-z', 'upload-old', 'upload-invalid', 'upload-legacy']);
  await center.getByRole('button', { name: 'Close Transfers', exact: true }).click();
  await center.getByRole('button', { name: 'Open Transfers', exact: true }).click();
  await expect(sort.locator('option:checked')).toHaveText('Newest to oldest');
  await sort.selectOption({ label: 'Oldest to newest' });
  await expect.poll(uploadIds).toEqual(['upload-old', 'upload-tie-b', 'upload-tie-a', 'legacy-tie-a', 'legacy-tie-z', 'upload-new', 'upload-incoming', 'upload-invalid', 'upload-legacy']);

  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const batchRows = uploads.locator('p[title^="Batch "]');
  await expect(batchRows).toHaveText(picked);
  await page.evaluate(paths => (window as any).__desktopTest.emit('tauri://drag-drop', {
    paths, position: { x: 300, y: 300 },
  }), dropped.map(name => `/fixtures/${name}`));
  await expect(batchRows).toHaveText([...picked, ...dropped]);
  await sort.selectOption({ label: 'Newest to oldest' });
  await expect(batchRows).toHaveText([...picked, ...dropped].reverse());
  const batches = await nativeCalls(page, 'cmd_transfer_enqueue_many');
  expect(batches.map(call => call.args.requests.map((request: { filename: string }) => request.filename))).toEqual([picked, dropped]);
});

test('desktop verification with unknown progress shows its stage without a fabricated percentage', async ({ page }) => {
  await desktopFixture(page, { transfers: [transfer('verify-unknown', 'download', 'verifying', { progress: undefined })] });
  await ready(page);
  const row = page.getByTestId('transfer-row-verify-unknown');
  await expect(row).toContainText('Verifying file');
  await expect(row.getByRole('progressbar')).toHaveCount(0);
  await expect(row).not.toContainText(/\d+%/);
  await expect(row.locator('[style*="18%"]')).toHaveCount(0);
});

test('a failed or skipped transfer is not presented as completed work', async ({ page }) => {
  await desktopFixture(page, { transfers: [
    transfer('failed-upload', 'upload', 'failed', { error: 'Connection interrupted' }),
    transfer('kept-original', 'download', 'completed', { progress: 100, downloadOutcome: 'skipped' }),
  ] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  await expect(center.locator('header').first()).not.toContainText('Completed');
  await expect(center).toContainText('Needs attention');
  await expect(page.getByTestId('transfer-row-kept-original')).toContainText('Skipped — existing file kept');
});

test('a download waiting through cooldown can still be paused and resumed at queue level', async ({ page }) => {
  await desktopFixture(page, { transfers: [transfer('download-cooldown', 'download', 'cooldown')] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  const row = page.getByTestId('transfer-row-download-cooldown');
  await expect(center.getByRole('button', { name: 'Pause Downloads', exact: true })).toBeVisible();
  await center.getByRole('button', { name: 'Pause Downloads', exact: true }).click();
  await expect(row).toContainText('Paused');
  await center.getByRole('button', { name: 'Resume Downloads', exact: true }).click();
  await expect(row).toContainText('Queued');
});

test('an upload awaiting publication stays below 100 percent in the row and collapsed total', async ({ page }) => {
  await desktopFixture(page, { transfers: [
    transfer('publishing', 'upload', 'uploading', { progress: 99, transferredBytes: 4096, totalBytes: 4096 }),
  ] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  const row = center.getByTestId('transfer-row-publishing');
  await expect(row.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '99');
  await expect(row).toContainText('99% complete');
  await center.getByRole('button', { name: 'Close Transfers' }).click();
  await expect(center.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '99');
  await expect(center).toContainText('99% complete');
  await page.evaluate(() => (window as any).__desktopTest.upsertTransfer('publishing', { status: 'completed', progress: 100 }));
  await expect(center.getByRole('progressbar')).toHaveCount(0);
  await center.getByRole('button', { name: 'Open Transfers' }).click();
  await expect(row).toContainText('Completed');
});

test('desktop upload speed stays visible between rate samples and clears independently of downloads', async ({ page }) => {
  const mb = 1024 * 1024;
  await desktopFixture(page, { transfers: [
    transfer('burst', 'upload', 'uploading', { progress: 25, transferredBytes: 4 * mb, totalBytes: 16 * mb, speedBytesPerSec: 2 * mb }),
    transfer('steady', 'download', 'downloading', { progress: 50, transferredBytes: 8 * mb, totalBytes: 16 * mb, speedBytesPerSec: mb }),
  ] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  const header = center.locator('header').first();
  const upload = center.getByTestId('transfer-row-burst');
  const update = (patch: Record<string, unknown>) =>
    page.evaluate(patch => (window as any).__desktopTest.upsertTransfer('burst', patch), patch);

  await expect(upload.getByText('2 MB/s', { exact: true })).toBeVisible();
  await expect(header.getByText(/3 MB\/s/)).toBeVisible();
  await update({ progress: 50, transferredBytes: 8 * mb, speedBytesPerSec: 2 * mb });
  await expect(upload.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '50');
  await expect(upload.getByText('2 MB/s', { exact: true })).toBeVisible();
  await expect(header.getByText(/3 MB\/s/)).toBeVisible();

  await header.getByRole('button', { name: 'Close Transfers' }).click();
  await expect(upload).toHaveCount(0);
  await update({ progress: 75, transferredBytes: 12 * mb, speedBytesPerSec: 4 * mb });
  await expect(header.getByText(/5 MB\/s/)).toBeVisible();
  await header.getByRole('button', { name: 'Open Transfers' }).click();
  await expect(upload.getByText('4 MB/s', { exact: true })).toBeVisible();

  // The native sampler reports zero after sustained idle, then new throughput on recovery.
  await update({ speedBytesPerSec: 0 });
  await expect(upload.getByText(/\/s$/)).toHaveCount(0);
  await expect(header.getByText(/1 MB\/s/)).toBeVisible();
  await update({ progress: 87, transferredBytes: 14 * mb, speedBytesPerSec: 2 * mb });
  await expect(upload.getByText('2 MB/s', { exact: true })).toBeVisible();
  await expect(header.getByText(/3 MB\/s/)).toBeVisible();
  await update({ status: 'completed', progress: 100, transferredBytes: 16 * mb, speedBytesPerSec: 0 });
  await expect(upload).toContainText('Completed');
  await expect(upload.getByText(/\/s$/)).toHaveCount(0);
  await expect(header.getByText(/1 MB\/s/)).toBeVisible();
  await expect(center.getByTestId('transfer-row-steady').getByText('1 MB/s', { exact: true })).toBeVisible();
});

test('desktop transfer controls preserve queue direction, per-file cancellation, retry and details', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await desktopFixture(page, { transfers: [
    transfer('active-upload', 'upload', 'uploading', { progress: 68, transferredBytes: 680, totalBytes: 1000, protectionMode: 'standard', speedBytesPerSec: 100 }),
    transfer('active-download', 'download', 'downloading', { progress: 45, transferredBytes: 450, totalBytes: 1000 }),
    transfer('failed-upload', 'upload', 'failed', { error: 'Connection interrupted' }),
  ] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  const upload = page.getByTestId('transfer-row-active-upload');
  const download = page.getByTestId('transfer-row-active-download');
  const failed = page.getByTestId('transfer-row-failed-upload');
  await expect(failed.getByRole('button', { name: /^Cancel/ })).toHaveCount(0);
  await expect(upload.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '68');
  await expect(upload.getByRole('button', { name: /^Pause/ })).toHaveCount(0);
  await upload.locator('summary').click();
  await expect(upload.locator('dl')).toContainText('Photos');
  await center.getByRole('button', { name: 'Pause Uploads', exact: true }).click();
  await expect(upload).toContainText('Paused');
  await expect(download).toContainText('Downloading');
  expect((await nativeCalls(page, 'cmd_transfer_pause_all')).at(-1)?.args).toEqual({ direction: 'upload', ownerId: '101' });
  expect(await nativeCalls(page, 'cmd_transfer_pause')).toHaveLength(0);
  await center.getByRole('button', { name: 'Resume Uploads', exact: true }).click();
  await expect(upload).toContainText('Queued');
  expect((await nativeCalls(page, 'cmd_transfer_resume_all')).at(-1)?.args).toEqual({ direction: 'upload', ownerId: '101' });
  await failed.getByRole('button', { name: /Retry this file/ }).focus();
  await page.keyboard.press('Enter');
  await expect(failed).toContainText('Queued');
  expect((await nativeCalls(page, 'cmd_transfer_retry')).at(-1)?.args).toEqual({ id: 'failed-upload', ownerId: '101' });
  await upload.getByRole('button', { name: /^Cancel/ }).click();
  await expect(upload).toContainText('Cancelled');
  await expect(upload.getByRole('progressbar')).toHaveCount(0);
  expect((await nativeCalls(page, 'cmd_transfer_cancel')).at(-1)?.args).toEqual({ id: 'active-upload', ownerId: '101' });
  await expect(download).toContainText('Downloading');
  await center.getByRole('button', { name: 'Close Transfers', exact: true }).click();
  await expect(upload).toHaveCount(0);
  await center.getByRole('button', { name: 'Open Transfers', exact: true }).click();
  await expect(upload).toContainText('Cancelled');
  await page.evaluate(() => (window as any).__desktopTest.emit('transfer-upserted', {
    ...(window as any).__desktopTest.transfers.find((job: any) => job.id === 'active-upload'),
    status: 'completed', revision: 1, progress: 100,
  }));
  await expect(upload).toContainText('Cancelled');
  await center.getByRole('region', { name: 'Uploads', exact: true }).getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(upload).toBeVisible();
  await page.getByRole('dialog', { name: 'Clear upload records?' }).getByRole('button', { name: 'Clear records' }).click();
  await expect(upload).toHaveCount(0);
  await expect(download).toBeVisible();
  expect((await nativeCalls(page, 'cmd_transfer_clear_terminal')).at(-1)?.args).toEqual({
    direction: 'upload', includeFailedAndCancelled: true, ownerId: '101', approvedRecords: [['active-upload','cancelled']],
  });
});

test('the folder header grows only for visible selection actions and existing view, sort, search and picker actions work', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: ['/fixtures/New file.txt'] });
  await ready(page);
  await page.getByRole('group', { name: 'Photos', exact: true }).getByText('Photos', { exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Photos', exact: true })).toBeVisible();
  const file = page.getByText('Holiday folder photo.jpg', { exact: true });
  const header = page.getByRole('region', { name: 'Files', exact: true });
  const compact = (await header.boundingBox())!.height;
  const before = (await file.boundingBox())!.y;
  await file.click();
  await expect(page.getByText('1 file selected', { exact: true })).toBeVisible();
  const expanded = (await header.boundingBox())!.height;
  expect(expanded).toBeGreaterThan(compact);
  expect((await file.boundingBox())!.y - before).toBeCloseTo(expanded - compact, 0);
  for (const name of ['Download', 'Move to...', 'Share', 'Clear', 'Delete']) {
    await expect(header.getByRole('button', { name, exact: true })).toBeVisible();
  }
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(page.getByText('1 file selected', { exact: true })).toBeHidden();
  expect((await header.boundingBox())!.height).toBeCloseTo(compact, 0);
  expect((await file.boundingBox())!.y).toBeCloseTo(before, 0);
  await expect(page.getByRole('button', { name: 'Actions for Holiday folder photo.jpg', exact: true })).toBeVisible();
  await page.locator('[data-file-search]').fill('Holiday');
  await expect(file).toBeVisible();
  await page.getByRole('button', { name: 'Sort files', exact: true }).click();
  await page.getByRole('group', { name: 'Sort files', exact: true }).getByRole('button', { name: 'Date', exact: true }).click();
  await page.locator('[data-file-search]').click();
  await page.getByRole('button', { name: 'Switch to Grid', exact: true }).click();
  await expect(page.getByRole('group', { name: 'Holiday folder photo.jpg', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Switch to List', exact: true }).click();
  await expect(file).toBeVisible();
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await page.getByRole('dialog').getByRole('button', { name: /^Store Upload normally/ }).click();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
  expect((await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests[0]).toMatchObject({ filename: 'New file.txt', ownerId: '101', folderId: 9, protectionMode: 'standard' });
});

test('file filter shortcuts toggle the existing filter panel and keep its outside dismissal', async ({ page }) => {
  await desktopFixture(page);
  await ready(page);
  const toolbar = page.getByRole('region', { name: 'Files', exact: true });
  const panel = page.getByRole('dialog', { name: 'Search filters', exact: true });
  for (const name of ['File type', 'Date']) {
    await toolbar.getByRole('button', { name, exact: true }).click();
    await expect(panel).toBeVisible();
    await toolbar.getByRole('button', { name, exact: true }).click();
    await expect(panel).toBeHidden();
  }
  await toolbar.getByRole('button', { name: 'File type', exact: true }).click();
  await page.locator('[data-file-search]').click();
  await expect(panel).toBeHidden();
});

test('focused toolbar controls handle Enter without opening the selected file', async ({ page }) => {
  const es = JSON.parse(readFileSync(new URL('../../src/i18n/locales/es.json', import.meta.url), 'utf8'));
  await desktopFixture(page, { settings: { language: 'es' } });
  await ready(page);
  await page.getByRole('group', { name: 'Photos', exact: true }).getByText('Photos', { exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Photos', exact: true })).toBeVisible();
  await page.getByText('Holiday folder photo.jpg', { exact: true }).click();
  const fileActions = page.getByRole('button', { name: es.workspace.file_actions.replace('{{name}}', 'Holiday folder photo.jpg'), exact: true });
  await fileActions.focus();
  await page.keyboard.press('F2');
  const renameFile = page.getByRole('dialog', { name: es.files.rename_file, exact: true });
  const fileName = renameFile.getByRole('textbox', { name: es.files.file_name, exact: true });
  await expect(fileName).toBeFocused();
  await expect(fileName).toHaveValue('Holiday folder photo.jpg');
  await renameFile.getByRole('button', { name: es.common.close, exact: true }).click();
  await expect(renameFile).toHaveCount(0);
  await expect(fileActions).toBeFocused();
  expect(await nativeCalls(page, 'cmd_rename_file')).toHaveLength(0);
  await page.getByRole('button', { name: es.files.switch_grid, exact: true }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('group', { name: 'Holiday folder photo.jpg', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: es.viewer.close_preview, exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: es.files.move_to, exact: true }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(page.getByRole('button', { name: es.viewer.close_preview, exact: true })).toHaveCount(0);
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: es.files.folder_settings, exact: true }).click();
  await page.getByRole('button', { name: es.files.rename, exact: true }).click();
  const renameFolder = page.getByRole('dialog', { name: es.files.rename_folder, exact: true });
  await expect(renameFolder.getByRole('textbox', { name: es.files.folder_name, exact: true })).toBeFocused();
  await renameFolder.getByRole('button', { name: es.common.close, exact: true }).click();
  await expect(renameFolder).toHaveCount(0);
});

test('Telegram waits retain direction, timing and controls while network backoff stays distinct', async ({ page }) => {
  const then = new Date('2026-12-15T12:00:00Z');
  await page.clock.install({ time: then });
  await desktopFixture(page, { transfers: [
    transfer('media-wait', 'upload', 'cooldown', { retryAt: then.getTime()+90_000, errorCategory: 'rate_limit', error: 'FLOOD_PREMIUM_WAIT' }),
    transfer('retry-network', 'download', 'cooldown', { retryAt: then.getTime()+120_000, errorCategory: 'network' }),
    transfer('quota-denied', 'upload', 'failed', { errorCategory: 'other', error: 'Weekly bandwidth limit (250 GB) exceeded! Used: 251 GB' }),
  ] });
  await ready(page);
  const center = page.getByTestId('transfer-center');
  const media = page.getByTestId('transfer-row-media-wait');
  await expect(media).toContainText('Waiting for Telegram');
  await expect(media).toContainText('Next attempt');
  const counter = media.locator('time');
  await expect(counter).toBeVisible();
  const prior = await counter.textContent();
  await page.clock.fastForward(25_000);
  await expect(counter).not.toHaveText(prior!);
  await expect(page.getByTestId('transfer-row-retry-network')).not.toContainText('Waiting for Telegram');
  await expect(page.getByTestId('transfer-row-retry-network')).toContainText('Connection interrupted');
  await expect(page.getByTestId('transfer-row-quota-denied')).toContainText('Weekly quota');
  await expect(center.locator('header').first()).toContainText('Waiting for Telegram: 1');
  await center.getByRole('button', { name: 'Pause Uploads', exact: true }).click();
  await expect(media).toContainText('Paused');
  await expect(media.locator('time')).toHaveCount(0);
});

for (const status of ['failed', 'waiting_for_unlock']) {
  test('dual-mode download retry requests a file passphrase with a different open vault ' + status, async ({ page }) => {
    const promptHandle = '18446744073709551537';
    await desktopFixture(page, {
      transfers: [transfer('dual', 'download', status, { protectionMode: 'vault_and_passphrase' })],
      vault: { exists: true, is_unlocked: true }, promptHandle,
      fileAccess: {state: 'encrypted_key_missing', protection_mode: 'vault_and_passphrase'},
    });
    await ready(page);
    const retry = page.getByTestId('transfer-row-dual').getByRole('button', {name:/Retry this file|Provide encryption credentials/});
    await retry.click();
    const prompt = page.getByRole('dialog', { name: 'Encrypted with File Passphrase' });
    await expect(prompt).toBeVisible();
    await prompt.getByRole('button', { name: 'Cancel' }).click();
    expect(await nativeCalls(page, 'cmd_transfer_retry')).toHaveLength(0);
    await retry.click();
    await prompt.locator('input[type=password]').fill('synthetic-access-only');
    await prompt.getByRole('button', { name: 'Confirm' }).click();
    await expect.poll(async () => (await nativeCalls(page,'cmd_transfer_retry')).length).toBe(1);
    expect((await nativeCalls(page,'cmd_transfer_supply_prompt_token'))[0].args).toMatchObject({ promptToken: promptHandle, ownerId: '101' });
  });
}

test('the current account keeps the most recent wait through overlapping banner events', async ({ page }) => {
  await desktopFixture(page);
  await ready(page);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    const old = {ownerId:'101', operation:'Upload',active:true,waitKind:'FLOOD_WAIT',retryAt:Date.now()+120000};
    state.emit('telegram-cooldown',old);
    state.emit('telegram-cooldown',{...old,retryAt:old.retryAt+3600000});
    state.emit('telegram-cooldown',{...old,active:false});
  });
  const timer = page.locator('time').filter({hasText:/1:0[12]:/});
  await expect(timer).toBeVisible();
  await page.evaluate(() => (window as any).__desktopTest.emit('telegram-cooldown',{ownerId:'202',active:true,operation:'private-other',retryAt:Date.now()+7200000}));
  await expect(timer).toBeVisible();
  await expect(page.getByText('private-other',{exact:false})).toHaveCount(0);
});

test('strict ordering explains the next upload waiting behind a paused head', async ({ page }) => {
  await desktopFixture(page, {settings:{strictUploadOrder:true},transfers:[
    transfer('paused-head','upload','paused',{queuePosition:1}),
    transfer('pending-after','upload','pending',{queuePosition:2}),
  ]});
  await ready(page);
  await expect(page.getByTestId('transfer-row-pending-after')).toContainText('Strict upload order');
  await page.evaluate(() => (window as any).__desktopTest.upsertTransfer('paused-head',{status:'completed'}));
  await expect(page.getByTestId('transfer-row-pending-after')).not.toContainText('Strict upload order');
});

test('a vault change dismisses an unfinished file credential request without retrying', async ({ page }) => {
  await desktopFixture(page, {
    transfers: [transfer('revoked', 'download', 'waiting_for_unlock', { protectionMode: 'vault_and_passphrase' })],
    vault: { exists: true, is_unlocked: true },
    fileAccess: {state: 'encrypted_key_missing', protection_mode: 'vault_and_passphrase'},
  });
  await ready(page);
  await page.getByTestId('transfer-row-revoked').getByRole('button', {name:/Provide encryption credentials/}).click();
  const prompt = page.getByRole('dialog', { name: 'Encrypted with File Passphrase' });
  await prompt.locator('input[type=password]').fill('synthetic-in-progress');
  await page.evaluate(() => (window as any).__desktopTest.emit('vault-unlocked','recovery_import'));
  await expect(prompt).toHaveCount(0, {timeout: 1500});
  expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_transfer_retry')).toHaveLength(0);
});

test('a vault lock while a passphrase is being staged prevents supplying a retired credential', async ({ page }) => {
  await desktopFixture(page, {
    transfers: [transfer('stale', 'download', 'failed', { protectionMode: 'passphrase' })],
    holdPassphraseStaging: true, fileAccess: {state: 'encrypted_locked', protection_mode: 'passphrase'},
  });
  await ready(page);
  await page.getByTestId('transfer-row-stale').getByRole('button', {name:/Retry this file/}).click();
  const prompt = page.getByRole('dialog', { name: 'Encrypted with File Passphrase' });
  await prompt.locator('input[type=password]').fill('synthetic-in-progress');
  await prompt.getByRole('button', {name:'Confirm'}).click();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_stage_file_passphrase')).length).toBe(1);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.emit('vault-locked','sleep');
    state.releasePassphrases();
  });
  await expect(page.getByRole('dialog', { name: 'Encrypted with File Passphrase' })).toHaveCount(0);
  await expect(page.getByTestId('transfer-row-stale').getByRole('button', {name:/Retry this file/})).toBeEnabled();
  expect(await nativeCalls(page, 'cmd_transfer_supply_prompt_token')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_transfer_retry')).toHaveLength(0);
});

test('a right-to-left wait banner expires after sleep without a spoken ticker or a client retry', async ({page}) => {
  await page.clock.install({time: new Date('2026-12-17T16:00:00Z')});
  await desktopFixture(page, {settings:{language:'ar'}});
  await page.goto('/');
  await expect(page.locator('html')).toHaveAttribute('dir','rtl');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(() => (window as any).__desktopTest.emit('telegram-cooldown',{
    active:true,ownerId:'101',waitKind:'FLOOD_WAIT',operation:'Upload',retryAt:Date.now()+60000,
  }));
  const countdown = page.locator('time').filter({hasText:/0:0[01]:/});
  await expect(countdown).toHaveCount(1);
  await expect(countdown.locator('bdi')).toHaveAttribute('aria-hidden','true');
  await expect(countdown.locator('bdi')).toHaveAttribute('dir','ltr');
  await expect(page.locator('[role=status] time')).toHaveCount(0);
  await page.clock.fastForward(180000);
  await expect(countdown).toHaveCount(0);
  expect(await nativeCalls(page,'cmd_transfer_retry')).toHaveLength(0);
});
