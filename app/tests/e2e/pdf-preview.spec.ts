import { expect, test } from '@playwright/test';
import { writeFile } from 'node:fs/promises';
import { desktopFixture } from './desktop-fixture';
import { bluePagePdf } from './pdf-fixture';

// The document comes from the preview command as fixture bytes; Telegram
// download and range streaming are outside this browser journey.
test('a PDF opens in the built-in viewer and its page is actually drawn', async ({ page }) => {
  await desktopFixture(page, { pdfBase64: bluePagePdf() });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  await page.getByRole('button', { name: 'Switch to Grid', exact: true }).click();
  await page.getByRole('group', { name: 'Fixture report.pdf', exact: true }).hover();
  await page.getByRole('button', { name: 'Preview Fixture report.pdf', exact: true }).click();

  const canvas = page.locator('canvas').first();
  await expect(canvas).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => canvas.evaluate((element: HTMLCanvasElement) => {
    if (!element.width || !element.height) return 'not sized';
    const pixel = element.getContext('2d')!.getImageData(Math.floor(element.width / 2), Math.floor(element.height / 2), 1, 1).data;
    return `${pixel[0]},${pixel[1]},${pixel[2]},${pixel[3]}`;
  }), { timeout: 30_000 }).toBe('0,0,255,255');
  await expect(page.getByText('Failed to load PDF document.')).toHaveCount(0);

  await page.keyboard.press('Escape');
  await expect(page.locator('canvas')).toHaveCount(0);
  await expect(page.getByRole('group', { name: 'Fixture report.pdf', exact: true })).toBeVisible();
});

test('page entry jumps to page 537, protects file navigation and rejects out-of-range pages without moving', async ({ page }) => {
  await desktopFixture(page, { pdfBase64: bluePagePdf(1000), settings: { viewMode: 'grid' } });
  await page.goto('/');
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  const card = page.getByRole('group', { name: 'Fixture report.pdf', exact: true });
  const opener = card.getByRole('button', { name: 'Preview Fixture report.pdf', exact: true });
  await card.hover();
  await opener.focus();
  await opener.press('Enter');
  const viewer = page.getByRole('dialog', { name: 'Fixture report.pdf', exact: true });
  const field = viewer.getByRole('textbox', { name: 'Go to page' });
  const first = viewer.locator('[data-page="1"]');
  const target = viewer.getByRole('region', { name: 'Page 537 of 1000', exact: true });
  await expect(first.locator('canvas[width]')).toBeVisible({ timeout: 30_000 });
  await field.fill('537');
  await field.press('ArrowLeft');
  await field.press('ArrowRight');
  await field.press('Enter');
  await expect(target).toBeFocused();
  await expect(target).toBeInViewport();
  await expect.poll(() => target.locator('canvas[width]').evaluate((canvas: HTMLCanvasElement) => {
    const rgba = canvas.getContext('2d')!.getImageData(8, 8, 1, 1).data;
    return Array.from(rgba);
  })).toEqual([0, 0, 255, 255]);
  await expect(first.locator('canvas')).toHaveCount(0);
  await expect(field).toHaveValue('537');
  const top = await target.evaluate(element => element.getBoundingClientRect().top);
  for (const value of ['0', '1001', '0.5', 'xyz']) {
    await field.fill(value);
    await field.press('Enter');
    await expect(field).toHaveAttribute('aria-invalid', 'true');
    await expect(viewer.getByRole('alert')).toContainText('Enter a page');
    expect(await target.evaluate(element => element.getBoundingClientRect().top)).toBeCloseTo(top, 0);
  }
  await field.press('Escape');
  await expect(field).toHaveValue('537');
  await expect(target).toBeFocused();
  await expect(viewer.getByRole('alert')).toHaveCount(0);
  await page.keyboard.press('=');
  await expect(viewer.getByText('140%')).toBeVisible();
  await field.fill('1000');
  await viewer.getByRole('button', { name: 'Go to page' }).click();
  await expect(viewer.locator('[data-page="1000"]')).toBeFocused();
  await expect(field).toHaveValue('1000');
  await field.fill('٥٣٧');
  await field.press('Enter');
  await expect(target).toBeFocused();
  await expect(field).toHaveValue('537');
  await field.fill('2');
  await field.press('Enter');
  await expect(viewer.locator('[data-page="2"]')).toBeFocused();
  await expect(field).toHaveValue('2');
  await page.keyboard.press('Escape');
  await expect(page.locator('canvas')).toHaveCount(0);
  await expect(opener).toBeFocused();
  await opener.press('Enter');
  await expect(first.locator('canvas[width]')).toBeVisible({ timeout: 30_000 });
  await first.focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('dialog', { name: 'Holiday saved photo.jpg', exact: true })).toBeVisible();
  await expect(viewer).toHaveCount(0);
  await expect(page.locator('canvas')).toHaveCount(0);
  await page.keyboard.press('Escape');
});

