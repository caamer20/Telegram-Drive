import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './e2e/desktop-413-fixture';

// Exercise the shipped picker, settings and queue. Native IPC stands in for
// Telegram. The native journeys cover the remote identity and bandwidth checks.
async function queueOne(page: Page) {
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    const count = (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length;
    await page.getByRole('button', { name: 'Upload', exact: true }).click();
    await expect.poll(async () => (await nativeCalls(page, 'cmd_transfer_enqueue_many')).length).toBe(count + 1);
    return (await nativeCalls(page, 'cmd_transfer_enqueue_many')).at(-1)!.args.requests[0];
}

test('duplicate uploads require opt-in and each standard upload captures the saved choice', async ({ page }) => {
    await desktopFixture(page, {
        pickedUploadPaths: ['/fixtures/renamed.bin'],
        settings: { uploadProtectionPreference: 'standard' },
    });
    await page.goto('/');
    await openSettings(page);
    const policy = page.getByRole('combobox', { name: 'Duplicate uploads' });
    await expect(policy).toHaveValue('off');
    for (const mode of ['skip', 'instant_copy']) {
        await policy.selectOption(mode);
        await expect.poll(() => page.evaluate(() =>
            JSON.parse(localStorage.getItem('desktop-e2e-stores')!)['settings.json'].settings.dedupMode
        )).toBe(mode);
        await page.reload();
        expect(await queueOne(page)).toMatchObject({
            ownerId: '101', folderId: 9, filename: 'renamed.bin', protectionMode: 'standard', dedupMode: mode,
        });
        await openSettings(page);
        await expect(policy).toHaveValue(mode);
    }
});

test('encrypted uploads disable duplicate detection even after opt-in', async ({ page }) => {
    await desktopFixture(page, {
        pickedUploadPaths: ['/fixtures/private.bin'],
        vault: { exists: true, is_unlocked: true },
        settings: { uploadProtectionPreference: 'encrypted', encryptionDefaultMode: 'vault', dedupMode: 'skip' },
    });
    await page.goto('/');
    expect(await queueOne(page)).toMatchObject({ ownerId: '101', protectionMode: 'vault', dedupMode: 'off' });
});

async function openCleanup(page: Page, distinct = false) {
    await page.addInitScript(distinct => {
        const file = (id: number, name: string, folder: number | null) => ({
            id, key: (folder ?? 'saved') + ':' + id, folder_id: folder, folderName: folder ? 'Other' : 'Saved Messages',
            size: 42, name, mime_type: 'application/octet-stream', tags: [], collectionIds: [], encryption_state: 'plain',
        });
        const files = [
            file(1, 'original.bin', null), file(1, 'renamed.bin', 9),
            file(2, 'possible.bin', null), file(2, 'possible.bin', 9),
            file(3, 'different.bin', null), file(3, 'different.bin', 9),
        ];
        const calls: { command: string; args: any }[] = [];
        const removals: any[] = [];
        Object.assign(window, {
            __storageCleanupTest: { files, calls },
            __TAURI_OS_PLUGIN_INTERNALS__: { os_type: 'linux', platform: 'linux', arch: 'x86_64', version: '1', family: 'unix' },
            __TAURI_INTERNALS__: {
                metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
                convertFileSrc: (path: string) => path,
                invoke: async (command: string, args: any = {}) => {
                    calls.push({ command, args });
                    if (command === 'cmd_workspace_asset' || command === 'cmd_workspace_cancel_asset') return null;
                    if (command === 'cmd_cleanup_duplicates') return distinct ? [] : [
                        { match_kind: 'exact_hash', keys: ['saved:1', '9:1'] },
                        { match_kind: 'name_and_size', keys: ['saved:2', '9:2'] },
                    ];
                    if (command === 'cmd_pending_multipart') return [];
                    if (command === 'cmd_cleanup_list') return structuredClone(removals);
                    if (command === 'cmd_cleanup_schedule') return args.keys.map((key: string) => {
                        removals.push({
                            key, id: key, status: 'pending', file: files.find(f => f.key === key),
                            requestedAt: Date.now(), deleteAfter: Date.now() + args.retentionDays * 86_400_000,
                        });
                        return { key, scheduled: true, error: null };
                    });
                    if (command === 'cmd_cleanup_restore') {
                        const item = removals.find(item => item.key === args.key);
                        item.status = 'restored';
                        return structuredClone(item);
                    }
                    throw new Error('Unexpected command ' + command);
                },
            },
        });
    }, distinct);
    await page.route('**/__cleanup_dedup**', route => route.fulfill({
        contentType: 'text/html',
        body: '<!doctype html><div id="storage-cleanup-browser-fixture"></div>' +
            '<script type="module">import Refresh from "/@react-refresh";Refresh.injectIntoGlobalHook(window);' +
            'window.$RefreshReg$=()=>{};window.$RefreshSig$=()=>(type)=>type;window.__vite_plugin_react_preamble_installed__=true;</script>' +
            '<script type="module" src="/src/components/dev/StorageCleanupBrowserFixture.tsx"></script>',
    }));
    await page.goto('/__cleanup_dedup?mode=cleanup');
    await expect(page.getByRole('heading', { name: 'Review and clean up' })).toBeVisible();
}

test('verified duplicates retain the review, recovery period and original-file restore flow', async ({ page }) => {
    await openCleanup(page);
    await expect(page.getByText('Verified match (SHA-256)', { exact: true }).first()).toBeVisible();
    await expect(page.getByText('Possible duplicates', { exact: true }).first()).toBeVisible();
    await expect(page.getByText('different.bin', { exact: true })).toHaveCount(0);
    await expect(page.getByText('renamed.bin', { exact: true })).toBeVisible();
    await expect(page.getByRole('checkbox', { name: 'Select for removal' })).toHaveCount(4);
    await expect(page.getByRole('checkbox', { checked: true })).toHaveCount(0);
    const original = page.locator('article').filter({ has: page.getByRole('button', { name: 'original.bin', exact: true }) });
    await original.getByRole('checkbox').check();
    await page.getByRole('button', { name: 'Review removal' }).click();
    const review = page.getByRole('region', { name: 'Review removal' });
    await expect(review).toContainText('Saved Messages / original.bin');
    const schedule = review.getByRole('button', { name: 'Schedule removal' });
    await expect(schedule).toBeDisabled();
    await expect(review.getByRole('combobox')).toHaveValue('7');
    await review.getByRole('combobox').selectOption('14');
    await review.getByRole('checkbox').check();
    await schedule.click();
    await expect(original.getByRole('checkbox')).toBeDisabled();
    await page.getByRole('button', { name: 'Restore to workspace' }).click();
    await expect(original.getByRole('checkbox')).toBeEnabled();
    const calls = await page.evaluate(() => (window as any).__storageCleanupTest.calls);
    expect(calls).toContainEqual({ command: 'cmd_cleanup_duplicates', args: { ownerId: '11' } });
    expect(calls.filter((c: any) => /schedule|restore|delete/.test(c.command))).toEqual([
        { command: 'cmd_cleanup_schedule', args: { ownerId: '11', keys: ['saved:1'], retentionDays: 14 } },
        { command: 'cmd_cleanup_restore', args: { ownerId: '11', key: 'saved:1' } },
    ]);
});

test('distinct content stays out of Cleanup even if names and sizes coincide', async ({ page }) => {
    await openCleanup(page, true);
    await expect(page.getByText('No matching files in your scanned library.')).toBeVisible();
    await expect(page.getByRole('checkbox')).toHaveCount(0);
});
