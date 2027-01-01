import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';

const control = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const stored = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['settings.json']);
const setup = async (page: Page, settings: Record<string, unknown> = {}) => {
  await desktopFixture(page, { settings: { fileSortField: 'size', fileSortDirection: 'desc', ...settings } });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
};

test('an upgraded list profile stages a layout, cancels and applies without replacing unrelated preferences', async ({ page }) => {
  await setup(page);
  await openSettings(page);
  await control(page, 'Themes').click();
  const layout = page.getByRole('group', { name: 'Layout', exact: true });
  const writes = async () => (await nativeCalls(page, 'plugin:store|set')).filter(event => event.args.key === 'settings').length;
  await expect(layout).toBeVisible();
  const before = await writes();
  await layout.getByLabel('Density').selectOption('compact');
  await layout.getByLabel('Sidebar mode').selectOption('hidden');
  await layout.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(layout.getByLabel('Density')).toHaveValue('classic');
  expect(await writes()).toBe(before);
  await layout.getByLabel('Density').selectOption('compact');
  await layout.getByLabel('Sidebar mode').selectOption('compact');
  await layout.getByLabel('Sidebar width').fill('282');
  await control(page, 'Apply layout').click();
  await expect.poll(async () => (await stored(page))?.settings.layoutV1?.sidebarWidth).toBe(282);
  await page.reload();
  await control(page, 'Expand Sidebar').click();
  await expect.poll(() => page.locator('#drive-sidebar').evaluate(el => el.clientWidth)).toBe(281);
  await page.setViewportSize({ width: 1000, height: 700 });
  await control(page, 'Appearance').click();
  await expect(layout.getByLabel('Density')).toHaveValue('compact');
  await control(page, 'Restore layout').click();
  await control(page, 'Apply layout').click();
  await expect.poll(async () => (await stored(page)).settings.layoutV1?.density).toBe('classic');
  expect(await stored(page)).toMatchObject({
    supporter_activation:'preserve-existing-license',
    settings:{ fileSortField:'size',fileSortDirection:'desc',viewMode:'list',driveTourSeen:true,crashReportingConsentSeen:true },
  });
});

for (const compact of [false, true]) {
  test('divider restores the previous sidebar and retains navigation, keyboard access and settings, compact=' + compact, async ({ page }) => {
    await setup(page, { sidebarCollapsed:compact });
    const divider = control(page, 'Hide sidebar');
    const mode = compact ? 'compact' : 'expanded';
    const restore = control(page, 'Restore ' + mode + ' sidebar');
    const box = await divider.boundingBox();
    expect(box!.height).toBeGreaterThan(500);
    await page.mouse.move(box!.x + 6, box!.y + 175);
    await page.mouse.down();
    await page.mouse.move(box!.x + 6, box!.y + 195);
    await page.mouse.up();
    await expect(divider).toBeVisible();
    await divider.click({ position:{x:6,y:90} });
    await expect(page.locator('#drive-sidebar')).toBeHidden();
    await expect(restore).toBeFocused();
    await expect.poll(async () => (await stored(page))?.settings.layoutV1?.sidebarHidden).toBe(true);
    await page.reload();
    await restore.press('Enter');
    await expect(page.locator('#drive-sidebar')).toBeVisible();
    await divider.press('Space');
    await restore.click();
    await expect(control(page, compact?'Expand Sidebar':'Collapse Sidebar')).toBeVisible();
    await page.keyboard.press('Control+b');
    await page.keyboard.press('Meta+b');
    await page.keyboard.press('Control+b');
    await expect(control(page, compact?'Expand Sidebar':'Collapse Sidebar')).toBeVisible();
    await page.locator('[data-file-search]').fill('Holiday');
    await page.keyboard.press('Control+b');
    await expect(divider).toBeVisible();
    await divider.click();
    await control(page, 'Preferences').click();
    await page.getByRole('menu').getByRole('button',{name:'Create Folder'}).click();
    const dialog = page.getByRole('dialog', {name:'Create Folder'});
    await expect(dialog).toBeVisible();
    await page.keyboard.press('Escape');
    await restore.click();
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('[data-file-search]')).toHaveValue('Holiday');
  });
}

test('a newer stored layout survives unrelated edits', async ({ page }) => {
  const future = {version:8, sidebarWidth:300, futureField:'unrecognized'};
  await setup(page,{layoutV1:future});
  await control(page, 'Collapse Sidebar').click();
  await expect.poll(async () => (await stored(page))?.settings.sidebarCollapsed).toBe(true);
  expect((await stored(page)).settings.layoutV1).toEqual(future);
});

