"use strict";

// Run separately against the disposable, isolated test-auth market used by
// list-priced-acceptance. All offers come from PostgreSQL, including on reload.
const assert = require("node:assert/strict");
const puppeteer = require("puppeteer");
const { mkdirSync } = require("node:fs");
const { join } = require("node:path");
const { createMarketFixture } = require("./list-market-fixture.cjs");
const { cleanupOwnedLists, finishCleanup } = require("./list-fixture-cleanup.cjs");

async function main() {
  const base = new URL(process.env.BASE_URL || "http://127.0.0.1:8080").origin;
  const browser = await puppeteer.launch({
    headless: true,
    args: process.env.E2E_BLOCK_EXTERNAL === "1"
      ? ["--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost"] : [],
  });
  const owner = Date.now();
  const errors = [];
  const ids = [];
  let market, originalError, client;
  // Keep one same-origin tab for API assertions and cleanup, even if a page
  // fails to navigate or we turn scripting off in the tab under test.
  const api = (method, route, data) => client.evaluate(async ({ method, route, data }) => {
    const response = await fetch(route, {
      method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(data),
    });
    const text = await response.text();
    let body;
    try { body = JSON.parse(text); } catch { body = text; }
    return { status: response.status, body };
  }, { method, route, data });
  async function checked(method, route, data) {
    const result = await api(method, route, data);
    assert.equal(result.status, 200, method + " " + route + ": " + JSON.stringify(result.body));
    return result.body;
  }
  async function stock(id) {
    const [, rows] = await checked("GET", "/api/v1/list/" + id + "/listings");
    assert(rows.length, "the list should have rows");
    for (const [row, offers] of rows) market.assertStock(offers, row.item_id);
  }
  async function create(rows) {
    const name = "Travel " + market.token + " " + ids.length;
    await checked("POST", "/api/v1/list/create", { name, wdr_filter: { Region: market.region.id } });
    const list = (await checked("GET", "/api/v1/list")).find(entry => entry.list.name === name)?.list;
    assert(list?.id, "created account list");
    ids.push(list.id);
    for (const [hq, quantity, acquired = 0, item_id = 5056] of rows) {
      await checked("POST", "/api/v1/list/" + list.id + "/add/item", {
        id: 0, list_id: list.id, item_id, hq, quantity, acquired, target_price: 12,
      });
    }
    await stock(list.id);
    return list;
  }

  try {
    const page = await browser.newPage();
    const timeout = Number(process.env.TIMEOUT_MS || 90000);
    const artifacts = join(__dirname, "artifacts", "topcoat-priced-shopping");
    mkdirSync(artifacts, { recursive: true });
    client = await browser.newPage();
    page.on("dialog", dialog => dialog.type() === "beforeunload" ? dialog.accept() : dialog.dismiss());
    for (const tab of [client, page]) {
      tab.setDefaultTimeout(timeout);
      tab.on("pageerror", error => errors.push(String(error)));
    }
    const setCookie = (name, value) => page.setCookie({ name, value, url: base, path: "/" });
    await setCookie("TOPCOAT", "1");
    await setCookie("HIDE_ADS", "true");
    await setCookie("theme_mode", "dark");
    await setCookie("i18n_pref_locale", "en");
    const auth = await client.goto(base + "/test/login?user_id=" + owner +
      "&username=Trip" + owner + "&redirect=/list", { waitUntil: "domcontentloaded" });
    assert(auth.ok(), "test-auth login is required");
    market = await createMarketFixture(api, await checked("GET", "/api/v1/world_data"));
    const [a, b, c] = market.manifest.worlds;
    const other = market.region.datacenters.find(dc => dc.id === c.datacenter_id);
    assert.equal(a.datacenter_id, b.datacenter_id);
    assert.notEqual(a.datacenter_id, c.datacenter_id);
    await setCookie("HOME_WORLD", b.name);
    await page.bringToFront();
    const list = await create([[null, 4], [true, 2], [false, 2]]);
    const path = "/list/" + list.id;
    const exclude = "excluded-worlds=" + a.id;
    const excludeDC = "excluded-datacenters=" + encodeURIComponent(other.name);
    const scenarios = [
      ["", 121, 0, [a, b, c]],
      [exclude, 136, 1, [b, c]],
      [excludeDC, 96, 1, [a, b]],
      ["travel=world", 36, 5, [b]],
      ["travel=dc", 96, 1, [a, b]],
      ["travel=dc&" + exclude, 36, 5, [b]],
      ["travel=world&excluded-worlds=" + b.id, null, 8, []],
    ];
    async function load(url) {
      const response = await page.goto(base + url, { waitUntil: "domcontentloaded" });
      assert(response.ok(), url + " returned " + response.status());
    }
    async function summary(total, missing, locations, required = 8, acquired = 0) {
      if (!await page.$("#tc-shopping")) {
        const state = await page.evaluate(() => ({ title: document.title, body: document.body.innerText.slice(-240) }));
        assert.fail("expected Topcoat Shop " + page.url() + " " + JSON.stringify(state));
      }
      const cart = await page.$eval("#tc-shopping .tc-cart", plate => {
        const text = selector => plate.querySelector(selector)?.textContent.trim() ?? null;
        return { done: text(".tc-cart-done"), left: text(".tc-cart-left"), total: text("strong .tc-gil"),
          short: text(".tc-cart-short"), headline: text("strong") };
      });
      const left = required - acquired;
      assert.equal(cart.done, acquired + " of " + required, page.url());
      if (left) {
        assert.equal(cart.left, String(left), page.url());
        assert.equal(cart.total, total === null ? null : String(total), page.url());
        // With nothing on sale the headline already says so.
        assert.equal(cart.short, missing && missing < left ? String(missing) : null, page.url());
        if (missing === left) assert.match(cart.headline, /none on sale/);
      } else {
        assert.equal(cart.headline, "Everything here is bought", page.url());
      }
      const lines = await page.$$eval(".tc-shopping-items [data-column=Estimate] .tc-gil", nodes =>
        nodes.map(n => Number(n.textContent)));
      assert.equal(lines.reduce((sum, n) => sum + n, 0), total ?? 0, "sum of row estimates");
      // One stop is named in the sentence. Several get a figure each.
      const single = await page.$$eval(".tc-cart .tc-stop", nodes => nodes.map(n => n.textContent.trim()));
      const stops = await page.$$eval(".tc-stops > div", nodes => nodes.map(n =>
        [...n.children].map(cell => cell.textContent.trim())));
      assert.deepEqual([...single, ...stops.map(row => row[0])].sort(), locations.map(w => w.name).sort(), "eligible stops");
      if (stops.length) {
        assert.equal(stops.reduce((sum, row) => sum + Number(row[1]), 0), total ?? 0);
        assert.equal(stops.reduce((sum, row) => sum + parseInt(row[2], 10), 0), left - missing);
      }
    }
    async function submit(selector) {
      // A live quote refresh can replace the trip at the same address.
      if (page.isJavaScriptEnabled()) {
        return require("./topcoat-follow.cjs").landed(page, () => page.click(selector), selector);
      }
      const [response] = await Promise.all([
        page.waitForNavigation({ waitUntil: "domcontentloaded" }), page.click(selector),
      ]);
      assert(response?.ok(), selector + " must navigate");
    }
    const current = () => new URL(page.url()).searchParams;
    await require("./topcoat-locked-trips.cjs")({page, create, load, checked, market, owner, artifacts});
    await page.setJavaScriptEnabled(false);
    await page.setViewport({ width: 1280, height: 900 });
    for (const [query, total, missing, locations] of scenarios) {
      await load(path + (query ? "?" + query : ""));
      await summary(total, missing, locations);
      const subscriptions = await page.$eval("#tc-list-watch", node => node.dataset.prices);
      if (query === "travel=world") assert(subscriptions.includes('"World":' + b.id));
      if (!locations.length) {
        assert.equal(subscriptions, "");
        assert.match(await page.$eval(".tc-trip [role=status]", n => n.textContent), /No worlds/);
      }
    }
    await load(path);
    const costs = await page.$$eval(".tc-shopping-items [data-column=Estimate] .tc-gil", nodes =>
      nodes.map(n => Number(n.textContent)).sort((l, r) => l - r));
    assert.deepEqual(costs, [20, 40, 61], "HQ, NQ and either-quality orders share one book");
    assert.equal(await page.$$eval(".tc-target-chart", nodes => nodes.length), 3);
    assert.match(await page.$eval(".tc-shopping-items", n => n.textContent), /under target/);
    assert.match(await page.$eval(".tc-shopping-items", n => n.textContent), /over target/);
    await page.click(".tc-to-items");
    await page.waitForFunction(() => location.hash === "#tc-shopping-rows" &&
      document.activeElement === document.querySelector("#tc-shopping-rows"));
    console.log("[PASS] Server estimates, shared stack allocation, price targets, travel scopes and native item jump");

    const routeResults = new Map();
    for (const [i, [query, estimate]] of scenarios.entries()) {
      await load(path + (query ? "?" + query : ""));
      await submit(".tc-route-link a");
      assert.equal(current().get("mode"), "routes");
      assert(await page.$("#tc-route-results"), "results must stream and be readable without scripts");
      assert(await page.$('#tc-shopping a[href*="full=1"][href*="mode=shop"][href*="buy=true"]'));
      const classicTrip = new URL(await page.$eval('.tc-tools .tc-mode', a => a.href));
      assert.equal(classicTrip.searchParams.get("full"), "1");
      assert.equal(classicTrip.searchParams.get("buy"), "true");
      for (const [key, value] of new URLSearchParams(query)) {
        assert.equal(classicTrip.searchParams.get(key), value, "Classic trip should keep "+key);
      }
      const header = await page.$$eval("#tc-route-results .tc-stats dd:not(.tc-delta)", nodes => nodes.map(n => n.textContent.trim()));
      assert.equal(header[1], estimate === null ? "No supply" : String(estimate));
      const cards = await page.$$eval("details.tc-route", nodes => nodes.map(card => {
        const parts = [...card.querySelector(".tc-route-totals").children].map(n => n.textContent);
        const stacks = [...card.querySelectorAll(".tc-stack-orders tbody tr")].map(row => {
          const count = row.querySelector('[data-column="Stacks × units"]').textContent.split(" × ").map(Number);
          const unit = Number(row.querySelector('[data-column="Per unit"] .tc-gil').textContent);
          const cost = Number(row.querySelector('[data-column="Total"] .tc-gil').textContent);
          return { paid: cost, calculated: count[0] * count[1] * unit, units: count[0] * count[1] };
        });
        return {
          cost: Number(parts[0]), extra: parseInt(parts[2], 10),
          missing: parts[3] === "Complete" ? 0 : parseInt(parts[3], 10),
          names: [...card.querySelectorAll(".tc-title h3")].map(node => node.textContent),
          stacks, open: card.open,
        };
      }));
      if (estimate === null) {
        assert.deepEqual(cards, []);
        assert.match(await page.$eval("#tc-route-results", n => n.textContent), /No matching stacks/);
        continue;
      }
      const [price, extra, missing] = [
        [160, 0, 0], [136, 3, 4], [96, 0, 1], [36, 1, 6], [96, 0, 1], [36, 1, 6],
      ][i];
      assert.equal(header[2], String(price), query);
      assert.equal(header[3], String(extra), query);
      assert.equal(cards[0]?.missing, missing, query);
      assert(cards[0].open && cards.slice(1).every(card => !card.open));
      routeResults.set(query, cards.map(card => {
        const { cost, extra, missing, names, stacks } = card;
        assert(stacks.every(s => s.paid === s.calculated));
        assert.equal(stacks.reduce((sum, row) => sum + row.paid, 0), cost);
        assert.equal(stacks.reduce((sum, row) => sum + row.units, 0), 8 - missing + extra);
        if (names.includes(b.name)) assert.equal(names[0], b.name, "home first");
        const worlds = names.map(name => market.manifest.worlds.find(w => w.name === name).id).sort((x, y) => x - y).join(",");
        return { cost, missing, worlds };
      }));
      if (!query) {
        assert.match(await page.$eval("#tc-route-results .tc-stats", n => n.textContent), /39 over unit estimate/);
        const plan = await page.$(".tc-route[open] .tc-stack-orders");
        assert(plan);
        for (const width of [320, 390, 1280]) {
          await page.setViewport({ width, height: 820 });
          assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1 &&
            [...document.querySelectorAll("#tc-route-results .tc-route[open] .tc-scroll")].every(t => t.scrollWidth <= t.clientWidth + 2)),
          "trip and stack quantities fit at " + width);
        }
      }
      await submit(".tc-route[open] .tc-check-row");
      assert(current().has("review"));
      for (const [key, value] of new URLSearchParams(query)) assert.equal(current().get(key), value);
      assert.equal(await page.$$eval(".tc-shopping-items tbody tr", rows => rows.length), 1);
    }
    console.log("[PASS] Whole-stack costs, surplus, missing units, home-first stops, reviews and phone layouts");


    for (const width of [390, 320]) {
      await page.setViewport({ width, height: 810 });
      await load(path + "?remaining=1");
      await page.click("#tc-travel summary");
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        "open travel filters must fit at " + width);
      await page.select("#tc-travel select", "dc");
      await page.click('#tc-travel input[name="excluded-worlds"][value="' + a.id + '"]');
      await page.click('#tc-travel input[name="excluded-worlds"][value="' + c.id + '"]');
      await submit("#tc-travel button");
      assert.equal(current().get("remaining"), "1");
      assert.deepEqual(current().getAll("excluded-worlds").map(Number).sort(), [a.id, c.id].sort());
      await summary(36, 5, [b]);
      const rows = await page.$$eval("#tc-shopping-rows tbody tr", nodes => nodes.map(row => [
        row.querySelector('.tc-grade')?.textContent.trim() ?? "Any",
        row.querySelector('.tc-list-choice > a').href,
      ]));
      assert.deepEqual(rows.map(([quality]) => quality).sort(), ["Any", "HQ", "NQ"]);
      for (const [quality, href] of rows) {
        const choice = new URL(href).searchParams;
        assert.equal(choice.get("quality"), quality === "Any" ? null : quality.toLowerCase());
        assert.deepEqual(choice.get("exclude-worlds"), new URL(rows[0][1]).searchParams.get("exclude-worlds"));
      }
      const links = await page.$$eval(".tc-plan, .tc-target-chart, #tc-shopping-rows .tc-list-choice > a",
        nodes => nodes.map(n => n.href));
      assert(links.some(href => href.includes("view=basket")), "link to whole stacks");
      assert(links.some(href => href.includes("view=overlay")), "link to target history");
      for (const href of links) {
        const omitted = new URL(href).searchParams.get("exclude-worlds").split(",").map(Number);
        assert(omitted.includes(a.id) && omitted.includes(c.id) && !omitted.includes(b.id), href);
      }
      await page.click("#tc-travel summary");
      await submit("#tc-travel .tc-controls a");
      await summary(121, 0, [a, b, c]);
      assert.equal(current().get("remaining"), "1");
      assert(!current().has("travel") && !current().has("excluded-worlds"));
    }
    await load(path + "?excluded-datacenters=" + encodeURIComponent('Old & <i id="untrusted">'));
    await summary(null, 8, []);
    assert.equal(await page.$("#untrusted"), null);
    assert.match(await page.$eval(".tc-trip [role=status]", n => n.textContent), /Unknown data center/);
    await page.deleteCookie({ url: base, name: "HOME_WORLD" });
    await load(path + "?travel=world");
    await summary(null, 8, []);
    assert.match(await page.$eval(".tc-trip [role=status]", n => n.textContent), /Set a home world/);
    await setCookie("HOME_WORLD", b.name);
    console.log("[PASS] Narrow phone filters, repeated fields, fallback guidance and linked item exclusions");

    await page.setViewport({ width: 1280, height: 900 });
    await load(path + "?travel=dc&" + exclude);
    for (const mode of ["build", "craft", "activity", "shop"]) {
      await submit('.tc-tabs a[href*="mode=' + mode + '"]');
      assert.equal(current().get("travel"), "dc", mode);
      assert.equal(current().get("excluded-worlds"), String(a.id), mode);
      if (mode === "build") {
        await page.click(".tc-list-settings summary");
        await page.focus('#tc-list-settings [name="name"]');
        await page.keyboard.press("End");
        await page.keyboard.type(" updated");
        await submit("#tc-list-settings button[type=submit]");
        assert.equal(current().get("status"), "saved");
        assert.equal(current().get("travel"), "dc");
        assert.equal(current().get("excluded-worlds"), String(a.id));
      }
    }
    await summary(36, 5, [b]);
    const after = (await checked("GET", "/api/v1/list")).find(entry => entry.list.id === list.id).list;
    assert.deepEqual(after.wdr_filter, { Region: market.region.id }, "never write local limits to the shared list");
    assert.equal(after.name, list.name + " updated");
    await page.setJavaScriptEnabled(true);
    async function classicTrips(listPath, query, total, missing) {
      console.log("[classic] " + (query || "unrestricted"));
      await load(listPath + "?full=1&mode=build&" + query);
      const expected = String(total) + " gil";
      try {
        await page.waitForFunction((expected, incomplete) => {
          const node = document.querySelector('[data-testid="list-estimate-total"]');
          return node?.textContent === expected && node.dataset.incomplete === String(incomplete);
        }, {}, expected, missing > 0);
      } catch (cause) {
        const status = await page.$$eval('[data-testid^="list-estimate-"]', nodes => nodes.map(n => n.textContent));
        throw new Error("Classic renderer " + query + " expected " + expected + ", saw " + JSON.stringify(status), { cause });
      }
      await page.click('[data-testid="guest-shop-mode"]');
      const change = '[data-testid="shop-change-route"][aria-expanded=false]';
      if (await page.$(change)) await page.click(change);
      await page.waitForSelector('[data-testid="shop-route-option"]');
      return page.$$eval('[data-testid="shop-route-option"]', nodes => nodes.map(n => ({
        cost: Number(n.dataset.routeCost), missing: Number(n.dataset.routeMissing), worlds: n.dataset.routeWorlds,
      })).filter(row => row.worlds).reverse());
    }
    for (const [query, total, missing] of scenarios.slice(0, -1)) {
      const classic = await classicTrips(path, query, total, missing);
      assert.deepEqual(routeResults.get(query), classic, "whole-stack route comparison " + query);
    }
    console.log("[PASS] Tabs, settings save and direct agreement with all hydrated classic totals and routes");

    const single = await create([[null, 5]]);
    const accessibility = [];
    await page.emulateMediaFeatures([{ name: "prefers-reduced-motion", value: "reduce" }]);
    async function checkPanels(url, disclosure, closed, opened) {
      await load(url);
      await page.waitForSelector(".tc-list-live .tc-online");
      await page.addScriptTag({ path: require.resolve("axe-core/axe.min.js") });
      for (const width of [1280, 640, 390, 320]) {
        await page.setViewport({ width, height: 900 });
        for (const detail of [false, true]) {
          const state = detail ? opened : closed;
          const root = state === "routes" ? "#tc-route-results" : "#tc-shopping";
          for (const [mode, palette] of [["dark", "ultros"], ["light", "ishgard"]]) {
            // Previously a closed world table could keep white text when
            // switching to a light palette with reduced motion enabled.
            await page.$eval(disclosure, n => { n.open = false; });
            await page.select("#tc-theme-mode", mode);
            await page.select("#tc-theme-palette", palette);
            await page.waitForFunction((mode, palette) => document.documentElement.dataset.theme === mode &&
              document.documentElement.dataset.palette === palette, {}, mode, palette);
            if (detail) await page.$eval(disclosure, n => { n.open = true; });
            await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
            assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
              state + " overflows the " + width + "px viewport in " + mode + " mode");
            await page.screenshot({ path: join(artifacts, state + "-" + width + "-" + mode + ".png"), fullPage: true });
            const issues = await page.evaluate(async root => {
              const result = await window.axe.run(document.querySelector(root), {
                runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
              });
              return result.violations.map(v => [v.id, v.nodes.length, v.nodes[0].target[0], v.nodes[0].failureSummary]);
            }, root);
            if (issues.length) {
              console.error("Accessibility", state, width, mode, JSON.stringify(issues));
              accessibility.push({ state, width, mode, issues });
            }
          }
        }
      }
    }
    await checkPanels(path, ".tc-itinerary", "shopping", "by-world");
    await checkPanels(path + "?mode=routes", "#tc-travel", "routes", "travel");
    await page.setViewport({ width: 1280, height: 900 });
    await page.select("#tc-theme-mode", "dark");
    await page.select("#tc-theme-palette", "ultros");
    if (!accessibility.length) console.log("[PASS] Shop, world estimates, travel and trip accessibility at four widths in both themes");
    // Observe the real subscription without changing WebSocket or injecting
    // messages. The test server publishes its own committed fixture rows.
    const network = await page.createCDPSession();
    await network.send("Network.enable");
    const events = [];
    network.on("Network.webSocketFrameReceived", ({ response }) => {
      if (response.opcode !== 1) return;
      let message;
      try { message = JSON.parse(response.payloadData); } catch { return; }
      const event = message.SubscriptionEvent;
      const listing = event?.event?.Listings;
      if (event?.subscription_id === 2 && listing) {
        const [kind, row] = Object.entries(listing)[0];
        events.push({ kind, item: row.item_id, world: row.world_id });
      }
    });
    const quoteUrl = "/list/" + single.id + "?mode=routes";
    await load(quoteUrl);
    await page.waitForSelector(".tc-list-live .tc-online");
    const amount = () => page.$eval("#tc-route-results .tc-stats div:nth-child(3) dd", n => n.textContent);
    assert.equal(await amount(), "56");
    await market.set("changed", { notify: true });
    await stock(single.id);
    await page.waitForSelector("#tc-quote-change", { visible: true, timeout: 15000 });
    assert.deepEqual(events, [{ kind: "Updated", item: 5056, world: a.id }]);
    assert.equal(await amount(), "56", "the trip must remain stable during price review");
    await submit("#tc-quote-change a");
    assert.equal(await amount(), "76", "reprice from the current book");
    console.log("[PASS] Market notification leaves the comparison intact until explicit refresh");

    // The changed NQ 2-stack now costs 60. Taking the cheaper NQ 3-stack
    // for that row would strand the either-quality order in the home DC,
    // or send us to a second DC for a 100-gil stack. Swap them instead.
    const mixed = await create([[false, 2], [true, 2], [null, 3]]);
    const mixedPath = "/list/" + mixed.id;
    for (const [query, units, stops] of [["travel=dc", 136, [a, b]], ["travel=scope", 126, [a, b, c]]]) {
      await load(mixedPath + "?" + query);
      await summary(units, 0, stops, 7);
      await submit(".tc-route-link a");
      const header = await page.$$eval("#tc-route-results .tc-stats dd:not(.tc-delta)", nodes => nodes.map(n => n.textContent));
      assert.deepEqual(header, ["7", String(units), "136", "0"]);
      const first = ".tc-route[open]";
      assert.match(await page.$eval(first + " .tc-route-totals", n => n.textContent), /Complete/);
      const orders = await page.$$eval(first + " .tc-stack-orders tbody tr", nodes => nodes.map(n => [
        n.querySelector(".tc-check-row").textContent.split(" for ")[0].trim(),
        n.querySelector('[data-column="Stacks × units"]').textContent,
        n.querySelector('[data-column="Total"] .tc-gil').textContent,
      ]));
      assert.deepEqual(orders.sort(), [
        ["Review count · HQ", "1 × 2", "40"],
        ["Review count · NQ", "1 × 2", "60"],
        ["Review count · any quality", "1 × 3", "36"],
      ]);
      const [best] = await classicTrips(mixedPath, query, units, 0);
      assert.deepEqual(best, { cost: 136, missing: 0, worlds: [a.id, b.id].sort((x, y) => x - y).join(",") });
    }
    console.log("[PASS] Mixed orders fill all seven units in the home DC for 136 gil on both renderers");

    // A and B share a DC. Excluding only A must still allow B as well as C.
    // Remove A's two stacks first, then B's. Receipt of B is a barrier for
    // both preceding changes on the same ordered subscription.
    await market.set("baseline");
    await load("/list/" + single.id + "?" + exclude);
    await page.waitForSelector(".tc-list-live .tc-online");
    await summary(86, 0, [b, c], 5);
    events.length = 0;
    for (const world of [a, a, b]) {
      assert.equal(market.manifest.listings[0].world_id, world.id);
      await market.set("disappeared", { notify: true });
    }
    await page.waitForFunction(() =>
      document.querySelector("#tc-shopping .tc-cart strong .tc-gil")?.textContent.trim() === "100",
    { timeout: 15000 });
    assert.deepEqual(events, [{ kind: "Removed", item: 5056, world: b.id }]);
    await stock(single.id);
    await summary(100, 1, [c], 5);
    await network.detach();
    console.log("[PASS] Real socket ignores excluded worlds and reprices Shop for an eligible removal");

    await market.set("baseline");
    await load("/item/" + encodeURIComponent(a.name) + "/5056?quality=nq");
    const unit = "#listings tbody tr .tc-price";
    assert.equal(await page.$eval(unit, n => n.textContent), "10");
    await page.waitForSelector("#tc-live-toggle", { visible: true });
    await page.click("#tc-live-toggle");
    await page.waitForFunction(() => document.querySelector("#tc-live-status")?.textContent.startsWith("Live · "),
      { timeout: 15000 });
    const chart = await page.waitForSelector("#tc-market-series");
    // The two events must replace the offer book without resetting the
    // sales chart or allowing an HQ listing through the NQ filter.
    await market.set("changed", { notify: true });
    await page.waitForFunction(selector => document.querySelector(selector)?.textContent === "30",
      { timeout: 15000 }, unit);
    await market.set("disappeared", { notify: true });
    await page.waitForFunction(() => document.querySelector("#listings")?.textContent.includes("No matching records"),
      { timeout: 15000 });
    assert.equal(await page.$(unit), null);
    assert(await chart.evaluate(n => n.isConnected), "listing events should leave history untouched");
    assert.equal(current().get("quality"), "nq");
    await page.click("#tc-live-toggle");
    console.log("[PASS] Item price and disappearance follow the server while NQ and history stay in place");
    for (const [scenario, total, missing, stops] of [
      ["baseline", 56, 0, [a, b]], ["partial", 20, 3, [a]], ["empty", null, 5, []],
      ["baseline", 56, 0, [a, b]], ["changed", 76, 0, [a, b]], ["disappeared", 76, 0, [a, b]],
    ]) {
      await market.set(scenario);
      await stock(single.id);
      await load("/list/" + single.id);
      await summary(total, missing, stops, 5);
    }
    await market.set("baseline");
    for (const [row, total, missing, acquired] of [
      [[null, 5, 5], 0, 0, 5], [[null, 5, 0, 5057], null, 5, 0],
    ]) {
      const entry = await create([row]);
      await load("/list/" + entry.id);
      await summary(total, missing, [], 5, acquired);
    }
    await stock(list.id);
    await load(path + "?travel=world");
    await page.waitForSelector("#tc-copy-start:not([hidden])");
    await page.click("#tc-copy-start");
    assert.match(await page.$eval("#tc-copy", n => n.textContent), /Travel settings stay in this link/);
    await page.click("#tc-copy [data-cancel]");
    await summary(36, 5, [b]);
    // The queue holds a count, never the trip or a price. Refresh must use
    // the current tab's home world and the latest stock when we reconnect.
    await load("/list/" + single.id + "?travel=world");
    await page.waitForSelector(".tc-list-live .tc-online");
    const field = 'form.tc-progress[data-item="5056"] input';
    await page.waitForSelector(field, { visible: true });
    await summary(36, 2, [b], 5);
    await page.setOfflineMode(true);
    try {
      await page.waitForFunction(selector => !navigator.onLine &&
        document.querySelector(selector)?.form.querySelector("button").textContent === "Save offline", {}, field);
      await page.$eval(field, input => {
        input.value = "3";
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.form.requestSubmit();
      });
      await page.waitForSelector("#tc-pending-progress li", { visible: true });
      await summary(36, 2, [b], 5);
    } finally {
      await page.setOfflineMode(false);
    }
    await page.waitForFunction(() => document.querySelector("#tc-pending-progress")?.hidden &&
      document.querySelector("#tc-shopping .tc-cart-done")?.textContent.trim() === "3 of 5");
    await summary(24, 0, [b], 5, 3);
    assert.equal(current().get("travel"), "world");
    await page.reload({ waitUntil: "domcontentloaded" });
    await summary(24, 0, [b], 5, 3);
    await load("/list/" + single.id);
    await summary(20, 0, [a], 5, 3);
    console.log("[PASS] Offline count and reconnect keep the trip without changing the list market");
    assert.deepEqual(errors, []);
    assert.deepEqual(accessibility, [], "Travel fields and trip details must be accessible");
    console.log("[PASS] Partial, empty and changing supply, acquired units, unlisted rows and offline copy guidance");
  } catch (error) {
    originalError = error;
    throw error;
  } finally {
    await finishCleanup([
      async () => { if (ids.length) await cleanupOwnedLists(api, ids); },
      async () => { if (market) await market.cleanup(); },
      () => browser.close(),
    ], originalError);
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
