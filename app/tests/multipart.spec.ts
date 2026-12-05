import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './e2e/desktop-fixture';

// Real dashboard and dialogs. Only the IPC boundary is simulated.
const plain = {
    ownerId: '101',
    id: 78,
    type: 'file',
    key: 'saved:78',
    folder_id: null,
    folderName: 'Saved Messages',
    tags: [],
    collectionIds: [],
    encryption_state: 'plain',
    name: 'Feature.mp4',
    mime_type: 'video/mp4',
    file_ext: 'mp4',
    is_multipart: true,
    part_count: 3,
    size: 700 * 1024,
};
const locked = {
    ...plain,
    id: 79,
    key: 'saved:79',
    name: 'Locked multipart file 79',
    mime_type: 'application/octet-stream',
    file_ext: null,
    encryption_state: 'encrypted_locked',
    size: 0,
    part_count: null,
};
const dual = {
    ...plain,
    id: 80,
    key: 'saved:80',
    name: 'Private.mp4',
    file_ext: 'mp4',
    encryption_state: 'encrypted_unlocked',
};

const vault = { ...locked, id: 81, key: 'saved:81', name: 'Locked multipart file 81' };

async function launch(page: Page, batch = false) {
    await desktopFixture(page, {
        settings: { viewMode: 'grid' },
        workspaceFiles: batch ? [locked, dual, vault] : [locked],
        encryptionReady: true,
        vaultState: 'unlocked',
    });
    await page.goto('/');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    await page.evaluate(
        (rows) => {
            const host = window as any;
            const state = host.__desktopTest;
            state.extraFiles = rows;
            const bridge = host.__TAURI_INTERNALS__;
            const original = bridge.invoke;
            let handle = 0;
            let retry = true;
            state.multipartCalls = [];
            bridge.invoke = async (command: string, args: any = {}) => {
                if (command === 'cmd_pending_multipart')
                    return retry
                        ? [
                              {
                                  action: 'move',
                                  message_id: 76,
                                  source_folder_id: null,
                                  target_folder_id: 9,
                                  target_message_id: 1011,
                              },
                          ]
                        : [];
                if (command === 'cmd_offline_packs_list')
                    return { ownerId: '101', packs: [], freeBytes: 1e9, reserveBytes: 0 };
                if (command === 'cmd_cleanup_list' || command === 'cmd_cleanup_duplicates') return [];
                if (command === 'cmd_get_file_encryption_info') {
                    state.multipartCalls.push({ command, ...args });
                    if (args.messageId === 81) return { state: 'encrypted_unlocked', protection_mode: 'vault' };
                    if (args.messageId === 80)
                        return { state: 'encrypted_unlocked', protection_mode: 'vault_and_passphrase' };
                    if (args.messageId === 79 || args.messageId === 1011)
                        return { state: 'encrypted_locked', protection_mode: 'passphrase' };
                    return { state: 'plain' };
                }
                if (command === 'cmd_stage_file_passphrase') {
                    if (args.passphrase !== 'fixture passphrase') throw Error('Wrong fixture passphrase');
                    return ++handle;
                }
                if (command === 'cmd_copy_multipart' || command === 'cmd_manage_multipart') {
                    state.multipartCalls.push({ command, ...args });
                    if (args.messageId === 76) retry = false;
                    return 430;
                }
                if (command === 'plugin:dialog|open') return '/chosen-directory';
                if (command === 'cmd_export_selected_files') {
                    state.multipartCalls.push({ command, ...args });
                    return '/chosen-directory/result';
                }
                if (command === 'cmd_verify_file_export') return [];
                return original(command, args);
            };
        },
        [plain, locked, dual],
    );
    await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
    await expect(page.getByRole('group', { name: plain.name })).toBeVisible();
}
const calls = (page: Page, command: string) =>
    page.evaluate(
        (c) => (window as any).__desktopTest.multipartCalls.filter((row: any) => row.command === c),
        command,
    );
