import { expect, test } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';
import { INITIAL_UPDATE_CHECK_DELAY_MS, UPDATE_RECHECK_INTERVAL_MS } from '../../src/services/updatePolicy';

test('an incomplete update leaves the app usable and an install failure can be retried', async ({ page }) => {
  await desktopFixture(page, { update: true });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  await openSettings(page);
  const settings = page.getByRole('dialog').filter({ has: page.getByRole('heading', { name: 'Settings', exact: true }) });
  await expect(settings.getByRole('button', { name: 'Update & Restart', exact: true })).toBeVisible({ timeout: 15_000 });
  await page.evaluate(() => { (window as any).__desktopTest.incompleteDownload = true; });
  await settings.getByRole('button', { name: 'Update & Restart', exact: true }).click();
  await expect(page.getByText(/Update verification failed: expected 4 bytes but received 2/)).toBeVisible();
  expect(await nativeCalls(page, 'plugin:updater|install')).toHaveLength(0);
  expect(await nativeCalls(page, 'plugin:process|restart')).toHaveLength(0);
  await page.evaluate(() => { (window as any).__desktopTest.incompleteDownload = false; });
  await settings.getByRole('button', { name: 'Update & Restart', exact: true }).click();
  await expect(page.getByText('Update failed: Disk unavailable', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'plugin:updater|install')).toHaveLength(1);
  expect(await nativeCalls(page, 'plugin:process|restart')).toHaveLength(0);
  await page.evaluate(() => { (window as any).__desktopTest.installFails = false; });
  await settings.getByRole('button', { name: 'Update & Restart', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'plugin:process|restart')).length).toBe(1);
  expect(await nativeCalls(page, 'plugin:updater|install')).toHaveLength(2);
});

test('a package-manager installation opens release instructions without downloading an installer', async ({ page }) => {
  await desktopFixture(page, { update: true, packageManaged: true });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText('A new version (3.9.6) is available!', { exact: true })).toBeVisible({ timeout: 15_000 });
  await page.getByRole('button', { name: 'Open', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'plugin:opener|open_url')).length).toBe(1);
  expect((await nativeCalls(page, 'plugin:opener|open_url'))[0].args.url).toBe('https://github.com/caamer20/Telegram-Drive/releases/latest');
  expect(await nativeCalls(page, 'plugin:updater|download')).toHaveLength(0);
  expect(await nativeCalls(page, 'plugin:updater|install')).toHaveLength(0);
});

test('a session left running finds a later release without being restarted', async ({ page }) => {
  await page.clock.install();
  await desktopFixture(page);
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  await page.clock.fastForward(INITIAL_UPDATE_CHECK_DELAY_MS + 1_000);
  await expect.poll(async () => (await nativeCalls(page, 'plugin:updater|check')).length).toBe(1);
  await expect(page.getByText('A new version (3.9.6) is available!', { exact: true })).toHaveCount(0);
  // A release is published while the application stays open.
  await page.evaluate(() => { (window as any).__desktopTest.update = true; });
  await page.clock.fastForward(UPDATE_RECHECK_INTERVAL_MS);
  await expect.poll(async () => (await nativeCalls(page, 'plugin:updater|check')).length).toBe(2);
  await expect(page.getByText('A new version (3.9.6) is available!', { exact: true })).toBeVisible();
});

test('automatic update checks stay off when the user disabled them', async ({ page }) => {
  await page.clock.install();
  await desktopFixture(page, { update: true, settings: { autoUpdate: false } });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  await page.clock.fastForward(UPDATE_RECHECK_INTERVAL_MS + INITIAL_UPDATE_CHECK_DELAY_MS);
  expect(await nativeCalls(page, 'plugin:updater|check')).toHaveLength(0);
  await expect(page.getByText('A new version (3.9.6) is available!', { exact: true })).toHaveCount(0);
});

