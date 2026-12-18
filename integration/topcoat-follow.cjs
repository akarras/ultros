'use strict';
const assert = require('node:assert/strict');

// Topcoat saves scroll with replaceState before pushState. A Puppeteer
// navigation event alone can therefore still describe the previous URL.
module.exports = async function follow(tab, selector, scripting=true) {
    const href = scripting && await tab.$eval(selector, node =>
        node.matches('a[data-topcoat-link]') ? node.href : null);
    if (href) {
        const document = await tab.evaluateHandle(()=>window.document);
        await tab.click(selector);
        await tab.waitForFunction(target=>location.href===target,{},href);
        assert.ok(await document.evaluate(old=>old===window.document),selector);
        await document.dispose();
        return;
    }
    const [response] = await Promise.all([
        tab.waitForResponse(r=>r.request().isNavigationRequest() && r.frame()===tab.mainFrame() &&
            (r.status()<300 || r.status()>=400),{timeout:60000}),
        tab.click(selector)
    ]);
    assert.equal(response.status(),200,selector);
    assert.equal(response.headers()['x-ultros-renderer'],'server',selector);
    await tab.waitForFunction(url=>location.href.split('#')[0]===url && document.readyState!=='loading',
        {}, response.url().split('#')[0]);
};
