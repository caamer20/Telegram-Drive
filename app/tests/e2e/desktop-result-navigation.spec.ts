import {expect,test} from '@playwright/test';
import {desktopFixture,nativeCalls} from './desktop-fixture';

for (const viewMode of ['grid','list']) test('Show in folder and return restores the exact second-page result in '+viewMode,async ({page})=>{
  await desktopFixture(page,{settings:{viewMode}});
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(()=>{const state=(window as any).__desktopTest; state.searchDuplicateIds=true; state.searchPageSize=1;});
  await page.locator('[data-file-search]').fill('Holiday');
  await page.getByRole('button',{name:'Search filters',exact:true}).click();
  await page.getByLabel('Search scope').selectOption('all');
  await page.getByRole('button',{name:'Close',exact:true}).click();
  await page.getByRole('button',{name:'Show more files',exact:true}).click();
  const file = page.getByRole('group',{name:'Holiday saved photo.jpg',exact:true});
  await expect(file).toContainText('Saved Messages');
  await file.getByRole('button',{name:'Actions for Holiday saved photo.jpg'}).click();
  await page.getByRole('button',{name:'Show in folder',exact:true}).click();
  await expect(page.getByRole('region',{name:'Saved Messages',exact:true})).toBeVisible();
  await expect(file).toBeFocused();
  await page.getByRole('button',{name:'Back to results'}).click();
  await expect(page.locator('[data-file-search]')).toHaveValue('Holiday');
  await expect(file).toBeFocused();
  expect((await nativeCalls(page,'cmd_search_local')).slice(-2).map(c=>c.args.query.offset)).toEqual([0,1]);
  expect(await nativeCalls(page,'cmd_delete_file')).toHaveLength(0);
});

test('a Saved Messages search hit never borrows the current public channel link',async({page})=>{
  await desktopFixture(page);
  await page.addInitScript(()=>{
    const ipc=(window as any).__TAURI_INTERNALS__;
    const invoke=ipc.invoke;
    ipc.invoke=async (command:string,args:any)=>{
      const response=await invoke(command,args);
      if(command==='cmd_get_enriched_folders'||command==='cmd_scan_folders')return response.map((folder:any)=>({...folder,username:'publicfixture'}));
      return response;
    };
  });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(()=>{(window as any).__desktopTest.searchDuplicateIds=true;});
  await page.getByRole('button',{name:'Search filters',exact:true}).click();
  await page.getByLabel('Search scope').selectOption('all');
  await page.getByRole('button',{name:'Close',exact:true}).click();
  const copy = page.getByRole('button',{name:'Copy Telegram Link',exact:true});
  await page.getByRole('button',{name:'Actions for Holiday saved photo.jpg'}).click();
  await expect(copy).toBeDisabled();
  await page.keyboard.press('Escape');
  await page.getByRole('button',{name:'Actions for Holiday folder photo.jpg'}).click();
  await expect(copy).toBeEnabled();
});
