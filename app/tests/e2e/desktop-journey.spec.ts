import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

const clip = {
  ownerId: '101', id: 42, folder_id: 9, key: '9:42', folderName: 'Photos',
  name: 'Holiday folder video.mp4', size: 1024, file_ext: 'mp4', mime_type: 'video/mp4',
  encryption_state: 'plain', created_at: '2026-09-07T12:00:00Z', tags: [], collectionIds: [],
};

// The desktop fixture supplies the profile, native event bus, persisted queue and file list.
// Supply a saved rule, an in-progress clip and a reclaimable preview through the same bridge.
async function supplyLibrary(page: Page) {
  await page.evaluate(file => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (name: string, args: any) => {
      const reply = await invoke(name, args);
      if (name === 'cmd_workspace_read') return { ...reply, searches: [{
        id: 'trip', name: 'Trip videos', query: 'Holiday', filters: { type: 'video' }, tags: [],
      }] };
      if (name === 'cmd_search_local' && args.query.type === 'video') {
        return { ...reply, files: [file], total: 1, nextOffset: null };
      }
      if (name === 'cmd_playback_read') return { ...reply, items: [{
        ownerId: file.ownerId, mediaId: '101:9:42', folderId: file.folder_id, messageId: file.id,
        name: file.name, size: file.size, mimeType: file.mime_type, encryptionState: file.encryption_state,
        positionMs: 85_000, durationMs: 230_000, completed: false, volume: 1, speed: 1, updatedAt: 1, bookmarks: [],
      }] };
      if (name === 'cmd_storage_read') return {
        ownerId: args.ownerId, freeBytes: 8_000_000, limits: { previews: 1048576, converted: 1048576, thumbnails: 1048576 },
        categories: [{ id: 'previews', bytes: 1024, fileCount: 1, reclaimableBytes: 1024, measured: true }],
      };
      return reply;
    };
  }, clip);
}

