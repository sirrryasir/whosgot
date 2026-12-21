// Drives the built site in a real browser, on phone and desktop sizes.
//   BROWSER=/path/to/chromium node e2e.mjs [http://localhost:4321]
import assert from 'node:assert/strict';
import { chromium } from 'playwright-core';

const site = (process.argv[2] ?? 'http://localhost:4321').replace(/\/$/, '');
const local = new URL(site).hostname === 'localhost';
const shots = process.env.SHOTS;
const browser = await chromium.launch({ executablePath: process.env.BROWSER });
let failed = 0;
const tests = [];
const test = (...all) => tests.push(all);

async function start([name, options, run]) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, ...options });
  // All pages share one clipboard, so each page keeps what it copied to itself.
  await context.addInitScript(() => {
    // Not writable: some ad blockers refuse to copy commands like the Windows one.
    Object.defineProperty(navigator.clipboard, 'writeText', {
      value: async (text) => {
        window.copied = text;
      },
    });
  });
  const page = await context.newPage();
  page.setDefaultTimeout(local ? 8000 : 30000);
  const problems = [];
  page.on('pageerror', (e) => problems.push(e.message));
  page.on('console', (m) => {
    // Cloudflare adds a script of its own to the live site, and some browsers block it.
    // Leaving the page stops the download of the demo.
    if (m.type() === 'error' && !/ERR_BLOCKED_BY_CLIENT|loading was aborted|Failed to fetch/.test(m.text())) problems.push(m.text());
  });
  try {
    await run(page);
    assert.deepEqual(problems, []);
    console.log(`ok    ${name}`);
  } catch (e) {
    failed += 1;
    console.log(`FAIL  ${name}\n      ${e.message.split('\n').slice(0, 6).join('\n      ')}`);
    if (shots) await page.screenshot({ path: `${shots}/fail-${name.replaceAll(/\W+/g, '-')}.png` });
  }
  await context.close();
}

const phone = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
const still = { reducedMotion: 'reduce' };
const title = (page) => page.locator('#who');
const has = (locator, text) => locator.filter({ hasText: text }).first().waitFor();
const ready = (page) => page.locator('.live').first().waitFor();

const layout = () => {
  const box = (el) => el.getBoundingClientRect();
  const panel = document.querySelector('#install .panel:not([hidden])');
  const items = [...document.querySelectorAll('#wire > *')].map(box).filter((b) => b.width);
  const h1 = document.querySelector('#who');
  return {
    sideways: document.documentElement.scrollWidth - screen.width,
    lines: Math.round(box(h1).height / parseFloat(getComputedStyle(h1).lineHeight)),
    commandHeight: box(panel).height,
    cut: panel.querySelector('pre').scrollWidth - panel.querySelector('pre').clientWidth,
    commandBottom: box(panel).bottom,
    wireGap: Math.min(...items.slice(1).map((b, i) => b.left - items[i].right)),
    wireEdge: Math.min(items[0].left, innerWidth - items.at(-1).right),
    airAboveOwl: box(document.querySelector('.bird')).top - box(panel).bottom,
  };
};

for (const [width, height] of [[320, 640], [360, 740], [390, 844], [768, 1024], [1024, 768], [1280, 800], [1454, 728], [1920, 1080]]) {
  for (const colorScheme of ['light', 'dark']) {
    const small = width < 700 ? phone : {};
    test(`layout ${width} ${colorScheme}`, { ...small, ...still, viewport: { width, height }, colorScheme }, async (page) => {
      await page.goto(site);
      await ready(page);
      for (const tab of await page.locator('#install [role=tab]').all()) {
        await tab.click();
        const is = await page.evaluate(layout);
        const where = `${await tab.innerText()} ${JSON.stringify(is)}`;
        assert(is.sideways <= 0, `scrolls sideways: ${where}`);
        assert(is.lines <= 2, `headline too long: ${where}`);
        assert(is.commandHeight <= 48, `command is not one line: ${where}`);
        assert(is.cut <= 0 || width === 320, `command is cut off: ${where}`);
        assert(is.commandBottom <= height, `command below the first screen: ${where}`);
        assert(is.wireGap >= 4 && is.wireEdge >= 4, `wire is crowded: ${where}`);
        assert(is.airAboveOwl >= 40, `owl is crowded: ${where}`);
      }
      if (shots) {
        await page.keyboard.press('Control+k');
        await page.waitForTimeout(400);
        await page.screenshot({ path: `${shots}/${width}-${colorScheme}-search.png` });
        await page.keyboard.press('Escape');
        await page.locator('#install [role=tab]').first().click();
        await page.evaluate(() => scrollTo(0, 0));
        await page.screenshot({ path: `${shots}/${width}-${colorScheme}.png` });
        await page.screenshot({ path: `${shots}/${width}-${colorScheme}-full.png`, fullPage: true });
      }
    });
  }
}

