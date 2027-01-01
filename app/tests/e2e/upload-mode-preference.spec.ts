import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, expectNoCredentialPersistence, fullWidthHandles, nativeCalls, openSettings } from './desktop-413-fixture';

// The shipped application/provider tree drives these journeys. The controlled
// native boundary verifies upload intent, not native encryption or live Telegram.
const pickerPaths = ['/fixtures/First.txt', '/fixtures/Second.mp4'];

async function ready(page: Page) {
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
}

async function openEncryptionSettings(page: Page) {
  await openSettings(page);
  await page.getByRole('button', { name: 'Encryption', exact: true }).click();
}

async function expectQueued(page: Page, count = 1) {
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(count);
  return (await nativeCalls(page, 'cmd_transfer_enqueue_many')).at(-1)!.args.requests;
}

async function enterFilePassphrase(page: Page) {
  const disclaimer = page.getByRole('dialog', { name: 'Keep your encryption credentials safe', exact: true });
  await disclaimer.getByRole('button', { name: 'Confirm', exact: true }).click();
  const secret = page.getByRole('dialog', { name: 'Encrypted with File Passphrase', exact: true });
  await expect(secret.locator('input[type="password"]')).toHaveCount(2);
  for (const input of await secret.locator('input[type="password"]').all()) await input.fill('fixture-file-passphrase');
  await secret.getByRole('button', { name: 'Confirm', exact: true }).click();
}

const preference = (page: Page) => page.getByRole('combobox', { name: 'Default upload mode', exact: true });
const chooser = (page: Page) => page.getByRole('dialog', { name: /How should we store/ });

test('the default upload mode is an explicit Ask every time preference', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths });
  await ready(page);
  await openEncryptionSettings(page);
  await expect(preference(page)).toHaveValue('ask');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  await chooser(page).getByRole('button', { name: /^Store Upload normally/ }).click();
  expect(await expectQueued(page)).toEqual(expect.arrayContaining([expect.objectContaining({ protectionMode: 'standard' })]));
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(chooser(page)).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
});

test('the selected default survives restart and switching back to Ask restores the chooser', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths });
  await ready(page);
  await openEncryptionSettings(page);
  await preference(page).selectOption('standard');
  await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['settings.json'].settings.uploadProtectionPreference)).toBe('standard');
  await page.reload();
  await openEncryptionSettings(page);
  await expect(preference(page)).toHaveValue('standard');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  expect(await expectQueued(page)).toHaveLength(2);
  await openEncryptionSettings(page);
  await preference(page).selectOption('ask');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  await chooser(page).getByRole('button', { name: 'Cancel', exact: true }).click();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
});

test('resetting preferences restores Ask every time', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'standard' } });
  await ready(page);
  await openEncryptionSettings(page);
  await expect(preference(page)).toHaveValue('standard');
  await page.getByRole('button', { name: 'Reset to Defaults', exact: true }).click();
  await page.getByRole('button', { name: 'No thanks', exact: true }).click();
  await page.getByRole('button', { name: 'Skip drive introduction', exact: true }).click();
  await expect(preference(page)).toHaveValue('ask');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('an invalid saved preference falls back to an explicit upload choice', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'future-mode' } });
  await ready(page);
  await openEncryptionSettings(page);
  await expect(preference(page)).toHaveValue('ask');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('a failed default save can be retried and persists only after recovery', async ({ page }) => {
  await desktopFixture(page);
  await ready(page);
  await openEncryptionSettings(page);
  await page.evaluate(() => { (window as any).__desktopTest.saveFails = true; });
  await preference(page).selectOption('encrypted');
  const retry = page.getByRole('alert').getByRole('button', { name: 'Retry', exact: true });
  await expect(retry).toBeVisible();
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores') || '{}')['settings.json']?.settings.uploadProtectionPreference)).not.toBe('encrypted');
  await page.evaluate(() => { (window as any).__desktopTest.saveFails = false; });
  await retry.click();
  await expect(retry).toHaveCount(0);
  await page.reload();
  await openEncryptionSettings(page);
  await expect(preference(page)).toHaveValue('encrypted');
});

