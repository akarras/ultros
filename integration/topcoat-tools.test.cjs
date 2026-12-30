// Run with node --test integration/topcoat-tools.test.cjs
'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');

function loadModule(name) {
    const source = readFileSync(join(__dirname, '../ultros/static/workspace-' + name + '.js'));
    return import('data:text/javascript;base64,' + source.toString('base64'));
}
const views = loadModule('views');
const analysis = loadModule('analysis');
const base = 'https://ultros.invalid';
const context = {
    tool:'flip-finder',path:'/flip-finder/Gilgamesh',world:'Gilgamesh',
    lang:'en',worlds:['Gilgamesh','Faerie']
};

test('old filter views retain advanced settings, optional world pin and current language',async()=>{
    const {viewLink} = await views;
    const query = '?lang=fr&fb=%2520&roi=10&cols=name%2Cprofit&full=0';
    const url = new URL(viewLink(context,{name:'My view',query,world:'Faerie'},true),base);
    assert.equal(url.pathname,'/flip-finder/Faerie');
    assert.deepEqual(Object.fromEntries(url.searchParams),
        {lang:'en',fb:'%20',roi:'10',cols:'name,profit',full:'1',v:'1'});
    assert.equal(new URL(viewLink(context,{query,world:null},true),base).pathname,context.path);
    assert.equal(viewLink(context,{query,world:'../../profile'},true),null);
    assert.equal(viewLink(context,{query,world:'//bad.example'},true),null);
});

test('beta filters restore the saved market and start on page one',async()=>{
    const {viewLink} = await views;
    const url = new URL(viewLink(context,{query:'?page=6&world=Faerie&lang=ja&profit=350&full=1'},false),base);
    assert.equal(url.pathname,'/flip-finder');
    assert.deepEqual(Object.fromEntries(url.searchParams),{world:'Faerie',profit:'350',lang:'en'});
    const safe = new URL(viewLink(context,{query:'https://bad.example/something'},false),base);
    assert.equal(safe.origin,base);
    assert.equal(safe.pathname,'/flip-finder');
});

test('portable beta views follow the applied market without changing buy filters or picking another default',async()=>{
    const {viewLink} = await views;
    for(const [tool,path] of [
        ['flip-finder','/flip-finder/Gilgamesh'],['vendor-sell','/vendor-sell/Gilgamesh'],
        ['items','/items/category/10'],['currency-exchange','/currency-exchange/25']
    ]){
        const ctx={...context,tool,path};
        const entry={followWorld:true,query:'?world=Faerie&source=Cactuar&page=6&lang=ja&profit=10'};
        const url=new URL(viewLink(ctx,entry,false),base);
        assert.equal(url.pathname,tool==='items'||tool==='currency-exchange'?path:'/'+tool);
        assert.deepEqual(Object.fromEntries(url.searchParams),{source:'Cactuar',lang:'en',profit:'10',world:'Gilgamesh'});
        const empty=new URL(viewLink(ctx,{followWorld:true,query:''},false),base);
        assert.equal(empty.searchParams.get('page'),'1');
        assert.equal(empty.searchParams.get('world'),'Gilgamesh');
        assert.equal(new URL(viewLink(ctx,{...entry,followWorld:'false'},false),base).searchParams.get('world'),'Faerie');
    }
});

test('advanced grids inherit current market and category even for old saved views',async()=>{
    const {viewLink} = await views;
    const input = {query:'?world=Faerie&lang=ja&gf=x&dir=desc'};
    const item = {...context,tool:'items',path:'/items/category/10',lang:''};
    const url = new URL(viewLink(item,input,true),base);
    assert.equal(url.pathname,item.path);
    assert.equal(url.searchParams.has('lang'),false);
    assert.equal(url.searchParams.get('world'),'Gilgamesh');
    assert.equal(url.searchParams.get('gf'),'x');
    const recipe = {...context,tool:'recipe-analyzer',path:'/recipe-analyzer'};
    const table = new URL(viewLink(recipe,input,true),base);
    assert.equal(table.pathname,'/recipe-analyzer/Gilgamesh');
    assert.equal(table.searchParams.has('world'),false);
});

test('CSV keeps numbers usable, quotes notes and treats formulas as text',async()=>{
    const {csvCell} = await analysis;
    assert.equal(csvCell('−3,570,001'),'-3570001');
    assert.equal(csvCell('+91.35%'),'91.35%');
    assert.equal(csvCell('—'),'');
    assert.equal(csvCell('Two "HQ", six NQ'),'"Two ""HQ"", six NQ"');
    for (const s of ['=1+1','+SUM(A1:A3)','@x','-2+3','\t=7*9','\r\n=1']) {
        assert.ok(csvCell(s).startsWith('"\''));
    }
});

test('a comparison uses displayed numbers and percentage points, leaving absent observations blank', async () => {
    const {difference} = await analysis;
    assert.equal(difference('1,100', '−200'), '+1,300');
    assert.equal(difference('−6.25%', '+4.5%'), '−10.75 pp');
    assert.equal(difference('0.20', '0.10'), '+0.1');
    assert.equal(difference('5', '5'), '0');
    assert.equal(difference('0', '1'), '−1');
    for (const [a,b] of [['9','—'], ['—','0'], ['','0'], ['7%', '10'], ['7','10%'],
        ['2h','1h'], ['1.0e6','3'], ['2,8', '0'], ['=3+4','5'], ['Alpha','Beta']]) {
        assert.equal(difference(a,b), '');
    }
});
test('analyzer defaults omit the world and keep their cookie on the tool path',async()=>{
    const {viewLink}=await views;
    const {viewCookie}=await loadModule('view-state');
    const token=viewCookie('recipe-analyzer','?lang=ja&world=Faerie&page=4&full=1&q=Iron%20Ore&gf=%257B',true);
    assert.match(token,/^ultros_tc_view_recipe-analyzer=.*; Path=\/recipe-analyzer; SameSite=Lax; Max-Age=31536000; Secure$/);
    assert.deepEqual(Object.fromEntries(new URLSearchParams(decodeURIComponent(token.split(';')[0].split('=')[1]))),
        {q:'Iron Ore',gf:'%7B',page:'1'});
    assert.match(viewCookie('trends',null,false),/^ultros_tc_view_trends=; Path=\/trends; SameSite=Lax; Max-Age=0$/);
    for(const [tool,local] of [['items','category=Metal'],['currency-exchange','currency_amount=3456']]){
        const catalog=viewCookie(tool,local+'&world=Cactuar&metrics=market-listing&window=30',false);
        const query=decodeURIComponent(catalog.split(';')[0].split('=')[1]);
        assert.deepEqual(Object.fromEntries(new URLSearchParams(query)),{metrics:'market-listing',window:'30',page:'1'});
    }
    assert.equal(viewCookie('trends','q='+'x'.repeat(3500),false),null);
    assert.equal(viewCookie('fake; Path=/','v=1',false),null);
    assert.equal(new URL(viewLink(context,{query:'world=Faerie'},false),base).searchParams.get('page'),'1');
});
