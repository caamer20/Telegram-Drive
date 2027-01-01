import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const start = async (page: Page) => {
  await desktopFixture(page,{nativeDrag:true});
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', {exact:true})).toBeVisible();
};

test('Home requires an explicit destination for each drop and preserves the underlying view', async ({page}) => {
  await start(page);
  await page.getByText('Photos',{exact:true}).first().click();
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.locator('[data-file-search]').fill('Holiday');
  await button(page,'Home').click();
  await expect(page.getByRole('heading',{name:'Jump back in'})).toBeVisible();
  expect((await nativeCalls(page,'cmd_get_file_activity')).some(entry=>entry.args.view==='home')).toBe(false);
  expect(await nativeCalls(page,'cmd_search_local')).toHaveLength(0);
  const drop = (file: string) => page.evaluate(path => (window as any).__desktopTest.emit('tauri://drag-drop',{paths:[path],position:{x:300,y:300}}),file);
  const dialog = page.getByRole('dialog',{name:'Upload destination'});
  await drop('/fixtures/Cancel.txt');
  await dialog.getByRole('button',{name:'Cancel'}).click();
  expect(await nativeCalls(page,'cmd_transfer_enqueue_many')).toHaveLength(0);
  await expect(dialog).toHaveCount(0);
  await drop('/fixtures/Receipt.txt');
  await expect(dialog).toBeVisible();
  await dialog.getByRole('combobox').selectOption('saved');
  await dialog.getByRole('button',{name:'Continue'}).click();
  const store = page.getByRole('button',{name:/^Store Upload normally/});
  await expect(store).toBeVisible();
  await drop('/fixtures/Unintended.txt');
  await expect(dialog).toHaveCount(0);
  await store.click();
  await expect.poll(async ()=>(await nativeCalls(page,'cmd_transfer_enqueue_many')).length).toBe(1);
  expect((await nativeCalls(page,'cmd_transfer_enqueue_many'))[0].args.requests).toMatchObject([{ownerId:'101',folderId:null,filename:'Receipt.txt'}]);
  await page.getByRole('button',{name:/^Open Holiday folder photo.jpg/}).first().click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await button(page,'Back to files').click();
  await expect(page.locator('[data-file-search]')).toHaveValue('Holiday');
});