test('a failed preference read requires an explicit choice rather than a saved automatic mode', async ({ page }) => {
  await desktopFixture(page, { settingsReadFails: true, pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'standard', strictUploadOrder: true } });
  await ready(page);
  expect((await nativeCalls(page, 'cmd_reload_missing_settings')).length).toBeGreaterThan(0);
  expect(await nativeCalls(page, 'cmd_transfer_set_limits')).toHaveLength(0);
  await page.getByRole('button', { name: 'No thanks', exact: true }).click();
  await page.getByRole('button', { name: 'Skip drive introduction', exact: true }).click();
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await chooser(page).getByRole('button', { name: /^Store Upload normally/ }).click();
  expect(await expectQueued(page)).toHaveLength(2);
  expect(await nativeCalls(page, 'cmd_transfer_set_limits')).toHaveLength(0);
  expect((await nativeCalls(page, 'plugin:store|load')).filter((call: { args: { path: string } }) => call.args.path === 'settings.json')).toHaveLength(0);
  await page.evaluate(() => { (window as any).__desktopTest.settingsReadFails = false; });
  await openSettings(page);
  await page.getByRole('alert').getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(page.getByRole('switch', { name: 'Strict upload order' })).toBeChecked();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_set_limits')).at(-1)?.args.strictUploadOrder).toBe(true);
  const saved = await page.evaluate(() => JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['settings.json'].settings);
  expect(saved).toMatchObject({ strictUploadOrder: true, uploadProtectionPreference: 'standard', crashReportingConsentSeen: true, driveTourSeen: true });
});

for (const encryptionDefaultMode of ['standard', 'vault', 'passphrase', 'vault_and_passphrase']) {
  test(`Always Encrypted preserves ${encryptionDefaultMode} preparation for every file`, async ({ page }) => {
    await desktopFixture(page, {
      pickedUploadPaths: pickerPaths, vault: { exists: true, is_unlocked: true },
      settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode, encryptionProtectMetadata: false },
    });
    await ready(page);
    await page.getByRole('button', { name: 'Upload', exact: true }).click();
    if (encryptionDefaultMode.includes('passphrase')) await enterFilePassphrase(page);
    const requests = await expectQueued(page);
    await expect(chooser(page)).toHaveCount(0);
    expect(requests).toHaveLength(2);
    const mode = encryptionDefaultMode === 'standard' ? 'vault' : encryptionDefaultMode;
    for (const request of requests) expect(request).toMatchObject({ ownerId: '101', folderId: 9, protectionMode: mode, protectMetadata: false });
    if (encryptionDefaultMode.includes('passphrase')) {
      expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(2);
      expect(requests.map((request: any) => request.promptToken)).toEqual([701, 702]);
    } else {
      expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(0);
    }
    if (encryptionDefaultMode === 'vault') {
      await page.getByRole('button', { name: 'Upload', exact: true }).click();
      for (const request of await expectQueued(page, 2)) expect(request).toMatchObject({ protectionMode: 'vault', protectMetadata: false });
      await expect(chooser(page)).toHaveCount(0);
    }
  });
}

test('a protected upload batch sends separate full-width handles without saving credentials', async ({ page }) => {
  await desktopFixture(page, {
    pickedUploadPaths: pickerPaths, promptHandles: fullWidthHandles,
    vault: { exists: true, is_unlocked: true },
    settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault_and_passphrase' },
  });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await enterFilePassphrase(page);
  const requests = await expectQueued(page);
  expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(2);
  expect(requests).toMatchObject(pickerPaths.map((path, index) => ({
    ownerId: '101', path, protectionMode: 'vault_and_passphrase', promptToken: fullWidthHandles[index],
  })));
  expect(JSON.stringify(requests)).not.toContain('fixture-file-passphrase');
  await expectNoCredentialPersistence(page, ['fixture-file-passphrase', ...fullWidthHandles]);
});