test('wire: point, then press to stop', {}, async (page) => {
  await page.goto(site);
  const port = page.locator('[data-port="5433"]');
  await port.hover();
  await has(title(page), "Who's got port 5433?");
  await has(page.locator('#answer'), 'PostgreSQL 16');
  await port.click();
  await has(title(page), 'Port 5433 is free.');
  await page.locator('[data-port="5433"]:not(.gone)').waitFor({ timeout: 9000 });
});

test('wire: keyboard', {}, async (page) => {
  await page.goto(site);
  await page.locator('[data-port="3100"]').focus();
  await page.keyboard.press('Tab');
  await has(title(page), "Who's got port 3000?");
  await page.keyboard.press('Enter');
  await has(title(page), 'Port 3000 is free.');
});

test('wire: a phone needs two taps', phone, async (page) => {
  await page.goto(site);
  await ready(page);
  const port = page.locator('[data-port="3210"]');
  await port.tap();
  await has(title(page), "Who's got port 3210?");
  assert(!(await port.getAttribute('class')).includes('gone'));
  await port.tap();
  await has(title(page), 'Port 3210 is free.');
});

test('install: copy gives the exact command', {}, async (page) => {
  await page.goto(site);
  for (const [tab, command] of [
    ['macOS / Linux', 'curl -fsSL https://whosgot.yaasir.dev/sh | sh'],
    ['Windows', 'irm https://whosgot.yaasir.dev/ps | iex'],
    ['Homebrew', 'brew install sirrryasir/tap/whosgot'],
  ]) {
    await page.locator('#install').getByRole('tab', { name: tab }).click();
    const copy = page.locator('#install .panel:not([hidden]) .copy');
    await copy.click();
    await page.locator('#install .panel:not([hidden]) .copy.done').waitFor();
    assert.equal(await page.evaluate(() => window.copied), command);
  }
});

test('install: after a copy it says what to do, and the owl winks', {}, async (page) => {
  await page.goto(site);
  await ready(page);
  await page.waitForTimeout(2500); // The owl looks around first.
  assert(!(await page.locator('#install .next').isVisible()));
  await page.locator('#install .panel:not([hidden]) .copy').click();
  await page.locator('#install .next').waitFor();
  await page.locator('.bird .owl[data-mood=wink]').waitFor();
  await page.locator('.bird .owl[data-mood=awake]').waitFor();
  await page.locator('#install .next').waitFor({ state: 'hidden' });
  await page.locator('#install').getByRole('tab', { name: 'Windows' }).click();
  await page.locator('#install .panel:not([hidden]) .copy').click();
  await has(page.locator('#install .next'), 'PowerShell');
  await page.locator('#install').getByRole('tab', { name: 'Nix' }).click();
  assert(!(await page.locator('#install .next').isVisible()));
});

test('agents: pick one, copy its setup', {}, async (page) => {
  await page.goto(site);
  const box = page.locator('[data-agents]');
  const copied = async () => {
    await box.locator('.steps:not([hidden]) .copy').first().click();
    await box.locator('.steps:not([hidden]) .copy.done').first().waitFor();
    return page.evaluate(() => window.copied);
  };
  assert.equal(await copied(), 'claude mcp add whosgot -- whosgot mcp');
  await box.getByRole('tab', { name: 'Claude Code' }).focus();
  for (let i = 0; i < 3; i++) await page.keyboard.press('ArrowDown');
  assert.deepEqual(JSON.parse(await copied()), { mcpServers: { whosgot: { command: 'whosgot', args: ['mcp'] } } });
});

test('install: tabs move with arrow keys', {}, async (page) => {
  await page.goto(site);
  await page.locator('#install [role=tab][aria-selected=true]').focus();
  await page.keyboard.press('ArrowRight');
  assert.equal(await page.locator('#install [role=tab][aria-selected=true]').innerText(), 'Windows');
});

test('demo: plays by itself when seen', {}, async (page) => {
  await page.goto(site);
  await ready(page);
  await page.evaluate(() => document.querySelector('.screen').scrollIntoView({ block: 'center', behavior: 'instant' }));
  await page.getByText('Stopped 3210').first().waitFor({ timeout: 15000 });
});

test('demo: the keyboard stops a port, and Tab leaves', still, async (page) => {
  await page.goto(site);
  await ready(page);
  await page.locator('.screen').focus();
  await page.keyboard.press('x');
  await page.keyboard.press('y');
  await has(title(page), 'is free.');
  await page.keyboard.press('Tab');
  assert(!(await page.evaluate(() => document.activeElement.classList.contains('screen'))));
});