test('commands route to individual settings without changing them and ignore editing', async ({page}) => {
  await start(page);
  const changes = async ()=>(await nativeCalls(page,'plugin:store|set')).filter(c=>c.args.key==='settings').length;
  const baseline = await changes();
  await page.locator('[data-file-search]').focus();
  await page.keyboard.press('Control+k');
  const command = page.getByRole('dialog',{name:'Commands',exact:true});
  await expect(command).toHaveCount(0);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+k');
  await command.getByRole('searchbox').fill('concurrent downloads');
  await page.keyboard.press('Enter');
  await expect(command).toHaveCount(0);
  const settings = page.getByRole('dialog',{name:'Settings',exact:true});
  await expect(settings).toBeVisible();
  await expect(settings.getByRole('group',{name:'Concurrent Downloads',exact:true}).getByRole('button').first()).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(settings).toHaveCount(0);
  expect(await changes()).toBe(baseline);
  await button(page,'Commands').click();
  await command.getByRole('searchbox').fill('xyzzyx');
  await expect(command.getByText('No matching commands')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(button(page,'Commands')).toBeFocused();
});

test('the optional tour replays without resetting a dismissed guide or operating a transfer', async ({page}) => {
  await start(page);
  const progress = () => page.evaluate(() => (window as any).__desktopTest.stores['settings.json'].settings.driveGuideByAccount);
  const before = await progress();
  await button(page,'Help & guide').click();
  await button(page,'Take a tour').click();
  await button(page,'Next').click();
  await button(page,'Skip tour').click();
  await page.keyboard.press('Escape');
  await expect(button(page,'Help & guide')).toBeFocused();
  expect(await progress()).toEqual(before);
  expect(await nativeCalls(page,'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('Home keeps search and keyboard help and never sends guided uploads to the underlying folder',async({page})=>{
  await desktopFixture(page,{pickedUploadPaths:['/fixtures/Guide.txt']});
  await page.goto('/');
  await button(page,'Home').click();
  await button(page,'Help & guide').click();
  await button(page,'Resume first-file guide').click();
  const guide=page.getByRole('dialog',{name:'Start with your first file'});
  await guide.getByRole('button',{name:'Upload File'}).click();
  const target=page.getByRole('dialog',{name:'Upload destination'});
  await expect(target).toBeVisible();
  await expect(guide).toHaveCount(0);
  await target.getByRole('button',{name:'Cancel'}).click();
  await expect(guide).toBeVisible();
  expect(await nativeCalls(page,'plugin:dialog|open')).toHaveLength(0);
  expect(await nativeCalls(page,'cmd_transfer_enqueue_many')).toHaveLength(0);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+f');
  await expect(page.locator('[data-file-search]')).toBeFocused();
  await page.keyboard.press('Escape');
  await page.keyboard.press('?');
  await expect(page.getByRole('dialog',{name:'Keyboard shortcuts'})).toBeVisible();
});

test('a context menu owns Escape and suspends sidebar and command shortcuts',async({page})=>{
  await start(page);
  await button(page,'Actions for Holiday folder photo.jpg').click();
  await expect(button(page,'Copy Telegram Link')).toBeVisible();
  await page.keyboard.press('Control+b');
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('dialog',{name:'Commands'})).toHaveCount(0);
  await expect(button(page,'Collapse Sidebar')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(button(page,'Copy Telegram Link')).toHaveCount(0);
  await expect(button(page,'Actions for Holiday folder photo.jpg')).toBeFocused();
});

test('Home keeps a missing folder out of thumbnails and preview navigation even with matching message IDs', async ({ page }) => {
  await desktopFixture(page);
  await page.addInitScript(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (command: string, args: any) => {
      const data = await invoke(command, args);
      if (command !== 'cmd_get_file_activity' || args?.limit !== 24) return data;
      return [
        { ...data[0], folder_id: null, name: 'Available.jpg' },
        { ...data[0], folder_id: 77, name: 'Missing.jpg' },
        { ...data[0], folder_id: 9, name: 'Locked.jpg', encryption_state: 'encrypted_locked' },
      ];
    };
  });
  await page.goto('/');
  await button(page, 'Home').click();
  const card = button(page, 'Open Available.jpg');
  await expect(card).toBeVisible();
  await expect(page.getByText('File unavailable', { exact: true }).first()).toBeVisible();
  await expect(page.getByText(/Missing\.jpg|Locked\.jpg/)).toHaveCount(0);
  await expect.poll(async () => (await nativeCalls(page, 'cmd_workspace_asset')).map(call => call.args.key)).toContain('saved:42');
  expect((await nativeCalls(page, 'cmd_workspace_asset')).every(call => call.args.key === 'saved:42')).toBeTruthy();
  for (const target of [card, page.getByRole('button', { name: /^Available\.jpg/ })]) {
    await target.click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.keyboard.press('ArrowRight');
    await expect(page.getByText(/Missing\.jpg|Locked\.jpg/)).toHaveCount(0);
    await page.keyboard.press('Escape');
  }
  expect((await nativeCalls(page, 'cmd_record_file_opened')).map(call => call.args.folderId)).toEqual([null, null]);
});

test('Strict upload order removes the hidden concurrency control from both command and Settings search', async ({ page }) => {
  await desktopFixture(page, { settings: { strictUploadOrder: true, maxConcurrentUploads: 4 } });
  await page.goto('/');
  await button(page, 'Commands').click();
  const palette = page.getByRole('dialog', { name: 'Commands', exact: true });
  await palette.getByRole('searchbox').fill('concurrent uploads');
  await expect(palette.getByText('No matching commands')).toBeVisible();
  await palette.getByRole('searchbox').fill('strict upload order');
  await page.keyboard.press('Enter');
  const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
  await settings.getByRole('searchbox').fill('concurrent uploads');
  await expect(settings.getByText('No matching categories')).toBeVisible();
  await expect(settings.getByText('Concurrent Uploads', { exact: true })).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__desktopTest.stores['settings.json'].settings)).toMatchObject({
    strictUploadOrder: true, maxConcurrentUploads: 4,
  });
});

test('Commands keeps Tab on its controls and Enter runs the highlighted option', async ({ page }) => {
  await start(page);
  await button(page, 'Commands').click();
  const dialog = page.getByRole('dialog', { name: 'Commands' });
  const search = dialog.getByRole('searchbox');
  const list = dialog.getByRole('listbox');
  await expect(search).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(list).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(search).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(list.getByRole('option', { name: 'Saved Messages' })).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
});

