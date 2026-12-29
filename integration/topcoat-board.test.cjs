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
    // The same amounts as `durations_read_the_same_in_the_browser` in board.rs.
    for (const [seconds, text] of [[0,'0m'],[59,'59s'],[3600,'1h'],[90061,'1d 1h 1m 1s'],[187506,'2d 4h 5m 6s'],[8640000,'100d']])
        assert.equal(FORMATS.time(seconds), text);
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

const placePack = () => board.prepare({
    rank:'profit', asc:false, source_param:'source',
    item:[1, 2, 3, 4, 5],
    name:{d:['Iron Ore', 'Iron Ingot', 'Bronze', 'Cobalt', 'Mythril'], i:[0, 1, 2, 3, 4]},
    cols:[
        number('profit', [900, 700, 500, 300, 100]),
        {key:'source', label:'Buy on', unit:'text', asc:true, pair:'dc',
            text:{d:['Sargatanas', 'Cactuar', 'Lamia', 'Lamia Prime', '—'], i:[0, 1, 2, 3, 4]}},
        {key:'dc', label:'Buy DC', unit:'text', asc:false, pair:'source',
            text:{d:['Aether', 'Primal', '—'], i:[0, 0, 1, 1, 2]}},
        {key:'confidence', label:'Confidence', unit:'text', asc:false,
            text:{d:['High', 'High+', '—'], i:[0, 1, 0, 1, 2]}},
    ],
});

test('exact text filters match whole values without matching dashes or prefixes', () => {
    const p = placePack();
    const by = rules => board.arrange(p, view({rules:new Map(Object.entries(rules))}));
    const col = key => p.byKey.get(key);

    // Exact match on a place column matches canonically without catching superstrings.
    const lamia = board.parse('lamia', col('source'));
    assert.deepEqual(lamia, {eq:'Lamia', raw:'Lamia'});
    assert.deepEqual(by({source:lamia}), [2]);
    // Substring typing still filters by contains.
    const partial = board.parse('lam', col('source'));
    assert.deepEqual(partial, {has:'lam', raw:'lam'});
    assert.deepEqual(by({source:partial}), [2, 3]);
    // Explicit = prefix forces exact match on any text column.
    const exactConf = board.parse('=high', col('confidence'));
    assert.deepEqual(exactConf, {eq:'high', raw:'=high'});
    assert.deepEqual(by({confidence:exactConf}), [0, 2]);
    assert.equal(board.parse('=   ', col('confidence')), undefined);
    // Dashes are never matched by exact filters.
    assert.deepEqual(by({source:{eq:'—', raw:'=—'}}), []);

    // Round-trip through gf wire format preserves exact semantics for both place and plain text columns.
    for (const [key, input] of [['source', 'sargatanas'], ['dc', 'primal'], ['confidence', '=High']]) {
        const c = col(key), rule = board.parse(input, c);
        const wired = board.wire(rule);
        assert.equal(wired.op, 'eq', key);
        const adopted = board.adopt(wired, c);
        assert.equal(adopted.eq.toLowerCase(), rule.eq.toLowerCase(), key);
        const reparsed = board.parse(adopted.raw, c);
        assert.equal(reparsed.eq.toLowerCase(), rule.eq.toLowerCase(), key);
    }
});

test('adoptSource and toggleRule switch cleanly between world and data center', () => {
    const p = placePack();
    assert.deepEqual(board.adoptSource(p, 'sargatanas'), {col:'source', rule:{eq:'Sargatanas', raw:'Sargatanas'}});
    assert.deepEqual(board.adoptSource(p, 'PRIMAL'), {col:'dc', rule:{eq:'Primal', raw:'Primal'}});
    assert.equal(board.adoptSource(p, 'North-America'), null);
    assert.equal(board.adoptSource(p, '—'), null);
    assert.equal(board.adoptSource(p, ''), null);

    const rules = new Map([['profit', {lo:200, raw:'200'}]]);
    // Activate world filter.
    assert.equal(board.toggleRule(p, rules, 'source', 'sargatanas'), true);
    assert.deepEqual(rules.get('source'), {eq:'Sargatanas', raw:'Sargatanas'});
    assert.deepEqual(rules.get('profit'), {lo:200, raw:'200'});
    assert.deepEqual(board.arrange(p, view({rules})), [0]);

    // Switching to DC clears the paired world filter automatically.
    assert.equal(board.toggleRule(p, rules, 'dc', 'Primal'), true);
    assert.equal(rules.has('source'), false);
    assert.deepEqual(rules.get('dc'), {eq:'Primal', raw:'Primal'});
    assert.deepEqual(board.arrange(p, view({rules})), [2, 3]);

    // Switching back to a world clears DC.
    assert.equal(board.toggleRule(p, rules, 'source', 'Cactuar'), true);
    assert.equal(rules.has('dc'), false);
    assert.deepEqual(rules.get('source'), {eq:'Cactuar', raw:'Cactuar'});
    assert.deepEqual(board.arrange(p, view({rules})), [1]);

    // Clicking the active world toggles it off, leaving other rules intact.
    assert.equal(board.toggleRule(p, rules, 'source', 'cactuar'), false);
    assert.equal(rules.has('source'), false);
    assert.deepEqual(rules.get('profit'), {lo:200, raw:'200'});
    assert.deepEqual(board.arrange(p, view({rules})), [0, 1, 2, 3]);

    // Non-place columns and missing values are ignored.
    assert.equal(board.toggleRule(p, rules, 'confidence', 'High'), false);
    assert.equal(board.toggleRule(p, rules, 'source', '—'), false);
    assert.equal(board.toggleRule(p, rules, 'source', ''), false);
    assert.deepEqual([...rules.keys()], ['profit']);
});

