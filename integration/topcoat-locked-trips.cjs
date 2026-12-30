"use strict";
// Part of the isolated priced shopping suite. Use a separate cart so its
// receipts and cleanup never affect the baseline comparison with Classic.
const assert = require("node:assert/strict");
const { join } = require("node:path");

module.exports = async function trips({ page, create, load, checked, market, owner, artifacts }) {
  const list = await create([[null, 5]]);
  const [away, home] = market.manifest.worlds;
  const path = "/list/" + list.id + "?mode=routes&travel=dc";
  const row = async () => (await checked("GET", "/api/v1/list/" + list.id))[1][0];
  const panel = "#tc-active-trip";
  const undo = ".tc-trip-actions button:first-child";
  const pop = ".tc-trip-actions button:nth-child(2)";
  const review = ".tc-trip-actions button:nth-child(3)";
  const buy = ".tc-trip-order button[type=submit]";
  const stops = ".tc-trip-nav button";
  const previous = ".tc-trip-preview > button";
  const use = ".tc-trip-preview [open] [data-lock-trip]";
  async function layout(selector, width, mode, file) {
    await page.setViewport({ width, height: 860 });
    await page.select("#tc-theme-mode", mode);
    await page.waitForFunction(mode => document.documentElement.dataset.theme === mode, {}, mode);
    await page.screenshot({ path: join(artifacts, file + "-" + width + "-" + mode + ".png"), fullPage: true });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), file + " overflow at " + width);
    assert(await page.$$eval("#dl-trips .tc-trip-stops label", labels =>
      labels.every(label => label.offsetHeight < 80 && label.querySelector("input").offsetWidth <= 24)),
    "travel choices render as readable rows at " + width);
    const issues = await page.evaluate(async selector => (await window.axe.run(document.querySelector(selector), {
      runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
    })).violations.map(v => [v.id, v.nodes[0].target, v.nodes[0].failureSummary]), selector);
    assert.deepEqual(issues, [], file + " accessibility at " + width + " " + JSON.stringify(issues));
  }
  const themes = [[1280, "dark"], [390, "dark"], [320, "light"]];
  const count = async n => {
    await page.waitForFunction(n => JSON.parse(document.querySelector("#tc-trip-data").dataset.rows)[0][4] === n, {}, n);
    assert.equal((await row()).acquired ?? 0, n);
  };
  const total = () => page.$eval(panel + " > .tc-title .tc-gil", n => n.textContent);
  const quotes = [];
  const watch = req => {
    const args = require("./topcoat-shard.cjs").args(req, "list/itinerary");
    if (args && args[0].startsWith("/list/" + list.id + "?")) quotes.push(JSON.parse(args[1]).skip);
  };
  page.on("request", watch);
  await page.setViewport({ width: 1280, height: 900 });
  // Classic bookmarks must mount the same live repricing controls as Routes.
  await load("/list/" + list.id + "?buy=true&travel=dc");
  assert(await page.$("#tc-reprice"));
  await page.waitForSelector(".tc-list-live .tc-online");
  const lock = ".tc-route[open] [data-lock-trip]";
  await page.waitForSelector(lock, { visible: true });
  const first = await page.$eval(".tc-route[open] tr[data-stacks]", n => n.dataset.stacks);
  await page.focus(lock);
  await page.keyboard.press("Enter");
  await page.waitForSelector(panel, { visible: true });
  assert.equal(await page.evaluate(() => document.activeElement === document.querySelector("#tc-active-trip h2")), true);
  assert.equal(await total(), "56");
  assert.deepEqual(await page.$$eval(stops, rows => rows.map(n => n.firstChild.textContent)), [home.name, away.name]);
  await page.click(stops + ":last-child");
  assert(await page.$(buy + ":disabled"), "cannot skip a row’s first stack");
  await page.click(stops + ":first-child");

  await page.addScriptTag({ path: require.resolve("axe-core/axe.min.js") });
  for (const [width, mode] of themes) await layout(panel, width, mode, "locked");
  await page.setViewport({ width: 1280, height: 900 });
  await page.select("#tc-theme-mode", "dark");
  await page.click(".tc-trip-order button[type=button]");
  await page.click(review);
  await page.waitForSelector(previous, { visible: true });
  assert.deepEqual(quotes.at(-1), [first], "exclude an unavailable physical listing");
  assert.equal(await total(), "56");
  await page.click(previous);
  await page.click(".tc-trip-order button[type=button]");
  assert.equal((await row()).acquired ?? 0, 0, "marking unavailable never records a purchase");
  console.log("[PASS] Lock, world order, preview without adoption and accessible trip layout");

  const travel = "#tc-travel select";
  const before = page.url();
  await page.click("#tc-travel summary");
  await page.select(travel, "world");
  await page.click("#tc-travel button[type=submit]");
  await page.waitForSelector(use, {visible:true});
  assert.equal(await page.$eval(".tc-trip-preview [open] .tc-route-totals strong", n => n.textContent), "36");
  await page.click(previous);
  assert.equal(await total(), "56");
  assert.equal(page.url(), before, "Keep preserves the adopted policy and Classic bookmark");
  await page.click(review);
  await page.waitForSelector(use, {visible:true});

  // Exercise the regular companion fallback and its real cross-window callback.
  await page.evaluate(() => Object.defineProperty(window, "documentPictureInPicture", {value: undefined, configurable:true}));
  const opening = page.browser().waitForTarget(target => target.opener() === page.target(), {timeout:15000});
  await page.waitForSelector(pop + ":enabled");
  await page.click(pop);
  const popup = await (await opening).page();
  await popup.waitForSelector('[data-testid="companion-buy"]:enabled');
  await popup.$eval("input", n => { n.value = "1"; n.dispatchEvent(new Event("input")); });
  await popup.click('[data-testid="companion-buy"]');
  await popup.waitForSelector('[data-testid="companion-undo"]:enabled');
  assert.equal((await row()).acquired, 1);
  await popup.close();
  await page.bringToFront();
  await count(1);
  await page.waitForSelector(".tc-trip-preview[data-stale] [data-lock-trip]:enabled", {visible:true});
  assert.equal(await page.$eval(use, n => n.textContent), "Refresh proposal");
  assert.equal(await page.$eval(travel, n => n.value), "world", "the proposed limit survives count updates");
  await page.click(use);
  await page.waitForSelector(".tc-trip-preview:not([data-stale]):not([hidden])");
  assert.equal(await total(), "56", "refreshing a stale proposal leaves the recorded trip in place");
  assert.equal(page.url(), before);
  assert.deepEqual(quotes.at(-1), [first]);
  assert.equal(await page.$(use), null, "the only home stack was partially purchased");
  assert.equal(await page.$eval(".tc-trip-order input", n => n.value), "2");
  await page.click(undo);
  await count(0);
  await page.click(".tc-trip-preview[data-stale] > button:last-child:enabled");
  await page.waitForSelector(use, {visible:true});
  assert.deepEqual(quotes.at(-1), [], "undo refreshes the previous proposal without a spent home stack");
  await page.click(previous);
  await page.select(travel, "dc");
  await page.click("#tc-travel summary");
  assert.equal(await page.$eval(".tc-trip-order input", n => n.value), "3");
  console.log("[PASS] Companion purchase, count-only update and guarded undo");

  await page.click(".tc-list-live button");
  await page.waitForFunction(() => document.querySelector(".tc-list-live button").textContent === "Resume");
  await page.click(buy);
  await count(3);
  await page.click(review);
  await page.waitForSelector(previous, {visible:true});
  await page.click(previous);
  await page.click(undo);
  await count(0);
  assert.equal(await page.$eval(".tc-list-live button", n => n.textContent), "Resume");
  await page.click(".tc-list-live button");
  await page.waitForSelector(".tc-list-live .tc-online");
  console.log("[PASS] Pausing live prices still permits one-off confirmations, review and undo");

  await page.setOfflineMode(true);
  try {
    await page.waitForFunction(() => !navigator.onLine);
    await page.$eval(".tc-trip-order input", n => {
      n.value = "1"; n.dispatchEvent(new Event("input", {bubbles:true})); n.form.requestSubmit();
    });
    await page.waitForSelector(buy + ":enabled");
    await page.click(buy);
    await page.waitForSelector(".tc-trip-line[data-state=done]");
    await page.click(undo);
    await page.waitForSelector(buy + ":enabled");
    await page.click(buy);
    await page.waitForSelector(".tc-trip-line[data-state=done]");
    const drafts = await page.evaluate(() => Object.keys(localStorage).filter(k => k.startsWith("ultros.shopping-progress."))
      .map(k => JSON.parse(localStorage.getItem(k))));
    assert.equal(drafts.length, 1);
    assert.equal(drafts[0].expected, 0);
    assert.equal(drafts[0].body.acquired, 3);
    assert.deepEqual(Object.keys(drafts[0].body).sort(), ["acquired","hq","id","item_id","list_id","quantity"]);
    assert.equal((await row()).acquired ?? 0, 0);
  } finally { await page.setOfflineMode(false); }
  await count(3);
  await page.waitForSelector("#tc-pending-progress[hidden]");
  await page.click(panel + " > button");
  assert.match(await page.$eval(panel + " h2", n => n.textContent), /Stop 2 of 2/);
  await page.click("#tc-travel summary");
  await page.select(travel, "scope");
  await page.click(`#tc-travel input[name="excluded-worlds"][value="${home.id}"]`);
  await page.click(review);
  await page.waitForSelector(use, { visible: true });
  assert.deepEqual(quotes.at(-1), [first], "a purchased stack is not recommended again");
  assert.equal(await total(), "56");
  assert.equal(await page.$eval(".tc-trip-preview [open] .tc-route-totals strong", n => n.textContent), "20");
  await market.set("changed", { notify:true });
  await page.waitForFunction(() => document.querySelector("#tc-active-trip > .tc-note").textContent.includes("Market activity"));
  await page.click(use);
  await page.waitForFunction(() => document.querySelector(".tc-trip-status").textContent.includes("Prices or stacks changed"));
  assert.equal(await total(), "56", "never silently replace a route under review");
  await page.click(use);
  await page.waitForSelector(".tc-trip-preview[hidden]");
  await page.waitForFunction(id => document.querySelector("#tc-shopping").dataset.trip === "&excluded-worlds=" + id, {}, home.id);
  const adopted = new URL(page.url()).searchParams;
  assert.equal(adopted.get("buy"), "true");
  assert.equal(adopted.get("travel"), null);
  assert.equal(adopted.get("excluded-worlds"), String(home.id));
  assert.equal(await total(), "40");
  await page.click(buy);
  await count(5);
  assert.match(await page.$eval(panel + " > p", n => n.textContent), /Trip complete/);
  await page.click(undo);
  await count(3);
  // The original three units came from two offline purchases of one stack.
  await page.click(undo);
  await count(1);
  await page.click(undo);
  await count(0);
  await page.click(review);
  await page.waitForSelector(previous, {visible:true});
  assert.deepEqual(quotes.at(-1), [], "undo across adoption releases the old physical listing");
  await page.click(previous);
  console.log("[PASS] Offline receipts, reprice, stale quote review, adoption and completion");

  const item = await row();
  await checked("POST", "/api/v1/list/item/edit?viewer=" + owner, {...item,quantity:7});
  await page.waitForFunction(() => JSON.parse(document.querySelector("#tc-trip-data").dataset.rows)[0][3] === 7);
  await page.waitForSelector(".tc-trip-line[data-state=changed]");
  assert.equal(await page.$(buy), null);
  assert(await page.$(undo + ":disabled"));
  await checked("DELETE", "/api/v1/list/" + list.id + "/delete");
  await page.waitForSelector("#tc-active-trip[hidden]");
  assert.equal(await page.$eval(panel + " .tc-trip-lines", el => el.textContent), "");
  page.off("request", watch);
  await market.set("baseline");
  console.log("[PASS] Shared edits invalidate stale stacks and list removal clears the locked view");

  // Without a socket, an offline receipt must still compare against the
  // confirmed shared count. A second change during review needs a new choice.
  const shared = await create([[null, 5]]);
  const noSocket = await page.evaluateOnNewDocument(() => {
    Object.defineProperty(window,"WebSocket",{value:undefined,configurable:true});
  });
  const sharedPath = "/list/" + shared.id + "?mode=routes&travel=dc";
  await load(sharedPath);
  await page.removeScriptToEvaluateOnNewDocument(noSocket.identifier);
  await page.waitForSelector(lock,{visible:true});
  await page.click(lock);
  await page.waitForSelector(buy,{visible:true});
  const getShared = async () => (await checked("GET","/api/v1/list/"+shared.id))[1][0];
  const updateShared = async acquired => checked("POST", "/api/v1/list/item/edit?viewer="+owner,
    {...await getShared(),acquired});
  const purchase = await page.waitForSelector(buy + ":enabled");
  await purchase.focus();
  await page.setOfflineMode(true);
  try {
    await page.waitForSelector(review + ":disabled");
    assert.ok(await purchase.evaluate(el => !navigator.onLine && el.isConnected && document.activeElement === el),
      "losing the network must keep an unchanged purchase control mounted and focused");
    await purchase.click();
    await page.waitForSelector(".tc-trip-line[data-state=done]");
    await updateShared(1);
  } finally { await page.setOfflineMode(false); }
  const resolve = "#tc-pending-progress [data-resolve]";
  const conflict = async expected => page.waitForFunction(expected =>
    document.querySelector("#tc-pending-progress [data-resolve]:enabled")?.getAttribute("aria-label").endsWith("instead of "+expected),
    {},expected);
  await conflict(1);
  await updateShared(2);
  await page.click(resolve);
  await conflict(2);
  assert.equal((await getShared()).acquired,2,"another edit is never silently overwritten");
  await page.click(resolve);
  await page.waitForSelector("#tc-pending-progress[hidden]");
  await page.waitForSelector(".tc-trip-line[data-state=done]");
  assert.equal((await getShared()).acquired,3);
  assert.equal(page.url(),new URL(sharedPath,page.url()).href);
  await page.click(review);
  await page.waitForSelector(use,{visible:true});
  await page.click(".tc-trip-actions button:last-child");
  await page.waitForSelector(lock,{visible:true});
  assert.equal(await page.$(panel + ":not([hidden])"), null);
  console.log("[PASS] Offline conflicts, stale resolutions and deliberate trip exit without WebSockets");

  // The quote itself is private. Neither a saved plan nor a cached
  // permission lets another viewer use an old page as a price oracle.
  const context = await page.browser().createBrowserContext();
  try {
    const member = await context.newPage();
    const memberId = owner + 1;
    const url = new URL(page.url()).origin;
    const errors = [];
    member.on("pageerror",error => errors.push(error.message));
    await member.setCookie(...Object.entries({TOPCOAT:"1",HOME_WORLD:home.name,HIDE_ADS:"true",i18n_pref_locale:"en"})
      .map(([name,value]) => ({name,value,url})));
    const login = await member.goto(url + "/test/login?user_id=" + memberId +
      "&username=TripMember" + memberId + "&redirect=/list",{waitUntil:"domcontentloaded"});
    assert(login.ok());
    const sharePath = "/api/v1/list/" + shared.id + "/share/user";
    const grant = permission => checked("POST",sharePath,{user_id:memberId,permission});
    await grant("Write");
    await member.goto(url + sharedPath,{waitUntil:"domcontentloaded"});
    await member.waitForSelector(".tc-list-live .tc-online");
    await member.waitForSelector(lock,{visible:true});
    // The fixed mobile bar can cover the button's center at 800 × 600
    // even when Puppeteer considers the entire button in the viewport.
    await member.$eval(lock, button => button.scrollIntoView({block:"center", behavior:"instant"}));
    await member.click(lock);
    await member.waitForSelector(buy+":enabled");
    const version = await member.$eval("#tc-list-watch",n=>n.dataset.version);
    const request = (viewer,stamp,ids=[],proposed) => member.evaluate(async (id,viewer,stamp,ids,proposed) => {
      const result = await fetch("/market-beta/list/itinerary",{
        method:"POST",headers:{"Content-Type":"application/json","X-Topcoat-Identity":"A".repeat(22), Accept:"application/x-ndjson"},
        body:JSON.stringify({args:["/list/"+id+"?mode=routes&travel=dc",JSON.stringify({viewer:String(viewer),version:stamp,skip:ids,proposed})],signals:{}})
      });
      if (!result.ok) throw Error("Itinerary request failed");
      const {html}=await result.json();
      return html.match(/data-snapshot="([^"]+)"/)?.[1];
    },shared.id,viewer,stamp,ids,proposed);
    assert.equal(await request(memberId,version),"ready");
    const policy = {travel:"world","excluded-worlds":"","excluded-datacenters":""};
    assert.equal(await request(memberId,version,[],policy),"ready");
    assert.equal(await request(memberId,version,[],{...policy,travel:"anywhere"}),"invalid");
    assert.equal(await request(memberId,"old",[],policy),"changed");
    assert.equal(await request(owner,version,[],policy),"denied");
    assert.equal(await request(owner,version),"denied");
    assert.equal(await request(memberId,"old"),"changed");
    assert.equal(await request(memberId,version,["9223372036854775808"]),"invalid");
    await member.focus(".tc-trip-order input");
    await grant("Read");
    await member.waitForSelector("#tc-list-watch[data-editable=false]");
    assert.equal(await member.$(buy),null);
    assert.equal(await member.$eval(panel,n=>n.hidden),false,"a viewer can keep comparing");
    await grant("Write");
    await member.waitForSelector(buy+":enabled");
    await checked("DELETE",sharePath+"/"+memberId);
    await member.waitForSelector("#tc-active-trip[hidden]");
    assert.equal(await member.$eval(panel+" .tc-trip-lines",n=>n.childElementCount),0);
    assert.equal(await member.evaluate(name=>document.body.textContent.includes(name),shared.name),false);
    assert.equal(await request(memberId,version),"denied");
    assert.deepEqual(errors,[]);
    console.log("[PASS] Private quote checks, role downgrade, edit restoration and live trip revocation");
  } finally {
    await context.close();
    await page.bringToFront();
  }

  // A device list uses the same stock but must solve without ever submitting
  // a quantity, local id or receipt to the account API.
  const original = await create([[null, 5]]);
  await load("/list/" + original.id);
  await page.waitForSelector("#tc-copy-start", {visible:true});
  await page.click("#tc-copy-start");
  const writes = [];
  const assets = new Set();
  const observe = req => {
    const path = new URL(req.url()).pathname;
    if (/\/(?:workspace-(?:device-)?trip\.js|device_trips(?:\.js|_bg\.wasm))$/.test(path)) assets.add(path.split("/").at(-1));
    if (req.method() === "POST") writes.push([path, req.postData()]);
  };
  page.on("request", observe);
  await Promise.all([page.waitForNavigation({waitUntil:"domcontentloaded"}), page.click("#tc-copy [data-create]")]);
  await page.waitForSelector("#dl-compare", {visible:true});
  assert.deepEqual([...assets], [], "opening a device list does not load the planner");
  assert(!writes.some(([path]) => path === "/market-beta/device-stacks"));
  writes.length = 0;
  await page.click("#dl-compare");
  const ready = async () => {
    await page.waitForFunction(() => document.querySelector("#dl-trips [data-lock-trip]") ||
      document.querySelector("#dl-trips [role=status]")?.textContent.includes("Couldn’t"));
    assert(await page.$("#dl-trips [data-lock-trip]"), await page.$eval("#dl-trips", n => n.textContent));
  };
  await ready();
  assert(assets.has("device_trips_bg.wasm"), "load the separate route solver on request");
  await page.addScriptTag({ path: require.resolve("axe-core/axe.min.js") });
  await page.click("#dl-trips .tc-device-limits summary");
  for (const [width, mode] of themes) await layout("#dl-trips", width, mode, "device-compare");
  await page.click("#dl-trips .tc-device-limits summary");
  const cost = () => page.$eval("#dl-trips .tc-route[open] .tc-route-totals strong", n => n.textContent);
  assert.equal(await cost(), "56");
  await page.select("#dl-trips select","world");
  assert.equal(await page.$(lock), null, "an old quote cannot be adopted after a travel change");
  await page.click("#dl-trips form button:first-of-type");
  await ready();
  assert.equal(await cost(), "36");
  await page.select("#dl-trips select","dc");
  await page.click("#dl-trips form button:first-of-type");
  await ready();
  assert.equal(await cost(), "56");
  await page.click(lock);
  await page.waitForSelector(panel, { visible:true });
  for (const [width, mode] of themes) await layout(panel, width, mode, "device-locked");
  await page.select("#tc-theme-mode", "dark");
  await page.setViewport({width:390,height:844});
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth+1));
  await page.setOfflineMode(true);
  try {
    await page.waitForFunction(() => !navigator.onLine);
    await page.click(buy);
    await page.waitForFunction(() => document.querySelector("#dl-progress").textContent === "3 / 5");
    await page.waitForSelector(undo+":enabled");
    await page.click(undo);
    await page.waitForFunction(() => document.querySelector("#dl-progress").textContent === "0 / 5");
    await page.waitForSelector(buy+":enabled");
    await page.click(buy);
    await page.waitForFunction(() => document.querySelector("#dl-progress").textContent === "3 / 5");
  } finally { await page.setOfflineMode(false); }
  await page.waitForSelector(review+":enabled");
  await page.select("#dl-trips select","world");
  await page.click("#dl-trips button[type=submit]");
  await page.waitForSelector(previous,{visible:true});
  assert.equal(await page.$(use),null,"the private proposal excludes the purchased home stack");
  await page.click(previous);
  assert.equal(await total(),"56");
  await page.select("#dl-trips select","scope");
  await page.click(review);
  await page.waitForSelector(use, {visible:true});
  await page.click(undo);
  await page.waitForSelector(buy+":enabled");
  await page.click(buy);
  await page.waitForSelector(".tc-trip-preview[data-stale] [data-lock-trip]:enabled",{visible:true});
  await page.click(use);
  await page.waitForSelector(".tc-trip-preview:not([data-stale]) [data-lock-trip]:enabled",{visible:true});
  assert.equal(await total(), "56", "an identical refreshed device route still needs confirmation");
  await page.click(use);
  await page.waitForSelector(".tc-trip-preview[hidden]");
  assert.equal(await total(), "20");
  await page.click(buy);
  await page.waitForFunction(() => document.querySelector("#dl-progress").textContent === "5 / 5");
  await page.screenshot({path:join(artifacts,"device-locked-phone.png"),fullPage:true});
  page.off("request",observe);
  assert(writes.filter(([url])=>url==="/market-beta/device-stacks").length>=5, "observed the local solver’s market requests");
  for(const [url,raw] of writes){
    if(url==="/market-beta/notification-count"){
      assert.deepEqual(JSON.parse(raw),[String(owner)],"only the viewer ID may reach the inbox procedure");
      continue;
    }
    assert.equal(url,"/market-beta/device-stacks");
    assert.deepEqual(JSON.parse(raw),{market:market.region.name,ids:[5056]});
  }
  await page.reload({waitUntil:"domcontentloaded"});
  await page.waitForFunction(() => document.querySelector("#dl-progress")?.textContent === "5 / 5");
  assert.equal((await checked("GET","/api/v1/list/"+original.id))[1][0].acquired??0,0);
  console.log("[PASS] Private device worker, world filters, offline progress and undo, price refresh and reload");
};
