import { expect, test } from '@playwright/test';
import { desktopFixture } from './desktop-fixture';

test('Gallery and Photos keep valid media and reject extensionless suffix matches', async ({ page }) => {
  // The native search journey exercises the same names and expected memberships.
  const media = [
    ['A.jpg', 'jpg', 'image/jpeg'], ['B.BmP', 'bmp', 'image/bmp'], ['C.heif', 'heif', 'image/heif'],
    ['D.avif', 'avif', 'image/avif'], ['E.m4v', 'm4v', 'application/octet-stream'],
    ['notpng', '', 'application/octet-stream'], ['recording', '', 'video/webm'],
    ['photo', '', 'image/jpeg'], ['archive.zip', 'zip', 'image/jpeg'],
    ['Photo.JPG', 'mp4', 'video/mp4'], ['Summary.pdf', 'mp4', 'video/mp4'],
  ];
  const files = media.map(([name, file_ext, mime_type], index) => ({
    key: '42:' + (index + 1), id: index + 1, name, file_ext, mime_type, folder_id: 42, folderName: 'Photos',
    tags: [], collectionIds: [], size: 256, created_at: '2026-12-01T10:00:00Z', encryption_state: 'plain',
  }));
  await desktopFixture(page, { workspaceFiles: files });
  await page.addInitScript(files => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = (cmd: string, args: any) => {
      if (cmd !== 'cmd_search_local') return invoke(cmd, args);
      const ids = args.query.type === 'image' ? [1, 2, 3, 4, 8, 10] : [5, 7];
      const rows = files.filter(file => ids.includes(file.id));
      return Promise.resolve({ files: rows, total: rows.length, indexId: 'media', nextOffset: null, complete: true, offline: false, indexed: true });
    };
  }, files);
  await page.goto('/');
  await page.getByRole('button', { name: 'Gallery', exact: true }).click();
  const hub = page.getByTestId('workspace-hub');
  const visible = () => hub.locator('[data-file-key]').evaluateAll(nodes =>
    nodes.map(node => node.getAttribute('data-file-key')).sort());
  await expect.poll(visible).toEqual(['42:1', '42:10', '42:2', '42:3', '42:4', '42:5', '42:7', '42:8']);
  await hub.getByRole('button', { name: 'Photos', exact: true }).click();
  await expect.poll(visible).toEqual(['42:1', '42:10', '42:2', '42:3', '42:4', '42:8']);
  await hub.getByRole('button', { name: 'Videos', exact: true }).click();
  await expect.poll(visible).toEqual(['42:5', '42:7']);
});

for (const entry of ['Gallery', 'Next file', 'Queue']) {
  test(`${entry} opens MIME-only media in the correct player with its original source`, async ({ page }) => {
    const files = [
      { id: 42, name: 'Recording', file_ext: '', mime_type: 'video/webm' },
      { id: 43, name: 'Travel.webm', file_ext: 'webm', mime_type: 'video/webm' },
      { id: 44, name: 'backup.zip', file_ext: 'zip', mime_type: 'video/webm' },
    ].map(file => ({ ...file, key: '9:' + file.id, folder_id: 9, folderName: 'Photos', size: 2048,
      tags: [], collectionIds: [], created_at: '2026-01-02T12:00:00Z', encryption_state: 'plain' }));
    await desktopFixture(page, { workspaceFiles: files });
    await page.route('http://localhost:14201/stream/**', route => route.fulfill({ status: 204 }));
    await page.addInitScript(() => {
      const w = window as any;
      const bridge = w.__TAURI_INTERNALS__;
      const invoke = bridge.invoke;
      let queue = [{ messageId: 42, folderId: null, name: 'Queued audio', size: 1024, mimeType: 'audio/mpeg', encryptionState: 'plain' }];
      bridge.invoke = async (command: string, args: any) => {
        if (command === 'cmd_playback_read' || command === 'cmd_playback_mutate') {
          if (args.mutation?.type === 'remove_queue') {
            w.playedItem = args.mutation.file;
            queue = [];
          }
          return { ownerId: args.ownerId, items: [], queue, preferences: { volume: 1, speed: 1 } };
        }
        return invoke(command, args);
      };
    });
    await page.goto('/');
    await page.getByRole('button', { name: 'Gallery', exact: true }).click();
    const button = (name: string) => page.getByRole('button', { name, exact: true });
    await expect(button('Open Recording')).toBeVisible();
    await expect(button('Open backup.zip')).toHaveCount(0);
    await button(entry === 'Gallery' ? 'Open Recording' : 'Open Travel.webm').click();
    if (entry === 'Next file') await button('Next file').click();
    if (entry === 'Queue') {
      await button('Bookmarks & queue').click();
      await button('Queued audio').click();
      await expect(page.getByRole('dialog', { name: 'Queued audio', exact: true }).locator('audio'))
        .toHaveAttribute('src', /\/stream\/home\/42\?/);
      expect(await page.evaluate(() => (window as any).playedItem)).toMatchObject({ messageId: 42, folderId: null });
    } else {
      await expect(page.getByRole('dialog', { name: 'Recording', exact: true }).locator('video'))
        .toHaveAttribute('src', /\/stream\/9\/42\?/);
    }
    await page.keyboard.press('Escape');
    await expect(button('Open Recording')).toBeVisible();
  });
}

test('a captioned video keeps its original media type when enqueued and played after reload', async ({ page }) => {
  const files = [
    { id: 61, name: 'Holiday', file_ext: 'WeBm', mime_type: 'application/octet-stream' },
    { id: 62, name: 'Travel.webm', file_ext: 'webm', mime_type: 'video/webm' },
  ].map(file => ({ ...file, key: '9:' + file.id, folder_id: 9, folderName: 'Clips', size: 2048,
    tags: [], collectionIds: [], created_at: '2026-01-02T12:00:00Z', encryption_state: 'plain' }));
  await desktopFixture(page, { workspaceFiles: files });
  await page.route('http://localhost:14201/stream/**', route => route.fulfill({ status: 204 }));
  await page.addInitScript(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (command: string, args: any) => {
      if (command !== 'cmd_playback_read' && command !== 'cmd_playback_mutate') return invoke(command, args);
      const key = 'fixture-queue-' + args.ownerId;
      if (args.mutation?.type === 'enqueue') localStorage.setItem(key, JSON.stringify(args.mutation.files));
      if (args.mutation?.type === 'remove_queue') {
        (window as any).playedDescriptor = args.mutation.file;
        localStorage.removeItem(key);
      }
      return { ownerId: args.ownerId, items: [], queue: JSON.parse(localStorage.getItem(key) || '[]'),
        preferences: { volume: 1, speed: 1 } };
    };
  });
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await page.goto('/');
  await button('Gallery').click();
  await button('Select Holiday').click();
  await button('Add to playback queue').click();
  await expect.poll(() => page.evaluate(() => Object.keys(localStorage).some(key => key.startsWith('fixture-queue-')))).toBe(true);
  await page.reload();
  await button('Gallery').click();
  await button('Open Travel.webm').click();
  await button('Bookmarks & queue').click();
  await page.getByLabel('Playback queue', { exact: true }).getByRole('button', { name: 'Holiday', exact: true }).click();
  await expect(page.getByRole('dialog', { name: 'Holiday', exact: true }).locator('video'))
    .toHaveAttribute('src', /\/stream\/9\/61\?/);
  expect(await page.evaluate(() => (window as any).playedDescriptor)).toMatchObject({
    name: 'Holiday', messageId: 61, folderId: 9, mimeType: 'application/octet-stream',
  });
});
