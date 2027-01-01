import {expect,test,type Page} from '@playwright/test';
import axe from 'axe-core';
import { desktopFixture,nativeCalls } from './desktop-fixture';

const control = (page:Page,name:string)=>page.getByRole('button',{name,exact:true});
const layout = {version:1, startup:'home', sidebarWidth:220, density:'comfortable', sections:['resume','recent','transfers']};

for (const supporterState of ['inactive','active','needs_refresh'] as const) {
  test('Home startup and navigation keep the same sponsor session for '+supporterState,async({page},testInfo)=>{
    await page.setViewportSize({width:1000,height:700});
    await desktopFixture(page,{supporterState,settings:{layoutV1:layout,supporterPromptLastShownAt:Date.now()}});
    await page.goto('/');
    const home = page.getByRole('region',{name:'Home',exact:true});
    await expect(home.getByRole('heading',{name:'Recent files'})).toBeVisible();
    const banner = page.getByRole('complementary',{name:/Sponsored advertisement/});
    if(supporterState==='inactive')await expect(banner.locator('iframe')).toBeVisible();
    else await expect(banner).toHaveCount(0);
    const frame = supporterState==='inactive'?await banner.locator('iframe').elementHandle():null;
    const before = (await nativeCalls(page,'cmd_get_startup_health')).length;
    const startup = (await nativeCalls(page,'cmd_get_file_activity')).map(event=>[event.args.view,event.args.limit]);
    expect(startup).toEqual([['recents',24]]);
    expect(await nativeCalls(page,'cmd_search_local')).toHaveLength(0);
    expect(await nativeCalls(page,'cmd_workspace_read')).toHaveLength(0);
    if(supporterState==='active')await page.screenshot({path:testInfo.outputPath('home.png')});
    await control(page,'Hide sidebar').click();
    await expect(home).toBeVisible();
    await control(page,'Restore expanded sidebar').click();
    await control(page,'Commands').click();
    await page.getByRole('searchbox',{name:'Commands',exact:true}).fill('compact sidebar');
    await page.keyboard.press('Enter');
    await expect(control(page,'Expand Sidebar')).toBeVisible();
    if(frame) {
      expect(await frame.evaluate(el=>el.isConnected)).toBe(true);
      await expect(banner.getByRole('button',{name:'Get lifetime ad-free · $5',exact:true})).toBeVisible();
    } else await expect(banner).toHaveCount(0);
    expect((await nativeCalls(page,'cmd_get_startup_health')).length).toBe(before);
    expect(await nativeCalls(page,'cmd_begin_supporter_checkout')).toHaveLength(0);
    await control(page,'Back to files').click();
    await expect(page.getByRole('heading',{name:'Recents',exact:true})).toBeVisible();
    await page.reload();
    await expect(home.getByRole('heading',{name:'Jump back in'})).toBeVisible();
  });
}

test('Home and Commands keep accessible navigation, focus and shortcuts in RTL',async({page},testInfo)=>{
  await page.setViewportSize({width:1000,height:700});
  await desktopFixture(page,{settings:{layoutV1:layout}});
  await page.goto('/');
  await expect(page.getByRole('heading',{name:'Jump back in'})).toBeVisible();
  await page.evaluate(()=>{document.documentElement.dir='rtl';});
  const rail = control(page,'Hide sidebar');
  expect((await rail.boundingBox())?.x).toBeGreaterThan(700);
  await rail.click();
  const reveal = control(page,'Restore expanded sidebar');
  expect((await reveal.boundingBox())?.x).toBeGreaterThan(960);
  await reveal.press('Space');
  await page.addScriptTag({content:axe.source});
  const audit = (selector:string)=>page.evaluate(async sel=>{
    const result=await (window as any).axe.run(sel);
    return result.violations.map((issue:any)=>({id:issue.id,nodes:issue.nodes.map((node:any)=>node.target)}));
  },selector);
  const homeViolations=await audit('section[aria-label="Home"]');
  await control(page,'Commands').click();
  const commands=page.getByRole('dialog',{name:'Commands'});
  await expect(commands.getByRole('searchbox')).toBeFocused();
  await page.screenshot({path:testInfo.outputPath('rtl-commands.png')});
  expect(await audit('[role=dialog]')).toEqual([]);
  expect(homeViolations).toEqual([]);
  await page.keyboard.press('Escape');
  await expect(control(page,'Commands')).toBeFocused();
});

