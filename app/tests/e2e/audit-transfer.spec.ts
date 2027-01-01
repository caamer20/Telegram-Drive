import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

type Direction = 'upload' | 'download';
const job = (id: string, direction: Direction, status = 'paused', ownerId = '101') => ({
  id, direction, status, ownerId, filename: id + '.txt', kind: direction === 'upload' ? 'local_upload' : 'download',
});

// Hold a copy of the native reply. Events, fresh action reads and account switches
// must still run while the first list is in flight.
async function start(page: Page, transfers: Array<ReturnType<typeof job> & { protectionMode?: string }>, multipleProfiles = false) {
  await desktopFixture(page, { transfers, populatedTransfers: true, multipleProfiles });
  await page.addInitScript(() => {
    const win = window as any;
    win.__TAURI_OS_PLUGIN_INTERNALS__ = { os_type: 'macos', platform: 'macos', arch: 'x86_64', version: '15', family: 'unix' };
    const state = win.__desktopTest, api = win.__TAURI_INTERNALS__, invoke = api.invoke;
    state.held = [];
    state.holdListing = true;
    api.invoke = async (command: string, args: unknown) => {
      const shouldHold = command === 'cmd_transfer_list' && state.holdListing;
      const reply = await invoke(command, args);
      if (!shouldHold) return reply;
      const rows = structuredClone(reply);
      await new Promise(resolve => state.held.push(resolve));
      if (state.failListing) throw new Error('Interrupted restore');
      return rows;
    };
  });
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'Preferences', exact: true })).toBeVisible();
  await expect.poll(() => page.evaluate(() => (window as any).__desktopTest.held.length)).toBeGreaterThan(0);
}

const release = (page: Page) => page.evaluate(() => {
  const state = (window as any).__desktopTest;
  state.holdListing = false;
  state.held.splice(0).forEach((resolve: () => void) => resolve());
});

for (const direction of ['upload', 'download'] as const) {
  test('a delayed startup list cannot undo a live ' + direction + ' removal or overwrite newer progress', async ({ page }) => {
    await start(page, [
      job('cleared', direction, 'failed'), job('active', direction), job('survivor', direction),
      job('other', direction === 'upload' ? 'download' : 'upload'),
    ]);
    const cleared = page.getByTestId('transfer-row-cleared');
    const progress = page.getByTestId('transfer-row-active').getByRole('progressbar');
    await page.evaluate(() => {
      const state = (window as any).__desktopTest;
      const [failed, active] = state.jobs;
      state.emit('transfer-upserted', { ...failed });
      Object.assign(active, { revision: 4, status: active.direction === 'upload' ? 'uploading' : 'downloading', progress: 71, transferredBytes: 710 });
      state.emit('transfer-upserted', { ...active });
      state.emit('transfer-upserted', { ...active, revision: 3, progress: 27, transferredBytes: 270 });
    });
    await expect(cleared).toBeVisible();
    await expect(progress).toHaveAttribute('aria-valuenow', '71');
    await page.evaluate(() => {
      const state = (window as any).__desktopTest;
      state.removed = state.jobs.shift();
      state.emit('transfer-removed', state.removed.id);
      // An earlier notification may be delivered a second time before the read finishes.
      state.emit('transfer-upserted', { ...state.removed });
    });
    await expect(cleared).toHaveCount(0);
    await release(page);
    await expect(page.getByTestId('transfer-row-survivor')).toBeVisible();
    await expect(page.getByTestId('transfer-row-other')).toBeVisible();
    await expect(cleared).toHaveCount(0);
    await expect(progress).toHaveAttribute('aria-valuenow', '71');
    expect(await nativeCalls(page, 'cmd_transfer_list')).toHaveLength(1);
    // Removing an ID only invalidates its outstanding snapshot. A later native job remains visible.
    await page.evaluate(() => {
      const state = (window as any).__desktopTest;
      const restored = { ...state.removed, status: 'paused', revision: 2 };
      state.jobs.push(restored);
      state.emit('transfer-upserted', restored);
    });
    await expect(cleared).toContainText('Paused');
    for (const action of ['enqueue_many', 'retry', 'cancel', 'clear_terminal']) {
      expect(await nativeCalls(page, 'cmd_transfer_' + action)).toHaveLength(0);
    }
  });
}

