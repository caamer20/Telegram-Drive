import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

for (const present of [true, false]) {
  test(`first-file guide from Home ${present ? 'opens the downloaded file' : 'stays usable when the file is gone'}`, async ({ page }) => {
    await desktopFixture(page, { settings: {
      driveTourSeen: true, layoutV1: { version: 1, startup: 'home' },
      driveGuideByAccount: { '101': {
        startedAt: Date.now() - 1000, dismissed: false, downloaded: true, opened: false,
        uploadedFile: { folderId: 9, messageId: present ? 42 : 9876 },
      } },
    } });
    await page.goto('/');
    const guide = page.getByRole('dialog', { name: 'Start with your first file' });
    const open = guide.getByRole('button', { name: 'Open', exact: true });
    await open.click();
    const preview = page.getByRole('dialog', { name: 'Holiday folder photo.jpg', exact: true });
    if (present) {
      await expect(preview).toBeVisible({ timeout: 12_000 });
      await expect(page.getByRole('status').filter({ hasText: 'You uploaded, downloaded, and opened the same Telegram file.' })).toBeVisible();
    } else {
      await expect(page.getByText('This preview is unavailable. You can skip it or download the original.', { exact: true })).toBeVisible();
      await expect(open).toBeEnabled();
      await expect(preview).toHaveCount(0);
      await guide.getByRole('button', { name: 'Do this later' }).click();
      await expect(guide).toHaveCount(0);
    }
  });
}

for (const exit of ['Escape', 'Finish'] as const) {
  test(`leaving the introduction with ${exit} respects the first-file choice`, async ({ page }) => {
    await desktopFixture(page, { settings: { driveTourSeen: false } });
    await page.goto('/');
    const tour = page.getByRole('dialog').filter({ has: page.getByRole('button', { name: 'Skip drive introduction' }) });
    await expect(tour).toBeVisible();
    if (exit === 'Escape') {
      await page.keyboard.press('Escape');
      await expect(tour).toHaveCount(0);
      await expect(page.getByRole('dialog', { name: 'Start with your first file' })).toHaveCount(0);
      await page.getByRole('button', { name: 'Preferences', exact: true }).first().click();
      await page.getByRole('button', { name: 'Help & FAQ', exact: true }).click();
      await page.getByRole('button', { name: 'Resume first-file guide', exact: true }).click();
    } else {
      await tour.getByRole('button', { name: 'Next', exact: true }).click();
      await tour.getByRole('button', { name: 'Next', exact: true }).click();
      await tour.getByRole('button', { name: 'Finish', exact: true }).click();
    }
    await expect(page.getByRole('dialog', { name: 'Start with your first file' })).toBeVisible();
    await expect(page.getByRole('dialog')).toHaveCount(1);
  });
}

