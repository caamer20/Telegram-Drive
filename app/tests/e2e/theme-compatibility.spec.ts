import { expect, test } from '@playwright/test';
import { desktopFixture, openSettings } from './desktop-413-fixture';

for (const primary of ['#123', 'rgba(255,255,255,0.01)']) {
  test(`restored ${primary} accent remains readable on a dark surface`, async ({ page }) => {
    await desktopFixture(page);
    await page.addInitScript(accent => {
      localStorage.setItem('active-custom-theme-id', 'old');
      localStorage.setItem('user-themes', JSON.stringify([{
        id: 'old', name: 'Old', isDark: true, palette: {
          primary: accent, secondary: '#123456', text: '#ffffff', subtext: '#ffffff',
          border: '#abcdef', hover: '#123456', bg: '#101114', surface: '#1b1c20',
        },
      }]));
    }, primary);
    await page.goto('/');
    await openSettings(page);
    const dialog = page.getByRole('dialog', { name: 'Settings', exact: true });
    await dialog.getByRole('button', { name: 'Themes', exact: true }).click();
    await expect(dialog.locator('input[type=text]').and(
      dialog.getByRole('textbox', { name: 'Primary', exact: true }))).toHaveValue(primary);
    const done = dialog.getByRole('button', { name: 'Done', exact: true });
    await expect(done).toHaveCSS('color', 'rgb(255, 255, 255)');
    if (primary === '#123') await expect(done).toHaveCSS('background-color', 'rgb(17, 34, 51)');
  });
}
