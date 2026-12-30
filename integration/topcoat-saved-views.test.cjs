'use strict';
const {test, before} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');

let board, views, preferences;
before(async () => {
    globalThis.matchMedia ??= () => ({matches:false});
    const load = name => import('data:text/javascript;base64,' +
        readFileSync(join(__dirname, '../ultros/static/workspace-' + name + '.js')).toString('base64'));
    [board, views, preferences] = await Promise.all([load('board'), load('views'), load('view-state')]);
});

function modeLink(href, current) {
    const attrs = {href, 'aria-current':String(current)};
    return {
        matches:() => false,
        closest:selector => selector === '.tc-flip-modes',
        getAttribute:name => attrs[name],
        setAttribute:(name, value) => { attrs[name] = value; },
        get search() { return attrs.href; }
    };
}

test('local world and DC changes update the saved All trades view and default, leaving Quick picks alone', () => {
    const active = modeLink('?scan=all&metrics=profit,source,dc', true);
    const quick = modeLink('?page=1', false);
    const context = {tool:'flip-finder', world:'Gilgamesh'};
    let applied = {source:''};
    for (const source of ['Cactuar', 'Aether', '']) {
        const next = {source};
        for (const link of [active, quick]) board.updateBoardLink(link, applied, next, 'source');
        applied = next;
        assert.equal(new URLSearchParams(quick.search).has('source'), false);
        const href = views.viewLink(context, {query:active.search, followWorld:true}, false);
        const named = new URL(href, 'https://ultros.invalid').searchParams;
        assert.equal(named.get('world'), context.world);
        const cookie = preferences.viewCookie(context.tool, active.search, false);
        const stored = new URLSearchParams(decodeURIComponent(cookie.split(';')[0].split('=')[1]));
        assert.equal(stored.has('world'), false);
        assert.equal(stored.get('page'), '1');
        for (const query of [named, stored]) {
            assert.equal(query.get('source'), source || null);
            assert.equal(query.get('scan'), 'all');
            assert.equal(query.get('metrics'), 'profit,source,dc');
        }
    }
});

test('clearing a source applied by the server removes it from the active mode on the first edit', () => {
    const link = modeLink('?scan=all&source=Cactuar', true);
    board.updateBoardLink(link, {source:'Cactuar'}, {source:''}, 'source');
    assert.equal(link.search, '?scan=all');
});

test('clearing the last search keeps the current scan explicit and resets stale pages', () => {
    for (const [from, to] of [
        ['?q=iron', '?page=1'],
        ['?world=Jenova&q=iron', '?world=Jenova&page=1'],
        ['?scan=all&page=5&q=iron', '?scan=all'],
    ]) {
        const active = modeLink(from, true);
        board.updateBoardLink(active, {q:'iron'}, {q:''}, '');
        assert.equal(active.search, to);
    }
    const quick = modeLink('/flip-finder?page=1&world=Jenova', false);
    board.updateBoardLink(quick, {q:''}, {q:'iron', source:'Faerie'}, 'source');
    assert.equal(quick.search, '/flip-finder?page=1&world=Jenova&q=iron');
});

test('local All trades edits leave Quick picks with search and basic filters only', () => {
    const quick = modeLink('?page=1&profit=10000&sold=Week', false);
    const active = modeLink('?scan=all&profit=10000&last-sold=7d', true);
    const applied = {source:'', q:'', gf:'', rank:'', dir:''};
    const next = {
        source:'Aether', q:'Iron & Steel', rank:'stack_cost', dir:'asc',
        gf:JSON.stringify({stack_cost:{op:'range', value:',100000'}}),
    };
    for (const link of [active, quick]) board.updateBoardLink(link, applied, next, 'source');
    const current = new URLSearchParams(active.search);
    for (const [key, value] of Object.entries(next)) assert.equal(current.get(key), value);
    assert.deepEqual(Object.fromEntries(new URLSearchParams(quick.search)), {
        page:'1', profit:'10000', sold:'Week', q:'Iron & Steel',
    });
});

test('local Quick picks edits strip only the incompatible Last sold rule from All trades', () => {
    const full = modeLink('?scan=all&rank=profit_per_day&sold=Week', false);
    const quick = modeLink('?page=1&sold=Week', true);
    const sold = {op:'contains', value:'day'};
    const cost = {op:'range', value:',5000'};
    let applied = {gf:''};
    for (const rules of [{sold}, {sold, cost}, {cost}, {}]) {
        const next = {gf:Object.keys(rules).length ? JSON.stringify(rules) : ''};
        for (const link of [quick, full]) board.updateBoardLink(link, applied, next, '');
        assert.equal(new URLSearchParams(quick.search).get('gf'), next.gf || null);
        const target = new URLSearchParams(full.search);
        assert.equal(target.get('sold'), 'Week');
        assert.deepEqual(JSON.parse(target.get('gf')), rules.cost ? {cost} : null);
        applied = next;
    }
    const initial = {rank:'', dir:''}, cheapest = {rank:'cost', dir:'asc'};
    board.updateBoardLink(full, initial, cheapest, '');
    assert.equal(new URLSearchParams(full.search).get('rank'), 'cost');
    board.updateBoardLink(full, cheapest, initial, '');
    assert.equal(new URLSearchParams(full.search).get('rank'), 'profit_per_day');
    assert.equal(new URLSearchParams(full.search).has('dir'), false);
});