test('a failed Settings read cannot replace a custom layout with fallback defaults on Retry',async({page})=>{
  const custom={version:1,density:'comfortable',startup:'recents',sidebarWidth:287,sidebarHidden:true,sections:['transfers','recent']};
  await desktopFixture(page,{settings:{layoutV1:custom,sidebarCollapsed:true,
    driveGuideByAccount:{'202':{startedAt:987,dismissed:true,downloaded:false,opened:true}}}});
  await page.addInitScript(()=>{
    const service=(window as any).__TAURI_INTERNALS__;
    const invoke=service.invoke;
    service.invoke=async(name:string,args:any)=>{
      if (name==='plugin:store|get' && args?.key==='settings' && !(window as any).__desktopTest.readReady) throw new Error('Temporary store read failure');
      return invoke(name,args);
    };
  });
  await page.goto('/');
  const retry=page.getByRole('alert').getByRole('button',{name:'Retry',exact:true}).first();
  await expect(retry).toBeVisible();
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  await expect(page.getByRole('dialog',{name:'Start with your first file'})).toHaveCount(0);
  await expect(page.locator('#drive-sidebar')).toBeVisible();
  await control(page,'No thanks').click();
  await control(page,'Skip drive introduction').click();
  await page.evaluate(()=>window.dispatchEvent(new CustomEvent('telegram-drive-open-settings',{detail:{tab:'themes'}})));
  const settings=page.getByRole('dialog',{name:'Settings',exact:true});
  await expect(settings).toBeVisible();
  await expect(settings.getByRole('button',{name:'Apply layout'})).toHaveCount(0);
  await page.evaluate(()=>{(window as any).__desktopTest.readReady=true;});
  await retry.click();
  await expect(settings.getByLabel('Sidebar width')).toHaveValue('287');
  await expect(settings.getByLabel('Sidebar mode')).toHaveValue('hidden');
  await expect(settings.getByLabel('Density')).toHaveValue('comfortable');
  await settings.getByRole('button',{name:'Apply layout'}).click();
  await expect.poll(async ()=>(await stored(page))?.settings.layoutV1).toEqual(custom);
  expect((await stored(page)).settings.driveGuideByAccount['202']).toMatchObject({startedAt:987,dismissed:true,opened:true});
});

test('the minimum desktop window keeps Settings in view and the divider clear of neighboring actions',async({page})=>{
  await page.setViewportSize({width:1000,height:700});
  await setup(page,{layoutV1:{version:1,sidebarWidth:360,density:'comfortable'}});
  const access=page.locator('#drive-sidebar').getByRole('button',{name:'Settings · Sidebar',exact:true});
  await expect(access).toBeInViewport({ratio:1});
  await expect(access).toHaveText('Settings');
  const divider=control(page,'Hide sidebar');
  await expect(divider).toBeInViewport();
  await page.setViewportSize({width:1400,height:800});
  await expect.poll(()=>page.locator('#drive-sidebar').evaluate(el=>el.offsetWidth)).toBe(360);
  await access.click();
  await expect(page.getByRole('dialog',{name:'Settings',exact:true})).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(access).toBeFocused();
});

test('a sidebar gesture cancelled before release leaves the current folder unchanged',async({page})=>{
  await setup(page);
  const control=page.getByRole('button',{name:'Hide sidebar',exact:true});
  const box=(await control.boundingBox())!;
  await page.mouse.move(box.x+6,box.y+80);
  await page.mouse.down();
  await page.mouse.move(box.x-25,box.y+100);
  await page.mouse.move(box.x+6,box.y+80);
  await page.mouse.up();
  await expect(control).toBeVisible();
  await expect(page.getByRole('heading',{name:'Recents',exact:true})).toBeVisible();
});

test('a malformed legacy collapse preference falls back to expanded without a migration write', async ({ page }) => {
  await setup(page, { sidebarCollapsed: 'false', driveGuideByAccount: { '101': { dismissed: true, startedAt: 1234, downloaded: false, opened: false } } });
  await expect(control(page, 'Collapse Sidebar')).toBeVisible();
  expect((await stored(page)).settings.sidebarCollapsed).toBe('false');
  expect((await nativeCalls(page, 'plugin:store|set')).filter(call => call.args.key === 'settings')).toHaveLength(0);
});

test.describe('touch navigation', () => {
  test.use({ hasTouch: true, viewport: { width: 1000, height: 700 } });

  test('the touch grip clears file actions and compact folders have visible initials and names', async ({ page }) => {
    await setup(page, { sidebarCollapsed: true });
    const sidebar = page.locator('#drive-sidebar');
    const folder = sidebar.getByRole('button', {name: 'Photos', exact: true});
    await expect(folder).toHaveAttribute('title', 'Photos');
    await expect(folder).toContainText('Ph');
    const hide = control(page, 'Hide sidebar');
    const grip = hide.locator('span');
    await grip.tap();
    await expect(sidebar).toBeHidden();
    const show = control(page, 'Restore compact sidebar');
    const edge = (await show.boundingBox())!;
    await page.touchscreen.tap(edge.x + 39, edge.y + edge.height / 2);
    await expect(hide).toBeVisible();
    await folder.tap();
    await expect(page.getByRole('heading', {name: 'Photos', exact: true})).toBeVisible();
    await expect(hide).toBeVisible();
  });
});

test('Settings search finds Layout and focuses each matching control without saving', async ({ page }) => {
  await setup(page);
  await openSettings(page);
  const dialog = page.getByRole('dialog', { name: 'Settings', exact: true });
  const search = dialog.getByRole('searchbox', { name: 'Find a category' });
  const writes = async () => (await nativeCalls(page, 'plugin:store|set')).filter(event => event.args.key === 'settings').length;
  const before = await writes();
  for (const name of ['Layout', 'Sidebar mode', 'Sidebar width', 'Density', 'Open on startup']) {
    await search.fill(name);
    const result = dialog.getByRole('button', { name, exact: true });
    await expect(result).toBeVisible();
    await result.click();
    const layout = dialog.getByRole('group', { name: 'Layout', exact: true });
    await expect(layout.getByLabel(name === 'Layout' ? 'Sidebar mode' : name, { exact: true })).toBeFocused();
  }
  expect(await writes()).toBe(before);
});
