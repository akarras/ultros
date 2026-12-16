'use strict';
const { setTimeout: delay } = require('node:timers/promises');

// Time the resources consumed by this document, including response bodies.
// Chrome also reports cache revalidation as a separate "other" request which
// can lack a completion event even after the page has read the cached value.
function trackPageResources(page, origin) {
    const pending = new Set();
    const revalidating = new Set();
    let lastActivity = 0;

    page.on('request', request => {
        const url = request.url();
        if (!url.startsWith(origin + '/')) return;
        if (request.isNavigationRequest() && request.frame() === page.mainFrame()) {
            // A navigation can cancel a late request without a terminal event.
            pending.clear();
            revalidating.clear();
        }
        if (request.resourceType() === 'other' && revalidating.has(url)) return;
        pending.add(request);
        lastActivity = performance.now();
    });
    page.on('response', response => {
        const request = response.request();
        if (pending.has(request) && response.fromCache() && response.ok()
            && ['fetch','xhr'].includes(request.resourceType())
            && request.url().startsWith(origin + '/api/')
            && /\bstale-while-revalidate\s*=/i.test(response.headers()['cache-control'])) {
            revalidating.add(request.url());
        }
    });
    const finish = request => {
        if (pending.delete(request)) lastActivity = performance.now();
    };
    page.on('requestfinished', finish);
    page.on('requestfailed', finish);

    return async (idleTime = 550, timeout = 30000) => {
        const start = performance.now();
        for (;;) {
            const now = performance.now();
            const remaining = idleTime - (now - Math.max(start, lastActivity));
            const budget = timeout - (now - start);
            if (!pending.size && remaining <= 0 && budget > 0) {
                // Node's timer can fire while Chrome is busy with a long layout.
                // Flush a frame and any late chart fonts, then recheck traffic.
                const observed = lastActivity;
                await page.waitForFunction(async () => {
                    await new Promise(requestAnimationFrame);
                    await document.fonts.ready;
                    return document.readyState === 'complete';
                }, { timeout: Math.ceil(budget) });
                if (!pending.size && lastActivity === observed) return;
                continue;
            }
            if (budget <= 0) {
                const paths = [...pending].map(r => r.resourceType() + ' ' + new URL(r.url()).pathname);
                throw new Error('Timed out waiting for page resources at ' + page.url() +
                    ' (' + (paths.join(', ') || 'continued activity') + ')');
            }
            await delay(Math.min(budget, pending.size ? Math.max(10, idleTime) : remaining));
        }
    };
}

module.exports = { trackPageResources };
