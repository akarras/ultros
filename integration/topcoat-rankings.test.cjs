'use strict';
const assert = require('node:assert/strict');
const {test} = require('node:test');
const {runInNewContext} = require('node:vm');
const compareRanking = require('./topcoat-rankings.cjs');
const {compareRecipeEvidence} = require('./topcoat-analyzers.cjs');

const base = 'https://market.invalid';

// Run the probes' page callbacks against one-row fixtures without Puppeteer.
function tab() {
    return {
        goto(href) {
            this.href = href;
            const classic = new URL(href).searchParams.has('full');
            return {status:()=>200, headers:()=>({'x-ultros-renderer':classic?'leptos':'server'})};
        },
        url() { return this.href; },
        waitForSelector() {},
        waitForFunction() {},
        $eval(selector, run, ...args) {
            if (selector === '#tc-dense' || selector === '#tc-trades tbody tr') return true;
            return this.read(selector, run, ...args);
        }
    };
}

test('Trends compares both signed zeros to the Classic dash and still checks changes and item IDs', async () => {
    const page = tab();
    const url = new URL('/trends/Gilgamesh?v=1&sort=units&window=30', base);
    const cells = ['Iron Ore','NQ','','9,999','10,000','—'];
    const classicRow = {
        querySelector:()=>({src:base+'/static/itemicon/5057'}),
        querySelectorAll:()=>cells.map(innerText=>({innerText}))
    };
    const fields = {quality:'NQ',price:'9,999',vwap:'10,000',pct_change:'-0.0%'};
    const item = {dataset:{listItem:'5057'}};
    const row = {querySelector(selector) {
        if (selector === 'th') return item;
        if (selector === 'th span') return {firstChild:{nodeType:3,textContent:'Iron Ore'}};
        return {textContent:fields[selector.split('"')[1]]};
    }};
    const nodes = {
        '[role=grid]': {getAttribute:()=>2,querySelector:()=>classicRow},
        '#tc-results h2': {textContent:'1 result'},
        '#tc-results': {dataset:{tool:'trends',page:'1'}}
    };
    const document = {querySelector:key=>nodes[key],querySelectorAll:()=>[row]};
    page.evaluate = async (run,...args) => structuredClone(await runInNewContext(
        '('+run+')(...args)', {URL,document,Node:{TEXT_NODE:3},args}
    ));
    for (const change of ['-0.0%', '−0.0%', '+0.0%']) {
        fields.pct_change = change;
        assert.equal(await compareRanking(page,url),1);
    }
    fields.pct_change = '-0.1%';
    await assert.rejects(compareRanking(page,url), /#1/);
    fields.pct_change = '-0.0%';
    item.dataset.listItem = '5058';
    await assert.rejects(compareRanking(page,url), /#1/);
});

test('recipe comparison decodes the item market once and rejects a different planner world', async () => {
    const page = tab();
    const world = '红玉海';
    const values = ['100','25%','400','500'];
    const classic = {rank:1,recipe:'/recipe/7',item:'5057',name:'Iron Ore',unverified:false,values};
    const plan = new URL('/recipe/7?output-hq=true',base);
    const market = new URL('/item/'+world+'/5057?quality=hq',base);
    const item = {dataset:{listItem:'5057'}, querySelector:key=>({
        'a':market, 'a span':{firstChild:{textContent:'Iron Ore'}}
    })[key]};
    page.read = (selector,run,fields,hide) => {
        if (selector === '[role=grid]') return {count:1,rows:[classic]};
        if (selector === '#tc-filters') return {world,job:'BSM',suspicious:'1',partial:'1',revenue:'listing-min',window:'7'};
        assert.equal(selector,'#tc-results');
        const row = {querySelector(key) {
            if (key === 'th') return item;
            if (key === 'td:last-child a') return plan;
            return {textContent:values[fields.indexOf(key.split('"')[1])]};
        }};
        return run({querySelector:()=>({textContent:'1 result'}),querySelectorAll:()=>[row]},fields,hide);
    };
    plan.searchParams.set('world',world);
    assert.equal(await compareRecipeEvidence(page,base,world),1);
    for (const wrong of ['Gilgamesh',encodeURIComponent(world)]) {
        plan.searchParams.set('world',wrong);
        await assert.rejects(compareRecipeEvidence(page,base,world), /Lost market/);
    }
});