test('folder settings owns Escape and suspends sidebar and command shortcuts', async ({ page }) => {
  await start(page);
  const trigger = page.getByRole('group', { name: 'Photos', exact: true }).getByRole('button', { name: 'Folder settings' });
  await trigger.click();
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Control+b');
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toHaveCount(0);
  await expect(button(page, 'Collapse Sidebar')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await expect(trigger).toBeFocused();
});

test('keyboard folder sorting suspends Commands and sidebar changes until cancelled', async ({ page }) => {
  await start(page);
  const folder = page.getByRole('group', { name: 'Photos', exact: true });
  await folder.focus();
  await page.keyboard.press('Space');
  await expect(folder).toHaveCSS('opacity', '0.4');
  await page.keyboard.press('Control+b');
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toHaveCount(0);
  await expect(button(page, 'Collapse Sidebar')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(folder).toHaveCSS('opacity', '1');
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toBeVisible();
});

for (const overlay of ['Commands', 'Notifications', 'Upload destination', 'Help & FAQ', 'Keyboard shortcuts']) {
  test('desktop Settings takes focus from ' + overlay, async ({ page }) => {
    await start(page);
    if (overlay === 'Commands') await button(page, 'Commands').click();
    if (overlay === 'Notifications') await page.locator('#desktop-notifications').click();
    if (overlay === 'Help & FAQ') await button(page, 'Help & guide').click();
    if (overlay === 'Keyboard shortcuts') await page.keyboard.press('?');
    if (overlay === 'Upload destination') {
      await button(page, 'Home').click();
      await expect(page.getByRole('heading', { name: 'Jump back in' })).toBeVisible();
      await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-drop', { paths: ['/fixtures/Receipt.txt'], position: { x: 300, y: 300 } }));
    }
    const active = page.getByRole('dialog', { name: overlay, exact: true });
    await expect(active).toBeVisible();
    await page.evaluate(() => (window as any).__desktopTest.emit('desktop-navigation-request', { target: 'settings' }));
    const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
    await expect(settings).toBeVisible();
    await expect(active).toHaveCount(0);
    await expect(settings.locator(':focus')).toHaveCount(1);
    await page.keyboard.press('Escape');
    await expect(settings).toHaveCount(0);
    await expect(active).toHaveCount(0);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  });
}

for (const view of ['Offline files', 'Favorites']) {
  test(view + ' loads from the device while disconnected', async ({ page }) => {
    await start(page);
    await page.evaluate(() => {
      const bridge = (window as any).__TAURI_INTERNALS__;
      const invoke = bridge.invoke;
      bridge.invoke = async (command: string, args: any) => {
        if (command === 'cmd_get_offline_files' || (command === 'cmd_get_file_activity' && args.view === 'favorites')) {
          if (args.ownerId !== '101') throw new Error('ACCOUNT_CHANGED');
          const [file] = await invoke('cmd_get_file_activity', { ...args, view: 'recents' });
          return [{ ...file, name: command === 'cmd_get_offline_files' ? 'Cached.jpg' : 'Starred.jpg' }];
        }
        return invoke(command, args);
      };
      window.dispatchEvent(new Event('offline'));
    });
    await button(page, view).click();
    await expect(page.getByText(view === 'Offline files' ? 'Cached.jpg' : 'Starred.jpg', { exact: true })).toBeVisible();
    expect(await nativeCalls(page, 'cmd_get_files')).toHaveLength(0);
  });
}

test('a Settings request waits for the open URL draft without submitting or discarding it', async ({ page }) => {
  await start(page);
  const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
  // Warm the lazy module first so a delayed import cannot hide a focus transfer.
  await page.evaluate(() => (window as any).__desktopTest.emit('desktop-navigation-request', { target: 'settings' }));
  await expect(settings).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(settings).toHaveCount(0);
  await button(page, 'Preferences').click();
  await page.getByRole('menu').getByRole('button', { name: 'Remote Upload', exact: true }).click();
  const remote = page.getByRole('dialog', { name: 'Remote Upload (URL)' });
  const url = remote.getByRole('textbox');
  await url.fill('https://example.invalid/draft');
  await page.evaluate(() => (window as any).__desktopTest.emit('desktop-navigation-request', { target: 'settings' }));
  await page.keyboard.press('End');
  await page.keyboard.type('.zip');
  await expect(url).toHaveValue('https://example.invalid/draft.zip');
  await expect(settings).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(remote).toHaveCount(0);
  await expect(settings).toBeVisible();
  await expect(settings.locator(':focus')).toHaveCount(1);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

for (const surface of ['Smart folders', 'Gallery', 'Commands', 'Notifications']) {
  test('dropping over ' + surface + ' never targets the folder underneath', async ({ page }) => {
    await desktopFixture(page, { nativeDrag: true, settings: { uploadProtectionPreference: 'standard' } });
    await page.goto('/');
    await page.getByRole('group', { name: 'Photos', exact: true }).click();
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    const workspace = surface === 'Smart folders' || surface === 'Gallery';
    if (surface === 'Notifications') await page.locator('#desktop-notifications').click();
    else await button(page, surface).click();
    const panel = workspace ? page.getByTestId('workspace-hub') : page.getByRole('dialog', { name: surface, exact: true });
    await expect(panel).toBeVisible();
    const drop = (path: string) => page.evaluate(path =>
      (window as any).__desktopTest.emit('tauri://drag-drop', { paths: [path], position: { x: 300, y: 300 } }), path);
    await drop('/fixtures/Unintended.txt');
    expect(await nativeCalls(page, 'cmd_validate_dropped_paths')).toHaveLength(0);
    if (workspace) await panel.getByRole('button', { name: 'Back', exact: true }).click();
    else await page.keyboard.press('Escape');
    await expect(panel).toBeHidden();
    await drop('/fixtures/Intended.txt');
    await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
    expect((await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests).toMatchObject([
      { ownerId: '101', folderId: 9, filename: 'Intended.txt' },
    ]);
  });
}
