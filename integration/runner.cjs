#!/usr/bin/env node
/* eslint-disable no-console */
/**
 * Cross-platform Puppeteer runner for Ultros (Leptos) E2E screenshots + asserts.
 *
 * Env:
 *  - BASE_URL: base address of the running server (default http://127.0.0.1:8080)
 *  - DEVICE:   "mobile", "desktop", or "wide" (default "desktop"). "wide" is a
 *              2560px pass: the ad rail only mounts at >=1536px and its slot
 *              once overflowed the document at >=1660px (issue #1234), which
 *              the 1280px desktop pass could never see.
 *  - ROUTES:   comma-separated list of routes to visit (default built-in list)
 *  - TIMEOUT_MS: navigation timeout in ms (default 60000)
 *  - HEADLESS: "true" | "shell" | "false" (default "true", the new headless
 *    mode; "shell" runs the old chrome-headless-shell, "new" is still accepted
 *    as an alias for "true")
 *  - PUPPETEER_EXECUTABLE_PATH: path to Chrome/Chromium binary (optional)
 *  - CONCURRENCY: number of parallel pages to run (default 16)
 *  - STRICT_CONSOLE: "1" to fail on console errors / page errors (default "1")
 *  - CONSOLE_ALLOW: comma-separated substrings to ignore in console errors
 *  - SKIP_ASSERTS: "1" to skip per-route content assertions (default "0")
 *  - SKIP_OVERFLOW: "1" to skip the horizontal-overflow assertion (default "0")
 */

"use strict";

const fs = require("fs");
const path = require("path");
const { capture } = require("./capture.cjs");

// Puppeteer 23 dropped the `headless: "new"` spelling: `true` is now the new
// headless mode and `"shell"` selects the old chrome-headless-shell binary.
// "new" is still accepted here so existing HEADLESS=new invocations keep working.
function parseHeadless(value) {
  if (value === undefined || value === null || value === "") return true;
  const v = String(value).toLowerCase();
  if (v === "new") return true;
  if (v === "shell") return "shell";
  if (v === "true" || v === "1") return true;
  if (v === "false" || v === "0") return false;
  return true;
}

function envFlag(name, def) {
  const v = process.env[name];
  if (v === undefined || v === "") return def;
  return v === "1" || v.toLowerCase() === "true";
}