test('canceling a required file passphrase never queues an unencrypted fallback', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'passphrase' } });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await page.getByRole('dialog', { name: 'Keep your encryption credentials safe', exact: true }).getByRole('button', { name: 'Confirm', exact: true }).click();
  const secret = page.getByRole('dialog', { name: 'Encrypted with File Passphrase', exact: true });
  await secret.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(secret).toHaveCount(0);
  await expect(chooser(page)).toHaveCount(0);
  // Reopening Preferences proves the upload preparation returned after cancellation.
  await openEncryptionSettings(page);
  await expect(preference(page)).toHaveValue('encrypted');
  expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('Always Encrypted can be canceled or unlocked and requires Continue before queueing', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, vault: { exists: true, is_unlocked: false }, settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault' } });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Unlock Vault', exact: true });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('combobox')).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Continue', exact: true })).toBeDisabled();
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await dialog.getByPlaceholder('Vault passphrase (min 8 characters)').fill('wrong-passphrase');
  await dialog.getByRole('button', { name: 'Unlock Vault', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'Continue', exact: true })).toBeDisabled();
  await dialog.getByPlaceholder('Vault passphrase (min 8 characters)').fill('fixture-vault-passphrase');
  await dialog.getByRole('button', { name: 'Unlock Vault', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'Continue', exact: true })).toBeEnabled();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await dialog.getByRole('button', { name: 'Continue', exact: true }).click();
  expect(await expectQueued(page)).toEqual(expect.arrayContaining([expect.objectContaining({ protectionMode: 'vault' })]));
});

test('Always Encrypted preserves vault creation acknowledgments and explicit Continue', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'encrypted' } });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Create Vault', exact: true });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('combobox')).toHaveCount(0);
  await dialog.getByPlaceholder('Vault passphrase (min 8 characters)').fill('fixture-vault-passphrase');
  await dialog.getByPlaceholder('Confirm passphrase', { exact: true }).fill('fixture-vault-passphrase');
  const create = dialog.getByRole('button', { name: 'Create Vault', exact: true });
  await expect(create).toBeDisabled();
  await dialog.getByRole('checkbox', { name: /responsible for safeguarding/ }).check();
  await create.click();
  const proceed = page.getByRole('dialog').getByRole('button', { name: 'Continue', exact: true });
  await expect(proceed).toBeEnabled();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await proceed.click();
  expect(await expectQueued(page)).toEqual(expect.arrayContaining([expect.objectContaining({ protectionMode: 'vault' })]));
});

for (const availability of ['blocked', 'disabled', 'error', 'ready']) {
  test(`Always Encrypted fails closed when encryption is ${availability === 'ready' ? 'ready but upload-disabled' : availability} and recovers after retry`, async ({ page }) => {
    await desktopFixture(page, {
      pickedUploadPaths: pickerPaths, vault: { exists: true, is_unlocked: true },
      settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault' },
      encryptionCapabilityFails: availability === 'error',
      encryptionCapabilities: { availability: availability === 'error' ? 'ready' : availability, upload_enabled: false },
    });
    await ready(page);
    await page.getByRole('button', { name: 'Upload', exact: true }).click();
    const retry = page.getByRole('dialog').getByRole('button', { name: 'Check again', exact: true });
    await expect(retry).toBeVisible();
    await expect(chooser(page)).toHaveCount(0);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
    await page.evaluate(() => {
      const fixture = (window as any).__desktopTest;
      fixture.encryptionCapabilityFails = false;
      fixture.encryptionCapabilities.availability = 'ready';
      fixture.encryptionCapabilities.upload_enabled = true;
    });
    await retry.click();
    const proceed = page.getByRole('dialog').getByRole('button', { name: 'Continue', exact: true });
    await expect(proceed).toBeEnabled();
    await proceed.click();
    expect(await expectQueued(page)).toEqual(expect.arrayContaining([expect.objectContaining({ protectionMode: 'vault' })]));
  });
}

