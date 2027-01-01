import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

const saved = async (page: Page) => {
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  await expect(page.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
};

for (const mode of ['ordinary', 'multipart', 'partial failure'] as const) {
  test(`bulk deletion reconciles completed ${mode} requests without retargeting the selection`, async ({ page }) => {
    await desktopFixture(page, { extraPhoto: true, multipart: mode === 'multipart' });
    await page.addInitScript(mode => {
      const w = window as any;
      const bridge = w.__TAURI_INTERNALS__;
      const invoke = bridge.invoke;
      const removed = new Set<number>();
      const requests: number[] = [];
      w.deletion = { requests, refreshed: false };
      bridge.invoke = async (command: string, args: any) => {
        if (command === 'cmd_delete_file' || command === 'cmd_manage_multipart') {
          const folder = command === 'cmd_delete_file' ? args.folderId : args.sourceFolderId;
          if (args.ownerId !== '101' || folder !== null || (command === 'cmd_manage_multipart' && args.action !== 'delete')) {
            throw new Error('Unexpected target');
          }
          requests.push(args.messageId);
          if (mode === 'partial failure') {
            if (args.messageId === 43) throw new Error('Simulated failure');
          } else if (requests.length === 1) {
            await new Promise<void>(resolve => { w.deletion.release = resolve; });
          }
          removed.add(args.messageId);
          return;
        }
        if (command === 'cmd_get_files' && args.folderId === null) {
          const files = [42, 43, 44].filter(id => !removed.has(id)).map(id => ({
            id, folder_id: null, ownerId: '101', size: 1024, file_ext: 'jpg', mime_type: 'image/jpeg',
            name: ['Holiday saved photo.jpg', 'Holiday second photo.jpg', 'Holiday third photo.jpg'][id - 42],
            is_multipart: id === 42 && mode === 'multipart', encryption_state: 'plain', created_at: '2026-09-07',
          }));
          if (removed.size) w.deletion.refreshed = true;
          return { ...args, files, complete: true };
        }
        return invoke(command, args);
      };
    }, mode);
    await saved(page);
    const a = page.getByText('Holiday saved photo.jpg', { exact: true });
    const b = page.getByText('Holiday second photo.jpg', { exact: true });
    const c = page.getByText('Holiday third photo.jpg', { exact: true });
    const header = page.getByRole('region', { name: 'Files', exact: true });
    await a.click();
    await page.getByRole('group', { name: 'Holiday second photo.jpg' }).click({ modifiers: ['Shift'] });
    await expect(header.getByText('2 files selected')).toBeVisible();
    await header.getByRole('button', { name: 'Delete', exact: true }).click();
    await page.getByRole('dialog', { name: 'Delete Files' }).getByRole('button', { name: 'Delete All' }).click();
    if (mode !== 'partial failure') {
      await page.waitForFunction(() => !!(window as any).deletion.release);
      await header.getByRole('button', { name: 'Clear', exact: true }).click();
      await c.click();
      await page.evaluate(() => (window as any).deletion.release());
    }
    await expect(a).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => (window as any).deletion.refreshed)).toBeTruthy();
    await expect(b).toBeVisible();
    await expect(c).toBeVisible();
    await expect(header.getByText('1 file selected', { exact: true })).toBeVisible();
    expect(await page.evaluate(() => (window as any).deletion.requests)).toEqual(mode === 'partial failure' ? [42, 43] : [42]);
    await header.getByRole('button', { name: 'Share', exact: true }).click();
    await expect.poll(async () => (await nativeCalls(page, 'cmd_create_share')).map(call => call.args.messageId))
      .toEqual([mode === 'partial failure' ? 43 : 44]);
  });
}

test('a protection-only search distinguishes zero matches from an empty folder and can reset', async ({ page }) => {
  await desktopFixture(page);
  await saved(page);
  const dialog = page.getByRole('dialog', { name: 'Search filters' });
  await page.getByRole('button', { name: 'File type', exact: true }).click();
  await dialog.getByRole('combobox', { name: 'Protection' }).selectOption('locked');
  await dialog.getByRole('button', { name: 'Close' }).click();
  await expect(page.getByText('No matching files', { exact: true })).toBeVisible();
  await expect(page.getByText('This folder is empty', { exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Locked', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(page.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Locked', exact: true })).toHaveCount(0);
});

test('a previous account cannot complete a pending deletion into a new selection', async ({ page }) => {
  await desktopFixture(page, { extraPhoto: true });
  await saved(page);
  await page.evaluate(() => {
    const w = window as any;
    const bridge = w.__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    w.removals = [];
    bridge.invoke = async (command: string, args: any) => {
      if (command !== 'cmd_delete_file') return invoke(command, args);
      w.removals.push(args);
      if (w.removals.length === 1) await new Promise<void>(resolve => { w.finishRemoval = resolve; });
    };
  });
  await page.getByText('Holiday saved photo.jpg', { exact: true }).click();
  await page.getByRole('group', { name: 'Holiday second photo.jpg' }).click({ modifiers: ['Shift'] });
  const header = page.getByRole('region', { name: 'Files', exact: true });
  await header.getByRole('button', { name: 'Delete', exact: true }).click();
  await page.getByRole('dialog', { name: 'Delete Files' }).getByRole('button', { name: 'Delete All' }).click();
  await page.waitForFunction(() => !!(window as any).finishRemoval);
  await page.evaluate(() => {
    (window as any).__desktopTest.owner = '202';
    document.dispatchEvent(new Event('visibilitychange'));
  });
  const work = page.getByText('Work saved photo.jpg', { exact: true });
  await work.click();
  await page.evaluate(() => (window as any).finishRemoval());
  await header.getByRole('button', { name: 'Share', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_create_share')).map(call => call.args.ownerId)).toEqual(['202']);
  expect(await page.evaluate(() => (window as any).removals)).toEqual([{ ownerId: '101', messageId: 42, folderId: null }]);
  await expect(work).toBeVisible();
});

test('cancelling the multipart passphrase preserves both targets and issues no deletion', async ({ page }) => {
  await desktopFixture(page, { multipart: true, extraPhoto: true, fileAccess: { state: 'encrypted_locked', protection_mode: 'passphrase' } });
  await saved(page);
  await page.getByText('Holiday saved photo.jpg', { exact: true }).click();
  await page.getByRole('group', { name: 'Holiday second photo.jpg' }).click({ modifiers: ['Shift'] });
  const header = page.getByRole('region', { name: 'Files', exact: true });
  await header.getByRole('button', { name: 'Delete', exact: true }).click();
  await page.getByRole('dialog', { name: 'Delete Files' }).getByRole('button', { name: 'Delete All' }).click();
  const prompt = page.getByRole('dialog', { name: 'Encrypted with File Passphrase' });
  await prompt.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(prompt).toHaveCount(0);
  await expect(header.getByText('2 files selected')).toBeVisible();
  expect(await nativeCalls(page, 'cmd_manage_multipart')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_delete_file')).toHaveLength(0);
});
