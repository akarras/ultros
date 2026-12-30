const assert = require('node:assert/strict');
const followPage = require('./topcoat-follow.cjs');

module.exports = async function classicView(tab, visit, world) {
    const savedKey = 'ultros.grid.vendor-sell-grid.views';
    const saved = JSON.stringify([{name:'Sell <here>',query:'?profit=-30000000&cols=margin,listing,profit,vendor-price&sort=listing&col-order=profit.margin&col-widths=vendor-price.175&gf=' +
        encodeURIComponent(JSON.stringify({hq:{op:'eq',value:'NQ'}}))}]);
    await visit('/vendor-sell/'+world);
    await tab.evaluate((key,data)=>localStorage.setItem(key,data),savedKey,saved);
    try {
        await tab.waitForSelector('#tc-analysis button[aria-haspopup=dialog]',{visible:true});
        await tab.click('#tc-analysis button[aria-haspopup=dialog]');
        const pair = '#tc-views .tc-view-pair';
        await tab.waitForSelector(pair);
        const [advanced,here] = await tab.$$eval(pair+' a', links=>links.map(a=>a.href));
        const destination = new URL(here);
        assert.equal(destination.pathname, '/vendor-sell/'+world);
        assert.equal(destination.searchParams.has('full'),false);
        assert.equal(new URL(advanced).searchParams.get('full'),'1');
        assert.equal(destination.searchParams.get('v'),'1');
        assert.equal(await tab.$('#tc-views here'),null);
        await followPage(tab,pair+' a[data-topcoat-link=never]:last-child');
        assert.equal(await tab.$('#tc-views'),null);
        assert.equal(await tab.evaluate(key=>localStorage.getItem(key),savedKey),saved);
        const form = '#tc-filters';
        assert.equal(await tab.$eval(form+' [name=metrics]', n=>n.value),'profit,roi,listing,price');
        assert.equal(await tab.$eval(form+' [name=dir]',n=>n.value),'asc');
        assert.deepEqual(await tab.$eval(form+' [name=gf]',n=>JSON.parse(n.value)),{quality:{op:'eq',value:'NQ'}});
        if(process.env.TEST_PRICING==='1'){
            assert.equal(await tab.$eval('#tc-trades th[aria-sort]',c=>c.innerText),'Listed');
            assert.equal(await tab.$eval('#tc-trades thead th:nth-child(5)',c=>c.style.minWidth),'175px');
            const page = await tab.$eval('#tc-results .tc-pager a:last-child',a=>a.href);
            const url = new URL(page);
            assert.equal(url.searchParams.get('metrics'),'profit,roi,listing,price');
            assert.equal(url.searchParams.get('col-widths'),'price.175');
            assert.equal(url.searchParams.has('cols'),false);
        }
    } finally {
        await tab.evaluate(k=>localStorage.removeItem(k),savedKey);
    }
    const price = '/recipe-analyzer/'+world+'?v=1&buy-scope=world&sell-scope=region&cols=scope-vs-home,hop-worlds,rev-gil&cost-basis=sale-avg&window=30&sort=profit-per-day';
    await visit(price);
    assert.equal(await tab.$eval('#tc-model [name=sell-scope]',n=>n.value),'region');
    assert.equal(await tab.$eval('#tc-filters [name=buy]',n=>n.value),'world');
    assert.equal(await tab.$eval('#tc-filters [name=rank]',n=>n.value),'profit_per_day');
    assert.equal(await tab.$eval('#tc-filters [name=metrics]', n=>n.value),
        'profit,roi,cost,price,daily_sales,average,trip_worlds,scope_delta,rev_gil');
    const original = new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href));
    assert.equal(original.searchParams.get('sell-scope'),'region');
    // A portable view should respect the active market even when the user
    // opened the view from an old saved URL or changed a form without applying.
    const key='ultros.topcoat.views.flip-finder';
    const open=async()=>{
        await tab.waitForSelector('#tc-analysis button[aria-haspopup=dialog]',{visible:true});
        await tab.click('#tc-analysis button[aria-haspopup=dialog]');
        await tab.waitForSelector('#tc-views[open]');
    };
    const go=async market=>{
        await visit('/flip-finder/'+market+'?scan=all&source=Cactuar&metrics=profit,source');
        await open();
    };
    const backup=await tab.evaluate(key=>localStorage.getItem(key),key);
    await tab.evaluate(key=>localStorage.removeItem(key),key);
    const other=world==='Gilgamesh'?'Faerie':'Gilgamesh';
    try{
        await go(world);
        const market='#tc-views select[name=view-market]';
        assert.equal(await tab.$eval(market,n=>n.value),'pin');
        for(const choice of ['pin','follow']){
            await tab.type('#tc-views input',choice);
            await tab.select(market,choice);
            await tab.click('#tc-views button[type=submit]');
        }
        const raw=await tab.evaluate(key=>localStorage.getItem(key),key);
        const [pinned,portable]=JSON.parse(raw);
        assert.equal(new URLSearchParams(pinned.query).get('world'),world);
        assert.equal(new URLSearchParams(portable.query).has('world'),false);
        assert.equal(portable.followWorld,true);
        await go(other);
        const links='#tc-views .tc-view-row a';
        const [pin,follow]=await tab.$$eval(links,links=>links.map(a=>a.href));
        assert.equal(new URL(pin).searchParams.get('world'),world);
        assert.equal(new URL(follow).searchParams.get('world'),other);
        assert.equal(new URL(follow).searchParams.get('source'),'Cactuar');
        await followPage(tab,'#tc-views .tc-view-row:nth-child(2) a[data-topcoat-link=never]');
        assert.equal(await tab.$('#tc-views'),null);
        assert.equal(await tab.$eval('#tc-analysis select[name=world]',n=>n.value),other);
        assert.equal(await tab.$eval('#tc-analysis [name=source]',n=>n.value),'Cactuar');
        assert.equal(await tab.evaluate(key=>localStorage.getItem(key),key),raw);
        if(process.env.TEST_PRICING==='1'){
            // The main suite forces Data Saver. Enable the live board for
            // this round trip, including clearing a server-applied source.
            const {identifier}=await tab.evaluateOnNewDocument(()=>{delete navigator.connection;});
            const path='/flip-finder/'+world;
            const toggle='#tc-results[data-live] a.tc-filter-toggle[data-filter-col=source]';
            const save=async(name,expected)=>{
                assert.equal(new URL(tab.url()).searchParams.get('source'),expected);
                await open();
                await tab.type('#tc-views input',name);
                await tab.click('#tc-views button[type=submit]');
                const entry=await tab.evaluate(key=>JSON.parse(localStorage.getItem(key)).at(-1),key);
                assert.equal(entry.name,name);
                assert.equal(new URLSearchParams(entry.query).get('source'),expected);
                await tab.click('.tc-default-view button:first-child');
                await tab.waitForFunction(()=>document.querySelector('#tc-views [role=status]').textContent.includes('Default updated'));
                await visit(path);
                const params=new URL(tab.url()).searchParams;
                assert.equal(params.get('scan'),'all');
                assert.equal(params.get('source'),expected);
            };
            try{
                await visit(path+'?scan=all&metrics=profit,source');
                await tab.waitForSelector(toggle,{visible:true});
                const source=await tab.$eval(toggle,a=>a.dataset.filterVal);
                await tab.click(toggle);
                await save('selected',source);
                await tab.waitForSelector(toggle+'[aria-current=true]',{visible:true});
                await tab.click(toggle+'[aria-current=true]');
                await save('cleared',null);
            }finally{
                await tab.removeScriptToEvaluateOnNewDocument(identifier);
                await tab.evaluate(()=>{document.cookie='ultros_tc_view_flip-finder=; Path=/flip-finder; Max-Age=0';});
            }
        }
    }finally{
        await tab.evaluate((key,backup)=>backup===null?localStorage.removeItem(key):localStorage.setItem(key,backup),key,backup);
    }
    console.log('Saved views keep or follow the selling world independently of the buying world');
};
