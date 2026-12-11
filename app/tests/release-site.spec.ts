import { expect, test, type Page } from '@playwright/test';
import { fileURLToPath } from 'node:url';

const site = 'http://127.0.0.1:4173/mirror/';
const documentPath = fileURLToPath(new URL('../../Docs/Telegram-Drive.html', import.meta.url));
const releases = 'https://github.com/caamer20/Telegram-Drive/releases';
const installer = releases + '/download/v9.8.7/Telegram-Drive_9.8.7_x64-setup.exe';
const manifest = {
  version: '9.8.7',
  platforms: {
    'windows-x86_64': { url: installer, signature: 'fixture' },
    'darwin-aarch64': { url: releases + '/download/v9.8.7/Updater.app.tar.gz', signature: 'fixture' },
    'linux-x86_64': { url: 'https://example.invalid/installer.AppImage', signature: 'fixture' },
    'linux-x86_64-deb': { url: releases + '/download/v1.2.3/old.deb', signature: 'fixture' },
    'linux-x86_64-rpm': { url: releases + '/download/v9.8.7/unsigned.rpm' },
  },
};

// Serve the real standalone page at a nested path. Mirror data and image
// responses are local fixtures. Nothing leaves the browser for a remote host.
async function visit(page: Page, data: unknown) {
  const errors: string[] = [];
  const remote: string[] = [];
  const updateRequests: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => {
    if (/content.security.policy|refused to (load|execute|connect)/i.test(message.text())) errors.push(message.text());
  });
  await page.route('**/*', async route => {
    const url = route.request().url();
    if (!url.startsWith(site)) {
      remote.push(url);
      return route.abort();
    }
    if (url === site) return route.fulfill({ path: documentPath, contentType: 'text/html' });
    if (url === site + 'updates/latest.json') {
      updateRequests.push(url);
      return data == null ? route.fulfill({ status: 404 }) : route.fulfill({ json: data });
    }
    return route.fulfill({ contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg"/>' });
  });
  await page.goto(site);
  return { errors, remote, updateRequests };
}

test('release site loads its same-origin mirror and offers only matching public installers', async ({ page }) => {
  const { remote, errors, updateRequests } = await visit(page, manifest);
  expect(remote).toEqual([]);
  await expect(page.locator('#releaseTag')).toContainText('9.8.7');
  expect(updateRequests).toEqual([site + 'updates/latest.json']);
  await expect(page.locator('[data-platform="windows"] a').first()).toHaveAttribute('href', installer);
  const links = await page.locator('#download a').evaluateAll(nodes => nodes.map(a => a.getAttribute('href')));
  expect(links.join(' ')).not.toMatch(/example\.invalid|Updater\.app|old\.deb|unsigned\.rpm/);
  await expect(page.locator('meta[name="referrer"]')).toHaveAttribute('content', 'no-referrer');
  await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveAttribute('content', /connect-src 'self'/);
  await expect(page.locator('body')).toContainText('Settings → Lifetime License');
  await expect(page.locator('body')).not.toContainText('bind to loopback by default');
  for (const port of ['8550', '8551']) await expect(page.locator('#faq')).toContainText('127.0.0.1:' + port);
  await expect(page.getByRole('link', { name: 'SHA256SUMS.txt' })).toHaveAttribute('href', releases + '/download/v9.8.7/SHA256SUMS.txt');
  expect(remote).toEqual([]);
  expect(errors).toEqual([]);
});

for (const unavailable of [true, false]) {
  test(`a ${unavailable ? 'missing' : 'malformed'} update manifest keeps the static download links`, async ({ page }) => {
    const { errors, remote, updateRequests } = await visit(page, unavailable ? null : { ...manifest, version: '../invalid' });
    expect(remote).toEqual([]);
    await expect(page.locator('#releaseDate')).toHaveText('GitHub release details are temporarily unavailable');
    expect(updateRequests).toEqual([site + 'updates/latest.json']);
    await expect(page.locator('#releaseTag')).toHaveText('Latest stable desktop release');
    for (const platform of ['windows', 'macos', 'linux']) {
      const fallback = page.locator(`[data-platform="${platform}"] a`);
      await expect(fallback).toHaveCount(1);
      await expect(fallback).toHaveAttribute('href', releases + '/latest');
    }
    await expect(page.locator('#checksums')).toHaveAttribute('href', releases + '/latest/download/SHA256SUMS.txt');
    await expect(page.locator('[data-platform="android"] a')).toHaveAttribute('href', releases + '/tag/Androidv4.1.3');
    await expect(page.locator('#download')).not.toContainText('Checking GitHub');
    expect(errors).toEqual([]);
  });
}

test('the hero shader pauses offscreen and on visibility changes, then resumes', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.addInitScript(() => {
    const draw = WebGLRenderingContext.prototype.drawArrays;
    (window as any).orbDraws = 0;
    WebGLRenderingContext.prototype.drawArrays = function (...args) {
      if ((this.canvas as HTMLCanvasElement).id === 'fluidOrbCanvas') (window as any).orbDraws++;
      return draw.apply(this, args);
    };
  });
  const { errors } = await visit(page, manifest);
  const draws = () => page.evaluate(() => Number((window as any).orbDraws));
  const frames = () => page.evaluate(async () => {
    for (let frame = 0; frame < 6; frame++) await new Promise(requestAnimationFrame);
  });
  const paused = async () => {
    await frames();
    const count = await draws();
    await frames();
    expect(await draws()).toBe(count);
    return count;
  };
  await expect.poll(draws, { timeout: 12000 }).toBeGreaterThan(2);
  await page.locator('#download').evaluate(node => node.scrollIntoView({ behavior: 'instant' }));
  await expect(page.locator('.hero')).not.toBeInViewport();
  const offscreen = await paused();
  await page.evaluate(() => window.scrollTo({ top: 0, behavior: 'instant' }));
  await expect.poll(draws).toBeGreaterThan(offscreen);
  // Supply the browser visibility event explicitly; headless tabs may stay visible.
  const visibility = (hidden: boolean) => page.evaluate(value => {
    Object.defineProperty(document, 'hidden', { configurable: true, value });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
  await visibility(true);
  const hidden = await paused();
  await visibility(false);
  await expect.poll(draws).toBeGreaterThan(hidden);
  expect(errors).toEqual([]);
});
