import { expect, test } from '@playwright/test';
import { desktopFixture } from './desktop-413-fixture';

test('focused toolbar controls keep Delete and file selection shortcuts out of the file list', async ({ page }) => {
  await desktopFixture(page, {});
  await page.goto('/');
  const photo = page.getByText('Holiday folder photo.jpg', { exact: true });
  await expect(photo).toBeVisible();
  await page.getByRole('group', { name: 'Photos', exact: true }).getByText('Photos', { exact: true }).click();
  await photo.click();
  const selection = page.getByText('1 file selected', { exact: true });
  await expect(selection).toBeVisible();
  const sort = page.getByRole('button', { name: 'Sort files', exact: true });
  await sort.focus();
  await sort.press('Control+f');
  await expect(sort).toBeFocused();
  await sort.press('Delete');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(sort).toBeFocused();
  await sort.press('Control+a');
  await expect(selection).toBeVisible();
  await sort.press('Backspace');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await sort.press('Enter');
  await expect(page.getByRole('group', { name: 'Sort files', exact: true })).toBeVisible();
});
