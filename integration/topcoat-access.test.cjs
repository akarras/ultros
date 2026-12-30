'use strict';
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {test} = require('node:test');
const {setImmediate: flush} = require('node:timers/promises');

const moduleUrl = source => 'data:text/javascript;base64,' + Buffer.from(source).toString('base64');
const runtime = moduleUrl('export function mount(root) { root.mounts++; }');
const source = readFileSync(require.resolve('../ultros/static/workspace-access.js'), 'utf8');
const access = import(moduleUrl(source.replace("'./workspace-runtime.js'", JSON.stringify(runtime))));

async function groupPage(t, done) {
    const {enableAccess} = await access;
    const page = new AbortController();
    const events = [];
    const root = {mounts: 0};
    const sync = {disabled: false};
    const notice = {
        parentElement: root, isConnected: true, dataset: {done: String(done)},
        dispatchEvent(event) { events.push(event.type); },
    };
    const state = {scroll: 120};
    const replaced = [];
    const globals = {
        document: {
            querySelector: s => s === '#tc-sync' ? notice : s === '#tc-group button[value="sync"]' ? sync : null,
            querySelectorAll: () => [],
        },
        location: new URL('https://ultros.invalid/groups/7?tab=roles&status=import.6#tc-roles'),
        history: {state, replaceState(value, _, url) { replaced.push([value, url.href]); }},
    };
    for (const [key, value] of Object.entries(globals)) {
        const previous = Object.getOwnPropertyDescriptor(globalThis, key);
        Object.defineProperty(globalThis, key, {value, configurable: true});
        t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key]);
    }
    t.mock.timers.enable({apis: ['setInterval']});
    t.after(() => page.abort());
    enableAccess(page.signal);
    await flush();
    assert.deepEqual(replaced, [[state, 'https://ultros.invalid/groups/7?tab=roles#tc-roles']]);
    return {notice, root, events, page, sync};
}

test('an import completed before redirect clears the status without starting a poll', async t => {
    const {root, events} = await groupPage(t, true);
    assert.equal(root.mounts, 0);
    t.mock.timers.tick(36000);
    assert.deepEqual(events, []);
});

test('a delayed import polls while visible and stops after reconciliation', async t => {
    const {notice, root, events, sync} = await groupPage(t, false);
    assert.equal(root.mounts, 1);
    assert.equal(sync.disabled, true);
    document.hidden = true;
    t.mock.timers.tick(36000);
    document.hidden = false;
    t.mock.timers.tick(3000);
    notice.dataset.done = 'true';
    t.mock.timers.tick(36000);
    assert.deepEqual(events, ['poll']);
    assert.equal(sync.disabled, false);
});

test('leaving a pending import cancels its poll', async t => {
    const {page, events} = await groupPage(t, false);
    t.mock.timers.tick(3000);
    page.abort();
    t.mock.timers.tick(36000);
    assert.deepEqual(events, ['poll']);
});

test('a stalled sync expires once after ten unanswered polls', async t => {
    const {events, sync} = await groupPage(t, false);
    for (let n = 0; n < 15; ++n) t.mock.timers.tick(3000);
    assert.deepEqual(events, [...Array(10).fill('poll'), 'expire']);
    assert.equal(sync.disabled, false);
});

test('changing the group clears the role and blocks both previous grants until the selection matches', async t => {
    const {enableAccess} = await access;
    const page = new AbortController();
    const change = {hidden: false};
    const picker = Object.assign(new EventTarget(), {value: '7', form: {hidden: true}});
    const group = {value: '7'}, role = {value: '12'};
    const grants = [group, role].map(field => Object.assign(new EventTarget(), {elements: [field, {}, {}]}));
    const nodes = {
        '#tc-change-group': change, '#tc-team select[name=group]': picker,
        '#tc-team input[name=group]': group, '#tc-team select[name=role]': role,
    };
    const document = {
        querySelector: s => nodes[s] ?? null,
        querySelectorAll: s => s === '#tc-team form[method=post]' ? grants : [],
    };
    const window = new EventTarget();
    for (const [key, value] of Object.entries({document, window})) {
        const previous = Object.getOwnPropertyDescriptor(globalThis, key);
        Object.defineProperty(globalThis, key, {value, configurable: true});
        t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key]);
    }
    t.after(() => page.abort());
    enableAccess(page.signal);
    const blocked = expected => {
        for (const form of grants) {
            assert.ok(form.elements.every(field => !!field.disabled === expected));
            assert.equal(form.dispatchEvent(new Event('submit', {cancelable: true})), !expected);
        }
    };
    assert.equal(role.value, '12');
    blocked(false);
    picker.value = '8';
    picker.dispatchEvent(new Event('change'));
    assert.equal(role.value, '');
    blocked(true);
    assert.equal(picker.form.hidden, false);
    assert.equal(change.hidden, true);
    picker.value = '7';
    picker.dispatchEvent(new Event('input'));
    assert.equal(role.value, '');
    blocked(false);
    role.value = '12';
    picker.value = '';
    window.dispatchEvent(new Event('pageshow'));
    assert.equal(role.value, '');
    blocked(true);
    picker.value = '7';
    picker.dispatchEvent(new Event('change'));
    picker.value = '8'; // A script or restored form can bypass input/change.
    assert.equal(grants[0].dispatchEvent(new Event('submit', {cancelable: true})), false);
    blocked(true);
});