test('a customized desktop survives a hidden restart, Home, library review, help and reconnection', async ({ page }) => {
  await page.clock.install();
  await page.setViewportSize({ width: 1000, height: 700 });
  const preferences = { fileSortField: 'size', fileSortDirection: 'desc', maxConcurrentDownloads: 3, showExistingFolderTip: false };
  await desktopFixture(page, {
    exerciseFolderMutations: true, video: true, holdStream: true, workspaceFiles: [clip],
    persistTransfersAcrossReload: true, supporterState: 'needs_refresh', settings: preferences,
    transfers: [{ id: 'trip', direction: 'upload', kind: 'local_upload', filename: 'Trip.zip', status: 'failed' }],
  });
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  const stored = () => page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['settings.json']);
  const queue = () => page.evaluate(() => (window as any).__desktopTest.jobs);
  const reconnect = async () => {
    await expect(page.getByText('Disconnected from Telegram', { exact: true })).toBeVisible();
    await page.evaluate(() => { (window as any).__desktopTest.folderServiceOnline = true; });
    await page.clock.fastForward(10_100);
    await expect(page.getByText('Connected to Telegram', { exact: true })).toBeVisible();
  };

  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Recents', exact: true })).toBeVisible();
  await reconnect();
  const before = await queue();
  await button('Saved Messages').click();
  await page.getByText('Holiday saved video.mp4', { exact: true }).click();
  const selected = page.getByText('1 file selected', { exact: true });
  await expect(selected).toBeVisible();
  const initialReads = await nativeCalls(page, 'cmd_get_files');
  expect(initialReads.at(-1)?.args).toMatchObject({ ownerId: '101', folderId: null });
  await button('Hide sidebar').click();
  await button('Restore expanded sidebar').click();
  await page.keyboard.press('Control+b');
  await expect(button('Expand Sidebar')).toBeVisible();
  await button('Hide sidebar').click();
  await button('Restore compact sidebar').click();
  await page.keyboard.press('Control+b');
  await expect(button('Restore compact sidebar')).toBeVisible();
  await expect(selected).toBeVisible();
  await expect(page.getByText('Holiday saved video.mp4', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_get_files')).toHaveLength(initialReads.length);
  await expect.poll(async () => (await stored()).settings.layoutV1?.sidebarHidden).toBe(true);

  await page.reload();
  await button('Restore compact sidebar').click();
  await button('Expand Sidebar').click();
  await reconnect();
  await button('Appearance').click();
  const layout = page.getByRole('group', { name: 'Layout', exact: true });
  await layout.getByLabel('Density').selectOption('compact');
  await layout.getByLabel('Open on startup').selectOption('home');
  await layout.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(layout.getByLabel('Open on startup')).toHaveValue('recents');
  await expect(layout.getByLabel('Density')).toHaveValue('classic');
  await layout.getByLabel('Density').selectOption('comfortable');
  await layout.getByLabel('Open on startup').selectOption('home');
  await button('Apply layout').click();
  await expect.poll(async () => (await stored()).settings.layoutV1?.startup).toBe('home');

  await page.reload();
  const home = page.getByRole('region', { name: 'Home', exact: true });
  await expect(home.getByRole('heading', { name: 'Jump back in' })).toBeVisible();
  await reconnect();
  await supplyLibrary(page);
  await button('Back to files').click();
  await button('Home').click();
  const resume = home.getByText('1:25', { exact: true });
  await expect(resume).toBeVisible();
  const hub = page.getByTestId('workspace-hub');
  const library = (name: string) => hub.getByRole('button', { name, exact: true });
  await button('Smart folders').click();
  await library('Trip videos').click();
  const openClip = library('Open ' + clip.name);
  await expect(openClip).toBeVisible();
  await library('Photo timeline').click();
  await library('Videos').click();
  await expect(hub.locator('[data-file-key="9:42"]')).toHaveCount(1);
  await openClip.click();
  const preview = page.getByRole('dialog', { name: clip.name, exact: true });
  await expect(preview).toBeVisible();
  await page.keyboard.press('Control+b');
  await expect(preview).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(openClip).toBeFocused();
  await library('Back').click();
  await expect(resume).toBeVisible();
  await expect(button('Collapse Sidebar')).toBeVisible();

  await page.locator('#desktop-notifications').click();
  const notifications = page.getByRole('dialog', { name: 'Notifications', exact: true });
  await notifications.getByRole('button', { name: 'Review', exact: true }).click();
  await expect(page.getByTestId('transfer-row-trip')).toBeFocused();
  await button('Storage').click();
  const table = hub.getByRole('table', { name: 'This device' });
  await table.getByRole('button', { name: 'Review' }).click();
  await hub.getByRole('button', { name: 'Clear 1 KB', exact: true }).click();
  await hub.getByRole('alertdialog').getByRole('button', { name: 'Cancel' }).click();
  await library('Back').click();

  await button('Commands').click();
  await page.getByRole('searchbox', { name: 'Commands' }).fill('Layout');
  await page.keyboard.press('Enter');
  await expect(layout.getByLabel('Density')).toHaveValue('comfortable');
  const tip = button('Help · Settings');
  await tip.click();
  await expect(page.getByRole('dialog', { name: 'Help · Settings' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(tip).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(resume).toBeVisible();

  await page.reload();
  await expect(home.getByRole('heading', { name: 'Recent files' })).toBeVisible();
  await reconnect();
  await expect(page.getByTestId('transfer-row-trip')).toContainText('Trip.zip');
  expect(await queue()).toEqual(before);
  expect(await stored()).toMatchObject({
    supporter_activation: 'preserve-existing-license',
    settings: { ...preferences, sidebarCollapsed: false, layoutV1: { startup: 'home', density: 'comfortable', sidebarHidden: false } },
  });
  await expect(page.getByRole('complementary', { name: /Sponsored advertisement/ })).toHaveCount(0);
  for (const command of ['cmd_begin_supporter_checkout', 'cmd_transfer_retry', 'cmd_transfer_clear_terminal',
    'cmd_workspace_mutate', 'cmd_storage_clear', 'cmd_storage_limits', 'cmd_playback_mutate']) {
    expect(await nativeCalls(page, command), command).toHaveLength(0);
  }
});
