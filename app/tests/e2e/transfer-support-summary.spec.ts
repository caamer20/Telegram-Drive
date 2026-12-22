import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

test('transfer support summary previews useful states and excludes sentinel private fields', async ({ page }) => {
  const sentinels = ['SENTINEL_PRIVATE_NAME', '/Users/SENTINEL_PRIVATE_PATH', 'https://sentinel.invalid/token', 'ACCOUNT_SENTINEL_731', 'RAW_SENTINEL_ERROR', 'SENTINEL_PRIVATE_PASSPHRASE'];
  await desktopFixture(page, {
    activityJobs: [{
      id: 'sentinel-job', ownerId: '101', direction: 'upload', kind: 'local_upload', status: 'failed',
      filename: sentinels[0], path: sentinels[1], url: sentinels[2], accountId: sentinels[3], error: sentinels[4], messageId: 937496121, passphrase: sentinels[5],
      errorCategory: 'network', progress: 42, persistencePending: false, createdAt: Date.now(),
    }],
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Your library', exact: true }).click();
  const tabs = page.getByRole('navigation', { name: 'Library views', exact: true });
  await tabs.getByRole('button', { name: 'Activity', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Transfer activity', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Preview diagnostic report', exact: true }).click();
  const preview = page.getByRole('textbox', { name: 'Diagnostic report preview', exact: true });
  await expect(preview).toContainText('"status": "failed"');
  await expect(preview).toContainText('"errorCategory": "network"');
  const report = await preview.inputValue();
  const body = JSON.parse(report);
  expect(body.appVersion).toMatch(/^\d+\.\d+\.\d+$/);
  expect(body.operatingSystem).toEqual({ platform: 'windows', version: '11' });
  expect(body.coverage).toEqual({ status: 'complete', reported: 1, total: 1 });
  expect(body.counts).toMatchObject({ uploads: 1, downloads: 0, failed: 1 });
  expect(await nativeCalls(page, 'plugin:clipboard-manager|write_text')).toHaveLength(0);
  await page.getByRole('button', { name: 'Copy diagnostic report', exact: true }).click();
  const copies = await nativeCalls(page, 'plugin:clipboard-manager|write_text');
  expect(copies.at(-1)?.args.text).toBe(report);
  await page.getByRole('button', { name: 'Transfer troubleshooting guide', exact: true }).click();
  // The click handler lazy-loads the native opener before issuing the request.
  await expect.poll(async () => (await nativeCalls(page, 'plugin:opener|open_url')).at(-1)?.args.url)
    .toBe('https://github.com/caamer20/Telegram-Drive/blob/main/Docs/INCIDENT_AND_RELEASE_RECOVERY.md#interrupted-transfers-sync-conflicts-or-unexpected-deletions');
  for (const sentinel of sentinels) expect(report).not.toContain(sentinel);
  expect(report).not.toContain('sentinel-job');
  expect(report).not.toContain('937496121');
  expect(report).not.toContain('ownerId');
});

for (const total of [500, 501]) {
  test(`the transfer report identifies coverage for ${total} account transfers`, async ({ page }) => {
    const activityJobs = Array.from({ length: total }, (_, i) => ({
      id: `bounded-job-${i}`, ownerId: '101', filename: 'private upload', direction: 'upload',
      kind: 'local_upload', status: 'completed', progress: 100, createdAt: 1,
    }));
    await desktopFixture(page, { activityJobs });
    await page.goto('/');
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    await page.getByRole('navigation', { name: 'Library views' }).getByRole('button', { name: 'Activity' }).click();
    await page.getByRole('button', { name: 'Preview diagnostic report' }).click();
    const body = JSON.parse(await page.getByRole('textbox', { name: 'Diagnostic report preview' }).inputValue());
    expect(body.coverage).toEqual({ status: total === 500 ? 'complete' : 'partial', reported: 500, total });
    expect(body.counts).toMatchObject({ uploads: 500, downloads: 0, failed: 0 });
    expect(body.transfers).toHaveLength(500);
  });
}

test('activity displays the effective wait and shares only recognized safe reasons', async ({page}) => {
  const retryAt = Date.now() + 7200000;
  const job = { ownerId:'101', direction:'upload', kind:'local_upload', protectionMode:'vault', filename:'secret-name', progress:10, updatedAt:Date.now() };
  await desktopFixture(page, {activityJobs:[
    {...job,id:'protected',status:'cooldown',retryAt,errorCategory:'rate_limit',reason:'media_wait'},
    {...job,id:'another',status:'failed',errorCategory:'other',reason:'untrusted-private-reason',error:'secret-error'},
  ]});
  await page.goto('/');
  await page.getByRole('button', { name:'Your library',exact:true }).click();
  await page.getByRole('navigation',{name:'Library views'}).getByRole('button',{name:'Activity',exact:true}).click();
  const item=page.locator('article').filter({hasText:'Next attempt'});
  await expect(item.locator('time')).toBeVisible();
  await page.getByRole('button',{name:'Preview diagnostic report'}).click();
  const data=await page.getByRole('textbox',{name:'Diagnostic report preview'}).inputValue();
  expect(JSON.parse(data).transfers[0]).toMatchObject({reason:'media_wait',retryAt});
  expect(data).not.toMatch(/secret-|untrusted-private|ownerId/);
});

test('safe transfer reasons survive live updates and restart and match Activity and diagnostics', async ({ page }) => {
  const retryAt = Date.now() + 3600000;
  const base = { ownerId: '101', filename: 'Fixture.bin', progress: 12, updatedAt: Date.now() };
  const upload = { ...base, id: 'media', direction: 'upload', kind: 'local_upload', status: 'cooldown', reason: 'media_wait', retryAt };
  const download = { ...base, id: 'vault', direction: 'download', kind: 'download', messageId: 13, protectionMode: 'vault', status: 'failed', reason: 'unverified' };
  const unknown = { ...download, id: 'other', reason: 'PRIVATE_UNKNOWN_REASON', errorCategory: 'network', error: 'PRIVATE_ERROR' };
  await desktopFixture(page, {
    persistTransfersAcrossReload: true,
    transfers: [{ ...upload, status: 'pending', reason: undefined, retryAt: undefined }, download, unknown],
    activityJobs: [upload, download, unknown],
  });
  await page.goto('/');
  const mediaRow = page.getByTestId('transfer-row-media');
  await expect(mediaRow).toContainText('Queued');
  await page.evaluate(update => {
    const state = (window as any).__desktopTest;
    const row = state.jobs.find((item: {id: string}) => item.id === update.id);
    Object.assign(row, update, { revision: row.revision + 1 });
    state.emit('transfer-upserted', { ...row });
  }, upload);
  const checkRows = async () => {
    await expect(mediaRow).toContainText('Telegram limited media transfers');
    await expect(mediaRow.locator('time')).toHaveAttribute('datetime', new Date(retryAt).toISOString());
    await expect(page.getByTestId('transfer-row-vault')).toContainText('This vault could not verify this file.');
    await expect(page.getByTestId('transfer-row-other')).toContainText('Connection interrupted');
    await expect(page.getByTestId('transfer-center')).not.toContainText('PRIVATE_');
  };
  await checkRows();
  await page.getByRole('button', { name: 'Close Transfers', exact: true }).click();
  await page.getByRole('button', { name: 'Your library', exact: true }).click();
  await page.getByRole('navigation', { name: 'Library views' }).getByRole('button', { name: 'Activity' }).click();
  await expect(page.getByRole('heading', { name: 'Transfer activity', exact: true })).toBeVisible();
  const wait = page.getByRole('article').filter({ hasText: 'Telegram limited media transfers' });
  await expect(wait.locator('time')).toHaveAttribute('datetime', new Date(retryAt).toISOString());
  await expect(page.getByText('This vault could not verify this file.', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Preview diagnostic report' }).click();
  const report = await page.getByRole('textbox', { name: 'Diagnostic report preview' }).inputValue();
  expect(JSON.parse(report).transfers).toMatchObject([{ reason: 'media_wait', retryAt }, { reason: 'unverified' }, { reason: null }]);
  expect(report).not.toMatch(/PRIVATE_|Fixture\.bin|ownerId/);
  await page.reload();
  await checkRows();
  expect(await nativeCalls(page, 'cmd_transfer_retry')).toHaveLength(0);
});

test('queue explains recognized reason-only errors without treating an arbitrary reason as a wait', async ({ page }) => {
  const job = { direction: 'upload', kind: 'local_upload', filename: 'Fixture.bin', status: 'failed' };
  const reasons = [
    ['telegram_wait', 'Telegram requested a wait'],
    ['slow_mode', 'Slow mode in this chat'],
    ['quota', 'Weekly quota exceeded'],
    ['accounting', 'Check bandwidth accounting'],
    ['credentials', 'Unlock or passphrase needed'],
  ];
  await desktopFixture(page, { transfers: [
    ...reasons.map(([reason]) => ({ ...job, id: reason, reason })),
    { ...job, id: 'unknown', reason: 'FLOOD_WAIT_120 PRIVATE_FIELD' },
  ] });
  await page.goto('/');
  for (const [reason, message] of reasons) {
    await expect(page.getByTestId(`transfer-row-${reason}`)).toContainText(message);
  }
  const row = page.getByTestId('transfer-row-unknown');
  await expect(row).toContainText('Failed');
  await expect(row).not.toContainText(/FLOOD_WAIT|PRIVATE_FIELD|Telegram|Next attempt/);
});

test('Activity gets a new file credential for a dual-mode download with a different vault', async ({page}) => {
  await desktopFixture(page, {
    encryptionReady:true, vaultState:'unlocked',
    fileAccess:{state:'encrypted_key_missing',protection_mode:'vault_and_passphrase'},
    activityJobs:[{id:'other-vault',ownerId:'101',status:'waiting_for_unlock',direction:'download',kind:'download',
      protectionMode:'vault_and_passphrase',messageId:24,folderId:12,progress:0,updatedAt:1,filename:'secret sentinel'}],
  });
  await page.goto('/');
  await page.getByRole('button',{name:'Your library',exact:true}).click();
  await page.getByRole('navigation',{name:'Library views'}).getByRole('button',{name:'Activity',exact:true}).click();
  const item=page.locator('article').filter({hasText:'Protected'});
  await item.getByRole('button',{name:'Retry this file',exact:true}).click();
  const dialog = page.getByRole('dialog',{name:'Encrypted with File Passphrase'});
  await dialog.locator('input[type=password]').fill('private fixture');
  await dialog.getByRole('button',{name:'Confirm'}).click();
  await expect.poll(async () => (await nativeCalls(page,'cmd_transfer_retry')).length).toBe(1);
  expect((await nativeCalls(page,'cmd_get_file_encryption_info'))[0].args).toMatchObject({messageId:24,folderId:12,ownerId:'101'});
  expect((await nativeCalls(page,'cmd_transfer_supply_prompt_token'))[0].args).toMatchObject({ownerId:'101',id:'other-vault',promptToken:expect.stringMatching(/^\d{16,20}$/)});
  await expect(page.getByText('secret sentinel')).toHaveCount(0);
});
