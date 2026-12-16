'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const hasClassicStartup = require('./topcoat-startup.cjs');

test('production error reporting can describe WASM frames on a server-rendered page', () => {
    const scripts = ['error_filter.js', 'wasm_symbolicate.js'].map(name =>
        readFileSync(join(__dirname, '../ultros-frontend/ultros-app/src', name), 'utf8'));
    const html = '<script>' + scripts.join('\n') + '</script><script src="/static/workspace.js?v=abc"></script>';
    assert.equal(hasClassicStartup(html), false);
    assert.equal(hasClassicStartup('<a href="/example.wasm">Download example</a>'), false);
    assert.equal(hasClassicStartup(html + '<link rel="preload" href="/pkg/abc/ultros.wasm">'), true);
});

test('classic boot markers, preloads and inline resource loads still fail Topcoat checks', () => {
    for (const html of [
        '<script>window.__ULTROS_BOOTSTRAP__={}</script>',
        '<div id="boot-progress">',
        '<link id="game-data-preload">',
        '<link rel="preload" href="/data/en.rkyv?v=123">',
        '<link rel="preload" href="/data/en.rkyv.br">',
        "<link href='/pkg/abc/ultros.wasm#module' rel='preload'>",
        '<script src=/pkg/abc/ultros.js></script>',
        '<script>import("/pkg/abc/ultros.js")</script>',
        '<script>fetch(`/data/${lang}.rkyv`)</script>',
        '<script>new URL("device_lists_bg.wasm", import.meta.url)</script>',
    ]) assert.equal(hasClassicStartup(html), true, html);
});