test('Always Encrypted waits for capability loading and requires Continue after preparation appears', async ({ page }) => {
  await desktopFixture(page, {
    pickedUploadPaths: pickerPaths, holdEncryptionCapabilities: true,
    vault: { exists: true, is_unlocked: true }, settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault' },
  });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const proceed = page.getByRole('dialog').getByRole('button', { name: 'Continue', exact: true });
  await expect(proceed).toBeDisabled();
  await expect(chooser(page)).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await page.evaluate(() => (window as any).__desktopTest.releaseEncryptionCapabilities());
  await expect(proceed).toBeEnabled();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await proceed.click();
  for (const request of await expectQueued(page)) expect(request).toMatchObject({ protectionMode: 'vault' });
});

test('the default remains changeable while encryption is unavailable', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'encrypted' }, encryptionCapabilities: { availability: 'disabled', upload_enabled: false, core_available: false } });
  await ready(page);
  await openEncryptionSettings(page);
  await preference(page).selectOption('standard');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  expect(await expectQueued(page)).toEqual(expect.arrayContaining([expect.objectContaining({ protectionMode: 'standard' })]));
});

test('pending passphrase staging retains its mode and metadata when upload defaults change', async ({ page }) => {
  await desktopFixture(page, { holdPassphraseStaging: true, pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'passphrase', encryptionProtectMetadata: false } });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await enterFilePassphrase(page);
  await expect.poll(async () => (await nativeCalls(page, 'cmd_stage_file_passphrase')).length).toBe(2);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await openEncryptionSettings(page);
  await preference(page).selectOption('standard');
  await page.getByRole('combobox', { name: 'Default Upload Protection', exact: true }).selectOption('vault');
  await page.getByRole('switch', { name: 'Protect Filenames & Metadata', exact: true }).click();
  await page.evaluate(() => (window as any).__desktopTest.releasePassphrases());
  for (const request of await expectQueued(page)) expect(request).toMatchObject({ protectionMode: 'passphrase', protectMetadata: false });
});

test('an overlapping upload request supersedes the old choice without queueing its files', async ({ page }) => {
  await desktopFixture(page, { nativeDrag: true, pickedUploadPaths: pickerPaths });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(chooser(page)).toBeVisible();
  await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-drop', { paths: ['/fixtures/Replacement.txt'], position: { x: 300, y: 300 } }));
  await expect(page.getByRole('heading', { name: 'How should we store your selection? Files: 1', exact: true })).toBeVisible();
  await chooser(page).getByRole('button', { name: /^Store Upload normally/ }).click();
  expect(await expectQueued(page)).toEqual([expect.objectContaining({ filename: 'Replacement.txt', protectionMode: 'standard' })]);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
});

