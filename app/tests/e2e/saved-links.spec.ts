import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, nativeCalls } from './desktop-fixture';

const command = 'cmd_list_saved_links';
const guide = {
  messageId: 43, url: 'https://walks.example/coast?trail=1#map', title: 'Coastal walk',
  createdAt: 1789852800, source: 'preview', thumbnail: null as string | null,
};
const map = { ...guide, messageId: 42, url: 'https://maps.example/path', title: 'Trail map', source: 'caption' };
type Reply = { items: typeof guide[]; nextBeforeId: number | null } | string;

// Exercise the mounted dashboard. Only the native response is controlled here.
// The native journey covers parsing Telegram messages and advancing cursors.
async function saved(page: Page, responses: Reply[], extraFiles = 0, language = 'en') {
  await desktopFixture(page, { settings: { language } });
  await page.goto('/');
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Links', exact: true })).toHaveCount(0);
  await page.evaluate(({ responses, command, extraFiles }) => {
    const state = (window as any).__desktopTest;
    const native = (window as any).__TAURI_INTERNALS__;
    const invoke = native.invoke;
    for (let i = 0; i < extraFiles; i++) {
      state.extraFiles.push({ ownerId: '101', id: 100 + i, folder_id: null,
        name: 'Trail ' + i + '.pdf', size: 1, file_ext: 'pdf', encryption_state: 'plain' });
    }
    native.invoke = async (name: string, args: unknown) => {
      const result = await invoke(name, args);
      if (name !== command) return result;
      const reply = responses.shift();
      if (reply === 'hold') return new Promise(resolve => { state.releaseLinks = resolve; });
      if (typeof reply === 'string') throw reply;
      if (!reply) throw new Error('Unexpected links request');
      return reply;
    };
  }, { responses, command, extraFiles });
  await page.getByRole('button', { name: language === 'ar' ? 'الرسائل المحفوظة' : 'Saved Messages', exact: true }).click();
  await expect(page.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, command)).toHaveLength(0);
  return page.getByRole('tab', { name: language === 'ar' ? 'الروابط' : 'Links', exact: true });
}

test('inline previews work in RTL at the minimum desktop size and untrusted thumbnail URLs stay offline', async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 700 });
  const thumb = await page.evaluate(() => {
    const canvas = document.createElement('canvas');
    canvas.width = 8;
    canvas.height = 6;
    return canvas.toDataURL('image/jpeg');
  });
  const hits: string[] = [];
  await page.route('https://walks.example/**', route => { hits.push(route.request().url()); return route.abort(); });
  const links = await saved(page, [{ items: [
    { ...guide, title: 'رحلة إلى الساحل', thumbnail: thumb },
    { ...map, title: 'https://maps.example/' + 'long'.repeat(180), thumbnail: 'https://walks.example/private.jpg' },
  ], nextBeforeId: null }], 0, 'ar');
  await links.click();
  const panel = page.getByRole('tabpanel', { name: 'الروابط' });
  await expect(panel.locator('img')).toHaveCount(1);
  await expect.poll(() => panel.locator('img').evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(8);
  await expect(panel.getByText('walks.example', { exact: true })).toHaveAttribute('dir', 'ltr');
  expect(await panel.evaluate(node => node.scrollWidth <= node.clientWidth)).toBe(true);
  expect(hits).toEqual([]);
});

test('distinct untitled links on one host remain distinguishable without exposing query text in the list', async ({ page }) => {
  const links = await saved(page, [{ items: [
    { ...guide, title: null, url: 'https://walks.example/beach?private=hidden' },
    { ...guide, title: null, url: 'https://walks.example/forest#hidden' },
  ], nextBeforeId: null }]);
  await links.click();
  await expect(page.getByRole('heading', { name: 'walks.example/beach' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'walks.example/forest' })).toBeVisible();
  await expect(page.getByText(/hidden/)).toHaveCount(0);
  await page.getByRole('searchbox', { name: 'Filter this page' }).fill('null');
  await expect(page.getByRole('article')).toHaveCount(0);
});

