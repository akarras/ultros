const assert = require('node:assert/strict');

// Never take screenshots, print challenge values or persist response bodies
// from this suite. Only the loopback test-auth instance can issue test sessions.
async function documents(base) {
    const config = await fetch(new URL('/api/v1/plugin/browser/info', base));
    const enabled = config.ok && (await config.json()).enabled;
    for (const [path, beta, status, renderer] of [
        ['/plugin', 1, 200, 'server'], ['/plugin/', 1, 200, 'server'],
        ['/plugin/verify', 1, 200, 'server'], ['/plugin/devices', 1, 200, 'server'],
        ['/plugin/missing', 1, 200, 'server'], ['/plugin/verify?full=1', 1, 403],
        ['/plugin?lang=ja', 1, 200, 'server'], ['/plugin/verify', 0, 200, 'leptos'],
        ['/plugin/devices', 0, 200, 'leptos'],
    ]) {
        const headers = {'Accept-Language': 'en', cookie: 'TOPCOAT=' + beta};
        if (path === '/plugin') {
            // A price zone alone must not switch the guide away from the shell language.
            delete headers['Accept-Language'];
            headers.cookie += '; PRICE_ZONE=Japan';
        }
        if (path === '/plugin?lang=ja') headers.cookie += '; i18n_pref_locale=en';
        const response = await fetch(new URL(path, base), {headers});
        assert.equal(response.status, status, path);
        assert.match(response.headers.get('cache-control'), /private.*no-store/);
        assert.equal(response.headers.get('x-frame-options'), 'DENY');
        assert.equal(response.headers.get('referrer-policy'), 'same-origin');
        assert.match(response.headers.get('content-security-policy'), /connect-src 'self'; frame-src 'none'/);
        const html = await response.text();
        if (status !== 200) continue;
        assert.equal(response.headers.get('x-ultros-renderer'), renderer, path);
        assert.ok(html.includes('id="ultros-plugin-document"'));
        assert.ok(html.includes('__ULTROS_CAPTURE_PLUGIN_LINK__'));
        assert.ok(!/adsbygoogle|googlesyndication|googletagmanager|<script [^>]*src="https?:/i.test(html), path);
        if (path !== '/plugin/missing') {
            assert.equal(html.includes('plugin-labs-required'), /^\/plugin\/?(\?|$)/.test(path), renderer + ' ' + path);
        }
        if (renderer === 'server') {
            assert.ok(html.includes('id="tc-plugin"'));
            if (path === '/plugin' || path === '/plugin?lang=ja') {
                const lang = path === '/plugin' ? 'en' : 'ja';
                const labels = require('../ultros-frontend/ultros-i18n/locales/' + lang + '.json');
                assert.ok(html.includes('<html lang="' + lang + '"'), path);
                assert.ok(html.includes(labels.plugin_labs_required), path);
                const settings = html.match(/data-testid="plugin-labs-required"[^>]*>[\s\S]*?<a href="([^"]+)"/);
                assert.equal(settings?.[1], lang === 'en' ? '/settings#labs' : '/settings?lang=ja#labs', path);
            }
            assert.ok(!/__ULTROS_BOOTSTRAP__|\.wasm\b|\.rkyv\b|\?full=1|name="csrf"|name="nonce"/.test(html), path);
            // Without Labs nothing offers setup, but the two pages the game opens work.
            assert.ok(!/<nav class="tc-tabs"|plugin-install-guide/.test(html), path);
            const connection = path.match(/^\/plugin\/(verify|devices)$/)?.[1];
            if (!connection) assert.ok(!/data-plugin-controls=|href="\/plugin\/verify"/.test(html), path);
            else if (!enabled) assert.ok(html.includes('Game connections are not available'), path);
            else assert.ok(html.includes('href="/login?next=/plugin/' + connection + '"'), path);
        }
    }
}

