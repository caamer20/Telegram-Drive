import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';

function readablePdf(): string {
  const content = 'BT /F1 18 Tf 20 150 Td (Accessible fixture text) Tj ET\n';
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
    `<< /Length ${content.length} >>\nstream\n${content}endstream`,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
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

test('image and PDF viewers announce their contents, contain keyboard focus and return it after Escape', async ({ page }) => {
  await desktopFixture(page, { pdfBase64: readablePdf(), settings: { viewMode: 'grid' } });
  await page.goto('/');
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  for (const name of ['Holiday saved photo.jpg', 'Fixture report.pdf']) {
    const card = page.getByRole('group', { name, exact: true });
    const opener = card.getByRole('button', { name: 'Preview ' + name, exact: true });
    await card.hover();
    await opener.focus();
    await opener.press('Enter');
    const dialog = page.getByRole('dialog', { name, exact: true });
    await expect(dialog).toBeVisible({ timeout: 30_000 });
    await expect(dialog).toHaveAttribute('aria-modal', 'true');
    const inside = () => dialog.evaluate(el => el.contains(document.activeElement));
    await expect.poll(inside).toBe(true);
    if (name.endsWith('.pdf')) {
      const pdfPage = dialog.getByRole('region', { name: 'Page 1 of 1' });
      await pdfPage.focus();
      await expect(pdfPage).toContainText('Accessible fixture text', { timeout: 30_000 });
    } else {
      await expect(dialog.getByRole('img', { name })).toBeVisible();
    }
    for (const key of ['Shift+Tab', ...Array(14).fill('Tab')]) {
      await page.keyboard.press(key);
      expect(await inside()).toBe(true);
    }
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(opener).toBeFocused();
  }
});

test('an unavailable PDF stream ends loading and offers keyboard-accessible recovery', async ({ page }) => {
  await desktopFixture(page, { rejectPdfStream: true, settings: { viewMode: 'grid' } });
  await page.goto('/');
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  await page.getByRole('group', { name: 'Unavailable.pdf', exact: true }).hover();
  await page.getByRole('button', { name: 'Preview Unavailable.pdf' }).click();
  const dialog = page.getByRole('dialog', { name: 'Unavailable.pdf' });
  await expect(dialog).toBeVisible({ timeout: 30_000 });
  await expect(dialog.getByRole('alert')).toContainText('Unable to open PDF');
  await expect(dialog.getByText('Loading document…')).toHaveCount(0);
  const recovery = dialog.getByRole('button', { name: 'Open with External App' });
  await recovery.press('Enter');
  await expect.poll(async () => (await nativeCalls(page, 'cmd_open_file_externally')).length).toBe(1);
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
});

// One second of synthetic blue frames. FFmpeg color=blue:s=16x16:d=1:r=3,
// libvpx-vp9 in a faststart MP4, so no OS codecs or live Telegram are needed.
const clip = Buffer.from('AAAAHGZ0eXBpc29tAAACAGlzb21pc28ybXA0MQAAAx9tb292AAAAbG12aGQAAAAAAAAAAAAAAAAAAAPoAAAD6AABAAABAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAAACSXRyYWsAAABcdGtoZAAAAAMAAAAAAAAAAAAAAAEAAAAAAAAD6AAAAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAEAAAAAAEAAAABAAAAAAACRlZHRzAAAAHGVsc3QAAAAAAAAAAQAAA+gAAAAAAAEAAAAAAcFtZGlhAAAAIG1kaGQAAAAAAAAAAAAAAAAAADAAAAAwAFXEAAAAAAAtaGRscgAAAAAAAAAAdmlkZQAAAAAAAAAAAAAAAFZpZGVvSGFuZGxlcgAAAAFsbWluZgAAABR2bWhkAAAAAQAAAAAAAAAAAAAAJGRpbmYAAAAcZHJlZgAAAAAAAAABAAAADHVybCAAAAABAAABLHN0YmwAAACoc3RzZAAAAAAAAAABAAAAmHZwMDkAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAEAAQAEgAAABIAAAAAAAAAAEYTGF2YzYyLjI4LjEwMiBsaWJ2cHgtdnA5AAAAAAAAAAAY//8AAAAUdnBjQwEAAAAACoICAgIAAAAAAApmaWVsAQAAAAAQcGFzcAAAAAEAAAABAAAAFGJ0cnQAAAAAAAACKAAAAAAAAAAYc3R0cwAAAAAAAAABAAAAAwAAEAAAAAAUc3RzcwAAAAAAAAABAAAAAQAAABxzdHNjAAAAAAAAAAEAAAABAAAAAwAAAAEAAAAgc3RzegAAAAAAAAAAAAAAAwAAACcAAAAPAAAADwAAABRzdGNvAAAAAAAAAAEAAANLAAAAYnVkdGEAAABabWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAbWRpcmFwcGwAAAAAAAAAAAAAAAAtaWxzdAAAACWpdG9vAAAAHWRhdGEAAAABAAAAAExhdmY2Mi4xMi4xMDIAAAAIZnJlZQAAAE1tZGF0gkmDQgAA8AD2ADgkHBhKAAAwYAAAEL///BCx/////yKs///+f8AAhgBAkpwAUAAAAyAAAEJAhgBAkpwATuAAAyAAAEJA', 'base64');

async function serveClip(page: Page, streamPath = '**') {
  const requests: string[] = [];
  await page.route('http://localhost:14201/stream/' + streamPath, route => {
    const start = Number(route.request().headers().range?.match(/bytes=(\d+)-/)?.[1] ?? 0);
    requests.push(route.request().resourceType());
    return route.fulfill({status: 206, contentType: 'video/mp4', headers: {
      'Access-Control-Allow-Origin': '*', 'Access-Control-Expose-Headers': 'Content-Range',
      'Content-Range': `bytes ${start}-${clip.length - 1}/${clip.length}`,
    }, body: clip.subarray(start)});
  });
  return requests;
}

for (const multipart of [false, true]) {
  test(`${multipart ? 'direct multipart' : 'adaptive'} video recovers startup, traps focus and restores its opener`, async ({page}) => {
    await desktopFixture(page, {video: true, multipart, rejectFirstStream: true, settings: {viewMode: 'grid'}});
    const requests = await serveClip(page);
    await page.goto('/');
    await page.getByRole('button', {name:'Saved Messages', exact:true}).click();
    const name = 'Holiday saved video.mp4';
    await page.getByRole('group', {name, exact:true}).hover();
    const opener = page.getByRole('button', {name: 'Preview ' + name, exact:true});
    await opener.press('Enter');
    const dialog = page.getByRole('dialog', {name, exact:true});
    await expect(dialog.getByRole('alert')).toContainText('Failed to initialize stream');
    await expect(dialog).toHaveAttribute('aria-modal', 'true');
    await expect(dialog.getByText('Preparing stream...')).toHaveCount(0);
    await expect(dialog.getByRole('button', {name:'Close media player'})).toBeVisible();
    expect(requests).toHaveLength(0);
    await dialog.getByRole('button', {name:'Retry', exact:true}).press('Enter');
    await expect(dialog.getByRole('alert')).toHaveCount(0);
    await expect.poll(async () => (await nativeCalls(page, 'cmd_get_stream_info')).length).toBe(2);
    await expect.poll(() => dialog.locator('video').first().evaluate((v: HTMLVideoElement) => v.videoWidth)).toBe(16);
    expect(requests).toContain(multipart ? 'media' : 'fetch');
    if (multipart) expect(requests).not.toContain('fetch');
    for (const key of ['Shift+Tab', ...Array(16).fill('Tab')]) {
      await page.keyboard.press(key);
      expect(await dialog.evaluate(el => el.contains(document.activeElement))).toBe(true);
    }
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(opener).toBeFocused();
  });
}

for (const action of ['close', 'navigation', 'vault lock', 'profile switch']) {
  test(`late stream info cannot start video after ${action}`, async ({page}) => {
    await desktopFixture(page, {video:true, holdStream:true, extraPhoto:true, multipleProfiles:action === 'profile switch',
      protectedVideo:action === 'vault lock', vaultState:'unlocked', encryptionReady:true, settings:{viewMode:'grid'}});
    const streams: string[] = [];
    page.on('request', request => { if (new URL(request.url()).pathname.startsWith('/stream/')) streams.push(request.resourceType()); });
    await page.goto('/');
    await page.getByRole('button', {name:'Saved Messages', exact:true}).click();
    const name = 'Holiday saved video.mp4';
    await page.getByRole('group', {name, exact:true}).hover();
    await page.getByRole('button', {name:'Preview ' + name, exact:true}).press('Enter');
    const player = page.getByRole('dialog', {name, exact:true});
    await expect(player.getByText('Preparing stream...')).toBeVisible();
    await expect.poll(async () => (await nativeCalls(page, 'cmd_get_stream_info')).length).toBe(1);
    if (action === 'close') await player.getByRole('button', {name:'Close media player'}).click();
    if (action === 'navigation') {
      await page.keyboard.press('ArrowRight');
      await expect(page.getByRole('dialog', {name:'Holiday second photo.jpg'})).toBeVisible();
    }
    if (action === 'vault lock') await page.evaluate(() => {
      const fixture = (window as any).__desktopTest;
      fixture.vaultLocked = true;
      fixture.emit('vault-locked', 'manual');
    });
    if (action === 'profile switch') {
      await page.evaluate(() => (window as any).__desktopTest.accountControl.select(202));
      await expect(page.getByRole('button', {name:'Accounts · Bob @bob'})).toBeVisible();
      await expect(page.getByRole('group', {name:'work-b.pdf'})).toBeVisible();
    }
    await expect(player).toHaveCount(0);
    await page.evaluate(async () => {
      const fixture = (window as any).__desktopTest;
      fixture.releaseStream();
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    await expect(page.locator('video')).toHaveCount(0);
    expect(streams).toHaveLength(0);
  });
}

test('unlocking a vault in Settings restores the protected MP4 name and player in the current folder', async ({ page }) => {
  const name = 'Recovered recording.mp4';
  await desktopFixture(page, {
    encryptionReady: true, vaultState: 'locked', protectedVideoName: name, settings: { viewMode: 'grid' },
  });
  const requests = await serveClip(page, '9/42?**');
  await page.goto('/');
  await page.getByRole('group', { name: 'Photos', exact: true }).click();
  const hidden = page.getByRole('group', { name: 'Encrypted file', exact: true });
  await expect(hidden.getByRole('button', { name: 'Encrypted. Explain file protection' })).toBeVisible();
  await expect(page.getByText(name, { exact: true })).toHaveCount(0);
  expect(await nativeCalls(page, 'cmd_get_stream_info')).toHaveLength(0);
  await openSettings(page);
  await page.getByRole('button', { name: 'Encryption', exact: true }).click();
  await page.getByPlaceholder('Vault passphrase (min 8 characters)', { exact: true }).fill('fixture-matching-vault');
  await page.getByRole('button', { name: 'Unlock Vault', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Lock Vault Now', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('heading', { name: 'Photos', exact: true })).toBeVisible();
  const restored = page.getByRole('group', { name, exact: true });
  await expect(restored.getByRole('button', { name: 'Unlocked. Explain file protection' })).toBeVisible();
  await expect(hidden).toHaveCount(0);
  await restored.hover();
  await restored.getByRole('button', { name: 'Preview ' + name, exact: true }).press('Enter');
  const player = page.getByRole('dialog', { name, exact: true });
  const video = player.locator('video').first();
  await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.videoWidth)).toBe(16);
  expect(requests).toContain('fetch');
  expect((await nativeCalls(page, 'cmd_record_file_opened')).at(-1).args).toMatchObject({
    ownerId: '101', folderId: 9, messageId: 42, fileName: name, mimeType: 'video/mp4', encryptionState: 'encrypted_unlocked',
  });
  await video.evaluate(async (element: HTMLVideoElement) => {
    element.pause();
    element.currentTime = 0.5;
    await new Promise<void>(resolve => element.addEventListener('seeked', () => resolve(), { once: true }));
  });
  expect(await video.evaluate((element: HTMLVideoElement) => element.currentTime)).toBeCloseTo(0.5, 1);
  // Autoplay depends on Chromium policy. Exercise the player's keyboard control.
  await video.press('Space');
  await expect.poll(() => video.evaluate((element: HTMLVideoElement) =>
    element.played.length > 0 && element.played.end(element.played.length - 1) > 0.5)).toBe(true);
  await page.evaluate(() => {
    const fixture = (window as any).__desktopTest;
    fixture.vaultLocked = true;
    fixture.emit('vault-locked', 'auto_lock');
  });
  await expect(player).toHaveCount(0);
  await expect(hidden).toBeVisible();
  await expect(restored).toHaveCount(0);
});
