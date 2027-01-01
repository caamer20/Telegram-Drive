import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';

async function editGroup(page: Page) {
  await page.getByText('Keepsakes', {exact:true}).click();
  await page.getByRole('button', { name: 'Edit Group Name', exact:true }).click();
  return page.getByRole('button', { name: 'Delete Group', exact:true });
}

test('local group removal keeps files, survives cancellation, failure and restart and never deletes the Telegram channel', async ({ page }) => {
  await desktopFixture(page, { groupedFolder: true });
  await page.goto('/');
  const remove = await editGroup(page);
  const dialog = page.getByRole('dialog', { name: 'Remove group only' });
  const confirm = dialog.getByRole('button', { name: 'Remove group only' });
  await remove.click();
  await expect(dialog).toContainText('Keepsakes');
  await expect(dialog).toContainText('Folders and files stay in Telegram');
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_delete_group')).toHaveLength(0);
  await page.evaluate(() => { (window as any).__desktopTest.groupDeletionFails = true; });
  await remove.click();
  await confirm.click();
  await expect.poll(() => nativeCalls(page, 'cmd_delete_group')).toHaveLength(1);
  await expect(page.getByRole('textbox', { name:'Edit Group Name' })).toHaveValue('Keepsakes');
  await expect(page.getByRole('group', { name: 'Photos' })).toBeVisible();
  await page.evaluate(() => { (window as any).__desktopTest.groupDeletionFails = false; });
  await remove.click();
  await confirm.dblclick();
  await expect(page.getByText('Keepsakes', {exact:true})).toHaveCount(0);
  const calls = await nativeCalls(page, 'cmd_delete_group');
  expect(calls).toHaveLength(2);
  expect(calls[1].args).toMatchObject({ownerId:'101',groupId:7});
  expect(await nativeCalls(page, 'cmd_delete_folder')).toHaveLength(0);
  await page.reload();
  await page.getByText('Unassigned', {exact:true}).click();
  await expect(page.getByRole('group', { name: 'Photos' })).toBeVisible();
  await expect(page.getByText('Holiday folder photo.jpg', { exact:true })).toBeVisible();
  await expect(page.getByText('Keepsakes', {exact:true})).toHaveCount(0);
});

