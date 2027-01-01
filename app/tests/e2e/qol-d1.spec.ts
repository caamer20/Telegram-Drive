import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('D1 an incomplete Saved Messages listing offers refresh without declaring an empty folder', async ({ page }) => {
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let initial = true;
    bridge.invoke = async (name: string, args: any) => {
      if (name === 'cmd_get_files' && args.ownerId === '101' && args.folderId === null && initial) {
        initial = false;
        return { ownerId: args.ownerId, folderId: args.folderId, requestId: args.requestId, files: [], complete: false };
      }
      return invoke(name, args);
    };
  });
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  const folder = page.getByRole('region', { name: 'Saved Messages', exact: true });
  const empty = folder.getByRole('heading', { name: 'This folder is empty', exact: true });
  const partial = folder.getByText(/Some files may be missing/i);
  await expect(empty.or(partial)).toBeVisible();
  await expect(empty).toHaveCount(0);
  await expect(partial).toBeVisible();
  await expect(folder.getByText('0 files', { exact: true })).toHaveCount(0);
  await folder.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(folder.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
  await expect(partial).toHaveCount(0);
  const reads = await nativeCalls(page, 'cmd_get_files');
  expect(reads.filter(({ args }) => args.ownerId === '101' && args.folderId === null)).toHaveLength(1);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('partial cache, chunk and terminal rows stay distinct from an authoritative refresh on warm return',async({page})=>{
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(()=>{
    const bridge=(window as any).__TAURI_INTERNALS__, invoke=bridge.invoke, state=(window as any).__desktopTest;
    const row=(id:number,name:string)=>({folder_id:null,id,name,size:22,type:'document',encryption_state:'plain'});
    state.polls=0;
    bridge.invoke=async (name:string,args:any)=>{
      if (args?.folderId===null && name==='cmd_get_cached_files') return [row(1,'Cached.txt')];
      if (args?.folderId===null && name==='cmd_get_files'){
        state.polls++;
        const deliver=(files:any[],complete=false)=>({folderId:null,ownerId:args.ownerId,requestId:args.requestId,files,complete});
        if (state.polls===1){
          state.emit('folder-load-chunk',deliver([row(2,'Chunk.txt')]));
          return deliver([row(3,'Partial.txt')]);
        }
        await new Promise(resolve=>{state.complete=resolve;});
        return deliver([row(4,'Final.txt')],true);
      }
      return invoke(name,args);
    };
  });
  const open=()=>page.getByRole('button',{name:'Saved Messages',exact:true}).click();
  await open();
  const missing=page.getByText('Some files may be missing',{exact:true});
  await expect(missing).toBeVisible();
  await page.getByRole('button',{name:'Recents',exact:true}).click();
  await open();
  await expect(missing).toBeVisible();
  for (const name of ['Cached.txt','Chunk.txt','Partial.txt']) await expect(page.getByText(name,{exact:true})).toBeVisible();
  const retry=page.getByRole('button',{name:'Retry',exact:true});
  await retry.click();
  await expect(retry).toBeDisabled();
  await expect.poll(()=>page.evaluate(()=>(window as any).__desktopTest.polls)).toBe(2);
  await page.evaluate(()=>(window as any).__desktopTest.complete(null));
  await expect(page.getByText('Final.txt',{exact:true})).toBeVisible();
  await expect(page.getByText(/^(Cached|Chunk|Partial)\.txt$/)).toHaveCount(0);
  await expect(missing).toHaveCount(0);
  await expect(page.locator('#saved-files-panel')).toBeFocused();
  expect(await nativeCalls(page,'cmd_transfer_enqueue_many')).toHaveLength(0);
});
