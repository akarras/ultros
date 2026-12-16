'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const { trackPageResources } = require('./topcoat-page-idle.cjs');

function fixture() {
    const origin = 'http://localhost:8080';
    const page = new EventEmitter();
    page.mainFrame = () => page;
    page.url = () => origin + '/items';
    page.waitForFunction = async () => {};
    const settle = trackPageResources(page, origin);
    const request = (type, path = '/api/prices') => {
        const req = {
            url: () => origin + path,
            resourceType: () => type,
            isNavigationRequest: () => type === 'document',
            frame: () => page,
        };
        page.emit('request', req);
        return req;
    };
    const respond = (req, cached = true) => page.emit('response', {
        request: () => req,
        ok: () => true,
        fromCache: () => cached,
        headers: () => ({'cache-control':'public, max-age=5, stale-while-revalidate=10'}),
    });
    const finish = req => page.emit('requestfinished', req);
    const check = () => settle(0, 40);
    return { page, request, respond, finish, check };
}

test('timings wait for bodies and distinguish overlapping requests for the same resource', async () => {
    const { page, request, respond, finish, check } = fixture();
    const a = request('fetch'), b = request('fetch');
    respond(a);
    finish(b);
    await assert.rejects(check, /fetch \/api\/prices/);
    finish(a);
    await check();
    const script = request('script', '/app.js');
    await assert.rejects(check, /script \/app.js/);
    page.emit('requestfailed', script);
    await check();
});

test('only a matching background revalidation can be outstanding after a cache hit', async () => {
    const { request, respond, finish, check } = fixture();
    const cached = request('fetch');
    respond(cached);
    finish(cached);
    request('other');
    await check();
    const next = request('fetch');
    const different = request('other', '/api/sales');
    await assert.rejects(check, /fetch \/api\/prices/);
    finish(next);
    await assert.rejects(check, /other \/api\/sales/);
    finish(different);
    await check();
    finish(request('document', '/'));
    request('other');
    await assert.rejects(check, /other \/api\/prices/);
});

test('an ordinary network response does not exempt a later request from the timing check', async () => {
    const { request, respond, finish, check } = fixture();
    const fresh = request('xhr');
    respond(fresh, false);
    finish(fresh);
    request('other');
    await assert.rejects(check, /other \/api\/prices/);
});

test('a chart font requested during layout must settle in the current document', async () => {
    const { page, request, finish, check } = fixture();
    let font;
    page.waitForFunction = async () => {
        font ??= request('font', '/static/Jaldi-Regular.ttf');
    };
    await assert.rejects(check, /font \/static\/Jaldi-Regular/);
    finish(font);
    await check();
});

test('a cancelled request from a previous visit cannot hold the next document open', async () => {
    const { request, finish, check } = fixture();
    request('font', '/static/Jaldi-Regular.ttf');
    const next = request('document', '/items');
    await assert.rejects(check, /document \/items/);
    finish(next);
    await check();
});
