'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {createHash} = require('node:crypto');
const {resolve} = require('node:path');
const {gzipSync} = require('node:zlib');

const file = path => readFileSync(resolve(__dirname, '..', path), 'utf8').replaceAll('\r\n','\n');
const moduleSource = file('ultros/static/workspace-signals.js');
const scheduler = file('ultros/static/workspace-state.js');

test('the lazy browser runtime tracks the Rust lockfile and local entry point', () => {
    const lock = file('Cargo.lock');
    const banner = moduleSource.split('\n', 2);
    for (const name of ['topcoat-runtime','topcoat-core']) {
        const packages = lock.split('[[package]]').filter(p => p.includes('name = "' + name + '"'));
        assert.equal(packages.length, 1);
        const version = packages[0].match(/version = "([^"]+)"/)[1];
        assert.ok(banner[0].includes(name + ' ' + version), name + ' needs a matching browser build');
    }
    const digest = createHash('sha256');
    for (const path of ['integration/build-topcoat-runtime.cjs','ultros/browser/signals.mjs','ultros/browser/state.mjs']) {
        digest.update(file(path));
    }
    assert.equal(banner[1], '// Inputs ' + digest.digest('hex'), 'Rebuild with npm --prefix integration run build:topcoat-runtime');
    assert.deepEqual(scheduler.split('\n', 2), banner);
    for (const source of [scheduler, moduleSource]) {
        assert.ok(source.includes(file('ultros/browser/TOPCOAT-LICENSE').trim()));
        assert.doesNotMatch(source, /new WebSocket|history\.pushState/);
    }
    assert.match(moduleSource, /workspace-state\.js/);
    assert.doesNotMatch(scheduler, /new Function|\beval\(/);
    assert.ok(gzipSync(scheduler).length <= 1536, 'Keep browser-only state within 1.5 KiB gzip');
    assert.ok(gzipSync(moduleSource).length <= 9 * 1024, 'Keep the panel runtime within 9 KiB gzip');
});

test('the shipped Topcoat scheduler batches changes and releases pending work on abort', async () => {
    const {signal,effect,flush} = await import('data:text/javascript;base64,' + Buffer.from(scheduler).toString('base64'));
    const lifetime = new AbortController();
    const state = signal(0);
    const history = [];
    effect(() => history.push(state()), lifetime.signal);
    state.set(1);
    state.set(2);
    assert.deepEqual(history,[0]);
    await Promise.resolve();
    assert.deepEqual(history,[0,2]);
    state.set(3);
    flush();
    assert.deepEqual(history,[0,2,3]);
    state.set(4);
    lifetime.abort();
    state.set(5);
    await Promise.resolve();
    assert.deepEqual(history,[0,2,3]);
});
