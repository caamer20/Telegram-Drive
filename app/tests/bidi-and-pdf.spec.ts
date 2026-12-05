import { expect, test, type Page } from '@playwright/test';
import { realpath } from 'node:fs/promises';
import { desktopFixture, nativeCalls } from './e2e/desktop-fixture';
import { bluePagePdf } from './e2e/pdf-fixture';

// Data and native commands are supplied by the fixture. React and PDF.js
// render the actual document, titles and localized counters.
async function evidence(page: Page, name: string) {
  const directory = process.env.TD_BIDI_EVIDENCE_DIR;
  if (!directory) return;
  if (!/^\/private\/tmp\/[a-zA-Z0-9_-]+$/.test(directory) || await realpath(directory) !== directory) {
    throw new Error('Use a dedicated evidence directory under /private/tmp');
  }
  await page.screenshot({ path: `${directory}/${name}.png`, animations: 'disabled' });
}

const controls = /[\u202A-\u202E\u2066-\u2069\u200E\u200F]/;
for (const viewMode of ['grid', 'list']) {
  test(`${viewMode} strips directional controls from file and folder labels and isolates the visible text`, async ({ page }) => {
    await desktopFixture(page, { settings: { viewMode }, exerciseFolderMutations: true });
    await page.addInitScript(() => {
      sessionStorage.setItem('fixture-telegram-folders-101', JSON.stringify([
        { id: 9, name: 'Ar\u200ec\u200fh\u202ai\u202bv\u202ce\u202d\u202e\u2066\u2067\u2068\u2069' },
      ]));
    });
    await page.goto('/');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
    await page.evaluate(() => { (window as any).__desktopTest.inventoryName = 'invoice_\u202Egpj.exe'; });
    await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
    const row = page.getByRole('group', { name: /invoice_/ });
    await expect(row).toBeVisible();
    expect(await row.innerText()).not.toMatch(controls);
    await expect(row.locator('bdi[dir="auto"]', { hasText: 'invoice_gpj.exe' })).toBeVisible();
    await expect(row).toHaveAttribute('aria-label', 'invoice_gpj.exe');
    const labels = await row.locator('[title],[aria-label],[alt]').evaluateAll(nodes =>
      nodes.flatMap(node => ['title', 'aria-label', 'alt'].map(key => node.getAttribute(key))));
    expect(labels.join(' ')).not.toMatch(controls);
    const folder = page.getByRole('group', { name: 'Archive', exact: true });
    await expect(folder.locator('bdi[dir="auto"]')).toHaveText('Archive');
    await folder.press('Enter');
    await expect(page.getByRole('region', { name: 'Archive', exact: true })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Archive', exact: true }).locator('bdi')).toHaveText('Archive');
  });
}

for (const language of ['en', 'ar']) {
  test(`${language} PDF navigation is localized and isolates the title without changing the source identity`, async ({ page }) => {
    const source = 'report_\u2067مرحبا\u2069.pdf';
    const display = 'report_مرحبا.pdf';
    const rtl = language === 'ar';
    await desktopFixture(page, { settings: { viewMode: 'grid', language }, pdfBase64: bluePagePdf(3), pdfName: source });
    await page.goto('/');
    await page.getByRole('button', { name: rtl ? 'الرسائل المحفوظة' : 'Saved Messages', exact: true }).click();
    const row = page.getByRole('group', { name: /report_/ });
    await row.hover();
    await evidence(page, language + '-files');
    await row.getByRole('button', { name: rtl ? /^معاينة/ : /^Preview/ }).click();
    const viewer = page.getByRole('dialog', { name: /report_/ });
    await expect(viewer.locator('canvas').first()).toBeVisible();
    const footer = viewer.locator('.viewer-toolbar').last();
    if (rtl) {
      await expect(page.locator('html')).toHaveAttribute('dir', 'rtl');
      expect(await footer.innerText()).not.toMatch(/\b(of|pages?)\b/i);
    }
    const total = await page.evaluate(lang => new Intl.NumberFormat(lang).format(3), language);
    await expect(footer).toContainText(total);
    await expect(footer).toContainText('/');
    await expect(viewer).toHaveAttribute('aria-label', display);
    await expect(viewer.locator('h3')).toHaveAttribute('title', display);
    await expect(viewer.locator('h3 bdi[dir="auto"]')).toHaveText(display);
    await expect.poll(async () => (await nativeCalls(page, 'cmd_record_file_opened')).at(-1)?.args)
      .toMatchObject({ messageId: 77, folderId: null, fileName: source });
    await evidence(page, language + '-pdf');
    await viewer.getByRole('region').last().evaluate(page => page.scrollIntoView({ block: 'start' }));
    await expect(footer).toContainText(rtl ? `الصفحة ${total} من ${total}` : `Page ${total} of ${total}`);
  });
}