test('a startup list belongs to one account session even after switching back to the original owner', async ({ page }) => {
  await start(page, [job('old', 'upload'), job('work', 'download', 'paused', '202')], true);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.holdListing = false;
    state.jobs[0].id = 'new';
    state.jobs[0].filename = 'new.txt';
    state.accountControl.select(202);
  });
  await expect(page.getByTestId('transfer-row-work')).toBeVisible();
  await expect(page.getByTestId('transfer-row-old')).toHaveCount(0);
  await page.evaluate(() => (window as any).__desktopTest.accountControl.select(101));
  await expect(page.getByTestId('transfer-row-new')).toBeVisible();
  await release(page);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.emit('transfer-upserted', { ...state.jobs[1], revision: 5 });
    state.emit('transfer-upserted', { ...state.jobs[0], revision: 6, status: 'uploading', progress: 63, transferredBytes: 630 });
  });
  await expect(page.getByTestId('transfer-row-new').getByRole('progressbar')).toHaveAttribute('aria-valuenow', '63');
  await expect(page.getByTestId('transfer-row-old')).toHaveCount(0);
  await expect(page.getByTestId('transfer-row-work')).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_list')).toHaveLength(3);
});

test('clearing a real queue row rechecks current terminal jobs while the startup read is delayed', async ({ page }) => {
  await start(page, [job('failed', 'upload', 'failed'), job('kept', 'download')]);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.holdListing = false;
    state.emit('transfer-upserted', { ...state.jobs[0] });
  });
  const failed = page.getByTestId('transfer-row-failed');
  await expect(failed).toBeVisible();
  await page.getByTestId('transfer-center').getByRole('button', { name: 'Clear', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Clear upload records?' });
  await dialog.getByRole('button', { name: 'Clear records' }).click();
  await expect(failed).toHaveCount(0);
  await release(page);
  await expect(page.getByTestId('transfer-row-kept')).toBeVisible();
  await expect(failed).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_list')).toHaveLength(3);
  expect((await nativeCalls(page, 'cmd_transfer_clear_terminal')).map(call => call.args)).toEqual([
    { direction: 'upload', ownerId: '101', includeFailedAndCancelled: true, approvedRecords: [['failed', 'failed']] },
  ]);
});

test('a vault lock while restoring keeps the newest protected status without unveiling a filename', async ({ page }) => {
  await start(page, [{ ...job('locked', 'download'), protectionMode: 'vault' }, job('other', 'upload')]);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.vaultLocked = true;
    state.emit('vault-locked', 'auto_lock');
    state.emit('transfer-upserted', { ...state.jobs[0], status: 'waiting_for_unlock', revision: 2 });
  });
  const locked = page.getByTestId('transfer-row-locked');
  await expect(locked).toContainText('Waiting for unlock');
  await release(page);
  await expect(page.getByTestId('transfer-row-other')).toBeVisible();
  await expect(locked).toContainText('Waiting for unlock');
  await expect(locked).toHaveAccessibleName('Protected');
  await expect(page.getByText('locked.txt', { exact: true })).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_supply_prompt_token')).toHaveLength(0);
});

test('interrupted queue restoration reports one error and keeps both live listeners', async ({ page }) => {
  await start(page, [job('up', 'upload'), job('down', 'download')]);
  await page.evaluate(() => { (window as any).__desktopTest.failListing = true; });
  await release(page);
  await expect(page.getByText('The desktop transfer queue could not be loaded.', { exact: true })).toHaveCount(1);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    for (const item of state.jobs) state.emit('transfer-upserted', { ...item, revision: 5 });
  });
  await expect(page.getByTestId('transfer-row-up')).toBeVisible();
  await expect(page.getByTestId('transfer-row-down')).toBeVisible();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('signing out detaches from a pending transfer list without replaying another event', async ({ page }) => {
  await start(page, [job('previous', 'upload')]);
  await page.getByRole('button', { name: 'Log Out', exact: true }).click();
  await page.getByRole('dialog', { name: 'Sign Out' }).getByRole('button', { name: 'Sign Out', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'QR-first secure sign in', exact: true })).toBeVisible();
  await release(page);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.emit('transfer-upserted', { ...state.jobs[0], revision: 5, status: 'failed' });
  });
  await expect(page.getByTestId('transfer-center')).toHaveCount(0);
  await expect(page.getByText(/previous\.txt/)).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('a job cleared while the native listeners attach is absent from the restored queue', async ({ page }) => {
  await desktopFixture(page, { transfers: [job('gone', 'upload'), job('present', 'download')] });
  await page.addInitScript(() => {
    const win = window as any;
    win.__TAURI_OS_PLUGIN_INTERNALS__ = { os_type: 'macos', platform: 'macos', arch: 'x86_64', version: '15', family: 'unix' };
    const state = win.__desktopTest, api = win.__TAURI_INTERNALS__, invoke = api.invoke;
    api.invoke = async (command: string, args: any) => {
      if (command === 'plugin:event|listen' && args.event === 'transfer-removed') {
        await new Promise(resolve => { state.attachRemoval = resolve; });
      }
      return invoke(command, args);
    };
  });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  await page.waitForFunction(() => Boolean((window as any).__desktopTest.attachRemoval));
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    const gone = state.jobs.shift();
    state.emit('transfer-upserted', gone);
    state.emit('transfer-removed', gone.id);
    state.attachRemoval();
  });
  await expect(page.getByTestId('transfer-row-present')).toBeVisible();
  await expect(page.getByTestId('transfer-row-gone')).toHaveCount(0);
});

