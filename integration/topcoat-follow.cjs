'use strict';
const assert = require('node:assert/strict');

// Topcoat saves scroll with replaceState before pushState. A Puppeteer
// navigation event alone can therefore still describe the previous URL.
module.exports = async function follow(tab, selector, scripting=true) {
    const href = scripting && await tab.$eval(selector, node => {
        if (node.matches('a[data-topcoat-link]')) return node.href;
        if (!node.form?.matches('form[data-tc-browse]') || node.type !== 'submit') return null;
        const url = new URL(node.hasAttribute('formaction') ? node.formAction : node.form.action);
        url.search = new URLSearchParams(new FormData(node.form, node));
        return url.href;
    });
    if (href) {
        // The initial HTML is interactive before the runtime import finishes.
        // Wait for enhancement when asserting an in-place transition.
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        const document = await tab.evaluateHandle(()=>window.document);
        await tab.click(selector);
        await tab.waitForFunction(target=>location.href===target,{},href);
        assert.ok(await document.evaluate(old=>old===window.document),selector);
        await document.dispose();
        return;
    }
    // Right after a page arrives Chrome can deliver a press with the scroll
    // position from before Puppeteer moved the page, which hits whatever was
    // there. Scroll first and let that reach the compositor.
    const target = await tab.waitForSelector(selector);
    if (!await target.isIntersectingViewport({threshold:1})) {
        await target.scrollIntoView();
        await new Promise(resolve => setTimeout(resolve, 100));
    }
    await target.dispose();
    const [response] = await Promise.all([
        tab.isJavaScriptEnabled()
            ? tab.waitForResponse(r=>r.request().isNavigationRequest() && r.frame()===tab.mainFrame() &&
                (r.status()<300 || r.status()>=400),{timeout:60000})
            : tab.waitForNavigation({waitUntil:'load',timeout:60000}),
        tab.click(selector)
    ]);
    assert.equal(response.status(),200,selector);
    assert.equal(response.headers()['x-ultros-renderer'],'server',selector);
    if (tab.isJavaScriptEnabled()) {
        await tab.waitForFunction(url=>location.href.split('#')[0]===url && document.readyState!=='loading',
            {}, response.url().split('#')[0]);
    }
};
