import { expect, test, type Locator, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls, openSettings } from './desktop-fixture';
import { SPONSOR_AD_INTERVAL_MS } from '../../src/services/supporterVisibility';

// The provider creative is replaced by a static loopback page, so these
// journeys cover the placement's own behaviour (frame, timing, suppression),
// not what Adsterra renders inside it.
const LOAD_TIMEOUT_MS = 12_000;
const COUNTDOWN_MS = 10_000;

// Each displayed tick schedules the next one after React commits. A single
// virtual jump can skip those commits in WebKit. Keep the same time budget.
async function finishCountdown(page: Page, banner: Locator) {
  const label = () => banner.evaluateAll(nodes => nodes[0]?.getAttribute('aria-label') ?? null);
  for (let elapsed = 0; elapsed < COUNTDOWN_MS; elapsed += 1_000) {
    const before = await label();
    await page.clock.runFor(1_000);
    if (before !== null) await expect.poll(label).not.toBe(before);
  }
  await page.clock.runFor(2_000);
}

test('a finished transfer leaves the sponsor and its lifetime license action usable', async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 700 });
  await desktopFixture(page, {
    supporterState: 'inactive',
    settings: { supporterPromptLastShownAt: Date.now() },
    transfers: [{ id: 'done', direction: 'download', kind: 'download', status: 'completed',
      filename: 'Finished.bin', messageId: 43, downloadOutcome: 'saved', progress: 100 }],
  });
  await page.goto('/');
  const center = page.getByTestId('transfer-center');
  const banner = page.getByRole('complementary', { name: /Sponsored advertisement/ });
  await expect(center.getByTestId('transfer-row-done')).toBeVisible();
  await expect(banner.locator('iframe')).toBeVisible();
  const purchase = { name: 'Get lifetime ad-free · $5', exact: true };
  const offer = banner.getByRole('button', purchase);
  await offer.click({ trial: true, timeout: 3_000 });
  await center.getByRole('button', { name: 'Close Transfers' }).click();
  await offer.click({ trial: true, timeout: 3_000 });
  await center.getByRole('button', { name: 'Open Transfers' }).click();
  await offer.click({ timeout: 3_000 });
  await expect(page.locator('#desktop-supporter-section').getByRole('button', purchase)).toBeDisabled();
  expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
});

test('the sponsor leaves search filters and thumbnail controls operable in a small window', async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 700 });
  await desktopFixture(page, {
    supporterState: 'inactive', settings: { viewMode: 'grid', supporterPromptLastShownAt: Date.now() },
  });
  await page.goto('/');
  const banner = page.getByRole('complementary', { name: /Sponsored advertisement/ });
  await expect(banner.locator('iframe')).toBeVisible();
  await page.getByRole('button', { name: 'Search filters', exact: true }).click();
  const panel = page.getByRole('dialog', { name: 'Search filters' });
  for (const select of await panel.getByRole('combobox').all()) {
    await select.click({ trial: true, timeout: 3000 });
  }
  await panel.getByRole('button', { name: 'Reset filters' }).click({ timeout: 3000 });
  await page.getByRole('button', { name: 'Sort files', exact: true }).click();
  await page.getByRole('button', { name: 'Larger thumbnails' }).click({ timeout: 3000 });
  await banner.getByRole('button', { name: 'Get lifetime ad-free · $5' }).click({ trial: true, timeout: 3000 });
});

test('the sponsor card is sandboxed on loopback, closes by itself and returns only after the interval', async ({ page }) => {
  await page.clock.install();
  await desktopFixture(page, { supporterState: 'inactive', settings: { supporterPromptLastShownAt: Date.now() } });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });

  const banner = page.getByRole('complementary', { name: /Sponsored advertisement/ });
  await expect(banner).toBeVisible();
  const frame = banner.locator('iframe');
  await expect(frame).toHaveAttribute('sandbox', 'allow-scripts allow-same-origin');
  await expect(frame).toHaveAttribute('src', /^http:\/\/localhost:14201\/ad-banner\?cycle=\d+$/);

  // No creative reports in, so the fallback card takes over and the
  // ten-second countdown then closes the placement without interaction.
  await page.clock.runFor(LOAD_TIMEOUT_MS + 500);
  await expect(banner).toContainText('Closes in');
  await finishCountdown(page, banner);
  await expect(banner).toHaveCount(0);

  await page.clock.fastForward(SPONSOR_AD_INTERVAL_MS - 60_000);
  await expect(banner).toHaveCount(0);
  await page.clock.fastForward(60_000);
  await expect(banner).toBeVisible();
});

