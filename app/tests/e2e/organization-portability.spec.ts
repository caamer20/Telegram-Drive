import { expect, test, type Page } from '@playwright/test';

async function mountOrganization(page: Page) {
    await page.addInitScript(() => {
        const snapshot = { ownerId: '1', collections: [], searches: [], scans: [], files: [] };
        const calls: { command: string; args: any }[] = [];
        const state = { imported: sessionStorage.getItem('organization-imported') === 'true' };
        Object.assign(window, {
            __workspaceTest: { galleryFiles: [] },
            __organizationCalls: calls,
            __TAURI_OS_PLUGIN_INTERNALS__: { os_type: 'macos', platform: 'macos', arch: 'aarch64', version: '15', family: 'unix' },
            __TAURI_INTERNALS__: {
                transformCallback: () => 1,
                invoke: async (command: string, args: any = {}) => {
                    calls.push({ command, args });
                    if (command === 'plugin:store|load') return 1;
                    if (command === 'plugin:store|get') return [undefined, false];
                    if (command.startsWith('plugin:store|')) return;
                    if (command === 'cmd_workspace_account') return '1';
                    if (command === 'cmd_workspace_read') return { ...snapshot, nextCursor: null, totalFiles: 0 };
                    if (command === 'plugin:dialog|save') return '/fixture/organization.tdorg';
                    if (command === 'plugin:dialog|open') return '/fixture/organization.tdorg';
                    if (command === 'cmd_organization_export') return { collections: 1, searches: 1, files: 2 };
                    if (command === 'cmd_organization_preview') {
                        if ((window as any).__organizationFailure) throw (window as any).__organizationFailure;
                        if ((window as any).__organizationPages) {
                            const recordOffset = args.recordOffset ?? 0;
                            const conflictOffset = args.conflictOffset ?? 0;
                            if (recordOffset > 0 && (window as any).__organizationPageDeferred) await new Promise<void>(resolve => { (window as any).__resolveOrganizationPage = resolve; });
                            const collections = Array.from({ length: 101 }, (_, index) => ({ id: `c${String(index).padStart(3, '0')}`, name: `Incoming ${String(index).padStart(3, '0')}`, color: 'blue', icon: 'folder', coverKey: null }));
                            const conflicts = collections.slice(0, 51).map(value => `collection:${value.id}`).slice(conflictOffset, conflictOffset + 50);
                            return { revision: (window as any).__organizationRevision ?? 'paged-revision', digest: 'paged-input', added: 0, identical: 50, unresolved: 0,
                                totalRecords: 101, totalConflicts: 51, recordOffset, conflictOffset, nextRecordOffset: recordOffset + 50 < 101 ? recordOffset + 50 : null,
                                organization: { collections: collections.slice(recordOffset, recordOffset + 50), searches: [], files: [] },
                                conflicts, conflictLabels: Object.fromEntries(conflicts.map(key => [key, { local: `Local ${key.slice(-3)}`, incoming: `Incoming ${key.slice(-3)}` }])), scalarConflicts: {}, collectionLabels: {},
                            };
                        }
                        return { revision: 'revision-1', digest: 'verified-input', added: 2, identical: 1, unresolved: 1, conflicts: ['collection:travel'], conflictLabels: { 'collection:travel': { local: 'Local Travel', incoming: '旅の写真' } }, scalarConflicts: {}, collectionLabels: { travel: '旅の写真' }, totalRecords: 5, totalConflicts: 1, recordOffset: 0, conflictOffset: 0, nextRecordOffset: null, organization: {
                            collections: [{ id: 'travel', name: '旅の写真', color: 'blue', icon: 'plane', coverKey: '7:42' }],
                            searches: [{ id: 'saved-trip', name: '旅の検索', query: 'photo', filters: { scope: 'all', type: 'image', size: 'any', date: 'any', protection: 'any' }, tags: ['旅行'], collectionId: 'travel', folderKey: null, favoritesOnly: true }],
                            files: ['7:42', '9:42', 'saved:99'].map(key => ({ key, favorite: true, pinned: true, tags: ['旅行'], collections: ['travel'] })),
                        } };
                    }
                    if (command === 'cmd_organization_imports') return state.imported ? [{ digest: 'verified-input', expiresAt: Date.now() + 86_400_000, completed: false }] : [];
                    if (command === 'cmd_organization_apply') { state.imported = true; sessionStorage.setItem('organization-imported', 'true'); return { added: 2, updated: 0, retained: 1, unresolved: 1 }; }
                    if (command === 'cmd_organization_undo_preview') return { revision: 'undo-revision', restorable: 2, conflicts: ['favorite:7:42'], completed: false };
                    if (command === 'cmd_organization_undo') { state.imported = false; sessionStorage.setItem('organization-imported', 'false'); return { restored: 2, retained: 1 }; }
                    return null;
                },
            },
        });
    });
    await page.route('**/__organization_browser**', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html><html><body><div id="workspace-browser-fixture"></div><script type="module">import RefreshRuntime from "/@react-refresh";RefreshRuntime.injectIntoGlobalHook(window);window.$RefreshReg$=()=>{};window.$RefreshSig$=()=>(type)=>type;window.__vite_plugin_react_preamble_installed__=true;</script><script type="module" src="/src/components/dev/WorkspaceBrowserFixture.tsx"></script></body></html>' }));
    await page.goto('/__organization_browser?mode=hub');
}

test('organization export verifies the file and import previews local conflict decisions before applying', async ({ page }) => {
    await mountOrganization(page);
    await page.getByRole('button', { name: 'Export organization', exact: true }).click();
    const secret = page.getByRole('dialog');
    await secret.locator('input[type=password]').nth(0).fill('synthetic-portability-passphrase');
    await secret.locator('input[type=password]').nth(1).fill('synthetic-portability-passphrase');
    await secret.getByRole('button', { name: 'Confirm', exact: true }).click();
    await expect(page.getByRole('status')).toHaveText('Organization exported and verified.');
    await page.getByRole('button', { name: 'Import organization', exact: true }).click();
    await page.getByRole('dialog').locator('input[type=password]').fill('synthetic-portability-passphrase');
    await page.getByRole('dialog').getByRole('button', { name: 'Confirm', exact: true }).click();
    const preview = page.getByRole('dialog', { name: 'Import organization' });
    await expect(preview).toContainText('New collections/searches 2');
    await expect(preview).toContainText('Unavailable files 1');
    for (const label of ['旅の写真', '旅の検索', '旅行', '7:42', '9:42', 'saved:99', 'Local Travel']) await expect(preview).toContainText(label);
    await expect(preview.getByRole('combobox')).toHaveValue('local');
    expect(await page.evaluate(() => (window as any).__organizationCalls.filter((call: any) => call.command === 'cmd_organization_apply'))).toHaveLength(0);
    await preview.getByRole('combobox').selectOption('both');
    await preview.getByRole('button', { name: 'Confirm', exact: true }).click();
    await expect(page.getByRole('status')).toHaveText('Organization restored. Added 2 · Updated 0 · Retained 1 · Unavailable 1');
    const applied = await page.evaluate(() => (window as any).__organizationCalls.find((call: any) => call.command === 'cmd_organization_apply').args);
    expect(applied).toMatchObject({ ownerId: '1', revision: 'revision-1', digest: 'verified-input', decisions: { 'collection:travel': 'both' } });
    await page.reload();
    await page.getByRole('button', { name: 'Undo latest organization import', exact: true }).click();
    const undo = page.getByRole('dialog', { name: 'Undo latest organization import' });
    await expect(undo).toContainText('Undo matching changes (2). Keep later changes (1).');
    await undo.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Undo latest organization import', exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Undo latest organization import', exact: true }).click();
    await page.getByRole('dialog', { name: 'Undo latest organization import' }).getByRole('button', { name: 'Confirm', exact: true }).click();
    await expect(page.getByRole('status')).toHaveText('Restored 2 · Kept 1');
    await expect(page.getByRole('button', { name: 'Undo latest organization import', exact: true })).toHaveCount(0);
    const undone = await page.evaluate(() => (window as any).__organizationCalls.find((call: any) => call.command === 'cmd_organization_undo').args);
    expect(undone).toEqual({ ownerId: '1', digest: 'verified-input', revision: 'undo-revision' });
});


