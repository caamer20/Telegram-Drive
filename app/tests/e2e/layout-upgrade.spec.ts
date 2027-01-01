import {expect,test} from '@playwright/test';
import {desktopFixture,nativeCalls} from './desktop-fixture';
import {DEFAULT_SETTINGS} from '../../src/config/defaultSettings';

// Populate every field on the legacy preference surface through the native
// store fixture. Only data returned by the store or the UI is asserted.
test('a populated profile keeps all 77 existing fields through layout edits, reset, restart and settings restore',async({page})=>{
  const profile = {
    ...DEFAULT_SETTINGS, language:'en', viewMode:'list', fileSortDirection:'desc', fileSortField:'size',
    maxConcurrentDownloads:3, maxConcurrentUploads:2, strictUploadOrder:true, zipFolders:false,
    videoUploadMode:'media', videoFilenameCaption:false, uploadProtectionPreference:'standard',
    crashReportingEnabled:false, crashReportingConsentSeen:true, crashReportingConsentId:'synthetic-prior-decision',
    supporterMode:true, supporterPromptLastShownAt:1790000000000, telegramSettingsSyncEnabled:true,
    driveTourSeen:true, driveGuideByAccount:{'101':{dismissed:true,startedAt:1234,downloaded:true,opened:false,uploadedFile:{folderId:null,messageId:19}}},
    proxyEnabled:false,proxyHost:'fixture.invalid',proxyPort:8201,proxyUsername:'fixture',proxyPassword:'',
    bandwidthWindows:[{days:[1,4],start_minute:0,end_minute:60,up_kbs:64,down_kbs:128,pause:false}],
    vaultRecoveryDrillCompleted:true,vaultRecoveryDrillVaultId:'test-vault',showExistingFolderTip:false,
    webdavPermissionExplained:true,restPermissionExplained:true,downloadWebdavTipSeen:true,
  };
  expect(Object.keys(profile)).toHaveLength(77);
  await desktopFixture(page,{supporterState:'needs_refresh',settings:{...profile,opaqueExtension:{retained:true}}});
  const button = (name:string)=>page.getByRole('button',{name,exact:true});
  const stored = ()=>page.evaluate(()=> (window as any).__desktopTest.stores['settings.json']);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible();
  expect((await stored()).settings).not.toHaveProperty('layoutV1');
  await button('Appearance').click();
  const layout = page.getByRole('group',{name:'Layout',exact:true});
  await layout.getByLabel('Density').selectOption('compact');
  await layout.getByLabel('Sidebar mode').selectOption('hidden');
  await layout.getByLabel('Sidebar width').fill('272');
  await button('Move up · Recent files').click();
  await button('Apply layout').click();
  await expect.poll(async()=>(await stored()).settings.layoutV1?.sidebarHidden).toBe(true);
  await expect(page.getByText('Settings saved',{exact:true}).first()).toBeVisible();
  await page.reload();
  await expect(button('Restore expanded sidebar')).toBeVisible();
  expect(await stored()).toMatchObject({supporter_activation:'preserve-existing-license',settings:{...profile,opaqueExtension:{retained:true},
    layoutV1:{sidebarWidth:272,sections:['recent','resume','transfers'],sidebarHidden:true}}});
  await button('Commands').click();
  await page.getByRole('searchbox',{name:'Commands'}).fill('Layout');
  await page.keyboard.press('Enter');
  await button('Restore layout').click();
  await button('Apply layout').click();
  await expect.poll(async()=>(await stored()).settings.layoutV1?.density).toBe('classic');
  expect((await stored()).settings).toMatchObject(profile);
  await page.keyboard.press('Escape');
  await button('Hide sidebar').click();
  await page.evaluate(()=>{
    const bridge=(window as any).__TAURI_INTERNALS__,invoke=bridge.invoke;
    bridge.invoke=(command:string,args:any)=>command==='cmd_download_settings_sync' ?
      Promise.resolve({updated_at:1790000001,device_id:'test-device',settings:{sidebarCollapsed:true}}):invoke(command,args);
  });
  await button('Telegram Drive · Settings').click();
  await button('Privacy').click();
  await page.getByLabel('Sync passphrase').fill('non-secret fixture value');
  await button('Download and apply').click();
  await button('Apply settings').click();
  await expect(page.getByText('Encrypted settings downloaded and applied.')).toBeVisible();
  await page.keyboard.press('Escape');
  await button('Restore compact sidebar').click();
  await expect(button('Expand Sidebar')).toBeVisible();
  expect((await stored()).settings).toMatchObject({...profile,sidebarCollapsed:true,opaqueExtension:{retained:true}});
  expect(await nativeCalls(page,'cmd_begin_supporter_checkout')).toHaveLength(0);
  expect(await nativeCalls(page,'cmd_clear_proxy_secret')).toHaveLength(0);
  await expect(page.locator('iframe[title="Sponsored"]')).toHaveCount(0);
});
