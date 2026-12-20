import { expect, test } from '@playwright/test';
import { desktopFixture } from './desktop-fixture';

test('signed-out recovery verifies a manifest and opens the protected file flow without starting Telegram authentication', async ({ page }) => {
    await desktopFixture(page, { signedOut: true });
    await page.goto('/');
    await expect(page.getByLabel('API ID', {exact:true})).toBeVisible();
    await page.evaluate(() => {
        const host = window as any;
        const original = host.__TAURI_INTERNALS__.invoke;
        const files = ['/fixture/telegram-drive-export.json','/fixture/00004.tdenc','/fixture/recovery.txt'];
        host.__localRecoveryCalls = [];
        host.__TAURI_INTERNALS__.invoke = async (command: string,args: any) => {
            if (command === 'plugin:dialog|open') return files.shift();
            if (command === 'plugin:dialog|save') return '/fixture/restored.bin';
            if (command === 'cmd_verify_file_export') {
                host.__localRecoveryCalls.push({command,path:args.path});
                return [{file:'001-example.txt',status:'verified'},{file:'002-unavailable.txt',status:'missing'},
                    ...['changed','missing','unverified'].map((reason,index)=>({file:String(index+3),status:'skipped',reason}))];
            }
            if (command === 'cmd_open_export_item') return {kind:'text',value:'Offline reading fixture'};
            if (command === 'cmd_recover_local_file') {
                host.__localRecoveryCalls.push({command,source:args.source,destination:args.destination,
                    bundle:args.bundle,receivedTestPassphrase:args.passphrase === 'synthetic local fixture'});
                return;
            }
            if (command.startsWith('cmd_auth_')) throw new Error('Unexpected authentication during local recovery');
            return original(command,args);
        };
    });
    await page.getByRole('button', {name:'Offline files',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Offline files',exact:true});
    await dialog.getByRole('button',{name:'Verify an export manifest',exact:true}).click();
    await expect(dialog.getByText('001-example.txt')).toBeVisible();
    await expect(dialog.getByText('Missing',{exact:true})).toBeVisible();
    for (const [index, reason] of ['Changed', 'Missing', 'Could not verify'].entries()) {
        const row = dialog.getByRole('listitem').filter({ has: dialog.page().getByText(String(index + 3), { exact: true }) });
        await expect(row).toContainText('Skipped · ' + reason);
        await expect(row.getByRole('button')).toHaveCount(0);
    }
    await dialog.getByRole('button',{name:'Open 001-example.txt',exact:true}).click();
    await expect(dialog.getByText('Offline reading fixture',{exact:true})).toBeVisible();
    await dialog.getByRole('button',{name:'Choose encrypted file',exact:true}).click();
    await dialog.getByRole('button',{name:'Choose recovery bundle (optional)',exact:true}).click();
    await dialog.getByLabel('Recovery passphrase',{exact:true}).fill('synthetic local fixture');
    await dialog.getByRole('button',{name:'Recover an encrypted file',exact:true}).click();
    await expect(dialog.getByRole('status')).toHaveText('Verified');
    await expect(dialog.getByLabel('Recovery passphrase',{exact:true})).toHaveValue('');
    expect(await page.evaluate(() => (window as any).__localRecoveryCalls)).toEqual([
        {command:'cmd_verify_file_export',path:'/fixture/telegram-drive-export.json'},
        {command:'cmd_recover_local_file',source:'/fixture/00004.tdenc',destination:'/fixture/restored.bin',
          bundle:'/fixture/recovery.txt',receivedTestPassphrase:true},
    ]);
    await dialog.getByRole('button',{name:'Close',exact:true}).click();
    await expect(page.getByLabel('API ID',{exact:true})).toBeVisible();
});

test('offline recovery distinguishes credential, verification and destination errors without revealing private inputs', async ({ page }) => {
    await desktopFixture(page, { signedOut:true });
    await page.goto('/');
    await page.getByRole('button',{name:'Offline files',exact:true}).click();
    const dialog = page.getByRole('dialog',{name:'Offline files',exact:true});
    await page.evaluate(() => {
        const host = window as any;
        const original = host.__TAURI_INTERNALS__.invoke;
        const failures = ['KEY_OR_PASSPHRASE_INVALID','[AuthFailed] private-sentinel','DESTINATION_EXISTS'];
        host.__recoveries = 0;
        let cancelled = false;
        host.__TAURI_INTERNALS__.invoke = async (command: string,args:any) => {
            if (command === 'plugin:dialog|open') return '/fixture/00001.tdenc';
            if (command === 'plugin:dialog|save') {
                if (!cancelled) { cancelled = true; return null; }
                return '/fixture/new.mp4';
            }
            if (command === 'cmd_recover_local_file') {
                host.__recoveries++;
                if (args.bundle !== null || args.passphrase !== 'synthetic file phrase') throw new Error('Unexpected inputs');
                if (failures.length) throw failures.shift();
                return;
            }
            return original(command,args);
        };
    });
    await dialog.getByRole('button',{name:'Choose encrypted file'}).click();
    const pass = dialog.locator('input[type=password]');
    const submit = dialog.getByRole('button',{name:'Recover an encrypted file'});
    await pass.fill('synthetic file phrase');
    await submit.click();
    await expect(submit).toBeEnabled();
    expect(await page.evaluate(() => (window as any).__recoveries)).toBe(0);
    for (const state of ['Check the file passphrase or recovery bundle.', 'File verification failed', 'That destination already contains data. Choose a new file.', 'Verified']) {
        await pass.fill('synthetic file phrase');
        await submit.click();
        await expect(dialog.getByRole('status')).toHaveText(state);
        await expect(pass).toHaveValue('');
        await expect(dialog).not.toContainText('private-sentinel');
    }
});
