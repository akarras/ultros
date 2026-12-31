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

test('scrip rankings keep coverage ahead of price and filter the unrounded cost', () => {
    const p = board.prepare({
        rank:'amount', asc:false, item:[40, 30, 20, 10, 50], tier:[2, 0, 0, 0, 1],
        name:{d:['Turn-in']},
        cols:[
            number('amount', [150, 130, 120, 100, 200]),
            number('cost', [null, 800, 800, 1004, 10]),
            number('efficiency', [null, 800/130, 800/120, 1004/100, 10/200], {
                text:{d:['—', '6.2', '6.7', '10.0', '0.1'], i:[0,1,2,3,4]},
            }),
        ],
    });
    const sorted = (rank, asc) => board.arrange(p, view({rank, asc}));
    assert.deepEqual(sorted('cost',true), [2,1,3,4,0]);
    assert.deepEqual(sorted('cost',false), [3,2,1,4,0]);
    assert.deepEqual(sorted('amount',true), [3,2,1,0,4]);
    assert.deepEqual(sorted('efficiency',false), [3,2,1,4,0]);
    const col = p.byKey.get('efficiency');
    assert.equal(board.cell(col,3), '10.0');
    const rule = board.adopt({op:'lte',value:'10'}, col);
    const rules = new Map([['efficiency', rule]]);
    assert.deepEqual(board.arrange(p,view({rank:'efficiency',asc:true,rules})), [1,2,4]);
});

test('changing scrip ranking reselects the reward before filtering and exporting', async () => {
    const {csvCell} = await import('../ultros/static/workspace-analysis.js');
    const base = 'https://ultros.invalid/scrip-sources/Siren';
    const gf = JSON.stringify({amount:{op:'gte',value:'150'}});
    const query = new URLSearchParams({rank:'efficiency', dir:'asc', page:'3', q:'Rarefied', gf,
        job:'BSM', lang:'fr', metrics:'amount,currency', 'col-widths':'amount.120'});
    // The server only sends the winning reward for an item. A 1,000 gil
    // craft pays 200 purple (5 gil/scrip) or 100 orange (10 gil/scrip).
    const response = (rank, asc, amount, currency) => board.prepare({
        rerank:true, rank, asc, item:[5057], name:{d:['Rarefied turn-in']},
        meta:{d:['BSM']}, warning:{d:['']}, note:['Craft'], href:{d:['/item/Siren/{}']},
        cols:[number('amount',[amount]), {key:'currency', unit:'text', text:{d:[currency]}}],
    });
    const csv = (p, rule) => {
        const rules = new Map(rule ? [['amount',board.adopt(rule,p.cols[0])]] : []);
        const order = board.arrange(p,view({rank:p.rank,asc:p.asc,rules}));
        return board.records(p,order,base).map(row => row.map(csvCell).join(','));
    };
    const old = response('efficiency',true,200,'Purple');
    const active = view({rank:old.rank,asc:old.asc});
    let target;
    const select = board.rankSelector(old,active,() => query, href => { target = new URL(href,base); },
        () => assert.fail('cannot rerank discarded rewards locally'));
    select('amount',true);
    const expected = new URLSearchParams(query);
    expected.delete('page');
    expected.set('rank','amount');
    assert.equal(target.searchParams.toString(),expected.toString());
    assert.equal(active.rank,'efficiency');
    assert.match(csv(old,JSON.parse(gf).amount)[0], /,200,"Purple",/);
    const fresh = response('amount',true,100,'Orange');
    assert.deepEqual(csv(fresh,JSON.parse(target.searchParams.get('gf')).amount),[]);
    assert.deepEqual(csv(fresh),['"Rarefied turn-in","BSM",100,"Orange","Craft","https://ultros.invalid/item/Siren/5057"']);
    select('efficiency',false);
    assert.equal(target.searchParams.get('dir'),'desc');
    assert.equal(active.asc,true);
});

test('single-payout boards still rank locally', () => {
    const active = view({rank:'efficiency',asc:true});
    let updated = false;
    const p = board.prepare({cols:[number('amount',[100])]});
    const select = board.rankSelector(p,active,assert.fail,assert.fail,top => { updated = top; });
    select('amount',false);
    assert.deepEqual(active,view({rank:'amount',asc:false}));
    assert.equal(updated,true);
});