for (const pages of [80, 1000]) test(`a long PDF renders its final page and releases canvases when the viewer closes (${pages} pages)`, async ({ page }, testInfo) => {
  await desktopFixture(page, { pdfBase64: bluePagePdf(pages) });
  await page.goto('/');
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  await page.getByRole('button', { name: 'Switch to Grid', exact: true }).click();
  await page.getByRole('group', { name: 'Fixture report.pdf', exact: true }).hover();
  const started = Date.now();
  await page.getByRole('button', { name: 'Preview Fixture report.pdf', exact: true }).click();
  const viewer = page.getByRole('dialog', {name:'Fixture report.pdf',exact:true});
  const first = viewer.getByRole('region', { name: `Page 1 of ${pages}`, exact: true });
  await expect(first.locator('canvas[width]')).toBeVisible({timeout:30_000});
  const firstMs = Date.now() - started;
  const initialHeight = await first.evaluate(panel => panel.getBoundingClientRect().height);
  expect(initialHeight).toBeGreaterThan(0);
  const last = viewer.getByRole('region', { name: `Page ${pages} of ${pages}`, exact: true });
  const jumpStarted = Date.now();
  await last.scrollIntoViewIfNeeded();
  await expect.poll(() => last.locator('canvas').evaluate((canvas: HTMLCanvasElement) => {
    const context = canvas.getContext('2d');
    return context && canvas.width > 0 && context.getImageData(4, 4, 1, 1).data[2];
  }), {timeout:30_000}).toBe(255);
  const finalMs = Date.now() - jumpStarted;
  const metrics = await viewer.locator('canvas').evaluateAll((canvases: HTMLCanvasElement[]) => ({
    mountedCanvases:canvases.length,
    sizedCanvasBytes:canvases.reduce((sum,canvas) => sum + (canvas.hasAttribute('width') ? canvas.width * canvas.height * 4 : 0), 0),
  }));
  await expect(last).toBeInViewport();
  await expect(first.locator('canvas')).toHaveCount(0);
  expect(await first.evaluate(panel => panel.getBoundingClientRect().height)).toBeCloseTo(initialHeight, 0);
  expect(metrics.mountedCanvases).toBeLessThan(20);
  const output = testInfo.outputPath('long-pdf-measurement.json');
  await writeFile(output, JSON.stringify({ pages, firstMs, finalMs, ...metrics }, null, 2));
  await testInfo.attach('long-pdf-measurement', { contentType: 'application/json', path: output });
  await last.focus();
  await page.keyboard.press('Home');
  await expect(first).toBeFocused();
  await expect(first.locator('canvas[width]')).toBeVisible();
  await expect(last.locator('canvas')).toHaveCount(0);
  await page.keyboard.press('End');
  await expect(last).toBeFocused();
  await expect(last.locator('canvas[width]')).toBeInViewport();
  await page.keyboard.press('Escape');
  await expect(viewer).toHaveCount(0);
  await expect(page.locator('canvas')).toHaveCount(0);
});
