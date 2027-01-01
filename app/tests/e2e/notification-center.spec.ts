import { expect, test, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';

const upload = (id: string, status: string, position: number, extra: Record<string, unknown> = {}) => ({
  id, status, ownerId: '101', direction: 'upload', kind: 'local_upload', path: '/fixture/' + id + '.bin',
  filename: id + '.bin', queuePosition: position, createdAt: position, ...extra,
});

const ready = async (page: Page) => {
  await page.goto('/');
  await expect(page.getByRole('button', {name:'Preferences', exact:true})).toBeVisible();
};

// Only the native boundary is controlled. Drive all actions through the desktop UI.
async function provideIssues(page: Page) {
  await page.evaluate(() => {
    const win = window as any, state = win.__desktopTest, api = win.__TAURI_INTERNALS__;
    const invoke = api.invoke;
    const conflict = { pairId: 3, relativePath: 'meeting.txt', localPath: '/sensitive/work', label: 'Work' };
    state.conflicts = [conflict];
    state.syncStatus = {enabled:true, running:false, activePairs:1, pendingOps:0, conflicts:1, lastError:null, pairs:[]};
    state.packs = [{ownerId:state.owner, id:'trip', name:'Weekend', status:'error', files:[], wifiOnly:false,
      createdAt:1, updatedAt:2, waitingReason:null, expiresAt:null, activeRun:null}];
    api.invoke = async (command: string, args: any = {}) => {
      if (!['cmd_get_sync_conflicts', 'cmd_resolve_conflict', 'cmd_offline_packs_list'].includes(command)) return invoke(command, args);
      state.calls.push({command,args});
      if (args.ownerId !== state.owner) throw Error('ACCOUNT_CHANGED');
      if (command === 'cmd_offline_packs_list') {
        if (state.packsUnavailable) throw Error('UNAVAILABLE');
        return {ownerId:state.owner, packs:structuredClone(state.packs), freeBytes:100000, reserveBytes:0, network:{known:true,connected:true,wifi:true}};
      }
      if (command === 'cmd_get_sync_conflicts') return structuredClone(state.conflicts);
      if (state.failResolution) { state.failResolution=false; throw Error('BUSY'); }
      if (state.delayResolution) await new Promise(resolve => { state.releaseResolution=resolve; });
      if (args.ownerId !== state.owner) throw Error('ACCOUNT_CHANGED');
      state.conflicts = state.conflicts.filter((row:any)=>row.pairId !== args.pairId || row.relativePath !== args.path);
      state.syncStatus.conflicts = state.conflicts.length;
    };
    state.emit('sync-status-changed',state.syncStatus);
  });
  const conflicts = page.getByRole('region', { name:'Sync Conflict Detected' });
  await expect(conflicts).toContainText('meeting.txt');
  await conflicts.getByRole('button', { name:'Close' }).click();
}

for (const status of ['paused','cooldown','waiting_for_network','failed','waiting_for_unlock']) {
  test('strict order can focus the ' + status + ' head after reversing the visible list', async ({page})=>{
    await desktopFixture(page, {settings:{strictUploadOrder:true},transfers:[
      upload('alreadyDone','completed',1),
      upload('privateHead',status,2,{protectionMode:'vault', errorCategory:status==='waiting_for_unlock'?'unlock':null}),
      upload('next','pending',3),upload('later','pending',4),
    ]});
    await ready(page);
    const dock=page.getByTestId('transfer-center');
    await dock.getByRole('combobox',{ name:'Sort transfers' }).selectOption('newest');
    await expect(dock.locator('article').first()).toContainText('later.bin');
    await dock.getByRole('button',{name:'Close Transfers'}).click();
    const jump=dock.getByRole('button',{name:'Show blocking upload'});
    await expect(jump).toBeVisible();
    await expect(dock).toContainText('2 waiting');
    await jump.click();
    await expect(page.getByTestId('transfer-row-privateHead')).toBeFocused();
    await expect(dock).not.toContainText('privateHead.bin');
    await expect(page.getByTestId('transfer-row-next')).toContainText('Strict upload order');
    expect(await nativeCalls(page,'cmd_transfer_retry')).toHaveLength(0);
    expect(await nativeCalls(page,'cmd_transfer_resume_all')).toHaveLength(0);
    await page.evaluate(()=> (window as any).__desktopTest.completeTransfer('privateHead',101));
    await expect(jump).toHaveCount(0);
    await expect(page.getByTestId('transfer-row-next')).not.toContainText('Strict upload order');
  });
}

test('attention is a view, clearing revalidates all terminal records in the selected direction',async ({page})=>{
  await desktopFixture(page,{populatedTransfers:true,settings:{strictUploadOrder:false},transfers:[
    upload('problem','failed',1),upload('queued','pending',2),upload('finished','completed',3),upload('stopped','cancelled',4),
    upload('cooling','cooldown',5),upload('saving','failed',6,{persistencePending:true}),
    {...upload('elsewhere','failed',7),direction:'download',kind:'download',messageId:8},
  ]});
  await ready(page);
  const dock=page.getByTestId('transfer-center');
  await expect(dock.getByRole('button',{name:'Show blocking upload'})).toHaveCount(0);
  await dock.getByRole('button',{name:'Needs attention',exact:true}).click();
  const uploads=dock.getByRole('region',{name:'Uploads'});
  await expect(uploads).toContainText('3 of 6');
  await expect(uploads.locator('article')).toHaveCount(3);
  await expect(uploads).not.toContainText('queued.bin');
  const clear=uploads.getByRole('button',{name:'Clear',exact:true});
  await clear.click();
  const dialog=page.getByRole('dialog',{name:'Clear upload records?'});
  await expect(dialog).toContainText('Completed: 1');
  await expect(dialog).toContainText('Failed: 1');
  await expect(dialog).toContainText('Cancelled: 1');
  await dialog.getByRole('button',{name:'Cancel',exact:true}).click();
  expect(await nativeCalls(page,'cmd_transfer_clear_terminal')).toHaveLength(0);
  await clear.click();
  await page.evaluate(()=> (window as any).__desktopTest.completeTransfer('queued',44));
  await dialog.getByRole('button',{name:'Clear records'}).click();
  await expect(dialog).toContainText('Completed: 2');
  expect(await nativeCalls(page,'cmd_transfer_clear_terminal')).toHaveLength(0);
  await dialog.getByRole('button',{name:'Clear records'}).click();
  await expect(page.getByTestId('transfer-row-problem')).toHaveCount(0);
  await expect(page.getByTestId('transfer-row-saving')).toBeVisible();
  await expect(page.getByTestId('transfer-row-elsewhere')).toBeVisible();
  expect((await nativeCalls(page,'cmd_transfer_clear_terminal')).map(call=>call.args)).toEqual([
    {direction:'upload',includeFailedAndCancelled:true,ownerId:'101', approvedRecords:[
      ['finished','completed'], ['problem','failed'], ['queued','completed'], ['stopped','cancelled'],
    ]},
  ]);
});

test('dismissed conflicts can be reviewed, retried and resolved through Folder Sync without changing pause policy',async({page})=>{
  await desktopFixture(page);
  await ready(page);
  await provideIssues(page);
  await openSettings(page);
  const settings=page.getByRole('dialog',{name:'Settings',exact:true});
  await settings.getByRole('button',{name:'Folder Sync',exact:true}).click();
  const show=settings.getByRole('button',{name:'Review conflicts (1)'});
  await show.click();
  const panel=page.getByRole('dialog',{name:'Sync Conflict Detected'});
  await expect(panel).toContainText('meeting.txt');
  await page.keyboard.press('Escape');
  await expect(show).toBeFocused();
  await show.click();
  await page.evaluate(()=>{ (window as any).__desktopTest.failResolution=true; });
  const keep=panel.getByRole('button',{name:'Keep Both'});
  await keep.click();
  await expect(keep).toBeEnabled();
  await page.evaluate(()=>{ (window as any).__desktopTest.delayResolution=true; });
  await keep.click();
  await expect(keep).toBeDisabled();
  await page.evaluate(()=> (window as any).__desktopTest.releaseResolution());
  await expect(panel).toHaveCount(0);
  expect((await nativeCalls(page,'cmd_resolve_conflict')).map(c=>c.args)).toEqual(Array(2).fill({ownerId:'101',pairId:3,path:'meeting.txt',resolution:'keep_both'}));
  expect(await nativeCalls(page,'cmd_toggle_sync')).toHaveLength(0);
});

test('notification reads are session-only and review validates current membership',async({page})=>{
  const failure=upload('privateHead','failed',1,{protectionMode:'vault',errorCategory:'storage'});
  await desktopFixture(page,{settings:{desktopNotifications:false},transfers:[failure],activityJobs:[failure]});
  await ready(page);
  await provideIssues(page);
  await page.evaluate(()=>{
    const state=(window as any).__desktopTest;
    for(const revision of [2,3])state.emit('transfer-upserted',{...state.jobs[0],revision});
  });
  expect(await nativeCalls(page,'cmd_offline_packs_list')).toHaveLength(0);
  const bell=page.locator('#desktop-notifications');
  await bell.click();
  const panel=page.getByRole('dialog',{name:'Notifications',exact:true});
  await expect(panel.getByRole('article')).toHaveCount(3);
  await expect(panel).not.toContainText(/privateHead|meeting\.txt|sensitive/);
  await panel.getByRole('combobox',{name:'Source'}).selectOption('transfer');
  await expect(panel.getByRole('article')).toHaveCount(1);
  await panel.getByRole('button',{name:'Mark visible as read'}).click();
  await expect(bell).toContainText('2');
  await panel.getByRole('combobox',{name:'Source'}).selectOption('sync');
  await page.evaluate(()=>{(window as any).__desktopTest.conflicts=[];});
  await panel.getByRole('button',{name:'Review',exact:true}).click();
  await expect(panel).toContainText('This issue has been resolved.');
  await panel.getByRole('combobox',{name:'Source'}).selectOption('transfer');
  await panel.getByRole('button',{name:'Review',exact:true}).click();
  await expect(page.getByTestId('transfer-row-privateHead')).toBeFocused();
  for(const command of ['cmd_transfer_retry','cmd_transfer_cancel','cmd_transfer_clear_terminal','cmd_resolve_conflict','cmd_offline_pack_action','cmd_send_notification']) {
    expect(await nativeCalls(page,command)).toHaveLength(0);
  }
  await bell.click();
  await panel.getByRole('combobox',{name:'Source'}).selectOption('offline');
  await panel.getByRole('button',{name:'Review',exact:true}).click();
  await expect(page.getByRole('article').filter({hasText:'Weekend'})).toBeFocused();
});

test('progress never duplicates an alert, a recovered job can fail again, and hiding history only affects the session',async ({page})=>{
  const job=upload('retryable','failed',1);
  await desktopFixture(page,{transfers:[job],activityJobs:[job]});
  await ready(page);
  const bell=page.locator('#desktop-notifications');
  await bell.click();
  const panel=page.getByRole('dialog',{name:'Notifications',exact:true});
  await expect(panel.getByRole('article')).toHaveCount(1);
  await expect(panel.getByRole('alert')).toContainText('Offline packs');
  const setStatus=async (status:string)=>page.evaluate(status=>{
    const state=(window as any).__desktopTest, row=state.jobs[0];
    row.status=status;
    row.progress+=1;
    row.revision++;
    state.emit('transfer-upserted',{...row});
  },status);
  await panel.getByRole('button',{name:'Mark as read',exact:true}).click();
  await expect(bell).toHaveText('');
  await setStatus('failed');
  await expect(panel.getByRole('article')).toHaveCount(1);
  await expect(bell).toHaveText('');
  await setStatus('uploading');
  await expect(panel.getByRole('article')).toHaveCount(0);
  await setStatus('failed');
  await expect(bell).toHaveText('1');
  await setStatus('completed');
  await expect(panel.getByRole('article')).toHaveCount(0);
  await panel.getByRole('button',{name:'Recent',exact:true}).click();
  await expect(panel.getByRole('article')).toContainText('Completed');
  await panel.getByRole('button',{name:'Hide',exact:true}).click();
  await expect(panel.getByRole('article')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(bell).toBeFocused();
  await bell.click();
  await expect(panel.getByRole('article')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('transfer-row-retryable')).toContainText('Completed');
  expect(await nativeCalls(page,'cmd_transfer_clear_terminal')).toHaveLength(0);
});

test('switching A to B to A discards notification markers and an unfinished queue clear',async({page})=>{
  await desktopFixture(page,{multipleProfiles:true,populatedTransfers:true,transfers:[
    upload('alpha','failed',1),upload('beta','failed',1,{ownerId:'202'}),
  ]});
  await ready(page);
  const bell=page.locator('#desktop-notifications');
  const panel=page.getByRole('dialog',{name:'Notifications',exact:true});
  await bell.click();
  await panel.getByRole('button',{name:'Mark visible as read'}).click();
  await expect(bell).toHaveText('');
  await page.keyboard.press('Escape');
  await page.getByTestId('transfer-center').getByRole('button',{name:'Clear',exact:true}).click();
  await expect(page.getByRole('dialog',{name:'Clear upload records?'})).toBeVisible();
  await page.evaluate(()=>{ (window as any).__desktopTest.accountControl.select(202); });
  await expect(page.getByTestId('transfer-row-beta')).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(bell).toHaveText('1');
  await bell.click();
  await expect(panel.getByRole('article')).toHaveCount(1);
  await page.evaluate(()=>{ (window as any).__desktopTest.accountControl.select(101); });
  await expect(page.getByTestId('transfer-row-alpha')).toBeVisible();
  await expect(panel).toHaveCount(0);
  await expect(bell).toHaveText('1');
  expect(await nativeCalls(page,'cmd_transfer_clear_terminal')).toHaveLength(0);
});

test('a sync decision pending across equal conflict counts stays with its original account',async({page})=>{
  await desktopFixture(page,{multipleProfiles:true});
  await ready(page);
  await provideIssues(page);
  const bell=page.locator('#desktop-notifications');
  await bell.click();
  const panel=page.getByRole('dialog',{name:'Notifications',exact:true});
  await panel.getByRole('combobox',{name:'Source'}).selectOption('sync');
  await panel.getByRole('button',{name:'Review',exact:true}).click();
  await page.evaluate(()=>{ (window as any).__desktopTest.delayResolution=true; });
  const list=page.getByRole('dialog',{name:'Sync Conflict Detected'});
  await list.getByRole('button',{name:'Keep Local'}).click();
  await expect(list.getByRole('button',{name:'Keep Both'})).toBeDisabled();
  await page.evaluate(()=>{
    const state=(window as any).__desktopTest;
    state.conflicts[0].relativePath='new-account.txt';
    state.accountControl.select(202);
    state.emit('sync-status-changed',state.syncStatus);
  });
  const fresh=page.getByRole('region',{name:'Sync Conflict Detected'});
  await expect(fresh).toContainText('new-account.txt',{timeout:10000});
  await expect(page.getByText('meeting.txt',{exact:true})).toHaveCount(0);
  await page.evaluate(()=>{const state=(window as any).__desktopTest;state.delayResolution=false;state.releaseResolution();});
  await fresh.getByRole('button',{name:'Keep Remote'}).click();
  await expect(fresh).toHaveCount(0);
  expect((await nativeCalls(page,'cmd_resolve_conflict')).map(call=>call.args)).toEqual([
    {ownerId:'101',pairId:3,path:'meeting.txt',resolution:'keep_local'},
    {ownerId:'202',pairId:3,path:'new-account.txt',resolution:'keep_remote'},
  ]);
});

test('a resolved transfer cannot leave a stale Review action when its native event arrives late', async ({page}) => {
  await desktopFixture(page,{transfers:[upload('retryable','failed',1)]});
  await ready(page);
  await page.locator('#desktop-notifications').click();
  const panel=page.getByRole('dialog',{name:'Notifications',exact:true});
  await expect(panel.getByRole('article')).toHaveCount(1);
  await page.evaluate(()=>{(window as any).__desktopTest.jobs[0].status='completed';});
  await panel.getByRole('button',{name:'Review',exact:true}).click();
  await expect(panel).toContainText('This issue has been resolved.');
  await expect(panel.getByRole('button',{name:'Review',exact:true})).toHaveCount(0);
  expect(await nativeCalls(page,'cmd_transfer_retry')).toHaveLength(0);
});

test('recent notifications preserve the skipped download outcome', async ({page}) => {
  await desktopFixture(page,{transfers:[{id:'kept',direction:'download',kind:'download',messageId:42,
    filename:'receipt.txt',status:'completed',downloadOutcome:'skipped'}]});
  await ready(page);
  await page.locator('#desktop-notifications').click();
  const panel=page.getByRole('dialog',{name:'Notifications',exact:true});
  await panel.getByRole('button',{name:'Recent',exact:true}).click();
  await expect(panel.getByRole('article')).toContainText('Skipped — existing file kept');
  await expect(panel.getByRole('article')).not.toContainText('Completed');
});

for (const supporterState of ['inactive','active','needs_refresh'] as const) {
  test('review and marking notifications preserve sponsor state for ' + supporterState, async ({page}) => {
    await page.setViewportSize({width:1000,height:700});
    const sponsors:string[]=[];
    page.on('request',request=>{if(request.url().includes('/ad-banner'))sponsors.push(request.url());});
    await desktopFixture(page,{supporterState,settings:{supporterPromptLastShownAt:Date.now()},transfers:[upload('review','failed',1)]});
    await ready(page);
    const frame=page.getByRole('complementary',{name:/Sponsored advertisement/}).locator('iframe');
    if (supporterState==='inactive') await expect(frame).toBeVisible();
    else await expect(frame).toHaveCount(0);
    const count=supporterState==='inactive'?1:0;
    expect(sponsors).toHaveLength(count);
    const initial=await nativeCalls(page,'cmd_get_supporter_status');
    const bell=page.locator('#desktop-notifications');
    await bell.focus();
    await page.keyboard.press('Enter');
    const notifications=page.getByRole('dialog',{name:'Notifications',exact:true});
    await notifications.getByRole('button',{name:'Mark visible as read'}).click();
    await notifications.getByRole('button',{name:'Review',exact:true}).click();
    await expect(page.getByTestId('transfer-row-review')).toBeFocused();
    await expect(frame).toHaveCount(count);
    expect(sponsors).toHaveLength(count);
    expect(await nativeCalls(page,'cmd_get_supporter_status')).toHaveLength(initial.length);
    expect(await nativeCalls(page,'cmd_begin_supporter_checkout')).toHaveLength(0);
  });
}

for (const language of ['ar', 'de'] as const) {
  test('notification controls fit, remain localized and reset read state after restart in ' + language, async ({page}) => {
    const catalog=JSON.parse(readFileSync(new URL('../../src/i18n/locales/'+language+'.json',import.meta.url),'utf8'));
    await page.setViewportSize({width:1000,height:700});
    await desktopFixture(page,{settings:{language,strictUploadOrder:true},transfers:[
      upload('first','failed',1),upload('next','pending',2),
    ]});
    await page.goto('/');
    const bell=page.locator('#desktop-notifications');
    const dialog=page.getByRole('dialog',{name:catalog.v5Activity.notifications,exact:true});
    const blocker=page.getByRole('button',{name:catalog.v5Activity.showBlocker,exact:true});
    await expect(blocker).toBeVisible();
    await expect(bell).toHaveText('1');
    await bell.click();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('article')).toHaveCount(1);
    expect(await dialog.evaluate(element=>getComputedStyle(element).direction)).toBe(language==='ar'?'rtl':'ltr');
    expect(await dialog.evaluate(element=>element.scrollWidth<=element.clientWidth)).toBe(true);
    await dialog.getByRole('button',{name:catalog.v5Activity.markVisible,exact:true}).click();
    await expect(bell).toHaveText('');
    await page.keyboard.press('Escape');
    await expect(bell).toBeFocused();
    await blocker.click();
    await expect(page.getByTestId('transfer-row-first')).toBeFocused();
    await page.reload();
    await expect(bell).toHaveText('1');
    await expect(blocker).toBeVisible();
  });
}

test('clearing failed transfers updates the closed bell without losing history-only alerts', async ({ page }) => {
  const failed = upload('to-clear', 'failed', 1);
  const historical = upload('history-only', 'failed', 2);
  await desktopFixture(page, { populatedTransfers: true, transfers: [failed], activityJobs: [failed, historical] });
  await ready(page);
  const bell = page.locator('#desktop-notifications');
  await bell.click();
  const panel = page.getByRole('dialog', { name: 'Notifications', exact: true });
  await expect(panel.getByRole('article')).toHaveCount(2);
  await expect(bell).toHaveText('2');
  await page.keyboard.press('Escape');
  await expect(bell).toBeFocused();
  const snapshots = await nativeCalls(page, 'cmd_transfer_activity');
  expect(snapshots.length).toBeGreaterThan(0);
  const dock = page.getByTestId('transfer-center');
  await dock.getByRole('button', { name: 'Clear', exact: true }).click();
  await page.getByRole('dialog', { name: 'Clear upload records?' }).getByRole('button', { name: 'Clear records' }).click();
  await expect(page.getByTestId('transfer-row-to-clear')).toHaveCount(0);
  await expect(bell).toHaveText('1');
  expect(await nativeCalls(page, 'cmd_transfer_activity')).toEqual(snapshots);
});