test('reversing a hidden ranking asks the server and retains hidden predicates', () => {
    const p = board.prepare({rank:'cost',asc:true,cols:[number('profit',[100])]});
    const active = view({rank:p.rank,asc:p.asc});
    const gf = JSON.stringify({level:{op:'gte',value:'55'}});
    const query = new URLSearchParams({metrics:'profit',rank:'cost',gf,page:'2'});
    let target;
    board.rankSelector(p,active,() => query, href => { target = new URL(href,'https://ultros.invalid'); },
        assert.fail)('cost',false);
    assert.equal(target.searchParams.get('gf'),gf);
    assert.equal(target.searchParams.get('rank'),'cost');
    assert.equal(target.searchParams.get('dir'),'desc');
    assert.equal(target.searchParams.has('page'),false);
    assert.equal(active.asc,true);
});

test('recipe order uses output availability and recipe ID with hidden price and repeated items', () => {
    const p = board.prepare({
        rank:'profit', asc:false, recipe:[50,90,30,20], item:[10,20,20,5], tier:[0,0,0,1],
        name:{d:['Recipe']}, meta:{d:['Craft']}, warning:{d:['',' · Partial'],i:[0,1,0,0]},
        href:{d:['/item/Siren/{}']}, note:['A','B','C','D'],
        cols:[number('cost',[200,50,50,10]),number('missing',[0,2,0,0])],
    });
    const sorted = (rank,asc) => board.arrange(p,view({rank,asc}));
    assert.deepEqual(sorted('cost',true), [2,1,0,3]);
    assert.deepEqual(sorted('cost',false), [0,2,1,3]);
    assert.deepEqual(sorted('missing',false), [1,2,0,3]);
    assert.deepEqual(board.records(p, sorted('cost',true), 'https://ultros.invalid').map(r=>r.at(-2)),
        ['C','B','A','D']);
    delete p.tier;
    assert.deepEqual(sorted('cost',true), [3,2,1,0]);
});

test('market filters and ordering read canonical tokens while CSV shows the translated cells', () => {
    const id = 'market-confidence';
    const p = board.prepare({
        rank:'profit', asc:false, item:[10,20,30], name:{d:['Craft']}, note:['A','B','C'],
        meta:{d:['BSM']}, warning:{d:['']}, href:{d:['/item/Siren/{}']},
        cols:[{key:id,unit:'text',text:{d:['Faible','Élevé','—'],i:[0,1,2]},
            tokens:{d:['High','Low','—'],i:[1,0,2]}}],
    });
    assert.deepEqual(board.arrange(p,view({rank:id,asc:true})), [1,0,2]);
    const rule = board.adopt({op:'eq',value:'High'},p.byKey.get(id));
    const order = board.arrange(p,view({rules:new Map([[id,rule]])}));
    assert.deepEqual(order,[1]);
    assert.equal(board.records(p,order,'https://ultros.invalid')[0][2],'Élevé');
});

test('active currency and shopping-stop filters match individual server values', () => {
    const p = board.prepare({
        rank:'cost', asc:true, item:[1,2,3], name:{d:['Example']},
        cols:[
            {key:'currency', unit:'text', text:{d:['Orange crafters','Purple crafters'],i:[0,1,0]}, n:[0,1,0],
                members:[["Orange Crafters' Scrip",'Orange crafters','OrangeCrafters'],['Purple crafters','PurpleCrafters']]},
            {key:'trip_stops', unit:'text', text:{d:['Siren (Aether)','No travel','—'],i:[0,1,2]},
                members:[[],['Aether','Siren']], n:[1,0,null]},
        ],
    });
    const filtered = (id, op, value) => {
        const rule = board.adopt({op,value}, p.byKey.get(id));
        return board.arrange(p, view({rank:'cost',asc:true,rules:new Map([[id,rule]])}));
    };
    assert.deepEqual(filtered('currency','eq','OrangeCrafters'), [0,2]);
    assert.deepEqual(filtered('currency','contains',"Crafters' Scrip"), [0,2]);
    assert.deepEqual(filtered('trip_stops','eq','aether'), [0]);
    assert.deepEqual(filtered('trip_stops','contains','No travel'), []);
    assert.deepEqual(board.arrange(p,view({rank:'trip_stops',asc:true})), [1,0,2]);
});