for (const pending of [false, true]) {
  test('the first launch after ' + (pending ? 'an updater install' : 'a version change') + ' keeps the release notice usable and accurate', async ({ page }) => {
    const { readFileSync } = await import('node:fs');
    const { version } = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8'));
    const notes = readFileSync(new URL('../../../CHANGELOG.md', import.meta.url), 'utf8').split(/^## \[.*$/m)[1].trim();
    await page.setViewportSize({ width: 1000, height: 700 });
    await desktopFixture(page, { supporterState: 'active', nativeDrag: true });
    await page.addInitScript(({ version, notes, pending }) => {
      if (localStorage.getItem('telegram-drive.last-seen-version')) return;
      localStorage.setItem('telegram-drive.last-seen-version', '4.7.2');
      if (pending) localStorage.setItem('telegram-drive.pending-update', JSON.stringify({ toVersion: version, body: notes }));
    }, { version, notes, pending });
    await page.goto('/');
    const dialog = page.getByRole('dialog', { name: "What's new in " + version, exact: true });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('heading')).toBeInViewport({ ratio: 1 });
    const done = dialog.getByRole('button', { name: 'Continue', exact: true });
    await expect(done).toBeInViewport({ ratio: 1 });
    await expect(dialog.getByText('The signed update was verified before installation.')).toHaveCount(pending ? 1 : 0);
    if (pending) {
      const body = dialog.getByText(notes, { exact: true });
      await expect(body).toHaveText(notes);
      await body.focus();
      await page.keyboard.press('End');
      await expect.poll(() => body.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
    }
    await page.evaluate(() => (window as any).__desktopTest.emit('tauri://drag-drop', { paths: ['/fixtures/Unexpected.txt'], position: { x: 300, y: 300 } }));
    expect(await nativeCalls(page, 'cmd_validate_dropped_paths')).toHaveLength(0);
    await done.click();
    await expect(dialog).toHaveCount(0);
    await page.reload();
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    await expect(dialog).toHaveCount(0);
    expect(await page.evaluate(() => localStorage.getItem('telegram-drive.pending-update'))).toBeNull();
    expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
  });
}

test('returning to the original app after an interrupted update discards the abandoned notice', async ({ page }) => {
  await desktopFixture(page, { update: true, supporterState: 'active' });
  await page.goto('/');
  const ready = page.getByText('Holiday folder photo.jpg', { exact: true });
  await expect(ready).toBeVisible();
  await openSettings(page);
  await page.evaluate(() => { (window as any).__desktopTest.installFails = false; });
  await page.getByRole('dialog').filter({ has: page.getByRole('heading', { name: 'Settings', exact: true }) }).getByRole('button', { name: 'Update & Restart', exact: true }).click({ timeout: 15_000 });
  await expect.poll(async () => (await nativeCalls(page, 'plugin:process|restart')).length).toBe(1);
  const receipt = () => page.evaluate(() => localStorage.getItem('telegram-drive.pending-update'));
  expect(JSON.parse((await receipt())!)).toMatchObject({ toVersion: '3.9.6', body: 'Reliability update' });

  // The fixture leaves the original bundle in place despite the requested restart.
  await page.reload();
  await expect(ready).toBeVisible();
  await expect(page.getByRole('dialog', { name: /What's new/ })).toHaveCount(0);
  expect(await receipt()).toBeNull();
  expect(await nativeCalls(page, 'plugin:updater|install')).toHaveLength(0);
  expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
});

test('dismissing an update during setup keeps the theme and keyboard help usable without installing', async ({ page }) => {
  await desktopFixture(page, {
    signedOut: true, update: true, settings: { crashReportingConsentSeen: false, autoUpdate: true },
  });
  await page.goto('/');
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await button('No thanks').click();
  await expect(button('Update & Restart')).toBeVisible({ timeout: 15_000 });
  await button('Close').focus();
  await page.keyboard.press('Enter');
  await expect(button('Update & Restart')).toHaveCount(0);
  await button('Switch to Light Mode').click();
  await expect(button('Switch to Dark Mode')).toBeVisible();
  await button('How do I get my API credentials?').focus();
  await page.keyboard.press('Enter');
  await button('Close help').click();
  await expect(button('Switch to Dark Mode')).toBeVisible();
  for (const command of ['plugin:updater|download', 'plugin:updater|install', 'plugin:process|restart']) {
    expect(await nativeCalls(page, command)).toHaveLength(0);
  }
});