function sanitizeFileComponent(s) {
  const replaced = s.replace(/[\\/?%*:|"<>]/g, "_").replace(/__+/g, "_");
  return replaced.length ? replaced : "_root";
}

/** Check the item jump bar without assuming which sources an item has. */
async function checkItemSectionNav(page) {
  return page.evaluate(() => {
    const nav = document.querySelector("[data-item-section-nav]");
    if (!nav) return ["item section navigation is missing"];
    const failures = [];
    const links = [...nav.querySelectorAll("a")];
    const sections = ["#overview", "#listings", "#history", "#market-history", "#sources", "#related", "#item-verdicts", "#bulk-basket"];
    if (JSON.stringify(links.slice(0, sections.length).map((link) => link.getAttribute("href"))) !== JSON.stringify(sections)) {
      failures.push("item section navigation changed the existing link order");
    }
    const allowed = ["#crafting-recipes", "#exchange-sources", "#leve-sources", "#vendor-sources"];
    const sources = links.slice(sections.length);
    const hrefs = sources.map((link) => link.getAttribute("href"));
    if (new Set(hrefs).size !== hrefs.length) failures.push("duplicate source shortcuts");
    for (const link of sources) {
      const href = link.getAttribute("href");
      if (!allowed.includes(href)) {
        failures.push(`unexpected source shortcut: ${href}`);
        continue;
      }
      const target = document.querySelector(href);
      if (!target || !target.getClientRects().length) failures.push(`missing/hidden source destination: ${href}`);
      if (!(Number(link.lastElementChild.textContent) > 0)) failures.push(`invalid source count: ${href}`);
      if (target && parseFloat(getComputedStyle(target).scrollMarginTop) < 64) failures.push(`source destination lacks sticky-header clearance: ${href}`);
    }
    const top = links[0]?.getBoundingClientRect().top;
    for (const link of links) {
      const rect = link.getBoundingClientRect();
      if (Math.abs(rect.top - top) > 1) failures.push("item navigation wrapped to a second row");
      if (rect.height < 44) failures.push("item navigation touch target is below 44px");
    }
    const rect = nav.getBoundingClientRect();
    if (rect.right > document.documentElement.clientWidth + 1) failures.push("item navigation overflows the viewport");
    if (nav.scrollWidth > nav.clientWidth && !["auto", "scroll"].includes(getComputedStyle(nav).overflowX)) {
      failures.push("overflowing item navigation cannot be scrolled");
    }
    return failures;
  });
}

/**
 * Per-route assertions. Each entry has:
 *   - titleIncludes:    substring expected in <title>
 *   - bodyIncludesAny:  array of substrings; at least one must appear in body text
 *   - bodyExcludes:     array of substrings that must NOT appear (e.g., generic error pages)
 * Missing keys are skipped. Add routes here as the app grows.
 */
const ROUTE_ASSERTS = {
  "/": { titleIncludes: "Ultros" },
  "/items": { titleIncludes: "Items Explorer" },
  "/item/46010": {
    titleIncludes: "Ceremonial Shamshir",
    // The freshness verdict words ("Fresh"/"Caution"/"Verify In-Game"/"No Data")
    // are no longer visible text — FreshnessBadge shows the data age ("Data 1h
    // 17m old") and moved the verdict into its `title` tooltip, which innerText
    // never sees. Assert on the sales-cadence badge sitting beside it instead:
    // same market-data header, and its four labels cover every data state
    // (including "no sales"), so this still proves the page rendered its data.
    bodyIncludesAny: [
      "Fast mover",
      "Steady mover",
      "Slow mover",
      "Not enough data",
    ],
  },
  "/items/category/Gunbreaker's Arms": { titleIncludes: "Gunbreaker" },
  "/flip-finder": { titleIncludes: "Ultros" },
  "/flip-finder/Gilgamesh": { titleIncludes: "Gilgamesh" },
  "/list": { titleIncludes: "Ultros" },
  "/retainers": { titleIncludes: "Ultros" },
  "/plugin": { titleIncludes: "Dalamud plugin", bodyIncludesAny: ["experimental Labs feature", "Install Ultros", "Game connections are not available", "Release information could not be loaded"] },
  "/plugin/verify": { titleIncludes: "Connect your game", bodyIncludesAny: ["experimental Labs feature", "Sign in with Discord", "Code from your game", "Game connections are not available"] },
  "/plugin/devices": { titleIncludes: "Connected game clients", bodyIncludesAny: ["Sign in with Discord", "Connections for", "Game connections are not available"] },
  "/currency-exchange": { titleIncludes: "Ultros" },
  "/recipe-analyzer?world=Gilgamesh": { titleIncludes: "Recipes" },
  // Formula inputs and price-signal columns are available by default. The
  // Both the table header and compact assumptions summary expose the 5% tax;
  // the inline strip itself is md+ only. Exercise the optional market and
  // travel columns alongside a wider sale-price scope.
  //
  // `&sell-scope=datacenter` is Phase F's, and it is the point of listing
  // `scope-vs-home` at all: at the default sell scope every cell in that
  // column is `ScopeVsHome::Off` and the harness would screenshot a column
  // of dashes.
  //
  // It costs no extra request here, and BOTH halves of that need saying.
  // The cheapest map dedupes because the buy scope already defaults to the
  // datacenter, so both sides name the same place. The *statistics* body
  // dedupes only because `cost-sale-median` is in the `cols=` list below:
  // that is what puts `BuyScopeStats(7)` into the computed set, and the
  // sell side is suppressed only against a body that was really fetched.
  // Drop `cost-sale-median` from this URL and the sweep starts issuing a
  // `sale_stats?window=7` for the datacenter.
  "/recipe-analyzer?world=Gilgamesh&sell-scope=datacenter&cols=confidence,cost-sale-median,rev-sale-median,hop-gain,hop-worlds,profit-per-day,trend,drift,volume-30d,vwap-30d,scope-vs-home": {
    titleIncludes: "Recipes",
    bodyIncludesAny: ["5% tax"],
  },
  "/history": { titleIncludes: "Ultros" },
  "/settings": { titleIncludes: "Ultros" },
  "/groups": { titleIncludes: "Groups", bodyIncludesAny: ["Groups", "User groups", "No groups found"] },
  // Both legal pages set their own <MetaTitle> now, so neither falls back to the
  // app-default title that carries "Ultros". Assert the page's own name instead.
  "/privacy": { titleIncludes: "Privacy Policy", bodyIncludesAny: ["privacy", "Privacy"] },
  "/cookie-policy": { titleIncludes: "Cookie Policy", bodyIncludesAny: ["cookie", "Cookie"] },
  "/api-docs": {
    titleIncludes: "API Documentation",
    bodyIncludesAny: ["Ultros Market API", "/api/v1/listings/{world}/{itemid}"],
  },
};

/**
 * Routes known to overflow horizontally right now. Each entry names the
 * `devices` it applies to and the `reason`.
 *
 * These are *not* silently tolerated: a listed route that has stopped
 * overflowing fails the run, so a fix cannot land without also deleting its
 * exception. Scope `devices` as narrowly as the bug actually is — a route
 * exempted at a width where it already fits would mask a future regression
 * there. Keep this empty.
 */
const KNOWN_OVERFLOW = {};

// Substrings in console errors that we always ignore (third-party noise, expected hydration churn).
const DEFAULT_CONSOLE_ALLOW = [
  "favicon",
  "ERR_BLOCKED_BY_CLIENT", // ad/tracker blockers
  "net::ERR_ABORTED",       // navigation aborts during fast clicks
  "googlesyndication.com",  // AdSense vendor script throws in headless Chrome
  // With E2E_BLOCK_EXTERNAL=1 every third-party host resolves to nothing, so
  // their script tags log this instead of ERR_BLOCKED_BY_CLIENT.
  ...(process.env.E2E_BLOCK_EXTERNAL === "1" ? ["net::ERR_NAME_NOT_RESOLVED"] : []),
];

function getRoutes() {
  if (process.env.ROUTES && process.env.ROUTES.trim()) {
    return process.env.ROUTES.split(",")
      .map((r) => r.trim())
      .filter(Boolean);
  }
  return [
    "/",
    "/items",
    "/item/46010",
    "/items/category/Gunbreaker's Arms",
    "/flip-finder",
    "/flip-finder/Gilgamesh",
    "/list",
    "/retainers",
    "/currency-exchange",
    "/recipe-analyzer?world=Gilgamesh",
    "/recipe-analyzer?world=Gilgamesh&sell-scope=datacenter&cols=confidence,cost-sale-median,rev-sale-median,hop-gain,hop-worlds,profit-per-day,trend,drift,volume-30d,vwap-30d,scope-vs-home",
    "/history",
    "/settings",
    "/groups",
    "/help",
    "/help/flip-finder",
    "/api-docs",
    "/privacy",
    "/cookie-policy",
  ];
}

async function navigateWithHydration(page, url, timeout) {
  // Live polling can prevent network idle on a healthy page. Require the app's
  // actual hydration event before inspecting it, including on streamed routes.
  const response = await page.goto(url, { waitUntil: "domcontentloaded", timeout });
  if (response?.ok()) {
    await page.waitForFunction(() => window.__e2eHydrated === true, { timeout });
  }
  return response;
}

async function runAsserts(page, route, asserts) {
  const failures = [];
  if (asserts.titleIncludes) {
    const title = await page.title();
    if (!title.includes(asserts.titleIncludes)) {
      failures.push(
        `title check: expected substring "${asserts.titleIncludes}" in "${title}"`,
      );
    }
  }
  if (asserts.bodyIncludesAny && asserts.bodyIncludesAny.length) {
    const body = await page.evaluate(() => document.body.innerText || "");
    const hit = asserts.bodyIncludesAny.some((s) => body.includes(s));
    if (!hit) {
      failures.push(
        `body check: none of [${asserts.bodyIncludesAny.join(", ")}] found`,
      );
    }
  }
  if (asserts.bodyExcludes && asserts.bodyExcludes.length) {
    const body = await page.evaluate(() => document.body.innerText || "");
    for (const bad of asserts.bodyExcludes) {
      if (body.includes(bad)) {
        failures.push(`body check: forbidden substring "${bad}" present`);
      }
    }
  }
  return failures;
}

/**
 * Assert the page itself does not scroll horizontally.
 *
 * `html` is `overflow-x: hidden`, so a document wider than the viewport is not
 * merely ugly — the surplus is clipped with no scrollbar and no wrap, i.e.
 * simply unreachable. That is how #1055 presented: the Flip Finder's "Columns"
 * and "Clear all" controls rendered outside the viewport.
 *
 * The assertion is on `documentElement` deliberately. Several surfaces are
 * legitimately wider than the viewport and scroll inside their own scrollport
 * (`.analyzer-hscroll` for the Flip Finder grid, `.filter-chip-row`,
 * `.item-explorer-chip-row`); measuring descendants would flag all of them.
 *
 * Caveat for whoever extends this: headless Chrome uses overlay scrollbars, so
 * `100vw === clientWidth` here. A page laid out against `100vw` while the real
 * browser reserves a classic scrollbar gutter — the other half of #1082 — is
 * invisible to this check. It guards content overflow, not viewport-unit
 * mistakes.
 */
async function checkHorizontalOverflow(page, route, device) {
  const result = await page.evaluate(() => {
    const doc = document.documentElement;
    const limit = doc.clientWidth + 1;
    const offenders = [];

    for (const el of document.querySelectorAll("body *")) {
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      if (rect.right <= limit) continue;

      const style = getComputedStyle(el);
      // Viewport-anchored elements (toasts, full-bleed background layers) get
      // stretched *by* an overflowing document rather than causing it.
      if (style.position === "fixed") continue;

      // Anything inside a horizontal scrollport is scrollable-to, not clipped.
      let parent = el.parentElement;
      let contained = false;
      while (parent && parent !== document.body) {
        const overflowX = getComputedStyle(parent).overflowX;
        if (overflowX !== "visible") {
          contained = true;
          break;
        }
        parent = parent.parentElement;
      }
      if (contained) continue;

      const cls = typeof el.className === "string" ? el.className : "";
      offenders.push({
        desc: (el.tagName.toLowerCase() + (cls ? `.${cls}` : "")).slice(0, 90),
        right: Math.round(rect.right),
      });
    }

    offenders.sort((a, b) => b.right - a.right);
    return {
      scrollWidth: doc.scrollWidth,
      clientWidth: doc.clientWidth,
      offenders: offenders.slice(0, 5),
    };
  });

  const surplus = result.scrollWidth - result.clientWidth;
  const overflows = surplus > 1;
  const entry = KNOWN_OVERFLOW[route];
  const known = entry && entry.devices.includes(device) ? entry : null;

  if (known) {
    if (overflows) {
      console.warn(
        `[warn] ${route} [${device}]: known horizontal overflow (${surplus}px) — ${known.reason}`,
      );
      return [];
    }
    return [
      `horizontal overflow check: no longer overflows on ${device} — drop "${device}" from ` +
        `the KNOWN_OVERFLOW entry for "${route}" (was: ${known.reason})`,
    ];
  }

  if (!overflows) return [];

  const blame = result.offenders.length
    ? `; widest offenders: ${result.offenders
        .map((o) => `${o.desc} (right=${o.right})`)
        .join(", ")}`
    : "";
  return [
    `horizontal overflow: document is ${surplus}px wider than the viewport ` +
      `(scrollWidth ${result.scrollWidth} vs clientWidth ${result.clientWidth}) — ` +
      `html{overflow-x:hidden} clips the surplus, so it cannot be scrolled to${blame}`,
  ];
}

// E2E_BLOCK_EXTERNAL=1 makes Chrome resolve only loopback, so third-party
// scripts (ads, analytics, Google frames) cannot load and cannot log
// console errors that have nothing to do with the app. This reproduces the
// no-network sandbox that earlier strict runs relied on.
function blockExternalArgs() {
  return process.env.E2E_BLOCK_EXTERNAL === "1"
    ? ["--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost"]
    : [];
}

async function main() {
  const puppeteer = require("puppeteer");

  const BASE_URL = process.env.BASE_URL || "http://127.0.0.1:8080";
  const DEVICE = (process.env.DEVICE || "desktop").toLowerCase();
  const isMobile = DEVICE.startsWith("m");
  const isWide = DEVICE.startsWith("w");
  const TIMEOUT_MS = Number(process.env.TIMEOUT_MS || 60000);
  const STRICT_CONSOLE = envFlag("STRICT_CONSOLE", true);
  const SKIP_ASSERTS = envFlag("SKIP_ASSERTS", false);
  const SKIP_OVERFLOW = envFlag("SKIP_OVERFLOW", false);
  // All device passes share this runner, and the same route can fit at one
  // width and not the other, so failures name the width they were seen at.
  const DEVICE_LABEL = isMobile ? "mobile" : isWide ? "wide" : "desktop";
  const userAllow = (process.env.CONSOLE_ALLOW || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  const consoleAllow = [...DEFAULT_CONSOLE_ALLOW, ...userAllow];

  const viewport = isMobile
    ? { width: 390, height: 844, isMobile: true, deviceScaleFactor: 2 }
    : isWide
      ? { width: 2560, height: 1200, deviceScaleFactor: 1 }
      : { width: 1280, height: 800, deviceScaleFactor: 1 };

  const headless = parseHeadless(process.env.HEADLESS);
  const executablePath = process.env.PUPPETEER_EXECUTABLE_PATH || undefined;
  const routes = getRoutes();
  const CONCURRENCY = Math.max(1, Number(process.env.CONCURRENCY || 16));

  const outdir = path.resolve(__dirname, "artifacts");
  fs.mkdirSync(outdir, { recursive: true });

  console.log(`[info] BASE_URL=${BASE_URL}`);
  console.log(`[info] DEVICE=${DEVICE_LABEL}`);
  console.log(`[info] OUTPUT_DIR=${outdir}`);
  console.log(`[info] HEADLESS=${headless}`);
  console.log(
    `[info] STRICT_CONSOLE=${STRICT_CONSOLE} SKIP_ASSERTS=${SKIP_ASSERTS} SKIP_OVERFLOW=${SKIP_OVERFLOW}`,
  );
  if (executablePath) console.log(`[info] USING_EXECUTABLE=${executablePath}`);
  console.log(`[info] CONCURRENCY=${CONCURRENCY}`);

  // Collected failures across all routes/workers; printed and asserted at end.
  const failures = [];

  let browser;
  try {
    const launchOpts = {
      headless,
      args: ["--no-sandbox", "--disable-setuid-sandbox", ...blockExternalArgs()],
      executablePath,
    };

    browser = await puppeteer.launch(launchOpts);

    let index = 0;
    const total = routes.length;

    const worker = async (id) => {
      const page = await browser.newPage();
      await page.setViewport(viewport);
      await page.evaluateOnNewDocument(() => {
        window.__e2eHydrated = false;
        window.addEventListener("ultros:hydrated", () => { window.__e2eHydrated = true; });
      });

      // Per-page error sinks — re-bound on each navigation since handlers stick across navigations.
      let currentRoute = null;
      const consoleErrors = [];
      const pageErrors = [];

      const isAllowed = (msg) =>
        consoleAllow.some((s) => msg.includes(s));

      page.on("console", (msg) => {
        if (msg.type() === "error") {
          const text = msg.text();
          if (!isAllowed(text)) consoleErrors.push({ route: currentRoute, text });
        }
      });
      page.on("pageerror", (err) => {
        const text = (err && err.stack) || String(err);
        if (!isAllowed(text)) pageErrors.push({ route: currentRoute, text });
      });

      while (true) {
        const i = index++;
        if (i >= total) break;
        const r = routes[i];
        currentRoute = r;
        const url = new URL(r, BASE_URL).toString();
        console.log(`[step] visiting ${url}`);
        const beforeConsole = consoleErrors.length;
        const beforePage = pageErrors.length;

        const resp = await navigateWithHydration(page, url, TIMEOUT_MS);
        const status = resp ? resp.status() : -1;
        if (!resp || status >= 400) {
          failures.push(`${r}: bad status ${status}`);
          continue;
        }

        await page.waitForSelector("body", { timeout: 10000 }).catch(() => {});
        await new Promise((r) => setTimeout(r, 1000));

        if (!SKIP_ASSERTS && ROUTE_ASSERTS[r]) {
          const fails = await runAsserts(page, r, ROUTE_ASSERTS[r]);
          for (const f of fails) failures.push(`${r}: ${f}`);
        }

        if (!SKIP_ASSERTS && r.startsWith("/item/")) {
          for (const failure of await checkItemSectionNav(page)) {
            failures.push(`${r}: ${failure}`);
          }
        }

        // Applies to every route, not just the ones with content assertions.
        if (!SKIP_OVERFLOW) {
          // AdSense never fills in headless Chrome, so the Ad component marks
          // itself `.ad.hidden` and `:has(.ad.hidden)` collapses the whole ad
          // rail — which once overflowed the document by 16px at >=1660px
          // (issue #1234) while looking fine to this check. Un-hide the
          // placeholder so the rail lays out the way it does for a real
          // viewer with a served ad, then measure.
          if (isWide) {
            await page.evaluate(() => {
              for (const ad of document.querySelectorAll(".ad.hidden")) {
                ad.classList.remove("hidden");
              }
            });
          }
          const fails = await checkHorizontalOverflow(page, r, DEVICE_LABEL);
          for (const f of fails) failures.push(`${r} [${DEVICE_LABEL}]: ${f}`);
        }

        const safe = sanitizeFileComponent(r);
        const filename = `${safe}-${DEVICE_LABEL}.png`;
        const file = path.join(outdir, filename);

        // Chrome refuses to capture past an internal bitmap limit, and a route
        // whose list is long enough (the Flip Finder grid against a data-rich
        // instance) trips it. That used to reject out of the worker and take
        // Promise.all — i.e. every remaining route's assertions — down with it.
        // A screenshot is a diagnostic; it must not decide whether the suite runs.
        try {
          await capture(page, { path: file, fullPage: true });
          console.log(`[ok] ${url} -> ${file}`);
        } catch (e) {
          console.warn(
            `[warn] ${r}: full-page screenshot failed (${e && e.message}); capturing viewport only`,
          );
          try {
            await capture(page, { path: file });
            console.log(`[ok] ${url} -> ${file} (viewport only)`);
          } catch (e2) {
            console.warn(`[warn] ${r}: viewport screenshot also failed (${e2 && e2.message})`);
          }
        }

        // Capture can wait behind other pages and can itself trigger browser
        // lifecycle events. Keep the whole visit in the strict error window,
        // including a failed full-page capture and its viewport fallback.
        if (STRICT_CONSOLE) {
          const newConsole = consoleErrors.slice(beforeConsole);
          const newPage = pageErrors.slice(beforePage);
          for (const e of newConsole) failures.push(`${r}: console.error: ${e.text}`);
          for (const e of newPage) failures.push(`${r}: page error: ${e.text}`);
        }
      }
      await page.close();
    };

    await Promise.all(Array.from({ length: CONCURRENCY }, (_, i) => worker(i)));

    await browser.close();
    browser = null;

    if (failures.length) {
      console.error(`[fail] ${failures.length} assertion failure(s):`);
      for (const f of failures) console.error(`  - ${f}`);
      process.exitCode = 1;
    } else {
      console.log("[done] all routes ok, screenshots + asserts complete");
    }
  } catch (err) {
    console.error("[error]", err && err.stack ? err.stack : err);
    if (browser) {
      try {
        await browser.close();
      } catch (_) {
        // ignore
      }
    }
    process.exitCode = 1;
  }
}

process.on("SIGINT", () => {
  console.log("\n[info] received SIGINT, exiting...");
  process.exit(130);
});

main();
