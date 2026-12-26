'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {createHash} = require('node:crypto');
const {resolve} = require('node:path');
const {gzipSync} = require('node:zlib');

const file = path => readFileSync(resolve(__dirname, '..', path), 'utf8').replaceAll('\r\n','\n');
const moduleSource = file('ultros/static/workspace-runtime.js');

test('the upstream browser runtime tracks the Rust lockfile and local entry point', () => {
    const lock = file('Cargo.lock');
    const banner = moduleSource.split('\n', 2);
    for (const name of ['topcoat-runtime','topcoat-core']) {
        const packages = lock.split('[[package]]').filter(p => p.includes('name = "' + name + '"'));
        assert.equal(packages.length, 1);
        const version = packages[0].match(/version = "([^"]+)"/)[1];
        assert.ok(banner[0].includes(name + ' ' + version), name + ' needs a matching browser build');
    }
    const digest = createHash('sha256');
    for (const path of ['integration/build-topcoat-runtime.cjs','ultros/browser/runtime.mjs','ultros/browser/signals.mjs','ultros/browser/state.mjs']) {
        digest.update(file(path));
    }
    assert.equal(banner[1], '// Inputs ' + digest.digest('hex'), 'Rebuild with npm --prefix integration run build:topcoat-runtime');
    assert.ok(moduleSource.includes(file('ultros/browser/TOPCOAT-LICENSE').trim()));
    assert.match(moduleSource, /data-topcoat-link/);
    assert.match(moduleSource, /history\.pushState/);
    assert.ok(gzipSync(moduleSource).length <= 19 * 1024, 'Keep the complete runtime within 19 KiB gzip');
});

test('the shipped Topcoat scheduler batches changes and releases pending work on abort', async () => {
    const {signal,effect,flush} = await import('data:text/javascript;base64,' + Buffer.from(moduleSource).toString('base64'));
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