async function connect(browser, base) {
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const info = await (await fetch(new URL('/api/v1/plugin/browser/info', base))).json();
    assert.ok(info.enabled && info.localhost && info.origin === base.origin, 'enable the loopback plugin and test-auth');
    const context = await browser.createBrowserContext();
    const tab = await context.newPage();
    const errors = [];
    const calls = [];
    tab.setDefaultTimeout(15000);
    tab.on('pageerror', () => errors.push('document error'));
    await tab.setRequestInterception(true);
    tab.on('request', request => {
        const url = new URL(request.url());
        if (['data:', 'blob:'].includes(url.protocol)) return request.continue();
        if (url.origin !== base.origin) {
            errors.push('external request attempted');
            return request.abort();
        }
        calls.push(url.pathname);
        return request.continue();
    });
    const visit = async path => {
        const response = await tab.goto(new URL(path, base).href, {waitUntil: 'domcontentloaded'});
        assert.equal(response.status(), 200, 'plugin page');
        assert.equal(response.headers()['x-ultros-renderer'], 'server');
    };
    const shown = selector => tab.waitForSelector(selector, {visible: true});
    const setLabs = enabled => tab.setCookie({url: base.href, name: 'LABS_DALAMUD', value: String(enabled)});
    const allScopes = ['lists:read', 'lists:write', 'retainers:read', 'retainers:register', 'retainers:upload',
        'notifications:read', 'notifications:ack', 'notifications:mark-read', 'gil:read', 'gil:write'];
    const versions = {'x-ultros-protocol-version': '1', 'x-ultros-client-version': info.minimum_version || '1.0.0.0'};
    const client = (path, body) => fetch(new URL('/api/v1/plugin/' + path, base), {
        method: 'POST', headers: {...versions, 'content-type': 'application/json'}, body: JSON.stringify(body),
    });
    async function pairing(scopes) {
        const response = await client('pairings', {label: 'Market beta QA', scopes});
        assert.equal(response.status, 200, 'create local pairing');
        return response.json();
    }
    const scope = name => 'input[name="scope"][value="' + name + '"]';
    // A control near the viewport edge can sit under the fixed mobile menu.
    const click = async selector => {
        await tab.$eval(selector, node => node.scrollIntoView({block: 'center', behavior: 'instant'}));
        await tab.click(selector);
    };
    const toggle = name => click(scope(name));
    const checked = name => tab.$eval(scope(name), x => x.checked);
    const count = () => tab.$$eval('input[name="scope"]', values => values.length);
    const review = async challenge => {
        await shown('[data-testid=plugin-review]');
        assert.ok(await tab.$eval('.tc-plugin-compare code', (el, expected) => el.textContent === expected, challenge.user_code));
        assert.ok(!new URL(tab.url()).hash && !new URL(tab.url()).search);
        assert.ok(await tab.evaluate(() => document.body.scrollWidth <= innerWidth));
        assert.equal(await tab.$('input[name=nonce],input[name=csrf]'), null);
    };
    try {
        await tab.setViewport({width: 320, height: 850, isMobile: true, hasTouch: true});
        await tab.setCookie({url: base.href, name: 'TOPCOAT', value: '1'});
        await setLabs(true);
        await tab.setJavaScriptEnabled(false);
        await visit('/plugin');
        assert.ok(await tab.$('[data-testid=plugin-install-guide]'));
        assert.equal(await tab.$eval('[data-testid=plugin-repository-url]', el => el.textContent), info.repository_url);
        // A player may approve in a browser where Labs was never turned on.
        await tab.deleteCookie({url: base.href, name: 'LABS_DALAMUD'});
        await tab.setJavaScriptEnabled(true);
        await visit('/plugin/verify#pair=bad');
        await shown('#tc-plugin-error:not(:empty)');
        assert.ok(!new URL(tab.url()).hash);
        assert.equal(await tab.$('[data-testid=plugin-link-ready]'), null);
        const challenge = await pairing(allScopes);
        const earliestPoll = Date.now() + challenge.interval * 1000;
        assert.ok(new URL(challenge.verification_uri_complete).origin === base.origin);
        // Navigate away so this also covers the initial, pre-module capture.
        await visit('/plugin');
        await visit(challenge.verification_uri_complete);
        await shown('[data-testid=plugin-link-ready] a');
        assert.ok(!new URL(tab.url()).hash);
        assert.equal(await tab.$eval('[data-testid=plugin-link-ready] a', el => el.getAttribute('href')), '/login?next=/plugin/verify');
        const user = String(812741005137780000n + BigInt(Date.now() % 10000));
        await visit('/test/login?user_id=' + user + '&username=BetaConsent&redirect=/plugin/verify');
        await review(challenge);
        assert.equal(await count(), 8);
        assert.ok(!calls.includes('/api/v1/plugin/pairings/approve'));
        // Four groups cover everything. The eight permissions stay folded away until wanted.
        const group = name => '[data-group="' + name + '"]';
        const whole = name => tab.$eval(group(name) + ' [data-all]', x => x.indeterminate ? 'some' : x.checked ? 'all' : 'none');
        assert.equal(await tab.$$eval('[data-testid=plugin-review] [data-group]', all => all.filter(x => x.offsetHeight).length), 4);
        assert.equal(await tab.$eval(scope('lists:write'), x => x.checkVisibility()), false);
        assert.equal(await whole('gil'), 'all');
        await click(group('gil') + ' [data-all]');
        assert.deepEqual([await checked('gil:read'), await checked('gil:write')], [false, false]);
        await click(group('gil') + ' [data-all]');
        assert.deepEqual([await checked('gil:read'), await checked('gil:write')], [true, true]);
        for (const name of ['lists', 'retainers', 'gil']) await click(group(name) + ' summary');
        await toggle('gil:write');
        assert.equal(await whole('gil'), 'some');
        await toggle('gil:write');
        for (const [read, write] of [['lists:read','lists:write'], ['gil:read','gil:write'], ['retainers:read','retainers:upload']]) {
            await toggle(read);
            assert.equal(await checked(write), false);
            await toggle(write);
            assert.equal(await checked(read), true);
            await toggle(read);
        }
        assert.equal(await checked('retainers:register'), false);
        await toggle('notifications');
        assert.equal(await tab.$eval('[data-testid=plugin-approve]', b => b.disabled), true);
        await toggle('lists:write');
        await click('[data-testid=plugin-approve]');
        await shown('[data-testid=plugin-decision]');
        assert.match(await tab.$eval('[data-testid=plugin-decision] h3', h => h.textContent), /approved/i);
        // A browser approval only authorizes the request. The client still
        // has to finish connecting before the session appears in the list.
        if (Date.now() < earliestPoll) await new Promise(resolve => setTimeout(resolve, earliestPoll - Date.now()));
        const approved = await client('pairings/poll', {device_code: challenge.device_code});
        assert.equal(approved.status, 200);
        const grant = await approved.json();
        assert.deepEqual(grant.scopes.sort(), ['lists:read', 'lists:write']);
        const session = () => fetch(new URL('/api/v1/plugin/session', base), {
            headers: {...versions, authorization: 'Bearer ' + grant.access_token}, redirect: 'error',
        });
        assert.equal((await session()).status, 200);
        await setLabs(false);
        await visit('/plugin/verify');
        await shown('[data-testid=plugin-select]:enabled');
        assert.equal(await tab.$('[data-testid=plugin-labs-required], #tc-plugin .tc-tabs'), null);
        await visit('/plugin/devices');
        await shown('[data-testid=plugin-revoke]');
        assert.equal(await tab.$('#tc-plugin a[href="/plugin"], #tc-plugin a[href="/plugin/verify"], #plugin-code'), null);
        assert.match(await tab.$eval('.tc-plugin-device h3', h => h.textContent), /Market beta QA/);
        assert.equal(await tab.$eval('.tc-plugin-access', p => p.textContent), 'Shopping lists');
        await click('[data-testid=plugin-revoke]');
        await shown('#tc-plugin-empty');
        assert.equal(await tab.$('[data-testid=plugin-revoke]'), null);
        assert.equal((await session()).status, 401, 'Labs-off disconnect must revoke the game client');
        await tab.setViewport({width: 1280, height: 900});
        await setLabs(true);
        const manual = await pairing(['gil:read']);
        // A consumed link must leave the authenticated short-code form usable.
        await visit(challenge.verification_uri_complete);
        await shown('[data-testid=plugin-select]:enabled');
        assert.match(await tab.$eval('#tc-plugin-error', el => el.textContent), /invalid or has expired/);
        assert.ok(!new URL(tab.url()).hash);
        assert.equal(await tab.$('[data-testid=plugin-review]'), null);
        await tab.type('#plugin-code', manual.user_code);
        await tab.keyboard.press('Enter');
        await review(manual);
        assert.equal(calls.filter(p => p === '/api/v1/plugin/pairings/approve').length, 1);
        assert.equal(await count(), 1);
        await click('[data-testid=plugin-deny]');
        await shown('[data-testid=plugin-decision]');
        assert.match(await tab.$eval('[data-testid=plugin-decision] h3', h => h.textContent), /declined/i);
        assert.equal(calls.filter(p => p === '/api/v1/plugin/pairings/approve').length, 2);
        await visit('/plugin/verify?lang=ja');
        await tab.waitForFunction(() => document.querySelector('#tc-plugin-account')?.textContent === 'BetaConsent として連携します。');
        assert.ok(!calls.some(path => /workspace-inbox|workspace-device|\.wasm$|\.rkyv$/.test(path)));
        assert.deepEqual(errors, []);
        console.log('Plugin sign-in, link capture, approval, permission dependencies, disconnect and code decline verified');
    } finally { await context.close(); }
}

module.exports = {documents, connect};