test('first-file guide resumes after dismissal and completes only after the same upload is downloaded and opened', async ({ page }) => {
  const startedAt = Date.now() - 1000;
  await desktopFixture(page, {
    supporterState: 'inactive',
    pickedUploadPaths: ['/synthetic/First file.jpg'],
    settings: { driveTourSeen: true, driveGuideByAccount: { '101': { startedAt, dismissed: false, downloaded: false, opened: false } } },
  });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });

  let guide = page.getByRole('dialog', { name: 'Start with your first file', exact: true });
  await expect(guide).toBeVisible();
  await expect(guide).toContainText('Choose a file to upload');
  await guide.getByRole('button', { name: 'Do this later', exact: true }).click();
  await expect(guide).toHaveCount(0);

  await page.getByRole('button', { name: 'Preferences', exact: true }).first().click();
  await page.getByRole('button', { name: 'Help & FAQ', exact: true }).click();
  await page.getByRole('dialog', { name: 'Help & FAQ', exact: true }).getByRole('button', { name: 'Resume first-file guide', exact: true }).click();
  guide = page.getByRole('dialog', { name: 'Start with your first file', exact: true });
  await expect(guide).toBeVisible();

  await guide.getByRole('button', { name: 'Upload File', exact: true }).click();
  await page.getByRole('button', { name: /^Store Upload normally/ }).click();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
  const upload = (await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests[0];
  expect(upload).toMatchObject({ filename: 'First file.jpg', ownerId: '101', folderId: 9 });

  await page.evaluate(id => (window as any).__desktopTest.completeTransfer(id, 77), upload.id);
  await expect(guide.getByRole('button', { name: 'Download file', exact: true })).toBeEnabled();
  await guide.getByRole('button', { name: 'Download file', exact: true }).click();
  await page.getByRole('dialog', { name: 'Confirm download', exact: true }).getByRole('button', { name: 'Download', exact: true }).click();
  const collision = page.getByRole('dialog', { name: 'When a filename already exists', exact: true });
  if (await collision.isVisible().catch(() => false)) {
    await collision.getByRole('radio', { name: /Keep both/ }).check();
    await collision.getByRole('button', { name: 'Continue download', exact: true }).click();
  }
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(2);
  const download = (await nativeCalls(page, 'cmd_transfer_enqueue_many'))[1].args.requests[0];
  expect(download).toMatchObject({ direction: 'download', messageId: 77, ownerId: '101', folderId: 9 });

  await page.evaluate(id => (window as any).__desktopTest.completeTransfer(id, 77), download.id);
  await expect(guide.getByRole('button', { name: 'Open', exact: true })).toBeEnabled();
  await guide.getByRole('button', { name: 'Open', exact: true }).click();
  const complete = page.getByRole('status').filter({ hasText: 'You uploaded, downloaded, and opened the same Telegram file.' });
  await expect(complete).toBeVisible();
  await expect(page.getByRole('dialog', { name: 'First file.jpg', exact: true })).toBeVisible({ timeout: 30_000 });

  await complete.getByRole('button', { name: 'Finish', exact: true }).click();
  await expect(guide).toHaveCount(0);
  await expect(page.getByRole('dialog', { name: 'First file.jpg', exact: true })).toBeVisible({ timeout: 30_000 });
  const calls = await page.evaluate(() => (window as any).__desktopTest.calls);
  expect(calls.some((call: any) => call.command === 'cmd_record_file_opened' && call.args.ownerId === '101' && call.args.messageId === 77)).toBe(true);
  expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
});

test('first-file progress stays with its Telegram account and failed transfers get recovery guidance', async ({ page }) => {
  const startedAt = Date.now() - 1000;
  await desktopFixture(page, {
    populatedTransfers: true,
    settings: {
      driveTourSeen: true,
      driveGuideByAccount: {
        '101': { startedAt, dismissed: true, uploadedFile: { folderId: 9, messageId: 77 }, downloaded: true, opened: true },
        '202': { startedAt, dismissed: false, downloaded: false, opened: false },
      },
    },
  });
  await page.goto('/');
  await expect(page.getByRole('dialog', { name: 'Start with your first file', exact: true })).toHaveCount(0);

  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    const failed = state.jobs.find((job: any) => job.id === 'upload-error');
    failed.ownerId = '202';
    state.owner = '202';
    document.dispatchEvent(new Event('visibilitychange'));
  });
  const guide = page.getByRole('dialog', { name: 'Start with your first file', exact: true });
  await expect(guide).toBeVisible();
  await expect(guide.getByRole('button', { name: 'Upload File', exact: true })).toBeEnabled();
  await expect(guide.getByRole('button', { name: 'Download file', exact: true })).toHaveCount(0);
  await expect(guide.getByText('If a transfer fails or is skipped, open Transfers to review its status. Retry failed transfers, then continue after they complete.', { exact: true })).toBeVisible();
  await guide.getByRole('button', { name: 'Transfers', exact: true }).click();
  await expect(guide).toHaveCount(0);
  await expect(page.getByTestId('transfer-center')).toBeVisible();

  await page.evaluate(() => {
    (window as any).__desktopTest.owner = '101';
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(guide).toHaveCount(0);
});