test('an upload requested before preference hydration waits and uses the saved encrypted intent', async ({ page }) => {
  await desktopFixture(page, { holdSettings: true, pickedUploadPaths: pickerPaths, vault: { exists: true, is_unlocked: true }, settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault', encryptionProtectMetadata: false } });
  await page.goto('/');
  await expect.poll(async () => (await nativeCalls(page, 'plugin:store|get')).filter(call => call.args.rid === 'settings.json' && call.args.key === 'settings').length).toBeGreaterThan(0);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(chooser(page)).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await page.evaluate(() => (window as any).__desktopTest.releaseSettings());
  for (const request of await expectQueued(page)) expect(request).toMatchObject({ protectionMode: 'vault', protectMetadata: false });
  await expect(chooser(page)).toHaveCount(0);
});

test('a ready automatic encrypted upload supersedes an older request awaiting Continue', async ({ page }) => {
  await desktopFixture(page, {
    nativeDrag: true, pickedUploadPaths: pickerPaths, vault: { exists: true, is_unlocked: false },
    settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault' },
  });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Unlock Vault', exact: true });
  await dialog.getByPlaceholder('Vault passphrase (min 8 characters)').fill('fixture-vault-passphrase');
  await dialog.getByRole('button', { name: 'Unlock Vault', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'Continue', exact: true })).toBeEnabled();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-drop', { paths: ['/fixtures/Replacement.txt'], position: { x: 300, y: 300 } }));
  expect(await expectQueued(page)).toEqual([expect.objectContaining({ filename: 'Replacement.txt', protectionMode: 'vault' })]);
  await expect(dialog).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(1);
});

test('changing the default cannot downgrade protection on a queued upload retry', async ({ page }) => {
  await desktopFixture(page, {
    vault: { exists: true, is_unlocked: true },
    transfers: [{ id: 'protected-retry', direction: 'upload', kind: 'local_upload', status: 'failed', filename: 'Protected.txt', path: '/fixtures/Protected.txt', folderId: 9, protectionMode: 'vault', protectMetadata: true, error: 'Connection interrupted', progress: 0, totalBytes: 100, transferredBytes: 0, speedBytesPerSec: 0, queuePosition: 0, createdAt: 1, updatedAt: 1 }],
  });
  await ready(page);
  await openEncryptionSettings(page);
  await preference(page).selectOption('standard');
  await page.keyboard.press('Escape');
  const row = page.getByTestId('transfer-row-protected-retry');
  await row.getByRole('button', { name: /Retry this file/ }).click();
  await expect(row).toContainText('Queued');
  expect((await nativeCalls(page, 'cmd_transfer_retry')).at(-1)!.args).toMatchObject({ id: 'protected-retry', ownerId: '101' });
  expect(await page.evaluate(() => (window as any).__desktopTest.transfers.find((job: any) => job.id === 'protected-retry'))).toMatchObject({ protectionMode: 'vault', protectMetadata: true });
  await expect(chooser(page)).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('pending protected preparation cannot enqueue files after switching accounts', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, vault: { exists: true, is_unlocked: false }, settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault' } });
  await ready(page);
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Unlock Vault', exact: true });
  await expect(dialog).toBeVisible();
  await page.evaluate(() => { (window as any).__desktopTest.owner = '202'; document.dispatchEvent(new Event('visibilitychange')); });
  await expect(page.getByText('Work folder photo.jpg', { exact: true })).toBeVisible();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Upload', exact: true })).toBeEnabled();
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_unlock_vault')).toHaveLength(0);
});

test('Always Standard applies to native drops, zipped folders and URL uploads', async ({ page }) => {
  await desktopFixture(page, { nativeDrag: true, pickedUploadFolder: '/fixtures/Archive', settings: { uploadProtectionPreference: 'standard', zipFolders: true } });
  await ready(page);
  await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-drop', { paths: ['/fixtures/Dropped.txt'], position: { x: 300, y: 300 } }));
  expect((await expectQueued(page))[0]).toMatchObject({ filename: 'Dropped.txt', folderId: 9, protectionMode: 'standard' });
  await page.getByRole('button', { name: 'Upload Folder...', exact: true }).click();
  expect((await expectQueued(page, 2))[0]).toMatchObject({ filename: 'Archive.zip', folderId: 9, protectionMode: 'standard' });
  await page.getByRole('button', { name: 'Preferences', exact: true }).click();
  await page.getByRole('menu').getByRole('button', { name: 'Remote Upload', exact: true }).click();
  const remote = page.getByRole('dialog', { name: 'Remote Upload (URL)', exact: true });
  await remote.getByPlaceholder('https://example.com/file.zip').fill('https://example.invalid/Remote.zip');
  await remote.getByRole('combobox').selectOption('9');
  await remote.getByRole('button', { name: 'Start Upload', exact: true }).click();
  expect((await expectQueued(page, 3))[0]).toMatchObject({ filename: 'Remote.zip', folderId: 9, protectionMode: 'standard', url: 'https://example.invalid/Remote.zip' });
  await expect(chooser(page)).toHaveCount(0);
});

test('Always Standard skips the chooser for repeated multi-file uploads', async ({ page }) => {
  await desktopFixture(page, { pickedUploadPaths: pickerPaths, settings: { uploadProtectionPreference: 'standard' } });
  await ready(page);
  for (let count = 1; count <= 2; count++) {
    await page.getByRole('button', { name: 'Upload', exact: true }).click();
    await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(count);
    await expect(page.getByRole('dialog', { name: /How should we store/ })).toHaveCount(0);
    const requests = (await nativeCalls(page, 'cmd_transfer_enqueue_many')).at(-1)!.args.requests;
    expect(requests).toHaveLength(2);
    expect(requests).toEqual(expect.arrayContaining([
      expect.objectContaining({ filename: 'First.txt', ownerId: '101', folderId: 9, protectionMode: 'standard' }),
      expect.objectContaining({ filename: 'Second.mp4', ownerId: '101', folderId: 9, protectionMode: 'standard' }),
    ]));
  }
});

async function startWithPreviousChannel(page: Page, folder: { id: number; is_public?: boolean; username?: string }) {
  await desktopFixture(page, {
    nativeDrag: true, pickedUploadPaths: [pickerPaths[0]], pickedUploadFolder: '/fixtures/Archive',
    settings: { uploadProtectionPreference: 'standard', zipFolders: true },
  });
  await page.addInitScript(channel => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      const response = await invoke(command, args);
      return command === 'cmd_get_enriched_folders' || command === 'cmd_scan_folders'
        ? [{ ...response[0], ...channel }] : response;
    };
  }, folder);
  await ready(page);
}