test('demo: phone keys stop a port', { ...phone, ...still }, async (page) => {
  await page.goto(site);
  await ready(page);
  await page.locator('[data-key="ArrowDown"]').tap();
  await page.locator('[data-key="x"]').tap();
  await page.locator('[data-key="y"]').tap();
  await has(title(page), 'is free.');
});

test('theme: the choice holds in the docs', { colorScheme: 'light' }, async (page) => {
  const theme = () => page.evaluate(() => document.documentElement.dataset.theme);
  await page.goto(site);
  assert.equal(await theme(), 'light');
  await page.locator('header button').last().click();
  assert.equal(await theme(), 'dark');
  await page.goto(`${site}/docs/`);
  assert.equal(await theme(), 'dark');
});

test('the picture of the stop question loads', {}, async (page) => {
  await page.goto(site);
  const picture = page.locator('.shot img:visible');
  await picture.scrollIntoViewIfNeeded();
  await picture.evaluate((img) => img.decode());
});

test('docs: search finds a page', {}, async (page) => {
  await page.goto(`${site}/docs/`);
  await page.keyboard.press('Control+k');
  await page.locator('dialog.search input').fill('docker');
  await page.locator('dialog.search .hit').first().waitFor();
  await page.keyboard.press('Enter');
  await page.waitForURL(/docs\/\w+\//);
  assert(!(await page.locator('dialog.search').isVisible()));
});

test('search: arrows pick a page from the home page', {}, async (page) => {
  await page.goto(site);
  await ready(page);
  await page.locator('.screen').focus();
  await page.keyboard.press('Control+k');
  await page.keyboard.press('ArrowDown');
  assert.match(await page.locator('dialog.search [aria-selected=true]').innerText(), /^Install/);
  await page.keyboard.press('Enter');
  await page.waitForURL('**/docs/install/');
});

test('search: a port number gives its commands', {}, async (page) => {
  await page.goto(`${site}/docs/`);
  await page.locator('[data-search-open]').click();
  await page.locator('dialog.search input').fill('3000');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await page.getByText('Copied: whosgot stop 3000 --dry-run').waitFor();
  assert.equal(await page.evaluate(() => window.copied), 'whosgot stop 3000 --dry-run');
  await page.locator('dialog.search input').fill('zzqx');
  await page.getByText('Nothing in the docs about').waitFor();
  await page.keyboard.press('Escape');
  assert(!(await page.locator('dialog.search').isVisible()));
});

test('search: fits a phone and closes', { ...phone, viewport: { width: 320, height: 568 } }, async (page) => {
  await page.goto(site);
  await page.locator('[data-search-open]').tap();
  const box = await page.locator('dialog.search').boundingBox();
  assert(box.x >= 8 && box.x + box.width <= 312 && box.y + box.height <= 568, JSON.stringify(box));
  await page.getByRole('button', { name: 'Close' }).tap();
  assert(!(await page.locator('dialog.search').isVisible()));
});

test('docs: the phone menu opens', phone, async (page) => {
  await page.goto(`${site}/docs/`);
  await page.getByRole('button', { name: 'Menu' }).tap();
  await page.locator('nav.sidebar a[href="/docs/stopping/"]').tap();
  await page.waitForURL('**/docs/stopping/');
});

test('without JavaScript everything is readable', { javaScriptEnabled: false }, async (page) => {
  await page.goto(site);
  for (const what of ['#who', '#install .panel code', '.stage h2', '.screen', '[data-port="3000"]']) {
    assert(await page.locator(what).first().isVisible(), `${what} is hidden`);
  }
});

test('every page: links work, nothing scrolls sideways', { ...phone, ...still }, async (page) => {
  const todo = ['/'];
  for (const path of todo) {
    const reply = await page.goto(site + path);
    assert.equal(reply.status(), 200, path);
    assert((await page.evaluate(() => document.documentElement.scrollWidth - screen.width)) <= 0, `${path} scrolls sideways`);
    const same = await page.evaluate(() => [...document.links].filter((a) => a.origin !== origin && a.target !== '_blank').map((a) => a.href));
    assert.deepEqual(same, [], `${path} leaves the site in this tab`);
    const links = await page.evaluate(() => [...document.links].filter((a) => a.origin === origin).map((a) => a.pathname));
    for (const to of links) if (!todo.includes(to)) todo.push(to);
  }
  console.log(`      ${todo.length} pages`);
});

// Several at a time, fewer over the internet.
await Promise.all(Array.from({ length: local ? 4 : 3 }, async () => {
  while (tests.length) await start(tests.shift());
}));
await browser.close();
if (failed) process.exitCode = 1;