const pin = (page: Page) => page.getByRole('dialog', { name: 'Encrypted with File Passphrase' });
async function submitSecret(page: Page) {
    await pin(page).locator('input[type=password]').fill('fixture passphrase');
    await pin(page).getByRole('button', { name: 'Confirm', exact: true }).click();
}
async function picker(page: Page, name: string) {
    await page.getByRole('group', { name, exact: true }).click({ button: 'right' });
    await page.getByRole('button', { name: 'Move to Folder', exact: true }).click();
    return page.getByRole('dialog').filter({ has: page.getByRole('button', { name: 'Photos', exact: true }) });
}

test('multipart cards show logical size and part count, withholding locked fields and raw shortcuts', async ({
    page,
}) => {
    await launch(page);
    const card = page.getByRole('group', { name: plain.name });
    await expect(card).toContainText('700 KB');
    await expect(card.getByText('3 parts', { exact: true })).toBeVisible();
    const placeholder = page.getByRole('group', { name: locked.name });
    await expect(placeholder).not.toContainText('parts');
    await expect(placeholder).not.toContainText('700 KB');
    await card.click({ button: 'right' });
    await expect(page.getByRole('button', { name: 'Move to Folder', exact: true })).toBeVisible();
    for (const label of ['Rename', 'Copy Telegram Link', 'Share Link']) {
        await expect(page.getByRole('button', { name: label, exact: true })).toHaveCount(0);
    }
});

test('dual-slot copy preserves source and passphrase move uses a fresh single-use handle', async ({ page }) => {
    await launch(page);
    const copy = await picker(page, dual.name);
    await copy.getByRole('button', { name: 'Copy on Telegram', exact: true }).click();
    await copy.getByRole('button', { name: 'Photos', exact: true }).click();
    await submitSecret(page);
    await expect
        .poll(() => calls(page, 'cmd_copy_multipart'))
        .toEqual([
            {
                command: 'cmd_copy_multipart',
                ownerId: '101',
                sourceFolderId: null,
                targetFolderId: 9,
                messageId: 80,
                promptHandle: 1,
            },
        ]);
    await expect(page.getByRole('group', { name: dual.name })).toBeVisible();
    const move = await picker(page, locked.name);
    await move.getByRole('button', { name: 'Photos', exact: true }).click();
    await submitSecret(page);
    await expect
        .poll(() => calls(page, 'cmd_manage_multipart'))
        .toEqual([
            {
                command: 'cmd_manage_multipart',
                ownerId: '101',
                sourceFolderId: null,
                targetFolderId: 9,
                messageId: 79,
                promptHandle: 2,
                action: 'move',
            },
        ]);
    expect(await nativeCalls(page, 'cmd_move_files')).toHaveLength(0);
});

test('canceling a multipart bulk delete leaves the ordinary file untouched', async ({ page }) => {
    await launch(page);
    await page.getByRole('button', { name: 'Select Holiday saved photo.jpg', exact: true }).click();
    await page.getByRole('button', { name: 'Select ' + locked.name, exact: true }).click();
    await page.getByRole('button', { name: 'Delete', exact: true }).click();
    await page.getByRole('dialog', { name: 'Delete Files' }).getByRole('button', { name: 'Delete All' }).click();
    await pin(page).getByRole('button', { name: 'Cancel' }).click();
    expect(await calls(page, 'cmd_manage_multipart')).toHaveLength(0);
    expect(await nativeCalls(page, 'cmd_delete_file')).toHaveLength(0);
    await page.getByRole('button', { name: 'Delete ' + locked.name, exact: true }).click();
    await page
        .getByRole('dialog', { name: 'Delete File', exact: true })
        .getByRole('button', { name: 'Delete', exact: true })
        .click();
    await submitSecret(page);
    await expect
        .poll(() => calls(page, 'cmd_manage_multipart'))
        .toEqual([
            expect.objectContaining({
                action: 'delete',
                messageId: 79,
                ownerId: '101',
                sourceFolderId: null,
                promptHandle: 1,
            }),
        ]);
});