async function expectDestinationBeforeUpload(page: Page) {
  const target = page.getByRole('dialog', { name: 'Upload destination' });
  await expect.poll(async () => {
    const queued = await nativeCalls(page, 'cmd_transfer_enqueue_many');
    if (queued.length) return { unexpectedFolder: queued[0].args.requests[0].folderId };
    return await target.isVisible() ? 'destination' : 'pending';
  }).toBe('destination');
  return target;
}

for (const source of ['files', 'url']) {
  test(source + ' uploads distinguish public channels, duplicate names and the real Saved Messages', async ({ page }) => {
    await desktopFixture(page, {
      pickedUploadPaths: [pickerPaths[0]], settings: { uploadProtectionPreference: 'standard' },
    });
    await page.addInitScript(() => {
      const bridge = (window as any).__TAURI_INTERNALS__;
      const invoke = bridge.invoke;
      bridge.invoke = async (command: string, args: unknown) => {
        const response = await invoke(command, args);
        if (command !== 'cmd_get_enriched_folders' && command !== 'cmd_scan_folders') return response;
        return [
          { ...response[0], id: 9, name: 'Photos', is_public: true },
          { ...response[0], id: 10, name: 'Pho\u202etos', is_public: false },
          { ...response[0], id: 11, name: 'Saved Messages', username: 'photo_channel' },
          { ...response[0], id: 12, name: 'Photos', is_public: false },
        ];
      };
    });
    await ready(page);
    if (source === 'files') {
      await page.getByRole('button', { name: 'Upload', exact: true }).click();
    } else {
      await page.getByRole('button', { name: 'Preferences', exact: true }).click();
      await page.getByRole('menu').getByRole('button', { name: 'Remote Upload', exact: true }).click();
    }
    const dialog = page.getByRole('dialog', { name: source === 'files' ? 'Upload destination' : 'Remote Upload (URL)', exact: true });
    const picker = dialog.getByRole('combobox');
    await expect(picker).toBeVisible();
    const options = await picker.locator('option').allTextContents();
    expect(new Set(options).size).toBe(options.length);
    expect(options.filter(label => label === 'Saved Messages')).toHaveLength(1);
    expect(options.join('')).not.toContain('\u202e');
    await expect(picker.locator('option[value="9"]')).toHaveText(/Public.*Photos/);
    await expect(picker.locator('option[value="11"]')).toHaveText(/Public.*Saved Messages/);
    const destination = await picker.locator('option[value="10"]').innerText();
    expect(destination).toContain('Photos');
    expect(destination).not.toContain('Public');
    await picker.selectOption({ label: destination });
    if (source === 'url') await dialog.getByPlaceholder('https://example.com/file.zip').fill('https://example.invalid/Remote.zip');
    await dialog.getByRole('button', { name: source === 'files' ? 'Continue' : 'Start Upload', exact: true }).click();
    expect(await expectQueued(page)).toMatchObject([{ folderId: 10, filename: source === 'files' ? 'First.txt' : 'Remote.zip' }]);
  });
}

