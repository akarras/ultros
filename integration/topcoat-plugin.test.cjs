'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {Script} = require('node:vm');

const source = readFileSync(require.resolve('../ultros/static/workspace-plugin.js'), 'utf8');
const plugin = new Script(source.replace('export async function enable', 'async function enable') + '\nenable');

// Exercise the isolated document up to manual selection. The live test in
// topcoat-plugin.cjs goes on to review, decide and disconnect a real pairing.
async function open({isolated = true, pathname = '/plugin/verify', mode = 'verify',
    captureError, captured = true, approvalStatus = 200, pending = true, linkStatus = 400, linkError = 'invalid_or_expired_link'} = {}) {
    const calls = [];
    const form = {hidden: true, addEventListener(name, listener) { this[name] = listener; }};
    const button = {disabled: true}, error = {}, account = {};
    const nodes = {
        'meta#ultros-plugin-document': isolated,
        '#tc-plugin [data-plugin-controls]': mode && {dataset: {pluginControls: mode}},
        '#tc-plugin-status': {}, '#tc-plugin-error': error, '#tc-plugin-retry': {hidden: true},
        '#tc-plugin-account': account, '#tc-plugin-select': form, button,
        '#plugin-code': {value: ' TEST-CODE ', focus() {}, select() {}},
    };
    const enable = plugin.runInNewContext({
        location: {pathname}, URLSearchParams, addEventListener() {},
        window: {__ULTROS_CAPTURE_PLUGIN_LINK__() {}, __ULTROS_PLUGIN_LINK_CAPTURE__: Promise.resolve(captureError),
            __ULTROS_TAKE_PLUGIN_LINK__: () => captured},
        async fetch(url, options) {
            calls.push({url, options});
            if (url === '/api/v1/plugin/browser/approval') {
                return Response.json({account_name: 'Player', csrf: 'session', has_pending_link: pending}, {status: approvalStatus});
            }
            if (url === '/api/v1/plugin/browser/link/select') return Response.json({error: linkError}, {status: linkStatus});
            return Response.json({error: 'invalid_or_expired_code'}, {status: 400});
        },
    });
    await enable({one: selector => nodes[selector]});
    return {calls, form, button, error, account};
}

test('automatic selection requires both a fresh capture in this tab and the pending cookie', async () => {
    for (const options of [{pending: false}, {captured: false}, {pending: false, captured: false}]) {
        const {form, button, calls, error} = await open(options);
        assert.equal(form.hidden, false);
        assert.equal(button.disabled, false);
        assert.equal(error.textContent, '');
        assert.deepEqual(calls.map(c => c.url), ['/api/v1/plugin/browser/approval']);
    }
});

test('failed capture never selects a stale pending cookie or starts signed-out verification', async () => {
    const captureError = 'Expired link';
    const guest = await open({mode: 'signin', captureError});
    assert.equal(guest.error.textContent, captureError);
    assert.equal(guest.calls.length, 0);
    const page = await open({captureError});
    assert.equal(page.error.textContent, captureError);
    assert.equal(page.form.hidden, false);
    assert.equal(page.button.disabled, false);
    assert.deepEqual(page.calls.map(c => c.url), ['/api/v1/plugin/browser/approval']);
});

test('a link expiring after capture allows explicit code selection using the same approval session', async () => {
    const {form, button, account, calls, error} = await open();
    assert.match(error.textContent, /invalid or has expired/);
    assert.match(account.textContent, /Player/);
    assert.equal(form.hidden, false);
    assert.equal(button.disabled, false);
    assert.equal(calls.length, 2);
    await form.submit({preventDefault() {}});
    assert.deepEqual(calls.map(c => c.url), [
        '/api/v1/plugin/browser/approval', '/api/v1/plugin/browser/link/select', '/api/v1/plugin/pairings/select',
    ]);
    for (const {options} of calls.slice(1)) {
        assert.equal(options.method, 'POST');
        assert.equal(options.credentials, 'same-origin');
        assert.equal(options.redirect, 'error');
        assert.equal(options.cache, 'no-store');
        assert.equal(options.body.get('csrf'), 'session');
    }
    assert.equal(calls[2].options.body.get('user_code'), 'TEST-CODE');
    assert.match(error.textContent, /code is incorrect/);
});

test('manual entry requires an isolated verification document and a valid authenticated session', async () => {
    for (const options of [{isolated: false}, {pathname: '/plugin'}, {mode: null}]) {
        assert.equal((await open(options)).calls.length, 0);
    }
    for (const options of [{approvalStatus: 401, captureError: 'Expired link'}, {linkStatus: 401},
        {linkStatus: 403}, {linkStatus: 429}, {linkError: 'expired_token'}]) {
        const {form, button, error} = await open(options);
        assert.ok(error.textContent);
        assert.ok(form.hidden && button.disabled);
        assert.equal(form.submit, undefined);
    }
});