for (const kind of ['group', 'channel'] as const) {
  test('switching profiles dismisses the old ' + kind + ' removal confirmation without dispatching it', async ({ page }) => {
    await desktopFixture(page, {groupedFolder:true,multipleProfiles:true});
    await page.goto('/');
    if (kind === 'group') {
      await (await editGroup(page)).click();
    } else {
      await page.getByRole('group', {name:'Photos'}).getByRole('button', {name:'Folder settings'}).click();
      await page.getByRole('button', {name:'Delete',exact:true}).click();
    }
    await expect(page.getByRole('dialog', {name: kind === 'group' ? 'Remove group only' : 'Delete Telegram channel'})).toBeVisible();
    await page.evaluate(() => { (window as any).__desktopTest.accountControl.select(202); });
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(page.getByText('Keepsakes', {exact:true})).toHaveCount(0);
    expect(await nativeCalls(page, 'cmd_delete_group')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_delete_folder')).toHaveLength(0);
  });
}

test('deleting a folder names the remote channel, allows cancellation and sends one owner-bound deletion', async ({page}) => {
  await desktopFixture(page, {exerciseFolderMutations:true});
  await page.goto('/');
  const folder = page.getByRole('group',{name:'Photos'});
  const request = async () => {
    await folder.getByRole('button', {name:'Folder settings'}).click();
    await page.getByRole('button', {name:'Delete',exact:true}).click();
  };
  await request();
  const dialog = page.getByRole('dialog',{name:'Delete Telegram channel'});
  await expect(dialog).toContainText('Photos');
  await expect(dialog).toContainText('messages and files');
  await dialog.getByRole('button',{name:'Cancel'}).click();
  expect(await nativeCalls(page,'cmd_delete_folder')).toHaveLength(0);
  await page.evaluate(() => { (window as any).__desktopTest.folderServiceOnline = true; });
  await request();
  await dialog.getByRole('button',{name:'Delete Telegram channel'}).dblclick();
  await expect(folder).toHaveCount(0);
  const calls = await nativeCalls(page,'cmd_delete_folder');
  expect(calls).toHaveLength(1);
  expect(calls[0].args).toMatchObject({folderId:9, ownerId:'101'});
});

for (const encryptedInventory of [0, 220, 'unavailable'] as const) {
  test('vault setup explains new keys and preserves a recovery path with inventory ' + encryptedInventory, async ({page}) => {
    await desktopFixture(page, { encryptionReady:true, encryptedInventory, vaultState:'none' });
    await page.goto('/');
    await openSettings(page);
    await page.getByRole('button',{name:'Encryption',exact:true}).click();
    const dialog = page.getByRole('dialog');
    await expect(dialog).toContainText('A new vault uses a new key');
    const warning = dialog.getByText(/Encrypted files found/);
    await expect(warning).toHaveCount(encryptedInventory === 220 ? 1 : 0);
    const create = dialog.getByRole('button',{name:'Create Vault'});
    await expect(create).toBeDisabled();
    const restore = dialog.getByRole('button',{name:'Import Recovery Bundle'});
    await expect(restore).toBeVisible();
    if (encryptedInventory === 220) {
      await expect(dialog.getByRole('button',{ name:/^(Import Recovery Bundle|Create Vault)$/ }).first()).toHaveText('Import Recovery Bundle');
    }
    await restore.click();
    await expect(dialog.getByLabel('Recovery passphrase',{exact:true})).toBeVisible();
    expect(await nativeCalls(page,'cmd_create_vault')).toHaveLength(0);
    expect(await nativeCalls(page,'cmd_import_vault_recovery')).toHaveLength(0);
  });
}

test('recovery confirmation is reachable inside protected upload setup and can be cancelled safely', async ({page}) => {
  await desktopFixture(page, { encryptionReady:true, encryptedInventory:1, vaultState:'none', pickedUploadPaths:['/fixture/Old.mp4'] });
  await page.goto('/');
  await page.getByRole('button',{name:'Upload',exact:true}).click();
  const upload = page.getByRole('dialog').first();
  await upload.getByRole('button',{name:/^Store & protect/}).click();
  await expect(upload).toContainText('A new vault uses a new key');
  await upload.getByRole('button',{name:'Import Recovery Bundle'}).click();
  await upload.getByLabel('Paste recovery bundle...').fill('fixture');
  await upload.getByLabel('Recovery passphrase',{exact:true}).fill('synthetic bundle pass');
  await upload.getByLabel('New vault passphrase',{exact:true}).fill('synthetic new vault pass');
  await upload.getByLabel('Confirm passphrase',{exact:true}).fill('synthetic new vault pass');
  await upload.getByRole('button',{name:'Import',exact:true}).click();
  await page.getByRole('dialog',{name:'Import Recovery Bundle'}).getByRole('button',{name:'Cancel'}).click();
  await upload.getByRole('button',{name:'Cancel'}).click();
  expect(await nativeCalls(page,'cmd_transfer_enqueue_many')).toHaveLength(0);
  expect(await nativeCalls(page,'cmd_import_vault_recovery')).toHaveLength(0);
});

for (const [recoveryState, warning] of [
  ['encrypted_key_missing', 'This vault could not verify this file'],
  ['encrypted_metadata_invalid', 'Unreadable file metadata'],
  ['encrypted_verifying', 'Refresh the folder and retry.'],
  ['encrypted_unsupported_version', 'Needs a newer app version'],
] as const) {
  test('the file protection explanation distinguishes ' + recoveryState + ' and offers safe recovery', async ({page}) => {
    await desktopFixture(page, { encryptionReady:true, vaultState:'unlocked', recoveryState });
    await page.goto('/');
    await page.getByRole('button',{name:/Explain file protection/}).first().click();
    const dialog = page.getByRole('dialog',{name:'Why is this file protected?'});
    await expect(dialog).toContainText(warning);
    await expect(dialog).not.toContainText('its key is currently available');
    await expect(dialog).toContainText('Export file copies');
    await expect(dialog.getByRole('button',{name:'Offline files',exact:true})).toBeVisible();
    await dialog.getByRole('button',{name:'Offline files',exact:true}).click();
    const offline = page.getByRole('dialog',{name:'Offline files',exact:true});
    await expect(offline).toContainText('file passphrase');
    await page.keyboard.press('Escape');
    await expect(offline).toHaveCount(0);
    await expect(dialog).toBeVisible();
    expect(await nativeCalls(page,'cmd_logout')).toHaveLength(0);
    expect(await nativeCalls(page,'cmd_import_vault_recovery')).toHaveLength(0);
  });
}

for (const reason of ['auto_lock', 'recovery_import'] as const) {
  test('pending vault import is revoked on ' + reason + ' and cannot install stale keys', async ({ page }) => {
    await desktopFixture(page, { encryptionReady: true, vaultState: 'unlocked' });
    await page.goto('/');
    await openSettings(page);
    await page.getByRole('button', { name: 'Encryption', exact: true }).click();
    // The outgoing pane can change the scroll offset during a click.
    const encryption = page.locator('.settings-modal [data-settings-pane="encryption"]');
    await expect(encryption).toHaveCSS('opacity', '1');
    await expect(page.locator('.settings-modal [data-ui-motion][aria-hidden="true"]')).toHaveCount(0);
    await encryption.getByRole('button', { name: 'Import Recovery Bundle', exact: true }).click();
    await page.getByLabel('Paste recovery bundle...', { exact: true }).fill('fixture');
    await page.getByLabel('Recovery passphrase', { exact: true }).fill('synthetic bundle pass');
    await page.getByRole('button', { name: 'Import', exact: true }).click();
    const confirm = page.getByRole('dialog', { name: 'Import Recovery Bundle' });
    await expect(confirm).toBeVisible();
    await page.evaluate(reason => {
      const state = (window as any).__desktopTest;
      state.vaultLocked = reason === 'auto_lock';
      state.emit(state.vaultLocked ? 'vault-locked' : 'vault-unlocked', reason);
    }, reason);
    await expect(confirm).toHaveCount(0);
    await expect(page.getByLabel('Paste recovery bundle...', { exact: true })).toHaveCount(0);
    expect(await nativeCalls(page, 'cmd_import_vault_recovery')).toHaveLength(0);
  });
}

test('the access warning hands the exact encrypted file to the library export and verifies the result', async ({ page }) => {
  const recoveryState = 'encrypted_key_missing';
  await desktopFixture(page, {
    encryptionReady: true, vaultState: 'unlocked', recoveryState, multipleProfiles: true,
    workspaceFiles: [
      { id: 42, name: 'Protected file.tdenc', size: 1024, folder_id: 9, type: 'file', key: '9:42',
        folderName: 'Photos', encryption_state: recoveryState, tags: [], collectionIds: [] },
      { id: 42, name: 'Unrelated file.txt', size: 512, folder_id: null, type: 'file', key: 'saved:42',
        folderName: 'Saved Messages', encryption_state: 'plain', tags: [], collectionIds: [] },
    ],
  });
  await page.goto('/');
  await page.getByRole('group', { name: 'Private A folder' }).click();
  await page.getByRole('group', { name: 'Holiday folder photo.jpg' })
    .getByRole('button', { name: /Explain file protection/ }).click();
  await page.getByRole('dialog', { name: 'Why is this file protected?' })
    .getByRole('button', { name: 'Your library' }).click();
  const hub = page.getByTestId('workspace-hub');
  await hub.getByRole('button', { name: 'Prepare offline pack' }).click();
  await hub.getByRole('button', { name: /Export file copies/ }).click();
  await expect(hub.getByText('00001.tdenc', { exact: true })).toBeVisible();
  const exportCalls = await nativeCalls(page, 'cmd_export_selected_files');
  expect(exportCalls).toHaveLength(1);
  expect(exportCalls[0].args).toMatchObject({ ownerId: '101', keys: ['9:42'], destination: '/synthetic/Library' });
  expect(exportCalls[0].args).not.toHaveProperty('allowPlaintextMultipart');
  expect(await nativeCalls(page, 'cmd_verify_file_export')).toHaveLength(1);
});

test('a missing Telegram channel requires separate local consent without a second remote deletion', async ({ page }) => {
  await desktopFixture(page, { exerciseFolderMutations: true });
  await page.goto('/');
  const folder = page.getByRole('group', { name: 'Photos' });
  await folder.getByRole('button', { name: 'Folder settings' }).click();
  await page.getByRole('button', { name: 'Delete', exact: true }).click();
  await page.evaluate(() => {
    (window as any).__desktopTest.folderServiceOnline = true;
    sessionStorage.setItem('fixture-telegram-folders-101', '[]');
  });
  await page.getByRole('dialog', { name: 'Delete Telegram channel' })
    .getByRole('button', { name: 'Delete Telegram channel' }).click();
  const local = page.getByRole('dialog', { name: 'Remove from device' });
  await expect(local).toContainText('“Photos” was not found on Telegram. Remove its local entry?');
  await expect(folder).toBeVisible();
  await local.getByRole('button', { name: 'Remove from device' }).click();
  await expect(folder).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_delete_folder')).toHaveLength(1);
});

test('locking the vault drops a pending signed-in offline recovery and clears its secret', async ({ page }) => {
  await desktopFixture(page, { encryptionReady: true, vaultState: 'unlocked', recoveryState: 'encrypted_key_missing' });
  await page.goto('/');
  await page.getByRole('button', { name: /Explain file protection/ }).first().click();
  await page.getByRole('dialog', { name: 'Why is this file protected?' })
    .getByRole('button', { name: 'Offline files', exact: true }).click();
  const offline = page.getByRole('dialog', { name: 'Offline files' });
  await offline.getByRole('button', { name: 'Choose encrypted file' }).click();
  await offline.locator('input[type=password]').fill('synthetic private file phrase');
  await page.evaluate(() => {
    const host = window as any;
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (command: string, args: unknown) => {
      if (command === 'plugin:dialog|save') return new Promise(resolve => { host.__finishSave = resolve; });
      return original(command, args);
    };
  });
  await offline.getByRole('button', { name: 'Recover an encrypted file' }).click();
  await page.waitForFunction(() => Boolean((window as any).__finishSave));
  await page.evaluate(() => {
    const state = (window as any).__desktopTest;
    state.vaultLocked = true;
    state.emit('vault-locked', 'auto_lock');
  });
  await expect(offline).toHaveCount(0);
  await page.evaluate(() => (window as any).__finishSave('/fixture/deferred.bin'));
  expect(await nativeCalls(page, 'cmd_recover_local_file')).toHaveLength(0);
});

test('keyboard group selection and editing remain separate controls with a clear active state', async ({ page }) => {
  await desktopFixture(page, { groupedFolder: true });
  await page.goto('/');
  const group = page.getByRole('button', { name: 'Keepsakes', exact: true });
  await group.press('Enter');
  await expect(group).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('Tab');
  const edit = page.getByRole('button', { name: 'Edit Group Name', exact: true });
  await expect(edit).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(group).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(edit).toBeFocused();
  await edit.press('Enter');
  await expect(page.getByRole('textbox', { name: 'Edit Group Name' })).toBeFocused();
  await page.getByRole('button', { name: 'Delete Group', exact: true }).press('Enter');
  await page.keyboard.press('Escape');
  await expect(group).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('button', { name: 'Unassigned', exact: true }).press('Space');
  await expect(page.getByRole('group', { name: 'Photos' })).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_delete_group')).toHaveLength(0);
});

test('a late verification for a replaced vault cannot complete the new recovery drill', async ({ page }) => {
  await desktopFixture(page, { encryptionReady: true, vaultState: 'unlocked' });
  await page.goto('/');
  await openSettings(page);
  await page.getByRole('button', { name: 'Encryption', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('Recovery bundle passphrase', { exact: true }).fill('fixture-recovery');
  await dialog.getByRole('button', { name: 'Create recovery bundle', exact: true }).click();
  await dialog.getByRole('checkbox', { name: 'I saved this bundle somewhere separate from this device.' }).check();
  await dialog.getByRole('button', { name: 'Continue to restore test' }).click();
  await dialog.getByLabel('Recovery bundle to verify').fill('controlled-recovery-bundle');
  await dialog.getByLabel('Recovery verification passphrase').fill('fixture-recovery');
  await page.evaluate(() => {
    const host = window as any;
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (command: string, args: unknown) => {
      if (command === 'cmd_verify_vault_recovery') {
        return new Promise(resolve => { host.__finishCheck = () => resolve({ complete: true }); });
      }
      return original(command, args);
    };
  });
  await dialog.getByRole('button', { name: 'Verify and finish setup' }).click();
  await page.waitForFunction(() => Boolean((window as any).__finishCheck));
  await page.evaluate(() => (window as any).__desktopTest.emit('vault-unlocked', 'recovery_import'));
  const phrase = dialog.getByLabel('Recovery bundle passphrase', { exact: true });
  await expect(phrase).toHaveValue('');
  await page.evaluate(async () => {
    (window as any).__finishCheck();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  await expect(phrase).toHaveValue('');
  await expect(dialog.getByRole('heading', { name: 'Required recovery drill' })).toBeVisible();
});
