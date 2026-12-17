'use strict';

const assert = require('node:assert/strict');

// A Topcoat signal is local to the rendered form. Sorting replaces its
// scope, while same-document Back can bring the exact same signal IDs back.
module.exports = async function signals(tab, visit, world) {
    const path = '/scrip-sources/' + world + '?scrip=PurpleGatherers&rank=amount';
    const resources = (name = 'signals') => tab.evaluate(name =>
        performance.getEntriesByType('resource').filter(r => r.name.includes('/static/workspace-'+name+'.js')).length, name);
    const form = '#tc-add-rule';
    const ready = () => tab.waitForFunction(() =>
        document.querySelector('#tc-add-rule button[type=submit]')?.textContent === 'Apply filter');
    const current = () => tab.$eval(form, f => {
        const {field, op, bound, upper} = f.elements;
        return [field.value, op.value, bound.value, bound.required, upper.disabled,
            bound.parentElement.hidden, upper.parentElement.hidden];
    });
    const open = async () => {
        if (!await tab.$eval('#tc-column-filters', d => d.open)) {
            await tab.click('#tc-column-filters summary');
        }
        await ready();
    };
    const early = await tab.evaluateOnNewDocument(() => {
        const observer = new MutationObserver(() => {
            const field = document.querySelector('#tc-filter-fold input[name=q]');
            if (!field) return;
            observer.disconnect();
            field.value = 'before import';
        });
        observer.observe(document, {childList:true,subtree:true});
    });
    try { await visit(path); }
    finally { await tab.removeScriptToEvaluateOnNewDocument(early.identifier); }
    await tab.waitForSelector('#tc-page[data-navigate=analysis]');
    assert.equal(await resources('state'), 1, 'The inspector only needs the small scheduler');
    assert.equal(await resources(), 0, 'Closed filter and column panels should not request the binding runtime');
    await tab.waitForSelector('.tc-unapplied', {visible:true});
    await tab.click('.tc-unapplied button:last-child');
    await tab.waitForSelector('.tc-unapplied', {hidden:true});
    assert.equal(await tab.$eval('#tc-filter-fold input[name=q]', f=>f.value), '');
    // Control changes can beat the import, particularly with a mobile connection.
    await tab.$eval(form, f => {
        f.closest('details').open = true;
        f.elements.field.value = 'amount';
        f.elements.op.value = 'lt';
        f.elements.bound.value = '425';
    });
    await ready();
    assert.deepEqual(await current(), ['amount', 'lt', '425', true, true, false, true]);
    const stale = await tab.$(form);
    const oldResults = await tab.$('#tc-results');
    const [response] = await Promise.all([
        tab.waitForNavigation({waitUntil:'domcontentloaded'}),
        tab.click('#tc-trades thead [aria-sort] a'),
    ]);
    assert.equal(response, null, 'Sorting should reuse the document');
    await open();
    assert.ok(await stale.evaluate(async f => {
        const {op, upper} = f.elements;
        op.value = 'range';
        op.dispatchEvent(new Event('change'));
        await Promise.resolve();
        return !f.isConnected && upper.disabled;
    }), 'Removed form bindings should stop responding');
    await stale.dispose();
    assert.ok(await oldResults.evaluate(async old => {
        old.querySelector('.tc-inspect-open').click();
        await Promise.resolve();
        return !old.isConnected && old.querySelector('#tc-inspect').hidden && !old.querySelector('tr.tc-selected');
    }), 'Detached inspector effects should be disposed');
    await oldResults.dispose();

    const change = (name, value) => tab.select(form + ' [name=' + name + ']', value);
    const checkReplacement = async () => {
        await change('field', 'amount');
        await change('op', 'missing');
        assert.deepEqual(await current(), ['amount', 'missing', '', false, true, true, true]);
        assert.ok(await tab.$eval(form, f => !new FormData(f).has('bound') && !new FormData(f).has('upper')));
        await change('op', 'range');
        assert.deepEqual(await current(), ['amount', 'range', '', false, false, false, false]);
    };
    await checkReplacement();
    const previous = await tab.$(form);
    assert.equal(await tab.goBack(), null);
    await tab.waitForFunction(f => !f.isConnected, {}, previous);
    await previous.dispose();
    await open();
    await checkReplacement();

    // A second, independently hydrated control shares the same browser module.
    for (let i=0; i<2; i++) {
        await tab.click('button[popovertarget=tc-columns]');
        await tab.waitForSelector('#tc-size-toggle', {visible:true});
        await tab.click('#tc-size-toggle');
        assert.equal(await tab.$eval('#tc-size-toggle', b => b.getAttribute('aria-pressed')), i ? 'false' : 'true');
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-columns:popover-open', {hidden:true});
    }
    assert.equal(await resources(), 1, 'Do not reimport the runtime on every interaction');
    assert.equal(await resources('state'), 1);
    assert.ok(await tab.evaluate(async () => {
        const load = name => import(performance.getEntriesByType('resource')
            .find(r=>r.name.includes('/static/workspace-'+name+'.js')).name);
        const [state,bindings] = await Promise.all([load('state'),load('signals')]);
        return ['signal','effect','flush'].every(key => state[key] === bindings[key]);
    }), 'Browser state and Rust bindings should share one queue');
    // A field hidden by both search and width mode must become focusable
    // synchronously during the browser's invalid event.
    await visit('/items?world=' + world + '&metrics=hq,price');
    await tab.click('button[popovertarget=tc-columns]');
    await tab.waitForSelector('#tc-size-toggle', {visible:true});
    await tab.click('#tc-size-toggle');
    await tab.waitForSelector('#tc-size-hq', {visible:true});
    await tab.$eval('#tc-size-hq', input => {
        input.value = '20';
        input.dispatchEvent(new Event('input'));
    });
    await tab.click('#tc-size-toggle');
    await tab.type('#tc-col-find', 'nOnExIsTeNt');
    assert.equal(await tab.$$eval('.tc-col-choices .tc-col:not([hidden])', rows => rows.length), 0);
    await tab.click('#tc-columns button[type=submit]');
    assert.deepEqual(await tab.evaluate(() => [
        document.activeElement.id, document.querySelector('#tc-size-toggle').getAttribute('aria-pressed'),
        document.querySelector('#tc-col-find').value,
    ]), ['tc-size-hq','true','']);

    await visit('/item/' + world + '/5057');
    await tab.waitForSelector('#tc-page[data-navigate=item]');
    assert.equal(await resources(), 0, 'An ordinary item visit should not load panel bindings');
    assert.equal(await resources('state'), 0, 'An ordinary item visit should not load the scheduler');
    assert.equal(await resources('tables'), 0, 'Ordinary item visits should not load grid controls');

    // Topcoat 0.12 compiles expressions. A policy rejecting dynamic code
    // should leave the public forms usable without weakening that policy.
    const blockExpressions = () => tab.evaluate(() => {
        const policy = document.createElement('meta');
        policy.httpEquiv = 'Content-Security-Policy';
        policy.content = "script-src 'self' 'unsafe-inline'";
        document.head.appendChild(policy);
    });
    await blockExpressions();
    await tab.waitForSelector('.tc-market-bar .tc-place', {visible:true});
    await tab.click('.tc-market-bar .tc-place');
    const native = '.tc-market-bar select[data-place]:not([inert])';
    await tab.waitForSelector(native, {visible:true});
    assert.ok(await tab.$eval(native, select => new FormData(select.form).get(select.name) === select.value));
    assert.equal(await tab.$('#tc-place-dialog'), null);

    await visit(path);
    await blockExpressions();
    await tab.click('button[popovertarget=tc-columns]');
    await tab.$eval(form, f => { f.closest('details').open = true; });
    await tab.waitForFunction(() => ['signals','filters','columns'].every(name =>
        performance.getEntriesByType('resource').some(r => r.name.includes('/workspace-' + name + '.js'))));
    await tab.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    assert.ok(await tab.$eval('#tc-columns', f => !f.dataset.enhanced &&
        new FormData(f).getAll('metrics').length > 0 && !f.querySelector('button[type=submit]').disabled));
    assert.ok(await tab.$eval(form, f => [f.elements.op, f.elements.bound, f.elements.upper]
        .every(control => !control.disabled && !control.parentElement.hidden)));
};
