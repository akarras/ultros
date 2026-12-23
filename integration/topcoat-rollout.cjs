#!/usr/bin/env node
// Read-only deployment smoke test. Run against each web origin, in order,
// including during rollback. No account cookies, market credentials or JS.
'use strict';
const assert = require('node:assert/strict');
const hasClassicStartup = require('./topcoat-startup.cjs');

const item = '/item/Gilgamesh/5057';

async function verify(origin, mode) {
    const request = async (path, preference) => {
        const headers = {'Accept-Language':'en-US'};
        if (preference !== undefined) {
            headers.Cookie = ['HIDE_ADS=true', 'theme_mode=dark', 'theme_palette=ishgard', preference]
                .filter(Boolean).join('; ');
        }
        const res = await fetch(new URL(path, origin), {
            headers, redirect:'manual', signal:AbortSignal.timeout(15000)
        });
        assert.equal(res.status, 200, path + ' HTTP ' + res.status);
        return res;
    };
    const health = await (await request('/healthz')).json();
    assert.equal(health.status, 'ok', 'health status');
    assert.ok(health.roles?.includes('web'), 'expected a web service');

    const enabled = mode !== 'off';
    // Full parity has not been signed off. Even a stale default-on
    // environment setting must keep everyone without a preference on Classic.
    const defaultOn = false;
    // Exercise a second visit with no preference immediately after an
    // opt-in and again after opt-out, to catch a response reused by a cache.
    const cases = [
        ['', defaultOn], ['TOPCOAT=1', enabled], ['', defaultOn],
        ['TOPCOAT=0', false], ['', defaultOn],
        ['TOPCOAT=1; TOPCOAT=0', false], ['TOPCOAT=10', false],
        ['TOPCOAT=1', enabled, '?full=1'], ['TOPCOAT=1', enabled, '?lang=ja']
    ];
    for (const [preference, selected, query=''] of cases) {
        const beta = selected && query !== '?full=1';
        const label = (preference || 'no preference') + ' ' + item + query;
        const res = await request(item + query, preference);
        assert.ok(!res.headers.getSetCookie().some(c=>c.includes('__Host-ultros-study-')), label+' unexpected study cookie');
        const policy = (res.headers.get('cache-control') || '').toLowerCase().split(',').map(s=>s.trim());
        assert.ok(policy.includes('private') && policy.includes('no-store') && !policy.includes('public'),
            label + ' private cache policy');
        const expected = beta ? 'server' : 'leptos';
        assert.equal(res.headers.get('x-ultros-renderer'), enabled ? expected : null, label + ' renderer');
        const html = await res.text();
        assert.ok(html.includes('</html>'), label + ' complete document');
        assert.ok(!html.includes('/market-beta/item-ready'),label+' unexpected study script');
        assert.ok(html.includes('data-palette="ishgard"'), label + ' existing theme');
        const flag = html.match(/<meta\b[^>]*\bid="ultros-market-beta"[^>]*>/g) || [];
        assert.equal(flag.length, Number(enabled), label + ' switch availability');
        if (enabled) assert.ok(flag[0].includes('content="' + Number(selected) + '"'), label + ' preference');
        assert.equal(html.includes('id="tc-page"'), beta, label + ' page');
        assert.equal(html.includes('__ULTROS_BOOTSTRAP__'), !beta, label + ' bootstrap');
        if (beta) assert.ok(!hasClassicStartup(html), label + ' unexpected startup data');
        if (query === '?lang=ja') assert.ok(/<html\b[^>]*\blang="ja"/.test(html), label + ' locale');
    }
    let settings = 0;
    for (const [preference, selected, query=''] of [
        ['', defaultOn], ['TOPCOAT=1', enabled], ['TOPCOAT=0', false], ['TOPCOAT=1', enabled, '?full=1']
    ]) {
        const label = (preference || 'no preference') + ' /settings' + query;
        const res = await request('/settings' + query, preference);
        const renderer = selected && !query ? 'server' : 'leptos';
        assert.equal(res.headers.get('x-ultros-renderer'),enabled ? renderer : null,label + ' renderer header');
        const cache = res.headers.get('cache-control') || '';
        assert.ok(/\bno-store\b/i.test(cache) && /\bprivate\b/i.test(cache) && !/\bpublic\b/i.test(cache),label + ' private settings');
        const html = await res.text();
        assert.equal(html.includes('id="tc-page"'), selected && !query, label + ' settings renderer');
        if (renderer === 'server') assert.ok(!hasClassicStartup(html), label + ' unexpected startup data');
        assert.equal(html.includes('data-testid="leave-market-beta"'), selected && !query, label + ' sidebar exit');
        assert.equal(html.includes('data-testid="market-beta-setting"'), enabled, label + ' Labs switch');
        if (enabled) {
            const form = html.match(/<form\b[^>]*data-testid="market-beta-setting"[\s\S]*?<\/form>/)?.[0] || '';
            assert.ok(form.includes('action="/market-beta/preferences"'), label + ' preference action');
            assert.ok(form.includes('role="switch"') && form.includes('aria-checked="'+selected+'"'), label + ' switch position');
            assert.ok(form.includes('value="'+(selected?'classic':'topcoat')+'"'), label + ' switch destination');
            assert.ok(form.includes('What still opens in classic') && form.includes('offline list edits'), label + ' Labs gaps');
        }
        settings++;
    }
    console.log(origin.origin, health.roles.join(','), 'gate', mode, 'passed', cases.length + settings, 'documents');
}

async function main([mode, ...urls]) {
    assert.ok(['off', 'cookie', '1'].includes(mode) && urls.length,
        'Usage: node integration/topcoat-rollout.cjs <off|cookie|1> <origin> [origin ...]');
    for (const url of urls) {
        const origin = new URL(url);
        const loopback = ['127.0.0.1','localhost','[::1]'].includes(origin.hostname);
        assert.ok(!origin.username && !origin.password && origin.href === origin.origin + '/' &&
            (origin.protocol === 'https:' || (loopback && origin.protocol === 'http:')),
            'Supply a bare HTTPS or loopback HTTP origin');
        try {
            await verify(origin, mode);
        } catch (error) {
            console.error(origin.origin, 'gate', mode, error.message);
            process.exitCode = 1;
        }
    }
}
main(process.argv.slice(2)).catch(error => {console.error(error.message); process.exitCode = 1;});