test('the sponsor frame follows the loopback port the media server really bound', async ({ page }) => {
  await desktopFixture(page, { supporterState: 'inactive', streamingPort: 15999, settings: { supporterPromptLastShownAt: Date.now() } });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  const frame = page.getByRole('complementary', { name: /Sponsored advertisement/ }).locator('iframe');
  await expect(frame).toHaveAttribute('src', /^http:\/\/localhost:15999\/ad-banner\?cycle=\d+$/);
  await expect(frame).toHaveAttribute('sandbox', 'allow-scripts allow-same-origin');
});

test('a blocked sponsor provider fails into a labeled fallback without using the media origin', async ({ page }) => {
  await page.clock.install();
  await desktopFixture(page, { supporterState: 'inactive', streamingPort: 15998, sponsorPort: 15997, settings: { supporterPromptLastShownAt: Date.now() } });
  const sponsorRequests: string[] = [];
  page.on('request', request => { if (request.url().includes('/ad-banner')) sponsorRequests.push(request.url()); });
  await page.route('http://localhost:15997/**', route => route.abort());
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
  const banner = page.getByRole('complementary', { name: /Sponsored advertisement/ });
  await expect(banner.locator('iframe')).toHaveAttribute('src', /^http:\/\/localhost:15997\/ad-banner/);
  await page.clock.runFor(LOAD_TIMEOUT_MS + 500);
  await expect(banner.getByRole('button', { name: /browser/i })).toBeVisible();
  expect(sponsorRequests.every(url => url.startsWith('http://localhost:15997/'))).toBe(true);
});

for (const sponsorPort of [undefined,15997]) for (const supporterState of ['active', 'needs_refresh'] as const) {
  test(`a ${supporterState} supporter gets no sponsor frame on ${sponsorPort ? "separate" : "default"} origin, including after the return interval`, async ({ page }) => {
    await page.clock.install();
    await desktopFixture(page, { supporterState, sponsorPort });
    await page.goto('/');
    await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible({ timeout: 30_000 });
    const banner = page.getByRole('complementary', { name: /Sponsored advertisement/ });
    await expect(banner).toHaveCount(0);
    await page.clock.fastForward(SPONSOR_AD_INTERVAL_MS + 60_000);
    await expect(banner).toHaveCount(0);
    await expect(page.locator('iframe[src*="/ad-banner"]')).toHaveCount(0);
  });
}

test('the selected separate sponsor origin remains sandboxed and its fallback opens the existing sponsor destination', async ({ page }) => {
  await page.clock.install();
  await desktopFixture(page, {supporterState:'inactive',streamingPort:15998,sponsorPort:15997,settings:{supporterPromptLastShownAt:Date.now()}});
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg',{exact:true})).toBeVisible({timeout:30_000});
  const banner=page.getByRole('complementary',{name:/Sponsored advertisement/});
  const frame=banner.locator('iframe');
  await expect(frame).toHaveAttribute('src',/^http:\/\/localhost:15997\/ad-banner\?cycle=\d+$/);
  await expect(frame).toHaveAttribute('sandbox','allow-scripts allow-same-origin');
  await page.clock.runFor(LOAD_TIMEOUT_MS+500);
  await banner.getByRole('button',{name:/browser/i}).click();
  const calls=await page.evaluate(()=>(window as any).__desktopTest.calls);
  expect(calls.some((call:any)=>call.command==='plugin:shell|open' && call.args.path?.includes('psid=desktop_banner_fallback'))).toBeTruthy();
  await finishCountdown(page, banner);
  await expect(banner).toHaveCount(0);
});

test('sponsor loading and countdown use the selected language',async ({page})=>{
  await page.clock.install();
  await desktopFixture(page,{supporterState:'inactive',settings:{language:'es',supporterPromptLastShownAt:Date.now()}});
  await page.goto('/');
  const banner=page.getByRole('complementary',{name:/Sponsored advertisement|Anuncio patrocinado/});
  await expect(banner).toBeVisible({timeout:30_000});
  await expect(banner).not.toContainText('Loading…');
  await page.clock.runFor(LOAD_TIMEOUT_MS+500);
  await expect(banner).toContainText('Se cierra en');
  await expect(banner).toHaveAttribute('aria-label',/Anuncio patrocinado/);
});