test('personal copies of protected multipart files require explicit plaintext consent', async ({ page }) => {
    await launch(page);
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    const hub = page.getByTestId('workspace-hub');
    await hub.getByRole('button', { name: 'Select ' + locked.name, exact: true }).click();
    await hub.getByRole('button', { name: 'Prepare offline pack', exact: true }).click();
    const button = hub.getByRole('button', { name: /Export file copies/ }).first();
    const warning = page.getByRole('dialog', { name: 'Export file copies', exact: true });
    await button.click();
    await expect(warning).toContainText('remain readable');
    await warning.getByRole('button', { name: 'Cancel' }).click();
    expect(await calls(page, 'cmd_export_selected_files')).toHaveLength(0);
    await button.click();
    await warning.getByRole('button', { name: 'Export', exact: true }).click();
    await submitSecret(page);
    await expect
        .poll(() => calls(page, 'cmd_export_selected_files'))
        .toEqual([
            expect.objectContaining({
                ownerId: '101',
                keys: ['saved:79'],
                allowPlaintextMultipart: true,
                promptToken: 1,
            }),
        ]);
});

test('cleanup retries a recorded move after the source manifest disappeared', async ({ page }) => {
    await launch(page);
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    const hub = page.getByTestId('workspace-hub');
    await hub.getByRole('button', { name: 'Cleanup', exact: true }).click();
    const intent = hub.getByRole('article').filter({ hasText: 'TDMP1' }).filter({ hasText: '76' });
    await intent.getByRole('button', { name: 'Retry', exact: true }).click();
    await page
        .getByRole('dialog', { name: 'Retry', exact: true })
        .getByRole('button', { name: 'Retry', exact: true })
        .click();
    await submitSecret(page);
    await expect
        .poll(() => calls(page, 'cmd_manage_multipart'))
        .toEqual([
            expect.objectContaining({
                action: 'move',
                ownerId: '101',
                messageId: 76,
                sourceFolderId: null,
                targetFolderId: 9,
                promptHandle: 1,
            }),
        ]);
    expect(await calls(page, 'cmd_get_file_encryption_info')).toContainEqual(
        expect.objectContaining({ folderId: 9, messageId: 1011 }),
    );
    await expect(intent).toHaveCount(0);
});

test('locking the vault closes a protected multipart player and removes the private title', async ({ page }) => {
    await page.route('http://localhost:14201/**', (route) => route.fulfill({ status: 503, body: '' }));
    await launch(page);
    await page.getByRole('group', { name: dual.name }).hover();
    await page.getByRole('button', { name: 'Preview ' + dual.name, exact: true }).click();
    const close = page.getByRole('button', { name: 'Close media player', exact: true });
    await expect(close.first()).toBeVisible();
    await page.evaluate((placeholder) => {
        const state = (window as any).__desktopTest;
        state.extraFiles[2] = { ...placeholder, id: 80, key: 'saved:80', name: 'Locked multipart file 80' };
        state.vaultLocked = true;
        state.emit('vault-locked', 'manual');
    }, locked);
    await expect(close).toHaveCount(0);
    await expect(page.getByText(dual.name, { exact: true })).toHaveCount(0);
});

test('batch export explains passphrase limits and still accepts an unlocked vault selection', async ({ page }) => {
    await launch(page, true);
    await page.getByRole('button', { name: 'Your library', exact: true }).click();
    const hub = page.getByTestId('workspace-hub');
    const choose = (name: string) => hub.getByRole('button', { name: 'Select ' + name, exact: true }).click();
    const exportBatch = async () => {
        await hub.getByRole('button', { name: 'Prepare offline pack', exact: true }).click();
        await hub
            .getByRole('button', { name: /Export file copies/ })
            .first()
            .click();
        await page
            .getByRole('dialog', { name: 'Export file copies' })
            .getByRole('button', { name: 'Export', exact: true })
            .click();
    };
    await choose(locked.name);
    await choose(dual.name);
    await exportBatch();
    await expect(hub.getByRole('alert')).toContainText(
        'Export multipart files that need a passphrase one at a time',
    );
    expect(await calls(page, 'cmd_export_selected_files')).toHaveLength(0);
    await hub.getByRole('button', { name: 'Collections & files', exact: true }).click();
    await choose(locked.name);
    await choose(vault.name);
    await exportBatch();
    await expect
        .poll(() => calls(page, 'cmd_export_selected_files'))
        .toEqual([
            expect.objectContaining({
                ownerId: '101',
                keys: ['saved:80', 'saved:81'],
                allowPlaintextMultipart: true,
            }),
        ]);
});
