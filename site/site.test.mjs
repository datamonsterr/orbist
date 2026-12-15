import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { preview } from 'astro';
import { chromium } from 'playwright-core';

let server, browser, page, home;
const errors = [];
before(async () => {
  server = await preview({ server: { host: '127.0.0.1', port: 0 } });
  const base = (process.env.SITE_BASE || '/orbist').replace(/\/$/, '');
  home = `http://127.0.0.1:${server.port}${base}/`;
  browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
  page = await browser.newPage({ hasTouch: true, permissions: ['clipboard-read', 'clipboard-write'] });
  page.setDefaultTimeout(4000);
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
});
after(async () => {
  await browser?.close();
  await server?.stop();
  assert.deepEqual(errors, []);
});

for (const [width, height] of [[1440, 900], [1280, 800], [390, 844]]) {
  test(`all panels fit at ${width}×${height}`, async () => {
    await page.setViewportSize({ width, height });
    await page.goto(home);
    await page.evaluate(() => document.fonts.ready);
    for (let i = 1; i <= 5; i++) {
      await page.keyboard.press(String(i));
      await page.locator('#detail' + (i - 1)).waitFor();
      const [panel, planet, title] = await Promise.all(['#details', '.core', 'h1'].map(s => page.locator(s).boundingBox()));
      assert.ok(panel.y > Math.max(planet.y + planet.height, title.y + title.height));
      assert.ok(planet.x >= title.x + title.width || planet.y > title.y + title.height);
      if (width > 760 && i === 2) {
        const lines = await page.locator('#detail1 code').evaluate(code => {
          const range = document.createRange();
          range.selectNodeContents(code);
          return range.getClientRects().length;
        });
        assert.equal(lines, 1);
      }
      if (width > 760) assert.ok(panel.y + panel.height <= height, JSON.stringify(panel));
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
    }
  });
}

test('click, wheel, keyboard, drag and touch select tabs', async () => {
  await page.goto(home);
  const active = n => page.locator(`#moon${n}[aria-selected=true]`).waitFor();
  await page.locator('#moon2').click();
  await active(2);
  await page.locator('#orbit').hover();
  await page.mouse.wheel(144, 0);
  await active(3);
  await page.mouse.wheel(0, -144);
  await active(2);
  await page.keyboard.press('ArrowRight');
  await active(3);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.keyboard.press('ArrowLeft');
  await active(2);
  const { x, y, width, height } = await page.locator('#orbit').boundingBox();
  const cy = y + height / 2;
  await page.mouse.move(x + width / 2, cy);
  await page.mouse.down();
  await page.mouse.move(x + width * .82, cy, { steps: 5 });
  await page.mouse.up();
  await active(1);
  const session = await page.context().newCDPSession(page);
  for (const [type, dx] of [['touchStart', .7], ['touchMove', .55], ['touchMove', .38], ['touchEnd', 0]]) {
    await session.send('Input.dispatchTouchEvent', { type, touchPoints: dx ? [{ x: x + dx * width, y: cy }] : [] });
  }
  await active(2);
});

test('installer copies selected command', async () => {
  await page.goto(home);
  await page.locator('.primary').click();
  for (const name of ['macOS / Linux', 'Windows', 'Headless']) {
    await page.getByRole('button', { name, exact: true }).click();
    await page.locator('#detail1 .copy').click();
    await page.getByText('Copied', { exact: true }).waitFor();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), await page.locator('#detail1 code').textContent());
  }
});

test('guides resolve and QR codes render inline', async () => {
  for (const slug of ['', 'principles/', 'installation/', 'headless/', 'settings/', 'mobile/', 'updates/', 'whats-new/']) {
    const response = await page.goto(home + 'docs/' + slug);
    assert.equal(response.status(), 200);
    if (['installation/', 'mobile/'].includes(slug)) await page.locator('svg[aria-label^="Scan"]').waitFor();
    const links = await page.locator('a').evaluateAll(nodes => nodes.map(a => a.href));
    for (const href of links) {
      if (href.startsWith(new URL(home).origin)) assert.ok(href.startsWith(home), href);
    }
  }
});

test('keyboard search reaches the installation guide from nested docs', async () => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(home + 'docs/settings/');
  const search = page.locator('site-search button[data-open-modal]:enabled');
  const input = page.locator('site-search form[role=search] input');
  // Pagefind mounts the input on idle while the dialog is still closed.
  await input.waitFor({ state: 'attached' });
  await search.press('Enter');
  await page.locator('site-search dialog[open]').waitFor();
  await input.waitFor({ state: 'visible' });
  await input.fill('installation');
  const result = page.locator('a.pagefind-ui__result-link[href*="/docs/installation/"]').first();
  await result.focus();
  await page.keyboard.press('Enter');
  await page.waitForURL(home + 'docs/installation/**');
  const { publicBase } = await import('./src/base.mjs');
  for (const name of ['install.sh', 'install.ps1']) {
    assert.ok((await page.locator('main').innerText()).includes(publicBase + '/' + name));
  }
});