test('smart views never send files to a hidden public channel without a destination choice', async ({ page }) => {
  await startWithPreviousChannel(page, { id: 9, is_public: true });
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  const target = await expectDestinationBeforeUpload(page);
  expect(await nativeCalls(page, 'plugin:dialog|open')).toHaveLength(0);
  await target.getByRole('button', { name: 'Cancel' }).click();

  await page.getByRole('group', { name: 'Photos', exact: true }).getByText('Photos', { exact: true }).click();
  await page.getByRole('button', { name: 'Commands', exact: true }).click();
  await page.getByRole('dialog', { name: 'Commands' }).getByRole('searchbox').fill('Favorites');
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'Favorites', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Upload File...', exact: true }).click();
  await expect(target.getByRole('button', { name: 'Continue' })).toBeDisabled();
  await target.getByRole('combobox').selectOption('saved');
  await target.getByRole('button', { name: 'Continue' }).click();
  expect(await expectQueued(page)).toMatchObject([{ folderId: null, filename: 'First.txt' }]);

  await page.getByRole('button', { name: 'Upload Folder...', exact: true }).click();
  await target.getByRole('combobox').selectOption('saved');
  await target.getByRole('button', { name: 'Continue' }).click();
  expect(await expectQueued(page, 2)).toMatchObject([{ folderId: null, filename: 'Archive.zip' }]);
});

for (const channel of [{ id: 9, username: 'public_photos' }, { id: 10, is_public: false }]) {
  test('a drop requires a destination when the last channel is ' + (channel.username ? 'public by username' : 'missing'), async ({ page }) => {
    await startWithPreviousChannel(page, channel);
    const drag = (type: string) => page.evaluate(event => (window as any).__desktopTest.emit(event, {
      paths: ['/fixtures/Personal.txt'], position: { x: 300, y: 300 },
    }), type);
    await drag('tauri://drag-enter');
    const overlay = page.getByRole('heading', { name: 'Upload destination' });
    await expect.soft(overlay).toBeVisible();
    await drag('tauri://drag-drop');
    const target = await expectDestinationBeforeUpload(page);
    expect(await nativeCalls(page, 'cmd_validate_dropped_paths')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
    await target.getByRole('combobox').selectOption('saved');
    await target.getByRole('button', { name: 'Continue' }).click();
    expect(await expectQueued(page)).toMatchObject([{ folderId: null, filename: 'Personal.txt' }]);
  });
}

test('a guided upload for a hidden public channel cancels the destination when the account changes', async ({ page }) => {
  await startWithPreviousChannel(page, { id: 9, is_public: true });
  await page.getByRole('button', { name: 'Help & guide', exact: true }).click();
  await page.getByRole('button', { name: 'Resume first-file guide', exact: true }).click();
  const guide = page.getByRole('dialog', { name: 'Start with your first file' });
  await guide.getByRole('button', { name: 'Upload File' }).click();
  const target = await expectDestinationBeforeUpload(page);
  await expect(guide).toHaveCount(0);
  await target.getByRole('combobox').selectOption('9');
  await page.evaluate(() => {
    (window as any).__desktopTest.owner = '202';
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(page.getByText('Work folder photo.jpg', { exact: true })).toBeVisible();
  await expect(target).toHaveCount(0);
  expect(await nativeCalls(page, 'plugin:dialog|open')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
});

test('a retried folder picker keeps the chosen destination instead of the hidden public channel', async ({ page }) => {
  await startWithPreviousChannel(page, { id: 9, is_public: true });
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let interrupted = false;
    bridge.invoke = async (command: string, args: any) => {
      if (!interrupted && command === 'plugin:dialog|open' && args.options?.directory) {
        interrupted = true;
        throw new Error('Folder picker temporarily unavailable');
      }
      return invoke(command, args);
    };
  });
  await page.getByRole('button', { name: 'Upload Folder...', exact: true }).click();
  const target = await expectDestinationBeforeUpload(page);
  await target.getByRole('combobox').selectOption('saved');
  await target.getByRole('button', { name: 'Continue' }).click();
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  expect(await expectQueued(page)).toMatchObject([{ ownerId: '101', folderId: null, filename: 'Archive.zip' }]);
});

test('Recents names the actual private folder before accepting a drop', async ({ page }) => {
  await startWithPreviousChannel(page, { id: 9, is_public: false });
  await expect(page.getByRole('heading', { name: 'Recents' })).toBeVisible();
  await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-enter', {
    paths: ['/fixtures/Personal.txt'], position: { x: 300, y: 300 },
  }));
  await expect(page.getByRole('heading', { name: 'Drop to upload to Photos', exact: true })).toBeVisible();
  await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-drop', {
    paths: ['/fixtures/Personal.txt'], position: { x: 300, y: 300 },
  }));
  expect(await expectQueued(page)).toMatchObject([{ folderId: 9, filename: 'Personal.txt' }]);
});

