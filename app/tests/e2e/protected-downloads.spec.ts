import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

// Exercise the mounted desktop app and the actual enqueue payload. Telegram, the
// encryption probe and the token issuer are controlled at the native boundary.
const dualMode = 'vault_and_passphrase';
const highHandles = ['18446744073709551537', '18446744073709551538'];
const phrase = 'synthetic-file-passphrase';
const fileName = 'Holiday folder photo.jpg';

type Access = {
  state: 'encrypted_locked' | 'encrypted_unlocked' | 'encrypted_key_missing';
  protection_mode: 'vault' | 'passphrase' | 'vault_and_passphrase';
};

async function startDownload(page: Page, bulk: boolean, access: Access = { state: 'encrypted_key_missing', protection_mode: dualMode }, replacedWithPlain = false) {
  await desktopFixture(page, {
    encryptionReady: true, vaultState: access.protection_mode === 'passphrase' ? 'none' : 'unlocked',
    // The listing still shows the selected protected file. A subsequent lookup
    // returns the fixture's plain document if the message changed in the picker.
    recoveryState: access.state, fileAccess: replacedWithPlain ? undefined : access, extraPhoto: bulk,
  });
  await page.goto('/');
  await page.getByRole('group', { name: 'Photos', exact: true }).click();
  const first = page.getByRole('group', { name: fileName, exact: true });
  await expect(first.getByRole('button', { name: /Explain file protection/ })).toBeVisible();
  expect(await nativeCalls(page, 'cmd_get_file_encryption_info')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(0);
  if (bulk) {
    await first.click();
    await page.getByRole('group', { name: 'Holiday second photo.jpg', exact: true }).click({ modifiers: ['Shift'] });
    await page.getByRole('region', { name: 'Files', exact: true }).getByRole('button', { name: 'Download', exact: true }).click();
  } else {
    await first.getByRole('button', { name: 'Actions for ' + fileName, exact: true }).click();
    await page.getByRole('button', { name: 'Download', exact: true }).click();
  }
  const confirm = page.getByRole('dialog', { name: 'Confirm download', exact: true });
  await expect(confirm).toContainText(bulk ? 'Files: 2' : 'Files: 1');
  await confirm.getByRole('button', { name: 'Download', exact: true }).click();
  const collision = page.getByRole('dialog', { name: 'When a filename already exists', exact: true });
  await expect(collision.getByRole('radio', { name: /Keep both/ })).toBeChecked();
  await collision.getByRole('button', { name: 'Continue download', exact: true }).click();
  const prompt = page.getByRole('dialog', { name: 'Encrypted with File Passphrase', exact: true });
  if (access.protection_mode === dualMode && access.state === 'encrypted_key_missing') {
    await expect(prompt).toContainText('This vault could not verify this file.');
    expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  }
  return prompt;
}

for (const bulk of [false, true]) {
  const label = bulk ? 'bulk' : 'single-file';
  test(label + ' download refuses a protected selection replaced with plaintext in the picker', async ({ page }) => {
    const prompt = await startDownload(page, bulk, { state: 'encrypted_unlocked', protection_mode: 'vault' }, true);
    await expect.poll(async () => (await nativeCalls(page, 'cmd_get_file_encryption_info')).length).toBe(bulk ? 2 : 1);
    await expect(page.getByText('File verification failed', { exact: true }).first()).toBeVisible();
    await expect(prompt).toHaveCount(0);
    for (const command of ['cmd_transfer_enqueue_many', 'cmd_download_file', 'cmd_stage_file_passphrase']) {
      expect(await nativeCalls(page, command)).toHaveLength(0);
    }
  });

  test(label + ' download uses file-passphrase fallback with a different open vault and distinct opaque handles', async ({ page }) => {
    const prompt = await startDownload(page, bulk);
    await prompt.locator('input[type=password]').fill(phrase);
    await prompt.getByRole('button', { name: 'Confirm', exact: true }).click();

    // A second prompt would prevent this batch from ever reaching the queue.
    await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
    await expect(prompt).toHaveCount(0);
    const ids = bulk ? [42, 43] : [42];
    const probes = await nativeCalls(page, 'cmd_get_file_encryption_info');
    expect(probes.map((call: any) => call.args.messageId).sort()).toEqual(ids);
    for (const probe of probes) expect(probe.args).toMatchObject({ ownerId: '101', folderId: 9 });
    const staged = await nativeCalls(page, 'cmd_stage_file_passphrase');
    expect(staged).toHaveLength(ids.length);
    expect(staged.every((call: any) => call.args.passphrase === phrase)).toBe(true);
    const requests = (await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests;
    expect(requests.map((request: any) => request.messageId).sort()).toEqual(ids);
    expect(requests.map((request: any) => request.promptToken)).toEqual(highHandles.slice(0, ids.length));
    for (const request of requests) {
      expect(request).toMatchObject({
        kind: 'download', direction: 'download', ownerId: '101', folderId: 9,
        protectionMode: dualMode, collisionPolicy: 'keep_both',
        expectedIdentity: 'receipt:90071992547409' + request.messageId + ':1024',
      });
      expect(request.savePath).toBe(bulk ? '/synthetic/Library/' + request.filename : '/synthetic/Downloads/photo.jpg');
    }
    expect(JSON.stringify(requests)).not.toContain(phrase);
    const storage = await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]));
    for (const sensitive of [phrase, ...highHandles]) expect(storage).not.toContain(sensitive);
    expect(await nativeCalls(page, 'cmd_download_file')).toHaveLength(0);
  });

  test(label + ' download cancellation declines the entire credential request without reprompt or plaintext fallback', async ({ page }) => {
    const prompt = await startDownload(page, bulk);
    await prompt.locator('input[type=password]').fill(phrase);
    await prompt.getByRole('button', { name: 'Cancel', exact: true }).click();
    if (bulk) {
      // Wait for the second file to be considered before checking for a repeated prompt.
      await expect.poll(async () => (await nativeCalls(page, 'cmd_get_file_encryption_info')).length).toBe(2);
    }
    await expect(prompt).toHaveCount(0);
    await expect(page.getByRole('group', { name: fileName, exact: true })).toBeVisible();
    for (const command of ['cmd_stage_file_passphrase', 'cmd_transfer_enqueue_many', 'cmd_download_file']) {
      expect(await nativeCalls(page, command)).toHaveLength(0);
    }
  });
}

