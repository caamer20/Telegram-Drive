import { expect, test } from '@playwright/test';
import { writeFile } from 'node:fs/promises';
import { desktopFixture } from './desktop-fixture';

/** A deterministic PDF of blue pages without fonts or external data. */
function bluePagePdf(pages = 1): string {
  const content = '0 0 1 rg\n0 0 300 200 re\nf\n';
  const refs = Array.from({ length: pages }, (_, index) => `${index + 3} 0 R`);
  const pageObject = `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents ${pages + 3} 0 R /Resources << >> >>`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    `<< /Type /Pages /Kids [${refs.join(' ')}] /Count ${pages} >>`,
    ...refs.map(() => pageObject),
    `<< /Length ${content.length} >>\nstream\n${content}endstream`,
  ];
  let body = '%PDF-1.4\n';
  const offsets: number[] = [];
  objects.forEach((object, index) => {
    offsets.push(body.length);
    body += `${index + 1} 0 obj\n${object}\nendobj\n`;
  });
  const xref = body.length;
  body += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) body += `${String(offset).padStart(10, '0')} 00000 n \n`;
  body += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(body, 'latin1').toString('base64');
}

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

test('a long PDF renders its final page and releases canvases when the viewer closes', async ({ page }, testInfo) => {
  const pages = 1000;
  await desktopFixture(page, { pdfBase64: bluePagePdf(pages) });
  await page.goto('/');
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  await page.getByRole('button', { name: 'Switch to Grid', exact: true }).click();
  await page.getByRole('group', { name: 'Fixture report.pdf', exact: true }).hover();
  const started = Date.now();
  await page.getByRole('button', { name: 'Preview Fixture report.pdf', exact: true }).click();
  const viewer = page.getByRole('dialog', {name:'Fixture report.pdf',exact:true});
  const first = viewer.getByRole('region', { name: 'Page 1 of 1000', exact: true });
  await expect(first.locator('canvas[width]')).toBeVisible({timeout:30_000});
  const firstMs = Date.now() - started;
  const last = viewer.getByRole('region', { name: 'Page 1000 of 1000', exact: true });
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
  const output = testInfo.outputPath('long-pdf-measurement.json');
  await writeFile(output, JSON.stringify({ pages, firstMs, finalMs, ...metrics }, null, 2));
  await testInfo.attach('long-pdf-measurement', { contentType: 'application/json', path: output });
  await page.keyboard.press('Escape');
  await expect(viewer).toHaveCount(0);
  await expect(page.locator('canvas')).toHaveCount(0);
});
