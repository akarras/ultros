#!/usr/bin/env node
"use strict";

// Requires an isolated test-auth server. Uses a unique disposable account.
const assert = require("node:assert/strict");
const puppeteer = require("puppeteer");

// Run independently with `node delete-account.cjs --stale-only`. Exercise the
// real session switch, but never forward a DELETE from this context. The Rust
// tests cover the server's check without running the destructive handler.
async function staleConfirmation(browser, base, timeout) {
  const context = await browser.createBrowserContext();
  const owner = "9007199254741033", replacement = "9007199254741032";
  const selector = '[data-testid="delete-account"]';
  const requests = [];
  const login = (user_id, username, redirect) =>
    new URL("/test/login?" + new URLSearchParams({ user_id, username, redirect }), base).href;
  try {
    const page = await context.newPage();
    const other = await context.newPage();
    for (const tab of [page, other]) {
      tab.setDefaultTimeout(timeout);
      await tab.setRequestInterception(true);
      tab.on("request", request => {
        if (request.method() !== "DELETE") return request.continue();
        requests.push({ url: request.url(), viewer: request.headers()["x-ultros-expected-viewer"] });
        return request.respond({
          status: 400, contentType: "application/json",
          body: JSON.stringify({ ApiError: { BadRequest: "signed-in account changed; reload to continue" } }),
        });
      });
    }
    await page.setCookie(
      { name: "TOPCOAT", value: "0", url: base, path: "/" },
      { name: "HIDE_ADS", value: "true", url: base, path: "/" },
      { name: "i18n_pref_locale", value: "en", url: base, path: "/" },
    );
    await page.evaluateOnNewDocument(() => {
      window.addEventListener("ultros:hydrated", () => { window.__deleteAccountHydrated = true; });
    });
    await page.bringToFront();
    const first = await page.goto(login(owner, "StaleOwner", "/profile?lang=en"), { waitUntil: "domcontentloaded" });
    assert(first.ok(), "requires loopback test-auth");
    await page.waitForFunction(() => window.__deleteAccountHydrated);
    assert.equal(await page.$eval(selector + " strong", element => element.textContent), "StaleOwner");
    await page.click(selector + " label");
    await page.waitForSelector(selector + " button:enabled");
    const second = await other.goto(login(replacement, "NewOwner", "/api/v1/current_user"));
    assert.equal((await second.json()).id, replacement);
    assert.equal(await page.evaluate(async () => (await (await fetch("/api/v1/current_user")).json()).id), replacement);
    await page.bringToFront();
    await page.click(selector + " button");
    await page.waitForSelector(selector + ' [role="alert"] a[href="/profile"]');
    assert.deepEqual(requests, [{ url: new URL("/api/v1/current_user", base).href, viewer: owner }]);
    assert.equal(await page.$(selector + " button"), null, "a stale confirmation cannot be retried");
    await Promise.all([
      page.waitForNavigation({ waitUntil: "domcontentloaded" }),
      page.click(selector + ' [role="alert"] a'),
    ]);
    await page.waitForFunction(() => window.__deleteAccountHydrated);
    assert.equal(await page.$eval(selector + " strong", element => element.textContent), "NewOwner");
    assert(await page.$eval(selector + " button", element => element.disabled));
    console.log("[ok] stale Classic confirmation keeps the displayed identity and requires a fresh confirmation");
  } finally {
    await context.close();
  }
}