test('a returning sponsor cycle waits for fresh health before requesting any old origin',async ({page})=>{
  await page.clock.install();
  await desktopFixture(page,{supporterState:'inactive',sponsorPort:15997,settings:{supporterPromptLastShownAt:Date.now()}});
  await page.route('http://localhost:15996/**',route=>route.fulfill({contentType:'text/html',body:'<!doctype html><p>Recovered sponsor fixture</p>'}));
  const requests:string[]=[];
  page.on('request',request=>{if(request.url().includes('/ad-banner'))requests.push(request.url());});
  await page.goto('/');
  const banner=page.getByRole('complementary',{name:/Sponsored advertisement/});
  await expect(banner.locator('iframe')).toHaveAttribute('src',/15997/);
  await page.clock.runFor(LOAD_TIMEOUT_MS + 1_000);
  await expect(banner).toContainText('Closes in');
  await finishCountdown(page, banner);
  await expect(banner).toHaveCount(0);
  requests.length=0;
  await page.evaluate(()=>{(window as any).__desktopTest.holdStartupHealth=true;});
  await page.clock.fastForward(SPONSOR_AD_INTERVAL_MS+1000);
  await expect(banner).toBeVisible();
  await expect(banner.locator('iframe')).toHaveCount(0);
  expect(requests,'no old-port request is permitted while current health is pending').toEqual([]);
  await page.evaluate(()=>{const state=(window as any).__desktopTest;state.sponsorPort=15996;state.releaseStartupHealth();});
  await expect(banner.locator('iframe')).toHaveAttribute('src',/15996/);
});


test('a pending sponsor-origin lookup cannot postpone the visible fallback deadline', async ({page}) => {
  await page.clock.install();
  await desktopFixture(page, {supporterState: 'inactive', settings: {supporterPromptLastShownAt: Date.now()}});
  await page.goto('/');
  const banner = page.getByRole('complementary', {name: /Sponsored advertisement/});
  await expect(banner.locator('iframe')).toBeVisible();
  await page.clock.runFor(LOAD_TIMEOUT_MS + 1_000);
  await expect(banner).toContainText('Closes in');
  await finishCountdown(page, banner);
  await expect(banner).toHaveCount(0);
  await page.evaluate(() => { (window as any).__desktopTest.holdStartupHealth = true; });
  await page.clock.fastForward(SPONSOR_AD_INTERVAL_MS + 1_000);
  await expect(banner).toBeVisible();
  await expect(banner.locator('iframe')).toHaveCount(0);
  await page.clock.runFor(LOAD_TIMEOUT_MS + 500);
  await expect(banner).toContainText('Closes in');
  await expect(banner.getByRole('button', {name: /browser/i})).toBeVisible();
  await finishCountdown(page, banner);
  await expect(banner).toHaveCount(0);
});

for (const [language, expected] of [['en', 'Sponsored — View offer'], ['es', 'Patrocinado — Ver oferta'], ['bn-BD', 'স্পন্সর — অফার দেখুন']] as const) {
  test(`TV sponsor button preserves its short offer meaning in ${language}`, async ({page}) => {
    await desktopFixture(page, {platform: 'android', isTelevision: true, supporterState: 'inactive', settings: {language}});
    await page.goto('/?a11y-fixture=sponsor-mobile');
    await page.waitForFunction(() => document.documentElement.dataset.a11yFixtureReady === 'sponsor-mobile');
    const button = page.getByRole('button', {name: expected, exact: true});
    await expect(button).toBeVisible();
    await button.click();
    await expect.poll(async () => (await nativeCalls(page, 'plugin:shell|open')).some(call => call.args.path?.includes('psid=android_banner'))).toBe(true);
    expect(await nativeCalls(page, 'cmd_begin_supporter_checkout')).toHaveLength(0);
  });
}

test('privacy settings explain the fallback when a sponsor request is blocked', async ({ page }) => {
  await desktopFixture(page, { supporterState: 'active' });
  await page.goto('/');
  await openSettings(page);
  await page.getByRole('button', { name: 'Privacy', exact: true }).click();
  await expect(page.getByText(/If your network blocks the provider, a fallback offer appears/)).toContainText('You can keep using every feature.');
  expect(await nativeCalls(page, 'plugin:opener|open_url')).toHaveLength(0);
});