test('a 4.2.1 profile with a completed concept tour skips the new guide until the user resumes it', async ({ page }) => {
  await desktopFixture(page, {
    // A null guide map represents the absent field in a saved pre-4.3 settings file.
    settings: { driveTourSeen: true, driveGuideByAccount: null },
  });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole('dialog', { name: 'Start with your first file', exact: true })).toHaveCount(0);

  await page.getByRole('button', { name: 'Preferences', exact: true }).first().click();
  await page.getByRole('button', { name: 'Help & FAQ', exact: true }).click();
  const help = page.getByRole('dialog', { name: 'Help & FAQ', exact: true });
  await expect(help.getByRole('button', { name: 'Resume first-file guide', exact: true })).toBeVisible();
  await help.getByRole('button', { name: 'Resume first-file guide', exact: true }).click();
  await expect(page.getByRole('dialog', { name: 'Start with your first file', exact: true })).toBeVisible();
});

const recoveryCases = [
  { name: 'network failure opens proxy settings', status: 'error', category: 'network', copy: 'Connection is unavailable. Check internet or proxy settings, then retry.', action: 'Proxy', destination: 'Proxy Configuration' },
  { name: 'Telegram backoff stays automatic and shows its retry time', status: 'cooldown', category: 'rate_limit', retryAt: Date.now() + 60_000, copy: 'Telegram is applying a cooldown. Wait for it to finish before retrying.', nextAttempt: true },
  { name: 'vault lock opens encryption settings without changing the queued protection', status: 'waiting_for_unlock', category: 'unlock', protectionMode: 'vault', copy: 'Unlock the vault or enter the passphrase, then retry in Transfers. Protection stays enabled.', action: 'Encryption', destination: 'Encryption' },
  { name: 'unavailable source opens the normal upload picker', status: 'error', category: 'source_missing', copy: 'The selected file is no longer available. Choose it again to start a new upload.', action: 'Upload File', destination: 'upload-picker' },
  { name: 'storage failure opens device storage controls', status: 'error', category: 'storage', copy: 'Storage is unavailable or full. Free space or choose another download location, then retry.', action: 'Device storage', destination: 'storage' },
  { name: 'unconfirmed upload opens the library before retrying', status: 'error', category: 'interrupted', copy: 'Telegram may have accepted this upload before confirmation was saved. Check your library for a matching file before retrying.', action: 'Your library', destination: 'library' },
  { name: 'upload verification warns against adding the file again', status: 'verifying', category: undefined, copy: 'Telegram is still confirming this upload. Wait in Transfers for a final status before adding it again.', nextAttempt: false },
] as const;