test('Saved Messages separates links from real files, confirms the destination and copies only on demand', async ({ page }) => {
  const requests: string[] = [];
  page.on('request', request => { if (request.url().includes('.example/')) requests.push(request.url()); });
  const links = await saved(page, [{ items: [guide, map, { ...map, url: 'https://alt.example/', title: 'Alternative' }], nextBeforeId: null }]);
  await page.locator('[data-file-search]').fill('Holiday');
  await page.getByText('Holiday saved photo.jpg', { exact: true }).click();
  await expect(page.getByText('1 file selected')).toBeVisible();
  await page.getByRole('tab', { name: 'Files', exact: true }).focus();
  await page.keyboard.press('ArrowRight');
  await expect(links).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByText('Coastal walk', { exact: true })).toBeVisible();
  await expect(page.getByText('Trail map', { exact: true })).toBeVisible();
  await expect(page.getByText('Alternative', { exact: true })).toBeVisible();
  await expect(page.getByTestId('file-explorer')).toBeHidden();
  await page.keyboard.press('Delete');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const card = page.getByRole('article').filter({ hasText: 'Coastal walk' });
  await expect(card.getByText('walks.example', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, 'plugin:clipboard-manager|write_text')).toHaveLength(0);
  await card.getByRole('button', { name: 'Copy link', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'plugin:clipboard-manager|write_text')).at(-1)?.args.text).toBe(guide.url);
  const open = card.getByRole('button', { name: 'Open', exact: true });
  await open.click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText(guide.url);
  await page.keyboard.press('Escape');
  await expect(open).toBeFocused();
  expect(await nativeCalls(page, 'plugin:opener|open_url')).toHaveLength(0);
  await open.click();
  await dialog.getByRole('button', { name: 'Open', exact: true }).click();
  await expect.poll(async () => (await nativeCalls(page, 'plugin:opener|open_url')).at(-1)?.args.url).toBe(guide.url);
  expect(requests).toEqual([]);
  await page.getByRole('button', { name: 'Saved Messages', exact: true }).click();
  await expect(page.locator('[data-file-search]')).toHaveValue('Holiday');
  await expect(page.getByText('1 file selected')).toBeHidden();
  await expect(page.getByText('Holiday saved photo.jpg', { exact: true })).toBeVisible();
  expect(await nativeCalls(page, command)).toHaveLength(1);
});

test('Links keeps its own view and filter while the desktop settings and file layout stay available', async ({ page }, testInfo) => {
  const links = await saved(page, [{ items: [guide, map], nextBeforeId: null }]);
  await links.click();
  const filter = page.getByRole('searchbox', { name: 'Filter this page' });
  await filter.fill('coastal');
  await page.getByRole('button', { name: 'Switch to Grid' }).click();
  await expect(page.getByRole('article')).toHaveCount(1);
  await expect(page.getByRole('heading', { name: guide.title })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Switch to Grid' })).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('button', { name: 'Telegram Drive · Settings', exact: true }).click();
  const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
  await expect(settings.getByRole('button', { name: 'Themes', exact: true })).toBeVisible();
  await settings.getByRole('button', { name: 'Done', exact: true }).click();
  await expect(filter).toHaveValue('coastal');
  await filter.clear();
  await expect(page.getByRole('article')).toHaveCount(2);
  await page.screenshot({ path: testInfo.outputPath('links-grid.png') });
  await page.getByRole('tab', { name: 'Files', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Switch to List' })).toHaveAttribute('aria-pressed', 'true');
  expect(await nativeCalls(page, command)).toHaveLength(1);
  expect(await nativeCalls(page, 'plugin:opener|open_url')).toHaveLength(0);
});

test('a loaded folder reflows between list and grid without losing the file actions', async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1024, height: 768 });
  await saved(page, [], 24);
  const name = 'Holiday saved photo.jpg';
  const favorite = page.getByRole('button', { name: 'Favorite ' + name, exact: true });
  await favorite.click();
  await expect(favorite).toHaveAttribute('aria-pressed', 'true');
  expect((await nativeCalls(page, 'cmd_set_file_activity_flag')).at(-1)?.args).toMatchObject({
    ownerId: '101', folderId: null, messageId: 42, flag: 'favorite', value: true,
  });
  await page.getByRole('button', { name: 'Switch to Grid' }).click();
  const cards = page.getByTestId('file-explorer').getByRole('group');
  const columns = () => cards.evaluateAll(nodes => {
    const boxes = nodes.map(node => node.getBoundingClientRect());
    const row = boxes.filter(box => box.top === boxes[0].top);
    return row.some((box, i) => i > 0 && box.left < row[i - 1].right) ? 0 : row.length;
  });
  await expect.poll(columns).toBe(3);
  await page.screenshot({ path: testInfo.outputPath('files-compact.png') });
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect.poll(columns).toBeGreaterThan(3);
  await page.getByRole('button', { name: 'Actions for ' + name, exact: true }).click();
  await page.getByRole('button', { name: 'Remove from Favorites', exact: true }).click();
  await page.getByRole('button', { name: 'Switch to List' }).click();
  await expect(favorite).toHaveAttribute('aria-pressed', 'false');
  expect(await nativeCalls(page, command)).toHaveLength(0);
});