test('an applied layout can retry a failed write and never enters the portable settings payload',async({page})=>{
  await desktopFixture(page,{settings:{layoutV1:layout,telegramSettingsSyncEnabled:true,proxyPort:8686,driveTourSeen:true}});
  await page.goto('/');
  await control(page,'Customize Home').click();
  const fields=page.getByRole('group',{name:'Layout',exact:true});
  await fields.getByLabel('Density').selectOption('compact');
  await page.evaluate(()=>{(window as any).__desktopTest.saveFails=true;});
  await control(page,'Apply layout').click();
  const retry = fields.getByRole('button',{name:'Retry',exact:true});
  await expect(retry).toBeVisible();
  await page.evaluate(()=>{(window as any).__desktopTest.saveFails=false;});
  await retry.click();
  await expect(retry).toHaveCount(0);
  await page.reload();
  await control(page,'Customize Home').click();
  await expect(fields.getByLabel('Density')).toHaveValue('compact');
  const stored=await page.evaluate(()=>(window as any).__desktopTest.stores['settings.json'].settings);
  expect(stored.proxyPort).toBe(8686);
  expect(await nativeCalls(page,'cmd_upload_settings_sync')).toHaveLength(0);
  await control(page,'Privacy').click();
  await page.getByLabel('Sync passphrase').fill('synthetic local fixture only');
  await control(page,'Upload this device').click();
  await expect(page.getByRole('heading',{name:'Replace the settings backup?'})).toBeVisible();
  expect(await nativeCalls(page,'cmd_upload_settings_sync')).toHaveLength(0);
  await control(page,'Replace backup').click();
  await expect.poll(async () => (await nativeCalls(page,'cmd_upload_settings_sync')).length).toBe(1);
  const payload=(await nativeCalls(page,'cmd_upload_settings_sync'))[0].args.settings;
  expect(payload.sidebarCollapsed).toBe(false);
  expect(payload).not.toHaveProperty('layoutV1');
});

test('Home with only transfers never requests the hidden Recents list until Back', async ({ page }) => {
  await desktopFixture(page, { settings: { layoutV1: { ...layout, sections: ['transfers'] } } });
  await page.goto('/');
  await expect(control(page, 'Open Saved Messages')).toBeVisible();
  expect(await nativeCalls(page, 'cmd_get_file_activity')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_playback_read')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_search_local')).toHaveLength(0);
  await control(page, 'Back to files').click();
  await expect(page.getByText('Holiday folder photo.jpg', {exact:true})).toBeVisible();
  expect((await nativeCalls(page, 'cmd_get_file_activity')).map(call=>call.args.view)).toEqual(['recents']);
});

test('Home defers hidden Saved Messages refreshes, restores Links and opens Files for a new search', async ({page})=>{
  await page.clock.install();
  await desktopFixture(page);
  await page.goto('/');
  await control(page,'Saved Messages').click();
  await expect(page.getByText('Holiday saved photo.jpg',{exact:true})).toBeVisible();
  const links = page.getByRole('tab',{name:'Links',exact:true});
  await links.click();
  await expect(links).toHaveAttribute('aria-selected','true');
  const before = async () => Promise.all(['cmd_get_files','cmd_touch_file_inventory'].map(async key=>(await nativeCalls(page,key)).length));
  const initial = await before();
  await control(page,'Home').click();
  await expect(control(page,'Back to files')).toBeVisible();
  await page.evaluate(()=>{
    const state=(window as any).__desktopTest;
    state.inventoryName='Refreshed saved photo.jpg';
    state.emit('file-inventory-changed',{ownerId:'101',folderId:null});
  });
  await page.clock.fastForward(61000);
  expect(await before()).toEqual(initial);
  await control(page,'Back to files').click();
  await expect(links).toHaveAttribute('aria-selected','true');
  expect(await before()).toEqual(initial);
  await control(page,'Home').click();
  await page.locator('[data-file-search]').fill('Refreshed');
  await expect(page.getByRole('tab',{name:'Files',exact:true})).toHaveAttribute('aria-selected','true');
  await expect(page.locator('[data-file-search]')).toHaveValue('Refreshed');
  await expect(page.getByText('Refreshed saved photo.jpg',{exact:true})).toBeVisible();
  expect((await before())[0]).toBe(initial[0]+1);
});

