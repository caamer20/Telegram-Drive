import { expect, test } from '@playwright/test';
import { desktopFixture, openSettings } from './desktop-fixture';
import { exerciseCrashConsent } from './crash-consent-fixture';

test('signed-out crash consent traps reverse Tab on WebKitGTK and keeps reporting off after Escape', async ({ page }) => {
  await desktopFixture(page, { signedOut: true, settings: { crashReportingConsentSeen: false } });
  await page.goto('/');
  const decline = page.getByRole('button', { name: 'No thanks', exact: true });
  const allow = page.getByRole('button', { name: 'Allow crash reports', exact: true });
  await expect(decline).toBeFocused();
  // WebKitGTK 2.50.4 emits this DOM key for the physical ISO_Left_Tab key.
  // The Linux package run also exercises real Shift+Tab through the OS.
  await decline.dispatchEvent('keydown', { key: 'Unidentified', code: 'Tab', shiftKey: true });
  await expect(allow).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(decline).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(allow).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(decline).toBeHidden();
  const preferences = () => page.evaluate(() => {
    const { settings } = (window as any).__desktopTest.stores['settings.json'];
    return [settings.crashReportingConsentSeen, settings.crashReportingEnabled];
  });
  await expect.poll(preferences).toEqual([true, false]);
  await page.reload();
  await expect.poll(preferences).toEqual([true, false]);
  await expect(decline).toHaveCount(0);
});

test('Desktop crash report consent discards pending reports across withdrawal, re-enabling and restart', async ({ page }) => {
  await desktopFixture(page, { settings: { crashReportingConsentSeen: false } });
  await page.goto('/');
  await page.getByRole('button', { name: 'Allow crash reports' }).click();
  const openPrivacy = async () => {
    await openSettings(page);
    await page.getByRole('button', { name: 'Privacy', exact: true }).click();
  };
  await openPrivacy();
  const reporting = page.getByRole('switch', { name: 'Send anonymous crash reports' });
  await expect(reporting).toBeChecked();
  await reporting.click();
  await expect(reporting).not.toBeChecked();
  await page.reload();
  await exerciseCrashConsent(page, openPrivacy);
});