test('paging uses the last examined message even on empty pages, and refresh replaces edited or deleted links', async ({ page }) => {
  const links = await saved(page, [
    { items: [], nextBeforeId: 50 },
    { items: [guide, map], nextBeforeId: 40 },
    { items: [{ ...guide, title: 'Updated guide' }], nextBeforeId: null },
    { items: [], nextBeforeId: null },
  ]);
  await links.click();
  const next = page.getByRole('button', { name: 'Next', exact: true });
  await next.click();
  await expect(page.getByText('Trail map', { exact: true })).toBeVisible();
  const search = page.getByRole('searchbox', { name: 'Filter this page' });
  await search.fill('WALKS.EXAMPLE');
  await expect(page.getByText('Trail map', { exact: true })).toBeHidden();
  await expect(page.getByText('Coastal walk', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Previous', exact: true }).click();
  await expect(page.getByText('Updated guide', { exact: true })).toBeVisible();
  await expect(search).toHaveValue('');
  await page.getByRole('button', { name: 'Refresh links' }).click();
  await expect(page.getByText('No saved links yet')).toBeVisible();
  expect((await nativeCalls(page, command)).map((call: any) => [call.args.ownerId, call.args.beforeId]))
    .toEqual([['101', null], ['101', 50], ['101', null], ['101', null]]);
});

test('Find on next page carries the filter once without crawling, changing Files, or opening any site', async ({ page }) => {
  const hits: string[] = [];
  await page.route(/^https:\/\/(walks|maps)\.example\//, route => {
    hits.push(route.request().url());
    return route.abort();
  });
  const links = await saved(page, [
    { items: [map], nextBeforeId: 41 },
    { items: [{ ...guide, messageId: 40 }, map], nextBeforeId: 39 },
    { items: [], nextBeforeId: 32 },
    { items: [{ ...map, messageId: 31 }], nextBeforeId: null },
    { items: [], nextBeforeId: 32 },
  ]);
  await page.locator('[data-file-search]').fill('Holiday');
  await links.click();
  const next = page.getByRole('button', { name: 'Find on next page', exact: true });
  const filter = page.getByRole('searchbox', { name: 'Filter this page' });
  await expect(filter).toBeEnabled();
  await expect(next).toHaveCount(0);
  await filter.fill('Coastal');
  await expect(page.getByText('No matching links on this page')).toBeVisible();
  await next.click();
  await expect(page.getByRole('article')).toHaveCount(1);
  await expect(page.getByRole('heading', { name: guide.title })).toBeVisible();
  await expect(filter).toHaveValue('Coastal');
  expect(await nativeCalls(page, command)).toHaveLength(2);
  await page.getByRole('article').getByRole('button', { name: 'Open' }).click();
  await expect(page.getByRole('dialog')).toContainText(guide.url);
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  await next.click();
  await expect(page.getByText('No matching links on this page')).toBeVisible();
  await expect(filter).toHaveValue('Coastal');
  await expect(next).toBeEnabled();
  expect(await nativeCalls(page, command)).toHaveLength(3);
  await page.getByRole('button', { name: 'Next', exact: true }).click();
  await expect(page.getByText(map.title)).toBeVisible();
  await expect(filter).toHaveValue('');
  await filter.fill('trail');
  await expect(next).toHaveCount(0);
  await page.getByRole('button', { name: 'Previous', exact: true }).click();
  await expect(filter).toHaveValue('');
  await page.getByRole('tab', { name: 'Files', exact: true }).click();
  await expect(page.locator('[data-file-search]')).toHaveValue('Holiday');
  expect((await nativeCalls(page, command)).map(({ args }) => args.beforeId)).toEqual([null, 41, 39, 32, 39]);
  expect(await nativeCalls(page, 'plugin:opener|open_url')).toHaveLength(0);
  expect(hits).toEqual([]);
});

test('Find on next page stops at an invalid cursor or cooldown and drops the term across account changes', async ({ page }) => {
  const links = await saved(page, [
    { items: [map], nextBeforeId: 41 }, { items: [guide], nextBeforeId: 41 },
    'TELEGRAM_COOLDOWN: private sentinel', { items: [map], nextBeforeId: 37 },
    'hold', { items: [map], nextBeforeId: null },
  ]);
  await links.click();
  const filter = page.getByRole('searchbox', { name: 'Filter this page' });
  const find = page.getByRole('button', { name: 'Find on next page', exact: true });
  await filter.fill('Coastal');
  await find.click();
  await expect(page.getByRole('alert')).toContainText('Couldn’t load saved links');
  await expect(find).toHaveCount(0);
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('Telegram');
  await expect(page.getByText(/private sentinel/)).toHaveCount(0);
  expect(await nativeCalls(page, command)).toHaveLength(3);
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(filter).toHaveValue('');
  await filter.fill('Coastal');
  await find.click();
  await expect.poll(async () => (await nativeCalls(page, command)).length).toBe(5);
  await page.evaluate(() => {
    (window as any).__desktopTest.owner = '202';
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(page.getByText('Work saved photo.jpg')).toBeVisible();
  await links.click();
  await expect(filter).toHaveValue('');
  await page.evaluate(guide => (window as any).__desktopTest.releaseLinks({ items: [guide], nextBeforeId: null }), guide);
  await expect(page.getByText(map.title)).toBeVisible();
  await expect(page.getByText(guide.title)).toHaveCount(0);
  expect((await nativeCalls(page, command)).map(({ args }) => args.beforeId)).toEqual([null, 41, 41, 41, 37, null]);
});

test('private errors and rejected destinations stay out of Links and never launch external requests', async ({ page }) => {
  const links = await saved(page, [
    'SAVED_LINKS_OFFLINE', 'TELEGRAM_COOLDOWN: private sentinel',
    { items: [{ ...guide, title: 'Skip me', url: 'file:///private/sentinel' },
      { ...guide, url: 'https://wrong:secret@walks.example/path', title: 'Skip me' },
      { ...guide, title: 'maps.example', url: 'https://walks.example/go' }], nextBeforeId: null },
  ]);
  await links.click();
  await expect(page.getByRole('alert')).toContainText('offline');
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('Telegram');
  await expect(page.getByText(/private sentinel/)).toHaveCount(0);
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(page.getByRole('article').filter({ hasText: 'maps.example' })).toHaveCount(1);
  await expect(page.getByText('Skip me')).toHaveCount(0);
  await page.getByRole('article').getByRole('button', { name: 'Open', exact: true }).click();
  await expect(page.getByRole('dialog')).toContainText('https://walks.example/go');
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  expect(await nativeCalls(page, 'plugin:opener|open_url')).toHaveLength(0);
});

test('account changes retire pending link pages and open confirmations even on return to the same account', async ({ page }) => {
  const links = await saved(page, ['hold', { items: [map], nextBeforeId: null }, { items: [], nextBeforeId: null }]);
  const switchTo = async (id: string, label: string) => {
    await page.evaluate(id => {
      (window as any).__desktopTest.owner = id;
      document.dispatchEvent(new Event('visibilitychange'));
    }, id);
    await expect(page.getByText(label, { exact: true })).toBeVisible();
  };
  await links.click();
  await expect.poll(async () => (await nativeCalls(page, command)).length).toBe(1);
  await switchTo('202', 'Work saved photo.jpg');
  await links.click();
  await page.getByRole('article').getByRole('button', { name: 'Open', exact: true }).click();
  await expect(page.getByRole('dialog')).toContainText(map.url);
  await switchTo('101', 'Holiday saved photo.jpg');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await links.click();
  await expect(page.getByText('No saved links yet')).toBeVisible();
  await page.evaluate(guide => (window as any).__desktopTest.releaseLinks({ items: [guide], nextBeforeId: null }), guide);
  await expect(page.getByText('Coastal walk')).toHaveCount(0);
  await expect(page.getByText('Trail map')).toHaveCount(0);
  expect((await nativeCalls(page, command)).map((call: any) => call.args.ownerId)).toEqual(['101', '202', '101']);
});

test('returning from Links retains file scroll and folder navigation hides the tabs', async ({ page }) => {
  const links = await saved(page, [{ items: [guide], nextBeforeId: null }], 100);
  const explorer = page.getByTestId('file-explorer');
  await explorer.evaluate(element => { element.scrollTop = 600; });
  await expect.poll(() => explorer.evaluate(element => element.scrollTop)).toBe(600);
  await links.click();
  await expect(page.getByText('Coastal walk')).toBeVisible();
  await page.getByRole('tab', { name: 'Files', exact: true }).click();
  await expect.poll(() => explorer.evaluate(element => element.scrollTop)).toBe(600);
  await page.getByRole('button', { name: 'Recents', exact: true }).click();
  await expect(links).toHaveCount(0);
  await expect(page.getByText('Holiday folder photo.jpg', { exact: true })).toBeVisible();
});