test('organization errors distinguish authentication, reader limits and changed previews', async ({ page }) => {
    await mountOrganization(page);
    for (const [code, message] of [
        ['ORGANIZATION_AUTH_FAILED', 'The backup could not be authenticated. Check its passphrase and that the file is complete.'],
        ['ORGANIZATION_SIZE_LIMIT', 'This backup exceeds the supported size or record limits.'],
        ['ORGANIZATION_READER_REQUIRED', 'This backup needs a compatible newer reader. Update the app and open the original file again.'],
        ['ORGANIZATION_PREVIEW_CHANGED', 'Your account or organization changed. Open the backup again to review a fresh preview.'],
    ]) {
        await page.evaluate(code => { (window as any).__organizationFailure = code; }, code);
        await page.getByRole('button', { name: 'Import organization', exact: true }).click();
        await page.getByRole('dialog').locator('input[type=password]').fill('synthetic-portability-passphrase');
        await page.getByRole('dialog').getByRole('button', { name: 'Confirm', exact: true }).click();
        await expect(page.getByRole('alert')).toHaveText(message);
    }
    expect(await page.evaluate(() => (window as any).__organizationCalls.filter((call: any) => call.command === 'cmd_organization_apply'))).toHaveLength(0);
});


test('organization review pages bound controls and preserve choices while confirmation waits for a page', async ({ page }) => {
    await mountOrganization(page);
    await page.evaluate(() => { (window as any).__organizationPages = true; });
    await page.getByRole('button', { name: 'Import organization', exact: true }).click();
    await page.getByRole('dialog').locator('input[type=password]').fill('synthetic-portability-passphrase');
    await page.getByRole('dialog').getByRole('button', { name: 'Confirm', exact: true }).click();
    const preview = page.getByRole('dialog', { name: 'Import organization' });
    const graph = preview.getByRole('region', { name: 'Organization backup' });
    const conflicts = preview.getByRole('group', { name: 'Import organization' });
    await expect(graph.getByRole('listitem')).toHaveCount(50);
    await expect(conflicts.getByRole('combobox')).toHaveCount(50);
    await conflicts.getByRole('combobox').first().selectOption('backup');
    await page.evaluate(() => { (window as any).__organizationPageDeferred = true; });
    await graph.getByRole('button', { name: 'Next', exact: true }).click();
    await expect(graph.getByRole('button', { name: 'Next', exact: true })).toBeDisabled();
    await expect(preview.getByRole('button', { name: 'Loading...', exact: true })).toBeDisabled();
    await expect(conflicts.getByRole('combobox').first()).toBeDisabled();
    await page.evaluate(() => { (window as any).__organizationPageDeferred = false; (window as any).__resolveOrganizationPage(); });
    await expect(graph).toContainText('Incoming 050');
    await expect(conflicts.getByRole('combobox').first()).toHaveValue('backup');
    await conflicts.getByRole('button', { name: 'Next', exact: true }).click();
    await expect(conflicts.getByRole('combobox')).toHaveCount(1);
    await conflicts.getByRole('combobox').selectOption('both');
    await graph.getByRole('button', { name: 'Next', exact: true }).click();
    await expect(graph.getByRole('listitem')).toHaveCount(1);
    await expect(graph).toContainText('Incoming 100');
    await expect(graph.getByRole('button', { name: 'Next', exact: true })).toBeDisabled();
    await graph.getByRole('button', { name: 'Previous', exact: true }).click();
    await expect(graph.getByRole('listitem')).toHaveCount(50);
    await expect(conflicts.getByRole('combobox')).toHaveValue('both');
    await preview.getByRole('button', { name: 'Confirm', exact: true }).click();
    const applied = await page.evaluate(() => (window as any).__organizationCalls.find((call: any) => call.command === 'cmd_organization_apply').args);
    expect(applied.decisions).toEqual({ 'collection:c000': 'backup', 'collection:c050': 'both' });
});

