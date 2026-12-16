"use strict";

// Register before the first navigation. Each new document needs its own event,
// even when the same worker has already hydrated a different route.
async function createClassicNavigator(page) {
  await page.evaluateOnNewDocument(() => {
    window.__e2eHydrated = false;
    window.addEventListener("ultros:hydrated", () => {
      window.__e2eHydrated = true;
    }, { once: true });
  });

  return async (url, timeout) => {
    // Polling and background price revalidation can keep networkidle0 pending
    // after the UI is ready. A second navigation would mask a missed hydration.
    const response = await page.goto(url, { waitUntil: "domcontentloaded", timeout });
    if (response?.ok()) {
      if (response.headers()["x-ultros-renderer"] === "server") {
        throw new Error(`Expected classic hydration, received Topcoat at ${url}`);
      }
      await page.waitForFunction(() => window.__e2eHydrated === true, { timeout });
    }
    return response;
  };
}

module.exports = { createClassicNavigator };