test('Home pauses hidden global search but preserves loaded pages until inventory changes', async ({page})=>{
  await page.clock.install();
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(()=>{(window as any).__desktopTest.searchPageSize=1;});
  await page.locator('[data-file-search]').fill('Holiday');
  await control(page,'Search filters').click();
  await page.getByLabel('Search scope').selectOption('all');
  await control(page,'Close').click();
  await control(page,'Show more files').click();
  const row = page.getByText('Holiday saved photo.jpg',{exact:true});
  await expect(row).toBeVisible();
  const searches = async ()=>(await nativeCalls(page,'cmd_search_local')).length;
  const initial = await searches();
  await control(page,'Home').click();
  await control(page,'Back to files').click();
  await expect(row).toBeVisible();
  expect(await searches()).toBe(initial);
  await control(page,'Home').click();
  await expect(control(page,'Back to files')).toBeVisible();
  await page.evaluate(()=>(window as any).__desktopTest.emit('file-inventory-changed',{ownerId:'101',folderId:null}));
  await page.clock.fastForward(1000);
  expect(await searches()).toBe(initial);
  await control(page,'Back to files').click();
  await expect(control(page,'Show more files')).toBeVisible();
  expect(await searches()).toBe(initial+1);
});

test('Home suspends an inventory build retry and resumes one search when Files returns', async ({page})=>{
  await page.clock.install();
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(()=>{(window as any).__desktopTest.searchBuilding=1;});
  await page.locator('[data-file-search]').fill('Holiday');
  await control(page,'Search filters').click();
  await page.getByLabel('Search scope').selectOption('all');
  await control(page,'Close').click();
  const searches = async ()=>(await nativeCalls(page,'cmd_search_local')).length;
  await expect.poll(searches).toBe(1);
  await control(page,'Home').click();
  await expect(control(page,'Back to files')).toBeVisible();
  await page.clock.fastForward(5000);
  expect(await searches()).toBe(1);
  await control(page,'Back to files').click();
  await expect(page.getByText('Holiday saved photo.jpg',{exact:true})).toBeVisible();
  expect(await searches()).toBe(2);
});

test('Home suspends the active folder rebuild retry and returns to an authoritative listing', async ({page})=>{
  await page.clock.install();
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await page.evaluate(()=>{(window as any).__desktopTest.inventoryBuilding=3;});
  await control(page,'Saved Messages').click();
  const reads = async ()=>(await nativeCalls(page,'cmd_get_files')).length;
  await expect.poll(reads).toBe(1);
  await control(page,'Home').click();
  await expect(control(page,'Back to files')).toBeVisible();
  await page.clock.fastForward(2500);
  expect(await reads()).toBe(1);
  await page.evaluate(()=>{(window as any).__desktopTest.inventoryBuilding=0;});
  await control(page,'Back to files').click();
  await expect(page.getByText('Holiday saved photo.jpg',{exact:true})).toBeVisible();
  await page.clock.fastForward(2500);
  expect(await reads()).toBe(2);
});

test('Commands restores the invoking button when the host leaves clicked buttons unfocused', async ({page})=>{
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  const origin = control(page,'Home');
  const commands = control(page,'Commands');
  const dialog = page.getByRole('dialog',{name:'Commands',exact:true});
  await origin.focus();
  await page.keyboard.press('Meta+k');
  await expect(dialog).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(origin).toBeFocused();
  await commands.evaluate(el=>el.addEventListener('mousedown',event=>event.preventDefault(),{once:true}));
  await commands.click();
  await expect(dialog).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(commands).toBeFocused();
});