async function main() {
  const base = process.env.BASE_URL || "http://127.0.0.1:8080";
  assert(["127.0.0.1", "localhost", "[::1]"].includes(new URL(base).hostname), "requires an isolated loopback test-auth server");
  const timeout = Number(process.env.TIMEOUT_MS || 30000);
  const args = ["--no-sandbox"];
  if (process.env.E2E_BLOCK_EXTERNAL === "1") {
    args.push("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost");
  }
  const browser = await puppeteer.launch({ headless: true, args });
  try {
    await staleConfirmation(browser, base, timeout);
  } catch (error) {
    await browser.close();
    throw error;
  }
  if (process.argv.includes("--stale-only")) return browser.close();
  const context = await browser.createBrowserContext();
  const page = await context.newPage();
  page.setDefaultTimeout(timeout);
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.setCookie(
    { name: "TOPCOAT", value: "0", url: base, path: "/" },
    { name: "HIDE_ADS", value: "true", url: base, path: "/" },
    { name: "i18n_pref_locale", value: "en", url: base, path: "/" },
  );
  await page.evaluateOnNewDocument(() => {
    window.__deleteAccountHydrated = false;
    window.addEventListener("ultros:hydrated", () => { window.__deleteAccountHydrated = true; });
  });

  const selector = '[data-testid="delete-account"]';
  const button = `${selector} button`;
  const userId = String(Date.now() * 1000 + Math.floor(Math.random() * 1000));
  let releaseFailure;
  let attempts = 0;
  const intercept = request => {
    if (request.method() === "DELETE" && new URL(request.url()).pathname === "/api/v1/current_user") {
      attempts++;
      if (attempts === 1) {
        releaseFailure = () => request.respond({
          status: 500, contentType: "application/json",
          body: JSON.stringify({ ApiError: { Message: "Simulated deletion failure" } }),
        });
        return;
      }
    }
    void request.continue();
  };

  async function api(method, path, body) {
    return page.evaluate(async ({ method, path, body }) => {
      const response = await fetch(path, {
        method,
        credentials: "include",
        headers: body === undefined ? {} : { "Content-Type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      return { status: response.status, text: await response.text() };
    }, { method, path, body });
  }

  try {
    const params = new URLSearchParams({
      user_id: userId, username: `DeleteAccount${userId}`, redirect: "/profile?lang=en",
    });
    const login = await page.goto(new URL(`/test/login?${params}`, base).toString(), {
      waitUntil: "domcontentloaded",
    });
    assert(login.ok(), `test login failed: ${login.status()} (requires test-auth)`);
    await page.waitForFunction(() => window.__deleteAccountHydrated);
    await page.waitForSelector(button);

    const worlds = JSON.parse((await api("GET", "/api/v1/world_data")).text);
    const world = worlds.regions[0].datacenters[0].worlds[0].id;
    const created = await api("POST", "/api/v1/list/create", {
      name: `Delete with account ${userId}`, wdr_filter: { World: world },
    });
    assert.equal(created.status, 200, created.text);

    assert(await page.$eval(button, element => element.disabled), "confirmation is required");
    await page.click(`${selector} label`);
    await page.waitForFunction(button => !document.querySelector(button).disabled, {}, button);

    await page.setRequestInterception(true);
    page.on("request", intercept);
    const firstDelete = page.waitForRequest(request =>
      request.method() === "DELETE" && new URL(request.url()).pathname === "/api/v1/current_user");
    await page.click(button);
    await firstDelete;
    await page.waitForFunction(button => {
      const element = document.querySelector(button);
      return element.disabled && element.getAttribute("aria-busy") === "true";
    }, {}, button);
    // Clicking again during the request cannot dispatch a second deletion.
    await page.$eval(button, element => element.click());
    assert.equal(attempts, 1);
    await releaseFailure();
    releaseFailure = undefined;
    await page.waitForSelector(`${selector} [role="alert"]`);
    await page.waitForFunction(button => !document.querySelector(button).disabled, {}, button);
    assert.match(await page.$eval(`${selector} [role="alert"]`, element => element.textContent), /Unable to delete your account/);
    assert.equal((await api("GET", "/api/v1/current_user")).status, 200, "failure preserves login");

    // Chrome may evict a response body as soon as the home page commits.
    // Read the actual bytes before Chrome gives them to the app, then
    // continue the unmodified response so the browser still handles cookies.
    const network = await page.createCDPSession();
    let json;
    network.on("Fetch.requestPaused", async ({ requestId, request }) => {
      try {
        if (request.method === "DELETE") {
          const { body, base64Encoded } = await network.send("Fetch.getResponseBody", { requestId });
          json = base64Encoded ? Buffer.from(body, "base64").toString("utf8") : body;
        }
      } catch (error) {
        errors.push(error.message);
      } finally {
        await network.send("Fetch.continueRequest", { requestId }).catch(error => errors.push(error.message));
      }
    });
    await network.send("Fetch.enable", {
      patterns: [{ urlPattern: new URL("/api/v1/current_user", base).href, requestStage: "Response" }],
    });
    const deletion = page.waitForResponse(response =>
      response.request().method() === "DELETE" && new URL(response.url()).pathname === "/api/v1/current_user");
    const navigation = page.waitForNavigation({ waitUntil: "domcontentloaded" });
    await page.click(button);
    const response = await deletion;
    assert.equal(response.status(), 200, "deletion returns JSON without a redirect");
    assert.match(response.headers()["content-type"], /application\/json/);
    await navigation;
    await network.detach();
    assert.equal(json, "null");
    assert.equal(new URL(page.url()).pathname, "/", "success reloads the home page");
    assert.equal(attempts, 2, "one failed attempt and one successful retry");
    assert(!(await context.cookies()).some(cookie => cookie.name === "discord_auth"), "session cookie is removed");
    assert.equal((await api("GET", "/api/v1/current_user")).status, 401, "deleted account is signed out");
    assert.deepEqual(errors, [], "no browser errors during deletion");
    console.log("[ok] account deletion: confirmation, pending state, visible failure, retry, JSON response, and sign-out");
  } finally {
    if (releaseFailure) await releaseFailure().catch(() => {});
    page.off("request", intercept);
    await page.setRequestInterception(false).catch(() => {});
    if ((await context.cookies()).some(cookie => cookie.name === "discord_auth")) {
      await api("DELETE", "/api/v1/current_user").catch(() => {});
    }
    await browser.close();
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
