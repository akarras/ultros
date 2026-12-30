'use strict';
const assert = require('node:assert/strict');

async function settle(tab, selector) {
    // Right after a page arrives Chrome can deliver a press with the scroll
    // position from before Puppeteer moved the page, which hits whatever was
    // there. Scroll first and let that reach the compositor.
    const target = await tab.waitForSelector(selector);
    if (!await target.isIntersectingViewport({threshold:1})) {
        await target.scrollIntoView();
        await new Promise(resolve => setTimeout(resolve, 100));
    }
    await target.dispose();
}

// Topcoat saves scroll with replaceState before pushState. A Puppeteer
// navigation event alone can therefore still describe the previous URL.
module.exports = async function follow(tab, selector, scripting=true) {
    const href = scripting && await tab.$eval(selector, node => {
        // The shell lists the routes that open in place, marked or not.
        const kind = target => {
            const url = new URL(target, location.href);
            if (url.origin !== location.origin || url.searchParams.get('full') === '1') return;
            const parts = url.pathname.replace(/(.)\/$/, '$1').split('/');
            return ['browse', 'private'].find(name => document.getElementById('tc-runtime')?.dataset[name]?.split(' ').some(path => {
                const pattern = path.split('/');
                return pattern.length === parts.length && pattern.every((part, i) => part[0] === '{' ? parts[i] : part === parts[i]);
            }));
        };
        if (node.matches('a[href]')) return node.dataset.topcoatLink || (!node.target && kind(node.href)) ? node.href : null;
        if (!node.form?.matches('form[method=get i]') || node.type !== 'submit') return null;
        const url = new URL(node.hasAttribute('formaction') ? node.formAction : node.form.action);
        if (!node.form.matches('[data-tc-browse]') && !(kind(url) && kind(location.href) === 'private')) return null;
        url.search = new URLSearchParams(new FormData(node.form, node));
        return url.href;
    });
    if (href) {
        // The initial HTML is interactive before the runtime import finishes.
        // Wait for enhancement when asserting an in-place transition.
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        const document = await tab.evaluateHandle(()=>window.document);
        await settle(tab, selector);
        await tab.click(selector);
        await tab.waitForFunction(target=>location.href===target,{},href);
        assert.ok(await document.evaluate(old=>old===window.document),selector);
        await document.dispose();
        return;
    }
    await settle(tab, selector);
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

// Runs `action` and waits for what it opens: a document from the server, or a
// page put in place of this one. A page can also replace itself at the same
// address, which Puppeteer does not report as a navigation.
module.exports.landed = async function landed(tab, action, label) {
    const before = await tab.evaluateHandle(()=>document.querySelector('#tc-page')?.firstElementChild);
    const replaced = async () => {
        for (;;) {
            try {
                if (await before.evaluate(node=>!!node && !node.isConnected && !!document.querySelector('#tc-page > *'))) return null;
            } catch { return new Promise(()=>{}); } // The document itself was replaced.
            await new Promise(resolve=>setTimeout(resolve,50));
        }
    };
    // A script can rewrite the address just before it reloads. That ends
    // waitForNavigation without a response, so watch for the document itself.
    let received, loaded;
    const onResponse = response => {
        if (response.request().isNavigationRequest() && response.frame() === tab.mainFrame()) received = response;
    };
    const navigated = new Promise(resolve => { loaded = () => { if (received) resolve(received); }; });
    tab.on('response', onResponse);
    tab.on('domcontentloaded', loaded);
    let response;
    try {
        await action();
        response = await Promise.race([navigated, replaced(),
            new Promise((_, reject)=>setTimeout(reject, 60000, new Error('Nothing opened: ' + label)).unref())]);
    } finally {
        tab.off('response', onResponse);
        tab.off('domcontentloaded', loaded);
    }
    if (response) {
        assert.equal(response.status(),200,label);
        assert.equal(response.headers()['x-ultros-renderer'],'server',label);
        return;
    }
    // Puppeteer can still be on the previous address. The page itself is not.
    const href = await tab.evaluate(()=>location.href);
    for (let i = 0; tab.url() !== href && i < 100; i++) await new Promise(resolve=>setTimeout(resolve,20));
};

// Item Explorer and Currency Exchange draw each choice in the column picker in
// place. Waits for the table to show it, then closes the picker.
module.exports.drawn = async function drawn(tab) {
    await tab.waitForFunction(() => {
        const form = document.querySelector('#tc-columns'), packed = form.elements['col-widths'];
        const shown = new URLSearchParams(location.search);
        const metrics = [...form.querySelectorAll('[name=metrics]:checked')].map(box => box.value).join();
        return shown.get('metrics') === metrics && (shown.get('col-widths') || '') === (packed.disabled ? '' : packed.value) &&
            !document.querySelector('#tc-grid').hasAttribute('aria-busy');
    });
    if (await tab.$('#tc-columns:popover-open')) await tab.keyboard.press('Escape');
    await tab.waitForFunction(() => !document.querySelector('#tc-columns:popover-open'));
};