test('organization page revision change discards the pending approval and all cross-page choices', async ({ page }) => {
    await mountOrganization(page);
    await page.evaluate(() => { (window as any).__organizationPages = true; });
    const start = async () => {
        await page.getByRole('button', { name: 'Import organization', exact: true }).click();
        await page.getByRole('dialog').locator('input[type=password]').fill('synthetic-portability-passphrase');
        await page.getByRole('dialog').getByRole('button', { name: 'Confirm', exact: true }).click();
    };
    await start();
    const preview = page.getByRole('dialog', { name: 'Import organization' });
    await preview.getByRole('combobox').first().selectOption('backup');
    await page.evaluate(() => { (window as any).__organizationRevision = 'changed-revision'; });
    await preview.getByRole('region', { name: 'Organization backup' }).getByRole('button', { name: 'Next', exact: true }).click();
    await expect(preview).toHaveCount(0);
    await expect(page.getByRole('alert')).toHaveText('Your account or organization changed. Open the backup again to review a fresh preview.');
    expect(await page.evaluate(() => (window as any).__organizationCalls.filter((call: any) => call.command === 'cmd_organization_apply'))).toHaveLength(0);
    await start();
    await expect(preview.getByRole('combobox').first()).toHaveValue('local');
    await expect(preview.getByRole('region', { name: 'Organization backup' })).toContainText('Incoming 000');
});
