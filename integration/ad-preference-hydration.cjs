"use strict";
// A page can be in flight while Settings or the beta changes HIDE_ADS.
// Change that cookie after the HTML request, before WASM can hydrate it.
const assert = require("node:assert/strict");
const puppeteer = require("puppeteer");
const { createClassicNavigator } = require("./classic-navigation.cjs");
const base = new URL(process.env.BASE_URL || "http://127.0.0.1:8080");

async function check(browser, path, hidden) {
  const context = await browser.createBrowserContext();
  try {
    const page = await context.newPage();
    await page.setViewport({ width: 1700, height: 920 });
    const navigate = await createClassicNavigator(page);
    const errors = [];
    let writes = 0;
    const preference = value => context.setCookie({
      name: "HIDE_ADS", value: String(value), url: base.href, path: "/",
    });
    await preference(!hidden);
    await context.setCookie({ name: "TOPCOAT", value: "0", url: base.href, path: "/" });
    await page.setRequestInterception(true);
    // A script preload can already be in the server response. Stub all
    // external traffic and check separately for a new loader or ad fill.
    page.on("request", async request => {
      try {
        const url = new URL(request.url());
        if (["data:", "blob:"].includes(url.protocol)) return await request.continue();
        if (url.origin !== base.origin) {
          return await request.respond({ status: 200, contentType: "application/javascript",
            headers: { "access-control-allow-origin": "*" }, body: "" });
        }
        if (/\/ultros\.wasm$/.test(url.pathname) && !writes) {
          writes++;
          await preference(hidden);
        }
        await request.continue();
      } catch (error) {
        errors.push(error);
        if (!request.isInterceptResolutionHandled()) await request.abort().catch(() => {});
      }
    });
    const crashed = new Promise((_, reject) => page.on("pageerror", error => {
      errors.push(error);
      reject(error);
    }));
    const response = await Promise.race([navigate(new URL(path, base).href, 180000), crashed]);
    assert.equal(response.status(), 200);
    assert.equal(writes, 1, "Expected a fresh classic WASM request");
    assert.equal((await response.text()).includes('data-placement="desktop_rail"'), hidden,
      "SSR must reflect the original preference");
    await page.waitForFunction(hidden => {
      const rail = document.querySelector('.app-ad-rail [data-placement="desktop_rail"] ins');
      return hidden ? !document.querySelector(".app-ad-rail,.app-bottom-anchor-ad,.ad[data-placement]") : !!rail;
    }, { timeout: 20000 }, hidden);
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.equal((await context.cookies()).find(c => c.name === "HIDE_ADS")?.value,
      String(hidden), "Hydration must not write back the stale preference");
    if (hidden) {
      assert.equal(await page.evaluate(() =>
        !!document.querySelector('script[src*="adsbygoogle.js"]') || !!window.adsbygoogle?.length
      ), false, "Do not request ads while removing obsolete SSR placeholders");
    }
    assert.deepEqual(errors, []);
    console.log("Ad preference changed during load", path, hidden ? "hidden" : "visible");
  } finally {
    await context.close();
  }
}

async function main() {
  const browser = await puppeteer.launch({ headless: true });
  try {
    for (const hidden of [true, false]) await check(browser, "/list?full=1&lang=en", hidden);
  } finally {
    await browser.close();
  }
}
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });
module.exports = check;