test('vault-only files reject a different vault without asking for an unusable file passphrase', async ({ page }) => {
  const prompt = await startDownload(page, false, { state: 'encrypted_key_missing', protection_mode: 'vault' });
  await expect(page.getByText('This vault could not verify this file.', { exact: true })).toBeVisible();
  await expect(prompt).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_transfer_enqueue_many')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_download_file')).toHaveLength(0);
});

test('passphrase-only downloads work without creating or unlocking a vault', async ({ page }) => {
  const prompt = await startDownload(page, false, { state: 'encrypted_locked', protection_mode: 'passphrase' });
  await prompt.locator('input[type=password]').fill(phrase);
  await prompt.getByRole('button', { name: 'Confirm', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
  expect((await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests).toMatchObject([
    { ownerId: '101', folderId: 9, messageId: 42, protectionMode: 'passphrase', promptToken: highHandles[0] },
  ]);
  expect(await nativeCalls(page, 'cmd_create_vault')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_unlock_vault')).toHaveLength(0);
});

test('a verified dual-mode file queues with the matching vault and needs no file passphrase', async ({ page }) => {
  const prompt = await startDownload(page, false, { state: 'encrypted_unlocked', protection_mode: dualMode });
  await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(1);
  await expect(prompt).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_stage_file_passphrase')).toHaveLength(0);
  const request = (await nativeCalls(page, 'cmd_transfer_enqueue_many'))[0].args.requests[0];
  expect(request).toMatchObject({ ownerId: '101', folderId: 9, messageId: 42, protectionMode: dualMode });
  expect(request.promptToken).toBeUndefined();
});