test('confidence sorts by evidence strength and still filters by its localized text', () => {
    const data = pack();
    Object.assign(data.byKey.get('confidence'), {
        n:[3,1,2,0,1], text:{d:['Hoch','Niedrig','Mittel','Unbrauchbar'], i:[0,1,2,3,1]},
    });
    assert.deepEqual(board.arrange(data, view({rank:'confidence'})), [0,2,1,4,3]);
    assert.deepEqual(board.arrange(data, view({rank:'confidence',asc:true})), [3,1,4,2,0]);
    assert.deepEqual(board.arrange(data, view({rules:new Map([['confidence',{has:'niedrig'}]])})), [1,4]);
});

test('column gestures preserve hidden filters, sorts and unrelated widths', async () => {
    const source = fs.readFileSync(path.join(__dirname, '../ultros/static/workspace-headings.js'), 'utf8')
        .replace('import.meta.url', '"http://test/"');
    const {layout} = await import('data:text/javascript,' + encodeURIComponent(source));
    const cols = ['item','cost','profit','best'];
    const params = 'scan=all&rank=best&col-widths=cost.90.best.170&source=Siren&gf=filter';
    const move = layout(params,cols,'best','cost');
    assert.equal(move.get('metrics'),'best,cost,profit');
    assert.equal(move.get('gf'),'filter');
    assert.equal(move.get('rank'),'best');
    assert.equal(move.get('source'),'Siren');
    assert.equal(layout(params,cols,'cost','right').get('metrics'),'profit,cost,best');
    assert.equal(layout(params,cols,'cost','fit',900).get('col-widths'),'cost.800.best.170');
    assert.equal(layout(params,cols,'profit','hide').get('metrics'),'cost,best');
    assert.equal(layout(params,['item','cost'],'cost','hide'),undefined);
    assert.equal(layout(params,cols,'cost','left'),undefined);
    // An older address names its columns another way. One list replaces both.
    const old = layout('cols=cost,profit&col-order=cost.profit&q=ore',['item','cost','profit'],'profit','left');
    assert.equal(old.toString(),'q=ore&metrics=profit%2Ccost');
});

test('changed columns keep a phone headline and leave the market link its own fields', async () => {
    const source = fs.readFileSync(path.join(__dirname, '../ultros/static/workspace-board-columns.js'), 'utf8')
        .replace('import.meta.url', '"http://test/"');
    const {readWidths, headline, marketColumns} = await import('data:text/javascript,' + encodeURIComponent(source));
    assert.deepEqual([...readWidths('cost.90.item.320')], [['cost','90'],['item','320']]);
    assert.equal(readWidths('').size, 0);
    const charts = new Set(['market-trend-7']);
    const cols = (...keys) => keys.map(key => ({key}));
    assert.equal(headline(cols('cost','value','profit'), charts), 'profit');
    assert.equal(headline(cols('cost','sold','trend','market-trend-7'), charts), 'sold');
    assert.equal(headline(cols('trend'), charts), undefined);
    // Off: the link adds its fields. On: it drops whichever are shown.
    assert.deepEqual(marketColumns(['sold','cost'], ['cost','market-sale-median','market-trend-7']),
        ['sold','cost','market-sale-median','market-trend-7']);
    assert.deepEqual(marketColumns(['sold','market-world'], ['cost']), ['sold']);
});

test('English signed-out board scripts stay within 62 KiB gzip including the idle board', () => {
    const {gzipSync} = require('node:zlib');
    const bytes = ['', '-runtime', '-locations', '-bar', '-tables', '-analysis', '-board']
        .map(id => gzipSync(fs.readFileSync(path.join(__dirname, '../ultros/static/workspace' + id + '.js'))).length)
        .reduce((total, size) => total + size, 0);
    assert.ok(bytes <= 62 * 1024, 'Cold script total was ' + bytes + ' bytes');
});

test('follow-up checks the same quality after capture and compares both sorts on one snapshot', () => {
    const {picks,check} = require('../scripts/flip_followup.cjs');
    const groups = picks({
        item:[1,2],quality:{d:['hq','nq-only'],i:[0,1]},cols:[
            {key:'source',text:{d:['Siren']}},number('cost',[5000,6000]),number('safe',[9500,7000]),
            number('best',[3000,200]),number('profit_per_day',[10000,20000]),
        ],
    });
    assert.equal(groups.best[0].id,1);
    assert.equal(groups.profit_per_day[0].id,2);
    const since = Date.parse('2026-12-28T00:00:00Z');
    const source = {listings:[[{hq:true,quantity:2,price_per_unit:5000}]]};
    const sale = {hq:true,price_per_item:10000,sold_date:'2026-12-28T12:00:00'};
    const home = {sales:[{...sale,hq:false},{...sale,sold_date:'2026-12-27T23:00:00'}]};
    assert.deepEqual(check(groups.best[0],since,source,home),{available:true,supported:false,profitable:false});
    home.sales.push(sale);
    assert.deepEqual(check(groups.best[0],since,source,home),{available:true,supported:true,profitable:true});
});