test('leve and venture ties use task then item ID regardless of direction or previous order', () => {
    // Task IDs 90, 10, 10, 5. The two turn-ins for 10 compare by item.
    const p = board.prepare({
        rank:'profit', asc:false, tie:[3,2,1,0], item:[6,7,5,8],
        name:{d:['Reward']}, cols:[number('level',[80,80,80,70])],
    });
    const sorted = asc => board.arrange(p,view({rank:'level',asc}));
    assert.deepEqual(sorted(true), [3,2,1,0]);
    assert.deepEqual(sorted(false), [2,1,0,3]);
});

test('Quick picks price order does not decide ties when switching to buy cost', () => {
    const p = board.prepare({
        rank:'price', asc:true, item:[20,10], tie:[1,0], name:{d:['Reward']},
        cols:[number('price',[200,300]),number('cost',[100,100])],
    });
    const rows = board.arrange(p,view({rank:'cost',asc:true}));
    assert.deepEqual(rows.map(index => p.item[index]), [10,20]);
});

test('reversing profit preserves item and quality ties even when quality is hidden', () => {
    const p = board.prepare({
        rank:'cost', asc:true, item:[90,10,90,10], tie:[3,1,2,0],
        quality:{d:['hq','nq'],i:[0,0,1,1]}, name:{d:['Vendor']},
        cols:[number('profit',[50,20,50,20])],
    });
    const rows = asc => board.arrange(p,view({rank:'profit',asc}));
    assert.deepEqual(rows(true), [3,1,2,0]);
    assert.deepEqual(rows(false), [2,0,3,1]);
});

test('leve search and sorting use both the quest and turn-in even with hidden columns', () => {
    const p = board.prepare({
        rank:'profit', asc:false, item:[1,2], cols:[],
        name:{d:['Apple','Zircon'],i:[0,1]}, item_key:{d:['Zebra Apple','Amber Zircon'],i:[0,1]},
        alt:{d:['Quest Pear','Dream Ruby'],i:[0,1]},
    });
    assert.deepEqual(board.arrange(p,view({rank:'item',asc:true})), [1,0]);
    assert.deepEqual(board.arrange(p,view({find:'Amber Zir'})), [1]);
    assert.deepEqual(board.arrange(p,view({find:'Quest Pe'})), [0]);
    assert.deepEqual(board.arrange(p,view({find:'Quest Apple'})), []);
    assert.deepEqual(board.arrange(p,view({rules:new Map([['item',{has:'amber'}]])})), [1]);
});

test('row reuse rejects stale listing worlds, warnings and inspector actions at the same price', () => {
    const p = {
        item:[5057], quality:{d:['hq']}, meta:{d:['HQ · Faerie']}, warning:{d:[' · Partial']},
        note:['100 gil'], href:{d:['/item/Faerie/{}?quality=hq']}, action:{d:['/recipe/7']},
    };
    const link = href => ({getAttribute: attr => attr === 'href' ? href : null});
    const nodes = {small:{textContent:'HQ · Faerie · Partial'}, a:link('/item/Faerie/5057?quality=hq')};
    const head = {dataset:{listItem:'5057',listQuality:'hq'}, querySelector: s => nodes[s]};
    const tr = {cells:[head], dataset:{note:'100 gil'}, querySelector: () => link('/recipe/7')};
    assert.ok(board.sameOffer(tr,p,0));
    const input = {id:7,quality:'hq',href:'/item/Faerie/7?quality=hq'};
    const withInput = {...p,ingredient:[input]};
    assert.equal(board.sameOffer(tr,withInput,0), false);
    tr.querySelector = selector => selector === 'td [data-list-item] a' ? link(input.href) : link('/recipe/7');
    assert.ok(board.sameOffer(tr,withInput,0));
    assert.equal(board.sameOffer(tr,{...p,qty:[3]},0), false);
    head.dataset.listQuantity='3';
    assert.ok(board.sameOffer(tr,{...p,qty:[3]},0));
    const batch = {items:['[[7,3,"nq","Silver"]]']};
    assert.equal(board.sameOffer(tr,{...p,batch},0), false);
    nodes['.tc-list-batch']={dataset:{listItems:batch.items[0]}};
    assert.ok(board.sameOffer(tr,{...p,batch},0));
    batch.items[0]='[[7,2,"nq","Silver"]]';
    assert.equal(board.sameOffer(tr,{...p,batch},0), false);
    for (const [key, stale] of [['meta','HQ · Siren'], ['warning',''], ['href','/item/Siren/{}?quality=hq'], ['action','/recipe/8']]) {
        assert.equal(board.sameOffer(tr,{...p,[key]:{d:[stale]}},0), false, key);
    }
});