for (const { direction, status, privacy, prefix } of [
  { direction: 'upload', status: 'failed', privacy: { protectionMode: 'vault' }, prefix: 'Upload failed for ' },
  { direction: 'download', status: 'failed', privacy: { protectionMode: 'passphrase' }, prefix: 'Download failed: ' },
  { direction: 'download', status: 'completed', privacy: { protectionMode: 'vault_and_passphrase' }, prefix: 'Downloaded: ' },
  { direction: 'upload', status: 'failed', privacy: { protectMetadata: true }, prefix: 'Upload failed for ' },
  { direction: 'download', status: 'completed', privacy: { protectMetadata: true }, prefix: 'Downloaded: ' },
] as const) {
  const protection = 'protectionMode' in privacy ? privacy.protectionMode : 'legacy metadata';
  test('live ' + direction + ' (' + status + ') keeps ' + protection + ' names private after lock', async ({ page }) => {
    await start(page, [{ ...job('private-record', direction), ...privacy }]);
    await release(page);
    const row = page.getByTestId('transfer-row-private-record');
    await expect(row).toBeVisible();
    await page.evaluate(status => {
      const state = (window as any).__desktopTest;
      state.vaultLocked = true;
      state.emit('vault-locked', 'auto_lock');
      const item = state.jobs[0];
      Object.assign(item, {
        status, revision: 2, savePath: '/private-downloads/' + item.filename,
        error: status === 'failed' ? 'Permission denied: /private-downloads/' + item.filename : undefined,
      });
      state.emit('transfer-upserted', { ...item });
    }, status);
    const toast = page.locator('[data-sonner-toast]').filter({ hasText: prefix });
    await expect(toast).toBeVisible();
    expect(await toast.textContent()).not.toContain('private-');
    await expect(toast).toContainText(prefix + 'Protected');
    await expect(toast.getByRole('button', { name: 'Show in folder' })).toHaveCount(0);
    await expect(row).toHaveAccessibleName('Protected');
    await expect(row).not.toContainText('private-');
    expect(await nativeCalls(page, 'plugin:opener|reveal_item_in_dir')).toHaveLength(0);
  });
}

test('a standard live download keeps its filename and reveals the saved path', async ({ page }) => {
  await desktopFixture(page, {
    settings: { downloadWebdavTipSeen: true },
    transfers: [{ ...job('ordinary', 'download'), protectionMode: 'standard', protectMetadata: true, savePath: '/downloads/ordinary.txt' }],
  });
  await page.goto('/');
  await expect(page.getByTestId('transfer-row-ordinary')).toHaveAccessibleName('ordinary.txt');
  await page.evaluate(() => (window as any).__desktopTest.completeTransfer('ordinary', 92));
  const toast = page.locator('[data-sonner-toast]').filter({ hasText: 'Downloaded: ordinary.txt' });
  await toast.getByRole('button', { name: 'Show in folder' }).click();
  const calls = await nativeCalls(page, 'plugin:opener|reveal_item_in_dir');
  expect(calls.map(call => call.args.paths)).toEqual([['/downloads/ordinary.txt']]);
});
