import { expect, test, type Page } from '@playwright/test';
import { desktopFixture, openSettings } from './desktop-fixture';

async function withLiveChecks(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.install({ time: new Date('2026-12-25T12:00:00Z') });
  await desktopFixture(page, {
    settings: { proxyEnabled: true, proxyLiveStateEnabled: true, proxyHost: 'example.invalid', proxyPort: 3128 },
  });
  await page.addInitScript(() => {
    const w = window as any;
    const bridge = w.__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    const status = w.proxyTest = { calls: 0, hold: false, release: undefined as undefined | (() => void) };
    bridge.invoke = async (command: string, args: any) => {
      if (command !== 'cmd_get_proxy_status') return invoke(command, args);
      status.calls++;
      if (status.hold) {
        status.hold = false;
        await new Promise<void>(resolve => { status.release = resolve; });
        return { reachable: false, latency_ms: -1 };
      }
      return { reachable: true, latency_ms: status.release ? 23 : 17 };
    };
  });
  await page.goto('/');
  await expect(page.getByText('17ms', { exact: true })).toBeVisible();
}

test('a late proxy failure cannot replace a newer success', async ({ page }) => {
  await withLiveChecks(page);
  await page.evaluate(() => { (window as any).proxyTest.hold = true; });
  await page.clock.fastForward(5000);
  await page.waitForFunction(() => !!(window as any).proxyTest.release);
  await page.clock.fastForward(5000);
  const status = page.getByText('23ms', { exact: true });
  await expect(status).toBeVisible();
  await page.evaluate(() => (window as any).proxyTest.release());
  await page.clock.runFor(150);
  // An auto-retrying assertion could wait for the next poll to repair a stale label.
  expect(await status.isVisible()).toBe(true);
});

test('the status bar and Proxy settings share one opt-in live check', async ({ page }) => {
  await withLiveChecks(page);
  const calls = () => page.evaluate(() => (window as any).proxyTest.calls as number);
  await openSettings(page);
  const dialog = page.getByRole('dialog', { name: 'Settings', exact: true });
  await dialog.getByRole('button', { name: 'Advanced', exact: true }).click();
  await dialog.getByRole('button', { name: /^Proxy/ }).click();
  await expect(dialog.getByText(/\(17ms\)/)).toBeVisible();
  const start = await calls();
  for (let tick = 0; tick < 6; tick++) await page.clock.fastForward(5000);
  expect(await calls() - start).toBe(6);
  const live = dialog.getByRole('switch', { name: 'Live Connection Monitoring' });
  await live.click();
  await expect(live).toHaveAttribute('aria-checked', 'false');
  const off = await calls();
  await page.clock.runFor(11000);
  expect(await calls()).toBe(off);
  await live.click();
  await expect(dialog.getByText(/\(17ms\)/)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  const closed = await calls();
  await page.clock.fastForward(5000);
  expect(await calls() - closed).toBe(1);
});

test('editing the host never reports the previous endpoint while the native change is pending', async ({ page }) => {
  await withLiveChecks(page);
  await openSettings(page);
  const dialog = page.getByRole('dialog', { name: 'Settings', exact: true });
  await dialog.getByRole('button', { name: 'Advanced', exact: true }).click();
  await dialog.getByRole('button', { name: /^Proxy/ }).click();
  await expect(dialog.getByText(/\(17ms\)/)).toBeVisible();
  await page.evaluate(() => {
    const w = window as any;
    const bridge = w.__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let changed = false;
    bridge.invoke = async (command: string, args: any) => {
      if (command === 'cmd_apply_proxy_settings' && args.req.host === 'next.invalid') {
        await new Promise<void>(resolve => { w.applyChange = resolve; });
        changed = true;
        return;
      }
      if (command === 'cmd_get_proxy_status' && changed) return { reachable: true, latency_ms: 47 };
      return invoke(command, args);
    };
  });
  await dialog.getByPlaceholder('e.g. 127.0.0.1').fill('next.invalid');
  await page.waitForFunction(() => !!(window as any).applyChange);
  await page.clock.fastForward(5000);
  await expect(dialog.getByText(/\(17ms\)/)).toHaveCount(0);
  await page.evaluate(() => (window as any).applyChange());
  await page.clock.fastForward(5000);
  await expect(dialog.getByText(/\(47ms\)/)).toBeVisible();
});

test('a failed proxy apply ends the pending state and Retry resumes status', async ({ page }) => {
  await withLiveChecks(page);
  await openSettings(page);
  const dialog = page.getByRole('dialog', { name: 'Settings', exact: true });
  await dialog.getByRole('button', { name: 'Advanced', exact: true }).click();
  await dialog.getByRole('button', { name: /^Proxy/ }).click();
  await expect(dialog.getByText(/\(17ms\)/)).toBeVisible();
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let attempts = 0;
    bridge.invoke = async (command: string, args: any) => {
      if (command === 'cmd_apply_proxy_settings' && args.req.host === 'retry.invalid') {
        if (++attempts === 1) throw new Error('Synthetic apply failure');
        return;
      }
      if (command === 'cmd_get_proxy_status' && attempts > 1) return { reachable: true, latency_ms: 33 };
      return invoke(command, args);
    };
  });
  await dialog.getByPlaceholder('e.g. 127.0.0.1').fill('retry.invalid');
  const retry = dialog.getByRole('alert').getByRole('button', { name: 'Retry' });
  await expect(retry).toBeVisible();
  await expect(dialog.getByText('Checking...', { exact: true })).toHaveCount(0);
  await expect(dialog.getByText('Needs attention', { exact: true })).toBeVisible();
  await expect(dialog.getByText(/\(17ms\)/)).toHaveCount(0);
  await retry.click();
  await expect(dialog.getByText(/\(33ms\)/)).toBeVisible();
  await expect(retry).toHaveCount(0);
});