for (const recovery of recoveryCases) {
  test(`first-file recovery: ${recovery.name}`, async ({ page }) => {
    const startedAt = Date.now() - 1000;
    await desktopFixture(page, {
      pickedUploadPaths: ['/synthetic/Replacement.jpg'],
      transfers: [{
        id: 'guide-recovery', direction: 'upload', kind: 'local_upload', status: recovery.status,
        ownerId: '101', folderId: 9, filename: 'Guide source.jpg', path: '/synthetic/Guide source.jpg',
        errorCategory: recovery.category, protectionMode: 'protectionMode' in recovery ? recovery.protectionMode : undefined,
        retryAt: 'retryAt' in recovery ? recovery.retryAt : undefined,
        createdAt: startedAt + 1, updatedAt: startedAt + 1, revision: 1, queuePosition: 0,
        progress: 0, transferredBytes: 0, totalBytes: 12, speedBytesPerSec: 0,
      }],
      workspaceFiles: recovery.destination === 'library' ? [{ id: 77, name: 'Guide source.jpg', size: 12, sizeStr: '12 B', folder_id: 9, type: 'file', key: '9:77', folderName: 'Photos', tags: [], collectionIds: [] }] : [],
      settings: {
        driveTourSeen: true,
        driveGuideByAccount: { '101': { startedAt, dismissed: false, downloaded: false, opened: false } },
      },
    });
    await page.goto('/');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
    const guide = page.getByRole('dialog', { name: 'Start with your first file', exact: true });
    await expect(guide).toContainText(recovery.copy);

    if (recovery.action && recovery.destination === 'Proxy Configuration') {
      await guide.getByRole('button', { name: recovery.action, exact: true }).click();
      await expect(page.getByRole('dialog').getByText(recovery.destination, { exact: true })).toBeVisible({ timeout: 30_000 });
    } else if (recovery.action && recovery.destination === 'Encryption') {
      await guide.getByRole('button', { name: recovery.action, exact: true }).click();
      await expect(page.getByRole('dialog').getByRole('heading', { name: recovery.destination, exact: true })).toBeVisible({ timeout: 30_000 });
      const queued = await page.evaluate(() => (window as any).__desktopTest.jobs.find((item: any) => item.id === 'guide-recovery'));
      expect(queued).toMatchObject({ ownerId: '101', protectionMode: 'vault', folderId: 9 });
      expect(await nativeCalls(page, 'cmd_transfer_retry')).toHaveLength(0);
    } else if (recovery.destination === 'upload-picker') {
      await guide.getByRole('button', { name: 'Upload File', exact: true }).last().click();
      await page.getByRole('button', { name: /^Store Upload normally/ }).click();
      await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
      expect((await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests[0]).toMatchObject({ filename: 'Replacement.jpg', ownerId: '101', folderId: 9 });
    } else if (recovery.destination === 'storage' || recovery.destination === 'library') {
      await guide.getByRole('button', { name: recovery.action!, exact: true }).click();
      const workspace = page.getByTestId('workspace-hub');
      await expect(workspace.getByRole('navigation', { name: 'Library views' })).toBeVisible({ timeout: 30_000 });
      await expect(workspace.getByRole('heading', { name: recovery.destination === 'storage' ? 'Device storage' : 'Your library', exact: true })).toBeVisible({ timeout: 30_000 });
      if (recovery.destination === 'library') await expect(workspace.getByRole('searchbox').first()).toHaveValue('Guide source.jpg', { timeout: 30_000 });
      await workspace.getByRole('button', { name: 'Back', exact: true }).click();
      await expect(guide).toBeVisible();
    } else if (recovery.nextAttempt) {
      await expect(guide.getByText(/Next attempt:/)).toBeVisible();
      await expect(guide.getByRole('button', { name: 'Retry', exact: true })).toHaveCount(0);
    } else {
      await expect(guide.getByRole('button', { name: 'Retry', exact: true })).toHaveCount(0);
    }
  });
}

for (const status of ['failed', 'completed'] as const) {
  test('first-file guide keeps the local name private for a ' + status + ' protected upload', async ({ page }) => {
    const startedAt = Date.now() - 1000;
    await desktopFixture(page, {
      vaultState: 'locked', fileAccess: { state: 'encrypted_locked', protection_mode: 'vault' },
      transfers: [{
        id: 'protected-guide', direction: 'upload', kind: 'local_upload', ownerId: '101', folderId: 9,
        protectionMode: 'vault', filename: 'Private name.jpg', path: '/synthetic/Private name.jpg',
        status, createdAt: startedAt + 1,
        ...(status === 'failed' ? { errorCategory: 'interrupted' } : { messageId: 77 }),
      }],
      settings: {
        driveTourSeen: true,
        driveGuideByAccount: { '101': { startedAt, dismissed: false, downloaded: false, opened: false } },
      },
    });
    await page.goto('/');
    const guide = page.getByRole('dialog', { name: 'Start with your first file' });
    if (status === 'failed') {
      await guide.getByRole('button', { name: 'Your library', exact: true }).click();
      const query = page.getByTestId('workspace-hub').getByRole('searchbox').first();
      await expect(query).toBeVisible();
      await expect(query).toHaveValue('');
    } else {
      await guide.getByRole('button', { name: 'Download file', exact: true }).click();
      const dialog = page.getByRole('dialog', { name: 'Confirm download', exact: true });
      await expect(dialog).toBeVisible();
      const saves = await nativeCalls(page, 'plugin:dialog|save');
      expect(saves.map(call => call.args.options.defaultPath)).toEqual(['telegram-file-77']);
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
    }
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_transfer_retry')).toHaveLength(0);
  });
}