test('a scrip ingredient keeps its own market link, copy label and quality after sorting', () => {
    const el = (tag, textContent, className) => ({
        tag, textContent, className, dataset:{},
        append(link, actions) { this.link=link; this.actions=actions; },
        querySelector(s) { return this.actions[s]; },
    });
    const tools={cloneNode:()=>({'.tc-list-pick':{},'.tc-copy-row':{dataset:{}}})};
    const shown = board.ingredientChoice(el,tools,{id:7,quality:'hq',href:'/item/Siren/7?quality=hq'},'Silver');
    assert.deepEqual(shown.dataset,{listItem:7,listQuality:'hq'});
    assert.equal(shown.link.href,'/item/Siren/7?quality=hq');
    assert.equal(shown.link.textContent,'Silver');
    assert.equal(shown.actions['.tc-copy-row'].dataset.copy,'Silver');
    assert.equal(shown.actions['.tc-list-pick'].ariaLabel,'Add Silver to a list');
});

test('filtered workshop rows rebuild their own localized purchase batch independently of the CSV note', () => {
    const materials = [[2,12,'nq-only','シャード'],[5057,1,'nq','鉄'],[5058,3,'nq','鋼'],[5111,7,'nq-only','鉄鉱']];
    const p = board.prepare({
        rank:'cost', asc:true, item:[9461,9462], name:{d:['工房 A','工房 B'],i:[0,1]},
        meta:{d:['NQ']},warning:{d:['']},note:['A','B · 12 × シャード'],
        href:{d:['/item/Siren/{}']}, cols:[number('cost',[7,15])],
        batch:{label:'素材を追加…',title:'所持品を除くプロジェクト素材を確認',items:[null,JSON.stringify(materials)]},
    });
    const order = board.arrange(p, view({rank:'cost',find:'工房 B'}));
    assert.deepEqual(order,[1]);
    const row = order[0], label = p.name.d[p.name.i[row]];
    const button = board.batchButton((tag,textContent,className) => ({tag,textContent,className,dataset:{}}),
        p.batch,row,label);
    assert.equal(button.title,p.batch.title);
    assert.equal(button.ariaLabel,'素材を追加… · 工房 B');
    assert.deepEqual(JSON.parse(button.dataset.listItems), materials);
    assert.deepEqual(board.records(p,order,'https://ultros.invalid'),
        [['工房 B','NQ','15',p.note[row],'https://ultros.invalid/item/Siren/9462']]);
});

