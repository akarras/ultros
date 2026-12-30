'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');

test('live quote warnings follow sale tax, integer rounding and missing offers', async () => {
    const {noMargin} = await import('../ultros/static/workspace-flip-rows.js');
    assert.equal(noMargin(100, 106, true), true);
    assert.equal(noMargin(100, 107, true), false);
    assert.equal(noMargin(100, 106, false), false);
    assert.equal(noMargin(100, 100, false), true);
    assert.equal(noMargin(null, 106, false), true);
    assert.equal(noMargin(100, null, true), false);
});

test('a filtered flip retains its quoted stack and verification link across a local sort', async () => {
    globalThis.matchMedia ??= () => ({matches:false});
    const {prepare, arrange, adoptSource, sameOffer} = await import('../ultros/static/workspace-board.js');
    const pack = prepare({
        rank:'best', asc:false, item:[5057,5057,5058], qty:[99,2,4],
        name:{d:['Iron Ore','Silver Ore'],i:[0,0,1]},
        quality:{d:['nq','hq'],i:[0,1,0]}, warning:{d:['']},
        meta:{d:['NQ · Siren','HQ · Ravana','NQ · Ravana'],i:[0,1,2]},
        note:['Siren','Ravana','Ravana'],
        href:{d:['/item/Cactuar/{}?quality=nq','/item/Cactuar/{}?quality=hq'],i:[0,1,0]},
        action:{d:['/item/Cactuar/{}?compare-buy-from=Siren&quality=nq#tc-trade',
            '/item/Cactuar/{}?compare-buy-from=Ravana&quality=hq#tc-trade',
            '/item/Cactuar/{}?compare-buy-from=Ravana&quality=nq#tc-trade'],i:[0,1,2]},
        cols:[
            {key:'source',pair:'dc',text:{d:['Siren','Ravana'],i:[0,1,1]}},
            {key:'stack_cost',n:[99000,2000,1600]},
        ],
    });
    const {col,rule} = adoptSource(pack, 'ravana');
    const view = {rank:'stack_cost', asc:true, rules:new Map([[col,rule]]), find:'ore'};
    assert.deepEqual(arrange(pack, view), [2,1]);
    view.find = 'iron ore';
    const [row] = arrange(pack, view);
    const link = href => ({getAttribute: () => href});
    const head = {
        dataset:{listItem:'5057',listQuality:'hq',listQuantity:'2'},
        querySelector: selector => selector === 'small' ? {textContent:'HQ · Ravana'} :
            link('/item/Cactuar/5057?quality=hq'),
    };
    const tr = {cells:[head], dataset:{note:'Ravana'}, querySelector:() =>
        link('/item/Cactuar/5057?compare-buy-from=Ravana&quality=hq#tc-trade')};
    assert.ok(sameOffer(tr, pack, row));
    head.dataset.listQuantity = '99';
    assert.equal(sameOffer(tr, pack, row), false);
});
