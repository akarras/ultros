// The browser prints, filters and sorts a ranking the server priced. These
// cover the parts where the two could disagree. See topcoat/analysis/board.rs.
const {test, before} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

let board;
before(async () => {
    globalThis.matchMedia ??= () => ({matches:false, addEventListener() {}});
    const source = fs.readFileSync(path.join(__dirname, '../ultros/static/workspace-board.js'), 'utf8');
    board = await import('data:text/javascript,' + encodeURIComponent(source));
});

const number = (key, n, more = {}) => ({key, label:key, unit:'number', asc:false, format:'whole', n, ...more});
const pack = () => board.prepare({
    rank:'profit', asc:false,
    item:[1, 2, 3, 4, 5],
    name:{d:['Iron Ore', 'iron ingot', 'Bronze', 'Cobalt'], i:[0, 1, 2, 3, 0]},
    cols:[
        number('profit', [900, 500, 500, 20, null]),
        number('cost', [10, 50000, 200, null, 7], {asc:true}),
        {key:'sold', label:'Sold', unit:'time', asc:true, n:[7200, 172800, null, 60, 3600],
            text:{d:['2h', '2d', '—', '1m', '1h'], i:[0, 1, 2, 3, 4]}},
        {key:'confidence', label:'Confidence', unit:'text', asc:false, text:{d:['High', 'low', '—'], i:[0, 1, 0, 2, 1]}},
    ],
});
const view = (more = {}) => ({rank:'profit', asc:false, rules:new Map(), ...more});

test('prints exactly what the server prints', () => {
    const {FORMATS} = board;
    assert.equal(FORMATS.whole(1234567), '1,234,567');
    assert.equal(FORMATS.whole(-40), '−40');
    assert.equal(FORMATS.pct(-3), '-3%');
    assert.equal(FORMATS.pct1(-0.1), '-0.1%');
    assert.equal(FORMATS.change(4), '+4.0%');
    assert.equal(FORMATS.change(-0), '-0.0%');
    assert.equal(FORMATS.dec2(1234.5), '1234.50');
    const p = pack();
    assert.equal(board.cell(p.cols[0], 4), '—');
    assert.equal(board.cell(p.cols[2], 1), '2d');
});

test('keeps the server order for its own ranking and sorts missing values last', () => {
    const p = pack();
    assert.deepEqual(board.arrange(p, view()), [0, 1, 2, 3, 4]);
    assert.deepEqual(board.arrange(p, view({asc:true})), [3, 1, 2, 0, 4]);
    assert.deepEqual(board.arrange(p, view({rank:'cost', asc:true})), [4, 0, 2, 1, 3]);
    assert.deepEqual(board.arrange(p, view({rank:'cost'})), [1, 2, 0, 4, 3]);
    assert.deepEqual(board.arrange(p, view({rank:'sold', asc:true})), [3, 4, 0, 1, 2]);
    assert.deepEqual(board.arrange(p, view({rank:'confidence', asc:true})), [0, 2, 1, 4, 3]);
    assert.deepEqual(board.arrange(p, view({rank:'item', asc:true})), [2, 3, 1, 0, 4]);
});

test('reads amounts the way people type them', () => {
    const gain = {unit:'number', asc:false}, cost = {unit:'number', asc:true}, time = {unit:'time', asc:true};
    const bounds = (text, col) => { const r = board.parse(text, col); return r && [r.lo, r.hi]; };
    assert.deepEqual(bounds('50k', gain), [50000, undefined]);
    assert.deepEqual(bounds('50k', cost), [undefined, 50000]);
    assert.deepEqual(bounds('50k+', cost), [50000, undefined]);
    assert.deepEqual(bounds('>1.2m', cost), [1200000, undefined]);
    assert.deepEqual(bounds('<= 1,500', gain), [undefined, 1500]);
    assert.deepEqual(bounds('10-50k', gain), [10000, 50000]);
    assert.deepEqual(bounds('10k to 50k', gain), [10000, 50000]);
    assert.deepEqual(bounds('500-20k', gain), [500, 20000]);
    assert.deepEqual(bounds('-500..-20', gain), [-500, -20]);
    assert.deepEqual(bounds('-500', gain), [-500, undefined]);
    assert.deepEqual(bounds('30%', gain), [30, undefined]);
    assert.deepEqual(bounds('=3', gain), [3, 3]);
    assert.deepEqual(bounds('2d', time), [undefined, 172800]);
    assert.deepEqual(bounds('12', time), [undefined, 43200]);
    assert.deepEqual(bounds('1d-7d', time), [86400, 604800]);
    assert.equal(board.parse('  ', gain), null);
    for (const text of ['abc', '>', '5x', '1..', '<2q']) assert.equal(board.parse(text, gain), undefined, text);
});

test('narrows by several columns and never matches a missing amount', () => {
    const p = pack();
    const by = rules => board.arrange(p, view({rules:new Map(Object.entries(rules))}));
    const col = key => p.byKey.get(key);
    assert.deepEqual(by({cost:board.parse('200', col('cost'))}), [0, 2, 4]);
    assert.deepEqual(by({item:board.parse('IRON', col('item'))}), [0, 1, 4]);
    assert.deepEqual(by({item:board.parse('iron', col('item')), profit:board.parse('600', col('profit'))}), [0]);
    assert.deepEqual(by({confidence:board.parse('low', col('confidence'))}), [1, 4]);
    assert.deepEqual(by({sold:board.parse('2h', col('sold'))}), [0, 3, 4]);
    assert.deepEqual(by({hidden:{lo:1}}), [0, 1, 2, 3, 4]);
});

test('filters survive a trip through the address', () => {
    const p = pack();
    for (const [key, text] of [['cost', '10k-50k'], ['profit', '900'], ['sold', '<2d'], ['item', 'ore'], ['profit', '=3']]) {
        const col = p.byKey.get(key), rule = board.parse(text, col);
        const back = board.adopt(board.wire(rule), col);
        assert.deepEqual([back.lo, back.hi, back.has], [rule.lo, rule.hi, rule.has], text);
        const again = board.parse(back.raw, col);
        assert.deepEqual([again.lo, again.hi, again.has], [rule.lo, rule.hi, rule.has], back.raw);
    }
    const cost = p.byKey.get('cost');
    assert.deepEqual(board.wire({lo:5}), {op:'range', value:'5,'});
    // Comparisons a box cannot show stay on the server.
    for (const filter of [{op:'missing', value:''}, {op:'ne', value:'3'}, {op:'range', value:'-7d,'}, {op:'range', value:','}]) {
        assert.equal(board.adopt(filter, cost), undefined);
    }
});