test('view export covers all filtered pages in rank order with the same context as page CSV', async () => {
    const {pageCsv,csvCell} = await import('../ultros/static/workspace-analysis.js');
    const base = 'https://ultros.invalid';
    const item = Array.from({length:93}, (_, i) => 5057 + i);
    const p = board.prepare({
        item, rank:'cost', asc:true, name:{d:['Example']}, note:item.map(id => 'Offer ' + id),
        meta:{d:['HQ · Faerie']}, warning:{d:[' · Partial · 2 unpriced inputs']},
        href:{d:['/item/Faerie/{}?quality=hq']}, cols:[number('cost',item)],
    });
    const rules = new Map([['cost',board.adopt({op:'lte', value:'5141'}, p.cols[0])]]);
    const order = board.arrange(p,view({rank:'cost',asc:false,rules}));
    const exported = board.records(p, order, base);
    assert.equal(exported.length,85);
    const expected = item.filter(id => id <= 5141).reverse();
    assert.deepEqual(exported.map(row => row.at(-1)), expected.map(id => base + '/item/Faerie/' + id + '?quality=hq'));
    const csv = [];
    for (let start = 0; start < expected.length; start += 40) {
        const rows = expected.slice(start,start + 40).map(id => {
            const anchor = {
                href:base + '/item/Faerie/' + id + '?quality=hq',
                querySelector: s => s === 'span' ? {firstChild:{textContent:'Example'}} :
                    {textContent:'HQ · Faerie · Partial · 2 unpriced inputs'},
            };
            return {dataset:{note:'Offer ' + id}, cells:[
                {querySelector:() => anchor}, {querySelector:() => null, textContent:id.toLocaleString('en-US')}, {},
            ]};
        });
        const page = pageCsv({tHead:{rows:[{cells:[{},{textContent:'Cost'},{}]}]}, tBodies:[{rows}]});
        csv.push(...page.trimEnd().split('\r\n').slice(1));
    }
    assert.deepEqual(exported.map(row => row.map(csvCell).join(',')),csv);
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
    for (const input of ['=1000000000001','=1 000 000 000 001','=1_000_000_000_001']) {
        assert.deepEqual(bounds(input, gain), [1000000000001,1000000000001]);
    }
    assert.deepEqual(bounds('=123456789.123456', gain), [123456789.123456,123456789.123456]);
    assert.deepEqual(bounds('=0.12345678', gain), [0.123457,0.123457]);
    assert.deepEqual(bounds('2d', time), [undefined, 172800]);
    assert.deepEqual(bounds('12', time), [undefined, 43200]);
    assert.deepEqual(bounds('1d-7d', time), [86400, 604800]);
    assert.equal(board.parse('  ', gain), null);
    for (const text of ['abc', '>', '5x', '1..', '<2q']) assert.equal(board.parse(text, gain), undefined, text);
});

test('saved numeric equality and view CSV use the exact cost behind rounded cells', () => {
    const col = number('efficiency',[10.04,10.01,null],{text:{d:['10.0','—'],i:[0,0,1]}});
    const p = board.prepare({
        rank:'efficiency', asc:true, item:[10,20,30], name:{d:['Craft']}, note:['A','B','C'],
        meta:{d:['BSM']}, warning:{d:['']}, href:{d:['/item/Siren/{}']}, cols:[col],
    });
    const rule = board.adopt({op:'eq',value:'10.01'},col);
    assert.deepEqual(board.wire(rule),{op:'range',value:'10.01,10.01'});
    const order = board.arrange(p,view({rank:'efficiency',asc:true,rules:new Map([['efficiency',rule]])}));
    assert.deepEqual(board.records(p, order, 'https://ultros.invalid'),[
        ['Craft','BSM','10.0','B','https://ultros.invalid/item/Siren/20'],
    ]);
    assert.equal(board.adopt({op:'eq',value:'Infinity'},col),undefined);
});

test('browser CSV normalizes French and German gil grouping like a server export', async t => {
    const {csvCell} = await import('../ultros/static/workspace-analysis.js');
    const old = globalThis.__ultrosI18n;
    t.after(() => { if (old) globalThis.__ultrosI18n = old; else delete globalThis.__ultrosI18n; });
    globalThis.__ultrosI18n = {locale:() => 'fr'};
    assert.equal(csvCell('−1\u202f234\u202f567'),'-1234567');
    assert.equal(csvCell('1\u202f23'),'"1\u202f23"');
    globalThis.__ultrosI18n = {locale:() => 'de'};
    assert.equal(csvCell('+1.234.567'),'1234567');
    assert.equal(csvCell('1.20'),'1.20');
    assert.equal(csvCell('−1.234%'),'-1.234%');
    assert.equal(csvCell('=1.234'),'"\'=1.234"');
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
    // All trades keeps its own listing total, and does not bring back a hidden one.
    assert.deepEqual(marketColumns(['market-alive','market-world'], ['cost'], true), ['market-alive']);
    assert.deepEqual(marketColumns(['cost'], ['market-alive','market-world'], true), ['cost','market-world']);
    assert.deepEqual(marketColumns(['cost','market-alive'], ['market-world']), ['cost','market-world']);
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
