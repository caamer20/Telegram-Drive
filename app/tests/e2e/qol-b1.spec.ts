import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('B1 local filtering drops hidden selections and clearing the filter keeps them dropped', async ({ page }) => {
  await desktopFixture(page, { extraPhoto: true, settings: { viewMode: 'list' } });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  const first = page.getByText('Holiday saved photo.jpg', { exact: true });
  const second = page.getByText('Holiday second photo.jpg', { exact: true });
  await first.click();
  await page.getByRole('group', { name: 'Holiday second photo.jpg', exact: true }).click({ modifiers: ['Shift'] });
  const header = page.getByRole('region', { name: 'Files', exact: true });
  await expect(header.getByText('2 files selected', { exact: true })).toBeVisible();
  const search = page.locator('[data-file-search]');
  await search.fill('second');
  await expect(first).toHaveCount(0);
  await expect(second).toBeVisible();
  await expect(header.getByText('1 file', { exact: true })).toBeVisible();
  await expect(header.getByText('1 file selected', { exact: true })).toBeVisible();
  await search.clear();
  await expect(first).toBeVisible();
  await expect(header.getByText('1 file selected', { exact: true })).toBeVisible();
  await header.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(header.getByText('1 file selected', { exact: true })).toHaveCount(0);
});

for (const [action, command] of [
  ['Download','cmd_transfer_enqueue_many'],
  ['Move to...','cmd_move_files'],
  ['Share','cmd_create_share'],
  ['Delete','cmd_delete_file'],
] as const) test('filtered selection is the only target for '+action, async ({page})=>{
  await desktopFixture(page,{extraPhoto:true});
  await page.goto('/');
  await page.getByRole('button',{name:'Saved Messages',exact:true}).click();
  await page.getByText('Holiday saved photo.jpg',{exact:true}).click();
  await page.getByRole('group',{name:'Holiday second photo.jpg'}).click({modifiers:['Shift']});
  await page.locator('[data-file-search]').fill('second');
  const header=page.getByRole('region',{name:'Files',exact:true});
  await expect(header.getByText('1 file selected',{exact:true})).toBeVisible();
  await header.getByRole('button',{name:action,exact:true}).click();
  if (action==='Download') {
    const confirm=page.getByRole('dialog',{name:'Confirm download'});
    await expect(confirm).toContainText('Files: 1');
    await confirm.getByRole('button',{name:'Download',exact:true}).click();
    await page.getByRole('button',{name:'Continue download'}).click();
  }
  if (action==='Move to...') await page.getByRole('dialog').getByRole('button',{name:'Photos'}).click();
  if (action==='Delete') {
    const dialog=page.getByRole('dialog',{name:'Delete Files'});
    await expect(dialog).toContainText('Delete selected files (1)?');
    await dialog.getByRole('button',{name:'Delete All'}).click();
  }
  await expect.poll(async ()=>(await nativeCalls(page,command)).length).toBe(1);
  const {args}=(await nativeCalls(page,command))[0];
  if (action==='Download') expect(args.requests).toMatchObject([{ownerId:'101',messageId:43,folderId:null}]);
  else if (action==='Move to...') expect(args).toMatchObject({ownerId:'101',sourceFolderId:null,targetFolderId:9,messageIds:[43]});
  else expect(args).toMatchObject({ownerId:'101',folderId:null,messageId:43});
});

for (const changeSelection of [false, true]) {
  test(`bulk download picker retry ${changeSelection ? 'stops when filtering changes the selection' : 'confirms and queues the original selection once'}`, async ({ page }) => {
    await desktopFixture(page, { extraPhoto: true });
    await page.goto('/');
    await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
    await page.getByText('Holiday saved photo.jpg', { exact: true }).click();
    await page.getByRole('group', { name: 'Holiday second photo.jpg' }).click({ modifiers: ['Shift'] });
    const header = page.getByRole('region', { name: 'Files', exact: true });
    await expect(header.getByText('2 files selected', { exact: true })).toBeVisible();
    await page.evaluate(() => {
      const bridge = (window as any).__TAURI_INTERNALS__;
      const invoke = bridge.invoke;
      let attempt = 0;
      bridge.invoke = async (command: string, args: any) => {
        const result = await invoke(command, args);
        if (command === 'plugin:dialog|open' && args.options?.directory) {
          if (++attempt === 1) throw new Error('Folder picker unavailable');
          await new Promise<void>(resolve => { (window as any).__desktopTest.releasePicker = resolve; });
        }
        return result;
      };
    });
    await header.getByRole('button', { name: 'Download', exact: true }).click();
    await page.getByRole('button', { name: 'Retry', exact: true }).click();
    await expect.poll(async () => (await nativeCalls(page, 'plugin:dialog|open')).length).toBe(2);
    if (changeSelection) {
      await page.locator('[data-file-search]').fill('second');
      await expect(header.getByText('1 file selected', { exact: true })).toBeVisible();
    }
    await page.evaluate(() => (window as any).__desktopTest.releasePicker());
    const confirm = page.getByRole('dialog', { name: 'Confirm download' });
    if (changeSelection) {
      await expect(header.getByText('1 file selected', { exact: true })).toBeVisible();
      await expect(confirm).toHaveCount(0);
      expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
      return;
    }
    await expect(confirm).toContainText('Files: 2');
    await confirm.getByRole('button', { name: 'Download', exact: true }).click();
    await page.getByRole('button', { name: 'Continue download' }).click();
    await expect(header.getByText('2 files selected', { exact: true })).toHaveCount(0);
    const queued = await nativeCalls(page, 'cmd_transfer_enqueue_many');
    expect(queued).toHaveLength(1);
    expect(queued[0].args.requests).toMatchObject([
      { ownerId: '101', messageId: 42, folderId: null, savePath: '/synthetic/Library/Holiday saved photo.jpg' },
      { ownerId: '101', messageId: 43, folderId: null, savePath: '/synthetic/Library/Holiday second photo.jpg' },
    ]);
  });
}

test('an inventory refresh cannot retarget a pending selection download',async({page})=>{
  await desktopFixture(page);
  await page.goto('/');
  await page.getByRole('button',{name:'Saved Messages',exact:true}).click();
  await page.getByText('Holiday saved photo.jpg',{exact:true}).click();
  await page.getByRole('region',{name:'Files',exact:true}).getByRole('button',{name:'Download',exact:true}).click();
  const confirm=page.getByRole('dialog',{name:'Confirm download'});
  await expect(confirm).toBeVisible();
  await page.evaluate(()=>{
    const bridge=(window as any).__TAURI_INTERNALS__;
    const invoke=bridge.invoke;
    bridge.invoke=(name:string,args:any)=>name==='cmd_get_files'?Promise.resolve({...args,complete:true,files:[]}):invoke(name,args);
    (window as any).__desktopTest.emit('file-inventory-changed',{ownerId:'101',folderId:null});
  });
  await expect(page.getByText('Holiday saved photo.jpg',{exact:true})).toHaveCount(0);
  await confirm.getByRole('button',{name:'Download',exact:true}).click();
  await expect(confirm).toHaveCount(0);
  await expect(page.getByRole('dialog',{name:'When a filename already exists'})).toHaveCount(0);
  expect(await nativeCalls(page,'cmd_transfer_enqueue_many')).toHaveLength(0);
});