test('the library keeps a covered public channel upload out of the keyboard path', async ({ page, browserName }) => {
  await startWithPreviousChannel(page, { id: 9, is_public: true });
  await page.getByRole('group', { name: 'Photos', exact: true }).getByText('Photos', { exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Photos', exact: true })).toBeVisible();
  const upload = page.getByRole('button', { name: 'Upload', exact: true });
  const originalUpload = await upload.elementHandle();
  await page.getByRole('button', { name: 'Your library', exact: true }).press('Enter');
  const hub = page.getByTestId('workspace-hub');
  await expect(hub).toBeVisible();
  // macOS WebKit uses Option+Tab to include buttons in keyboard navigation.
  const tab = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
  for (let step = 0; step < 20; ++step) {
    await page.keyboard.press(tab);
    if (await hub.locator(':focus').count()) break;
    if (await upload.and(page.locator(':focus')).count()) {
      await page.keyboard.press('Enter');
      break;
    }
  }
  await expect(hub.locator(':focus')).toHaveCount(1);
  // Tab may start at different controls. The covered trigger itself must also reject focus.
  expect(await originalUpload.evaluate(button => {
    button.focus();
    return button.isConnected && document.activeElement !== button;
  })).toBe(true);
  expect(await nativeCalls(page, 'plugin:dialog|open')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  await hub.getByRole('button', { name: 'Back', exact: true }).click();
  await upload.click();
  expect(await expectQueued(page)).toMatchObject([{ folderId: 9, filename: 'First.txt' }]);
});

test('encrypted folder upload keeps the selected path out of progress and queue notices', async ({ page }) => {
  const folder = 'C:\\PrivateOwner\\SensitiveFolder';
  await desktopFixture(page, {
    nativeDrag: true, pickedUploadFolder: folder, vault: { exists: true, is_unlocked: true },
    settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault', zipFolders: true },
  });
  await ready(page);
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      const result = await invoke(command, args);
      if (command === 'cmd_zip_folder') await new Promise(resolve => { state.finishZip = resolve; });
      return result;
    };
  });
  await page.getByRole('button', { name: 'Upload Folder...', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_zip_folder')).length).toBe(1);
  const notices = page.locator('[data-sonner-toast]');
  await expect(notices.first()).toBeVisible();
  const during = await notices.allTextContents();
  await page.evaluate(() => (window as any).__desktopTest.finishZip());
  expect((await expectQueued(page))[0]).toMatchObject({ filename: 'Archive.zip', folderId: 9, protectionMode: 'vault' });
  await expect(notices.filter({ hasText: /Queued/ })).toBeVisible();
  const after = await notices.allTextContents();
  expect({ during, after }).toEqual({
    during: expect.arrayContaining([expect.stringContaining('Creating…')]),
    after: expect.arrayContaining([expect.stringContaining('Queued 1 file for upload')]),
  });
  expect([...during, ...after].join(' ')).not.toMatch(/PrivateOwner|SensitiveFolder/);
});
